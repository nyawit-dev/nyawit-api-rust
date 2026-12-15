//! The workspace switcher: create, rename, delete and switch, each
//! persisted in the registry under the base data directory. Switching
//! saves the current workspace's session, then reloads collections,
//! groups, requests, environments, history and session from the target
//! workspace's own database and resets the tabs to its saved ones.

use iced::Task;

use crate::app::AppState;
use crate::message::{ConflictChoice, Message, WorkspaceMsg};
use crate::state::workspaces::{CollabDialog, WorkspaceDialog, workspace_name_input_id};

pub(super) fn handle(state: &mut AppState, msg: WorkspaceMsg) -> Task<Message> {
    match msg {
        WorkspaceMsg::Switch(id) => switch(state, &id),
        WorkspaceMsg::CreateOpened => {
            if !may_manage(state) {
                return Task::none();
            }
            state.chrome.open_menu = None;
            state.workspace_dialog = Some(WorkspaceDialog::Create {
                name: String::new(),
                template: "blank".to_owned(),
                error: None,
            });
            iced::widget::operation::focus(workspace_name_input_id())
        }
        WorkspaceMsg::CreateNameChanged(name) => {
            typed(state, name);
            Task::none()
        }
        WorkspaceMsg::CreateTemplateSelected(template) => {
            if let Some(WorkspaceDialog::Create { template: slot, .. }) =
                &mut state.workspace_dialog
            {
                *slot = template;
            }
            Task::none()
        }
        WorkspaceMsg::CreateConfirmed => confirm_create(state),
        WorkspaceMsg::RenameOpened(id) => {
            if !may_manage(state) {
                return Task::none();
            }
            let Some(info) = state.workspaces.get(&id).cloned() else {
                return Task::none();
            };
            state.chrome.open_menu = None;
            state.workspace_dialog = Some(WorkspaceDialog::Rename {
                id: info.id,
                name: info.name,
                error: None,
            });
            iced::widget::operation::focus(workspace_name_input_id())
        }
        WorkspaceMsg::RenameNameChanged(name) => {
            typed(state, name);
            Task::none()
        }
        WorkspaceMsg::RenameConfirmed => {
            confirm_rename(state);
            Task::none()
        }
        WorkspaceMsg::DeleteAsked(id) => {
            if !may_manage(state) {
                return Task::none();
            }
            let Some(info) = state.workspaces.get(&id).cloned() else {
                return Task::none();
            };
            state.chrome.open_menu = None;
            state.workspace_dialog = Some(WorkspaceDialog::Delete {
                id: info.id,
                name: info.name,
                error: None,
            });
            Task::none()
        }
        WorkspaceMsg::DeleteConfirmed => {
            confirm_delete(state);
            Task::none()
        }
        WorkspaceMsg::DialogClosed => {
            state.workspace_dialog = None;
            Task::none()
        }
        WorkspaceMsg::GitInit => git(state, GitAction::Init),
        WorkspaceMsg::GitCommit => git(state, GitAction::Commit),
        WorkspaceMsg::GitPull => git(state, GitAction::Pull),
        WorkspaceMsg::GitPush => git(state, GitAction::Push),
        WorkspaceMsg::ConflictsOpened => {
            open_conflicts(state);
            Task::none()
        }
        WorkspaceMsg::ConflictSelected(index) => {
            if let Some(CollabDialog::Conflicts { files, selected, .. }) =
                &mut state.collab_dialog
                && index < files.len()
            {
                *selected = index;
            }
            Task::none()
        }
        WorkspaceMsg::ConflictResolve(choice) => {
            resolve_conflict(state, choice);
            Task::none()
        }
        WorkspaceMsg::RequestHistoryOpened(id) => {
            open_request_history(state, &id);
            load_request_blame(state)
        }
        WorkspaceMsg::HistoryCommitSelected(index) => {
            select_history_commit(state, index);
            Task::none()
        }
        WorkspaceMsg::HistoryRestore => {
            restore_history(state);
            Task::none()
        }
        WorkspaceMsg::CollabClosed => {
            state.collab_dialog = None;
            Task::none()
        }
        WorkspaceMsg::RequestBlameOpened => load_request_blame(state),
        WorkspaceMsg::RequestBlameLoaded { path, result } => {
            if let Some(CollabDialog::RequestHistory {
                path: open_path,
                blame,
                ..
            }) = &mut state.collab_dialog
                && *open_path == path
            {
                *blame = Some(result);
            }
            Task::none()
        }
        WorkspaceMsg::RequestBlameToggled => {
            let (show_blame, need_load) = match &mut state.collab_dialog {
                Some(CollabDialog::RequestHistory {
                    blame,
                    show_blame,
                    ..
                }) => {
                    *show_blame = !*show_blame;
                    (*show_blame, blame.is_none())
                }
                _ => return Task::none(),
            };
            if show_blame && need_load {
                load_request_blame(state)
            } else {
                Task::none()
            }
        }
    }
}

