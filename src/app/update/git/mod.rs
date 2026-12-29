//! The Git panel: what the user asks for becomes a queued job (see
//! [`jobs`]), whose result comes back as a message applied here or in
//! [`sync`].
//!
//! Git only ever sees saved requests. Unsaved tab edits stay in their tabs:
//! refreshing, switching repos or committing must never write them over the
//! saved versions behind the user's back.

mod jobs;
mod sync;
#[cfg(test)]
mod tests;
mod worker;

use std::collections::HashSet;
use std::path::PathBuf;

use iced::Task;

use nyawit_core::store::Change;

use crate::app::AppState;
use crate::domain::group::ImportedCollection;
use crate::message::{GitMsg, GitView, Message};
use crate::services::repos::{self, GitRepo};
use crate::services::vcs;
use crate::state::git::{
    ExpandedCommit, GitFileDiff, GitJob, GitPrompt, commit_identity, staged_count,
};

pub(super) fn handle(state: &mut AppState, msg: GitMsg) -> Task<Message> {
    match msg {
        GitMsg::JobFinished(msg) => {
            let handled = handle(state, *msg);
            Task::batch([handled, jobs::finished(state)])
        }
        GitMsg::Refresh => {
            state.git.last_refresh = Some(std::time::Instant::now());
            jobs::enqueue(state, GitJob::Refresh)
        }
        GitMsg::Loaded(view) => loaded(state, *view),
        GitMsg::DefaultIdentityLoaded(identity) => {
            state.git.default_identity = identity;
            Task::none()
        }
        GitMsg::BranchLoaded { repo, branch } => {
            if repo == state.git_active_repo {
                state.git_branch = branch;
            }
            Task::none()
        }
        GitMsg::SelectRepo(id) => {
            state.git.last_refresh = None;
            // Switching repositories closes the diff; unsaved edits in
            // it are the user's to save or throw away first.
            if id != state.git_active_repo
                && let Some(diff) = state.git_diff.as_ref().filter(|d| d.is_dirty())
            {
                state.status_message = Some(format!(
                    "{} has unsaved edits in the diff tab. Save them (Ctrl+S) or \
                     close the diff tab before switching repositories.",
                    diff.path
                ));
                return Task::none();
            }
            activate_repo(state, id)
        }
        GitMsg::ConnectToGitOpened(collection_id) => {
            state.git.log_open = true;
            state.git.bottom_tab = crate::state::git::GitBottomTab::Repositories;
            state.sidebar.panel = crate::message::SidebarPanel::Git;
            state.sidebar.collapsed = false;
            activate_repo(state, format!("collection:{collection_id}"))
        }
        GitMsg::CloneRepo => clone(state),
        GitMsg::ConnectCollectionGit(collection_id) => {
            ask_connect_collection_git(state, collection_id)
        }
        GitMsg::ConfirmConnectCollectionGit(collection_id) => {
            state.git.connect_confirm = None;
            connect_collection_git(state, &collection_id)
        }
        GitMsg::CancelConnectCollectionGit => {
            state.git.connect_confirm = None;
            Task::none()
        }
        GitMsg::OpenFolder => pick_folder(),
        GitMsg::FolderPicked(picked) => picked.map_or_else(Task::none, probe),
        GitMsg::FolderProbed { path, folder } => folder_probed(state, path, folder),
        GitMsg::ConfirmInit => confirm_init(state),
        GitMsg::DismissPrompt => match state.git.prompt.take() {
            Some(GitPrompt::Switch { .. }) => {
                iced::widget::operation::focus(crate::ui::sidebar::git::COMMIT_INPUT_ID)
            }
            _ => Task::none(),
        },
        GitMsg::RepoAdded(payload) => sync::repo_added(state, *payload),
        GitMsg::Synced(payload) => sync::synced(state, *payload),
        GitMsg::WorkspacePulled(summary) => {
            state.status_message = Some(format!("Pull: {summary}"));
            let dir = state.workspace_dir.clone();
            let reload = super::workspaces::reload_from_files(state, dir);
            let refresh = jobs::enqueue(state, GitJob::Refresh);
            Task::batch(vec![reload, refresh])
        }
        GitMsg::RemoveRepo(id) => ask_remove_repo(state, &id),
        GitMsg::ConfirmRemoveRepo {
            id,
            keep_collections,
        } => remove_repo(state, &id, keep_collections),
        GitMsg::ReloadTab(tab) => {
            sync::reload_tab(state, &tab);
            Task::none()
        }
        GitMsg::KeepMine(tab) => {
            sync::keep_mine(state, &tab);
            Task::none()
        }
        GitMsg::SwitchBlocked {
            repo,
            generation,
            branch,
            changes,
        } => {
            if is_current(state, &repo, generation) {
                state.git.prompt = Some(GitPrompt::Switch {
                    repo,
                    generation,
                    branch,
                    changes,
                });
            }
            Task::none()
        }
        GitMsg::AskRestore(id) => {
            state.git_restore_confirm = Some(id);
            Task::none()
        }
        GitMsg::CancelRestore => {
            state.git_restore_confirm = None;
            Task::none()
        }
        GitMsg::DiffLoaded {
            repo,
            generation,
            path,
            sides,
        } => {
            // Only the diff still open takes the result: one closed or
            // replaced meanwhile stays closed. A diff with unsaved
            // edits is never rebuilt under the user's hands: the
            // refresh that read this may not know about them, and the
            // save's disk check is what settles any real clash.
            if is_current(state, &repo, generation)
                && state
                    .git_diff
                    .as_ref()
                    .is_some_and(|d| d.path == path && !d.is_dirty())
            {
                apply_diff_sides(state, path, *sides);
            }
            Task::none()
        }
        GitMsg::DiffBeforeEdited(msg) => diff_editor_edited(state, true, &msg),
        GitMsg::DiffAfterEdited(msg) => diff_editor_edited(state, false, &msg),
        GitMsg::SaveDiff => save_diff(state, false, false),
        GitMsg::SaveDiffOverwrite => save_diff(state, true, false),
        GitMsg::ReloadDiff => reload_diff(state),
        GitMsg::DismissDiffDiskChanged => {
            if let Some(diff) = &mut state.git_diff {
                diff.disk_changed = false;
                diff.error = None;
            }
            Task::none()
        }
        GitMsg::DiffSaved {
            repo,
            generation,
            path,
            content,
        } => diff_saved(state, &repo, generation, &path, content),
        GitMsg::DiffSaveRejected {
            repo,
            generation,
            path,
            reason,
            disk_changed,
        } => {
            if is_current(state, &repo, generation)
                && let Some(diff) = state.git_diff.as_mut().filter(|d| d.path == path)
            {
                diff.saving = false;
                diff.close_after_save = false;
                diff.disk_changed = disk_changed;
                diff.error = Some(reason.clone());
                state.status_message = Some(reason);
            }
            Task::none()
        }
        GitMsg::CommitFilesLoaded {
            repo,
            generation,
            commit,
            files,
        } => {
            if is_current(state, &repo, generation)
                && let Some(expanded) = state
                    .git
                    .expanded_commit
                    .as_mut()
                    .filter(|e| e.id == commit)
            {
                expanded.files = Some(files);
            }
            Task::none()
        }
        GitMsg::AskDiscard(path) => {
            if state
                .git_diff
                .as_ref()
                .is_some_and(|d| d.path == path && d.is_dirty())
            {
                state.status_message = Some(format!(
                    "{path} has unsaved edits in the diff tab. Save them (Ctrl+S) or \
                     close the diff tab before discarding the file's changes."
                ));
                return Task::none();
            }
            if state.git_status.as_ref().is_some_and(|status| {
                status
                    .changes
                    .iter()
                    .any(|c| c.path == path && c.conflicted)
            }) {
                state.status_message = Some(
                    "That file was changed on both sides. Click it in the Conflicts group to settle it instead of discarding it."
                        .to_owned(),
                );
                return Task::none();
            }
            state.git.prompt = Some(GitPrompt::Discard {
                repo: state.git_active_repo.clone(),
                generation: state.git.generation,
                path,
            });
            Task::none()
        }
        GitMsg::ConfirmDiscard => confirm_discard(state),
        GitMsg::Done(message) => {
            state.status_message = Some(message);
            jobs::enqueue(state, GitJob::Refresh)
        }
        GitMsg::Error(error) => {
            // A conflicted pull leaves files to settle: refresh so the
            // Conflicts group shows them. Other errors changed nothing
            // the panel doesn't already know.
            let conflict = error.to_lowercase().contains("conflict");
            state.status_message = Some(if conflict {
                format!(
                    "{error} Click each file in the Conflicts group in the Commit \
                     panel to settle it (keep mine, use theirs, or keep both), then \
                     commit to finish."
                )
            } else {
                format!("Git error: {error}")
            });
            if conflict {
                jobs::enqueue(state, GitJob::Refresh)
            } else {
                Task::none()
            }
        }
        GitMsg::ToggleGroup(group) => {
            if !state.git.collapsed_groups.remove(&group) {
                state.git.collapsed_groups.insert(group);
            }
            Task::none()
        }
        GitMsg::ToggleBranchPopup => {
            state.git.branch_popup_open = !state.git.branch_popup_open;
            Task::none()
        }
        GitMsg::CloseBranchPopup => {
            state.git.branch_popup_open = false;
            Task::none()
        }
        GitMsg::ToggleGitLog => {
            state.git.log_open = !state.git.log_open;
            Task::none()
        }
        GitMsg::SelectGitBottomTab(tab) => {
            state.git.bottom_tab = tab;
            state.git.log_open = true;
            Task::none()
        }
        GitMsg::ToggleGitBottomTab(tab) => {
            // Clicking the open tab again closes the window, as the
            // status bar's Log toggle does; another tab just switches.
            if state.git.log_open && state.git.bottom_tab == tab {
                state.git.log_open = false;
            } else {
                state.git.bottom_tab = tab;
                state.git.log_open = true;
            }
            Task::none()
        }
        GitMsg::OpenConflict(path) => {
            if state.git.conflicts.iter().any(|c| c.path == path) {
                state.git.conflict_dialog = Some(path);
            }
            Task::none()
        }
        GitMsg::CloseConflict => {
            state.git.conflict_dialog = None;
            Task::none()
        }
        GitMsg::AskPush => ask_sync(state, true),
        GitMsg::AskPull => ask_sync(state, false),
        GitMsg::ConfirmPush => confirm_sync(state, true),
        GitMsg::ConfirmPull => confirm_sync(state, false),
        GitMsg::CloneUrlChanged(value) => edit(&mut state.git_clone_url, value),
        GitMsg::CommitMessageChanged(value) => edit(&mut state.git_commit_message, value),
        GitMsg::HistorySearchChanged(value) => edit(&mut state.git_history_search, value),
        GitMsg::RemoteUrlChanged(value) => edit(&mut state.git_remote_input, value),
        GitMsg::NewBranchNameChanged(value) => edit(&mut state.git_new_branch, value),
        GitMsg::ManageStashMessageChanged(value) => {
            edit(&mut state.git.manage_stash_message, value)
        }
        GitMsg::ManageStashUntrackedToggled => {
            state.git.manage_stash_untracked = !state.git.manage_stash_untracked;
            Task::none()
        }
        GitMsg::ManageTagNameChanged(value) => edit(&mut state.git.manage_tag_name, value),
        GitMsg::ManageTagMessageChanged(value) => edit(&mut state.git.manage_tag_message, value),
        GitMsg::ManageRemoteNameChanged(value) => edit(&mut state.git.manage_remote_name, value),
        GitMsg::ManageRemoteUrlChanged(value) => edit(&mut state.git.manage_remote_url, value),
        GitMsg::ManageRenameRemoteStarted(name) => {
            state.git.manage_remote_name.clone_from(&name);
            state.git.manage_rename_from = Some(name);
            Task::none()
        }
        action => act(state, action),
    }
}

