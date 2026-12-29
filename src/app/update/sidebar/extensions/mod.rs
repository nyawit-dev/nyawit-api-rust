//! Extensions panel actions, split into focused submodules:
//! - [`install`]: catalog fetch, default downloads, cleanup, download callback.
//! - [`runtime`]: centralized [`reconcile`], health checks, data packs, chrome
//!   slots, metadata cache, and v0.4 `run-action` execution.
//! - [`local`]: dev/local extension folder install and polling reload.
//! - [`settings`]: extension settings, auth overrides, allowlists, and stores.
//! - [`confirm`] / [`maintenance`]: exclusive approval dialogs, repair, and
//!   periodic auto-update sweeps.

use crate::app::AppState;
use crate::message::{ExtensionDownloadFailure, Message, SidebarMsg};
use crate::ui::sidebar::extensions::{self as ext_ui, ApplyRefused, ExtConfirm, ExtTab};

// Store, catalog, install, confirmation, maintenance, and local dev handlers.
#[path = "lifecycle/catalog.rs"]
mod catalog;
#[path = "lifecycle/confirm.rs"]
mod confirm;
#[path = "lifecycle/install.rs"]
mod install;
#[path = "lifecycle/local.rs"]
mod local;
#[path = "lifecycle/maintenance.rs"]
mod maintenance;

// Runtime reconciliation, data packs, chrome slots, and extension settings.
#[path = "runtime/data.rs"]
mod data;
#[path = "runtime/runtime.rs"]
mod runtime;
#[path = "runtime/settings.rs"]
mod settings;

pub(crate) use catalog::fetch_catalog_task;
use catalog::{catalog_ready, fetch_store_catalogs_task, store_catalogs_ready};
use confirm::{ask_local_install, confirm, pick_local_folder};
pub(crate) use data::{apply_data_extensions, refresh_component_slots};
pub(crate) use install::{auto_update_task, cleanup_task, defaults_task};
use install::{defaults_ready, download_ready};
use maintenance::{
    auto_update_catalog_ready, auto_update_tick, maintenance_ready, repair_asked, start_maintenance,
};
pub(crate) use runtime::reconcile;
use runtime::{
    active_candidates, build_v04_context, cache_extension_metadata, corrupt_reason, refresh_health,
    try_run_v04_command,
};

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn notify_outside(state: &mut AppState, text: String) {
    state.status_message = Some(text);
}

