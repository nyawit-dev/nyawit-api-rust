//! The scenario tester dialog: a collection's scenarios, the step
//! editor, and runs in Flow Simulation or Performance/Load mode
//! through the shared engine (`nyawit-commands::scenario_runtime`),
//! so GUI, CLI and MCP behave identically.

use std::path::PathBuf;
use std::sync::Arc;

use iced::Task;
use nyawit_commands::scenario_runtime::{
    ScenarioRuntimeConfig, collection_scenario_paths, run_collection_scenario,
};
use nyawit_core::domain::model::Scripts;
use nyawit_core::scenario::{
    Extract, LoadPreset, LoopSpec, RunControl, RunOverrides, ScenarioAssert, ScenarioMode, Step,
    ThinkTime, is_local_url, parse_duration, report_html, report_json, report_junit,
    scenario_from_chain,
};

use crate::app::AppState;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::{ScenarioDialogState, ScenarioReportKind};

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
                state.status_message =
                    Some("Scenarios: that collection is no longer in the tree.".to_owned());
                state.sidebar.context_menu = None;
                return Task::none();
            };
            let imported = crate::app::tree::collection_from_state(state, &collection);
            let root = collection_root(state, &collection_id, &collection.name);
            let paths = collection_scenario_paths(&root, &imported);
            state.scenario_dialog = Some(ScenarioDialogState::new(
                collection_id.clone(),
                collection.name.clone(),
                root,
                paths,
            ));
            state.export_dialog_collection = Some(collection_id);
            state.sidebar.context_menu = None;
            Task::none()
        }
        ScenarioMsg::Closed => {
            if let Some(dialog) = &state.scenario_dialog
                && dialog.running
            {
                dialog.control.cancel();
            }
            let closed = state.scenario_dialog.take();
            if let Some(closed) = &closed
                && state.export_dialog_collection.as_deref() == Some(closed.collection_id.as_str())
            {
                state.export_dialog_collection = None;
            }
            Task::none()
        }
        ScenarioMsg::Selected(stem) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.select(&stem);
            }
            Task::none()
        }
        ScenarioMsg::NewNameChanged(value) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.new_name_text = value;
            }
            Task::none()
        }
        ScenarioMsg::Created => {
            if let Some(dialog) = &mut state.scenario_dialog {
                let name = if dialog.new_name_text.trim().is_empty() {
                    "Register Login Booking Checkout".to_owned()
                } else {
                    dialog.new_name_text.trim().to_owned()
                };
                match nyawit_store::scenario_files::create_scenario(&dialog.root, &name) {
                    Ok(stem) => {
                        dialog.refresh_list();
                        dialog.select(&stem);
                        dialog.new_name_text.clear();
                        // A starter flow the user edits: set identity,
                        // then the collection's first requests.
                        if dialog.draft.steps.is_empty() {
                            dialog.draft = starter_scenario(&name, &dialog.request_paths);
                            dialog.sync_details();
                            dialog.dirty = true;
                            let _ = dialog.save();
                        }
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            Task::none()
        }
        ScenarioMsg::RenameChanged(value) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.rename_text = value;
            }
            Task::none()
        }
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
                                dialog.note = Some(format!(
                                    "Renamed; {repaired} sub-flow reference(s) repaired."
                                ));
                            }
                        }
                        Err(why) => dialog.note = Some(why),
                    }
                }
            }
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
            Task::none()
        }
        ScenarioMsg::Deleted => {
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(stem) = dialog.selected.clone()
            {
                match nyawit_store::scenario_files::delete_scenario(&dialog.root, &stem) {
                    Ok(()) => {
                        dialog.selected = None;
                        dialog.refresh_list();
                        if let Some(first) = dialog.scenarios.first().map(|file| file.stem.clone())
                        {
                            dialog.select(&first);
                        }
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            Task::none()
        }
        ScenarioMsg::Saved => {
            if let Some(dialog) = &mut state.scenario_dialog {
                match dialog.save() {
                    Ok(stem) => {
                        dialog.note = Some(format!("Saved scenarios/{stem}.yml"));
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            Task::none()
        }
        ScenarioMsg::ModeSelected(mode) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                dialog.mode = mode;
                dialog.draft.mode = mode;
                dialog.dirty = true;
                // Mode defaults the panel shows, never hidden: flow is
                // a few users with human think time; load is many
                // users, a ramp and a preset shape.
                match mode {
                    ScenarioMode::Flow => {
                        if dialog.users_text.is_empty()
                            || dialog.users_text.parse::<u32>().unwrap_or(0) > 20
                        {
                            "5".clone_into(&mut dialog.users_text);
                        }
                        if dialog.think_text.is_empty() {
                            "500ms".clone_into(&mut dialog.think_text);
                        }
                    }
                    ScenarioMode::Load => {
                        if dialog.users_text.parse::<u32>().unwrap_or(0) < 20 {
                            "100".clone_into(&mut dialog.users_text);
                        }
                        if dialog.ramp_text.is_empty() || dialog.ramp_text == "0s" {
                            "30s".clone_into(&mut dialog.ramp_text);
                        }
                        if dialog.duration_text.is_empty() {
                            "60s".clone_into(&mut dialog.duration_text);
                        }
                    }
                }
            }
            Task::none()
        }
        ScenarioMsg::UsersChanged(value) => edit(state, |d| d.users_text = value),
        ScenarioMsg::IterationsChanged(value) => edit(state, |d| d.iterations_text = value),
        ScenarioMsg::DurationChanged(value) => edit(state, |d| d.duration_text = value),
        ScenarioMsg::RampChanged(value) => edit(state, |d| d.ramp_text = value),
        ScenarioMsg::ThinkChanged(value) => edit(state, |d| d.think_text = value),
        ScenarioMsg::PresetChanged(value) => edit(state, |d| d.preset_text = value),
        ScenarioMsg::ConfirmNonLocalToggled(value) => edit(state, |d| d.confirm_non_local = value),
        ScenarioMsg::AddRequestChanged(value) => edit(state, |d| d.add_request_text = value),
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
                dialog.dirty = true;
                dialog.revalidate();
            }
            Task::none()
        }
        ScenarioMsg::StepRemoved(index) => {
            if let Some(dialog) = &mut state.scenario_dialog
                && index < dialog.draft.steps.len()
            {
                dialog.draft.steps.remove(index);
                dialog.dirty = true;
                dialog.revalidate();
            }
            Task::none()
        }
        ScenarioMsg::StepMoved(index, up) => {
            if let Some(dialog) = &mut state.scenario_dialog {
                let len = dialog.draft.steps.len();
                if up && index > 0 && index < len {
                    dialog.draft.steps.swap(index, index - 1);
                    dialog.dirty = true;
                } else if !up && index + 1 < len {
                    dialog.draft.steps.swap(index, index + 1);
                    dialog.dirty = true;
                }
                dialog.sync_details();
            }
            Task::none()
        }
        ScenarioMsg::StepNameChanged(index, value) => {
            step_edit(state, index, |step| step.name = value)
        }
        ScenarioMsg::StepWhenChanged(index, value) => step_edit(state, index, |step| {
            step.when = if value.trim().is_empty() {
                None
            } else {
                Some(value)
            };
        }),
        ScenarioMsg::StepDetailChanged(index, value) => {
            // One detail line per kind: set pairs `k=v, k2=v2`,
            // extract `var=$.path`, assert `expr op value`, delay a
            // duration, sub-flow a stem, script the source.
            if let Some(dialog) = &mut state.scenario_dialog
                && let Some(step) = dialog.draft.steps.get_mut(index)
            {
                apply_detail(step, &value);
                if let Some(detail) = dialog.details.get_mut(index) {
                    *detail = value;
                }
                dialog.dirty = true;
                dialog.revalidate();
            }
            Task::none()
        }
        ScenarioMsg::StepEnabledToggled(index, enabled) => {
            step_edit(state, index, |step| step.enabled = enabled)
        }
        ScenarioMsg::RunRequested => run(state),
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
                        dialog.note = Some(if report.passed {
                            "Run passed.".to_owned()
                        } else if report.cancelled {
                            "Run stopped.".to_owned()
                        } else {
                            "Run failed; see the step table.".to_owned()
                        });
                        dialog.report = Some(*report);
                        dialog.refresh_list();
                    }
                    Err(why) => dialog.note = Some(why),
                }
            }
            Task::none()
        }
        ScenarioMsg::ExportReport(kind) => export_report(state, kind),
        ScenarioMsg::ReportSaved(Ok(path)) => {
            state.status_message = Some(format!("Report saved to {path}"));
            Task::none()
        }
        ScenarioMsg::ReportSaved(Err(error)) => {
            state.status_message = Some(format!("Couldn't save the report: {error}"));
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

fn step_edit(state: &mut AppState, index: usize, change: impl FnOnce(&mut Step)) -> Task<Message> {
    if let Some(dialog) = &mut state.scenario_dialog
        && let Some(step) = dialog.draft.steps.get_mut(index)
    {
        change(step);
        dialog.dirty = true;
        dialog.revalidate();
    }
    Task::none()
}

fn apply_detail(step: &mut Step, value: &str) {
    let value = value.trim();
    if step.request.is_some() {
        // `path` or `path · extract var=$.path, var2=$.path2`
        if let Some((path, extracts)) = value.split_once('·') {
            step.request = Some(path.trim().to_owned());
            let extracts = extracts.trim().trim_start_matches("extract").trim();
            step.extract = extracts
                .split(',')
                .filter_map(|pair| {
                    let (var, from) = pair.split_once('=')?;
                    Some(Extract {
                        var: var.trim().to_owned(),
                        from: from.trim().to_owned(),
                        optional: false,
                    })
                })
                .collect();
        } else if !value.is_empty() {
            step.request = Some(value.to_owned());
        }
    } else if !step.set.is_empty() || step.kind() == "set" {
        step.set = value
            .split(',')
            .filter_map(|pair| {
                let (name, val) = pair.split_once('=')?;
                Some((
                    name.trim().to_owned(),
                    serde_json::Value::String(val.trim().to_owned()),
                ))
            })
            .collect();
    } else if step.delay.is_some() {
        if let Ok(duration) = parse_duration(value) {
            step.delay = Some(ThinkTime::fixed(duration));
        }
    } else if step.scenario.is_some() {
        step.scenario = Some(value.to_owned());
    } else if step.script.is_some() {
        step.script = Some(value.to_owned());
    } else if !step.assert.is_empty() {
        let parts: Vec<&str> = value.splitn(3, ' ').collect();
        if parts.len() == 3 {
            step.assert = vec![ScenarioAssert {
                expression: parts[0].to_owned(),
                operator: parts[1].to_owned(),
                value: parts[2].parse::<i64>().map_or_else(
                    |_| serde_json::Value::String(parts[2].to_owned()),
                    |number| serde_json::json!(number),
                ),
            }];
        }
    }
}

/// A starter register → login → booking → checkout shape over the
/// collection's own requests, matched by name where possible.
fn starter_scenario(name: &str, request_paths: &[String]) -> nyawit_core::scenario::Scenario {
    let find = |needle: &str| {
        request_paths
            .iter()
            .find(|path| path.to_ascii_lowercase().contains(needle))
            .cloned()
    };
    let mut scenario = nyawit_core::scenario::Scenario::new(name);
    "Each virtual user registers a unique account, logs in with it, then books and checks out."
        .clone_into(&mut scenario.info.description);
    scenario.simulation.users = 100;
    scenario.simulation.ramp_up = std::time::Duration::from_secs(30);
    scenario.simulation.think_time = ThinkTime {
        min: std::time::Duration::from_millis(500),
        max: std::time::Duration::from_millis(1500),
    };
    scenario.simulation.thresholds = nyawit_core::scenario::Thresholds {
        error_rate_max: Some(nyawit_core::scenario::Percent(1.0)),
        p95_max: Some(std::time::Duration::from_millis(800)),
        p99_max: Some(std::time::Duration::from_millis(1500)),
        throughput_min: None,
    };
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
    if let Some(register) = find("register") {
        let mut step = Step::request("Register", &register);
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
        scenario.steps.push(step);
    }
    if let Some(login) = find("login") {
        let mut step = Step::request("Login with the registered account", &login);
        step.extract.push(Extract {
            var: "token".to_owned(),
            from: "$.data.token".to_owned(),
            optional: true,
        });
        scenario.steps.push(step);
    }
    if let Some(booking) = find("booking") {
        let mut step = Step::request("Booking", &booking);
        step.extract.push(Extract {
            var: "booking_id".to_owned(),
            from: "$.data.id".to_owned(),
            optional: true,
        });
        scenario.steps.push(step);
    }
    if let Some(checkout) = find("checkout") {
        let mut step = Step::request("Checkout", &checkout);
        step.when = Some("{{booking_id}} != null".to_owned());
        scenario.steps.push(step);
    }
    if scenario.steps.len() == 1 {
        for path in request_paths.iter().take(4) {
            scenario.steps.push(Step::request(path, path));
        }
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
    let stem = match dialog.save() {
        Ok(stem) => stem,
        Err(why) => {
            dialog.note = Some(why);
            return Task::none();
        }
    };
    if !dialog.validation.is_empty() {
        dialog.note = Some(format!(
            "The scenario is not valid yet: {}",
            dialog.validation.join("; ")
        ));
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
    let env = state.active_env_for_resolve();
    let dialog = state.scenario_dialog.as_mut().expect("checked above");
    // Load at a non-local target needs the explicit confirmation tick.
    if dialog.mode == ScenarioMode::Load && !dialog.confirm_non_local {
        let non_local = imported.all_requests().iter().any(|saved| {
            let url = nyawit_core::template::substitute(&saved.url, env.as_ref());
            url.contains("://") && !is_local_url(&url)
        });
        if non_local {
            dialog.note = Some(
                "Load mode against a non-local target: tick the confirmation first.".to_owned(),
            );
            return Task::none();
        }
    }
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
            .unwrap_or_else(|_| Err("the scenario run task failed".to_owned()))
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
        dialog.note = Some(
            "The local request chain is empty; add steps in the Productivity panel first."
                .to_owned(),
        );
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
        dialog.note = Some(format!(
            "No chain step belongs to this collection (unresolved: {}).",
            unresolved.join(", ")
        ));
        return Task::none();
    }
    match nyawit_store::scenario_files::write_scenario(&dialog.root, "migrated-chain", &scenario) {
        Ok(stem) => {
            dialog.refresh_list();
            dialog.select(&stem);
            dialog.note = Some(if unresolved.is_empty() {
                "Chain migrated to scenarios/migrated-chain.yml.".to_owned()
            } else {
                format!(
                    "Chain migrated; unresolved steps left out: {}.",
                    unresolved.join(", ")
                )
            });
        }
        Err(why) => dialog.note = Some(why),
    }
    Task::none()
}
