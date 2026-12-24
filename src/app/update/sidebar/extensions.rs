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
//! Catalog fetch runs against every enabled store (official
//! and custom); successes replace the persisted catalog cache
//! and failures keep the cached catalog, so the marketplace
//! stays browsable offline. A failed download is reported in
//! the panel notice, never hidden behind a success message.
//! Dev/local extensions install from a folder on disk through
//! the same approval: inspect, show the exact manifest and
//! permissions, copy only on confirmation (re-inspecting
//! first), and record the source as Local — overriding an
//! installed copy with the same id included.
//!
//! A pending confirmation is exclusive: while one is open, every
//! other mutating action (another ask, a version choice, a pin, a
//! store change, a built-in switch) is refused with a notice
//! instead of silently replacing it or changing the facts under
//! it. Changing the selection, the tab, or closing the detail
//! abandons it outright, and the version choice with it, so no
//! approval or choice leaks from one extension to the next.
//!
//! Repair and automatic updates live here too. Repair is one
//! click: re-download exactly the installed version from its own
//! store (pin, switch and rollback target cannot move; a widened
//! permission set opens the approval instead of being granted by
//! the click). The automatic check runs at boot and periodically
//! after that, applying only signed, permission-neutral, unpinned
//! updates outside safe mode; everything else available is
//! notified outside the panel (status toast + notifications list)
//! once per version. Both download first and apply the record
//! only after the verified archive lands, so a failed download
//! never moves a record onto a payload that is not there.

use crate::app::AppState;
use crate::message::{ExtensionDownloadFailure, Message, SidebarMsg};
use crate::ui::sidebar::extensions::{self as ext_ui, ApplyRefused, ExtConfirm, ExtTab};

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Re-check every installed payload against its record and
/// refresh the panel's corrupt map. Returns the extensions that
/// newly read corrupt since the last check `(id, name, reason)`,
/// so boot/periodic callers can notify outside the panel once
/// per session instead of on every refresh.
fn refresh_health(state: &mut AppState) -> Vec<(String, String, String)> {
    let dir = state.data_dir.join("extensions");
    let mut corrupt = std::collections::BTreeMap::new();
    for record in state.extension_ui.installed.extensions() {
        if let Some(reason) =
            nyawit_extensions::check_installed_payload(&dir, record).corrupt_reason()
        {
            corrupt.insert(record.id.clone(), reason.to_owned());
        }
    }
    let newly: Vec<(String, String, String)> = corrupt
        .iter()
        .filter(|(id, _)| !state.extension_ui.corrupt.contains_key(*id))
        .map(|(id, reason)| (id.clone(), display_name(state, id), reason.clone()))
        .collect();
    state.extension_ui.corrupt = corrupt;
    newly
}

/// Notify outside the Extensions panel: the status toast (which
/// the update wrapper also files into the notifications list)
/// plus the list entry itself, deduplicated against the last
/// entry so the wrapper does not file it twice.
fn notify_outside(state: &mut AppState, text: String) {
    state.status_message = Some(text.clone());
    if state
        .notifications
        .last()
        .is_some_and(|last| last.text == text)
    {
        return;
    }
    state.notifications.push(crate::app::Notification {
        text,
        read: state.notifications_panel_open,
    });
    let excess = state.notifications.len().saturating_sub(50);
    state.notifications.drain(..excess);
}

/// Announce newly-corrupt payloads outside the panel, with the
/// fix named. One line per extension; the detail page carries
/// the Repair button.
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

/// Remove orphaned staging/backup directories left behind by a
/// crashed install, off the UI thread.
pub(crate) fn cleanup_task(state: &AppState) -> iced::Task<Message> {
    let dir = state.data_dir.join("extensions");
    iced::Task::perform(
        async move {
            let _ = tokio::task::spawn_blocking(move || {
                let removed = nyawit_extensions::cleanup_orphaned_staging(&dir);
                if removed > 0 {
                    log::info!("cleaned up {removed} orphaned extension staging entries");
                }
            })
            .await;
        },
        |()| Message::App(crate::message::AppMsg::Noop),
    )
}

/// The boot-time automatic update check, when one is due. The
/// tick handler re-checks the interval, pin, safe mode and
/// permissions, so this only decides whether to bother.
pub(crate) fn auto_update_task(state: &AppState) -> iced::Task<Message> {
    if nyawit_extensions::auto_update_due(
        state.extension_ui.auto_update_last_check_unix,
        now_unix(),
    ) {
        iced::Task::done(Message::Sidebar(SidebarMsg::ExtensionAutoUpdateTick))
    } else {
        iced::Task::none()
    }
}

/// Fetch every enabled store's catalog when the panel opens:
/// first load, a restored cache to refresh, or a retry after a
/// failure. A catalog already fetched this session is kept
/// (adding/enabling a store forces its own fetch instead).
pub(super) fn fetch_catalog_task(state: &mut AppState) -> iced::Task<Message> {
    use crate::ui::sidebar::extensions::CatalogStatus;
    // Opening the panel re-reads payload health from disk, so a
    // folder broken since boot shows its Corrupt chip and Repair
    // button without a restart.
    let _ = refresh_health(state);
    if matches!(
        state.extension_ui.catalog_status,
        CatalogStatus::Loading | CatalogStatus::Loaded
    ) {
        return iced::Task::none();
    }
    fetch_store_catalogs_task(state)
}