enum GitAction {
    Init,
    Commit,
    Pull,
    Push,
}

/// Git for the active workspace folder, whose YAML files are committable
/// as-is: secrets and local state are gitignored/stripped, so staging
/// everything is safe. Pull reloads the workspace from its files.
fn git(state: &mut AppState, action: GitAction) -> Task<Message> {
    state.chrome.open_menu = None;
    if !may_manage(state) {
        return Task::none();
    }
    crate::app::boot::persist_file_workspace(state);
    let dir = state.workspace_dir.clone();
    if matches!(action, GitAction::Commit | GitAction::Push)
        && crate::services::vcs::has_conflicts(&dir)
    {
        state.status_message =
            Some("Resolve the merge conflicts before committing or pushing.".to_owned());
        open_conflicts(state);
        return Task::none();
    }
    let result = match action {
        GitAction::Init => crate::services::vcs::init(&dir)
            .map(|()| "Git initialized in the workspace folder.".to_owned()),
        GitAction::Commit => {
            let identity = crate::services::vcs::GitIdentity {
                name: if state.git_user_name.trim().is_empty() {
                    "Nyawit API".to_owned()
                } else {
                    state.git_user_name.clone()
                },
                email: if state.git_user_email.trim().is_empty() {
                    "nyawit@localhost".to_owned()
                } else {
                    state.git_user_email.clone()
                },
            };
            crate::services::vcs::commit(&dir, &identity, "Update workspace")
                .map(|id| format!("Workspace committed ({}).", &id[..id.len().min(8)]))
        }
        GitAction::Pull => crate::services::vcs::pull(&dir),
        GitAction::Push => crate::services::vcs::push(&dir)
            .map(|()| "Workspace pushed.".to_owned()),
    };
    match result {
        Ok(message) => {
            state.status_message = Some(message);
            if matches!(action, GitAction::Pull) {
                // Files may have changed under us: reload this workspace.
                reload_from_files(state, dir);
            }
        }
        Err(e) => {
            state.status_message = Some(format!("Workspace Git: {e}"));
            if crate::services::vcs::has_conflicts(&dir) {
                open_conflicts(state);
            }
        }
    }
    Task::none()
}

fn typed(state: &mut AppState, name: String) {
    if let Some(dialog) = &mut state.workspace_dialog
        && let Some(typed) = dialog.typed_name_mut()
    {
        *typed = name;
    }
}

/// Workspaces are managed only from a window that may write: a read-only
/// window (another Nyawit API holds the data, or the registry couldn't be
/// read) switching or deleting would race the window that owns the data.
fn may_manage(state: &mut AppState) -> bool {
    if state.store.as_ref().is_some_and(super::super::store::Store::writable) {
        return true;
    }
    state.chrome.open_menu = None;
    state.status_message =
        Some("Workspaces can't be changed while this window is read-only.".to_owned());
    false
}

fn confirm_create(state: &mut AppState) -> Task<Message> {
    let Some(WorkspaceDialog::Create { name, template, .. }) = &state.workspace_dialog else {
        return Task::none();
    };
    let (name, template) = (name.clone(), template.clone());
    match state.workspaces.create(&name) {
        Ok(info) => {
            if template != "blank" {
                let dir = state.workspaces.dir_of(&info);
                if let Err(e) = nyawit_store::templates::apply(&dir, &info.name, &template) {
                    if let Some(WorkspaceDialog::Create { error, .. }) =
                        &mut state.workspace_dialog
                    {
                        *error = Some(format!(
                            "Workspace created, but the template couldn't be written: {e}"
                        ));
                    }
                    return Task::none();
                }
            }
            state.workspace_dialog = None;
            // A new workspace opens at once, ready to work in.
            switch(state, &info.id)
        }
        Err(e) => {
            if let Some(WorkspaceDialog::Create { error, .. }) = &mut state.workspace_dialog {
                *error = Some(e.to_string());
            }
            Task::none()
        }
    }
}

