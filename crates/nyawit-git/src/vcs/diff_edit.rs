//! The two sides of one file's diff, and saving an edit made on the
//! working-copy side: Android Studio's diff viewer, where the right
//! side is a real editor and saving is explicit. Nothing here writes
//! until [`save_diff_file`] is called, a YAML (or JSON) file that does
//! not parse is refused with the file left exactly as it was, and a
//! file that changed on disk since it was read is never overwritten
//! silently — the caller asks the user first.

use std::path::Path;

use super::error::GitError;
use super::history::file_diff;
use super::{open, safe_relative_path};
use crate::atomic;

/// The largest working copy the diff editor will open for editing;
/// beyond it the diff stays a read-only patch. Matches the patch cap
/// in `history`, so an editable file's diff is never truncated either.
const MAX_EDITABLE_BYTES: usize = 2 * 1024 * 1024;

/// One file's diff with both sides whole: `before` is HEAD's version
/// (`None` for a file Git has never seen), `after` the working copy
/// (`None` when it is deleted or missing). A side that is not text —
/// binary, or past the editable cap — comes back `None` with `note`
/// saying why, and the patch in `diff` is what the panel shows then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffSides {
    /// The unified patch against HEAD, as [`file_diff`] renders it.
    pub diff: String,
    pub before: Option<String>,
    pub after: Option<String>,
    /// The working copy may be edited and saved from the diff.
    pub editable: bool,
    /// Why the right side is read-only, when it is.
    pub note: Option<String>,
}

/// Reads `path`'s diff and both of its sides from the repository at
/// `data_dir`.
pub fn file_diff_sides(data_dir: &Path, path: &str) -> Result<DiffSides, GitError> {
    let relative = safe_relative_path(path)?;
    let diff = file_diff(data_dir, path)?;
    let repo = open(data_dir)?;
    let workdir = repo.workdir().ok_or(GitError::Bare)?;

    let before = head_blob(&repo, &relative);
    let (before, before_note) = text_side(before, "the committed version");
    let full = workdir.join(&relative);
    let mut note = before_note;
    let mut editable = true;
    let after = match std::fs::symlink_metadata(&full) {
        Ok(meta) if meta.file_type().is_symlink() => {
            editable = false;
            note = Some(
                "This file is a symbolic link, so the diff is read-only here; \
                 edit the file it points to instead."
                    .to_owned(),
            );
            std::fs::read(&full).ok()
        }
        Ok(meta) if meta.is_dir() => {
            editable = false;
            note = Some("This path is a folder now, so there is no file to edit.".to_owned());
            None
        }
        Ok(_) => std::fs::read(&full).ok(),
        Err(_) => None,
    };
    let (after, after_note) = text_side(after, "the working copy");
    if after.is_none() {
        editable = false;
        if note.is_none() {
            note = Some(after_note.unwrap_or_else(|| {
                "This file is deleted in the working tree, so there is nothing to edit. \
                 Discard the deletion to bring it back."
                    .to_owned()
            }));
        }
    }
    if conflicted(&repo, path) {
        editable = false;
        note = Some(
            "This file was changed on both sides. Settle it from the Conflicts \
             group (keep mine, use theirs, or keep both) instead of editing it here."
                .to_owned(),
        );
    }
    Ok(DiffSides {
        diff,
        before,
        after,
        editable,
        note,
    })
}

/// HEAD's blob at `relative`, or `None` when HEAD has no such file
/// (untracked, newly added, or no commit yet).
fn head_blob(repo: &git2::Repository, relative: &Path) -> Option<Vec<u8>> {
    let tree = repo.head().ok()?.peel_to_tree().ok()?;
    let entry = tree.get_path(relative).ok()?;
    let blob = repo.find_blob(entry.id()).ok()?;
    Some(blob.content().to_vec())
}

/// Whether git's index holds conflict stages for `path`.
fn conflicted(repo: &git2::Repository, path: &str) -> bool {
    let Ok(index) = repo.index() else {
        return false;
    };
    if !index.has_conflicts() {
        return false;
    }
    let Ok(mut conflicts) = index.conflicts() else {
        return false;
    };
    conflicts.any(|conflict| {
        conflict.is_ok_and(|conflict| {
            [&conflict.our, &conflict.their, &conflict.ancestor]
                .into_iter()
                .flatten()
                .any(|entry| entry.path == path.as_bytes())
        })
    })
}

/// A side's bytes as text, or `None` with the reason it cannot be
/// shown as text: binary, or too large to edit.
fn text_side(bytes: Option<Vec<u8>>, side: &str) -> (Option<String>, Option<String>) {
    let Some(bytes) = bytes else {
        return (None, None);
    };
    if bytes.len() > MAX_EDITABLE_BYTES {
        return (
            None,
            Some(format!(
                "{side} is larger than 2 MB, so the diff is read-only here."
            )),
        );
    }
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => (Some(text), None),
        _ => (
            None,
            Some(format!(
                "{side} is not a text file, so the diff is read-only here."
            )),
        ),
    }
}

