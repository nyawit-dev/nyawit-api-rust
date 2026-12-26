use super::*;

/// Sub-tab shown inside a WebSocket request view. Serialized into the
/// session snapshot (like `RequestTab`), so a restored tab reopens on
/// the sub-tab it was left on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WsConfigTab {
    #[default]
    Messages,
    Params,
    Headers,
    Auth,
}

/// Runtime state of a tab's WebSocket. Only the configuration the user
/// typed — the unsent `draft` and the active config sub-tab — is
/// persisted with the session snapshot; the feed and the resolved
/// handshake `headers` (which can carry Auth secrets) never are, and a
/// restored tab starts disconnected with an empty feed.
#[derive(Debug, Default)]
pub struct WsState {
    pub url: String,
    /// Resolved handshake headers (enabled headers + Auth), captured at Connect.
    pub headers: Vec<(String, String)>,
    pub active_tab: WsConfigTab,
    pub connected: bool,
    pub connecting: bool,
    /// Why the socket is reconnecting, while it is.
    pub notice: Option<String>,
    /// Number of reconnect attempts performed on the current connection.
    pub reconnect_count: u32,
    pub draft: String,
    pub messages: WsFeed,
    pub outgoing_tx: Option<mpsc::Sender<nyawit_http::websocket::WsOutgoing>>,
    /// Proxy/TLS captured at Connect from Settings + the tab.
    pub network: nyawit_http::websocket::WsNetworkOptions,
    /// Subprotocols to offer, comma-separated as typed.
    pub subprotocols_input: String,
    /// The subprotocol the server selected, once connected.
    pub protocol: Option<String>,
    /// Send the draft as binary (hex) instead of text.
    pub binary_draft: bool,
}

/// Messages a WebSocket feed keeps, the oldest dropped first. Each keeps at
/// most [`PREVIEW_BYTES`] of its text, so a busy socket stays under a few
/// megabytes.
pub const FEED_MESSAGES: usize = 1_000;
/// Text a feed message keeps; past it the message is cut with "…".
const PREVIEW_BYTES: usize = 4 * 1024;
/// Leading bytes of a binary frame shown in hex.
const HEX_PREVIEW_BYTES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsFrame {
    Sent,
    Received,
    Binary,
}

#[derive(Debug, Clone)]
pub struct WsMessage {
    pub text: String,
    pub frame: WsFrame,
    pub timestamp: String,
    /// Queued but not yet written to the socket (sent frames only).
    pub pending: bool,
    /// The write failed; the frame never reached the server.
    pub failed: bool,
}

fn now_timestamp() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

impl WsMessage {
    /// A text frame, cut to the preview length.
    pub fn text(text: &str, frame: WsFrame) -> Self {
        let head = nyawit_core::text::head_capped(text, PREVIEW_BYTES);
        let text = if head.len() < text.len() {
            format!("{head}…")
        } else {
            head.to_owned()
        };
        WsMessage {
            text,
            frame,
            timestamp: now_timestamp(),
            pending: false,
            failed: false,
        }
    }

    /// A binary frame: its size and its first bytes in hex.
    pub fn binary(data: &[u8]) -> Self {
        use std::fmt::Write as _;
        let mut text = format!("binary · {}", nyawit_core::text::human_size(data.len()));
        for (i, byte) in data.iter().take(HEX_PREVIEW_BYTES).enumerate() {
            let _ = write!(text, "{}{byte:02x}", if i == 0 { " · " } else { " " });
        }
        if data.len() > HEX_PREVIEW_BYTES {
            text.push_str(" …");
        }
        WsMessage {
            text,
            frame: WsFrame::Binary,
            timestamp: now_timestamp(),
            pending: false,
            failed: false,
        }
    }
}

/// A socket's messages, newest last, at most [`FEED_MESSAGES`] of them.
#[derive(Debug, Default)]
pub struct WsFeed {
    messages: std::collections::VecDeque<WsMessage>,
    /// Messages ever pushed, so each one has a number that stays its own.
    pushed: u64,
}

impl WsFeed {
    pub fn push(&mut self, message: WsMessage) {
        if self.messages.len() == FEED_MESSAGES {
            self.messages.pop_front();
        }
        self.messages.push_back(message);
        self.pushed += 1;
    }

