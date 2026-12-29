//! Staging one file at a time: stage, unstage, discard, and committing
//! only what is staged. Paths are working-tree-relative, as
//! [`super::status`] reports them, and a whole batch is validated before
//! anything is touched, so one bad path changes nothing.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use git2::{Commit, Index, Repository, Signature, Tree, build::CheckoutBuilder};

use super::error::GitError;
use super::{GitIdentity, open, safe_relative_path};

/// Stages `paths`: new and edited files as they stand, and the deletion
/// of a file that is gone from the working tree. Staging a conflicted
/// file as it stands marks that conflict resolved.
pub fn stage_paths(dir: &Path, paths: &[String]) -> Result<(), GitError> {
    let repo = open(dir)?;
    let workdir = workdir(&repo)?;
    let relatives = validate(paths)?;
    for relative in &relatives {
        if super::guard::is_forbidden_commit_path(&shown(relative)) {
            return Err(GitError::Command(format!(
                "{} is a secret/local-state file and is never staged from this app",
                shown(relative)
            )));
        }
    }
    let mut index = repo.index()?;
    for relative in &relatives {
        match std::fs::symlink_metadata(workdir.join(relative)) {
            Ok(meta) if meta.is_dir() => {
                return Err(GitError::Command(format!(
                    "{} is a folder; stage its files instead",
                    shown(relative)
                )));
            }
            Ok(_) => {}
            Err(_) if in_index(&index, relative) => {}
            Err(_) => return Err(unknown(relative)),
        }
    }
    for relative in &relatives {
        if workdir.join(relative).symlink_metadata().is_ok() {
            index.add_path(relative)?;
        } else {
            index.remove_path(relative)?;
        }
    }
    index.write()?;
    Ok(())
}

/// Unstages `paths`: the index goes back to HEAD for them, the working
/// tree is left as it is. Before the first commit they simply leave the
/// index and become untracked again.
pub fn unstage_paths(dir: &Path, paths: &[String]) -> Result<(), GitError> {
    let repo = open(dir)?;
    let relatives = validate(paths)?;
    let Some(head) = head_commit(&repo) else {
        let mut index = repo.index()?;
        for relative in &relatives {
            if in_index(&index, relative) {
                index.remove_path(relative)?;
            }
        }
        index.write()?;
        return Ok(());
    };
    let tree = head.tree()?;
    let index = repo.index()?;
    // A path in neither HEAD nor the index has nothing staged; asking
    // libgit2 to reset it anyway would only error.
    let relevant: Vec<&PathBuf> = relatives
        .iter()
        .filter(|relative| in_index(&index, relative) || in_tree(&tree, relative))
        .collect();
    if !relevant.is_empty() {
        repo.reset_default(Some(head.as_object()), relevant)?;
        repo.index()?.write()?;
    }
    Ok(())
}

/// Discards every uncommitted change to `paths`, staged and unstaged: a
/// file HEAD holds goes back to HEAD's version in the index and the
/// working tree, and a file HEAD does not hold (untracked, or staged as
/// new) is removed from both. A conflicted file is refused — it belongs
/// to the conflicts panel, where choosing a side is the discard.
pub fn discard_paths(dir: &Path, paths: &[String]) -> Result<(), GitError> {
    let repo = open(dir)?;
    let workdir = workdir(&repo)?.to_path_buf();
    let relatives = validate(paths)?;
    let head = head_commit(&repo);
    let tree = head.as_ref().and_then(|commit| commit.tree().ok());
    let index = repo.index()?;
    let conflicted = conflicted_paths(&index)?;
    for relative in &relatives {
        if conflicted.contains(&shown(relative)) {
            return Err(GitError::Command(format!(
                "{} is conflicted; resolve it in the conflicts panel instead of discarding it",
                shown(relative)
            )));
        }
        let known = workdir.join(relative).symlink_metadata().is_ok()
            || in_index(&index, relative)
            || tree.as_ref().is_some_and(|tree| in_tree(tree, relative));
        if !known {
            return Err(unknown(relative));
        }
    }

    let (restore, remove): (Vec<&PathBuf>, Vec<&PathBuf>) = relatives
        .iter()
        .partition(|relative| tree.as_ref().is_some_and(|tree| in_tree(tree, relative)));
    if let Some(head) = &head
        && !restore.is_empty()
    {
        repo.reset_default(Some(head.as_object()), restore.iter().copied())?;
        let mut index = repo.index()?;
        index.write()?;
        let mut opts = CheckoutBuilder::new();
        opts.force().disable_pathspec_match(true);
        for relative in &restore {
            let _ = opts.path(relative);
        }
        repo.checkout_index(Some(&mut index), Some(&mut opts))?;
    }
    if !remove.is_empty() {
        let mut index = repo.index()?;
        for relative in &remove {
            if in_index(&index, relative) {
                index.remove_path(relative)?;
            }
        }
        index.write()?;
        for relative in &remove {
            remove_working(&workdir, relative)?;
        }
    }
    Ok(())
}

