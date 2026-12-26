//! Merge conflicts in a workspace folder: detection and resolution.
//!
//! A conflict shows up two ways, and both are reported: git's index holds
//! conflict stages (a merge or rebase stopped), or a file on disk still
//! carries `<<<<<<<` / `=======` / `>>>>>>>` markers (a merge done outside
//! the app, a diverged copy, a hand-edited file). Resolving writes the
//! chosen side back and stages it, so the next commit completes the merge.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use git2::Repository;

use super::GitError;
use super::{open, safe_relative_path};

/// Files larger than this are not scanned for markers.
const MAX_SCAN_BYTES: u64 = 2 * 1024 * 1024;

/// One conflicted file, with both sides as text. A side is `None` when
/// that side deleted the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictedFile {
    /// Path relative to the workspace folder, `/`-separated.
    pub path: String,
    /// Our side: index stage 2, or the text above `=======`.
    pub ours: Option<String>,
    /// Their side: index stage 3, or the text below `=======`.
    pub theirs: Option<String>,
    /// The common ancestor (stage 1 / diff3 `|||||||`), when known.
    pub base: Option<String>,
    /// The working-tree text as it stands, markers included.
    pub working: Option<String>,
    /// How many marker hunks the working text holds (0 for a pure
    /// modify/delete conflict, where one side simply deleted the file).
    pub hunks: usize,
}

/// Which side wins when a conflict is resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Ours,
    Theirs,
    /// Ours followed by theirs; for files where both additions belong.
    Both,
    /// Text the user merged by hand.
    Merged(String),
}

/// Every conflicted file under `dir`, by path. Works with or without a
/// repository: marker files are found either way.
pub fn conflicts(dir: &Path) -> Result<Vec<ConflictedFile>, GitError> {
    let mut found: BTreeMap<String, ConflictedFile> = BTreeMap::new();

    if let Ok(repo) = open(dir) {
        let index = repo.index()?;
        if index.has_conflicts() {
            for conflict in index.conflicts()? {
                let conflict = conflict?;
                let path = [
                    conflict.our.as_ref(),
                    conflict.their.as_ref(),
                    conflict.ancestor.as_ref(),
                ]
                .into_iter()
                .flatten()
                .next()
                .map(|entry| String::from_utf8_lossy(&entry.path).replace('\\', "/"));
                let Some(path) = path else { continue };
                let blob = |entry: &Option<git2::IndexEntry>| {
                    entry.as_ref().and_then(|e| {
                        repo.find_blob(e.id)
                            .ok()
                            .map(|b| String::from_utf8_lossy(b.content()).into_owned())
                    })
                };
                found.insert(
                    path.clone(),
                    ConflictedFile {
                        path,
                        ours: blob(&conflict.our),
                        theirs: blob(&conflict.their),
                        base: blob(&conflict.ancestor),
                        working: None,
                        hunks: 0,
                    },
                );
            }
        }
    }

    for (relative, full) in marker_files(dir) {
        if !file_has_markers(&full) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&full) else {
            continue;
        };
        let Some((ours, theirs, base, hunks)) = parse_markers(&text) else {
            continue;
        };
        match found.get_mut(&relative) {
            Some(existing) => {
                existing.working = Some(text);
                existing.hunks = hunks;
                if existing.base.is_none() {
                    existing.base = base;
                }
            }
            None => {
                found.insert(
                    relative.clone(),
                    ConflictedFile {
                        path: relative,
                        ours: Some(ours),
                        theirs: Some(theirs),
                        base,
                        working: Some(text),
                        hunks,
                    },
                );
            }
        }
    }
    // A modify/delete conflict has no working text to show.
    for conflict in found.values_mut() {
        if conflict.working.is_none() {
            conflict.working = std::fs::read_to_string(dir.join(&conflict.path)).ok();
        }
    }
    Ok(found.into_values().collect())
}

/// Whether `dir` holds any unresolved conflict. Cheap enough for the
/// autosave guard that must never overwrite conflicted files: the
/// index check first, then marker files with an early exit — and a
/// file whose stamp is unchanged since it was last read is not read
/// again (see [`file_has_markers`]), so repeated guards over a large
/// workspace stat files instead of reading every YAML in it.
pub fn has_conflicts(dir: &Path) -> bool {
    if let Ok(repo) = open(dir)
        && repo.index().is_ok_and(|index| index.has_conflicts())
    {
        return true;
    }
    marker_files(dir)
        .iter()
        .any(|(_, full)| file_has_markers(full))
}

