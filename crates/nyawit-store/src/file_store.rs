//! Local state only: session, history and the active-environment
//! choice, under `.nyawit/` in the state root.
//!
//! Collections and environments are not stored here — since the Bruno
//! model they live in their folders as `OpenCollection` YAML (see
//! [`crate::collection_folder`] and [`crate::bruno_workspace`]), and
//! the app writes those files directly. This store is what Bruno keeps
//! in its application-data folder: state that belongs to this machine,
//! never to the project. There is no database and no second copy of
//! the collection data to drift from the files.

use std::path::{Path, PathBuf};

use nyawit_core::domain::history::{HISTORY_BODY_LIMIT, HistoryEntry, HistorySummary};
use nyawit_core::store::{
    Change, HistoryStore, SessionStore, StoreError, Workspace, WorkspaceStore,
};
use nyawit_core::time::now_millis;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

const LOCAL_DIR: &str = ".nyawit";
const SESSION_FILE: &str = "session.json";
const HISTORY_FILE: &str = "history.jsonl";
const STATE_FILE: &str = "state.json";
const HISTORY_KEEP: usize = 100;
/// Total byte history tersimpan (JSONL). Batas per-entri saja tidak cukup:
/// 100 entri berbadan/file mendekati HISTORY_BODY_LIMIT bisa >1 GiB.
const HISTORY_TOTAL_LIMIT: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct FileStore {
    root: PathBuf,
    state_root: PathBuf,
}

impl FileStore {
    pub fn open(root: &Path) -> Result<Self, StoreError> {
        Self::open_with_state(root, root)
    }