/// What saving an edited diff side did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveDiffOutcome {
    /// The file now holds the edited text.
    Saved,
    /// The file on disk no longer matches what the diff loaded (or
    /// vanished, or appeared): nothing was written, and the caller
    /// asks whether to reload it or overwrite it anyway.
    ChangedOnDisk,
    /// The edited text was refused — invalid YAML/JSON — with the
    /// file named and the parser's reason. Nothing was written.
    Invalid(String),
}

/// Writes `content` over `path` in the repository at `data_dir`, the
/// explicit save of an edit made in the diff. `expected` is the
/// working copy as the diff loaded it (`None` when there was no
/// file): when the disk no longer holds exactly that and `overwrite`
/// is false, the outcome is [`SaveDiffOutcome::ChangedOnDisk`] and
/// nothing is written. YAML and JSON files must parse; anything else
/// is saved as written. The write is atomic, so a crash leaves the
/// old file or the new one, never a truncated mix.
pub fn save_diff_file(
    data_dir: &Path,
    path: &str,
    expected: Option<&str>,
    content: &str,
    overwrite: bool,
) -> Result<SaveDiffOutcome, GitError> {
    let relative = safe_relative_path(path)?;
    if let Err(reason) = validate(path, content) {
        return Ok(SaveDiffOutcome::Invalid(reason));
    }
    let repo = open(data_dir)?;
    let workdir = repo.workdir().ok_or(GitError::Bare)?;
    let full = workdir.join(&relative);
    if std::fs::symlink_metadata(&full)
        .is_ok_and(|meta| meta.file_type().is_symlink() || meta.is_dir())
    {
        return Ok(SaveDiffOutcome::Invalid(format!(
            "Couldn't save {path}: it is no longer a plain file on disk. \
             Nothing was written; your edits are still here."
        )));
    }
    if !overwrite {
        let on_disk = std::fs::read(&full).ok();
        let unchanged = match (expected, &on_disk) {
            (Some(expected), Some(bytes)) => bytes == expected.as_bytes(),
            (None, None) => true,
            _ => false,
        };
        if !unchanged {
            return Ok(SaveDiffOutcome::ChangedOnDisk);
        }
    }
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)?;
    }
    atomic::write(&full, content.as_bytes())?;
    Ok(SaveDiffOutcome::Saved)
}

/// Why `content` may not be saved as `path`, or `Ok` when it may:
/// YAML files must parse as one YAML document and JSON files as
/// JSON, so a typo in the diff editor can never leave a request file
/// the workspace cannot read. Other files save as written.
fn validate(path: &str, content: &str) -> Result<(), String> {
    let lower = path.to_lowercase();
    let refused = |kind: &str, reason: String| {
        format!(
            "Couldn't save {path}: invalid {kind} — {reason}. \
             The file on disk is unchanged and your edits are still here; \
             fix the {kind} and save again."
        )
    };
    if lower.ends_with(".yml") || lower.ends_with(".yaml") {
        serde_yaml_bw::from_str::<serde_yaml_bw::Value>(content)
            .map(drop)
            .map_err(|e| refused("YAML", e.to_string()))
    } else if lower.ends_with(".json") {
        serde_json::from_str::<serde_json::Value>(content)
            .map(drop)
            .map_err(|e| refused("JSON", e.to_string()))
    } else {
        Ok(())
    }
}