fn notify_corrupt(state: &mut AppState, newly: Vec<(String, String, String)>) {
    for (_id, name, reason) in newly {
        notify_outside(
            state,
            format!(
                "Extension {name} is corrupt: {reason}. Open Extensions and use Repair / reinstall to restore it."
            ),
        );
    }
}

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) -> iced::Task<Message> {
    if state.sidebar.extension_confirm.is_some()
        && matches!(
            msg,
            SidebarMsg::ExtensionVersionChosen(..)
                | SidebarMsg::ExtensionInstallAsked(_)
                | SidebarMsg::ExtensionUpdateAsked(_)
                | SidebarMsg::ExtensionUninstallAsked(_)
                | SidebarMsg::ExtensionPinToggled(_)
                | SidebarMsg::ExtensionRollback(_)
                | SidebarMsg::ExtensionToggled(_)
                | SidebarMsg::ExtensionStoreAdded
                | SidebarMsg::ExtensionStoreToggled(_)
                | SidebarMsg::ExtensionStoreRemoveAsked(_)
                | SidebarMsg::ExtensionRepairAsked(_)
                | SidebarMsg::ExtensionLocalPickAsked
                | SidebarMsg::ExtensionLocalInstallAsked
        )
    {
        notice(
            state,
            "Finish or cancel the confirmation already open first; nothing else was changed."
                .to_owned(),
        );
        return iced::Task::none();
    }
    match msg {
        SidebarMsg::ExtensionStoreCatalogsReady(results) => {
            return store_catalogs_ready(state, results);
        }
        SidebarMsg::ExtensionLocalPathChanged(path) => local::local_path_changed(state, path),
        SidebarMsg::ExtensionLocalPickAsked => return pick_local_folder(),
        SidebarMsg::ExtensionLocalFolderPicked(folder) => local::local_folder_picked(state, folder),
        SidebarMsg::ExtensionLocalInstallAsked => local::local_install_asked(state),
        SidebarMsg::ExtensionLocalPollTick => local::local_poll_tick(state),
        SidebarMsg::ExtensionRepairAsked(id) => return repair_asked(state, &id),
        SidebarMsg::ExtensionAutoUpdateTick => return auto_update_tick(state),
        SidebarMsg::ExtensionAutoUpdateCatalogReady(result) => {
            return auto_update_catalog_ready(state, result);
        }
        SidebarMsg::ExtensionMaintenanceReady(result) => maintenance_ready(state, result),
        SidebarMsg::ExtensionDefaultsReady(result) => defaults_ready(state, result),
        SidebarMsg::ExtensionDownloadReady(result) => download_ready(state, result),
        SidebarMsg::ExtensionSafeModeToggled => {
            if state.extension_ui.installed.safe_mode() {
                state.extension_ui.installed.exit_safe_mode();
                toast(
                    state,
                    "Safe mode off; enabled extensions are active again.".to_owned(),
                );
            } else {
                state.extension_ui.installed.enter_safe_mode();
                state.sidebar.extension_panels.clear();
                state.sidebar.extension_workspace_tabs.clear();
                state.sidebar.active_extension_tab = None;
                state.sidebar.extension_settings_view = None;
                state.sidebar.extension_ui_panel = None;
                state.sidebar.extension_ops =
                    crate::state::extensions::ExtensionOpTracker::default();
                let close_tasks: Vec<iced::Task<Message>> = state
                    .sidebar
                    .extension_windows
                    .drain(..)
                    .map(|w| iced::window::close(w.window_id))
                    .collect();
                toast(
                    state,
                    "Safe mode on; third-party extensions are off. Your switches are kept."
                        .to_owned(),
                );
                let _ = reconcile(state, None);
                return iced::Task::batch(close_tasks);
            }
            let _ = reconcile(state, None);
        }
        SidebarMsg::ExtensionTabChanged(tab) => {
            state.sidebar.extension_tab = tab;
            state.sidebar.extension_confirm = None;
            state.sidebar.extension_notice = None;
            state.extension_ui.pending_repair = None;
            let restore = match tab {
                ExtTab::Installed if state.sidebar.ext_installed_scroll > 0.0 => {
                    iced::widget::operation::scroll_to(
                        ext_ui::EXT_INSTALLED_ID,
                        iced::widget::operation::AbsoluteOffset {
                            x: Some(0.0),
                            y: Some(state.sidebar.ext_installed_scroll),
                        },
                    )
                }
                ExtTab::Marketplace if state.sidebar.ext_marketplace_scroll > 0.0 => {
                    iced::widget::operation::scroll_to(
                        ext_ui::EXT_MARKETPLACE_ID,
                        iced::widget::operation::AbsoluteOffset {
                            x: Some(0.0),
                            y: Some(state.sidebar.ext_marketplace_scroll),
                        },
                    )
                }
                _ => iced::Task::none(),
            };
            if matches!(tab, ExtTab::Marketplace | ExtTab::Stores) {
                return iced::Task::batch([restore, fetch_catalog_task(state)]);
            }
            return restore;
        }
        SidebarMsg::ExtensionCatalogRefreshAsked => {
            return fetch_store_catalogs_task(state);
        }
        SidebarMsg::ExtensionDetailClosed => {
            state.extension_ui.pending_repair = None;
            state.sidebar.extension_selected = None;
            state.sidebar.extension_confirm = None;
            state.sidebar.extension_version_choice = None;
            state.sidebar.extension_ui_panel = None;
            if state.sidebar.extension_tab == ExtTab::Marketplace {
                return fetch_catalog_task(state);
            }
        }
        SidebarMsg::ExtensionWorkspaceViewOpen {
            extension_id,
            view_id,
            title,
        } => {
            cache_extension_metadata(state, &extension_id);
            let placement = state
                .sidebar
                .extension_views_schema
                .get(&extension_id)
                .and_then(|views| views.iter().find(|v| v.id == view_id))
                .and_then(nyawit_extensions::ContributedView::placement)
                .unwrap_or(nyawit_extensions::ViewPlacement::Tab);
            // Enforce placement-specific permissions when an installed record exists.
            if let Some(record) = state.extension_ui.installed(&extension_id) {
                if !state
                    .extension_ui
                    .installed
                    .effective_enabled(&extension_id)
                {
                    notice(
                        state,
                        format!("Extension {extension_id} is disabled or in safe mode."),
                    );
                    return iced::Task::none();
                }
                if nyawit_extensions::is_extension_quarantined(&extension_id) {
                    notice(
                        state,
                        format!("Extension {extension_id} is quarantined after repeated errors."),
                    );
                    return iced::Task::none();
                }
                if state.extension_ui.corrupt.contains_key(&extension_id) {
                    notice(
                        state,
                        format!("Extension {extension_id} is corrupt; repair it before opening."),
                    );
                    return iced::Task::none();
                }
                let required_perm = match placement {
                    nyawit_extensions::ViewPlacement::Window => {
                        nyawit_extensions::Permission::UiWindow
                    }
                    nyawit_extensions::ViewPlacement::Settings => {
                        nyawit_extensions::Permission::UiSettings
                    }
                    nyawit_extensions::ViewPlacement::Tab
                    | nyawit_extensions::ViewPlacement::Sidebar
                    | nyawit_extensions::ViewPlacement::Panel
                    | nyawit_extensions::ViewPlacement::Dialog => {
                        nyawit_extensions::Permission::UiPanel
                    }
                };
                if !record.granted_permissions.contains(&required_perm) {
                    nyawit_extensions::record_audit(
                        &extension_id,
                        "view.open.denied",
                        &format!(
                            "{view_id} ({}) missing {}",
                            placement.as_str(),
                            required_perm.as_str()
                        ),
                    );
                    notice(
                        state,
                        format!(
                            "Extension {extension_id} requires the `{}` permission to open a {} view.",
                            required_perm.as_str(),
                            placement.as_str()
                        ),
                    );
                    return iced::Task::none();
                }
            }
            if placement == nyawit_extensions::ViewPlacement::Tab {
                state.sidebar.extension_selected = None;
                state.sidebar.open_extension_workspace_tab(
                    extension_id.clone(),
                    view_id.clone(),
                    title,
                );
            } else if placement == nyawit_extensions::ViewPlacement::Settings {
                state.sidebar.extension_settings_view =
                    Some(crate::state::sidebar::OpenExtensionTab {
                        extension_id: extension_id.clone(),
                        view_id: view_id.clone(),
                        title,
                        tree: None,
                    });
                state.settings_page = Some(crate::ui::settings::Page::Extensions);
            } else if placement == nyawit_extensions::ViewPlacement::Window {
                let open_task = if let Some(existing) = state
                    .sidebar
                    .extension_windows
                    .iter_mut()
                    .find(|w| w.extension_id == extension_id && w.view_id == view_id)
                {
                    existing.title = title;
                    iced::window::gain_focus(existing.window_id)
                } else {
                    let (win_id, task) = iced::window::open(iced::window::Settings {
                        size: iced::Size::new(640.0, 480.0),
                        min_size: Some(iced::Size::new(360.0, 260.0)),
                        ..Default::default()
                    });
                    state.sidebar.extension_windows.push(
                        crate::state::sidebar::OpenExtensionWindow {
                            window_id: win_id,
                            extension_id: extension_id.clone(),
                            view_id: view_id.clone(),
                            title,
                            tree: None,
                        },
                    );
                    task.map(|_| Message::App(crate::message::AppMsg::Noop))
                };
                let ui_task = handle(
                    state,
                    SidebarMsg::ExtensionUiOpen {
                        extension_id,
                        view_id,
                    },
                );
                return iced::Task::batch([open_task, ui_task]);
            } else if let Some(open) = state
                .sidebar
                .extension_panels
                .iter_mut()
                .find(|panel| panel.extension_id == extension_id && panel.view_id == view_id)
            {
                open.title = title;
                open.placement = placement;
            } else {
                state
                    .sidebar
                    .extension_panels
                    .push(crate::state::sidebar::OpenExtensionPanel {
                        extension_id: extension_id.clone(),
                        view_id: view_id.clone(),
                        title,
                        placement,
                        tree: None,
                    });
            }
            return handle(
                state,
                SidebarMsg::ExtensionUiOpen {
                    extension_id,
                    view_id,
                },
            );
        }
        SidebarMsg::ExtensionPanelClosed {
            extension_id,
            view_id,
        } => {
            state
                .sidebar
                .extension_panels
                .retain(|panel| !(panel.extension_id == extension_id && panel.view_id == view_id));
        }
        SidebarMsg::ExtensionWorkspaceViewClosed => {
            if let Some((ext_id, view_id)) = state
                .sidebar
                .active_extension_workspace_tab()
                .map(|tab| (tab.extension_id.clone(), tab.view_id.clone()))
            {
                state
                    .sidebar
                    .close_extension_workspace_tab(&ext_id, &view_id);
                if let Some((panel_ext, panel_view, _)) = &state.sidebar.extension_ui_panel
                    && panel_ext == &ext_id
                    && panel_view == &view_id
                {
                    state.sidebar.extension_ui_panel = None;
                }
            }
        }
        SidebarMsg::ExtensionWorkspaceTabSelected {
            extension_id,
            view_id,
        } => {
            if let Some(pos) = state
                .sidebar
                .extension_workspace_tabs
                .iter()
                .position(|tab| tab.extension_id == extension_id && tab.view_id == view_id)
            {
                state.sidebar.extension_selected = None;
                state.sidebar.active_extension_tab = Some(pos);
            }
        }
        SidebarMsg::ExtensionWorkspaceTabClosed {
            extension_id,
            view_id,
        } => {
            state
                .sidebar
                .close_extension_workspace_tab(&extension_id, &view_id);
            if let Some((panel_ext, panel_view, _)) = &state.sidebar.extension_ui_panel
                && panel_ext == &extension_id
                && panel_view == &view_id
            {
                state.sidebar.extension_ui_panel = None;
            }
        }
        SidebarMsg::ExtensionSettingsViewClosed => {
            if let Some(view) = state.sidebar.extension_settings_view.take() {
                state
                    .sidebar
                    .extension_ops
                    .clear_view(&view.extension_id, &view.view_id);
            }
        }
        SidebarMsg::ExtensionUiOpen {
            extension_id,
            view_id,
        } => {
            let Some((_, granted)) = state
                .active_ui_extensions()
                .into_iter()
                .find(|(id, _)| id == &extension_id)
            else {
                state.sidebar.extension_notice =
                    Some(format!("UI extension {extension_id} is not active"));
                return iced::Task::none();
            };
            let surface = state
                .sidebar
                .extension_views_schema
                .get(&extension_id)
                .and_then(|vs| vs.iter().find(|v| v.id == view_id))
                .and_then(nyawit_extensions::ContributedView::placement)
                .map_or("tab", nyawit_extensions::ViewPlacement::as_str);
            let op = state
                .sidebar
                .extension_ops
                .begin((extension_id.clone(), view_id.clone()));
            let ext_dir = state.data_dir.join("extensions");
            let ctx = build_v04_context(state, &extension_id, surface, granted.clone());
            let vars = ctx.variables.clone();
            let ext_out = extension_id.clone();
            let view_out = view_id.clone();
            return iced::Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || {
                        if let Ok(v04) =
                            nyawit_extensions::load_v04_from_dir(&ext_dir, &extension_id, &granted)
                        {
                            return v04
                                .render_surface(&view_id, ctx)
                                .map(Some)
                                .map_err(|e| format!("v0.4 render_surface failed: {e}"));
                        }
                        let ext =
                            nyawit_extensions::load_ui_from_dir(&ext_dir, &extension_id, &granted)
                                .map_err(|e| format!("UI extension {extension_id}: {e}"))?;
                        ext.render_view(&view_id, &vars)
                            .map(Some)
                            .map_err(|e| format!("UI render_view failed: {e}"))
                    })
                    .await
                    .map_err(|e| format!("UI task failed: {e}"))
                    .and_then(|r| r)
                },
                move |tree| {
                    Message::Sidebar(SidebarMsg::ExtensionUiResult {
                        op,
                        extension_id: ext_out,
                        view_id: view_out,
                        tree,
                        actions: Vec::new(),
                    })
                },
            );
        }
        SidebarMsg::ExtensionUiEvent {
            extension_id,
            view_id,
            action_id,
        } => {
            let Some((_, granted)) = state
                .active_ui_extensions()
                .into_iter()
                .find(|(id, _)| id == &extension_id)
            else {
                state.sidebar.extension_notice =
                    Some(format!("UI extension {extension_id} is not active"));
                return iced::Task::none();
            };
            let surface = state
                .sidebar
                .extension_views_schema
                .get(&extension_id)
                .and_then(|vs| vs.iter().find(|v| v.id == view_id))
                .and_then(nyawit_extensions::ContributedView::placement)
                .map_or("tab", nyawit_extensions::ViewPlacement::as_str);
            let op = state
                .sidebar
                .extension_ops
                .begin((extension_id.clone(), view_id.clone()));
            let ext_dir = state.data_dir.join("extensions");
            let ctx = build_v04_context(state, &extension_id, surface, granted.clone());
            let vars = ctx.variables.clone();
            let ext_out = extension_id.clone();
            let view_out = view_id.clone();
            return iced::Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || {
                        let (event_action, event_payload) = match action_id.split_once(':') {
                            Some((act, val)) => (act.to_owned(), Some(val.to_owned())),
                            None => (action_id, None),
                        };
                        let event = nyawit_extensions::UiEvent {
                            view_id: view_id.clone(),
                            action_id: event_action,
                            payload: event_payload,
                        };
                        if let Ok(v04) =
                            nyawit_extensions::load_v04_from_dir(&ext_dir, &extension_id, &granted)
                        {
                            let actions = v04
                                .handle_ui_event(&event, ctx.clone())
                                .map_err(|e| format!("v0.4 handle_ui_event failed: {e}"))?;
                            let tree = v04.render_surface(&view_id, ctx).ok();
                            return Ok((tree, actions));
                        }
                        let ext =
                            nyawit_extensions::load_ui_from_dir(&ext_dir, &extension_id, &granted)
                                .map_err(|e| format!("UI extension {extension_id}: {e}"))?;
                        let tree = match ext.on_ui_event(&event, &vars) {
                            Ok(Some(tree)) => Ok(Some(tree)),
                            Ok(None) => ext
                                .render_view(&view_id, &vars)
                                .map(Some)
                                .map_err(|e| format!("UI render_view failed: {e}")),
                            Err(e) => Err(format!("UI on_ui_event failed: {e}")),
                        }?;
                        Ok((tree, Vec::new()))
                    })
                    .await
                    .map_err(|e| format!("UI task failed: {e}"))
                    .and_then(|r| r)
                },
                move |res| match res {
                    Ok((tree, actions)) => Message::Sidebar(SidebarMsg::ExtensionUiResult {
                        op,
                        extension_id: ext_out,
                        view_id: view_out,
                        tree: Ok(tree),
                        actions,
                    }),
                    Err(err) => Message::Sidebar(SidebarMsg::ExtensionUiResult {
                        op,
                        extension_id: ext_out,
                        view_id: view_out,
                        tree: Err(err),
                        actions: Vec::new(),
                    }),
                },
            );
        }
        SidebarMsg::ExtensionUiResult {
            op,
            extension_id,
            view_id,
            tree,
            actions,
        } => {
            let key = (extension_id.clone(), view_id.clone());
            match tree {
                Ok(maybe_tree) => {
                    if !state.sidebar.extension_ops.finish_ok(op, &key) {
                        return iced::Task::none();
                    }
                    nyawit_extensions::record_extension_success(&extension_id);
                    if let Some(tree) = maybe_tree {
                        for tab in &mut state.sidebar.extension_workspace_tabs {
                            if tab.extension_id == extension_id && tab.view_id == view_id {
                                tab.tree = Some(tree.clone());
                            }
                        }
                        if let Some(sv) = &mut state.sidebar.extension_settings_view
                            && sv.extension_id == extension_id
                            && sv.view_id == view_id
                        {
                            sv.tree = Some(tree.clone());
                        }
                        for panel in &mut state.sidebar.extension_panels {
                            if panel.extension_id == extension_id && panel.view_id == view_id {
                                panel.tree = Some(tree.clone());
                            }
                        }
                        for win in &mut state.sidebar.extension_windows {
                            if win.extension_id == extension_id && win.view_id == view_id {
                                win.tree = Some(tree.clone());
                            }
                        }
                        state.sidebar.extension_ui_panel =
                            Some((extension_id.clone(), view_id.clone(), tree));
                    }
                    if !actions.is_empty() {
                        return handle(
                            state,
                            SidebarMsg::ExtensionUiActionsReady {
                                extension_id,
                                title: view_id,
                                actions,
                            },
                        );
                    }
                }
                Err(err) => {
                    if !state
                        .sidebar
                        .extension_ops
                        .finish_err(op, &key, err.clone())
                    {
                        return iced::Task::none();
                    }
                    nyawit_extensions::record_extension_failure(&extension_id, &err);
                    state.sidebar.extension_notice = Some(err);
                }
            }
        }
        SidebarMsg::ExtensionReportBug(ext_id) => {
            let version = state
                .extension_ui
                .installed(&ext_id)
                .map_or_else(|| "unknown".to_owned(), |r| r.version.to_string());
            let logs = nyawit_extensions::recent_extension_logs(&ext_id);
            let url = nyawit_extensions::build_bug_report_url(
                nyawit_extensions::OFFICIAL_STORE_URL,
                &ext_id,
                &version,
                env!("CARGO_PKG_VERSION"),
                &logs,
            );
            if let Err(err) = open::that_detached(&url) {
                state.sidebar.extension_notice = Some(format!("Couldn't open bug report: {err}"));
            }
        }
        SidebarMsg::ExtensionCommandTriggered {
            extension_id,
            command_id,
            title,
        } => {
            cache_extension_metadata(state, &extension_id);
            state.sidebar.panel = crate::message::SidebarPanel::Extensions;
            state.sidebar.extension_selected = Some(extension_id.clone());
            // Prefer opening a contributed view explicitly bound to this command.
            if let Some((view_id, view_title)) = state
                .sidebar
                .extension_views_schema
                .get(&extension_id)
                .and_then(|views| {
                    views
                        .iter()
                        .find(|v| v.command.as_deref() == Some(command_id.as_str()))
                })
                .map(|v| (v.id.clone(), v.title.clone()))
            {
                return handle(
                    state,
                    SidebarMsg::ExtensionWorkspaceViewOpen {
                        extension_id,
                        view_id,
                        title: view_title,
                    },
                );
            }
            if let Some(task) = try_run_v04_command(state, &extension_id, &command_id, &title) {
                return task;
            }
            state.status_message = Some(format!("Extension command: {title} ({command_id})"));
            if state
                .active_ui_extensions()
                .iter()
                .any(|(id, _)| id == &extension_id)
            {
                return handle(
                    state,
                    SidebarMsg::ExtensionUiOpen {
                        extension_id,
                        view_id: "default".to_owned(),
                    },
                );
            }
        }
        SidebarMsg::ExtensionUiActionsReady {
            extension_id,
            title,
            actions,
        } => {
            if nyawit_extensions::validate_ui_actions(&actions).is_err() {
                notice(state, format!("{title}: rejected invalid UI actions"));
                return iced::Task::none();
            }
            let mut tasks: Vec<iced::Task<Message>> = Vec::new();
            let mut summary: Vec<String> = Vec::new();
            for action in actions {
                match action {
                    nyawit_extensions::UiAction::Notify(msg) => {
                        if !msg.trim().is_empty() {
                            summary.push(msg);
                        }
                    }
                    nyawit_extensions::UiAction::OpenView {
                        view_id,
                        location: _,
                    } => {
                        cache_extension_metadata(state, &extension_id);
                        let view_title = state
                            .sidebar
                            .extension_views_schema
                            .get(&extension_id)
                            .and_then(|vs| vs.iter().find(|v| v.id == view_id))
                            .map_or_else(|| view_id.clone(), |v| v.title.clone());
                        tasks.push(handle(
                            state,
                            SidebarMsg::ExtensionWorkspaceViewOpen {
                                extension_id: extension_id.clone(),
                                view_id,
                                title: view_title,
                            },
                        ));
                    }
                    nyawit_extensions::UiAction::CloseView(view_id) => {
                        state
                            .sidebar
                            .extension_ops
                            .clear_view(&extension_id, &view_id);
                        state
                            .sidebar
                            .extension_panels
                            .retain(|p| !(p.extension_id == extension_id && p.view_id == view_id));
                        if state
                            .sidebar
                            .extension_settings_view
                            .as_ref()
                            .is_some_and(|sv| {
                                sv.extension_id == extension_id && sv.view_id == view_id
                            })
                        {
                            state.sidebar.extension_settings_view = None;
                        }
                        state
                            .sidebar
                            .close_extension_workspace_tab(&extension_id, &view_id);
                        if state
                            .sidebar
                            .extension_ui_panel
                            .as_ref()
                            .is_some_and(|(eid, vid, _)| eid == &extension_id && vid == &view_id)
                        {
                            state.sidebar.extension_ui_panel = None;
                        }
                        let mut keep_windows = Vec::new();
                        for win in state.sidebar.extension_windows.drain(..) {
                            if win.extension_id == extension_id && win.view_id == view_id {
                                tasks.push(iced::window::close(win.window_id));
                            } else {
                                keep_windows.push(win);
                            }
                        }
                        state.sidebar.extension_windows = keep_windows;
                    }
                    nyawit_extensions::UiAction::RefreshView(view_id) => {
                        tasks.push(handle(
                            state,
                            SidebarMsg::ExtensionUiOpen {
                                extension_id: extension_id.clone(),
                                view_id,
                            },
                        ));
                    }
                    nyawit_extensions::UiAction::SetSetting { key, value } => {
                        cache_extension_metadata(state, &extension_id);
                        let declared = state
                            .sidebar
                            .extension_settings_schema
                            .get(&extension_id)
                            .is_some_and(|schema| schema.iter().any(|s| s.key == key));
                        if declared {
                            state
                                .extension_ui
                                .settings_values
                                .entry(extension_id.clone())
                                .or_default()
                                .insert(key.clone(), value);
                            state.session_dirty = true;
                            state.session_autosave_pending = true;
                            summary.push(format!("updated setting {key}"));
                        }
                    }
                    nyawit_extensions::UiAction::OpenUrl(url) => {
                        if url.starts_with("https://") {
                            let _ = open::that_detached(&url);
                        }
                    }
                    nyawit_extensions::UiAction::CopyText(text) => {
                        summary.push(format!("copied {} chars", text.len()));
                        tasks.push(iced::clipboard::write(text));
                    }
                }
            }
            let msg = if summary.is_empty() {
                format!("{title}: done")
            } else {
                format!("{title}: {}", summary.join(" · "))
            };
            notice(state, msg);
            return iced::Task::batch(tasks);
        }
        SidebarMsg::ExtensionUiInputChanged {
            extension_id,
            view_id,
            action_id,
            value,
        } => {
            state
                .sidebar
                .extension_ui_inputs
                .insert((extension_id, view_id, action_id), value);
        }
        SidebarMsg::ExtensionNoticeSet(text) => notice(state, text),
        SidebarMsg::ExtensionSelected(id) => select(state, id),
        SidebarMsg::ExtensionToggled(id) => return toggle_extension(state, &id),
        SidebarMsg::ExtensionVersionChosen(id, version) => {
            if state.extension_ui.market_entry(&id).is_some_and(|entry| {
                entry
                    .version(version)
                    .is_some_and(nyawit_extensions::CatalogVersion::installable)
            }) {
                if state.sidebar.extension_selected.as_deref() != Some(id.as_str()) {
                    state.sidebar.extension_notice = None;
                }
                state.sidebar.extension_selected = Some(id.clone());
                state.sidebar.extension_version_choice = Some((id, version));
            }
        }
        SidebarMsg::ExtensionInstallAsked(id) => {
            let version = chosen_version(state, &id);
            ask_plan(state, &id, false, |ui| ui.prepare_install(&id, version));
        }
        SidebarMsg::ExtensionUpdateAsked(id) => {
            let Some(release) = state.extension_ui.update_available(&id).map(|r| r.version) else {
                let name = display_name(state, &id);
                notice(
                    state,
                    if state.extension_ui.installed(&id).is_some() {
                        format!("{name} is already at the latest version its store offers.")
                    } else {
                        format!("{name} is not installed.")
                    },
                );
                return iced::Task::none();
            };
            ask_plan(state, &id, false, |ui| {
                ui.prepare_install(&id, Some(release))
            });
        }
        SidebarMsg::ExtensionRollback(id) => {
            ask_plan(state, &id, true, |ui| ui.prepare_rollback(&id));
        }
        SidebarMsg::ExtensionUninstallAsked(id) => {
            if state.extension_ui.extension_busy(&id) {
                notice(
                    state,
                    "That extension is being downloaded, repaired or updated right now; wait for it to finish before uninstalling."
                        .to_owned(),
                );
            } else if ext_ui::builtin(&id).is_some() {
                notice(
                    state,
                    "Built-in extensions cannot be uninstalled; switch it off instead.".to_owned(),
                );
            } else if let Some(record) = state.extension_ui.installed(&id).cloned() {
                if state.sidebar.extension_selected.as_deref() != Some(id.as_str()) {
                    state.sidebar.extension_notice = None;
                    if state
                        .sidebar
                        .extension_version_choice
                        .as_ref()
                        .is_some_and(|(chosen_id, _)| chosen_id != &id)
                    {
                        state.sidebar.extension_version_choice = None;
                    }
                }
                state.sidebar.extension_selected = Some(id);
                state.sidebar.extension_confirm = Some(ExtConfirm::Uninstall {
                    record: Box::new(record),
                });
            }
        }
        SidebarMsg::ExtensionConfirmConfirmed => return confirm(state),
        SidebarMsg::ExtensionConfirmCancelled => {
            state.sidebar.extension_confirm = None;
        }
        SidebarMsg::ExtensionPinToggled(id) => match state.extension_ui.toggle_pin(&id) {
            Ok(pinned) => {
                let name = display_name(state, &id);
                toast(
                    state,
                    pinned.map_or_else(
                        || format!("{name} unpinned; automatic updates may apply again."),
                        |version| {
                            format!(
                                "{name} pinned to v{version}; automatic updates are blocked, a manual update you approve still works and moves the pin."
                            )
                        },
                    ),
                );
            }
            Err(error) => notice(state, error),
        },
        SidebarMsg::ExtensionStoreNameChanged(name) => {
            state.sidebar.extension_store_name = name;
            state.sidebar.extension_store_error = None;
        }
        SidebarMsg::ExtensionStoreUrlChanged(url) => {
            state.sidebar.extension_store_url = url;
            state.sidebar.extension_store_error = None;
        }
        SidebarMsg::ExtensionStorePinnedKeyChanged(key) => {
            state.sidebar.extension_store_pinned_key = key;
            state.sidebar.extension_store_error = None;
        }
        SidebarMsg::ExtensionStoreAdded => return settings::store_added(state),
        SidebarMsg::ExtensionStoreToggled(id) => return settings::store_toggled(state, &id),
        SidebarMsg::ExtensionStoreRemoveAsked(id) => settings::store_remove_asked(state, &id),
        SidebarMsg::ExtensionChannelChanged(channel) => {
            state.sidebar.extension_channel = channel;
            state.sidebar.extension_version_choice = None;
        }
        SidebarMsg::ExtensionSettingChanged {
            extension_id,
            key,
            value,
        } => settings::setting_changed(state, extension_id, key, value),
        SidebarMsg::ExtensionRequestAuthChanged {
            request_key,
            selection,
        } => settings::request_auth_changed(state, request_key, selection),
        SidebarMsg::ExtensionAllowlistChanged {
            extension_id,
            raw_hosts,
        } => settings::allowlist_changed(state, extension_id, raw_hosts),
        SidebarMsg::ExtensionAllowedCollectionsChanged {
            extension_id,
            raw_collections,
        } => settings::allowed_collections_changed(state, extension_id, raw_collections),
        SidebarMsg::ExtensionNoticeDismissed => {
            state.sidebar.extension_notice = None;
        }
        _ => {}
    }
    iced::Task::none()
}