    /// Settles the oldest pending sent frame: written, or failed.
    /// Frames settle in send order because the queue is FIFO.
    pub fn settle_oldest_pending(&mut self, ok: bool) {
        if let Some(message) = self.messages.iter_mut().find(|m| m.pending) {
            message.pending = false;
            message.failed = !ok;
        }
    }

    pub fn clear(&mut self) {
        self.messages.clear();
        self.messages.shrink_to_fit();
    }

    pub fn len(&self) -> usize {
        self.messages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// The newest `n` messages, oldest first, each with its sequence number.
    pub fn newest(&self, n: usize) -> impl Iterator<Item = (u64, &WsMessage)> {
        let skip = self.messages.len().saturating_sub(n);
        let first = self.pushed - self.messages.len() as u64 + skip as u64;
        (first..).zip(self.messages.iter().skip(skip))
    }
}

/// Where a tab's GraphQL subscription stands. `Idle` also covers "never
/// started"; the feed pane appears once a subscription has run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum GqlSubStatus {
    #[default]
    Idle,
    Connecting,
    Connected,
    /// Socket dropped; reconnect `attempt` is counting down.
    Reconnecting {
        attempt: u32,
    },
    /// The server completed the operation.
    Completed,
    /// Ended abnormally; the reason is shown in the feed header.
    Error(String),
}

/// One line of a GraphQL subscription feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GqlFeedKind {
    /// An execution result payload.
    Next,
    /// An operation error payload.
    Error,
    /// A lifecycle note (connected, reconnecting, stopped, …).
    Info,
}

#[derive(Debug, Clone)]
pub struct GqlFeedEntry {
    pub kind: GqlFeedKind,
    pub text: String,
}

/// Payloads a GraphQL feed keeps, the oldest dropped first — the
/// [`WsFeed`]-shaped cap, each entry preview-capped like a WS frame.
#[derive(Debug, Default)]
pub struct GqlFeed {
    entries: std::collections::VecDeque<GqlFeedEntry>,
    pushed: u64,
}

impl GqlFeed {
    pub fn push(&mut self, kind: GqlFeedKind, text: &str) {
        let head = nyawit_core::text::head_capped(text, PREVIEW_BYTES);
        let text = if head.len() < text.len() {
            format!("{head}…")
        } else {
            head.to_owned()
        };
        if self.entries.len() == FEED_MESSAGES {
            self.entries.pop_front();
        }
        self.entries.push_back(GqlFeedEntry { kind, text });
        self.pushed += 1;
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The newest `n` entries, oldest first, each with its sequence number.
    pub fn newest(&self, n: usize) -> impl Iterator<Item = (u64, &GqlFeedEntry)> {
        let skip = self.entries.len().saturating_sub(n);
        let first = self.pushed - self.entries.len() as u64 + skip as u64;
        (first..).zip(self.entries.iter().skip(skip))
    }
}

/// Runtime state of a tab's GraphQL subscription (the Body tab's
/// Subscribe button). Like [`WsState`] this is never persisted: a
/// restored tab starts idle with an empty feed.
#[derive(Debug, Default)]
pub struct GqlSubState {
    /// The dialect the next Subscribe speaks; the toggle in the GraphQL
    /// pane flips it while idle.
    pub protocol: nyawit_http::graphql_ws::GqlProtocol,
    pub status: GqlSubStatus,
    /// A subscription is live (connecting, connected or reconnecting):
    /// the per-tab subscription exists exactly while this holds.
    pub active: bool,
    pub feed: GqlFeed,
    /// Payloads received on the current/last run.
    pub received: u64,
    /// The captured run inputs (resolved URL, headers, query, variables),
    /// so later edits cannot retarget a live feed.
    pub spec: Option<nyawit_http::graphql_ws::GqlSubscriptionSpec>,
    /// Bumped on every Subscribe; events carry the generation they belong
    /// to so a late event from a previous run cannot land in this one.
    pub generation: u64,
    /// Cancels the run when the user stops it (prompt stop message +
    /// close, instead of waiting for the next payload).
    pub cancel: Option<CancellationToken>,
}

impl GqlSubState {
    /// Whether the feed pane shows: a run is live or one has left entries.
    pub fn feed_visible(&self) -> bool {
        self.active || !self.feed.is_empty()
    }
}

/// Config/feed tab strip of an SSE tab (matching `WsConfigTab`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SseConfigTab {
    #[default]
    Events,
    Params,
    Headers,
    Auth,
}

