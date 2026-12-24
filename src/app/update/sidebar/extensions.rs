//! Extensions panel actions: tabs, built-in switches, stores, and
//! the marketplace lifecycle (choose a version, approve
//! permissions, install, pin, update, rollback, uninstall). These
//! run the `nyawit-extensions` core flow on the panel state
//! (`StoreRegistry` / `CatalogCache` / `InstalledRegistry`):
//! prepare a plan, show its exact version and permissions, and
//! only on confirmation approve and apply it — re-preparing first
//! so a catalog that changed under the dialog is asked about
//! again instead of applied. Switching a built-in on is the same
//! shape: the switch click asks, the confirmation grants.
//! Catalog fetch and archive download run against the official
//! registry; a failed download is reported in the panel notice,
//! never hidden behind a success message.
//!
//! A pending confirmation is exclusive: while one is open, every
//! other mutating action (another ask, a version choice, a pin, a
//! store change, a built-in switch) is refused with a notice
//! instead of silently replacing it or changing the facts under
//! it. Changing the selection, the tab, or closing the detail
//! abandons it outright, and the version choice with it, so no
//! approval or choice leaks from one extension to the next.

use crate::app::AppState;
use crate::message::{Message, SidebarMsg};
use crate::ui::sidebar::extensions::{self as ext_ui, ApplyRefused, ExtConfirm, ExtTab};

/// Fetch the official registry catalog if not loaded yet.
pub(super) fn fetch_catalog_task(state: &mut AppState) -> iced::Task<Message> {
    use crate::ui::sidebar::extensions::CatalogStatus;
    if state.extension_ui.catalog().is_some()
        || state.extension_ui.catalog_status == CatalogStatus::Loading
    {
        return iced::Task::none();
    }
    state.extension_ui.catalog_status = CatalogStatus::Loading;
    iced::Task::perform(
        async {
            tokio::task::spawn_blocking(|| {
                nyawit_extensions::fetch_official_catalog()
                    .map(Box::new)
                    .map_err(|e| e.to_string())
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        },
        |result| Message::Sidebar(SidebarMsg::ExtensionCatalogReady(result)),
    )
}

/// Fresh install: auto-download default extensions from the
/// registry repository and fetch its catalog. When the packages
/// are already on disk but a record is missing (or the
/// example-auth switch is out of sync with its record), restore
/// the records from disk instead — defaults start enabled, with
/// no re-download.
pub(crate) fn defaults_task(state: &AppState) -> iced::Task<Message> {
    let dir = state.data_dir.join("extensions");
    let missing_on_disk = nyawit_extensions::defaults_missing(&dir);
    // A default the user uninstalled leaves a `false` override
    // behind (see the uninstall confirm): never resurrect it.
    let record_missing = nyawit_extensions::DEFAULT_EXTENSION_IDS.iter().any(|id| {
        state.extension_ui.installed(id).is_none()
            && state.extension_enabled.get(*id) != Some(&false)
    });
    let auth_record = state
        .extension_ui
        .installed(nyawit_extensions::EXAMPLE_AUTH_ID)
        .cloned();
    let auth_out_of_sync = auth_record.is_some_and(|record| {
        let mut overrides = state.extension_enabled.clone();
        let mut grants = state.extension_grants.clone();
        ext_ui::sync_example_auth_maps(&mut overrides, &mut grants, Some(&record));
        overrides != state.extension_enabled || grants != state.extension_grants
    });
    if !missing_on_disk && !record_missing && !auth_out_of_sync {
        return iced::Task::none();
    }
    iced::Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                if missing_on_disk {
                    let manifests = nyawit_extensions::install_default_extensions(&dir)
                        .map_err(|e| e.to_string())?;
                    let catalog =
                        nyawit_extensions::fetch_official_catalog().map_err(|e| e.to_string())?;
                    Ok(Box::new((Some(catalog), manifests)))
                } else {
                    Ok(Box::new((
                        None,
                        nyawit_extensions::installed_default_manifests(&dir),
                    )))
                }
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        },
        |result| Message::Sidebar(SidebarMsg::ExtensionDefaultsReady(result)),
    )
}

fn catalog_ready(state: &mut AppState, result: Result<Box<nyawit_extensions::Catalog>, String>) {
    use crate::ui::sidebar::extensions::CatalogStatus;
    match result {
        Ok(catalog) => {
            state.extension_ui.catalogs.put(*catalog);
            state.extension_ui.catalog_status = CatalogStatus::Loaded;
        }
        Err(error) => {
            state.extension_ui.catalog_status = CatalogStatus::Failed(error.clone());
            notice(
                state,
                format!("Could not load the extension registry catalog: {error}"),
            );
        }
    }
}

