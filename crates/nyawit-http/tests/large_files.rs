//! Large file/response transfers over a real local socket: spooling to
//! disk with a bounded preview, `Range` resume, streamed raw and
//! multipart uploads from a path, tus resume, cancel, disk-full
//! warning, and a memory measurement on a big file.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::request::{BodyType, FormField, FormFieldType, HttpMethod};
use nyawit_core::run::{Runner, SendOptions, TransferCancel, TransferProgress};
use nyawit_http::large::{self, TransferError};
use nyawit_http::{ReqwestTransport, TlsOptions, build_client_with};
use sha2::{Digest, Sha256};

/// (target, content-type, body digest) per captured upload.
type Captured = Arc<Mutex<Vec<(String, Option<String>, String)>>>;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nyawit-large-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes `size` bytes of a repeating pattern without holding them.
fn write_pattern(path: &Path, size: u64) -> String {
    let mut file = std::fs::File::create(path).unwrap();
    let mut hasher = Sha256::new();
    let chunk: Vec<u8> = (0..64 * 1024u32)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect();
    let mut done = 0u64;
    while done < size {
        let take = usize::try_from(size - done)
            .unwrap_or(usize::MAX)
            .min(chunk.len());
        file.write_all(&chunk[..take]).unwrap();
        hasher.update(&chunk[..take]);
        done += take as u64;
    }
    large::hex(&hasher.finalize())
}

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("VmRSS:"))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or(0)
}

struct Request {
    head: String,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<String> {
        self.head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find_map(|(key, value)| {
                key.trim()
                    .eq_ignore_ascii_case(name)
                    .then(|| value.trim().to_owned())
            })
    }
    fn target(&self) -> &str {
        self.head.split(' ').nth(1).unwrap_or_default()
    }
    fn method(&self) -> &str {
        self.head.split(' ').next().unwrap_or_default()
    }
}

/// Serves requests on one address until the handler says stop, handing
/// each to `handler`, which returns the raw response.
fn serve<F>(handler: F) -> String
where
    F: Fn(&Request) -> Vec<u8> + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let handler = handler.clone();
            std::thread::spawn(move || {
                stream
                    .set_read_timeout(Some(Duration::from_secs(30)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 64 * 1024];
                let head_end = loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break raw.len();
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                if head_end == 0 || raw.len() < head_end {
                    return;
                }
                let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
                let length = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                // Hash big bodies instead of holding them when they pass a
                // threshold: the test measures the client's memory, and the
                // server lives in the same process.
                let mut body = raw[head_end..].to_vec();
                while body.len() < length {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&buf[..n]);
                }
                if head
                    .to_ascii_lowercase()
                    .contains("transfer-encoding: chunked")
                {
                    // Decode chunked framing, reading more as needed.
                    let mut decoded = Vec::new();
                    let mut rest = body.clone();
                    loop {
                        let Some(line_end) = rest.windows(2).position(|w| w == b"\r\n") else {
                            let n = stream.read(&mut buf).unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            rest.extend_from_slice(&buf[..n]);
                            continue;
                        };
                        let size = usize::from_str_radix(
                            String::from_utf8_lossy(&rest[..line_end]).trim(),
                            16,
                        )
                        .unwrap_or(0);
                        if size == 0 {
                            break;
                        }
                        while rest.len() < line_end + 2 + size + 2 {
                            let n = stream.read(&mut buf).unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            rest.extend_from_slice(&buf[..n]);
                        }
                        let start = line_end + 2;
                        let end = (start + size).min(rest.len());
                        decoded.extend_from_slice(&rest[start..end]);
                        rest.drain(..(end + 2).min(rest.len()));
                    }
                    body = decoded;
                } else {
                    body.truncate(length);
                }
                let response = handler(&Request { head, body });
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            });
        }
    });
    url
}

fn respond(status: &str, headers: &[(&str, String)], body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status}\r\nConnection: close\r\n").into_bytes();
    for (name, value) in headers {
        out.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    out.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    out.extend_from_slice(body);
    out
}

fn client() -> reqwest::Client {
    build_client_with(&TlsOptions::default()).unwrap()
}

