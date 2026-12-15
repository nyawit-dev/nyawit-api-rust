use std::io;
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_compression::tokio::bufread::{BrotliDecoder, GzipDecoder, ZlibDecoder, ZstdDecoder};
use futures_util::TryStreamExt;
use nyawit_core::domain::headers::Headers;
use nyawit_core::run::{BodySize, Response};
use reqwest::header::{CONTENT_ENCODING, HeaderMap};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio_util::io::StreamReader;

use crate::error::SendError;

/// The `Accept-Encoding` sent unless the request sets its own: every
/// encoding [`read`] decodes.
pub(crate) const ACCEPTED_ENCODINGS: &str = "zstd,gzip,deflate,br";

/// How much more decoded body is read at a time.
const READ_CHUNK: usize = 16 * 1024;

#[derive(Debug, Clone, Copy)]
enum Encoding {
    Gzip,
    /// HTTP's `deflate` is zlib-wrapped.
    Deflate,
    Brotli,
    Zstd,
}

impl Encoding {
    /// The encoding `Content-Encoding` names, when it is a single one Nyawit API
    /// decodes. Anything else is kept as received.
    fn of(headers: &HeaderMap) -> Option<Self> {
        match headers.get(CONTENT_ENCODING)?.as_bytes() {
            b"gzip" => Some(Self::Gzip),
            b"deflate" => Some(Self::Deflate),
            b"br" => Some(Self::Brotli),
            b"zstd" => Some(Self::Zstd),
            _ => None,
        }
    }
}

/// Decoded bytes past the in-memory limit are spooled to a temp file up
/// to this total; past it, reading stops and the body stays truncated
/// with no spool, exactly as before spooling existed. The cap keeps a
/// hostile or endless body from filling the disk.
pub(crate) const SPOOL_LIMIT_BYTES: u64 = 64 * 1024 * 1024;

/// Reads the response, decoding the body and keeping at most `limit`
/// bytes of it in memory. The rest is spooled to a temp file (see
/// [`BodySink`]) so a small body that decodes to gigabytes is never held
/// whole, yet the complete body stays retrievable. The headers are kept
/// as received.
pub(crate) async fn read(response: reqwest::Response, limit: usize) -> Result<Response, SendError> {
    read_with_spool(response, limit, SPOOL_LIMIT_BYTES).await
}

async fn read_with_spool(
    response: reqwest::Response,
    limit: usize,
    spool_limit: u64,
) -> Result<Response, SendError> {
    let status = response.status();
    let headers: Headers = response
        .headers()
        .iter()
        .map(|(name, value)| (name.as_str(), String::from_utf8_lossy(value.as_bytes())))
        .collect();
    let encoding = Encoding::of(response.headers());
    let mut sink = BodySink::new(limit, spool_limit);
    let wire = match encoding {
        None => read_plain(response, &mut sink).await?,
        Some(encoding) => read_decoded(response, encoding, &mut sink).await?,
    };
    let size = BodySize {
        wire,
        decoded: usize::try_from(sink.decoded).unwrap_or(usize::MAX),
    };
    let mut body = sink.mem;
    body.truncate(limit);
    body.shrink_to_fit();
    Ok(Response {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or_default().to_owned(),
        headers,
        body,
        truncated: size.decoded > limit,
        body_file: sink.path,
        size,
        redirects: Vec::new(),
    })
}

/// Removes this process's spooled response bodies from the temp dir.
/// Called at app exit; leftovers from a crash are overwritten by the OS
/// temp cleanup eventually.
pub fn cleanup_response_spool() {
    let prefix = format!("nyawit-response-spool-{}-", std::process::id());
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn spool_path() -> std::path::PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    std::env::temp_dir().join(format!(
        "nyawit-response-spool-{}-{n}-{nanos}.bin",
        std::process::id()
    ))
}

/// Decoded-body sink: the first `limit` bytes stay in memory; past the
/// limit the whole body is written to a spool file instead, until
/// `spool_limit` decoded bytes, where reading stops and the spool is
/// discarded (`stopped`).
struct BodySink {
    limit: usize,
    spool_limit: u64,
    mem: Vec<u8>,
    decoded: u64,
    file: Option<tokio::fs::File>,
    path: Option<std::path::PathBuf>,
    stopped: bool,
}

impl BodySink {
    fn new(limit: usize, spool_limit: u64) -> Self {
        Self {
            limit,
            spool_limit,
            mem: Vec::new(),
            decoded: 0,
            file: None,
            path: None,
            stopped: false,
        }
    }

