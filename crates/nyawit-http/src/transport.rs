use std::time::Instant;

use nyawit_core::domain::model::Auth;
use nyawit_core::domain::resolved::{ResolvedBody, ResolvedRequest};
use nyawit_core::domain::response::Redirect;
use nyawit_core::run::{HttpTransport, Response, SendOptions, TransportError};
use reqwest::header::{AUTHORIZATION, HeaderValue, WWW_AUTHENTICATE};
use reqwest::{Client, Proxy, StatusCode};

use crate::client::{ProxyMode, SharedCookieJar, TlsOptions, try_build_client_for_request};

use crate::auth::{apply_signing, resign_after_redirect};
use crate::error::SendError;
use crate::request::Built;
use crate::{large, oauth, redirect, request, response};

/// [`HttpTransport`] over a reqwest [`Client`], whose cookie store, pool and
/// TLS settings every request shares.
#[derive(Debug, Clone)]
pub struct ReqwestTransport {
    client: Client,
    /// The TLS behaviour `client` was built with, so a request with
    /// its own `verifyTls`/`proxy` can rebuild a client that differs
    /// only there.
    tls: TlsOptions,
    jar: Option<SharedCookieJar>,
    /// The proxy `client` already uses (PAC), kept when a request
    /// overrides only TLS.
    base_proxy: Option<Proxy>,
}

impl ReqwestTransport {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            tls: TlsOptions::default(),
            jar: None,
            base_proxy: None,
        }
    }

    /// A transport whose per-request network settings rebuild from
    /// `tls`, sharing the persistent cookie jar.
    pub fn with_network(client: Client, tls: TlsOptions, jar: SharedCookieJar) -> Self {
        Self {
            client,
            tls,
            jar: Some(jar),
            base_proxy: None,
        }
    }

    /// Records the proxy the base client was built with (PAC), so a
    /// TLS-only override keeps it.
    pub fn with_base_proxy(mut self, proxy: Proxy) -> Self {
        self.base_proxy = Some(proxy);
        self
    }

    /// The client for one request: the shared one, unless the request
    /// carries its own TLS verification or proxy choice.
    fn client_for(
        &self,
        network: &nyawit_core::domain::network::NetworkSettings,
    ) -> Result<Client, SendError> {
        if network.verify_tls.is_none() && network.proxy_choice().is_none() {
            return Ok(self.client.clone());
        }
        let mut tls = self.tls.clone();
        if let Some(verify) = network.verify_tls {
            tls.accept_invalid_certs = !verify;
        }
        let proxy = match network.proxy_choice() {
            None => match &self.base_proxy {
                Some(proxy) => ProxyMode::Proxy(Box::new(proxy.clone())),
                None => ProxyMode::Environment,
            },
            Some(None) => ProxyMode::Direct,
            Some(Some(url)) => ProxyMode::Proxy(Box::new(
                Proxy::all(url).map_err(|e| SendError::Proxy(format!("{url}: {e}")))?,
            )),
        };
        try_build_client_for_request(&tls, proxy, self.jar.clone()).map_err(SendError::Proxy)
    }
}

impl HttpTransport for ReqwestTransport {
    async fn send(
        &self,
        request: ResolvedRequest<'_>,
        options: &SendOptions,
    ) -> Result<Response, TransportError> {
        let client = self
            .client_for(&request.network)
            .map_err(|e| TransportError::new(e.to_string()))?;
        let (result, attempts) = exchange(&client, request, options).await;
        result.map_err(|e| TransportError::with_attempts(e.to_string(), attempts))
    }
}

