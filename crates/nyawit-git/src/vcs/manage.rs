//! Repository management beyond commit/log: stashes, tags and more than
//! one remote. Local operations use libgit2; fetch/push to a named remote
//! shell out to the system `git`, like the rest of [`super::remote`], so
//! the user's SSH keys and credential helpers apply.
//!
//! Names coming from the UI are validated before they reach libgit2 or a
//! command line: a remote or tag name is a single ref component, never an
//! option, a path, or a refspec.

use std::path::Path;

use git2::{ObjectType, Signature, StashFlags};

use super::error::GitError;
use super::{GitIdentity, open, remote};

/// One configured remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteInfo {
    pub name: String,
    pub url: String,
    /// A separate push URL, when one is configured.
    pub push_url: Option<String>,
}

/// One tag pointing at a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagInfo {
    pub name: String,
    /// The commit the tag peels to, full hex.
    pub commit: String,
    /// The tag object's message; `None` for a lightweight tag.
    pub message: Option<String>,
}

/// One stash entry; `index` is its `stash@{index}` position, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashInfo {
    pub index: usize,
    pub commit: String,
    pub message: String,
}

fn invalid(what: &str, name: &str) -> GitError {
    GitError::Command(format!("{name:?} is not a valid {what} name"))
}

/// A remote name: one component of letters, digits, `-`, `_` and `.`,
/// never starting with `-` or `.` (an option or a hidden ref in disguise).
fn check_remote_name(name: &str) -> Result<&str, GitError> {
    let name = name.trim();
    let ok = !name.is_empty()
        && name.len() <= 100
        && !name.starts_with(['-', '.'])
        && !name.ends_with('.')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(name)
    } else {
        Err(invalid("remote", name))
    }
}

/// A tag name: a valid `refs/tags/<name>` ref that stays one short name
/// (no slashes, so the list never nests), and not an option in disguise.
fn check_tag_name(name: &str) -> Result<&str, GitError> {
    let name = name.trim();
    let ok = !name.is_empty()
        && name.len() <= 100
        && !name.starts_with(['-', '.'])
        && !name.contains('/')
        && git2::Reference::is_valid_name(&format!("refs/tags/{name}"));
    if ok {
        Ok(name)
    } else {
        Err(invalid("tag", name))
    }
}

fn check_url(url: &str) -> Result<&str, GitError> {
    super::guard::validate_remote_url(url)
}

fn signature(identity: &GitIdentity) -> Result<Signature<'static>, GitError> {
    Ok(Signature::now(&identity.name, &identity.email)?)
}

// ── Remotes ─────────────────────────────────────────────────────────────────

