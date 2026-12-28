//! Extension install, default downloads, orphaned staging cleanup, and
//! download-ready rollback handling.

use super::{
    AppState, Message, SidebarMsg, catalog_ready, ext_ui, notice, notify_corrupt, notify_outside,
    now_unix, reconcile, toast,
};
use crate::message::ExtensionDownloadFailure;

/// Remove orphaned staging/backup directories left behind by a crashed install,
/// off the UI thread.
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

/// The boot-time automatic update check, when one is due.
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

/// Fresh install: auto-download default extensions from the registry
/// repository and fetch its catalog.
pub(crate) fn defaults_task(state: &AppState) -> iced::Task<Message> {
    if state.extension_ui.installed.safe_mode() {
        return iced::Task::none();
    }
    let dir = state.data_dir.join("extensions");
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

pub(super) fn defaults_ready(
    state: &mut AppState,
    result: Result<Box<crate::message::ExtensionDefaults>, String>,
) {
    match result {
        Ok(boxed) => {
            let (catalog, manifests) = *boxed;
            if state.extension_ui.installed.safe_mode() {
                if let Some(catalog) = catalog {
                    let _ = catalog_ready(state, Ok(Box::new(catalog)));
                }
                let notice = "Safe mode is on: default extensions were not registered or enabled."
                    .to_owned();
                state.sidebar.extension_notice = Some(notice.clone());
                notify_outside(state, notice);
                return;
            }
            let mut registered = 0;
            for manifest in &manifests {
                if let Err(error) = nyawit_extensions::check_default_pin(
                    &manifest.id,
                    manifest.kind,
                    &manifest.all_capabilities(),
                    &manifest.permissions,
                ) {
                    notify_outside(state, error.to_string());
                    continue;
                }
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
                        granted_capabilities: vec![manifest.kind],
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
            let report = reconcile(state, None);
            notify_corrupt(state, report.newly_corrupt);
            if let Some(catalog) = catalog {
                let _ = catalog_ready(state, Ok(Box::new(catalog)));
                notify_outside(
                    state,
                    "Default extensions downloaded from the nyawit-extensions registry.".to_owned(),
                );
            } else if registered > 0 {
                notify_outside(
                    state,
                    "Default extensions restored from disk and enabled.".to_owned(),
                );
            }
        }
        Err(error) => notify_outside(
            state,
            format!("Could not download default extensions from the registry: {error}"),
        ),
    }
}

/// A finished archive download: success reconciles all surfaces; failure rolls
/// back the record applied before the download when nothing else changed it.
pub(super) fn download_ready(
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
        Ok((_id, name)) => {
            let _ = reconcile(state, None);
            toast(state, format!("{name} downloaded, verified and enabled."));
        }
        Err(failure) => {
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
            }
            let _ = reconcile(state, None);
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