/// Fetch every enabled store's catalog now, whatever the
/// current status (a store was just added or re-enabled).
fn fetch_store_catalogs_task(state: &mut AppState) -> iced::Task<Message> {
    use crate::ui::sidebar::extensions::CatalogStatus;
    let stores: Vec<nyawit_extensions::Store> = state
        .extension_ui
        .stores
        .enabled_stores()
        .cloned()
        .collect();
    if stores.is_empty() {
        state.extension_ui.catalog_status = CatalogStatus::NotLoaded;
        return iced::Task::none();
    }
    state.extension_ui.catalog_status = CatalogStatus::Loading;
    iced::Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                stores
                    .iter()
                    .map(|store| {
                        (
                            store.id.clone(),
                            nyawit_extensions::fetch_store_catalog(store)
                                .map(Box::new)
                                .map_err(|e| e.to_string()),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_else(|e| {
                vec![(
                    nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
                    Err(e.to_string()),
                )]
            })
        },
        |results| Message::Sidebar(SidebarMsg::ExtensionStoreCatalogsReady(results)),
    )
}

/// Store catalogs fetched: successes replace the persisted
/// cache; failures keep whatever catalog was cached for that
/// store, so the marketplace stays browsable offline and the
/// notice says which stores could not be reached.
fn store_catalogs_ready(
    state: &mut AppState,
    results: Vec<(String, Result<Box<nyawit_extensions::Catalog>, String>)>,
) -> iced::Task<Message> {
    use crate::ui::sidebar::extensions::CatalogStatus;
    let mut failures: Vec<String> = Vec::new();
    for (store_id, result) in results {
        match result {
            Ok(catalog) => {
                // The store may have been removed while its
                // catalog fetched: caching it anyway would
                // resurrect the removed store's catalog, and a
                // later store re-added under the same id (a
                // different URL) would be offered the old
                // store's listings as its own.
                if state.extension_ui.store(&store_id).is_some() {
                    state.extension_ui.catalogs.put(*catalog);
                }
            }
            Err(error) => {
                let name = state
                    .extension_ui
                    .store(&store_id)
                    .map_or_else(|| store_id.clone(), |store| store.name.clone());
                failures.push(format!("{name}: {error}"));
            }
        }
    }
    let _ = refresh_health(state);
    if failures.is_empty() {
        state.extension_ui.catalog_status = CatalogStatus::Loaded;
    } else {
        let cached = !state.extension_ui.offered_catalogs().is_empty();
        state.extension_ui.catalog_status = CatalogStatus::Failed(failures.join("; "));
        notice(
            state,
            if cached {
                format!(
                    "Could not refresh every store catalog ({}). Showing the last catalog fetched for each store; installed extensions keep working.",
                    failures.join("; ")
                )
            } else {
                format!(
                    "Could not load store catalogs: {}. Check your connection and reopen this panel.",
                    failures.join("; ")
                )
            },
        );
    }
    // A repair clicked before its store's catalog existed runs
    // now, still one click from the user's side — or is told
    // honestly that the catalog still could not be loaded,
    // instead of fetching in a loop while offline.
    if let Some(id) = state.extension_ui.pending_repair.take() {
        // A confirmation opened while the catalog fetched:
        // the repair must not start under it (or replace it
        // with its own approval). Drop it honestly; the user
        // clicks Repair again after deciding.
        if state.sidebar.extension_confirm.is_some() {
            notice(
                state,
                format!(
                    "Repair of {} was not started because a confirmation is open. Finish or cancel it, then click Repair again.",
                    display_name(state, &id)
                ),
            );
            return iced::Task::none();
        }
        let catalog_ready = state
            .extension_ui
            .installed(&id)
            .and_then(|record| record.source.store_id().map(str::to_owned))
            .is_some_and(|store_id| state.extension_ui.offered_catalog(&store_id).is_some());
        if catalog_ready {
            return repair_asked(state, &id);
        }
        let name = display_name(state, &id);
        notice(
            state,
            format!(
                "Could not repair {name}: its store's catalog could not be loaded. Nothing was changed; try Repair again when you are back online."
            ),
        );
    }
    iced::Task::none()
}

/// Fresh install: auto-download default extensions from the
/// registry repository and fetch its catalog. When the packages
/// are already on disk but a record is missing (or the
/// example-auth switch is out of sync with its record), restore
/// the records from disk instead — defaults start enabled, with
/// no re-download.
pub(crate) fn defaults_task(state: &AppState) -> iced::Task<Message> {
    let dir = state.data_dir.join("extensions");
    // A default the user uninstalled leaves a `false` override
    // behind (see the uninstall confirm): never resurrect it,
    // payload included, and never re-download a default that
    // is already on disk over a local override or pinned copy.
    let excluded: Vec<&'static str> = nyawit_extensions::DEFAULT_EXTENSION_IDS
        .iter()
        .copied()
        .filter(|id| state.extension_enabled.get(*id) == Some(&false))
        .collect();
    let missing_on_disk = nyawit_extensions::DEFAULT_EXTENSION_IDS
        .iter()
        .any(|id| !excluded.contains(id) && !dir.join(id).join("extension.toml").is_file());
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
        let healthy = nyawit_extensions::check_installed_payload(&dir, &record).is_healthy();
        ext_ui::sync_example_auth_maps(
            &mut overrides,
            &mut grants,
            Some(&record),
            state.extension_ui.installed.safe_mode(),
            healthy,
        );
        overrides != state.extension_enabled || grants != state.extension_grants
    });
    if !missing_on_disk && !record_missing && !auth_out_of_sync {
        return iced::Task::none();
    }
    iced::Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                if missing_on_disk {
                    nyawit_extensions::install_missing_default_extensions(&dir, &excluded)
                        .map_err(|e| e.to_string())?;
                    let catalog =
                        nyawit_extensions::fetch_official_catalog().map_err(|e| e.to_string())?;
                    // Every default now on disk, not only the
                    // ones just downloaded: a record missing for
                    // a copy that was already there is restored
                    // in the same pass.
                    let manifests = nyawit_extensions::installed_default_manifests(&dir);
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

fn catalog_ready(
    state: &mut AppState,
    result: Result<Box<nyawit_extensions::Catalog>, String>,
) -> iced::Task<Message> {
    use crate::ui::sidebar::extensions::CatalogStatus;
    match result {
        Ok(catalog) => {
            state.extension_ui.catalogs.put(*catalog);
            state.extension_ui.catalog_status = CatalogStatus::Loaded;
            let _ = refresh_health(state);
            // A repair clicked before any catalog existed runs
            // now, still one click from the user's side —
            // unless a confirmation opened meanwhile, which it
            // must never start under or replace.
            if let Some(id) = state.extension_ui.pending_repair.take() {
                if state.sidebar.extension_confirm.is_some() {
                    notice(
                        state,
                        format!(
                            "Repair of {} was not started because a confirmation is open. Finish or cancel it, then click Repair again.",
                            display_name(state, &id)
                        ),
                    );
                } else {
                    return repair_asked(state, &id);
                }
            }
        }
        Err(error) => {
            // A cached catalog stays offered offline; only the
            // refresh failed.
            state.extension_ui.catalog_status = if state.extension_ui.offered_catalogs().is_empty()
            {
                CatalogStatus::Failed(error.clone())
            } else {
                CatalogStatus::Cached
            };
            if let Some(id) = state.extension_ui.pending_repair.take() {
                let name = display_name(state, &id);
                notice(
                    state,
                    format!(
                        "Could not repair {name}: the registry catalog could not be loaded ({error}). Nothing was changed; try Repair again when you are back online."
                    ),
                );
            } else {
                notice(
                    state,
                    format!("Could not load the extension registry catalog: {error}"),
                );
            }
        }
    }
    iced::Task::none()
}

fn defaults_ready(
    state: &mut AppState,
    result: Result<Box<crate::message::ExtensionDefaults>, String>,
) {
    match result {
        Ok(boxed) => {
            let (catalog, manifests) = *boxed;
            let mut registered = 0;
            for manifest in &manifests {
                if state.extension_ui.installed(&manifest.id).is_none()
                    && state.extension_enabled.get(&manifest.id) != Some(&false)
                {
                    let version = nyawit_extensions::Version::parse(&manifest.version)
                        .unwrap_or(nyawit_extensions::Version::new(0, 1, 0));
                    let checksum_sha256 = catalog
                        .as_ref()
                        .and_then(|cat| cat.get(&manifest.id))
                        .and_then(|ext| ext.version(version))
                        .map(|release| release.checksum_sha256.clone());
                    let record = nyawit_extensions::InstalledExtension {
                        id: manifest.id.clone(),
                        name: manifest.name.clone(),
                        kind: manifest.kind,
                        version,
                        source: nyawit_extensions::InstallSource::Store {
                            store_id: nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
                            store_kind: nyawit_extensions::StoreKind::Official,
                        },
                        enabled: true,
                        granted_permissions: manifest.permissions.clone(),
                        pinned_version: None,
                        previous_version: None,
                        checksum_sha256,
                        installed_at_unix: catalog.as_ref().map(|_| now_unix()),
                    };
                    if state.extension_ui.installed.register(record).is_ok() {
                        registered += 1;
                    }
                }
            }
            // Refresh payload health before syncing auth so a
            // corrupt copy stays off. Defaults start enabled:
            // an enabled, healthy example-auth record outside
            // safe mode signs from the first send.
            let newly_corrupt = refresh_health(state);
            let auth_record = state
                .extension_ui
                .installed(nyawit_extensions::EXAMPLE_AUTH_ID)
                .cloned();
            let auth_healthy = auth_record
                .as_ref()
                .is_none_or(|_| !state.extension_ui.corrupt.contains_key(nyawit_extensions::EXAMPLE_AUTH_ID));
            ext_ui::sync_example_auth_maps(
                &mut state.extension_enabled,
                &mut state.extension_grants,
                auth_record.as_ref(),
                state.extension_ui.installed.safe_mode(),
                auth_healthy,
            );
            // Defaults start enabled, theme and icons included:
            // paint Hutan and use the icon pack from the first
            // frame after they land.
            let _ = apply_data_extensions(state, None);
            notify_corrupt(state, newly_corrupt);
            if let Some(catalog) = catalog {
                let _ = catalog_ready(state, Ok(Box::new(catalog)));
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
/// Why `id`'s payload is corrupt right now, checked against
/// its record on disk (not the panel's cached map, which may
/// not have been refreshed since boot).
fn corrupt_reason(state: &AppState, dir: &std::path::Path, id: &str) -> Option<String> {
    let record = state.extension_ui.installed(id)?;
    nyawit_extensions::check_installed_payload(dir, record)
        .corrupt_reason()
        .map(str::to_owned)
}

pub(crate) fn apply_data_extensions(state: &mut AppState, prefer: Option<&str>) -> Option<String> {
    use nyawit_extensions::ExtensionKind;
    let dir = state.data_dir.join("extensions");
    let mut problem = None;

    // Theme.
    let before = crate::ui::theme::Palette::extension_theme_id();
    let mut applied_theme = None;
    for id in active_candidates(state, ExtensionKind::Theme, prefer) {
        // A corrupt pack stays off its surface until repaired,
        // even when its payload would still parse (a version or
        // permission mismatch, a symlinked payload): painting
        // it would make the Corrupt chip a lie.
        if let Some(reason) = corrupt_reason(state, &dir, &id) {
            if prefer == Some(id.as_str()) {
                problem = Some(format!(
                    "Could not apply the theme extension: its files are corrupt ({reason}). Use Repair / reinstall in Extensions."
                ));
            }
            continue;
        }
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
        if let Some(reason) = corrupt_reason(state, &dir, &id) {
            if prefer == Some(id.as_str()) {
                problem = Some(format!(
                    "Could not apply the icon extension: its files are corrupt ({reason}). Use Repair / reinstall in Extensions."
                ));
            }
            continue;
        }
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
    let dir = state.data_dir.join("extensions");
    let mut ids: Vec<String> = state
        .extension_ui
        .installed
        .extensions()
        .iter()
        .filter(|record| {
            state.extension_ui.installed.effective_enabled(&record.id)
                && (record.kind == kind
                    || nyawit_extensions::Manifest::from_path(
                        &dir.join(&record.id).join("extension.toml"),
                    )
                    .is_ok_and(|manifest| manifest.has_capability(kind)))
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
        SidebarMsg::ExtensionLocalPathChanged(path) => {
            state.sidebar.extension_local_path = path;
        }
        SidebarMsg::ExtensionLocalPickAsked => return pick_local_folder(),
        SidebarMsg::ExtensionLocalFolderPicked(Some(folder)) => {
            state.sidebar.extension_local_path = folder.display().to_string();
            ask_local_install(state, folder);
        }
        SidebarMsg::ExtensionLocalFolderPicked(None) => {}
        SidebarMsg::ExtensionLocalInstallAsked => {
            let path = state.sidebar.extension_local_path.trim().to_owned();
            if path.is_empty() {
                notice(
                    state,
                    "Choose a local extension folder first (it must contain extension.toml)."
                        .to_owned(),
                );
            } else {
                ask_local_install(state, std::path::PathBuf::from(path));
            }
        }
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
            let auth_healthy = !state
                .extension_ui
                .corrupt
                .contains_key(nyawit_extensions::EXAMPLE_AUTH_ID);
            ext_ui::sync_example_auth_maps(
                &mut state.extension_enabled,
                &mut state.extension_grants,
                auth_record.as_ref(),
                state.extension_ui.installed.safe_mode(),
                auth_healthy,
            );
            let _ = apply_data_extensions(state, None);
        }
        SidebarMsg::ExtensionTabChanged(tab) => {
            state.sidebar.extension_tab = tab;
            // A confirmation belongs to the section that asked for
            // it; leaving the section abandons it. The detail is
            // not shown stale in Stores (see `detail_view`).
            state.sidebar.extension_confirm = None;
            state.sidebar.extension_notice = None;
            state.extension_ui.pending_repair = None;
        }
        SidebarMsg::ExtensionDetailClosed => {
            state.extension_ui.pending_repair = None;
            state.sidebar.extension_selected = None;
            state.sidebar.extension_confirm = None;
            state.sidebar.extension_version_choice = None;
            state.sidebar.extension_ui_panel = None;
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
            let ext_dir = state.data_dir.join("extensions");
            return iced::Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || {
                        let ext =
                            nyawit_extensions::load_ui_from_dir(&ext_dir, &extension_id, &granted)
                                .map_err(|e| format!("UI extension {extension_id}: {e}"))?;
                        let tree = ext
                            .render_view(&view_id, &nyawit_extensions::Variables::new())
                            .map_err(|e| format!("UI render_view failed: {e}"))?;
                        Ok((extension_id, view_id, tree))
                    })
                    .await
                    .map_err(|e| format!("UI task failed: {e}"))
                    .and_then(|r| r)
                },
                |result| Message::Sidebar(SidebarMsg::ExtensionUiLoaded(result)),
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
            let ext_dir = state.data_dir.join("extensions");
            return iced::Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || {
                        let ext =
                            nyawit_extensions::load_ui_from_dir(&ext_dir, &extension_id, &granted)
                                .map_err(|e| format!("UI extension {extension_id}: {e}"))?;
                        let event = nyawit_extensions::UiEvent {
                            view_id: view_id.clone(),
                            action_id,
                            payload: None,
                        };
                        match ext.on_ui_event(&event, &nyawit_extensions::Variables::new()) {
                            Ok(Some(tree)) => Ok((extension_id, view_id, tree)),
                            Ok(None) => ext
                                .render_view(&view_id, &nyawit_extensions::Variables::new())
                                .map(|tree| (extension_id, view_id, tree))
                                .map_err(|e| format!("UI render_view failed: {e}")),
                            Err(e) => Err(format!("UI on_ui_event failed: {e}")),
                        }
                    })
                    .await
                    .map_err(|e| format!("UI task failed: {e}"))
                    .and_then(|r| r)
                },
                |result| Message::Sidebar(SidebarMsg::ExtensionUiLoaded(result)),
            );
        }
        SidebarMsg::ExtensionUiLoaded(result) => match result {
            Ok((ext_id, view_id, tree)) => {
                state.sidebar.extension_ui_panel = Some((ext_id, view_id, tree));
            }
            Err(err) => {
                state.sidebar.extension_notice = Some(err);
            }
        },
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
            state.sidebar.panel = crate::message::SidebarPanel::Extensions;
            state.sidebar.extension_selected = Some(extension_id.clone());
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
            if state.extension_ui.extension_busy(&id) {
                notice(
                    state,
                    "That extension is being downloaded, repaired or updated right now; wait for it to finish before uninstalling."
                        .to_owned(),
                );
            } else if ext_ui::builtin(&id).is_some() {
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
                            "Store \"{}\" added as unverified; fetching its catalog.",
                            name.trim()
                        ),
                    );
                    return fetch_store_catalogs_task(state);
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
                            format!("Store \"{name}\" enabled; fetching its catalog.")
                        } else {
                            format!(
                                "Store \"{name}\" disabled; it offers nothing in the marketplace. Extensions installed from it stay installed."
                            )
                        },
                    );
                    if enabled {
                        return fetch_store_catalogs_task(state);
                    }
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
fn download_ready(
    state: &mut AppState,
    result: Result<(String, String), Box<ExtensionDownloadFailure>>,
) {
    match &result {
        Ok((id, _)) => {
            state.extension_ui.downloads_in_flight.remove(id);
        }
        Err(failure) => {
            state.extension_ui.downloads_in_flight.remove(&failure.id);
        }
    }
    match result {
        Ok((id, name)) => {
            let _ = refresh_health(state);
            if id == nyawit_extensions::EXAMPLE_AUTH_ID {
                let record = state.extension_ui.installed(&id).cloned();
                let healthy = !state.extension_ui.corrupt.contains_key(&id);
                ext_ui::sync_example_auth_maps(
                    &mut state.extension_enabled,
                    &mut state.extension_grants,
                    record.as_ref(),
                    state.extension_ui.installed.safe_mode(),
                    healthy,
                );
            }
            let _ = apply_data_extensions(state, Some(&id));
            notice(state, format!("{name} downloaded, verified and enabled."));
        }
        Err(failure) => {
            // The confirm flow applied the record before this
            // download; roll it back automatically so a failed
            // download/install never leaves a record claiming a
            // version whose payload is not on disk (or, for a
            // fresh install, a record with no payload at all).
            // Only when nothing else changed the record meanwhile.
            let rolled_back = state.extension_ui.rollback_failed_download(
                &failure.id,
                &failure.applied,
                failure.previous.as_deref().cloned(),
            );
            if rolled_back {
                match failure.previous_enabled_override {
                    Some(enabled) => {
                        state.extension_enabled.insert(failure.id.clone(), enabled);
                    }
                    None => {
                        state.extension_enabled.remove(&failure.id);
                    }
                }
                if failure.id == nyawit_extensions::EXAMPLE_AUTH_ID {
                    let record = state.extension_ui.installed(&failure.id).cloned();
                    let dir = state.data_dir.join("extensions");
                    let healthy = record.as_ref().is_none_or(|record| {
                        nyawit_extensions::check_installed_payload(&dir, record).is_healthy()
                    });
                    ext_ui::sync_example_auth_maps(
                        &mut state.extension_enabled,
                        &mut state.extension_grants,
                        record.as_ref(),
                        state.extension_ui.installed.safe_mode(),
                        healthy,
                    );
                }
                let _ = apply_data_extensions(state, None);
            }
            let _ = refresh_health(state);
            notice(
                state,
                if rolled_back {
                    format!(
                        "Could not download {}: {} Nothing was installed; the previous state was restored.",
                        failure.name, failure.error
                    )
                } else {
                    format!(
                        "Could not download {}: {} The record changed while downloading, so it was left as-is; try installing again.",
                        failure.name, failure.error
                    )
                },
            );
        }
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
                    let dir = state.data_dir.join("extensions");
                    let healthy = record.as_ref().is_none_or(|record| {
                        nyawit_extensions::check_installed_payload(&dir, record).is_healthy()
                    });
                    ext_ui::sync_example_auth_maps(
                        &mut state.extension_enabled,
                        &mut state.extension_grants,
                        record.as_ref(),
                        state.extension_ui.installed.safe_mode(),
                        healthy,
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
    // One download per extension at a time: a second install/
    // update/rollback/repair approval while an archive for
    // this id is already downloading would race its staging,
    // swap and record.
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

/// One-click repair: re-download exactly the installed version
/// from its own store. No confirmation when the release declares
/// nothing the user has not already granted — that is the click.
/// A widened permission set opens the usual approval instead;
/// the click never grants. Without a catalog yet, the click
/// fetches it and the repair runs when it lands.
fn repair_asked(state: &mut AppState, id: &str) -> iced::Task<Message> {
    let Some(record) = state.extension_ui.installed(id).cloned() else {
        notice(
            state,
            format!("{} is not installed.", display_name(state, id)),
        );
        return iced::Task::none();
    };
    if state.extension_ui.extension_busy(id) {
        notice(
            state,
            format!(
                "{} is already being downloaded, repaired or updated; wait for it to finish first.",
                record.name
            ),
        );
        return iced::Task::none();
    }
    if record.is_builtin() || record.source.store_id().is_none() {
        notice(
            state,
            format!(
                "{} did not come from a store, so there is no archive to re-download. Uninstall and install it again to replace its files.",
                record.name
            ),
        );
        return iced::Task::none();
    }
    let store_id = record.source.store_id().expect("store source checked");
    if state.extension_ui.offered_catalog(store_id).is_none() {
        let store_enabled = state
            .extension_ui
            .store(store_id)
            .is_some_and(|store| store.enabled);
        if !store_enabled {
            notice(
                state,
                format!(
                    "Could not repair {}: {} is disabled or removed, so its catalog cannot be fetched. Enable it under the Stores tab first.",
                    record.name,
                    state.extension_ui.record_source_label(&record)
                ),
            );
            return iced::Task::none();
        }
        state.extension_ui.pending_repair = Some(id.to_owned());
        notice(
            state,
            format!("Loading the store catalog to repair {}…", record.name),
        );
        return fetch_store_catalogs_task(state);
    }
    match state.extension_ui.prepare_repair(id) {
        Ok(plan) if plan.added_permissions.is_empty() => {
            let verb = format!("repaired (v{})", plan.version);
            notice(
                state,
                format!(
                    "Repairing {} v{}: re-downloading exactly this version from its own store…",
                    plan.name, plan.version
                ),
            );
            start_maintenance(state, plan, verb)
        }
        Ok(_plan) => {
            // New permissions: the approval decides, not the click.
            ask_plan(state, id, false, |ui| ui.prepare_repair(id));
            notice(
                state,
                format!(
                    "{} now declares permissions you have not granted, so repair needs your approval first; nothing was downloaded or granted.",
                    record.name
                ),
            );
            iced::Task::none()
        }
        Err(error) => {
            notice(state, format!("Could not repair {}: {error}", record.name));
            iced::Task::none()
        }
    }
}

/// Download a repair/auto-update plan's archive, verified, and
/// apply the record only when it lands (`maintenance_ready`).
/// The plan is kept in panel state meanwhile; a failed download
/// leaves record and old payload exactly as they were.
fn start_maintenance(
    state: &mut AppState,
    plan: nyawit_extensions::InstallPlan,
    verb: String,
) -> iced::Task<Message> {
    let dir = state.data_dir.join("extensions");
    let (id, name) = (plan.id.clone(), plan.name.clone());
    state.extension_ui.maintenance_in_flight.insert(id.clone());
    state
        .extension_ui
        .maintenance_plans
        .insert(id.clone(), plan.clone());
    let failure_id = id.clone();
    iced::Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                // Signature- and checksum-verified (official
                // plans against the pinned key) before extract.
                nyawit_extensions::download_and_install(&dir, &plan)
                    .map(|_manifest| (id.clone(), name.clone(), verb.clone()))
                    .map_err(|error| {
                        (
                            id.clone(),
                            format!(
                                "Could not download {name}: {error} Nothing was changed; the installed version and its files are as they were."
                            ),
                        )
                    })
            })
            .await
            .unwrap_or_else(|error| {
                // Even a panicked download task names its
                // extension, so the busy set is always cleared
                // and repair/update can be tried again.
                Err((
                    failure_id,
                    format!("Could not download the extension: {error}"),
                ))
            })
        },
        |result| Message::Sidebar(SidebarMsg::ExtensionMaintenanceReady(result)),
    )
}

