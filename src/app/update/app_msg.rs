use base64::Engine as _;
use iced::Task;
use image::ImageEncoder as _;
use nyawit_core::script::run_tests_scoped;
use nyawit_core::store::HistoryStore;

use crate::app::AppState;
use crate::app::scripting::{Engine, apply_collection_var_changes, save_env_changes, scopes_for};
use crate::app::session::{persist_session, save_before_exit};
use crate::domain::collection::SavedRequest;
use crate::domain::history::HistoryEntry;
use crate::domain::response::{BinaryPreviewKind, HttpResponse};
use crate::jobs::JobKind;
use crate::message::{AppMsg, FormatTarget, Message};
use crate::services::http::HttpResult;
use crate::state::tabs::TestResult;

/// Largest binary response, in bytes, we will try to render a rich preview for.
///
/// The spreadsheet path decodes the entire document in one go, so an oversized
/// download would tie up a blocking worker and can exhaust memory. Past this
/// the UI shows the plain "too large to preview" note instead.
const PREVIEW_BYTE_LIMIT: usize = 32 * 1024 * 1024;

/// What a response shows besides its raw body.
enum Preview {
    /// Text, laid out for the viewer off the UI thread.
    Text,
    /// A spreadsheet small enough to parse for a preview.
    Spreadsheet,
    /// Binary with no preview: an image, a PDF, an archive, or a spreadsheet
    /// past [`PREVIEW_BYTE_LIMIT`].
    Nothing,
}

impl Preview {
    fn of(resp: &HttpResponse) -> Self {
        if !resp.is_binary {
            Preview::Text
        } else if matches!(resp.binary_preview_kind(), BinaryPreviewKind::Spreadsheet)
            && resp.body_size <= PREVIEW_BYTE_LIMIT
        {
            Preview::Spreadsheet
        } else {
            Preview::Nothing
        }
    }
}

/// Moves the keyboard focus into the active tab's URL bar. The operation
/// runs on the next view, so it finds a tab opened in the same update.
pub(super) fn focus_url_bar(state: &mut AppState) -> Task<Message> {
    state.tabs.reveal_active();
    // Code editors keep their own focus flag (they take no part in iced's
    // focus operations) and only drop it on an outside click. Moving focus
    // by keyboard must blur them explicitly, or the body editor keeps
    // receiving keystrokes alongside the URL bar.
    let tab = state.tabs.active_tab_mut();
    tab.body_editor.lose_focus();
    tab.graphql_variables_editor.lose_focus();
    tab.pre_request_editor.lose_focus();
    tab.test_editor.lose_focus();
    tab.response_editor.lose_focus();
    iced::widget::operation::focus(crate::ui::request::url_bar::URL_EDITOR_ID)
}

/// Whether the process may end at once once the session is saved: no git
/// job is writing a working tree and no update is replacing the binary.
fn nothing_left_to_write(state: &AppState) -> bool {
    #[cfg(feature = "self-update")]
    if matches!(state.update, crate::app::UpdateState::Installing(_)) {
        return false;
    }
    !state.git.jobs.is_busy()
}

/// Recomputes every saved tab's dirty flag from its content against the
/// request on disk. The flag alone is not proof of an edit: it is set by
/// handlers that cannot tell a real change from a same-value one, and it
/// is persisted in the session, so a tab restored exactly as saved could
/// still carry it and ask to save on every close. Tabs with no saved
/// request behind them (drafts, example tabs, an example's transient Try
/// tab) keep their flag: there is nothing on disk to compare against.
pub(super) fn refresh_modified_flags(state: &mut AppState) {
    // A tab whose file moved or was renamed under it (or whose session
    // link predates file-place identity) reattaches first, so it is
    // compared against its own file instead of keeping a stale flag
    // and asking to save — or for a location — on every close.
    for tab in &mut state.tabs.tabs {
        crate::app::tree::relink_tab(&state.requests, tab);
    }
    // A tab restored into a folder nobody opened yet compares against
    // its real file, not a metadata stub: load those requests first.
    let links: Vec<(String, String)> = state
        .tabs
        .tabs
        .iter()
        .filter_map(|tab| tab.saved_as.clone())
        .collect();
    for (collection_id, request_id) in links {
        crate::app::lazy::ensure_request(state, &collection_id, &request_id);
    }
    let saved: Vec<(String, SavedRequest)> = state
        .tabs
        .tabs
        .iter()
        .filter_map(|tab| {
            let link = tab.saved_as.as_ref()?;
            let request = crate::app::tree::saved_request(&state.requests, link)?;
            Some((tab.id.clone(), request.clone()))
        })
        .collect();
    for (tab_id, request) in saved {
        if let Some(tab) = state.tabs.get_mut(&tab_id) {
            // A tab whose save failed matches its bucket (the edit
            // is already in memory) but not the disk: it stays
            // dirty until a save lands.
            tab.modified =
                state.save_failed_tabs.contains(&tab_id) || !tab.matches_saved(Some(&request));
        }
    }
}

/// Shown once when workspace files changed on disk but a tab has unsaved
/// edits, so reloading would overwrite them. The watcher re-reports the
/// change while it stays unloaded; the handler compares against this text
/// so the notice is set once per showing, not every tick.
const FILES_CHANGED_ON_DISK_NOTICE: &str = "Workspace files changed on disk, but a tab has unsaved edits, \
    so they weren't loaded. Save your edits, then switch to another workspace and back to load them.";

/// What to do about workspace files that changed on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WatcherDecision {
    /// Nothing is in the way: reload the workspace from its files.
    Reload,
    /// A tab has unsaved edits: keep them, and say the files changed.
    NotifyDirtyTabs,
    /// Reloading now would clash with something transient: wait. The
    /// watcher reports the change again next tick; once the way is
    /// clear it reloads without the user doing anything.
    Defer,
}

/// The reload policy for a disk change, pure so the whole table is
/// testable. Any dialog (merge-conflict resolver included — it is one of
/// the dialogs `modal_open` covers), unresolved conflicts on disk, a
/// read-only window, or a git job writing the tree defers; unsaved tab
/// edits downgrade a reload to a one-time notice.
pub(super) fn watcher_decision(
    has_dirty_tab: bool,
    dialog_open: bool,
    conflicts_on_disk: bool,
    writable: bool,
    git_busy: bool,
) -> WatcherDecision {
    if dialog_open || conflicts_on_disk || !writable || git_busy {
        return WatcherDecision::Defer;
    }
    if has_dirty_tab {
        WatcherDecision::NotifyDirtyTabs
    } else {
        WatcherDecision::Reload
    }
}

