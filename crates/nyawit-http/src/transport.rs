use std::time::Instant;

use nyawit_core::domain::model::Auth;
use nyawit_core::domain::resolved::ResolvedRequest;
use nyawit_core::domain::response::Redirect;
use nyawit_core::run::{HttpTransport, Response, SendOptions, TransportError};
use reqwest::header::{AUTHORIZATION, HeaderValue, WWW_AUTHENTICATE};
use reqwest::{Client, Proxy, StatusCode};

use crate::client::{ProxyMode, SharedCookieJar, TlsOptions, try_build_client_for_request};

use crate::auth::{apply_signing, resign_after_redirect};
use crate::error::SendError;
use crate::request::Built;
use crate::{oauth, redirect, request, response};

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
                Some(proxy) => ProxyMode::Proxy(proxy.clone()),
                None => ProxyMode::Environment,
            },
            Some(None) => ProxyMode::Direct,
            Some(Some(url)) => ProxyMode::Proxy(
                Proxy::all(url).map_err(|e| SendError::Proxy(format!("{url}: {e}")))?,
            ),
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
        exchange(&client, request, options)
            .await
            .map_err(|e| TransportError::new(e.to_string()))
    }
}

/// Sends `request`, following redirects by hand (see [`redirect::follow`]),
/// all within one timeout. Signing auth (AWS `SigV4`, OAuth 1.0) signs
/// before the first send; an `OAuth2` client-credentials/password grant
/// fetches its token first when the saved one is missing or expired;
/// Digest and NTLM answer their 401 challenge once per hop.
async fn exchange(
    client: &Client,
    request: ResolvedRequest<'_>,
    options: &SendOptions,
) -> Result<Response, SendError> {
    let deadline = Instant::now() + options.timeout;
    let network = request.network.clone();
    let Built {
        request: mut next,
        mut auth,
        has_payload,
    } = request::build(client, request)?;
    fetch_grant_token(client, &mut next, &auth).await?;
    apply_signing(&mut next, &auth)?;
    let origin = next.url().origin();
    let mut redirects = Vec::new();
    loop {
        // A streamed body (a multipart upload) can't be sent twice, so its
        // redirect is returned rather than followed.
        let again = next.try_clone();
        *next.timeout_mut() = Some(deadline.saturating_duration_since(Instant::now()));
        let response = send_with_challenge(client, next, &auth, deadline).await?;
        let followed = if network.follow_redirects {
            again.zip(redirect::target(&response))
        } else {
            None
        };
        let Some((again, to)) = followed else {
            let mut out = response::read(response, options.body_limit).await?;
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
async fn fetch_grant_token(
    client: &Client,
    request: &mut reqwest::Request,
    auth: &Auth<String>,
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