/// Commits exactly what is staged, as `identity`, and returns the commit
/// id. Unstaged edits stay uncommitted. Nothing staged is an error,
/// except while a merge is being concluded: resolving every conflict to
/// our side stages nothing new, and the commit still has to happen, with
/// the merged commit as its second parent.
pub fn commit_staged(
    dir: &Path,
    identity: &GitIdentity,
    message: &str,
) -> Result<String, GitError> {
    if message.trim().is_empty() {
        return Err(GitError::Command("a commit message is required".to_owned()));
    }
    let repo = open(dir)?;
    let mut index = repo.index()?;
    if index.has_conflicts() {
        let files: Vec<String> = conflicted_paths(&index)?.into_iter().collect();
        return Err(GitError::Command(format!(
            "unresolved conflicts in {}; resolve them in the conflicts panel first",
            files.join(", ")
        )));
    }
    super::guard::refuse_secret_commit(&repo)?;
    let tree_id = index.write_tree()?;
    let head = head_commit(&repo);
    let merge_head = repo
        .find_reference("MERGE_HEAD")
        .ok()
        .and_then(|reference| reference.peel_to_commit().ok());
    let nothing_staged = match &head {
        Some(head) => head.tree_id() == tree_id,
        None => index.is_empty(),
    };
    if nothing_staged && merge_head.is_none() {
        return Err(GitError::Command(
            "nothing is staged to commit; stage a file first".to_owned(),
        ));
    }
    let tree = repo.find_tree(tree_id)?;
    let signature = Signature::now(&identity.name, &identity.email)?;
    let mut parents: Vec<&Commit<'_>> = head.iter().collect();
    if let Some(merge_head) = &merge_head
        && head.as_ref().map(Commit::id) != Some(merge_head.id())
    {
        parents.push(merge_head);
    }
    let oid = repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        message,
        &tree,
        &parents,
    )?;
    if merge_head.is_some() {
        // The merge is concluded; MERGE_HEAD and friends must not make
        // the next operation think it is still running.
        repo.cleanup_state()?;
    }
    Ok(oid.to_string())
}

/// Every path validated and normalised, or the first refusal.
fn validate(paths: &[String]) -> Result<Vec<PathBuf>, GitError> {
    paths.iter().map(|path| safe_relative_path(path)).collect()
}

/// The HEAD commit, if the branch has one.
fn head_commit(repo: &Repository) -> Option<Commit<'_>> {
    repo.head().ok()?.peel_to_commit().ok()
}

/// Whether the index holds `relative` at any stage, conflict stages
/// included.
fn in_index(index: &Index, relative: &Path) -> bool {
    (0..=3).any(|stage| index.get_path(relative, stage).is_some())
}

fn in_tree(tree: &Tree<'_>, relative: &Path) -> bool {
    tree.get_path(relative).is_ok()
}

/// The paths the index holds conflict stages for, `/`-separated.
fn conflicted_paths(index: &Index) -> Result<BTreeSet<String>, GitError> {
    let mut out = BTreeSet::new();
    if index.has_conflicts() {
        for conflict in index.conflicts()? {
            let conflict = conflict?;
            if let Some(entry) = conflict
                .our
                .as_ref()
                .or(conflict.their.as_ref())
                .or(conflict.ancestor.as_ref())
            {
                out.insert(String::from_utf8_lossy(&entry.path).replace('\\', "/"));
            }
        }
    }
    Ok(out)
}

/// Deletes `relative` from the working tree — a file, a symlink, or a
/// whole untracked folder — and prunes folders it leaves empty, stopping
/// at the first one that still holds something.
fn remove_working(workdir: &Path, relative: &Path) -> Result<(), GitError> {
    let full = workdir.join(relative);
    match std::fs::symlink_metadata(&full) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&full)?,
        Ok(_) => std::fs::remove_file(&full)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    let mut parent = relative.parent();
    while let Some(dir) = parent.filter(|dir| !dir.as_os_str().is_empty()) {
        if std::fs::remove_dir(workdir.join(dir)).is_err() {
            break;
        }
        parent = dir.parent();
    }
    Ok(())
}

fn unknown(relative: &Path) -> GitError {
    GitError::Command(format!(
        "{} does not exist in the working tree or the index",
        shown(relative)
    ))
}

/// `relative` as status reports it: `/`-separated on every platform.
fn shown(relative: &Path) -> String {
    relative.to_string_lossy().replace('\\', "/")
}

fn workdir(repo: &Repository) -> Result<&Path, GitError> {
    repo.workdir().ok_or(GitError::Bare)
}