fn edit(field: &mut String, value: String) -> Task<Message> {
    *field = value;
    Task::none()
}

/// The panel's actions on the active repository, each queued as a job.
fn act(state: &mut AppState, action: GitMsg) -> Task<Message> {
    let repo = state.git_active_repo.clone();
    // The workspace folder has no JSON working tree to switch or restore
    // from: branch switches and restores there would need the file-format
    // sync, so point at the workspace menu instead of silently doing the
    // wrong thing.
    if repo == repos::WORKSPACE_ID
        && matches!(action, GitMsg::SwitchBranch(_) | GitMsg::RestoreCommit(_))
    {
        state.status_message = Some(
            "Branch switch and restore aren't available for the workspace folder here; \
             use the workspace menu, or keep a repository for the JSON working tree."
                .to_owned(),
        );
        return Task::none();
    }
    let job = match action {
        GitMsg::Commit => return commit(state, false),
        GitMsg::CommitAndPush => return commit(state, true),
        GitMsg::ResolveConflict { path, resolution } => {
            state.git.conflict_dialog = None;
            GitJob::ResolveConflict {
                repo,
                path,
                resolution,
            }
        }
        GitMsg::SetRemote => {
            let url = state.git_remote_input.trim().to_owned();
            if url.is_empty() {
                return Task::none();
            }
            GitJob::SetRemote { repo, url }
        }
        GitMsg::CreateBranch => {
            state.git.branch_popup_open = false;
            let name = std::mem::take(&mut state.git_new_branch).trim().to_owned();
            if name.is_empty() {
                return Task::none();
            }
            GitJob::CreateBranch { repo, name }
        }
        GitMsg::InitRepo(repo) => GitJob::InitRepo { repo },
        GitMsg::Fetch => GitJob::Fetch { repo },
        GitMsg::SwitchBranch(branch) => {
            state.git.branch_popup_open = false;
            if jobs::is_folder_repo(state, &repo) {
                crate::app::boot::persist_workspace_folders(state);
            }
            GitJob::Switch {
                repo,
                branch,
                discard: false,
            }
        }
        GitMsg::DiscardAndSwitch(branch) => match state
            .git
            .prompt
            .take_if(|p| matches!(p, GitPrompt::Switch { .. }))
        {
            Some(GitPrompt::Switch {
                repo, generation, ..
            }) if is_current(state, &repo, generation) => GitJob::Switch {
                repo,
                branch,
                discard: true,
            },
            _ => return Task::none(),
        },
        GitMsg::RestoreCommit(commit) => {
            state.git_restore_confirm = None;
            GitJob::Restore { repo, commit }
        }
        GitMsg::SetStaged { path, staged } => {
            if staged && diff_dirty_path(state).as_deref() == Some(path.as_str()) {
                return refuse_dirty_diff(state, "staging it");
            }
            GitJob::Stage {
                repo,
                paths: vec![path],
                staged,
            }
        }
        GitMsg::SetGroupStaged { paths, staged } => {
            if staged && diff_dirty_path(state).is_some_and(|dirty| paths.contains(&dirty)) {
                return refuse_dirty_diff(state, "staging it");
            }
            GitJob::Stage {
                repo,
                paths,
                staged,
            }
        }
        GitMsg::StageAll => {
            if diff_dirty_path(state).is_some() {
                return refuse_dirty_diff(state, "staging everything");
            }
            let paths = change_paths(state, |c| !c.staged && !c.conflicted);
            if paths.is_empty() {
                return Task::none();
            }
            GitJob::Stage {
                repo,
                paths,
                staged: true,
            }
        }
        GitMsg::UnstageAll => {
            let paths = change_paths(state, |c| c.staged);
            if paths.is_empty() {
                return Task::none();
            }
            GitJob::Stage {
                repo,
                paths,
                staged: false,
            }
        }
        GitMsg::OpenFileDiff(path) => {
            // A conflicted file opens its resolution dialog, as
            // IntelliJ opens the merge tool from the Conflicts group;
            // the diff tab is for ordinary changes.
            if state.git.conflicts.iter().any(|c| c.path == path) {
                state.git.conflict_dialog = Some(path);
                return Task::none();
            }
            // One diff tab follows the picked file, so picking another
            // would throw unsaved edits away: refuse until they are
            // saved or the tab is closed.
            if let Some(diff) = state
                .git_diff
                .as_ref()
                .filter(|d| d.path != path && d.is_dirty())
            {
                state.status_message = Some(format!(
                    "{} has unsaved edits in the diff tab. Save them (Ctrl+S) or \
                     close the diff tab before opening another file's diff.",
                    diff.path
                ));
                return Task::none();
            }
            // IntelliJ's Commit window: the file opens in the one diff
            // editor tab, titled with its friendly name; picking
            // another file retitles that tab instead of adding one.
            let title = crate::ui::sidebar::git::changes::change_label(
                &path,
                &state.collections,
                &state.sidebar.git_removed_names,
            );
            state.tabs.open_git_diff(title, path.clone());
            state.sidebar.close_environment_editor();
            if state.git_diff.as_ref().is_some_and(|d| d.path == path) {
                // Already read (or loading): just bring the tab up.
                return Task::none();
            }
            state.git_diff = Some(GitFileDiff::loading(path.clone()));
            GitJob::FileDiff { repo, path }
        }
        GitMsg::ToggleCommitFiles(commit) => {
            if state
                .git
                .expanded_commit
                .as_ref()
                .is_some_and(|e| e.id == commit)
            {
                state.git.expanded_commit = None;
                return Task::none();
            }
            state.git.expanded_commit = Some(ExpandedCommit {
                id: commit.clone(),
                files: None,
            });
            GitJob::CommitFiles { repo, commit }
        }
        GitMsg::ManageStashPush => {
            let Some(identity) = manage_identity(state) else {
                return Task::none();
            };
            let message = std::mem::take(&mut state.git.manage_stash_message)
                .trim()
                .to_owned();
            GitJob::Manage {
                repo,
                action: crate::state::git::ManageAction::StashPush {
                    message,
                    include_untracked: state.git.manage_stash_untracked,
                    identity,
                },
            }
        }
        GitMsg::ManageStashApply(index) => GitJob::Manage {
            repo,
            action: crate::state::git::ManageAction::StashApply(index),
        },
        GitMsg::ManageStashPop(index) => GitJob::Manage {
            repo,
            action: crate::state::git::ManageAction::StashPop(index),
        },
        GitMsg::ManageStashDrop(index) => GitJob::Manage {
            repo,
            action: crate::state::git::ManageAction::StashDrop(index),
        },
        GitMsg::ManageCreateTag => {
            let name = std::mem::take(&mut state.git.manage_tag_name)
                .trim()
                .to_owned();
            if name.is_empty() {
                state.status_message = Some("Enter a tag name first".to_owned());
                return Task::none();
            }
            let Some(identity) = manage_identity(state) else {
                return Task::none();
            };
            let message = std::mem::take(&mut state.git.manage_tag_message)
                .trim()
                .to_owned();
            GitJob::Manage {
                repo,
                action: crate::state::git::ManageAction::CreateTag {
                    name,
                    message: (!message.is_empty()).then_some(message),
                    identity,
                },
            }
        }
        GitMsg::ManageDeleteTag(name) => GitJob::Manage {
            repo,
            action: crate::state::git::ManageAction::DeleteTag(name),
        },
        GitMsg::ManageAddRemote => {
            let (name, url) = manage_remote_fields(state);
            if name.is_empty() || url.is_empty() {
                state.status_message = Some("Enter the remote's name and URL first".to_owned());
                return Task::none();
            }
            state.git.manage_remote_name.clear();
            state.git.manage_remote_url.clear();
            GitJob::Manage {
                repo,
                action: crate::state::git::ManageAction::AddRemote { name, url },
            }
        }
        GitMsg::ManageSaveRemoteUrl => {
            let (name, url) = manage_remote_fields(state);
            if name.is_empty() || url.is_empty() {
                state.status_message = Some("Enter the remote's name and URL first".to_owned());
                return Task::none();
            }
            GitJob::Manage {
                repo,
                action: crate::state::git::ManageAction::SetRemoteUrl { name, url },
            }
        }
        GitMsg::ManageRenameRemoteConfirmed => {
            let Some(old) = state.git.manage_rename_from.take() else {
                return Task::none();
            };
            let new = state.git.manage_remote_name.trim().to_owned();
            if new.is_empty() || new == old {
                state.status_message =
                    Some("Enter the remote's new name in the name field".to_owned());
                state.git.manage_rename_from = Some(old);
                return Task::none();
            }
            state.git.manage_remote_name.clear();
            GitJob::Manage {
                repo,
                action: crate::state::git::ManageAction::RenameRemote { old, new },
            }
        }
        GitMsg::ManageRemoveRemote(name) => GitJob::Manage {
            repo,
            action: crate::state::git::ManageAction::RemoveRemote(name),
        },
        GitMsg::ManageFetchRemote(name) => GitJob::Manage {
            repo,
            action: crate::state::git::ManageAction::FetchRemote(name),
        },
        GitMsg::ManagePushRemote(name) => GitJob::Manage {
            repo,
            action: crate::state::git::ManageAction::PushRemote(name),
        },
        _ => return Task::none(),
    };
    jobs::enqueue(state, job)
}