fn confirm_rename(state: &mut AppState) {
    let Some(WorkspaceDialog::Rename { id, name, .. }) = &state.workspace_dialog else {
        return;
    };
    let (id, name) = (id.clone(), name.clone());
    match state.workspaces.rename(&id, &name) {
        Ok(info) => {
            state.workspace_dialog = None;
            state.status_message = Some(format!("Workspace renamed to '{}'.", info.name));
        }
        Err(e) => {
            if let Some(WorkspaceDialog::Rename { error, .. }) = &mut state.workspace_dialog {
                *error = Some(e.to_string());
            }
        }
    }
}

fn confirm_delete(state: &mut AppState) {
    let Some(WorkspaceDialog::Delete { id, .. }) = &state.workspace_dialog else {
        return;
    };
    let id = id.clone();
    match state.workspaces.delete(&id) {
        Ok(info) => {
            state.workspace_dialog = None;
            state.status_message = Some(format!("Workspace '{}' deleted.", info.name));
        }
        Err(e) => {
            if let Some(WorkspaceDialog::Delete { error, .. }) = &mut state.workspace_dialog {
                *error = Some(e.to_string());
            }
        }
    }
}

/// Switches to workspace `id`. The target is loaded first and the switch
/// is refused — staying in the current workspace — when it can't be opened
/// writable (another window holds it, a newer build wrote it, or it
/// doesn't load), so the user is never trapped in a read-only workspace
/// they can't switch out of.
fn switch(state: &mut AppState, id: &str) -> Task<Message> {
    state.chrome.open_menu = None;
    if id == state.workspaces.active_id() {
        return Task::none();
    }
    if !may_manage(state) {
        return Task::none();
    }
    let Some(info) = state.workspaces.get(id).cloned() else {
        state.status_message = Some("That workspace no longer exists.".to_owned());
        return Task::none();
    };

    // The current workspace keeps everything: its session is saved and
    // every queued write lands before its database is let go.
    state.session_dirty = true;
    crate::app::session::save_before_exit(state);

    let dir = state.workspaces.dir_of(&info);
    let loaded = crate::app::boot::load_workspace(&dir, true);
    let refused =
        loaded.read_only.is_some() || loaded.storage_error.is_some() || loaded.store.is_none();
    if refused {
        let why = loaded
            .storage_error
            .clone()
            .unwrap_or_else(|| "it couldn't be opened".to_owned());
        // Loading may have set the palette to the target's theme.
        crate::ui::theme::Palette::set_theme_idx(state.theme_idx);
        state.status_message = Some(format!(
            "Couldn't switch to workspace '{}': {why}",
            info.name
        ));
        return Task::none();
    }
    if let Err(e) = state.workspaces.open(id) {
        crate::ui::theme::Palette::set_theme_idx(state.theme_idx);
        state.status_message = Some(format!("Couldn't switch to workspace '{}': {e}", info.name));
        return Task::none();
    }

    let status = loaded
        .status_message
        .clone()
        .unwrap_or_else(|| format!("Switched to workspace '{}'.", info.name));
    let title_bar_before = state.window_prefs.system_title_bar;
    apply(state, loaded, dir);
    state.status_message = Some(status);

    let mut tasks = vec![super::git_branch_task(state)];
    // The target session's title-bar preference flips the native frame.
    if state.window_prefs.system_title_bar != title_bar_before && !cfg!(target_os = "macos") {
        tasks.push(super::window_decorations_toggle());
    }
    Task::batch(tasks)
}

