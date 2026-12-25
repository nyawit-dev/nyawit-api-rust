use super::*;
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
pub(super) fn pick_local_folder() -> iced::Task<Message> {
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
pub(super) fn ask_local_install(state: &mut AppState, source_dir: std::path::PathBuf) {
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

pub(super) fn confirm(state: &mut AppState) -> iced::Task<Message> {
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
                        let prefer_offline = rollback;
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
                                    nyawit_extensions::download_and_install_with_trust(
                                        &dir,
                                        &plan,
                                        pinned_key.as_deref(),
                                        &revoked_keys,
                                        prefer_offline,
                                    )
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
                        // Uninstalling the active theme/icon/component pack
                        // returns those surfaces to the built-ins.
                        if matches!(
                            record.kind,
                            nyawit_extensions::ExtensionKind::Theme
                                | nyawit_extensions::ExtensionKind::Icons
                                | nyawit_extensions::ExtensionKind::Component
                        ) {
                            let _ = apply_data_extensions(state, None);
                        }
                        if state
                            .sidebar
                            .extension_workspace_view
                            .as_ref()
                            .is_some_and(|(eid, _, _)| eid == &record.id)
                        {
                            state.sidebar.extension_workspace_view = None;
                        }
                        if state
                            .sidebar
                            .extension_ui_panel
                            .as_ref()
                            .is_some_and(|(eid, _, _)| eid == &record.id)
                        {
                            state.sidebar.extension_ui_panel = None;
                        }
                        state
                            .sidebar
                            .extension_panels
                            .retain(|panel| panel.extension_id != record.id);
                        // Remove the payload and isolated KV storage on uninstall.
                        let _ = nyawit_extensions::ExtensionStorage::wipe_extension(
                            &state.data_dir.join("extension-storage"),
                            &record.id,
                        );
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
                                cache_extension_metadata(state, &id);
                                state.sidebar.extension_dev_watcher = Some((
                                    id.clone(),
                                    nyawit_extensions::DevWatcher::new(source_dir.clone()),
                                ));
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
