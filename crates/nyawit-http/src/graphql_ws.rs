//! GraphQL subscriptions over WebSocket: the modern `graphql-ws` protocol
//! (subprotocol `graphql-transport-ws`) and the legacy Apollo
//! `subscriptions-transport-ws` protocol (subprotocol `graphql-ws`), which
//! differ in message names but share the connection-init/ack handshake.
//!
//! [`run`] drives one subscription until the server completes it, a fatal
//! error ends it, reconnect attempts run out, or the caller cancels.
//! A dropped socket is retried with exponential backoff (1 s doubling to
//! 30 s, [`MAX_RECONNECTS`] consecutive attempts, reset once a session
//! was acked and lived a while, with a hard total ceiling), so a
//! server restart mid-subscription resumes the feed instead of killing it.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};
use tokio_util::sync::CancellationToken;

/// Reconnect attempts after a dropped socket before giving up. With the
/// backoff below that spans roughly three and a half minutes of outage.
pub const MAX_RECONNECTS: u32 = 10;
/// How long the server may take to ack `connection_init`.
const ACK_TIMEOUT: Duration = Duration::from_secs(10);
/// The operation id this client always uses: one subscription per socket.
const OPERATION_ID: &str = "1";

/// Which GraphQL-over-WebSocket dialect to speak.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GqlProtocol {
    /// `graphql-ws` (enisdenjo): `subscribe`/`next`, subprotocol
    /// `graphql-transport-ws`. What current servers speak.
    #[default]
    GraphqlWs,
    /// Apollo's deprecated `subscriptions-transport-ws`: `start`/`data`,
    /// subprotocol `graphql-ws`. Still what older servers require.
    Legacy,
}

impl GqlProtocol {
    /// The `Sec-WebSocket-Protocol` value offered in the handshake.
    pub fn subprotocol(self) -> &'static str {
        match self {
            GqlProtocol::GraphqlWs => "graphql-transport-ws",
            GqlProtocol::Legacy => "graphql-ws",
        }
    }

    /// Short label for the UI toggle.
    pub fn label(self) -> &'static str {
        match self {
            GqlProtocol::GraphqlWs => "graphql-ws",
            GqlProtocol::Legacy => "legacy",
        }
    }
}

/// Everything one subscription needs, captured when it starts so later
/// edits cannot retarget a live feed. `url` is already `ws://`/`wss://`
/// (see [`ws_url`]); `headers` ride the handshake, and an `Authorization`
/// header among them is also sent in the `connection_init` payload, where
/// many GraphQL servers actually look for it.
#[derive(Debug, Clone)]
pub struct GqlSubscriptionSpec {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub protocol: GqlProtocol,
    pub query: String,
    pub variables: Option<Value>,
    pub operation_name: Option<String>,
}

/// Something that happened on a subscription, in order. `Closed` is always
/// last; `reason` is `None` for a clean end (server `complete`, or the
/// caller cancelling).
#[derive(Debug, Clone)]
pub enum GqlEvent {
    /// Handshake acked and the subscription sent; payloads may follow.
    Connected,
    /// One execution result (`next`/`data` payload), as parsed JSON.
    Next(Value),
    /// The operation errored (`error` payload); the server ends it here.
    OperationError(Value),
    /// The server completed the operation normally.
    Complete,
    /// The socket dropped and a reconnect is scheduled.
    Reconnecting {
        attempt: u32,
        delay: Duration,
        reason: String,
    },
    /// The subscription is over for good.
    Closed { reason: Option<String> },
}

/// The WebSocket URL for a GraphQL endpoint URL: `http://` becomes
/// `ws://`, `https://` becomes `wss://` (case-insensitively, path kept
/// verbatim); a `ws://`/`wss://` URL passes through unchanged.
pub fn ws_url(url: &str) -> String {
    let trimmed = url.trim();
    let starts = |scheme: &str| {
        trimmed
            .get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
    };
    if starts("https://") {
        format!("wss://{}", &trimmed["https://".len()..])
    } else if starts("http://") {
        format!("ws://{}", &trimmed["http://".len()..])
    } else {
        trimmed.to_owned()
    }
}

