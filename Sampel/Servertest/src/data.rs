//! Loads every fixture/response the test server serves from `data/responses.json`.
//!
//! Edit the JSON file while the server is stopped and restart it — no rebuild
//! needed. If the file is missing or invalid the server falls back to built-in
//! defaults so it is still usable.

use std::{
    collections::{BTreeMap, HashMap},
    ops::Deref,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use axum::http::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Shared application state: the JSON config plus in-memory test state
/// (CRUD items and OAuth2 tokens). `Deref` lets handlers keep using
/// `data.limits`, `data.responses`, etc. as before.
#[derive(Debug)]
pub struct AppState {
    pub config: Data,
    pub runtime: Mutex<RuntimeState>,
}

impl Deref for AppState {
    type Target = Data;

    fn deref(&self) -> &Self::Target {
        &self.config
    }
}

pub type Shared = Arc<AppState>;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Data {
    /// Shown at `GET /` together with the generated endpoint list.
    pub info: Value,
    pub limits: Limits,
    pub responses: Responses,
    pub headers: HeadersData,
    pub redirects: Redirects,
    pub auth: AuthData,
    pub websocket: WsData,
    pub sse: SseData,
    pub stream: StreamData,
    pub status: StatusData,
    /// Shapes and templates of the original `test-server` endpoints.
    pub compat: CompatData,
    pub auth_demo: AuthDemoData,
    pub oauth: OAuthData,
    pub items: ItemsData,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub max_body_bytes: usize,
    pub max_delay_ms: u64,
    pub max_large_bytes: usize,
    pub max_chunks: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_body_bytes: 16 * 1024 * 1024,
            max_delay_ms: 300_000,
            max_large_bytes: 10 * 1024 * 1024,
            max_chunks: 1000,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Responses {
    pub json: ResponseSpec,
    pub text: ResponseSpec,
    pub html: ResponseSpec,
    pub xml: ResponseSpec,
    pub unicode: ResponseSpec,
    pub binary: ResponseSpec,
    pub empty: ResponseSpec,
    pub invalid_json: ResponseSpec,
}

/// One canned response. `body` is any JSON value (sent as JSON), `body_text`
/// is sent verbatim, and `body_bytes` is sent as raw bytes (array of u8).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ResponseSpec {
    pub status: Option<u16>,
    pub content_type: Option<String>,
    pub body: Option<Value>,
    pub body_text: Option<String>,
    pub body_bytes: Option<Vec<u8>>,
    pub headers: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HeadersData {
    pub headers: BTreeMap<String, Value>,
    pub cookies: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Redirects {
    pub code: u16,
    pub location: String,
    pub body: String,
}

impl Default for Redirects {
    fn default() -> Self {
        Self {
            code: 302,
            location: "/echo".into(),
            body: "redirecting".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AuthData {
    pub bearer: AuthSpec,
    pub basic: AuthSpec,
    pub apikey: AuthSpec,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AuthSpec {
    pub header: Option<String>,
    pub prefix: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WsData {
    pub greeting: Value,
    pub messages: Vec<Value>,
    pub message_delay_ms: u64,
    pub close_code: u16,
    pub close_reason: String,
    pub ping_interval_ms: u64,
    pub ping_payload: String,
    pub echo_label: String,
}

impl Default for WsData {
    fn default() -> Self {
        Self {
            greeting: Value::Null,
            messages: Vec::new(),
            message_delay_ms: 100,
            close_code: 1000,
            close_reason: "done".into(),
            ping_interval_ms: 1000,
            ping_payload: "ping".into(),
            echo_label: "echo".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SseData {
    pub events: Vec<SseEvent>,
    pub interval_ms: u64,
    pub infinite_interval_ms: u64,
    pub infinite_template: String,
}

impl Default for SseData {
    fn default() -> Self {
        Self {
            events: Vec::new(),
            interval_ms: 200,
            infinite_interval_ms: 1000,
            infinite_template: "tick {index}".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SseEvent {
    pub id: Option<String>,
    pub event: Option<String>,
    pub data: Value,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct StreamData {
    pub chunk_template: String,
    pub max_delay_ms: u64,
}

impl Default for StreamData {
    fn default() -> Self {
        Self {
            chunk_template: "chunk {index}/{total}".into(),
            max_delay_ms: 10_000,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct StatusData {
    pub default_code: u16,
    pub message_template: String,
    pub echo_body: bool,
}

impl Default for StatusData {
    fn default() -> Self {
        Self {
            default_code: 200,
            message_template: "status {code}".into(),
            echo_body: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct CompatData {
    pub hello_template: String,
    pub default_name: String,
    pub echo_null_empty_body: bool,
    pub ws_welcome: Value,
    pub ws_echo_key: String,
    pub ws_ping_reply: String,
    pub events_ready: Value,
    pub events_tick_template: String,
    pub events_interval_ms: u64,
    pub status_body_template: String,
    pub delay_default_ms: u64,
    pub delay_max_ms: u64,
    pub large_default_bytes: usize,
    pub large_max_bytes: usize,
    pub redirect_default_code: u16,
    pub redirect_default_to: String,
    pub gzip_body: Value,
}

impl Default for CompatData {
    fn default() -> Self {
        Self {
            hello_template: "Hello, {name}!".into(),
            default_name: "world".into(),
            echo_null_empty_body: true,
            ws_welcome: json!({"event": "welcome", "service": "nyawit-test-api"}),
            ws_echo_key: "echo".into(),
            ws_ping_reply: "pong".into(),
            events_ready: json!({"service": "nyawit-test-api"}),
            events_tick_template: "{\"n\":{n},\"at\":\"{at}\"}".into(),
            events_interval_ms: 1000,
            status_body_template: "status {code}".into(),
            delay_default_ms: 0,
            delay_max_ms: 30_000,
            large_default_bytes: 100_000,
            large_max_bytes: 5_000_000,
            redirect_default_code: 307,
            redirect_default_to: "/api/hello".into(),
            gzip_body: json!({"gzipped": true}),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AuthDemoData {
    pub static_bearer: String,
    pub valid_api_key: String,
    pub basic_user: String,
    pub basic_pass: String,
    pub unauthorized_bearer: String,
    pub unauthorized_me: String,
    pub unauthorized_basic: String,
    pub unauthorized_apikey: String,
}

impl Default for AuthDemoData {
    fn default() -> Self {
        Self {
            static_bearer: "test-token-123".into(),
            valid_api_key: "secret-key".into(),
            basic_user: "tester".into(),
            basic_pass: "testpass".into(),
            unauthorized_bearer: "send Authorization: Bearer <token>".into(),
            unauthorized_me: "OAuth2 access token missing or expired".into(),
            unauthorized_basic: "expected Basic tester:testpass".into(),
            unauthorized_apikey: "send ?api_key=secret-key or X-Api-Key: secret-key".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct OAuthData {
    pub code_prefix: String,
    pub access_prefix: String,
    pub refresh_prefix: String,
    pub code_ttl_ms: u64,
    pub access_ttl_ms: u64,
    pub require_pkce: bool,
}

impl Default for OAuthData {
    fn default() -> Self {
        Self {
            code_prefix: "code".into(),
            access_prefix: "access".into(),
            refresh_prefix: "refresh".into(),
            code_ttl_ms: 300_000,
            access_ttl_ms: 900_000,
            require_pkce: true,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ItemsData {
    pub initial: Vec<ItemSeed>,
    pub max_limit: usize,
    pub default_limit: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ItemSeed {
    pub name: String,
    pub price: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: u64,
    pub name: String,
    pub price: f64,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct OAuthCode {
    pub client_id: String,
    pub redirect_uri: String,
    pub scope: String,
    pub challenge: String,
    pub expires_at: u128,
}

#[derive(Debug, Clone)]
pub struct AccessToken {
    pub client_id: String,
    pub scope: String,
    pub expires_at: u128,
}

#[derive(Debug, Clone)]
pub struct RefreshToken {
    pub client_id: String,
    pub scope: String,
}

#[derive(Debug, Default)]
pub struct RuntimeState {
    pub items: BTreeMap<u64, Item>,
    pub next_item_id: u64,
    pub codes: HashMap<String, OAuthCode>,
    pub access_tokens: HashMap<String, AccessToken>,
    pub refresh_tokens: HashMap<String, RefreshToken>,
}

static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default()
}

/// A short, unique-enough token for test purposes.
pub fn token(prefix: &str) -> String {
    let counter = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}_{:x}{:08x}", now_millis(), counter)
}

pub fn runtime_from(config: &Data) -> RuntimeState {
    let mut runtime = RuntimeState {
        next_item_id: 1,
        ..RuntimeState::default()
    };
    for seed in &config.items.initial {
        if seed.name.trim().is_empty() {
            continue;
        }
        let item = Item {
            id: runtime.next_item_id,
            name: seed.name.clone(),
            price: seed.price,
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        runtime.next_item_id += 1;
        runtime.items.insert(item.id, item);
    }
    runtime
}

impl Data {
    /// Load order: `SERVERTEST_DATA` env var, `data/responses.json` in the
    /// current directory, then the copy next to `Cargo.toml`.
    pub fn load() -> Self {
        let mut paths = Vec::new();
        if let Ok(p) = std::env::var("SERVERTEST_DATA") {
            paths.push(PathBuf::from(p));
        }
        paths.push(PathBuf::from("data/responses.json"));
        paths.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/responses.json"));

        for path in paths {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            match serde_json::from_str::<Data>(&text) {
                Ok(data) => {
                    println!("Test data loaded from {}", path.display());
                    return data;
                }
                Err(e) => eprintln!("Invalid test data in {}: {e}", path.display()),
            }
        }

        eprintln!("No test data file found; using built-in defaults");
        Data::default()
    }
}

/// Lock the in-memory test state. A poisoned lock is recovered instead of
/// taking down the whole test server.
pub fn lock(state: &Shared) -> MutexGuard<'_, RuntimeState> {
    state
        .runtime
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Append every value of a JSON string/array/number under `name` as a header.
pub fn apply_headers(headers: &mut HeaderMap, entries: &BTreeMap<String, Value>) {
    for (name, value) in entries {
        let values: Vec<String> = match value {
            Value::String(s) => vec![s.clone()],
            Value::Number(n) => vec![n.to_string()],
            Value::Array(items) => items
                .iter()
                .filter_map(|item| match item {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let Ok(header_name) = HeaderName::from_bytes(name.as_bytes()) else {
            continue;
        };
        for value in values {
            if let Ok(header_value) = HeaderValue::from_str(&value) {
                headers.append(header_name.clone(), header_value);
            }
        }
    }
}

/// Convert a JSON value into a plain text value for SSE `data:` lines.
pub fn text_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        _ => value.to_string(),
    }
}

/// Replace `{index}` and `{total}` placeholders in a template.
pub fn fill_template(template: &str, index: usize, total: usize) -> String {
    template
        .replace("{index}", &index.to_string())
        .replace("{total}", &total.to_string())
}
