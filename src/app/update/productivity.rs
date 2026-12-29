//! Productivity panel handler: chaining, favorites/pinned/tag filter,
//! bulk edit and faker insertion. Pure rules live in
//! `nyawit_core::productivity`; this module wires them to app state,
//! persistence and the request runner.

use std::collections::HashSet;
use std::str::FromStr;
use std::time::Duration;

use iced::Task;
use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::model::{Request, Scripts};
use nyawit_core::domain::request::HttpMethod;
use nyawit_core::productivity::{
    BulkEdit, ChainStep, apply_bulk_edit, extract_value, mark_rank, matches_filter, request_key,
    validate_chain,
};
use nyawit_core::run::{Runner, SendOptions};
use nyawit_core::store::Change;

use crate::app::AppState;
use crate::message::{BulkField, Message, ProductivityMsg, SidebarMsg};
use crate::state::productivity::ChainOutcome;

/// One request row for the panel.
pub(crate) struct Row<'a> {
    pub key: String,
    pub collection: &'a str,
    pub request: &'a SavedRequest,
}

/// Every saved request, pinned first, then favorites, then by name.
pub(crate) fn rows(state: &AppState) -> Vec<Row<'_>> {
    let mut rows: Vec<Row<'_>> = Vec::new();
    for collection in &state.collections {
        if let Some(requests) = state.requests.get(&collection.id) {
            for request in requests {
                rows.push(Row {
                    key: request_key(&collection.id, &request.id),
                    collection: &collection.name,
                    request,
                });
            }
        }
    }
    let favorites = &state.productivity.favorites;
    let pinned = &state.productivity.pinned;
    rows.sort_by(|a, b| {
        mark_rank(&a.key, favorites, pinned)
            .cmp(&mark_rank(&b.key, favorites, pinned))
            .then_with(|| {
                a.request
                    .name
                    .to_lowercase()
                    .cmp(&b.request.name.to_lowercase())
            })
            .then_with(|| a.collection.cmp(b.collection))
    });
    rows
}

/// Rows passing the panel filter.
pub(crate) fn filtered_rows(state: &AppState) -> Vec<Row<'_>> {
    rows(state)
        .into_iter()
        .filter(|row| {
            matches_filter(
                row.request,
                &row.key,
                &state.productivity.favorites,
                &state.productivity.pinned,
                &state.productivity.filter,
            )
        })
        .collect()
}

fn find<'a>(state: &'a AppState, key: &str) -> Option<Row<'a>> {
    rows(state).into_iter().find(|row| row.key == key)
}

fn toggle(set: &mut HashSet<String>, key: String) {
    if !set.remove(&key) {
        set.insert(key);
    }
}

