//! Extensions panel actions beyond the built-in switches: tabs,
//! stores, and the marketplace lifecycle (choose a version, approve
//! permissions, install, enable/disable, pin, update, rollback,
//! uninstall). These run against the panel's local UI model
//! (`ui::sidebar::extensions::ExtUiState`, persisted in the
//! session) until the registry fetch/download core is connected;
//! the notices say so instead of pretending a download happened.

use crate::app::AppState;
use crate::message::SidebarMsg;
use crate::ui::sidebar::extensions::{self as ext_ui, ExtConfirm, ExtTab};

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) {
    match msg {
        SidebarMsg::ExtensionTabChanged(tab) => {
            state.sidebar.extension_tab = tab;
            // A confirmation belongs to the section that asked for
            // it; leaving the section abandons it.
            state.sidebar.extension_confirm = None;
        }
        SidebarMsg::ExtensionVersionChosen(id, version) => {
            if ext_ui::market_entry(&id).is_some_and(|entry| entry.version(&version).is_some()) {
                state.sidebar.extension_selected = Some(id.clone());
                state.sidebar.extension_version_choice = Some((id, version));
            }
        }
        SidebarMsg::ExtensionInstallAsked(id) => {
            if let Some(entry) = ext_ui::market_entry(&id) {
                if state.extension_ui.installed(&id).is_some() {
                    notice(state, format!("{} is already installed.", entry.name));
                } else {
                    let version = chosen_version(state, entry);
                    state.sidebar.extension_selected = Some(id.clone());
                    state.sidebar.extension_confirm = Some(ExtConfirm::Install { id, version });
                }
            }
        }
        SidebarMsg::ExtensionUpdateAsked(id) => {
            if let Some(entry) = ext_ui::market_entry(&id) {
                match state.extension_ui.installed(&id) {
                    Some(ext) if ext.pinned => notice(
                        state,
                        format!(
                            "{} is pinned to v{}; unpin it to update.",
                            entry.name, ext.version
                        ),
                    ),
                    Some(ext) => match entry.update_for(ext) {
                        Some(version) => {
                            state.sidebar.extension_selected = Some(id.clone());
                            state.sidebar.extension_confirm = Some(ExtConfirm::Update {
                                id,
                                version: version.to_owned(),
                            });
                        }
                        None => notice(
                            state,
                            format!("{} is already at the latest version.", entry.name),
                        ),
                    },
                    None => notice(state, format!("{} is not installed.", entry.name)),
                }
            }
        }
        SidebarMsg::ExtensionUninstallAsked(id) => {
            if ext_ui::builtin(&id).is_some() {
                // Built-ins ship with the app: disable is the only
                // removal-shaped action they offer.
                notice(
                    state,
                    "Built-in extensions cannot be uninstalled; switch it off instead.".to_owned(),
                );
            } else if state.extension_ui.installed(&id).is_some() {
                state.sidebar.extension_selected = Some(id.clone());
                state.sidebar.extension_confirm = Some(ExtConfirm::Uninstall { id });
            }
        }
        SidebarMsg::ExtensionConfirmConfirmed => confirm(state),
        SidebarMsg::ExtensionConfirmCancelled => {
            state.sidebar.extension_confirm = None;
        }
        SidebarMsg::ExtensionMarketToggled(id) => {
            if let Some(ext) = state.extension_ui.installed(&id) {
                let enabled = !ext.enabled;
                state.extension_ui.set_enabled(&id, enabled);
                if let Some(entry) = ext_ui::market_entry(&id) {
                    notice(
                        state,
                        format!(
                            "{} {}.",
                            entry.name,
                            if enabled { "enabled" } else { "disabled" }
                        ),
                    );
                }
            }
        }
        SidebarMsg::ExtensionPinToggled(id) => {
            if let Some(pinned) = state.extension_ui.toggle_pin(&id) {
                if let (Some(entry), Some(ext)) =
                    (ext_ui::market_entry(&id), state.extension_ui.installed(&id))
                {
                    notice(
                        state,
                        if pinned {
                            format!("{} pinned to v{}.", entry.name, ext.version)
                        } else {
                            format!("{} unpinned.", entry.name)
                        },
                    );
                }
            }
        }
        SidebarMsg::ExtensionRollback(id) => match state.extension_ui.rollback(&id) {
            Ok(version) => {
                let name = ext_ui::market_entry(&id).map_or("Extension", |entry| entry.name);
                notice(state, format!("{name} rolled back to v{version}."));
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
        SidebarMsg::ExtensionStoreAdded => {
            let name = state.sidebar.extension_store_name.clone();
            let url = state.sidebar.extension_store_url.clone();
            match state.extension_ui.add_store(&name, &url) {
                Ok(_) => {
                    state.sidebar.extension_store_name.clear();
                    state.sidebar.extension_store_url.clear();
                    state.sidebar.extension_store_error = None;
                    state.sidebar.extension_tab = ExtTab::Stores;
                    notice(
                        state,
                        format!(
                            "Store \"{}\" added. Fetching its catalog is not connected yet.",
                            name.trim()
                        ),
                    );
                }
                Err(error) => state.sidebar.extension_store_error = Some(error),
            }
        }
        SidebarMsg::ExtensionStoreRemoveAsked(id) => match state.extension_ui.store(&id) {
            Some(store) if store.builtin => notice(
                state,
                "The official store ships with the app and cannot be removed.".to_owned(),
            ),
            Some(_) => {
                state.sidebar.extension_confirm = Some(ExtConfirm::RemoveStore { id });
            }
            None => {}
        },
        SidebarMsg::ExtensionNoticeDismissed => {
            state.sidebar.extension_notice = None;
        }
        _ => {}
    }
}

/// The version an install would use: the user's choice for this
/// extension when it is still offered, else the latest.
fn chosen_version(state: &AppState, entry: &'static ext_ui::MarketEntry) -> String {
    state
        .sidebar
        .extension_version_choice
        .as_ref()
        .filter(|(id, _)| id == entry.id)
        .map(|(_, version)| version.clone())
        .filter(|version| entry.version(version).is_some())
        .unwrap_or_else(|| entry.latest().version.to_owned())
}

fn notice(state: &mut AppState, text: String) {
    state.sidebar.extension_notice = Some(text);
}

/// Run the pending confirmation. This is the only path that
/// installs, updates, uninstalls or removes a store, and it runs
/// only after the detail showed the permissions being granted.
fn confirm(state: &mut AppState) {
    let Some(confirm) = state.sidebar.extension_confirm.take() else {
        return;
    };
    match confirm {
        ExtConfirm::Install { id, version } => {
            let Some(entry) = ext_ui::market_entry(&id) else {
                return;
            };
            match state.extension_ui.install(entry, &version) {
                Ok(()) => {
                    state.sidebar.extension_version_choice = None;
                    state.sidebar.extension_tab = ExtTab::Installed;
                    notice(
                        state,
                        format!(
                            "Installed {} v{version} (recorded locally; registry download is not connected yet).",
                            entry.name
                        ),
                    );
                }
                Err(error) => notice(state, error),
            }
        }
        ExtConfirm::Update { id, version: _ } => {
            let Some(entry) = ext_ui::market_entry(&id) else {
                return;
            };
            match state.extension_ui.update(entry) {
                Ok(updated) => notice(
                    state,
                    format!(
                        "Updated {} to v{updated}; the previous version is kept for rollback.",
                        entry.name
                    ),
                ),
                Err(error) => notice(state, error),
            }
        }
        ExtConfirm::Uninstall { id } => {
            let name = ext_ui::market_entry(&id).map_or("Extension", |entry| entry.name);
            if state.extension_ui.uninstall(&id) {
                notice(state, format!("Uninstalled {name}."));
            }
        }
        ExtConfirm::RemoveStore { id } => {
            let name = state
                .extension_ui
                .store(&id)
                .map(|store| store.name.clone());
            if state.extension_ui.remove_store(&id) {
                notice(
                    state,
                    format!(
                        "Removed store \"{}\". Extensions installed from it stay installed.",
                        name.unwrap_or_default()
                    ),
                );
            }
        }
    }
}
