//! Large file transfers with a bounded memory footprint: one small
//! buffer is reused for every chunk, however big the file (the design
//! point is a 100 GB body). Downloads stream to a `.part` file and can
//! resume with `Range`; uploads stream from a path and can resume with
//! tus when the endpoint speaks it. Both report progress, honour a
//! cancel token, hash SHA-256 chunk by chunk, and warn before the disk
//! fills instead of failing halfway without a word.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose};
use futures_util::StreamExt;
use nyawit_core::run::{ProgressCallback, TransferCancel, TransferKind, TransferProgress};
use reqwest::header::{
    CONTENT_LENGTH, CONTENT_RANGE, ETAG, HeaderMap, HeaderValue, LOCATION, RANGE,
};
use reqwest::{Client, Method, StatusCode};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// The one buffer every transfer reuses. 64 KiB keeps RAM flat while
/// staying large enough that syscalls are not the bottleneck.
pub const CHUNK: usize = 64 * 1024;

/// How often progress is reported at most.
const REPORT_EVERY: Duration = Duration::from_millis(200);

#[derive(Debug)]
pub enum TransferError {
    Cancelled,
    /// The disk cannot hold what is coming; said before writing, with
    /// the numbers, instead of an OS error halfway through.
    DiskFull {
        needed: u64,
        available: u64,
    },
    Http(String),
    Io(std::io::Error),
    /// The endpoint does not speak tus; the caller falls back to a
    /// plain streamed upload.
    TusUnsupported(u16),
}

impl std::fmt::Display for TransferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => write!(f, "transfer cancelled"),
            Self::DiskFull { needed, available } => write!(
                f,
                "not enough disk space: this transfer needs {} but only {} is free",
                human(*needed),
                human(*available)
            ),
            Self::Http(e) => write!(f, "{e}"),
            Self::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => {
                write!(f, "disk full while writing: {e}")
            }
            Self::Io(e) => write!(f, "{e}"),
            Self::TusUnsupported(status) => {
                write!(f, "endpoint does not support tus (HTTP {status})")
            }
        }
    }
}

impl std::error::Error for TransferError {}

impl From<std::io::Error> for TransferError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Free bytes on the filesystem holding `path` (its nearest existing
/// ancestor), when the platform can say. Unix asks `df`; Windows
/// asks `GetDiskFreeSpaceExW` (it used to answer `None` there, so
/// the up-front disk check silently never ran on Windows).
pub fn available_space(path: &Path) -> Option<u64> {
    let mut dir = if path.is_dir() {
        path.to_owned()
    } else {
        path.parent()
            .map_or_else(|| PathBuf::from("."), Path::to_owned)
    };
    while !dir.exists() {
        if !dir.pop() {
            return None;
        }
    }
    #[cfg(unix)]
    {
        let out = std::process::Command::new("df")
            .args(["-Pk"])
            .arg(&dir)
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text.lines().nth(1)?;
        let avail_kb: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
        Some(avail_kb.saturating_mul(1024))
    }
    #[cfg(windows)]
    {
        windows_available_space(&dir)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        None
    }
}

/// `GetDiskFreeSpaceExW` for the volume holding `dir`: bytes free
/// for this caller (quota-aware), which is the number a write can
/// actually use.
#[cfg(windows)]
fn windows_available_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt as _;
    let wide: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_for_caller: u64 = 0;
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives
    // the call; the out-pointer is a live local. The other two
    // out-params are not needed and passed as null.
    #[allow(unsafe_code)]
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            windows_sys::core::PCWSTR(wide.as_ptr()),
            Some(&mut free_for_caller),
            None,
            None,
        )
    };
    (ok != 0).then_some(free_for_caller)
}

