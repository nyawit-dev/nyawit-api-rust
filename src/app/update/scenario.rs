//! The scenario tester tab: a collection's scenarios, the step-card
//! editor, and runs in Flow Simulation or Performance mode through
//! the shared engine (`nyawit-commands::scenario_runtime`), so GUI,
//! CLI and MCP behave identically.
//!
//! Surface rules from the redesign: edits autosave (no Save button),
//! deleting and big/non-local load runs only happen from their
//! confirmation, the Register → Booking example is matched from the
//! collection's own requests and approved before it is created, each
//! mode keeps its own numbers, and a report left over from an older
//! configuration is marked stale instead of posing as current.

use std::path::PathBuf;
use std::sync::Arc;

use iced::Task;
use nyawit_commands::scenario_runtime::{
    ScenarioRuntimeConfig, collection_scenario_paths, run_collection_scenario,
};
use nyawit_core::domain::group::{ImportedCollection, ImportedGroup};
use nyawit_core::domain::model::Scripts;
use nyawit_core::scenario::{
    Extract, LoadPreset, LoopSpec, RunControl, RunOverrides, Scenario, ScenarioAssert,
    ScenarioMode, Step, ThinkTime, is_local_url, parse_duration, report_html, report_json,
    report_junit, scenario_from_chain,
};

use crate::app::AppState;
use crate::i18n::t;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::{ScenarioDialogState, ScenarioReportKind, ScenarioRequestChoice};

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

/// Picker rows for a collection, in tree order: the same display
/// paths scenarios reference, with each request's name, method and
/// raw URL. File-path aliases validation also accepts are appended
/// with an unknown method so they stay pickable.
fn request_choices(imported: &ImportedCollection, paths: &[String]) -> Vec<ScenarioRequestChoice> {
    fn walk(groups: &[ImportedGroup], prefix: &str, out: &mut Vec<ScenarioRequestChoice>) {
        for group in groups {
            let path = if prefix.is_empty() {
                group.name.clone()
            } else {
                format!("{prefix}/{}", group.name)
            };
            for request in &group.requests {
                out.push(ScenarioRequestChoice {
                    path: format!("{path}/{}", request.name),
                    name: request.name.clone(),
                    method: request.method.as_str().to_owned(),
                    url: request.url.clone(),
                });
            }
            walk(&group.groups, &path, out);
        }
    }
    let mut choices: Vec<ScenarioRequestChoice> = imported
        .requests
        .iter()
        .map(|request| ScenarioRequestChoice {
            path: request.name.clone(),
            name: request.name.clone(),
            method: request.method.as_str().to_owned(),
            url: request.url.clone(),
        })
        .collect();
    walk(&imported.groups, "", &mut choices);
    for path in paths {
        if !choices.iter().any(|choice| &choice.path == path) {
            choices.push(ScenarioRequestChoice {
                name: path.rsplit('/').next().unwrap_or(path).to_owned(),
                path: path.clone(),
                method: String::new(),
                url: String::new(),
            });
        }
    }
    choices
}

/// Recomputes "environment · host" from the active environment and
/// the URLs of the requests the draft steps reference (or every
/// request before any step exists), so the panel always shows what a
/// run would hit.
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
        Some(host) if hosts.len() > 1 => {
            format!("{env_name} · {host} (+{})", hosts.len() - 1)
        }
        Some(host) => format!("{env_name} · {host}"),
        None => format!("{env_name} · {}", t!("scenario.target_unknown")),
    };
}

