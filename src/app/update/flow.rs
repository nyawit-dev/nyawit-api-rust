//! Saved flows: the sidebar's Flows section and the editor dialog.
//!
//! Flows load at boot (`app::boot::load_workspace`, reconciled with the
//! workspace's flow files); [`load_task`] remains the Flows header's
//! manual refresh and the fallback first load for states built without
//! boot, and every edit in
//! the dialog writes straight through with `Change::PutFlow`, the way
//! renames apply per keystroke. The dialog rides the runner/export modal
//! slot like the runner dialog does, and a flow run lands in
//! `AppState::runner_dialog`, which the flow dialog reads its results
//! from while it is open.

use std::collections::HashMap;

use iced::Task;
use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::flow::{ExtractRule, ExtractSource, Flow};
use nyawit_core::domain::model::Scripts;
use nyawit_core::store::Change;

use crate::app::AppState;
use crate::message::{FlowMsg, Message};
use crate::services::runner;
use crate::state::flow::FlowDialog;

/// Reads every flow: the workspace's flow files when it has a `flows/`
/// folder (the files are the source of truth, and may hold flows the
/// database cache never saw), otherwise the database. Called from the
/// Flows header's refresh and as the fallback first load when the
/// Collections panel is selected in a state boot didn't fill.
pub(super) fn load_task(state: &AppState) -> Task<Message> {
    let Some(store) = &state.store else {
        return Task::none();
    };
    let dir = state.workspace_dir.clone();
    let read = store.read(|store| {
        nyawit_store::get_all_flows(store.connection())
            .map_err(nyawit_core::store::StoreError::new)
    });
    Task::perform(
        async move {
            let from_db = read.await?;
            if dir.join("flows").is_dir() {
                nyawit_store::file_workspace::load_flows_from_files(&dir)
                    .map_err(|e| e.to_string())
            } else {
                Ok(from_db)
            }
        },
        |result| Message::Flow(FlowMsg::Loaded(result)),
    )
}