/// Who a stash or annotated tag is made as: the commit identity, or a
/// status line saying where to set it.
fn manage_identity(state: &mut AppState) -> Option<vcs::GitIdentity> {
    let identity = commit_identity(
        &state.git_user_name,
        &state.git_user_email,
        state.git.repo_identity.as_ref(),
    );
    if identity.is_none() {
        state.status_message =
            Some("Set your name and email in Settings → Git, or in your git config".to_owned());
    }
    identity
}

fn manage_remote_fields(state: &AppState) -> (String, String) {
    (
        state.git.manage_remote_name.trim().to_owned(),
        state.git.manage_remote_url.trim().to_owned(),
    )
}

/// The changed paths the panel last read that `keep` accepts.
fn change_paths(state: &AppState, keep: impl Fn(&vcs::FileChange) -> bool) -> Vec<String> {
    state.git_status.as_ref().map_or_else(Vec::new, |status| {
        status
            .changes
            .iter()
            .filter(|c| keep(c))
            .map(|c| c.path.clone())
            .collect()
    })
}

/// Discards the file the prompt asked about, when the prompt still
/// describes the repository on screen.
fn confirm_discard(state: &mut AppState) -> Task<Message> {
    match state
        .git
        .prompt
        .take_if(|p| matches!(p, GitPrompt::Discard { .. }))
    {
        Some(GitPrompt::Discard {
            repo,
            generation,
            path,
        }) if is_current(state, &repo, generation) => {
            if state.git_diff.as_ref().is_some_and(|d| d.path == path) {
                state.git_diff = None;
            }
            jobs::enqueue(state, GitJob::Discard { repo, path })
        }
        _ => Task::none(),
    }
}

/// The push/pull question, with the counts the panel last read. With no
/// remote or nothing to move, the answer is a status line instead.
fn ask_sync(state: &mut AppState, push: bool) -> Task<Message> {
    let Some(status) = &state.git_status else {
        return Task::none();
    };
    if status.remote_url.is_none() {
        state.status_message = Some(
            "This repository has no remote yet. Set one in the Git window's \
             Repositories tab first."
                .to_owned(),
        );
        state.git.bottom_tab = crate::state::git::GitBottomTab::Repositories;
        state.git.log_open = true;
        return Task::none();
    }
    let (branch, ahead, behind) = (status.branch.clone(), status.ahead, status.behind);
    if push && ahead == 0 && behind == 0 {
        state.status_message =
            Some("Nothing to push — the remote already has everything.".to_owned());
        return Task::none();
    }
    if !push && behind == 0 {
        state.status_message = Some(if ahead == 0 {
            "Already up to date — the remote has nothing new.".to_owned()
        } else {
            format!(
                "Nothing to pull. You have {ahead} commit(s) the remote doesn't; push them when ready."
            )
        });
        return Task::none();
    }
    let repo = state.git_active_repo.clone();
    let generation = state.git.generation;
    state.git.prompt = Some(if push {
        GitPrompt::Push {
            repo,
            generation,
            branch,
            ahead,
            behind,
        }
    } else {
        GitPrompt::Pull {
            repo,
            generation,
            branch,
            ahead,
            behind,
            uncommitted: change_paths(state, |_| true),
        }
    });
    Task::none()
}

/// Runs the push or pull the prompt asked about, when it still describes
/// the repository on screen.
fn confirm_sync(state: &mut AppState, push: bool) -> Task<Message> {
    let prompt = state.git.prompt.take_if(|p| {
        matches!(
            (push, p),
            (true, GitPrompt::Push { .. }) | (false, GitPrompt::Pull { .. })
        )
    });
    let Some(
        GitPrompt::Push {
            repo, generation, ..
        }
        | GitPrompt::Pull {
            repo, generation, ..
        },
    ) = prompt
    else {
        return Task::none();
    };
    if !is_current(state, &repo, generation) {
        return Task::none();
    }
    jobs::enqueue(
        state,
        if push {
            GitJob::Push { repo }
        } else {
            GitJob::Pull { repo }
        },
    )
}