pub(super) fn handle(state: &mut AppState, msg: AppMsg) -> Task<Message> {
    match msg {
        AppMsg::TransferProgress {
            generation,
            tab_id,
            progress,
        } => {
            if let Some(tab) = state.tabs.get_mut(&tab_id)
                && tab.jobs.is_current(JobKind::Request, generation)
            {
                if let Some(warning) = &progress.warning {
                    state.status_message = Some(warning.clone());
                }
                tab.transfer = Some(progress);
            }
        }
        AppMsg::HttpResponse { generation, result } => {
            let HttpResult {
                tab_id,
                env_id,
                request,
                mut response,
            } = *result;
            let timeout_ms = u64::try_from(state.request_timeout().as_millis()).unwrap_or(u64::MAX);
            // Apply active `transform` extensions' `transform_response` and
            // `validate` hooks before recording history or rendering tests.
            let mut ext_test_results: Vec<TestResult> = Vec::new();
            let active_transforms = state.active_transform_extensions();
            if response.error.is_none()
                && let Some((id, reason)) = state
                    .broken_capability_extensions(nyawit_extensions::ExtensionKind::Transform)
                    .into_iter()
                    .next()
            {
                ext_test_results.push(TestResult {
                    name: "[ext] transform/validate".to_owned(),
                    passed: false,
                    error: Some(format!(
                        "Transform extension {id} is enabled but cannot run ({reason})"
                    )),
                });
            }
            if response.error.is_none() && !active_transforms.is_empty() {
                let ext_dir = state.data_dir.join("extensions");
                let scoped_env = state
                    .environments
                    .iter()
                    .find(|e| Some(&e.id) == env_id.as_ref());
                let ext_resp = nyawit_extensions::HttpResponse {
                    status: response.status,
                    headers: response
                        .headers
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                    body: response.body.clone(),
                };
                let resolved_auth = request.resolve(scoped_env);
                let (auth_secrets, _) =
                    crate::app::request_ops::auth_secret_values(&resolved_auth.auth);
                match crate::app::request_ops::apply_transform_and_validate_response_with_settings(
                    &ext_dir,
                    &active_transforms,
                    ext_resp,
                    scoped_env,
                    &auth_secrets,
                    Some(&state.extension_ui.settings_values),
                ) {
                    Ok((transformed, assertions)) => {
                        response.status = transformed.status;
                        response.headers = transformed.headers.into_iter().collect();
                        response.body_size = transformed.body.len();
                        response.body = transformed.body;
                        ext_test_results.extend(assertions.into_iter().map(|a| TestResult {
                            name: format!("[ext] {}", a.name),
                            passed: a.passed,
                            error: a.message,
                        }));
                    }
                    Err(err) => {
                        ext_test_results.push(TestResult {
                            name: "[ext] transform/validate".to_owned(),
                            passed: false,
                            error: Some(err),
                        });
                    }
                }
            }
            let Some(tab) = state.tabs.get_mut(&tab_id) else {
                return Task::none();
            };
            if !tab.jobs.is_current(JobKind::Request, generation) {
                return Task::none();
            }
            tab.is_loading = false;
            tab.transfer = None;
            tab.viewer_processing = true;
            let (status, duration_ms) = (response.status, response.duration_ms);
            // Kept for history, so a later response can be diffed
            // against this run; binary and failed bodies store nothing.
            let history_response = if response.is_binary || response.error.is_some() {
                (String::new(), String::new())
            } else {
                (response.status_text.clone(), response.body.clone())
            };
            let preview = Preview::of(&response);
            tab.set_response(response, timeout_ms);

            let global_test_script = state.global_test_editor.text();
            let collection_id = state
                .tabs
                .tabs
                .iter()
                .find(|t| t.id == tab_id)
                .and_then(|t| t.saved_as.as_ref().map(|(id, _)| id.clone()));
            let scopes = scopes_for(state, collection_id.as_deref());
            let env = state
                .environments
                .iter_mut()
                .find(|e| Some(&e.id) == env_id.as_ref());
            let Some(response) = state
                .tabs
                .tabs
                .iter()
                .find(|t| t.id == tab_id)
                .and_then(|t| t.response.as_ref())
            else {
                return Task::none();
            };
            let scripts = run_tests_scoped(
                Engine::shared(),
                &global_test_script,
                &request,
                response,
                env,
                &scopes,
            );
            save_env_changes(state, env_id.as_deref(), &scripts);
            apply_collection_var_changes(state, collection_id.as_deref(), &scripts);

            // What was sent, under an id of its own: the tab's id would make
            // every entry from one tab reopen that tab.
            let mut sent = SavedRequest::from(request);
            sent.id = uuid::Uuid::new_v4().to_string();
            let entry = HistoryEntry::new(
                sent,
                i32::from(status),
                i64::try_from(duration_ms).unwrap_or(i64::MAX),
            )
            .with_response(&history_response.0, &history_response.1);
            state.history.insert(0, entry.summary());
            if let Some(store) = &state.store {
                store.write_with(
                    move |store| store.append_history(entry),
                    |e| Message::App(AppMsg::StoreFailed(e)),
                );
            }
            if state.history.len() > 100 {
                state.history.truncate(100);
            }

            let Some(t) = state.tabs.get_mut(&tab_id) else {
                return Task::none();
            };
            t.test_results = scripts
                .tests
                .into_iter()
                .map(|test| TestResult {
                    name: test.name,
                    passed: test.passed,
                    error: test.error,
                })
                .chain(ext_test_results)
                .collect();
            t.assertion_results = scripts.assertions;
            t.script_error = scripts.error;
            t.extend_script_logs(scripts.logs);

            let body = match preview {
                Preview::Text => t
                    .response
                    .as_ref()
                    .map_or_else(Default::default, |r| r.body.clone()),
                Preview::Nothing => {
                    t.response_preview = crate::state::tabs::ResponsePreview::None;
                    t.viewer_processing = false;
                    return Task::none();
                }
                Preview::Spreadsheet => {
                    t.response_preview = crate::state::tabs::ResponsePreview::None;
                    t.viewer_processing = false;
                    let Some(bytes) = t.response.as_ref().and_then(|r| r.binary_data.clone())
                    else {
                        return Task::none();
                    };
                    let (generation, cancel) = t.jobs.start(JobKind::Parse);
                    return Task::perform(
                        async move {
                            tokio::select! {
                                biased;
                                () = cancel.cancelled() => AppMsg::Noop,
                                parsed = tokio::task::spawn_blocking(move || {
                                    crate::services::spreadsheet::parse_first_sheet(&bytes)
                                }) => match parsed {
                                    Ok(result) => AppMsg::SpreadsheetPreviewReady { generation, tab_id, result },
                                    Err(_) => AppMsg::Noop,
                                },
                            }
                        },
                        Message::App,
                    );
                }
            };
            let (parse_generation, parse_cancel) = t.jobs.start(JobKind::Parse);
            let use_tabs = t.body_indent_tabs;
            return Task::perform(
                async move {
                    tokio::select! {
                        biased;
                        () = parse_cancel.cancelled() => AppMsg::Noop,
                        built = tokio::task::spawn_blocking(move || {
                            match serde_json::from_str::<serde_json::Value>(&body) {
                                Ok(json) => (nyawit_core::text::pretty_value(&json, use_tabs), true),
                                Err(_) => (body, false),
                            }
                        }) => match built {
                            Ok((content_text, is_json)) => AppMsg::ViewerReady {
                                generation: parse_generation,
                                tab_id,
                                content_text,
                                is_json,
                            },
                            Err(_) => AppMsg::Noop,
                        },
                    }
                },
                Message::App,
            );
        }
        AppMsg::ViewerReady {
            generation,
            tab_id,
            content_text,
            is_json,
        } => {
            if let Some(tab) = state.tabs.get_mut(&tab_id)
                && tab.jobs.is_current(JobKind::Parse, generation)
            {
                tab.set_viewer_content(content_text, is_json);
                tab.html_fallback_text = tab
                    .response
                    .as_ref()
                    .and_then(crate::services::format::html_preview_text);
                tab.viewer_processing = false;
            }
        }
        AppMsg::SpreadsheetPreviewReady {
            generation,
            tab_id,
            result,
        } => {
            if let Some(tab) = state.tabs.get_mut(&tab_id)
                && tab.jobs.is_current(JobKind::Parse, generation)
            {
                tab.response_preview = crate::state::tabs::ResponsePreview::Spreadsheet(result);
            }
        }
        AppMsg::Formatted {
            generation,
            tab_id,
            target,
            text,
        } => {
            if let Some(tab) = state.tabs.get_mut(&tab_id)
                && tab.jobs.is_current(JobKind::Format, generation)
            {
                match target {
                    FormatTarget::RequestBody => {
                        tab.modified = true;
                        return tab
                            .replace_body_text(text)
                            .map(|m| Message::Request(crate::message::RequestMsg::BodyEdited(m)));
                    }
                }
            }
        }
        AppMsg::WindowCloseRequested(id) => {
            // Quit is not a save: tabs with unsaved edits ask first, as in
            // Bruno — one tab gets the close prompt, several get the quit
            // prompt (Save all / Discard all), so quitting never needs
            // one close attempt per dirty tab.
            if state.quit_confirm {
                return Task::none();
            }
            if let Some(tab_id) = &state.close_confirm_tab
                && state.tabs.tabs.iter().any(|t| &t.id == tab_id)
            {
                return Task::none();
            }
            state.close_confirm_tab = None;
            refresh_modified_flags(state);
            let dirty: Vec<String> = state
                .tabs
                .tabs
                .iter()
                .filter(|tab| tab.modified)
                .map(|tab| tab.id.clone())
                .collect();
            if dirty.len() > 1 {
                state.quit_confirm = true;
                state.status_message =
                    Some("Unsaved changes — save or discard the tabs first".to_owned());
                return Task::none();
            }
            if let Some(tab_id) = dirty.first() {
                state.close_confirm_tab = Some(tab_id.clone());
                state.status_message =
                    Some("Unsaved changes — save or discard the tab first".to_owned());
                return Task::none();
            }
            save_before_exit(state);
            if state.git.jobs.is_busy() && state.git.close_when_idle.replace(id).is_none() {
                state.status_message =
                    Some("Closing once git is done; close again to quit now".to_owned());
                return Task::none();
            }
            // Everything is on disk. Shutting the runtime down would wait on
            // any blocking task still running (pretty-printing a big body,
            // say) while this process keeps the database locked.
            if !cfg!(test) && nothing_left_to_write(state) {
                std::process::exit(0);
            }
            return iced::window::close(id);
        }
        AppMsg::QuitSaveAll => {
            state.quit_confirm = false;
            refresh_modified_flags(state);
            let dirty: Vec<String> = state
                .tabs
                .tabs
                .iter()
                .filter(|tab| tab.modified)
                .map(|tab| tab.id.clone())
                .collect();
            let mut first_unplaced: Option<String> = None;
            for tab_id in &dirty {
                if let Some((request_id, placement)) =
                    crate::app::request_ops::current_placement(state, tab_id)
                {
                    // Saving is synchronous state + queued writes; the
                    // returned task is always none today.
                    let _ =
                        crate::app::request_ops::save_request(state, tab_id, request_id, placement);
                } else if first_unplaced.is_none() {
                    first_unplaced = Some(tab_id.clone());
                }
            }
            if let Some(tab_id) = first_unplaced {
                // The rest wait behind this tab's save dialog; when it
                // lands, the quit prompt reopens if tabs remain dirty.
                state.quit_pending = true;
                return super::save_dialog::save_and_close(state, &tab_id);
            }
            // All dirty tabs are saved: finish closing the app!
            save_before_exit(state);
            if !cfg!(test) && nothing_left_to_write(state) {
                std::process::exit(0);
            }
            return iced::window::latest().and_then(iced::window::close);
        }
        AppMsg::QuitDiscardAll => {
            state.quit_confirm = false;
            let dirty: Vec<String> = state
                .tabs
                .tabs
                .iter()
                .filter(|tab| tab.modified)
                .map(|tab| tab.id.clone())
                .collect();
            let was_diff = state
                .tabs
                .tabs
                .iter()
                .any(|tab| tab.is_git_diff() && dirty.contains(&tab.id));
            for tab_id in &dirty {
                state.tabs.close(tab_id);
            }
            if was_diff {
                state.git_diff = None;
            }
            // All dirty tabs discarded: finish closing the app!
            save_before_exit(state);
            if !cfg!(test) && nothing_left_to_write(state) {
                std::process::exit(0);
            }
            return iced::window::latest().and_then(iced::window::close);
        }
        AppMsg::QuitCancel => {
            state.quit_confirm = false;
            return Task::none();
        }
        AppMsg::OpenUrl(url) => {
            return Task::perform(
                async move {
                    open::that_detached(&url).map_err(|e| format!("Couldn't open {url}: {e}"))
                },
                |opened| Message::App(opened.map_or_else(AppMsg::OpenFailed, |()| AppMsg::Noop)),
            );
        }
        AppMsg::OpenFailed(error) => {
            log::warn!("{error}");
            state.status_message = Some(error);
        }
        AppMsg::SaveSession => {
            // The manual save (Ctrl+Shift+S / palette): an explicit press
            // writes now — session snapshot and workspace files — and
            // only when edits are actually pending; pressing it on a
            // clean session is a no-op apart from saying so. The
            // autosave tick never clears the dirty flag, so this press
            // still writes the workspace files it owes. A failed write
            // re-dirties via `StoreFailed`, so the next press (or the
            // exit flush) retries.
            if state.session_dirty {
                persist_session(state);
                state.status_message = Some(crate::i18n::tr("Session saved").to_owned());
            } else {
                state.status_message = Some(crate::i18n::tr("Nothing to save").to_owned());
            }
        }
        AppMsg::SessionAutosaveTick => {
            // Snapshot only; `session_dirty` stays set (see
            // `session::autosave_session`).
            crate::app::session::autosave_session(state);
        }
        AppMsg::StoreFailed(error) => {
            state.storage_error = Some(format!("Couldn't save: {error}"));
            // The failed write may have been the session's: owe both
            // the manual save and an autosave retry.
            state.session_dirty = true;
            state.session_autosave_pending = true;
        }
        AppMsg::RequestSaveFailed { tab_id, error } => {
            state.save_failed_tabs.insert(tab_id.clone());
            if let Some(tab) = state.tabs.get_mut(&tab_id) {
                tab.modified = true;
            }
            state.status_message = Some(format!("Couldn't save the request: {error}"));
        }
        AppMsg::SpinnerTick => {
            state.spinner_frame = state.spinner_frame.wrapping_add(1);
        }
        AppMsg::BruScanFinished(folders) => {
            if folders.is_empty() {
                return crate::app::boot::boot_load_task(state);
            }
            for folder in &folders {
                state
                    .bru_migration_states
                    .entry(folder.path.clone())
                    .or_insert(crate::state::workspaces::BruMigrationStatus::NotAsked);
            }
            state.workspace_not_opened = false;
            state.bru_migration_detail_open = true;
            state.bru_migration_dialog = Some(crate::state::workspaces::BruMigrationDialog::Ask {
                folders,
                pending: crate::state::workspaces::BruOpenAction::Boot,
                backup: true,
            });
            return Task::none();
        }
        AppMsg::BootLoaded => {
            if let Some(loaded) = crate::app::boot::take_boot_result() {
                let registry_error = state.storage_error.take();
                let status = loaded.status_message.clone();
                let storage_error = registry_error.or_else(|| loaded.storage_error.clone());
                let dir = state.workspace_dir.clone();
                let mcp_server_url = state.mcp_server_url.take();
                let mcp_agent = state.mcp_agent.take();
                super::workspaces::apply(state, loaded, dir);
                state.mcp_server_url = mcp_server_url;
                state.mcp_agent = mcp_agent;
                state.storage_error = storage_error;
                state.status_message = status;
                state.git_repos = crate::services::repos::load(&state.data_dir);
                state.git_active_repo = crate::app::boot::default_git_repo(
                    &state.collections,
                    &state.folder_collections,
                    &state.workspace_dir,
                );
                state.boot_loading = false;
                // A startup `.bru` migration read secret environment
                // values the YAML write blanked out of the folder.
                let migrated_envs = std::mem::take(&mut state.pending_bru_environments);
                super::restore_migrated_env_values(state, &migrated_envs);
                return crate::app::boot::boot_tasks(state);
            }
            state.boot_loading = false;
        }
        AppMsg::SmokeExit(attempt) => {
            // Wait for the boot load (250 ms per retry, ~30 s at most) so
            // the marker means "window up and workspace loaded", not just
            // "process started". See `boot::with_smoke_exit`.
            if state.boot_loading && attempt < 120 {
                return Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_millis(250)).await },
                    move |()| Message::App(AppMsg::SmokeExit(attempt + 1)),
                );
            }
            if let Some(path) = std::env::var_os("NYAWIT_SMOKE_READY_FILE") {
                let marker = if state.boot_loading {
                    "boot-timeout\n"
                } else {
                    "ready\n"
                };
                if let Err(error) = std::fs::write(&path, marker) {
                    log::warn!("smoke ready marker {}: {error}", path.to_string_lossy());
                }
            }
            return iced::exit();
        }
        AppMsg::IndexReady(entries) => {
            state.lazy.index = entries;
            state.lazy.index_ready = true;
        }
        AppMsg::DismissStatus(shown) => {
            if state.status_message.as_deref() == Some(shown.as_str()) {
                state.status_message = None;
                state.status_tone = None;
            }
        }
        AppMsg::ToggleVersionPanel => {
            state.version_panel_open = !state.version_panel_open;
            state.notifications_panel_open = false;
        }
        AppMsg::ToggleNotificationsPanel => {
            state.notifications_panel_open = !state.notifications_panel_open;
            state.version_panel_open = false;
            if state.notifications_panel_open {
                for notification in &mut state.notifications {
                    notification.read = true;
                }
                if state.notifications.is_empty()
                    && !state.notifications_loading
                    && !state.notifications_fetched
                    && state.notifications_error.is_none()
                {
                    return Task::done(Message::App(AppMsg::RefreshNotifications));
                }
            }
        }
        AppMsg::CloseStatusPanels => {
            state.version_panel_open = false;
            state.notifications_panel_open = false;
        }
        AppMsg::ClearNotifications => {
            for notification in state.notifications.drain(..) {
                state.dismissed_notifications.insert(notification.id);
            }
            state.notifications_fetched = true;
        }
        AppMsg::RefreshNotifications => {
            if !state.notifications_loading {
                state.notifications_loading = true;
                state.notifications_error = None;
                return Task::perform(
                    crate::services::notifications::fetch_github_notifications(env!(
                        "CARGO_PKG_VERSION"
                    )),
                    |res| Message::App(AppMsg::NotificationsLoaded(res)),
                );
            }
        }
        AppMsg::NotificationsLoaded(result) => {
            state.notifications_loading = false;
            match result {
                Ok(items) => {
                    state.notifications_fetched = true;
                    let read_ids: std::collections::HashSet<&str> = state
                        .notifications
                        .iter()
                        .filter(|n| n.read)
                        .map(|n| n.id.as_str())
                        .collect();
                    crate::services::notifications::save_cache(&state.data_dir, &items);
                    let mut filtered: Vec<_> = items
                        .into_iter()
                        .filter(|item| !state.dismissed_notifications.contains(&item.id))
                        .collect();
                    for item in &mut filtered {
                        if state.notifications_panel_open || read_ids.contains(item.id.as_str()) {
                            item.read = true;
                        }
                    }
                    state.notifications = filtered;
                    state.notifications_error = None;
                }
                Err(err) => {
                    if state.notifications.is_empty() {
                        let cached = crate::services::notifications::load_cache(&state.data_dir);
                        let filtered: Vec<_> = cached
                            .into_iter()
                            .filter(|item| !state.dismissed_notifications.contains(&item.id))
                            .collect();
                        if !filtered.is_empty() {
                            state.notifications = filtered;
                        }
                    }
                    state.notifications_error = Some(err);
                }
            }
        }
        AppMsg::OpenNotificationUrl(url) => {
            if let Err(err) = open::that_detached(&url) {
                state.status_message = Some(format!("Could not open link: {err}"));
            }
        }
        AppMsg::FocusUrlBar => return focus_url_bar(state),
        AppMsg::CycleTab(step) => {
            let count = state.tabs.tabs.len();
            if count > 1 {
                let next = (state.tabs.active as isize + step as isize).rem_euclid(count as isize);
                return Task::done(Message::Request(crate::message::RequestMsg::SwitchTab(
                    next as usize,
                )));
            }
        }
        AppMsg::MenuToggled(menu) => {
            state.chrome.open_menu =
                (state.chrome.open_menu.as_ref() != Some(&menu)).then_some(menu);
        }
        AppMsg::MenuDismissed => state.chrome.open_menu = None,
        AppMsg::TabStripScrolled {
            offset,
            viewport,
            content,
        } => {
            state.chrome.strip = crate::app::StripScroll {
                offset,
                viewport,
                content,
            };
        }
        AppMsg::FocusNextField => {
            return if state.modal_open() {
                crate::ui::widgets::focus_nav::focus_next_in(crate::ui::layout::MODAL_ID)
            } else {
                crate::ui::widgets::focus_nav::focus_next()
            };
        }
        AppMsg::FocusPreviousField => {
            return if state.modal_open() {
                crate::ui::widgets::focus_nav::focus_previous_in(crate::ui::layout::MODAL_ID)
            } else {
                crate::ui::widgets::focus_nav::focus_previous()
            };
        }
        AppMsg::WorkspaceFilesChanged { dir, changed } => {
            // A watcher for a workspace (or collection folder) that is no
            // longer active can report once more after a switch; its
            // change is not ours. Folder changes reload through the
            // workspace, whose load merges every registered folder.
            let is_folder = state.folder_collections.values().any(|root| root == &dir);
            if (dir != state.workspace_dir && !is_folder) || changed == 0 {
                return Task::none();
            }
            let silent = state
                .watcher_silent_until
                .is_some_and(|until| std::time::Instant::now() < until);
            let dirty = state.tabs.tabs.iter().any(|t| t.modified);
            let writable = state
                .store
                .as_ref()
                .is_some_and(super::super::store::Store::writable);
            let conflicts = crate::services::vcs::has_conflicts(&dir);
            // An open small menu (the New menu, a row's "…" menu) or an
            // in-progress rename/env edit is transient UI a reload would
            // wipe from under the user — defer until it closes, instead
            // of the menu shutting by itself a poll or two after a save.
            let transient_open = state.chrome.open_menu.is_some()
                || state.sidebar.context_menu.is_some()
                || state.sidebar.renaming.is_some()
                || state
                    .sidebar
                    .shows_environment_editor(state.environments.is_empty())
                || state.sidebar.drag.is_some();
            match watcher_decision(
                dirty,
                state.modal_open() || transient_open,
                conflicts,
                writable,
                state.git.jobs.is_busy(),
            ) {
                WatcherDecision::Defer => {}
                WatcherDecision::NotifyDirtyTabs => {
                    if !silent
                        && state.status_message.as_deref() != Some(FILES_CHANGED_ON_DISK_NOTICE)
                    {
                        state.status_message = Some(FILES_CHANGED_ON_DISK_NOTICE.to_owned());
                    }
                }
                WatcherDecision::Reload => {
                    // An external change that brought `.bru` folders
                    // in asks about migration instead of loading them.
                    if super::ask_bru_migration_if_needed(state) {
                        return Task::none();
                    }
                    // The reload only swaps the data side; live tabs,
                    // settings and transient UI are never replaced.
                    if super::workspaces::reload_workspace_data(state) {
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
                }
            }
        }
        AppMsg::McpServerStarted(url) => {
            state.mcp_server_url = Some(url);
        }
        AppMsg::McpServerStopped => {
            state.mcp_server_url = None;
            state.mcp_agent = None;
        }
        AppMsg::McpAgentActivity {
            tool,
            ok,
            mutating,
            agent,
            collection,
        } => {
            if tool == "initialize" {
                let name = agent.unwrap_or_else(|| "AI agent".to_owned());
                state.mcp_agent = Some((name.clone(), tool));
                state.status_message = Some(format!("{name} connected via MCP"));
            } else {
                if let Some((_, last)) = &mut state.mcp_agent {
                    last.clone_from(&tool);
                }
                if ok && mutating {
                    // The agent changed files in an allowed
                    // collection: reload now so the human watches it
                    // happen, unless unsaved tab edits would be
                    // overwritten — then say so, like the watcher.
                    let dirty = state.tabs.tabs.iter().any(|t| t.modified);
                    if dirty || state.modal_open() {
                        state.status_message = Some(format!(
                            "AI agent ran {tool} — files changed on disk; reload after saving your edits"
                        ));
                    } else if super::workspaces::reload_workspace_data(state) {
                        // Open the collection the agent touched, so
                        // the human watches the change land.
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
                        state.status_message =
                            Some(format!("AI agent ran {tool} — workspace reloaded"));
                        return super::git_branch_task(state);
                    }
                }
            }
        }
        AppMsg::McpUiRequest {
            method,
            collection,
            reply,
        } => {
            if state.boot_loading {
                reply.send(Err(
                    "the Nyawit API window is still loading; retry in a moment".to_owned(),
                ));
                return Task::none();
            }
            if method == "ui.screenshot" {
                return iced::window::oldest()
                    .then(|id| match id {
                        Some(id) => iced::window::screenshot(id).map(Some),
                        None => iced::Task::done(None),
                    })
                    .map(move |screenshot| {
                        Message::App(AppMsg::McpScreenshotReady {
                            reply: reply.clone(),
                            screenshot,
                        })
                    });
            }
            let dir = super::settings::mcp_dir(state);
            let config = nyawit_commands::load_config(&dir).unwrap_or_default();
            let allowed = config
                .collections
                .iter()
                .find(|c| c.handle == collection)
                .map(|c| {
                    serde_json::json!({
                        "handle": c.handle,
                        "name": c.name,
                        "permissions": {
                            "read": c.permissions.read,
                            "write": c.permissions.write && !c.permissions.read_only,
                            "delete": c.permissions.delete && !c.permissions.read_only,
                            "send": c.permissions.send,
                            "ui": c.permissions.ui,
                            "read_only": c.permissions.read_only,
                        },
                    })
                });
            reply.send(Ok(serde_json::json!({
                "app": "Nyawit API",
                "version": env!("CARGO_PKG_VERSION"),
                "window_open": true,
                "mcp_server_url": state.mcp_server_url,
                "agent": state.mcp_agent.as_ref().map(|(name, last)| {
                    serde_json::json!({"name": name, "last_tool": last})
                }),
                "collection": allowed,
                "tabs": state.tabs.tabs.iter().enumerate().map(|(index, tab)| {
                    serde_json::json!({
                        "title": tab.title,
                        "method": format!("{:?}", tab.method),
                        "active": index == state.tabs.active,
                        "modified": tab.modified,
                    })
                }).collect::<Vec<_>>(),
                "settings_open": state.settings_page.is_some(),
            })));
        }
        AppMsg::McpScreenshotReady { reply, screenshot } => {
            let result = screenshot
                .ok_or_else(|| "no window to screenshot".to_owned())
                .and_then(|shot| {
                    let mut png = Vec::new();
                    image::codecs::png::PngEncoder::new(&mut png)
                        .write_image(
                            &shot.rgba,
                            shot.size.width,
                            shot.size.height,
                            image::ExtendedColorType::Rgba8,
                        )
                        .map_err(|e| format!("screenshot encode failed: {e}"))?;
                    Ok(serde_json::json!({
                        "width": shot.size.width,
                        "height": shot.size.height,
                        "png_base64": base64::engine::general_purpose::STANDARD.encode(png),
                    }))
                });
            reply.send(result);
        }
        AppMsg::Noop => {}
    }
    Task::none()
}