pub(super) fn handle(state: &mut AppState, msg: ScenarioMsg) -> Task<Message> {
    match msg {
        ScenarioMsg::Opened(collection_id) => {
            crate::app::lazy::ensure_collection(state, &collection_id);
            let Some(collection) = state
                .collections
                .iter()
                .find(|c| c.id == collection_id)
                .cloned()
            else {
                state.status_message = Some(t!("scenario.collection_gone").into_owned());
                state.sidebar.context_menu = None;
                return Task::none();
            };
            let imported = crate::app::tree::collection_from_state(state, &collection);
            let root = collection_root(state, &collection_id, &collection.name);
            let paths = collection_scenario_paths(&root, &imported);
            let choices = request_choices(&imported, &paths);
            // Re-opening the tab on the collection it already shows
            // (sidebar group, scenario row, menu) only refreshes the
            // request choices and the scenario list: the draft, the
            // mode numbers and any run in flight stay untouched.
            if let Some(dialog) = &mut state.scenario_dialog
                && dialog.collection_id == collection_id
            {
                dialog.collection_name.clone_from(&collection.name);
                dialog.request_paths = paths;
                dialog.request_choices = choices;
                dialog.refresh_list();
                dialog.revalidate();
            } else {
                // Switching collections mid-run stops the old run;
                // its result belongs to the collection left behind.
                if let Some(dialog) = &state.scenario_dialog
                    && dialog.running
                {
                    dialog.control.cancel();
                }
                let mut dialog = ScenarioDialogState::new(
                    collection_id.clone(),
                    collection.name.clone(),
                    root,
                    paths,
                );
                dialog.request_choices = choices;
                dialog.revalidate();
                state.scenario_dialog = Some(dialog);
            }
            state.sidebar.context_menu = None;
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::Closed => {
            if let Some(dialog) = &state.scenario_dialog
                && dialog.running
            {
                dialog.control.cancel();
            }
            state.scenario_dialog = None;
            Task::none()
        }
        ScenarioMsg::Selected(stem) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                // Autosave already ran after each edit; this covers a
                // draft whose last edit could not be written.
                if dialog.dirty && dialog.selected.is_some() {
                    dialog.autosave();
                }
                dialog.select(&stem);
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::EmptyCreated => {
            if let Some(dialog) = &mut state.scenario_dialog {
                let name = if dialog.new_name_text.trim().is_empty() {
                    t!("scenario.default_name").into_owned()
                } else {
                    dialog.new_name_text.trim().to_owned()
                };
                match nyawit_store::scenario_files::create_scenario(&dialog.root, &name) {
                    Ok(stem) => {
                        dialog.refresh_list();
                        dialog.select(&stem);
                        dialog.new_name_text.clear();
                        // Straight into adding the first step: two
                        // clicks from empty to a step, nothing guessed.
                        dialog.picker_open = true;
                        dialog.autosave_note = Some(t!("scenario.autosaved").into_owned());
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::ExampleRequested => {
            if let Some(dialog) = &mut state.scenario_dialog {
                let preview = match_example(dialog);
                if preview.is_empty() {
                    dialog.example_preview = None;
                    dialog.note = Some(t!("scenario.example_none").into_owned());
                } else {
                    dialog.note = None;
                    dialog.example_preview = Some(preview);
                }
            }
            Task::none()
        }
        ScenarioMsg::ExampleApproved => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(preview) = dialog.example_preview.take()
            {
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
                        dialog.draft = example_scenario(&name, &preview);
                        dialog.sync_details();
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
        ScenarioMsg::ExampleDismissed => edit(state, |d| d.example_preview = None),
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
                && dialog.selected.is_some()
                && !dialog.running
            {
                dialog.delete_confirm_open = true;
            }
            Task::none()
        }
        ScenarioMsg::DeleteConfirmed => {
            if let Some(dialog) = &mut state.scenario_dialog
                && dialog.delete_confirm_open
                && let Some(stem) = dialog.selected.clone()
            {
                dialog.delete_confirm_open = false;
                match nyawit_store::scenario_files::delete_scenario(&dialog.root, &stem) {
                    Ok(()) => {
                        dialog.selected = None;
                        dialog.report = None;
                        dialog.result_stale = false;
                        dialog.selected_step = None;
                        dialog.detail_step = None;
                        dialog.refresh_list();
                        if let Some(first) = dialog.scenarios.first().map(|file| file.stem.clone())
                        {
                            dialog.select(&first);
                        } else {
                            dialog.draft = Scenario::new("Scenario");
                            dialog.sync_details();
                            dialog.rename_text.clear();
                            dialog.dirty = false;
                            dialog.autosave_note = None;
                            dialog.revalidate();
                        }
                        dialog.note = Some(t!("scenario.deleted").into_owned());
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::DeleteCancelled => edit(state, |d| d.delete_confirm_open = false),
        ScenarioMsg::ModeSelected(mode) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && dialog.mode != mode
            {
                // Each mode keeps its own numbers: stash the outgoing
                // panel, restore the incoming one exactly as left.
                dialog.stash_panel_texts();
                dialog.mode = mode;
                dialog.restore_panel_texts();
                dialog.apply_panel_to_draft();
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            Task::none()
        }
        ScenarioMsg::UsersChanged(value) => panel_edit(state, |d| d.users_text = value),
        ScenarioMsg::DurationChanged(value) => panel_edit(state, |d| d.duration_text = value),
        ScenarioMsg::RampChanged(value) => panel_edit(state, |d| d.ramp_text = value),
        ScenarioMsg::PresetChanged(value) => panel_edit(state, |d| d.preset_text = value),
        ScenarioMsg::PickerToggled(open) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.picker_open = open;
                if open {
                    dialog.picker_search.clear();
                }
            }
            Task::none()
        }
        ScenarioMsg::PickerSearchChanged(value) => edit(state, |d| d.picker_search = value),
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
                dialog.draft.steps.push(Step::request(&name, &path));
                dialog.selected_step = Some(dialog.draft.steps.len() - 1);
                dialog.picker_search.clear();
                // The picker stays open so the next step is one more
                // click; closing it is the user's explicit action.
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            refresh_target(state);
            Task::none()
        }
        ScenarioMsg::StepAdded(kind) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                let step = match kind {
                    "request" => Step::request(
                        &dialog.add_request_text.clone(),
                        &dialog.add_request_text.clone(),
                    ),
                    "set" => Step {
                        name: "Set variables".to_owned(),
                        set: serde_json::Map::from_iter([(
                            "email".to_owned(),
                            serde_json::Value::String(
                                "tester-{{run_id}}-{{vu}}@example.test".to_owned(),
                            ),
                        )]),
                        enabled: true,
                        ..Step::default()
                    },
                    "delay" => Step {
                        name: "Think".to_owned(),
                        delay: Some(ThinkTime {
                            min: std::time::Duration::from_secs(1),
                            max: std::time::Duration::from_secs(3),
                        }),
                        enabled: true,
                        ..Step::default()
                    },
                    "assert" => Step {
                        name: "Assert status".to_owned(),
                        assert: vec![ScenarioAssert {
                            expression: "res.status".to_owned(),
                            operator: "eq".to_owned(),
                            value: serde_json::json!(200),
                        }],
                        enabled: true,
                        ..Step::default()
                    },
                    "loop" => Step {
                        name: "Wait for confirmation".to_owned(),
                        loop_: Some(LoopSpec {
                            max_iterations: 10,
                            interval: std::time::Duration::from_secs(2),
                            until: Some("{{status}} == 'confirmed'".to_owned()),
                            steps: vec![Step::request(
                                &dialog.add_request_text.clone(),
                                &dialog.add_request_text.clone(),
                            )],
                        }),
                        enabled: true,
                        ..Step::default()
                    },
                    "scenario" => Step {
                        name: "Sub-flow".to_owned(),
                        scenario: dialog
                            .scenarios
                            .first()
                            .map(|file| file.stem.clone())
                            .or_else(|| Some("sub-flow".to_owned())),
                        enabled: true,
                        ..Step::default()
                    },
                    "script" => Step {
                        name: "Script".to_owned(),
                        script: Some("set_var(\"stamp\", \"{{run_id}}\")".to_owned()),
                        enabled: true,
                        ..Step::default()
                    },
                    _ => Step::default(),
                };
                dialog.draft.steps.push(step);
                dialog.selected_step = Some(dialog.draft.steps.len() - 1);
                dialog.mark_edited();
                dialog.revalidate();
                dialog.autosave();
            }
            Task::none()
        }
        ScenarioMsg::StepRemoved(index) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.draft.steps.remove(index);
                for slot in [&mut dialog.selected_step, &mut dialog.detail_step] {
                    match slot {
                        Some(at) if *at == index => *slot = None,
                        Some(at) if *at > index => *at -= 1,
                        _ => {}
                    }
                }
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
        ScenarioMsg::StepSelected(index) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.selected_step = Some(index);
            }
            Task::none()
        }
        ScenarioMsg::StepDetailToggled(index) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.detail_step = index.filter(|at| *at < dialog.draft.steps.len());
                if let Some(at) = dialog.detail_step {
                    dialog.selected_step = Some(at);
                }
            }
            Task::none()
        }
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
            // Only a big or non-local load run asks first, and the
            // dialog carries the summary being confirmed.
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
        ScenarioMsg::LoadCancelled => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.load_confirm_open = false;
                dialog.load_summary = None;
            }
            Task::none()
        }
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
                        dialog.note = Some(
                            if report.passed {
                                t!("scenario.run_passed")
                            } else if report.cancelled {
                                t!("scenario.run_stopped")
                            } else {
                                t!("scenario.run_failed")
                            }
                            .into_owned(),
                        );
                        dialog.report = Some(*report);
                        dialog.result_stale = false;
                        dialog.refresh_list();
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            Task::none()
        }
        ScenarioMsg::ResultDismissed => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.report = None;
                dialog.result_stale = false;
            }
            Task::none()
        }
        ScenarioMsg::HistoryToggled => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.history_open = !dialog.history_open;
                if dialog.history_open {
                    dialog.refresh_list();
                }
            }
            Task::none()
        }
        ScenarioMsg::ExportMenuToggled => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.export_menu_open = !dialog.export_menu_open;
            }
            Task::none()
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