pub(super) fn handle(state: &mut AppState, msg: ProductivityMsg) -> Task<Message> {
    match msg {
        ProductivityMsg::Opened => {
            let ids: Vec<String> = state.collections.iter().map(|c| c.id.clone()).collect();
            for id in &ids {
                crate::app::lazy::ensure_collection(state, id);
            }
            state.productivity.open = true;
            state.productivity.note = None;
            state.productivity.refresh_faker_preview();
            Task::none()
        }
        ProductivityMsg::Closed => {
            state.productivity.open = false;
            Task::none()
        }
        ProductivityMsg::TabSelected(tab) => {
            state.productivity.tab = tab;
            Task::none()
        }
        ProductivityMsg::QueryChanged(value) => {
            state.productivity.filter.query = value;
            Task::none()
        }
        ProductivityMsg::TagFilterChanged(value) => {
            state.productivity.filter.tag = value;
            Task::none()
        }
        ProductivityMsg::OnlyFavoritesToggled(on) => {
            state.productivity.filter.only_favorites = on;
            Task::none()
        }
        ProductivityMsg::OnlyPinnedToggled(on) => {
            state.productivity.filter.only_pinned = on;
            Task::none()
        }
        ProductivityMsg::FavoriteToggled(key) => {
            toggle(&mut state.productivity.favorites, key);
            Task::none()
        }
        ProductivityMsg::PinToggled(key) => {
            toggle(&mut state.productivity.pinned, key);
            Task::none()
        }
        ProductivityMsg::SelectedToggled(key, on) => {
            if on {
                state.productivity.selected.insert(key);
            } else {
                state.productivity.selected.remove(&key);
            }
            Task::none()
        }
        ProductivityMsg::SelectFiltered => {
            let keys: Vec<String> = filtered_rows(state)
                .into_iter()
                .map(|row| row.key)
                .collect();
            for key in keys {
                state.productivity.selected.insert(key);
            }
            Task::none()
        }
        ProductivityMsg::ClearSelection => {
            state.productivity.selected.clear();
            Task::none()
        }
        ProductivityMsg::OpenRequest(key) => {
            let Some((_, request_id)) = key.split_once('\u{1f}') else {
                return Task::none();
            };
            let request_id = request_id.to_owned();
            state.productivity.open = false;
            super::sidebar::handle(state, SidebarMsg::RequestOpened(request_id))
        }
        ProductivityMsg::AddToChain(key) => {
            if let Some(row) = find(state, &key) {
                let name = row.request.name.clone();
                state.productivity.chain.push(ChainStep::new(key, name));
                state.productivity.note = Some(crate::i18n::tr("Added to the chain.").to_owned());
            }
            Task::none()
        }
        ProductivityMsg::AddSelectedToChain => {
            let selected = state.productivity.selected.clone();
            let mut added = 0;
            let rows: Vec<(String, String)> = filtered_rows(state)
                .into_iter()
                .filter(|row| selected.contains(&row.key))
                .map(|row| (row.key, row.request.name.clone()))
                .collect();
            for (key, name) in rows {
                state.productivity.chain.push(ChainStep::new(key, name));
                added += 1;
            }
            state.productivity.note = Some(crate::i18n::tr_format(
                "{added} requests added to the chain.",
                &[("added", added.to_string())],
            ));
            Task::none()
        }
        ProductivityMsg::ChainStepEnabled(index, on) => {
            if let Some(step) = state.productivity.chain.get_mut(index) {
                step.enabled = on;
            }
            Task::none()
        }
        ProductivityMsg::ChainStepMoved(index, up) => {
            let len = state.productivity.chain.len();
            if index < len {
                if up && index > 0 {
                    state.productivity.chain.swap(index, index - 1);
                } else if !up && index + 1 < len {
                    state.productivity.chain.swap(index, index + 1);
                }
            }
            Task::none()
        }
        ProductivityMsg::ChainStepRemoved(index) => {
            if index < state.productivity.chain.len() {
                state.productivity.chain.remove(index);
            }
            Task::none()
        }
        ProductivityMsg::ChainExtractVarChanged(index, value) => {
            if let Some(step) = state.productivity.chain.get_mut(index) {
                step.extract_var = value;
            }
            Task::none()
        }
        ProductivityMsg::ChainExtractPathChanged(index, value) => {
            if let Some(step) = state.productivity.chain.get_mut(index) {
                step.extract_path = value;
            }
            Task::none()
        }
        ProductivityMsg::ChainCleared => {
            state.productivity.chain.clear();
            state.productivity.chain_outcomes.clear();
            Task::none()
        }
        ProductivityMsg::ChainRun => run_chain(state),
        ProductivityMsg::ChainFinished(outcomes) => {
            state.productivity.chain_running = false;
            let passed = outcomes.iter().filter(|o| o.passed).count();
            state.status_message = Some(crate::i18n::tr_format(
                "Chain finished: {passed}/{total} steps passed",
                &[
                    ("passed", passed.to_string()),
                    ("total", outcomes.len().to_string()),
                ],
            ));
            state.productivity.chain_outcomes = outcomes;
            Task::none()
        }
        ProductivityMsg::BulkFieldChanged(field, value) => {
            let p = &mut state.productivity;
            match field {
                BulkField::AddTags => p.bulk_add_tags = value,
                BulkField::RemoveTags => p.bulk_remove_tags = value,
                BulkField::HeaderName => p.bulk_header_name = value,
                BulkField::HeaderValue => p.bulk_header_value = value,
                BulkField::RemoveHeader => p.bulk_remove_header = value,
                BulkField::UrlFrom => p.bulk_url_from = value,
                BulkField::UrlTo => p.bulk_url_to = value,
                BulkField::Method => p.bulk_method = value,
            }
            Task::none()
        }
        ProductivityMsg::BulkApplied => {
            apply_bulk(state);
            Task::none()
        }
        ProductivityMsg::FakerRegenerated => {
            state.productivity.refresh_faker_preview();
            Task::none()
        }
        ProductivityMsg::FakerInserted(token) => {
            let tab = state.tabs.active_tab_mut();
            let mut url = tab.url.clone();
            url.push_str(&format!("{{{{{token}}}}}"));
            tab.set_url(url);
            tab.modified = true;
            state.productivity.note = Some(crate::i18n::tr_format(
                "{{{token}}} inserted into the active tab's URL.",
                &[("token", token)],
            ));
            Task::none()
        }
    }
}