#[cfg(test)]
mod format_tests {
    use crate::app::AppState;
    use crate::consts::BODY_PASTE_LIMIT;
    use crate::domain::request::{BodyType, RawBodyType};
    use crate::message::{Message, RequestMsg};
    use crate::test_support::TempDir;

    fn run(state: &mut AppState, msg: RequestMsg) {
        let task = crate::app::update::update(state, Message::Request(msg));
        crate::app::settle(state, task);
    }

    fn with_body(dir: &TempDir, body: &str) -> AppState {
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let tab = state.tabs.active_tab_mut();
        tab.body_type = BodyType::Raw(RawBodyType::Json);
        tab.reset_body_editor(body);
        tab.modified = false;
        state
    }

    #[test]
    fn formatting_a_formatted_body_leaves_the_tab_unmodified() {
        let dir = TempDir::new("format-noop");
        let mut state = with_body(&dir, "{\n  \"a\": 1\n}");
        run(&mut state, RequestMsg::FormatBody);
        assert!(!state.tabs.active_tab().modified);
    }

    /// A large body is swapped in whole rather than pasted through the
    /// editor's history, and still undoes in one step.
    #[test]
    fn a_large_body_formats_in_one_undoable_step() {
        let dir = TempDir::new("format-large");
        let mut minified = String::from("[");
        while minified.len() <= BODY_PASTE_LIMIT {
            minified.push_str("{\"id\":1,\"name\":\"x\"},");
        }
        minified.push_str("{}]");
        let mut state = with_body(&dir, &minified);

        run(&mut state, RequestMsg::FormatBody);
        let tab = state.tabs.active_tab();
        assert!(tab.modified);
        assert_eq!(
            tab.body_editor.content(),
            crate::services::format::pretty_json(&minified, false).unwrap()
        );

        run(&mut state, RequestMsg::Undo);
        assert_eq!(state.tabs.active_tab().body_editor.content(), minified);
    }
}