pub(super) fn handle(state: &mut AppState, msg: FlowMsg) -> Task<Message> {
    match msg {
        FlowMsg::LoadRequested => {
            state.sidebar.flows_loaded = true;
            load_task(state)
        }
        FlowMsg::Loaded(Ok(flows)) => {
            state.sidebar.flows = flows;
            Task::none()
        }
        FlowMsg::Loaded(Err(error)) => {
            state.status_message = Some(format!("Couldn't load your flows: {error}"));
            Task::none()
        }
        FlowMsg::Opened(id) => {
            let Some(flow) = state.sidebar.flows.iter().find(|f| f.id == id).cloned() else {
                return Task::none();
            };
            open_dialog(state, FlowDialog::new(flow, false));
            Task::none()
        }
        FlowMsg::NewRequested(collection_id) => {
            if !state.collections.iter().any(|c| c.id == collection_id) {
                return Task::none();
            }
            let flow = Flow::new("New flow".to_owned(), collection_id);
            open_dialog(state, FlowDialog::new(flow, true));
            Task::none()
        }
        FlowMsg::NameChanged(name) => {
            if let Some(dialog) = state.sidebar.flow_dialog.as_mut() {
                dialog.flow.name = name;
            }
            persist_dialog(state);
            Task::none()
        }
        FlowMsg::StepRequestPicked(id) => {
            if let Some(dialog) = state.sidebar.flow_dialog.as_mut() {
                dialog.picked_request = Some(id);
            }
            Task::none()
        }
        FlowMsg::StepAdded => {
            if let Some(dialog) = state.sidebar.flow_dialog.as_mut()
                && let Some(request_id) = dialog.picked_request.take()
            {
                dialog.flow.push_step(request_id);
                dialog.extract_drafts.push((String::new(), String::new()));
            }
            persist_dialog(state);
            Task::none()
        }
        FlowMsg::StepRemoved(index) => {
            if let Some(dialog) = state.sidebar.flow_dialog.as_mut()
                && index < dialog.flow.steps.len()
            {
                dialog.flow.steps.remove(index);
                if index < dialog.extract_drafts.len() {
                    dialog.extract_drafts.remove(index);
                }
            }
            persist_dialog(state);
            Task::none()
        }
        FlowMsg::StepMovedUp(index) => {
            move_step(state, index, true);
            Task::none()
        }
        FlowMsg::StepMovedDown(index) => {
            move_step(state, index, false);
            Task::none()
        }
        FlowMsg::ExtractSourceChanged(index, text) => {
            set_draft(state, index, |draft| draft.0 = text);
            Task::none()
        }
        FlowMsg::ExtractVarChanged(index, text) => {
            set_draft(state, index, |draft| draft.1 = text);
            Task::none()
        }
        FlowMsg::ExtractAdded(index) => {
            add_extract(state, index);
            Task::none()
        }
        FlowMsg::ExtractRemoved { step, rule } => {
            if let Some(dialog) = state.sidebar.flow_dialog.as_mut()
                && let Some(extracts) = dialog.flow.steps.get_mut(step).map(|s| &mut s.extract)
                && rule < extracts.len()
            {
                extracts.remove(rule);
            }
            persist_dialog(state);
            Task::none()
        }
        FlowMsg::DeleteRequested(id) => {
            state.sidebar.flows.retain(|f| f.id != id);
            if state
                .sidebar
                .flow_dialog
                .as_ref()
                .is_some_and(|d| d.flow.id == id)
            {
                // Deleting from the sidebar while its editor is open is not
                // reachable (the dialog covers the sidebar); stay safe.
                state.sidebar.flow_dialog = None;
                state.export_dialog_collection = None;
            }
            state.write(vec![Change::DeleteFlow { id }]);
            state.status_message = Some("Flow deleted".to_owned());
            Task::none()
        }
        FlowMsg::RunRequested => run(state),
        FlowMsg::RunCancelRequested => {
            if let Some(dialog) = &state.runner_dialog {
                dialog.request_cancel();
            }
            Task::none()
        }
        FlowMsg::RunFinished { generation, result } => {
            match result {
                Ok(mut run) => {
                    persist_env(state, run.env.take());
                    let note = run.cancelled.then_some(
                        "Run cancelled — showing the steps that finished.".to_owned(),
                    );
                    if let Some(dialog) = &mut state.runner_dialog {
                        dialog.finish_run(generation, run.outcomes, note);
                    }
                }
                Err(error) => {
                    if let Some(dialog) = &mut state.runner_dialog {
                        dialog.finish_run(generation, Vec::new(), Some(error));
                    }
                }
            }
            Task::none()
        }
        FlowMsg::Closed => {
            if let Some(dialog) = &state.runner_dialog
                && dialog.running
            {
                dialog.request_cancel();
            }
            let snapshot = state.runner_dialog.take();
            // Clearing the slot: ours holds the flow's collection id (set
            // on open, and by the runner dialog on a run).
            let flow_collection = state
                .sidebar
                .flow_dialog
                .take()
                .map(|d| d.flow.collection_id);
            if let Some(collection_id) = &flow_collection
                && state.export_dialog_collection.as_deref() == Some(collection_id.as_str())
            {
                state.export_dialog_collection = None;
            } else if flow_collection.is_none()
                && let Some(snapshot) = &snapshot
                && state.export_dialog_collection.as_deref() == Some(snapshot.collection_id.as_str())
            {
                state.export_dialog_collection = None;
            }
            Task::none()
        }
    }
}

fn open_dialog(state: &mut AppState, dialog: FlowDialog) {
    // A stale runner result must not show inside this dialog.
    state.runner_dialog = None;
    state.export_dialog_collection = Some(dialog.flow.collection_id.clone());
    state.sidebar.context_menu = None;
    state.sidebar.flow_dialog = Some(dialog);
}

