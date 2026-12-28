//! Developer experience & resilience utilities:
//!
//! - [`CrashGuard`]: detects consecutive unclean startups and recommends
//!   automatic Safe Mode recovery.
//! - [`DevWatcher`]: lightweight polling snapshot watcher for local dev
//!   extension directories (zero extra watcher crates).
//! - Offline rollback archive cache (`save_rollback_archive` /
//!   `restore_rollback_archive`) so rollbacks succeed without network access.
//! - Pre-filled bug report URL builder (`build_bug_report_url`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::UNIX_EPOCH;

use crate::error::{ExtensionError, Result};
use crate::manifest::valid_extension_id;

/// Number of consecutive unclean starts before automatic Safe Mode triggers.
pub const CRASH_LOOP_THRESHOLD: u32 = 3;

/// Number of consecutive runtime failures before a single extension is
/// quarantined (paused on its own without disabling other extensions).
pub const EXTENSION_FAILURE_THRESHOLD: u32 = 3;

#[derive(Debug, Default, Clone)]
struct FailureState {
    count: u32,
    last_reason: String,
    quarantined: bool,
}

static EXT_FAILURES: LazyLock<Mutex<BTreeMap<String, FailureState>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// Record a runtime failure for a single extension. Returns `true` when that
/// extension crosses [`EXTENSION_FAILURE_THRESHOLD`] and becomes quarantined
/// (other extensions remain completely unaffected).
pub fn record_extension_failure(extension_id: &str, reason: &str) -> bool {
    let mut map = EXT_FAILURES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let entry = map.entry(extension_id.to_owned()).or_default();
    entry.count = entry.count.saturating_add(1);
    entry.last_reason = reason.chars().take(256).collect();
    if entry.count >= EXTENSION_FAILURE_THRESHOLD {
        entry.quarantined = true;
    }
    entry.quarantined
}

/// Clear failure tracking and quarantine status for a single extension.
pub fn record_extension_success(extension_id: &str) {
    let mut map = EXT_FAILURES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    map.remove(extension_id);
}

/// Whether `extension_id` is currently quarantined due to repeated failures.
pub fn is_extension_quarantined(extension_id: &str) -> bool {
    EXT_FAILURES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(extension_id)
        .is_some_and(|entry| entry.quarantined)
}

/// Last recorded failure reason for a quarantined extension.
pub fn extension_quarantine_reason(extension_id: &str) -> Option<String> {
    EXT_FAILURES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(extension_id)
        .filter(|entry| entry.quarantined)
        .map(|entry| entry.last_reason.clone())
}

/// Tracks unclean startups across launches to auto-enable Safe Mode on crash loops.
#[derive(Debug, Clone)]
pub struct CrashGuard {
    marker_path: PathBuf,
}

impl CrashGuard {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            marker_path: state_dir.join("extension_crash_count"),
        }
    }

    /// Record a startup attempt. Returns `true` when consecutive unclean
    /// starts reached [`CRASH_LOOP_THRESHOLD`] (caller should enter Safe Mode).
    pub fn begin_launch(&self) -> bool {
        let count = self.read_count().saturating_add(1);
        if let Some(parent) = self.marker_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&self.marker_path, count.to_string());
        count >= CRASH_LOOP_THRESHOLD
    }

    /// Clear the crash counter once the app starts cleanly or exits normally.
    pub fn mark_healthy(&self) {
        let _ = std::fs::remove_file(&self.marker_path);
    }

    /// Current consecutive unclean start count.
    pub fn read_count(&self) -> u32 {
        std::fs::read_to_string(&self.marker_path)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }
}

/// Polling change detector for a local dev extension directory.
#[derive(Debug, Clone)]
pub struct DevWatcher {
    dir: PathBuf,
    snapshot: BTreeMap<PathBuf, (u64, u64)>,
}

impl DevWatcher {
    /// Start watching `dir` (takes initial file size + mtime snapshot).
    pub fn new(dir: PathBuf) -> Self {
        let snapshot = snapshot_dir(&dir);
        Self { dir, snapshot }
    }

    /// Directory being watched.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Returns `true` if any file was added, removed, resized, or modified
    /// since the last check (and updates the stored snapshot).
    pub fn poll_changed(&mut self) -> bool {
        let current = snapshot_dir(&self.dir);
        let changed = current != self.snapshot;
        if changed {
            self.snapshot = current;
        }
        changed
    }
}

fn snapshot_dir(dir: &Path) -> BTreeMap<PathBuf, (u64, u64)> {
    let mut out = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().and_then(|n| n.to_str()) == Some(".git") {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(&path)
            && meta.is_file()
        {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            out.insert(path, (meta.len(), mtime));
        }
    }
    out
}

