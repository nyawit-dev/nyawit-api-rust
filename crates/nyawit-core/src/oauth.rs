//! `OAuth2` helpers that need no I/O: `PKCE` pairs (RFC 7636), the
//! authorization URL, the token-endpoint response shape, the device
//! authorization response (RFC 8628), the structured error shape
//! (RFC 6749 §5.2) and an in-memory token store. The HTTP side
//! (exchanging codes, the loopback browser flow, device polling,
//! refresh and revocation) lives in `nyawit-http`'s `oauth` module.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::time::now_millis;
use crate::url::percent_encode;

/// A `PKCE` (RFC 7636) verifier and its `S256` challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
}

impl Default for PkcePair {
    fn default() -> Self {
        Self::new()
    }
}

impl PkcePair {
    /// A fresh pair with a random verifier.
    pub fn new() -> Self {
        Self::from_verifier(&base64url_nopad(&random_bytes_32()))
    }

    /// The pair for a known `verifier`, its challenge derived as
    /// `base64url(sha256(verifier))` without padding.
    pub fn from_verifier(verifier: &str) -> Self {
        Self {
            verifier: verifier.to_owned(),
            challenge: pkce_challenge(verifier),
        }
    }
}

/// The `S256` challenge for `verifier`:
/// `base64url(sha256(verifier))` without padding.
pub fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64url_nopad(&digest)
}

/// A random `state` value for the authorization request: 32 random bytes,
/// base64url-encoded without padding.
pub fn generate_state() -> String {
    base64url_nopad(&random_bytes_32())
}

/// The authorization URL for the code flow: `auth_url` (extended with `?`
/// or `&` when it already carries a query) plus `response_type=code`, the
/// client identity, redirect URI, scopes and `state` when non-empty, and
/// the `PKCE` challenge with method `S256`.
pub fn authorization_url(
    auth_url: &str,
    client_id: &str,
    redirect_uri: &str,
    scopes: &str,
    state: &str,
    challenge: &str,
) -> String {
    let mut params: Vec<(&str, &str)> = vec![
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
    ];
    if !scopes.is_empty() {
        params.push(("scope", scopes));
    }
    if !state.is_empty() {
        params.push(("state", state));
    }
    params.push(("code_challenge", challenge));
    params.push(("code_challenge_method", "S256"));

    let separator = if auth_url.contains('?') {
        if auth_url.ends_with(['?', '&']) {
            ""
        } else {
            "&"
        }
    } else {
        "?"
    };
    let query: Vec<String> = params
        .iter()
        .map(|(key, value)| format!("{}={}", percent_encode(key), percent_encode(value)))
        .collect();
    format!("{auth_url}{separator}{}", query.join("&"))
}

/// What a token endpoint answers. Defines the exchange and refresh
/// responses `nyawit-http` parses; `expires_in` is in seconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl TokenResponse {
    /// This response as a [`StoredToken`] expiring `expires_in` from now.
    pub fn stored_token(&self) -> StoredToken {
        StoredToken::new(
            self.access_token.clone(),
            self.refresh_token.clone(),
            self.expires_in,
        )
    }
}

/// One stored token set: the access token sent on requests, the refresh
/// token when the endpoint issued one, and when the access token expires
/// (milliseconds since the Unix epoch; `None` when unknown or unbounded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_ms: Option<i64>,
}

impl StoredToken {
    /// A token set whose access token expires `expires_in` seconds from
    /// now, when the endpoint said how long it lives.
    pub fn new(
        access_token: String,
        refresh_token: Option<String>,
        expires_in: Option<u64>,
    ) -> Self {
        let expires_at_ms = expires_in.map(|secs| {
            now_millis()
                .saturating_add(i64::try_from(secs.saturating_mul(1000)).unwrap_or(i64::MAX))
        });
        Self {
            access_token,
            refresh_token,
            expires_at_ms,
        }
    }

