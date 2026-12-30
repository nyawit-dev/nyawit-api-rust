//! Scenario tester workspace handlers: left-rail menu switching,
//! beginner-friendly Flow canvas, right-hand Step Inspector with
//! Response JSON click-to-extract, stable draft buffers (no cursor
//! jumps or broken duration typing), and shared execution through
//! `nyawit-commands::scenario_runtime`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use iced::Task;
use nyawit_commands::scenario_runtime::{ScenarioRuntimeConfig, run_collection_scenario};
use nyawit_core::domain::model::Scripts;
use nyawit_core::scenario::{
    Extract, LoadPreset, LoopSpec, OnFailure, RunControl, RunOverrides, Scenario, ScenarioAssert,
    ScenarioMode, Step, ThinkTime, is_local_url, parse_duration, report_html, report_json,
    report_junit, scenario_from_chain,
};

use crate::app::AppState;
use crate::i18n::t;
use crate::message::{
    AssertField, ExtractField, InspectorTab, Message, ScenarioMsg, SidebarPanel,
};
use crate::state::scenario::{
    ScenarioDialogState, ScenarioReportKind, ScenarioRequestChoice, StepEditorDraft,
};

fn collection_root(state: &AppState, collection_id: &str, name: &str) -> PathBuf {
    state
        .folder_collections
        .get(collection_id)
        .cloned()
        .unwrap_or_else(|| {
            state
                .workspace_dir
                .join("collections")
                .join(nyawit_formats::import::bruno::slug(name))
        })
}

fn refresh_target(state: &mut AppState) {
    let env = state.active_env_for_resolve();
    let env_name = state.active_env().map_or_else(
        || t!("scenario.no_environment").into_owned(),
        |env| env.name.clone(),
    );
    let Some(dialog) = &mut state.scenario_dialog else {
        return;
    };
    let referenced = dialog.draft.request_references();
    let urls: Vec<String> = dialog
        .request_choices
        .iter()
        .filter(|choice| referenced.is_empty() || referenced.contains(&choice.path))
        .filter(|choice| !choice.url.trim().is_empty())
        .map(|choice| nyawit_core::template::substitute(&choice.url, env.as_ref()))
        .filter(|url| url.contains("://"))
        .collect();
    let mut hosts: Vec<String> = Vec::new();
    for url in &urls {
        let host = url
            .split("://")
            .nth(1)
            .unwrap_or(url)
            .split(['/', ':', '?', '#'])
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !host.is_empty() && !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    dialog.target_is_local = !urls.is_empty() && urls.iter().all(|url| is_local_url(url));
    dialog.target_label = match hosts.first() {
        Some(host) if hosts.len() > 1 => format!("{env_name} · {host} (+{})", hosts.len() - 1),
        Some(host) => format!("{env_name} · {host}"),
        None => env_name,
    };
}

/// Builds lightweight `(path, name, method, url)` choices directly
/// from in-memory metadata stubs WITHOUT calling `ensure_collection`
/// or cloning full request bodies/headers/scripts. Opening Scenarios
/// on a large collection uses ~1 MB instead of 200+ MB!
fn collect_request_choices_light(
    state: &AppState,
    collection_id: &str,
    root: &std::path::Path,
) -> (Vec<String>, Vec<ScenarioRequestChoice>) {
    use std::collections::{HashMap, HashSet};
    let mut group_map: HashMap<&str, (&str, &str, bool)> = HashMap::new();
    for g in &state.groups {
        group_map.insert(
            g.id.as_str(),
            (g.name.as_str(), g.parent_id.as_str(), g.parent_is_collection),
        );
    }
    let build_prefix = |start_gid: &str| -> String {
        let mut gid = start_gid;
        let mut parts: Vec<&str> = Vec::new();
        let mut guard = 0usize;
        while let Some(&(name, parent, is_col)) = group_map.get(gid) {
            parts.push(name);
            if is_col || guard > 32 {
                break;
            }
            gid = parent;
            guard += 1;
        }
        parts.reverse();
        parts.join("/")
    };

    let mut choices: Vec<ScenarioRequestChoice> = Vec::new();
    let mut paths: Vec<String> = Vec::new();
    let mut seen_norm: HashSet<String> = HashSet::new();
    // If any folder in the collection is still unloaded on disk, read a single
    // unified lightweight header list (`seq`/name order, zero bodies/scripts!)
    // so the tree matches the exact order shown in the Collections sidebar.
    if !state.lazy.unloaded_groups.is_empty() {
        for meta in nyawit_store::scenario_files::request_file_meta(root) {
            let norm = nyawit_core::scenario::normalize_reference(&meta.path);
            if seen_norm.insert(norm) {
                paths.push(meta.path.clone());
                choices.push(ScenarioRequestChoice {
                    path: meta.path,
                    name: meta.name,
                    method: meta.method,
                    url: meta.url,
                });
            }
        }
        return (paths, choices);
    }
    if let Some(requests) = state.requests.get(collection_id) {
        for req in requests {
            let prefix = req
                .group_id
                .as_deref()
                .map(build_prefix)
                .unwrap_or_default();
            let path = if prefix.is_empty() {
                req.name.clone()
            } else {
                format!("{prefix}/{}", req.name)
            };
            seen_norm.insert(nyawit_core::scenario::normalize_reference(&path));
            paths.push(path.clone());
            choices.push(ScenarioRequestChoice {
                path,
                name: req.name.clone(),
                method: req.method.as_str().to_owned(),
                url: req.url.clone(),
            });
        }
    }
    (paths, choices)
}

fn collect_env_var_names(state: &AppState, collection_id: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Some(col) = state.collections.iter().find(|c| c.id == collection_id) {
        for k in col.variables.keys() {
            if !names.contains(k) {
                names.push(k.clone());
            }
        }
    }
    if let Some(env) = state.active_env() {
        for k in env.variables.keys() {
            if !names.contains(k) {
                names.push(k.clone());
            }
        }
    }
    names.sort();
    names
}

fn open_collection(state: &mut AppState, collection_id: String) {
    let Some(collection) = state
        .collections
        .iter()
        .find(|c| c.id == collection_id)
        .cloned()
    else {
        state.status_message = Some(t!("scenario.collection_gone").into_owned());
        state.sidebar.context_menu = None;
        return;
    };
    let root = collection_root(state, &collection_id, &collection.name);
    let (paths, choices) = collect_request_choices_light(state, &collection_id, &root);
    let env_var_names = collect_env_var_names(state, &collection_id);
    let has_chain = !state.productivity.chain.is_empty();
    let keep_mode = match state.sidebar.panel {
        SidebarPanel::LoadTest => ScenarioMode::Load,
        SidebarPanel::Flows => ScenarioMode::Flow,
        _ => state
            .scenario_dialog
            .as_ref()
            .map_or(ScenarioMode::Flow, |d| d.mode),
    };
    if let Some(dialog) = &mut state.scenario_dialog
        && dialog.collection_id == collection_id
    {
        dialog.collection_name.clone_from(&collection.name);
        dialog.request_paths = paths;
        dialog.request_choices = choices;
        dialog.env_var_names = env_var_names;
        dialog.has_productivity_chain = has_chain;
        dialog.refresh_list();
        dialog.revalidate();
    } else {
        if let Some(dialog) = &state.scenario_dialog
            && dialog.running
        {
            dialog.control.cancel();
        }
        let mut dialog =
            ScenarioDialogState::new(collection_id, collection.name, root, paths);
        dialog.panel_width = state.flows_panel_width;
        dialog.load_panel_width = state.load_panel_width;
        dialog.load_panel_collapsed = state.load_panel_collapsed;
        dialog.request_choices = choices;
        dialog.env_var_names = env_var_names;
        dialog.has_productivity_chain = has_chain;
        // Preserve the active menu (Flows vs Load Test) when switching collections!
        if dialog.mode != keep_mode {
            dialog.mode = keep_mode;
            dialog.restore_panel_texts();
            if let Some(first) = dialog
                .scenarios
                .iter()
                .find(|f| f.mode == keep_mode)
                .map(|f| f.stem.clone())
            {
                dialog.select(&first);
            } else {
                dialog.selected = None;
                dialog.draft = Scenario::new(match keep_mode {
                    ScenarioMode::Flow => t!("scenario.default_flow_name"),
                    ScenarioMode::Load => t!("scenario.default_load_name"),
                }
                .as_ref());
                dialog.draft.mode = keep_mode;
                dialog.step_drafts.clear();
                dialog.rename_text.clear();
                dialog.dirty = false;
            }
        }
        dialog.revalidate();
        state.scenario_dialog = Some(dialog);
    }
    state.sidebar.panel = match keep_mode {
        ScenarioMode::Load => SidebarPanel::LoadTest,
        ScenarioMode::Flow => SidebarPanel::Flows,
    };
    state.sidebar.collapsed = false;
    state.sidebar.context_menu = None;
    refresh_target(state);
}

fn rebuild_set_map(step: &mut Step, rows: &[(String, String)]) {
    let mut map = serde_json::Map::new();
    for (k, v) in rows {
        let key = k.trim();
        if !key.is_empty() {
            map.insert(key.to_owned(), serde_json::Value::String(v.clone()));
        }
    }
    step.set = map;
}

fn parse_assert_value(raw: &str) -> serde_json::Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return serde_json::Value::Null;
    }
    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(trimmed) {
        parsed
    } else {
        serde_json::Value::String(raw.to_owned())
    }
}

