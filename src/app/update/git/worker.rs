//! The blocking halves of git jobs. Each runs on the blocking pool with a
//! snapshot of what it needs and answers with the message that applies its
//! result; none of them sees the app state.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::domain::group::ImportedCollection;
use crate::message::{GitMsg, GitView, RepoAddPayload, RepoHealth, RepoSummary, SyncPayload};
use crate::services::repos::{self, GitRepo};
use crate::services::vcs::{self, Checkout, GitError, GitIdentity, Skipped};

/// The most commits the Log loads, across every branch: the walk stops
/// here however large the repository, so opening the panel stays cheap.
/// The panel renders fewer than this and search filters within it.
const LOG_LIMIT: usize = 200;

/// What a repository's working tree should hold: the saved collections it
/// owns and the global scripts.
pub(super) struct Tree {
    pub path: PathBuf,
    pub collections: Vec<ImportedCollection>,
    pub pre_request_script: String,
    pub test_script: String,
}

impl Tree {
    fn write(&self) -> Result<Skipped, GitError> {
        vcs::write_working_tree(
            &self.path,
            &self.collections,
            &self.pre_request_script,
            &self.test_script,
        )
    }
}

fn error(e: &GitError) -> GitMsg {
    GitMsg::Error(e.to_string())
}

fn done(result: Result<String, GitError>) -> GitMsg {
    result.map_or_else(|e| error(&e), GitMsg::Done)
}

/// Writes the active repository's tree, then reads every repository's
/// state. The Local repository is the app's own and is created on demand;
/// any other one that went missing is reported, never recreated.
pub(super) fn refresh(repos: &[GitRepo], active: String, generation: u64, tree: &Tree) -> GitMsg {
    refresh_inner(repos, active, generation, Some(tree))
}

/// Reads every repository's state for the panel with a folder repository
/// (the workspace root, or one collection's folder) active. No working
/// tree is written: the folder's YAML files are already the saved form,
/// and the JSON tree must never be dumped into them.
pub(super) fn refresh_folder(repos: &[GitRepo], active: String, generation: u64) -> GitMsg {
    refresh_inner(repos, active, generation, None)
}

pub(super) fn switch_folder(
    repo: String,
    generation: u64,
    path: &Path,
    branch: &str,
    discard: bool,
) -> GitMsg {
    let mode = if discard {
        Checkout::DiscardChanges
    } else {
        Checkout::Safe
    };
    match vcs::checkout_branch(path, branch, mode) {
        Ok(()) => GitMsg::WorkspacePulled(format!("Switched to {branch}")),
        Err(GitError::Dirty(changes)) => GitMsg::SwitchBlocked {
            repo,
            generation,
            branch: branch.to_owned(),
            changes,
        },
        Err(e) => error(&e),
    }
}

pub(super) fn restore_folder(path: &Path, commit: &str) -> GitMsg {
    match vcs::checkout_commit(path, commit) {
        Ok(()) => GitMsg::WorkspacePulled(format!("Restored {}", short_hash(commit))),
        Err(e) => error(&e),
    }
}

pub(super) fn init_repo(path: &Path) -> GitMsg {
    done(vcs::init(path).map(|()| "Git repository initialized".to_owned()))
}