fn defaults_ready(
    state: &mut AppState,
    result: Result<
        Box<(
            Option<nyawit_extensions::Catalog>,
            Vec<nyawit_extensions::Manifest>,
        )>,
        String,
    >,
) {
    match result {
        Ok(boxed) => {
            let (catalog, manifests) = *boxed;
            let mut registered = 0;
            for manifest in &manifests {
                if state.extension_ui.installed(&manifest.id).is_none()
                    && state.extension_enabled.get(&manifest.id) != Some(&false)
                {
                    let record = nyawit_extensions::InstalledExtension {
                        id: manifest.id.clone(),
                        name: manifest.name.clone(),
                        kind: manifest.kind,
                        version: nyawit_extensions::Version::parse(&manifest.version)
                            .unwrap_or(nyawit_extensions::Version::new(0, 1, 0)),
                        source: nyawit_extensions::InstallSource::Store {
                            store_id: nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
                            store_kind: nyawit_extensions::StoreKind::Official,
                        },
                        enabled: true,
                        granted_permissions: manifest.permissions.clone(),
                        pinned_version: None,
                        previous_version: None,
                        checksum_sha256: None,
                        installed_at_unix: None,
                    };
                    if state.extension_ui.installed.register(record).is_ok() {
                        registered += 1;
                    }
                }
            }
            // Defaults start enabled: an enabled example-auth
            // record signs from the first send, a record the user
            // disabled stays off (sync honours the record).
            let auth_record = state
                .extension_ui
                .installed(nyawit_extensions::EXAMPLE_AUTH_ID)
                .cloned();
            ext_ui::sync_example_auth_maps(
                &mut state.extension_enabled,
                &mut state.extension_grants,
                auth_record.as_ref(),
            );
            // Defaults start enabled, theme and icons included:
            // paint Hutan and use the icon pack from the first
            // frame after they land.
            let _ = apply_data_extensions(state, None);
            if let Some(catalog) = catalog {
                catalog_ready(state, Ok(Box::new(catalog)));
                notice(
                    state,
                    "Default extensions downloaded from the nyawit-extensions registry.".to_owned(),
                );
            } else if registered > 0 {
                notice(
                    state,
                    "Default extensions restored from disk and enabled.".to_owned(),
                );
            }
        }
        Err(error) => notice(
            state,
            format!("Could not download default extensions from the registry: {error}"),
        ),
    }
}

/// Apply the enabled theme/icon extensions to the real surfaces:
/// the theme payload becomes the active UI theme (every token
/// reader, the iced theme and the editors), the icon pack
/// replaces the folder glyphs. One theme and one icon pack are
/// active at a time, VS Code style: `prefer` (the extension the
/// user just switched on or installed) wins, otherwise the
/// defaults' order decides — Hutan before Siang, so a fresh
/// install with both defaults enabled paints Hutan — and the
/// other enabled records of that kind are switched off in the
/// registry, so a switch never reads Enabled while another pack
/// is the one painting. A pack whose payload is missing or
/// invalid is skipped for the next candidate; when `prefer`
/// itself cannot load, the problem is returned for the caller to
/// report (and revert the switch). Safe mode counts as off,
/// through `effective_enabled`.
pub(crate) fn apply_data_extensions(state: &mut AppState, prefer: Option<&str>) -> Option<String> {
    use nyawit_extensions::ExtensionKind;
    let dir = state.data_dir.join("extensions");
    let mut problem = None;

    // Theme.
    let before = crate::ui::theme::Palette::extension_theme_id();
    let mut applied_theme = None;
    for id in active_candidates(state, ExtensionKind::Theme, prefer) {
        match nyawit_extensions::load_theme(&dir, &id) {
            Ok((manifest, payload)) => {
                crate::ui::theme::Palette::set_extension_theme(&id, &manifest.name, &payload);
                applied_theme = Some(id);
                break;
            }
            Err(error) => {
                if prefer == Some(id.as_str()) {
                    problem = Some(format!("Could not apply the theme extension: {error}"));
                }
            }
        }
    }
    if applied_theme.is_none() {
        crate::ui::theme::Palette::clear_extension_theme();
    }
    if applied_theme.is_some() {
        disable_others(state, ExtensionKind::Theme, applied_theme.as_deref());
    }
    if crate::ui::theme::Palette::extension_theme_id() != before {
        // Editors take their colours at construction/sync, like a
        // built-in theme change in Settings.
        for tab in &mut state.tabs.tabs {
            tab.sync_editor_themes();
        }
        if let Some(diff) = &mut state.git_diff {
            if let Some(editor) = &mut diff.before {
                editor.sync_theme();
            }
            if let Some(editor) = &mut diff.after {
                editor.sync_theme();
            }
        }
    }

    // Icons.
    let mut applied_icons = None;
    for id in active_candidates(state, ExtensionKind::Icons, prefer) {
        match nyawit_extensions::load_icons(&dir, &id) {
            Ok((_manifest, pack)) => {
                crate::ui::icons::set_extension_icons(&id, pack);
                applied_icons = Some(id);
                break;
            }
            Err(error) => {
                if prefer == Some(id.as_str()) {
                    problem = Some(format!("Could not apply the icon extension: {error}"));
                }
            }
        }
    }
    if applied_icons.is_none() {
        crate::ui::icons::clear_extension_icons();
    }
    if applied_icons.is_some() {
        disable_others(state, ExtensionKind::Icons, applied_icons.as_deref());
    }

    problem
}

/// Enabled records of `kind`, in the order they should win:
/// `prefer` first, then the default themes in registry order,
/// then by id. Pure ordering, tested below.
fn active_candidates(
    state: &AppState,
    kind: nyawit_extensions::ExtensionKind,
    prefer: Option<&str>,
) -> Vec<String> {
    let mut ids: Vec<String> = state
        .extension_ui
        .installed
        .extensions()
        .iter()
        .filter(|record| {
            record.kind == kind && state.extension_ui.installed.effective_enabled(&record.id)
        })
        .map(|record| record.id.clone())
        .collect();
    ids.sort_by_key(|id| candidate_rank(id, prefer));
    ids
}