/// The subscription operation a document declares: its name when it has
/// one, `Some(None)` for an anonymous `subscription { … }`, and `None`
/// when the document declares no subscription at all. Comments, strings
/// and nested selection sets are skipped, so a field merely *named*
/// `subscription` inside a query does not count.
pub fn subscription_operation(document: &str) -> Option<Option<String>> {
    let bytes = document.as_bytes();
    let mut i = 0;
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                i = skip_string(document, i);
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b if depth == 0 && (b.is_ascii_alphabetic() || b == b'_') => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if &document[start..i] == "subscription" {
                    return Some(operation_name(document, i));
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// The name after an operation keyword, when the next token is one (not
/// `(` variables, `@` directives or the `{` selection set).
fn operation_name(document: &str, mut i: usize) -> Option<String> {
    let bytes = document.as_bytes();
    loop {
        match bytes.get(i) {
            Some(b'#') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            Some(b) if b.is_ascii_whitespace() || *b == b',' => i += 1,
            _ => break,
        }
    }
    let start = i;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    (i > start).then(|| document[start..i].to_owned())
}

/// Index just past the string starting at `i` (block strings included).
fn skip_string(document: &str, mut i: usize) -> usize {
    let bytes = document.as_bytes();
    if document[i..].starts_with("\"\"\"") {
        i += 3;
        while i < bytes.len() && !document[i..].starts_with("\"\"\"") {
            i += if document[i..].starts_with("\\\"\"\"") {
                4
            } else {
                1
            };
        }
        return (i + 3).min(bytes.len());
    }
    i += 1;
    while i < bytes.len() && bytes[i] != b'"' {
        i += if bytes[i] == b'\\' { 2 } else { 1 };
    }
    (i + 1).min(bytes.len())
}

/// Backoff before reconnect `attempt` (1-based): 1 s, 2 s, 4 s, … 30 s.
pub fn reconnect_delay(attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(5);
    Duration::from_secs((1u64 << shift).min(30))
}

/// Drives `spec` to its end, reporting [`GqlEvent`]s. Returns after the
/// final `Closed` event (or when the listener goes away). Cancelling
/// `cancel` sends the protocol's stop message and closes the socket.
pub async fn run(
    spec: GqlSubscriptionSpec,
    cancel: CancellationToken,
    events: mpsc::Sender<GqlEvent>,
) {
    let mut attempt = 0u32;
    let mut total_reconnects = 0u32;
    loop {
        let session_started = std::time::Instant::now();
        match session(&spec, &cancel, &events).await {
            SessionEnd::Complete => {
                let _ = events.send(GqlEvent::Complete).await;
                let _ = events.send(GqlEvent::Closed { reason: None }).await;
                return;
            }
            SessionEnd::Cancelled => {
                let _ = events.send(GqlEvent::Closed { reason: None }).await;
                return;
            }
            SessionEnd::Fatal(reason) => {
                let _ = events
                    .send(GqlEvent::Closed {
                        reason: Some(reason),
                    })
                    .await;
                return;
            }
            SessionEnd::Dropped { reason, acked } => {
                if nyawit_core::retry::RetryPolicy::progress_resets_budget(
                    acked,
                    session_started.elapsed(),
                ) {
                    attempt = 0;
                }
                attempt += 1;
                total_reconnects += 1;
                if attempt > MAX_RECONNECTS
                    || total_reconnects
                        > nyawit_core::retry::RetryPolicy::MAX_TOTAL_RECONNECTS
                {
                    let _ = events
                        .send(GqlEvent::Closed {
                            reason: Some(format!(
                                "{reason} (gave up after {MAX_RECONNECTS} reconnects)"
                            )),
                        })
                        .await;
                    return;
                }
                let delay = reconnect_delay(attempt);
                if events
                    .send(GqlEvent::Reconnecting {
                        attempt,
                        delay,
                        reason,
                    })
                    .await
                    .is_err()
                {
                    return;
                }
                tokio::select! {
                    () = cancel.cancelled() => {
                        let _ = events.send(GqlEvent::Closed { reason: None }).await;
                        return;
                    }
                    () = tokio::time::sleep(delay) => {}
                }
            }
        }
    }
}

/// How one socket session ended.
enum SessionEnd {
    Complete,
    Cancelled,
    /// Retrying cannot help (auth refused, bad request, operation error
    /// already reported, …).
    Fatal(String),
    /// The transport dropped; worth a reconnect. `acked` says the
    /// session got as far as subscribing, which resets the backoff.
    Dropped {
        reason: String,
        acked: bool,
    },
}

fn dropped(reason: String) -> SessionEnd {
    SessionEnd::Dropped {
        reason,
        acked: false,
    }
}

/// One connection: handshake, `connection_init`, ack, subscribe, then
/// payloads until complete/error/drop/cancel.
#[allow(clippy::too_many_lines)] // one connection's whole life, in wire order
async fn session(
    spec: &GqlSubscriptionSpec,
    cancel: &CancellationToken,
    events: &mpsc::Sender<GqlEvent>,
) -> SessionEnd {
    crate::websocket::ensure_crypto_provider();
    let request = match handshake_request(spec) {
        Ok(request) => request,
        Err(reason) => return SessionEnd::Fatal(reason),
    };
    let connect = connect_async(request);
    let (mut socket, _) = tokio::select! {
        () = cancel.cancelled() => return SessionEnd::Cancelled,
        result = connect => match result {
            Ok(pair) => pair,
            Err(error) => return classify_connect_error(&error),
        },
    };

    if socket
        .send(WsMessage::Text(connection_init(spec).into()))
        .await
        .is_err()
    {
        return dropped("socket closed during connection_init".to_owned());
    }

    // Wait for the ack; servers may ping or (legacy) send ka meanwhile.
    let ack_deadline = tokio::time::sleep(ACK_TIMEOUT);
    tokio::pin!(ack_deadline);
    loop {
        tokio::select! {
            () = cancel.cancelled() => {
                close(&mut socket).await;
                return SessionEnd::Cancelled;
            }
            () = &mut ack_deadline => {
                close(&mut socket).await;
                return dropped("server did not ack connection_init in time".to_owned());
            }
            frame = socket.next() => match frame {
                Some(Ok(WsMessage::Text(text))) => match parse_server_message(spec.protocol, &text) {
                    ServerMessage::Ack => break,
                    ServerMessage::Ping(payload) => {
                        let _ = socket.send(WsMessage::Text(pong(&payload).into())).await;
                    }
                    ServerMessage::ConnectionError(payload) => {
                        return SessionEnd::Fatal(format!(
                            "server refused the connection: {}",
                            compact(&payload)
                        ));
                    }
                    ServerMessage::Other => {}
                    ServerMessage::Next(_) | ServerMessage::OperationError(_)
                    | ServerMessage::Complete => {
                        return SessionEnd::Fatal(
                            "server sent operation data before connection_ack".to_owned(),
                        );
                    }
                },
                Some(Ok(WsMessage::Close(frame))) => return close_end(frame.as_ref(), false),
                Some(Ok(_)) => {}
                Some(Err(error)) => return dropped(error.to_string()),
                None => return dropped("socket closed before connection_ack".to_owned()),
            }
        }
    }

    if socket
        .send(WsMessage::Text(subscribe(spec).into()))
        .await
        .is_err()
    {
        return dropped("socket closed while subscribing".to_owned());
    }
    if events.send(GqlEvent::Connected).await.is_err() {
        close(&mut socket).await;
        return SessionEnd::Cancelled;
    }

    loop {
        tokio::select! {
            () = cancel.cancelled() => {
                let _ = socket.send(WsMessage::Text(stop(spec.protocol).into())).await;
                close(&mut socket).await;
                return SessionEnd::Cancelled;
            }
            frame = socket.next() => match frame {
                Some(Ok(WsMessage::Text(text))) => match parse_server_message(spec.protocol, &text) {
                    ServerMessage::Next(payload) => {
                        if events.send(GqlEvent::Next(payload)).await.is_err() {
                            close(&mut socket).await;
                            return SessionEnd::Cancelled;
                        }
                    }
                    ServerMessage::OperationError(payload) => {
                        let _ = events.send(GqlEvent::OperationError(payload)).await;
                        close(&mut socket).await;
                        return SessionEnd::Fatal("the operation errored".to_owned());
                    }
                    ServerMessage::Complete => {
                        close(&mut socket).await;
                        return SessionEnd::Complete;
                    }
                    ServerMessage::Ping(payload) => {
                        let _ = socket.send(WsMessage::Text(pong(&payload).into())).await;
                    }
                    ServerMessage::ConnectionError(payload) => {
                        return SessionEnd::Fatal(format!(
                            "server refused the connection: {}",
                            compact(&payload)
                        ));
                    }
                    ServerMessage::Ack | ServerMessage::Other => {}
                },
                Some(Ok(WsMessage::Close(frame))) => return close_end(frame.as_ref(), true),
                Some(Ok(_)) => {}
                Some(Err(error)) => return SessionEnd::Dropped { reason: error.to_string(), acked: true },
                None => return SessionEnd::Dropped {
                    reason: "socket closed by the server".to_owned(),
                    acked: true,
                },
            }
        }
    }
}

/// A server close frame: `graphql-ws` 44xx codes (4400 bad request, 4401
/// unauthorized, 4403 forbidden, 4429 too many inits, …) mean retrying
/// the same subscription cannot succeed; anything else may be a restart.
fn close_end(
    frame: Option<&tokio_tungstenite::tungstenite::protocol::CloseFrame>,
    acked: bool,
) -> SessionEnd {
    match frame {
        Some(frame) if (4400..4500).contains(&u16::from(frame.code)) => SessionEnd::Fatal(format!(
            "server closed the socket ({}): {}",
            frame.code, frame.reason
        )),
        Some(frame) => SessionEnd::Dropped {
            reason: format!(
                "server closed the socket ({}): {}",
                frame.code, frame.reason
            ),
            acked,
        },
        None => SessionEnd::Dropped {
            reason: "server closed the socket".to_owned(),
            acked,
        },
    }
}

/// Handshake failures: an HTTP refusal (401/403/404…) will not heal by
/// retrying; a refused/reset connection might.
fn classify_connect_error(error: &WsError) -> SessionEnd {
    match error {
        WsError::Http(response) => SessionEnd::Fatal(format!(
            "server refused the WebSocket handshake: HTTP {}",
            response.status()
        )),
        WsError::Url(_) | WsError::HttpFormat(_) => SessionEnd::Fatal(error.to_string()),
        _ => dropped(error.to_string()),
    }
}

async fn close<S>(socket: &mut S)
where
    S: futures_util::Sink<WsMessage> + Unpin,
{
    let _ = socket.send(WsMessage::Close(None)).await;
    let _ = socket.close().await;
}

/// The upgrade request: subprotocol plus the captured headers. A header
/// row that cannot be encoded is skipped, like the SSE path skips it.
fn handshake_request(
    spec: &GqlSubscriptionSpec,
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, String> {
    let mut request = spec
        .url
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let headers = request.headers_mut();
    headers.insert(
        "sec-websocket-protocol",
        spec.protocol
            .subprotocol()
            .parse()
            .map_err(|_| "bad subprotocol".to_owned())?,
    );
    for (name, value) in &spec.headers {
        if let (Ok(name), Ok(value)) = (
            tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes()),
            tokio_tungstenite::tungstenite::http::HeaderValue::from_str(value),
        ) {
            headers.insert(name, value);
        }
    }
    Ok(request)
}

/// `connection_init`, carrying the `Authorization` header (when one was
/// captured) as connection params — the place most GraphQL WS servers
/// authenticate, since browsers cannot set handshake headers.
fn connection_init(spec: &GqlSubscriptionSpec) -> String {
    let auth = spec
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .map(|(_, value)| value.clone());
    match auth {
        Some(token) => json!({
            "type": "connection_init",
            "payload": { "Authorization": token },
        })
        .to_string(),
        None => json!({ "type": "connection_init" }).to_string(),
    }
}

/// The subscribe/start message for the operation.
fn subscribe(spec: &GqlSubscriptionSpec) -> String {
    let mut payload = serde_json::Map::new();
    payload.insert("query".to_owned(), Value::String(spec.query.clone()));
    if let Some(variables) = &spec.variables {
        payload.insert("variables".to_owned(), variables.clone());
    }
    if let Some(name) = &spec.operation_name {
        payload.insert("operationName".to_owned(), Value::String(name.clone()));
    }
    let kind = match spec.protocol {
        GqlProtocol::GraphqlWs => "subscribe",
        GqlProtocol::Legacy => "start",
    };
    json!({ "id": OPERATION_ID, "type": kind, "payload": payload }).to_string()
}

/// The stop message for the operation (complete/stop by dialect).
fn stop(protocol: GqlProtocol) -> String {
    let kind = match protocol {
        GqlProtocol::GraphqlWs => "complete",
        GqlProtocol::Legacy => "stop",
    };
    json!({ "id": OPERATION_ID, "type": kind }).to_string()
}

/// `pong`, echoing the ping payload as the spec asks.
fn pong(payload: &Value) -> String {
    if payload.is_null() {
        json!({ "type": "pong" }).to_string()
    } else {
        json!({ "type": "pong", "payload": payload }).to_string()
    }
}

/// One parsed server message, dialect differences already folded away.
enum ServerMessage {
    Ack,
    Next(Value),
    OperationError(Value),
    Complete,
    Ping(Value),
    ConnectionError(Value),
    /// Keep-alives and anything unrecognised: ignored, never fatal — a
    /// server adding a message type must not kill the feed.
    Other,
}

fn parse_server_message(protocol: GqlProtocol, text: &str) -> ServerMessage {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return ServerMessage::Other;
    };
    let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
    // Messages for another operation id are not ours; both dialects echo
    // the id on operation-scoped messages.
    let ours = value
        .get("id")
        .and_then(Value::as_str)
        .is_none_or(|id| id == OPERATION_ID);
    let payload = value.get("payload").cloned().unwrap_or(Value::Null);
    match (protocol, kind) {
        (_, "connection_ack") => ServerMessage::Ack,
        (GqlProtocol::GraphqlWs, "next") if ours => ServerMessage::Next(payload),
        (GqlProtocol::Legacy, "data") if ours => ServerMessage::Next(payload),
        (_, "error") if ours => ServerMessage::OperationError(payload),
        (_, "complete") if ours => ServerMessage::Complete,
        (GqlProtocol::GraphqlWs, "ping") => ServerMessage::Ping(payload),
        (GqlProtocol::Legacy, "connection_error") => ServerMessage::ConnectionError(payload),
        _ => ServerMessage::Other,
    }
}

/// A payload as one compact line for an error reason.
fn compact(payload: &Value) -> String {
    match payload {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_urls_become_ws_urls() {
        assert_eq!(ws_url("http://x.test/graphql"), "ws://x.test/graphql");
        assert_eq!(ws_url("HTTPS://x.test/graphql"), "wss://x.test/graphql");
        assert_eq!(ws_url(" ws://x.test/graphql "), "ws://x.test/graphql");
        assert_eq!(ws_url("wss://x.test/graphql"), "wss://x.test/graphql");
    }

    #[test]
    fn subscription_operations_are_found_and_named() {
        assert_eq!(subscription_operation("subscription { tick }"), Some(None));
        assert_eq!(
            subscription_operation("subscription OnTick($id: ID!) { tick(id: $id) }"),
            Some(Some("OnTick".to_owned()))
        );
        assert_eq!(
            subscription_operation("query { me } subscription Feed { tick }"),
            Some(Some("Feed".to_owned()))
        );
        assert_eq!(subscription_operation("query { subscription }"), None);
        assert_eq!(subscription_operation("{ me }"), None);
        assert_eq!(
            subscription_operation("# subscription { fake }\nquery { me }"),
            None
        );
        assert_eq!(
            subscription_operation("query { f(arg: \"subscription { x }\") }"),
            None
        );
        assert_eq!(
            subscription_operation("fragment F on T { a } subscription { ...F }"),
            Some(None)
        );
    }

    #[test]
    fn backoff_doubles_to_a_cap() {
        assert_eq!(reconnect_delay(1), Duration::from_secs(1));
        assert_eq!(reconnect_delay(2), Duration::from_secs(2));
        assert_eq!(reconnect_delay(5), Duration::from_secs(16));
        assert_eq!(reconnect_delay(6), Duration::from_secs(30));
        assert_eq!(reconnect_delay(20), Duration::from_secs(30));
    }

    #[test]
    fn dialect_message_names() {
        let spec = |protocol| GqlSubscriptionSpec {
            url: "ws://x.test/graphql".into(),
            headers: vec![("Authorization".into(), "Bearer t".into())],
            protocol,
            query: "subscription { tick }".into(),
            variables: Some(json!({ "id": 1 })),
            operation_name: None,
        };
        let modern: Value =
            serde_json::from_str(&subscribe(&spec(GqlProtocol::GraphqlWs))).unwrap();
        assert_eq!(modern["type"], "subscribe");
        assert_eq!(modern["payload"]["variables"]["id"], 1);
        let legacy: Value = serde_json::from_str(&subscribe(&spec(GqlProtocol::Legacy))).unwrap();
        assert_eq!(legacy["type"], "start");
        let init: Value =
            serde_json::from_str(&connection_init(&spec(GqlProtocol::GraphqlWs))).unwrap();
        assert_eq!(init["payload"]["Authorization"], "Bearer t");
        assert!(matches!(
            parse_server_message(
                GqlProtocol::GraphqlWs,
                r#"{"id":"1","type":"next","payload":{"data":{}}}"#
            ),
            ServerMessage::Next(_)
        ));
        assert!(matches!(
            parse_server_message(
                GqlProtocol::Legacy,
                r#"{"id":"1","type":"data","payload":{"data":{}}}"#
            ),
            ServerMessage::Next(_)
        ));
        assert!(matches!(
            parse_server_message(
                GqlProtocol::GraphqlWs,
                r#"{"id":"2","type":"next","payload":{}}"#
            ),
            ServerMessage::Other
        ));
        assert!(matches!(
            parse_server_message(GqlProtocol::Legacy, r#"{"type":"ka"}"#),
            ServerMessage::Other
        ));
    }
}
