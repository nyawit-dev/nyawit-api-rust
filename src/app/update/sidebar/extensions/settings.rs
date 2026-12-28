//! Extension settings, per-request auth overrides, outbound allowlists,
//! scoped collection access, and store registry handlers.

use super::{AppState, ExtConfirm, ExtTab, Message, fetch_store_catalogs_task, notice, toast};

pub(super) fn setting_changed(
    state: &mut AppState,
    extension_id: String,
    key: String,
    value: String,
) {
    state
        .extension_ui
        .settings_values
        .entry(extension_id)
        .or_default()
        .insert(key, value);
}

pub(super) fn request_auth_changed(
    state: &mut AppState,
    request_key: String,
    selection: Option<String>,
) {
    match selection {
        Some(value) => {
            state
                .extension_ui
                .request_auth_override
                .insert(request_key, value);
        }
        None => {
            state
                .extension_ui
                .request_auth_override
                .remove(&request_key);
        }
    }
}

pub(super) fn allowlist_changed(state: &mut AppState, extension_id: String, raw_hosts: String) {
    let hosts: Vec<String> = raw_hosts
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if hosts.is_empty() {
        state.extension_ui.http_allowlist.remove(&extension_id);
    } else {
        state
            .extension_ui
            .http_allowlist
            .insert(extension_id, hosts);
    }
}

pub(super) fn allowed_collections_changed(
    state: &mut AppState,
    extension_id: String,
    raw_collections: String,
) {
    let cols: Vec<String> = raw_collections
        .split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    if cols.is_empty() {
        state.extension_ui.allowed_collections.remove(&extension_id);
    } else {
        state
            .extension_ui
            .allowed_collections
            .insert(extension_id, cols);
    }
}

pub(super) fn store_added(state: &mut AppState) -> iced::Task<Message> {
    let name = state.sidebar.extension_store_name.clone();
    let url = state.sidebar.extension_store_url.clone();
    let pinned = state.sidebar.extension_store_pinned_key.clone();
    let pinned_opt = (!pinned.trim().is_empty()).then_some(pinned.as_str());
    match state
        .extension_ui
        .add_store_with_key(&name, &url, pinned_opt)
    {
        Ok(_) => {
            state.sidebar.extension_store_name.clear();
            state.sidebar.extension_store_url.clear();
            state.sidebar.extension_store_pinned_key.clear();
            state.sidebar.extension_store_error = None;
            state.sidebar.extension_tab = ExtTab::Stores;
            toast(
                state,
                format!(
                    "Store \"{}\" added{}; fetching its catalog.",
                    name.trim(),
                    if pinned_opt.is_some() {
                        " with pinned Ed25519 key"
                    } else {
                        " as unverified"
                    }
                ),
            );
            fetch_store_catalogs_task(state)
        }
        Err(error) => {
            state.sidebar.extension_store_error = Some(error);
            iced::Task::none()
        }
    }
}

pub(super) fn store_toggled(state: &mut AppState, id: &str) -> iced::Task<Message> {
    let Some(store) = state.extension_ui.store(id) else {
        return iced::Task::none();
    };
    let (name, enabled) = (store.name.clone(), !store.enabled);
    match state.extension_ui.set_store_enabled(id, enabled) {
        Ok(()) => {
            toast(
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
    iced::Task::none()
}

pub(super) fn store_remove_asked(state: &mut AppState, id: &str) {
    match state.extension_ui.store(id).cloned() {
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
                .filter(|record| record.source.store_id() == Some(id))
                .count();
            state.sidebar.extension_confirm = Some(ExtConfirm::RemoveStore {
                store: Box::new(store),
                installed_from,
            });
        }
        None => {}
    }
}