/// The 0-based line numbers that differ between `before` and
/// `after`: removed lines in `before`, added lines in `after`, for
/// tinting the diff editor's two sides. Empty when either side is
/// past the editable cap, where tinting is not worth the diff.
pub fn changed_lines(before: &str, after: &str) -> (Vec<usize>, Vec<usize>) {
    if before.len() > MAX_EDITABLE_BYTES || after.len() > MAX_EDITABLE_BYTES {
        return (Vec::new(), Vec::new());
    }
    let Ok(patch) =
        git2::Patch::from_buffers(before.as_bytes(), None, after.as_bytes(), None, None)
    else {
        return (Vec::new(), Vec::new());
    };
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    for hunk in 0..patch.num_hunks() {
        for line in 0..patch.num_lines_in_hunk(hunk).unwrap_or(0) {
            let Ok(line) = patch.line_in_hunk(hunk, line) else {
                continue;
            };
            match line.origin() {
                '-' => {
                    if let Some(no) = line.old_lineno() {
                        removed.push(no as usize - 1);
                    }
                }
                '+' => {
                    if let Some(no) = line.new_lineno() {
                        added.push(no as usize - 1);
                    }
                }
                _ => {}
            }
        }
    }
    (removed, added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_testkit::TempDir;

    /// A repository holding `login.yml` committed, then edited in the
    /// working tree.
    fn repo(label: &str) -> (TempDir, std::path::PathBuf) {
        let dir = TempDir::new(label);
        let path = dir.path().to_path_buf();
        crate::vcs::init(&path).unwrap();
        std::fs::write(path.join("login.yml"), "url: https://old.example\n").unwrap();
        let identity = crate::vcs::GitIdentity {
            name: "Ada".into(),
            email: "ada@example.invalid".into(),
        };
        crate::vcs::commit(&path, &identity, "first").unwrap();
        std::fs::write(path.join("login.yml"), "url: https://new.example\n").unwrap();
        (dir, path)
    }

    #[test]
    fn both_sides_come_back_whole_and_editable() {
        let (_dir, path) = repo("diff-sides");
        let sides = file_diff_sides(&path, "login.yml").unwrap();
        assert_eq!(sides.before.as_deref(), Some("url: https://old.example\n"));
        assert_eq!(sides.after.as_deref(), Some("url: https://new.example\n"));
        assert!(sides.editable && sides.note.is_none());
        assert!(sides.diff.contains("https://new.example"));
    }

    #[test]
    fn an_untracked_file_has_no_before_and_a_deleted_one_no_after() {
        let (_dir, path) = repo("diff-untracked");
        std::fs::write(path.join("notes.md"), "hello\n").unwrap();
        let sides = file_diff_sides(&path, "notes.md").unwrap();
        assert_eq!(sides.before, None);
        assert_eq!(sides.after.as_deref(), Some("hello\n"));
        assert!(
            sides.editable,
            "a new file can be edited before its first commit"
        );

        std::fs::remove_file(path.join("login.yml")).unwrap();
        let sides = file_diff_sides(&path, "login.yml").unwrap();
        assert_eq!(sides.after, None);
        assert!(!sides.editable);
        assert!(sides.note.unwrap().contains("deleted"));
    }

    #[test]
    fn a_valid_edit_saves_and_an_invalid_yaml_one_is_refused() {
        let (_dir, path) = repo("diff-save");
        let loaded = "url: https://new.example\n";
        let outcome = save_diff_file(
            &path,
            "login.yml",
            Some(loaded),
            "url: https://edited.example\n",
            false,
        )
        .unwrap();
        assert_eq!(outcome, SaveDiffOutcome::Saved);
        assert_eq!(
            std::fs::read_to_string(path.join("login.yml")).unwrap(),
            "url: https://edited.example\n"
        );

        let outcome = save_diff_file(
            &path,
            "login.yml",
            Some("url: https://edited.example\n"),
            "url: [unclosed\n",
            false,
        )
        .unwrap();
        let SaveDiffOutcome::Invalid(reason) = outcome else {
            panic!("invalid YAML must be refused, got {outcome:?}");
        };
        assert!(
            reason.contains("login.yml") && reason.contains("invalid YAML"),
            "{reason}"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("login.yml")).unwrap(),
            "url: https://edited.example\n",
            "the file on disk is untouched"
        );
    }

    #[test]
    fn a_file_changed_on_disk_is_not_overwritten_silently() {
        let (_dir, path) = repo("diff-changed");
        std::fs::write(path.join("login.yml"), "url: https://outside.example\n").unwrap();
        let outcome = save_diff_file(
            &path,
            "login.yml",
            Some("url: https://new.example\n"),
            "url: https://edited.example\n",
            false,
        )
        .unwrap();
        assert_eq!(outcome, SaveDiffOutcome::ChangedOnDisk);
        assert_eq!(
            std::fs::read_to_string(path.join("login.yml")).unwrap(),
            "url: https://outside.example\n",
            "the outside edit survives"
        );

        // The user's explicit overwrite does write.
        let outcome = save_diff_file(
            &path,
            "login.yml",
            Some("url: https://new.example\n"),
            "url: https://edited.example\n",
            true,
        )
        .unwrap();
        assert_eq!(outcome, SaveDiffOutcome::Saved);
        assert_eq!(
            std::fs::read_to_string(path.join("login.yml")).unwrap(),
            "url: https://edited.example\n"
        );
    }

    #[test]
    fn non_yaml_files_save_as_written() {
        let (_dir, path) = repo("diff-notes");
        std::fs::write(path.join("notes.md"), "draft\n").unwrap();
        let outcome = save_diff_file(
            &path,
            "notes.md",
            Some("draft\n"),
            "url: [not yaml at all\n",
            false,
        )
        .unwrap();
        assert_eq!(outcome, SaveDiffOutcome::Saved);
        assert_eq!(
            std::fs::read_to_string(path.join("notes.md")).unwrap(),
            "url: [not yaml at all\n"
        );
    }

    #[test]
    fn changed_lines_name_the_removed_and_added_rows() {
        let (removed, added) = changed_lines("a\nb\nc\n", "a\nB\nc\nd\n");
        assert_eq!(removed, [1]);
        assert_eq!(added, [1, 3]);
        assert_eq!(changed_lines("same\n", "same\n"), (vec![], vec![]));
    }
}
