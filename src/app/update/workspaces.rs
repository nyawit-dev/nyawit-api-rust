//! The workspace switcher: create, rename, delete and switch, each
//! persisted in the registry under the base data directory. Switching
//! saves the current workspace's session, then reloads collections,
//! groups, requests, environments, history and session from the target
//! workspace's own database and resets the tabs to its saved ones.

use iced::Task;

use crate::app::AppState;
use crate::message::{BruMigrationSummary, ConflictChoice, Message, WorkspaceMsg};
use crate::state::workspaces::{
    BruFolderSummary, BruMigrationDialog, BruOpenAction, CollabDialog, WorkspaceDialog,
    workspace_name_input_id,
};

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
                location: None,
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
        WorkspaceMsg::CollectionFolderPick => {
            if !may_manage(state) {
                return Task::none();
            }
            state.chrome.open_menu = None;
            Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .pick_folder()
                        .await
                        .map(|handle| handle.path().to_path_buf())
                },
                |picked| Message::Workspace(WorkspaceMsg::CollectionFolderPicked(picked)),
            )
        }
        WorkspaceMsg::CollectionFolderPicked(Some(path)) => open_collection_folder(state, path),
        WorkspaceMsg::CollectionFolderPicked(None) => Task::none(),
        WorkspaceMsg::OpenFolderRequested => {
            if !may_manage(state) {
                return Task::none();
            }
            state.chrome.open_menu = None;
            Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .pick_folder()
                        .await
                        .map(|handle| handle.path().to_path_buf())
                },
                |picked| Message::Workspace(WorkspaceMsg::FolderPickedForOpen(picked)),
            )
        }
        WorkspaceMsg::FolderPickedForOpen(Some(path)) => open_workspace_folder(state, path),
        WorkspaceMsg::FolderPickedForOpen(None) => Task::none(),
        WorkspaceMsg::CreateLocationBrowse => Task::perform(
            async {
                rfd::AsyncFileDialog::new()
                    .pick_folder()
                    .await
                    .map(|handle| handle.path().to_path_buf())
            },
            |picked| Message::Workspace(WorkspaceMsg::CreateLocationPicked(picked)),
        ),
        WorkspaceMsg::CreateLocationPicked(Some(path)) => {
            if let Some(WorkspaceDialog::Create { location, .. }) = &mut state.workspace_dialog {
                *location = Some(path);
            }
            Task::none()
        }
        WorkspaceMsg::CreateLocationPicked(None) => Task::none(),
        WorkspaceMsg::TogglePin(id) => {
            let pinned = state.workspaces.get(&id).is_some_and(|w| !w.pinned);
            if let Err(e) = state.workspaces.set_pinned(&id, pinned) {
                state.status_message = Some(format!("Couldn't pin the workspace: {e}"));
            }
            Task::none()
        }
        WorkspaceMsg::CloseWorkspace(id) => {
            if !may_manage(state) {
                return Task::none();
            }
            match state.workspaces.unregister(&id) {
                Ok(info) => {
                    state.status_message = Some(format!(
                        "Closed workspace '{}' (its files are untouched).",
                        info.name
                    ));
                }
                Err(e) => {
                    state.status_message = Some(format!("Couldn't close the workspace: {e}"));
                }
            }
            Task::none()
        }
        WorkspaceMsg::GitInitWorkspace => {
            if !may_manage(state) {
                return Task::none();
            }
            state.chrome.open_menu = None;
            match crate::services::vcs::init(&state.workspace_dir) {
                Ok(()) => {
                    state.status_message =
                        Some("Git initialized at the workspace root.".to_owned());
                }
                Err(e) => {
                    state.status_message = Some(format!("Git: {e}"));
                }
            }
            Task::none()
        }
        WorkspaceMsg::CollectionFolderOpen(path) => {
            if may_manage(state) {
                open_collection_folder(state, path)
            } else {
                Task::none()
            }
        }
        WorkspaceMsg::CollectionConvertPick => {
            if !may_manage(state) {
                return Task::none();
            }
            state.chrome.open_menu = None;
            Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .pick_folder()
                        .await
                        .map(|handle| handle.path().to_path_buf())
                },
                |picked| Message::Workspace(WorkspaceMsg::CollectionConvertPicked(picked)),
            )
        }
        WorkspaceMsg::CollectionConvertPicked(Some(parent)) => {
            if may_manage(state) {
                convert_active_collection(state, parent)
            } else {
                Task::none()
            }
        }
        WorkspaceMsg::CollectionConvertPicked(None) => Task::none(),
        WorkspaceMsg::CollectionFolderRemove(path) => {
            if may_manage(state) {
                match state.collection_folders.remove(&path) {
                    Ok(()) => {
                        let task = reload_workspace(state);
                        state.status_message = Some(
                            "Collection folder forgotten; its files are untouched.".to_owned(),
                        );
                        return task;
                    }
                    Err(e) => {
                        state.status_message = Some(format!("Couldn't forget the folder: {e}"));
                    }
                }
            }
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
            if let Some(CollabDialog::Conflicts {
                files, selected, ..
            }) = &mut state.collab_dialog
                && index < files.len()
            {
                *selected = index;
            }
            Task::none()
        }
        WorkspaceMsg::ConflictResolve(choice) => resolve_conflict(state, choice),
        WorkspaceMsg::RequestHistoryOpened(id) => {
            open_request_history(state, &id);
            load_request_blame(state)
        }
        WorkspaceMsg::HistoryCommitSelected(index) => {
            select_history_commit(state, index);
            Task::none()
        }
        WorkspaceMsg::HistoryRestore => restore_history(state),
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
                    blame, show_blame, ..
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
        WorkspaceMsg::BruMigrationAgreed => start_bru_migration(state),
        WorkspaceMsg::BruMigrationBackupToggled(backup) => {
            if let Some(BruMigrationDialog::Ask { backup: choice, .. }) =
                &mut state.bru_migration_dialog
            {
                *choice = backup;
            }
            Task::none()
        }
        WorkspaceMsg::BruMigrationRefused => {
            if let Some(BruMigrationDialog::Ask {
                folders, pending, ..
            }) = state.bru_migration_dialog.take()
            {
                if matches!(pending, BruOpenAction::SaveCollection(_)) {
                    // Cancelling a save-migration: nothing is written,
                    // the edits stay in memory, the folder stays .bru.
                    state.bru_migration_detail_open = false;
                    state.status_message = Some(
                        "Not saved: migrate the .bru folder to YAML before saving changes."
                            .to_owned(),
                    );
                } else if matches!(pending, BruOpenAction::SwitchWorkspace(_)) {
                    // Cancelling a workspace switch simply dismisses the
                    // prompt and stays on the current workspace.
                    state.bru_migration_detail_open = false;
                    state.status_message = Some(
                        "Workspace switch cancelled; the .bru folder was left untouched."
                            .to_owned(),
                    );
                } else {
                    state.bru_migration_dialog =
                        Some(BruMigrationDialog::Unsupported { folders, pending });
                }
            }
            Task::none()
        }
        WorkspaceMsg::BruMigrationProgress {
            folder_index,
            progress,
        } => {
            if let Some(BruMigrationDialog::Progress {
                folders,
                folder_index: current_folder,
                stage,
                done,
                total,
                current,
                log,
                ..
            }) = &mut state.bru_migration_dialog
            {
                if *current_folder != folder_index {
                    *current_folder = folder_index;
                }
                if *stage != progress.stage {
                    log.push(bru_stage_done_line(*stage, *done, *total));
                    if log.len() > 6 {
                        log.remove(0);
                    }
                }
                *stage = progress.stage;
                *done = progress.done;
                *total = progress.total;
                current.clone_from(&progress.current);
                if let Some(folder) = folders.get(folder_index) {
                    state.bru_migration_states.insert(
                        folder.path.clone(),
                        crate::state::workspaces::BruMigrationStatus::Migrating {
                            folder_index,
                            folder_count: folders.len(),
                            stage: progress.stage,
                            done: progress.done,
                            total: progress.total,
                            current: progress.current,
                        },
                    );
                }
            }
            Task::none()
        }
        WorkspaceMsg::BruMigrationCancelled => {
            if let Some(flag) = &state.bru_migration_cancel {
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
                state.status_message = Some("Cancelling .bru migration…".to_owned());
            }
            Task::none()
        }
        WorkspaceMsg::BruMigrationDetailOpened(collection_id) => {
            state.sidebar.context_menu = None;
            state.chrome.open_menu = None;
            let already_migrating = matches!(
                &state.bru_migration_dialog,
                Some(BruMigrationDialog::Progress { .. })
            );
            // A prompt already pending (say a workspace switch waiting
            // on its answer) keeps its pending action: a badge click
            // shows that prompt instead of silently replacing what
            // its buttons would do.
            if !already_migrating
                && state.bru_migration_dialog.is_none()
                && let Some(root) = state.folder_collections.get(&collection_id).cloned()
                && let Some(info) = nyawit_store::collection_folder::legacy_bru_info(&root)
            {
                state
                    .bru_migration_states
                    .entry(info.root.clone())
                    .or_insert(crate::state::workspaces::BruMigrationStatus::NotAsked);
                state.bru_migration_dialog = Some(BruMigrationDialog::Ask {
                    folders: vec![BruFolderSummary::of(info)],
                    pending: BruOpenAction::SaveCollection(collection_id),
                    backup: true,
                });
            }
            if state.bru_migration_dialog.is_some() {
                state.bru_migration_detail_open = true;
            } else {
                // Badge/menu click with nothing to show (already
                // migrated, folder gone): say so instead of silence.
                state.status_message = Some(
                    "No .bru migration pending for this collection — it is already in YAML format."
                        .to_owned(),
                );
            }
            Task::none()
        }
        WorkspaceMsg::BruMigrationDetailClosed => {
            state.bru_migration_detail_open = false;
            Task::none()
        }
        WorkspaceMsg::BruMigrationFinished(result) => finish_bru_migration(state, result),
        WorkspaceMsg::BruMigrationDialogClosed => {
            state.bru_migration_detail_open = false;
            close_bru_dialog(state);
            Task::none()
        }
        WorkspaceMsg::CollectionOpenScanned { op, path, scan } => {
            finish_collection_open_scan(state, op, path, scan)
        }
        WorkspaceMsg::WorkspaceOpenScanned { op, path, scan } => {
            finish_workspace_open_scan(state, op, path, scan)
        }
        WorkspaceMsg::WorkspaceFolderPrepared { op, path, prepare } => {
            finish_workspace_folder_prepare(state, op, path, prepare)
        }
        WorkspaceMsg::SwitchScanned {
            op,
            target,
            folders,
        } => finish_switch_scan(state, op, target, folders),
        WorkspaceMsg::SwitchLoaded { op, id, dir, name } => {
            finish_switch_load(state, op, &id, dir, &name)
        }
        WorkspaceMsg::ReloadScanned {
            op,
            dir,
            origin,
            folders,
        } => finish_reload_scan(state, op, dir, origin, folders),
        WorkspaceMsg::ReloadLoaded { op, dir, origin } => {
            finish_reload_load(state, op, dir, origin)
        }
    }
}

enum GitAction {
    Init,
    Commit,
    Pull,
    Push,
}

/// The folder of the collection the active tab belongs to (or the first
/// collection), and its name: the repository the workspace menu's git
/// actions operate on, one git per collection.
fn active_collection_dir(state: &AppState) -> Option<(String, std::path::PathBuf)> {
    let tab_collection = state
        .tabs
        .active_tab()
        .saved_as
        .as_ref()
        .map(|(id, _)| id.clone());
    let collection = state
        .collections
        .iter()
        .find(|c| tab_collection.as_deref() == Some(c.id.as_str()))
        .or_else(|| state.collections.first())?;
    // A collection's repository is its own folder.
    let dir = state
        .folder_collections
        .get(&collection.id)
        .cloned()
        .unwrap_or_else(|| {
            state
                .workspace_dir
                .join("collections")
                .join(nyawit_formats::import::bruno::slug(&collection.name))
        });
    Some((collection.name.clone(), dir))
}

/// Git for one collection's folder, whose YAML files are committable
/// as-is: secrets and local state are gitignored/stripped, so staging
/// everything in the folder is safe. Pull reloads the workspace from its
/// files.
fn git(state: &mut AppState, action: GitAction) -> Task<Message> {
    state.chrome.open_menu = None;
    if !may_manage(state) {
        return Task::none();
    }
    crate::app::boot::persist_workspace_folders(state);
    let Some((label, dir)) = active_collection_dir(state) else {
        state.status_message = Some(crate::i18n::tr("No collection to run git on yet.").to_owned());
        return Task::none();
    };
    if matches!(action, GitAction::Commit | GitAction::Push)
        && crate::services::vcs::has_conflicts(&dir)
    {
        state.status_message =
            Some("Resolve the merge conflicts before committing or pushing.".to_owned());
        open_conflicts(state);
        return Task::none();
    }
    let result = match action {
        GitAction::Init => {
            crate::services::vcs::init(&dir).map(|()| format!("Git initialized for {label}."))
        }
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
            crate::services::vcs::commit(&dir, &identity, &format!("Update {label}"))
                .map(|id| format!("Committed {label} ({}).", &id[..id.len().min(8)]))
        }
        GitAction::Pull => crate::services::vcs::pull(&dir),
        GitAction::Push => crate::services::vcs::push(&dir).map(|()| format!("Pushed {label}.")),
    };
    match result {
        Ok(message) => {
            state.status_message = Some(message);
            if matches!(action, GitAction::Pull) {
                // Files may have changed under us: reload this workspace.
                return reload_from_files(state, state.workspace_dir.clone());
            }
        }
        Err(e) => {
            state.status_message = Some(format!("Git: {e}"));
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
    if state
        .store
        .as_ref()
        .is_some_and(super::super::store::Store::writable)
    {
        return true;
    }
    // The startup workspace was refused over `.bru` folders, so no
    // store is open: switching, creating or opening another workspace
    // is exactly how the user gets out of that state.
    if state.workspace_not_opened && state.storage_error.is_none() {
        return true;
    }
    state.chrome.open_menu = None;
    state.status_message =
        Some("Workspaces can't be changed while this window is read-only.".to_owned());
    false
}

/// The legacy `.bru` summary of one collection folder, when it is one.
/// A folder holding `.bru` files but no collection marker
/// (`bruno.json`) is not a Bruno collection: it cannot open in place
/// or migrate, so it never earns the dialog — opening it refuses
/// clearly, and Import > Open project folder imports it as a copy.
fn bru_folder_summary(path: &std::path::Path) -> Option<BruFolderSummary> {
    if !nyawit_store::collection_folder::is_collection_folder(path) {
        return None;
    }
    nyawit_store::collection_folder::legacy_bru_info(path).map(BruFolderSummary::of)
}

/// Every legacy `.bru` collection folder a workspace opening would
/// load: the collections its manifest lists, plus `extra` folders
/// (the registered collection folders merged beside it). Counting
/// only — no file is read and nothing is changed.
pub(in crate::app) fn bru_folders_in_workspace(
    dir: &std::path::Path,
    extra: &[std::path::PathBuf],
) -> Vec<BruFolderSummary> {
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(manifest) = nyawit_store::bruno_workspace::read_manifest(dir) {
        paths.extend(manifest.collections.into_iter().map(|entry| entry.path));
    }
    // Collection folders under `collections/` count even when the
    // manifest does not list them yet: a load would adopt them.
    if let Ok(entries) = std::fs::read_dir(dir.join("collections")) {
        paths.extend(
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir()),
        );
    }
    paths.extend(extra.iter().cloned());
    let mut folders: Vec<BruFolderSummary> = Vec::new();
    for path in paths {
        if folders.iter().any(|f| same_folder(&f.path, &path)) {
            continue;
        }
        if let Some(summary) = bru_folder_summary(&path) {
            folders.push(summary);
        }
    }
    folders
}