    /// Whether the access token is expired, or expires within `margin`.
    /// A token with no known expiry never counts as expired.
    pub fn is_expired(&self, margin: Duration) -> bool {
        match self.expires_at_ms {
            None => false,
            Some(expires_at) => {
                let margin_ms = i64::try_from(margin.as_millis()).unwrap_or(i64::MAX);
                now_millis().saturating_add(margin_ms) >= expires_at
            }
        }
    }
}

/// When an access token issued at `now_epoch_seconds` with the endpoint's
/// `expires_in` (seconds) expires, in seconds since the Unix epoch;
/// `None` when the endpoint said no lifetime. Saturates instead of
/// overflowing, so a huge `expires_in` simply means "expires far away".
pub fn expires_at_epoch_seconds(expires_in: Option<u64>, now_epoch_seconds: u64) -> Option<u64> {
    expires_in.map(|secs| now_epoch_seconds.saturating_add(secs))
}

/// Whether a stored access token is due for a refresh at
/// `now_epoch_seconds`: it is missing, or its known expiry (`expires_at`,
/// seconds since the Unix epoch) has been reached. A token with no known
/// expiry and a present value is never due.
pub fn refresh_due(
    access_token_is_empty: bool,
    expires_at: Option<u64>,
    now_epoch_seconds: u64,
) -> bool {
    access_token_is_empty || expires_at.is_some_and(|expires_at| now_epoch_seconds >= expires_at)
}

/// What a device authorization endpoint answers (RFC 8628 §3.2): the
/// `device_code` the client polls with (a credential — never shown or
/// persisted), the short `user_code` the person types, where they type
/// it, and how long / how often the client may poll. `interval` is in
/// seconds; RFC 8628 defaults it to 5 when the endpoint omits it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceAuthorization {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    #[serde(default = "default_device_interval")]
    pub interval: u64,
}

fn default_device_interval() -> u64 {
    5
}

impl DeviceAuthorization {
    /// The polling interval to start with: the endpoint's, but never
    /// zero (a zero would busy-loop the token endpoint) and never so
    /// large the code expires before the first poll.
    pub fn poll_interval(&self) -> Duration {
        Duration::from_secs(self.interval.clamp(1, 60))
    }

    /// The link to show the person: the complete URI (user code already
    /// filled in) when the endpoint gave one, else the plain URI.
    pub fn verification_link(&self) -> &str {
        self.verification_uri_complete
            .as_deref()
            .filter(|uri| !uri.is_empty())
            .unwrap_or(&self.verification_uri)
    }
}

/// A structured `OAuth2` error (RFC 6749 §5.2, RFC 8628 §3.5): the
/// machine-readable `error` code plus the provider's human-readable
/// `error_description` when it sent one. Parsing this — instead of
/// echoing the raw response body — keeps provider internals (and any
/// credential a broken endpoint reflects back) out of status lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthError {
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_description: Option<String>,
}

impl OAuthError {
    /// Parses `body` as an `OAuth2` error object; `None` when it is not
    /// one (plain text, HTML, an empty body, …).
    pub fn parse(body: &str) -> Option<Self> {
        let parsed: Self = serde_json::from_str(body).ok()?;
        (!parsed.error.trim().is_empty()).then_some(parsed)
    }

    /// Whether this is `code` (compared exactly; codes are lowercase
    /// snake-case by specification).
    pub fn is(&self, code: &str) -> bool {
        self.error == code
    }
}

impl std::fmt::Display for OAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.error_description {
            Some(description) if !description.trim().is_empty() => {
                write!(f, "{}: {}", self.error, description.trim())
            }
            _ => f.write_str(&self.error),
        }
    }
}

/// What one device-flow poll answered, classified from the token
/// endpoint's error code (RFC 8628 §3.5) so the polling loop is a pure
/// decision: keep waiting, back off, or stop with this error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevicePoll {
    /// `authorization_pending`: the person has not approved yet.
    Pending,
    /// `slow_down`: poll less often (RFC 8628 adds 5 seconds).
    SlowDown,
    /// `expired_token`, `access_denied`, or any other error: stop.
    Failed(OAuthError),
}