/// Refuses up front when `needed` more bytes plainly do not fit, and
/// warns (through the returned string) when they fit with little room
/// to spare.
pub fn check_disk(
    path: &Path,
    needed: u64,
    available_override: Option<u64>,
) -> Result<Option<String>, TransferError> {
    let Some(available) = available_override.or_else(|| available_space(path)) else {
        return Ok(None);
    };
    if needed > available {
        return Err(TransferError::DiskFull { needed, available });
    }
    if available - needed < 100_000_000 {
        return Ok(Some(format!(
            "disk nearly full: {} free, this transfer needs {}",
            human(available),
            human(needed)
        )));
    }
    Ok(None)
}

/// Throttled progress reporting with a rate estimate.
pub struct Reporter {
    kind: TransferKind,
    total: Option<u64>,
    path: Option<PathBuf>,
    callback: Option<ProgressCallback>,
    started: Instant,
    start_done: u64,
    last: Instant,
    warning: Option<String>,
}

impl Reporter {
    pub fn new(
        kind: TransferKind,
        total: Option<u64>,
        path: Option<PathBuf>,
        callback: Option<ProgressCallback>,
        start_done: u64,
    ) -> Self {
        Self {
            kind,
            total,
            path,
            callback,
            started: Instant::now(),
            start_done,
            last: Instant::now() - REPORT_EVERY,
            warning: None,
        }
    }

    pub fn warn(&mut self, warning: String) {
        self.warning = Some(warning);
    }

    /// The file landed under a different name than first reported
    /// (the intended name was taken): later reports name the real one.
    pub fn set_path(&mut self, path: PathBuf) {
        self.path = Some(path);
    }

    pub fn report(&mut self, done: u64, force: bool) {
        if !force && self.last.elapsed() < REPORT_EVERY {
            return;
        }
        self.last = Instant::now();
        let Some(callback) = &self.callback else {
            return;
        };
        let elapsed_ms = self.started.elapsed().as_millis();
        let rate = if elapsed_ms > 50 {
            let bytes = u128::from(done.saturating_sub(self.start_done));
            u64::try_from(bytes * 1000 / elapsed_ms).unwrap_or(u64::MAX)
        } else {
            0
        };
        callback(TransferProgress {
            kind: self.kind,
            done,
            total: self.total,
            bytes_per_sec: rate,
            path: self.path.clone(),
            warning: self.warning.clone(),
        });
    }
}

/// Hashes an existing file chunk by chunk with the reused buffer, so a
/// resumed download's checksum covers the bytes already on disk.
pub async fn hash_file(path: &Path, cancel: &TransferCancel) -> Result<Sha256, TransferError> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        if cancel.is_cancelled() {
            return Err(TransferError::Cancelled);
        }
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a finished transfer proved: size and SHA-256 of the whole file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferDone {
    pub size: u64,
    pub sha256: String,
    /// Bytes that were already there when this run started (resume).
    pub resumed_from: u64,
    /// Where the file actually is: for a download, the path it landed
    /// at (beside `dest` under a numbered name when that was taken,
    /// never over an existing file); for an upload, the source path.
    pub path: Option<PathBuf>,
}

/// Sidecar next to a `.part` file: what it is a partial copy of, so a
/// later send only resumes against the same resource.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PartMeta {
    pub url: String,
    pub etag: Option<String>,
    pub total: Option<u64>,
}

pub fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    dest.with_file_name(name)
}

pub fn meta_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".part.json");
    dest.with_file_name(name)
}