/// Whether a result read for `repo` in `generation` still describes what
/// the panel shows.
fn is_current(state: &AppState, repo: &str, generation: u64) -> bool {
    repo == state.git_active_repo && generation == state.git.generation
}

fn loaded(state: &mut AppState, view: GitView) -> Task<Message> {
    if !is_current(state, &view.repo, view.generation) {
        return Task::none();
    }
    state.git_repo_summaries = view.summaries;
    state.git_status = view.status;
    state.git_branch = state.git_status.as_ref().map(|s| s.branch.clone());
    state.git_branches = view.branches;
    state.git_log = view.log;
    state.sidebar.git_removed_names = view.removed_names;
    state.git.warnings = view.warnings;
    state.git.repo_identity = view.identity;
    state.git.conflicts = view.conflicts;
    state.git.stashes = view.stashes;
    state.git.tags = view.tags;
    state.git.remotes = view.remotes;
    if state
        .git
        .conflict_dialog
        .as_ref()
        .is_some_and(|path| !state.git.conflicts.iter().any(|c| &c.path == path))
    {
        state.git.conflict_dialog = None;
    }
    sync::prune_changed_upstream(state);
    // An opened commit the log no longer holds closes with it.
    if state
        .git
        .expanded_commit
        .as_ref()
        .is_some_and(|e| !state.git_log.iter().any(|c| c.id == e.id))
    {
        state.git.expanded_commit = None;
    }
    // The open diff follows its file: gone from the changes it closes,
    // still changed it is read again so staging shows in it. Unsaved
    // edits in it are exempt from both: they stay until the user
    // saves or closes the tab, whatever the refresh found.
    if state.git_diff.as_ref().is_some_and(GitFileDiff::is_dirty) {
        return Task::none();
    }
    match state.git_diff.as_ref().map(|d| d.path.clone()) {
        Some(path)
            if state
                .git_status
                .as_ref()
                .is_some_and(|s| s.changes.iter().any(|c| c.path == path)) =>
        {
            jobs::enqueue(
                state,
                GitJob::FileDiff {
                    repo: state.git_active_repo.clone(),
                    path,
                },
            )
        }
        Some(_) => {
            state.git_diff = None;
            // A restored tab can carry a stale unsaved flag for edits
            // that were never restored with it; with no diff open
            // there is nothing unsaved left to ask about.
            sync_diff_tab_modified(state);
            Task::none()
        }
        None => Task::none(),
    }
}

/// The path whose diff holds unsaved edits, when it does.
pub(super) fn diff_dirty_path(state: &AppState) -> Option<String> {
    state
        .git_diff
        .as_ref()
        .filter(|d| d.is_dirty())
        .map(|d| d.path.clone())
}

/// Refuses an action that would leave the diff's unsaved edits out
/// or throw them away, saying what to do instead.
fn refuse_dirty_diff(state: &mut AppState, action: &str) -> Task<Message> {
    if let Some(path) = diff_dirty_path(state) {
        state.status_message = Some(format!(
            "{path} has unsaved edits in the diff tab, and they are not in the \
             file yet. Save them (Ctrl+S in the diff tab) or close the diff tab \
             before {action}."
        ));
    }
    Task::none()
}

/// Mirrors the diff's unsaved state onto its tab, so the tab strip's
/// dot, the close prompt, and the quit prompt all see it.
fn sync_diff_tab_modified(state: &mut AppState) {
    let dirty = state.git_diff.as_ref().is_some_and(GitFileDiff::is_dirty);
    for tab in &mut state.tabs.tabs {
        if tab.is_git_diff() {
            tab.modified = dirty;
        }
    }
}

/// Puts freshly read sides into the open diff. A reload whose
/// working copy is unchanged (staging, a commit landing, the
/// refresh after a save) keeps the After editor — cursor, selection,
/// scroll — and only the Before side and the tints move.
fn apply_diff_sides(state: &mut AppState, path: String, sides: vcs::DiffSides) {
    let keep_after = state.git_diff.as_ref().is_some_and(|d| {
        d.path == path
            && d.after.is_some()
            && d.loaded_after.is_some()
            && d.loaded_after == sides.after
            && d.editable == sides.editable
    });
    let syntax = crate::state::git::diff_syntax(&path);
    let mut diff = if keep_after {
        state.git_diff.take().expect("checked above")
    } else {
        GitFileDiff::loading(path.clone())
    };
    diff.text = if sides.diff.trim().is_empty() {
        "No uncommitted changes.".to_owned()
    } else {
        sides.diff
    };
    diff.loaded_before.clone_from(&sides.before);
    diff.loaded_after.clone_from(&sides.after);
    diff.editable = sides.editable;
    diff.note = sides.note;
    diff.error = None;
    diff.disk_changed = false;
    diff.saving = false;
    diff.before = sides
        .before
        .as_deref()
        .map(|text| crate::ui::widgets::nyawit_editor::NyawitEditor::new(text, syntax, true));
    if !keep_after {
        diff.after = sides.after.as_deref().map(|text| {
            crate::ui::widgets::nyawit_editor::NyawitEditor::new(text, syntax, !sides.editable)
        });
    }
    state.git_diff = Some(diff);
    retint_diff(state);
    sync_diff_tab_modified(state);
}

/// Recolours the diff's removed/added rows from the two sides as
/// they now stand, so editing re-tints live like Android Studio.
fn retint_diff(state: &mut AppState) {
    let t = state.tokens();
    let removed_tint = iced::Color {
        a: 0.12,
        ..t.status.error
    };
    let added_tint = iced::Color {
        a: 0.12,
        ..t.status.success
    };
    let Some(diff) = &mut state.git_diff else {
        return;
    };
    let before = diff.loaded_before.clone().unwrap_or_default();
    let after = diff.after.as_ref().map_or_else(
        String::new,
        crate::ui::widgets::nyawit_editor::NyawitEditor::content,
    );
    let (removed, added) = vcs::changed_lines(&before, &after);
    if let Some(editor) = &mut diff.before {
        editor.set_line_tints(&removed, removed_tint);
    }
    if let Some(editor) = &mut diff.after {
        editor.set_line_tints(&added, added_tint);
    }
}

/// An editor event on one diff side. The two sides scroll together,
/// as Android Studio's do; an edit on the right updates the tab's
/// unsaved dot and the row tints, and clears the last refusal.
fn diff_editor_edited(
    state: &mut AppState,
    before_side: bool,
    msg: &crate::ui::widgets::nyawit_editor::Msg,
) -> Task<Message> {
    let Some(diff) = &mut state.git_diff else {
        return Task::none();
    };
    let editor = if before_side {
        &mut diff.before
    } else {
        &mut diff.after
    };
    let Some(editor) = editor else {
        return Task::none();
    };
    let task = editor.update(msg);
    let scroll_y = editor.scroll_y();
    // The other side follows this one's scroll. Pixel-for-pixel is
    // an approximation when lines were inserted, but it keeps the
    // two versions beside each other instead of drifting apart.
    let other = if before_side {
        &mut diff.after
    } else {
        &mut diff.before
    };
    if let Some(other) = other {
        other.set_scroll_y(scroll_y);
    }
    if !before_side && msg.edits_content() {
        diff.error = None;
        diff.disk_changed = false;
        retint_diff(state);
        sync_diff_tab_modified(state);
    }
    task.map(move |msg| {
        Message::Git(if before_side {
            GitMsg::DiffBeforeEdited(msg)
        } else {
            GitMsg::DiffAfterEdited(msg)
        })
    })
}

/// Saves the diff's right side to its file — the explicit save.
/// Nothing to save, a read-only side, or a save already running is
/// a status line, never a silent no-op the user could mistake for
/// success. `close_after` closes the tab once the save lands (the
/// close prompt's Save).
pub(super) fn save_diff(state: &mut AppState, overwrite: bool, close_after: bool) -> Task<Message> {
    let Some(diff) = &state.git_diff else {
        return Task::none();
    };
    if diff.saving {
        return Task::none();
    }
    if !diff.editable {
        state.status_message = Some(
            diff.note
                .clone()
                .unwrap_or_else(|| "This diff is read-only.".to_owned()),
        );
        return Task::none();
    }
    let Some(editor) = &diff.after else {
        return Task::none();
    };
    let content = editor.content();
    if !overwrite && !diff.is_dirty() {
        state.status_message = Some(format!("{} is already saved.", diff.path));
        if close_after {
            close_diff_tab(state);
        }
        return Task::none();
    }
    let job = GitJob::SaveDiff {
        repo: state.git_active_repo.clone(),
        path: diff.path.clone(),
        expected: diff.loaded_after.clone(),
        content,
        overwrite,
    };
    if let Some(diff) = &mut state.git_diff {
        diff.saving = true;
        diff.close_after_save = close_after;
        diff.error = None;
        diff.disk_changed = false;
    }
    jobs::enqueue(state, job)
}