#[cfg(test)]
mod response_tests {
    use super::*;
    use crate::domain::environment::AppEnvironment;
    use crate::test_support::TempDir;
    use crate::ui::widgets::nyawit_editor::NyawitEditor;

    fn env(id: &str, is_active: bool) -> AppEnvironment {
        AppEnvironment {
            id: id.into(),
            name: id.into(),
            variables: [("token".to_owned(), "old".to_owned())].into(),
            is_active,
            var_meta: Default::default(),
            extends: None,
        }
    }

    /// The tab's request as it is now, and the generation it was sent under.
    fn send(state: &mut AppState) -> (u64, crate::domain::model::Request) {
        let tab = state.tabs.active_tab_mut();
        let (generation, _) = tab.jobs.start(JobKind::Request);
        (generation, tab.to_request())
    }

    fn respond(
        state: &mut AppState,
        generation: u64,
        request: crate::domain::model::Request,
        env_id: Option<&str>,
    ) {
        let result = HttpResult {
            tab_id: state.tabs.active_tab().id.clone(),
            env_id: env_id.map(str::to_owned),
            request,
            response: HttpResponse {
                status: 200,
                ..Default::default()
            },
        };
        let _ = handle(
            state,
            AppMsg::HttpResponse {
                generation,
                result: Box::new(result),
            },
        );
    }

