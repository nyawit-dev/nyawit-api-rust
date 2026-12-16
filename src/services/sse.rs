//! Server-Sent Events connections for the app: one GET with
//! `Accept: text/event-stream`, its byte stream parsed by
//! `nyawit_http::sse` into events.
//!
//! The tab-facing URL uses the `sse://`/`sses://` schemes (the SSE
//! counterpart of `ws://`/`wss://`); [`http_url`] maps them back to the
//! `http://`/`https://` schemes reqwest dials.

use futures_util::{Stream, StreamExt};
use tokio_util::sync::CancellationToken;

pub use nyawit_http::sse::SseEvent;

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

/// Opens an event stream: a GET of `url` carrying `headers` (plus the SSE
/// `Accept`), answered with a stream of parsed events.
///
/// Fails before streaming starts when the request cannot be sent or the
/// server answers non-2xx. Once streaming, a transport error simply ends
/// the stream — `events_from_stream` has no event to salvage from a broken
/// connection — as does `cancel` being cancelled, which is how disconnect
/// stops a stream promptly.
pub async fn connect_sse(
    client: reqwest::Client,
    url: String,
    headers: Vec<(String, String)>,
    cancel: CancellationToken,
) -> Result<std::pin::Pin<Box<dyn Stream<Item = Result<SseEvent, String>> + Send>>, String> {
    let mut request = client
        .get(http_url(&url))
        .header("Accept", "text/event-stream")
        .header("Cache-Control", "no-cache");
    for (name, value) in &headers {
        let (Ok(name), Ok(value)) = (
            reqwest::header::HeaderName::from_bytes(name.as_bytes()),
            reqwest::header::HeaderValue::from_str(value),
        ) else {
            // An unparsable header row is skipped rather than failing the
            // whole stream; the regular send path drops such rows too.
            continue;
        };
        request = request.header(name, value);
    }
    let response = request.send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    Ok(with_cancel(
        nyawit_http::sse::events_from_stream(response.bytes_stream()),
        cancel,
    ))
}

/// Ends `events` as soon as `cancel` fires; whichever comes first.
fn with_cancel<S>(
    events: S,
    cancel: CancellationToken,
) -> std::pin::Pin<Box<dyn Stream<Item = Result<SseEvent, String>> + Send>>
where
    S: Stream<Item = SseEvent> + Send + 'static,
{
    Box::pin(futures_util::stream::unfold(
        (Box::pin(events), cancel),
        |(mut events, cancel)| async move {
            tokio::select! {
                _ = cancel.cancelled() => None,
                event = events.next() => event.map(|e| (Ok(e), (events, cancel))),
            }
        },
    ))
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
    async fn cancelling_ends_the_event_stream() {
        let events = futures_util::stream::iter(vec![
            SseEvent {
                event: "message".into(),
                data: "one".into(),
                id: None,
            },
            SseEvent {
                event: "message".into(),
                data: "two".into(),
                id: None,
            },
        ]);
        let cancel = CancellationToken::new();
        let mut stream = Box::pin(with_cancel(events, cancel.clone()));
        assert_eq!(stream.next().await.unwrap().unwrap().data, "one");
        cancel.cancel();
        // Either the already-buffered "two" raced ahead of the cancel or the
        // stream ended; it must end, not hang.
        while let Some(item) =
            tokio::time::timeout(std::time::Duration::from_secs(1), stream.next())
                .await
                .expect("stream hung")
        {
            assert!(item.is_ok());
        }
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
