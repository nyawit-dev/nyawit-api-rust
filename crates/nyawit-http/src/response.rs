use std::io;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_compression::tokio::bufread::{BrotliDecoder, GzipDecoder, ZlibDecoder, ZstdDecoder};
use futures_util::TryStreamExt;
use nyawit_core::domain::headers::Headers;
use nyawit_core::run::{BodySize, Response, ResponseFile, SendOptions, TransferKind};
use reqwest::header::{CONTENT_ENCODING, HeaderMap};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::StreamReader;

use crate::error::SendError;
use crate::large::{self, PartMeta, Reporter, TransferError};

/// The `Accept-Encoding` sent unless the request sets its own: every
/// encoding [`read`] decodes.
pub(crate) const ACCEPTED_ENCODINGS: &str = "zstd,gzip,deflate,br";

/// How much decoded body is read at a time, into one reused buffer.
const READ_CHUNK: usize = large::CHUNK;

/// How much of a spooled-to-disk body stays in memory as its preview.
pub(crate) const PREVIEW_LIMIT: usize = 256 * 1024;

#[derive(Debug, Clone, Copy)]
enum Encoding {
    Gzip,
    /// HTTP's `deflate` is zlib-wrapped.
    Deflate,
    Brotli,
    Zstd,
}

impl Encoding {
    /// The decodings a `Content-Encoding` header calls for, in the
    /// order they must be undone. Tokens are case-insensitive and may
    /// be stacked (`gzip, br` means gzip was applied first, then
    /// brotli, so brotli comes off first); `identity` is a no-op. Any
    /// token we cannot decode keeps the whole body as received rather
    /// than half-decoding it.
    fn stack(headers: &HeaderMap) -> Option<Vec<Self>> {
        let mut applied = Vec::new();
        for value in headers.get_all(CONTENT_ENCODING) {
            for token in value.to_str().ok()?.split(',') {
                match token.trim().to_ascii_lowercase().as_str() {
                    "" | "identity" => {}
                    "gzip" | "x-gzip" => applied.push(Self::Gzip),
                    "deflate" => applied.push(Self::Deflate),
                    "br" => applied.push(Self::Brotli),
                    "zstd" => applied.push(Self::Zstd),
                    _ => return None,
                }
            }
        }
        if applied.is_empty() {
            return None;
        }
        applied.reverse();
        Some(applied)
    }
}

/// Where a response body is going: memory while it fits the limit, a
/// `.part` file on disk once it passes it (when spooling is on). The
/// preview and the running SHA-256 are kept either way once on disk,
/// so memory stays bounded however large the body grows.
enum Sink {
    Memory(Vec<u8>),
    // Boxed: the file state dwarfs the in-memory variant.
    File(Box<FileSink>),
}

struct FileSink {
    file: tokio::fs::File,
    dest: PathBuf,
    preview: Vec<u8>,
    hasher: Sha256,
    done: u64,
    reporter: Reporter,
}

impl Sink {
    fn done(&self) -> u64 {
        match self {
            Self::Memory(body) => body.len() as u64,
            Self::File(sink) => sink.done,
        }
    }
}