/// Sends `request` under `options.retry`: transient statuses and
/// connection failures are retried with measured backoff (see
/// [`nyawit_core::retry::RetryPolicy`]), all inside the one
/// `options.timeout` deadline — a wait that would cross it ends the
/// retrying and the last outcome stands. Returns the outcome and how
/// many attempts were made. The request is cloned for a possible retry
/// only when the policy could actually resend it.
async fn exchange(
    client: &Client,
    mut request: ResolvedRequest<'_>,
    options: &SendOptions,
) -> (Result<Response, SendError>, u32) {
    let policy = options.retry.clone().normalized();
    let deadline = Instant::now() + options.timeout;
    let may_retry = policy.max_attempts > 1 && policy.method_may_retry(&request.method);
    let seed = u64::from_le_bytes(
        nyawit_core::oauth::random_bytes()[..8]
            .try_into()
            .unwrap_or_default(),
    );
    let mut attempt = 0;
    loop {
        attempt += 1;
        let spare = may_retry.then(|| request.clone());
        let result = exchange_once(client, request, options, deadline).await;
        let retry_after = match &result {
            Ok(response) if policy.status_may_retry(response.status) => {
                response.headers.get("retry-after").and_then(|value| {
                    let now =
                        u64::try_from(nyawit_core::time::now_millis() / 1000).unwrap_or_default();
                    nyawit_core::retry::parse_retry_after(value, now)
                })
            }
            Ok(_) => {
                return (
                    result.map(|mut r| {
                        r.attempts = attempt;
                        r
                    }),
                    attempt,
                );
            }
            Err(error) if error.retryable() => None,
            Err(_) => return (result, attempt),
        };
        let Some(spare) = spare else {
            return (
                result.map(|mut r| {
                    r.attempts = attempt;
                    r
                }),
                attempt,
            );
        };
        let Some(wait) = policy.delay_after(attempt, retry_after, seed) else {
            return (
                result.map(|mut r| {
                    r.attempts = attempt;
                    r
                }),
                attempt,
            );
        };
        if Instant::now() + wait >= deadline {
            return (
                result.map(|mut r| {
                    r.attempts = attempt;
                    r
                }),
                attempt,
            );
        }
        tokio::time::sleep(wait).await;
        request = spare;
    }
}

