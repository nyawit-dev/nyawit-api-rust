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
    fn finish_discards_an_unterminated_event() {
        let mut parser = SseParser::new();
        assert!(parser.feed(b"data: never\n").is_empty());
        parser.finish();
        assert!(parser.feed(b"\n").is_empty());
    }
}