fn refresh_inner(
    repos: &[GitRepo],
    active: String,
    generation: u64,
    tree: Option<&Tree>,
) -> GitMsg {
    let mut view = GitView {
        repo: active,
        generation,
        summaries: Vec::new(),
        status: None,
        branches: Vec::new(),
        log: Vec::new(),
        removed_names: HashMap::new(),
        warnings: Vec::new(),
        identity: None,
        conflicts: Vec::new(),
        stashes: Vec::new(),
        tags: Vec::new(),
        remotes: Vec::new(),
    };
    for repo in repos {
        if repo.id == repos::LOCAL_ID
            && let Err(e) = vcs::init(&repo.path)
        {
            view.warnings
                .push(format!("Couldn't create the Local repository: {e}"));
        }
        let is_active = repo.id == view.repo;
        let written = match (is_active, tree) {
            (true, Some(tree)) => Some(tree.write()),
            _ => None,
        };
        // Inactive repositories only feed the summary list (branch +
        // change count): a full status there allocated a FileChange
        // per changed file and resolved remote/ahead-behind for every
        // repository on every refresh, however large they were.
        if !is_active {
            let health = match vcs::status_summary(&repo.path) {
                Ok((branch, changes)) => RepoHealth::Ready { branch, changes },
                Err(GitError::Missing(_)) => RepoHealth::Missing,
                Err(GitError::NotARepository(_)) => match vcs::repo_context(&repo.path) {
                    vcs::RepoContext::TrackedByParent { root, branch } => {
                        RepoHealth::TrackedByParent {
                            root: root.display().to_string(),
                            branch,
                        }
                    }
                    _ => RepoHealth::NotARepository,
                },
                Err(e) => RepoHealth::Failed(e.to_string()),
            };
            view.summaries.push(RepoSummary {
                id: repo.id.clone(),
                health,
            });
            continue;
        }
        let health = match vcs::status(&repo.path) {
            Ok(status) => {
                let health = RepoHealth::Ready {
                    branch: status.branch.clone(),
                    changes: status.changes.len(),
                };
                if is_active {
                    view.warnings.extend(match (written, tree) {
                        (Some(Ok(skipped)), Some(tree)) => describe(&skipped, &tree.collections),
                        (Some(Err(e)), _) => {
                            vec![format!("Couldn't update the working tree: {e}")]
                        }
                        _ => Vec::new(),
                    });
                    view.branches = vcs::branches(&repo.path).unwrap_or_default();
                    view.log = vcs::full_log(&repo.path, LOG_LIMIT);
                    view.removed_names = if tree.is_some() {
                        removed_collection_names(&repo.path, &status, &view.log)
                    } else {
                        HashMap::new()
                    };
                    view.identity = vcs::resolve_identity(&repo.path);
                    view.conflicts = vcs::conflicts(&repo.path).unwrap_or_default();
                    view.stashes = vcs::list_stashes(&repo.path).unwrap_or_default();
                    view.tags = vcs::list_tags(&repo.path).unwrap_or_default();
                    view.remotes = vcs::list_remotes(&repo.path).unwrap_or_default();
                    view.status = Some(status);
                }
                health
            }
            Err(e) => {
                if is_active {
                    view.warnings.push(format!(
                        "{e}. Nothing was written; bring the folder back or remove {} here.",
                        repo.name
                    ));
                }
                match e {
                    GitError::Missing(_) => RepoHealth::Missing,
                    GitError::NotARepository(_) => match vcs::repo_context(&repo.path) {
                        vcs::RepoContext::TrackedByParent { root, branch } => {
                            RepoHealth::TrackedByParent {
                                root: root.display().to_string(),
                                branch,
                            }
                        }
                        _ => RepoHealth::NotARepository,
                    },
                    e => RepoHealth::Failed(e.to_string()),
                }
            }
        };
        view.summaries.push(RepoSummary {
            id: repo.id.clone(),
            health,
        });
    }
    GitMsg::Loaded(Box::new(view))
}

/// Panel lines for what a working tree write left out.
fn describe(skipped: &Skipped, collections: &[ImportedCollection]) -> Vec<String> {
    let name = |id: &str| {
        collections
            .iter()
            .find(|c| c.collection.id == id)
            .map_or(id, |c| c.collection.name.as_str())
            .to_owned()
    };
    let invalid = skipped
        .invalid_ids
        .iter()
        .map(|id| format!("{} isn't in git: its id can't name a file.", name(id)));
    let unreadable = skipped
        .unreadable
        .iter()
        .map(|u| format!("{u}. Nyawit API leaves it alone."));
    invalid.chain(unreadable).collect()
}

