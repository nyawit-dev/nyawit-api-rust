//! A collection repository: `{collection_id}.json` per collection plus an
//! optional `global.json` holding the global scripts. Local operations use
//! libgit2; clone, fetch, pull and push shell out to the system `git` so they
//! reuse the user's SSH keys and credential helpers.
//!
//! Operations work on an existing repository and fail with
//! [`GitError::Missing`] or [`GitError::NotARepository`] otherwise; only
//! [`init`] creates one.

mod blame;
mod conflicts;
mod diff_edit;
mod error;
mod files;
mod guard;
mod history;
mod identity;
mod manage;
mod remote;
mod secrets;
mod staging;

use std::path::{Component, Path, PathBuf};

use git2::{ErrorCode, Repository};

pub use blame::{BlameLine, blame_file};
pub use conflicts::{
    ConflictedFile, Resolution, conflicts, has_conflicts, parse_markers, resolve_conflict,
};
pub use diff_edit::{DiffSides, SaveDiffOutcome, changed_lines, file_diff_sides, save_diff_file};
pub use error::GitError;
pub use files::{
    FileProblem, LoadedCollections, Skipped, UnreadableFile, is_trackable, load_collections_from,
    read_commit_collections, read_commit_global_script, read_global_script, write_working_tree,
};
pub use guard::{
    SecretFinding, is_forbidden_commit_path, secret_findings_in_text, validate_remote_url,
};
pub use history::{
    BranchInfo, Checkout, CommitInfo, CommitPreview, FileChange, FileCommit, RefKind, RefLabel,
    RepoContext, RepoStatus, branches, checkout_branch, checkout_commit, commit, commit_files,
    commit_preview, create_branch, current_branch, file_at_commit, file_diff, file_log, full_log,
    repo_context, restore_file, status, status_summary, working_diff,
};
pub use identity::{default_identity, resolve_identity};
pub use manage::{
    RemoteInfo, StashInfo, TagInfo, add_remote, create_tag, delete_tag, fetch_remote, list_remotes,
    list_stashes, list_tags, push_remote, remove_remote, rename_remote, set_remote_url,
    stash_apply, stash_drop, stash_pop, stash_push,
};
pub use remote::{clone_repo, fetch, pull, push, remote_url, set_remote};
pub use secrets::keep_local_secrets;
pub use staging::{commit_staged, discard_paths, stage_paths, unstage_paths};

/// The author identity commits are made with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitIdentity {
    pub name: String,
    pub email: String,
}

/// What a folder picked by the user holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Folder {
    Repository,
    Missing,
    /// An existing directory that is not the root of a repository.
    Plain {
        /// How many entries it holds: initialising a busy folder deserves a
        /// second look.
        entries: usize,
        /// The root of the repository this folder sits inside, if any.
        enclosing: Option<PathBuf>,
    },
}

/// What `path` holds. Never creates or changes anything.
pub fn probe(path: &Path) -> Folder {
    if Repository::open(path).is_ok() {
        return Folder::Repository;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return Folder::Missing;
    };
    let enclosing = Repository::discover(path)
        .ok()
        .and_then(|repo| repo.workdir().map(Path::to_path_buf));
    Folder::Plain {
        entries: entries.count(),
        enclosing,
    }
}

/// Makes `path` a repository, creating the directory if needed. An existing
/// repository is left as it is.
pub fn init(path: &Path) -> Result<(), GitError> {
    std::fs::create_dir_all(path)?;
    match open(path) {
        Ok(_) => Ok(()),
        Err(GitError::NotARepository(_)) => {
            let repo = Repository::init(path)?;
            // Collection files are YAML written with LF on every
            // platform; Windows autocrlf would rewrite them on
            // checkout and turn stash/restore into conflicts.
            repo.config()?.set_bool("core.autocrlf", false)?;
            // Workspaces can sit deep under a Windows user profile;
            // without long paths libgit2 refuses repository paths that
            // other platforms accept.
            repo.config()?.set_bool("core.longpaths", true)?;
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// `path` as a plain relative path inside a working tree, `.` components
/// dropped. Absolute paths, `..`, an empty path and anything under a
/// `.git` component are refused: callers write and delete by these paths,
/// so one must never point outside the repository or into its internals.
fn safe_relative_path(path: &str) -> Result<PathBuf, GitError> {
    let mut out = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) if part != ".git" => out.push(part),
            Component::CurDir => {}
            _ => {
                return Err(GitError::Command(format!(
                    "{path} points outside the workspace"
                )));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(GitError::Command(format!(
            "{path} points outside the workspace"
        )));
    }
    Ok(out)
}

/// The repository whose root is exactly `path`; parents are not searched.
fn open(path: &Path) -> Result<Repository, GitError> {
    Repository::open(path).map_err(|e| {
        if !path.is_dir() {
            GitError::Missing(path.to_owned())
        } else if e.code() == ErrorCode::NotFound {
            GitError::NotARepository(path.to_owned())
        } else {
            e.into()
        }
    })
}