/// Classifies a token-endpoint error from a device poll.
pub fn classify_device_poll(error: OAuthError) -> DevicePoll {
    match error.error.as_str() {
        "authorization_pending" => DevicePoll::Pending,
        "slow_down" => DevicePoll::SlowDown,
        _ => DevicePoll::Failed(error),
    }
}

/// The interval after a `slow_down`: the current one plus the 5 seconds
/// RFC 8628 §3.5 prescribes, capped so a hostile endpoint cannot park
/// the flow forever (the code's own expiry still bounds the loop).
pub fn slowed_interval(current: Duration) -> Duration {
    (current + Duration::from_secs(5)).min(Duration::from_secs(120))
}

/// The grant names the app can run interactively or fetch at send time.
/// Empty is the historical spelling of `authorization_code`.
pub fn is_interactive_grant(grant: &str) -> bool {
    matches!(grant, "" | "authorization_code" | "device_code")
}

/// Where token sets are kept, keyed by token endpoint and client.
pub trait TokenStore {
    /// The token set for (`token_url`, `client_id`), if any is stored.
    fn get(&self, token_url: &str, client_id: &str) -> Option<StoredToken>;

    /// Stores `token` for (`token_url`, `client_id`), replacing any set
    /// already there.
    fn put(&mut self, token_url: &str, client_id: &str, token: StoredToken);

    /// Drops and returns the token set for (`token_url`, `client_id`).
    fn remove(&mut self, token_url: &str, client_id: &str) -> Option<StoredToken>;
}

/// A [`TokenStore`] in memory only: token sets live as long as the store
/// does and are never written to disk.
#[derive(Debug, Default)]
pub struct InMemoryTokenStore {
    tokens: HashMap<(String, String), StoredToken>,
}

impl InMemoryTokenStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }
}

impl TokenStore for InMemoryTokenStore {
    fn get(&self, token_url: &str, client_id: &str) -> Option<StoredToken> {
        self.tokens
            .get(&(token_url.to_owned(), client_id.to_owned()))
            .cloned()
    }

    fn put(&mut self, token_url: &str, client_id: &str, token: StoredToken) {
        self.tokens
            .insert((token_url.to_owned(), client_id.to_owned()), token);
    }

    fn remove(&mut self, token_url: &str, client_id: &str) -> Option<StoredToken> {
        self.tokens
            .remove(&(token_url.to_owned(), client_id.to_owned()))
    }
}

fn base64url_nopad(data: &[u8]) -> String {
    general_purpose::URL_SAFE_NO_PAD.encode(data)
}

static FALLBACK_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 32 random bytes. OS randomness first: `/dev/urandom` where it exists,
/// then the `uuid` v4 generator, which draws from the OS (`getrandom`)
/// through the `uuid` crate Nyawit already depends on; only if both were
/// unavailable, a SHA-256 over the time, the pid and a counter — unique
/// per call, but predictable, so it stays a last resort.
/// Random bytes for nonces and challenges (Digest cnonce, OAuth 1.0
/// nonce, the NTLM client challenge).
pub fn random_bytes() -> [u8; 32] {
    random_bytes_32()
}