/// Throws the diff's edits away and reads the file as it now is on
/// disk (the changed-on-disk banner's Reload).
fn reload_diff(state: &mut AppState) -> Task<Message> {
    let Some(diff) = &state.git_diff else {
        return Task::none();
    };
    let path = diff.path.clone();
    state.git_diff = Some(GitFileDiff::loading(path.clone()));
    sync_diff_tab_modified(state);
    jobs::enqueue(
        state,
        GitJob::FileDiff {
            repo: state.git_active_repo.clone(),
            path,
        },
    )
}

/// Closes the diff tab and the diff with it.
fn close_diff_tab(state: &mut AppState) {
    if let Some(tab) = state.tabs.tabs.iter().find(|t| t.is_git_diff()) {
        let id = tab.id.clone();
        state.tabs.close(&id);
    }
    state.git_diff = None;
}

/// A diff save landed: the file holds `content`, the tab is clean,
/// and what the file feeds — the workspace's requests, or the
/// collection a JSON repository holds — is refreshed so an open
/// request tab shows the saved version (a tab with its own unsaved
/// edits keeps them and is flagged, as after a pull). The panel
/// refreshes last, so the changes list and the diff re-read.
fn diff_saved(
    state: &mut AppState,
    repo: &str,
    generation: u64,
    path: &str,
    content: String,
) -> Task<Message> {
    if !is_current(state, repo, generation) {
        return Task::none();
    }
    let Some(diff) = state.git_diff.as_mut().filter(|d| d.path == path) else {
        return Task::none();
    };
    diff.saving = false;
    diff.error = None;
    diff.disk_changed = false;
    diff.loaded_after = Some(content);
    let close_after = diff.close_after_save;
    diff.close_after_save = false;
    sync_diff_tab_modified(state);
    retint_diff(state);

    let before = sync::open_requests(state);
    if jobs::is_folder_repo(state, repo) {
        // The folder's YAML files are the workspace: reload its data
        // side off the UI thread, keeping live tabs, then bring the tabs
        // up to date when the reload lands.
        return super::workspaces::reload_workspace_data(
            state,
            crate::state::workspaces::ReloadOrigin::GitDiffSaved {
                before,
                path: path.to_owned(),
                close_after,
            },
        );
    }
    let mut note = None;
    if let Some(repo_path) = jobs::repo_path(state, repo) {
        // A collection repository's files are generated from state,
        // so the edited file must come back into state or the next
        // refresh would write the old version over it.
        match vcs::load_collections_from(&repo_path) {
            Ok(loaded) => {
                let unreadable = loaded
                    .unreadable
                    .iter()
                    .find(|u| u.file == path)
                    .map(ToString::to_string);
                sync::apply(state, loaded.collections);
                apply_global_script(state, vcs::read_global_script(&repo_path));
                sync::resync_tabs(state, &before);
                if let Some(unreadable) = unreadable {
                    note = Some(format!(
                        "{unreadable}, so the workspace kept its version and the \
                         next refresh will leave the file as saved"
                    ));
                }
            }
            Err(e) => {
                note = Some(format!("the repository couldn't be re-read ({e})"));
            }
        }
    }
    finish_diff_saved(state, path, close_after, note)
}

/// The tail of a diff save: says what happened, settles a pending quit,
/// closes the diff when asked and refreshes the panel last.
fn finish_diff_saved(
    state: &mut AppState,
    path: &str,
    close_after: bool,
    note: Option<String>,
) -> Task<Message> {
    state.status_message = Some(match note {
        Some(note) => format!("Saved {path}, but {note}."),
        None => format!("Saved {path}."),
    });
    if state.quit_pending {
        state.quit_pending = false;
        super::app_msg::refresh_modified_flags(state);
        if state.tabs.tabs.iter().any(|tab| tab.modified) {
            state.quit_confirm = true;
        }
    }
    // Typing that landed while the save ran is still unsaved: the
    // tab stays open for it instead of closing over it.
    if close_after && !state.git_diff.as_ref().is_some_and(GitFileDiff::is_dirty) {
        close_diff_tab(state);
    }
    jobs::enqueue(state, GitJob::Refresh)
}

/// A folder-repo diff save finished reloading the workspace data side
/// (or failed to): bring the open request tabs up to date with it (or
/// flag that they may still show the old version), then finish the save.
pub(super) fn finish_diff_saved_reload(
    state: &mut AppState,
    ok: bool,
    before: &std::collections::HashMap<String, String>,
    path: &str,
    close_after: bool,
) -> Task<Message> {
    let note = if ok {
        sync::resync_tabs(state, before);
        None
    } else {
        Some(
            "the workspace couldn't be reloaded from its files, so open tabs \
             may still show the old version; restart the app to load it"
                .to_owned(),
        )
    };
    finish_diff_saved(state, path, close_after, note)
}

fn commit(state: &mut AppState, push_after: bool) -> Task<Message> {
    // Edits still only in the diff editor are not in the file, so a
    // commit now would silently leave them out.
    if diff_dirty_path(state).is_some() {
        return refuse_dirty_diff(state, "committing");
    }
    let message = state.git_commit_message.trim().to_owned();
    if message.is_empty() {
        state.status_message = Some(crate::i18n::tr("Enter a commit message first").to_owned());
        return Task::none();
    }
    let repo = state.git_active_repo.clone();
    let Some(identity) = commit_identity(
        &state.git_user_name,
        &state.git_user_email,
        state.git.repo_identity.as_ref(),
    ) else {
        state.status_message =
            Some("Set your name and email in Settings → Git, or in your git config".to_owned());
        return Task::none();
    };
    if !state.git.conflicts.is_empty() {
        state.status_message = Some(
            "Some files were changed on both sides. Click each one in the Conflicts group to pick which version to keep, then commit."
                .to_owned(),
        );
        return Task::none();
    }
    if push_after
        && state
            .git_status
            .as_ref()
            .is_none_or(|status| status.remote_url.is_none())
    {
        state.status_message =
            Some("This repository has no remote to push to yet. Set one in the Git window's Repositories tab first.".to_owned());
        return Task::none();
    }
    // Anything staged commits alone, exactly as the index holds it;
    // nothing staged keeps the old commit-everything behaviour below.
    let staged = state
        .git_status
        .as_ref()
        .map_or(0, |status| staged_count(&status.changes));
    if staged > 0 {
        if jobs::is_folder_repo(state, &repo)
            && let Some(path) = jobs::repo_path(state, &repo)
            && vcs::has_conflicts(&path)
        {
            state.status_message =
                Some("Resolve the merge conflicts before committing.".to_owned());
            return Task::none();
        }
        state.git_commit_message.clear();
        return jobs::enqueue(
            state,
            GitJob::CommitStaged {
                repo,
                message,
                identity,
                push_after,
            },
        );
    }
    if jobs::is_folder_repo(state, &repo) {
        // The folder's YAML files are the commit content: sync them first,
        // and never commit over unresolved merge conflicts.
        let Some(path) = jobs::repo_path(state, &repo) else {
            return Task::none();
        };
        // Preview gate: an unstaged commit stages everything, so show
        // the secret findings commit_preview sees before enqueueing —
        // the message stays typed, nothing is staged or committed.
        crate::app::boot::persist_workspace_folders(state);
        if let Ok(preview) = vcs::commit_preview(&path)
            && !preview.secret_findings.is_empty()
        {
            let listed: Vec<String> = preview
                .secret_findings
                .iter()
                .take(3)
                .map(|finding| format!("{} ({})", finding.path, finding.what))
                .collect();
            state.status_message = Some(format!(
                "Commit refused: {} secret finding(s) in the {} file(s) this commit would include — {}. Move secrets to a secret environment variable, then commit again.",
                preview.secret_findings.len(),
                preview.files.len(),
                listed.join("; ")
            ));
            return Task::none();
        }
        if vcs::has_conflicts(&path) {
            state.status_message =
                Some("Resolve the merge conflicts before committing.".to_owned());
            return Task::none();
        }
        crate::app::boot::persist_workspace_folders(state);
        state.git_commit_message.clear();
        return jobs::enqueue(
            state,
            GitJob::WorkspaceCommit {
                repo,
                path,
                message,
                identity,
                push_after,
            },
        );
    }
    state.git_commit_message.clear();
    jobs::enqueue(
        state,
        GitJob::Commit {
            repo,
            message,
            identity,
            push_after,
        },
    )
}

