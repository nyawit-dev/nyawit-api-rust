//! Server-Sent Events connections for the app: one GET with
//! `Accept: text/event-stream`, its byte stream parsed by
//! `nyawit_http::sse` into events.
//!
//! The tab-facing URL uses the `sse://`/`sses://` schemes (the SSE
//! counterpart of `ws://`/`wss://`); [`http_url`] maps them back to the
//! `http://`/`https://` schemes reqwest dials.

use tokio_util::sync::CancellationToken;

pub use nyawit_http::sse::{SseEvent, SseOptions, SseStreamEvent};

/// The wire URL for an SSE URL: `sse://` becomes `http://` and `sses://`
/// becomes `https://` (case-insensitively); anything else is unchanged, so
/// a plain `http://` URL also works.
pub fn http_url(url: &str) -> String {
    // Only the scheme is matched case-insensitively. The authority is
    // lowercased with it (hosts are case-insensitive), but the path
    // after it keeps its case exactly as typed.
    let trimmed = url.trim_start();
    let starts = |scheme: &str| {
        trimmed
            .get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
    };
    let mapped = if starts("sses://") {
        Some(("https://", &trimmed["sses://".len()..]))
    } else if starts("sse://") {
        Some(("http://", &trimmed["sse://".len()..]))
    } else {
        None
    };
    match mapped {
        Some((scheme, rest)) => {
            let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            let (authority, tail) = rest.split_at(authority_end);
            let lowered_authority = match authority.rsplit_once('@') {
                Some((user, host)) => {
                    format!("{user}@{}", host.to_ascii_lowercase())
                }
                None => authority.to_ascii_lowercase(),
            };
            format!("{scheme}{lowered_authority}{tail}")
        }
        None => trimmed.to_owned(),
    }
}

/// Opens a reconnecting event stream: drops redial with measured
/// backoff (honouring the server's `retry:` hint), carry
/// `Last-Event-ID`, and report each stage as an [`SseStreamEvent`].
/// Cancelling `cancel` ends it promptly, including mid-backoff.
pub fn connect_sse_reconnecting(
    client: reqwest::Client,
    url: String,
    headers: Vec<(String, String)>,
    method: String,
    body: Option<Vec<u8>>,
    content_type: Option<String>,
    cancel: CancellationToken,
) -> tokio::sync::mpsc::Receiver<SseStreamEvent> {
    nyawit_http::sse::connect_reconnecting(
        client,
        http_url(&url),
        headers,
        SseOptions {
            method,
            body,
            content_type,
            ..SseOptions::default()
        },
        cancel,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_schemes_map_to_http_schemes() {
        assert_eq!(
            http_url("sse://example.com/stream"),
            "http://example.com/stream"
        );
        assert_eq!(
            http_url("sses://example.com/stream"),
            "https://example.com/stream"
        );
        assert_eq!(
            http_url("SSE://EXAMPLE.com/Stream"),
            "http://example.com/Stream"
        );
        assert_eq!(http_url("  sses://example.com/s"), "https://example.com/s");
        assert_eq!(http_url("http://example.com/s"), "http://example.com/s");
        assert_eq!(http_url("https://example.com/s"), "https://example.com/s");
    }

    #[tokio::test]
    async fn a_parsed_stream_yields_each_event() {
        use futures_util::StreamExt as _;
        let bytes = futures_util::stream::iter(vec![
            Ok::<_, std::io::Error>(b"id: 7\nevent: tick\ndata: a\n\n".to_vec()),
            Ok(b"data: b\n\n".to_vec()),
        ]);
        let events: Vec<_> = nyawit_http::sse::events_from_stream(bytes).collect().await;
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event, "tick");
        assert_eq!(events[1].id.as_deref(), Some("7"));
    }
}
