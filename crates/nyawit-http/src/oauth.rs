//! `OAuth2` flows over HTTP: the authorization-code flow with `PKCE`
//! (RFC 7636) through a loopback browser redirect, the device
//! authorization grant (RFC 8628) with its polling rules, refresh-token
//! exchange (RFC 6749 §6) and token revocation (RFC 7009). The pure
//! helpers — `PKCE` pairs, URLs, response and error shapes — live in
//! `nyawit-core`'s `oauth` module.

use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::Client;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use nyawit_core::oauth::{
    DeviceAuthorization, DevicePoll, OAuthError as CoreOAuthError, PkcePair, authorization_url,
    classify_device_poll, generate_state,
};
use nyawit_core::url::percent_encode;

pub use nyawit_core::oauth::TokenResponse;

/// Why a token-endpoint call failed, classified so the caller can decide
/// what happens next instead of string-matching: `invalid_grant` means
/// the refresh token is dead and the user must sign in again, a transient
/// failure is worth a bounded retry, and the rest will fail identically
/// until the configuration changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OAuthErrorKind {
    /// `invalid_grant`: the refresh token (or code) is expired, revoked
    /// or already rotated away. Retrying cannot help; re-authenticate.
    InvalidGrant,
    /// `invalid_client` / `unauthorized_client`: the client identity or
    /// secret was rejected.
    InvalidClient,
    /// Another RFC 6749 error code from the provider, kept verbatim.
    Provider(String),
    /// A 429/5xx answer or a connection that never landed: retryable
    /// under a bounded policy.
    Transient,
    /// The endpoint answered something that is not a token response.
    Protocol,
}

/// A classified token-endpoint failure. The message is user-readable and
/// never echoes a token or secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthError {
    pub kind: OAuthErrorKind,
    pub message: String,
    /// The server's `Retry-After`, when it sent one.
    pub retry_after: Option<Duration>,
}

impl OAuthError {
    fn new(kind: OAuthErrorKind, message: String) -> Self {
        Self {
            kind,
            message,
            retry_after: None,
        }
    }

    /// Whether another attempt could plausibly succeed.
    pub fn retryable(&self) -> bool {
        self.kind == OAuthErrorKind::Transient
    }

    /// Whether the stored refresh token is dead and must be dropped,
    /// rather than kept for the next send to fail on again.
    pub fn refresh_token_dead(&self) -> bool {
        self.kind == OAuthErrorKind::InvalidGrant
    }
}

impl std::fmt::Display for OAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OAuthError {}

/// OAuth endpoints carry client secrets, codes and tokens, so they
/// must be HTTPS — plain HTTP is accepted only on loopback, where a
/// local development identity provider legitimately lives. An
/// imported collection naming `http://evil.example/token` therefore
/// cannot exfiltrate credentials in cleartext on first send.
pub fn require_secure_oauth_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    if url.to_ascii_lowercase().starts_with("https://") {
        return Ok(());
    }
    if let Some(rest) = url
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("http://"))
        .map(|_| &url[7..])
    {
        let host = rest
            .split(['/', ':', '?', '#'])
            .next()
            .unwrap_or_default()
            .trim_matches(['[', ']']);
        // `http://127.0.0.1@evil/` names evil, not loopback.
        if !rest.split('/').next().unwrap_or_default().contains('@')
            && matches!(host, "127.0.0.1" | "localhost" | "::1")
        {
            return Ok(());
        }
    }
    Err(format!(
        "OAuth2 endpoint must use HTTPS (plain HTTP only on loopback): {}",
        nyawit_core::secrets::redact_url(url)
    ))
}

/// How long the browser flow waits for the redirect back before giving
/// up, so a forgotten tab cannot park the flow (and its loopback
/// listener) forever.
pub const BROWSER_FLOW_TIMEOUT: Duration = Duration::from_secs(300);

/// The form fields of an authorization-code exchange, in wire order. The
/// client secret is included only when one is given.
fn exchange_form(
    code: &str,
    verifier: &str,
    client_id: &str,
    client_secret: Option<&str>,
    redirect_uri: &str,
) -> Vec<(String, String)> {
    let mut form = vec![
        ("grant_type".to_owned(), "authorization_code".to_owned()),
        ("code".to_owned(), code.to_owned()),
        ("redirect_uri".to_owned(), redirect_uri.to_owned()),
        ("client_id".to_owned(), client_id.to_owned()),
        ("code_verifier".to_owned(), verifier.to_owned()),
    ];
    push_client_secret(&mut form, client_secret);
    form
}

/// The form fields of a refresh-token exchange, in wire order. The client
/// secret is included only when one is given.
fn refresh_form(
    refresh_token: &str,
    client_id: &str,
    client_secret: Option<&str>,
) -> Vec<(String, String)> {
    let mut form = vec![
        ("grant_type".to_owned(), "refresh_token".to_owned()),
        ("refresh_token".to_owned(), refresh_token.to_owned()),
        ("client_id".to_owned(), client_id.to_owned()),
    ];
    push_client_secret(&mut form, client_secret);
    form
}

fn push_client_secret(form: &mut Vec<(String, String)>, client_secret: Option<&str>) {
    if let Some(secret) = client_secret.filter(|secret| !secret.is_empty()) {
        form.push(("client_secret".to_owned(), secret.to_owned()));
    }
}