/// Collection names, read from the last commit, for the collection files
/// the working tree deletes; the workspace no longer knows them.
fn removed_collection_names(
    path: &Path,
    status: &vcs::RepoStatus,
    log: &[vcs::CommitInfo],
) -> HashMap<String, String> {
    let deleted: HashSet<&str> = status
        .changes
        .iter()
        .filter(|c| c.state == "deleted")
        .filter_map(|c| {
            c.path
                .strip_suffix(".yml")
                .or_else(|| c.path.strip_suffix(".json"))
        })
        .collect();
    // The log spans every branch, so its first commit may be another
    // branch's tip; the names live in the checked-out commit.
    let Some(head) = log
        .iter()
        .find(|c| c.is_head)
        .filter(|_| !deleted.is_empty())
    else {
        return HashMap::new();
    };
    vcs::read_commit_collections(path, &head.id)
        .unwrap_or_default()
        .collections
        .into_iter()
        .filter(|c| deleted.contains(c.collection.id.as_str()))
        .map(|c| (c.collection.id, c.collection.name))
        .collect()
}

pub(super) fn file_diff(repo: String, generation: u64, path: &Path, file: String) -> GitMsg {
    match vcs::file_diff_sides(path, &file) {
        Ok(sides) => GitMsg::DiffLoaded {
            repo,
            generation,
            path: file,
            sides: Box::new(sides),
        },
        Err(e) => error(&e),
    }
}

/// Saves an edit from the diff's right side. A refusal — invalid
/// YAML, a file changed on disk, a write error — comes back as its
/// own message so the diff tab can show it beside the edits, which
/// stay exactly as typed.
pub(super) fn save_diff(
    repo: String,
    generation: u64,
    path: &Path,
    file: String,
    expected: Option<String>,
    content: String,
    overwrite: bool,
) -> GitMsg {
    let rejected = |reason: String, disk_changed: bool| GitMsg::DiffSaveRejected {
        repo: repo.clone(),
        generation,
        path: file.clone(),
        reason,
        disk_changed,
    };
    match vcs::save_diff_file(path, &file, expected.as_deref(), &content, overwrite) {
        Ok(vcs::SaveDiffOutcome::Saved) => GitMsg::DiffSaved {
            repo,
            generation,
            path: file,
            content,
        },
        Ok(vcs::SaveDiffOutcome::ChangedOnDisk) => rejected(
            format!(
                "{file} changed on disk since this diff loaded, so it was not \
                 overwritten. Reload it to see the disk version (your edits here \
                 are thrown away), overwrite it with your edits, or cancel and \
                 keep editing — the next save checks again."
            ),
            true,
        ),
        Ok(vcs::SaveDiffOutcome::Invalid(reason)) => rejected(reason, false),
        Err(e) => rejected(
            format!(
                "Couldn't save {file}: {e}. The file on disk is unchanged and \
                 your edits are still here."
            ),
            false,
        ),
    }
}

pub(super) fn stage(path: &Path, paths: &[String], staged: bool) -> GitMsg {
    let result = if staged {
        vcs::stage_paths(path, paths)
    } else {
        vcs::unstage_paths(path, paths)
    };
    done(result.map(|()| match (staged, paths.len()) {
        (true, 1) => "Staged 1 file".to_owned(),
        (true, n) => format!("Staged {n} files"),
        (false, 1) => "Unstaged 1 file".to_owned(),
        (false, n) => format!("Unstaged {n} files"),
    }))
}

pub(super) fn discard(path: &Path, file: &str) -> GitMsg {
    done(
        vcs::discard_paths(path, &[file.to_owned()])
            .map(|()| format!("Discarded changes to {file}")),
    )
}

pub(super) fn commit_files(repo: String, generation: u64, path: &Path, commit: String) -> GitMsg {
    GitMsg::CommitFilesLoaded {
        repo,
        generation,
        commit: commit.clone(),
        files: vcs::commit_files(path, &commit),
    }
}