    /// Ctrl+Enter sends again while a request is out. When the new send's
    /// pre-request script fails, that failure is the outcome, not the late
    /// response of the send it replaced.
    #[test]
    fn a_resend_whose_script_fails_shows_the_failure_not_the_older_response() {
        let dir = TempDir::new("response-resend-script");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state
            .tabs
            .active_tab_mut()
            .set_url("http://127.0.0.1:9/slow".to_owned());
        let (generation, request) = send(&mut state);
        state.tabs.active_tab_mut().is_loading = true;

        state.tabs.active_tab_mut().pre_request_editor = NyawitEditor::new("set_env(", "js", false);
        let _ = crate::app::update::update(
            &mut state,
            Message::Request(crate::message::RequestMsg::Send),
        );
        respond(&mut state, generation, request, None);

        let tab = state.tabs.active_tab();
        assert!(!tab.is_loading);
        let shown = tab
            .response
            .as_ref()
            .and_then(|r| r.error.as_deref())
            .unwrap_or_default();
        assert!(shown.starts_with("Pre-request script error"), "{shown:?}");
        let kind = tab
            .response_view
            .as_ref()
            .and_then(|v| v.failure.as_ref())
            .map(|f| f.kind);
        assert_eq!(kind, Some(crate::state::response_view::FailureKind::Script));
    }