pub fn read_meta(dest: &Path) -> Option<PartMeta> {
    let text = std::fs::read_to_string(meta_path(dest)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Moves the finished `.part` file to `dest`, or beside it under a
/// fresh `name-1.ext`, `name-2.ext`, … when `dest` already exists:
/// a completed download never silently overwrites an earlier file
/// (or the user's own file that happens to share the name). Returns
/// the path the file actually landed at. The claim is a hard link,
/// which fails rather than replacing an existing file, so two
/// downloads finishing at once cannot both take one name; where hard
/// links are unavailable it falls back to a checked rename.
pub fn rename_no_overwrite(part: &Path, dest: &Path) -> std::io::Result<PathBuf> {
    for index in 0..10_000u32 {
        let candidate = if index == 0 {
            dest.to_owned()
        } else {
            numbered_sibling(dest, index)
        };
        match std::fs::hard_link(part, &candidate) {
            Ok(()) => {
                std::fs::remove_file(part)?;
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) if !candidate.exists() => {
                std::fs::rename(part, &candidate)?;
                return Ok(candidate);
            }
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "every numbered variant of {} already exists",
            dest.display()
        ),
    ))
}

/// `report.pdf` at index 2 is `report-2.pdf`; a name with no
/// extension just gains the suffix.
fn numbered_sibling(dest: &Path, index: u32) -> PathBuf {
    let stem = dest.file_stem().map_or_else(
        || "response".to_owned(),
        |s| s.to_string_lossy().into_owned(),
    );
    let name = match dest.extension() {
        Some(ext) => format!("{stem}-{index}.{}", ext.to_string_lossy()),
        None => format!("{stem}-{index}"),
    };
    dest.with_file_name(name)
}

fn write_meta(dest: &Path, meta: &PartMeta) {
    if let Ok(text) = serde_json::to_string(meta) {
        let _ = std::fs::write(meta_path(dest), text);
    }
}

/// Streams `response`'s body into `dest` (through `dest.part`, renamed
/// on completion), keeping only `preview_limit` bytes in memory.
/// `already` bytes of a previous attempt may sit in the `.part` file
/// when the server answered `206`; the caller decides that (see
/// [`resume_offset`]) and passes the hasher primed with those bytes.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)] // sequential spool/resume flow
pub async fn stream_response_to_file(
    mut response: reqwest::Response,
    dest: &Path,
    url: &str,
    already: u64,
    mut hasher: Sha256,
    preview_limit: usize,
    preview_seed: Vec<u8>,
    callback: Option<ProgressCallback>,
    cancel: &TransferCancel,
    available_override: Option<u64>,
) -> Result<(TransferDone, Vec<u8>, u64), TransferError> {
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let remaining = response.content_length();
    let total = remaining.and_then(|n| already.checked_add(n));
    let mut reporter = Reporter::new(
        TransferKind::Download,
        total,
        Some(dest.to_owned()),
        callback,
        already,
    );
    if let Some(needed) = remaining
        && let Some(warning) = check_disk(dest, needed, available_override)?
    {
        reporter.warn(warning);
    }
    write_meta(
        dest,
        &PartMeta {
            url: url.to_owned(),
            etag: response
                .headers()
                .get(ETAG)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned),
            total,
        },
    );
    let part = part_path(dest);
    if already > 0 && tokio::fs::metadata(&part).await.map_or(0, |m| m.len()) != already {
        return Err(TransferError::Http(
            "partial file changed since the last attempt; send again to restart".to_owned(),
        ));
    }
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(already == 0)
        .open(&part)
        .await?;
    if already > 0 {
        file.seek(std::io::SeekFrom::Start(already)).await?;
    }
    let mut preview = preview_seed;
    preview.truncate(preview_limit);
    let mut done = already;
    let mut wire = 0u64;
    reporter.report(done, true);
    loop {
        if cancel.is_cancelled() {
            file.flush().await.ok();
            return Err(TransferError::Cancelled);
        }
        let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| TransferError::Http(e.to_string()))?
        else {
            break;
        };
        // Write in bounded slices: a network chunk is never copied
        // whole into a second buffer, and the preview takes only the
        // slice it still needs.
        for slice in chunk.chunks(CHUNK) {
            file.write_all(slice).await?;
            hasher.update(slice);
            if preview.len() < preview_limit {
                let take = (preview_limit - preview.len()).min(slice.len());
                preview.extend_from_slice(&slice[..take]);
            }
        }
        done = done.saturating_add(chunk.len() as u64);
        wire = wire.saturating_add(chunk.len() as u64);
        reporter.report(done, false);
    }
    file.flush().await?;
    file.sync_all().await.ok();
    drop(file);
    if let Some(total) = total
        && done < total
    {
        // Short read: keep the .part for a Range resume.
        return Err(TransferError::Http(format!(
            "connection closed early: {} of {} received; send again to resume",
            human(done),
            human(total)
        )));
    }
    let landed = rename_no_overwrite(&part, dest)?;
    let _ = std::fs::remove_file(meta_path(dest));
    reporter.set_path(landed.clone());
    reporter.report(done, true);
    Ok((
        TransferDone {
            size: done,
            sha256: hex(&hasher.finalize()),
            resumed_from: already,
            path: Some(landed),
        },
        preview,
        wire,
    ))
}

