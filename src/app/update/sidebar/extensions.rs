//! Extensions panel actions beyond the built-in switches: tabs,
//! stores, and the marketplace lifecycle (choose a version, approve
//! permissions, install, pin, update, rollback, uninstall). These
//! run the `nyawit-extensions` core flow on the panel state
//! (`StoreRegistry` / `CatalogCache` / `InstalledRegistry`):
//! prepare a plan, show its exact version and permissions, and
//! only on confirmation approve and apply it — re-preparing first
//! so a catalog that changed under the dialog is asked about
//! again instead of applied. Catalog fetch, download and
//! activation are not connected yet; the notices say so instead
//! of pretending a download happened.

use crate::app::AppState;
use crate::message::SidebarMsg;
use crate::ui::sidebar::extensions::{self as ext_ui, ApplyRefused, ExtConfirm, ExtTab};

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) {
    match msg {
        SidebarMsg::ExtensionTabChanged(tab) => {
            state.sidebar.extension_tab = tab;
            // A confirmation belongs to the section that asked for
            // it; leaving the section abandons it. The detail is
            // not shown stale in Stores (see `detail_view`).
            state.sidebar.extension_confirm = None;
        }
        SidebarMsg::ExtensionDetailClosed => {
            state.sidebar.extension_selected = None;
            state.sidebar.extension_confirm = None;
            state.sidebar.extension_version_choice = None;
        }
        SidebarMsg::ExtensionVersionChosen(id, version) => {
            if state.extension_ui.market_entry(&id).is_some_and(|entry| {
                entry
                    .version(version)
                    .is_some_and(nyawit_extensions::CatalogVersion::installable)
            }) {
                state.sidebar.extension_selected = Some(id.clone());
                state.sidebar.extension_version_choice = Some((id, version));
            }
        }
        SidebarMsg::ExtensionInstallAsked(id) => {
            let version = chosen_version(state, &id);
            ask_plan(state, &id, false, |ui| ui.prepare_install(&id, version));
        }
        SidebarMsg::ExtensionUpdateAsked(id) => {
            // Core pin semantics: a pin blocks automatic updates
            // only. A manual update is prepared and approved like
            // any other, and applying it moves the pin.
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
                return;
            };
            ask_plan(state, &id, false, |ui| {
                ui.prepare_install(&id, Some(release))
            });
        }
        SidebarMsg::ExtensionRollback(id) => {
            // Rollback goes through the same approval as install
            // and update: the version landed on may grant
            // permissions the current one dropped.
            ask_plan(state, &id, true, |ui| ui.prepare_rollback(&id));
        }
        SidebarMsg::ExtensionUninstallAsked(id) => {
            if ext_ui::builtin(&id).is_some() {
                // Built-ins ship with the app: disable is the only
                // removal-shaped action they offer.
                notice(
                    state,
                    "Built-in extensions cannot be uninstalled; switch it off instead.".to_owned(),
                );
            } else if let Some(record) = state.extension_ui.installed(&id) {
                let version = record.version;
                state.sidebar.extension_selected = Some(id.clone());
                state.sidebar.extension_confirm = Some(ExtConfirm::Uninstall { id, version });
            }
        }
        SidebarMsg::ExtensionConfirmConfirmed => confirm(state),
        SidebarMsg::ExtensionConfirmCancelled => {
            state.sidebar.extension_confirm = None;
        }
        SidebarMsg::ExtensionPinToggled(id) => match state.extension_ui.toggle_pin(&id) {
            Ok(pinned) => {
                let name = display_name(state, &id);
                notice(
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
                            "Store \"{}\" added as unverified. Fetching and checking its catalog is not connected yet.",
                            name.trim()
                        ),
                    );
                }
                Err(error) => state.sidebar.extension_store_error = Some(error),
            }
        }
        SidebarMsg::ExtensionStoreToggled(id) => {
            let Some(store) = state.extension_ui.store(&id) else {
                return;
            };
            let (name, enabled) = (store.name.clone(), !store.enabled);
            match state.extension_ui.set_store_enabled(&id, enabled) {
                Ok(()) => {
                    state.sidebar.extension_confirm = None;
                    notice(
                        state,
                        if enabled {
                            format!("Store \"{name}\" enabled.")
                        } else {
                            format!(
                                "Store \"{name}\" disabled; it offers nothing in the marketplace. Extensions installed from it stay installed."
                            )
                        },
                    );
                }
                Err(error) => notice(state, error),
            }
        }
        SidebarMsg::ExtensionStoreRemoveAsked(id) => match state.extension_ui.store(&id) {
            Some(store) if store.is_official() => notice(
                state,
                "The official store ships with the app and cannot be removed; disable it instead."
                    .to_owned(),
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

/// Prepare a plan and open its approval in the detail, or say why
/// it cannot be prepared. Preparing changes nothing.
fn ask_plan(
    state: &mut AppState,
    id: &str,
    rollback: bool,
    prepare: impl FnOnce(&ext_ui::ExtUiState) -> Result<nyawit_extensions::InstallPlan, String>,
) {
    match prepare(&state.extension_ui) {
        Ok(plan) => {
            state.sidebar.extension_selected = Some(id.to_owned());
            state.sidebar.extension_confirm = Some(ExtConfirm::Plan {
                plan: Box::new(plan),
                rollback,
            });
        }
        Err(error) => notice(state, error),
    }
}

/// The version an install would use: the user's choice for this
/// extension when it is still offered and installable, else the
/// latest installable (the core picks it when given `None`).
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

/// Run the pending confirmation. This is the only path that
/// installs, updates, rolls back, uninstalls or removes a store,
/// and it runs only after the detail showed the exact version
/// and permissions being granted. A plan is re-prepared from the
/// current catalog first: if it changed since it was shown,
/// nothing is applied and the fresh plan is asked about instead.
fn confirm(state: &mut AppState) {
    let Some(confirm) = state.sidebar.extension_confirm.take() else {
        return;
    };
    match confirm {
        ExtConfirm::Plan { plan, rollback } => {
            let name = plan.name.clone();
            let action = plan.action;
            match state.extension_ui.apply_confirmed(&plan, rollback) {
                Ok(version) => {
                    state.sidebar.extension_version_choice = None;
                    if action == nyawit_extensions::InstallAction::Install {
                        state.sidebar.extension_tab = ExtTab::Installed;
                    }
                    notice(
                        state,
                        if rollback {
                            format!(
                                "Rolled back {name} to v{version} (recorded locally; registry download is not connected yet)."
                            )
                        } else {
                            match action {
                                nyawit_extensions::InstallAction::Install => format!(
                                    "Installed {name} v{version} (recorded locally; registry download and activation are not connected yet)."
                                ),
                                nyawit_extensions::InstallAction::Update => format!(
                                    "Updated {name} to v{version}; the previous version is kept for rollback."
                                ),
                                nyawit_extensions::InstallAction::ChangeVersion => format!(
                                    "Changed {name} to v{version}; the previous version is kept for rollback."
                                ),
                            }
                        },
                    );
                }
                Err(ApplyRefused::Changed(fresh)) => {
                    state.sidebar.extension_selected = Some(fresh.id.clone());
                    state.sidebar.extension_confirm = Some(ExtConfirm::Plan {
                        plan: fresh,
                        rollback,
                    });
                    notice(
                        state,
                        format!(
                            "The catalog changed since you were asked, so nothing was applied. Review {name} again: the version and permissions below are the current ones."
                        ),
                    );
                }
                Err(ApplyRefused::Error(error)) => notice(state, error),
            }
        }
        ExtConfirm::Uninstall { id, version } => {
            // Bound to the version shown: if the record moved
            // since the dialog opened, ask again instead of
            // removing a different version than was approved.
            match state.extension_ui.installed(&id) {
                Some(record) if record.version != version => {
                    let current = record.version;
                    let name = record.name.clone();
                    state.sidebar.extension_confirm = Some(ExtConfirm::Uninstall {
                        id,
                        version: current,
                    });
                    notice(
                        state,
                        format!(
                            "{name} is now v{current}, not v{version}, so nothing was removed. Confirm again to uninstall v{current}."
                        ),
                    );
                }
                Some(_) => match state.extension_ui.uninstall(&id) {
                    Ok(record) => notice(state, format!("Uninstalled {}.", record.name)),
                    Err(error) => notice(state, error),
                },
                None => {}
            }
        }
        ExtConfirm::RemoveStore { id } => match state.extension_ui.remove_store(&id) {
            Ok(store) => notice(
                state,
                format!(
                    "Removed store \"{}\". Extensions installed from it stay installed.",
                    store.name
                ),
            ),
            Err(error) => notice(state, error),
        },
    }
}