fn split_tags(text: &str) -> Vec<String> {
    text.split([',', ';'])
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect()
}

fn apply_bulk(state: &mut AppState) {
    let selected = state.productivity.selected.clone();
    if selected.is_empty() {
        state.productivity.note =
            Some(crate::i18n::tr("Select at least one request first.").to_owned());
        return;
    }
    let method = {
        let text = state.productivity.bulk_method.trim().to_owned();
        if text.is_empty() {
            None
        } else {
            match HttpMethod::from_str(&text) {
                Ok(method) => Some(method),
                Err(_) => {
                    state.productivity.note = Some(crate::i18n::tr_format(
                        "Unknown method {method} (GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS).",
                        &[("method", format!("{text:?}"))],
                    ));
                    return;
                }
            }
        }
    };
    let edit = BulkEdit {
        add_tags: split_tags(&state.productivity.bulk_add_tags),
        remove_tags: split_tags(&state.productivity.bulk_remove_tags),
        header_name: state.productivity.bulk_header_name.clone(),
        header_value: state.productivity.bulk_header_value.clone(),
        remove_header: state.productivity.bulk_remove_header.clone(),
        url_from: state.productivity.bulk_url_from.clone(),
        url_to: state.productivity.bulk_url_to.clone(),
        method,
    };
    if edit.is_empty() {
        state.productivity.note =
            Some(crate::i18n::tr("Fill in at least one bulk-edit change.").to_owned());
        return;
    }
    let clean_tabs: HashSet<String> = state
        .tabs
        .tabs
        .iter()
        .filter(|tab| !tab.modified)
        .map(|tab| tab.id.clone())
        .collect();
    let mut changed: Vec<SavedRequest> = Vec::new();
    for (collection_id, requests) in &mut state.requests {
        for request in requests.iter_mut() {
            if !selected.contains(&request_key(collection_id, &request.id)) {
                continue;
            }
            if apply_bulk_edit([&mut *request], &edit) == 1 {
                changed.push(request.clone());
            }
        }
    }
    if changed.is_empty() {
        state.productivity.note = Some(crate::i18n::tr("No requests changed.").to_owned());
        return;
    }
    let count = changed.len();
    state.write(
        changed
            .iter()
            .cloned()
            .map(|r| Change::PutRequest(Box::new(r)))
            .collect(),
    );
    crate::app::boot::persist_workspace_folders(state);
    for saved in &changed {
        for tab in &mut state.tabs.tabs {
            if tab.saved_as.as_ref() == Some(&(saved.collection_id.clone(), saved.id.clone())) {
                if clean_tabs.contains(&tab.id) {
                    tab.method.clone_from(&saved.method);
                    tab.headers.clone_from(&saved.headers);
                    tab.tags.clone_from(&saved.tags);
                    tab.set_url(saved.url.clone());
                    tab.modified = false;
                } else {
                    tab.modified = true;
                }
            }
        }
    }
    state.status_message = Some(crate::i18n::tr_format(
        "Bulk edit: {count} requests updated",
        &[("count", count.to_string())],
    ));
    state.productivity.note = Some(crate::i18n::tr_format(
        "{count} requests updated and saved.",
        &[("count", count.to_string())],
    ));
}

