//! A local crash record: one line per panic in `panic.log` in the
//! app-data directory, written by a panic hook both binaries
//! install at startup.
//!
//! The release profile is `panic = "abort"` (kept for size), so a
//! panic ends the process with no unwinding and, before this hook,
//! no record at all — a Windows GUI build has no console to show
//! the default hook's stderr line either. The hook runs before the
//! abort, so the record survives it.
//!
//! The line carries the app version, the panic location and the
//! panic message — and nothing else. No request, environment or
//! response data is collected; the message itself is passed
//! through the same credential masking as the audit log and
//! truncated, in case a panic message ever embeds a value.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use nyawit_core::secrets::mask_secret_text;

/// The crash record, in app data beside `nyawit.log`.
pub const PANIC_FILE: &str = "panic.log";
const PANIC_ROTATED_FILE: &str = "panic.log.1";
/// Past this size the record rotates to `panic.log.1` (one
/// generation kept), so a crash loop cannot fill the disk.
const PANIC_MAX_BYTES: u64 = 256 * 1024;
/// Longest panic message recorded; the rest is cut.
const MESSAGE_MAX_CHARS: usize = 512;

static PANIC_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Installs the panic hook recording into `data_dir`. Call once,
/// first thing in `main`, before anything that can panic. The
/// previous hook still runs afterwards, so stderr keeps its usual
/// panic line where a console exists. Installing twice keeps the
/// first directory.
pub fn install_panic_hook(data_dir: &Path) {
    if PANIC_DIR.set(data_dir.to_path_buf()).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = PANIC_DIR.get() {
            let location = info.location().map_or_else(
                || "unknown".to_owned(),
                |location| {
                    format!(
                        "{}:{}:{}",
                        location.file(),
                        location.line(),
                        location.column()
                    )
                },
            );
            let message = payload_message(info.payload());
            let thread = std::thread::current();
            let line = format_panic_line(
                env!("CARGO_PKG_VERSION"),
                thread.name().unwrap_or("unnamed"),
                &location,
                &message,
                nyawit_core::time::now_millis(),
            );
            append_panic_line(dir, &line);
        }
        previous(info);
    }));
}

/// The panic message as text, whatever payload type carried it.
fn payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

/// One crash-record line: version, thread, location, message.
/// The message is masked and flattened to one line; no request
/// data is ever added here.
fn format_panic_line(
    version: &str,
    thread: &str,
    location: &str,
    message: &str,
    ts_millis: i64,
) -> String {
    let masked = mask_secret_text(message);
    let flattened: String = masked
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .take(MESSAGE_MAX_CHARS)
        .collect();
    format!(
        "ts={ts_millis} version={version} thread={thread} location={location} message={flattened}\n"
    )
}

/// Appends one line to the crash record, rotating first when it
/// has grown past the cap. Best-effort and panic-free: this runs
/// inside the panic hook, where a second panic would abort
/// without the previous hook's message.
fn append_panic_line(dir: &Path, line: &str) {
    let _ = crate::data_dir::create_private_dir(dir);
    let path = dir.join(PANIC_FILE);
    if fs::metadata(&path).is_ok_and(|meta| meta.len() >= PANIC_MAX_BYTES) {
        let _ = fs::rename(&path, dir.join(PANIC_ROTATED_FILE));
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    if let Ok(mut file) = options.open(&path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_testkit::TempDir;

    #[test]
    fn a_panic_line_carries_version_location_and_a_masked_message() {
        let line = format_panic_line(
            "0.8.0",
            "main",
            "src/app/update/request.rs:42:9",
            "index out of bounds\nAuthorization: Bearer abc12345 ?api_key=k1-live",
            1_800_000_000_000,
        );
        assert!(line.contains("version=0.8.0"), "{line}");
        assert!(
            line.contains("location=src/app/update/request.rs:42:9"),
            "{line}"
        );
        assert!(line.contains("index out of bounds"), "{line}");
        assert!(
            !line.contains("abc12345"),
            "credential in panic log: {line}"
        );
        assert!(!line.contains("k1-live"), "credential in panic log: {line}");
        assert_eq!(line.matches('\n').count(), 1, "one line only: {line}");
    }

    #[test]
    fn a_long_message_is_truncated() {
        let line = format_panic_line("0.8.0", "main", "x.rs:1:1", &"a".repeat(5000), 0);
        assert!(line.len() < 700, "unbounded panic line: {}", line.len());
    }

    #[test]
    fn appending_rotates_past_the_cap() {
        let dir = TempDir::new("panic-log-rotate");
        let big = "x".repeat(usize::try_from(PANIC_MAX_BYTES).unwrap() + 1);
        fs::write(dir.path().join(PANIC_FILE), &big).unwrap();
        append_panic_line(
            dir.path(),
            "ts=1 version=0.8.0 thread=main location=x message=y\n",
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(PANIC_ROTATED_FILE)).unwrap(),
            big
        );
        let current = fs::read_to_string(dir.path().join(PANIC_FILE)).unwrap();
        assert!(current.contains("message=y"), "{current}");
    }
}
