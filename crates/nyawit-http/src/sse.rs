//! Server-Sent Events (`text/event-stream`) parsing.
//!
//! [`SseParser`] is incremental: feed it whatever chunks the transport
//! delivers and it hands back each completed event. [`events_from_stream`]
//! adapts a reqwest byte stream to a stream of events for callers that
//! already work with futures.

use futures_util::StreamExt;

/// One dispatched Server-Sent Event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// The `event` field, or `"message"` when the server sent none.
    pub event: String,
    /// The `data` fields joined with newlines, without a trailing one.
    pub data: String,
    /// The last `id` field seen, if the server ever sent one.
    pub id: Option<String>,
}

/// Largest single event the parser accumulates, counting every line of
/// the event. A larger event is dropped whole (the stream stays usable
/// for the next event) instead of growing memory without bound before
/// the feed's own preview cap ever sees it.
pub const MAX_SSE_EVENT_BYTES: usize = 1024 * 1024;

impl Default for SseEvent {
    fn default() -> Self {
        Self {
            event: "message".to_owned(),
            data: String::new(),
            id: None,
        }
    }
}

/// Incremental `text/event-stream` parser, following the HTML standard's
/// event-stream interpretation: lines end at CRLF, LF or CR; a line
/// starting with `:` is a comment; `field: value` pairs accumulate until
/// a blank line dispatches the event.
#[derive(Debug, Default)]
pub struct SseParser {
    /// Bytes not yet consumed as a complete line.
    buffer: Vec<u8>,
    /// The event being accumulated.
    current: SseEvent,
    /// Whether any `data` line was seen for the current event: an event
    /// with no data is not dispatched.
    has_data: bool,
    /// The last valid `retry` value, in milliseconds.
    pub last_retry: Option<u64>,
    /// Whether the stream's leading byte-order mark has been decided.
    started: bool,
    /// A possible BOM prefix held back because it arrived split across
    /// chunks: 1-2 bytes that could still complete the BOM.
    bom_prefix: Vec<u8>,
    /// Bytes accumulated for the event being built, all lines counted.
    event_bytes: usize,
    /// The current event exceeded [`MAX_SSE_EVENT_BYTES`] and is being
    /// dropped until its blank line.
    oversized: bool,
    /// A single line exceeded the cap and is being dropped until its
    /// newline; the rest of its event is dropped too.
    discarding_line: bool,
    /// Events dropped whole for exceeding the cap. The connection
    /// layer reports each new drop instead of losing it silently.
    pub dropped_oversized: u64,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one chunk and returns every event it completes.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        let mut chunk = chunk;
        if !self.started {
            chunk = self.consume_bom(chunk);
        }
        let mut events = Vec::new();
        // Process in slices so one huge chunk is never retained whole:
        // complete lines drain as they arrive and an over-cap partial
        // line is dropped instead of buffered.
        while !chunk.is_empty() {
            if self.discarding_line {
                match chunk.iter().position(|&b| b == b'\n' || b == b'\r') {
                    Some(end) if chunk[end] == b'\r' && end + 1 == chunk.len() => {
                        // Might pair with a following LF; wait for it.
                        return events;
                    }
                    Some(end) => {
                        let skip = if chunk[end] == b'\r' && chunk[end + 1] == b'\n' {
                            2
                        } else {
                            1
                        };
                        chunk = &chunk[end + skip..];
                        self.discarding_line = false;
                    }
                    None => return events,
                }
                continue;
            }
            let take = chunk.len().min(64 * 1024);
            self.buffer.extend_from_slice(&chunk[..take]);
            chunk = &chunk[take..];
            while let Some(line) = self.next_line() {
                if let Some(event) = self.line(&line) {
                    events.push(event);
                }
            }
            if self.buffer.len() > MAX_SSE_EVENT_BYTES {
                // One line alone is over the cap: drop it and the rest
                // of its event, keep parsing after its blank line.
                self.buffer.clear();
                self.discarding_line = true;
                if !self.oversized {
                    self.dropped_oversized += 1;
                }
                self.oversized = true;
                self.current = SseEvent::default();
                self.has_data = false;
            }
        }
        events
    }

    /// Decides the leading BOM, which may arrive split across chunks.
    /// Returns the part of `chunk` that is stream data; a chunk that is
    /// only a possible BOM prefix is held back whole.
    fn consume_bom<'a>(&mut self, chunk: &'a [u8]) -> &'a [u8] {
        const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
        if self.bom_prefix.is_empty() && chunk.len() >= BOM.len() {
            self.started = true;
            return chunk.strip_prefix(&BOM).unwrap_or(chunk);
        }
        let mut held = std::mem::take(&mut self.bom_prefix);
        let need = BOM.len() - held.len();
        let take = chunk.len().min(need);
        held.extend_from_slice(&chunk[..take]);
        if held.len() < BOM.len() && BOM.starts_with(&held) {
            // Still only a possible prefix: wait for the next chunk.
            self.bom_prefix = held;
            return &[];
        }
        self.started = true;
        if held == BOM {
            &chunk[take..]
        } else {
            // Not a BOM after all: the held bytes are stream data.
            self.buffer.extend_from_slice(&held);
            &chunk[take..]
        }
    }

    /// Drops any incomplete line and undispatched event at end of stream.
    /// Per the standard, an event the server never blank-line-terminated
    /// is not dispatched.
    pub fn finish(&mut self) {
        self.buffer.clear();
        self.current = SseEvent::default();
        self.has_data = false;
        self.event_bytes = 0;
        self.oversized = false;
        self.discarding_line = false;
        self.bom_prefix.clear();
    }

    /// The next complete line without its terminator, or `None` when the
    /// buffer holds only a partial line. A trailing CR is held back: the
    /// next chunk might start with the LF of a CRLF pair.
    fn next_line(&mut self) -> Option<String> {
        let mut i = 0;
        while i < self.buffer.len() {
            match self.buffer[i] {
                b'\n' => {
                    let raw: Vec<u8> = self.buffer.drain(..=i).collect();
                    return Some(String::from_utf8_lossy(&raw[..raw.len() - 1]).into_owned());
                }
                b'\r' => {
                    if i + 1 == self.buffer.len() {
                        return None;
                    }
                    let skip = if self.buffer[i + 1] == b'\n' { 2 } else { 1 };
                    let raw: Vec<u8> = self.buffer.drain(..i + skip).collect();
                    return Some(String::from_utf8_lossy(&raw[..i]).into_owned());
                }
                _ => i += 1,
            }
        }
        None
    }

    /// Handles one line; returns the dispatched event on a blank line.
    fn line(&mut self, line: &str) -> Option<SseEvent> {
        if self.oversized {
            if line.is_empty() {
                self.oversized = false;
                self.event_bytes = 0;
                self.current = SseEvent::default();
                self.has_data = false;
            }
            return None;
        }
        self.event_bytes = self.event_bytes.saturating_add(line.len() + 1);
        if self.event_bytes > MAX_SSE_EVENT_BYTES {
            // Drop this event whole; later events still parse.
            self.dropped_oversized += 1;
            self.oversized = true;
            self.current = SseEvent::default();
            self.has_data = false;
            return None;
        }
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "data" => {
                if self.has_data {
                    self.current.data.push('\n');
                }
                self.current.data.push_str(value);
                self.has_data = true;
            }
            "event" => value.clone_into(&mut self.current.event),
            "id" if !value.contains('\0') => {
                self.current.id = Some(value.to_owned());
            }
            "retry" => {
                if let Ok(ms) = value.parse::<u64>() {
                    self.last_retry = Some(ms);
                }
            }
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        self.event_bytes = 0;
        if !self.has_data {
            // Buffer-only events (id/event without data) still update the
            // persistent id per the standard; the spec keeps `id` across
            // events but resets the type and data buffer.
            let id = self.current.id.clone();
            self.current = SseEvent::default();
            self.current.id = id;
            return None;
        }
        let mut event = std::mem::take(&mut self.current);
        // The id carries over to the next event.
        let id = event.id.clone();
        self.current = SseEvent::default();
        self.current.id = id;
        self.has_data = false;
        event.event = {
            let name = std::mem::take(&mut event.event);
            if name.is_empty() {
                "message".to_owned()
            } else {
                name
            }
        };
        Some(event)
    }
}