pub(crate) fn handle(state: &mut AppState, msg: ScenarioMsg) -> Task<Message> {
    match msg {
        ScenarioMsg::Opened(collection_id) | ScenarioMsg::CollectionSelected(collection_id) => {
            open_collection(state, collection_id);
            Task::none()
        }
        ScenarioMsg::Closed => {
            if let Some(dialog) = &state.scenario_dialog
                && dialog.running
            {
                dialog.control.cancel();
            }
            state.scenario_dialog = None;
            if matches!(
                state.sidebar.panel,
                SidebarPanel::Flows | SidebarPanel::LoadTest
            ) {
                state.sidebar.panel = SidebarPanel::Collections;
            }
            Task::none()
        }
        ScenarioMsg::Selected(stem) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                if dialog.dirty && dialog.selected.is_some() {
                    dialog.autosave();
                }
                dialog.select(&stem);
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::EmptyCreated | ScenarioMsg::QuickStartRequested => {
            create_empty_in_mode(state, None);
            Task::none()
        }
        ScenarioMsg::NewInMode(mode) => {
            create_empty_in_mode(state, Some(mode));
            Task::none()
        }
        ScenarioMsg::LoadSearchChanged(v) => edit(state, |d| d.load_search = v),
        ScenarioMsg::ChartFocusChanged(focus) => edit(state, |d| d.chart_focus = focus),
        ScenarioMsg::LoadRequestToggled(path) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                // Auto-create an unnamed Load Test file on first checkbox toggle
                // so users never have to click "Create" before picking requests!
                if dialog.selected.is_none() {
                    let name = t!("scenario.default_load_name").into_owned();
                    let prev_settings = dialog.load_settings.clone();
                    if let Ok(stem) =
                        nyawit_store::scenario_files::create_scenario(&dialog.root, &name)
                    {
                        dialog.refresh_list();
                        dialog.select(&stem);
                        dialog.mode = ScenarioMode::Load;
                        dialog.draft.mode = ScenarioMode::Load;
                        // Preserve any users/ramp/duration the user typed before checking their first request.
                        dialog.load_settings = prev_settings;
                        dialog.restore_panel_texts();
                        dialog.apply_panel_to_draft();
                    }
                }
                if let Some(pos) = dialog
                    .draft
                    .steps
                    .iter()
                    .position(|s| s.request.as_deref() == Some(path.as_str()))
                {
                    dialog.draft.steps.remove(pos);
                    if pos < dialog.step_drafts.len() {
                        dialog.step_drafts.remove(pos);
                    }
                } else {
                    let name = dialog
                        .request_choices
                        .iter()
                        .find(|c| c.path == path)
                        .map_or_else(
                            || path.rsplit('/').next().unwrap_or(&path).to_owned(),
                            |c| c.name.clone(),
                        );
                    let step = Step::request(&name, &path);
                    dialog.step_drafts.push(StepEditorDraft::from_step(&step));
                    dialog.draft.steps.push(step);
                }
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::ExampleRequested => {
            if let Some(dialog) = &mut state.scenario_dialog {
                let preview = match_example(dialog);
                if preview.is_empty() {
                    dialog.example_preview = None;
                    dialog.example_preview_checked.clear();
                    dialog.note = Some(t!("scenario.example_none").into_owned());
                } else {
                    dialog.note = None;
                    dialog.example_preview_checked = vec![true; preview.len()];
                    dialog.example_preview = Some(preview);
                }
            }
            Task::none()
        }
        ScenarioMsg::ExamplePreviewToggled(idx) => edit(state, |d| {
            if let Some(checked) = d.example_preview_checked.get_mut(idx) {
                *checked = !*checked;
            }
        }),
        ScenarioMsg::ExampleApproved => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(preview) = dialog.example_preview.take()
            {
                let selected: Vec<String> = preview
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| dialog.example_preview_checked.get(*i).copied().unwrap_or(true))
                    .map(|(_, path)| path)
                    .collect();
                dialog.example_preview_checked.clear();
                if selected.is_empty() {
                    return Task::none();
                }
                let name = if dialog.new_name_text.trim().is_empty() {
                    "Register → Booking".to_owned()
                } else {
                    dialog.new_name_text.trim().to_owned()
                };
                match nyawit_store::scenario_files::create_scenario(&dialog.root, &name) {
                    Ok(stem) => {
                        dialog.refresh_list();
                        dialog.select(&stem);
                        dialog.new_name_text.clear();
                        dialog.draft = example_scenario(&name, &selected);
                        dialog.sync_step_drafts();
                        dialog.sync_details();
                        dialog.sync_threshold_texts_from_draft();
                        dialog.sync_load_advanced_from_draft();
                        dialog.sync_flow_stop_from_draft();
                        dialog.mark_edited();
                        dialog.revalidate();
                        dialog.autosave();
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::ExampleDismissed => edit(state, |d| {
            d.example_preview = None;
            d.example_preview_checked.clear();
        }),
        ScenarioMsg::RenameChanged(value) => edit(state, |d| d.rename_text = value),
        ScenarioMsg::Renamed => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(stem) = dialog.selected.clone()
            {
                let name = dialog.rename_text.trim().to_owned();
                if !name.is_empty() {
                    match nyawit_store::scenario_files::rename_scenario(&dialog.root, &stem, &name)
                    {
                        Ok((new_stem, repaired)) => {
                            dialog.refresh_list();
                            dialog.select(&new_stem);
                            if repaired > 0 {
                                dialog.note = Some(
                                    t!("scenario.renamed_repaired", count = repaired).into_owned(),
                                );
                            }
                        }
                        Err(why) => dialog.note = Some(why),
                    }
                }
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::Duplicated => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(stem) = dialog.selected.clone()
            {
                match nyawit_store::scenario_files::duplicate_scenario(&dialog.root, &stem) {
                    Ok(new_stem) => {
                        dialog.refresh_list();
                        dialog.select(&new_stem);
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::DeleteRequested => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(stem) = dialog.selected.clone()
                && !dialog.running
            {
                dialog.delete_target_stem = Some(stem);
                dialog.delete_confirm_open = true;
            }
            Task::none()
        }
        ScenarioMsg::DeleteStemRequested(stem) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && !dialog.running
            {
                dialog.delete_target_stem = Some(stem);
                dialog.delete_confirm_open = true;
            }
            Task::none()
        }
        ScenarioMsg::DeleteConfirmed => {
            if let Some(dialog) = &mut state.scenario_dialog
                && dialog.delete_confirm_open
                && let Some(stem) = dialog.delete_target_stem.take().or_else(|| dialog.selected.clone())
            {
                dialog.delete_confirm_open = false;
                match nyawit_store::scenario_files::delete_scenario(&dialog.root, &stem) {
                    Ok(()) => {
                        let was_selected = dialog.selected.as_deref() == Some(stem.as_str());
                        dialog.refresh_list();
                        if was_selected {
                            dialog.selected = None;
                            dialog.report = None;
                            dialog.result_stale = false;
                            dialog.selected_step = None;
                            dialog.detail_step = None;
                            dialog.inspector_open = false;
                            dialog.load_step_dialog = None;
                            dialog.load_add_dialog_open = false;
                            dialog.load_scope_step = None;
                            dialog.load_chart_pan_ms = None;
                            dialog.load_response_filter = 0;
                            dialog.load_status_filter = None;
                            if let Some(first) = dialog
                                .scenarios
                                .iter()
                                .find(|file| file.mode == dialog.mode)
                                .map(|file| file.stem.clone())
                            {
                                dialog.select(&first);
                            } else {
                                dialog.draft = Scenario::new("Scenario");
                                dialog.draft.mode = dialog.mode;
                                dialog.sync_step_drafts();
                                dialog.sync_details();
                                dialog.rename_text.clear();
                                dialog.dirty = false;
                                dialog.autosave_note = None;
                                dialog.revalidate();
                            }
                        }
                        dialog.note = Some(t!("scenario.deleted").into_owned());
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::DeleteCancelled => edit(state, |d| {
            d.delete_confirm_open = false;
            d.delete_target_stem = None;
        }),
        ScenarioMsg::ModeSelected(mode) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && dialog.mode != mode
            {
                dialog.stash_panel_texts();
                dialog.mode = mode;
                dialog.restore_panel_texts();
                dialog.inspector_open = false;
                dialog.detail_step = None;
                dialog.picker_open = false;
                dialog.report = None;
                dialog.result_stale = false;
                // Switching between Flows and Load Test must never silently
                // rewrite a file belonging to the other mode.
                if let Some(sel) = dialog.selected.as_deref()
                    && dialog
                        .scenarios
                        .iter()
                        .find(|f| f.stem == sel)
                        .is_some_and(|f| f.mode != mode)
                {
                    let name = match mode {
                        ScenarioMode::Flow => "New flow",
                        ScenarioMode::Load => "New load test",
                    };
                    dialog.selected = None;
                    dialog.draft = Scenario::new(name);
                    dialog.draft.mode = mode;
                    dialog.step_drafts.clear();
                    dialog.rename_text.clear();
                    dialog.dirty = false;
                }
                dialog.revalidate();
            }
            Task::none()
        }
        ScenarioMsg::UsersChanged(value) => panel_edit(state, |d| d.users_text = value),
        ScenarioMsg::IterationsChanged(value) => panel_edit(state, |d| d.iterations_text = value),
        ScenarioMsg::DurationChanged(value) => panel_edit(state, |d| d.duration_text = value),
        ScenarioMsg::RampChanged(value) => panel_edit(state, |d| d.ramp_text = value),
        ScenarioMsg::ThinkChanged(value) => panel_edit(state, |d| d.think_text = value),
        ScenarioMsg::PresetChanged(value) => panel_edit(state, |d| d.preset_text = value),
        ScenarioMsg::FlowQuickPreset { users, iterations } => panel_edit(state, |d| {
            d.users_text = users.to_string();
            d.iterations_text = iterations.to_string();
        }),
        ScenarioMsg::FlowAdvancedToggled => {
            edit(state, |d| d.flow_advanced_open = !d.flow_advanced_open)
        }
        ScenarioMsg::FlowStopOnFailureToggled(stop) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.flow_stop_on_failure = stop;
                let target = if stop {
                    None
                } else {
                    Some(OnFailure::Continue)
                };
                for step in &mut dialog.draft.steps {
                    step.on_failure = target;
                }
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            Task::none()
        }
        ScenarioMsg::ThresholdEditorToggled => {
            edit(state, |d| d.threshold_editor_open = !d.threshold_editor_open)
        }
        ScenarioMsg::ThresholdErrorChanged(value) => {
            threshold_edit(state, |d| d.threshold_error_text = value)
        }
        ScenarioMsg::ThresholdP95Changed(value) => {
            threshold_edit(state, |d| d.threshold_p95_text = value)
        }
        ScenarioMsg::ThresholdP99Changed(value) => {
            threshold_edit(state, |d| d.threshold_p99_text = value)
        }
        ScenarioMsg::ThresholdRpsChanged(value) => {
            threshold_edit(state, |d| d.threshold_rps_text = value)
        }
        ScenarioMsg::ThresholdQuickPreset => threshold_edit(state, |d| {
            d.threshold_error_text = "1".to_owned();
            d.threshold_p95_text = "800ms".to_owned();
        }),
        ScenarioMsg::LoadAdvancedToggled => {
            edit(state, |d| d.load_advanced_open = !d.load_advanced_open)
        }
        ScenarioMsg::ExecutorChanged(exec) => load_advanced_edit(state, |d| d.executor = exec),
        ScenarioMsg::TotalIterationsChanged(v) => {
            load_advanced_edit(state, |d| d.total_iterations_text = v)
        }
        ScenarioMsg::AbortErrorChanged(v) => load_advanced_edit(state, |d| d.abort_error_text = v),
        ScenarioMsg::RequestTimeoutChanged(v) => {
            load_advanced_edit(state, |d| d.request_timeout_text = v)
        }
        ScenarioMsg::MaxUsersChanged(v) => load_advanced_edit(state, |d| d.max_users_text = v),
        ScenarioMsg::MaxDurationChanged(v) => {
            load_advanced_edit(state, |d| d.max_duration_text = v)
        }
        ScenarioMsg::MaxRequestsChanged(v) => {
            load_advanced_edit(state, |d| d.max_requests_text = v)
        }
        ScenarioMsg::PickerToggled(open) => edit(state, |d| {
            d.picker_open = open;
            if open {
                d.picker_search.clear();
                d.picker_insert_at = None;
                d.picker_replace_step = None;
            }
        }),
        ScenarioMsg::PickerInsertAt(index) => edit(state, |d| {
            d.picker_open = true;
            d.picker_search.clear();
            d.picker_insert_at = Some(index.min(d.draft.steps.len()));
            d.picker_replace_step = None;
        }),
        ScenarioMsg::PickerReplaceStep(index) => edit(state, |d| {
            if index < d.draft.steps.len() {
                d.picker_open = true;
                d.picker_search.clear();
                d.picker_insert_at = None;
                d.picker_replace_step = Some(index);
                d.selected_step = Some(index);
            }
        }),
        ScenarioMsg::PanelWidthChanged(width) => {
            let clamped = width.clamp(300.0, 640.0);
            state.flows_panel_width = clamped;
            edit(state, |d| d.panel_width = clamped)
        }
        ScenarioMsg::PickerSearchChanged(value) => edit(state, |d| d.picker_search = value),
        ScenarioMsg::PickerMoreToggled => {
            edit(state, |d| d.picker_more_open = !d.picker_more_open)
        }
        ScenarioMsg::PickerFolderToggled(key) => edit(state, |d| {
            if !d.picker_expanded_folders.remove(&key) {
                d.picker_expanded_folders.insert(key);
            }
        }),
        ScenarioMsg::LoadFolderToggled(key) => edit(state, |d| {
            if !d.load_expanded_folders.remove(&key) {
                d.load_expanded_folders.insert(key);
            }
        }),
        ScenarioMsg::LoadPanelWidthChanged(w) => {
            let clamped = w.clamp(264.0, 520.0);
            state.load_panel_width = clamped;
            edit(state, |d| d.load_panel_width = clamped)
        }
        ScenarioMsg::LoadPanelCollapsedToggled => {
            let next = !state.load_panel_collapsed;
            state.load_panel_collapsed = next;
            edit(state, |d| d.load_panel_collapsed = next)
        }
        ScenarioMsg::LoadWindowChanged(secs) => {
            edit(state, |d| {
                d.load_window_secs = secs;
                if secs == 0 {
                    d.load_chart_pan_ms = None;
                }
            })
        }
        ScenarioMsg::LoadScopeChanged(scope) => {
            edit(state, |d| d.load_scope_step = scope)
        }
        ScenarioMsg::LoadChartMetricChanged(metric) => {
            edit(state, |d| d.load_chart_metric = metric.min(3))
        }
        ScenarioMsg::LoadChartPanChanged(end_ms) => {
            edit(state, |d| d.load_chart_pan_ms = end_ms)
        }
        ScenarioMsg::LoadStepDialogChanged(step) => edit(state, |d| {
            if d.load_step_dialog != step {
                d.load_response_filter = 0;
                d.load_status_filter = None;
            }
            d.load_step_dialog = step;
        }),
        ScenarioMsg::LoadAddDialogToggled(open) => {
            edit(state, |d| d.load_add_dialog_open = open)
        }
        ScenarioMsg::LoadResponseFilterChanged(tab) => {
            edit(state, |d| d.load_response_filter = tab.min(2))
        }
        ScenarioMsg::LoadStatusFilterChanged(code) => edit(state, |d| {
            if d.load_status_filter == code {
                d.load_status_filter = None;
            } else {
                d.load_status_filter = code;
            }
        }),
        ScenarioMsg::StepOverrideVarAdded(index) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.ensure_step_draft(index);
                if let Some(buf) = dialog.step_drafts.get_mut(index) {
                    buf.override_var_rows.push((String::new(), String::new()));
                }
            }
            Task::none()
        }
        ScenarioMsg::StepOverrideVarChanged(index, row, is_key, value) => {
            let mut changed = false;
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.ensure_step_draft(index);
                if let Some(buf) = dialog.step_drafts.get_mut(index)
                    && let Some(pair) = buf.override_var_rows.get_mut(row)
                {
                    if is_key {
                        pair.0 = value;
                    } else {
                        pair.1 = value;
                    }
                    let rebuilt: std::collections::BTreeMap<String, String> = buf
                        .override_var_rows
                        .iter()
                        .filter(|(k, _)| !k.trim().is_empty())
                        .map(|(k, v)| (k.trim().to_owned(), v.clone()))
                        .collect();
                    if let Some(step) = dialog.draft.steps.get_mut(index) {
                        step.request_override.vars = rebuilt;
                        changed = true;
                    }
                }
                if changed {
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepOverrideVarRemoved(index, row) => {
            let mut changed = false;
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.ensure_step_draft(index);
                if let Some(buf) = dialog.step_drafts.get_mut(index)
                    && row < buf.override_var_rows.len()
                {
                    buf.override_var_rows.remove(row);
                    let rebuilt: std::collections::BTreeMap<String, String> = buf
                        .override_var_rows
                        .iter()
                        .filter(|(k, _)| !k.trim().is_empty())
                        .map(|(k, v)| (k.trim().to_owned(), v.clone()))
                        .collect();
                    if let Some(step) = dialog.draft.steps.get_mut(index) {
                        step.request_override.vars = rebuilt;
                        changed = true;
                    }
                }
                if changed {
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepOverrideUrlChanged(index, url) => step_edit(state, index, |step| {
            step.request_override.url = if url.trim().is_empty() {
                None
            } else {
                Some(url)
            };
        }),
        ScenarioMsg::StepOverrideBodyChanged(index, body) => step_edit(state, index, |step| {
            step.request_override.body = if body.is_empty() { None } else { Some(body) };
        }),
        ScenarioMsg::StepOverrideHeaderAdded(index) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.ensure_step_draft(index);
                if let Some(buf) = dialog.step_drafts.get_mut(index) {
                    buf.override_header_rows.push((String::new(), String::new()));
                }
            }
            Task::none()
        }
        ScenarioMsg::StepOverrideHeaderChanged(index, row, is_key, value) => {
            let mut changed = false;
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.ensure_step_draft(index);
                if let Some(buf) = dialog.step_drafts.get_mut(index)
                    && let Some(pair) = buf.override_header_rows.get_mut(row)
                {
                    if is_key {
                        pair.0 = value;
                    } else {
                        pair.1 = value;
                    }
                    let rebuilt: std::collections::BTreeMap<String, String> = buf
                        .override_header_rows
                        .iter()
                        .filter(|(k, _)| !k.trim().is_empty())
                        .map(|(k, v)| (k.trim().to_owned(), v.clone()))
                        .collect();
                    if let Some(step) = dialog.draft.steps.get_mut(index) {
                        step.request_override.headers = rebuilt;
                        changed = true;
                    }
                }
                if changed {
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepOverrideHeaderRemoved(index, row) => {
            let mut changed = false;
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.ensure_step_draft(index);
                if let Some(buf) = dialog.step_drafts.get_mut(index)
                    && row < buf.override_header_rows.len()
                {
                    buf.override_header_rows.remove(row);
                    let rebuilt: std::collections::BTreeMap<String, String> = buf
                        .override_header_rows
                        .iter()
                        .filter(|(k, _)| !k.trim().is_empty())
                        .map(|(k, v)| (k.trim().to_owned(), v.clone()))
                        .collect();
                    if let Some(step) = dialog.draft.steps.get_mut(index) {
                        step.request_override.headers = rebuilt;
                        changed = true;
                    }
                }
                if changed {
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::LoadRequestAdded(path) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                if dialog.selected.is_none() {
                    let name = t!("scenario.default_load_name").into_owned();
                    let prev_settings = dialog.load_settings.clone();
                    if let Ok(stem) =
                        nyawit_store::scenario_files::create_scenario(&dialog.root, &name)
                    {
                        dialog.refresh_list();
                        dialog.select(&stem);
                        dialog.mode = ScenarioMode::Load;
                        dialog.draft.mode = ScenarioMode::Load;
                        dialog.load_settings = prev_settings;
                        dialog.restore_panel_texts();
                        dialog.apply_panel_to_draft();
                    }
                }
                let base_name = dialog
                    .request_choices
                    .iter()
                    .find(|c| c.path == path)
                    .map_or_else(
                        || path.rsplit('/').next().unwrap_or(&path).to_owned(),
                        |c| c.name.clone(),
                    );
                // Give duplicates a clean unique label so per-request metrics & settings stay separated.
                let mut label = base_name.clone();
                let mut n = 2usize;
                while dialog.draft.steps.iter().any(|s| s.label() == label) {
                    label = format!("{base_name} #{n}");
                    n += 1;
                }
                let step = Step::request(&label, &path);
                dialog.step_drafts.push(StepEditorDraft::from_step(&step));
                dialog.draft.steps.push(step);
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::InspectorAdvancedToggled => {
            edit(state, |d| d.inspector_advanced_open = !d.inspector_advanced_open)
        }
        ScenarioMsg::SmokeCheckRequested => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.stash_panel_texts();
                dialog.mode = ScenarioMode::Flow;
                dialog.users_text = "1".to_owned();
                dialog.iterations_text = "1".to_owned();
                dialog.flow_settings.users_text = "1".to_owned();
                dialog.flow_settings.iterations_text = "1".to_owned();
                dialog.inspector_open = false;
                dialog.revalidate();
            }
            if state
                .scenario_dialog
                .as_ref()
                .is_some_and(|d| d.validation.is_empty() && !d.running)
            {
                run(state)
            } else {
                Task::none()
            }
        }
        ScenarioMsg::RequestPicked(path) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && dialog.request_paths.contains(&path)
            {
                let name = dialog
                    .request_choices
                    .iter()
                    .find(|choice| choice.path == path)
                    .map_or_else(
                        || path.rsplit('/').next().unwrap_or(&path).to_owned(),
                        |choice| choice.name.clone(),
                    );
                if let Some(replace_idx) = dialog.picker_replace_step.take()
                    && let Some(step) = dialog.draft.steps.get_mut(replace_idx)
                {
                    step.request = Some(path);
                    step.name = name;
                    dialog.picker_open = false;
                    dialog.selected_step = Some(replace_idx);
                    dialog.detail_step = Some(replace_idx);
                    dialog.picker_search.clear();
                    dialog.sync_details();
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                } else {
                    let new_step = Step::request(&name, &path);
                    let insert_at = dialog
                        .picker_insert_at
                        .map_or(dialog.draft.steps.len(), |i| i.min(dialog.draft.steps.len()));
                    dialog.draft.steps.insert(insert_at, new_step);
                    dialog.step_drafts.insert(
                        insert_at,
                        StepEditorDraft::from_step(&dialog.draft.steps[insert_at]),
                    );
                    if dialog.picker_insert_at.is_some() {
                        dialog.picker_insert_at = Some(insert_at + 1);
                    }
                    dialog.selected_step = Some(insert_at);
                    dialog.detail_step = Some(insert_at);
                    dialog.inspector_open = false;
                    dialog.picker_search.clear();
                    dialog.sync_details();
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::StepAdded(kind) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                let default_req = if !dialog.add_request_text.is_empty()
                    && dialog.request_paths.contains(&dialog.add_request_text)
                {
                    dialog.add_request_text.clone()
                } else {
                    dialog
                        .request_choices
                        .first()
                        .map(|c| c.path.clone())
                        .or_else(|| dialog.request_paths.first().cloned())
                        .unwrap_or_default()
                };
                let step = match kind {
                    "request" => Step::request(&default_req, &default_req),
                    "identity" | "set" => {
                        let mut set = serde_json::Map::new();
                        set.insert(
                            "email".to_owned(),
                            serde_json::Value::String(
                                "tester-{{run_id}}-{{vu}}@example.test".to_owned(),
                            ),
                        );
                        if kind == "identity" {
                            set.insert(
                                "password".to_owned(),
                                serde_json::Value::String("Secret-{{run_id}}-{{vu}}".to_owned()),
                            );
                        }
                        Step {
                            name: if kind == "identity" {
                                t!("scenario.step_identity_name").into_owned()
                            } else {
                                t!("scenario.step_kind_set").into_owned()
                            },
                            set,
                            enabled: true,
                            ..Step::default()
                        }
                    }
                    "delay" => Step {
                        name: t!("scenario.step_kind_delay").into_owned(),
                        delay: Some(ThinkTime {
                            min: Duration::from_secs(1),
                            max: Duration::from_secs(2),
                        }),
                        enabled: true,
                        ..Step::default()
                    },
                    "assert" => Step {
                        name: t!("scenario.step_kind_assert").into_owned(),
                        assert: vec![ScenarioAssert {
                            expression: "res.status".to_owned(),
                            operator: "in".to_owned(),
                            value: serde_json::json!([200, 201]),
                        }],
                        enabled: true,
                        ..Step::default()
                    },
                    "loop" => Step {
                        name: t!("scenario.step_kind_loop").into_owned(),
                        loop_: Some(LoopSpec {
                            max_iterations: 5,
                            interval: Duration::from_secs(2),
                            until: Some("{{status}} == 'confirmed'".to_owned()),
                            steps: if default_req.is_empty() {
                                Vec::new()
                            } else {
                                vec![Step::request(
                                    default_req.rsplit('/').next().unwrap_or(&default_req),
                                    &default_req,
                                )]
                            },
                        }),
                        enabled: true,
                        ..Step::default()
                    },
                    "scenario" => {
                        let own = dialog.selected.as_deref();
                        let other = dialog
                            .scenarios
                            .iter()
                            .find(|file| Some(file.stem.as_str()) != own)
                            .map(|file| file.stem.clone());
                        Step {
                            name: t!("scenario.step_kind_scenario").into_owned(),
                            scenario: other.or_else(|| Some("sub-flow".to_owned())),
                            enabled: true,
                            ..Step::default()
                        }
                    }
                    "script" => Step {
                        name: "Script".to_owned(),
                        script: Some("set_var(\"stamp\", \"{{run_id}}\")".to_owned()),
                        enabled: true,
                        ..Step::default()
                    },
                    _ => Step::default(),
                };
                let insert_at = dialog
                    .picker_insert_at
                    .take()
                    .map_or(dialog.draft.steps.len(), |i| i.min(dialog.draft.steps.len()));
                dialog.draft.steps.insert(insert_at, step);
                dialog.step_drafts.insert(
                    insert_at,
                    StepEditorDraft::from_step(&dialog.draft.steps[insert_at]),
                );
                dialog.selected_step = Some(insert_at);
                dialog.detail_step = Some(insert_at);
                dialog.inspector_open = true;
                dialog.inspector_tab = InspectorTab::Main;
                dialog.picker_open = false;
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::StepDuplicated(index) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(original) = dialog.draft.steps.get(index).cloned()
            {
                let mut copy = original;
                if !copy.name.trim().is_empty() {
                    copy.name = format!("{} (2)", copy.name);
                }
                let insert_at = index + 1;
                dialog.step_drafts.insert(
                    insert_at,
                    StepEditorDraft::from_step(&copy),
                );
                dialog.draft.steps.insert(insert_at, copy);
                dialog.selected_step = Some(insert_at);
                dialog.detail_step = Some(insert_at);
                dialog.inspector_open = true;
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::StepRemoved(index) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.draft.steps.remove(index);
                if index < dialog.step_drafts.len() {
                    dialog.step_drafts.remove(index);
                }
                for slot in [&mut dialog.selected_step, &mut dialog.detail_step] {
                    match slot {
                        Some(at) if *at == index => *slot = None,
                        Some(at) if *at > index => *at -= 1,
                        _ => {}
                    }
                }
                if dialog.selected_step.is_none() {
                    dialog.inspector_open = false;
                }
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::StepMoved(index, up) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                let len = dialog.draft.steps.len();
                let target = if up {
                    index.checked_sub(1).filter(|_| index < len)
                } else if index + 1 < len {
                    Some(index + 1)
                } else {
                    None
                };
                if let Some(target) = target {
                    dialog.draft.steps.swap(index, target);
                    if dialog.step_drafts.len() == len {
                        dialog.step_drafts.swap(index, target);
                    }
                    for slot in [&mut dialog.selected_step, &mut dialog.detail_step] {
                        match slot {
                            Some(at) if *at == index => *at = target,
                            Some(at) if *at == target => *at = index,
                            _ => {}
                        }
                    }
                    dialog.sync_details();
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepNameChanged(index, value) => {
            step_edit(state, index, |step| step.name = value)
        }
        ScenarioMsg::StepEnabledToggled(index, enabled) => {
            step_edit(state, index, |step| step.enabled = enabled)
        }
        ScenarioMsg::StepRequestChanged(index, path) => {
            let task = step_edit(state, index, |step| {
                if step.name.trim().is_empty() {
                    step.name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                }
                step.request = Some(path);
            });
            refresh_target(state);
            task
        }
        ScenarioMsg::StepWhenChanged(index, value) => step_edit(state, index, |step| {
            step.when = if value.trim().is_empty() {
                None
            } else {
                Some(value)
            };
        }),
        ScenarioMsg::StepOnFailureChanged(index, policy) => {
            let task = step_edit(state, index, |step| step.on_failure = policy);
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.sync_flow_stop_from_draft();
            }
            task
        }
        ScenarioMsg::StepThinkChanged(index, value) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.ensure_step_draft(index);
                dialog.step_drafts[index].think_text = value.clone();
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    dialog.draft.steps[index].think_time = None;
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                } else if let Ok(dur) = parse_duration(trimmed) {
                    dialog.draft.steps[index].think_time = Some(ThinkTime::fixed(dur));
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepExtractAdded(index) => step_edit(state, index, |step| {
            step.extract.push(Extract {
                var: "token".to_owned(),
                from: "$.data.token".to_owned(),
                optional: false,
            });
        }),
        ScenarioMsg::StepExtractRemoved(index, extract_idx) => step_edit(state, index, |step| {
            if extract_idx < step.extract.len() {
                step.extract.remove(extract_idx);
            }
        }),
        ScenarioMsg::StepExtractChanged(index, extract_idx, field, value) => {
            step_edit(state, index, |step| {
                if let Some(extract) = step.extract.get_mut(extract_idx) {
                    match field {
                        ExtractField::Var => extract.var = value,
                        ExtractField::From => extract.from = value,
                    }
                }
            })
        }
        ScenarioMsg::StepExtractOptionalToggled(index, extract_idx, optional) => {
            step_edit(state, index, |step| {
                if let Some(extract) = step.extract.get_mut(extract_idx) {
                    extract.optional = optional;
                }
            })
        }
        ScenarioMsg::ExtractFromResponse {
            step_index,
            var_name,
            json_path,
        } => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(step) = dialog.draft.steps.get_mut(step_index)
            {
                if let Some(existing) = step.extract.iter_mut().find(|e| e.from == json_path) {
                    existing.var = var_name.clone();
                } else {
                    step.extract.push(Extract {
                        var: var_name.clone(),
                        from: json_path,
                        optional: false,
                    });
                }
                dialog.note = Some(t!("scenario.extracted_saved", var = var_name).into_owned());
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            Task::none()
        }
        ScenarioMsg::OpenSourceRequest(path) => {
            let col_id = state
                .scenario_dialog
                .as_ref()
                .map(|d| d.collection_id.clone());
            let target_norm = nyawit_core::scenario::normalize_reference(&path);
            let target_name = path.rsplit('/').next().unwrap_or(&path);
            let req_id = col_id.and_then(|cid| {
                let reqs = state.requests.get(&cid)?;
                // Prefer matching the exact folder path when multiple folders share a request name.
                reqs.iter()
                    .find(|r| {
                        let full = r
                            .group_id
                            .as_deref()
                            .and_then(|gid| state.groups.iter().find(|g| g.id == gid))
                            .map(|g| format!("{}/{}", g.name, r.name));
                        full.as_deref()
                            .is_some_and(|f| nyawit_core::scenario::normalize_reference(f) == target_norm)
                    })
                    .or_else(|| reqs.iter().find(|r| r.name == target_name))
                    .map(|r| r.id.clone())
            });
            state.sidebar.panel = SidebarPanel::Collections;
            if let Some(id) = req_id {
                return Task::done(Message::Sidebar(
                    crate::message::SidebarMsg::RequestOpened(id),
                ));
            }
            Task::none()
        }
        ScenarioMsg::CopyVarTemplate(var_name) => {
            let tpl = format!("{{{{{var_name}}}}}");
            state.status_message = Some(t!("scenario.var_copied", var = tpl.clone()).into_owned());
            iced::clipboard::write(tpl)
        }
        ScenarioMsg::StepAssertAdded(index) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(step) = dialog.draft.steps.get_mut(index)
            {
                step.assert.push(ScenarioAssert {
                    expression: "res.status".to_owned(),
                    operator: "eq".to_owned(),
                    value: serde_json::json!(200),
                });
                dialog.ensure_step_draft(index);
                dialog.step_drafts[index].assert_values.push("200".to_owned());
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            Task::none()
        }
        ScenarioMsg::StepAssertPresetAdded(index, preset) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(step) = dialog.draft.steps.get_mut(index)
            {
                let (expr, op, val, raw) = match preset {
                    "ok" => ("res.status", "in", serde_json::json!([200, 201]), "[200, 201]"),
                    "has_data" => ("res.body.data", "isNotEmpty", serde_json::Value::Null, ""),
                    "fast" => ("res.duration_ms", "lt", serde_json::json!(1000), "1000"),
                    _ => ("res.status", "eq", serde_json::json!(200), "200"),
                };
                step.assert.push(ScenarioAssert {
                    expression: expr.to_owned(),
                    operator: op.to_owned(),
                    value: val,
                });
                dialog.ensure_step_draft(index);
                dialog.step_drafts[index].assert_values.push(raw.to_owned());
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            Task::none()
        }
        ScenarioMsg::StepAssertRemoved(index, assert_idx) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(step) = dialog.draft.steps.get_mut(index)
                && assert_idx < step.assert.len()
            {
                step.assert.remove(assert_idx);
                dialog.ensure_step_draft(index);
                if assert_idx < dialog.step_drafts[index].assert_values.len() {
                    dialog.step_drafts[index].assert_values.remove(assert_idx);
                }
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            Task::none()
        }
        ScenarioMsg::StepAssertChanged(index, assert_idx, field, value) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
                && assert_idx < dialog.draft.steps[index].assert.len()
            {
                dialog.ensure_step_draft(index);
                match field {
                    AssertField::Expression => {
                        dialog.draft.steps[index].assert[assert_idx].expression = value;
                    }
                    AssertField::Operator => {
                        dialog.draft.steps[index].assert[assert_idx].operator = value;
                    }
                    AssertField::Value => {
                        if let Some(slot) =
                            dialog.step_drafts[index].assert_values.get_mut(assert_idx)
                        {
                            *slot = value.clone();
                        }
                        dialog.draft.steps[index].assert[assert_idx].value =
                            parse_assert_value(&value);
                    }
                }
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            Task::none()
        }
        ScenarioMsg::StepSetAdded(index) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.ensure_step_draft(index);
                let mut n = 1;
                let mut key = "var".to_owned();
                while dialog.step_drafts[index]
                    .set_rows
                    .iter()
                    .any(|(k, _)| k == &key)
                {
                    n += 1;
                    key = format!("var_{n}");
                }
                dialog.step_drafts[index].set_rows.push((key, String::new()));
                rebuild_set_map(&mut dialog.draft.steps[index], &dialog.step_drafts[index].set_rows);
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            Task::none()
        }
        ScenarioMsg::StepSetRemoved(index, row_idx) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.ensure_step_draft(index);
                if row_idx < dialog.step_drafts[index].set_rows.len() {
                    dialog.step_drafts[index].set_rows.remove(row_idx);
                    rebuild_set_map(
                        &mut dialog.draft.steps[index],
                        &dialog.step_drafts[index].set_rows,
                    );
                    dialog.sync_details();
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepSetKeyChanged(index, row_idx, new_key) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.ensure_step_draft(index);
                if let Some((k, _)) = dialog.step_drafts[index].set_rows.get_mut(row_idx) {
                    *k = new_key;
                    rebuild_set_map(
                        &mut dialog.draft.steps[index],
                        &dialog.step_drafts[index].set_rows,
                    );
                    dialog.sync_details();
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepSetValueChanged(index, row_idx, new_val) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.ensure_step_draft(index);
                if let Some((_, v)) = dialog.step_drafts[index].set_rows.get_mut(row_idx) {
                    *v = new_val;
                    rebuild_set_map(
                        &mut dialog.draft.steps[index],
                        &dialog.step_drafts[index].set_rows,
                    );
                    dialog.sync_details();
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepDelayMinChanged(index, value) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.ensure_step_draft(index);
                dialog.step_drafts[index].delay_min_text = value.clone();
                if let Ok(min) = parse_duration(value.trim()) {
                    let mut delay = dialog.draft.steps[index].delay.unwrap_or_default();
                    delay.min = min;
                    if delay.max < min {
                        delay.max = min;
                    }
                    dialog.draft.steps[index].delay = Some(delay);
                    dialog.sync_details();
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepDelayMaxChanged(index, value) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.ensure_step_draft(index);
                dialog.step_drafts[index].delay_max_text = value.clone();
                if let Ok(max) = parse_duration(value.trim()) {
                    let mut delay = dialog.draft.steps[index].delay.unwrap_or_default();
                    delay.max = max;
                    if delay.min > max {
                        delay.min = max;
                    }
                    dialog.draft.steps[index].delay = Some(delay);
                    dialog.sync_details();
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepDelayPreset(index, ms) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                let dur = Duration::from_millis(ms);
                dialog.draft.steps[index].delay = Some(ThinkTime::fixed(dur));
                let text = nyawit_core::scenario::format_duration(dur);
                dialog.ensure_step_draft(index);
                dialog.step_drafts[index].delay_min_text.clone_from(&text);
                dialog.step_drafts[index].delay_max_text = text;
                dialog.sync_details();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            Task::none()
        }
        ScenarioMsg::StepLoopMaxChanged(index, value) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.ensure_step_draft(index);
                dialog.step_drafts[index].loop_max_text = value.clone();
                if let Some(loop_) = &mut dialog.draft.steps[index].loop_
                    && let Ok(n) = value.trim().parse::<u32>()
                {
                    loop_.max_iterations = n.clamp(1, 1000);
                    dialog.sync_details();
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepLoopIntervalChanged(index, value) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.ensure_step_draft(index);
                dialog.step_drafts[index].loop_interval_text = value.clone();
                if let Some(loop_) = &mut dialog.draft.steps[index].loop_
                    && let Ok(dur) = parse_duration(value.trim())
                {
                    loop_.interval = dur;
                    dialog.sync_details();
                    dialog.mark_edited();
                    dialog.revalidate();
                    dialog.autosave();
                }
            }
            Task::none()
        }
        ScenarioMsg::StepLoopUntilChanged(index, value) => step_edit(state, index, |step| {
            if let Some(loop_) = &mut step.loop_ {
                loop_.until = if value.trim().is_empty() {
                    None
                } else {
                    Some(value)
                };
            }
        }),
        ScenarioMsg::StepLoopRequestChanged(index, path) => {
            let task = step_edit(state, index, |step| {
                if let Some(loop_) = &mut step.loop_ {
                    let req_name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                    if let Some(first) = loop_.steps.first_mut() {
                        first.request = Some(path);
                        first.name = req_name;
                    } else {
                        loop_.steps.push(Step::request(&req_name, &path));
                    }
                }
            });
            refresh_target(state);
            task
        }
        ScenarioMsg::StepSubflowChanged(index, stem) => {
            step_edit(state, index, |step| step.scenario = Some(stem))
        }
        ScenarioMsg::StepScriptChanged(index, source) => {
            step_edit(state, index, |step| step.script = Some(source))
        }
        ScenarioMsg::StepSelected(index) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                let same = dialog.selected_step == Some(index) && dialog.inspector_open;
                dialog.selected_step = Some(index);
                dialog.detail_step = Some(index);
                dialog.inspector_open = true;
                // If we already ran a Flow and this step has a response,
                // opening it fresh shows Response directly for 1-click extract!
                if !same {
                    let has_resp = dialog.mode == ScenarioMode::Flow
                        && dialog.last_step_result(&dialog.draft.steps[index]).is_some();
                    if has_resp {
                        dialog.inspector_tab = InspectorTab::Response;
                    } else if dialog.inspector_tab == InspectorTab::Response {
                        dialog.inspector_tab = InspectorTab::Main;
                    }
                }
            }
            Task::none()
        }
        ScenarioMsg::InspectorTabSelected(tab) => edit(state, |d| d.inspector_tab = tab),
        ScenarioMsg::InspectorClosed => edit(state, |d| {
            d.inspector_open = false;
            d.selected_step = None;
            d.detail_step = None;
        }),
        ScenarioMsg::StepDetailToggled(index) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                match index.filter(|at| *at < dialog.draft.steps.len()) {
                    Some(at) => {
                        dialog.selected_step = Some(at);
                        dialog.detail_step = Some(at);
                        dialog.inspector_open = true;
                    }
                    None => {
                        dialog.inspector_open = false;
                        dialog.detail_step = None;
                    }
                }
            }
            Task::none()
        }
        ScenarioMsg::HighlightVarToggled(var) => edit(state, |d| {
            if d.highlight_var.as_deref() == Some(var.as_str()) {
                d.highlight_var = None;
            } else {
                d.highlight_var = Some(var);
            }
        }),
        ScenarioMsg::ChartSeriesToggled(series_idx) => edit(state, |d| {
            if let Some(slot) = d.series_visible.get_mut(series_idx) {
                *slot = !*slot;
            }
        }),
        ScenarioMsg::ResultStepToggled(label) => edit(state, |d| {
            if d.expanded_result_step.as_deref() == Some(label.as_str()) {
                d.expanded_result_step = None;
            } else {
                d.expanded_result_step = Some(label);
            }
        }),
        ScenarioMsg::RunRequested => {
            refresh_target(state);
            let Some(dialog) = &mut state.scenario_dialog else {
                return Task::none();
            };
            if dialog.running {
                return Task::none();
            }
            dialog.revalidate();
            if !dialog.validation.is_empty() {
                dialog.note = Some(
                    t!(
                        "scenario.validation_blocked",
                        errors = dialog.validation.join("; ")
                    )
                    .into_owned(),
                );
                return Task::none();
            }
            if dialog.mode == ScenarioMode::Load && load_needs_confirmation(dialog) {
                dialog.load_summary = Some(load_summary(dialog));
                dialog.load_confirm_open = true;
                return Task::none();
            }
            run(state)
        }
        ScenarioMsg::LoadConfirmed => {
            let Some(dialog) = &mut state.scenario_dialog else {
                return Task::none();
            };
            if !dialog.load_confirm_open {
                return Task::none();
            }
            dialog.load_confirm_open = false;
            dialog.load_summary = None;
            run(state)
        }
        ScenarioMsg::LoadCancelled => edit(state, |d| {
            d.load_confirm_open = false;
            d.load_summary = None;
        }),
        ScenarioMsg::StopRequested => {
            if let Some(dialog) = &state.scenario_dialog {
                dialog.control.cancel();
            }
            Task::none()
        }
        ScenarioMsg::Finished { generation, result } => {
            if let Some(dialog) = &mut state.scenario_dialog
                && dialog.generation == generation
            {
                dialog.running = false;
                match result {
                    Ok(report) => {
                        // Verdict banner already communicates passed/stopped/failed;
                        // avoid rendering a duplicate note banner underneath it.
                        dialog.note = None;
                        dialog.report = Some(*report);
                        dialog.result_stale = false;
                        dialog.refresh_list();
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            Task::none()
        }
        ScenarioMsg::ResultDismissed => edit(state, |d| {
            d.report = None;
            d.result_stale = false;
            d.expanded_result_step = None;
        }),
        ScenarioMsg::HistoryToggled => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.history_open = !dialog.history_open;
                if dialog.history_open {
                    dialog.refresh_list();
                    dialog.history_compare_selected.clear();
                }
            }
            Task::none()
        }
        ScenarioMsg::HistoryFilterToggled => edit(state, |d| {
            d.history_filter_current = !d.history_filter_current;
            d.history_compare_selected.clear();
        }),
        ScenarioMsg::HistoryCompareToggled(idx) => edit(state, |d| {
            if let Some(pos) = d.history_compare_selected.iter().position(|&i| i == idx) {
                d.history_compare_selected.remove(pos);
            } else {
                if d.history_compare_selected.len() >= 2 {
                    d.history_compare_selected.remove(0);
                }
                d.history_compare_selected.push(idx);
            }
        }),
        ScenarioMsg::ExportMenuToggled => {
            edit(state, |d| d.export_menu_open = !d.export_menu_open)
        }
        ScenarioMsg::ExportReport(kind) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.export_menu_open = false;
            }
            export_report(state, kind)
        }
        ScenarioMsg::ReportSaved(Ok(path)) => {
            state.status_message = Some(t!("scenario.report_saved", path = path).into_owned());
            Task::none()
        }
        ScenarioMsg::ReportSaved(Err(error)) => {
            state.status_message =
                Some(t!("scenario.report_save_failed", error = error).into_owned());
            Task::none()
        }
        ScenarioMsg::MigrateChain => migrate_chain(state),
    }
}

fn edit(state: &mut AppState, change: impl FnOnce(&mut ScenarioDialogState)) -> Task<Message> {
    if let Some(dialog) = &mut state.scenario_dialog {
        change(dialog);
    }
    Task::none()
}

fn create_empty_in_mode(state: &mut AppState, forced_mode: Option<ScenarioMode>) {
    if let Some(dialog) = &mut state.scenario_dialog {
        let mode = forced_mode.unwrap_or(dialog.mode);
        let default_key = match mode {
            ScenarioMode::Flow => "scenario.default_flow_name",
            ScenarioMode::Load => "scenario.default_load_name",
        };
        let name = if dialog.new_name_text.trim().is_empty() {
            t!(default_key).into_owned()
        } else {
            dialog.new_name_text.trim().to_owned()
        };
        match nyawit_store::scenario_files::create_scenario(&dialog.root, &name) {
            Ok(stem) => {
                dialog.refresh_list();
                dialog.select(&stem);
                dialog.mode = mode;
                dialog.draft.mode = mode;
                dialog.new_name_text.clear();
                dialog.load_search.clear();
                match mode {
                    ScenarioMode::Flow => {
                        let settings = crate::state::scenario::ScenarioRunSettings::flow_default();
                        dialog.flow_settings = settings;
                        dialog.restore_panel_texts();
                        dialog.picker_open = true;
                        dialog.picker_insert_at = None;
                        dialog.picker_replace_step = None;
                    }
                    ScenarioMode::Load => {
                        let settings = crate::state::scenario::ScenarioRunSettings::load_default();
                        dialog.load_settings = settings;
                        dialog.restore_panel_texts();
                        dialog.picker_open = false;
                    }
                }
                dialog.apply_panel_to_draft();
                dialog.autosave();
            }
            Err(why) => dialog.note = Some(why),
        }
    }
    refresh_target(state);
}

fn panel_edit(
    state: &mut AppState,
    change: impl FnOnce(&mut ScenarioDialogState),
) -> Task<Message> {
    if let Some(dialog) = &mut state.scenario_dialog {
        change(dialog);
        dialog.stash_panel_texts();
        dialog.apply_panel_to_draft();
        dialog.mark_edited();
        dialog.revalidate();
        dialog.autosave();
    }
    Task::none()
}

fn step_edit(state: &mut AppState, index: usize, change: impl FnOnce(&mut Step)) -> Task<Message> {
    if let Some(dialog) = &mut state.scenario_dialog
        && let Some(step) = dialog.draft.steps.get_mut(index)
    {
        change(step);
        dialog.sync_details();
        dialog.mark_edited();
        dialog.revalidate();
        dialog.autosave();
    }
    Task::none()
}

fn threshold_edit(
    state: &mut AppState,
    change: impl FnOnce(&mut ScenarioDialogState),
) -> Task<Message> {
    if let Some(dialog) = &mut state.scenario_dialog {
        change(dialog);
        dialog.apply_thresholds_to_draft();
        dialog.mark_edited();
        dialog.revalidate();
        dialog.autosave();
    }
    Task::none()
}

fn load_advanced_edit(
    state: &mut AppState,
    change: impl FnOnce(&mut ScenarioDialogState),
) -> Task<Message> {
    if let Some(dialog) = &mut state.scenario_dialog {
        change(dialog);
        dialog.apply_load_advanced_to_draft();
        dialog.mark_edited();
        dialog.revalidate();
        dialog.autosave();
    }
    Task::none()
}

fn load_needs_confirmation(dialog: &ScenarioDialogState) -> bool {
    let users = dialog.users_text.trim().parse::<u32>().unwrap_or(0);
    let long = parse_duration(dialog.duration_text.trim())
        .is_ok_and(|duration| duration >= Duration::from_secs(300));
    !dialog.target_is_local || users >= 50 || long
}

fn load_summary(dialog: &ScenarioDialogState) -> String {
    let duration = if dialog.duration_text.trim().is_empty() {
        "—".to_owned()
    } else {
        dialog.duration_text.trim().to_owned()
    };
    t!(
        "scenario.load_summary",
        target = dialog.target_label,
        users = dialog.users_text.trim(),
        duration = duration,
        per_round = dialog.requests_per_round()
    )
    .into_owned()
}

const EXAMPLE_STAGES: [(&str, &[&str]); 4] = [
    ("register", &["register", "signup", "sign-up", "daftar"]),
    ("login", &["login", "signin", "sign-in", "masuk"]),
    (
        "booking",
        &["booking", "jadwal", "schedule", "reserv", "buat-pesanan"],
    ),
    ("checkout", &["checkout", "check-out", "bayar", "payment"]),
];

fn example_stage(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    EXAMPLE_STAGES
        .iter()
        .find(|(_, needles)| needles.iter().any(|needle| lower.contains(needle)))
        .map(|(stage, _)| *stage)
}

const EXAMPLE_EXCLUDES: &[&str] = &[
    "delete", "hapus", "cancel", "batal", "split", "processing", "callback",
    "webhook", "refund", "history", "report", "pdf", "summary", "export", "admin",
];

fn match_example(dialog: &ScenarioDialogState) -> Vec<String> {
    let mut picked: Vec<String> = Vec::new();
    for (stage, needles) in EXAMPLE_STAGES {
        let mut candidates: Vec<&ScenarioRequestChoice> = dialog
            .request_choices
            .iter()
            .filter(|choice| {
                let lower = choice.path.to_ascii_lowercase();
                let name_lower = choice.name.to_ascii_lowercase();
                choice.method != "DELETE"
                    && !EXAMPLE_EXCLUDES.iter().any(|bad| lower.contains(bad))
                    && needles.iter().any(|needle| name_lower.contains(needle) || lower.contains(needle))
                    && example_stage(&choice.path) == Some(stage)
                    && !picked.contains(&choice.path)
            })
            .collect();
        candidates.sort_by_key(|choice| {
            let exact = !needles.contains(&choice.name.to_ascii_lowercase().as_str());
            (choice.method != "POST", exact, choice.name.len(), choice.path.len())
        });
        if let Some(choice) = candidates.first() {
            picked.push(choice.path.clone());
        }
    }
    picked
}

fn example_scenario(name: &str, preview: &[String]) -> Scenario {
    let mut scenario = Scenario::new(name);
    "Each virtual user registers a unique account, logs in with it, then books and checks out."
        .clone_into(&mut scenario.info.description);
    let stages: Vec<Option<&'static str>> =
        preview.iter().map(|path| example_stage(path)).collect();
    if stages
        .iter()
        .any(|stage| matches!(stage, Some("register" | "login")))
    {
        let mut set = Step {
            name: t!("scenario.step_identity_name").into_owned(),
            enabled: true,
            ..Step::default()
        };
        set.set.insert(
            "email".to_owned(),
            serde_json::Value::String("tester-{{run_id}}-{{vu}}@example.test".to_owned()),
        );
        set.set.insert(
            "password".to_owned(),
            serde_json::Value::String("Secret-{{run_id}}-{{vu}}".to_owned()),
        );
        scenario.steps.push(set);
    }
    let has_booking = stages.contains(&Some("booking"));
    for (path, stage) in preview.iter().zip(&stages) {
        let step_name = path.rsplit('/').next().unwrap_or(path);
        let mut step = Step::request(step_name, path);
        match *stage {
            Some("register") => {
                step.extract.push(Extract {
                    var: "user_id".to_owned(),
                    from: "$.data.id".to_owned(),
                    optional: true,
                });
                step.assert.push(ScenarioAssert {
                    expression: "res.status".to_owned(),
                    operator: "in".to_owned(),
                    value: serde_json::json!([200, 201]),
                });
            }
            Some("login") => step.extract.push(Extract {
                var: "token".to_owned(),
                from: "$.data.token".to_owned(),
                optional: true,
            }),
            Some("booking") => step.extract.push(Extract {
                var: "booking_id".to_owned(),
                from: "$.data.id".to_owned(),
                optional: true,
            }),
            Some("checkout") if has_booking => {
                step.when = Some("{{booking_id}} != null".to_owned());
            }
            _ => {}
        }
        scenario.steps.push(step);
    }
    scenario
}

fn run(state: &mut AppState) -> Task<Message> {
    let Some(dialog) = &mut state.scenario_dialog else {
        return Task::none();
    };
    if dialog.running {
        return Task::none();
    }
    dialog.apply_panel_to_draft();
    dialog.apply_thresholds_to_draft();
    dialog.apply_load_advanced_to_draft();
    let stem = match dialog.save() {
        Ok(stem) => stem,
        Err(why) => {
            dialog.note = Some(why);
            return Task::none();
        }
    };
    if !dialog.validation.is_empty() {
        dialog.note = Some(
            t!(
                "scenario.validation_blocked",
                errors = dialog.validation.join("; ")
            )
            .into_owned(),
        );
        return Task::none();
    }
    let collection_id = dialog.collection_id.clone();
    // Load ONLY the requests referenced by this scenario instead of hydrating
    // an entire 200+ MB collection; fall back to `ensure_collection` only if
    // the scenario uses sub-flows or a reference is still missing from memory.
    let has_subflow = !dialog.draft.scenario_references().is_empty();
    let referenced_names: Vec<String> = dialog
        .draft
        .request_references()
        .into_iter()
        .map(|p| p.rsplit('/').next().unwrap_or(&p).to_owned())
        .collect();
    let mut matched_ids: Vec<String> = Vec::new();
    let mut all_found = !has_subflow;
    if let Some(reqs) = state.requests.get(&collection_id) {
        for rname in &referenced_names {
            if let Some(r) = reqs.iter().find(|r| &r.name == rname) {
                matched_ids.push(r.id.clone());
            } else {
                all_found = false;
            }
        }
    } else {
        all_found = false;
    }
    if all_found {
        for rid in matched_ids {
            crate::app::lazy::load_request(state, &rid);
        }
    } else {
        crate::app::lazy::ensure_collection(state, &collection_id);
    }
    let Some(collection) = state
        .collections
        .iter()
        .find(|c| c.id == collection_id)
        .cloned()
    else {
        return Task::none();
    };
    let imported = crate::app::tree::collection_from_state(state, &collection);
    let dialog = state.scenario_dialog.as_mut().expect("checked above");
    let parse_opt = |text: &str| -> Option<Duration> {
        if text.trim().is_empty() {
            None
        } else {
            parse_duration(text).ok()
        }
    };
    let overrides = RunOverrides {
        mode: Some(dialog.mode),
        executor: if dialog.mode == ScenarioMode::Load {
            Some(dialog.executor)
        } else {
            None
        },
        users: dialog.users_text.trim().parse().ok(),
        iterations_per_user: dialog.iterations_text.trim().parse().ok(),
        total_iterations: dialog.total_iterations_text.trim().parse().ok(),
        duration: parse_opt(&dialog.duration_text),
        ramp_up: parse_opt(&dialog.ramp_text),
        preset: if dialog.preset_text.trim().is_empty() {
            None
        } else {
            LoadPreset::parse(&dialog.preset_text)
        },
        think_time: parse_opt(&dialog.think_text).map(ThinkTime::fixed),
        max_users_cap: None,
    };
    let root = dialog.root.clone();
    let live = dialog.live.clone();
    dialog.control = RunControl::new();
    let control = dialog.control.clone();
    dialog.generation += 1;
    let generation = dialog.generation;
    dialog.running = true;
    dialog.report = None;
    dialog.result_stale = false;
    dialog.note = None;
    *live.lock().expect("live lock") = None;
    let config = ScenarioRuntimeConfig {
        env: state.active_env_for_resolve(),
        global: Scripts {
            pre_request: state.global_pre_request_editor.text(),
            test: state.global_test_editor.text(),
        },
        timeout: state.request_timeout(),
        insecure: state.tls_options.accept_invalid_certs,
        host_guard: None,
        scripts_enabled: true,
        contract: None,
    };
    let progress: nyawit_core::scenario::ProgressCallback = Arc::new(move |snapshot| {
        *live.lock().expect("live lock") = Some(snapshot);
    });
    let task_failed = t!("scenario.run_task_failed").into_owned();
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                run_collection_scenario(
                    &root,
                    &imported,
                    &stem,
                    &overrides,
                    config,
                    &control,
                    Some(progress),
                    true,
                )
                .map_err(|errors| errors.join("; "))
            })
            .await
            .unwrap_or(Err(task_failed))
        },
        move |result| {
            Message::Scenario(ScenarioMsg::Finished {
                generation,
                result: result.map(Box::new),
            })
        },
    )
}

fn export_report(state: &mut AppState, kind: ScenarioReportKind) -> Task<Message> {
    let Some(dialog) = &state.scenario_dialog else {
        return Task::none();
    };
    let Some(report) = &dialog.report else {
        return Task::none();
    };
    let (content, extension, filter) = match kind {
        ScenarioReportKind::Html => (report_html(report), "html", "HTML report"),
        ScenarioReportKind::Json => (report_json(report), "json", "JSON report"),
        ScenarioReportKind::Junit => (report_junit(report), "xml", "JUnit report"),
    };
    let file_name = format!(
        "{}-{}-report.{extension}",
        nyawit_core::scenario::scenario_slug(&report.scenario),
        report.mode.as_str()
    );
    Task::perform(
        async move {
            let picked = rfd::AsyncFileDialog::new()
                .set_file_name(&file_name)
                .add_filter(filter, &[extension])
                .save_file()
                .await;
            match picked {
                Some(file) => {
                    let path = file.path().to_path_buf();
                    std::fs::write(&path, content)
                        .map(|()| path.display().to_string())
                        .map_err(|e| e.to_string())
                }
                None => Err("cancelled".to_owned()),
            }
        },
        |result| Message::Scenario(ScenarioMsg::ReportSaved(result)),
    )
}

fn migrate_chain(state: &mut AppState) -> Task<Message> {
    let Some(dialog) = &mut state.scenario_dialog else {
        return Task::none();
    };
    let chain = state.productivity.chain.clone();
    if chain.is_empty() {
        dialog.note = Some(t!("scenario.chain_empty").into_owned());
        return Task::none();
    }
    let paths = dialog.request_paths.clone();
    let collection_id = dialog.collection_id.clone();
    let (scenario, unresolved) = scenario_from_chain("Migrated chain", &chain, |step| {
        let (owner, _request_id) = step.key.split_once('\u{1f}').unwrap_or_default();
        if owner != collection_id {
            return None;
        }
        paths
            .iter()
            .find(|path| path.rsplit('/').next() == Some(step.name.as_str()))
            .cloned()
    });
    if scenario.steps.is_empty() {
        dialog.note = Some(
            t!(
                "scenario.chain_no_match",
                unresolved = unresolved.join(", ")
            )
            .into_owned(),
        );
        return Task::none();
    }
    match nyawit_store::scenario_files::write_scenario(&dialog.root, "migrated-chain", &scenario) {
        Ok(stem) => {
            dialog.refresh_list();
            dialog.select(&stem);
            dialog.note = Some(if unresolved.is_empty() {
                t!("scenario.chain_migrated").into_owned()
            } else {
                t!(
                    "scenario.chain_migrated_partial",
                    unresolved = unresolved.join(", ")
                )
                .into_owned()
            });
        }
        Err(why) => dialog.note = Some(why),
    }
    Task::none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn test_state() -> (TempDir, AppState) {
        let dir = TempDir::new("scenario-update-tests");
        let root = dir.path().join("col");
        std::fs::create_dir_all(root.join("scenarios")).unwrap();
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let mut dialog = ScenarioDialogState::new(
            "c1".into(),
            "Demo".into(),
            root,
            vec!["auth/register".into(), "auth/login".into()],
        );
        dialog.request_choices = vec![
            ScenarioRequestChoice {
                path: "auth/register".into(),
                name: "Register".into(),
                method: "POST".into(),
                url: "/register".into(),
            },
            ScenarioRequestChoice {
                path: "auth/login".into(),
                name: "Login".into(),
                method: "POST".into(),
                url: "/login".into(),
            },
        ];
        state.scenario_dialog = Some(dialog);
        let _ = handle(&mut state, ScenarioMsg::EmptyCreated);
        (dir, state)
    }

    #[test]
    fn flow_quick_preset_resets_both_users_and_iterations() {
        let (_dir, mut state) = test_state();
        let _ = handle(&mut state, ScenarioMsg::UsersChanged("10".into()));
        let _ = handle(&mut state, ScenarioMsg::IterationsChanged("5".into()));
        let _ = handle(
            &mut state,
            ScenarioMsg::FlowQuickPreset {
                users: 1,
                iterations: 1,
            },
        );
        let d = state.scenario_dialog.as_ref().unwrap();
        assert_eq!(d.users_text, "1");
        assert_eq!(d.iterations_text, "1");
    }

    #[test]
    fn set_key_buffer_never_jumps_rows_while_typing() {
        let (_dir, mut state) = test_state();
        let _ = handle(&mut state, ScenarioMsg::StepAdded("identity"));
        let _ = handle(
            &mut state,
            ScenarioMsg::StepSetKeyChanged(0, 0, "user_e".into()),
        );
        let _ = handle(
            &mut state,
            ScenarioMsg::StepSetKeyChanged(0, 0, "user_email".into()),
        );
        let d = state.scenario_dialog.as_ref().unwrap();
        assert_eq!(d.step_drafts[0].set_rows[0].0, "user_email");
        assert!(d.draft.steps[0].set.contains_key("user_email"));
        // Row 1 (password) stayed intact at index 1!
        assert_eq!(d.step_drafts[0].set_rows[1].0, "password");
    }

    #[test]
    fn duration_buffer_preserves_intermediate_typing() {
        let (_dir, mut state) = test_state();
        let _ = handle(&mut state, ScenarioMsg::StepAdded("delay"));
        let _ = handle(&mut state, ScenarioMsg::StepDelayMinChanged(0, "500m".into()));
        assert_eq!(
            state.scenario_dialog.as_ref().unwrap().step_drafts[0].delay_min_text,
            "500m"
        );
        let _ = handle(&mut state, ScenarioMsg::StepDelayMinChanged(0, "500ms".into()));
        let d = state.scenario_dialog.as_ref().unwrap();
        assert_eq!(d.step_drafts[0].delay_min_text, "500ms");
        assert_eq!(
            d.draft.steps[0].delay.unwrap().min,
            Duration::from_millis(500)
        );
    }

    #[test]
    fn extract_from_response_adds_and_updates_without_duplicates() {
        let (_dir, mut state) = test_state();
        let _ = handle(&mut state, ScenarioMsg::RequestPicked("auth/login".into()));
        let _ = handle(
            &mut state,
            ScenarioMsg::ExtractFromResponse {
                step_index: 0,
                var_name: "token".into(),
                json_path: "$.data.token".into(),
            },
        );
        let _ = handle(
            &mut state,
            ScenarioMsg::ExtractFromResponse {
                step_index: 0,
                var_name: "auth_token".into(),
                json_path: "$.data.token".into(),
            },
        );
        let step = &state.scenario_dialog.as_ref().unwrap().draft.steps[0];
        assert_eq!(step.extract.len(), 1);
        assert_eq!(step.extract[0].var, "auth_token");
        assert_eq!(step.extract[0].from, "$.data.token");
    }

    #[test]
    fn picker_insert_at_places_step_between_existing_cards() {
        let (_dir, mut state) = test_state();
        let _ = handle(&mut state, ScenarioMsg::RequestPicked("auth/register".into()));
        let _ = handle(&mut state, ScenarioMsg::RequestPicked("auth/login".into()));
        let _ = handle(&mut state, ScenarioMsg::PickerInsertAt(1));
        let _ = handle(&mut state, ScenarioMsg::StepAdded("delay"));
        let steps = &state.scenario_dialog.as_ref().unwrap().draft.steps;
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].request.as_deref(), Some("auth/register"));
        assert_eq!(steps[1].kind(), "delay");
        assert_eq!(steps[2].request.as_deref(), Some("auth/login"));
    }

    #[test]
    fn deleting_load_item_stays_in_load_mode() {
        let (_dir, mut state) = test_state();
        let root = state.scenario_dialog.as_ref().unwrap().root.clone();
        let flow = Scenario::new("Register Flow");
        let mut load = Scenario::new("API Load");
        load.mode = ScenarioMode::Load;
        nyawit_store::scenario_files::write_scenario(&root, "register-flow", &flow).unwrap();
        nyawit_store::scenario_files::write_scenario(&root, "api-load", &load).unwrap();
        let dialog = state.scenario_dialog.as_mut().unwrap();
        dialog.mode = ScenarioMode::Load;
        dialog.refresh_list();
        dialog.select("api-load");
        let _ = handle(&mut state, ScenarioMsg::DeleteRequested);
        let _ = handle(&mut state, ScenarioMsg::DeleteConfirmed);
        let dialog = state.scenario_dialog.as_ref().unwrap();
        assert_eq!(dialog.mode, ScenarioMode::Load);
        assert_eq!(dialog.draft.mode, ScenarioMode::Load);
        assert!(dialog.selected.is_none());
    }
}