/// Replaces everything that belongs to the old workspace with the loaded
/// one, and clears transient state that pointed into it (open dialogs,
/// tree expansion, undo, git panel). The git repository registry, log and
/// window itself belong to the base data directory and stay.
pub(super) fn apply(state: &mut AppState, loaded: crate::app::boot::LoadedWorkspace, dir: std::path::PathBuf) {
    state.collections = loaded.collections;
    state.groups = loaded.groups;
    state.requests = loaded.requests;
    state.environments = loaded.environments;
    state.history = loaded.history;
    state.tabs = loaded.tabs.unwrap_or_default();
    // Store first, then the lock: the old database's last writes land
    // before another window may take the old workspace.
    state.store = loaded.store;
    state._data_lock = loaded.data_lock;
    state.workspace_dir = dir;
    state.storage_error = None;
    state.session_dirty = false;

    let sidebar = &mut state.sidebar;
    sidebar.expanded.clear();
    sidebar.renaming = None;
    sidebar.drag = None;
    sidebar.context_menu = None;
    sidebar.last_press = None;
    sidebar.env_editing = None;
    sidebar.env_edit_rows.clear();
    sidebar.git_removed_names.clear();
    *sidebar.tree_cache.borrow_mut() = Default::default();
    sidebar.tree_scroll = 0.0;
    *sidebar.history_cache.borrow_mut() = Default::default();
    sidebar.folder_dialog = None;
    // Flows loaded with the new workspace at boot (database reconciled
    // with its files), replacing the old workspace's.
    sidebar.flows = loaded.flows;
    sidebar.flows_loaded = true;
    sidebar.flow_dialog = None;
    // Mock rules are runtime-only and never persisted: the old workspace's
    // server stops and its rules go with it.
    sidebar.mock.reset();
    sidebar.confirm_delete = None;
    sidebar.import_clash = None;
    sidebar.undo = None;

    state.chrome.open_menu = None;
    state.close_confirm_tab = None;
    state.git_restore_confirm = None;
    state.palette_open = false;
    state.settings_page = None;
    state.export_dialog_collection = None;
    state.save_dialog = None;
    state.workspace_dialog = None;
    state.collab_dialog = None;
    state.curl_modal_open = false;
    state.import_dialog_open = false;
    state.importing = false;
    state.url_import = Default::default();
    state.refresh = None;
    state.git_log.clear();
    state.git_status = None;
    state.git_branch = None;
    state.git_branches.clear();
    state.git_commit_message.clear();
    state.git_remote_input.clear();
    state.git_new_branch.clear();
    state.git_diff = None;
    state.git = crate::state::git::GitPanel::load(&state.data_dir);
    crate::services::repos::WORKSPACE_ID.clone_into(&mut state.git_active_repo);
    state.git_repo_summaries.clear();
    state.git_clone_url.clear();
    state.git_history_search.clear();
    // The target session may carry other TLS options; the pooled client
    // was built from the old workspace's.
    state.invalidate_http_client();

    // A workspace with no saved session yet keeps the current settings;
    // they are saved into it on the first autosave.
    if let Some(sess) = &loaded.session {
        crate::app::session::restore_settings(state, sess);
    }
}

/// Reloads the active workspace from its files after they changed under
/// the app (conflict resolution, history restore, pull).
fn reload_workspace(state: &mut AppState) {
    let dir = state.workspace_dir.clone();
    reload_from_files(state, dir);
}

/// Reloads `dir`'s workspace into `state`. Flushing and releasing the
/// current store and data lock first is essential: `load_workspace` opens
/// the same folder's database afresh, and this window's own lock would
/// otherwise make that open read-only ("already open in another window"
/// — our own lock), silently keeping the old in-memory state.
pub(super) fn reload_from_files(state: &mut AppState, dir: std::path::PathBuf) {
    if let Some(store) = &state.store
        && let Err(e) = store.flush()
    {
        log::warn!("flushing queued writes before reloading the workspace: {e}");
    }
    state.store = None;
    state._data_lock = None;
    let loaded = crate::app::boot::load_workspace(&dir, true);
    if loaded.storage_error.is_none() && loaded.store.is_some() && loaded.read_only.is_none() {
        apply(state, loaded, dir);
    } else if let Some(error) = &loaded.storage_error {
        state.storage_error = Some(error.clone());
    }
}