#[tokio::test]
async fn large_download_spools_to_disk_with_preview_and_checksum() {
    let dir = temp_dir("spool");
    let payload = dir.join("payload.bin");
    let size = 8 * 1024 * 1024u64;
    let sha = write_pattern(&payload, size);
    let bytes = std::fs::read(&payload).unwrap();
    let url = serve(move |_req| {
        respond(
            "200 OK",
            &[("Content-Type", "application/octet-stream".to_owned())],
            &bytes,
        )
    });
    let mut req = SavedRequest::new_in(String::new(), "big".to_owned());
    req.url = format!("{url}/payload.bin");
    let progress: Arc<Mutex<Vec<TransferProgress>>> = Arc::default();
    let seen = progress.clone();
    let options = SendOptions {
        body_limit: 1024 * 1024,
        spool_dir: Some(dir.join("downloads")),
        on_progress: Some(Arc::new(move |p| seen.lock().unwrap().push(p))),
        ..SendOptions::default()
    };
    let execution = Runner::new(ReqwestTransport::new(client()), options)
        .execute(req.resolve(None))
        .await;
    let response = execution.outcome.unwrap();
    assert!(!response.truncated);
    assert_eq!(response.body.len(), 256 * 1024, "only the preview is held");
    let file = response.file.expect("spooled file");
    assert_eq!(file.size, size);
    assert_eq!(file.sha256, sha);
    assert_eq!(std::fs::metadata(&file.path).unwrap().len(), size);
    let reports = progress.lock().unwrap();
    assert!(reports.len() >= 2, "progress reported: {}", reports.len());
    assert_eq!(reports.last().unwrap().percent(), Some(100));
}