/// The registered collection folder paths merged beside a workspace.
fn registered_folder_paths(
    registry: &nyawit_store::CollectionFolderRegistry,
) -> Vec<std::path::PathBuf> {
    registry.recent().iter().map(|f| f.path.clone()).collect()
}

/// Asks before opening a project that still holds `.bru` folders.
/// Returns `true` when the dialog is up and the opening must wait.
fn ask_bru_migration(
    state: &mut AppState,
    folders: Vec<BruFolderSummary>,
    pending: BruOpenAction,
) -> bool {
    if folders.is_empty() {
        return false;
    }
    if matches!(
        state.bru_migration_dialog,
        Some(BruMigrationDialog::Progress { .. })
    ) {
        // A migration is already running: this opening waits instead
        // of replacing the progress dialog, which would orphan the
        // running migration and lose the opening it was for.
        state.bru_migration_detail_open = true;
        state.status_message =
            Some("A .bru migration is already running; wait for it to finish first.".to_owned());
        return true;
    }
    for folder in &folders {
        state.bru_migration_states.insert(
            folder.path.clone(),
            crate::state::workspaces::BruMigrationStatus::NotAsked,
        );
    }
    state.chrome.open_menu = None;
    // The migration prompt is always a dialog, also for collection
    // folders, boot and reload: an inline banner is too easy to miss
    // and does not block the opening it is asking about.
    state.bru_migration_detail_open = true;
    state.bru_migration_dialog = Some(BruMigrationDialog::Ask {
        folders,
        pending,
        backup: true,
    });
    true
}

/// One finished stage, as a line in the progress dialog's log.
fn bru_stage_done_line(
    stage: nyawit_store::collection_folder::BruMigrationStage,
    done: usize,
    total: usize,
) -> String {
    use nyawit_store::collection_folder::BruMigrationStage as Stage;
    match stage {
        Stage::Scanning => format!("Scanned {total} .bru files"),
        Stage::Reading => format!("Read {total} requests"),
        Stage::BackingUp => format!("Backed up {done} .bru files"),
        Stage::WritingYaml => format!("Wrote {done} YAML files"),
        Stage::RemovingBru => format!("Removed {done} .bru files"),
        Stage::Verifying => "Verified the YAML folder".to_owned(),
    }
}

/// The user agreed: migrate every `.bru` folder on a blocking thread,
/// streaming per-stage, per-file progress into the dialog. The
/// opening that was waiting continues in `finish_bru_migration`.
fn start_bru_migration(state: &mut AppState) -> Task<Message> {
    let Some(BruMigrationDialog::Ask {
        folders,
        pending,
        backup,
    }) = state.bru_migration_dialog.take()
    else {
        return Task::none();
    };
    // Keep the progress modal visible; the user can still press
    // "Run in background" to minimize it to the status bar pill.
    state.bru_migration_detail_open = true;
    let paths: Vec<std::path::PathBuf> = folders.iter().map(|f| f.path.clone()).collect();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cancel_worker = cancel.clone();
    state.bru_migration_cancel = Some(cancel);
    let folder_count = folders.len();
    for (idx, folder) in folders.iter().enumerate() {
        state.bru_migration_states.insert(
            folder.path.clone(),
            crate::state::workspaces::BruMigrationStatus::Migrating {
                folder_index: idx,
                folder_count,
                stage: nyawit_store::collection_folder::BruMigrationStage::Scanning,
                done: 0,
                total: folder.bru_files,
                current: String::new(),
            },
        );
    }
    state.bru_migration_dialog = Some(BruMigrationDialog::Progress {
        folders,
        pending,
        folder_index: 0,
        stage: nyawit_store::collection_folder::BruMigrationStage::Scanning,
        done: 0,
        total: 0,
        current: String::new(),
        log: Vec::new(),
    });
    Task::stream(iced::stream::channel(
        4096,
        move |output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let sender = std::sync::Arc::new(std::sync::Mutex::new(output));
            let work_sender = sender.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let send = |message: Message| {
                    if let Ok(mut sender) = work_sender.lock() {
                        let _ = sender.try_send(message);
                    }
                };
                let mut summary = BruMigrationSummary {
                    requests: 0,
                    folders: 0,
                    yaml_files: 0,
                    bru_files_removed: 0,
                    environments: Vec::new(),
                    warnings: Vec::new(),
                    backups: Vec::new(),
                    backup_files: 0,
                    folder_outcomes: Vec::new(),
                };
                let mut result = Ok(());
                for (folder_index, path) in paths.iter().enumerate() {
                    let progress_sender = work_sender.clone();
                    let migrated = nyawit_store::collection_folder::migrate_legacy_bru_with_backup(
                        path,
                        backup,
                        &cancel_worker,
                        &mut |progress| {
                            if let Ok(mut sender) = progress_sender.lock() {
                                let _ = sender.try_send(Message::Workspace(
                                    WorkspaceMsg::BruMigrationProgress {
                                        folder_index,
                                        progress,
                                    },
                                ));
                            }
                        },
                    );
                    match migrated {
                        Ok(report) => {
                            summary.requests += report.requests;
                            summary.folders += report.folders;
                            summary.yaml_files += report.yaml_files;
                            summary.bru_files_removed += report.bru_files_removed;
                            summary.environments.extend(report.environments_read);
                            summary.warnings.extend(report.warnings);
                            summary.backup_files += report.backup_files;
                            if let Some(backup_path) = report.backup_path {
                                summary.backups.push(backup_path);
                            }
                            summary.folder_outcomes.push((
                                path.clone(),
                                Ok((report.requests, report.yaml_files, report.bru_files_removed)),
                            ));
                        }
                        Err(e) => {
                            summary
                                .folder_outcomes
                                .push((path.clone(), Err(e.to_string())));
                            result = Err(format!("{}: {e}", path.display()));
                            break;
                        }
                    }
                }
                // The finish message must land even when progress
                // filled the channel: retry until the dialog drains it.
                let finished = Message::Workspace(WorkspaceMsg::BruMigrationFinished(
                    result.map(|()| summary.clone()).map_err(|e| (e, summary)),
                ));
                loop {
                    let sent = work_sender
                        .lock()
                        .is_ok_and(|mut sender| sender.try_send(finished.clone()).is_ok());
                    if sent {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                let _ = send;
            })
            .await;
        },
    ))
}

/// Ensures every migrated folder sitting under `workspace_dir/collections/`
/// is listed in `workspace.yml`: before migration, unlisted legacy `.bru`
/// folders were adopted automatically, whereas YAML folders are strictly
/// manifest-driven and would otherwise disappear right after migrating.
fn register_migrated_in_workspace(workspace_dir: &std::path::Path, folders: &[BruFolderSummary]) {
    if !nyawit_store::bruno_workspace::is_workspace(workspace_dir) {
        return;
    }
    let Ok(mut manifest) = nyawit_store::bruno_workspace::read_manifest(workspace_dir) else {
        return;
    };
    let collections_dir = workspace_dir.join("collections");
    let mut changed = false;
    for folder in folders {
        let in_collections = folder
            .path
            .parent()
            .is_some_and(|parent| same_folder(parent, &collections_dir));
        if !in_collections {
            continue;
        }
        if manifest
            .collections
            .iter()
            .any(|entry| same_folder(&entry.path, &folder.path))
        {
            continue;
        }
        let name = nyawit_store::collection_folder::read_shallow(&folder.path)
            .ok()
            .and_then(|s| s.outcome.collections.into_iter().next())
            .map_or_else(
                || {
                    folder
                        .path
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                },
                |c| c.collection.name,
            );
        manifest
            .collections
            .push(nyawit_store::WorkspaceCollectionRef {
                name,
                path: folder.path.clone(),
                remote: None,
            });
        changed = true;
    }
    if changed {
        let _ = nyawit_store::bruno_workspace::write_manifest(workspace_dir, &manifest);
    }
}