/// Runs enabled chain steps in order. Each step resolves with its
/// collection's scoped environment plus variables extracted so far
/// (extracted values win); a failed extraction or transport error stops
/// the chain, since later steps would run on missing data.
fn run_chain(state: &mut AppState) -> Task<Message> {
    if state.productivity.chain_running {
        return Task::none();
    }
    let available: HashSet<String> = rows(state).into_iter().map(|r| r.key).collect();
    let errors = validate_chain(&state.productivity.chain, &available);
    if !errors.is_empty() {
        state.productivity.note = Some(errors.join(" "));
        return Task::none();
    }
    let mut steps = Vec::new();
    for step in state.productivity.chain.iter().filter(|s| s.enabled) {
        let Some(row) = find(state, &step.key) else {
            continue;
        };
        let env = state.scoped_env_for(Some(&row.request.collection_id));
        steps.push((step.clone(), row.request.clone(), env));
    }
    let client = match state.http() {
        Ok(client) => client.clone(),
        Err(error) => {
            state.productivity.note = Some(crate::i18n::tr_format(
                "Couldn't prepare the HTTP client: {error}",
                &[("error", error.to_string())],
            ));
            return Task::none();
        }
    };
    let global = Scripts {
        pre_request: state.global_pre_request_editor.text(),
        test: state.global_test_editor.text(),
    };
    let timeout = state.request_timeout();
    state.productivity.chain_running = true;
    state.productivity.chain_outcomes.clear();
    state.productivity.note = None;
    Task::perform(
        async move {
            let mut extracted: Vec<(String, String)> = Vec::new();
            let mut outcomes = Vec::new();
            for (step, saved, base_env) in steps {
                let mut env =
                    base_env.unwrap_or_else(|| nyawit_core::domain::environment::AppEnvironment {
                        id: "chain".into(),
                        name: "chain".into(),
                        variables: Default::default(),
                        is_active: true,
                        var_meta: Default::default(),
                        extends: None,
                    });
                for (name, value) in &extracted {
                    env.variables.insert(name.clone(), value.clone());
                }
                let request = Request::from(saved);
                let per_request = request
                    .timeout_ms
                    .filter(|ms| *ms > 0)
                    .map_or(timeout, Duration::from_millis);
                let runner = Runner::new(
                    crate::services::http::ReqwestTransport::new(client.clone()),
                    SendOptions {
                        timeout: per_request,
                        ..SendOptions::default()
                    },
                );
                let run = runner
                    .run(
                        nyawit_script::Engine::shared(),
                        &global,
                        request,
                        Some(&mut env),
                    )
                    .await;
                let response = run.response.clone().unwrap_or_default();
                let mut note = String::new();
                let mut passed = response.error.is_none() && run.pre_request.error.is_none();
                if let Some(error) = &run.pre_request.error {
                    note = crate::i18n::tr_format(
                        "Script failed: {error}",
                        &[("error", error.to_string())],
                    );
                } else if let Some(error) = &response.error {
                    error.clone_into(&mut note);
                }
                let var = step.extract_var.trim();
                if passed && !var.is_empty() {
                    let headers: Vec<(String, String)> = response
                        .headers
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    match extract_value(
                        &response.body,
                        &headers,
                        response.status,
                        &step.extract_path,
                    ) {
                        Some(value) => {
                            note = format!("{var} = {}", mask_extracted(var, &value));
                            extracted.push((var.to_owned(), value));
                        }
                        None => {
                            passed = false;
                            note = crate::i18n::tr_format(
                                "Extraction of {var} from {path} not found; chain stopped.",
                                &[
                                    ("var", var.to_owned()),
                                    ("path", format!("{:?}", step.extract_path)),
                                ],
                            );
                        }
                    }
                }
                outcomes.push(ChainOutcome {
                    name: step.name.clone(),
                    status: response.status,
                    note,
                    passed,
                });
                if !passed {
                    break;
                }
            }
            outcomes
        },
        |outcomes| Message::Productivity(ProductivityMsg::ChainFinished(outcomes)),
    )
}