/// Marker verdicts by `(path, mtime-nanos, size)`. Conflict checks run
/// on every persist and every git refresh; without this each one read
/// and parsed every text file in the workspace. Bounded: the cache
/// clears rather than growing past a few thousand files.
fn file_has_markers(path: &Path) -> bool {
    use std::collections::HashMap;
    use std::sync::Mutex;
    type MarkerCache = HashMap<PathBuf, (u64, u64, bool, std::time::Instant)>;
    static CACHE: Mutex<Option<MarkerCache>> = Mutex::new(None);
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let stamp = (
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)),
        meta.len(),
    );
    if let Ok(cache) = CACHE.lock()
        && let Some(cache) = cache.as_ref()
        && let Some(&(mtime, size, verdict, checked)) = cache.get(path)
        && (mtime, size) == stamp
        // An edit that preserves mtime+size (touch -r, a coarse
        // filesystem clock) must not hide markers forever: the
        // verdict is re-read after a few seconds.
        && checked.elapsed() < std::time::Duration::from_secs(5)
    {
        return verdict;
    }
    let verdict = std::fs::read_to_string(path).is_ok_and(|text| parse_markers(&text).is_some());
    if let Ok(mut cache) = CACHE.lock() {
        let cache = cache.get_or_insert_with(HashMap::new);
        if cache.len() > 8192 {
            cache.clear();
        }
        cache.insert(
            path.to_path_buf(),
            (stamp.0, stamp.1, verdict, std::time::Instant::now()),
        );
    }
    verdict
}

/// Resolves the conflict at `path` (relative to `dir`) with `resolution`:
/// the chosen text is written (or the file removed, when that side
/// deleted it) and staged, clearing the index conflict. Returns the
/// conflicts that remain.
pub fn resolve_conflict(
    dir: &Path,
    path: &str,
    resolution: &Resolution,
) -> Result<Vec<ConflictedFile>, GitError> {
    let relative = safe_relative_path(path)?;
    let current = conflicts(dir)?
        .into_iter()
        .find(|c| c.path == path)
        .ok_or_else(|| GitError::Command(format!("{path} is not conflicted any more")))?;
    let content: Option<String> = match resolution {
        Resolution::Ours => current.ours.clone(),
        Resolution::Theirs => current.theirs.clone(),
        Resolution::Both => match (&current.ours, &current.theirs) {
            (Some(ours), Some(theirs)) => Some(merge_both(path, ours, theirs)),
            (ours, theirs) => ours.clone().or_else(|| theirs.clone()),
        },
        Resolution::Merged(text) => Some(text.clone()),
    };
    let full = dir.join(&relative);
    match &content {
        Some(text) => {
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let tmp = full.with_extension(format!("tmp-{}", std::process::id()));
            std::fs::write(&tmp, text)?;
            std::fs::rename(&tmp, &full)?;
        }
        None => {
            if full.exists() {
                std::fs::remove_file(&full)?;
            }
        }
    }
    if let Ok(repo) = open(dir) {
        stage(&repo, &relative, content.is_some())?;
    }
    conflicts(dir)
}

/// "Keep both" that stays valid: for YAML/JSON documents the two
/// sides are deep-merged (mappings unioned, sequences unioned,
/// ours winning a scalar both sides changed), instead of
/// concatenating two documents into invalid YAML. Anything else
/// concatenates, ours first.
fn merge_both(path: &str, ours: &str, theirs: &str) -> String {
    let is_yaml = path.ends_with(".yml") || path.ends_with(".yaml");
    let is_json = path.ends_with(".json");
    if is_yaml || is_json {
        let parse = |text: &str| serde_yaml_bw::from_str::<serde_yaml_bw::Value>(text).ok();
        if let (Some(ours_doc), Some(theirs_doc)) = (parse(ours), parse(theirs)) {
            let merged = deep_merge(ours_doc, theirs_doc);
            let rendered = if is_json {
                serde_json::to_string_pretty(&merged).ok()
            } else {
                serde_yaml_bw::to_string(&merged).ok()
            };
            if let Some(rendered) = rendered {
                return rendered;
            }
        }
    }
    let mut both = ours.to_owned();
    if !both.ends_with('\n') {
        both.push('\n');
    }
    both.push_str(theirs);
    both
}

fn deep_merge(ours: serde_yaml_bw::Value, theirs: serde_yaml_bw::Value) -> serde_yaml_bw::Value {
    use serde_yaml_bw::Value;
    match (ours, theirs) {
        (Value::Mapping(mut ours_map), Value::Mapping(theirs_map)) => {
            for (key, theirs_value) in theirs_map {
                match ours_map.remove(&key) {
                    Some(ours_value) => {
                        ours_map.insert(key, deep_merge(ours_value, theirs_value));
                    }
                    None => {
                        ours_map.insert(key, theirs_value);
                    }
                }
            }
            Value::Mapping(ours_map)
        }
        (Value::Sequence(mut ours_seq), Value::Sequence(theirs_seq)) => {
            for item in theirs_seq {
                if !ours_seq.contains(&item) {
                    ours_seq.push(item);
                }
            }
            Value::Sequence(ours_seq)
        }
        (ours, _) => ours,
    }
}

