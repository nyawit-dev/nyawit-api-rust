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
    DeviceAuthorization, DevicePoll, OAuthError, PkcePair, authorization_url, classify_device_poll,
    generate_state,
};
use nyawit_core::url::percent_encode;

pub use nyawit_core::oauth::TokenResponse;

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

/// Fetches a token for the `client_credentials` or `password` grant,
/// as Bruno does when a request with that grant is sent: credentials
/// in the `Authorization: Basic …` header unless
/// `credentials_placement` is `body`, the scope when one is set, and
/// the resource-owner username/password for the password grant.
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
    if token_url.trim().is_empty() {
        return Err(format!("OAuth2 {grant}: Access Token URL is required"));
    }
    if client_id.trim().is_empty() {
        return Err(format!("OAuth2 {grant}: Client ID is required"));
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
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(encode_form(&form));
    if !in_body {
        use base64::{Engine as _, engine::general_purpose};
        let encoded = general_purpose::STANDARD.encode(format!("{client_id}:{client_secret}"));
        request = request.header("Authorization", format!("Basic {encoded}"));
    }
    let response = request.send().await.map_err(|err| err.to_string())?;
    parse_token_response(response).await
}

/// Reads a token endpoint's answer: the [`TokenResponse`] on success,
/// else the structured `OAuth2` error (RFC 6749 §5.2) — never the raw
/// body, which a broken endpoint could fill with reflected credentials
/// or internals. A non-`OAuth2` error body is reported by status only.
async fn parse_token_response(response: reqwest::Response) -> Result<TokenResponse, String> {
    let status = response.status();
    if status.is_success() {
        return response
            .json::<TokenResponse>()
            .await
            .map_err(|err| format!("invalid token response: {err}"));
    }
    let body = response.text().await.unwrap_or_default();
    Err(match OAuthError::parse(&body) {
        Some(error) => format!("token endpoint returned {status}: {error}"),
        None => format!("token endpoint returned {status}"),
    })
}

/// Like [`parse_token_response`], but keeps the structured error apart
/// so the device polling loop can classify it (RFC 8628 §3.5).
async fn parse_token_response_classified(
    response: reqwest::Response,
) -> Result<TokenResponse, OAuthError> {
    let status = response.status();
    if status.is_success() {
        return response
            .json::<TokenResponse>()
            .await
            .map_err(|err| OAuthError {
                error: "invalid_response".to_owned(),
                error_description: Some(format!("invalid token response: {err}")),
            });
    }
    let body = response.text().await.unwrap_or_default();
    Err(OAuthError::parse(&body).unwrap_or_else(|| OAuthError {
        error: "server_error".to_owned(),
        error_description: Some(format!("token endpoint returned {status}")),
    }))
}

async fn send_token_form(
    client: &Client,
    token_url: &str,
    form: &[(String, String)],
) -> Result<TokenResponse, String> {
    let response = client
        .post(token_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(encode_form(form))
        .send()
        .await
        .map_err(|err| err.to_string())?;
    parse_token_response(response).await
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
        return Err(match OAuthError::parse(&body) {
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
fn revoke_form(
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
    if token.is_empty() {
        return Err("OAuth2 revoke: no token to revoke".to_owned());
    }
    let form = revoke_form(token, token_type_hint, client_id, client_secret);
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
    Err(match OAuthError::parse(&body) {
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

        let form = revoke_form("tok/en", "refresh_token", "cid", Some("shh"));
        assert_eq!(
            encode_form(&form),
            "token=tok%2Fen&token_type_hint=refresh_token&client_id=cid&client_secret=shh"
        );
        let form = revoke_form("tok", "", "cid", None);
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
        let bodies = bodies.lock().unwrap();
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
}