    #[test]
    fn test_scripts_write_to_the_environment_the_request_was_sent_with() {
        let dir = TempDir::new("response-env");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.tabs.active_tab_mut().test_editor =
            NyawitEditor::new("set_env(\"token\", \"new\")", "js", false);
        state.environments = vec![env("a", true), env("b", false)];
        let (generation, request) = send(&mut state);
        state.environments[0].is_active = false;
        state.environments[1].is_active = true;
        respond(&mut state, generation, request, Some("a"));
        assert_eq!(state.environments[0].variables["token"], "new");
        assert_eq!(
            state.environments[1].variables["token"], "old",
            "switched to after the send"
        );
    }

    /// The test-script run on a response, which happens on the UI thread.
    /// Run with `--ignored --nocapture`.
    #[test]
    #[ignore = "bench: test-script run per response"]
    fn test_script_run_time() {
        let mut tab = crate::state::tabs::RequestTabState::new();
        tab.test_editor = NyawitEditor::new("test(\"ok\", status() == 200)", "js", false);
        let request = tab.to_request();
        let response = HttpResponse {
            status: 200,
            body: "{}".into(),
            ..Default::default()
        };
        let runs = 20;
        for (label, script) in [("no scripts", ""), ("one global test", "test(\"g\", true)")] {
            let start = std::time::Instant::now();
            for _ in 0..runs {
                std::hint::black_box(nyawit_core::script::run_tests(
                    Engine::shared(),
                    script,
                    &request,
                    &response,
                    None,
                ));
            }
            println!("{label}: {:?} per response", start.elapsed() / runs);
        }
    }

    #[test]
    fn a_timeout_too_short_to_use_is_reported_as_the_one_used() {
        let dir = TempDir::new("response-timeout");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        for (typed, used) in [(0, 30_000), (500, 30_000), (4_500, 4_500)] {
            state.default_timeout_ms = typed;
            assert_eq!(
                state.request_timeout(),
                std::time::Duration::from_millis(used)
            );
            assert_eq!(state.timeout_overridden(), typed != used);
        }
        state.default_timeout_ms = 500;
        let (generation, request) = send(&mut state);
        let result = HttpResult {
            tab_id: state.tabs.active_tab().id.clone(),
            env_id: None,
            request,
            response: HttpResponse {
                error: Some("Request timed out: operation timed out".into()),
                ..Default::default()
            },
        };
        let _ = handle(
            &mut state,
            AppMsg::HttpResponse {
                generation,
                result: Box::new(result),
            },
        );
        let failure = state
            .tabs
            .active_tab()
            .response_view
            .as_ref()
            .and_then(|v| v.failure.clone())
            .unwrap();
        assert_eq!(failure.title, "Timed out after 30 s");
    }

    #[test]
    fn history_keeps_what_was_sent_under_an_id_of_its_own() {
        let dir = TempDir::new("response-history");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state
            .tabs
            .active_tab_mut()
            .set_url("https://sent.example/a".to_owned());
        for _ in 0..2 {
            let (generation, request) = send(&mut state);
            state
                .tabs
                .active_tab_mut()
                .set_url("https://edited.example/b".to_owned());
            respond(&mut state, generation, request, None);
            state
                .tabs
                .active_tab_mut()
                .set_url("https://sent.example/a".to_owned());
        }
        let [newer, older] = &state.history[..2] else {
            panic!("two entries")
        };
        assert_eq!(newer.url, "https://sent.example/a");
        assert_ne!(newer.id, older.id);
        assert_ne!(newer.id, state.tabs.active_tab().id);
    }
}