/// Sends `request`, following redirects by hand (see [`redirect::follow`]),
/// all within one timeout. Signing auth (AWS `SigV4`, OAuth 1.0) signs
/// before the first send; an `OAuth2` client-credentials/password grant
/// fetches its token first when the saved one is missing or expired;
/// Digest and NTLM answer their 401 challenge once per hop.
#[allow(clippy::too_many_lines)] // one exchange: auth, send, challenge, redirect handling in order
async fn exchange_once(
    client: &Client,
    request: ResolvedRequest<'_>,
    options: &SendOptions,
    deadline: Instant,
) -> Result<Response, SendError> {
    // The host guard (MCP allowed hosts) judges the URL actually
    // being sent, before a tus upload or anything else leaves.
    check_host_guard(options, &request.full_url())?;
    let network = request.network.clone();
    // A raw-file body marked tus tries the resumable protocol first;
    // an endpoint that does not speak it falls back to the plain
    // streamed upload below.
    if let ResolvedBody::Binary {
        path,
        mime,
        tus: true,
        ..
    } = &request.body
    {
        let url = request.full_url();
        let headers = request::header_map(request.headers.clone(), &request.auth)?;
        let state_path = options.spool_dir.as_ref().map(|dir| {
            dir.join(format!(
                ".tus-{}.json",
                &large::hex(&<sha2::Sha256 as sha2::Digest>::digest(
                    format!("{url}\n{path}").as_bytes(),
                ))[..16]
            ))
        });
        match large::tus_upload(
            client,
            &url,
            &headers,
            std::path::Path::new(path),
            (!mime.is_empty()).then_some(mime.as_str()),
            state_path.as_deref(),
            options.on_progress.clone(),
            &options.cancel,
        )
        .await
        {
            Ok((status, headers, _done)) => {
                return Ok(Response {
                    status: status.as_u16(),
                    reason: status.canonical_reason().unwrap_or_default().to_owned(),
                    headers: headers
                        .iter()
                        .map(|(n, v)| (n.as_str(), String::from_utf8_lossy(v.as_bytes())))
                        .collect(),
                    body: Vec::new(),
                    truncated: false,
                    size: Default::default(),
                    redirects: Vec::new(),
                    file: None,
                    attempts: 1,
                });
            }
            Err(large::TransferError::TusUnsupported(_)) => {}
            Err(e) => return Err(SendError::Transfer(e.to_string())),
        }
    }
    let url = request.full_url();
    let method_is_get = matches!(
        request.method,
        nyawit_core::domain::request::HttpMethod::Get
    );
    // Where a large response streams to, and the offset a previous
    // interrupted download of this URL can resume from.
    let spool_dest = options
        .spool_dir
        .as_ref()
        .map(|dir| dir.join(spool_file_name(&url)));
    let resume = match (&spool_dest, method_is_get) {
        (Some(dest), true) => large::resume_offset(dest, &url),
        _ => None,
    };
    let Built {
        request: mut next,
        mut auth,
        has_payload,
        large: large_upload,
    } = request::build(client, request, options).await?;
    if let Some((offset, meta)) = &resume {
        for (name, value) in &large::range_headers(*offset, meta.etag.as_deref()) {
            next.headers_mut().insert(name.clone(), value.clone());
        }
    }
    fetch_grant_token(client, &mut next, &auth, options).await?;
    apply_signing(&mut next, &auth)?;
    let origin = next.url().origin();
    let mut redirects = Vec::new();
    loop {
        // A streamed body (a multipart upload) can't be sent twice, so its
        // redirect is returned rather than followed.
        let again = next.try_clone();
        // Large transfers are bounded by the user's cancel, not by a
        // whole-exchange timeout a 100 GB body could never meet.
        *next.timeout_mut() = if large_upload || spool_dest.is_some() {
            None
        } else {
            Some(deadline.saturating_duration_since(Instant::now()))
        };
        // Every hop is judged, not just the first: a redirect
        // from an approved host to an unapproved one is refused
        // before the request (and whatever body it resends)
        // travels there.
        check_host_guard(options, next.url().as_str())?;
        let response = send_with_challenge(client, next, &auth, deadline).await?;
        let followed = if network.follow_redirects {
            again.zip(redirect::target(&response))
        } else {
            None
        };
        let Some((again, to)) = followed else {
            let resume_offset = resume.as_ref().map_or(0, |(offset, _)| *offset);
            let mut out =
                response::read(response, options, &url, spool_dest.clone(), resume_offset).await?;
            out.redirects = redirects;
            return Ok(out);
        };
        if redirects.len() >= network.max_redirects as usize {
            return Err(SendError::TooManyRedirects(network.max_redirects));
        }
        redirects.push(Redirect {
            status: response.status().as_u16(),
            to: to.to_string(),
        });
        next = redirect::follow(again, response.status(), to, has_payload)?;
        if next.url().origin() == origin {
            // The signature covered the old URL; sign the new one.
            resign_after_redirect(&mut next, &auth)?;
        } else {
            // Credentials stay with the host they were meant for: no
            // re-signing, and no answering its Digest/NTLM challenge.
            auth = Auth::None;
        }
    }
}

/// An `OAuth2` grant that fetches its own token (`client_credentials`,
/// `password`): when the saved access token is empty or known-expired,
/// trade the grant at the token URL and send the fresh token as the
/// bearer header, as Bruno does. The fetched token is not written back
/// to the request file; the next send fetches again once it expires.
/// The send's host guard on one URL about to be requested.
fn check_host_guard(options: &SendOptions, url: &str) -> Result<(), SendError> {
    match &options.host_guard {
        Some(guard) => guard(url).map_err(SendError::Refused),
        None => Ok(()),
    }
}