/// Writes the dialog's flow through: into the sidebar's list and to the
/// store, so closing the dialog never loses an edit.
fn persist_dialog(state: &mut AppState) {
    let Some(dialog) = &state.sidebar.flow_dialog else {
        return;
    };
    let flow = dialog.flow.clone();
    match state.sidebar.flows.iter_mut().find(|f| f.id == flow.id) {
        Some(existing) => *existing = flow.clone(),
        None => state.sidebar.flows.push(flow.clone()),
    }
    state.sidebar.flow_dialog.as_mut().expect("checked above").is_new = false;
    state.write(vec![Change::PutFlow(Box::new(flow))]);
}

fn set_draft(state: &mut AppState, index: usize, edit: impl FnOnce(&mut (String, String))) {
    if let Some(draft) = state
        .sidebar
        .flow_dialog
        .as_mut()
        .and_then(|d| d.extract_drafts.get_mut(index))
    {
        edit(draft);
    }
}

fn move_step(state: &mut AppState, index: usize, up: bool) {
    let Some(dialog) = state.sidebar.flow_dialog.as_mut() else {
        return;
    };
    let len = dialog.flow.steps.len();
    let other = if up {
        index.checked_sub(1)
    } else {
        (index + 1 < len).then_some(index + 1)
    };
    let Some(other) = other.filter(|o| *o < len) else {
        return;
    };
    dialog.flow.steps.swap(index, other);
    if index < dialog.extract_drafts.len() && other < dialog.extract_drafts.len() {
        dialog.extract_drafts.swap(index, other);
    }
    persist_dialog(state);
}

/// Parses a draft's source text: `status`, `header:<name>`, or a body
/// path (`body:<path>` or bare). `None` for an empty source.
fn parse_source(text: &str) -> Option<ExtractSource> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.eq_ignore_ascii_case("status") {
        return Some(ExtractSource::Status);
    }
    if let Some(name) = text
        .strip_prefix("header:")
        .or_else(|| text.strip_prefix("Header:"))
    {
        let name = name.trim();
        return (!name.is_empty()).then(|| ExtractSource::Header(name.to_owned()));
    }
    let path = text
        .strip_prefix("body:")
        .or_else(|| text.strip_prefix("Body:"))
        .unwrap_or(text)
        .trim();
    (!path.is_empty()).then(|| ExtractSource::BodyJsonPointer(path.to_owned()))
}

fn add_extract(state: &mut AppState, index: usize) {
    let Some(dialog) = state.sidebar.flow_dialog.as_mut() else {
        return;
    };
    let Some(draft) = dialog.extract_drafts.get(index) else {
        return;
    };
    let (source_text, var_name) = draft.clone();
    let (Some(source), var_name) = (parse_source(&source_text), var_name.trim().to_owned()) else {
        state.status_message = Some(
            "Extract needs a source (body path, header:<name> or status) and a variable name"
                .to_owned(),
        );
        return;
    };
    if var_name.is_empty() {
        state.status_message = Some("Extract needs a variable name".to_owned());
        return;
    }
    if let Some(step) = dialog.flow.steps.get_mut(index) {
        step.extract.push(ExtractRule { source, var_name });
    }
    if let Some(draft) = dialog.extract_drafts.get_mut(index) {
        draft.0.clear();
        draft.1.clear();
    }
    persist_dialog(state);
}

