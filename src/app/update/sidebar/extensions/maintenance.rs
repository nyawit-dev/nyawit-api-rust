use super::*;

/// One-click repair: re-download exactly the installed version
/// from its own store. No confirmation when the release declares
/// nothing the user has not already granted — that is the click.
/// A widened permission set opens the usual approval instead;
/// the click never grants. Without a catalog yet, the click
/// fetches it and the repair runs when it lands.
pub(super) fn repair_asked(state: &mut AppState, id: &str) -> iced::Task<Message> {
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
pub(super) fn start_maintenance(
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
    let pinned_key = plan
        .source
        .store_id()
        .and_then(|sid| state.extension_ui.store(sid))
        .and_then(|s| s.pinned_public_key.clone());
    let revoked_keys: Vec<String> = plan
        .source
        .store_id()
        .and_then(|sid| state.extension_ui.catalogs.get(sid))
        .map(|c| c.revoked_keys().to_vec())
        .unwrap_or_default();
    iced::Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                // Signature- and checksum-verified (official or pinned custom
                // store key) before extract.
                nyawit_extensions::download_and_install_with_trust(
                    &dir,
                    &plan,
                    pinned_key.as_deref(),
                    &revoked_keys,
                    false,
                )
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
pub(super) fn maintenance_ready(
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
pub(super) fn auto_update_tick(state: &mut AppState) -> iced::Task<Message> {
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
pub(super) fn auto_update_catalog_ready(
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
                added_capabilities,
            } => format!(
                "it needs your approval for new permissions ({}) and capabilities ({}) before it can update",
                added_permissions
                    .iter()
                    .map(|permission| permission.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                added_capabilities
                    .iter()
                    .map(|cap| cap.as_str())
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