/// Reads the response, decoding the body. Without a spool destination
/// at most `options.body_limit` bytes are kept and reading stops just
/// past it. With one, a body past the limit streams chunk by chunk to
/// that file (through `.part`, renamed when complete) and only a
/// preview prefix stays in memory; `resume_offset` is the `Range`
/// start the caller asked for, honoured only on a real `206`.
#[allow(clippy::too_many_lines)] // sequential read/spool/finalise flow
pub(crate) async fn read(
    response: reqwest::Response,
    options: &SendOptions,
    url: &str,
    spool_dest: Option<PathBuf>,
    resume_offset: u64,
) -> Result<Response, SendError> {
    let limit = options.body_limit;
    let status = response.status();
    let headers: Headers = response
        .headers()
        .iter()
        .map(|(name, value)| (name.as_str(), String::from_utf8_lossy(value.as_bytes())))
        .collect();
    let encoding = Encoding::stack(response.headers());
    let content_length = response.content_length();
    // A resume offset counts decoded bytes already in the `.part`,
    // while `Range`/`Content-Length` count wire bytes. The caller asks
    // for `Accept-Encoding: identity` when resuming, so an encoded
    // 206 means the server ignored that: appending its decoded body
    // at the decoded offset would splice two different byte streams,
    // so start over instead of resuming.
    let resuming = resume_offset > 0
        && spool_dest.is_some()
        && encoding.is_none()
        && large::is_resume_response(response.headers(), status, resume_offset);
    let already = if resuming { resume_offset } else { 0 };
    // With an encoding, `Content-Length` is the wire size and the
    // decoded total is unknown until the stream ends; comparing the
    // decoded count against the wire total would call complete
    // downloads short (or short ones complete). Only an identity
    // body has a known total, and even then the addition is checked:
    // a hostile `Content-Length` near `u64::MAX` must not overflow.
    let total = if encoding.is_some() {
        None
    } else {
        content_length.and_then(|n| already.checked_add(n))
    };

    if encoding.is_none() && content_length.is_some_and(|n| already.checked_add(n).is_none()) {
        return Err(SendError::Transfer(
            "response declares an impossible Content-Length".to_owned(),
        ));
    }

    // Disk warning before a byte is written when the size is known.
    let mut disk_warning = None;
    if let (Some(dest), Some(total)) = (&spool_dest, total)
        && total > limit as u64
    {
        match large::check_disk(dest, total - already, None) {
            Ok(warning) => disk_warning = warning,
            Err(e) => return Err(SendError::Transfer(e.to_string())),
        }
    }

    let wire = Arc::new(AtomicU64::new(0));
    let mut source = Source::new(response, encoding, wire.clone());

    let mut sink = if resuming {
        let dest = spool_dest.clone().unwrap_or_default();
        let part = large::part_path(&dest);
        let hasher = large::hash_file(&part, &options.cancel)
            .await
            .map_err(|e| SendError::Transfer(e.to_string()))?;
        let preview = read_preview(&part).await;
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&part)
            .await
            .map_err(|e| SendError::Transfer(e.to_string()))?;
        file.seek(io::SeekFrom::Start(already))
            .await
            .map_err(|e| SendError::Transfer(e.to_string()))?;
        let mut reporter = Reporter::new(
            TransferKind::Download,
            total,
            Some(dest.clone()),
            options.on_progress.clone(),
            already,
        );
        if let Some(warning) = disk_warning.take() {
            reporter.warn(warning);
        }
        reporter.report(already, true);
        Sink::File(Box::new(FileSink {
            file,
            dest,
            preview,
            hasher,
            done: already,
            reporter,
        }))
    } else {
        Sink::Memory(Vec::with_capacity(
            content_length
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0)
                .min(limit),
        ))
    };

    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        if options.cancel.is_cancelled() {
            if let Sink::File(sink) = &mut sink {
                sink.file.flush().await.ok();
            }
            return Err(SendError::Transfer(
                "download cancelled; send again to resume".to_owned(),
            ));
        }
        let Some(chunk) = source.next(&mut buf).await? else {
            break;
        };
        // Feed bounded slices only: a chunk is never copied whole
        // past the cap it has to respect.
        for slice in chunk.chunks(READ_CHUNK) {
            feed(
                &mut sink,
                slice,
                limit,
                spool_dest.as_ref(),
                url,
                total,
                &headers,
                options,
                &mut disk_warning,
            )
            .await?;
            if spool_dest.is_none() && sink.done() > limit as u64 {
                break;
            }
        }
        if spool_dest.is_none() && sink.done() > limit as u64 {
            break;
        }
        if let Sink::File(sink) = &mut sink {
            sink.reporter.report(sink.done, false);
        }
    }

    let wire = wire.load(Ordering::Relaxed);
    let (body, decoded, file) = match sink {
        Sink::Memory(mut body) => {
            let decoded = body.len();
            body.truncate(limit);
            body.shrink_to_fit();
            (body, decoded, None)
        }
        Sink::File(sink) => {
            let FileSink {
                mut file,
                dest,
                preview,
                hasher,
                done,
                mut reporter,
            } = *sink;
            file.flush()
                .await
                .map_err(|e| SendError::Transfer(e.to_string()))?;
            file.sync_all().await.ok();
            drop(file);
            if let Some(total) = total
                && done < total
            {
                return Err(SendError::Transfer(format!(
                    "connection closed early: {} of {} received; send again to resume",
                    large::human(done),
                    large::human(total)
                )));
            }
            let part = large::part_path(&dest);
            // Never silently overwrite a file that is already there
            // (an earlier download, or the user's own file): land
            // beside it under a fresh name and report that path.
            let meta = large::meta_path(&dest);
            let dest = large::rename_no_overwrite(&part, &dest)
                .map_err(|e| SendError::Transfer(e.to_string()))?;
            let _ = std::fs::remove_file(meta);
            reporter.set_path(dest.clone());
            reporter.report(done, true);
            let size = done;
            (
                preview,
                usize::try_from(done).unwrap_or(usize::MAX),
                Some(ResponseFile {
                    path: dest,
                    size,
                    sha256: large::hex(&hasher.finalize()),
                }),
            )
        }
    };
    Ok(Response {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or_default().to_owned(),
        headers,
        truncated: file.is_none() && decoded > limit,
        body,
        size: BodySize {
            wire: usize::try_from(wire).unwrap_or(usize::MAX),
            decoded,
        },
        redirects: Vec::new(),
        attempts: 1,
        timing: None,
        file,
    })
}