async fn fetch_grant_token(
    client: &Client,
    request: &mut reqwest::Request,
    auth: &Auth<String>,
    options: &SendOptions,
) -> Result<(), SendError> {
    let Auth::OAuth2 {
        access_token,
        grant,
        token_url,
        client_id,
        client_secret,
        scopes,
        credentials_placement,
        username,
        password,
        expires_at,
    } = auth
    else {
        return Ok(());
    };
    if !matches!(grant.as_str(), "client_credentials" | "password") {
        return Ok(());
    }
    let now = u64::try_from(nyawit_core::time::now_millis() / 1000).unwrap_or_default();
    let expired = expires_at.is_some_and(|at| at <= now);
    if !access_token.is_empty() && !expired {
        return Ok(());
    }
    // The token endpoint receives the client secret: it is a
    // send like any other and the host guard judges it too.
    check_host_guard(options, token_url)?;
    let token = oauth::fetch_grant_token(
        client,
        grant,
        token_url,
        client_id,
        client_secret,
        scopes,
        credentials_placement,
        username,
        password,
    )
    .await
    .map_err(SendError::Auth)?;
    let value = HeaderValue::try_from(format!("Bearer {}", token.access_token))
        .map_err(|_| SendError::HeaderValue("authorization".to_owned()))?;
    request.headers_mut().insert(AUTHORIZATION, value);
    Ok(())
}

/// Sends `request`; on a 401 carrying the challenge its auth answers
/// (Digest, or the NTLM Type 2 to the Type 1 already sent), drains the
/// challenge response — so the connection returns to the pool for the
/// NTLM conversation — and resends once with the answer. A streamed
/// body can't be resent, so its 401 stands.
async fn send_with_challenge(
    client: &Client,
    request: reqwest::Request,
    auth: &Auth<String>,
    deadline: Instant,
) -> Result<reqwest::Response, SendError> {
    let retry = request.try_clone();
    let body: Vec<u8> = request
        .body()
        .and_then(|b| b.as_bytes())
        .map_or_default(<[u8]>::to_vec);
    let method = request.method().as_str().to_owned();
    let uri = {
        let url = request.url();
        match url.query() {
            Some(query) => format!("{}?{query}", url.path()),
            None => url.path().to_owned(),
        }
    };
    let response = client
        .execute(request)
        .await
        .map_err(SendError::Transport)?;
    if response.status() != StatusCode::UNAUTHORIZED {
        return Ok(response);
    }
    let Some(mut retry) = retry else {
        return Ok(response);
    };
    let challenges: Vec<String> = response
        .headers()
        .get_all(WWW_AUTHENTICATE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    let answer = match auth {
        Auth::Digest { user, pass } => challenges
            .iter()
            .find_map(|h| nyawit_core::auth_sign::parse_digest_challenge(h))
            .map(|challenge| {
                let cnonce = nyawit_core::auth_sign::hex(&nyawit_core::oauth::random_bytes()[..8]);
                nyawit_core::auth_sign::digest_authorization(
                    user, pass, &method, &uri, &body, &challenge, &cnonce, 1,
                )
            })
            .transpose()
            .map_err(SendError::Auth)?,
        Auth::Ntlm { user, pass, domain } => challenges
            .iter()
            .find_map(|h| nyawit_core::auth_sign::parse_ntlm_challenge(h))
            .map(|challenge| {
                let random = nyawit_core::oauth::random_bytes();
                let mut client_challenge = [0u8; 8];
                client_challenge.copy_from_slice(&random[..8]);
                let now = u64::try_from(nyawit_core::time::now_millis() / 1000).unwrap_or_default();
                format!(
                    "NTLM {}",
                    nyawit_core::auth_sign::ntlm_type3(
                        user,
                        pass,
                        domain,
                        "",
                        &challenge,
                        client_challenge,
                        now,
                    )
                )
            }),
        _ => None,
    };
    let Some(answer) = answer else {
        return Ok(response);
    };
    // Drain the challenge so its connection can carry the answer.
    let _ = response.bytes().await;
    let value = HeaderValue::try_from(answer)
        .map_err(|_| SendError::HeaderValue("authorization".to_owned()))?;
    retry.headers_mut().insert(AUTHORIZATION, value);
    *retry.timeout_mut() = Some(deadline.saturating_duration_since(Instant::now()));
    client.execute(retry).await.map_err(SendError::Transport)
}

/// The file name a spooled response lands under: the URL's last path
/// segment, sanitised, or a plain default.
fn spool_file_name(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().unwrap_or_default();
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." {
        "response.bin".to_owned()
    } else {
        clean
    }
}