fn clone(state: &mut AppState) -> Task<Message> {
    let url = state.git_clone_url.trim().to_owned();
    if url.is_empty() {
        return Task::none();
    }
    if let Some(reason) = sync::already_added(&state.git_repos, None, Some(&url)) {
        state.status_message = Some(reason);
        return Task::none();
    }
    state.git_clone_url.clear();
    jobs::enqueue(state, GitJob::Clone { url })
}

/// Bruno's "Connect to Git" for one collection folder inside a Bruno
/// workspace: record the remote in `workspace.yml`, give the folder its
/// own repository with that origin, and exclude it from the workspace's
/// Git (the `.gitignore` line Bruno's separate-repo collections carry).
/// All local operations, so they run inline like the other file writes.
/// First click of "Connect to Git": validate, then wait for the
/// user to confirm the `.git` folder it will create (the panel
/// spells the path out). Nothing is written here.
fn ask_connect_collection_git(state: &mut AppState, collection_id: String) -> Task<Message> {
    if state.git_remote_input.trim().is_empty() {
        state.status_message =
            Some(crate::i18n::tr("Enter the collection's remote URL first").to_owned());
        return Task::none();
    }
    let Some(root) = state.folder_collections.get(&collection_id).cloned() else {
        state.status_message =
            Some(crate::i18n::tr("That collection is not a folder collection").to_owned());
        return Task::none();
    };
    // Name the exact `.git` path in the status line too: the
    // confirm card lives in a scrolling pane and can sit below the
    // fold, and the user must see what will be created either way.
    state.status_message = Some(crate::i18n::tr_format(
        "Connect to Git will create {git_dir} — confirm in the Git panel.",
        &[("git_dir", root.join(".git").display().to_string())],
    ));
    state.git.connect_confirm = Some(collection_id);
    Task::none()
}

fn connect_collection_git(state: &mut AppState, collection_id: &str) -> Task<Message> {
    let url = state.git_remote_input.trim().to_owned();
    if url.is_empty() {
        state.status_message =
            Some(crate::i18n::tr("Enter the collection's remote URL first").to_owned());
        return Task::none();
    }
    // Validate before anything is written: an ext:: remote must
    // not be recorded, let alone contacted.
    let url = match vcs::validate_remote_url(&url) {
        Ok(url) => url.to_owned(),
        Err(e) => {
            state.status_message = Some(e.to_string());
            return Task::none();
        }
    };
    let Some(root) = state.folder_collections.get(collection_id).cloned() else {
        state.status_message =
            Some(crate::i18n::tr("That collection is not a folder collection").to_owned());
        return Task::none();
    };
    if !nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir) {
        state.status_message =
            Some("Connect to Git needs a Bruno workspace (workspace.yml) folder".to_owned());
        return Task::none();
    }
    let name = state
        .collections
        .iter()
        .find(|c| c.id == collection_id)
        .map_or_else(|| "Collection".to_owned(), |c| c.name.clone());
    // Atomic: snapshot everything the connect touches and roll it
    // all back if any step fails, so a half-connected collection
    // (manifest entry without repo, repo without remote,
    // gitignore without either) never persists.
    let manifest_path = state.workspace_dir.join("workspace.yml");
    let manifest_before = std::fs::read(&manifest_path).ok();
    let workspace_gitignore = state.workspace_dir.join(".gitignore");
    let workspace_gitignore_before = std::fs::read(&workspace_gitignore).ok();
    let git_before = root.join(".git").exists();
    let origin_before = vcs::remote_url(&root);
    let rollback = |state: &mut AppState| {
        match &manifest_before {
            Some(bytes) => {
                let _ = std::fs::write(&manifest_path, bytes);
            }
            None => {
                let _ = std::fs::remove_file(&manifest_path);
            }
        }
        match &workspace_gitignore_before {
            Some(bytes) => {
                let _ = std::fs::write(&workspace_gitignore, bytes);
            }
            None => {
                let _ = std::fs::remove_file(&workspace_gitignore);
            }
        }
        if !git_before {
            let _ = std::fs::remove_dir_all(root.join(".git"));
        } else if let Some(previous) = &origin_before {
            let _ = vcs::set_remote(&root, previous);
        } else {
            let _ = vcs::remove_remote(&root, "origin");
        }
        let _ = state;
    };
    match nyawit_store::bruno_workspace::set_collection_remote(
        &state.workspace_dir,
        &root,
        Some(&url),
    ) {
        Ok(()) => {}
        Err(nyawit_store::BrunoWorkspaceError::Unreadable { .. }) => {
            // Not listed yet: add the entry first, then record the remote.
            let listed = nyawit_store::bruno_workspace::read_manifest(&state.workspace_dir)
                .and_then(|mut manifest| {
                    manifest
                        .collections
                        .push(nyawit_store::WorkspaceCollectionRef {
                            name: name.clone(),
                            path: root.clone(),
                            remote: Some(url.clone()),
                        });
                    nyawit_store::bruno_workspace::write_manifest(&state.workspace_dir, &manifest)
                });
            if let Err(e) = listed {
                rollback(state);
                state.status_message = Some(format!(
                    "Couldn't record the remote: {e}; nothing was changed"
                ));
                return Task::none();
            }
        }
        Err(e) => {
            rollback(state);
            state.status_message = Some(format!(
                "Couldn't record the remote: {e}; nothing was changed"
            ));
            return Task::none();
        }
    }
    if !matches!(
        crate::services::vcs::probe(&root),
        crate::services::vcs::Folder::Repository
    ) && let Err(e) = crate::services::vcs::init(&root)
    {
        rollback(state);
        state.status_message = Some(format!(
            "Couldn't initialise the collection's repository: {e}; nothing was changed"
        ));
        return Task::none();
    }
    if let Err(e) = crate::services::vcs::set_remote(&root, &url) {
        rollback(state);
        state.status_message = Some(format!(
            "Couldn't set the collection's remote: {e}; nothing was changed"
        ));
        return Task::none();
    }
    if let Err(e) = exclude_from_workspace_git(state, &root) {
        rollback(state);
        state.status_message = Some(format!(
            "Couldn't exclude the collection from the workspace Git: {e}; nothing was changed"
        ));
        return Task::none();
    }
    state.git_remote_input.clear();
    state.status_message = Some(format!("Connected '{name}' to {url}"));
    jobs::enqueue(state, GitJob::Refresh)
}

/// Keeps a separately-linked collection out of the workspace's Git: its
/// workspace-relative path joins the workspace `.gitignore`. A folder
/// outside the workspace has nothing to exclude.
fn exclude_from_workspace_git(state: &AppState, folder: &std::path::Path) -> std::io::Result<()> {
    let Ok(relative) = folder.strip_prefix(&state.workspace_dir) else {
        return Ok(());
    };
    let line = format!("/{}/", relative.to_string_lossy().replace('\\', "/"));
    let gitignore = state.workspace_dir.join(".gitignore");
    let existing = std::fs::read_to_string(&gitignore).unwrap_or_default();
    if existing
        .lines()
        .any(|existing_line| existing_line.trim() == line)
    {
        return Ok(());
    }
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&line);
    text.push('\n');
    std::fs::write(&gitignore, text)
}

fn pick_folder() -> Task<Message> {
    Task::perform(
        async {
            rfd::AsyncFileDialog::new()
                .pick_folder()
                .await
                .map(|h| h.path().to_path_buf())
        },
        |picked| Message::Git(GitMsg::FolderPicked(picked)),
    )
}

/// Looks at the picked folder before anything is added or created.
fn probe(path: PathBuf) -> Task<Message> {
    Task::perform(
        async move {
            let probed = path.clone();
            let folder = tokio::task::spawn_blocking(move || vcs::probe(&probed))
                .await
                .unwrap_or(vcs::Folder::Missing);
            (path, folder)
        },
        |(path, folder)| Message::Git(GitMsg::FolderProbed { path, folder }),
    )
}