#[cfg(test)]
mod watcher_tests {
    use super::*;
    use crate::test_support::TempDir;

    /// (dirty tab, dialog, conflicts, writable, git busy) -> decision.
    #[test]
    fn the_reload_policy_defers_then_notifies_then_reloads() {
        use WatcherDecision::*;
        assert_eq!(watcher_decision(false, false, false, true, false), Reload);
        assert_eq!(
            watcher_decision(true, false, false, true, false),
            NotifyDirtyTabs
        );
        // Every deferring condition wins over reload and over the notice.
        for args in [
            (false, true, false, true, false),
            (true, true, false, true, false),
            (false, false, true, true, false),
            (true, false, true, true, false),
            (false, false, false, false, false),
            (true, false, false, false, false),
            (false, false, false, true, true),
            (true, false, false, true, true),
        ] {
            assert_eq!(
                watcher_decision(args.0, args.1, args.2, args.3, args.4),
                Defer,
                "{args:?}"
            );
        }
    }

    /// A state whose workspace folder holds one collection file, edited
    /// externally after being written.
    fn externally_renamed_collection() -> (AppState, TempDir) {
        let dir = TempDir::new("watcher-handler");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        // Create through the real path so the collection is a folder
        // collection on disk, then name it as the tests expect.
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::NewCollection),
        );
        state.collections[0].name = "Watch Me".into();
        crate::app::boot::persist_workspace_folders(&mut state);
        state.session_dirty = false;
        let file = std::fs::read_dir(state.workspace_dir.join("collections"))
            .unwrap()
            .flatten()
            .map(|entry| entry.path().join("opencollection.yml"))
            .find(|path| path.exists())
            .expect("the collection file was written");
        let text = std::fs::read_to_string(&file)
            .unwrap()
            .replace("Watch Me", "Externally Renamed");
        std::fs::write(&file, text).unwrap();
        (state, dir)
    }

    fn report_disk_change(state: &mut AppState) {
        let msg = AppMsg::WorkspaceFilesChanged {
            dir: state.workspace_dir.clone(),
            changed: 1,
        };
        let _ = crate::app::update::update(state, Message::App(msg));
    }

    #[test]
    fn a_disk_change_reloads_when_no_tab_is_dirty() {
        let (mut state, _dir) = externally_renamed_collection();
        report_disk_change(&mut state);
        assert_eq!(state.collections.len(), 1);
        assert_eq!(state.collections[0].name, "Externally Renamed");
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.contains("reloaded"), "{status}");
        assert!(!state.session_dirty, "the reload is not an edit to save");
    }

    #[test]
    fn a_dirty_tab_keeps_its_edits_and_is_told_once() {
        let (mut state, _dir) = externally_renamed_collection();
        state.tabs.active_tab_mut().modified = true;
        report_disk_change(&mut state);
        assert_eq!(
            state.collections[0].name, "Watch Me",
            "the external edit was not loaded over unsaved edits"
        );
        assert_eq!(
            state.status_message.as_deref(),
            Some(FILES_CHANGED_ON_DISK_NOTICE)
        );
        assert!(state.tabs.active_tab().modified);

        // The watcher re-reports while the change stays unloaded; the
        // notice must not be re-set (or anything else change) each time.
        report_disk_change(&mut state);
        assert_eq!(state.collections[0].name, "Watch Me");
        assert_eq!(
            state.status_message.as_deref(),
            Some(FILES_CHANGED_ON_DISK_NOTICE)
        );
    }

    #[test]
    fn an_open_dialog_defers_the_reload_silently() {
        let (mut state, _dir) = externally_renamed_collection();
        state.palette_open = true;
        report_disk_change(&mut state);
        assert_eq!(
            state.collections[0].name, "Watch Me",
            "nothing reloads under a dialog"
        );
        assert_eq!(state.status_message, None);

        // Once the dialog closes, the next report reloads — the change
        // was never consumed from the index by deferring.
        state.palette_open = false;
        report_disk_change(&mut state);
        assert_eq!(state.collections[0].name, "Externally Renamed");
    }

    #[test]
    fn an_open_small_menu_defers_the_reload_until_it_closes() {
        let (mut state, _dir) = externally_renamed_collection();
        let collection_id = state.collections[0].id.clone();
        state.sidebar.context_menu = Some(collection_id);
        report_disk_change(&mut state);
        assert_eq!(
            state.collections[0].name, "Watch Me",
            "nothing reloads under a menu"
        );
        assert!(state.sidebar.context_menu.is_some(), "the menu stays open");
        assert_eq!(state.status_message, None);

        state.sidebar.context_menu = None;
        report_disk_change(&mut state);
        assert_eq!(state.collections[0].name, "Externally Renamed");
    }

    #[test]
    fn a_reload_keeps_the_live_tabs() {
        let (mut state, _dir) = externally_renamed_collection();
        let tab_ids: Vec<String> = state.tabs.tabs.iter().map(|t| t.id.clone()).collect();
        report_disk_change(&mut state);
        assert_eq!(state.collections[0].name, "Externally Renamed");
        let after: Vec<String> = state.tabs.tabs.iter().map(|t| t.id.clone()).collect();
        assert_eq!(
            after, tab_ids,
            "the reload does not replace the live tabs with the snapshot's"
        );
    }

    #[test]
    fn a_reload_keeps_settings_expansion_scroll_and_the_dirty_flag() {
        let (mut state, _dir) = externally_renamed_collection();
        state.theme_idx = 3;
        let collection_id = state.collections[0].id.clone();
        state.sidebar.expanded.insert(collection_id.clone());
        state.sidebar.tree_scroll = 123.0;
        state.session_dirty = true;
        report_disk_change(&mut state);
        assert_eq!(state.collections[0].name, "Externally Renamed");
        assert_eq!(
            state.theme_idx, 3,
            "settings are live state, not last save's snapshot"
        );
        assert!(
            state.sidebar.expanded.contains(&collection_id),
            "the tree stays expanded"
        );
        assert_eq!(
            state.sidebar.tree_scroll, 123.0,
            "the tree does not jump to the top"
        );
        assert!(state.session_dirty, "an owed manual save stays owed");
    }

    #[test]
    fn a_change_in_a_collection_folder_reloads_through_the_workspace() {
        let dir = TempDir::new("watcher-folder");
        let data_dir = dir.path().join("data");
        let folder = dir.path().join("shared").join("demo");
        nyawit_store::collection_folder::create(&folder, "Demo").unwrap();
        let file = folder.join("login.yml");
        std::fs::write(
            &file,
            "info:\n  name: Login\n  type: http\n  seq: 1\n\nhttp:\n  method: POST\n  url: https://x.io/login\n",
        )
        .unwrap();
        // The registry is scoped to the active workspace's state dir.
        let first = crate::app::boot::load(data_dir.clone());
        let registry_dir =
            crate::app::boot::collection_registry_dir(&data_dir, &first.workspace_dir);
        drop(first);
        let mut registry =
            nyawit_store::CollectionFolderRegistry::load_or_create(&registry_dir).unwrap();
        registry.open(&folder, "Demo").unwrap();
        drop(registry);

        let mut state = crate::app::boot::load(data_dir);
        let collection = state
            .collections
            .iter()
            .find(|c| c.name == "Demo")
            .expect("merged")
            .clone();
        assert_eq!(state.requests[&collection.id][0].name, "Login");

        let text = std::fs::read_to_string(&file)
            .unwrap()
            .replace("Login", "Externally Logged");
        std::fs::write(&file, text).unwrap();
        let msg = AppMsg::WorkspaceFilesChanged {
            dir: folder.clone(),
            changed: 1,
        };
        let _ = crate::app::update::update(&mut state, Message::App(msg));

        assert_eq!(
            state.requests[&collection.id][0].name, "Externally Logged",
            "the folder's external edit was reloaded"
        );
        assert!(!state.session_dirty, "the reload is not an edit to save");
    }

    #[test]
    fn a_change_reported_for_another_workspace_is_ignored() {
        let (mut state, _dir) = externally_renamed_collection();
        let msg = AppMsg::WorkspaceFilesChanged {
            dir: state.workspace_dir.join("elsewhere"),
            changed: 1,
        };
        let _ = crate::app::update::update(&mut state, Message::App(msg));
        assert_eq!(state.collections[0].name, "Watch Me");
        assert_eq!(state.status_message, None);
    }
}