    async fn push(&mut self, chunk: &[u8]) -> io::Result<()> {
        if self.stopped {
            return Ok(());
        }
        self.decoded = self.decoded.saturating_add(chunk.len() as u64);
        if self.decoded > self.spool_limit {
            self.stopped = true;
            self.file = None;
            if let Some(path) = self.path.take() {
                let _ = tokio::fs::remove_file(path).await;
            }
            return Ok(());
        }
        if self.file.is_none() {
            if self.decoded <= self.limit as u64 {
                self.mem.extend_from_slice(chunk);
                return Ok(());
            }
            // First chunk past the limit: spool starts with the prefix
            // already held, then this chunk's remainder; memory keeps
            // only the first `limit` bytes.
            let path = spool_path();
            let mut file = tokio::fs::File::create(&path).await?;
            let keep = (self.limit - self.mem.len()).min(chunk.len());
            self.mem.extend_from_slice(&chunk[..keep]);
            file.write_all(&self.mem).await?;
            file.write_all(&chunk[keep..]).await?;
            self.mem.truncate(self.limit);
            self.path = Some(path);
            self.file = Some(file);
            return Ok(());
        }
        if let Some(file) = &mut self.file {
            file.write_all(chunk).await?;
        }
        Ok(())
    }
}

async fn read_plain(response: reqwest::Response, sink: &mut BodySink) -> Result<usize, SendError> {
    let mut response = response;
    let expected = response
        .content_length()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0);
    sink.mem.reserve(expected.min(sink.limit));
    let mut wire = 0usize;
    while !sink.stopped
        && let Some(chunk) = response.chunk().await.map_err(SendError::ReadBody)?
    {
        wire += chunk.len();
        sink.push(&chunk).await.map_err(SendError::Decode)?;
    }
    Ok(wire)
}

async fn read_decoded(
    response: reqwest::Response,
    encoding: Encoding,
    sink: &mut BodySink,
) -> Result<usize, SendError> {
    let wire = AtomicUsize::new(0);
    let input = StreamReader::new(
        response
            .bytes_stream()
            .inspect_ok(|chunk| {
                wire.fetch_add(chunk.len(), Ordering::Relaxed);
            })
            .map_err(io::Error::other),
    );
    let drained = match encoding {
        Encoding::Gzip => drain_to(GzipDecoder::new(input), sink).await,
        Encoding::Deflate => drain_to(ZlibDecoder::new(input), sink).await,
        Encoding::Brotli => drain_to(BrotliDecoder::new(input), sink).await,
        Encoding::Zstd => {
            let mut decoder = ZstdDecoder::new(input);
            decoder.multiple_members(true);
            drain_to(decoder, sink).await
        }
    };
    let wire = wire.into_inner();
    match drained.map_err(io::Error::downcast::<reqwest::Error>) {
        Ok(()) => {}
        Err(Ok(e)) => return Err(SendError::ReadBody(e)),
        // A HEAD or 304 response is labelled with the encoding but has no
        // body to decode.
        Err(Err(_)) if wire == 0 => {}
        Err(Err(e)) => return Err(SendError::Decode(e)),
    }
    Ok(wire)
}