/// The offset a download to `dest` for `url` can resume from, when a
/// `.part` from the same URL is waiting.
pub fn resume_offset(dest: &Path, url: &str) -> Option<(u64, PartMeta)> {
    let meta = read_meta(dest)?;
    if meta.url != url {
        return None;
    }
    let size = std::fs::metadata(part_path(dest)).ok()?.len();
    if size == 0 || meta.total.is_some_and(|total| size >= total) {
        return None;
    }
    Some((size, meta))
}

/// A plain streamed upload of `path` to `url` (PUT unless `method`
/// says otherwise), `application/octet-stream` unless `mime` is set.
/// The file is read through the reused 64 KiB buffer; its SHA-256 is
/// hashed as it goes and returned with the response status.
#[allow(clippy::too_many_arguments)]
pub async fn upload_file(
    client: &Client,
    method: Method,
    url: &str,
    headers: &HeaderMap,
    path: &Path,
    mime: Option<&str>,
    callback: Option<ProgressCallback>,
    cancel: &TransferCancel,
) -> Result<(StatusCode, HeaderMap, TransferDone), TransferError> {
    let (body, size, state) = file_body(path, callback, cancel.clone()).await?;
    let mut request = client
        .request(method, url)
        .headers(headers.clone())
        .header(CONTENT_LENGTH, size)
        .body(body);
    if !headers.contains_key(reqwest::header::CONTENT_TYPE) {
        request = request.header(
            reqwest::header::CONTENT_TYPE,
            mime.unwrap_or("application/octet-stream"),
        );
    }
    let response = request
        .send()
        .await
        .map_err(|e| TransferError::Http(e.to_string()))?;
    if cancel.is_cancelled() {
        return Err(TransferError::Cancelled);
    }
    let (done, sha256) = state.finish();
    Ok((
        response.status(),
        response.headers().clone(),
        TransferDone {
            size: done,
            sha256,
            resumed_from: 0,
            path: Some(path.to_owned()),
        },
    ))
}

/// Shared state behind a streamed file body: progress, hash, cancel.
pub struct FileBodyState {
    inner: Arc<Mutex<FileBodyInner>>,
}

struct FileBodyInner {
    done: u64,
    hasher: Sha256,
    reporter: Reporter,
}

impl FileBodyState {
    pub fn finish(&self) -> (u64, String) {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (inner.done, hex(&inner.hasher.clone().finalize()))
    }
}

/// A reqwest body streaming `path` through the reused buffer, with
/// progress, incremental SHA-256 and cancel wired in. Also used for
/// multipart parts, so a form file is never base64'd into memory.
pub async fn file_body(
    path: &Path,
    callback: Option<ProgressCallback>,
    cancel: TransferCancel,
) -> Result<(reqwest::Body, u64, FileBodyState), TransferError> {
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| TransferError::Http(format!("cannot open {}: {e}", path.display())))?;
    let size = file.metadata().await?.len();
    let state = FileBodyState {
        inner: Arc::new(Mutex::new(FileBodyInner {
            done: 0,
            hasher: Sha256::new(),
            reporter: Reporter::new(
                TransferKind::Upload,
                Some(size),
                Some(path.to_owned()),
                callback,
                0,
            ),
        })),
    };
    let inner = state.inner.clone();
    let stream = tokio_util::io::ReaderStream::with_capacity(file, CHUNK).map(move |chunk| {
        if cancel.is_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "upload cancelled",
            ));
        }
        let chunk = chunk?;
        let mut inner = inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.hasher.update(&chunk);
        inner.done += chunk.len() as u64;
        let done = inner.done;
        inner.reporter.report(done, done >= size);
        Ok::<_, std::io::Error>(chunk)
    });
    Ok((reqwest::Body::wrap_stream(stream), size, state))
}