#[allow(clippy::too_many_arguments)]
async fn feed(
    sink: &mut Sink,
    slice: &[u8],
    limit: usize,
    spool_dest: Option<&PathBuf>,
    url: &str,
    total: Option<u64>,
    headers: &Headers,
    options: &SendOptions,
    disk_warning: &mut Option<String>,
) -> Result<(), SendError> {
    // Crossing the limit with somewhere to spool: move what is buffered
    // to disk (hashing it on the way) and stream the rest.
    if let Sink::Memory(body) = sink
        && body.len() + slice.len() > limit
        && let Some(dest) = spool_dest
    {
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| SendError::Transfer(e.to_string()))?;
        }
        let buffered = std::mem::take(body);
        let mut hasher = Sha256::new();
        hasher.update(&buffered);
        let preview = buffered[..buffered.len().min(PREVIEW_LIMIT)].to_vec();
        let part = large::part_path(dest);
        // A `.part` whose sidecar names another URL is another
        // download's resume state: never truncate it silently.
        if let Some(existing) = large::read_meta(dest)
            && existing.url != url
            && part.exists()
        {
            return Err(SendError::Transfer(format!(
                "{} belongs to an interrupted download of a different URL; move it aside and send again",
                part.display()
            )));
        }
        // Sidecar first, so a crash never leaves an anonymous `.part`
        // a later send might mistake for its own.
        let meta = PartMeta {
            url: url.to_owned(),
            etag: headers.get("etag").map(str::to_owned),
            total,
        };
        if let Ok(text) = serde_json::to_string(&meta) {
            let _ = std::fs::write(large::meta_path(dest), text);
        }
        let mut file = tokio::fs::File::create(&part)
            .await
            .map_err(|e| SendError::Transfer(TransferError::from(e).to_string()))?;
        file.write_all(&buffered)
            .await
            .map_err(|e| SendError::Transfer(TransferError::from(e).to_string()))?;
        let mut reporter = Reporter::new(
            TransferKind::Download,
            total,
            Some(dest.clone()),
            options.on_progress.clone(),
            0,
        );
        if let Some(warning) = disk_warning.take() {
            reporter.warn(warning);
        }
        let done = buffered.len() as u64;
        reporter.report(done, true);
        *sink = Sink::File(Box::new(FileSink {
            file,
            dest: dest.clone(),
            preview,
            hasher,
            done,
            reporter,
        }));
    }
    match sink {
        Sink::Memory(body) => {
            // Copy only up to one past the limit, however big the
            // chunk that arrived is.
            let take = (limit + 1).saturating_sub(body.len()).min(slice.len());
            body.extend_from_slice(&slice[..take]);
        }
        Sink::File(sink) => {
            sink.file
                .write_all(slice)
                .await
                .map_err(|e| SendError::Transfer(TransferError::from(e).to_string()))?;
            sink.hasher.update(slice);
            if sink.preview.len() < PREVIEW_LIMIT {
                let take = (PREVIEW_LIMIT - sink.preview.len()).min(slice.len());
                sink.preview.extend_from_slice(&slice[..take]);
            }
            sink.done = sink.done.saturating_add(slice.len() as u64);
        }
    }
    Ok(())
}