/// Runtime state of a tab's Server-Sent Events stream. Like [`WsState`]
/// only the active config sub-tab is persisted with the session
/// snapshot: events and the resolved handshake headers (which can
/// carry Auth secrets) live only as long as the tab does, and a
/// restored tab starts disconnected with an empty feed.
#[derive(Debug, Default)]
pub struct SseState {
    /// The resolved URL (still carrying the `sse://`/`sses://` scheme) and
    /// enabled headers (including synthesized Auth) the subscription dials,
    /// captured at Connect so later edits cannot retarget a live stream.
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Method/body captured at Connect for non-GET streams.
    pub method: String,
    pub body: Option<Vec<u8>>,
    pub content_type: Option<String>,
    pub active_tab: SseConfigTab,
    pub connected: bool,
    pub connecting: bool,
    pub events: SseFeed,
    /// Why the last stream ended abnormally, if it did.
    pub error: Option<String>,
    /// Why the stream is reconnecting, while it is.
    pub notice: Option<String>,
    /// Reconnect attempts performed on the current/last stream.
    pub reconnect_count: u32,
    /// When the current (or most recent) stream connected.
    pub connected_at: Option<std::time::Instant>,
    /// Total event payload bytes received during the current/last stream.
    pub bytes_received: usize,
    /// Wall-clock timestamp (`HH:MM:SS`) of the most recent received event.
    pub last_event_at: Option<String>,
    /// Bumped on every Connect; stream messages carry the generation they
    /// belong to so a late event from a previous stream cannot land in the
    /// current one.
    pub generation: u64,
    /// Cancels the subscription's stream when the user disconnects. The
    /// subscription itself is also dropped at that point (its identity
    /// leaves the batch), which is the primary stop; this makes the stop
    /// prompt instead of waiting for the next frame to notice.
    pub cancel: Option<CancellationToken>,
}

/// Events an SSE feed keeps, the oldest dropped first — the
/// [`WsFeed`]-shaped cap for streams, at most [`SSE_FEED_EVENTS`] of them.
#[derive(Debug, Default)]
pub struct SseFeed {
    events: std::collections::VecDeque<(nyawit_http::sse::SseEvent, String)>,
    /// Events ever pushed, so each one has a number that stays its own.
    pushed: u64,
}

/// How many events an SSE feed keeps.
pub const SSE_FEED_EVENTS: usize = 1_000;

impl SseFeed {
    pub fn push(&mut self, mut event: nyawit_http::sse::SseEvent) {
        // One huge event must not grow the feed without bound: keep the
        // same preview length a WebSocket frame keeps.
        let head = nyawit_core::text::head_capped(&event.data, PREVIEW_BYTES);
        if head.len() < event.data.len() {
            event.data = format!("{head}…");
        }
        if self.events.len() == SSE_FEED_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back((event, now_timestamp()));
        self.pushed += 1;
    }