/// Everything `reader` yields, into the sink, stopping at its spool cap.
async fn drain_to(reader: impl AsyncRead, sink: &mut BodySink) -> io::Result<()> {
    let mut reader = pin!(reader);
    let mut buf = [0u8; READ_CHUNK];
    while !sink.stopped {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        sink.push(&buf[..n]).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use async_compression::tokio::bufread::{BrotliEncoder, GzipEncoder, ZlibEncoder, ZstdEncoder};
    use futures_util::stream;
    use reqwest::Body;

    use super::*;

    fn response(encoding: Option<&str>, chunks: Vec<Vec<u8>>) -> reqwest::Response {
        let chunks: Vec<Result<Vec<u8>, io::Error>> = chunks.into_iter().map(Ok).collect();
        let mut builder = http::Response::builder();
        if let Some(encoding) = encoding {
            builder = builder.header("content-encoding", encoding);
        }
        reqwest::Response::from(
            builder
                .body(Body::wrap_stream(stream::iter(chunks)))
                .unwrap(),
        )
    }

    async fn encoded(encoding: &str, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        match encoding {
            "gzip" => GzipEncoder::new(data).read_to_end(&mut out).await,
            "deflate" => ZlibEncoder::new(data).read_to_end(&mut out).await,
            "br" => BrotliEncoder::new(data).read_to_end(&mut out).await,
            "zstd" => ZstdEncoder::new(data).read_to_end(&mut out).await,
            other => unreachable!("{other}"),
        }
        .unwrap();
        out
    }

    #[tokio::test]
    async fn a_small_body_is_read_whole() {
        let out = read(
            response(None, vec![b"hello ".to_vec(), b"world".to_vec()]),
            64,
        )
        .await
        .unwrap();
        assert_eq!(out.body, b"hello world");
        assert_eq!(
            out.size,
            BodySize {
                wire: 11,
                decoded: 11
            }
        );
        assert!(!out.truncated);
    }

    #[tokio::test]
    async fn an_oversized_body_is_spooled_to_disk_whole() {
        let out = read(response(None, vec![vec![b'a'; 100]; 50]), 250)
            .await
            .unwrap();
        assert_eq!(out.body.len(), 250);
        assert!(out.truncated, "the in-memory body is marked partial");
        assert_eq!(out.size.decoded, 5000);
        let path = out.body_file.expect("the full body is spooled");
        let spooled = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(spooled, vec![b'a'; 5000]);
    }

    #[tokio::test]
    async fn reading_stops_at_the_spool_cap_without_a_file() {
        let out = read_with_spool(response(None, vec![vec![b'a'; 100]; 50]), 250, 300)
            .await
            .unwrap();
        assert_eq!(out.body.len(), 250);
        assert!(out.truncated);
        assert!(
            out.body_file.is_none(),
            "past the cap the spool is discarded"
        );
        assert!(
            out.size.decoded > 300,
            "read stopped at the cap: {:?}",
            out.size
        );
    }

    #[tokio::test]
    async fn every_accepted_encoding_is_decoded_and_its_wire_facts_kept() {
        let text = br#"{"hello":"world","pad":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
        for encoding in ACCEPTED_ENCODINGS.split(',') {
            let wire = encoded(encoding, text).await;
            let halves = wire
                .chunks(wire.len() / 2 + 1)
                .map(<[u8]>::to_vec)
                .collect();
            let out = read(response(Some(encoding), halves), 1024).await.unwrap();
            assert_eq!(out.body, text, "{encoding}");
            assert_eq!(
                out.size,
                BodySize {
                    wire: wire.len(),
                    decoded: text.len()
                },
                "{encoding}"
            );
            assert_eq!(out.headers.get("content-encoding"), Some(encoding));
        }
    }

    #[tokio::test]
    async fn a_compression_bomb_spools_instead_of_buffering() {
        let wire = encoded("gzip", &vec![0; 4_000_000]).await;
        let chunks = wire.chunks(64).map(<[u8]>::to_vec).collect();
        let out = read(response(Some("gzip"), chunks), 1000).await.unwrap();
        assert!(out.truncated);
        assert_eq!(out.body.len(), 1000);
        assert_eq!(out.size.decoded, 4_000_000);
        let path = out.body_file.expect("the bomb is spooled, not buffered");
        let spooled_len = std::fs::metadata(&path).unwrap().len();
        let _ = std::fs::remove_file(&path);
        assert_eq!(spooled_len, 4_000_000);
    }

    #[tokio::test]
    async fn an_encoded_empty_body_is_empty() {
        let out = read(response(Some("gzip"), Vec::new()), 64).await.unwrap();
        assert!(out.body.is_empty() && !out.truncated);
    }

    #[tokio::test]
    async fn a_transport_error_before_the_first_encoded_byte_is_an_error() {
        let failing = stream::iter([Err::<Vec<u8>, _>(io::Error::other("connection reset"))]);
        let raw = http::Response::builder()
            .header("content-encoding", "gzip")
            .body(Body::wrap_stream(failing))
            .unwrap();
        let err = read(reqwest::Response::from(raw), 64).await.unwrap_err();
        assert!(matches!(err, SendError::ReadBody(_)), "{err}");
    }

    #[tokio::test]
    async fn a_corrupt_encoding_is_an_error() {
        let err = read(
            response(Some("gzip"), vec![b"not gzip at all".to_vec()]),
            64,
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string()
                .starts_with("Read body: error decoding response body: "),
            "{err}"
        );
    }

    #[tokio::test]
    async fn unknown_or_stacked_encodings_are_kept_as_received() {
        for encoding in ["compress", "gzip, br", "GZIP"] {
            let out = read(response(Some(encoding), vec![b"raw".to_vec()]), 64)
                .await
                .unwrap();
            assert_eq!(out.body, b"raw", "{encoding}");
        }
    }

    #[tokio::test]
    async fn header_values_that_are_not_utf8_are_kept() {
        let raw = http::Response::builder()
            .header("x-raw", &b"caf\xe9"[..])
            .header("set-cookie", "a=1")
            .header("set-cookie", "b=2")
            .body(Body::from(Vec::new()))
            .unwrap();
        let out = read(reqwest::Response::from(raw), 64).await.unwrap();
        assert_eq!(out.headers.get("x-raw"), Some("caf\u{fffd}"));
        assert_eq!(
            out.headers.get_all("set-cookie").collect::<Vec<_>>(),
            ["a=1", "b=2"]
        );
    }
}