/// Cache a verified release archive locally so rollback works offline.
pub fn save_rollback_archive(
    extensions_dir: &Path,
    extension_id: &str,
    version: &str,
    archive_bytes: &[u8],
) -> Result<PathBuf> {
    if !valid_extension_id(extension_id) {
        return Err(ExtensionError::InvalidId(extension_id.to_owned()));
    }
    let dir = extensions_dir.join(".rollback").join(extension_id);
    std::fs::create_dir_all(&dir).map_err(|e| ExtensionError::Io {
        path: dir.clone(),
        source: e,
    })?;
    let path = dir.join(format!("{version}.nyawit-ext"));
    let tmp = dir.join(format!("{version}.nyawit-ext.tmp"));
    std::fs::write(&tmp, archive_bytes).map_err(|e| ExtensionError::Io {
        path: tmp.clone(),
        source: e,
    })?;
    std::fs::rename(&tmp, &path).map_err(|e| ExtensionError::Io {
        path: path.clone(),
        source: e,
    })?;
    Ok(path)
}

/// Read a previously cached rollback archive for offline restoration.
pub fn load_rollback_archive(
    extensions_dir: &Path,
    extension_id: &str,
    version: &str,
) -> Result<Vec<u8>> {
    if !valid_extension_id(extension_id) {
        return Err(ExtensionError::InvalidId(extension_id.to_owned()));
    }
    let path = extensions_dir
        .join(".rollback")
        .join(extension_id)
        .join(format!("{version}.nyawit-ext"));
    std::fs::read(&path).map_err(|e| ExtensionError::Io { path, source: e })
}

/// Build a pre-filled GitHub issue URL for reporting an extension bug.
pub fn build_bug_report_url(
    repo_url: &str,
    extension_id: &str,
    extension_version: &str,
    app_version: &str,
    recent_logs: &[(String, String)],
) -> String {
    let base = repo_url.trim_end_matches('/');
    let title = format!("Extension bug: {extension_id} v{extension_version}");
    let log_excerpt = if recent_logs.is_empty() {
        "(no logs)".to_owned()
    } else {
        recent_logs
            .iter()
            .rev()
            .take(10)
            .rev()
            .map(|(level, msg)| format!("[{level}] {msg}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let body = format!(
        "Extension: `{extension_id}` v{extension_version}\nApp: Nyawit API v{app_version}\nOS: {}\n\nRecent logs:\n```\n{log_excerpt}\n```\n",
        std::env::consts::OS
    );
    format!(
        "{base}/issues/new?title={}&body={}",
        percent_encode(&title),
        percent_encode(&body)
    )
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_guard_triggers_safe_mode_on_repeated_unclean_starts() {
        let root = std::env::temp_dir().join(format!("nyawit-crash-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let guard = CrashGuard::new(&root);
        assert!(!guard.begin_launch());
        assert!(!guard.begin_launch());
        assert!(guard.begin_launch());
        guard.mark_healthy();
        assert_eq!(guard.read_count(), 0);
        assert!(!guard.begin_launch());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dev_watcher_detects_edits_and_rollback_cache_works_offline() {
        let root = std::env::temp_dir().join(format!("nyawit-dx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("mkdir");
        let file = root.join("extension.toml");
        std::fs::write(&file, "a = 1").expect("write");
        let mut watcher = DevWatcher::new(root.clone());
        assert!(!watcher.poll_changed());
        std::fs::write(&file, "a = 12345").expect("modify");
        assert!(watcher.poll_changed());
        assert!(!watcher.poll_changed());

        save_rollback_archive(&root, "dev.dx.ext", "0.1.0", b"archive-bytes").expect("save");
        let restored = load_rollback_archive(&root, "dev.dx.ext", "0.1.0").expect("load");
        assert_eq!(restored, b"archive-bytes");

        let url = build_bug_report_url(
            "https://github.com/nyawit-dev/nyawit-extensions",
            "dev.dx.ext",
            "0.1.0",
            "0.9.0",
            &[("error".to_owned(), "boom".to_owned())],
        );
        assert!(url.starts_with("https://github.com/nyawit-dev/nyawit-extensions/issues/new?"));
        assert!(url.contains("dev.dx.ext"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn per_extension_quarantine_isolates_only_the_failing_extension() {
        let bad = "dev.iso.bad";
        let good = "dev.iso.good";
        record_extension_success(bad);
        record_extension_success(good);

        assert!(!record_extension_failure(bad, "trap 1"));
        assert!(!record_extension_failure(bad, "trap 2"));
        assert!(!is_extension_quarantined(bad));
        assert!(record_extension_failure(bad, "trap 3"));
        assert!(is_extension_quarantined(bad));
        assert_eq!(extension_quarantine_reason(bad).as_deref(), Some("trap 3"));
        assert!(!is_extension_quarantined(good));

        record_extension_success(bad);
        assert!(!is_extension_quarantined(bad));
    }
}