/// A repair/auto-update archive landed (or failed). Success
/// re-checks the facts that must still hold — same record, same
/// source, repair still on its version, an automatic update
/// still unpinned and outside safe mode — then applies the
/// record, repaints data extensions, re-syncs the auth grant,
/// refreshes health and notifies inside and outside the panel.
fn maintenance_ready(
    state: &mut AppState,
    result: Result<(String, String, String), (String, String)>,
) {
    match result {
        Ok((id, name, verb)) => {
            state.extension_ui.maintenance_in_flight.remove(&id);
            let Some(plan) = state.extension_ui.maintenance_plans.remove(&id) else {
                return;
            };
            let record = state.extension_ui.installed(&id).cloned();
            let still_valid = record.as_ref().is_some_and(|record| {
                record.source == plan.source
                    && match plan.action {
                        nyawit_extensions::InstallAction::Repair => record.version == plan.version,
                        nyawit_extensions::InstallAction::Update => {
                            Some(record.version) == plan.current_version
                                && !record.is_pinned()
                                && !state.extension_ui.installed.safe_mode()
                        }
                        _ => false,
                    }
            });
            if !still_valid {
                let text = format!(
                    "{name} was downloaded, but its installed record changed meanwhile (pin, safe mode, version or source), so the record was not moved. Check it in Extensions; Repair restores the recorded version."
                );
                notice(state, text.clone());
                notify_outside(state, text);
                let _ = refresh_health(state);
                return;
            }
            let approved = match plan.clone().approve(&plan.added_permissions) {
                Ok(approved) => approved,
                Err(error) => {
                    notice(state, error.to_string());
                    return;
                }
            };
            match state
                .extension_ui
                .installed
                .apply_install(approved, Some(now_unix()))
            {
                Ok(_) => {
                    state
                        .extension_ui
                        .notified_updates
                        .retain(|(notified_id, _)| notified_id != &id);
                    let _ = refresh_health(state);
                    if id == nyawit_extensions::EXAMPLE_AUTH_ID {
                        let record = state.extension_ui.installed(&id).cloned();
                        let healthy = !state.extension_ui.corrupt.contains_key(&id);
                        ext_ui::sync_example_auth_maps(
                            &mut state.extension_enabled,
                            &mut state.extension_grants,
                            record.as_ref(),
                            state.extension_ui.installed.safe_mode(),
                            healthy,
                        );
                    }
                    let _ = apply_data_extensions(state, Some(&id));
                    let text = format!("Extension {name} {verb}.");
                    notice(state, text.clone());
                    notify_outside(state, text);
                }
                Err(error) => {
                    let text = format!("Could not finish updating {name}: {error}");
                    notice(state, text.clone());
                    notify_outside(state, text);
                }
            }
        }
        Err((id, error)) => {
            if !id.is_empty() {
                state.extension_ui.maintenance_in_flight.remove(&id);
                state.extension_ui.maintenance_plans.remove(&id);
            }
            let _ = refresh_health(state);
            notice(state, error.clone());
            notify_outside(state, error);
        }
    }
}