/// Starts the dialog's flow into `AppState::runner_dialog`, from the
/// saved requests (never from a tab), with the active environment cloned
/// in so scripts' and extracts' changes carry between steps.
fn run(state: &mut AppState) -> Task<Message> {
    if state.runner_dialog.as_ref().is_some_and(|d| d.running) {
        return Task::none();
    }
    let Some(dialog) = state.sidebar.flow_dialog.clone() else {
        return Task::none();
    };
    persist_dialog(state);
    let flow = dialog.flow;
    let Some(saved) = state.requests.get(&flow.collection_id) else {
        state.runner_dialog = Some(runner::RunnerDialogState::new(
            flow.collection_id.clone(),
            flow.name.clone(),
        ));
        let dialog = state.runner_dialog.as_mut().expect("just set");
        let (generation, _) = dialog.begin_run();
        dialog.finish_run(
            generation,
            Vec::new(),
            Some("This flow's collection has no requests.".to_owned()),
        );
        return Task::none();
    };
    let requests_by_id: HashMap<String, SavedRequest> =
        saved.iter().map(|r| (r.id.clone(), r.clone())).collect();
    let global = Scripts {
        pre_request: state.global_pre_request_editor.text(),
        test: state.global_test_editor.text(),
    };
    let env = state.active_env().cloned();
    let timeout = state.request_timeout();
    // The run lands in `runner_dialog`; the flow dialog reads it from
    // there while open (see `ui::layout::dialogs`).
    state.runner_dialog = Some(runner::RunnerDialogState::new(
        flow.collection_id.clone(),
        flow.name.clone(),
    ));
    let (generation, cancel) = state
        .runner_dialog
        .as_mut()
        .expect("just set")
        .begin_run();
    let client = match state.http() {
        Ok(client) => client.clone(),
        Err(error) => {
            if let Some(dialog) = &mut state.runner_dialog {
                dialog.finish_run(
                    generation,
                    Vec::new(),
                    Some(format!("Couldn't set up the HTTP client: {error}")),
                );
            }
            return Task::none();
        }
    };
    Task::perform(
        async move {
            runner::run_flow(client, &flow, &requests_by_id, &global, env, timeout, cancel).await
        },
        move |run| {
            Message::Flow(FlowMsg::RunFinished {
                generation,
                result: Ok(run),
            })
        },
    )
}