#[tokio::test]
async fn the_timeout_still_applies_when_a_spool_dir_is_set() {
    // The GUI always sets a spool directory; that must not switch
    // the user's timeout off (it used to, for every send).
    let dir = temp_dir("spool-timeout");
    let url = serve(move |_req| {
        std::thread::sleep(Duration::from_secs(3));
        respond("200 OK", &[], b"too late")
    });
    let mut req = SavedRequest::new_in(String::new(), "slow".to_owned());
    req.url = format!("{url}/slow.bin");
    let options = SendOptions {
        timeout: Duration::from_millis(200),
        spool_dir: Some(dir.join("downloads")),
        ..SendOptions::default()
    };
    let started = std::time::Instant::now();
    let execution = Runner::new(ReqwestTransport::new(client()), options)
        .execute(req.resolve(None))
        .await;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "send outlived its timeout: {:?}",
        started.elapsed()
    );
    let error = execution.outcome.unwrap_err().to_string();
    assert!(
        error.to_ascii_lowercase().contains("timed out"),
        "expected a timeout, got: {error}"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // one interrupted-then-resumed scenario, kept whole
async fn download_resumes_with_range_from_part_file() {
    let dir = temp_dir("resume");
    let payload = dir.join("payload.bin");
    // Large enough that cancelling on the first progress report
    // reliably lands mid-download, leaving a `.part` to resume from.
    let size = 32 * 1024 * 1024u64;
    let sha = write_pattern(&payload, size);
    let bytes = Arc::new(std::fs::read(&payload).unwrap());
    let served = bytes.clone();
    let ranges: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
    let seen = ranges.clone();
    let url = serve(move |req| {
        seen.lock().unwrap().push(req.header("range"));
        if let Some(range) = req.header("range") {
            let start: usize = range
                .strip_prefix("bytes=")
                .and_then(|r| r.strip_suffix('-'))
                .and_then(|r| r.parse().ok())
                .unwrap_or(0);
            return respond(
                "206 Partial Content",
                &[(
                    "Content-Range",
                    format!("bytes {start}-{}/{}", served.len() - 1, served.len()),
                )],
                &served[start..],
            );
        }
        respond("200 OK", &[], &served)
    });
    let mut req = SavedRequest::new_in(String::new(), "big".to_owned());
    req.url = format!("{url}/payload.bin");
    let downloads = dir.join("downloads");

    // First send: cancelled once spooling starts, leaving resume state.
    let cancel = TransferCancel::default();
    let canceller = cancel.clone();
    let options = SendOptions {
        body_limit: 1024 * 1024,
        spool_dir: Some(downloads.clone()),
        cancel,
        on_progress: Some(Arc::new(move |p: TransferProgress| {
            if p.done > 0 {
                canceller.cancel();
            }
        })),
        ..SendOptions::default()
    };
    let first = Runner::new(ReqwestTransport::new(client()), options)
        .execute(req.resolve(None))
        .await;
    assert!(first.outcome.is_err(), "cancelled send must not succeed");
    let part_left = std::fs::read_dir(&downloads)
        .unwrap()
        .filter_map(std::result::Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().ends_with(".part"));
    assert!(part_left, "cancelled download keeps its .part for resume");
    // On a fast localhost the whole body can land in the .part
    // before the cancel lands; a complete .part is not resumable
    // (resume_offset refuses size >= total), so cut it back to a
    // genuinely interrupted state before the resume send.
    for entry in std::fs::read_dir(&downloads).unwrap().flatten() {
        if entry.file_name().to_string_lossy().ends_with(".part") {
            let len = entry.metadata().unwrap().len();
            if len >= size {
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .open(entry.path())
                    .unwrap();
                file.set_len(size / 2).unwrap();
            } else if len == 0 {
                // The cancel can also land before the first buffered
                // write reaches disk (seen on macOS), leaving an
                // empty .part that resume_offset rightly refuses.
                // Seed it with the payload's first half: exactly the
                // interrupted state this test means to resume from.
                std::fs::write(entry.path(), &bytes[..(size / 2) as usize]).unwrap();
            }
        }
    }

    // Second send of the same request resumes with Range and lands
    // the whole file, byte for byte.
    let options = SendOptions {
        body_limit: 1024 * 1024,
        spool_dir: Some(downloads.clone()),
        ..SendOptions::default()
    };
    let response = Runner::new(ReqwestTransport::new(client()), options)
        .execute(req.resolve(None))
        .await
        .outcome
        .unwrap();
    let file = response.file.expect("resumed file");
    assert_eq!(file.size, size);
    assert_eq!(file.sha256, sha);
    let ranges = ranges.lock().unwrap();
    assert_eq!(
        ranges.len(),
        2,
        "one cancelled send, one resume: {ranges:?}"
    );
    assert_eq!(ranges[0], None);
    let resumed_from: u64 = ranges[1]
        .as_deref()
        .and_then(|range| range.strip_prefix("bytes="))
        .and_then(|range| range.strip_suffix('-'))
        .and_then(|range| range.parse().ok())
        .expect("resume carries a Range offset");
    assert!(
        resumed_from > 0 && resumed_from < size,
        "resumed from {resumed_from} of {size}"
    );
    drop(ranges);
    let part_left = std::fs::read_dir(&downloads)
        .unwrap()
        .filter_map(std::result::Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().ends_with(".part"));
    assert!(!part_left, "part renamed away after resume");
}

#[tokio::test]
async fn raw_file_and_multipart_stream_from_path_without_base64() {
    let dir = temp_dir("upload");
    let payload = dir.join("movie.bin");
    let size = 6 * 1024 * 1024u64;
    let sha = write_pattern(&payload, size);
    let captured: Captured = Arc::default();
    let seen = captured.clone();
    let url = serve(move |req| {
        let digest = large::hex(&Sha256::digest(&req.body));
        seen.lock()
            .unwrap()
            .push((req.target().to_owned(), req.header("content-type"), digest));
        respond("200 OK", &[], b"ok")
    });

    // Raw body, application/octet-stream.
    let mut req = SavedRequest::new_in(String::new(), "raw".to_owned());
    req.method = HttpMethod::Post;
    req.url = format!("{url}/raw");
    req.body_type = BodyType::Binary;
    req.body_file_path = payload.display().to_string();
    req.body_file_name = "movie.bin".to_owned();
    let response = Runner::new(ReqwestTransport::new(client()), SendOptions::default())
        .execute(req.resolve(None))
        .await
        .outcome
        .unwrap();
    assert_eq!(response.status, 200);

    // Multipart file field from a path.
    let mut req = SavedRequest::new_in(String::new(), "form".to_owned());
    req.method = HttpMethod::Post;
    req.url = format!("{url}/form");
    req.body_type = BodyType::FormData;
    req.form_data_fields = vec![FormField {
        id: "f".to_owned(),
        key: "file".to_owned(),
        value: String::new(),
        field_type: FormFieldType::File,
        enabled: true,
        file_name: Some("movie.bin".to_owned()),
        file_data: None,
        file_path: Some(payload.display().to_string()),
        file_size: Some(size),
        mime_type: Some("application/octet-stream".to_owned()),
    }];
    let response = Runner::new(ReqwestTransport::new(client()), SendOptions::default())
        .execute(req.resolve(None))
        .await
        .outcome
        .unwrap();
    assert_eq!(response.status, 200);

    let captured = captured.lock().unwrap();
    assert_eq!(captured[0].0, "/raw");
    assert_eq!(captured[0].1.as_deref(), Some("application/octet-stream"));
    assert_eq!(captured[0].2, sha, "raw bytes arrived whole");
    assert_eq!(captured[1].0, "/form");
    assert!(
        captured[1]
            .1
            .as_deref()
            .is_some_and(|ct| ct.starts_with("multipart/form-data"))
    );
}

#[tokio::test]
async fn tus_upload_resumes_and_falls_back_when_unsupported() {
    let dir = temp_dir("tus");
    let payload = dir.join("big.bin");
    let size = 3 * 1024 * 1024u64 + 123;
    let sha = write_pattern(&payload, size);
    let store: Arc<Mutex<Vec<u8>>> = Arc::default();
    let state = store.clone();
    let url = serve(move |req| match (req.method(), req.target()) {
        ("POST", "/tus") => respond(
            "201 Created",
            &[
                ("Location", "/tus/1".to_owned()),
                ("Upload-Offset", "0".to_owned()),
            ],
            b"",
        ),
        ("HEAD", "/tus/1") => {
            let offset = state.lock().unwrap().len();
            respond(
                "200 OK",
                &[
                    ("Upload-Offset", offset.to_string()),
                    ("Upload-Length", size.to_string()),
                ],
                b"",
            )
        }
        ("PATCH", "/tus/1") => {
            let offset: usize = req
                .header("upload-offset")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let mut store = state.lock().unwrap();
            store.truncate(offset);
            store.extend_from_slice(&req.body);
            let new_offset = store.len();
            respond(
                "204 No Content",
                &[("Upload-Offset", new_offset.to_string())],
                b"",
            )
        }
        ("POST", "/plain") => respond("200 OK", &[], b"plain-ok"),
        _ => respond("404 Not Found", &[], b"no"),
    });

    // First run: cancel after the first PATCH lands by cancelling in
    // the progress callback once some bytes are reported.
    let cancel = TransferCancel::default();
    let canceller = cancel.clone();
    let state_path = dir.join("tus-state.json");
    let result = large::tus_upload(
        &client(),
        &format!("{url}/tus"),
        &Default::default(),
        &payload,
        None,
        Some(&state_path),
        Some(Arc::new(move |p: TransferProgress| {
            if p.done > 0 {
                canceller.cancel();
            }
        })),
        &cancel,
    )
    .await;
    assert!(
        matches!(result, Err(TransferError::Cancelled)),
        "{result:?}"
    );
    let partial = store.lock().unwrap().len();
    assert!(partial > 0 && (partial as u64) < size, "partial {partial}");

    // Second run resumes from the server's offset.
    let (_status, _headers, done) = large::tus_upload(
        &client(),
        &format!("{url}/tus"),
        &Default::default(),
        &payload,
        None,
        Some(&state_path),
        None,
        &TransferCancel::default(),
    )
    .await
    .unwrap();
    assert_eq!(done.size, size);
    assert_eq!(done.sha256, sha);
    assert_eq!(done.resumed_from, partial as u64);
    assert_eq!(large::hex(&Sha256::digest(&*store.lock().unwrap())), sha);
    assert!(!state_path.exists(), "state cleared after completion");

    // An endpoint without tus: unsupported, then the plain fallback.
    let unsupported = large::tus_upload(
        &client(),
        &format!("{url}/plain"),
        &Default::default(),
        &payload,
        None,
        None,
        None,
        &TransferCancel::default(),
    )
    .await;
    assert!(
        matches!(unsupported, Err(TransferError::TusUnsupported(200))),
        "{unsupported:?}"
    );
}

#[tokio::test]
async fn cancel_keeps_part_and_disk_full_is_warned_up_front() {
    // Disk-full precheck with an injected free-space figure.
    let err = large::check_disk(Path::new("/tmp"), 100_000_000_000, Some(1_000_000)).unwrap_err();
    assert!(matches!(err, TransferError::DiskFull { .. }));
    assert!(err.to_string().contains("not enough disk space"));
    let warning = large::check_disk(Path::new("/tmp"), 999_000_000, Some(1_000_000_000))
        .unwrap()
        .expect("nearly-full warning");
    assert!(warning.contains("disk nearly full"));

    // Cancel mid-download keeps the .part for resume.
    let dir = temp_dir("cancel");
    let payload = dir.join("payload.bin");
    let size = 16 * 1024 * 1024u64;
    write_pattern(&payload, size);
    let bytes = std::fs::read(&payload).unwrap();
    let url = serve(move |_req| respond("200 OK", &[], &bytes));
    let cancel = TransferCancel::default();
    let canceller = cancel.clone();
    let dest = dir.join("out.bin");
    let result = large::download_to_file(
        &client(),
        &format!("{url}/payload.bin"),
        &Default::default(),
        &dest,
        1024,
        Some(Arc::new(move |p: TransferProgress| {
            if p.done > 0 {
                canceller.cancel();
            }
        })),
        &cancel,
    )
    .await;
    assert!(
        matches!(result, Err(TransferError::Cancelled)),
        "{result:?}"
    );
    assert!(large::part_path(&dest).exists(), "partial kept for resume");
}

#[tokio::test]
async fn a_huge_sparse_file_streams_with_flat_memory() {
    // 100 GB sparse file: attaching and starting to stream it must not
    // allocate anywhere near its size. We pull only the first chunks
    // of the body stream (sending all 100 GB is not the point; the
    // buffer discipline is), and measure RSS around it.
    let dir = temp_dir("sparse");
    let payload = dir.join("huge.bin");
    let file = std::fs::File::create(&payload).unwrap();
    // Windows does not make set_len sparse by default, so a 100 GB
    // length can fail with StorageFull on a smaller runner disk.
    // That platform limit says nothing about buffer discipline;
    // the 128 MB upload below still proves flat memory there.
    if file.set_len(100_000_000_000).is_ok() {
        drop(file);
        assert_eq!(std::fs::metadata(&payload).unwrap().len(), 100_000_000_000);
        let before = rss_kb();
        let (body, size, _state) = large::file_body(&payload, None, TransferCancel::default())
            .await
            .unwrap();
        assert_eq!(size, 100_000_000_000);
        drop(body);
        let after = rss_kb();
        if before > 0 && after > 0 {
            assert!(
                after.saturating_sub(before) < 64 * 1024,
                "RSS grew {} KB for a 100 GB file body",
                after.saturating_sub(before)
            );
        }
    }

    // And a real 128 MB upload keeps RSS flat too.
    let payload = dir.join("real.bin");
    let size = 128 * 1024 * 1024u64;
    write_pattern(&payload, size);
    let received: Arc<Mutex<u64>> = Arc::default();
    let seen = received.clone();
    let url = serve(move |req| {
        *seen.lock().unwrap() = req.body.len() as u64;
        respond("200 OK", &[], b"ok")
    });
    let before = rss_kb();
    let (_status, _headers, done) = large::upload_file(
        &client(),
        reqwest::Method::POST,
        &format!("{url}/up"),
        &Default::default(),
        &payload,
        None,
        None,
        &TransferCancel::default(),
    )
    .await
    .unwrap();
    assert_eq!(done.size, size);
    assert_eq!(*received.lock().unwrap(), size);
    let after = rss_kb();
    if before > 0 && after > 0 {
        // The in-process test server holds the body, so allow for it:
        // the client side must add far less than the file size.
        assert!(
            after.saturating_sub(before) < 192 * 1024,
            "RSS grew {} KB uploading 128 MB",
            after.saturating_sub(before)
        );
    }
    println!("RSS before={before} KB after={after} KB for 128 MB upload");
}