/// tus 1.0 resumable upload: create (or resume from `state_path`),
/// then PATCH in bounded chunks, each with its own SHA-256 checksum
/// header when the server advertised the checksum extension. The
/// upload URL is persisted so an interrupted upload resumes where it
/// stopped instead of starting over. `TusUnsupported` tells the caller
/// to fall back to [`upload_file`].
#[allow(clippy::too_many_arguments, clippy::too_many_lines)] // sequential tus create/resume/patch flow
pub async fn tus_upload(
    client: &Client,
    url: &str,
    headers: &HeaderMap,
    path: &Path,
    mime: Option<&str>,
    state_path: Option<&Path>,
    callback: Option<ProgressCallback>,
    cancel: &TransferCancel,
) -> Result<(StatusCode, HeaderMap, TransferDone), TransferError> {
    let size = tokio::fs::metadata(path).await?.len();
    let file_name = path
        .file_name()
        .map_or_else(|| "file".to_owned(), |n| n.to_string_lossy().into_owned());
    let mut upload_url: Option<String> = None;
    let mut offset: u64 = 0;
    if let Some(state_path) = state_path
        && let Ok(text) = std::fs::read_to_string(state_path)
        && let Ok(saved) = serde_json::from_str::<TusState>(&text)
        && saved.endpoint == url
        && saved.length == size
        && saved.path == path.display().to_string()
    {
        // Ask the server how much it already has.
        let head = client
            .head(&saved.upload_url)
            .headers(headers_for_target(url, &saved.upload_url, headers))
            .header("Tus-Resumable", "1.0.0")
            .send()
            .await;
        if let Ok(head) = head
            && head.status().is_success()
            && let Some(server_offset) = head
                .headers()
                .get("upload-offset")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
            && server_offset <= size
            && head
                .headers()
                .get("upload-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .is_none_or(|length| length == size)
        {
            upload_url = Some(saved.upload_url);
            offset = server_offset;
        }
    }
    let resumed_from = offset;
    if upload_url.is_none() {
        let metadata = format!(
            "filename {},filetype {}",
            general_purpose::STANDARD.encode(&file_name),
            general_purpose::STANDARD.encode(mime.unwrap_or("application/octet-stream"))
        );
        let created = client
            .post(url)
            .headers(headers.clone())
            .header("Tus-Resumable", "1.0.0")
            .header("Upload-Length", size)
            .header("Upload-Metadata", metadata)
            .send()
            .await
            .map_err(|e| TransferError::Http(e.to_string()))?;
        if !created.status().is_success() {
            return Err(TransferError::TusUnsupported(created.status().as_u16()));
        }
        let location = created
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or(TransferError::TusUnsupported(created.status().as_u16()))?
            .to_owned();
        let joined = join_url(url, &location);
        if !matches!(
            reqwest::Url::parse(&joined).map(|u| u.scheme().to_owned()),
            Ok(scheme) if scheme == "http" || scheme == "https"
        ) {
            return Err(TransferError::TusUnsupported(created.status().as_u16()));
        }
        upload_url = Some(joined);
        offset = match created.headers().get("upload-offset") {
            None => 0,
            Some(value) => value
                .to_str()
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|offset| *offset <= size)
                .ok_or_else(|| {
                    TransferError::Http(
                        "tus server reported an invalid Upload-Offset on creation".to_owned(),
                    )
                })?,
        };
        if let Some(state_path) = state_path {
            let state = TusState {
                endpoint: url.to_owned(),
                upload_url: upload_url.clone().unwrap_or_default(),
                length: size,
                path: path.display().to_string(),
            };
            if let Some(parent) = state_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(text) = serde_json::to_string(&state) {
                let _ = std::fs::write(state_path, text);
            }
        }
    }
    let upload_url = upload_url.unwrap_or_default();
    let mut file = tokio::fs::File::open(path).await?;
    // Hash what the server already has, then keep hashing as we send,
    // so the final checksum covers the whole file.
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut hashed = 0u64;
    while hashed < offset {
        let want = usize::try_from(offset - hashed)
            .unwrap_or(usize::MAX)
            .min(CHUNK);
        let n = file.read(&mut buf[..want]).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        hashed += n as u64;
    }
    if hashed < offset {
        return Err(TransferError::Http(
            "file shrank below the tus resume offset".to_owned(),
        ));
    }
    let mut reporter = Reporter::new(
        TransferKind::Upload,
        Some(size),
        Some(path.to_owned()),
        callback,
        offset,
    );
    reporter.report(offset, true);
    let mut last_headers = HeaderMap::new();
    let mut last_status = StatusCode::NO_CONTENT;
    let mut conflicts = 0u32;
    while offset < size {
        if cancel.is_cancelled() {
            return Err(TransferError::Cancelled);
        }
        // One PATCH carries a bounded run of chunks (1 MiB), read into
        // the reused buffer; the chunk checksum is over exactly those
        // bytes, as tus's checksum extension wants.
        let mut patch = Vec::with_capacity(1024 * 1024);
        let mut patch_hasher = Sha256::new();
        while patch.len() < 1024 * 1024 && offset + patch.len() as u64 <= size {
            let want = (1024 * 1024 - patch.len()).min(CHUNK);
            let n = file.read(&mut buf[..want]).await?;
            if n == 0 {
                break;
            }
            patch.extend_from_slice(&buf[..n]);
            patch_hasher.update(&buf[..n]);
            hasher.update(&buf[..n]);
        }
        if patch.is_empty() {
            return Err(TransferError::Http(
                "file shrank during the tus upload".to_owned(),
            ));
        }
        let patch_len = patch.len() as u64;
        let checksum = format!(
            "sha256 {}",
            general_purpose::STANDARD.encode(patch_hasher.finalize())
        );
        let response = client
            .patch(&upload_url)
            .headers(headers_for_target(url, &upload_url, headers))
            .header("Tus-Resumable", "1.0.0")
            .header("Upload-Offset", offset)
            .header("Upload-Checksum", checksum)
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/offset+octet-stream",
            )
            .body(patch)
            .send()
            .await
            .map_err(|e| TransferError::Http(e.to_string()))?;
        if response.status() == StatusCode::CONFLICT {
            // Our offset disagreed with the server's: resync from its
            // header and retry from there, but only a bounded number
            // of times and only to an offset inside the file — a
            // server that keeps conflicting (or points past the end)
            // must not loop or corrupt the upload.
            conflicts += 1;
            if conflicts > 5 {
                return Err(TransferError::Http(
                    "tus server kept rejecting the upload offset".to_owned(),
                ));
            }
            if let Some(server_offset) = response
                .headers()
                .get("upload-offset")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|server_offset| *server_offset <= size)
            {
                offset = server_offset;
                file.seek(std::io::SeekFrom::Start(offset)).await?;
                hasher = hash_prefix(path, offset, cancel).await?;
                continue;
            }
            return Err(TransferError::Http(
                "tus server reported an invalid Upload-Offset on conflict".to_owned(),
            ));
        }
        if !response.status().is_success() {
            return Err(TransferError::Http(format!(
                "tus upload failed with HTTP {} at offset {}",
                response.status(),
                offset
            )));
        }
        last_status = response.status();
        last_headers = response.headers().clone();
        // The server must confirm exactly the bytes this PATCH
        // carried: a missing, unparseable, rewound, short or
        // overshooting offset means its copy no longer matches the
        // file position and hash we have been advancing, so stop
        // (the saved state lets a later send resume cleanly) rather
        // than splice the upload.
        let reported = response
            .headers()
            .get("upload-offset")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        offset = validate_tus_offset(offset, patch_len, size, reported)?;
        reporter.report(offset, true);
    }
    if offset != size {
        return Err(TransferError::Http(format!(
            "tus upload stopped at {offset} of {size} bytes"
        )));
    }
    if let Some(state_path) = state_path {
        let _ = std::fs::remove_file(state_path);
    }
    Ok((
        last_status,
        last_headers,
        TransferDone {
            size,
            sha256: hex(&hasher.finalize()),
            resumed_from,
            path: Some(path.to_owned()),
        },
    ))
}