async fn read_preview(part: &std::path::Path) -> Vec<u8> {
    let mut preview = Vec::new();
    if let Ok(mut file) = tokio::fs::File::open(part).await {
        let mut buf = vec![0u8; READ_CHUNK];
        while preview.len() < PREVIEW_LIMIT {
            match file.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let take = (PREVIEW_LIMIT - preview.len()).min(n);
                    preview.extend_from_slice(&buf[..take]);
                }
            }
        }
    }
    preview
}

/// The decoded body as bounded chunks, counting wire bytes as they pass.
enum Source {
    Plain {
        response: reqwest::Response,
        wire: Arc<AtomicU64>,
    },
    Decoded {
        reader: std::pin::Pin<Box<dyn AsyncRead + Send>>,
        wire: Arc<AtomicU64>,
        read_any: bool,
    },
}

impl Source {
    fn new(
        response: reqwest::Response,
        encoding: Option<Vec<Encoding>>,
        wire: Arc<AtomicU64>,
    ) -> Self {
        match encoding {
            None => Self::Plain { response, wire },
            Some(stack) => {
                let counted = wire.clone();
                let input = StreamReader::new(
                    response
                        .bytes_stream()
                        .inspect_ok(move |chunk| {
                            counted.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                        })
                        .map_err(io::Error::other),
                );
                // Wrap one decoder per layer, outermost (last applied)
                // first, as `Encoding::stack` ordered them.
                let mut reader: std::pin::Pin<Box<dyn AsyncRead + Send>> = Box::pin(input);
                for encoding in stack {
                    reader = match encoding {
                        Encoding::Gzip => {
                            Box::pin(GzipDecoder::new(tokio::io::BufReader::new(reader)))
                        }
                        Encoding::Deflate => {
                            Box::pin(ZlibDecoder::new(tokio::io::BufReader::new(reader)))
                        }
                        Encoding::Brotli => {
                            Box::pin(BrotliDecoder::new(tokio::io::BufReader::new(reader)))
                        }
                        Encoding::Zstd => {
                            let mut decoder = ZstdDecoder::new(tokio::io::BufReader::new(reader));
                            decoder.multiple_members(true);
                            Box::pin(decoder)
                        }
                    };
                }
                Self::Decoded {
                    reader,
                    wire,
                    read_any: false,
                }
            }
        }
    }

    /// The next chunk: for a plain body the network chunk as it came
    /// (the caller slices it), for a decoded body at most one buffer.
    async fn next(&mut self, buf: &mut [u8]) -> Result<Option<bytes::Bytes>, SendError> {
        match self {
            Self::Plain { response, wire } => {
                let chunk = response.chunk().await.map_err(SendError::ReadBody)?;
                if let Some(chunk) = &chunk {
                    wire.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                }
                Ok(chunk)
            }
            Self::Decoded {
                reader,
                wire,
                read_any,
            } => {
                let mut pinned = pin!(reader.as_mut());
                match pinned.read(buf).await {
                    Ok(0) => Ok(None),
                    Ok(n) => {
                        *read_any = true;
                        Ok(Some(bytes::Bytes::copy_from_slice(&buf[..n])))
                    }
                    Err(e) => match e.downcast::<reqwest::Error>() {
                        Ok(e) => Err(SendError::ReadBody(e)),
                        // A HEAD or 304 response is labelled with the
                        // encoding but has no body to decode.
                        Err(_) if !*read_any && wire.load(Ordering::Relaxed) == 0 => Ok(None),
                        Err(e) => Err(SendError::Decode(e)),
                    },
                }
            }
        }
    }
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