/// A picked or cloned folder that is really a Bruno workspace or a
/// collection folder opens as one — through the same flow as Open
/// workspace… / Open collection folder…, migration dialog included
/// when it still holds `.bru` collections. The native repository
/// loader cannot read those shapes, so adding one as a repository
/// only ever reported an empty import. `None` for a plain repository
/// of native collection files, which the panel adds as before.
pub(super) fn open_project_folder(path: &std::path::Path) -> Option<Task<Message>> {
    if nyawit_store::bruno_workspace::is_workspace(path) {
        Some(Task::done(Message::Workspace(
            crate::message::WorkspaceMsg::FolderPickedForOpen(Some(path.to_path_buf())),
        )))
    } else if nyawit_store::collection_folder::is_collection_folder(path) {
        Some(Task::done(Message::Workspace(
            crate::message::WorkspaceMsg::CollectionFolderPicked(Some(path.to_path_buf())),
        )))
    } else {
        None
    }
}

/// A repository is added; any other folder is only made one once the user
/// says so.
fn folder_probed(state: &mut AppState, path: PathBuf, folder: vcs::Folder) -> Task<Message> {
    if let Some(reason) = sync::already_added(&state.git_repos, Some(&path), None) {
        state.status_message = Some(reason);
        return Task::none();
    }
    if let Some(task) = open_project_folder(&path) {
        return task;
    }
    match folder {
        vcs::Folder::Repository => jobs::enqueue(state, GitJob::AddFolder { path, init: false }),
        vcs::Folder::Missing => {
            state.status_message = Some(format!("{} doesn't exist", path.display()));
            Task::none()
        }
        vcs::Folder::Plain { entries, enclosing } => {
            state.git.prompt = Some(GitPrompt::Init {
                path,
                entries,
                enclosing,
            });
            Task::none()
        }
    }
}

fn confirm_init(state: &mut AppState) -> Task<Message> {
    match state.git.prompt.take() {
        Some(GitPrompt::Init { path, .. }) => {
            jobs::enqueue(state, GitJob::AddFolder { path, init: true })
        }
        other => {
            state.git.prompt = other;
            Task::none()
        }
    }
}

/// Asks what becomes of the repository's collections; one without any
/// goes at once.
fn ask_remove_repo(state: &mut AppState, id: &str) -> Task<Message> {
    let Some(repo) = state
        .git_repos
        .iter()
        .find(|r| r.id == id && r.id != repos::LOCAL_ID)
    else {
        return Task::none();
    };
    let collections = repo
        .collection_ids
        .iter()
        .filter(|c| state.collections.iter().any(|known| &known.id == *c))
        .count();
    if collections == 0 {
        return remove_repo(state, id, true);
    }
    state.git.prompt = Some(GitPrompt::RemoveRepo {
        id: id.to_owned(),
        name: repo.name.clone(),
        collections,
    });
    Task::none()
}

/// Forgets the repository; its folder and history stay on disk. Its
/// collections leave the workspace, or stay in it outside every
/// repository, so Local never adopts them and a Local branch switch can't
/// take them away.
fn remove_repo(state: &mut AppState, id: &str, keep_collections: bool) -> Task<Message> {
    state.git.prompt = None;
    let Some(index) = state
        .git_repos
        .iter()
        .position(|r| r.id == id && r.id != repos::LOCAL_ID)
    else {
        return Task::none();
    };
    let repo = state.git_repos.remove(index);
    if keep_collections {
        let kept = repo
            .collection_ids
            .iter()
            .filter(|c| !state.git.local_only.contains(c));
        state
            .git
            .local_only
            .extend(kept.cloned().collect::<Vec<_>>());
        repos::save_local_only(&state.data_dir, &state.git.local_only);
    } else {
        for collection in &repo.collection_ids {
            remove_collection(state, collection);
        }
    }
    let notes: Vec<String> = save_repos(state).into_iter().collect();
    state.status_message = Some(sync::with_notes(
        format!(
            "Removed {} from Nyawit API; its folder is untouched",
            repo.name
        ),
        &notes,
    ));
    if state.git_active_repo == id {
        return activate_repo(state, repos::LOCAL_ID.to_owned());
    }
    jobs::enqueue(state, GitJob::Refresh)
}

/// Makes `id` the active repo. What the panel showed for the previous one
/// is cleared at once, so nothing on screen acts on the wrong repository.
/// The branch is read on its own first: HEAD is one file, while the full
/// refresh writes and diffs the working tree.
fn activate_repo(state: &mut AppState, id: String) -> Task<Message> {
    state.git_active_repo = id;
    state.git.generation += 1;
    state.git.prompt = None;
    state.git.warnings.clear();
    state.git.repo_identity = None;
    state.git_status = None;
    state.git_branches.clear();
    state.git_log.clear();
    state.git_diff = None;
    state.git.expanded_commit = None;
    state.git.branch_popup_open = false;
    state.git.collapsed_groups.clear();
    state.git.conflicts.clear();
    state.git.conflict_dialog = None;
    state.git_restore_confirm = None;
    Task::batch([branch_task(state), jobs::enqueue(state, GitJob::Refresh)])
}

/// Reads the active repo's branch off the UI thread.
pub(crate) fn branch_task(state: &AppState) -> Task<Message> {
    let repo = state.git_active_repo.clone();
    let Some(path) = jobs::repo_path(state, &repo) else {
        return Task::none();
    };
    Task::perform(
        async move {
            let branch = tokio::task::spawn_blocking(move || vcs::current_branch(&path))
                .await
                .ok()
                .flatten();
            (repo, branch)
        },
        |(repo, branch)| Message::Git(GitMsg::BranchLoaded { repo, branch }),
    )
}

/// Reads the global git identity off the UI thread, for Settings to show.
pub(crate) fn default_identity_task() -> Task<Message> {
    Task::perform(
        async {
            tokio::task::spawn_blocking(vcs::default_identity)
                .await
                .ok()
                .flatten()
        },
        |identity| Message::Git(GitMsg::DefaultIdentityLoaded(identity)),
    )
}

/// What a job for `repo_id` writes to git: its collections as saved, read
/// the way the job reads them.
#[cfg(test)]
fn saved_collections(state: &AppState, repo_id: &str) -> Vec<ImportedCollection> {
    let ids = owned_collection_ids(state, repo_id);
    jobs::read_collections(state, &ids).expect("owned collections are in state")
}

/// The collections `repo_id` holds. Local holds every one no other
/// repository claims, except those kept out of git altogether.
fn owned_collection_ids(state: &AppState, repo_id: &str) -> Vec<String> {
    let all: Vec<String> = state.collections.iter().map(|c| c.id.clone()).collect();
    owned_ids(&state.git_repos, &all, &state.git.local_only, repo_id)
}

/// Of `all_collection_ids`, those `repo_id` holds: a collection deleted
/// since is no longer held anywhere.
fn owned_ids(
    repos: &[GitRepo],
    all_collection_ids: &[String],
    local_only: &[String],
    repo_id: &str,
) -> Vec<String> {
    if let Some(collection_id) = repo_id.strip_prefix("collection:") {
        return all_collection_ids
            .iter()
            .filter(|id| id.as_str() == collection_id)
            .cloned()
            .collect();
    }
    if repo_id == repos::WORKSPACE_ID {
        // The workspace folder holds every collection except local-only ones.
        return all_collection_ids
            .iter()
            .filter(|id| !local_only.contains(id))
            .cloned()
            .collect();
    }
    if repo_id == repos::LOCAL_ID {
        let claimed: HashSet<&String> = repos
            .iter()
            .filter(|r| r.id != repos::LOCAL_ID)
            .flat_map(|r| r.collection_ids.iter())
            .collect();
        all_collection_ids
            .iter()
            .filter(|id| !claimed.contains(id) && !local_only.contains(id))
            .cloned()
            .collect()
    } else {
        repos
            .iter()
            .find(|r| r.id == repo_id)
            .map_or_else(Default::default, |r| {
                r.collection_ids
                    .iter()
                    .filter(|id| all_collection_ids.contains(id))
                    .cloned()
                    .collect()
            })
    }
}

/// Takes a collection the user deleted off its repository's list.
pub(super) fn forget_collection(state: &mut AppState, id: &str) {
    let Some(repo) = state
        .git_repos
        .iter_mut()
        .find(|r| r.collection_ids.iter().any(|c| c == id))
    else {
        return;
    };
    repo.collection_ids.retain(|c| c != id);
    if let Some(note) = save_repos(state) {
        state.status_message = Some(note);
    }
}