/// Adapts a byte stream (each item one chunk, `Ok` bytes or an error) to a
/// stream of parsed events. Errors end the stream: a broken connection has
/// no event to salvage. The parser and any half-read chunk are carried in
/// the unfold state.
pub fn events_from_stream<S, B, E>(stream: S) -> impl futures_util::Stream<Item = SseEvent> + Send
where
    S: futures_util::Stream<Item = Result<B, E>> + Send + 'static,
    B: AsRef<[u8]> + Send + 'static,
    E: Send + 'static,
{
    type BoxStream<B, E> = std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<B, E>> + Send>>;
    let state: (BoxStream<B, E>, SseParser, Vec<SseEvent>) =
        (Box::pin(stream), SseParser::new(), Vec::new());
    futures_util::stream::unfold(state, |(mut stream, mut parser, mut ready)| async move {
        loop {
            if !ready.is_empty() {
                let event = ready.remove(0);
                return Some((event, (stream, parser, ready)));
            }
            match stream.next().await {
                Some(Ok(bytes)) => ready = parser.feed(bytes.as_ref()),
                _ => return None,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(text: &str) -> Vec<SseEvent> {
        SseParser::new().feed(text.as_bytes())
    }

    #[test]
    fn a_simple_event_dispatches_on_the_blank_line() {
        let events = collect("data: hello\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event, "message");
        assert_eq!(events[0].data, "hello");
        assert_eq!(events[0].id, None);
    }

    #[test]
    fn multiline_data_joins_with_newlines() {
        let events = collect("data: one\ndata: two\ndata:\n\n");
        assert_eq!(events[0].data, "one\ntwo\n");
    }

    #[test]
    fn event_and_id_fields_apply_and_id_carries_over() {
        let events = collect("id: 7\nevent: tick\ndata: a\n\ndata: b\n\n");
        assert_eq!(events[0].event, "tick");
        assert_eq!(events[0].id.as_deref(), Some("7"));
        assert_eq!(events[1].event, "message");
        assert_eq!(events[1].id.as_deref(), Some("7"));
    }

    #[test]
    fn comments_and_unknown_fields_are_ignored() {
        let events = collect(": keep-alive\nfoo: bar\ndata: x\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "x");
    }

    #[test]
    fn crlf_and_cr_line_endings_work_across_chunks() {
        let mut parser = SseParser::new();
        assert!(parser.feed(b"data: a\r").is_empty(), "a trailing CR waits");
        let events = parser.feed(b"\n\r\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "a");
        // A CR-only blank line dispatches too, but its CR is held back at
        // the end of the buffer (it might pair with a following LF): the
        // dispatch lands with the next chunk.
        let mut parser = SseParser::new();
        assert!(parser.feed(b"data: b\r\r").is_empty());
        let events = parser.feed(b"\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "b");
    }

    #[test]
    fn a_value_without_a_space_and_a_field_without_a_value() {
        let events = collect("data:x\ndata\n\n");
        assert_eq!(events[0].data, "x\n");
    }

    #[test]
    fn an_event_without_data_is_not_dispatched_but_retry_is_kept() {
        let mut parser = SseParser::new();
        let events = parser.feed(b"retry: 2500\nevent: ping\n\n");
        assert!(events.is_empty());
        assert_eq!(parser.last_retry, Some(2500));
        let events = parser.feed(b"data: after\n\n");
        assert_eq!(
            events[0].event, "message",
            "the type resets with the buffer"
        );
    }

    #[test]
    fn a_leading_bom_is_stripped() {
        let events = collect("\u{feff}data: hi\n\n");
        assert_eq!(events[0].data, "hi");
    }

    #[test]
    fn a_bom_split_across_chunks_is_stripped() {
        for split in 1..3 {
            let mut parser = SseParser::new();
            let bom = [0xEF, 0xBB, 0xBF];
            assert!(parser.feed(&bom[..split]).is_empty());
            let mut rest = bom[split..].to_vec();
            rest.extend_from_slice(b"data: hi\n\n");
            let events = parser.feed(&rest);
            assert_eq!(events.len(), 1, "split at {split}");
            assert_eq!(events[0].data, "hi");
        }
        // Byte by byte, then the data in its own chunk.
        let mut parser = SseParser::new();
        for byte in [0xEF, 0xBB, 0xBF] {
            assert!(parser.feed(&[byte]).is_empty());
        }
        assert_eq!(parser.feed(b"data: hi\n\n")[0].data, "hi");
    }

    #[test]
    fn an_oversized_event_is_dropped_and_the_next_event_parses() {
        let mut parser = SseParser::new();
        let big = format!("data: {}\n\n", "x".repeat(MAX_SSE_EVENT_BYTES));
        assert!(parser.feed(big.as_bytes()).is_empty());
        let events = parser.feed(b"data: after\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "after");
    }

    #[test]
    fn many_lines_over_the_cap_drop_the_event() {
        let mut parser = SseParser::new();
        let line = format!("data: {}\n", "y".repeat(64 * 1024));
        let mut events = Vec::new();
        for _ in 0..20 {
            events.extend(parser.feed(line.as_bytes()));
        }
        events.extend(parser.feed(b"\ndata: after\n\n"));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "after");
    }

    #[test]
    fn an_oversized_comment_line_does_not_break_the_stream() {
        let mut parser = SseParser::new();
        let big = format!(": {}\n\ndata: after\n\n", "z".repeat(MAX_SSE_EVENT_BYTES));
        let events = parser.feed(big.as_bytes());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "after");
    }

    #[test]
    fn oversized_drops_are_counted() {
        let mut parser = SseParser::new();
        let big = format!("data: {}\n\n", "x".repeat(MAX_SSE_EVENT_BYTES));
        assert!(parser.feed(big.as_bytes()).is_empty());
        assert_eq!(parser.dropped_oversized, 1);
    }

    #[test]
    fn content_type_must_be_event_stream() {
        assert!(is_event_stream("text/event-stream"));
        assert!(is_event_stream("text/event-stream; charset=utf-8"));
        assert!(is_event_stream("Text/Event-Stream"));
        assert!(!is_event_stream("application/json"));
        assert!(!is_event_stream(""));
    }

    #[test]
    fn finish_discards_an_unterminated_event() {
        let mut parser = SseParser::new();
        assert!(parser.feed(b"data: never\n").is_empty());
        parser.finish();
        assert!(parser.feed(b"\n").is_empty());
    }
}

// ── Reconnecting connection ─────────────────────────────────────────────

/// How a reconnecting SSE connection behaves across drops.
#[derive(Debug, Clone)]
pub struct SseOptions {
    /// Reconnect attempts and backoff; a server `retry:` hint replaces
    /// the computed wait (capped by the policy). Disabling the policy
    /// makes the first drop final.
    pub reconnect: nyawit_core::retry::RetryPolicy,
    /// How long one dial may take to be answered. The stream itself has
    /// no total timeout; see `idle_timeout`.
    pub connect_timeout: std::time::Duration,
    /// Silence (no bytes at all, heartbeat comments included) after
    /// which the stream is treated as dead and redialled. `None` waits
    /// forever.
    pub idle_timeout: Option<std::time::Duration>,
    /// Events buffered towards the listener before reading pauses, so
    /// a slow listener back-pressures the socket.
    pub event_buffer: usize,
    /// HTTP method for the dial. `GET` is the SSE standard; POST
    /// streams (LLM APIs and friends) need the body below. A
    /// reconnect resends the same method and body.
    pub method: String,
    /// Request body for non-GET dials, resent verbatim on reconnect.
    pub body: Option<Vec<u8>>,
    /// Content-Type for `body`, when the caller knows it.
    pub content_type: Option<String>,
}

impl Default for SseOptions {
    fn default() -> Self {
        Self {
            reconnect: nyawit_core::retry::RetryPolicy::reconnect(),
            connect_timeout: std::time::Duration::from_secs(10),
            idle_timeout: Some(std::time::Duration::from_secs(90)),
            event_buffer: 64,
            method: "GET".to_owned(),
            body: None,
            content_type: None,
        }
    }
}

/// Something that happened on a reconnecting SSE connection.
#[derive(Debug, Clone)]
pub enum SseStreamEvent {
    /// The stream is open. `attempt` counts dials from 1, so a value
    /// above 1 marks a reconnect (which carried `Last-Event-ID` when
    /// the server had sent ids).
    Connected {
        attempt: u32,
    },
    Event(SseEvent),
    /// Something the user should know that is not an event: an
    /// oversized event dropped at the cap, for one.
    Notice(String),
    /// The stream dropped and a redial is scheduled after `delay`.
    Reconnecting {
        attempt: u32,
        delay: std::time::Duration,
        reason: String,
    },
    /// The connection is over for good: the reconnect budget ran out,
    /// reconnecting is disabled, or the server refused in a way a
    /// redial cannot fix (a 4xx other than 408/429). `error` is `None`
    /// only for a clean server close with reconnecting disabled.
    Ended {
        error: Option<String>,
    },
}

/// Starts a reconnecting SSE connection to `url` (an `http(s)://`
/// address) carrying `headers`. The dialling happens in the owning
/// task; outcomes arrive as [`SseStreamEvent`]s. Cancelling `cancel`
/// (or dropping the receiver) ends it promptly, including mid-backoff.
pub fn connect_reconnecting(
    client: reqwest::Client,
    url: String,
    headers: Vec<(String, String)>,
    options: SseOptions,
    cancel: tokio_util::sync::CancellationToken,
) -> tokio::sync::mpsc::Receiver<SseStreamEvent> {
    let (tx, rx) = tokio::sync::mpsc::channel(options.event_buffer.max(1));
    tokio::spawn(sse_run(client, url, headers, options, cancel, tx));
    rx
}

async fn sse_run(
    client: reqwest::Client,
    url: String,
    headers: Vec<(String, String)>,
    options: SseOptions,
    cancel: tokio_util::sync::CancellationToken,
    events: tokio::sync::mpsc::Sender<SseStreamEvent>,
) {
    let policy = options.reconnect.clone().normalized();
    let seed = u64::from_le_bytes(
        nyawit_core::oauth::random_bytes()[..8]
            .try_into()
            .unwrap_or_default(),
    );
    let mut failures: u32 = 0;
    let mut total_reconnects: u32 = 0;
    let mut last_event_id: Option<String> = None;
    loop {
        if cancel.is_cancelled() || events.is_closed() {
            return;
        }
        let attempt = failures + 1;
        let session_started = std::time::Instant::now();
        let outcome = sse_once(
            &client,
            &url,
            &headers,
            &options,
            &cancel,
            &events,
            attempt,
            &mut last_event_id,
        )
        .await;
        let (reason, retryable, retry_hint) = match outcome {
            SseOutcome::Cancelled | SseOutcome::ListenerGone => return,
            SseOutcome::Dropped {
                reason,
                retryable,
                retry_hint,
                made_progress,
            } => {
                if nyawit_core::retry::RetryPolicy::progress_resets_budget(
                    made_progress,
                    session_started.elapsed(),
                ) {
                    failures = 0;
                }
                (reason, retryable, retry_hint)
            }
        };
        if !retryable {
            let _ = events
                .send(SseStreamEvent::Ended {
                    error: Some(reason),
                })
                .await;
            return;
        }
        failures += 1;
        total_reconnects += 1;
        let delay = (total_reconnects <= nyawit_core::retry::RetryPolicy::MAX_TOTAL_RECONNECTS)
            .then(|| policy.delay_after(failures, retry_hint, seed))
            .flatten();
        let Some(delay) = delay else {
            let _ = events
                .send(SseStreamEvent::Ended {
                    error: Some(reason),
                })
                .await;
            return;
        };
        if events
            .send(SseStreamEvent::Reconnecting {
                attempt: failures + 1,
                delay,
                reason,
            })
            .await
            .is_err()
        {
            return;
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            () = events.closed() => return,
            () = tokio::time::sleep(delay) => {}
        }
    }
}

enum SseOutcome {
    Cancelled,
    ListenerGone,
    Dropped {
        reason: String,
        retryable: bool,
        retry_hint: Option<std::time::Duration>,
        made_progress: bool,
    },
}

/// One dial and the life of that stream.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)] // one dial and the life of that stream
async fn sse_once(
    client: &reqwest::Client,
    url: &str,
    headers: &[(String, String)],
    options: &SseOptions,
    cancel: &tokio_util::sync::CancellationToken,
    events: &tokio::sync::mpsc::Sender<SseStreamEvent>,
    attempt: u32,
    last_event_id: &mut Option<String>,
) -> SseOutcome {
    let dropped = |reason: String, retryable: bool| SseOutcome::Dropped {
        reason,
        retryable,
        retry_hint: None,
        made_progress: false,
    };
    let method =
        reqwest::Method::from_bytes(options.method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut request = client
        .request(method, url)
        .header("Accept", "text/event-stream")
        .header("Cache-Control", "no-cache");
    if let Some(body) = &options.body {
        request = request.body(body.clone());
        if let Some(content_type) = &options.content_type {
            request = request.header("Content-Type", content_type);
        }
    }
    for (name, value) in headers {
        // Named, not skipped: a silently dropped Authorization header
        // reads as a server 401 and wastes the user's afternoon.
        let name_parsed = reqwest::header::HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|_| format!("invalid header name '{name}'"));
        let value_parsed = reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| format!("invalid value for header '{name}'"));
        match (name_parsed, value_parsed) {
            (Ok(name), Ok(value)) => request = request.header(name, value),
            (Err(reason), _) | (_, Err(reason)) => return dropped(reason, false),
        }
    }
    if let Some(id) = last_event_id.as_deref().filter(|id| !id.is_empty()) {
        request = request.header("Last-Event-ID", id);
    }
    let dial = tokio::time::timeout(options.connect_timeout, request.send());
    let response = tokio::select! {
        biased;
        () = cancel.cancelled() => return SseOutcome::Cancelled,
        () = events.closed() => return SseOutcome::ListenerGone,
        answered = dial => match answered {
            Ok(Ok(response)) => response,
            Ok(Err(err)) => {
                return dropped(
                    format!("could not connect: {}", sse_root_message(&err)),
                    err.is_connect() || err.is_timeout() || err.is_body(),
                );
            }
            Err(_) => {
                return dropped(
                    format!(
                        "connecting timed out after {}s",
                        options.connect_timeout.as_secs()
                    ),
                    true,
                );
            }
        },
    };
    let status = response.status();
    if status.is_success() {
        // A 200 that is not an event stream (a login page, a JSON
        // error envelope) must not be parsed as SSE forever.
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_owned();
        if !is_event_stream(&content_type) {
            return dropped(
                format!(
                    "expected Content-Type text/event-stream, got '{}'",
                    if content_type.is_empty() {
                        "(none)"
                    } else {
                        &content_type
                    }
                ),
                false,
            );
        }
    }
    if !status.is_success() {
        let retryable = matches!(status.as_u16(), 408 | 429) || status.is_server_error();
        let retry_hint = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| {
                let now = u64::try_from(nyawit_core::time::now_millis() / 1000).unwrap_or_default();
                nyawit_core::retry::parse_retry_after(value, now)
            });
        // The body usually says why (auth, quota, bad request);
        // surface a bounded excerpt instead of a bare status.
        let excerpt = error_body_excerpt(response).await;
        return SseOutcome::Dropped {
            reason: if excerpt.is_empty() {
                format!("HTTP {status}")
            } else {
                format!("HTTP {status}: {excerpt}")
            },
            retryable,
            retry_hint,
            made_progress: false,
        };
    }
    if events
        .send(SseStreamEvent::Connected { attempt })
        .await
        .is_err()
    {
        return SseOutcome::ListenerGone;
    }
    let mut parser = SseParser::new();
    let mut chunks = response.bytes_stream();
    let mut made_progress = false;
    loop {
        let next = async {
            match options.idle_timeout {
                Some(idle) => tokio::time::timeout(idle, chunks.next()).await,
                None => Ok(chunks.next().await),
            }
        };
        let chunk = tokio::select! {
            biased;
            () = cancel.cancelled() => return SseOutcome::Cancelled,
            () = events.closed() => return SseOutcome::ListenerGone,
            chunk = next => chunk,
        };
        match chunk {
            Err(_) => {
                return SseOutcome::Dropped {
                    reason: format!(
                        "no data for {}s; treating the stream as dead",
                        options.idle_timeout.map_or(0, |d| d.as_secs())
                    ),
                    retryable: true,
                    retry_hint: parser
                        .last_retry
                        .map(|ms| std::time::Duration::from_millis(ms.max(100))),
                    made_progress,
                };
            }
            Ok(None) => {
                parser.finish();
                return SseOutcome::Dropped {
                    reason: "the server closed the stream".into(),
                    retryable: true,
                    retry_hint: parser
                        .last_retry
                        .map(|ms| std::time::Duration::from_millis(ms.max(100))),
                    made_progress,
                };
            }
            Ok(Some(Err(err))) => {
                return SseOutcome::Dropped {
                    reason: format!("the stream broke: {}", sse_root_message(&err)),
                    retryable: true,
                    retry_hint: parser
                        .last_retry
                        .map(|ms| std::time::Duration::from_millis(ms.max(100))),
                    made_progress,
                };
            }
            Ok(Some(Ok(bytes))) => {
                let dropped_before = parser.dropped_oversized;
                let fed = parser.feed(&bytes);
                if parser.dropped_oversized > dropped_before {
                    let notice = format!(
                        "dropped an event over the {} MiB cap",
                        MAX_SSE_EVENT_BYTES / (1024 * 1024)
                    );
                    let sent = tokio::select! {
                        biased;
                        () = cancel.cancelled() => return SseOutcome::Cancelled,
                        sent = events.send(SseStreamEvent::Notice(notice)) => sent,
                    };
                    if sent.is_err() {
                        return SseOutcome::ListenerGone;
                    }
                }
                for event in fed {
                    made_progress = true;
                    if let Some(id) = &event.id {
                        *last_event_id = Some(id.clone());
                    }
                    // Awaiting here is the backpressure: while the
                    // listener is behind, the socket is not read.
                    let sent = tokio::select! {
                        biased;
                        () = cancel.cancelled() => return SseOutcome::Cancelled,
                        sent = events.send(SseStreamEvent::Event(event)) => sent,
                    };
                    if sent.is_err() {
                        return SseOutcome::ListenerGone;
                    }
                }
            }
        }
    }
}

fn sse_root_message(err: &reqwest::Error) -> String {
    let mut cur: &dyn std::error::Error = err;
    while let Some(source) = cur.source() {
        cur = source;
    }
    cur.to_string()
}

/// `text/event-stream`, parameters (charset) allowed, case-insensitive.
fn is_event_stream(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/event-stream"))
}

/// A bounded, single-line excerpt of an error response body.
async fn error_body_excerpt(response: reqwest::Response) -> String {
    let mut stream = response.bytes_stream();
    let mut body: Vec<u8> = Vec::new();
    while body.len() < 4096 {
        match stream.next().await {
            Some(Ok(chunk)) => body.extend_from_slice(&chunk),
            _ => break,
        }
    }
    body.truncate(4096);
    let text = String::from_utf8_lossy(&body);
    let one_line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = one_line.trim();
    if trimmed.chars().count() > 300 {
        format!("{}…", trimmed.chars().take(300).collect::<String>())
    } else {
        trimmed.to_owned()
    }
}