fn candidate_rank(id: &str, prefer: Option<&str>) -> (usize, String) {
    let rank = if prefer == Some(id) {
        0
    } else if id == nyawit_extensions::THEME_HUTAN_ID {
        1
    } else if id == nyawit_extensions::THEME_SIANG_ID {
        2
    } else if id == nyawit_extensions::ICONS_DASAR_ID {
        1
    } else {
        3
    };
    (rank, id.to_owned())
}

/// Switch off every enabled record of `kind` except `keep`, so
/// the panel's switches match the pack actually applied.
fn disable_others(
    state: &mut AppState,
    kind: nyawit_extensions::ExtensionKind,
    keep: Option<&str>,
) {
    let others: Vec<String> = state
        .extension_ui
        .installed
        .extensions()
        .iter()
        .filter(|record| record.kind == kind && record.enabled && Some(record.id.as_str()) != keep)
        .map(|record| record.id.clone())
        .collect();
    for id in others {
        let _ = state.extension_ui.set_installed_enabled(&id, false);
    }
}

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) -> iced::Task<Message> {
    // Confirmations are exclusive (see the module note): refuse
    // other mutations while one is pending, rather than letting
    // them replace it or move the facts it is asking about.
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
        SidebarMsg::ExtensionCatalogReady(result) => catalog_ready(state, result),
        SidebarMsg::ExtensionDefaultsReady(result) => defaults_ready(state, result),
        SidebarMsg::ExtensionDownloadReady(result) => download_ready(state, result),
        SidebarMsg::ExtensionSafeModeToggled => {
            if state.extension_ui.installed.safe_mode() {
                state.extension_ui.installed.exit_safe_mode();
                notice(
                    state,
                    "Safe mode off; enabled extensions are active again.".to_owned(),
                );
            } else {
                state.extension_ui.installed.enter_safe_mode();
                notice(
                    state,
                    "Safe mode on; third-party extensions are off. Your switches are kept."
                        .to_owned(),
                );
            }
            // Auth follows safe mode too: off means no signing.
            let auth_record = state
                .extension_ui
                .installed(nyawit_extensions::EXAMPLE_AUTH_ID)
                .cloned();
            if state.extension_ui.installed.safe_mode() {
                state
                    .extension_enabled
                    .insert(nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(), false);
                state
                    .extension_grants
                    .remove(nyawit_extensions::EXAMPLE_AUTH_ID);
            } else {
                ext_ui::sync_example_auth_maps(
                    &mut state.extension_enabled,
                    &mut state.extension_grants,
                    auth_record.as_ref(),
                );
            }
            let _ = apply_data_extensions(state, None);
        }
        SidebarMsg::ExtensionTabChanged(tab) => {
            state.sidebar.extension_tab = tab;
            // A confirmation belongs to the section that asked for
            // it; leaving the section abandons it. The detail is
            // not shown stale in Stores (see `detail_view`).
            state.sidebar.extension_confirm = None;
            state.sidebar.extension_notice = None;
        }
        SidebarMsg::ExtensionDetailClosed => {
            state.sidebar.extension_selected = None;
            state.sidebar.extension_confirm = None;
            state.sidebar.extension_version_choice = None;
        }
        SidebarMsg::ExtensionSelected(id) => select(state, id),
        SidebarMsg::ExtensionToggled(id) => toggle_extension(state, &id),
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
                return iced::Task::none();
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
                            "Store \"{}\" added as unverified; only the official catalog is fetched.",
                            name.trim()
                        ),
                    );
                }
                Err(error) => state.sidebar.extension_store_error = Some(error),
            }
        }
        SidebarMsg::ExtensionStoreToggled(id) => {
            let Some(store) = state.extension_ui.store(&id) else {
                return iced::Task::none();
            };
            let (name, enabled) = (store.name.clone(), !store.enabled);
            match state.extension_ui.set_store_enabled(&id, enabled) {
                Ok(()) => {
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
        SidebarMsg::ExtensionStoreRemoveAsked(id) => match state.extension_ui.store(&id).cloned() {
            Some(store) if store.is_official() || id == nyawit_extensions::OFFICIAL_STORE_ID => {
                notice(
                    state,
                    "The official store ships with the app and cannot be removed; disable it instead."
                        .to_owned(),
                );
            }
            Some(store) => {
                let installed_from = state
                    .extension_ui
                    .installed
                    .extensions()
                    .iter()
                    .filter(|record| record.source.store_id() == Some(id.as_str()))
                    .count();
                state.sidebar.extension_confirm = Some(ExtConfirm::RemoveStore {
                    store: Box::new(store),
                    installed_from,
                });
            }
            None => {}
        },
        SidebarMsg::ExtensionNoticeDismissed => {
            state.sidebar.extension_notice = None;
        }
        _ => {}
    }
    iced::Task::none()
}

/// A finished archive download: success applies theme/icon
/// packs now that the payload is on disk; failure is shown in
/// the panel notice instead of only reaching the log.
fn download_ready(state: &mut AppState, result: Result<(String, String), String>) {
    match result {
        Ok((id, name)) => {
            let _ = apply_data_extensions(state, Some(&id));
            notice(state, format!("{name} downloaded, verified and enabled."));
        }
        Err(error) => notice(state, error),
    }
}

/// Open an extension's detail. Selecting a different extension
/// abandons any pending confirmation and version choice: they
/// belonged to the previous selection and must never surface —
/// or be confirmable — under the new one. Re-selecting the same
/// extension (its row clicked again) keeps them.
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
        state.sidebar.extension_selected = Some(id);
    }
}

