//! Global search & replace across every collection (Ctrl+Shift+H):
//! full-text over the loaded requests, plus name/URL hits from the
//! lazy index for folders never opened. Replace rewrites the editable
//! fields and persists exactly the changed requests.

use std::collections::HashSet;

use iced::Task;
use iced::widget::operation;

use nyawit_core::search::{SearchHit, SearchOptions, replace_in_requests, search_requests};

use crate::app::{AppState, GlobalSearchState};
use crate::message::{GlobalSearchMsg, Message, SidebarMsg};

pub const QUERY_ID: &str = "global-search-query";

pub(super) fn handle(state: &mut AppState, msg: GlobalSearchMsg) -> Task<Message> {
    match msg {
        GlobalSearchMsg::Open => {
            state.palette_open = false;
            state.global_search = Some(GlobalSearchState::default());
            operation::focus(QUERY_ID)
        }
        GlobalSearchMsg::Close => {
            state.global_search = None;
            Task::none()
        }
        GlobalSearchMsg::QueryChanged(query) => {
            if let Some(search) = &mut state.global_search {
                search.query = query;
                search.status = None;
            }
            refresh(state);
            Task::none()
        }
        GlobalSearchMsg::ReplacementChanged(replacement) => {
            if let Some(search) = &mut state.global_search {
                search.replacement = replacement;
            }
            Task::none()
        }
        GlobalSearchMsg::CaseSensitiveToggled => {
            if let Some(search) = &mut state.global_search {
                search.case_sensitive = !search.case_sensitive;
            }
            refresh(state);
            Task::none()
        }
        GlobalSearchMsg::HitSelected(index) => {
            let request_id = state
                .global_search
                .as_ref()
                .and_then(|search| search.hits.get(index))
                .map(|hit| hit.request_id.clone());
            state.global_search = None;
            match request_id {
                Some(id) => Task::done(Message::Sidebar(SidebarMsg::RequestOpened(id))),
                None => Task::none(),
            }
        }
        GlobalSearchMsg::ReplaceAll => {
            replace_all(state);
            Task::none()
        }
    }
}

fn options(state: &AppState) -> SearchOptions {
    SearchOptions {
        case_sensitive: state
            .global_search
            .as_ref()
            .is_some_and(|search| search.case_sensitive),
    }
}

fn refresh(state: &mut AppState) {
    let Some(search) = &state.global_search else {
        return;
    };
    let query = search.query.clone();
    let options = options(state);
    let mut hits = Vec::new();
    if !query.is_empty() {
        for requests in state.requests.values() {
            hits.extend(search_requests(requests, &query, options));
        }
        // Folders never opened are only in the metadata index: their
        // name and URL still search, marked by the field label.
        let in_memory: HashSet<&str> = state
            .requests
            .values()
            .flatten()
            .map(|request| request.id.as_str())
            .collect();
        let needle = if options.case_sensitive {
            query.clone()
        } else {
            query.to_lowercase()
        };
        for entry in &state.lazy.index {
            if in_memory.contains(entry.request_id.as_str()) {
                continue;
            }
            for (field, text) in [("Name", &entry.name), ("URL", &entry.url)] {
                let haystack = if options.case_sensitive {
                    text.clone()
                } else {
                    text.to_lowercase()
                };
                if haystack.contains(&needle) {
                    hits.push(SearchHit {
                        request_id: entry.request_id.clone(),
                        collection_id: entry.collection_id.clone(),
                        request_name: entry.name.clone(),
                        field,
                        snippet: text.clone(),
                        occurrences: 1,
                    });
                }
            }
        }
    }
    if let Some(search) = &mut state.global_search {
        search.hits = hits;
    }
}

fn replace_all(state: &mut AppState) {
    let Some(search) = &state.global_search else {
        return;
    };
    let (query, replacement) = (search.query.clone(), search.replacement.clone());
    if query.is_empty() {
        return;
    }
    let options = options(state);
    let mut changed_collections: HashSet<String> = HashSet::new();
    let mut changes = Vec::new();
    let (mut requests_changed, mut replacements) = (0, 0);
    for (collection_id, requests) in &mut state.requests {
        let report = replace_in_requests(requests, &query, &replacement, options);
        if report.requests_changed == 0 {
            continue;
        }
        requests_changed += report.requests_changed;
        replacements += report.replacements;
        changed_collections.insert(collection_id.clone());
        if !state.folder_collections.contains_key(collection_id) {
            for id in &report.changed_ids {
                if let Some(request) = requests.iter().find(|r| &r.id == id) {
                    changes.push(nyawit_core::store::Change::PutRequest(Box::new(
                        request.clone(),
                    )));
                }
            }
        }
    }
    if !changes.is_empty() {
        state.write(changes);
    }
    // Folder collections write their own files, once per collection.
    let mut write_error = None;
    for collection_id in &changed_collections {
        if state.folder_collections.contains_key(collection_id)
            && let Err(error) = crate::app::boot::write_folder_collection(state, collection_id)
        {
            write_error = Some(error);
        }
    }
    // Open tabs of changed requests would overwrite the replace on
    // their next save; mark them modified so that is visible, and
    // refresh the ones that were clean from the replaced request.
    let changed_ids: HashSet<String> = state
        .requests
        .values()
        .flatten()
        .filter(|r| changed_collections.contains(&r.collection_id))
        .map(|r| r.id.clone())
        .collect();
    for tab in &mut state.tabs.tabs {
        if let Some((_, id)) = &tab.saved_as
            && changed_ids.contains(id)
            && !tab.modified
            && let Some(request) = state
                .requests
                .values()
                .flatten()
                .find(|r| &r.id == id)
                .cloned()
        {
            let tab_id = tab.id.clone();
            *tab = crate::state::tabs::RequestTabState::from_saved(&request);
            tab.id = tab_id;
        }
    }
    refresh(state);
    if let Some(search) = &mut state.global_search {
        search.status = Some(match write_error {
            Some(error) => format!(
                "Replaced {replacements} match(es) in {requests_changed} request(s), \
                 but a collection folder couldn't be written: {error}"
            ),
            None => format!(
                "Replaced {replacements} match(es) in {requests_changed} request(s) \
                 across {} collection(s)",
                changed_collections.len()
            ),
        });
    }
    state.status_message = Some(format!(
        "Global replace: {replacements} replacement(s) in {requests_changed} request(s)"
    ));
}