    pub fn clear(&mut self) {
        self.events.clear();
        self.events.shrink_to_fit();
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// The newest `n` events, oldest first, each with its sequence number.
    #[cfg(test)]
    pub fn newest(&self, n: usize) -> impl Iterator<Item = (u64, &nyawit_http::sse::SseEvent)> {
        let skip = self.events.len().saturating_sub(n);
        let first = self.pushed - self.events.len() as u64 + skip as u64;
        (first..).zip(self.events.iter().skip(skip).map(|(ev, _)| ev))
    }

    /// The newest `n` events with their sequence number and `HH:MM:SS` timestamp.
    pub fn newest_with_time(
        &self,
        n: usize,
    ) -> impl Iterator<Item = (u64, &nyawit_http::sse::SseEvent, &str)> {
        let skip = self.events.len().saturating_sub(n);
        let first = self.pushed - self.events.len() as u64 + skip as u64;
        (first..)
            .zip(self.events.iter().skip(skip))
            .map(|(seq, (ev, ts))| (seq, ev, ts.as_str()))
    }
}

/// The GraphQL completion menu's state: the candidate list and the
/// active choice live in the Nyawit component library's
/// `CompletionPopup` model; only the on-screen anchor is the app's.
/// The menu itself is drawn by the app (`completion_popup` in
/// `ui::request::body`), as it was when this state came from the old
/// editor widget.
#[derive(Default)]
pub struct GraphQlOverlay {
    popup: nyawit_components::editor_advanced::CompletionPopup,
    /// Screen position of the menu anchor (the cursor), when shown.
    pub position: Option<iced::Point>,
}

impl GraphQlOverlay {
    /// Shows `items` anchored at `position`, selection back at the top.
    pub fn set_completions(&mut self, items: Vec<String>, position: iced::Point) {
        use nyawit_components::editor_advanced::{CompletionItem, CompletionKind};
        self.popup.set_items(
            items
                .into_iter()
                .map(|item| CompletionItem::new(item, CompletionKind::Field))
                .collect(),
        );
        self.popup.open_with("");
        self.position = Some(position);
    }

    /// Hides the menu and forgets its candidates.
    pub fn clear_completions(&mut self) {
        self.popup.set_items(Vec::new());
        self.popup.close();
        self.position = None;
    }

    /// Whether the menu is up: open and holding at least one candidate.
    pub fn is_visible(&self) -> bool {
        self.popup.is_open() && !self.popup.is_empty()
    }

    /// The candidates on show, in order.
    pub fn items(&self) -> Vec<&str> {
        self.popup
            .filtered_items()
            .into_iter()
            .map(|item| item.label.as_str())
            .collect()
    }

    /// Index of the active candidate, for the highlight.
    pub fn selected_index(&self) -> usize {
        self.popup.selected_index().unwrap_or(0)
    }

    /// Makes candidate `index` the active one (a click in the menu).
    pub fn select(&mut self, index: usize) {
        self.popup.select_index(index);
    }

    /// Moves the active candidate by `delta`, wrapping at both ends.
    pub fn navigate(&mut self, delta: i32) {
        if delta >= 0 {
            for _ in 0..delta {
                self.popup.select_next();
            }
        } else {
            for _ in 0..-delta {
                self.popup.select_previous();
            }
        }
    }

    /// The active candidate, when the menu holds one.
    pub fn selected_item(&self) -> Option<&str> {
        self.popup.selected_item().map(|item| item.label.as_str())
    }
}

/// Runtime state of a tab's gRPC panel. Like [`WsState`]/[`SseState`]
/// only the configuration the user typed or picked — the request JSON,
/// the local `schema_path` and the selected service/method names — is
/// persisted with the session snapshot; discovered services, the last
/// response and its metadata (which can carry secrets) live only as
/// long as the tab does, and a restored tab starts undiscovered with
/// its selection kept for the next Discover to re-validate.
pub struct GrpcState {
    /// The endpoint snapshot (host[:port] part, scheme stripped) and TLS
    /// flag captured at Discover/Call, so later URL edits cannot retarget
    /// an in-flight operation.
    pub endpoint: String,
    pub tls: bool,
    /// Services as last reported by server reflection.
    pub services: Vec<nyawit_http::grpc::GrpcService>,
    pub selected_service: Option<String>,
    pub selected_method: Option<String>,
    pub discovering: bool,
    pub calling: bool,
    /// Why the last discover/call failed, if it did.
    pub error: Option<String>,
    /// The unary request JSON being edited (sent empty as `{}`).
    pub request_editor: NyawitEditor,
    /// The last unary response JSON, exactly as the engine rendered it.
    pub response_json: String,
    /// Bumped on every Discover/Call/Cancel; results carry the generation
    /// they belong to so a late answer cannot land after a newer operation
    /// (or a cancel) superseded it.
    pub generation: u64,
    /// Local schema path (`.proto` files separated by `;`, or one
    /// descriptor set); empty means server reflection. Persisted with
    /// the session snapshot, like the request JSON.
    pub schema_path: String,
    /// The live streaming call's handle, while one runs: Send feeds it
    /// more request messages, Half-close ends the request side, and
    /// Cancel aborts it for real (not just the generation).
    pub stream_handle: Option<std::sync::Arc<nyawit_http::grpc::GrpcStreamHandle>>,
    /// Response messages received on the current/last streaming call.
    pub stream_messages: u64,
    /// Last gRPC status code/name (e.g. `"0 OK"`, `"14 UNAVAILABLE"`).
    pub last_status: Option<String>,
    /// Duration of the last call in milliseconds.
    pub last_duration_ms: Option<u64>,
    /// Response headers and trailing metadata from the last call.
    pub last_metadata: Vec<(String, String)>,
    /// Start instant for the in-flight call.
    pub call_started_at: Option<std::time::Instant>,
    /// Live JSON validation error for the request editor (separate from server errors).
    pub validation_error: Option<String>,
    /// Max message size in MiB as typed; empty keeps tonic defaults.
    pub max_message_mb: String,
    /// Send/accept gzip-compressed messages.
    pub gzip: bool,
}

impl Default for GrpcState {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            tls: false,
            services: Vec::new(),
            selected_service: None,
            selected_method: None,
            discovering: false,
            calling: false,
            error: None,
            request_editor: NyawitEditor::new("{}", "json", false),
            response_json: String::new(),
            generation: 0,
            schema_path: String::new(),
            stream_handle: None,
            stream_messages: 0,
            last_status: None,
            last_duration_ms: None,
            last_metadata: Vec::new(),
            call_started_at: None,
            validation_error: None,
            max_message_mb: String::new(),
            gzip: false,
        }
    }
}