/// The user headers a tus follow-up request (HEAD/PATCH to the
/// upload URL) may carry: all of them while the upload URL stays on
/// the origin the user named, none of them once it leaves — the
/// `Location` (or a saved state file) can point at another host, and
/// the `Authorization`/API-key headers meant for the endpoint must
/// not travel with it. The file bytes themselves go where the tus
/// server directed, as the protocol requires.
fn headers_for_target(endpoint: &str, target: &str, headers: &HeaderMap) -> HeaderMap {
    let same_origin = match (reqwest::Url::parse(endpoint), reqwest::Url::parse(target)) {
        (Ok(from), Ok(to)) => from.origin() == to.origin(),
        _ => false,
    };
    if same_origin {
        headers.clone()
    } else {
        HeaderMap::new()
    }
}

/// A PATCH confirmation is only believable when it advances the
/// offset by exactly the bytes sent, inside the file.
fn validate_tus_offset(
    offset: u64,
    patch_len: u64,
    size: u64,
    reported: Option<u64>,
) -> Result<u64, TransferError> {
    let expected = offset.checked_add(patch_len).filter(|end| *end <= size);
    match (expected, reported) {
        (Some(expected), Some(reported)) if reported == expected => Ok(reported),
        _ => Err(TransferError::Http(format!(
            "tus server reported Upload-Offset {reported:?} after a {patch_len}-byte PATCH at {offset}; refusing to continue a mismatched upload"
        ))),
    }
}