/// Stages `path` (or its deletion), which also clears its conflict stages.
fn stage(repo: &Repository, path: &Path, exists: bool) -> Result<(), GitError> {
    let mut index = repo.index()?;
    if exists {
        index.add_path(path)?;
    } else {
        index.remove_path(path)?;
    }
    index.write()?;
    Ok(())
}

/// Text files under `dir` that may carry markers, skipping git and the
/// local index cache. Relative (`/`-separated) and full paths.
fn marker_files(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    scan(dir, dir, &mut out);
    out
}

fn scan(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if name != ".git" && name != ".nyawit" {
                scan(root, &path, out);
            }
            continue;
        }
        let text_file = [".yaml", ".yml", ".json", ".md", ".txt"]
            .iter()
            .any(|ext| name.ends_with(ext));
        if !text_file {
            continue;
        }
        if entry.metadata().is_ok_and(|m| m.len() > MAX_SCAN_BYTES) {
            continue;
        }
        if let Ok(relative) = path.strip_prefix(root) {
            out.push((relative.to_string_lossy().replace('\\', "/"), path));
        }
    }
}

/// Splits marker text into (ours, theirs, base, hunks): common lines go
/// to every side, each hunk contributes its own lines to its side. `None`
/// when the text holds no complete conflict hunk.
pub fn parse_markers(text: &str) -> Option<(String, String, Option<String>, usize)> {
    #[derive(PartialEq)]
    enum Side {
        Common,
        Ours,
        Base,
        Theirs,
    }
    let mut side = Side::Common;
    let (mut ours, mut theirs, mut base) = (String::new(), String::new(), String::new());
    let mut hunks = 0;
    let mut saw_base = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if trimmed.starts_with("<<<<<<<") && side == Side::Common {
            side = Side::Ours;
            hunks += 1;
        } else if trimmed.starts_with("|||||||") && side == Side::Ours {
            side = Side::Base;
            saw_base = true;
        } else if trimmed == "=======" && matches!(side, Side::Ours | Side::Base) {
            side = Side::Theirs;
        } else if trimmed.starts_with(">>>>>>>") && side == Side::Theirs {
            side = Side::Common;
        } else {
            match side {
                Side::Common => {
                    ours.push_str(line);
                    theirs.push_str(line);
                    base.push_str(line);
                }
                Side::Ours => ours.push_str(line),
                Side::Base => base.push_str(line),
                Side::Theirs => theirs.push_str(line),
            }
        }
    }
    if hunks == 0 || side != Side::Common {
        return None;
    }
    Some((ours, theirs, saw_base.then_some(base), hunks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_split_into_both_sides() {
        let text = "name: A\n<<<<<<< HEAD\nurl: ours\n||||||| base\nurl: base\n=======\nurl: theirs\n>>>>>>> feature\nmethod: GET\n";
        let (ours, theirs, base, hunks) = parse_markers(text).unwrap();
        assert_eq!(ours, "name: A\nurl: ours\nmethod: GET\n");
        assert_eq!(theirs, "name: A\nurl: theirs\nmethod: GET\n");
        assert_eq!(base.as_deref(), Some("name: A\nurl: base\nmethod: GET\n"));
        assert_eq!(hunks, 1);
        assert!(parse_markers("name: A\n").is_none());
        assert!(
            parse_markers("<<<<<<< HEAD\nurl: x\n").is_none(),
            "unclosed"
        );
    }

    #[test]
    fn keep_both_merges_yaml_into_a_valid_document() {
        let ours = "info:\n  name: Ping\nhttp:\n  method: GET\n  url: https://ours\n";
        let theirs = "info:\n  name: Ping\n  tags: [smoke]\nhttp:\n  method: GET\n  url: https://theirs\n  headers:\n    - name: Accept\n      value: application/json\n";
        let merged = merge_both("ping.yml", ours, theirs);
        let doc: serde_yaml_bw::Value = serde_yaml_bw::from_str(&merged).unwrap();
        assert_eq!(doc["http"]["url"].as_str(), Some("https://ours"));
        assert!(doc["http"]["headers"].is_sequence(), "{merged}");
        assert!(doc["info"]["tags"].is_sequence(), "{merged}");
        // Non-YAML still concatenates.
        assert_eq!(merge_both("notes.txt", "a", "b"), "a\nb");
    }
}