/// Migration ended: on success the waiting opening continues and the
/// project opens in YAML; on failure the dialog says why and nothing
/// opens.
fn finish_bru_migration(
    state: &mut AppState,
    result: Result<BruMigrationSummary, (String, BruMigrationSummary)>,
) -> Task<Message> {
    state.bru_migration_cancel = None;
    let Some(BruMigrationDialog::Progress {
        folders, pending, ..
    }) = state.bru_migration_dialog.take()
    else {
        return Task::none();
    };
    // Mark each folder by its own outcome, never the combined
    // totals: a folder that migrated before a later one failed is
    // Done, the failed one is Failed, unattempted ones ask again.
    let mark_outcomes = |state: &mut AppState, summary: &BruMigrationSummary| {
        for folder in &folders {
            let status = match summary
                .folder_outcomes
                .iter()
                .find(|(path, _)| same_folder(path, &folder.path))
            {
                Some((_, Ok((requests, yaml_files, bru_files_removed)))) => {
                    crate::state::workspaces::BruMigrationStatus::Done {
                        requests: *requests,
                        yaml_files: *yaml_files,
                        bru_files_removed: *bru_files_removed,
                    }
                }
                Some((_, Err(error))) => crate::state::workspaces::BruMigrationStatus::Failed {
                    error: error.clone(),
                },
                None => crate::state::workspaces::BruMigrationStatus::NotAsked,
            };
            state
                .bru_migration_states
                .insert(folder.path.clone(), status);
        }
    };
    let summary = match result {
        Ok(summary) => {
            mark_outcomes(state, &summary);
            summary
        }
        Err((error, summary)) if error.ends_with("migration cancelled") => {
            state.bru_migration_detail_open = false;
            mark_outcomes(state, &summary);
            state.status_message = Some(if summary.backups.is_empty() {
                "Migration cancelled; the .bru files were left untouched.".to_owned()
            } else {
                format!(
                    "Migration cancelled; the .bru files were left untouched. Backup kept at {}.",
                    summary
                        .backups
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            });
            return Task::none();
        }
        Err((error, summary)) => {
            mark_outcomes(state, &summary);
            let mut error = error;
            if !summary.backups.is_empty() {
                error.push_str(&format!(
                    "\nBackup of the original .bru files kept at: {}",
                    summary
                        .backups
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            let done: Vec<String> = summary
                .folder_outcomes
                .iter()
                .filter(|(_, outcome)| outcome.is_ok())
                .map(|(path, _)| path.display().to_string())
                .collect();
            if !done.is_empty() {
                error.push_str(&format!(
                    "\nAlready migrated to YAML before the failure: {}",
                    done.join(", ")
                ));
            }
            // The failure report is a dialog, never a banner: the
            // error, backup location and already-migrated folders
            // are too long for one inline strip.
            state.bru_migration_detail_open = true;
            state.bru_migration_dialog = Some(BruMigrationDialog::Failed {
                folders,
                pending,
                error,
            });
            return Task::none();
        }
    };
    // The status bar carries only the short outcome; warnings and
    // the backup location live in the report dialog, not in a long
    // strip that truncates exactly the part the user needs.
    let status = format!(
        "Migrated {} .bru files to YAML ({} requests, {} YAML files).",
        summary.bru_files_removed, summary.requests, summary.yaml_files
    );
    let report = crate::state::workspaces::BruMigrationReportView {
        requests: summary.requests,
        yaml_files: summary.yaml_files,
        bru_files_removed: summary.bru_files_removed,
        warnings: summary.warnings.clone(),
        backups: summary.backups.clone(),
        backup_files: summary.backup_files,
        folder_results: summary
            .folder_outcomes
            .iter()
            .map(|(path, outcome)| match outcome {
                Ok((requests, yaml_files, removed)) => format!(
                    "{}: {requests} requests, {yaml_files} YAML files, {removed} .bru removed",
                    path.display()
                ),
                Err(error) => format!("{}: failed ({error})", path.display()),
            })
            .collect(),
    };
    let report_folders = folders.clone();
    let report_pending = pending.clone();
    let environments = summary.environments;
    let task = match pending {
        // The user switched away while this migrated in the
        // background: report the migration, open nothing.
        BruOpenAction::Detached => Task::none(),
        BruOpenAction::CollectionFolder(path) => open_collection_folder_now(state, path),
        BruOpenAction::WorkspaceFolder(path) => {
            register_migrated_in_workspace(&path, &folders);
            open_workspace_folder_now(state, path)
        }
        BruOpenAction::SwitchWorkspace(id) => {
            if let Some(info) = state.workspaces.get(&id).cloned() {
                let dir = state.workspaces.dir_of(&info);
                register_migrated_in_workspace(&dir, &folders);
            }
            switch_now(state, &id)
        }
        BruOpenAction::Boot => {
            let dir = state.workspace_dir.clone();
            register_migrated_in_workspace(&dir, &folders);
            state.workspace_not_opened = false;
            state.pending_bru_environments.clone_from(&environments);
            crate::app::boot::boot_load_task(state)
        }
        BruOpenAction::Reload => {
            let dir = state.workspace_dir.clone();
            register_migrated_in_workspace(&dir, &folders);
            reload_from_files_now(state, dir)
        }
        BruOpenAction::SaveCollection(collection_id) => {
            // The folder is YAML now; the waiting save lands in it,
            // in-memory edits winning over the migrated disk copy.
            match crate::app::boot::write_folder_collection(state, &collection_id) {
                Ok(()) => {
                    state.status_message =
                        Some(crate::i18n::tr("Migrated to YAML and saved.").to_owned());
                }
                Err(e) => {
                    state.status_message =
                        Some(format!("Migrated to YAML, but saving failed: {e}"));
                }
            }
            restore_migrated_env_values(state, &environments);
            state.bru_migration_detail_open = true;
            state.bru_migration_dialog = Some(BruMigrationDialog::Report {
                folders: report_folders,
                pending: report_pending,
                report,
            });
            return Task::none();
        }
    };
    // The result report is always a dialog until the user closes
    // it — never the workspace banner. The counts, per-folder
    // results, warnings and backup path do not fit one inline
    // strip, and a workspace switch on the way here clears the
    // detail flag, which is how the report used to end up as a
    // long banner under the title bar.
    state.bru_migration_detail_open = true;
    state.bru_migration_dialog = Some(BruMigrationDialog::Report {
        folders: report_folders,
        pending: report_pending,
        report,
    });
    restore_migrated_env_values(state, &environments);
    if !state
        .status_message
        .as_deref()
        .is_some_and(|m| m.starts_with("Couldn't "))
    {
        state.status_message = Some(status);
    }
    task
}

/// Secret environment values the migration read from `.bru` files:
/// the YAML write blanked them out of the folder, so put them back
/// into the opened environments and store them in local app data.
pub(in crate::app) fn restore_migrated_env_values(
    state: &mut AppState,
    environments: &[crate::domain::environment::AppEnvironment],
) {
    if environments.is_empty() {
        return;
    }
    for read in environments {
        if let Some(open) = state.environments.iter_mut().find(|e| e.id == read.id) {
            for (name, value) in &read.variables {
                if !value.is_empty() && open.variables.get(name).is_none_or(String::is_empty) {
                    open.variables.insert(name.clone(), value.clone());
                }
            }
        }
    }
    crate::app::boot::sync_env_secrets(state);
}

/// Closing the unsupported/failed dialog. A refused startup project
/// stays unopened: the window is usable for workspace management
/// only, and the status line says why.
fn close_bru_dialog(state: &mut AppState) {
    let Some(dialog) = state.bru_migration_dialog.take() else {
        return;
    };
    if matches!(dialog.pending(), BruOpenAction::Boot) {
        state.boot_loading = false;
        state.workspace_not_opened = true;
        state.status_message = Some(
            "Project not opened. Open or switch to another workspace, or reopen this one and migrate it to YAML."
                .to_owned(),
        );
    }
}

fn confirm_create(state: &mut AppState) -> Task<Message> {
    let Some(WorkspaceDialog::Create {
        name,
        template,
        location,
        ..
    }) = &state.workspace_dialog
    else {
        return Task::none();
    };
    let (name, template, location) = (name.clone(), template.clone(), location.clone());
    // With a browsed location the workspace folder is the user's chosen
    // folder (Bruno's advanced-options path): refuse a folder another
    // workspace already owns, create the Bruno workspace there first — it
    // refuses a foreign folder — then register it.
    let created = match &location {
        Some(chosen)
            if state
                .workspaces
                .workspaces()
                .iter()
                .any(|w| same_folder(&state.workspaces.dir_of(w), chosen)) =>
        {
            Err(nyawit_store::WorkspaceError::Corrupt(
                "A workspace already uses that folder.".to_owned(),
            ))
        }
        Some(chosen) => match nyawit_store::bruno_workspace::create(chosen, &name) {
            Ok(()) => state.workspaces.register_external(&name, chosen),
            Err(e) => Err(nyawit_store::WorkspaceError::Corrupt(e.to_string())),
        },
        None => state.workspaces.create(&name),
    };
    match created {
        Ok(info) => {
            // A new workspace is a Bruno workspace: its manifest is
            // `workspace.yml` in the folder, and template collections
            // seed as OpenCollection folders inside it — the same shape
            // Bruno creates, with no native files mixed in.
            let dir = state.workspaces.dir_of(&info);
            let mut failure: Option<String> = None;
            let mut first_env: Option<String> = None;
            if let Err(e) = nyawit_store::bruno_workspace::create(&dir, &info.name) {
                failure = Some(e.to_string());
            } else if template != "blank" {
                match nyawit_store::templates::apply_bruno(&dir, &template) {
                    Ok(applied) => {
                        first_env = applied.first_environment;
                    }
                    Err(e) => failure = Some(e),
                }
            }
            if let Some(e) = failure {
                if let Some(WorkspaceDialog::Create { error, .. }) = &mut state.workspace_dialog {
                    *error = Some(format!(
                        "Workspace created, but the template couldn't be written: {e}"
                    ));
                }
                return Task::none();
            }
            state.workspace_dialog = None;
            // A new workspace opens at once, ready to work in.
            let task = switch(state, &info.id);
            // Environment files carry no active flag (Bruno's don't
            // either): the template's first environment starts active,
            // as it did in the native format, once the workspace loads.
            if first_env.is_some() {
                state.pending_active_env = first_env;
            }
            task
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
            // Keep workspace.yml in sync with the renamed workspace name.
            let dir = state.workspaces.dir_of(&info);
            if nyawit_store::bruno_workspace::is_workspace(&dir)
                && let Ok(mut manifest) = nyawit_store::bruno_workspace::read_manifest(&dir)
            {
                manifest.name.clone_from(&info.name);
                let _ = nyawit_store::bruno_workspace::write_manifest(&dir, &manifest);
            }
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

/// One background workspace operation generation: the state keeps only
/// the latest, so a late result can never overwrite a newer action.
static NEXT_WORKSPACE_OP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn begin_op(state: &mut AppState) -> u64 {
    let op = NEXT_WORKSPACE_OP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    state.workspace_op = op;
    op
}

enum PendingWorkspaceLoad {
    Plain(crate::app::boot::LoadedWorkspace),
    Switch {
        loaded: crate::app::boot::LoadedWorkspace,
        target_folders: nyawit_store::CollectionFolderRegistry,
    },
}

fn pending_loads() -> &'static std::sync::Mutex<std::collections::HashMap<u64, PendingWorkspaceLoad>>
{
    static PENDING: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<u64, PendingWorkspaceLoad>>,
    > = std::sync::OnceLock::new();
    PENDING.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn stash_pending_load(op: u64, pending: PendingWorkspaceLoad) {
    if let Ok(mut map) = pending_loads().lock() {
        map.insert(op, pending);
    }
}

fn take_pending_load(op: u64) -> Option<PendingWorkspaceLoad> {
    pending_loads()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&op))
}

fn workspace_snapshot(state: &AppState) -> Vec<(nyawit_store::WorkspaceInfo, std::path::PathBuf)> {
    state
        .workspaces
        .workspaces()
        .iter()
        .map(|w| (w.clone(), state.workspaces.dir_of(w)))
        .collect()
}

/// Switches to workspace `id`, asking about legacy `.bru` folders
/// first: a target still holding them is not opened until the user
/// agrees to migrate them to YAML. The folder scan runs off the UI
/// thread so a large workspace does not freeze the window.
fn switch(state: &mut AppState, id: &str) -> Task<Message> {
    if matches!(
        &state.bru_migration_dialog,
        Some(BruMigrationDialog::Progress { .. })
    ) {
        state.bru_migration_detail_open = true;
        state.status_message = Some(
            "Wait for the .bru migration to finish or cancel it before switching workspaces."
                .to_owned(),
        );
        return Task::none();
    }
    if id == state.workspaces.active_id() && state.workspace_not_opened {
        // Re-opening the refused startup workspace asks again.
        let op = begin_op(state);
        let dir = state.workspace_dir.clone();
        let extra = registered_folder_paths(&state.collection_folders);
        return Task::perform(
            async move {
                let folders =
                    tokio::task::spawn_blocking(move || bru_folders_in_workspace(&dir, &extra))
                        .await
                        .unwrap_or_default();
                Message::Workspace(WorkspaceMsg::SwitchScanned {
                    op,
                    target: crate::state::workspaces::SwitchScanTarget::ReopenStartup,
                    folders,
                })
            },
            |message| message,
        );
    }
    if id != state.workspaces.active_id()
        && let Some(info) = state.workspaces.get(id).cloned()
    {
        let op = begin_op(state);
        let dir = state.workspaces.dir_of(&info);
        let data_dir = state.data_dir.clone();
        let target = id.to_owned();
        return Task::perform(
            async move {
                let scan_dir = dir.clone();
                let folders = tokio::task::spawn_blocking(move || {
                    let registry_dir =
                        crate::app::boot::collection_registry_dir(&data_dir, &scan_dir);
                    let extra =
                        nyawit_store::CollectionFolderRegistry::load_if_exists(&registry_dir)
                            .ok()
                            .flatten()
                            .map_or_else(Vec::new, |registry| registered_folder_paths(&registry));
                    bru_folders_in_workspace(&scan_dir, &extra)
                })
                .await
                .unwrap_or_default();
                Message::Workspace(WorkspaceMsg::SwitchScanned {
                    op,
                    target: crate::state::workspaces::SwitchScanTarget::Workspace(target),
                    folders,
                })
            },
            |message| message,
        );
    }
    switch_now(state, id)
}

fn finish_switch_scan(
    state: &mut AppState,
    op: u64,
    target: crate::state::workspaces::SwitchScanTarget,
    folders: Vec<crate::state::workspaces::BruFolderSummary>,
) -> Task<Message> {
    if op != state.workspace_op {
        return Task::none();
    }
    match target {
        crate::state::workspaces::SwitchScanTarget::ReopenStartup => {
            let asked = ask_bru_migration(state, folders, BruOpenAction::Boot);
            state.boot_loading = true;
            if asked {
                return Task::none();
            }
            state.workspace_not_opened = false;
            crate::app::boot::boot_load_task(state)
        }
        crate::state::workspaces::SwitchScanTarget::Workspace(id) => {
            if ask_bru_migration(state, folders, BruOpenAction::SwitchWorkspace(id.clone())) {
                return Task::none();
            }
            switch_now(state, &id)
        }
    }
}

/// Switches to workspace `id`. The target is loaded first on a blocking
/// thread and the switch is refused — staying in the current workspace —
/// when it can't be opened writable (another window holds it, a newer
/// build wrote it, or it doesn't load), so the user is never trapped in a
/// read-only workspace they can't switch out of.
fn switch_now(state: &mut AppState, id: &str) -> Task<Message> {
    state.chrome.open_menu = None;
    if id == state.workspaces.active_id() {
        return Task::none();
    }
    if !may_manage(state) {
        return Task::none();
    }
    let Some(info) = state.workspaces.get(id).cloned() else {
        state.status_message = Some(crate::i18n::tr("That workspace no longer exists.").to_owned());
        return Task::none();
    };
    // A workspace whose folder was deleted or moved outside the app
    // must not silently come back as a fresh empty one: that masks
    // the loss and recreates a folder at the old path. Stay put and
    // say so; the switcher menu can still close/delete the entry.
    let dir = state.workspaces.dir_of(&info);
    if !dir.is_dir() {
        state.status_message = Some(crate::i18n::tr_format(
            "Couldn't switch to workspace '{name}': its folder {path} no longer exists.",
            &[
                ("name", info.name.clone()),
                ("path", dir.display().to_string()),
            ],
        ));
        return Task::none();
    }

    // The current workspace keeps everything: switching away is an
    // explicit transition, so its session is saved and every queued
    // write lands before its database is let go. (Quitting the window
    // deliberately does not save; switching is not quitting.)
    state.session_dirty = true;
    crate::app::session::persist_session(state);
    crate::app::session::save_before_exit(state);

    let op = begin_op(state);
    let target_id = id.to_owned();
    let name = info.name.clone();
    let state_root = crate::app::boot::bruno_state_root(&state.data_dir, &dir);
    let registry_dir = crate::app::boot::collection_registry_dir(&state.data_dir, &dir);
    let load_dir = dir.clone();
    Task::perform(
        async move {
            let load_name = name.clone();
            let pending = tokio::task::spawn_blocking(move || {
                let target_folders =
                    match nyawit_store::CollectionFolderRegistry::load_or_create(&registry_dir) {
                        Ok(registry) => registry,
                        Err(e) => {
                            log::error!(
                                "couldn't load the collection folder registry in {}: {e}",
                                registry_dir.display()
                            );
                            nyawit_store::CollectionFolderRegistry::fallback(&registry_dir)
                        }
                    };
                let loaded = crate::app::boot::load_workspace(
                    &load_dir,
                    &load_name,
                    true,
                    Some(&target_folders),
                    &state_root,
                );
                PendingWorkspaceLoad::Switch {
                    loaded,
                    target_folders,
                }
            })
            .await
            .ok();
            if let Some(pending) = pending {
                stash_pending_load(op, pending);
            }
            Message::Workspace(WorkspaceMsg::SwitchLoaded {
                op,
                id: target_id,
                dir,
                name,
            })
        },
        |message| message,
    )
}

fn finish_switch_load(
    state: &mut AppState,
    op: u64,
    id: &str,
    dir: std::path::PathBuf,
    name: &str,
) -> Task<Message> {
    if op != state.workspace_op {
        let _ = take_pending_load(op);
        return Task::none();
    }
    let Some(PendingWorkspaceLoad::Switch {
        loaded,
        target_folders,
    }) = take_pending_load(op)
    else {
        return Task::none();
    };
    let refused =
        loaded.read_only.is_some() || loaded.storage_error.is_some() || loaded.store.is_none();
    if refused {
        let why = loaded
            .storage_error
            .clone()
            .unwrap_or_else(|| "it couldn't be opened".to_owned());
        // Loading may have set the palette to the target's theme.
        crate::ui::theme::Palette::set_theme_idx(state.theme_idx);
        state.status_message = Some(format!("Couldn't switch to workspace '{name}': {why}"));
        return Task::none();
    }
    if let Err(e) = state.workspaces.open(id) {
        crate::ui::theme::Palette::set_theme_idx(state.theme_idx);
        state.status_message = Some(format!("Couldn't switch to workspace '{name}': {e}"));
        return Task::none();
    }

    let status = loaded
        .status_message
        .clone()
        .unwrap_or_else(|| format!("Switched to workspace '{name}'."));
    // The switch that finishes a migration keeps its report dialog and
    // status: the user still needs to read the result.
    let migration_report = is_migration_report_for_switch(state, id, &dir);
    let migration_status = migration_report.then(|| state.status_message.clone());
    let title_bar_before = state.window_prefs.system_title_bar;
    apply(state, loaded, dir);
    if !migration_report {
        detach_bru_prompt_after_switch(state);
    }
    state.collection_folders = target_folders;
    state.status_message = migration_status.and_then(|status| status).or(Some(status));
    apply_pending_active_env(state);

    let mut tasks = vec![
        super::git_branch_task(state),
        crate::app::lazy::index_task(state),
    ];
    // The target session's title-bar preference flips the native frame.
    if state.window_prefs.system_title_bar != title_bar_before && !cfg!(target_os = "macos") {
        tasks.push(super::window_decorations_toggle());
    }
    Task::batch(tasks)
}

/// Expands the collection folder a completed creation asked to reveal,
/// now that the reload that brought it into state has landed.
fn apply_pending_expand_collection(state: &mut AppState) {
    let Some(root) = state.pending_expand_collection.take() else {
        return;
    };
    if let Some((id, _)) = state
        .folder_collections
        .iter()
        .find(|(_, path)| same_folder(path, &root))
    {
        state.sidebar.expanded.insert(id.clone());
    }
}

fn apply_pending_active_env(state: &mut AppState) {
    let Some(first) = state.pending_active_env.take() else {
        return;
    };
    let mut activated = false;
    for env in &mut state.environments {
        env.is_active = env.name.as_str() == first.as_str();
        activated |= env.is_active;
    }
    if activated {
        state.session_dirty = true;
        state.session_autosave_pending = true;
    }
}

/// Whether the visible `.bru` report is the result of the migration whose
/// pending opening is this switch, so the switch keeps showing it.
fn is_migration_report_for_switch(state: &AppState, id: &str, dir: &std::path::Path) -> bool {
    matches!(
        &state.bru_migration_dialog,
        Some(BruMigrationDialog::Report { pending, .. })
            if match pending {
                BruOpenAction::SwitchWorkspace(target) => target == id,
                BruOpenAction::WorkspaceFolder(path) => same_folder(path, dir),
                _ => false,
            }
    )
}

/// A `.bru` prompt belongs to the workspace (or the abandoned
/// opening) it was asked in, never to the workspace just switched
/// to: an unanswered ask is dropped, so its Migrate/Cancel buttons
/// cannot later switch or migrate behind the user's back from a
/// clean workspace. A migration already running keeps running in the
/// background, but its pending opening is detached so finishing it
/// opens and switches nothing. The boot dialog is untouched: boot
/// loading does not come through here.
fn detach_bru_prompt_after_switch(state: &mut AppState) {
    state.bru_migration_detail_open = false;
    if let Some(BruMigrationDialog::Progress { pending, .. }) = &mut state.bru_migration_dialog {
        *pending = BruOpenAction::Detached;
    } else {
        state.bru_migration_dialog = None;
    }
}

/// Replaces everything that belongs to the old workspace with the loaded
/// one, and clears transient state that pointed into it (open dialogs,
/// tree expansion, undo, git panel). The git repository registry, log and
/// window itself belong to the base data directory and stay.
pub(super) fn apply(
    state: &mut AppState,
    loaded: crate::app::boot::LoadedWorkspace,
    dir: std::path::PathBuf,
) {
    let mut loaded = loaded;
    // Levels that were open before a reload load again, so a restored
    // or git-updated request does not vanish into an unopened folder.
    let previous_dirs = state.lazy.loaded_dirs.clone();
    state.collections = loaded.collections;
    state.folder_collections = loaded.folder_collections;
    state.folder_environments = loaded.folder_environments;
    state.groups = loaded.groups;
    state.requests = loaded.requests;
    state.lazy = loaded.lazy;
    crate::app::lazy::reload_loaded_levels(state, &previous_dirs);
    state.environments = loaded.environments;
    state.process_env = loaded.process_env;
    state.history = loaded.history;
    state.tabs = crate::app::boot::tabs_from_session(&state.requests, &mut loaded.session)
        .unwrap_or_default();
    // Store first, then the lock: the old database's last writes land
    // before another window may take the old workspace.
    state.store = loaded.store;
    state._data_lock = loaded.data_lock;
    state.workspace_dir = dir;
    // The workspace's own `workspace.yml` names it: adopt that name
    // over whatever the registry still holds ("Default", or a name
    // edited outside the app).
    if let Ok(manifest) = nyawit_store::bruno_workspace::read_manifest(&state.workspace_dir) {
        let active = state.workspaces.active_id().to_owned();
        state.workspaces.sync_name(&active, &manifest.name);
    }
    // Re-baseline the watcher on the just-loaded workspace and stay
    // silent about its first reports: boot/switch writes are ours,
    // not an external edit to announce.
    state
        .watch_generation
        .set(state.watch_generation.get().wrapping_add(1));
    state.watcher_silent_until =
        Some(std::time::Instant::now() + std::time::Duration::from_secs(15));
    state.storage_error = None;
    state.session_dirty = false;
    state.session_autosave_pending = false;
    state.workspace_not_opened = false;

    let sidebar = &mut state.sidebar;
    sidebar.expanded.clear();
    sidebar.expanded_examples.clear();
    sidebar.renaming = None;
    sidebar.drag = None;
    sidebar.context_menu = None;
    sidebar.last_click = None;
    sidebar.close_environment_editor();
    sidebar.git_removed_names.clear();
    *sidebar.tree_cache.borrow_mut() = Default::default();
    sidebar.tree_scroll = 0.0;
    *sidebar.history_cache.borrow_mut() = Default::default();
    sidebar.folder_dialog = None;
    sidebar.create_collection = None;
    sidebar.new_file = None;
    sidebar.share_collection = None;
    sidebar.remove_collection = None;
    sidebar.move_workspace = None;
    sidebar.info_dialog = None;
    sidebar.openapi_dialog = None;
    sidebar.collection_settings = None;
    sidebar.file_editor = None;
    sidebar.confirm_delete = None;
    sidebar.collection_location = None;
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
    state.codegen_dialog = None;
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
    // A restored diff tab reopens on its file; the next refresh reads it.
    state.git_diff = crate::app::boot::restored_git_diff(&state.tabs);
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
    super::sidebar::refresh_collection_files(state);
}

/// The watcher-reload counterpart of [`apply`]: the data side (collections,
/// groups, requests, environments, history, store) is replaced from disk,
/// and nothing else. Live tabs, settings, sidebar expansion/scroll, open
/// menus, dialogs and the git panel keep exactly the state the user left
/// them in — an external edit (or our own save the watcher noticed) must
/// refresh the files on screen, never reshape the window around them.
/// The active environment selection survives by id; the tree cache is
/// rebuilt from the new lines.
pub(super) fn apply_reload(
    state: &mut AppState,
    loaded: crate::app::boot::LoadedWorkspace,
    dir: std::path::PathBuf,
) {
    let active_env = state.active_env().map(|e| e.id.clone());
    // The reload read shallow; the levels that were open before load
    // again so expansion survives the external change.
    let previous_dirs = state.lazy.loaded_dirs.clone();
    state.collections = loaded.collections;
    state.folder_collections = loaded.folder_collections;
    state.folder_environments = loaded.folder_environments;
    state.groups = loaded.groups;
    state.requests = loaded.requests;
    state.lazy = loaded.lazy;
    crate::app::lazy::reload_loaded_levels(state, &previous_dirs);
    state.environments = loaded.environments;
    state.process_env = loaded.process_env;
    state.history = loaded.history;
    state.store = loaded.store;
    state._data_lock = loaded.data_lock;
    state.workspace_dir = dir;
    state.storage_error = None;
    if let Some(active) = &active_env {
        for env in &mut state.environments {
            env.is_active = &env.id == active;
        }
    }
    *state.sidebar.tree_cache.borrow_mut() = Default::default();
    super::sidebar::refresh_collection_files(state);
    // A modified tab whose request vanished from disk keeps its
    // edits in the tab (persisted in the session); say so instead
    // of letting the save later resurrect or drop it silently.
    let orphaned: Vec<String> = state
        .tabs
        .tabs
        .iter()
        .filter(|tab| tab.modified)
        .filter_map(|tab| tab.saved_as.as_ref())
        .filter(|(collection, request)| {
            !state
                .requests
                .get(collection)
                .is_some_and(|bucket| bucket.iter().any(|r| &r.id == request))
        })
        .map(|(_, request)| request.clone())
        .collect();
    if !orphaned.is_empty() {
        state.status_message = Some(format!(
            "{} modified tab(s) point at requests deleted on disk; the edits stay in the tabs — save them as new requests or close the tabs",
            orphaned.len()
        ));
    }
}

/// Reloads the workspace's data side from its files, keeping live
/// tabs and transient UI (see [`apply_reload`]): the file watcher's
/// reload for an external edit, the diff editor's after a save wrote a
/// workspace file, and an MCP agent's mutating tool. Runs off the UI
/// thread; `origin` says what to do once it lands.
pub(super) fn reload_workspace_data(
    state: &mut AppState,
    origin: crate::state::workspaces::ReloadOrigin,
) -> Task<Message> {
    // Every reload path gates on legacy .bru the same way: an
    // external change that brought .bru folders in asks about
    // migration instead of loading them as-is.
    match &state.bru_migration_dialog {
        Some(BruMigrationDialog::Ask { .. } | BruMigrationDialog::Progress { .. }) => {
            // An unanswered ask or a running migration owns the prompt:
            // a watcher tick stays quiet, an MCP tool update waits, while
            // a diff save still has to finish its own save bookkeeping.
            if matches!(
                origin,
                crate::state::workspaces::ReloadOrigin::GitDiffSaved { .. }
            ) {
                return finish_reload_data(state, origin, false);
            }
            return Task::none();
        }
        Some(_) => {
            state.bru_migration_dialog = None;
            state.bru_migration_detail_open = false;
        }
        None => {}
    }
    begin_reload_scan(state, state.workspace_dir.clone(), origin)
}

fn begin_reload_scan(
    state: &mut AppState,
    dir: std::path::PathBuf,
    origin: crate::state::workspaces::ReloadOrigin,
) -> Task<Message> {
    let op = begin_op(state);
    let extra = registered_folder_paths(&state.collection_folders);
    let scan_dir = dir.clone();
    Task::perform(
        async move {
            let folders =
                tokio::task::spawn_blocking(move || bru_folders_in_workspace(&scan_dir, &extra))
                    .await
                    .unwrap_or_default();
            Message::Workspace(WorkspaceMsg::ReloadScanned {
                op,
                dir,
                origin,
                folders,
            })
        },
        |message| message,
    )
}

fn finish_reload_scan(
    state: &mut AppState,
    op: u64,
    dir: std::path::PathBuf,
    origin: crate::state::workspaces::ReloadOrigin,
    folders: Vec<crate::state::workspaces::BruFolderSummary>,
) -> Task<Message> {
    if op != state.workspace_op {
        return Task::none();
    }
    if !folders.is_empty() {
        let is_diff = matches!(
            origin,
            crate::state::workspaces::ReloadOrigin::GitDiffSaved { .. }
        );
        if ask_bru_migration(state, folders, BruOpenAction::Reload) && is_diff {
            return finish_reload_data(state, origin, false);
        }
        return Task::none();
    }
    begin_reload_load(state, op, dir, origin)
}

fn begin_reload_load(
    state: &mut AppState,
    op: u64,
    dir: std::path::PathBuf,
    origin: crate::state::workspaces::ReloadOrigin,
) -> Task<Message> {
    if matches!(origin, crate::state::workspaces::ReloadOrigin::Full) {
        crate::app::session::persist_session(state);
    } else {
        // Persist the live session (tabs, including modified ones)
        // before replacing data from disk, so a reload can never lose
        // an unsaved tab edit that only existed in memory.
        let owed = (state.session_dirty, state.session_autosave_pending);
        crate::app::session::persist_session(state);
        // The snapshot above is not the user's manual save: a save owed
        // before the reload is still owed after it.
        (state.session_dirty, state.session_autosave_pending) = owed;
    }
    if let Some(store) = &state.store
        && let Err(e) = store.flush()
    {
        log::warn!("flushing queued writes before reloading the workspace: {e}");
    }
    // `load_workspace` opens this folder's database afresh, but the
    // lock this window already holds would make that open read-only
    // ("already open in another window" — our own lock; see the
    // second-window test in boot.rs). Release the store and the lock
    // first — the flush above landed every queued write — and let
    // the loaded workspace bring replacements for both.
    state.store = None;
    state._data_lock = None;
    let name = state.workspaces.active().name.clone();
    let folders = state.collection_folders.clone();
    let state_root = crate::app::boot::bruno_state_root(&state.data_dir, &dir);
    let load_dir = dir.clone();
    let origin_message = origin.clone();
    Task::perform(
        async move {
            let loaded = tokio::task::spawn_blocking(move || {
                crate::app::boot::load_workspace(
                    &load_dir,
                    &name,
                    true,
                    Some(&folders),
                    &state_root,
                )
            })
            .await;
            if let Ok(loaded) = loaded {
                stash_pending_load(op, PendingWorkspaceLoad::Plain(loaded));
            }
            Message::Workspace(WorkspaceMsg::ReloadLoaded {
                op,
                dir,
                origin: origin_message,
            })
        },
        |message| message,
    )
}

fn finish_reload_load(
    state: &mut AppState,
    op: u64,
    dir: std::path::PathBuf,
    origin: crate::state::workspaces::ReloadOrigin,
) -> Task<Message> {
    if op != state.workspace_op {
        let _ = take_pending_load(op);
        return Task::none();
    }
    let Some(PendingWorkspaceLoad::Plain(loaded)) = take_pending_load(op) else {
        return finish_reload_data(state, origin, false);
    };
    let ok = loaded.storage_error.is_none() && loaded.store.is_some() && loaded.read_only.is_none();
    if matches!(origin, crate::state::workspaces::ReloadOrigin::Full) {
        if ok {
            apply(state, loaded, dir);
            apply_pending_expand_collection(state);
        } else if let Some(error) = &loaded.storage_error {
            state.storage_error = Some(error.clone());
        }
        return Task::none();
    }
    if ok {
        apply_reload(state, loaded, dir);
        apply_pending_expand_collection(state);
        // Restart the watcher streams on a fresh baseline: without
        // this they keep comparing against their stale snapshot and
        // re-report this same change every poll, reloading the
        // workspace forever.
        state
            .watch_generation
            .set(state.watch_generation.get().wrapping_add(1));
        return finish_reload_data(state, origin, true);
    }
    // The reload was refused (the folder stopped loading cleanly):
    // keep the current workspace. The old store and lock were
    // released for the attempt, so adopt the loaded workspace's
    // replacements instead of running storeless until restart.
    if loaded.store.is_some() {
        state.store = loaded.store;
        state._data_lock = loaded.data_lock;
    } else if let Ok(data) = crate::services::storage::open_app_data(&dir) {
        // The load brought no store at all: reopen the folder
        // read-only rather than running storeless (every save
        // failing) until restart.
        state._data_lock = Some(data.lock);
        state.store = super::super::store::Store::spawn(data.store, false).ok();
    }
    if let Some(error) = &loaded.storage_error {
        state.storage_error = Some(error.clone());
    }
    finish_reload_data(state, origin, false)
}

fn finish_reload_data(
    state: &mut AppState,
    origin: crate::state::workspaces::ReloadOrigin,
    ok: bool,
) -> Task<Message> {
    use crate::state::workspaces::ReloadOrigin;
    match origin {
        ReloadOrigin::Full => Task::none(),
        ReloadOrigin::Watcher { changed, silent } => {
            if ok {
                let files = if changed == 1 {
                    "1 file".to_owned()
                } else {
                    format!("{changed} files")
                };
                if !silent {
                    state.status_message = Some(format!(
                        "Workspace files changed on disk ({files}) — reloaded."
                    ));
                }
                return super::git_branch_task(state);
            }
            let failed = "Workspace files changed on disk, but they couldn't be reloaded; \
                restart the app to try again.";
            if state.status_message.as_deref() != Some(failed) {
                state.status_message = Some(failed.to_owned());
            }
            Task::none()
        }
        ReloadOrigin::Mcp { tool, collection } => {
            if !ok {
                return Task::none();
            }
            // Open the collection the agent touched, so the human
            // watches the change land.
            if let Some(handle) = &collection {
                let ids: Vec<String> = state
                    .folder_collections
                    .iter()
                    .filter(|(_, root)| nyawit_commands::handle_for(root) == *handle)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in ids {
                    state.sidebar.expanded.insert(id);
                }
            }
            state.status_message = Some(format!("AI agent ran {tool} — workspace reloaded"));
            super::git_branch_task(state)
        }
        ReloadOrigin::GitDiffSaved {
            before,
            path,
            close_after,
        } => super::git::finish_diff_saved_reload(state, ok, &before, &path, close_after),
    }
}

/// Registers `path` as a collection folder and reloads, merging its
/// collection beside the workspace's own. A folder Bruno (or an earlier
/// Nyawit API save) wrote is recognized by its marker; anything else is
/// refused by the registry.
/// Opens a workspace folder the user picked, asking about legacy
/// `.bru` folders first. A picked folder that is itself a `.bru`
/// collection goes through the same dialog, then opens as a
/// collection folder. The scan runs off the UI thread.
fn open_workspace_folder(state: &mut AppState, path: std::path::PathBuf) -> Task<Message> {
    let op = begin_op(state);
    let data_dir = state.data_dir.clone();
    let scan_path = path.clone();
    Task::perform(
        async move {
            let scan = tokio::task::spawn_blocking(move || {
                if nyawit_store::bruno_workspace::is_workspace(&scan_path) {
                    // Scan the target workspace's registered collection
                    // folders too, exactly as switching to it does:
                    // opening must not load a registered .bru folder the
                    // switch would have asked about (clone/open-folder
                    // arrive through here as well).
                    let registry_dir =
                        crate::app::boot::collection_registry_dir(&data_dir, &scan_path);
                    let extra =
                        nyawit_store::CollectionFolderRegistry::load_if_exists(&registry_dir)
                            .ok()
                            .flatten()
                            .map_or_else(Vec::new, |registry| registered_folder_paths(&registry));
                    let folders = bru_folders_in_workspace(&scan_path, &extra);
                    if !folders.is_empty() {
                        return crate::state::workspaces::WorkspaceOpenScan::WorkspaceFolders(
                            folders,
                        );
                    }
                    crate::state::workspaces::WorkspaceOpenScan::Proceed
                } else if let Some(summary) = bru_folder_summary(&scan_path) {
                    crate::state::workspaces::WorkspaceOpenScan::CollectionFolder(summary)
                } else {
                    crate::state::workspaces::WorkspaceOpenScan::Proceed
                }
            })
            .await
            .unwrap_or(crate::state::workspaces::WorkspaceOpenScan::Proceed);
            Message::Workspace(WorkspaceMsg::WorkspaceOpenScanned { op, path, scan })
        },
        |message| message,
    )
}

fn finish_workspace_open_scan(
    state: &mut AppState,
    op: u64,
    path: std::path::PathBuf,
    scan: crate::state::workspaces::WorkspaceOpenScan,
) -> Task<Message> {
    if op != state.workspace_op {
        return Task::none();
    }
    match scan {
        crate::state::workspaces::WorkspaceOpenScan::WorkspaceFolders(folders) => {
            ask_bru_migration(state, folders, BruOpenAction::WorkspaceFolder(path));
            Task::none()
        }
        crate::state::workspaces::WorkspaceOpenScan::CollectionFolder(summary) => {
            ask_bru_migration(state, vec![summary], BruOpenAction::CollectionFolder(path));
            Task::none()
        }
        crate::state::workspaces::WorkspaceOpenScan::Proceed => {
            open_workspace_folder_now(state, path)
        }
    }
}

/// Opens a workspace folder the user picked (Bruno's Open workspace):
/// a Bruno workspace by its `workspace.yml`, or a legacy native one by
/// its manifest. The folder is registered (Bruno's recents) and switched
/// to; registering the same folder again just switches. The manifest and
/// ownership checks run off the UI thread.
fn open_workspace_folder_now(state: &mut AppState, path: std::path::PathBuf) -> Task<Message> {
    let op = begin_op(state);
    let workspaces = workspace_snapshot(state);
    let data_dir = state.data_dir.clone();
    let prepare_path = path.clone();
    Task::perform(
        async move {
            let prepare = tokio::task::spawn_blocking(move || {
                use crate::state::workspaces::WorkspaceFolderPrepare as Prepare;
                let folder_name = prepare_path.file_name().map_or_else(
                    || "Workspace".to_owned(),
                    |n| n.to_string_lossy().into_owned(),
                );
                if nyawit_store::bruno_workspace::is_workspace(&prepare_path) {
                    match nyawit_store::bruno_workspace::read_manifest(&prepare_path) {
                        Ok(manifest) => {
                            for entry in &manifest.collections {
                                if let Some(owner) = find_other_workspace_owner(
                                    &workspaces,
                                    &data_dir,
                                    &prepare_path,
                                    &entry.path,
                                ) {
                                    let label = if entry.name.trim().is_empty() {
                                        entry.path.display().to_string()
                                    } else {
                                        entry.name.clone()
                                    };
                                    return Prepare::Refused(format!(
                                        "Couldn't open workspace: collection '{label}' is already in workspace '{}'.",
                                        owner.name
                                    ));
                                }
                            }
                            Prepare::Ready(manifest.name)
                        }
                        Err(_) => Prepare::Ready(folder_name),
                    }
                } else if nyawit_store::legacy_workspace::is_legacy_workspace(&prepare_path) {
                    Prepare::Ready(folder_name)
                } else if nyawit_store::collection_folder::is_legacy_bru_folder(&prepare_path) {
                    Prepare::Refused(format!(
                        "{} holds .bru files but no bruno.json, so it isn't a Bruno collection folder either. Import > Open project folder can import it as a copy.",
                        prepare_path.display()
                    ))
                } else {
                    Prepare::Refused(format!(
                        "{} isn't a workspace folder (no workspace.yml).",
                        prepare_path.display()
                    ))
                }
            })
            .await
            .unwrap_or_else(|_| {
                crate::state::workspaces::WorkspaceFolderPrepare::Refused(
                    "Couldn't open the workspace.".to_owned(),
                )
            });
            Message::Workspace(WorkspaceMsg::WorkspaceFolderPrepared { op, path, prepare })
        },
        |message| message,
    )
}

fn finish_workspace_folder_prepare(
    state: &mut AppState,
    op: u64,
    path: std::path::PathBuf,
    prepare: crate::state::workspaces::WorkspaceFolderPrepare,
) -> Task<Message> {
    if op != state.workspace_op {
        return Task::none();
    }
    let name = match prepare {
        crate::state::workspaces::WorkspaceFolderPrepare::Ready(name) => name,
        crate::state::workspaces::WorkspaceFolderPrepare::Refused(message) => {
            state.status_message = Some(message);
            return Task::none();
        }
    };
    match state.workspaces.register_external(&name, &path) {
        // The `.bru` question was already asked (and answered) before
        // this point, so switch directly: `switch` would ask again
        // about the same folders and the opening would never land.
        Ok(info) if info.id == state.workspaces.active_id() && state.workspace_not_opened => {
            state.workspace_not_opened = false;
            state.boot_loading = true;
            crate::app::boot::boot_load_task(state)
        }
        Ok(info) => switch_now(state, &info.id),
        Err(e) => {
            state.status_message = Some(format!("Couldn't open the workspace: {e}"));
            Task::none()
        }
    }
}

/// Bruno's "Move into Workspace": an external collection folder moves
/// under the active Bruno workspace's `collections/`, is listed in its
/// manifest (keeping any origin it already has) and re-registered at the
/// new path. Tabs of the collection must be saved first — unlike
/// Bruno's Save All prompt, moving never discards edits silently.
pub(super) fn move_into_workspace(state: &mut AppState, collection_id: &str) -> Task<Message> {
    let abort = |state: &mut AppState, text: String| {
        state.status_message = Some(text);
        Task::none()
    };
    let Some(root) = state.folder_collections.get(collection_id).cloned() else {
        return abort(
            state,
            "That collection is not a folder collection.".to_owned(),
        );
    };
    if !nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir) {
        return abort(
            state,
            "Move into Workspace needs an active Bruno workspace.".to_owned(),
        );
    }
    if root.starts_with(&state.workspace_dir) {
        return abort(
            state,
            "That collection is already inside this workspace.".to_owned(),
        );
    }
    let dirty = state.tabs.tabs.iter().any(|tab| {
        tab.modified
            && tab
                .saved_as
                .as_ref()
                .is_some_and(|(collection, _)| collection == collection_id)
    });
    if dirty {
        return abort(
            state,
            "Save or discard the collection's open tabs first, then move it.".to_owned(),
        );
    }
    let name = state
        .collections
        .iter()
        .find(|c| c.id == collection_id)
        .map_or_else(
            || {
                root.file_name().map_or_else(
                    || "Collection".to_owned(),
                    |n| n.to_string_lossy().into_owned(),
                )
            },
            |c| c.name.clone(),
        );
    let target = state
        .workspace_dir
        .join("collections")
        .join(nyawit_formats::import::bruno::slug(&name));
    if target.exists() {
        return abort(
            state,
            format!("{} already exists in this workspace.", target.display()),
        );
    }
    if let Some(parent) = target.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        return abort(state, format!("Couldn't move the collection: {e}"));
    }
    // move_dir falls back to copy-verify-delete across
    // filesystems, where a plain rename fails with EXDEV.
    if let Err(e) = nyawit_store::collection_folder::move_dir(&root, &target) {
        return abort(state, format!("Couldn't move the collection: {e}"));
    }
    let remote = crate::services::vcs::remote_url(&target);
    let listed = nyawit_store::bruno_workspace::read_manifest(&state.workspace_dir).and_then(
        |mut manifest| {
            manifest
                .collections
                .push(nyawit_store::WorkspaceCollectionRef {
                    name: name.clone(),
                    path: target.clone(),
                    remote,
                });
            nyawit_store::bruno_workspace::write_manifest(&state.workspace_dir, &manifest)
        },
    );
    if let Err(e) = listed {
        let _ = nyawit_store::collection_folder::move_dir(&target, &root);
        return abort(
            state,
            format!("Couldn't list the collection in the workspace: {e}"),
        );
    }
    let _ = state.collection_folders.remove(&root);
    let task = reload_workspace(state);
    state.status_message = Some(format!("Moved '{name}' into the workspace."));
    task
}

fn folder_key(path: &std::path::Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = std::path::PathBuf::new();
    for component in resolved.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    let text = out.to_string_lossy().replace('\\', "/");
    let stripped = text.strip_prefix("//?/").unwrap_or(&text);
    if cfg!(windows) {
        stripped.to_ascii_lowercase()
    } else {
        stripped.to_owned()
    }
}

fn same_folder(a: &std::path::Path, b: &std::path::Path) -> bool {
    folder_key(a) == folder_key(b)
}

/// Finds another registered workspace (not `exclude_dir`, defaulting to
/// the active workspace) that already owns `collection_path` — either via
/// its `workspace.yml` manifest or its per-workspace opened collection
/// folder registry. A collection folder belongs to at most one workspace.
/// Finds another registered workspace (not `excluded`) that already owns
/// `collection_path` — either via its `workspace.yml` manifest or its
/// per-workspace opened collection folder registry. A collection folder
/// belongs to at most one workspace. Takes the workspace list up front so
/// it can run on a blocking thread.
fn find_other_workspace_owner(
    workspaces: &[(nyawit_store::WorkspaceInfo, std::path::PathBuf)],
    data_dir: &std::path::Path,
    excluded: &std::path::Path,
    collection_path: &std::path::Path,
) -> Option<nyawit_store::WorkspaceInfo> {
    let needle = folder_key(collection_path);
    for (ws, ws_dir) in workspaces {
        if same_folder(ws_dir, excluded) {
            continue;
        }
        if nyawit_store::bruno_workspace::is_workspace(ws_dir)
            && let Ok(manifest) = nyawit_store::bruno_workspace::read_manifest(ws_dir)
            && manifest
                .collections
                .iter()
                .any(|entry| folder_key(&entry.path) == needle)
        {
            return Some(ws.clone());
        }
        let reg_dir = crate::app::boot::collection_registry_dir(data_dir, ws_dir);
        if let Ok(Some(registry)) = nyawit_store::CollectionFolderRegistry::load_if_exists(&reg_dir)
            && registry
                .recent()
                .iter()
                .any(|folder| folder_key(&folder.path) == needle)
        {
            return Some(ws.clone());
        }
    }
    None
}

/// Opens a collection folder, asking about the legacy `.bru` format
/// first: it is not opened until the user agrees to migrate it. The
/// scan runs off the UI thread so a big folder never freezes the window.
fn open_collection_folder(state: &mut AppState, path: std::path::PathBuf) -> Task<Message> {
    if state.workspace_not_opened {
        state.status_message = Some(
            "Open or switch to a workspace first; the startup project was not opened.".to_owned(),
        );
        return Task::none();
    }
    begin_collection_open_scan(state, path, false)
}

fn open_collection_folder_now(state: &mut AppState, path: std::path::PathBuf) -> Task<Message> {
    begin_collection_open_scan(state, path, true)
}

fn begin_collection_open_scan(
    state: &mut AppState,
    path: std::path::PathBuf,
    after_migration: bool,
) -> Task<Message> {
    let op = begin_op(state);
    let workspaces = workspace_snapshot(state);
    let data_dir = state.data_dir.clone();
    let excluded = state.workspace_dir.clone();
    let scan_path = path.clone();
    let fallback = path.file_name().map_or_else(
        || "Collection".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    Task::perform(
        async move {
            let scan = tokio::task::spawn_blocking(move || {
                if let Some(summary) = bru_folder_summary(&scan_path) {
                    return crate::state::workspaces::CollectionOpenScan::NeedsMigration(vec![
                        summary,
                    ]);
                }
                let name = nyawit_store::collection_folder::collection_name(&scan_path);
                let owner =
                    find_other_workspace_owner(&workspaces, &data_dir, &excluded, &scan_path)
                        .map(|workspace| workspace.name);
                crate::state::workspaces::CollectionOpenScan::Ready {
                    name,
                    owner,
                    after_migration,
                }
            })
            .await
            .unwrap_or_else(|_| crate::state::workspaces::CollectionOpenScan::Ready {
                name: fallback,
                owner: None,
                after_migration,
            });
            Message::Workspace(WorkspaceMsg::CollectionOpenScanned { op, path, scan })
        },
        |message| message,
    )
}

fn finish_collection_open_scan(
    state: &mut AppState,
    op: u64,
    path: std::path::PathBuf,
    scan: crate::state::workspaces::CollectionOpenScan,
) -> Task<Message> {
    if op != state.workspace_op {
        return Task::none();
    }
    let (name, owner, after_migration) = match scan {
        crate::state::workspaces::CollectionOpenScan::NeedsMigration(folders) => {
            ask_bru_migration(state, folders, BruOpenAction::CollectionFolder(path));
            return Task::none();
        }
        crate::state::workspaces::CollectionOpenScan::Ready {
            name,
            owner,
            after_migration,
        } => (name, owner, after_migration),
    };
    state.chrome.open_menu = None;
    if let Some(owner) = owner {
        if !after_migration {
            state.status_message = Some(format!(
                "Collection '{name}' is already in workspace '{owner}'."
            ));
        }
        return Task::none();
    }
    let already_in_active_registry = state
        .collection_folders
        .recent()
        .iter()
        .any(|folder| same_folder(&folder.path, &path));
    if !already_in_active_registry
        && state
            .folder_collections
            .values()
            .any(|existing| same_folder(existing, &path))
    {
        if !after_migration {
            state.status_message =
                Some(format!("Collection '{name}' is already in this workspace."));
        }
        return Task::none();
    }
    match state.collection_folders.open(&path, &name) {
        Ok(_) => {
            if after_migration {
                // The just-finished migration already put its report
                // dialog and status up: load without clearing either.
                let dir = state.workspace_dir.clone();
                reload_from_files_now(state, dir)
            } else {
                let task = reload_workspace(state);
                state.status_message = Some(format!("Opened collection folder '{name}'."));
                task
            }
        }
        Err(nyawit_store::CollectionRegistryError::NotCollectionFolder(_)) => {
            if !after_migration {
                state.status_message = Some(format!(
                    "{} isn't a collection folder (no bruno.json or opencollection.yml).",
                    path.display()
                ));
            }
            Task::none()
        }
        Err(e) => {
            state.status_message = Some(format!("Couldn't open the collection folder: {e}"));
            Task::none()
        }
    }
}

/// Converts the active workspace-native collection into a Bruno-style
/// folder under `parent`: writes the folder, registers it, removes the
/// workspace copy, and reloads (which re-reads it from the folder under
/// its stable folder id). Refuses an occupied target folder outright —
/// conversion never overwrites anything.
fn convert_active_collection(state: &mut AppState, parent: std::path::PathBuf) -> Task<Message> {
    let tab_collection = state
        .tabs
        .active_tab()
        .saved_as
        .as_ref()
        .map(|(id, _)| id.clone());
    let Some(collection) = state
        .collections
        .iter()
        .filter(|c| !state.folder_collections.contains_key(&c.id))
        .find(|c| tab_collection.as_deref() == Some(c.id.as_str()))
        .or_else(|| {
            state
                .collections
                .iter()
                .find(|c| !state.folder_collections.contains_key(&c.id))
        })
        .cloned()
    else {
        state.status_message = Some(
            "No workspace collection to convert (folder collections are already folders)."
                .to_owned(),
        );
        return Task::none();
    };
    let root = parent.join(nyawit_formats::import::bruno::slug(&collection.name));
    if root.exists() {
        state.status_message = Some(format!(
            "{} already exists; conversion never overwrites a folder.",
            root.display()
        ));
        return Task::none();
    }
    // Land everything first, so the folder is written from the same
    // state the workspace files hold.
    crate::app::session::save_before_exit(state);
    if let Err(e) = nyawit_store::collection_folder::create(&root, &collection.name) {
        state.status_message = Some(format!("Couldn't create the collection folder: {e}"));
        return Task::none();
    }
    let groups = crate::app::boot::groups_of(&state.groups, &collection.id);
    let requests = state
        .requests
        .get(&collection.id)
        .cloned()
        .unwrap_or_default();
    if let Err(e) = nyawit_store::collection_folder::write(
        &root,
        &collection,
        &groups,
        &requests,
        None,
        nyawit_formats::import::ExportOptions {
            include_secrets: true,
        },
    ) {
        state.status_message = Some(format!("Couldn't write the collection folder: {e}"));
        return Task::none();
    }
    if let Err(e) = state.collection_folders.open(&root, &collection.name) {
        state.status_message = Some(format!("Folder written, but registering it failed: {e}"));
        return Task::none();
    }
    let group_ids: std::collections::HashSet<String> =
        groups.iter().map(|g| g.id.clone()).collect();
    state.collections.retain(|c| c.id != collection.id);
    state.groups.retain(|g| !group_ids.contains(&g.id));
    state.requests.remove(&collection.id);
    // The native sync now deletes the workspace copy; the folder holds
    // the only one. Reloading re-reads it under its stable folder id.
    crate::app::boot::persist_workspace_folders(state);
    let task = reload_workspace(state);
    state.status_message = Some(format!(
        "Converted '{}' to a collection folder at {}.",
        collection.name,
        root.display()
    ));
    task
}

/// Reloads the active workspace from its files after they changed under
/// the app (conflict resolution, history restore, pull).
pub(super) fn reload_workspace(state: &mut AppState) -> Task<Message> {
    let dir = state.workspace_dir.clone();
    reload_from_files(state, dir)
}

/// Reloads `dir`'s workspace into `state`, asking about legacy
/// `.bru` folders an external change brought in first: they are not
/// loaded until the user agrees to migrate them.
pub(super) fn reload_from_files(state: &mut AppState, dir: std::path::PathBuf) -> Task<Message> {
    match &state.bru_migration_dialog {
        Some(BruMigrationDialog::Ask { .. } | BruMigrationDialog::Progress { .. }) => {
            return Task::none();
        }
        Some(_) => {
            state.bru_migration_dialog = None;
            state.bru_migration_detail_open = false;
        }
        None => {}
    }
    if state.workspace_not_opened {
        return Task::none();
    }
    begin_reload_scan(state, dir, crate::state::workspaces::ReloadOrigin::Full)
}

/// Reloads `dir`'s workspace into `state` from an already checked path
/// (after a migration just removed the legacy `.bru` files). Flushing
/// and releasing the current store and data lock happens before the
/// blocking load, because this window's own lock would otherwise make
/// the fresh open read-only.
fn reload_from_files_now(state: &mut AppState, dir: std::path::PathBuf) -> Task<Message> {
    let op = begin_op(state);
    begin_reload_load(state, op, dir, crate::state::workspaces::ReloadOrigin::Full)
}

/// Splits a conflicted file's path into its collection repository
/// (when it sits in one) and the path inside that repository. Folder
/// collections prefix their absolute folder path; workspace-native ones
/// sit under `collections/<dir>/` inside the workspace.
fn split_collection_path(
    workspace: &std::path::Path,
    folder_collections: &std::collections::HashMap<String, std::path::PathBuf>,
    path: &str,
) -> (std::path::PathBuf, String) {
    for root in folder_collections.values() {
        let prefix = root.to_string_lossy().replace('\\', "/");
        if let Some(rest) = path.strip_prefix(&format!("{prefix}/")) {
            // The folder is its own repository only when it has one; a
            // folder inside a Git-initialized workspace is tracked by
            // the workspace's repository, at the workspace-relative path.
            if root.join(".git").exists() {
                return (root.clone(), rest.to_owned());
            }
            if workspace.join(".git").exists()
                && let Ok(relative) = root.strip_prefix(workspace)
            {
                let rel = format!("{}/{rest}", relative.to_string_lossy().replace('\\', "/"));
                return (workspace.to_path_buf(), rel);
            }
            return (root.clone(), rest.to_owned());
        }
    }
    let mut parts = path.splitn(3, '/');
    if parts.next() == Some("collections")
        && let (Some(dir), Some(rest)) = (parts.next(), parts.next())
    {
        let repo = workspace.join("collections").join(dir);
        if repo.join(".git").exists() {
            return (repo, rest.to_owned());
        }
        // No repository of its own yet: a legacy workspace-root
        // repository, when there is one, still holds this file.
    }
    (workspace.to_path_buf(), path.to_owned())
}

/// Every conflicted file in the workspace root (legacy) and in each
/// collection's own repository, paths prefixed with the collection folder
/// so the resolver can find its way back.
fn collect_conflicts(
    state: &AppState,
) -> Result<Vec<crate::services::vcs::ConflictedFile>, String> {
    let mut out =
        crate::services::vcs::conflicts(&state.workspace_dir).map_err(|e| e.to_string())?;
    // Collection folders are repositories of their own, wherever they
    // live; their conflicts prefix the folder's absolute path.
    let mut roots: Vec<&std::path::PathBuf> = state.folder_collections.values().collect();
    roots.sort();
    roots.dedup();
    for root in roots {
        if !root.join(".git").exists() {
            continue;
        }
        let prefix = root.to_string_lossy().replace('\\', "/");
        for mut file in crate::services::vcs::conflicts(root).map_err(|e| e.to_string())? {
            file.path = format!("{prefix}/{}", file.path);
            out.push(file);
        }
    }
    Ok(out)
}

/// Opens the conflict resolver, or says there is nothing to resolve.
fn open_conflicts(state: &mut AppState) {
    state.chrome.open_menu = None;
    crate::app::boot::persist_workspace_folders(state);
    match collect_conflicts(state) {
        Ok(files) if files.is_empty() => {
            state.status_message =
                Some(crate::i18n::tr("No merge conflicts in the workspace files.").to_owned());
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

fn resolve_conflict(state: &mut AppState, choice: ConflictChoice) -> Task<Message> {
    if !may_manage(state) {
        return Task::none();
    }
    let Some(CollabDialog::Conflicts {
        files, selected, ..
    }) = &state.collab_dialog
    else {
        return Task::none();
    };
    let Some(path) = files.get(*selected).map(|f| f.path.clone()) else {
        return Task::none();
    };
    let resolution = match choice {
        ConflictChoice::Ours => crate::services::vcs::Resolution::Ours,
        ConflictChoice::Theirs => crate::services::vcs::Resolution::Theirs,
        ConflictChoice::Both => crate::services::vcs::Resolution::Both,
    };
    let (dir, rel) = split_collection_path(&state.workspace_dir, &state.folder_collections, &path);
    match crate::services::vcs::resolve_conflict(&dir, &rel, &resolution) {
        Ok(_) if collect_conflicts(state).map_or(true, |f| f.is_empty()) => {
            state.collab_dialog = None;
            let task = reload_workspace(state);
            state.status_message = Some(format!(
                "Resolved {path}. All conflicts are resolved — commit to finish the merge."
            ));
            task
        }
        Ok(_) => {
            let remaining = collect_conflicts(state).unwrap_or_default();
            let left = remaining.len();
            state.collab_dialog = Some(CollabDialog::Conflicts {
                files: remaining,
                selected: 0,
                error: None,
            });
            state.status_message = Some(format!("Resolved {path}; {left} conflict(s) left."));
            Task::none()
        }
        Err(e) => {
            if let Some(CollabDialog::Conflicts { error, .. }) = &mut state.collab_dialog {
                *error = Some(e.to_string());
            }
            Task::none()
        }
    }
}

/// Opens one saved request's Git history: the commits that touched its
/// YAML file in the workspace repository.
fn open_request_history(state: &mut AppState, request_id: &str) {
    state.chrome.open_menu = None;
    state.sidebar.context_menu = None;
    crate::app::boot::persist_workspace_folders(state);
    let request = state
        .requests
        .values()
        .flatten()
        .find(|r| r.id == request_id)
        .cloned();
    let request_name = request
        .as_ref()
        .map_or_else(|| "Request".to_owned(), |r| r.name.clone());
    // A folder collection's request file lives in its Bruno folder, not
    // in the workspace: its path is the folder-prefixed OpenCollection
    // path `split_collection_path` understands.
    if let Some(request) = &request
        && let Some(root) = state.folder_collections.get(&request.collection_id)
    {
        let mut segments: Vec<String> = Vec::new();
        let mut group_id = request.group_id.clone();
        while let Some(id) = group_id {
            let Some(group) = state.groups.iter().find(|g| g.id == id) else {
                break;
            };
            // Folder names are preserved on disk as-is; only the
            // request file name is slugified.
            segments.push(group.name.clone());
            group_id = (!group.parent_is_collection).then(|| group.parent_id.clone());
        }
        segments.reverse();
        segments.push(format!(
            "{}.yml",
            nyawit_formats::import::bruno::slug(&request.name)
        ));
        let rel = segments.join("/");
        let path = format!("{}/{}", root.to_string_lossy().replace('\\', "/"), rel);
        let (repo_dir, rel_path) =
            split_collection_path(&state.workspace_dir, &state.folder_collections, &path);
        // A collection tracked by the workspace (parent) repository
        // has history in that repository, under its relative path:
        // it is not "not a repo".
        let (repo_dir, rel_path) = match crate::services::vcs::repo_context(&repo_dir) {
            crate::services::vcs::RepoContext::TrackedByParent { root, .. } => {
                let prefix = repo_dir
                    .strip_prefix(&root)
                    .map_or_default(|p| p.to_string_lossy().replace('\\', "/"));
                let rel = if prefix.is_empty() {
                    rel_path
                } else {
                    format!("{prefix}/{rel_path}")
                };
                (root, rel)
            }
            _ => (repo_dir, rel_path),
        };
        // Not a repository: file_log would only log the failure and
        // hand back an empty list, so the dialog looked like a dead
        // click. Say so in the dialog and the status line instead.
        let not_a_repo = !repo_dir.join(".git").exists();
        let error = not_a_repo.then(|| {
            format!(
                "{} is not a Git repository yet — use Connect to Git in the collection menu to start tracking history.",
                repo_dir.display()
            )
        });
        if let Some(error) = &error {
            state.status_message = Some(error.clone());
        }
        let commits = if not_a_repo {
            Vec::new()
        } else {
            crate::services::vcs::file_log(&repo_dir, &rel_path, 50)
        };
        let (selected, preview) = match commits.first() {
            Some(commit) => (
                Some(0),
                crate::services::vcs::file_at_commit(&repo_dir, &commit.id, &rel_path)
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
            error,
        });
        return;
    }
    state.status_message = Some(if request.is_none() {
        "Git History: that request is no longer in the tree.".to_owned()
    } else {
        "This request has no workspace file yet; save it first.".to_owned()
    });
}

/// Reads the open request's per-line blame off the UI thread and sends the
/// lines back as [`WorkspaceMsg::RequestBlameLoaded`].
fn load_request_blame(state: &mut AppState) -> Task<Message> {
    let Some(CollabDialog::RequestHistory { path, .. }) = &state.collab_dialog else {
        return Task::none();
    };
    let (dir, path) = split_collection_path(&state.workspace_dir, &state.folder_collections, path);
    let path_for_msg = state
        .collab_dialog
        .as_ref()
        .map_or_else(String::new, |d| match d {
            CollabDialog::RequestHistory { path, .. } => path.clone(),
            CollabDialog::Conflicts { .. } => String::new(),
        });
    Task::perform(
        async move {
            match tokio::task::spawn_blocking(move || crate::services::vcs::blame_file(&dir, &path))
                .await
            {
                Ok(Ok(lines)) => Ok(lines),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(format!("Could not load blame: {e}")),
            }
        },
        move |result| {
            Message::Workspace(WorkspaceMsg::RequestBlameLoaded {
                path: path_for_msg.clone(),
                result,
            })
        },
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
    let (repo_dir, rel_path) =
        split_collection_path(&state.workspace_dir, &state.folder_collections, path);
    *preview = crate::services::vcs::file_at_commit(&repo_dir, &commit.id, &rel_path)
        .ok()
        .flatten();
}

fn restore_history(state: &mut AppState) -> Task<Message> {
    if !may_manage(state) {
        return Task::none();
    }
    let Some(CollabDialog::RequestHistory {
        request_name,
        path,
        commits,
        selected,
        ..
    }) = &state.collab_dialog
    else {
        return Task::none();
    };
    let Some(commit) = selected.and_then(|i| commits.get(i)) else {
        return Task::none();
    };
    let (request_name, path, commit_id) = (request_name.clone(), path.clone(), commit.id.clone());
    let (repo_dir, rel_path) =
        split_collection_path(&state.workspace_dir, &state.folder_collections, &path);
    match crate::services::vcs::restore_file(&repo_dir, &commit_id, &rel_path) {
        Ok(_) => {
            state.collab_dialog = None;
            let task = reload_workspace(state);
            state.status_message = Some(format!(
                "'{request_name}' restored from {}. Review and commit to keep it.",
                &commit_id[..commit_id.len().min(8)]
            ));
            task
        }
        Err(e) => {
            if let Some(CollabDialog::RequestHistory { error, .. }) = &mut state.collab_dialog {
                *error = Some(e.to_string());
            }
            Task::none()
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
        // A Bruno workspace holds collections as folders, not store
        // rows: the new collection is on disk under `collections/` and
        // listed in the workspace manifest, which is what a reload
        // reads back.
        let folder = state
            .folder_collections
            .get(&state.collections[0].id)
            .expect("the new collection is a folder collection")
            .clone();
        assert!(folder.starts_with(state.workspace_dir.join("collections")));
        assert_eq!(
            nyawit_store::collection_folder::read(&folder)
                .unwrap()
                .collections
                .len(),
            1,
            "saved in the Work workspace"
        );
        let manifest = nyawit_store::bruno_workspace::read_manifest(&state.workspace_dir).unwrap();
        assert_eq!(manifest.collections.len(), 1);
        assert_eq!(manifest.collections[0].path, folder);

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

        // The workspace folder is a Bruno workspace and committable as
        // it stands: the `workspace.yml` manifest and the collection
        // folder's OpenCollection YAML, with no native files mixed in.
        assert!(state.workspace_dir.join("workspace.yml").exists());
        assert!(!state.workspace_dir.join("workspace.nyawit.yaml").exists());
        assert!(
            state
                .workspace_dir
                .join("collections/new-collection/opencollection.yml")
                .exists()
        );

        // The active workspace is persisted for the next launch.
        drop(state);
        let state = crate::app::boot::load(dir.path().to_path_buf());
        assert_eq!(state.workspaces.active().name, "Work");
        assert_eq!(state.collections.len(), 1);
    }

    #[test]
    fn switching_to_a_workspace_whose_folder_is_gone_is_refused() {
        let dir = TempDir::new("workspaces-missing-folder");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        create(&mut state, "Work");
        assert_eq!(state.workspaces.active().name, "Work");
        let work_dir = state.workspace_dir.clone();
        let work_id = state.workspaces.active_id().to_owned();
        send(&mut state, WorkspaceMsg::Switch("default".into()));
        assert_eq!(state.workspaces.active().name, "Default");

        std::fs::remove_dir_all(&work_dir).unwrap();
        send(&mut state, WorkspaceMsg::Switch(work_id));
        assert_eq!(
            state.workspaces.active().name,
            "Default",
            "the switch is refused, staying in the current workspace"
        );
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.contains("no longer exists")),
            "status explains: {:?}",
            state.status_message
        );
        assert!(!work_dir.exists(), "the folder is not recreated silently");
    }

    #[test]
    fn workspace_git_init_and_commit() {
        let dir = TempDir::new("workspaces-git");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        create(&mut state, "Team");
        let _ = crate::app::update::update(&mut state, Message::Sidebar(SidebarMsg::NewCollection));
        send(&mut state, WorkspaceMsg::GitInit);
        let collection = state.collections[0].clone();
        let dir = state
            .folder_collections
            .get(&collection.id)
            .expect("the new collection is a folder collection")
            .clone();
        assert!(
            dir.join(".git").is_dir(),
            "the collection folder is the repository"
        );
        send(&mut state, WorkspaceMsg::GitCommit);
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.contains("Committed"), "{status}");
        let repo = crate::services::vcs::status(&dir).unwrap();
        assert!(
            repo.changes
                .iter()
                .all(|change| !change.path.ends_with("nyawit.db")),
            "local state never enters git: {:?}",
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
            default_dir.join("workspaces.yml").exists(),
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
        // The template's requests live in folders, which load lazily:
        // hydrate the collection to count them all.
        let template_id = state.collections[0].id.clone();
        crate::app::lazy::ensure_collection(&mut state, &template_id);
        let requests: usize = state.requests.values().map(Vec::len).sum();
        assert_eq!(requests, 5);
        // The seeded global scope plus the template's two environments
        // (now workspace globals). The collection carries no variables
        // of its own, so no collection-variables environment surfaces —
        // the importer only synthesizes one when there are variables.
        let mut env_names: Vec<&str> = state.environments.iter().map(|e| e.name.as_str()).collect();
        env_names.sort_unstable();
        assert_eq!(env_names, ["Global", "Local", "Staging"]);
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
        crate::app::boot::persist_workspace_folders(&mut state);
        // A teammate's merge left markers in the collection file.
        let collections_dir = state.workspace_dir.join("collections");
        let file = std::fs::read_dir(&collections_dir)
            .unwrap()
            .flatten()
            .next()
            .unwrap()
            .path()
            .join("opencollection.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        // Markers sit at column 0, as git writes them; the name they
        // fight over is indented under `info:` in opencollection.yml.
        let conflicted = text.replace(
            "  name:",
            "<<<<<<< HEAD\n  name: Ours #\n=======\n  name: Theirs #\n>>>>>>> feature\n  name:",
        );
        assert!(conflicted.contains("<<<<<<<"), "{text}");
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
        // The request whose collection the git actions above acted on:
        // the active tab's collection, else the first collection.
        let owner = state
            .tabs
            .active_tab()
            .saved_as
            .as_ref()
            .map(|(id, _)| id.clone())
            .filter(|id| state.collections.iter().any(|c| &c.id == id))
            .or_else(|| state.collections.first().map(|c| c.id.clone()))
            .expect("a collection exists");
        crate::app::lazy::ensure_collection(&mut state, &owner);
        let request_id = state.requests[&owner]
            .first()
            .expect("the collection has a request")
            .id
            .clone();
        send(
            &mut state,
            WorkspaceMsg::RequestHistoryOpened(request_id.clone()),
        );
        let commits = match &state.collab_dialog {
            Some(CollabDialog::RequestHistory {
                commits, preview, ..
            }) => {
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

    #[test]
    fn opened_collection_folders_stay_scoped_to_their_workspace_and_cannot_duplicate() {
        let dir = TempDir::new("workspaces-collection-isolation");
        let data_dir = dir.path().join("data");
        let external = dir.path().join("external").join("servertest");
        nyawit_store::collection_folder::create(&external, "Servertest").unwrap();

        let mut state = crate::app::boot::load(data_dir.clone());
        create(&mut state, "WorkspaceA");
        let ws_a_id = state.workspaces.active_id().to_owned();

        // Open the external collection in WorkspaceA.
        send(
            &mut state,
            WorkspaceMsg::CollectionFolderPicked(Some(external.clone())),
        );
        assert!(
            state.collections.iter().any(|c| c.name == "Servertest"),
            "Servertest opened in WorkspaceA"
        );
        assert_eq!(state.collection_folders.recent().len(), 1);

        // Creating a template workspace (WorkspaceB) must NOT inherit WorkspaceA's
        // external collection, nor leak its own template collection back into WorkspaceA.
        send(&mut state, WorkspaceMsg::CreateOpened);
        send(
            &mut state,
            WorkspaceMsg::CreateTemplateSelected("rest-crud".into()),
        );
        send(
            &mut state,
            WorkspaceMsg::CreateNameChanged("WorkspaceB".into()),
        );
        send(&mut state, WorkspaceMsg::CreateConfirmed);
        assert_eq!(state.workspaces.active().name, "WorkspaceB");
        assert!(
            state.collections.iter().all(|c| c.name != "Servertest"),
            "WorkspaceB must not see WorkspaceA's collection: {:?}",
            state.collections
        );
        assert!(
            state.collection_folders.recent().is_empty(),
            "WorkspaceB's opened-folder registry starts empty"
        );

        // Trying to open the same external folder in WorkspaceB is refused.
        send(
            &mut state,
            WorkspaceMsg::CollectionFolderPicked(Some(external.clone())),
        );
        assert!(
            state.collections.iter().all(|c| c.name != "Servertest"),
            "Servertest must remain absent in WorkspaceB"
        );
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.contains("WorkspaceA")),
            "status explains which workspace owns it: {:?}",
            state.status_message
        );

        // Switching back to WorkspaceA must show Servertest and NOT WorkspaceB's template collection.
        send(&mut state, WorkspaceMsg::Switch(ws_a_id));
        assert!(
            state.collections.iter().any(|c| c.name == "Servertest"),
            "WorkspaceA still has Servertest"
        );
        assert!(
            state.collections.iter().all(|c| c.name != "Items API"),
            "WorkspaceB's template collection did not leak into WorkspaceA"
        );

        // Rebooting preserves WorkspaceA's collection without leaking into WorkspaceB.
        drop(state);
        let rebooted = crate::app::boot::load(data_dir);
        assert_eq!(rebooted.workspaces.active().name, "WorkspaceA");
        assert!(rebooted.collections.iter().any(|c| c.name == "Servertest"));
        assert!(rebooted.collections.iter().all(|c| c.name != "Items API"));
    }

    /// A legacy `.bru` collection folder on disk, as Bruno wrote it.
    fn write_bru_folder(root: &std::path::Path) {
        std::fs::create_dir_all(root.join("environments")).unwrap();
        std::fs::write(
            root.join("bruno.json"),
            r#"{"version":"1","name":"Legacy API","type":"collection"}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("environments/dev.bru"),
            "vars {\n  baseUrl: https://dev.example\n}\n",
        )
        .unwrap();
    }

    #[test]
    fn opening_a_bru_folder_asks_then_migrates_and_opens_on_agree() {
        let dir = TempDir::new("bru-open-agree");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        write_bru_folder(&legacy);

        send(
            &mut state,
            WorkspaceMsg::CollectionFolderPicked(Some(legacy.clone())),
        );
        // The dialog asks first: nothing opened, nothing changed, and
        // the ask itself is a modal dialog.
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask { folders, .. })
                if folders.len() == 1 && folders[0].bru_files == 2
        ));
        assert!(state.modal_open() && state.bru_migration_detail_open);
        assert!(state.collections.iter().all(|c| c.name != "Legacy API"));
        assert!(legacy.join("ping.bru").is_file());
        assert!(!legacy.join("opencollection.yml").exists());

        send(&mut state, WorkspaceMsg::BruMigrationAgreed);
        // Migrated, then opened as YAML.
        assert!(matches!(
            state.bru_migration_dialog,
            Some(BruMigrationDialog::Report { .. })
        ));
        assert!(state.collections.iter().any(|c| c.name == "Legacy API"));
        assert!(legacy.join("opencollection.yml").is_file());
        assert!(legacy.join("ping.yml").is_file());
        assert!(!legacy.join("ping.bru").exists());
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.contains("Migrated")),
            "{:?}",
            state.status_message
        );
        // Backup defaults on: the report names the backup folder and
        // the original .bru files are inside it.
        let Some(BruMigrationDialog::Report { report, .. }) = &state.bru_migration_dialog else {
            panic!("report expected");
        };
        assert_eq!(report.backups.len(), 1);
        assert!(report.backups[0].join("ping.bru").is_file());
        assert_eq!(report.folder_results.len(), 1);
        // The report is a dialog; the backup path lives there, not
        // in the status bar strip.
        assert!(state.bru_migration_detail_open && state.modal_open());
        assert!(
            !state
                .status_message
                .as_deref()
                .is_some_and(|m| m.contains("Backup of")),
            "{:?}",
            state.status_message
        );
        send(&mut state, WorkspaceMsg::BruMigrationDialogClosed);
        assert!(state.bru_migration_dialog.is_none());
        assert!(!state.bru_migration_detail_open);
    }

    #[test]
    fn declining_the_backup_migrates_without_keeping_one() {
        let dir = TempDir::new("bru-open-no-backup");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        write_bru_folder(&legacy);

        send(
            &mut state,
            WorkspaceMsg::CollectionFolderPicked(Some(legacy.clone())),
        );
        send(&mut state, WorkspaceMsg::BruMigrationBackupToggled(false));
        send(&mut state, WorkspaceMsg::BruMigrationAgreed);
        let Some(BruMigrationDialog::Report { report, .. }) = &state.bru_migration_dialog else {
            panic!("report expected");
        };
        assert!(report.backups.is_empty());
        assert!(!legacy.join(".nyawit").exists());
        assert!(legacy.join("ping.yml").is_file());
        assert!(!legacy.join("ping.bru").exists());
    }

    #[test]
    fn cancelling_bru_migration_does_not_open_or_touch_the_folder() {
        let dir = TempDir::new("bru-open-refuse");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        write_bru_folder(&legacy);
        let before = std::fs::read_to_string(legacy.join("ping.bru")).unwrap();

        send(
            &mut state,
            WorkspaceMsg::CollectionFolderPicked(Some(legacy.clone())),
        );
        send(&mut state, WorkspaceMsg::BruMigrationRefused);
        // The not-opened dialog explains, and the project
        // was not opened.
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Unsupported { .. })
        ));
        assert!(state.collections.iter().all(|c| c.name != "Legacy API"));
        // The folder is byte-for-byte untouched.
        assert_eq!(
            std::fs::read_to_string(legacy.join("ping.bru")).unwrap(),
            before
        );
        assert!(legacy.join("environments/dev.bru").is_file());
        assert!(!legacy.join("opencollection.yml").exists());
        assert!(!legacy.join("ping.yml").exists());

        send(&mut state, WorkspaceMsg::BruMigrationDialogClosed);
        assert!(state.bru_migration_dialog.is_none());
        assert!(state.collections.iter().all(|c| c.name != "Legacy API"));
    }

    #[test]
    fn cancelling_save_migration_keeps_bru_untouched_and_reasks_on_next_save() {
        let dir = TempDir::new("bru-save-cancel");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        write_bru_folder(&legacy);
        let before = std::fs::read_to_string(legacy.join("ping.bru")).unwrap();
        let shallow = nyawit_store::collection_folder::read_shallow(&legacy).unwrap();
        let imported = shallow.outcome.collections.into_iter().next().unwrap();
        let collection_id = imported.collection.id.clone();
        state
            .folder_collections
            .insert(collection_id.clone(), legacy.clone());
        state.collections.push(imported.collection);

        // A save does not migrate silently: it asks first.
        let result = crate::app::boot::write_folder_collection(&mut state, &collection_id);
        assert!(result.is_err());
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask { pending, .. })
                if matches!(pending, BruOpenAction::SaveCollection(id) if id == &collection_id)
        ));
        assert!(legacy.join("ping.bru").is_file());
        assert!(!legacy.join("ping.yml").exists());

        // Cancelling keeps edits unsaved, .bru untouched, and closes cleanly.
        send(&mut state, WorkspaceMsg::BruMigrationRefused);
        assert!(state.bru_migration_dialog.is_none());
        assert!(!state.bru_migration_detail_open);
        assert_eq!(
            std::fs::read_to_string(legacy.join("ping.bru")).unwrap(),
            before
        );
        assert!(!legacy.join("ping.yml").exists());

        // Next save asks again since migration is still required.
        assert!(crate::app::boot::write_folder_collection(&mut state, &collection_id).is_err());
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask { .. })
        ));
    }

    #[test]
    fn agreeing_at_save_migrates_then_the_edit_lands_in_yaml() {
        let dir = TempDir::new("bru-save-migrate");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        write_bru_folder(&legacy);
        let shallow = nyawit_store::collection_folder::read_shallow(&legacy).unwrap();
        let mut imported = shallow.outcome.collections.into_iter().next().unwrap();
        let collection_id = imported.collection.id.clone();
        state
            .folder_collections
            .insert(collection_id.clone(), legacy.clone());
        state.collections.push(imported.collection);
        state
            .requests
            .entry(collection_id.clone())
            .or_default()
            .append(&mut imported.requests);
        // An in-memory edit, as a tab save would stage it.
        {
            let bucket = state.requests.get_mut(&collection_id).unwrap();
            let request = bucket.iter_mut().find(|r| r.name == "Ping").unwrap();
            request.url = "https://x.io/ping-edited".to_owned();
        }

        assert!(crate::app::boot::write_folder_collection(&mut state, &collection_id).is_err());
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask { .. })
        ));
        send(&mut state, WorkspaceMsg::BruMigrationAgreed);
        // Migrated with progress, then the edit was saved into YAML.
        assert!(matches!(
            state.bru_migration_dialog,
            Some(BruMigrationDialog::Report { .. })
        ));
        assert!(!legacy.join("ping.bru").exists());
        let yaml = std::fs::read_to_string(legacy.join("ping.yml")).unwrap();
        assert!(yaml.contains("ping-edited"), "{yaml}");
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.contains("Migrated to YAML and saved")),
            "{:?}",
            state.status_message
        );
    }

    #[test]
    fn opening_a_yaml_folder_is_not_disturbed_by_the_bru_dialog() {
        let dir = TempDir::new("bru-open-yaml");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let yaml = dir.path().join("yaml-api");
        std::fs::create_dir_all(&yaml).unwrap();
        std::fs::write(
            yaml.join("opencollection.yml"),
            "opencollection: 1.0.0\ninfo:\n  name: YAML API\nbundled: false\n",
        )
        .unwrap();
        std::fs::write(
            yaml.join("ping.yml"),
            "info:\n  name: Ping\n  type: http\n  seq: 1\n\nhttp:\n  method: GET\n  url: https://x.io/ping\n",
        )
        .unwrap();

        send(
            &mut state,
            WorkspaceMsg::CollectionFolderPicked(Some(yaml.clone())),
        );
        assert!(state.bru_migration_dialog.is_none());
        assert!(state.collections.iter().any(|c| c.name == "YAML API"));
        assert!(yaml.join("ping.yml").is_file());
    }

    #[test]
    fn opening_a_workspace_holding_bru_asks_and_refusal_keeps_current() {
        let dir = TempDir::new("bru-open-workspace");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let workspace = dir.path().join("team-workspace");
        let legacy = workspace.join("collections/legacy");
        write_bru_folder(&legacy);
        nyawit_store::bruno_workspace::write_manifest(
            &workspace,
            &nyawit_store::WorkspaceManifest {
                name: "Team".to_owned(),
                collections: vec![nyawit_store::WorkspaceCollectionRef {
                    name: "Legacy API".to_owned(),
                    path: legacy.clone(),
                    remote: None,
                }],
                extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
                info_extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
            },
        )
        .unwrap();
        let active_before = state.workspaces.active_id().to_owned();

        send(
            &mut state,
            WorkspaceMsg::FolderPickedForOpen(Some(workspace.clone())),
        );
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask { .. })
        ));
        assert_eq!(state.workspaces.active_id(), active_before);

        send(&mut state, WorkspaceMsg::BruMigrationRefused);
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Unsupported { .. })
        ));
        assert_eq!(state.workspaces.active_id(), active_before);
        assert!(legacy.join("ping.bru").is_file());
        assert!(!legacy.join("opencollection.yml").exists());
        send(&mut state, WorkspaceMsg::BruMigrationDialogClosed);

        // Agreeing on a fresh open migrates and switches into it.
        send(
            &mut state,
            WorkspaceMsg::FolderPickedForOpen(Some(workspace.clone())),
        );
        send(&mut state, WorkspaceMsg::BruMigrationAgreed);
        assert!(matches!(
            state.bru_migration_dialog,
            Some(BruMigrationDialog::Report { .. })
        ));
        assert_eq!(state.workspaces.active().name, "Team");
        assert!(state.collections.iter().any(|c| c.name == "Legacy API"));
        assert!(legacy.join("ping.yml").is_file());
        assert!(!legacy.join("ping.bru").exists());
    }

    #[test]
    fn opening_a_workspace_requires_migration_or_cancel() {
        let dir = TempDir::new("bru-open-workspace-migrate");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let workspace = dir.path().join("team-workspace");
        let legacy = workspace.join("collections/legacy");
        write_bru_folder(&legacy);
        nyawit_store::bruno_workspace::write_manifest(
            &workspace,
            &nyawit_store::WorkspaceManifest {
                name: "Team".to_owned(),
                collections: vec![nyawit_store::WorkspaceCollectionRef {
                    name: "Legacy API".to_owned(),
                    path: legacy.clone(),
                    remote: None,
                }],
                extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
                info_extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
            },
        )
        .unwrap();

        send(
            &mut state,
            WorkspaceMsg::FolderPickedForOpen(Some(workspace.clone())),
        );
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask { .. })
        ));
        send(&mut state, WorkspaceMsg::BruMigrationAgreed);
        assert!(matches!(
            state.bru_migration_dialog,
            Some(BruMigrationDialog::Report { .. })
        ));
        // The result report is a dialog, not a banner — also after
        // the switch that used to clear the detail flag.
        assert!(
            state.bru_migration_detail_open && state.modal_open(),
            "migration report must show as a dialog"
        );
        assert_eq!(state.workspaces.active().name, "Team");
        assert!(state.collections.iter().any(|c| c.name == "Legacy API"));
        assert!(legacy.join("ping.yml").is_file());
        assert!(!legacy.join("ping.bru").exists());
    }

    #[test]
    fn boot_dialog_migrates_and_loads_the_project() {
        let dir = TempDir::new("bru-boot-migrate");
        // The startup workspace holds the .bru collection under
        // collections/ but its manifest does not list it yet.
        let legacy = dir.path().join("data/collections/legacy");
        write_bru_folder(&legacy);
        nyawit_store::bruno_workspace::write_manifest(
            &dir.path().join("data"),
            &nyawit_store::WorkspaceManifest {
                name: "Default".to_owned(),
                collections: Vec::new(),
                extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
                info_extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
            },
        )
        .unwrap();
        let mut state = crate::app::boot::load(dir.path().join("data"));
        // The startup state init() leaves behind: placeholder up, load
        // waiting on the dialog's answer.
        state.boot_loading = true;
        state.workspace_not_opened = true;
        state.bru_migration_dialog = Some(BruMigrationDialog::Ask {
            folders: vec![bru_folder_summary(&legacy).unwrap()],
            pending: BruOpenAction::Boot,
            backup: true,
        });

        send(&mut state, WorkspaceMsg::BruMigrationAgreed);
        assert!(matches!(
            state.bru_migration_dialog,
            Some(BruMigrationDialog::Report { .. })
        ));
        assert!(!state.boot_loading);
        assert!(!state.workspace_not_opened);
        assert!(state.collections.iter().any(|c| c.name == "Legacy API"));
        assert!(legacy.join("ping.yml").is_file());
        assert!(!legacy.join("ping.bru").exists());
    }

    #[test]
    fn switching_to_a_bru_workspace_cancel_closes_cleanly_and_migrate_opens_yaml() {
        let dir = TempDir::new("bru-switch-migrate");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        // A second workspace whose collections/ holds a .bru folder.
        create(&mut state, "Team");
        let team_id = state.workspaces.active_id().to_owned();
        let legacy = state.workspace_dir.join("collections/legacy");
        write_bru_folder(&legacy);
        send(&mut state, WorkspaceMsg::Switch("default".into()));
        assert_eq!(state.workspaces.active().name, "Default");

        send(&mut state, WorkspaceMsg::Switch(team_id.clone()));
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask { .. })
        ));
        assert!(
            state.bru_migration_detail_open && state.modal_open(),
            "switching to a .bru workspace must show the migration dialog"
        );
        assert_eq!(state.workspaces.active().name, "Default");
        // Cancel closes the dialog cleanly without a second Unsupported modal.
        send(&mut state, WorkspaceMsg::BruMigrationRefused);
        assert!(state.bru_migration_dialog.is_none());
        assert!(!state.bru_migration_detail_open);
        assert_eq!(state.workspaces.active().name, "Default");
        assert!(legacy.join("ping.bru").is_file());

        // Switching again and agreeing migrates to YAML and switches in.
        send(&mut state, WorkspaceMsg::Switch(team_id));
        send(&mut state, WorkspaceMsg::BruMigrationAgreed);
        assert!(matches!(
            state.bru_migration_dialog,
            Some(BruMigrationDialog::Report { .. })
        ));
        // The result report is a dialog, not a banner — also after
        // the switch that used to clear the detail flag.
        assert!(
            state.bru_migration_detail_open && state.modal_open(),
            "migration report must show as a dialog"
        );
        assert_eq!(state.workspaces.active().name, "Team");
        assert!(state.collections.iter().any(|c| c.name == "Legacy API"));
        assert!(legacy.join("ping.yml").is_file());
        assert!(!legacy.join("ping.bru").exists());
    }

    #[test]
    fn switching_elsewhere_drops_a_pending_bru_switch_prompt() {
        let dir = TempDir::new("bru-switch-prompt-dropped");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        create(&mut state, "Team");
        let team_id = state.workspaces.active_id().to_owned();
        let legacy = state.workspace_dir.join("collections/legacy");
        write_bru_folder(&legacy);
        send(&mut state, WorkspaceMsg::Switch("default".into()));
        create(&mut state, "Clean");
        let clean_id = state.workspaces.active_id().to_owned();
        send(&mut state, WorkspaceMsg::Switch("default".into()));

        // Asking about Team, then minimizing the dialog detail leaves
        // the pending ask behind; switching to Clean instead must drop
        // that prompt, not carry it into Clean.
        send(&mut state, WorkspaceMsg::Switch(team_id));
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask {
                pending: BruOpenAction::SwitchWorkspace(_),
                ..
            })
        ));
        send(&mut state, WorkspaceMsg::BruMigrationDetailClosed);
        assert!(state.bru_migration_dialog.is_some());
        send(&mut state, WorkspaceMsg::Switch(clean_id));
        assert_eq!(state.workspaces.active().name, "Clean");
        assert!(
            state.bru_migration_dialog.is_none(),
            "the .bru prompt must not leak into the clean workspace"
        );
        assert!(!state.bru_migration_detail_open);
        // A stale Dismiss answer afterwards switches nowhere.
        send(&mut state, WorkspaceMsg::BruMigrationRefused);
        assert_eq!(state.workspaces.active().name, "Clean");
        assert!(legacy.join("ping.bru").is_file());
        assert!(!legacy.join("ping.yml").exists());

        // The same for a prompt pending in the workspace left behind
        // (boot/reload ask): switching away drops it too.
        state.bru_migration_dialog = Some(BruMigrationDialog::Ask {
            folders: vec![bru_folder_summary(&legacy).unwrap()],
            pending: BruOpenAction::Reload,
            backup: true,
        });
        send(&mut state, WorkspaceMsg::Switch("default".into()));
        assert_eq!(state.workspaces.active().name, "Default");
        assert!(state.bru_migration_dialog.is_none());
    }

    #[test]
    fn a_running_bru_migration_blocks_switching_until_it_finishes() {
        let dir = TempDir::new("bru-migration-progress-detached");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        create(&mut state, "Team");
        let team_id = state.workspaces.active_id().to_owned();
        let legacy = state.workspace_dir.join("collections/legacy");
        write_bru_folder(&legacy);
        send(&mut state, WorkspaceMsg::Switch("default".into()));
        create(&mut state, "Clean");
        let clean_id = state.workspaces.active_id().to_owned();
        send(&mut state, WorkspaceMsg::Switch("default".into()));

        // A background migration whose opening was switching to Team.
        state.bru_migration_dialog = Some(BruMigrationDialog::Progress {
            folders: vec![bru_folder_summary(&legacy).unwrap()],
            pending: BruOpenAction::SwitchWorkspace(team_id.clone()),
            folder_index: 0,
            stage: nyawit_store::collection_folder::BruMigrationStage::Scanning,
            done: 0,
            total: 2,
            current: String::new(),
            log: Vec::new(),
        });
        // Switching to the .bru workspace now must not replace the
        // running migration's dialog with a fresh ask.
        send(&mut state, WorkspaceMsg::Switch(team_id));
        assert_eq!(state.workspaces.active().name, "Default");
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Progress {
                pending: BruOpenAction::SwitchWorkspace(_),
                ..
            })
        ));
        // Switching elsewhere is blocked too while it runs.
        send(&mut state, WorkspaceMsg::Switch(clean_id));
        assert_eq!(state.workspaces.active().name, "Default");
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Progress {
                pending: BruOpenAction::SwitchWorkspace(_),
                ..
            })
        ));
        send(
            &mut state,
            WorkspaceMsg::BruMigrationFinished(Ok(BruMigrationSummary {
                requests: 1,
                folders: 1,
                yaml_files: 2,
                bru_files_removed: 2,
                environments: Vec::new(),
                warnings: Vec::new(),
                backups: Vec::new(),
                backup_files: 0,
                folder_outcomes: Vec::new(),
            })),
        );
        // Finishing completes the waiting switch and shows the report.
        assert!(matches!(
            state.bru_migration_dialog,
            Some(BruMigrationDialog::Report { .. })
        ));
        assert_eq!(state.workspaces.active().name, "Team");
    }

    #[test]
    fn a_bru_badge_click_does_not_replace_a_pending_switch_prompt() {
        let dir = TempDir::new("bru-badge-keeps-pending");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        write_bru_folder(&legacy);
        send(
            &mut state,
            WorkspaceMsg::CollectionFolderOpen(legacy.clone()),
        );
        send(&mut state, WorkspaceMsg::BruMigrationAgreed);
        let collection_id = state
            .collections
            .iter()
            .find(|c| c.name == "Legacy API")
            .unwrap()
            .id
            .clone();

        state.bru_migration_dialog = Some(BruMigrationDialog::Ask {
            folders: vec![BruFolderSummary {
                path: legacy.clone(),
                bru_files: 2,
                request_files: 1,
                environment_files: 1,
            }],
            pending: BruOpenAction::SwitchWorkspace("default".into()),
            backup: true,
        });
        send(
            &mut state,
            WorkspaceMsg::BruMigrationDetailOpened(collection_id),
        );
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask {
                pending: BruOpenAction::SwitchWorkspace(_),
                ..
            })
        ));
        assert!(state.bru_migration_detail_open);
    }

    #[test]
    fn open_workspace_picking_a_bru_collection_migrates_and_opens() {
        let dir = TempDir::new("bru-open-folder-migrate");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        write_bru_folder(&legacy);

        // Open workspace… with a collection folder picked instead.
        send(
            &mut state,
            WorkspaceMsg::FolderPickedForOpen(Some(legacy.clone())),
        );
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask { .. })
        ));
        send(&mut state, WorkspaceMsg::BruMigrationAgreed);
        assert!(matches!(
            state.bru_migration_dialog,
            Some(BruMigrationDialog::Report { .. })
        ));
        assert!(state.collections.iter().any(|c| c.name == "Legacy API"));
        assert!(legacy.join("ping.yml").is_file());
        assert!(!legacy.join("ping.bru").exists());
    }

    #[test]
    fn a_markerless_bru_folder_is_refused_clearly_without_the_dialog() {
        let dir = TempDir::new("bru-markerless-refused");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(
            legacy.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
        )
        .unwrap();

        // No bruno.json: neither a workspace nor a Bruno collection,
        // so no migration dialog — a refusal that says why and where
        // the folder can still be imported as a copy.
        send(
            &mut state,
            WorkspaceMsg::FolderPickedForOpen(Some(legacy.clone())),
        );
        assert!(state.bru_migration_dialog.is_none());
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.contains("bruno.json"), "{status}");
        assert!(status.contains("Open project folder"), "{status}");

        send(
            &mut state,
            WorkspaceMsg::CollectionFolderPicked(Some(legacy.clone())),
        );
        assert!(state.bru_migration_dialog.is_none());
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.contains("isn't a collection folder"), "{status}");
        assert!(legacy.join("ping.bru").is_file());
        assert!(!legacy.join("ping.yml").exists());
    }

    #[test]
    fn reopening_a_recent_bru_collection_folder_asks_again() {
        let dir = TempDir::new("bru-recent-reopen");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        write_bru_folder(&legacy);

        // The New menu's recent collection-folder row.
        send(
            &mut state,
            WorkspaceMsg::CollectionFolderOpen(legacy.clone()),
        );
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Ask { .. })
        ));
        send(&mut state, WorkspaceMsg::BruMigrationAgreed);
        assert!(state.collections.iter().any(|c| c.name == "Legacy API"));
        assert!(legacy.join("ping.yml").is_file());
        assert!(!legacy.join("ping.bru").exists());
    }

    #[test]
    fn bru_prompt_is_a_dialog_and_tracks_per_project_states_and_cancel() {
        let dir = TempDir::new("bru-banner-states");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let legacy = dir.path().join("legacy");
        write_bru_folder(&legacy);

        send(
            &mut state,
            WorkspaceMsg::CollectionFolderOpen(legacy.clone()),
        );
        // Opening a legacy collection must ask in a blocking dialog,
        // not a compact inline banner.
        assert!(
            state.modal_open() && state.bru_migration_detail_open,
            ".bru prompt must be a modal dialog"
        );
        assert_eq!(
            state.bru_migration_states.get(&legacy),
            Some(&crate::state::workspaces::BruMigrationStatus::NotAsked)
        );

        // Cancel leaves the folder untouched and shows the Unsupported dialog.
        send(&mut state, WorkspaceMsg::BruMigrationRefused);
        assert!(matches!(
            &state.bru_migration_dialog,
            Some(BruMigrationDialog::Unsupported { .. })
        ));
        assert!(state.modal_open(), "refusal notice must stay a dialog");
        send(&mut state, WorkspaceMsg::BruMigrationDialogClosed);
        assert!(state.bru_migration_dialog.is_none());
        assert!(!state.bru_migration_detail_open);

        // Cancel sets the atomic flag for a running background migration.
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        state.bru_migration_cancel = Some(flag.clone());
        send(&mut state, WorkspaceMsg::BruMigrationCancelled);
        assert!(flag.load(std::sync::atomic::Ordering::Relaxed));

        // Finishing with an error sets Failed; succeeding sets Done.
        state.bru_migration_dialog = Some(BruMigrationDialog::Progress {
            folders: vec![BruFolderSummary {
                path: legacy.clone(),
                bru_files: 1,
                request_files: 1,
                environment_files: 0,
            }],
            pending: BruOpenAction::CollectionFolder(legacy.clone()),
            folder_index: 0,
            stage: nyawit_store::collection_folder::BruMigrationStage::Scanning,
            done: 0,
            total: 1,
            current: String::new(),
            log: Vec::new(),
        });
        send(
            &mut state,
            WorkspaceMsg::BruMigrationFinished(Err((
                "cancelled".to_owned(),
                BruMigrationSummary {
                    requests: 0,
                    folders: 0,
                    yaml_files: 0,
                    bru_files_removed: 0,
                    environments: Vec::new(),
                    warnings: Vec::new(),
                    backups: Vec::new(),
                    backup_files: 0,
                    folder_outcomes: vec![(legacy.clone(), Err("cancelled".to_owned()))],
                },
            ))),
        );
        assert_eq!(
            state.bru_migration_states.get(&legacy),
            Some(&crate::state::workspaces::BruMigrationStatus::Failed {
                error: "cancelled".to_owned(),
            })
        );
        // The failure report is a dialog too, not a banner.
        assert!(matches!(
            state.bru_migration_dialog,
            Some(BruMigrationDialog::Failed { .. })
        ));
        assert!(state.bru_migration_detail_open && state.modal_open());
    }
}