    async fn read_limit(response: reqwest::Response, limit: usize) -> Result<Response, SendError> {
        let options = SendOptions {
            body_limit: limit,
            ..SendOptions::default()
        };
        read(response, &options, "https://example.test/", None, 0).await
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
        let out = read_limit(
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
    async fn reading_stops_past_the_limit() {
        let out = read_limit(response(None, vec![vec![b'a'; 100]; 50]), 250)
            .await
            .unwrap();
        assert_eq!(out.body.len(), 250);
        assert!(out.truncated, "the body is marked partial");
        assert!(out.size.wire <= 300, "read stopped early: {:?}", out.size);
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
            let out = read_limit(response(Some(encoding), halves), 1024)
                .await
                .unwrap();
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
    async fn a_compression_bomb_is_read_only_to_the_limit() {
        let wire = encoded("gzip", &vec![0; 4_000_000]).await;
        let chunks = wire.chunks(64).map(<[u8]>::to_vec).collect();
        let out = read_limit(response(Some("gzip"), chunks), 1000)
            .await
            .unwrap();
        assert!(out.truncated);
        assert_eq!(out.body.len(), 1000);
        assert!(
            out.size.wire < wire.len(),
            "read stopped early: {:?}",
            out.size
        );
    }

    #[tokio::test]
    async fn an_encoded_empty_body_is_empty() {
        let out = read_limit(response(Some("gzip"), Vec::new()), 64)
            .await
            .unwrap();
        assert!(out.body.is_empty() && !out.truncated);
    }

    #[tokio::test]
    async fn a_transport_error_before_the_first_encoded_byte_is_an_error() {
        let failing = stream::iter([Err::<Vec<u8>, _>(io::Error::other("connection reset"))]);
        let raw = http::Response::builder()
            .header("content-encoding", "gzip")
            .body(Body::wrap_stream(failing))
            .unwrap();
        let err = read_limit(reqwest::Response::from(raw), 64)
            .await
            .unwrap_err();
        assert!(matches!(err, SendError::ReadBody(_)), "{err}");
    }

    #[tokio::test]
    async fn a_corrupt_encoding_is_an_error() {
        let err = read_limit(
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
    async fn unknown_encodings_are_kept_as_received() {
        for encoding in ["compress", "gzip, compress"] {
            let out = read_limit(response(Some(encoding), vec![b"raw".to_vec()]), 64)
                .await
                .unwrap();
            assert_eq!(out.body, b"raw", "{encoding}");
        }
    }

    #[tokio::test]
    async fn encoding_tokens_are_case_insensitive_and_stacked_layers_come_off() {
        let text = b"stacked layers of encoding, undone in reverse";
        let out = read_limit(
            response(Some("GZIP"), vec![encoded("gzip", text).await]),
            1024,
        )
        .await
        .unwrap();
        assert_eq!(out.body, text, "upper-case GZIP decodes");

        // `gzip, br`: gzip applied first, brotli over it.
        let wire = encoded("br", &encoded("gzip", text).await).await;
        let out = read_limit(response(Some("gzip, br"), vec![wire]), 1024)
            .await
            .unwrap();
        assert_eq!(out.body, text, "stacked gzip+br decodes");
    }

    #[tokio::test]
    async fn header_values_that_are_not_utf8_are_kept() {
        let raw = http::Response::builder()
            .header("x-raw", &b"caf\xe9"[..])
            .header("set-cookie", "a=1")
            .header("set-cookie", "b=2")
            .body(Body::from(Vec::new()))
            .unwrap();
        let out = read_limit(reqwest::Response::from(raw), 64).await.unwrap();
        assert_eq!(out.headers.get("x-raw"), Some("caf\u{fffd}"));
        assert_eq!(
            out.headers.get_all("set-cookie").collect::<Vec<_>>(),
            ["a=1", "b=2"]
        );
    }
}
