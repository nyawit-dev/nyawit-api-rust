//! `OAuth2` authorization-code flow over HTTP: trading a code (and a
//! refresh token) at the token endpoint, and the loopback browser flow
//! that obtains the code. The pure `PKCE` and URL helpers live in
//! `nyawit-core`'s `oauth` module.

use std::process::Command;

use reqwest::Client;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use nyawit_core::oauth::{PkcePair, authorization_url, generate_state};
use nyawit_core::url::percent_encode;

pub use nyawit_core::oauth::TokenResponse;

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
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(format!("token endpoint returned {status}: {body}"));
    }
    response
        .json::<TokenResponse>()
        .await
        .map_err(|err| format!("invalid token response: {err}"))
}

async fn send_token_form(
    client: &Client,
    token_url: &str,
    form: &[(String, String)],
) -> Result<TokenResponse, String> {
    let response = client
        .post(token_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(encode_form(form))
        .send()
        .await
        .map_err(|err| err.to_string())?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(format!("token endpoint returned {status}: {body}"));
    }
    response
        .json::<TokenResponse>()
        .await
        .map_err(|err| format!("invalid token response: {err}"))
}

/// The browser flow end to end: bind a loopback listener on an ephemeral
/// port, open the authorization URL in the user's browser and wait for
/// the redirect back to `/callback`, then trade the code it carries at
/// `token_url`. Opening the browser is best-effort (a failure is logged)
/// but waiting is not: cancelling this future is how a caller gives up.
pub async fn run_browser_flow(
    client: &Client,
    auth_url: &str,
    token_url: &str,
    client_id: &str,
    client_secret: Option<&str>,
    scopes: &str,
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

    let code = wait_for_code(&listener, &state).await?;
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
        return Err(format!("authorization failed: {error}"));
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
}