/// A plain text/UI-state edit: no draft change, no autosave.
fn edit(state: &mut AppState, change: impl FnOnce(&mut ScenarioDialogState)) -> Task<Message> {
    if let Some(dialog) = &mut state.scenario_dialog {
        change(dialog);
    }
    Task::none()
}

/// A run-panel edit: stash into the mode's settings, apply what
/// parses to the draft, mark any report stale, revalidate visibly
/// and autosave.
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
        dialog.mark_edited();
        dialog.revalidate();
        dialog.autosave();
    }
    Task::none()
}

/// A load run asks for confirmation when it leaves the local
/// machine, or is big: 50+ concurrent users, or five minutes plus.
fn load_needs_confirmation(dialog: &ScenarioDialogState) -> bool {
    let users = dialog.users_text.trim().parse::<u32>().unwrap_or(0);
    let long = parse_duration(dialog.duration_text.trim())
        .is_ok_and(|duration| duration >= std::time::Duration::from_secs(300));
    !dialog.target_is_local || users >= 50 || long
}

/// The sentence the load confirmation shows: where, how many users,
/// how long, and what one round sends.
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

/// The example flow's stages, in order, with the name fragments that
/// match each. A request is only ever matched, never invented, and a
/// DELETE (or anything named like one) never enters the example.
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