/// The periodic automatic update check: boot and the hourly
/// subscription tick land here, and the core interval decides
/// whether a catalog fetch is owed. A disabled official store,
/// a fetch already running, or a confirmation open all defer
/// quietly to the next tick — automation never fights the user.
fn auto_update_tick(state: &mut AppState) -> iced::Task<Message> {
    if state.extension_ui.auto_check_in_flight
        || state.sidebar.extension_confirm.is_some()
        || !nyawit_extensions::auto_update_due(
            state.extension_ui.auto_update_last_check_unix,
            now_unix(),
        )
    {
        return iced::Task::none();
    }
    let official_enabled = state
        .extension_ui
        .store(nyawit_extensions::OFFICIAL_STORE_ID)
        .is_some_and(|store| store.enabled);
    if !official_enabled {
        return iced::Task::none();
    }
    state.extension_ui.auto_check_in_flight = true;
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
        |result| Message::Sidebar(SidebarMsg::ExtensionAutoUpdateCatalogReady(result)),
    )
}

/// The automatic check's catalog: sweep it, start every plan
/// that needs no decision, and notify outside the panel — once
/// per version — about each update that does (pinned, added
/// permissions, unsigned, safe mode, kind change). Offline
/// failure is silent and does not consume the interval, so the
/// next tick retries.
fn auto_update_catalog_ready(
    state: &mut AppState,
    result: Result<Box<nyawit_extensions::Catalog>, String>,
) -> iced::Task<Message> {
    use crate::ui::sidebar::extensions::CatalogStatus;
    state.extension_ui.auto_check_in_flight = false;
    let Ok(catalog) = result else {
        return iced::Task::none();
    };
    state.extension_ui.catalogs.put(*catalog);
    state.extension_ui.catalog_status = CatalogStatus::Loaded;
    // A confirmation opened while the fetch ran: keep the fresh
    // catalog, but apply and announce nothing under the dialog,
    // and do not consume the interval — the next tick retries.
    if state.sidebar.extension_confirm.is_some() {
        return iced::Task::none();
    }
    state.extension_ui.auto_update_last_check_unix = Some(now_unix());
    let newly_corrupt = refresh_health(state);
    notify_corrupt(state, newly_corrupt);
    let Some(sweep) = state.extension_ui.auto_update_sweep() else {
        return iced::Task::none();
    };
    // Forget notifications for versions no longer ahead of the
    // installed copy, so a later update to that version (after a
    // rollback, say) is announced again.
    let installed_versions: std::collections::BTreeMap<String, nyawit_extensions::Version> = state
        .extension_ui
        .installed
        .extensions()
        .iter()
        .map(|record| (record.id.clone(), record.version))
        .collect();
    state.extension_ui.notified_updates.retain(|(id, version)| {
        installed_versions
            .get(id)
            .is_some_and(|installed| version > installed)
    });
    for skipped in &sweep.skipped {
        if !state
            .extension_ui
            .notified_updates
            .insert((skipped.id.clone(), skipped.latest_version))
        {
            continue;
        }
        let reason = match &skipped.reason {
            nyawit_extensions::AutoUpdateSkip::Pinned => {
                "it is pinned, so it was not updated automatically. Update it by hand in Extensions to move the pin".to_owned()
            }
            nyawit_extensions::AutoUpdateSkip::NeedsApproval {
                added_permissions,
            } => format!(
                "it needs your approval for new permissions ({}) before it can update",
                added_permissions
                    .iter()
                    .map(|permission| permission.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            nyawit_extensions::AutoUpdateSkip::Unsigned => {
                "the new release is unsigned, so it never installs automatically. Review it in Extensions".to_owned()
            }
            nyawit_extensions::AutoUpdateSkip::SafeMode => {
                "safe mode is on, so nothing was updated. Turn safe mode off in Extensions to let it update".to_owned()
            }
            nyawit_extensions::AutoUpdateSkip::KindChanged => {
                "the new release is a different kind of extension, so it was not updated automatically. Review it in Extensions".to_owned()
            }
        };
        notify_outside(
            state,
            format!(
                "Extension {} v{} is available (installed v{}), but {reason}.",
                skipped.name, skipped.latest_version, skipped.current_version
            ),
        );
    }
    let mut tasks = Vec::new();
    for plan in sweep.plans {
        if state.extension_ui.extension_busy(&plan.id) {
            continue;
        }
        let verb = format!("updated automatically to v{}", plan.version);
        tasks.push(start_maintenance(state, plan, verb));
    }
    iced::Task::batch(tasks)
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
/// Open the folder picker for a dev/local extension.
fn pick_local_folder() -> iced::Task<Message> {
    iced::Task::perform(
        async {
            rfd::AsyncFileDialog::new()
                .set_title("Choose a local extension folder (containing extension.toml)")
                .pick_folder()
                .await
                .map(|handle| handle.path().to_path_buf())
        },
        |folder| Message::Sidebar(SidebarMsg::ExtensionLocalFolderPicked(folder)),
    )
}

/// Inspect a local extension folder and open its approval in
/// the detail: the exact manifest, version and permissions,
/// and what it would override. Nothing is copied yet.
fn ask_local_install(state: &mut AppState, source_dir: std::path::PathBuf) {
    let manifest = match nyawit_extensions::inspect_local_extension(&source_dir) {
        Ok(manifest) => manifest,
        Err(error) => {
            notice(
                state,
                format!("Could not install from {}: {error}", source_dir.display()),
            );
            return;
        }
    };
    if state.extension_ui.extension_busy(&manifest.id) {
        notice(
            state,
            format!(
                "{} is already being downloaded, repaired or updated; wait for it to finish before installing the local folder over it.",
                manifest.name
            ),
        );
        return;
    }
    match state.extension_ui.prepare_local(&manifest) {
        Ok(plan) => {
            let shown_record = state
                .extension_ui
                .installed(&manifest.id)
                .cloned()
                .map(Box::new);
            state.sidebar.extension_selected = Some(manifest.id.clone());
            state.sidebar.extension_version_choice = None;
            state.sidebar.extension_tab = ExtTab::Installed;
            state.sidebar.extension_confirm = Some(ExtConfirm::Local {
                plan: Box::new(plan),
                source_dir,
                shown_record,
            });
        }
        Err(error) => notice(state, error),
    }
}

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
            if action == nyawit_extensions::InstallAction::Repair {
                // Approved repair (it declared new permissions):
                // re-check every fact, then download first and
                // apply the record only when the verified archive
                // lands, like the one-click path.
                return match state.extension_ui.recheck_plan(
                    &plan,
                    rollback,
                    shown_record.as_deref(),
                ) {
                    Ok(fresh) => {
                        let verb = format!("repaired (v{})", fresh.version);
                        notice(
                            state,
                            format!(
                                "Repairing {} v{} with the permissions you approved…",
                                fresh.name, fresh.version
                            ),
                        );
                        start_maintenance(state, fresh, verb)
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
                        iced::Task::none()
                    }
                    Err(ApplyRefused::Error(error)) => {
                        notice(state, error);
                        iced::Task::none()
                    }
                };
            }
            match state
                .extension_ui
                .apply_confirmed(&plan, rollback, shown_record.as_deref())
            {
                Ok(version) => {
                    // Download only the chosen archive from the
                    // registry, signature- and checksum-verified
                    // before extract. The record was applied above
                    // so the panel shows the approved choice; the
                    // snapshots ride along so a failed download
                    // rolls that record back automatically (see
                    // `download_ready`) instead of leaving a record
                    // without its payload.
                    let applied = state
                        .extension_ui
                        .installed(&plan.id)
                        .cloned()
                        .expect("apply_confirmed just recorded this extension");
                    let previous_enabled_override = state.extension_enabled.get(&plan.id).copied();
                    let download = {
                        let dir = state.data_dir.join("extensions");
                        let plan = (*plan).clone();
                        let name = name.clone();
                        let failure = ExtensionDownloadFailure {
                            id: plan.id.clone(),
                            name: name.clone(),
                            error: String::new(),
                            applied,
                            previous: shown_record.clone(),
                            previous_enabled_override,
                        };
                        iced::Task::perform(
                            async move {
                                let mut failure = failure;
                                tokio::task::spawn_blocking(move || {
                                    nyawit_extensions::download_and_install(&dir, &plan)
                                        .map(|_manifest| (plan.id.clone(), name.clone()))
                                        .map_err(|error| error.to_string())
                                })
                                .await
                                .unwrap_or_else(|error| {
                                    Err(format!("the download task failed: {error}"))
                                })
                                .map_err(|error| {
                                    failure.error = error;
                                    Box::new(failure)
                                })
                            },
                            |result| Message::Sidebar(SidebarMsg::ExtensionDownloadReady(result)),
                        )
                    };
                    // Reinstalling clears any uninstall tombstone.
                    state.extension_enabled.remove(&plan.id);
                    if plan.id == nyawit_extensions::EXAMPLE_AUTH_ID {
                        let record = state.extension_ui.installed(&plan.id).cloned();
                        let dir = state.data_dir.join("extensions");
                        let healthy = record.as_ref().is_none_or(|record| {
                            nyawit_extensions::check_installed_payload(&dir, record).is_healthy()
                        });
                        ext_ui::sync_example_auth_maps(
                            &mut state.extension_enabled,
                            &mut state.extension_grants,
                            record.as_ref(),
                            state.extension_ui.installed.safe_mode(),
                            healthy,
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
                            nyawit_extensions::InstallAction::Repair => {
                                format!("Repairing {name} v{version}…")
                            }
                        },
                    );
                    state
                        .extension_ui
                        .downloads_in_flight
                        .insert(plan.id.clone());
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
        ExtConfirm::Local {
            plan,
            source_dir,
            shown_record,
        } => {
            // Re-inspect and re-prepare: a folder or record that
            // changed under the dialog is asked about again with
            // the new facts, never installed on stale approval.
            let fresh = nyawit_extensions::inspect_local_extension(&source_dir)
                .map_err(|error| error.to_string())
                .and_then(|manifest| state.extension_ui.prepare_local(&manifest));
            match fresh {
                Err(error) => notice(
                    state,
                    format!(
                        "Could not install from {}: {error} Nothing was changed.",
                        source_dir.display()
                    ),
                ),
                Ok(fresh)
                    if fresh != *plan
                        || state
                            .extension_ui
                            .installed(&fresh.manifest.id)
                            .cloned()
                            .map(Box::new)
                            != shown_record =>
                {
                    let name = fresh.manifest.name.clone();
                    let shown_record = state
                        .extension_ui
                        .installed(&fresh.manifest.id)
                        .cloned()
                        .map(Box::new);
                    state.sidebar.extension_selected = Some(fresh.manifest.id.clone());
                    state.sidebar.extension_confirm = Some(ExtConfirm::Local {
                        plan: Box::new(fresh),
                        source_dir,
                        shown_record,
                    });
                    notice(
                        state,
                        format!(
                            "Something changed since you were asked, so nothing was installed. Review {name} again: the version and permissions below are the current ones."
                        ),
                    );
                }
                Ok(fresh) if state.extension_ui.extension_busy(&fresh.manifest.id) => {
                    notice(
                        state,
                        format!(
                            "{} is already being downloaded, repaired or updated, so the local folder was not installed over it. Wait for that to finish, then install the folder again.",
                            fresh.manifest.name
                        ),
                    );
                }
                Ok(fresh) => {
                    let id = fresh.manifest.id.clone();
                    let name = fresh.manifest.name.clone();
                    let kind = fresh.manifest.kind;
                    let overrode = fresh.current_source.clone();
                    // Files first, record only on success: a
                    // failed copy leaves the previous install
                    // (payload and record) exactly as it was.
                    let dir = state.data_dir.join("extensions");
                    match nyawit_extensions::install_local_extension_checked(
                        &dir,
                        &source_dir,
                        &fresh.manifest,
                    ) {
                        Err(error) => notice(
                            state,
                            format!(
                                "Could not install {name} from {}: {error} Nothing was changed.",
                                source_dir.display()
                            ),
                        ),
                        Ok(_) => match state.extension_ui.apply_local(fresh) {
                            Err(error) => notice(
                                state,
                                format!(
                                    "Copied {name} from {}, but recording it failed: {error}",
                                    source_dir.display()
                                ),
                            ),
                            Ok(version) => {
                                state.extension_enabled.remove(&id);
                                let _ = refresh_health(state);
                                if id == nyawit_extensions::EXAMPLE_AUTH_ID {
                                    let record = state.extension_ui.installed(&id).cloned();
                                    let healthy = !state.extension_ui.corrupt.contains_key(&id);
                                    ext_ui::sync_example_auth_maps(
                                        &mut state.extension_enabled,
                                        &mut state.extension_grants,
                                        record.as_ref(),
                                        state.extension_ui.installed.safe_mode(),
                                        healthy,
                                    );
                                }
                                let problem = matches!(
                                    kind,
                                    nyawit_extensions::ExtensionKind::Theme
                                        | nyawit_extensions::ExtensionKind::Icons
                                )
                                .then(|| apply_data_extensions(state, Some(&id)))
                                .flatten();
                                state.sidebar.extension_tab = ExtTab::Installed;
                                state.sidebar.extension_selected = Some(id.clone());
                                match problem {
                                    Some(problem) => {
                                        let _ =
                                            state.extension_ui.set_installed_enabled(&id, false);
                                        let _ = apply_data_extensions(state, None);
                                        notice(
                                            state,
                                            format!(
                                                "Installed {name} v{version} from a local folder, but switched it off: {problem}"
                                            ),
                                        );
                                    }
                                    None => notice(
                                        state,
                                        match overrode {
                                            Some(previous) => format!(
                                                "Installed {name} v{version} from a local folder, overriding the copy from {}. It is now labelled Local and will not update from a store.",
                                                state.extension_ui.install_source_label(&previous)
                                            ),
                                            None => format!(
                                                "Installed {name} v{version} from a local folder (unverified, labelled Local)."
                                            ),
                                        },
                                    ),
                                }
                            }
                        },
                    }
                }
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
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionVersionChosen(
                IMPORTER.into(),
                nyawit_extensions::Version::new(1, 4, 0),
            ),
        );
        let _ = handle(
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
            let _ = handle(&mut state, msg);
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
        let _ = handle(&mut state, SidebarMsg::ExtensionSelected(JWT.into()));
        assert!(state.sidebar.extension_confirm.is_none());
        assert!(state.sidebar.extension_version_choice.is_none());
        let _ = handle(&mut state, SidebarMsg::ExtensionSelected(IMPORTER.into()));
        assert!(state.sidebar.extension_confirm.is_none());
        // And installing now uses the latest version, not the
        // v1.4.0 choice that leaked from the earlier selection.
        let _ = handle(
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
        let _ = handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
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
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmCancelled);
        assert!(!ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
        assert!(state.extension_grants.is_empty());

        // Ask again and confirm: now, and only now, the grant.
        let _ = handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
        assert_eq!(
            state.extension_grants.get(id),
            Some(&ext_ui::declared_permissions(sample))
        );

        // Switching off stays one click and revokes.
        let _ = handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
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
        let _ = handle(&mut state, SidebarMsg::ExtensionToggled(id.into()));
        assert_eq!(
            state.extension_grants.get(id).map(Vec::as_slice),
            Some(["auth.sign".to_owned()].as_slice()),
            "the click alone did not re-grant"
        );
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
    }

    #[test]
    fn uninstall_and_store_removal_re_ask_when_their_facts_move() {
        let (mut state, _dir) = app();
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionInstallAsked(IMPORTER.into()),
        );
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(state.extension_ui.installed(IMPORTER).is_some());
        // The archive lands; until it does, uninstall is refused
        // (it would orphan the payload), so finish it first.
        download_ready(&mut state, Ok((IMPORTER.to_owned(), "Importer".to_owned())));
        assert!(!state.extension_ui.extension_busy(IMPORTER));

        // Ask to uninstall, then the record moves (pinned behind
        // the dialog's back): confirming re-asks, removes
        // nothing.
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionUninstallAsked(IMPORTER.into()),
        );
        state.extension_ui.toggle_pin(IMPORTER).expect("pin moves");
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(
            state.extension_ui.installed(IMPORTER).is_some(),
            "not removed on stale facts"
        );
        assert!(matches!(
            state.sidebar.extension_confirm,
            Some(ExtConfirm::Uninstall { .. })
        ));
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(state.extension_ui.installed(IMPORTER).is_none());

        // Same for removing a store whose installed-from count
        // moves under the dialog.
        let store_id = state
            .extension_ui
            .add_store("Toko Saya", "https://example.com/toko")
            .expect("custom store");
        let _ = handle(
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
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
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
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(state.extension_ui.store(&store_id).is_none());
        assert!(
            state.extension_ui.installed("ghost.extension").is_some(),
            "its installs stay installed"
        );
    }

    #[test]
    fn installed_switches_toggle_and_example_auth_syncs_the_signer() {
        let (mut state, _dir) = app();
        // Place the real example-auth payload on disk so payload
        // health checks pass (mirroring a downloaded default).
        let auth_dir = state
            .data_dir
            .join("extensions")
            .join(nyawit_extensions::EXAMPLE_AUTH_ID);
        std::fs::create_dir_all(&auth_dir).expect("auth dir");
        std::fs::write(
            auth_dir.join("extension.toml"),
            include_str!("../../../../crates/nyawit-extensions/examples/extensions/example-auth/extension.toml"),
        )
        .expect("auth manifest");
        std::fs::write(
            auth_dir.join("example_auth.wasm"),
            nyawit_extensions::example_auth_wasm(),
        )
        .expect("auth wasm");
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
        let _ = handle(&mut state, SidebarMsg::ExtensionToggled(snippets.into()));
        assert!(
            !state
                .extension_ui
                .installed(snippets)
                .expect("record")
                .enabled
        );
        let _ = handle(&mut state, SidebarMsg::ExtensionToggled(snippets.into()));
        assert!(
            state
                .extension_ui
                .installed(snippets)
                .expect("record")
                .enabled
        );

        // The example-auth switch drives the signer grant.
        let auth = nyawit_extensions::EXAMPLE_AUTH_ID;
        let _ = handle(&mut state, SidebarMsg::ExtensionToggled(auth.into()));
        assert!(!state.extension_ui.installed(auth).expect("record").enabled);
        assert!(!ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
        let _ = handle(&mut state, SidebarMsg::ExtensionToggled(auth.into()));
        assert!(state.extension_ui.installed(auth).expect("record").enabled);
        assert!(ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));

        // Safe mode forces example-auth off, and re-syncing does
        // not re-enable it until safe mode exits.
        let _ = handle(&mut state, SidebarMsg::ExtensionSafeModeToggled);
        assert!(state.extension_ui.installed.safe_mode());
        assert!(!ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
        let auth_record = state.extension_ui.installed(auth).cloned();
        ext_ui::sync_example_auth_maps(
            &mut state.extension_enabled,
            &mut state.extension_grants,
            auth_record.as_ref(),
            true,
            true,
        );
        assert!(!ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));
        let _ = handle(&mut state, SidebarMsg::ExtensionSafeModeToggled);
        assert!(!state.extension_ui.installed.safe_mode());
        assert!(ext_ui::example_auth_enabled(
            &state.extension_enabled,
            &state.extension_grants
        ));

        // Corrupting the payload on disk forces example-auth off
        // when toggled / re-synced.
        std::fs::write(auth_dir.join("example_auth.wasm"), b"not wasm").expect("break wasm");
        let _ = refresh_health(&mut state);
        let auth_record = state.extension_ui.installed(auth).cloned();
        let healthy = !state.extension_ui.corrupt.contains_key(auth);
        assert!(!healthy);
        ext_ui::sync_example_auth_maps(
            &mut state.extension_enabled,
            &mut state.extension_grants,
            auth_record.as_ref(),
            false,
            healthy,
        );
        assert!(!ext_ui::example_auth_enabled(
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
        let _ = handle(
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
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionToggled(nyawit_extensions::THEME_SIANG_ID.into()),
        );
        assert_eq!(crate::ui::theme::Palette::extension_theme_id(), None);
        let _ = handle(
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
        let _ = handle(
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
    #[test]
    fn a_busy_extension_refuses_a_second_mutating_action() {
        let (mut state, _dir) = app();
        install_fixture(
            &mut state,
            IMPORTER,
            nyawit_extensions::Version::new(1, 4, 0),
        );
        // A manual archive for the importer is downloading.
        state
            .extension_ui
            .downloads_in_flight
            .insert(IMPORTER.to_owned());
        for msg in [
            SidebarMsg::ExtensionUpdateAsked(IMPORTER.into()),
            SidebarMsg::ExtensionRollback(IMPORTER.into()),
            SidebarMsg::ExtensionRepairAsked(IMPORTER.into()),
            SidebarMsg::ExtensionUninstallAsked(IMPORTER.into()),
        ] {
            let _ = handle(&mut state, msg);
            assert!(
                state.sidebar.extension_confirm.is_none(),
                "no second approval opens while busy"
            );
            assert!(
                state
                    .sidebar
                    .extension_notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("being downloaded")),
                "{:?}",
                state.sidebar.extension_notice
            );
        }
        assert!(state.extension_ui.installed(IMPORTER).is_some());
        assert!(state.extension_ui.maintenance_plans.is_empty());

        // Once the download lands, actions open again.
        download_ready(&mut state, Ok((IMPORTER.to_owned(), "Importer".to_owned())));
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionUninstallAsked(IMPORTER.into()),
        );
        assert!(matches!(
            state.sidebar.extension_confirm,
            Some(ExtConfirm::Uninstall { .. })
        ));
    }

    #[test]
    fn a_pending_repair_never_starts_under_an_open_confirmation() {
        let (mut state, _dir) = app();
        install_fixture(
            &mut state,
            IMPORTER,
            nyawit_extensions::Version::new(1, 4, 0),
        );
        // Repair was clicked before the catalog loaded; then a
        // confirmation for something else opened.
        state.extension_ui.pending_repair = Some(IMPORTER.to_owned());
        let _ = handle(&mut state, SidebarMsg::ExtensionInstallAsked(JWT.into()));
        let pending = state.sidebar.extension_confirm.clone();
        assert!(pending.is_some());
        let _ = store_catalogs_ready(&mut state, Vec::new());
        assert_eq!(
            state.sidebar.extension_confirm, pending,
            "the open confirmation was not replaced by the repair"
        );
        assert!(state.extension_ui.maintenance_plans.is_empty());
        assert!(state.extension_ui.pending_repair.is_none());
        assert!(
            state
                .sidebar
                .extension_notice
                .as_deref()
                .is_some_and(|notice| notice.contains("confirmation is open")),
            "{:?}",
            state.sidebar.extension_notice
        );
    }

    #[test]
    fn a_catalog_fetched_for_a_removed_store_is_not_cached() {
        let (mut state, _dir) = app();
        // The store was removed while its catalog fetched; the
        // late result must not resurrect its catalog in the
        // cache (a store re-added under the same id would be
        // offered the old store's listings as its own).
        let mut catalog = ext_ui::fixture_catalog();
        catalog.store_id = "toko-hilang".to_owned();
        let _ = store_catalogs_ready(
            &mut state,
            vec![("toko-hilang".to_owned(), Ok(Box::new(catalog)))],
        );
        assert!(
            state.extension_ui.catalogs.get("toko-hilang").is_none(),
            "removed store's catalog is not cached"
        );
    }

    #[test]
    fn a_corrupt_theme_stays_off_its_surface_until_repaired() {
        let (mut state, _dir) = app();
        install_data_pack(
            &mut state,
            nyawit_extensions::THEME_HUTAN_ID,
            "Hutan",
            "theme",
            "theme.json",
            r##"{"dark":true,"colors":{"background":"#101a12","surface":"#18241a","primary":"#7fb069","text":"#e6f0e4"}}"##,
        );
        // The payload still parses, but its manifest is another
        // version than the record: corrupt, so it must not
        // paint even though load_theme alone would succeed.
        let manifest_path = state
            .data_dir
            .join("extensions")
            .join(nyawit_extensions::THEME_HUTAN_ID)
            .join("extension.toml");
        let manifest = std::fs::read_to_string(&manifest_path).expect("manifest");
        std::fs::write(
            &manifest_path,
            manifest.replace("version = \"0.1.0\"", "version = \"0.2.0\""),
        )
        .expect("swap manifest version");
        let problem = apply_data_extensions(&mut state, Some(nyawit_extensions::THEME_HUTAN_ID));
        assert!(
            problem
                .as_deref()
                .is_some_and(|problem| problem.contains("corrupt")),
            "{problem:?}"
        );
        assert_eq!(
            crate::ui::theme::Palette::extension_theme_id(),
            None,
            "a corrupt theme never paints"
        );
    }

    fn install_fixture(state: &mut AppState, id: &str, version: nyawit_extensions::Version) {
        let plan = state
            .extension_ui
            .prepare_install(id, Some(version))
            .expect("prepare fixture install");
        let shown = state.extension_ui.installed(id).cloned();
        state
            .extension_ui
            .apply_confirmed(&plan, false, shown.as_ref())
            .expect("apply fixture install");
    }

    #[test]
    fn repair_is_one_click_and_keeps_version_pin_and_switch() {
        let (mut state, _dir) = app();
        install_fixture(
            &mut state,
            IMPORTER,
            nyawit_extensions::Version::new(1, 4, 0),
        );
        let _ = handle(&mut state, SidebarMsg::ExtensionPinToggled(IMPORTER.into()));
        // No payload on disk: health names it corrupt.
        let newly = refresh_health(&mut state);
        assert!(newly.iter().any(|(id, _, _)| id == IMPORTER));
        assert!(state.extension_ui.corrupt_reason(IMPORTER).is_some());

        // One click, no confirmation: exactly v1.4.0 re-downloads
        // even though v2.1.0 exists and the copy is pinned.
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionRepairAsked(IMPORTER.into()),
        );
        assert!(state.sidebar.extension_confirm.is_none());
        assert!(state.extension_ui.maintenance_in_flight.contains(IMPORTER));
        let plan = state
            .extension_ui
            .maintenance_plans
            .get(IMPORTER)
            .expect("repair plan in flight");
        assert_eq!(plan.action, nyawit_extensions::InstallAction::Repair);
        assert_eq!(plan.version, nyawit_extensions::Version::new(1, 4, 0));

        // A second click while downloading is refused, not queued.
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionRepairAsked(IMPORTER.into()),
        );
        assert!(state.sidebar.extension_notice.is_some());

        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionMaintenanceReady(Ok((
                IMPORTER.into(),
                "Postman Importer Plus".into(),
                "repaired (v1.4.0)".into(),
            ))),
        );
        let record = state.extension_ui.installed(IMPORTER).expect("record");
        assert_eq!(record.version, nyawit_extensions::Version::new(1, 4, 0));
        assert_eq!(
            record.pinned_version,
            Some(nyawit_extensions::Version::new(1, 4, 0)),
            "repair does not move the pin"
        );
        assert!(!state.extension_ui.maintenance_in_flight.contains(IMPORTER));
        assert!(
            state
                .notifications
                .iter()
                .any(|n| n.text.contains("repaired")),
            "repair is notified outside the panel"
        );
        assert!(state.status_message.is_some());
    }

    #[test]
    fn repair_with_new_permissions_asks_before_granting() {
        let (mut state, _dir) = app();
        install_fixture(
            &mut state,
            IMPORTER,
            nyawit_extensions::Version::new(1, 4, 0),
        );
        // The catalog's v1.4.0 now also declares variables.read.
        let mut catalog = ext_ui::fixture_catalog();
        for extension in &mut catalog.extensions {
            if extension.id == IMPORTER {
                for release in &mut extension.versions {
                    if release.version == nyawit_extensions::Version::new(1, 4, 0) {
                        release.permissions = vec![
                            nyawit_extensions::Permission::CollectionsWrite,
                            nyawit_extensions::Permission::VariablesRead,
                        ];
                    }
                }
            }
        }
        state.extension_ui.catalogs.put(catalog);

        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionRepairAsked(IMPORTER.into()),
        );
        assert!(
            matches!(
                state.sidebar.extension_confirm,
                Some(ExtConfirm::Plan { ref plan, .. })
                    if plan.action == nyawit_extensions::InstallAction::Repair
                        && plan.added_permissions
                            == [nyawit_extensions::Permission::VariablesRead]
            ),
            "the click opened the approval instead of granting"
        );
        assert!(state.extension_ui.maintenance_in_flight.is_empty());
        assert_eq!(
            state
                .extension_ui
                .installed(IMPORTER)
                .expect("record")
                .granted_permissions,
            [nyawit_extensions::Permission::CollectionsWrite],
            "nothing granted before approval"
        );

        // Confirming downloads first; the grant lands with the
        // verified payload, not before it.
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert!(state.extension_ui.maintenance_in_flight.contains(IMPORTER));
        assert_eq!(
            state
                .extension_ui
                .installed(IMPORTER)
                .expect("record")
                .granted_permissions,
            [nyawit_extensions::Permission::CollectionsWrite]
        );
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionMaintenanceReady(Ok((
                IMPORTER.into(),
                "Postman Importer Plus".into(),
                "repaired (v1.4.0)".into(),
            ))),
        );
        assert_eq!(
            state
                .extension_ui
                .installed(IMPORTER)
                .expect("record")
                .granted_permissions,
            [
                nyawit_extensions::Permission::CollectionsWrite,
                nyawit_extensions::Permission::VariablesRead
            ]
        );
    }

    #[test]
    fn auto_update_applies_unpinned_and_notifies_pinned_once() {
        let (mut state, _dir) = app();
        let theme = "dev.nyawit.theme-sawit-senja";
        install_fixture(&mut state, theme, nyawit_extensions::Version::new(1, 0, 0));
        install_fixture(
            &mut state,
            IMPORTER,
            nyawit_extensions::Version::new(1, 4, 0),
        );
        let _ = handle(&mut state, SidebarMsg::ExtensionPinToggled(IMPORTER.into()));

        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionAutoUpdateCatalogReady(Ok(Box::new(ext_ui::fixture_catalog()))),
        );
        // Signed, permission-neutral, unpinned theme: downloading.
        assert!(state.extension_ui.maintenance_in_flight.contains(theme));
        assert!(!state.extension_ui.maintenance_in_flight.contains(IMPORTER));
        assert!(state.extension_ui.auto_update_last_check_unix.is_some());
        let pinned_notices = state
            .notifications
            .iter()
            .filter(|n| n.text.contains("pinned"))
            .count();
        assert_eq!(
            pinned_notices, 1,
            "pinned update notified outside the panel"
        );

        // The next check does not announce the same version again.
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionAutoUpdateCatalogReady(Ok(Box::new(ext_ui::fixture_catalog()))),
        );
        assert_eq!(
            state
                .notifications
                .iter()
                .filter(|n| n.text.contains("pinned"))
                .count(),
            1
        );

        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionMaintenanceReady(Ok((
                theme.into(),
                "Sawit Senja Theme".into(),
                "updated automatically to v2.0.0".into(),
            ))),
        );
        assert_eq!(
            state.extension_ui.installed(theme).expect("theme").version,
            nyawit_extensions::Version::new(2, 0, 0)
        );
        assert!(
            state
                .notifications
                .iter()
                .any(|n| n.text.contains("updated automatically"))
        );
        // The pinned copy never moved.
        assert_eq!(
            state
                .extension_ui
                .installed(IMPORTER)
                .expect("importer")
                .version,
            nyawit_extensions::Version::new(1, 4, 0)
        );
    }

    #[test]
    fn auto_update_in_safe_mode_notifies_and_applies_nothing() {
        let (mut state, _dir) = app();
        let theme = "dev.nyawit.theme-sawit-senja";
        install_fixture(&mut state, theme, nyawit_extensions::Version::new(1, 0, 0));
        state.extension_ui.installed.enter_safe_mode();
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionAutoUpdateCatalogReady(Ok(Box::new(ext_ui::fixture_catalog()))),
        );
        assert!(state.extension_ui.maintenance_in_flight.is_empty());
        assert!(
            state
                .notifications
                .iter()
                .any(|n| n.text.contains("safe mode is on")),
            "the held-back update is announced outside the panel"
        );
        assert_eq!(
            state.extension_ui.installed(theme).expect("theme").version,
            nyawit_extensions::Version::new(1, 0, 0)
        );
    }

    #[test]
    fn auto_update_tick_respects_the_interval() {
        let (mut state, _dir) = app();
        state.extension_ui.auto_update_last_check_unix = Some(now_unix());
        let _ = handle(&mut state, SidebarMsg::ExtensionAutoUpdateTick);
        assert!(
            !state.extension_ui.auto_check_in_flight,
            "a fresh check is not repeated"
        );
        state.extension_ui.auto_update_last_check_unix = None;
        let _ = handle(&mut state, SidebarMsg::ExtensionAutoUpdateTick);
        assert!(
            state.extension_ui.auto_check_in_flight,
            "never checked: due"
        );
        // Offline failure is silent and does not consume the
        // interval, so the next tick retries.
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionAutoUpdateCatalogReady(Err("offline".into())),
        );
        assert!(!state.extension_ui.auto_check_in_flight);
        assert!(state.extension_ui.auto_update_last_check_unix.is_none());
        assert!(state.notifications.is_empty());
    }

    #[test]
    fn local_folder_install_asks_first_then_overrides_same_id() {
        let (mut state, dir) = app();
        // A store copy of the importer is installed first.
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionInstallAsked(IMPORTER.into()),
        );
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        assert_eq!(
            state
                .extension_ui
                .installed(IMPORTER)
                .expect("store copy")
                .source
                .store_id(),
            Some(nyawit_extensions::OFFICIAL_STORE_ID)
        );
        // The store archive lands first: while it downloads, a
        // local override of the same id is refused.
        download_ready(&mut state, Ok((IMPORTER.to_owned(), "Importer".to_owned())));

        // A dev folder with the same id: asking copies nothing
        // and records nothing; the approval shows the override.
        let source = dir.path().join("dev-importer");
        std::fs::create_dir_all(&source).expect("dev folder");
        std::fs::write(
            source.join("extension.toml"),
            format!(
                "id = \"{IMPORTER}\"\nname = \"Importer Dev\"\nversion = \"2.1.0\"\napi-version = \"0.1.0\"\nkind = \"importer\"\ndescription = \"Dev.\"\nauthor = \"Pengembang\"\nlicense = \"MIT\"\npermissions = [\"collections.write\"]\nentry = \"importer.wasm\"\n"
            ),
        )
        .expect("manifest");
        std::fs::write(source.join("importer.wasm"), b"\0asm").expect("entry");
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionLocalFolderPicked(Some(source.clone())),
        );
        assert!(matches!(
            state.sidebar.extension_confirm,
            Some(ExtConfirm::Local { ref plan, .. })
                if plan.manifest.id == IMPORTER
                    && plan.current_source.as_ref().and_then(|s| s.store_id())
                        == Some(nyawit_extensions::OFFICIAL_STORE_ID)
        ));
        assert_eq!(
            state
                .extension_ui
                .installed(IMPORTER)
                .expect("still store copy")
                .source
                .store_id(),
            Some(nyawit_extensions::OFFICIAL_STORE_ID),
            "asking alone does not override"
        );

        // Cancelling changes nothing; asking again and
        // confirming copies the folder and labels it Local.
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmCancelled);
        let _ = handle(&mut state, SidebarMsg::ExtensionLocalInstallAsked);
        let _ = handle(&mut state, SidebarMsg::ExtensionConfirmConfirmed);
        let record = state.extension_ui.installed(IMPORTER).expect("local copy");
        assert_eq!(record.source, nyawit_extensions::InstallSource::Local);
        assert_eq!(record.name, "Importer Dev");
        assert!(
            state
                .data_dir
                .join("extensions")
                .join(IMPORTER)
                .join("importer.wasm")
                .is_file(),
            "payload copied into the extensions directory"
        );
        assert!(source.join("importer.wasm").is_file(), "source untouched");
        assert!(
            state
                .sidebar
                .extension_notice
                .as_deref()
                .is_some_and(|notice| notice.contains("overriding")),
            "{:?}",
            state.sidebar.extension_notice
        );
        // No store update is offered for the local copy.
        assert!(state.extension_ui.update_available(IMPORTER).is_none());
        assert!(state.extension_ui.prepare_install(IMPORTER, None).is_err());

        // A folder without a manifest is refused with a notice
        // and no confirmation.
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).expect("empty folder");
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionLocalFolderPicked(Some(empty)),
        );
        assert!(state.sidebar.extension_confirm.is_none());
        assert!(state.sidebar.extension_notice.is_some());
    }

    #[test]
    fn failed_store_fetch_keeps_the_cached_catalog_offline() {
        let (mut state, _dir) = app();
        assert!(state.extension_ui.market_entry(IMPORTER).is_some());
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionStoreCatalogsReady(vec![(
                nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
                Err("offline".into()),
            )]),
        );
        assert!(
            state.extension_ui.market_entry(IMPORTER).is_some(),
            "the cached catalog stays offered offline"
        );
        assert!(
            state
                .sidebar
                .extension_notice
                .as_deref()
                .is_some_and(|notice| notice.contains("last catalog fetched")),
            "{:?}",
            state.sidebar.extension_notice
        );

        // A later successful fetch replaces the cache and
        // clears the failure state.
        let mut catalog = ext_ui::fixture_catalog();
        catalog.fetched_at_unix = Some(now_unix());
        let _ = handle(
            &mut state,
            SidebarMsg::ExtensionStoreCatalogsReady(vec![(
                nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
                Ok(Box::new(catalog)),
            )]),
        );
        assert_eq!(
            state.extension_ui.catalog_status,
            ext_ui::CatalogStatus::Loaded
        );
    }
}