/// Opens the conflict resolver, or says there is nothing to resolve.
fn open_conflicts(state: &mut AppState) {
    state.chrome.open_menu = None;
    crate::app::boot::persist_file_workspace(state);
    match crate::services::vcs::conflicts(&state.workspace_dir) {
        Ok(files) if files.is_empty() => {
            state.status_message =
                Some("No merge conflicts in the workspace files.".to_owned());
        }
        Ok(files) => {
            state.collab_dialog = Some(CollabDialog::Conflicts {
                files,
                selected: 0,
                error: None,
            });
        }
        Err(e) => state.status_message = Some(format!("Merge conflicts: {e}")),
    }
}

fn resolve_conflict(state: &mut AppState, choice: ConflictChoice) {
    if !may_manage(state) {
        return;
    }
    let Some(CollabDialog::Conflicts {
        files, selected, ..
    }) = &state.collab_dialog
    else {
        return;
    };
    let Some(path) = files.get(*selected).map(|f| f.path.clone()) else {
        return;
    };
    let resolution = match choice {
        ConflictChoice::Ours => crate::services::vcs::Resolution::Ours,
        ConflictChoice::Theirs => crate::services::vcs::Resolution::Theirs,
        ConflictChoice::Both => crate::services::vcs::Resolution::Both,
    };
    match crate::services::vcs::resolve_conflict(&state.workspace_dir, &path, &resolution) {
        Ok(remaining) if remaining.is_empty() => {
            state.collab_dialog = None;
            reload_workspace(state);
            state.status_message = Some(format!(
                "Resolved {path}. All conflicts are resolved — commit to finish the merge."
            ));
        }
        Ok(remaining) => {
            let left = remaining.len();
            state.collab_dialog = Some(CollabDialog::Conflicts {
                files: remaining,
                selected: 0,
                error: None,
            });
            state.status_message =
                Some(format!("Resolved {path}; {left} conflict(s) left."));
        }
        Err(e) => {
            if let Some(CollabDialog::Conflicts { error, .. }) = &mut state.collab_dialog {
                *error = Some(e.to_string());
            }
        }
    }
}

/// Opens one saved request's Git history: the commits that touched its
/// YAML file in the workspace repository.
fn open_request_history(state: &mut AppState, request_id: &str) {
    state.chrome.open_menu = None;
    state.sidebar.context_menu = None;
    crate::app::boot::persist_file_workspace(state);
    let request_name = state
        .requests
        .values()
        .flatten()
        .find(|r| r.id == request_id)
        .map_or_else(|| "Request".to_owned(), |r| r.name.clone());
    let path = nyawit_store::file_workspace::FileWorkspace::open(
        &state.workspace_dir,
        state.workspaces.active().name.as_str(),
    )
    .and_then(|files| files.request_path(request_id));
    let path = match path {
        Ok(Some(path)) => path.to_string_lossy().replace('\\', "/"),
        Ok(None) => {
            state.status_message = Some(
                "This request has no workspace file yet; save it first.".to_owned(),
            );
            return;
        }
        Err(e) => {
            state.status_message = Some(format!("Request history: {e}"));
            return;
        }
    };
    let commits = crate::services::vcs::file_log(&state.workspace_dir, &path, 50);
    let (selected, preview) = match commits.first() {
        Some(commit) => (
            Some(0),
            crate::services::vcs::file_at_commit(&state.workspace_dir, &commit.id, &path)
                .ok()
                .flatten(),
        ),
        None => (None, None),
    };
    state.collab_dialog = Some(CollabDialog::RequestHistory {
        request_name,
        path,
        commits,
        selected,
        preview,
        blame: None,
        show_blame: false,
        error: None,
    });
}

/// Reads the open request's per-line blame off the UI thread and sends the
/// lines back as [`WorkspaceMsg::RequestBlameLoaded`].
fn load_request_blame(state: &mut AppState) -> Task<Message> {
    let Some(CollabDialog::RequestHistory { path, .. }) = &state.collab_dialog else {
        return Task::none();
    };
    let dir = state.workspace_dir.clone();
    let path = path.clone();
    let path_for_msg = path.clone();
    Task::perform(
        async move {
            match tokio::task::spawn_blocking(move || {
                crate::services::vcs::blame_file(&dir, &path)
            })
            .await
            {
                Ok(Ok(lines)) => Ok(lines),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(format!("Could not load blame: {e}")),
            }
        },
        move |result| Message::Workspace(WorkspaceMsg::RequestBlameLoaded {
            path: path_for_msg.clone(),
            result,
        }),
    )
}