pub(super) fn commit(
    tree: &Tree,
    identity: &GitIdentity,
    message: &str,
    note: Option<String>,
    push_after: bool,
) -> GitMsg {
    let committed = tree
        .write()
        .and_then(|_| vcs::commit(&tree.path, identity, message).map(|_| ()));
    committed_msg(&tree.path, identity, committed, note, push_after, false)
}

/// Commits the workspace folder exactly as it stands: its YAML files were
/// synced by the caller, and secrets/local state never enter because they
/// are stripped on write and gitignored.
pub(super) fn commit_workspace(
    path: &Path,
    identity: &GitIdentity,
    message: &str,
    note: Option<String>,
    push_after: bool,
) -> GitMsg {
    let committed = vcs::commit(path, identity, message).map(|_| ());
    committed_msg(path, identity, committed, note, push_after, false)
}

/// Commits only the staged files, exactly as the index holds them: the
/// working tree is not written first, so unstaged edits stay out.
pub(super) fn commit_staged(
    path: &Path,
    identity: &GitIdentity,
    message: &str,
    note: Option<String>,
    push_after: bool,
) -> GitMsg {
    let committed = vcs::commit_staged(path, identity, message).map(|_| ());
    committed_msg(path, identity, committed, note, push_after, true)
}

/// The status line for a commit, pushing right after it when asked. A
/// failed push never hides that the commit itself landed.
fn committed_msg(
    path: &Path,
    identity: &GitIdentity,
    committed: Result<(), GitError>,
    note: Option<String>,
    push_after: bool,
    staged_only: bool,
) -> GitMsg {
    if let Err(e) = committed {
        return error(&e);
    }
    let mut done = if staged_only {
        format!(
            "Committed the staged files as {} <{}>.",
            identity.name, identity.email
        )
    } else {
        format!("Committed as {} <{}>.", identity.name, identity.email)
    };
    if push_after {
        match vcs::push(path) {
            Ok(()) => done.push_str(" Pushed to origin."),
            Err(e) => {
                // Done, not Error: the commit landed and the panel must
                // refresh its counts either way.
                return GitMsg::Done(format!(
                    "{done} The push failed, so the commit is only on this computer: {e}"
                ));
            }
        }
    }
    if let Some(note) = note {
        done.push(' ');
        done.push_str(&note);
    }
    GitMsg::Done(done)
}

/// Settles one conflicted file. A folder repository's files are the
/// workspace, so the caller reloads it; the JSON tree is rewritten from
/// state on the next refresh either way.
pub(super) fn resolve_conflict(
    path: &Path,
    file: &str,
    resolution: &vcs::Resolution,
    folder: bool,
) -> GitMsg {
    match vcs::resolve_conflict(path, file, resolution) {
        Ok(remaining) => {
            let kept = match resolution {
                vcs::Resolution::Ours => "Kept your version",
                vcs::Resolution::Theirs => "Took their version",
                vcs::Resolution::Both => "Kept both versions",
                vcs::Resolution::Merged(_) => "Saved your merged version",
            };
            let summary = if remaining.is_empty() {
                format!("{kept} of {file}. No conflicts left — commit to finish.")
            } else {
                format!(
                    "{kept} of {file}. {} conflict(s) still to settle.",
                    remaining.len()
                )
            };
            if folder {
                GitMsg::WorkspacePulled(summary)
            } else {
                GitMsg::Done(summary)
            }
        }
        Err(e) => error(&e),
    }
}

/// Pulls the workspace folder; the caller reloads it from its files.
pub(super) fn pull_workspace(path: &Path) -> GitMsg {
    match vcs::pull(path) {
        Ok(summary) => GitMsg::WorkspacePulled(summary),
        Err(e) => error(&e),
    }
}