/// Writes the environment a run left behind back where a single send's
/// would go, when it changed and belongs to a stored environment (a flow
/// run with no active environment binds into a scratch one, dropped here).
fn persist_env(state: &mut AppState, env: Option<nyawit_core::domain::environment::AppEnvironment>) {
    let Some(env) = env else { return };
    let changed = state
        .environments
        .iter()
        .any(|e| e.id == env.id && e.variables != env.variables);
    if !changed {
        return;
    }
    state.write(vec![Change::PutEnvironment(env.clone())]);
    if let Some(active) = state.environments.iter_mut().find(|e| e.id == env.id) {
        active.variables.clone_from(&env.variables);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Message;
    use crate::test_support::TempDir;

    fn state_with_request() -> (TempDir, AppState) {
        let dir = TempDir::new("flow-update");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.collections =
            vec![nyawit_core::domain::collection::Collection::new("Shop".into())];
        let collection_id = state.collections[0].id.clone();
        let mut request = SavedRequest::new_in(collection_id.clone(), "Login".into());
        request.id = "login".into();
        state.requests.insert(collection_id, vec![request]);
        (dir, state)
    }

    #[test]
    fn parsing_extract_sources() {
        assert_eq!(parse_source("status"), Some(ExtractSource::Status));
        assert_eq!(parse_source("STATUS"), Some(ExtractSource::Status));
        assert_eq!(
            parse_source("header:X-Token"),
            Some(ExtractSource::Header("X-Token".into()))
        );
        assert_eq!(
            parse_source("body:data.token"),
            Some(ExtractSource::BodyJsonPointer("data.token".into()))
        );
        assert_eq!(
            parse_source("data.token"),
            Some(ExtractSource::BodyJsonPointer("data.token".into()))
        );
        assert_eq!(parse_source("  "), None);
        assert_eq!(parse_source("header:"), None);
    }

    #[test]
    fn a_new_flow_is_written_through_on_its_first_edit_and_steps_persist() {
        let (_dir, mut state) = state_with_request();
        let collection_id = state.collections[0].id.clone();

        let _ = handle(&mut state, FlowMsg::NewRequested(collection_id.clone()));
        assert!(state.sidebar.flow_dialog.is_some());
        assert_eq!(state.export_dialog_collection.as_deref(), Some(collection_id.as_str()));
        assert!(state.sidebar.flows.is_empty(), "nothing persisted before an edit");

        let _ = handle(&mut state, FlowMsg::NameChanged("Login flow".into()));
        assert_eq!(state.sidebar.flows.len(), 1);
        assert_eq!(state.sidebar.flows[0].name, "Login flow");

        let _ = handle(&mut state, FlowMsg::StepRequestPicked("login".into()));
        let _ = handle(&mut state, FlowMsg::StepAdded);
        assert_eq!(state.sidebar.flows[0].steps.len(), 1);
        assert_eq!(state.sidebar.flows[0].steps[0].request_id, "login");

        let _ = handle(&mut state, FlowMsg::ExtractSourceChanged(0, "body:data.token".into()));
        let _ = handle(&mut state, FlowMsg::ExtractVarChanged(0, "token".into()));
        let _ = handle(&mut state, FlowMsg::ExtractAdded(0));
        let extracts = &state.sidebar.flows[0].steps[0].extract;
        assert_eq!(extracts.len(), 1);
        assert_eq!(
            extracts[0].source,
            ExtractSource::BodyJsonPointer("data.token".into())
        );

        // Closing clears the modal slot; the flow stays listed.
        let _ = handle(&mut state, FlowMsg::Closed);
        assert!(state.sidebar.flow_dialog.is_none());
        assert_eq!(state.export_dialog_collection, None);
        assert_eq!(state.sidebar.flows.len(), 1);

        // And it landed in the database.
        let conn = state.db();
        let stored = nyawit_store::get_flows(&conn, &collection_id).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].steps[0].extract[0].var_name, "token");
    }

    #[test]
    fn moving_and_removing_steps_reorders_the_saved_flow() {
        let (_dir, mut state) = state_with_request();
        let collection_id = state.collections[0].id.clone();
        let mut second = SavedRequest::new_in(collection_id.clone(), "List".into());
        second.id = "list".into();
        state.requests.get_mut(&collection_id).unwrap().push(second);

        let _ = handle(&mut state, FlowMsg::NewRequested(collection_id));
        let _ = handle(&mut state, FlowMsg::NameChanged("F".into()));
        for id in ["login", "list"] {
            let _ = handle(&mut state, FlowMsg::StepRequestPicked(id.into()));
            let _ = handle(&mut state, FlowMsg::StepAdded);
        }
        let _ = handle(&mut state, FlowMsg::StepMovedDown(0));
        assert_eq!(state.sidebar.flows[0].steps[0].request_id, "list");
        let _ = handle(&mut state, FlowMsg::StepMovedUp(1));
        assert_eq!(state.sidebar.flows[0].steps[0].request_id, "login");
        let _ = handle(&mut state, FlowMsg::StepRemoved(0));
        assert_eq!(state.sidebar.flows[0].steps.len(), 1);
        assert_eq!(state.sidebar.flows[0].steps[0].request_id, "list");
    }

    #[test]
    fn running_a_flow_starts_one_task_in_the_runner_dialog() {
        let (_dir, mut state) = state_with_request();
        let collection_id = state.collections[0].id.clone();
        let _ = handle(&mut state, FlowMsg::NewRequested(collection_id.clone()));
        let _ = handle(&mut state, FlowMsg::NameChanged("F".into()));
        let _ = handle(&mut state, FlowMsg::StepRequestPicked("login".into()));
        let _ = handle(&mut state, FlowMsg::StepAdded);

        let task = handle(&mut state, FlowMsg::RunRequested);
        assert_eq!(task.units(), 1, "the run is exactly one task");
        assert!(state.runner_dialog.as_ref().is_some_and(|d| d.running));
        let _ = handle(&mut state, FlowMsg::Closed);
        assert!(state.runner_dialog.is_none());
    }

    #[test]
    fn loaded_flows_replace_the_sidebar_list() {
        let (_dir, mut state) = state_with_request();
        let flow = Flow::new("Saved".into(), "c".into());
        let _ = crate::app::update::update(
            &mut state,
            Message::Flow(FlowMsg::Loaded(Ok(vec![flow.clone()]))),
        );
        assert_eq!(state.sidebar.flows, vec![flow]);
    }
}