/// `pairs` as an `application/x-www-form-urlencoded` body.
fn encode_form(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", percent_encode(key), percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Trades an authorization `code` at `token_url` for a [`TokenResponse`].
/// `client_secret` is sent when given (confidential clients); a public
/// client proves itself with the `PKCE` `verifier` instead.
pub async fn exchange_code(
    client: &Client,
    token_url: &str,
    code: &str,
    verifier: &str,
    client_id: &str,
    client_secret: Option<&str>,
    redirect_uri: &str,
) -> Result<TokenResponse, String> {
    let form = exchange_form(code, verifier, client_id, client_secret, redirect_uri);
    send_token_form(client, token_url, &form).await
}

/// Trades a `refresh_token` at `token_url` for a fresh [`TokenResponse`].
pub async fn refresh(
    client: &Client,
    token_url: &str,
    refresh_token: &str,
    client_id: &str,
    client_secret: Option<&str>,
) -> Result<TokenResponse, String> {
    let form = refresh_form(refresh_token, client_id, client_secret);
    send_token_form(client, token_url, &form).await
}

/// [`refresh`], with the failure classified (see [`OAuthErrorKind`]).
pub async fn refresh_classified(
    client: &Client,
    token_url: &str,
    refresh_token: &str,
    client_id: &str,
    client_secret: Option<&str>,
) -> Result<TokenResponse, OAuthError> {
    let form = refresh_form(refresh_token, client_id, client_secret);
    send_token_form_classified(client, token_url, &form).await
}

/// [`refresh_classified`] with bounded retries for transient failures
/// only (429/5xx, a connection that never landed), under `policy`'s
/// backoff and any `Retry-After` the provider sent. An `invalid_grant`
/// answers at once: the refresh token is dead and retrying a dead token
/// only hammers the provider. Returns the outcome and the attempts made.
pub async fn refresh_with_retry(
    client: &Client,
    token_url: &str,
    refresh_token: &str,
    client_id: &str,
    client_secret: Option<&str>,
    policy: &nyawit_core::retry::RetryPolicy,
) -> (Result<TokenResponse, OAuthError>, u32) {
    let policy = policy.clone().normalized();
    let seed = u64::from_le_bytes(
        nyawit_core::oauth::random_bytes()[..8]
            .try_into()
            .unwrap_or_default(),
    );
    let mut attempt = 0;
    loop {
        attempt += 1;
        let result =
            refresh_classified(client, token_url, refresh_token, client_id, client_secret).await;
        let Err(error) = &result else {
            return (result, attempt);
        };
        if !error.retryable() {
            return (result, attempt);
        }
        let Some(wait) = policy.delay_after(attempt, error.retry_after, seed) else {
            return (result, attempt);
        };
        tokio::time::sleep(wait).await;
    }
}

/// The form fields of a revocation (RFC 7009), in wire order.
fn revoke_form(
    token: &str,
    token_type_hint: Option<&str>,
    client_id: &str,
    client_secret: Option<&str>,
) -> Vec<(String, String)> {
    let mut form = vec![
        ("token".to_owned(), token.to_owned()),
        ("client_id".to_owned(), client_id.to_owned()),
    ];
    if let Some(hint) = token_type_hint.filter(|hint| !hint.is_empty()) {
        form.push(("token_type_hint".to_owned(), hint.to_owned()));
    }
    push_client_secret(&mut form, client_secret);
    form
}

/// Revokes `token` at `revocation_url` (RFC 7009). A provider answers
/// 200 even for a token it does not know, so success means "the provider
/// no longer honours it", not "it existed". Revoking a refresh token
/// usually takes its access tokens with it; revoke both when both are
/// held, refresh first.
pub async fn revoke(
    client: &Client,
    revocation_url: &str,
    token: &str,
    token_type_hint: Option<&str>,
    client_id: &str,
    client_secret: Option<&str>,
) -> Result<(), OAuthError> {
    if revocation_url.trim().is_empty() {
        return Err(OAuthError::new(
            OAuthErrorKind::Protocol,
            "OAuth2 revoke: revocation URL is required".to_owned(),
        ));
    }
    require_secure_oauth_url(revocation_url)
        .map_err(|message| OAuthError::new(OAuthErrorKind::Protocol, message))?;
    if token.is_empty() {
        return Ok(());
    }
    let form = revoke_form(token, token_type_hint, client_id, client_secret);
    let response = client
        .post(revocation_url)
        .timeout(Duration::from_secs(30))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(encode_form(&form))
        .send()
        .await
        .map_err(|err| classify_transport(&err))?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    Err(classify_error_response(response).await)
}

/// The revocation endpoint most providers expose beside the token
/// endpoint: a trailing `/token` segment becomes `/revoke` (Google,
/// Keycloak, Auth0's `/oauth/token` → `/oauth/revoke` all fit). `None`
/// when the token URL has no such segment — guessing further would send
/// a live token to an invented address.
pub fn derive_revocation_url(token_url: &str) -> Option<String> {
    let trimmed = token_url.trim().trim_end_matches('/');
    let (head, tail) = trimmed.rsplit_once('/')?;
    if tail.eq_ignore_ascii_case("token") && head.contains("://") {
        Some(format!("{head}/revoke"))
    } else {
        None
    }
}

/// Fetches a token for the `client_credentials` or `password` grant,
/// as Bruno does when a request with that grant is sent: credentials
/// in the `Authorization: Basic …` header unless
/// `credentials_placement` is `body`, the scope when one is set, and
/// the resource-owner username/password for the password grant.
/// Transient failures retry under the default measured policy.
#[allow(clippy::too_many_arguments)]
pub async fn fetch_grant_token(
    client: &Client,
    grant: &str,
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    scopes: &str,
    credentials_placement: &str,
    username: &str,
    password: &str,
) -> Result<TokenResponse, String> {
    let policy = nyawit_core::retry::RetryPolicy::default().normalized();
    let seed = u64::from_le_bytes(
        nyawit_core::oauth::random_bytes()[..8]
            .try_into()
            .unwrap_or_default(),
    );
    let mut attempt = 0;
    loop {
        attempt += 1;
        let result = fetch_grant_token_once(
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
        .await;
        let Err(error) = &result else {
            return result.map_err(|err| err.message);
        };
        if !error.retryable() {
            return result.map_err(|err| err.message);
        }
        let Some(wait) = policy.delay_after(attempt, error.retry_after, seed) else {
            return result.map_err(|err| err.message);
        };
        tokio::time::sleep(wait).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_grant_token_once(
    client: &Client,
    grant: &str,
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    scopes: &str,
    credentials_placement: &str,
    username: &str,
    password: &str,
) -> Result<TokenResponse, OAuthError> {
    if token_url.trim().is_empty() {
        return Err(OAuthError::new(
            OAuthErrorKind::Protocol,
            format!("OAuth2 {grant}: Access Token URL is required"),
        ));
    }
    require_secure_oauth_url(token_url)
        .map_err(|message| OAuthError::new(OAuthErrorKind::Protocol, message))?;
    if client_id.trim().is_empty() {
        return Err(OAuthError::new(
            OAuthErrorKind::Protocol,
            format!("OAuth2 {grant}: Client ID is required"),
        ));
    }
    let mut form = vec![("grant_type".to_owned(), grant.to_owned())];
    if grant == "password" {
        form.push(("username".to_owned(), username.to_owned()));
        form.push(("password".to_owned(), password.to_owned()));
    }
    if !scopes.trim().is_empty() {
        form.push(("scope".to_owned(), scopes.to_owned()));
    }
    let in_body = credentials_placement.eq_ignore_ascii_case("body");
    if in_body {
        form.push(("client_id".to_owned(), client_id.to_owned()));
        if !client_secret.is_empty() {
            form.push(("client_secret".to_owned(), client_secret.to_owned()));
        }
    }
    let mut request = client
        .post(token_url)
        .timeout(Duration::from_secs(30))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(encode_form(&form));
    if !in_body {
        use base64::{Engine as _, engine::general_purpose};
        let encoded = general_purpose::STANDARD.encode(format!("{client_id}:{client_secret}"));
        request = request.header("Authorization", format!("Basic {encoded}"));
    }
    let response = request
        .send()
        .await
        .map_err(|err| classify_transport(&err))?;
    if !response.status().is_success() {
        return Err(classify_error_response(response).await);
    }
    response.json::<TokenResponse>().await.map_err(|err| {
        OAuthError::new(
            OAuthErrorKind::Protocol,
            format!("invalid token response: {err}"),
        )
    })
}

/// Keeps the structured error apart
/// so the device polling loop can classify it (RFC 8628 §3.5).
async fn parse_token_response_classified(
    response: reqwest::Response,
) -> Result<TokenResponse, CoreOAuthError> {
    let status = response.status();
    if status.is_success() {
        return response
            .json::<TokenResponse>()
            .await
            .map_err(|err| CoreOAuthError {
                error: "invalid_response".to_owned(),
                error_description: Some(format!("invalid token response: {err}")),
            });
    }
    let body = response.text().await.unwrap_or_default();
    Err(
        CoreOAuthError::parse(&body).unwrap_or_else(|| CoreOAuthError {
            error: "server_error".to_owned(),
            error_description: Some(format!("token endpoint returned {status}")),
        }),
    )
}

async fn send_token_form(
    client: &Client,
    token_url: &str,
    form: &[(String, String)],
) -> Result<TokenResponse, String> {
    send_token_form_classified(client, token_url, form)
        .await
        .map_err(|err| err.message)
}

async fn send_token_form_classified(
    client: &Client,
    token_url: &str,
    form: &[(String, String)],
) -> Result<TokenResponse, OAuthError> {
    if token_url.trim().is_empty() {
        return Err(OAuthError::new(
            OAuthErrorKind::Protocol,
            "OAuth2: Access Token URL is required".to_owned(),
        ));
    }
    require_secure_oauth_url(token_url)
        .map_err(|message| OAuthError::new(OAuthErrorKind::Protocol, message))?;
    let response = client
        .post(token_url)
        .timeout(Duration::from_secs(30))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(encode_form(form))
        .send()
        .await
        .map_err(|err| classify_transport(&err))?;
    if !response.status().is_success() {
        return Err(classify_error_response(response).await);
    }
    response.json::<TokenResponse>().await.map_err(|err| {
        OAuthError::new(
            OAuthErrorKind::Protocol,
            format!("invalid token response: {err}"),
        )
    })
}

/// A send that never got an answer: transient when the connection or
/// the wait failed, protocol when the request itself was malformed
/// (a bad URL would fail identically on a retry).
fn classify_transport(err: &reqwest::Error) -> OAuthError {
    if err.is_connect() || err.is_timeout() || err.is_body() {
        OAuthError::new(
            OAuthErrorKind::Transient,
            format!("token endpoint unreachable: {}", root_message(err)),
        )
    } else {
        OAuthError::new(
            OAuthErrorKind::Protocol,
            format!("token request failed: {}", root_message(err)),
        )
    }
}

/// The innermost cause, without reqwest's URL-bearing wrapper.
fn root_message(err: &reqwest::Error) -> String {
    let mut cur: &dyn std::error::Error = err;
    while let Some(source) = cur.source() {
        cur = source;
    }
    cur.to_string()
}

/// A non-2xx token/revocation answer, classified by its RFC 6749
/// `error` code when it carries one, else by status. The provider's
/// `error_description` is kept; the raw body is not echoed whole (it
/// can carry more than the user should see in a status line).
async fn classify_error_response(response: reqwest::Response) -> OAuthError {
    let status = response.status();
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            let now = u64::try_from(nyawit_core::time::now_millis() / 1000).unwrap_or_default();
            nyawit_core::retry::parse_retry_after(value, now)
        });
    let body = response.text().await.unwrap_or_default();
    let parsed: Option<serde_json::Value> = serde_json::from_str(&body).ok();
    let code = parsed
        .as_ref()
        .and_then(|v| v.get("error"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let description = parsed
        .as_ref()
        .and_then(|v| v.get("error_description"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let kind = match code.as_str() {
        "invalid_grant" => OAuthErrorKind::InvalidGrant,
        "invalid_client" | "unauthorized_client" => OAuthErrorKind::InvalidClient,
        _ if status.as_u16() == 429 || status.is_server_error() => OAuthErrorKind::Transient,
        "" => OAuthErrorKind::Protocol,
        other => OAuthErrorKind::Provider(other.to_owned()),
    };
    let mut message = format!("token endpoint returned {status}");
    if !code.is_empty() {
        message.push_str(&format!(" ({code})"));
    }
    if !description.is_empty() {
        message.push_str(&format!(": {description}"));
    }
    OAuthError {
        kind,
        message,
        retry_after,
    }
}

/// The form fields of a device authorization request (RFC 8628 §3.1).
fn device_form(
    client_id: &str,
    client_secret: Option<&str>,
    scopes: &str,
) -> Vec<(String, String)> {
    let mut form = vec![("client_id".to_owned(), client_id.to_owned())];
    if !scopes.trim().is_empty() {
        form.push(("scope".to_owned(), scopes.to_owned()));
    }
    push_client_secret(&mut form, client_secret);
    form
}

/// Starts the device authorization grant: asks `device_url` for a
/// device/user code pair the person approves on another device
/// (RFC 8628 §3.1–3.2). The caller shows
/// [`DeviceAuthorization::user_code`] and the verification URI, then
/// polls with [`poll_device_token`].
pub async fn request_device_code(
    client: &Client,
    device_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    scopes: &str,
) -> Result<DeviceAuthorization, String> {
    if device_url.trim().is_empty() {
        return Err("OAuth2 device_code: Device Authorization URL is required".to_owned());
    }
    if client_id.trim().is_empty() {
        return Err("OAuth2 device_code: Client ID is required".to_owned());
    }
    require_secure_oauth_url(device_url)?;
    let form = device_form(client_id, client_secret, scopes);
    let response = client
        .post(device_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(encode_form(&form))
        .send()
        .await
        .map_err(|err| err.to_string())?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(match CoreOAuthError::parse(&body) {
            Some(error) => format!("device endpoint returned {status}: {error}"),
            None => format!("device endpoint returned {status}"),
        });
    }
    let device: DeviceAuthorization = response
        .json()
        .await
        .map_err(|err| format!("invalid device authorization response: {err}"))?;
    if device.device_code.is_empty() || device.user_code.is_empty() {
        return Err("device endpoint returned no device/user code".to_owned());
    }
    Ok(device)
}

/// The form fields of one device token poll (RFC 8628 §3.4).
fn device_poll_form(
    device_code: &str,
    client_id: &str,
    client_secret: Option<&str>,
) -> Vec<(String, String)> {
    let mut form = vec![
        (
            "grant_type".to_owned(),
            "urn:ietf:params:oauth:grant-type:device_code".to_owned(),
        ),
        ("device_code".to_owned(), device_code.to_owned()),
        ("client_id".to_owned(), client_id.to_owned()),
    ];
    push_client_secret(&mut form, client_secret);
    form
}

/// Polls `token_url` for the device grant's token until the person
/// approves, denies, or the code expires (RFC 8628 §3.4–3.5):
/// `authorization_pending` keeps waiting at the endpoint's interval,
/// `slow_down` adds 5 seconds, `expired_token` / `access_denied` (and
/// anything else) stop with that error. `cancel` set from the UI stops
/// the loop between polls. The first poll waits one interval, as the
/// RFC's examples do, so the person has time to type the code.
pub async fn poll_device_token(
    client: &Client,
    token_url: &str,
    device: &DeviceAuthorization,
    client_id: &str,
    client_secret: Option<&str>,
    cancel: &AtomicBool,
) -> Result<TokenResponse, String> {
    poll_device_token_timed(
        client,
        token_url,
        device,
        client_id,
        client_secret,
        cancel,
        device.poll_interval(),
        Duration::from_secs(5),
    )
    .await
}

/// [`poll_device_token`] with the starting interval and the
/// `slow_down` increment spelled out, so tests can run the same loop
/// in milliseconds instead of the RFC's seconds.
#[allow(clippy::too_many_arguments)]
async fn poll_device_token_timed(
    client: &Client,
    token_url: &str,
    device: &DeviceAuthorization,
    client_id: &str,
    client_secret: Option<&str>,
    cancel: &AtomicBool,
    start_interval: Duration,
    slow_down_by: Duration,
) -> Result<TokenResponse, String> {
    require_secure_oauth_url(token_url)?;
    let mut interval = start_interval;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(device.expires_in.max(1));
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("OAuth2 device sign-in cancelled".to_owned());
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("OAuth2 device code expired before it was approved".to_owned());
        }
        // Sleep in slices so Cancel stops the loop promptly even at a
        // long provider interval.
        let mut waited = Duration::ZERO;
        let wait = interval.min(remaining);
        while waited < wait {
            if cancel.load(Ordering::Relaxed) {
                return Err("OAuth2 device sign-in cancelled".to_owned());
            }
            let slice = (wait - waited).min(Duration::from_millis(200));
            tokio::time::sleep(slice).await;
            waited += slice;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("OAuth2 device sign-in cancelled".to_owned());
        }
        let form = device_poll_form(&device.device_code, client_id, client_secret);
        let response = client
            .post(token_url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "application/json")
            .body(encode_form(&form))
            .send()
            .await
            .map_err(|err| err.to_string())?;
        match parse_token_response_classified(response).await {
            Ok(token) => return Ok(token),
            Err(error) => match classify_device_poll(error) {
                DevicePoll::Pending => {}
                DevicePoll::SlowDown => {
                    // RFC 8628 §3.5: add 5 seconds (the timed variant's
                    // increment), capped like `slowed_interval`.
                    interval = (interval + slow_down_by).min(Duration::from_secs(120));
                }
                DevicePoll::Failed(error) => {
                    return Err(format!("device sign-in failed: {error}"));
                }
            },
        }
    }
}

/// The form fields of a revocation request (RFC 7009 §2.1).
fn revoke_token_form(
    token: &str,
    token_type_hint: &str,
    client_id: &str,
    client_secret: Option<&str>,
) -> Vec<(String, String)> {
    let mut form = vec![("token".to_owned(), token.to_owned())];
    if !token_type_hint.is_empty() {
        form.push(("token_type_hint".to_owned(), token_type_hint.to_owned()));
    }
    form.push(("client_id".to_owned(), client_id.to_owned()));
    push_client_secret(&mut form, client_secret);
    form
}

/// Revokes `token` at `revoke_url` (RFC 7009). Per §2.2 the endpoint
/// answers 200 whether or not the token was valid, so any success
/// status means "gone"; an error status is reported with its
/// structured `OAuth2` error when it sent one. Callers revoke the
/// refresh token when they hold one — revoking it invalidates the
/// access tokens minted from it on conforming providers — and clear
/// their stored copy either way the endpoint answers.
pub async fn revoke_token(
    client: &Client,
    revoke_url: &str,
    token: &str,
    token_type_hint: &str,
    client_id: &str,
    client_secret: Option<&str>,
) -> Result<(), String> {
    if revoke_url.trim().is_empty() {
        return Err("OAuth2 revoke: Revocation URL is required".to_owned());
    }
    require_secure_oauth_url(revoke_url)?;
    if token.is_empty() {
        return Err("OAuth2 revoke: no token to revoke".to_owned());
    }
    let form = revoke_token_form(token, token_type_hint, client_id, client_secret);
    let response = client
        .post(revoke_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(encode_form(&form))
        .send()
        .await
        .map_err(|err| err.to_string())?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body = response.text().await.unwrap_or_default();
    Err(match CoreOAuthError::parse(&body) {
        Some(error) => format!("revocation endpoint returned {status}: {error}"),
        None => format!("revocation endpoint returned {status}"),
    })
}

/// The browser flow end to end: bind a loopback listener on an ephemeral
/// port, open the authorization URL in the user's browser and wait for
/// the redirect back to `/callback`, then trade the code it carries at
/// `token_url`. Opening the browser is best-effort (a failure is logged)
/// but waiting is bounded: [`BROWSER_FLOW_TIMEOUT`], or `cancel` set
/// from the UI, ends the wait and closes the listener.
#[allow(clippy::too_many_arguments)]
pub async fn run_browser_flow(
    client: &Client,
    auth_url: &str,
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    scopes: &str,
    cancel: Arc<AtomicBool>,
) -> Result<TokenResponse, String> {
    require_secure_oauth_url(auth_url)?;
    require_secure_oauth_url(token_url)?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| format!("bind loopback listener: {err}"))?;
    let port = listener
        .local_addr()
        .map_err(|err| format!("loopback listener address: {err}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let pkce = PkcePair::new();
    let state = generate_state();
    let url = authorization_url(
        auth_url,
        client_id,
        &redirect_uri,
        scopes,
        &state,
        &pkce.challenge,
    );
    if let Err(err) = open_browser(&url) {
        log::warn!("could not open a browser for OAuth2 sign-in: {err}");
    }

    let code = tokio::select! {
        result = tokio::time::timeout(BROWSER_FLOW_TIMEOUT, wait_for_code(&listener, &state)) => {
            result.map_err(|_| {
                "OAuth2 sign-in timed out waiting for the browser redirect".to_owned()
            })??
        }
        () = wait_cancelled(&cancel) => {
            return Err("OAuth2 sign-in cancelled".to_owned());
        }
    };
    drop(listener);
    exchange_code(
        client,
        token_url,
        &code,
        &pkce.verifier,
        client_id,
        client_secret,
        &redirect_uri,
    )
    .await
}

/// Resolves once `cancel` is set (checked a few times a second; the
/// flag is the UI's, set on a click).
async fn wait_cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Accepts connections until one lands on `/callback`, answering the
/// others (a stray favicon request, say) and carrying on. The callback's
/// outcome — code, provider error, `state` mismatch — is replied to in
/// the browser before it is returned or reported.
async fn wait_for_code(listener: &TcpListener, state: &str) -> Result<String, String> {
    loop {
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(|err| format!("accept OAuth2 redirect: {err}"))?;
        let target = read_request_target(&mut stream).await;
        match parse_callback(&target, state) {
            Ok(Some(code)) => {
                reply(
                    &mut stream,
                    "200 OK",
                    "Authentication complete — you can close this tab and return to Nyawit API.",
                )
                .await;
                return Ok(code);
            }
            Ok(None) => {
                reply(&mut stream, "404 Not Found", "Nothing here.").await;
            }
            Err(message) => {
                reply(
                    &mut stream,
                    "400 Bad Request",
                    "Authentication did not complete — you can close this tab and try again.",
                )
                .await;
                return Err(message);
            }
        }
    }
}

/// Reads one request head (up to the blank line, capped) and returns its
/// target, e.g. the `/callback?code=…` the browser was redirected to.
async fn read_request_target(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                request.extend_from_slice(&chunk[..n]);
                if request.windows(4).any(|w| w == b"\r\n\r\n".as_slice())
                    || request.windows(2).any(|w| w == b"\n\n".as_slice())
                    || request.len() >= 8192
                {
                    break;
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&request);
    text.lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_default()
        .to_owned()
}

/// The `code` a redirect to `/callback` carries, or why it has none that
/// can be trusted. `Ok(None)` means the target is not the callback.
fn parse_callback(target: &str, state: &str) -> Result<Option<String>, String> {
    let url = reqwest::Url::parse(&format!("http://127.0.0.1{target}"))
        .map_err(|err| format!("unparseable OAuth2 redirect: {err}"))?;
    if url.path() != "/callback" {
        return Ok(None);
    }
    let pairs: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
    if let Some(error) = pairs.get("error") {
        return Err(match pairs.get("error_description") {
            Some(description) if !description.trim().is_empty() => {
                format!("authorization failed: {error}: {}", description.trim())
            }
            _ => format!("authorization failed: {error}"),
        });
    }
    if pairs.get("state").is_none_or(|got| got.as_str() != state) {
        return Err("OAuth2 state mismatch".to_owned());
    }
    match pairs.get("code") {
        Some(code) if !code.is_empty() => Ok(Some(code.clone())),
        _ => Err("OAuth2 redirect carried no code".to_owned()),
    }
}

async fn reply(stream: &mut TcpStream, status: &str, message: &str) {
    let body = format!("<!doctype html><html><body><p>{message}</p></body></html>");
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.flush().await;
}

/// Opens `url` with the system browser. Best-effort: the caller logs a
/// failure and keeps waiting on the loopback listener.
fn open_browser(url: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler").arg(url);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(url);
        command
    };
    command
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("open browser: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_form_encodes_every_field() {
        let form = exchange_form(
            "co/de",
            "verifier+",
            "client id",
            Some("s e&c"),
            "http://127.0.0.1:9/callback",
        );
        assert_eq!(
            encode_form(&form),
            "grant_type=authorization_code&code=co%2Fde\
             &redirect_uri=http%3A%2F%2F127.0.0.1%3A9%2Fcallback&client_id=client%20id\
             &code_verifier=verifier%2B&client_secret=s%20e%26c"
        );
    }

    #[test]
    fn a_public_client_sends_no_secret() {
        for secret in [None, Some("")] {
            let form = exchange_form("code", "verifier", "cid", secret, "http://127.0.0.1/cb");
            assert!(!encode_form(&form).contains("client_secret"), "{form:?}");
            let form = refresh_form("rtok", "cid", secret);
            assert!(!encode_form(&form).contains("client_secret"), "{form:?}");
        }
    }

    #[test]
    fn refresh_form_encodes_every_field() {
        let form = refresh_form("r/t ok", "cid", Some("shh"));
        assert_eq!(
            encode_form(&form),
            "grant_type=refresh_token&refresh_token=r%2Ft%20ok&client_id=cid&client_secret=shh"
        );
    }

    #[test]
    fn callbacks_yield_their_code_and_reject_the_rest() {
        assert_eq!(
            parse_callback("/callback?code=abc&state=s1", "s1"),
            Ok(Some("abc".to_owned()))
        );
        assert_eq!(parse_callback("/favicon.ico", "s1"), Ok(None));
        assert!(parse_callback("/callback?code=abc&state=wrong", "s1").is_err());
        assert!(parse_callback("/callback?state=s1", "s1").is_err());
        let denied = parse_callback("/callback?error=access_denied&state=s1", "s1").unwrap_err();
        assert!(denied.contains("access_denied"), "{denied}");
    }
    #[test]
    fn revocation_url_derives_only_from_a_token_segment() {
        assert_eq!(
            derive_revocation_url("https://oauth2.googleapis.com/token").as_deref(),
            Some("https://oauth2.googleapis.com/revoke")
        );
        assert_eq!(
            derive_revocation_url("https://idp.example/realms/x/protocol/openid-connect/token/")
                .as_deref(),
            Some("https://idp.example/realms/x/protocol/openid-connect/revoke")
        );
        assert_eq!(derive_revocation_url("https://idp.example/auth"), None);
        assert_eq!(derive_revocation_url("token"), None);
        assert_eq!(derive_revocation_url(""), None);
    }

    #[test]
    fn revoke_form_encodes_every_field() {
        let form = revoke_form("tok/en", Some("refresh_token"), "cid", Some("shh"));
        assert_eq!(
            encode_form(&form),
            "token=tok%2Fen&client_id=cid&token_type_hint=refresh_token&client_secret=shh"
        );
        let form = revoke_form("tok", None, "cid", None);
        assert_eq!(encode_form(&form), "token=tok&client_id=cid");
    }

    #[test]
    fn device_and_revoke_forms_encode_every_field() {
        let form = device_form("client id", Some("s e&c"), "read write");
        assert_eq!(
            encode_form(&form),
            "client_id=client%20id&scope=read%20write&client_secret=s%20e%26c"
        );
        let form = device_form("cid", None, "");
        assert_eq!(encode_form(&form), "client_id=cid");

        let form = device_poll_form("dev/code", "cid", None);
        assert_eq!(
            encode_form(&form),
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code\
             &device_code=dev%2Fcode&client_id=cid"
        );

        let form = revoke_token_form("tok/en", "refresh_token", "cid", Some("shh"));
        assert_eq!(
            encode_form(&form),
            "token=tok%2Fen&token_type_hint=refresh_token&client_id=cid&client_secret=shh"
        );
        let form = revoke_token_form("tok", "", "cid", None);
        assert_eq!(encode_form(&form), "token=tok&client_id=cid");
    }

    /// A local token/device/revocation endpoint: answers the queued
    /// (status, body) pairs in order (the last one repeats) and records
    /// every request body it received.
    async fn serve(
        answers: Vec<(u16, &'static str)>,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = bodies.clone();
        tokio::spawn(async move {
            let mut index = 0usize;
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => break raw.len(),
                        Ok(n) => raw.extend_from_slice(&chunk[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
                let length = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                while raw.len() < head_end + length {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => raw.extend_from_slice(&chunk[..n]),
                    }
                }
                sink.lock().unwrap().push(
                    String::from_utf8_lossy(&raw[head_end..(head_end + length).min(raw.len())])
                        .into_owned(),
                );
                let (status, body) = answers[index.min(answers.len() - 1)];
                index += 1;
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        (url, bodies)
    }

    fn device() -> DeviceAuthorization {
        DeviceAuthorization {
            device_code: "dev-code".to_owned(),
            user_code: "WDJB-MJHT".to_owned(),
            verification_uri: "https://idp/device".to_owned(),
            verification_uri_complete: None,
            expires_in: 60,
            interval: 5,
        }
    }

    #[tokio::test]
    async fn device_flow_polls_through_pending_and_slow_down_to_a_token() {
        let (url, bodies) = serve(vec![
            (400, r#"{"error":"authorization_pending"}"#),
            (400, r#"{"error":"slow_down"}"#),
            (
                200,
                r#"{"access_token":"atok","refresh_token":"rtok","expires_in":3600,"token_type":"Bearer"}"#,
            ),
        ])
        .await;
        let client = Client::new();
        let cancel = AtomicBool::new(false);
        let token = poll_device_token_timed(
            &client,
            &format!("{url}/token"),
            &device(),
            "cid",
            None,
            &cancel,
            Duration::from_millis(10),
            Duration::from_millis(20),
        )
        .await
        .unwrap();
        assert_eq!(token.access_token, "atok");
        assert_eq!(token.refresh_token.as_deref(), Some("rtok"));
        let bodies = bodies.lock().unwrap();
        assert_eq!(bodies.len(), 3, "pending + slow_down + success: {bodies:?}");
        for body in bodies.iter() {
            assert!(
                body.contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"),
                "{body}"
            );
            assert!(body.contains("device_code=dev-code"), "{body}");
            assert!(body.contains("client_id=cid"), "{body}");
            assert!(!body.contains("client_secret"), "{body}");
        }
    }

    #[tokio::test]
    async fn device_flow_stops_on_denial_expiry_and_cancel() {
        let client = Client::new();
        let cancel = AtomicBool::new(false);
        let (url, _) = serve(vec![(
            400,
            r#"{"error":"access_denied","error_description":"user said no"}"#,
        )])
        .await;
        let err = poll_device_token_timed(
            &client,
            &format!("{url}/token"),
            &device(),
            "cid",
            None,
            &cancel,
            Duration::from_millis(5),
            Duration::from_millis(5),
        )
        .await
        .unwrap_err();
        assert!(err.contains("access_denied"), "{err}");
        assert!(err.contains("user said no"), "{err}");

        let (url, bodies) = serve(vec![(400, r#"{"error":"authorization_pending"}"#)]).await;
        let mut expiring = device();
        expiring.expires_in = 0;
        let err = poll_device_token_timed(
            &client,
            &format!("{url}/token"),
            &expiring,
            "cid",
            None,
            &cancel,
            Duration::from_millis(50),
            Duration::from_millis(5),
        )
        .await
        .unwrap_err();
        assert!(err.contains("expired"), "{err}");
        assert!(!bodies.lock().unwrap().is_empty());

        let cancelled = AtomicBool::new(true);
        let err = poll_device_token_timed(
            &client,
            &format!("{url}/token"),
            &device(),
            "cid",
            None,
            &cancelled,
            Duration::from_millis(5),
            Duration::from_millis(5),
        )
        .await
        .unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
    }

    #[tokio::test]
    async fn device_code_request_and_revocation_over_the_wire() {
        let client = Client::new();
        let (url, bodies) = serve(vec![
            (
                200,
                r#"{"device_code":"dc","user_code":"ABCD-EFGH","verification_uri":"https://idp/device","verification_uri_complete":"https://idp/device?user_code=ABCD-EFGH","expires_in":900,"interval":5}"#,
            ),
            (200, ""),
        ])
        .await;
        let device = request_device_code(
            &client,
            &format!("{url}/device_authorization"),
            "cid",
            None,
            "read write",
        )
        .await
        .unwrap();
        assert_eq!(device.user_code, "ABCD-EFGH");
        assert_eq!(
            device.verification_link(),
            "https://idp/device?user_code=ABCD-EFGH"
        );
        revoke_token(
            &client,
            &format!("{url}/revoke"),
            "rtok",
            "refresh_token",
            "cid",
            Some("shh"),
        )
        .await
        .unwrap();
        let bodies = bodies.lock().unwrap().clone();
        assert!(bodies[0].contains("client_id=cid"), "{}", bodies[0]);
        assert!(bodies[0].contains("scope=read%20write"), "{}", bodies[0]);
        assert!(bodies[1].contains("token=rtok"), "{}", bodies[1]);
        assert!(
            bodies[1].contains("token_type_hint=refresh_token"),
            "{}",
            bodies[1]
        );

        let (url, _) = serve(vec![(400, r#"{"error":"invalid_client"}"#)]).await;
        let err = revoke_token(&client, &format!("{url}/revoke"), "rtok", "", "cid", None)
            .await
            .unwrap_err();
        assert!(err.contains("invalid_client"), "{err}");
    }

    #[tokio::test]
    async fn refresh_rotation_and_structured_errors_without_body_leaks() {
        let client = Client::new();
        let (url, bodies) = serve(vec![(
            200,
            r#"{"access_token":"a2","refresh_token":"r2","expires_in":60}"#,
        )])
        .await;
        let token = refresh(&client, &format!("{url}/token"), "r1", "cid", None)
            .await
            .unwrap();
        assert_eq!(token.access_token, "a2");
        assert_eq!(token.refresh_token.as_deref(), Some("r2"));
        assert!(bodies.lock().unwrap()[0].contains("grant_type=refresh_token"));

        // A structured error surfaces its code + description, never the
        // rest of the body a broken endpoint filled in.
        let (url, _) = serve(vec![(
            400,
            r#"{"error":"invalid_grant","error_description":"refresh token revoked","debug":"SECRET-LEAK"}"#,
        )])
        .await;
        let err = refresh(&client, &format!("{url}/token"), "r1", "cid", None)
            .await
            .unwrap_err();
        assert!(err.contains("invalid_grant"), "{err}");
        assert!(!err.contains("SECRET-LEAK"), "{err}");

        // A non-OAuth2 error body is reported by status only.
        let (url, _) = serve(vec![(500, "boom SECRET-LEAK")]).await;
        let err = refresh(&client, &format!("{url}/token"), "r1", "cid", None)
            .await
            .unwrap_err();
        assert!(err.contains("500"), "{err}");
        assert!(!err.contains("SECRET-LEAK"), "{err}");
    }

    #[tokio::test]
    async fn pkce_code_exchange_sends_the_verifier() {
        let client = Client::new();
        let (url, bodies) =
            serve(vec![(200, r#"{"access_token":"atok","expires_in":3600}"#)]).await;
        let pair = PkcePair::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        let token = exchange_code(
            &client,
            &format!("{url}/token"),
            "the-code",
            &pair.verifier,
            "cid",
            None,
            "http://127.0.0.1:9/callback",
        )
        .await
        .unwrap();
        assert_eq!(token.access_token, "atok");
        let body = &bodies.lock().unwrap()[0];
        assert!(body.contains("grant_type=authorization_code"), "{body}");
        assert!(
            body.contains("code_verifier=dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "{body}"
        );
        assert!(!body.contains("client_secret"), "{body}");
    }

    #[test]
    fn oauth_endpoints_must_be_https_or_loopback() {
        assert!(require_secure_oauth_url("https://idp.example/token").is_ok());
        assert!(require_secure_oauth_url("http://127.0.0.1:8080/token").is_ok());
        assert!(require_secure_oauth_url("http://localhost/token").is_ok());
        assert!(require_secure_oauth_url("http://idp.example/token").is_err());
        assert!(require_secure_oauth_url("http://127.0.0.1@evil.example/token").is_err());
        assert!(require_secure_oauth_url("ftp://idp.example/token").is_err());
    }
}