fn random_bytes_32() -> [u8; 32] {
    let mut buf = [0u8; 32];
    if fill_os_random(&mut buf) {
        return buf;
    }
    let counter = FALLBACK_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut hasher = Sha256::new();
    hasher.update(now_millis().to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(counter.to_le_bytes());
    buf.copy_from_slice(&hasher.finalize());
    buf
}

fn fill_os_random(buf: &mut [u8]) -> bool {
    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut file) = std::fs::File::open("/dev/urandom")
            && file.read_exact(buf).is_ok()
        {
            return true;
        }
    }
    let mut filled = 0;
    while filled < buf.len() {
        let bytes = uuid::Uuid::new_v4().into_bytes();
        let take = (buf.len() - filled).min(bytes.len());
        buf[filled..filled + take].copy_from_slice(&bytes[..take]);
        filled += take;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_matches_the_rfc_7636_appendix_b_vector() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let pair = PkcePair::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(
            pair.challenge,
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn generated_pairs_are_well_formed_and_derived() {
        let pair = PkcePair::new();
        assert_eq!(pair.verifier.len(), 43);
        assert_eq!(pair.challenge.len(), 43);
        assert_eq!(pair.challenge, pkce_challenge(&pair.verifier));
        assert_ne!(pair.verifier, PkcePair::new().verifier);
        assert_eq!(generate_state().len(), 43);
    }

    #[test]
    fn authorization_url_carries_the_challenge_and_s256() {
        let url = authorization_url(
            "https://idp.example/authorize",
            "client 1",
            "http://127.0.0.1:1234/callback",
            "read write",
            "st ate",
            "chal-lenge_1",
        );
        assert_eq!(
            url,
            "https://idp.example/authorize?response_type=code&client_id=client%201\
             &redirect_uri=http%3A%2F%2F127.0.0.1%3A1234%2Fcallback&scope=read%20write\
             &state=st%20ate&code_challenge=chal-lenge_1&code_challenge_method=S256"
        );
    }

    #[test]
    fn authorization_url_extends_an_existing_query_and_omits_empty_params() {
        let url = authorization_url(
            "https://idp.example/authorize?prompt=consent",
            "cid",
            "http://127.0.0.1/callback",
            "",
            "",
            "abc",
        );
        assert!(
            url.starts_with("https://idp.example/authorize?prompt=consent&response_type=code&"),
            "{url}"
        );
        assert!(!url.contains("&scope="), "{url}");
        assert!(!url.contains("&state="), "{url}");
        assert!(url.ends_with("&code_challenge_method=S256"), "{url}");
    }

    #[test]
    fn token_responses_parse_and_store() {
        let response: TokenResponse = serde_json::from_str(
            r#"{"access_token":"atok","refresh_token":"rtok","expires_in":3600,"token_type":"Bearer"}"#,
        )
        .unwrap();
        assert_eq!(response.access_token, "atok");
        assert_eq!(response.refresh_token.as_deref(), Some("rtok"));
        assert_eq!(response.expires_in, Some(3600));

        let bare: TokenResponse = serde_json::from_str(r#"{"access_token":"atok"}"#).unwrap();
        assert_eq!(bare.refresh_token, None);
        assert_eq!(bare.expires_in, None);

        let stored = response.stored_token();
        assert_eq!(stored.access_token, "atok");
        assert_eq!(stored.refresh_token.as_deref(), Some("rtok"));
        assert!(!stored.is_expired(Duration::ZERO));
    }

    #[test]
    fn expires_at_is_now_plus_expires_in_and_unknown_stays_unknown() {
        assert_eq!(
            expires_at_epoch_seconds(Some(3600), 1_700_000_000),
            Some(1_700_003_600)
        );
        assert_eq!(
            expires_at_epoch_seconds(Some(0), 1_700_000_000),
            Some(1_700_000_000)
        );
        assert_eq!(expires_at_epoch_seconds(None, 1_700_000_000), None);
        assert_eq!(
            expires_at_epoch_seconds(Some(u64::MAX), 1_700_000_000),
            Some(u64::MAX)
        );
    }

    #[test]
    fn refresh_is_due_when_missing_or_expired_only() {
        let now = 1_700_000_000;
        assert!(refresh_due(true, None, now), "an empty access token is due");
        assert!(refresh_due(true, Some(now + 3600), now));
        assert!(refresh_due(false, Some(now), now), "expiry reached");
        assert!(refresh_due(false, Some(now - 1), now), "expiry passed");
        assert!(!refresh_due(false, Some(now + 3600), now));
        assert!(
            !refresh_due(false, None, now),
            "unknown expiry is never due"
        );
    }

    #[test]
    fn expiry_honours_the_margin_and_unknown_never_expires() {
        let mut store = InMemoryTokenStore::new();
        store.put(
            "https://idp/token",
            "cid",
            StoredToken::new("atok".into(), None, Some(3600)),
        );
        let token = store.get("https://idp/token", "cid").unwrap();
        assert!(!token.is_expired(Duration::ZERO));
        assert!(token.is_expired(Duration::from_secs(7200)));

        let mut expiring = token.clone();
        expiring.expires_at_ms = Some(now_millis() + 10_000);
        assert!(!expiring.is_expired(Duration::ZERO));
        assert!(expiring.is_expired(Duration::from_secs(60)));

        let unknown = StoredToken::new("atok".into(), None, None);
        assert!(!unknown.is_expired(Duration::from_secs(3_600_000)));

        assert_eq!(store.get("https://idp/token", "other"), None);
        assert_eq!(store.get("https://other/token", "cid"), None);
        assert!(store.remove("https://idp/token", "cid").is_some());
        assert_eq!(store.get("https://idp/token", "cid"), None);
    }

    #[test]
    fn device_authorization_parses_with_rfc_defaults() {
        let full: DeviceAuthorization = serde_json::from_str(
            r#"{"device_code":"dc","user_code":"WDJB-MJHT","verification_uri":"https://idp/device","verification_uri_complete":"https://idp/device?user_code=WDJB-MJHT","expires_in":1800,"interval":5}"#,
        )
        .unwrap();
        assert_eq!(full.user_code, "WDJB-MJHT");
        assert_eq!(
            full.verification_link(),
            "https://idp/device?user_code=WDJB-MJHT"
        );
        assert_eq!(full.poll_interval(), Duration::from_secs(5));

        let bare: DeviceAuthorization = serde_json::from_str(
            r#"{"device_code":"dc","user_code":"ABCD","verification_uri":"https://idp/device","expires_in":600}"#,
        )
        .unwrap();
        assert_eq!(bare.interval, 5, "RFC 8628 default interval");
        assert_eq!(bare.verification_link(), "https://idp/device");

        let mut zero = bare.clone();
        zero.interval = 0;
        assert_eq!(zero.poll_interval(), Duration::from_secs(1));
        zero.interval = 3600;
        assert_eq!(zero.poll_interval(), Duration::from_secs(60));
    }

    #[test]
    fn oauth_errors_parse_and_format_without_the_raw_body() {
        let err = OAuthError::parse(
            r#"{"error":"invalid_grant","error_description":"refresh token revoked"}"#,
        )
        .unwrap();
        assert!(err.is("invalid_grant"));
        assert_eq!(err.to_string(), "invalid_grant: refresh token revoked");

        let bare = OAuthError::parse(r#"{"error":"access_denied"}"#).unwrap();
        assert_eq!(bare.to_string(), "access_denied");
        assert_eq!(OAuthError::parse("<html>nope</html>"), None);
        assert_eq!(OAuthError::parse(r#"{"error":""}"#), None);
        assert_eq!(OAuthError::parse(""), None);
    }

    #[test]
    fn device_poll_classification_and_slow_down() {
        let err = |code: &str| OAuthError {
            error: code.to_owned(),
            error_description: None,
        };
        assert_eq!(
            classify_device_poll(err("authorization_pending")),
            DevicePoll::Pending
        );
        assert_eq!(classify_device_poll(err("slow_down")), DevicePoll::SlowDown);
        assert!(matches!(
            classify_device_poll(err("expired_token")),
            DevicePoll::Failed(_)
        ));
        assert!(matches!(
            classify_device_poll(err("access_denied")),
            DevicePoll::Failed(_)
        ));
        assert_eq!(
            slowed_interval(Duration::from_secs(5)),
            Duration::from_secs(10)
        );
        assert_eq!(
            slowed_interval(Duration::from_secs(119)),
            Duration::from_secs(120)
        );
        assert!(is_interactive_grant(""));
        assert!(is_interactive_grant("device_code"));
        assert!(!is_interactive_grant("client_credentials"));
    }
}