/// Saves the repository list; `None` once saved, otherwise why it wasn't
/// and what that means.
fn save_repos(state: &AppState) -> Option<String> {
    let error = repos::save(&state.data_dir, &state.git_repos).err()?;
    Some(format!(
        "Couldn't save the repository list, so this change is lost on restart: {error}"
    ))
}

/// Remove a collection, its folders and its requests from state and the DB.
fn remove_collection(state: &mut AppState, id: &str) {
    let group_ids = crate::app::tree::groups_under(state, id);
    state.groups.retain(|g| !group_ids.contains(&g.id));
    state.collections.retain(|c| c.id != id);
    let reqs = state.requests.remove(id).unwrap_or_default();
    let mut changes: Vec<Change> = reqs
        .into_iter()
        .map(|r| Change::DeleteRequest { id: r.id })
        .collect();
    changes.extend(group_ids.into_iter().map(|id| Change::DeleteGroup { id }));
    changes.push(Change::DeleteCollection { id: id.to_owned() });
    state.write(changes);
}

fn apply_sync(state: &mut AppState, collections: Vec<ImportedCollection>) {
    for imported in collections {
        crate::app::tree::insert_collection(state, imported);
    }
}

/// Applies a repo's saved global script (if it has one) to live app state —
/// leaves the current global script alone if the repo has none saved, same
/// as `apply_sync` only ever adds/updates collections rather than wiping
/// ones a different repo owns.
fn apply_global_script(state: &mut AppState, global_script: Option<(String, String)>) {
    let Some((pre_request, test)) = global_script else {
        return;
    };
    state.global_pre_request_editor = iced::widget::text_editor::Content::with_text(&pre_request);
    state.global_test_editor = iced::widget::text_editor::Content::with_text(&test);
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    fn repo(id: &str, cols: &[&str]) -> GitRepo {
        GitRepo {
            id: id.to_owned(),
            name: id.to_owned(),
            path: PathBuf::from("/tmp"),
            remote_url: None,
            collection_ids: cols.iter().copied().map(str::to_owned).collect(),
        }
    }

    #[test]
    fn real_repo_owns_only_its_tracked_ids() {
        let repos = vec![
            repo(repos::LOCAL_ID, &[]),
            repo("r1", &["a", "b"]),
            repo("r2", &["c"]),
        ];
        let all = vec!["a".into(), "b".into(), "c".into(), "local".into()];
        // A restore on r1 must never reach c (r2) or local — only a, b are deletable.
        assert_eq!(owned_ids(&repos, &all, &[], "r1"), vec!["a", "b"]);
    }

    #[test]
    fn local_owns_everything_unclaimed() {
        let repos = vec![repo(repos::LOCAL_ID, &[]), repo("r1", &["a", "b"])];
        let all = vec!["a".into(), "b".into(), "local1".into(), "local2".into()];
        assert_eq!(
            owned_ids(&repos, &all, &[], repos::LOCAL_ID),
            vec!["local1", "local2"]
        );
        assert_eq!(
            owned_ids(&repos, &all, &["local1".into()], repos::LOCAL_ID),
            vec!["local2"]
        );
    }

    #[test]
    fn the_workspace_owns_everything_except_local_only() {
        let repos = vec![repo(repos::LOCAL_ID, &[]), repo("r1", &["a"])];
        let all = vec!["a".into(), "b".into(), "c".into()];
        assert_eq!(
            owned_ids(&repos, &all, &["c".into()], repos::WORKSPACE_ID),
            vec!["a", "b"]
        );
    }

    #[test]
    fn a_deleted_collection_is_owned_by_no_repository() {
        let repos = vec![repo(repos::LOCAL_ID, &[]), repo("r1", &["a", "deleted"])];
        let all = vec!["a".into()];
        assert_eq!(owned_ids(&repos, &all, &[], "r1"), vec!["a"]);
    }
}

/// Tabs with unsaved edits to a request in the collections `committed`.
/// Those edits are not part of the commit until the user saves them.
fn unsaved_request_tabs(state: &AppState, committed: &[String]) -> usize {
    state
        .tabs
        .tabs
        .iter()
        .filter(|t| t.modified)
        .filter(|t| {
            t.saved_as
                .as_ref()
                .is_some_and(|(col, _)| committed.contains(col))
        })
        .count()
}

/// A note for the status line when a commit leaves unsaved edits out.
fn unsaved_note(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 tab has unsaved changes that aren't in this commit. Save it (Ctrl+S) to include them.".to_owned()),
        n => Some(format!("{n} tabs have unsaved changes that aren't in this commit. Save them (Ctrl+S) to include them.")),
    }
}

#[cfg(test)]
mod unsaved_tab_tests {
    use super::*;
    use crate::domain::collection::{Collection, SavedRequest};
    use crate::test_support::TempDir;

    /// Collection "c" in the local repo with saved request "r1", open in a
    /// tab that has unsaved edits.
    fn app_with_dirty_tab() -> (AppState, TempDir) {
        let dir = TempDir::new("git-unsaved");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let col = Collection {
            id: "c".into(),
            name: "c".into(),
            created_at: 0,
            source: None,
            variables: std::collections::BTreeMap::new(),
            variable_descriptions: std::collections::BTreeMap::new(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        };
        let mut req = SavedRequest::new_in("c".into(), "r1".into());
        req.id = "r1".into();
        req.url = "https://saved.example".into();
        req.pre_request_script = "print(\"saved\")".into();
        // The collection is a folder in the workspace, as boot reads it.
        let root = state.workspace_dir.join("collections/c");
        crate::services::storage::collection_folder::create(&root, "c").unwrap();
        crate::services::storage::collection_folder::write(
            &root,
            &col,
            &[],
            std::slice::from_ref(&req),
            Some(&[]),
            nyawit_formats::import::ExportOptions {
                include_secrets: true,
            },
        )
        .unwrap();
        state.folder_collections.insert("c".into(), root);
        state.collections.push(col);
        state.requests.entry("c".into()).or_default().push(req);

        let tab = state.tabs.active_tab_mut();
        tab.saved_as = Some(("c".into(), "r1".into()));
        tab.set_url("https://unsaved.example".into());
        tab.modified = true;
        (state, dir)
    }

    /// The commit writes `saved_collections`; checking that data (and
    /// that no handler flushed the tab synchronously) covers what lands in
    /// git without running the blocking commit job.
    #[test]
    fn commits_write_saved_requests_not_tab_edits() {
        let (mut state, _dir) = app_with_dirty_tab();
        let _ = handle(&mut state, GitMsg::Refresh);
        let _ = handle(&mut state, GitMsg::SelectRepo("local".into()));
        state.git_commit_message = "msg".into();
        let _ = handle(&mut state, GitMsg::Commit);

        let committed = saved_collections(&state, &state.git_active_repo);
        let request = &committed[0].requests[0];
        assert_eq!(request.url, "https://saved.example");
        assert_eq!(request.pre_request_script, "print(\"saved\")");
        let root = state.folder_collections["c"].clone();
        let in_folder = crate::services::storage::collection_folder::read(&root).unwrap();
        assert_eq!(
            in_folder.collections[0].all_requests()[0].url,
            "https://saved.example"
        );
        assert!(
            state.tabs.active_tab().modified,
            "the tab keeps its unsaved edits"
        );
    }

    #[test]
    fn the_commit_note_counts_only_tabs_of_committed_collections() {
        let (mut state, _dir) = app_with_dirty_tab();
        state.git_active_repo = repos::LOCAL_ID.to_owned();
        let committed = owned_collection_ids(&state, &state.git_active_repo);
        assert_eq!(unsaved_request_tabs(&state, &committed), 1);

        state.git_repos.push(GitRepo {
            id: "other".into(),
            name: "Other".into(),
            path: state.data_dir.join("repos/other"),
            remote_url: None,
            collection_ids: vec!["c".into()],
        });
        let local = owned_collection_ids(&state, &state.git_active_repo);
        assert!(local.is_empty(), "c now belongs to the other repo");
        assert_eq!(
            unsaved_request_tabs(&state, &local),
            0,
            "repo B's tab is not repo A's business"
        );
        assert!(unsaved_note(1).unwrap().starts_with("1 tab"));
        assert!(unsaved_note(0).is_none());
    }
}