/// Every configured remote, by name.
pub fn list_remotes(path: &Path) -> Result<Vec<RemoteInfo>, GitError> {
    let repo = open(path)?;
    let mut out = Vec::new();
    for name in repo.remotes()?.iter().filter_map(|n| n.ok().flatten()) {
        let remote = repo.find_remote(name)?;
        out.push(RemoteInfo {
            name: name.to_owned(),
            url: remote.url().unwrap_or_default().to_owned(),
            push_url: remote.pushurl().ok().flatten().map(str::to_owned),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Adds remote `name` pointing at `url`. Nothing is contacted.
pub fn add_remote(path: &Path, name: &str, url: &str) -> Result<(), GitError> {
    let (name, url) = (check_remote_name(name)?, check_url(url)?);
    let repo = open(path)?;
    if repo.find_remote(name).is_ok() {
        return Err(GitError::Command(format!(
            "A remote named {name:?} already exists"
        )));
    }
    repo.remote(name, url)?;
    Ok(())
}

/// Points the existing remote `name` at `url`.
pub fn set_remote_url(path: &Path, name: &str, url: &str) -> Result<(), GitError> {
    let (name, url) = (check_remote_name(name)?, check_url(url)?);
    let repo = open(path)?;
    repo.find_remote(name)
        .map_err(|_| GitError::Command(format!("There is no remote named {name:?}")))?;
    repo.remote_set_url(name, url)?;
    Ok(())
}

/// Renames remote `old` to `new`, carrying its tracking configuration.
pub fn rename_remote(path: &Path, old: &str, new: &str) -> Result<(), GitError> {
    let (old, new) = (check_remote_name(old)?, check_remote_name(new)?);
    let repo = open(path)?;
    if repo.find_remote(new).is_ok() {
        return Err(GitError::Command(format!(
            "A remote named {new:?} already exists"
        )));
    }
    repo.remote_rename(old, new)?;
    Ok(())
}

/// Removes remote `name` and its remote-tracking branches.
pub fn remove_remote(path: &Path, name: &str) -> Result<(), GitError> {
    let name = check_remote_name(name)?;
    let repo = open(path)?;
    repo.remote_delete(name)?;
    Ok(())
}

/// `git fetch <name>`, for one remote of several.
pub fn fetch_remote(path: &Path, name: &str) -> Result<String, GitError> {
    let name = check_remote_name(name)?;
    let repo = open(path)?;
    let found = repo
        .find_remote(name)
        .map_err(|_| GitError::Command(format!("There is no remote named {name:?}")))?;
    if let Ok(url) = found.url() {
        super::guard::validate_remote_url(url)?;
    }
    remote::run_in(path, &["fetch", name])
}

/// `git push -u <name> HEAD`: the current branch to that remote, tracked
/// from then on.
pub fn push_remote(path: &Path, name: &str) -> Result<String, GitError> {
    let name = check_remote_name(name)?;
    let repo = open(path)?;
    let found = repo
        .find_remote(name)
        .map_err(|_| GitError::Command(format!("There is no remote named {name:?}")))?;
    if let Ok(url) = found.url() {
        super::guard::validate_remote_url(url)?;
    }
    if let Ok(Some(url)) = found.pushurl() {
        super::guard::validate_remote_url(url)?;
    }
    remote::run_in(path, &["push", "-u", name, "HEAD"])
}

// ── Tags ────────────────────────────────────────────────────────────────────

/// Every tag, by name, peeled to the commit it points at. A tag that does
/// not peel to a commit is skipped, as in the Log's labels.
pub fn list_tags(path: &Path) -> Result<Vec<TagInfo>, GitError> {
    let repo = open(path)?;
    let mut out = Vec::new();
    for name in repo
        .tag_names(None)?
        .iter()
        .filter_map(|n| n.ok().flatten())
    {
        let Ok(object) = repo.revparse_single(&format!("refs/tags/{name}")) else {
            continue;
        };
        let message = if object.kind() == Some(ObjectType::Tag) {
            object
                .as_tag()
                .and_then(|tag| tag.message().ok().flatten())
                .map(|m| m.trim().to_owned())
                .filter(|m| !m.is_empty())
        } else {
            None
        };
        let Ok(commit) = object.peel_to_commit() else {
            continue;
        };
        out.push(TagInfo {
            name: name.to_owned(),
            commit: commit.id().to_string(),
            message,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Tags HEAD as `name`: annotated with `message` when one is given,
/// lightweight otherwise. An existing tag is refused, never moved.
pub fn create_tag(
    path: &Path,
    name: &str,
    message: Option<&str>,
    identity: &GitIdentity,
) -> Result<(), GitError> {
    let name = check_tag_name(name)?;
    let repo = open(path)?;
    if repo.find_reference(&format!("refs/tags/{name}")).is_ok() {
        return Err(GitError::Command(format!(
            "A tag named {name:?} already exists"
        )));
    }
    let head = repo.head()?.peel_to_commit()?;
    match message.map(str::trim).filter(|m| !m.is_empty()) {
        Some(message) => {
            repo.tag(
                name,
                head.as_object(),
                &signature(identity)?,
                message,
                false,
            )?;
        }
        None => {
            repo.tag_lightweight(name, head.as_object(), false)?;
        }
    }
    Ok(())
}

/// Deletes the local tag `name` (a remote keeps its copy until pushed).
pub fn delete_tag(path: &Path, name: &str) -> Result<(), GitError> {
    let name = check_tag_name(name)?;
    open(path)?.tag_delete(name)?;
    Ok(())
}

// ── Stashes ─────────────────────────────────────────────────────────────────

/// Every stash entry, newest first (`stash@{0}` first).
pub fn list_stashes(path: &Path) -> Result<Vec<StashInfo>, GitError> {
    let mut repo = open(path)?;
    let mut out = Vec::new();
    repo.stash_foreach(|index, message, oid| {
        out.push(StashInfo {
            index,
            commit: oid.to_string(),
            message: message.to_owned(),
        });
        true
    })?;
    Ok(out)
}

/// Stashes the working tree (and the index) under `message`, optionally
/// with untracked files, and returns the stash commit. A clean tree is
/// refused in words, not libgit2's.
pub fn stash_push(
    path: &Path,
    identity: &GitIdentity,
    message: &str,
    include_untracked: bool,
) -> Result<String, GitError> {
    let mut repo = open(path)?;
    let flags = include_untracked.then_some(StashFlags::INCLUDE_UNTRACKED);
    let message = message.trim();
    let message = if message.is_empty() {
        "Work in progress"
    } else {
        message
    };
    match repo.stash_save(&signature(identity)?, message, flags) {
        Ok(oid) => Ok(oid.to_string()),
        Err(e) if e.code() == git2::ErrorCode::NotFound => Err(GitError::Command(
            "Nothing to stash — the working tree is clean".to_owned(),
        )),
        Err(e) => Err(e.into()),
    }
}

/// Applies `stash@{index}` and keeps the entry. A conflict is reported and
/// the entry stays, as `git stash apply` leaves it.
pub fn stash_apply(path: &Path, index: usize) -> Result<(), GitError> {
    let mut repo = open(path)?;
    Ok(repo.stash_apply(index, None)?)
}

/// Applies `stash@{index}` and drops it once it lands cleanly.
pub fn stash_pop(path: &Path, index: usize) -> Result<(), GitError> {
    let mut repo = open(path)?;
    Ok(repo.stash_pop(index, None)?)
}

/// Drops `stash@{index}` without applying it.
pub fn stash_drop(path: &Path, index: usize) -> Result<(), GitError> {
    let mut repo = open(path)?;
    Ok(repo.stash_drop(index)?)
}
