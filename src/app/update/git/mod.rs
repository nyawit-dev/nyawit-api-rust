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
        GitMsg::Refresh => jobs::enqueue(state, GitJob::Refresh),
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
        GitMsg::SelectRepo(id) => activate_repo(state, id),
        GitMsg::CloneRepo => clone(state),
        GitMsg::ConnectCollectionGit(collection_id) => {
            connect_collection_git(state, &collection_id)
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
            super::workspaces::reload_from_files(state, dir);
            jobs::enqueue(state, GitJob::Refresh)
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
            diff,
        } => {
            // Only the diff still open takes the result: one closed or
            // replaced meanwhile stays closed.
            if is_current(state, &repo, generation)
                && state.git_diff.as_ref().is_some_and(|d| d.path == path)
            {
                state.git_diff = Some(GitFileDiff {
                    path,
                    text: if diff.trim().is_empty() {
                        "No uncommitted changes.".to_owned()
                    } else {
                        diff
                    },
                });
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
        GitMsg::SetStaged { path, staged } => GitJob::Stage {
            repo,
            paths: vec![path],
            staged,
        },
        GitMsg::SetGroupStaged { paths, staged } => GitJob::Stage {
            repo,
            paths,
            staged,
        },
        GitMsg::StageAll => {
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
            state.git_diff = Some(GitFileDiff {
                path: path.clone(),
                text: "Loading diff…".to_owned(),
            });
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
        _ => return Task::none(),
    };
    jobs::enqueue(state, job)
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
    // still changed it is read again so staging shows in it.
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
            Task::none()
        }
        None => Task::none(),
    }
}

fn commit(state: &mut AppState, push_after: bool) -> Task<Message> {
    let message = state.git_commit_message.trim().to_owned();
    if message.is_empty() {
        state.status_message = Some("Enter a commit message first".to_owned());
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
fn connect_collection_git(state: &mut AppState, collection_id: &str) -> Task<Message> {
    let url = state.git_remote_input.trim().to_owned();
    if url.is_empty() {
        state.status_message = Some("Enter the collection's remote URL first".to_owned());
        return Task::none();
    }
    let Some(root) = state.folder_collections.get(collection_id).cloned() else {
        state.status_message = Some("That collection is not a folder collection".to_owned());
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
                state.status_message = Some(format!("Couldn't record the remote: {e}"));
                return Task::none();
            }
        }
        Err(e) => {
            state.status_message = Some(format!("Couldn't record the remote: {e}"));
            return Task::none();
        }
    }
    if !matches!(
        crate::services::vcs::probe(&root),
        crate::services::vcs::Folder::Repository
    ) && let Err(e) = crate::services::vcs::init(&root)
    {
        state.status_message = Some(format!(
            "Couldn't initialise the collection's repository: {e}"
        ));
        return Task::none();
    }
    if let Err(e) = crate::services::vcs::set_remote(&root, &url) {
        state.status_message = Some(format!("Couldn't set the collection's remote: {e}"));
        return Task::none();
    }
    exclude_from_workspace_git(state, &root);
    state.git_remote_input.clear();
    state.status_message = Some(format!("Connected '{name}' to {url}"));
    jobs::enqueue(state, GitJob::Refresh)
}

/// Keeps a separately-linked collection out of the workspace's Git: its
/// workspace-relative path joins the workspace `.gitignore`. Best
/// effort — a folder outside the workspace has nothing to exclude.
fn exclude_from_workspace_git(state: &AppState, folder: &std::path::Path) {
    let Ok(relative) = folder.strip_prefix(&state.workspace_dir) else {
        return;
    };
    let line = format!("/{}/", relative.to_string_lossy().replace('\\', "/"));
    let gitignore = state.workspace_dir.join(".gitignore");
    let existing = std::fs::read_to_string(&gitignore).unwrap_or_default();
    if existing
        .lines()
        .any(|existing_line| existing_line.trim() == line)
    {
        return;
    }
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&line);
    text.push('\n');
    if let Err(e) = std::fs::write(&gitignore, text) {
        log::warn!(
            "couldn't exclude {} from the workspace Git: {e}",
            folder.display()
        );
    }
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

/// A repository is added; any other folder is only made one once the user
/// says so.
fn folder_probed(state: &mut AppState, path: PathBuf, folder: vcs::Folder) -> Task<Message> {
    if let Some(reason) = sync::already_added(&state.git_repos, Some(&path), None) {
        state.status_message = Some(reason);
        return Task::none();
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