/// Switch an extension on or off. An installed record flips its
/// persisted flag at once (the example-auth record also syncs
/// the signer grant). Before the example-auth default is
/// installed, its built-in entry keeps the opt-in flow:
/// switching off is immediate and revokes the
/// grant. Switching on grants nothing by itself: it opens the
/// approval in the detail, showing the exact permissions (and
/// the diff against any grant already recorded), and only
/// confirming records the choice and the grant bound to that
/// set. A choice restating the default drops the override.
fn toggle_extension(state: &mut AppState, id: &str) {
    // Installed record first: its persisted `enabled` flag is the
    // switch, for every kind (theme, icons, snippets, auth, …).
    if let Some(record) = state.extension_ui.installed(id).cloned() {
        let enabled = !record.enabled;
        match state.extension_ui.set_installed_enabled(id, enabled) {
            Ok(()) => {
                if id == nyawit_extensions::EXAMPLE_AUTH_ID {
                    let record = state.extension_ui.installed(id).cloned();
                    ext_ui::sync_example_auth_maps(
                        &mut state.extension_enabled,
                        &mut state.extension_grants,
                        record.as_ref(),
                    );
                }
                // Theme/icon switches paint immediately. A pack
                // that cannot load (not downloaded yet, invalid
                // payload) reverts its switch instead of reading
                // Enabled while doing nothing.
                let problem = matches!(
                    record.kind,
                    nyawit_extensions::ExtensionKind::Theme
                        | nyawit_extensions::ExtensionKind::Icons
                )
                .then(|| apply_data_extensions(state, enabled.then_some(id)))
                .flatten();
                match problem {
                    Some(problem) => {
                        let _ = state.extension_ui.set_installed_enabled(id, false);
                        let _ = apply_data_extensions(state, None);
                        notice(state, problem);
                    }
                    None => notice(
                        state,
                        format!(
                            "{} {}.",
                            record.name,
                            if enabled { "enabled" } else { "disabled" }
                        ),
                    ),
                }
            }
            Err(error) => notice(state, error),
        }
        return;
    }
    let Some(ext) = ext_ui::builtin(id).filter(|ext| ext.actionable) else {
        return;
    };
    if ext_ui::is_enabled(&state.extension_enabled, &state.extension_grants, ext) {
        state.extension_grants.remove(id);
        if ext.default_enabled {
            state.extension_enabled.insert(id.to_owned(), false);
        } else {
            state.extension_enabled.remove(id);
        }
        return;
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
}

/// Prepare a plan and open its approval in the detail, or say why
/// it cannot be prepared. Preparing changes nothing. The
/// installed record as shown is snapshotted with the plan, so
/// confirming can tell whether anything moved under the dialog.
fn ask_plan(
    state: &mut AppState,
    id: &str,
    rollback: bool,
    prepare: impl FnOnce(&ext_ui::ExtUiState) -> Result<nyawit_extensions::InstallPlan, String>,
) {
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
/// installs, updates, rolls back, uninstalls, removes a store or
/// grants a built-in's permissions, and it runs only after the
/// detail showed the exact version and permissions being
/// granted. Every fact is re-checked first: a plan is
/// re-prepared from the current catalog and compared whole,
/// and the record/store/grant snapshots must still match — if
/// anything changed since it was shown, nothing is applied and
/// the fresh facts are asked about instead.
fn confirm(state: &mut AppState) -> iced::Task<Message> {
    let Some(confirm) = state.sidebar.extension_confirm.take() else {
        return iced::Task::none();
    };
    match confirm {
        ExtConfirm::Plan {
            plan,
            rollback,
            shown_record,
        } => {
            let name = plan.name.clone();
            let action = plan.action;
            match state
                .extension_ui
                .apply_confirmed(&plan, rollback, shown_record.as_deref())
            {
                Ok(version) => {
                    // Download only the chosen archive from the
                    // registry, checksum-verified before extract.
                    // The outcome returns as a message so a failed
                    // download shows in the panel notice.
                    let download = {
                        let dir = state.data_dir.join("extensions");
                        let (id, url, sha) = (
                            plan.id.clone(),
                            plan.download_url.clone(),
                            plan.checksum_sha256.clone(),
                        );
                        let name = name.clone();
                        iced::Task::perform(
                            async move {
                                tokio::task::spawn_blocking(move || {
                                    nyawit_extensions::download_and_install(&dir, &id, &url, &sha)
                                        .map(|_manifest| (id.clone(), name.clone()))
                                        .map_err(|error| {
                                            format!(
                                                "Could not download {name}: {error} The record is kept; try installing again."
                                            )
                                        })
                                })
                                .await
                                .unwrap_or_else(|error| {
                                    Err(format!("Could not download the extension: {error}"))
                                })
                            },
                            |result| Message::Sidebar(SidebarMsg::ExtensionDownloadReady(result)),
                        )
                    };
                    // Reinstalling clears any uninstall tombstone.
                    state.extension_enabled.remove(&plan.id);
                    if plan.id == nyawit_extensions::EXAMPLE_AUTH_ID {
                        let record = state.extension_ui.installed(&plan.id).cloned();
                        ext_ui::sync_example_auth_maps(
                            &mut state.extension_enabled,
                            &mut state.extension_grants,
                            record.as_ref(),
                        );
                    }
                    // A theme/icon install paints as soon as its
                    // payload is on disk (an update re-reads the
                    // copy already there; a fresh download lands
                    // asynchronously and applies on next toggle
                    // or restart).
                    if matches!(
                        plan.kind,
                        nyawit_extensions::ExtensionKind::Theme
                            | nyawit_extensions::ExtensionKind::Icons
                    ) {
                        let _ = apply_data_extensions(state, Some(&plan.id));
                    }
                    state.sidebar.extension_version_choice = None;
                    if action == nyawit_extensions::InstallAction::Install {
                        state.sidebar.extension_tab = ExtTab::Installed;
                    }
                    notice(
                        state,
                        match action {
                            nyawit_extensions::InstallAction::Install => {
                                format!("Installing {name} v{version}…")
                            }
                            nyawit_extensions::InstallAction::Update => {
                                format!("Updating {name} to v{version}…")
                            }
                            nyawit_extensions::InstallAction::ChangeVersion => {
                                if rollback {
                                    format!("Rolling back {name} to v{version}…")
                                } else {
                                    format!("Changing {name} to v{version}…")
                                }
                            }
                        },
                    );
                    return download;
                }
                Err(ApplyRefused::Changed(fresh)) => {
                    let shown_record = state
                        .extension_ui
                        .installed(&fresh.id)
                        .cloned()
                        .map(Box::new);
                    state.sidebar.extension_selected = Some(fresh.id.clone());
                    state.sidebar.extension_confirm = Some(ExtConfirm::Plan {
                        plan: fresh,
                        rollback,
                        shown_record,
                    });
                    notice(
                        state,
                        format!(
                            "Something changed since you were asked, so nothing was applied. Review {name} again: the version, source and permissions below are the current ones."
                        ),
                    );
                }
                Err(ApplyRefused::Error(error)) => notice(state, error),
            }
        }
        ExtConfirm::Uninstall { record: shown } => {
            // Bound to the whole record shown: if it moved since
            // the dialog opened, ask again instead of removing a
            // different version/grant/source than was approved.
            match state.extension_ui.installed(&shown.id).cloned() {
                Some(current) if current != *shown => {
                    let name = current.name.clone();
                    state.sidebar.extension_selected = Some(current.id.clone());
                    state.sidebar.extension_confirm = Some(ExtConfirm::Uninstall {
                        record: Box::new(current),
                    });
                    notice(
                        state,
                        format!(
                            "{name} changed since you were asked, so nothing was removed. Review it again and confirm to uninstall."
                        ),
                    );
                }
                Some(_) => match state.extension_ui.uninstall(&shown.id) {
                    Ok(record) => {
                        // Tombstone: a default uninstalled by the
                        // user must not be restored from disk on
                        // the next boot; for example-auth it also
                        // stops signing at once.
                        state.extension_enabled.insert(record.id.clone(), false);
                        state.extension_grants.remove(&record.id);
                        // Uninstalling the active theme/icon pack
                        // returns those surfaces to the built-ins.
                        if matches!(
                            record.kind,
                            nyawit_extensions::ExtensionKind::Theme
                                | nyawit_extensions::ExtensionKind::Icons
                        ) {
                            let _ = apply_data_extensions(state, None);
                        }
                        // Remove the payload too: an uninstalled
                        // extension leaves no code on disk.
                        let payload = state.data_dir.join("extensions").join(&record.id);
                        let payload_error = if payload.exists() {
                            std::fs::remove_dir_all(&payload).err()
                        } else {
                            None
                        };
                        if state
                            .sidebar
                            .extension_version_choice
                            .as_ref()
                            .is_some_and(|(chosen_id, _)| chosen_id == &record.id)
                        {
                            state.sidebar.extension_version_choice = None;
                        }
                        notice(
                            state,
                            match payload_error {
                                Some(error) => format!(
                                    "Uninstalled {}, but its files could not be deleted: {error}",
                                    record.name
                                ),
                                None => format!("Uninstalled {}.", record.name),
                            },
                        );
                    }
                    Err(error) => notice(state, error),
                },
                None => {}
            }
        }
        ExtConfirm::RemoveStore {
            store: shown,
            installed_from,
        } => {
            let current = state.extension_ui.store(&shown.id).cloned();
            let current_installed_from = state
                .extension_ui
                .installed
                .extensions()
                .iter()
                .filter(|record| record.source.store_id() == Some(shown.id.as_str()))
                .count();
            match current {
                Some(current) if current != *shown || current_installed_from != installed_from => {
                    let name = current.name.clone();
                    state.sidebar.extension_confirm = Some(ExtConfirm::RemoveStore {
                        store: Box::new(current),
                        installed_from: current_installed_from,
                    });
                    notice(
                        state,
                        format!(
                            "Store \"{name}\" changed since you were asked, so nothing was removed. Review it again and confirm to remove."
                        ),
                    );
                }
                Some(_) => match state.extension_ui.remove_store(&shown.id) {
                    Ok(store) => notice(
                        state,
                        format!(
                            "Removed store \"{}\". Extensions installed from it stay installed.",
                            store.name
                        ),
                    ),
                    Err(error) => notice(state, error),
                },
                None => {}
            }
        }
        ExtConfirm::BuiltinGrant {
            id,
            name,
            version,
            permissions,
            shown_grant,
        } => {
            let Some(ext) = ext_ui::builtin(&id).filter(|ext| ext.actionable) else {
                return iced::Task::none();
            };
            let current_grant = state.extension_grants.get(&id).cloned().unwrap_or_default();
            if ext.manifest.name != name
                || ext.manifest.version != version
                || ext_ui::declared_permissions(ext) != permissions
                || current_grant != shown_grant
            {
                state.sidebar.extension_selected = Some(id.clone());
                state.sidebar.extension_confirm = Some(ExtConfirm::BuiltinGrant {
                    id,
                    name: ext.manifest.name.clone(),
                    version: ext.manifest.version.clone(),
                    permissions: ext_ui::declared_permissions(ext),
                    shown_grant: current_grant,
                });
                notice(
                    state,
                    format!(
                        "Something changed since you were asked, so nothing was granted. Review {name} again: the permissions below are the current ones."
                    ),
                );
                return iced::Task::none();
            }
            state.extension_grants.insert(id.clone(), permissions);
            if ext.default_enabled {
                state.extension_enabled.remove(&id);
            } else {
                state.extension_enabled.insert(id, true);
            }
            notice(
                state,
                format!("{name} switched on with exactly the permissions you approved."),
            );
        }
    }
    iced::Task::none()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (AppState, crate::test_support::TempDir) {
        let dir = crate::test_support::TempDir::new("extensions");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state.extension_ui.catalogs.put(ext_ui::fixture_catalog());
        (state, dir)
    }

    const IMPORTER: &str = "acme.importer-postman-plus";
    const JWT: &str = "komunitas.auth-jwt-helper";

    #[test]
    fn a_pending_confirmation_is_exclusive_and_never_leaks_across_selections() {
        let (mut state, _dir) = app();
        handle(
            &mut state,
            SidebarMsg::ExtensionVersionChosen(
                IMPORTER.into(),
                nyawit_extensions::Version::new(1, 4, 0),
            ),
        );
        handle(
            &mut state,
            SidebarMsg::ExtensionInstallAsked(IMPORTER.into()),
        );
        let pending = state.sidebar.extension_confirm.clone();
        assert!(matches!(
            pending,
            Some(ExtConfirm::Plan { ref plan, .. }) if plan.id == IMPORTER
        ));

        // Every other mutation is refused while it is open: the
        // confirmation is neither replaced nor undermined.
        for msg in [
            SidebarMsg::ExtensionVersionChosen(
                JWT.into(),
                nyawit_extensions::Version::new(1, 0, 0),
            ),
            SidebarMsg::ExtensionInstallAsked(JWT.into()),
            SidebarMsg::ExtensionUninstallAsked(IMPORTER.into()),
            SidebarMsg::ExtensionPinToggled(IMPORTER.into()),
            SidebarMsg::ExtensionRollback(IMPORTER.into()),
            SidebarMsg::ExtensionToggled(nyawit_extensions::EXAMPLE_AUTH_ID.into()),
            SidebarMsg::ExtensionStoreRemoveAsked("toko-saya".into()),
            SidebarMsg::ExtensionStoreToggled(nyawit_extensions::OFFICIAL_STORE_ID.into()),
        ] {
            handle(&mut state, msg);
            assert_eq!(
                state.sidebar.extension_confirm, pending,
                "the pending confirmation survived"
            );
            assert!(state.sidebar.extension_notice.is_some());
        }
        assert!(
            state.extension_ui.installed(IMPORTER).is_none(),
            "nothing was installed under the dialog"
        );
        assert!(
            state
                .extension_ui
                .store(nyawit_extensions::OFFICIAL_STORE_ID)
                .expect("official store")
                .enabled,
            "the store was not toggled under the dialog"
        );

        // Selecting another extension abandons the confirmation
        // and the version choice; coming back does not revive
        // either.
        handle(&mut state, SidebarMsg::ExtensionSelected(JWT.into()));
        assert!(state.sidebar.extension_confirm.is_none());
        assert!(state.sidebar.extension_version_choice.is_none());
        handle(&mut state, SidebarMsg::ExtensionSelected(IMPORTER.into()));
        assert!(state.sidebar.extension_confirm.is_none());
        // And installing now uses the latest version, not the
        // v1.4.0 choice that leaked from the earlier selection.
        handle(
            &mut state,
            SidebarMsg::ExtensionInstallAsked(IMPORTER.into()),
        );
        assert!(matches!(
            state.sidebar.extension_confirm,
            Some(ExtConfirm::Plan { ref plan, .. })
                if plan.version == nyawit_extensions::Version::new(2, 1, 0)
        ));
    }

    #[test]
    fn switching_the_example_auth_on_asks_before_it_grants() {
        let (mut state, _dir) = app();
        let id = nyawit_extensions::EXAMPLE_AUTH_ID;
        let sample = ext_ui::builtin(id).expect("sample in catalog");

        // One click: nothing enabled, nothing granted, an
        // approval open in the detail instead.
        handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
        assert!(!ext_ui::is_enabled(
            &state.extension_enabled,
            &state.extension_grants,
            sample
        ));
        assert!(!state.extension_grants.contains_key(id));
        assert!(matches!(
            state.sidebar.extension_confirm,
            Some(ExtConfirm::BuiltinGrant { ref permissions, .. })
                if permissions == &ext_ui::declared_permissions(sample)
        ));
        assert_eq!(state.sidebar.extension_selected.as_deref(), Some(id));

        // Cancelling grants nothing either.
        handle(&mut state, SidebarMsg::ExtensionConfirmCancelled);
        assert!(!ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
        assert!(state.extension_grants.is_empty());

        // Ask again and confirm: now, and only now, the grant.
        handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
        handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
        assert_eq!(
            state.extension_grants.get(id),
            Some(&ext_ui::declared_permissions(sample))
        );

        // Switching off stays one click and revokes.
        handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
        assert!(!ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
        assert!(state.extension_grants.is_empty());
        assert!(state.sidebar.extension_confirm.is_none());

        // Re-approval after a changed set is the same two steps.
        state.extension_enabled.insert(id.into(), true);
        state
            .extension_grants
            .insert(id.into(), vec!["auth.sign".into()]);
        assert!(ext_ui::needs_reapproval(
            &state.extension_enabled,
            &state.extension_grants,
            sample
        ));
        handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
        assert_eq!(
            state.extension_grants.get(id).map(Vec::as_slice),
            Some(["auth.sign".to_owned()].as_slice()),
            "the click alone did not re-grant"
        );
        handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
    }

    #[test]
    fn uninstall_and_store_removal_re_ask_when_their_facts_move() {
        let (mut state, _dir) = app();
        handle(
            &mut state,
            SidebarMsg::ExtensionInstallAsked(IMPORTER.into()),
        );
        handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(state.extension_ui.installed(IMPORTER).is_some());

        // Ask to uninstall, then the record moves (pinned behind
        // the dialog's back): confirming re-asks, removes
        // nothing.
        handle(
            &mut state,
            SidebarMsg::ExtensionUninstallAsked(IMPORTER.into()),
        );
        state.extension_ui.toggle_pin(IMPORTER).expect("pin moves");
        handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(
            state.extension_ui.installed(IMPORTER).is_some(),
            "not removed on stale facts"
        );
        assert!(matches!(
            state.sidebar.extension_confirm,
            Some(ExtConfirm::Uninstall { .. })
        ));
        handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(state.extension_ui.installed(IMPORTER).is_none());

        // Same for removing a store whose installed-from count
        // moves under the dialog.
        let store_id = state
            .extension_ui
            .add_store("Toko Saya", "https://example.com/toko")
            .expect("custom store");
        handle(
            &mut state,
            SidebarMsg::ExtensionStoreRemoveAsked(store_id.clone()),
        );
        let record = nyawit_extensions::InstalledExtension {
            id: "ghost.extension".to_owned(),
            name: "Ghost".to_owned(),
            kind: nyawit_extensions::ExtensionKind::Component,
            version: nyawit_extensions::Version::new(1, 0, 0),
            source: nyawit_extensions::InstallSource::Store {
                store_id: store_id.clone(),
                store_kind: nyawit_extensions::StoreKind::Custom,
            },
            enabled: true,
            granted_permissions: Vec::new(),
            pinned_version: None,
            previous_version: None,
            checksum_sha256: None,
            installed_at_unix: None,
        };
        state
            .extension_ui
            .installed
            .register(record)
            .expect("ghost record");
        handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(
            state.extension_ui.store(&store_id).is_some(),
            "store not removed on stale facts"
        );
        assert!(matches!(
            state.sidebar.extension_confirm,
            Some(ExtConfirm::RemoveStore {
                installed_from: 1,
                ..
            })
        ));
        handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(state.extension_ui.store(&store_id).is_none());
        assert!(
            state.extension_ui.installed("ghost.extension").is_some(),
            "its installs stay installed"
        );
    }

    #[test]
    fn installed_switches_toggle_and_example_auth_syncs_the_signer() {
        let (mut state, _dir) = app();
        // Defaults land enabled with their declared grants, and
        // the example-auth signer is on from the start.
        let manifests = vec![
            nyawit_extensions::Manifest::from_toml(
                "id = \"dev.nyawit.snippets-dasar\"\nname = \"Snippet Dasar\"\nversion = \"0.1.0\"\napi-version = \"0.1.0\"\nkind = \"snippets\"\ndescription = \"Snippet.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n",
            )
            .expect("snippet manifest"),
            nyawit_extensions::example_auth_manifest(),
        ];
        defaults_ready(&mut state, Ok(Box::new((None, manifests))));
        let snippets = nyawit_extensions::SNIPPETS_DASAR_ID;
        assert!(
            state
                .extension_ui
                .installed(snippets)
                .expect("record")
                .enabled
        );
        assert!(ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));

        // The snippet switch flips the persisted record both ways.
        handle(&mut state, SidebarMsg::ExtensionToggled(snippets.into()));
        assert!(
            !state
                .extension_ui
                .installed(snippets)
                .expect("record")
                .enabled
        );
        handle(&mut state, SidebarMsg::ExtensionToggled(snippets.into()));
        assert!(
            state
                .extension_ui
                .installed(snippets)
                .expect("record")
                .enabled
        );

        // The example-auth switch drives the signer grant.
        let auth = nyawit_extensions::EXAMPLE_AUTH_ID;
        handle(&mut state, SidebarMsg::ExtensionToggled(auth.into()));
        assert!(!state.extension_ui.installed(auth).expect("record").enabled);
        assert!(!ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
        handle(&mut state, SidebarMsg::ExtensionToggled(auth.into()));
        assert!(state.extension_ui.installed(auth).expect("record").enabled);
        assert!(ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));

        // A default the user uninstalled (tombstone override) is
        // not restored from disk by the defaults pass.
        state
            .extension_ui
            .installed
            .uninstall(snippets)
            .expect("uninstall snippet pack");
        state.extension_enabled.insert(snippets.to_owned(), false);
        let manifest = nyawit_extensions::Manifest::from_toml(
            "id = \"dev.nyawit.snippets-dasar\"\nname = \"Snippet Dasar\"\nversion = \"0.1.0\"\napi-version = \"0.1.0\"\nkind = \"snippets\"\ndescription = \"Snippet.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n",
        )
        .expect("snippet manifest");
        defaults_ready(&mut state, Ok(Box::new((None, vec![manifest]))));
        assert!(state.extension_ui.installed(snippets).is_none());
    }

    /// Write one default data pack (manifest + payload) under the
    /// state's extensions dir and register it enabled, as the
    /// defaults download does.
    fn install_data_pack(
        state: &mut AppState,
        id: &str,
        name: &str,
        kind: &str,
        payload_file: &str,
        payload: &str,
    ) {
        let dir = state.data_dir.join("extensions").join(id);
        std::fs::create_dir_all(&dir).expect("pack dir");
        std::fs::write(
            dir.join("extension.toml"),
            format!(
                "id = \"{id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\napi-version = \"0.1.0\"\nkind = \"{kind}\"\ndescription = \"Paket.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n"
            ),
        )
        .expect("manifest");
        std::fs::write(dir.join(payload_file), payload).expect("payload");
        let manifest = nyawit_extensions::Manifest::from_path(&dir.join("extension.toml"))
            .expect("manifest parses");
        state
            .extension_ui
            .installed
            .register(nyawit_extensions::InstalledExtension {
                id: manifest.id.clone(),
                name: manifest.name.clone(),
                kind: manifest.kind,
                version: nyawit_extensions::Version::new(0, 1, 0),
                source: nyawit_extensions::InstallSource::Store {
                    store_id: nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
                    store_kind: nyawit_extensions::StoreKind::Official,
                },
                enabled: true,
                granted_permissions: Vec::new(),
                pinned_version: None,
                previous_version: None,
                checksum_sha256: None,
                installed_at_unix: None,
            })
            .expect("register pack");
    }

    #[test]
    fn theme_and_icon_defaults_apply_and_toggle() {
        let (mut state, _dir) = app();
        install_data_pack(
            &mut state,
            nyawit_extensions::THEME_HUTAN_ID,
            "Hutan",
            "theme",
            "theme.json",
            r##"{"dark":true,"colors":{"background":"#101a12","surface":"#18241a","surface_variant":"#22301f","primary":"#7fb069","text":"#e6f0e4","text_muted":"#9db89a"}}"##,
        );
        install_data_pack(
            &mut state,
            nyawit_extensions::THEME_SIANG_ID,
            "Siang",
            "theme",
            "theme.json",
            r##"{"dark":false,"colors":{"background":"#f6f8f3","surface":"#ffffff","surface_variant":"#e7eee1","primary":"#3d7a34","text":"#1b261a","text_muted":"#5c6e5a"}}"##,
        );
        install_data_pack(
            &mut state,
            nyawit_extensions::ICONS_DASAR_ID,
            "Ikon Dasar",
            "icons",
            "icons.json",
            r#"{"view_box":"0 0 24 24","icons":[{"name":"folder","path":"M3 5a2 2 0 0 1 2-2h4l2 2h8z"}]}"#,
        );

        // Defaults enabled: Hutan paints (Siang's switch goes off
        // — one theme at a time), the icon pack is active.
        assert!(apply_data_extensions(&mut state, None).is_none());
        assert_eq!(
            crate::ui::theme::Palette::extension_theme_id().as_deref(),
            Some(nyawit_extensions::THEME_HUTAN_ID)
        );
        assert!(state.tokens().dark);
        assert!(
            !state
                .extension_ui
                .installed(nyawit_extensions::THEME_SIANG_ID)
                .expect("siang record")
                .enabled,
            "one active theme: the other default reads Disabled"
        );
        assert_eq!(
            crate::ui::icons::extension_icons_id().as_deref(),
            Some(nyawit_extensions::ICONS_DASAR_ID)
        );

        // Switching Siang on replaces Hutan everywhere.
        handle(
            &mut state,
            SidebarMsg::ExtensionToggled(nyawit_extensions::THEME_SIANG_ID.into()),
        );
        assert_eq!(
            crate::ui::theme::Palette::extension_theme_id().as_deref(),
            Some(nyawit_extensions::THEME_SIANG_ID)
        );
        assert!(!state.tokens().dark);
        assert!(
            !state
                .extension_ui
                .installed(nyawit_extensions::THEME_HUTAN_ID)
                .expect("hutan record")
                .enabled
        );

        // Switching it off returns to the built-in theme; the
        // icon pack toggles the same way.
        handle(
            &mut state,
            SidebarMsg::ExtensionToggled(nyawit_extensions::THEME_SIANG_ID.into()),
        );
        assert_eq!(crate::ui::theme::Palette::extension_theme_id(), None);
        handle(
            &mut state,
            SidebarMsg::ExtensionToggled(nyawit_extensions::ICONS_DASAR_ID.into()),
        );
        assert_eq!(crate::ui::icons::extension_icons_id(), None);

        // A theme whose payload vanished cannot switch on: the
        // switch reverts and the notice says why.
        std::fs::remove_file(
            state
                .data_dir
                .join("extensions")
                .join(nyawit_extensions::THEME_HUTAN_ID)
                .join("theme.json"),
        )
        .expect("remove payload");
        handle(
            &mut state,
            SidebarMsg::ExtensionToggled(nyawit_extensions::THEME_HUTAN_ID.into()),
        );
        assert!(
            !state
                .extension_ui
                .installed(nyawit_extensions::THEME_HUTAN_ID)
                .expect("hutan record")
                .enabled,
            "switch reverted when the payload cannot load"
        );
        assert!(state.sidebar.extension_notice.is_some());
        assert_eq!(crate::ui::theme::Palette::extension_theme_id(), None);
    }
}