impl GrpcState {
    /// The service the picker shows, if it is still among the discovered.
    pub fn selected_service_info(&self) -> Option<&nyawit_http::grpc::GrpcService> {
        let name = self.selected_service.as_deref()?;
        self.services.iter().find(|s| s.name == name)
    }

    /// The selected method within the selected service, if any.
    pub fn selected_method_info(&self) -> Option<&nyawit_http::grpc::GrpcMethod> {
        let name = self.selected_method.as_deref()?;
        self.selected_service_info()
            .and_then(|s| s.methods.iter().find(|m| m.name == name))
    }
}

#[cfg(test)]
mod graphql_overlay_tests {
    use super::*;

    fn overlay() -> GraphQlOverlay {
        let mut overlay = GraphQlOverlay::default();
        overlay.set_completions(
            vec!["id".into(), "name".into(), "email".into()],
            iced::Point::new(10.0, 20.0),
        );
        overlay
    }

    #[test]
    fn menu_shows_candidates_with_the_first_active() {
        let overlay = overlay();
        assert!(overlay.is_visible());
        assert_eq!(overlay.items(), ["id", "name", "email"]);
        assert_eq!(overlay.selected_index(), 0);
        assert_eq!(overlay.selected_item(), Some("id"));
        assert_eq!(overlay.position, Some(iced::Point::new(10.0, 20.0)));
    }

    #[test]
    fn navigation_wraps_at_both_ends() {
        let mut overlay = overlay();
        overlay.navigate(1);
        assert_eq!(overlay.selected_item(), Some("name"));
        overlay.navigate(1);
        overlay.navigate(1);
        assert_eq!(overlay.selected_item(), Some("id"), "wraps past the end");
        overlay.navigate(-1);
        assert_eq!(overlay.selected_item(), Some("email"), "wraps past the top");
    }

    #[test]
    fn click_selects_and_clear_hides() {
        let mut overlay = overlay();
        overlay.select(2);
        assert_eq!(overlay.selected_item(), Some("email"));
        overlay.clear_completions();
        assert!(!overlay.is_visible());
        assert!(overlay.items().is_empty());
        assert_eq!(overlay.selected_item(), None);
        assert_eq!(overlay.position, None);
    }

    #[test]
    fn grpc_request_editor_starts_as_empty_json_object() {
        let grpc = GrpcState::default();
        assert_eq!(grpc.request_editor.content(), "{}");
        assert_eq!(grpc.request_editor.syntax(), "json");
    }
}
