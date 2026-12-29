//! Store catalog fetching, caching, and offline fallback handlers.

use super::{
    AppState, Message, SidebarMsg, display_name, notice, notify_outside, refresh_health,
    repair_asked,
};

/// Fetch every enabled store's catalog when the panel opens: first load, a
/// restored cache to refresh, or a retry after a failure.
pub(crate) fn fetch_catalog_task(state: &mut AppState) -> iced::Task<Message> {
    use crate::ui::sidebar::extensions::CatalogStatus;
    let _ = refresh_health(state);
    if matches!(state.extension_ui.catalog_status, CatalogStatus::Loading) {
        return iced::Task::none();
    }
    if state.extension_ui.catalog_status == CatalogStatus::Loaded
        && state
            .extension_ui
            .catalog_fetched_at
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(5 * 60))
    {
        return iced::Task::none();
    }
    fetch_store_catalogs_task(state)
}

/// Fetch every enabled store's catalog now, whatever the current status (a
/// store was just added or re-enabled).
pub(super) fn fetch_store_catalogs_task(state: &mut AppState) -> iced::Task<Message> {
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

/// Store catalogs fetched: successes replace the persisted cache; failures
/// keep whatever catalog was cached for that store, so the marketplace stays
/// browsable offline and the notice says which stores could not be reached.
pub(super) fn store_catalogs_ready(
    state: &mut AppState,
    results: Vec<(String, Result<Box<nyawit_extensions::Catalog>, String>)>,
) -> iced::Task<Message> {
    use crate::ui::sidebar::extensions::CatalogStatus;
    let mut failures: Vec<String> = Vec::new();
    for (store_id, result) in results {
        match result {
            Ok(catalog) => {
                // Guard against a store removed while its catalog fetched.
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
        state.extension_ui.catalog_fetched_at = Some(std::time::Instant::now());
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
    if let Some(id) = state.extension_ui.pending_repair.take() {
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

pub(super) fn catalog_ready(
    state: &mut AppState,
    result: Result<Box<nyawit_extensions::Catalog>, String>,
) -> iced::Task<Message> {
    use crate::ui::sidebar::extensions::CatalogStatus;
    match result {
        Ok(catalog) => {
            state.extension_ui.catalogs.put(*catalog);
            state.extension_ui.catalog_status = CatalogStatus::Loaded;
            let _ = refresh_health(state);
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
                notify_outside(
                    state,
                    format!("Could not load the extension registry catalog: {error}"),
                );
            }
        }
    }
    iced::Task::none()
}