/// Extracted secrets show masked; the real value flows to the next step.
fn mask_extracted(var: &str, value: &str) -> String {
    if nyawit_core::secrets::is_credential_name(var) {
        "••••••".to_owned()
    } else if value.chars().count() > 60 {
        format!("{}…", value.chars().take(60).collect::<String>())
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::productivity::ProductivityTab;
    use crate::test_support::TempDir;

    fn state_with_requests(dir: &TempDir) -> AppState {
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let collection = nyawit_core::domain::collection::Collection::new("API".into());
        let mut login = SavedRequest::new_in(collection.id.clone(), "Login".into());
        login.url = "https://old.example.com/login".into();
        login.tags = vec!["auth".into()];
        let mut items = SavedRequest::new_in(collection.id.clone(), "Items".into());
        items.url = "https://old.example.com/items".into();
        state
            .requests
            .insert(collection.id.clone(), vec![login, items]);
        state.collections.push(collection);
        state
    }

    #[test]
    fn marks_filter_bulk_and_chain_flow() {
        let dir = TempDir::new("productivity");
        let mut state = state_with_requests(&dir);
        let _ = handle(&mut state, ProductivityMsg::Opened);
        assert!(state.productivity.open);
        let login_key = rows(&state)
            .into_iter()
            .find(|r| r.request.name == "Login")
            .unwrap()
            .key;
        let _ = handle(
            &mut state,
            ProductivityMsg::FavoriteToggled(login_key.clone()),
        );
        let _ = handle(&mut state, ProductivityMsg::PinToggled(login_key));
        let _ = handle(&mut state, ProductivityMsg::TagFilterChanged("auth".into()));
        assert_eq!(filtered_rows(&state).len(), 1);
        let _ = handle(&mut state, ProductivityMsg::TagFilterChanged(String::new()));
        let _ = handle(&mut state, ProductivityMsg::SelectFiltered);
        assert_eq!(state.productivity.selected.len(), 2);
        let _ = handle(
            &mut state,
            ProductivityMsg::BulkFieldChanged(BulkField::AddTags, "smoke, regression".into()),
        );
        let _ = handle(
            &mut state,
            ProductivityMsg::BulkFieldChanged(BulkField::UrlFrom, "old.example.com".into()),
        );
        let _ = handle(
            &mut state,
            ProductivityMsg::BulkFieldChanged(BulkField::UrlTo, "new.example.com".into()),
        );
        let _ = handle(&mut state, ProductivityMsg::BulkApplied);
        for row in rows(&state) {
            assert!(
                row.request.url.contains("new.example.com"),
                "{}",
                row.request.url
            );
            assert!(row.request.tags.contains(&"smoke".to_owned()));
        }
        let _ = handle(&mut state, ProductivityMsg::AddSelectedToChain);
        assert_eq!(state.productivity.chain.len(), 2);
        let _ = handle(
            &mut state,
            ProductivityMsg::ChainExtractVarChanged(0, "token".into()),
        );
        let _ = handle(
            &mut state,
            ProductivityMsg::ChainExtractPathChanged(0, "$.data.token".into()),
        );
        let available: HashSet<String> = rows(&state).into_iter().map(|r| r.key).collect();
        assert!(validate_chain(&state.productivity.chain, &available).is_empty());
        let _ = handle(&mut state, ProductivityMsg::ChainStepMoved(1, true));
        assert_eq!(state.productivity.chain[0].name, "Items");
        let _ = handle(
            &mut state,
            ProductivityMsg::TabSelected(ProductivityTab::Faker),
        );
        assert!(!state.productivity.faker_preview.is_empty());
        let _ = handle(
            &mut state,
            ProductivityMsg::FakerInserted("$randomEmail".into()),
        );
        assert!(state.tabs.active_tab().url.contains("{{$randomEmail}}"));
    }
}