/// One Manage-tab action against the repository at `path`, returning
/// the status line for it. Stash push/apply/pop change the working
/// tree; the callers below reload the app from it afterwards.
fn manage_dispatch(
    path: &Path,
    action: &crate::state::git::ManageAction,
) -> Result<String, GitError> {
    use crate::state::git::ManageAction as A;
    match action {
        A::StashPush {
            message,
            include_untracked,
            identity,
        } => vcs::stash_push(path, identity, message, *include_untracked)
            .map(|_| "Stashed the working tree".to_owned()),
        A::StashApply(index) => {
            vcs::stash_apply(path, *index).map(|()| format!("Applied stash@{{{index}}}"))
        }
        A::StashPop(index) => {
            vcs::stash_pop(path, *index).map(|()| format!("Popped stash@{{{index}}}"))
        }
        A::StashDrop(index) => {
            vcs::stash_drop(path, *index).map(|()| format!("Dropped stash@{{{index}}}"))
        }
        A::CreateTag {
            name,
            message,
            identity,
        } => vcs::create_tag(path, name, message.as_deref(), identity)
            .map(|()| format!("Created tag {name}")),
        A::DeleteTag(name) => vcs::delete_tag(path, name).map(|()| format!("Deleted tag {name}")),
        A::AddRemote { name, url } => {
            vcs::add_remote(path, name, url).map(|()| format!("Added remote {name}"))
        }
        A::SetRemoteUrl { name, url } => {
            vcs::set_remote_url(path, name, url).map(|()| format!("Saved {name}'s URL"))
        }
        A::RenameRemote { old, new } => {
            vcs::rename_remote(path, old, new).map(|()| format!("Renamed {old} to {new}"))
        }
        A::RemoveRemote(name) => {
            vcs::remove_remote(path, name).map(|()| format!("Removed remote {name}"))
        }
        A::FetchRemote(name) => vcs::fetch_remote(path, name).map(|_| format!("Fetched {name}")),
        A::PushRemote(name) => vcs::push_remote(path, name).map(|_| format!("Pushed to {name}")),
    }
}

/// Whether the action rewrites working-tree files the app must reload.
fn manage_changes_tree(action: &crate::state::git::ManageAction) -> bool {
    use crate::state::git::ManageAction as A;
    matches!(
        action,
        A::StashPush { .. } | A::StashApply(_) | A::StashPop(_)
    )
}

/// Manage action on a folder repository: its files are the saved form,
/// so a stash that rewrites them reloads the workspace from disk.
pub(super) fn manage_folder(path: &Path, action: crate::state::git::ManageAction) -> GitMsg {
    match manage_dispatch(path, &action) {
        Ok(label) if manage_changes_tree(&action) => GitMsg::WorkspacePulled(label),
        Ok(label) => GitMsg::Done(label),
        Err(e) => error(&e),
    }
}

/// Manage action on a JSON-tree repository. A stash push writes the
/// saved tree first (so what is stashed is what the panel showed),
/// and any stash that rewrites the tree syncs the app back from it —
/// otherwise the next refresh would write the old collections over
/// the stash's result and silently undo it.
pub(super) fn manage_tree(
    repo: String,
    tree: Tree,
    action: crate::state::git::ManageAction,
) -> GitMsg {
    use crate::state::git::ManageAction as A;
    if matches!(action, A::StashPush { .. })
        && let Err(e) = tree.write()
    {
        return error(&e);
    }
    match manage_dispatch(&tree.path, &action) {
        Ok(label) if manage_changes_tree(&action) => synced(repo, tree, label),
        Ok(label) => GitMsg::Done(label),
        Err(e) => error(&e),
    }
}

pub(super) fn set_remote(path: &Path, url: &str) -> GitMsg {
    done(vcs::set_remote(path, url).map(|()| "Remote saved".to_owned()))
}

pub(super) fn create_branch(path: &Path, name: &str) -> GitMsg {
    done(vcs::create_branch(path, name).map(|()| format!("Created branch {name}")))
}