fn select(state: &mut AppState, id: String) {
    let known = ext_ui::builtin(&id).is_some()
        || state.extension_ui.market_entry(&id).is_some()
        || state.extension_ui.installed(&id).is_some();
    if !known {
        return;
    }
    if state.sidebar.extension_selected.as_deref() != Some(id.as_str()) {
        state.sidebar.extension_confirm = None;
        state.sidebar.extension_version_choice = None;
        state.sidebar.extension_notice = None;
        state.sidebar.extension_selected = Some(id.clone());
    }
    cache_extension_metadata(state, &id);
}

fn toggle_extension(state: &mut AppState, id: &str) -> iced::Task<Message> {
    if let Some(record) = state.extension_ui.installed(id).cloned() {
        let enabled = !record.enabled;
        if enabled {
            nyawit_extensions::record_extension_success(id);
        }
        match state.extension_ui.set_installed_enabled(id, enabled) {
            Ok(()) => {
                let is_data_pack = matches!(
                    record.kind,
                    nyawit_extensions::ExtensionKind::Theme
                        | nyawit_extensions::ExtensionKind::Icons
                        | nyawit_extensions::ExtensionKind::Component
                        | nyawit_extensions::ExtensionKind::Snippets
                );
                let problem = is_data_pack
                    .then(|| reconcile(state, None).data_problem)
                    .flatten();
                let load_problem = if enabled {
                    let dir = state.data_dir.join("extensions");
                    match record.kind {
                        nyawit_extensions::ExtensionKind::Theme => {
                            nyawit_extensions::load_all_themes(&dir, id)
                                .err()
                                .map(|e| format!("Could not enable the theme extension: {e}"))
                        }
                        nyawit_extensions::ExtensionKind::Icons => {
                            nyawit_extensions::load_all_icon_packs(&dir, id)
                                .err()
                                .map(|e| format!("Could not enable the icon extension: {e}"))
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                if !is_data_pack {
                    let _ = reconcile(state, None);
                }
                let mut close_tasks: Vec<iced::Task<Message>> = Vec::new();
                if !enabled {
                    state.sidebar.extension_ops.clear_extension(id);
                    if state
                        .sidebar
                        .extension_settings_view
                        .as_ref()
                        .is_some_and(|sv| sv.extension_id == *id)
                    {
                        state.sidebar.extension_settings_view = None;
                    }
                    state.sidebar.close_all_extension_workspace_tabs_for(id);
                    if state
                        .sidebar
                        .extension_ui_panel
                        .as_ref()
                        .is_some_and(|(eid, _, _)| eid == id)
                    {
                        state.sidebar.extension_ui_panel = None;
                    }
                    state
                        .sidebar
                        .extension_panels
                        .retain(|panel| panel.extension_id != *id);
                    let mut keep_windows = Vec::new();
                    for win in state.sidebar.extension_windows.drain(..) {
                        if win.extension_id == *id {
                            close_tasks.push(iced::window::close(win.window_id));
                        } else {
                            keep_windows.push(win);
                        }
                    }
                    state.sidebar.extension_windows = keep_windows;
                }
                match problem.or(load_problem) {
                    Some(problem) => {
                        let _ = state.extension_ui.set_installed_enabled(id, false);
                        let _ = reconcile(state, None);
                        notice(state, problem);
                    }
                    None => {
                        let safe_mode = state.extension_ui.installed.safe_mode();
                        let text = if enabled && safe_mode {
                            format!(
                                "{} enabled (still off while Safe mode is on — click Turn off to apply).",
                                record.name
                            )
                        } else if matches!(
                            record.kind,
                            nyawit_extensions::ExtensionKind::Theme
                                | nyawit_extensions::ExtensionKind::Icons
                                | nyawit_extensions::ExtensionKind::Component
                        ) && enabled
                        {
                            format!(
                                "{} enabled. Choose which variant to use in Settings → Appearance.",
                                record.name
                            )
                        } else {
                            format!(
                                "{} {}.",
                                record.name,
                                if enabled { "enabled" } else { "disabled" }
                            )
                        };
                        toast(state, text);
                    }
                }
                return iced::Task::batch(close_tasks);
            }
            Err(error) => notice(state, error),
        }
        return iced::Task::none();
    }
    let Some(ext) = ext_ui::builtin(id).filter(|ext| ext.actionable) else {
        return iced::Task::none();
    };
    if ext_ui::is_enabled(&state.extension_enabled, &state.extension_grants, ext) {
        state.extension_grants.remove(id);
        if ext.default_enabled {
            state.extension_enabled.insert(id.to_owned(), false);
        } else {
            state.extension_enabled.remove(id);
        }
        return iced::Task::none();
    }
    state.sidebar.extension_selected = Some(id.to_owned());
    state.sidebar.extension_version_choice = None;
    if state.sidebar.extension_tab == ExtTab::Stores {
        state.sidebar.extension_tab = ExtTab::Installed;
    }
    state.sidebar.extension_confirm = Some(ExtConfirm::BuiltinGrant {
        id: id.to_owned(),
        name: ext.manifest.name.clone(),
        version: ext.manifest.version.clone(),
        permissions: ext_ui::declared_permissions(ext),
        shown_grant: state.extension_grants.get(id).cloned().unwrap_or_default(),
    });
    notice(
        state,
        format!(
            "Review {}'s permissions in its detail and confirm to grant them; the switch alone grants nothing.",
            ext.manifest.name
        ),
    );
    iced::Task::none()
}

fn ask_plan(
    state: &mut AppState,
    id: &str,
    rollback: bool,
    prepare: impl FnOnce(&ext_ui::ExtUiState) -> Result<nyawit_extensions::InstallPlan, String>,
) {
    if state.extension_ui.extension_busy(id) {
        notice(
            state,
            format!(
                "{} is already being downloaded, repaired or updated; wait for it to finish first.",
                display_name(state, id)
            ),
        );
        return;
    }
    match prepare(&state.extension_ui) {
        Ok(plan) => {
            let shown_record = state.extension_ui.installed(id).cloned().map(Box::new);
            if state.sidebar.extension_selected.as_deref() != Some(id) {
                state.sidebar.extension_notice = None;
                if state
                    .sidebar
                    .extension_version_choice
                    .as_ref()
                    .is_some_and(|(chosen_id, _)| chosen_id != id)
                {
                    state.sidebar.extension_version_choice = None;
                }
            }
            state.sidebar.extension_selected = Some(id.to_owned());
            state.sidebar.extension_confirm = Some(ExtConfirm::Plan {
                plan: Box::new(plan),
                rollback,
                shown_record,
            });
        }
        Err(error) => notice(state, error),
    }
}

fn chosen_version(state: &AppState, id: &str) -> Option<nyawit_extensions::Version> {
    state
        .sidebar
        .extension_version_choice
        .as_ref()
        .filter(|(chosen_id, _)| chosen_id == id)
        .map(|(_, version)| *version)
        .filter(|version| {
            state.extension_ui.market_entry(id).is_some_and(|entry| {
                entry
                    .version(*version)
                    .is_some_and(nyawit_extensions::CatalogVersion::installable)
            })
        })
}

fn display_name(state: &AppState, id: &str) -> String {
    state
        .extension_ui
        .installed(id)
        .map(|record| record.name.clone())
        .or_else(|| {
            state
                .extension_ui
                .market_entry(id)
                .map(|entry| entry.name.clone())
        })
        .unwrap_or_else(|| "Extension".to_owned())
}

fn notice(state: &mut AppState, text: String) {
    state.sidebar.extension_notice = Some(text);
}

fn toast(state: &mut AppState, text: String) {
    state.set_status(crate::state::toast::ToastTone::Success, text);
}

#[cfg(test)]
#[path = "../extensions_tests.rs"]
mod tests;