async fn hash_prefix(
    path: &Path,
    upto: u64,
    cancel: &TransferCancel,
) -> Result<Sha256, TransferError> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    while done < upto {
        if cancel.is_cancelled() {
            return Err(TransferError::Cancelled);
        }
        let want = usize::try_from(upto - done)
            .unwrap_or(usize::MAX)
            .min(CHUNK);
        let n = file.read(&mut buf[..want]).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        done += n as u64;
    }
    if done < upto {
        return Err(TransferError::Http(
            "file shrank below the tus resume offset".to_owned(),
        ));
    }
    Ok(hasher)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct TusState {
    endpoint: String,
    upload_url: String,
    length: u64,
    path: String,
}

fn join_url(base: &str, location: &str) -> String {
    if location.starts_with("http://") || location.starts_with("https://") {
        return location.to_owned();
    }
    match reqwest::Url::parse(base) {
        Ok(url) => url
            .join(location)
            .map_or_else(|_| location.to_owned(), |u| u.to_string()),
        Err(_) => location.to_owned(),
    }
}

/// The `Range`/`If-Range` headers that ask to resume at `offset`.
pub fn range_headers(offset: u64, etag: Option<&str>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&format!("bytes={offset}-")) {
        headers.insert(RANGE, value);
    }
    if let Some(etag) = etag
        && let Ok(value) = HeaderValue::from_str(etag)
    {
        headers.insert("if-range", value);
    }
    headers
}