pub(super) fn fetch(path: &Path) -> GitMsg {
    done(vcs::fetch(path).map(|()| "Fetched from origin".to_owned()))
}

pub(super) fn push(path: &Path) -> GitMsg {
    done(vcs::push(path).map(|()| "Pushed to origin".to_owned()))
}

/// Saved edits go to disk before pulling, so git refuses to overwrite them
/// instead of the pull silently replacing them in the workspace.
pub(super) fn pull(repo: String, tree: Tree) -> GitMsg {
    let pulled = tree.write().and_then(|_| vcs::pull(&tree.path));
    match pulled {
        Ok(summary) => synced(repo, tree, format!("Pull: {summary}")),
        Err(e) => error(&e),
    }
}

/// A safe switch writes the saved collections first, so a saved but
/// uncommitted edit counts as a change the checkout refuses to overwrite.
pub(super) fn switch(
    repo: String,
    generation: u64,
    tree: Tree,
    branch: String,
    discard: bool,
) -> GitMsg {
    let mode = if discard {
        Checkout::DiscardChanges
    } else {
        Checkout::Safe
    };
    let switched = if discard {
        vcs::checkout_branch(&tree.path, &branch, mode)
    } else {
        tree.write()
            .and_then(|_| vcs::checkout_branch(&tree.path, &branch, mode))
    };
    match switched {
        Ok(()) => synced(repo, tree, format!("Switched to {branch}")),
        Err(GitError::Dirty(changes)) => GitMsg::SwitchBlocked {
            repo,
            generation,
            branch,
            changes,
        },
        Err(e) => error(&e),
    }
}

/// The collections as committed in `commit`, in place of the tree's.
pub(super) fn restore(repo: String, tree: Tree, commit: &str) -> GitMsg {
    match vcs::read_commit_collections(&tree.path, commit) {
        Ok(loaded) => GitMsg::Synced(Box::new(SyncPayload {
            repo_id: repo,
            global_script: vcs::read_commit_global_script(&tree.path, commit),
            base: tree.collections,
            loaded,
            label: format!("Restored {}", short_hash(commit)),
        })),
        Err(e) => error(&e),
    }
}

fn short_hash(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

/// The working tree's collections after git changed it, in place of the
/// tree's.
fn synced(repo: String, tree: Tree, label: String) -> GitMsg {
    match vcs::load_collections_from(&tree.path) {
        Ok(loaded) => GitMsg::Synced(Box::new(SyncPayload {
            repo_id: repo,
            global_script: vcs::read_global_script(&tree.path),
            base: tree.collections,
            loaded,
            label,
        })),
        Err(e) => error(&e),
    }
}

pub(super) fn add_folder(path: PathBuf, init: bool) -> GitMsg {
    if init && let Err(e) = vcs::init(&path) {
        return error(&e);
    }
    let path = path.canonicalize().unwrap_or(path);
    let remote_url = vcs::remote_url(&path);
    added(repos::name_from_path(&path), path, remote_url)
}

/// Clones into a directory of its own under `parent`: two remotes may well
/// share a name.
pub(super) fn clone(url: String, parent: &Path, taken: &[PathBuf]) -> GitMsg {
    let name = repos::name_from_url(&url);
    let dest = repos::unique_dir(parent, &name, taken);
    match vcs::clone_repo(&url, &dest) {
        Ok(()) => added(name, dest, Some(url)),
        Err(e) => error(&e),
    }
}

fn added(name: String, path: PathBuf, remote_url: Option<String>) -> GitMsg {
    match vcs::load_collections_from(&path) {
        Ok(loaded) => GitMsg::RepoAdded(Box::new(RepoAddPayload {
            name,
            global_script: vcs::read_global_script(&path),
            path,
            remote_url,
            loaded,
        })),
        Err(e) => error(&e),
    }
}