#[cfg(test)]
mod exit_tests {
    use super::*;
    use crate::state::git::GitJob;
    use crate::test_support::TempDir;

    #[test]
    fn the_process_ends_at_once_only_while_nothing_else_writes() {
        let dir = TempDir::new("fast-exit");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        assert!(nothing_left_to_write(&state));

        state.git.jobs.push(GitJob::Refresh);
        assert!(
            !nothing_left_to_write(&state),
            "a git job may be writing the working tree"
        );
    }

    /// A workspace with one saved request open in a tab, as after boot.
    fn state_with_open_request(label: &str) -> (AppState, TempDir) {
        let dir = TempDir::new(label);
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let mut request = SavedRequest::new_in("col".to_owned(), "Health".to_owned());
        request.id = "req".to_owned();
        request.url = "{{url}}/api/health?verbose=1".to_owned();
        state
            .requests
            .insert("col".to_owned(), vec![request.clone()]);
        state.tabs.open_request(&request);
        (state, dir)
    }

    fn close_window(state: &mut AppState) {
        let _ = crate::app::update::update(
            state,
            Message::App(AppMsg::WindowCloseRequested(iced::window::Id::unique())),
        );
    }

    #[test]
    fn closing_without_changes_never_asks_to_save() {
        let (mut state, _dir) = state_with_open_request("close-clean");
        // The reported bug: the tab carries a stale dirty flag (set by a
        // same-value edit, or restored from the saved session) although
        // its content is exactly what is on disk.
        state.tabs.active_tab_mut().modified = true;

        close_window(&mut state);

        assert!(!state.quit_confirm, "no quit prompt for an unchanged tab");
        assert_eq!(state.close_confirm_tab, None, "no close prompt either");
        assert!(
            !state.tabs.active_tab().modified,
            "the stale flag is cleared against the file on disk"
        );
    }

    #[test]
    fn a_restored_tab_with_duplicates_and_a_stale_link_closes_clean() {
        // The reported session: several same-named "{{url}}cookies"
        // requests in the collection, the open tab restored from the
        // session with a link from before file-place identity (so it
        // resolves to nothing) and a stale dirty flag. Its header row
        // carries the id from the previous boot; the copies read back
        // from disk carry fresh row ids, as collection files hold none.
        let dir = TempDir::new("close-cookies");
        let mut state = crate::app::boot::load(dir.path().join("data"));
        let cookie = |id: &str, row_id: &str| {
            let mut request =
                SavedRequest::new_in("servertest".to_owned(), "{{url}}cookies".to_owned());
            request.id = id.to_owned();
            request.url = "{{url}}cookies".to_owned();
            request.headers = vec![crate::domain::request::KeyValue {
                id: row_id.to_owned(),
                key: "Cookie".to_owned(),
                value: "session=abc".to_owned(),
                enabled: true,
            }];
            request
        };
        let original = cookie("oc-aaa", "row-from-last-boot");
        state.requests.insert(
            "servertest".to_owned(),
            vec![
                cookie("oc-aaa", "fresh-row-1"),
                cookie("oc-bbb", "fresh-row-2"),
                cookie("oc-ccc", "fresh-row-3"),
            ],
        );
        state.tabs.open_request(&original);
        let tab = state.tabs.active_tab_mut();
        tab.saved_as = Some((
            "legacy-collection-uuid".into(),
            "legacy-request-uuid".into(),
        ));
        tab.modified = true;
        // Through the session snapshot, as a restart restores it.
        let snap: crate::state::tabs::TabSnapshot = (&*tab).into();
        let restored = crate::state::tabs::RequestTabState::from_snapshot(snap);
        state.tabs.tabs = vec![restored];
        state.tabs.active = 0;

        close_window(&mut state);

        assert!(!state.quit_confirm, "no quit prompt for an unchanged tab");
        assert_eq!(state.close_confirm_tab, None, "no close prompt either");
        assert!(state.save_dialog.is_none(), "no location dialog either");
        let tab = state.tabs.active_tab();
        assert!(!tab.modified, "the stale flag is cleared against its file");
        assert_eq!(
            tab.saved_as.as_ref().map(|(c, _)| c.as_str()),
            Some("servertest"),
            "the tab reattached to its collection instead of staying a draft"
        );
    }

    #[test]
    fn closing_with_a_real_edit_still_asks_to_save() {
        let (mut state, _dir) = state_with_open_request("close-dirty");
        let tab = state.tabs.active_tab_mut();
        tab.set_url("{{url}}/api/changed".to_owned());
        tab.modified = true;

        close_window(&mut state);

        assert_eq!(
            state.close_confirm_tab.as_deref(),
            Some(state.tabs.active_tab().id.as_str()),
            "a real edit still gets the save prompt"
        );
        assert!(state.tabs.active_tab().modified);
    }

    #[test]
    fn closing_after_a_failed_save_still_asks() {
        let (mut state, _dir) = state_with_open_request("close-save-failed");
        // The queued store write failed: the bucket already holds
        // the edit, so the tab matches it — but disk does not, and
        // quit must not treat the tab as clean.
        let tab_id = state.tabs.active_tab().id.clone();
        state.save_failed_tabs.insert(tab_id);
        close_window(&mut state);
        assert_eq!(
            state.close_confirm_tab.as_deref(),
            Some(state.tabs.active_tab().id.as_str()),
            "a failed save keeps the close prompt"
        );
        assert!(state.tabs.active_tab().modified);
    }
}