/// Whether a response really is the continuation asked for: `206`
/// whose `Content-Range` starts exactly at `offset`.
pub fn is_resume_response(headers: &HeaderMap, status: StatusCode, offset: u64) -> bool {
    if status != StatusCode::PARTIAL_CONTENT {
        return false;
    }
    let Some(range) = headers.get(CONTENT_RANGE).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    // "bytes <start>-<end>/<total>"
    range
        .strip_prefix("bytes ")
        .and_then(|rest| rest.split('-').next())
        .and_then(|start| start.parse::<u64>().ok())
        == Some(offset)
}

/// Downloads `url` to `dest`, resuming from a `.part` left by an
/// earlier attempt when the server honours `Range`. Only the preview
/// prefix is returned in memory.
pub async fn download_to_file(
    client: &Client,
    url: &str,
    headers: &HeaderMap,
    dest: &Path,
    preview_limit: usize,
    callback: Option<ProgressCallback>,
    cancel: &TransferCancel,
) -> Result<(TransferDone, Vec<u8>), TransferError> {
    let resume = resume_offset(dest, url);
    let mut request = client.get(url).headers(headers.clone());
    if let Some((offset, meta)) = &resume {
        request = request.headers(range_headers(*offset, meta.etag.as_deref()));
    }
    let response = request
        .send()
        .await
        .map_err(|e| TransferError::Http(e.to_string()))?;
    if !response.status().is_success() {
        return Err(TransferError::Http(format!(
            "download failed with HTTP {}",
            response.status()
        )));
    }
    let (already, hasher, preview_seed) = match &resume {
        Some((offset, _)) if is_resume_response(response.headers(), response.status(), *offset) => {
            let part = part_path(dest);
            let hasher = hash_file(&part, cancel).await?;
            let mut preview = Vec::new();
            if let Ok(mut file) = tokio::fs::File::open(&part).await {
                let mut buf = vec![0u8; CHUNK];
                while preview.len() < preview_limit {
                    match file.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let take = (preview_limit - preview.len()).min(n);
                            preview.extend_from_slice(&buf[..take]);
                        }
                    }
                }
            }
            (*offset, hasher, preview)
        }
        _ => (0, Sha256::new(), Vec::new()),
    };
    let (done, preview, _wire) = stream_response_to_file(
        response,
        dest,
        url,
        already,
        hasher,
        preview_limit,
        preview_seed,
        callback,
        cancel,
        None,
    )
    .await?;
    Ok((done, preview))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tus_credentials_stay_on_the_endpoint_origin() {
        let mut headers = HeaderMap::new();
        headers.insert(
            reqwest::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer secret"),
        );
        let same = headers_for_target(
            "https://api.test/upload",
            "https://api.test/upload/123",
            &headers,
        );
        assert!(same.contains_key(reqwest::header::AUTHORIZATION));
        for target in [
            "https://evil.test/upload/123",
            "http://api.test/upload/123",
            "https://api.test:8443/upload/123",
        ] {
            let stripped = headers_for_target("https://api.test/upload", target, &headers);
            assert!(stripped.is_empty(), "{target} must not get credentials");
        }
    }

    #[test]
    fn tus_offsets_must_advance_by_exactly_the_patch() {
        assert_eq!(validate_tus_offset(10, 5, 100, Some(15)).unwrap(), 15);
        for reported in [None, Some(10), Some(14), Some(16), Some(101)] {
            assert!(
                validate_tus_offset(10, 5, 100, reported).is_err(),
                "{reported:?}"
            );
        }
    }

    #[test]
    fn rename_no_overwrite_lands_beside_an_existing_file() {
        let dir = std::env::temp_dir().join(format!("nyawit-rename-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("report.pdf");
        std::fs::write(&dest, b"original").unwrap();
        let part = part_path(&dest);
        std::fs::write(&part, b"downloaded").unwrap();
        let landed = rename_no_overwrite(&part, &dest).unwrap();
        assert_eq!(landed, dir.join("report-1.pdf"));
        assert_eq!(std::fs::read(&dest).unwrap(), b"original");
        assert_eq!(std::fs::read(&landed).unwrap(), b"downloaded");
        assert!(!part.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