    /// Opens with local state under `state_root` instead of the
    /// workspace folder — for Bruno workspaces, whose folders stay pure
    /// workspace files.
    pub fn open_with_state(root: &Path, state_root: &Path) -> Result<Self, StoreError> {
        std::fs::create_dir_all(root)
            .map_err(|e| StoreError::new(format!("cannot create {}: {e}", root.display())))?;
        std::fs::create_dir_all(state_root.join(LOCAL_DIR)).map_err(|e| {
            StoreError::new(format!(
                "cannot create {}: {e}",
                state_root.join(LOCAL_DIR).display()
            ))
        })?;
        Ok(Self {
            root: root.to_path_buf(),
            state_root: state_root.to_path_buf(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn state_root(&self) -> &Path {
        &self.state_root
    }

    fn local(&self, name: &str) -> PathBuf {
        self.state_root.join(LOCAL_DIR).join(name)
    }

    fn session_text(&self) -> Option<String> {
        std::fs::read_to_string(self.local(SESSION_FILE)).ok()
    }

    /// The active environment id this machine last chose, if any.
    pub fn active_environment(&self) -> Option<String> {
        read_state(&self.state_root).active
    }
}

impl WorkspaceStore for FileStore {
    /// No collections live here: the app merges them from their
    /// folders. The workspace snapshot is empty by design.
    fn load_workspace(&self) -> Result<Workspace, StoreError> {
        Ok(Workspace::default())
    }

    /// Collection changes persist through their folders, written by
    /// the app; the only change this store keeps is which environment
    /// is active on this machine.
    fn apply(&mut self, changes: &[Change]) -> Result<(), StoreError> {
        let mut active = read_state(&self.state_root).active;
        for change in changes {
            match change {
                Change::ActivateEnvironment { id } => active.clone_from(id),
                Change::PutEnvironment(env) if env.is_active => {
                    active = Some(env.id.clone());
                }
                Change::DeleteEnvironment { id } if active.as_deref() == Some(id) => {
                    active = None;
                }
                _ => {}
            }
        }
        write_json(&self.local(STATE_FILE), &LocalState { active })
    }
}

impl FileStore {
    fn read_history(&self) -> Vec<HistoryEntry> {
        let Ok(text) = std::fs::read_to_string(self.local(HISTORY_FILE)) else {
            return Vec::new();
        };
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| match serde_json::from_str::<HistoryEntry>(line) {
                Ok(entry) => Some(entry),
                Err(e) => {
                    log::warn!("skipping unreadable history entry: {e}");
                    None
                }
            })
            .collect()
    }

    fn write_history(&self, entries: &[HistoryEntry]) -> Result<(), StoreError> {
        let mut text = String::new();
        for entry in entries {
            text.push_str(
                &serde_json::to_string(entry).map_err(|e| StoreError::new(e.to_string()))?,
            );
            text.push('\n');
        }
        write_text(&self.local(HISTORY_FILE), &text)
    }
}

impl HistoryStore for FileStore {
    fn recent_history(&self, limit: usize) -> Result<Vec<HistoryEntry>, StoreError> {
        let mut entries = self.read_history();
        entries.sort_by_key(|e| std::cmp::Reverse(e.timestamp));
        entries.truncate(limit);
        Ok(entries)
    }

    fn append_history(&mut self, mut entry: HistoryEntry) -> Result<(), StoreError> {
        if entry.has_large_parts(HISTORY_BODY_LIMIT) {
            entry.omit_large_parts(HISTORY_BODY_LIMIT);
        }
        let mut entries = self.read_history();
        if let Some(existing) = entries.iter_mut().find(|e| e.id == entry.id) {
            *existing = entry;
        } else {
            entries.push(entry);
        }
        entries.sort_by_key(|e| e.timestamp);
        trim_history(&mut entries, HISTORY_KEEP, HISTORY_TOTAL_LIMIT);
        self.write_history(&entries)
    }

    fn clear_history(&mut self) -> Result<(), StoreError> {
        write_text(&self.local(HISTORY_FILE), "")
    }
}

impl SessionStore for FileStore {
    fn save_session<S: Serialize + ?Sized>(&mut self, session: &S) -> Result<(), StoreError> {
        let text = serde_json::to_string(session).map_err(|e| StoreError::new(e.to_string()))?;
        write_text(&self.local(SESSION_FILE), &text)
    }

    fn load_session<S: DeserializeOwned>(&self) -> Result<Option<S>, StoreError> {
        match self.session_text() {
            None => Ok(None),
            Some(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| StoreError::new(e.to_string())),
        }
    }
}

pub fn history_entry(store: &FileStore, id: &str) -> Result<Option<HistoryEntry>, String> {
    Ok(store.read_history().into_iter().find(|e| e.id == id))
}

/// Deletes the one history entry with `id`; whether it was there.
pub fn delete_history_entry(store: &FileStore, id: &str) -> Result<bool, String> {
    let mut entries = store.read_history();
    let before = entries.len();
    entries.retain(|e| e.id != id);
    if entries.len() == before {
        return Ok(false);
    }
    store
        .write_history(&entries)
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// Deletes history entries sent before `cutoff_ms`; how many went.
pub fn prune_history(store: &FileStore, cutoff_ms: i64) -> Result<usize, String> {
    let mut entries = store.read_history();
    let before = entries.len();
    entries.retain(|e| e.timestamp >= cutoff_ms);
    let removed = before - entries.len();
    if removed > 0 {
        store
            .write_history(&entries)
            .map_err(|e| e.to_string())?;
    }
    Ok(removed)
}

pub fn history_summaries(store: &FileStore, limit: usize) -> Result<Vec<HistorySummary>, String> {
    store
        .recent_history(limit)
        .map(|entries| entries.iter().map(HistoryEntry::summary).collect())
        .map_err(|e| e.to_string())
}

pub fn back_up_session(store: &FileStore) -> Result<Option<String>, String> {
    let source = store.local(SESSION_FILE);
    if !source.is_file() {
        return Ok(None);
    }
    let key = format!("session_unreadable_{}", now_millis());
    std::fs::copy(&source, store.local(&format!("{key}.json")))
        .map_err(|e| format!("cannot back up {}: {e}", source.display()))?;
    Ok(Some(key))
}

pub fn session_array_len(store: &FileStore, path: &str) -> Result<Option<usize>, String> {
    let Some(text) = store.session_text() else {
        return Ok(None);
    };
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Ok(None);
    };
    for key in path
        .trim_start_matches('$')
        .split('.')
        .filter(|k| !k.is_empty())
    {
        match value.get(key) {
            Some(next) => value = next.clone(),
            None => return Ok(None),
        }
    }
    Ok(value.as_array().map(Vec::len))
}

/// Writes via a temp file in the same directory, then renames over the
/// target: a crash never leaves a half-written state file.
pub fn atomic_write(path: &Path, content: &str) -> Result<(), StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| StoreError::new(format!("cannot create {}: {e}", parent.display())))?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, content)
        .map_err(|e| StoreError::new(format!("cannot write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, path)
        .map_err(|e| StoreError::new(format!("cannot replace {}: {e}", path.display())))
}

fn write_text(path: &Path, text: &str) -> Result<(), StoreError> {
    atomic_write(path, text)?;
    restrict_owner_only(path);
    Ok(())
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let text = serde_json::to_string_pretty(value).map_err(|e| StoreError::new(e.to_string()))?;
    write_text(path, &text)
}

#[cfg(unix)]
fn restrict_owner_only(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_owner_only(_path: &Path) {}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LocalState {
    #[serde(default)]
    active: Option<String>,
}

fn read_state(root: &Path) -> LocalState {
    std::fs::read_to_string(root.join(LOCAL_DIR).join(STATE_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Serialized size of `entry` as one history line, newline included.
fn history_line_len(entry: &HistoryEntry) -> usize {
    serde_json::to_string(entry).map_or(usize::MAX, |line| line.len() + 1)
}

/// Keep at most `keep` entries and at most `total_limit` serialized bytes,
/// dropping the oldest first. The newest entry is always kept; if it alone
/// exceeds the byte limit (many large form files), its body and files are
/// omitted the same way an oversized entry's are.
fn trim_history(entries: &mut Vec<HistoryEntry>, keep: usize, total_limit: usize) {
    if entries.len() > keep {
        entries.drain(..entries.len() - keep);
    }
    let mut total: usize = entries.iter().map(history_line_len).sum();
    while entries.len() > 1 && total > total_limit {
        total -= history_line_len(&entries[0]);
        entries.remove(0);
    }
    if total > total_limit
        && let Some(newest) = entries.last_mut()
    {
        newest.omit_large_parts(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_core::domain::collection::SavedRequest;

    fn entry(timestamp: i64, body_len: usize) -> HistoryEntry {
        let mut request = SavedRequest::new_in("c".into(), "r".into());
        request.body = "x".repeat(body_len);
        let mut entry = HistoryEntry::new(request, 200, 1);
        entry.timestamp = timestamp;
        entry
    }

    #[test]
    fn history_total_bytes_drop_the_oldest_first() {
        let mut entries = vec![entry(1, 1_000), entry(2, 1_000), entry(3, 1_000)];
        let one = history_line_len(&entries[2]);
        trim_history(&mut entries, 100, one * 2);
        assert_eq!(
            entries.iter().map(|e| e.timestamp).collect::<Vec<_>>(),
            [2, 3]
        );
    }

    #[test]
    fn a_single_oversized_newest_entry_is_kept_without_its_body() {
        let mut entries = vec![entry(1, 10_000)];
        trim_history(&mut entries, 100, 1_000);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].request.body.is_empty());
        assert_eq!(entries[0].omitted.len(), 1);
    }

    #[test]
    fn small_history_is_untouched() {
        let mut entries = vec![entry(1, 10), entry(2, 10)];
        trim_history(&mut entries, 100, HISTORY_TOTAL_LIMIT);
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|e| e.request.body.len() == 10));
    }
}