/// Matches the Register → Booking example from the collection's own
/// requests for the approval preview. POSTs win over other methods,
/// shorter paths over longer ones; each request is used once.
fn match_example(dialog: &ScenarioDialogState) -> Vec<String> {
    let mut picked: Vec<String> = Vec::new();
    for (stage, needles) in EXAMPLE_STAGES {
        let mut candidates: Vec<&ScenarioRequestChoice> = dialog
            .request_choices
            .iter()
            .filter(|choice| {
                let lower = choice.path.to_ascii_lowercase();
                choice.method != "DELETE"
                    && !lower.contains("delete")
                    && !lower.contains("hapus")
                    && !lower.contains("cancel")
                    && !lower.contains("batal")
                    && needles.iter().any(|needle| lower.contains(needle))
                    && example_stage(&choice.path) == Some(stage)
                    && !picked.contains(&choice.path)
            })
            .collect();
        candidates.sort_by_key(|choice| (choice.method != "POST", choice.path.len()));
        if let Some(choice) = candidates.first() {
            picked.push(choice.path.clone());
        }
    }
    picked
}

/// Builds the approved example: a unique-identity step plus the
/// previewed requests, with the usual optional extracts. Run numbers
/// stay at the Flow defaults — nothing is guessed silently.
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
            name: "Prepare unique identity".to_owned(),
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
    // What runs is what is saved: the file is the scenario.
    dialog.apply_panel_to_draft();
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
    crate::app::lazy::ensure_collection(state, &collection_id);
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
    let parse_opt = |text: &str| -> Option<std::time::Duration> {
        if text.trim().is_empty() {
            None
        } else {
            parse_duration(text).ok()
        }
    };
    let overrides = RunOverrides {
        mode: Some(dialog.mode),
        executor: None,
        users: dialog.users_text.trim().parse().ok(),
        iterations_per_user: dialog.iterations_text.trim().parse().ok(),
        total_iterations: None,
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
        let (owner, request_id) = step.key.split_once('\u{1f}').unwrap_or_default();
        if owner != collection_id {
            return None;
        }
        let _ = request_id;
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