fn select_history_commit(state: &mut AppState, index: usize) {
    let Some(CollabDialog::RequestHistory {
        path,
        commits,
        selected,
        preview,
        ..
    }) = &mut state.collab_dialog
    else {
        return;
    };
    let Some(commit) = commits.get(index) else {
        return;
    };
    *selected = Some(index);
    *preview = crate::services::vcs::file_at_commit(&state.workspace_dir, &commit.id, path)
        .ok()
        .flatten();
}

fn restore_history(state: &mut AppState) {
    if !may_manage(state) {
        return;
    }
    let Some(CollabDialog::RequestHistory {
        request_name,
        path,
        commits,
        selected,
        ..
    }) = &state.collab_dialog
    else {
        return;
    };
    let Some(commit) = selected.and_then(|i| commits.get(i)) else {
        return;
    };
    let (request_name, path, commit_id) = (
        request_name.clone(),
        path.clone(),
        commit.id.clone(),
    );
    match crate::services::vcs::restore_file(&state.workspace_dir, &commit_id, &path) {
        Ok(_) => {
            state.collab_dialog = None;
            reload_workspace(state);
            state.status_message = Some(format!(
                "'{request_name}' restored from {}. Review and commit to keep it.",
                &commit_id[..commit_id.len().min(8)]
            ));
        }
        Err(e) => {
            if let Some(CollabDialog::RequestHistory { error, .. }) = &mut state.collab_dialog {
                *error = Some(e.to_string());
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::SidebarMsg;
    use crate::test_support::TempDir;

    fn send(state: &mut AppState, msg: WorkspaceMsg) {
        let task = crate::app::update::update(state, Message::Workspace(msg));
        crate::app::settle(state, task);
    }

    fn create(state: &mut AppState, name: &str) {
        send(state, WorkspaceMsg::CreateOpened);
        send(state, WorkspaceMsg::CreateNameChanged(name.to_owned()));
        send(state, WorkspaceMsg::CreateConfirmed);
    }

    fn names(state: &AppState) -> Vec<&str> {
        state
            .workspaces
            .recent()
            .iter()
            .map(|w| w.name.as_str())
            .collect()
    }

    #[test]
    fn creating_switches_and_each_workspace_keeps_its_own_data() {
        let dir = TempDir::new("workspaces-switch");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        assert_eq!(state.workspaces.active().name, "Default");
        assert_eq!(state.workspace_dir, dir.path());
        state
            .tabs
            .active_tab_mut()
            .set_url("https://home.example".into());

        create(&mut state, "Work");
        assert_eq!(state.workspaces.active().name, "Work");
        assert!(
            state
                .workspace_dir
                .starts_with(dir.path().join("workspaces"))
        );
        assert!(state.collections.is_empty());
        assert_eq!(
            state.tabs.active_tab().url,
            "",
            "tabs reset to the new workspace's"
        );
        let _ = crate::app::update::update(&mut state, Message::Sidebar(SidebarMsg::NewCollection));
        assert_eq!(state.collections.len(), 1);
        state.store.as_ref().unwrap().flush().unwrap();
        assert_eq!(
            crate::services::storage::get_collections(&state.db())
                .unwrap()
                .len(),
            1,
            "saved in the Work database"
        );

        send(&mut state, WorkspaceMsg::Switch("default".into()));
        assert_eq!(state.workspaces.active().name, "Default");
        assert!(
            state.collections.is_empty(),
            "Work's collection didn't leak"
        );
        assert_eq!(
            state.tabs.active_tab().url,
            "https://home.example",
            "Default's session was saved on the way out and restored"
        );
        assert_eq!(
            names(&state),
            ["Default", "Work"],
            "recent order follows switches"
        );

        let work_id = state
            .workspaces
            .workspaces()
            .iter()
            .find(|w| w.name == "Work")
            .unwrap()
            .id
            .clone();
        send(&mut state, WorkspaceMsg::Switch(work_id));
        assert_eq!(state.collections.len(), 1, "Work's collection is back");

        // The workspace folder is file-based and committable: manifest,
        // nested YAML and a gitignore for the local index/database.
        assert!(state.workspace_dir.join("workspace.nyawit.yaml").exists());
        assert!(state.workspace_dir.join(".gitignore").exists());
        assert!(state.workspace_dir.join("collections").is_dir());

        // The active workspace is persisted for the next launch.
        drop(state);
        let state = crate::app::boot::load(dir.path().to_path_buf());
        assert_eq!(state.workspaces.active().name, "Work");
        assert_eq!(state.collections.len(), 1);
    }

    #[test]
    fn workspace_git_init_and_commit() {
        let dir = TempDir::new("workspaces-git");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        create(&mut state, "Team");
        let _ = crate::app::update::update(&mut state, Message::Sidebar(SidebarMsg::NewCollection));
        send(&mut state, WorkspaceMsg::GitInit);
        assert!(state.workspace_dir.join(".git").is_dir());
        send(&mut state, WorkspaceMsg::GitCommit);
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.contains("committed"), "{status}");
        let repo = crate::services::vcs::status(&state.workspace_dir).unwrap();
        assert!(
            repo.changes
                .iter()
                .all(|change| !change.path.ends_with("nyawit.db")),
            "local database never enters git: {:?}",
            repo.changes.iter().map(|c| &c.path).collect::<Vec<_>>()
        );
    }

    #[test]
    fn rename_and_delete_go_through_their_dialogs() {
        let dir = TempDir::new("workspaces-dialogs");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        create(&mut state, "Work");
        let work_id = state.workspaces.active_id().to_owned();

        // Renaming onto an existing name keeps the dialog open with why.
        send(&mut state, WorkspaceMsg::RenameOpened(work_id.clone()));
        send(
            &mut state,
            WorkspaceMsg::RenameNameChanged("default".into()),
        );
        send(&mut state, WorkspaceMsg::RenameConfirmed);
        assert!(matches!(
            &state.workspace_dialog,
            Some(WorkspaceDialog::Rename { error: Some(_), .. })
        ));
        send(&mut state, WorkspaceMsg::RenameNameChanged("Client".into()));
        send(&mut state, WorkspaceMsg::RenameConfirmed);
        assert!(state.workspace_dialog.is_none());
        assert_eq!(state.workspaces.active().name, "Client");

        // The active workspace can't be deleted.
        send(&mut state, WorkspaceMsg::DeleteAsked(work_id.clone()));
        send(&mut state, WorkspaceMsg::DeleteConfirmed);
        assert!(matches!(
            &state.workspace_dialog,
            Some(WorkspaceDialog::Delete { error: Some(_), .. })
        ));
        assert_eq!(state.workspaces.workspaces().len(), 2);
        send(&mut state, WorkspaceMsg::DialogClosed);

        // An inactive one can, and its directory goes with it.
        let default_dir = dir.path().to_path_buf();
        send(&mut state, WorkspaceMsg::DeleteAsked("default".into()));
        send(&mut state, WorkspaceMsg::DeleteConfirmed);
        assert!(state.workspace_dialog.is_none());
        assert_eq!(state.workspaces.workspaces().len(), 1);
        assert!(!default_dir.join("nyawit.db").exists());
        assert!(
            default_dir.join("workspaces.json").exists(),
            "the registry stays"
        );
    }

    #[test]
    fn switching_to_a_workspace_open_elsewhere_is_refused() {
        let dir = TempDir::new("workspaces-in-use");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let work = state.workspaces.create("Work").unwrap();
        let held =
            crate::services::storage::open_app_data(&state.workspaces.dir_of(&work)).unwrap();

        send(&mut state, WorkspaceMsg::Switch(work.id.clone()));
        assert_eq!(state.workspaces.active().name, "Default", "stays put");
        let status = state.status_message.clone().unwrap_or_default();
        assert!(
            status.contains("already open in another window"),
            "{status}"
        );

        drop(held);
        send(&mut state, WorkspaceMsg::Switch(work.id));
        assert_eq!(state.workspaces.active().name, "Work");
    }

    #[test]
    fn creating_from_a_template_seeds_collections_and_environments() {
        let dir = TempDir::new("workspaces-template");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, WorkspaceMsg::CreateOpened);
        send(
            &mut state,
            WorkspaceMsg::CreateTemplateSelected("rest-crud".into()),
        );
        send(&mut state, WorkspaceMsg::CreateNameChanged("Shop".into()));
        send(&mut state, WorkspaceMsg::CreateConfirmed);
        assert_eq!(state.workspaces.active().name, "Shop");
        assert_eq!(state.collections.len(), 1);
        assert_eq!(state.collections[0].name, "Items API");
        let requests: usize = state.requests.values().map(Vec::len).sum();
        assert_eq!(requests, 5);
        // The template's two environments plus the seeded global scope.
        assert_eq!(state.environments.len(), 3);
        assert!(
            state.environments.iter().any(|e| e.is_active),
            "an environment starts active"
        );
    }

    #[test]
    fn conflicts_open_resolve_and_reload() {
        let dir = TempDir::new("workspaces-conflict");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        create(&mut state, "Team");
        let _ = crate::app::update::update(&mut state, Message::Sidebar(SidebarMsg::NewCollection));
        crate::app::boot::persist_file_workspace(&state);
        // A teammate's merge left markers in the collection file.
        let collections_dir = state.workspace_dir.join("collections");
        let file = std::fs::read_dir(&collections_dir)
            .unwrap()
            .flatten()
            .next()
            .unwrap()
            .path()
            .join("collection.nyawit.yaml");
        let text = std::fs::read_to_string(&file).unwrap();
        let conflicted = text.replace(
            "name:",
            "<<<<<<< HEAD\nname: Ours #\n=======\nname: Theirs #\n>>>>>>> feature\nname:",
        );
        std::fs::write(&file, conflicted).unwrap();

        send(&mut state, WorkspaceMsg::ConflictsOpened);
        assert!(
            matches!(&state.collab_dialog, Some(CollabDialog::Conflicts { files, .. }) if files.len() == 1),
            "{:?}",
            state.status_message
        );
        send(
            &mut state,
            WorkspaceMsg::ConflictResolve(ConflictChoice::Theirs),
        );
        assert!(state.collab_dialog.is_none());
        let resolved = std::fs::read_to_string(&file).unwrap();
        assert!(!resolved.contains("<<<<<<<"), "{resolved}");
        assert!(resolved.contains("Theirs"), "{resolved}");
    }

    #[test]
    fn request_history_lists_commits_and_restores() {
        let dir = TempDir::new("workspaces-history");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, WorkspaceMsg::CreateOpened);
        send(
            &mut state,
            WorkspaceMsg::CreateTemplateSelected("rest-crud".into()),
        );
        send(&mut state, WorkspaceMsg::CreateNameChanged("Shop".into()));
        send(&mut state, WorkspaceMsg::CreateConfirmed);
        send(&mut state, WorkspaceMsg::GitInit);
        send(&mut state, WorkspaceMsg::GitCommit);
        let request_id = state
            .requests
            .values()
            .flatten()
            .next()
            .unwrap()
            .id
            .clone();
        send(
            &mut state,
            WorkspaceMsg::RequestHistoryOpened(request_id.clone()),
        );
        let commits = match &state.collab_dialog {
            Some(CollabDialog::RequestHistory { commits, preview, .. }) => {
                assert!(preview.is_some(), "newest version previews");
                commits.len()
            }
            other => panic!("history dialog expected, got {other:?}"),
        };
        assert_eq!(commits, 1);
        send(&mut state, WorkspaceMsg::HistoryRestore);
        assert!(state.collab_dialog.is_none());
        assert!(
            state
                .requests
                .values()
                .flatten()
                .any(|r| r.id == request_id),
            "request still there after restore"
        );
    }

    #[test]
    fn a_read_only_window_cant_manage_workspaces() {
        let dir = TempDir::new("workspaces-read-only");
        let mut first = crate::app::boot::load(dir.path().to_path_buf());
        let work = first.workspaces.create("Work").unwrap();
        let mut second = crate::app::boot::load(dir.path().to_path_buf());
        assert!(
            second.storage_error.is_some(),
            "the second window is read-only"
        );

        send(&mut second, WorkspaceMsg::Switch(work.id));
        assert_eq!(second.workspaces.active().name, "Default");
        let status = second.status_message.clone().unwrap_or_default();
        assert!(status.contains("read-only"), "{status}");
        send(&mut second, WorkspaceMsg::CreateOpened);
        assert!(second.workspace_dialog.is_none());
    }
}
