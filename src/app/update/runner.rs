//! The collection runner dialog: run a collection's saved requests in order
//! and save the report. The run itself is one task — the dialog shows a
//! running state until `RunnerMsg::Finished` lands, and cancelling asks the
//! loop to stop between requests, keeping what finished.

use iced::Task;
use nyawit_core::domain::model::Scripts;
use nyawit_core::store::Change;

use crate::app::AppState;
use crate::message::{AppMsg, Message, RunnerMsg};
use crate::services::runner::{self, ReportKind, RunnerDialogState};

pub(super) fn handle(state: &mut AppState, msg: RunnerMsg) -> Task<Message> {
    match msg {
        RunnerMsg::Opened(collection_id) => {
            // The Filters validate tags and count requests, so the
            // whole collection loads when the runner opens (it would
            // on Run anyway).
            crate::app::lazy::ensure_collection(state, &collection_id);
            let Some(collection) = state.collections.iter().find(|c| c.id == collection_id) else {
                state.status_message =
                    Some("Run: that collection is no longer in the tree.".to_owned());
                state.sidebar.context_menu = None;
                return Task::none();
            };
            state.runner_dialog = Some(RunnerDialogState::new(
                collection_id.clone(),
                collection.name.clone(),
            ));
            // The runner dialog rides the export dialog's modal slot for
            // rendering (see `ui::layout::dialogs`): this field is what
            // shows a modal there.
            state.export_dialog_collection = Some(collection_id);
            state.sidebar.context_menu = None;
            Task::none()
        }
        RunnerMsg::OpenedFolder {
            collection_id,
            group_id,
        } => {
            crate::app::lazy::ensure_collection(state, &collection_id);
            let Some(collection) = state.collections.iter().find(|c| c.id == collection_id) else {
                state.status_message =
                    Some("Run: that collection is no longer in the tree.".to_owned());
                state.sidebar.context_menu = None;
                return Task::none();
            };
            let folder_name = state
                .groups
                .iter()
                .find(|g| g.id == group_id)
                .map_or_else(|| collection.name.clone(), |g| g.name.clone());
            let mut dialog = RunnerDialogState::new(collection_id.clone(), folder_name);
            dialog.group_id = Some(group_id);
            state.runner_dialog = Some(dialog);
            state.export_dialog_collection = Some(collection_id);
            state.sidebar.context_menu = None;
            Task::none()
        }
        RunnerMsg::IncludeTagInputChanged(value) => {
            if let Some(dialog) = &mut state.runner_dialog {
                dialog.include_input = value;
                dialog.tag_error = None;
            }
            Task::none()
        }
        RunnerMsg::ExcludeTagInputChanged(value) => {
            if let Some(dialog) = &mut state.runner_dialog {
                dialog.exclude_input = value;
                dialog.tag_error = None;
            }
            Task::none()
        }
        RunnerMsg::IncludeTagAdded => add_filter_tag(state, true),
        RunnerMsg::ExcludeTagAdded => add_filter_tag(state, false),
        RunnerMsg::IncludeTagRemoved(index) => {
            if let Some(dialog) = &mut state.runner_dialog
                && index < dialog.include_tags.len()
            {
                dialog.include_tags.remove(index);
            }
            Task::none()
        }
        RunnerMsg::ExcludeTagRemoved(index) => {
            if let Some(dialog) = &mut state.runner_dialog
                && index < dialog.exclude_tags.len()
            {
                dialog.exclude_tags.remove(index);
            }
            Task::none()
        }
        RunnerMsg::RunRequested => run(state),
        RunnerMsg::PickDataFile => pick_data_file(),
        RunnerMsg::DataFilePicked(result) => {
            if let Some(dialog) = &mut state.runner_dialog {
                match result {
                    Ok((name, rows)) => dialog.set_data_file(name, rows),
                    Err(error) => dialog.note = Some(error),
                }
            }
            Task::none()
        }
        RunnerMsg::ClearDataFile => {
            if let Some(dialog) = &mut state.runner_dialog {
                dialog.clear_data_file();
            }
            Task::none()
        }
        RunnerMsg::PickContractFile => pick_contract_file(),
        RunnerMsg::ContractFilePicked(result) => {
            if let Some(dialog) = &mut state.runner_dialog {
                match result {
                    Ok((name, contract)) => dialog.set_contract(name, contract),
                    Err(error) => dialog.note = Some(error),
                }
            }
            Task::none()
        }
        RunnerMsg::ClearContractFile => {
            if let Some(dialog) = &mut state.runner_dialog {
                dialog.clear_contract();
            }
            Task::none()
        }
        RunnerMsg::CancelRequested => {
            if let Some(dialog) = &state.runner_dialog {
                dialog.request_cancel();
            }
            Task::none()
        }
        RunnerMsg::Finished { generation, result } => {
            match result {
                Ok(mut run) => {
                    persist_env(state, run.env.take());
                    persist_collection_variables(state, &run.collection_variables);
                    let note = run
                        .cancelled
                        .then(|| "Run cancelled — showing the requests that finished.".to_owned());
                    if let Some(dialog) = &mut state.runner_dialog {
                        dialog.finish_run(generation, run.outcomes.clone(), note);
                    }
                    // Notify active `integration` extensions asynchronously
                    // without blocking the UI thread.
                    let integrations = state.active_integration_extensions();
                    if !integrations.is_empty() {
                        let total = run.outcomes.len() as u32;
                        let skipped = run.outcomes.iter().filter(|o| o.skipped).count() as u32;
                        let passed = run.outcomes.iter().filter(|o| o.passed).count() as u32;
                        let failed = total.saturating_sub(passed).saturating_sub(skipped);
                        let duration_ms: u64 = run.outcomes.iter().map(|o| o.duration_ms).sum();
                        let collection_name = run
                            .collection_variables
                            .first()
                            .and_then(|(id, _)| {
                                state
                                    .collections
                                    .iter()
                                    .find(|c| &c.id == id)
                                    .map(|c| c.name.clone())
                            })
                            .unwrap_or_else(|| "Collection".to_owned());
                        let summary = nyawit_extensions::RunSummary {
                            collection_name,
                            total,
                            passed,
                            failed,
                            skipped,
                            duration_ms,
                        };
                        let ext_dir = state.data_dir.join("extensions");
                        return Task::perform(
                            async move {
                                let _ = tokio::task::spawn_blocking(move || {
                                    for (id, granted) in integrations {
                                        if let Ok(ext) =
                                            nyawit_extensions::load_integration_from_dir(
                                                &ext_dir, &id, &granted,
                                            )
                                            && let Err(err) = ext.on_run_finished(
                                                &summary,
                                                &nyawit_extensions::Variables::new(),
                                            )
                                        {
                                            log::warn!("integration {id} failed: {err}");
                                        }
                                    }
                                })
                                .await;
                            },
                            |()| Message::App(AppMsg::Noop),
                        );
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
        RunnerMsg::ExportReport(kind) => export_report(state, kind),
        RunnerMsg::ReportSaved(Ok(path)) => {
            state.status_message = Some(format!("Report saved to {path}"));
            Task::none()
        }
        RunnerMsg::ReportSaved(Err(error)) => {
            state.status_message = Some(format!("Couldn't save the report: {error}"));
            Task::none()
        }
        RunnerMsg::Closed => {
            if let Some(dialog) = &state.runner_dialog
                && dialog.running
            {
                dialog.request_cancel();
            }
            let closed = state.runner_dialog.take();
            // Only clear the modal slot when it is ours — it carries the
            // runner's collection id while the dialog shows.
            if let Some(closed) = &closed
                && state.export_dialog_collection.as_deref() == Some(closed.collection_id.as_str())
            {
                state.export_dialog_collection = None;
            }
            Task::none()
        }
    }
}

/// Keeps only the folder `group_id` (with its subtree) in `groups`.
fn prune_to_group(groups: &mut Vec<crate::domain::group::ImportedGroup>, group_id: &str) -> bool {
    if let Some(index) = groups.iter().position(|g| g.id == group_id) {
        let folder = groups.remove(index);
        *groups = vec![folder];
        return true;
    }
    groups
        .iter_mut()
        .any(|g| prune_to_group(&mut g.groups, group_id))
}

/// The collection (or folder subtree) the open dialog would run,
/// for tag validation and the selected count.
pub(crate) fn scoped_collection(
    state: &AppState,
) -> Option<crate::domain::group::ImportedCollection> {
    let dialog = state.runner_dialog.as_ref()?;
    let collection = state
        .collections
        .iter()
        .find(|c| c.id == dialog.collection_id)?;
    let mut imported = crate::app::tree::collection_from_state(state, collection);
    if let Some(group_id) = &dialog.group_id {
        // Ancestor folder tags are inherited by the subtree, so they
        // ride on the pruned folder for validation and counting.
        let base = imported.ancestor_tags_of(group_id);
        imported.requests.clear();
        prune_to_group(&mut imported.groups, group_id);
        if let Some(folder) = imported.groups.first_mut() {
            for tag in base {
                if !folder.tags.contains(&tag) {
                    folder.tags.push(tag);
                }
            }
        }
    }
    Some(imported)
}

/// Bruno's GUI refuses a filter tag that does not exist in the
/// collection ("Tag does not exist"); the CLI just runs zero. The
/// dialog follows the GUI.
fn add_filter_tag(state: &mut AppState, include: bool) -> Task<Message> {
    let Some(dialog) = &state.runner_dialog else {
        return Task::none();
    };
    let tag = if include {
        dialog.include_input.trim().to_owned()
    } else {
        dialog.exclude_input.trim().to_owned()
    };
    if tag.is_empty() {
        return Task::none();
    }
    let known = scoped_collection(state).is_some_and(|c| c.all_tags().contains(&tag));
    if let Some(dialog) = &mut state.runner_dialog {
        if !known {
            dialog.tag_error = Some("Tag does not exist".to_owned());
            return Task::none();
        }
        dialog.tag_error = None;
        let (tags, input) = if include {
            (&mut dialog.include_tags, &mut dialog.include_input)
        } else {
            (&mut dialog.exclude_tags, &mut dialog.exclude_input)
        };
        if !tags.contains(&tag) {
            tags.push(tag);
        }
        input.clear();
    }
    Task::none()
}

/// Starts the open dialog's collection as one task, from the saved requests
/// (never from a tab), with the active environment cloned in so the scripts'
/// changes carry from request to request and land back in it at the end.
fn run(state: &mut AppState) -> Task<Message> {
    let Some(dialog) = &state.runner_dialog else {
        return Task::none();
    };
    if dialog.running {
        return Task::none();
    }
    let collection_id = dialog.collection_id.clone();
    let group_id = dialog.group_id.clone();
    let data_rows = dialog.data_rows.clone();
    let contract = dialog.contract.clone();
    let include_tags = dialog.include_tags.clone();
    let exclude_tags = dialog.exclude_tags.clone();
    // The runner sends every request: the whole collection loads first.
    crate::app::lazy::ensure_collection(state, &collection_id);
    let Some(collection) = state.collections.iter().find(|c| c.id == collection_id) else {
        return Task::none();
    };
    let mut imported = crate::app::tree::collection_from_state(state, collection);
    let mut base_tags: Vec<String> = Vec::new();
    if let Some(group_id) = &group_id {
        base_tags = imported.ancestor_tags_of(group_id);
        // Bruno's folder Run sends the folder's subtree alone.
        imported.requests.clear();
        prune_to_group(&mut imported.groups, group_id);
    }
    if !include_tags.is_empty() || !exclude_tags.is_empty() {
        imported.retain_by_tags(&include_tags, &exclude_tags, &base_tags);
    }
    let global = Scripts {
        pre_request: state.global_pre_request_editor.text(),
        test: state.global_test_editor.text(),
    };
    let env = state.active_env_for_resolve();
    let global_env =
        nyawit_core::domain::environment::global_environment(&state.environments).cloned();
    let timeout = state.request_timeout();
    let (generation, cancel) = state
        .runner_dialog
        .as_mut()
        .expect("checked above")
        .begin_run();
    let transport = match state.http() {
        Ok(client) => state.transport(client.clone()),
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
    if let Some((id, reason)) = state
        .broken_capability_extensions(nyawit_extensions::ExtensionKind::Auth)
        .into_iter()
        .next()
    {
        if let Some(dialog) = &mut state.runner_dialog {
            dialog.finish_run(
                generation,
                Vec::new(),
                Some(format!(
                    "Auth extension {id} is enabled but cannot run ({reason}); the run was not started unsigned. Repair or disable it in Extensions."
                )),
            );
        }
        return Task::none();
    }
    let active_auth = state.active_auth_extensions();
    let auth_extensions = (!active_auth.is_empty()).then(|| runner::AuthExtensions {
        extensions_dir: state.data_dir.join("extensions"),
        active: active_auth,
    });
    Task::perform(
        async move {
            runner::run_collection(
                transport,
                vec![imported],
                &global,
                env,
                global_env,
                timeout,
                cancel,
                data_rows,
                contract,
                auth_extensions,
            )
            .await
        },
        move |run| {
            Message::Runner(RunnerMsg::Finished {
                generation,
                result: Ok(run),
            })
        },
    )
}

/// Writes the environment a run's scripts left behind back where a single
/// send's would go, when it actually changed.
fn persist_env(
    state: &mut AppState,
    env: Option<nyawit_core::domain::environment::AppEnvironment>,
) {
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
    crate::app::boot::sync_env_secrets(state);
}

/// Writes collection variables a run's scripts set
/// (`bru.setCollectionVar`) back to their collections, when they
/// actually changed, as a single send's would.
fn persist_collection_variables(
    state: &mut AppState,
    variables: &[(String, std::collections::BTreeMap<String, String>)],
) {
    for (id, vars) in variables {
        let Some(collection) = state.collections.iter_mut().find(|c| &c.id == id) else {
            continue;
        };
        if collection.variables == *vars {
            continue;
        }
        collection.variables.clone_from(vars);
        let collection = collection.clone();
        state.write(vec![Change::PutCollection(collection)]);
    }
}

/// Asks for a CSV/JSON data file and parses it into iteration rows, off
/// the UI thread. Cancelling is silent; a file that can't be read or
/// parsed lands as the dialog's note.
fn pick_data_file() -> Task<Message> {
    Task::perform(
        async {
            let file = rfd::AsyncFileDialog::new()
                .add_filter("CSV | JSON", &["csv", "json"])
                .set_title("Choose a data file (one iteration per row)")
                .pick_file()
                .await?;
            let path = file.path().to_path_buf();
            let name = file.file_name();
            Some(
                tokio::task::spawn_blocking(move || {
                    let kind = nyawit_core::data_file::DataKind::from_path(&path)
                        .ok_or_else(|| format!("{name} is not a .csv or .json data file"))?;
                    let text = std::fs::read_to_string(&path)
                        .map_err(|e| format!("Couldn't read {name}: {e}"))?;
                    let rows = nyawit_core::data_file::parse(kind, &text)
                        .map_err(|e| format!("{name}: {e}"))?;
                    Ok((name, rows))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|outcome| outcome),
            )
        },
        |outcome| match outcome {
            Some(result) => Message::Runner(RunnerMsg::DataFilePicked(result)),
            None => Message::App(AppMsg::Noop),
        },
    )
}

/// Asks for an OpenAPI contract (JSON or YAML) and parses it off the
/// UI thread. Cancelling is silent; a file that isn't a contract lands
/// as the dialog's note.
fn pick_contract_file() -> Task<Message> {
    Task::perform(
        async {
            let file = rfd::AsyncFileDialog::new()
                .add_filter("OpenAPI | Swagger", &["json", "yaml", "yml"])
                .set_title("Choose an OpenAPI contract to check the run against")
                .pick_file()
                .await?;
            let path = file.path().to_path_buf();
            let name = file.file_name();
            Some(
                tokio::task::spawn_blocking(move || {
                    let text = std::fs::read_to_string(&path)
                        .map_err(|e| format!("Couldn't read {name}: {e}"))?;
                    let contract = nyawit_formats::import::load_openapi_contract(&text)
                        .map_err(|e| format!("{name}: {e}"))?;
                    Ok((name, contract))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|outcome| outcome),
            )
        },
        |outcome| match outcome {
            Some(result) => Message::Runner(RunnerMsg::ContractFilePicked(result)),
            None => Message::App(AppMsg::Noop),
        },
    )
}

/// Asks where to save the finished run's report and writes it there.
/// Cancelling the dialog is silent; a failed write is reported.
fn export_report(state: &AppState, kind: ReportKind) -> Task<Message> {
    let Some(dialog) = &state.runner_dialog else {
        return Task::none();
    };
    if dialog.outcomes.is_empty() {
        return Task::none();
    }
    let content = match kind {
        ReportKind::Html => runner::write_html_report(&dialog.outcomes),
        ReportKind::Junit => runner::write_junit_report(&dialog.outcomes),
        ReportKind::Json => runner::write_json_report(&dialog.outcomes),
    };
    let file_name = format!(
        "{}-report.{}",
        report_stem(&dialog.collection_name),
        kind.extension()
    );
    Task::perform(
        async move {
            let file = rfd::AsyncFileDialog::new()
                .set_file_name(&file_name)
                .add_filter(
                    match kind {
                        ReportKind::Html => "HTML",
                        ReportKind::Junit => "JUnit XML",
                        ReportKind::Json => "JSON",
                    },
                    &[kind.extension()],
                )
                .set_title(crate::i18n::tr("Save run report"))
                .save_file()
                .await?;
            let path = file.path().to_path_buf();
            match tokio::fs::write(&path, content.as_bytes()).await {
                Ok(()) => Some(Ok(path.display().to_string())),
                Err(error) => Some(Err(error.to_string())),
            }
        },
        |outcome| match outcome {
            Some(Ok(path)) => Message::Runner(RunnerMsg::ReportSaved(Ok(path))),
            Some(Err(error)) => Message::Runner(RunnerMsg::ReportSaved(Err(error))),
            None => Message::App(AppMsg::Noop),
        },
    )
}

/// A collection name as a file name stem: anything but letters, digits, `-`
/// and `_` becomes `-`, so a name like `a/b` cannot steer the save dialog.
fn report_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches('-');
    if stem.is_empty() {
        "collection".to_owned()
    } else {
        stem.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_stems_are_plain_file_names() {
        assert_eq!(report_stem("My API"), "My-API");
        assert_eq!(report_stem("a/b\\c:d"), "a-b-c-d");
        assert_eq!(report_stem("  "), "collection");
        assert_eq!(report_stem("déjà vu"), "déjà-vu");
    }

    #[test]
    fn opening_the_runner_shows_its_dialog_even_without_requests() {
        let dir = crate::test_support::TempDir::new("runner-dialog");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let collection = crate::domain::collection::Collection::new("Empty".into());
        let id = collection.id.clone();
        state.collections.push(collection);

        let _ = handle(&mut state, RunnerMsg::Opened(id.clone()));
        assert!(state.runner_dialog.is_some());
        assert_eq!(
            state
                .runner_dialog
                .as_ref()
                .expect("the dialog is open")
                .collection_name,
            "Empty"
        );
        assert_eq!(state.export_dialog_collection.as_deref(), Some(id.as_str()));
        assert!(state.modal_open());

        // A picked data file lands in the dialog; clearing drops it.
        let rows = nyawit_core::data_file::parse_csv("name\nalice\nbob\n").unwrap();
        let _ = handle(
            &mut state,
            RunnerMsg::DataFilePicked(Ok(("data.csv".into(), rows))),
        );
        let dialog = state.runner_dialog.as_ref().expect("the dialog is open");
        assert_eq!(dialog.data_file_name.as_deref(), Some("data.csv"));
        assert_eq!(dialog.data_rows.len(), 2);
        let _ = handle(&mut state, RunnerMsg::ClearDataFile);
        let dialog = state.runner_dialog.as_ref().expect("the dialog is open");
        assert!(dialog.data_file_name.is_none() && dialog.data_rows.is_empty());
        // A data file that couldn't be used lands as the note.
        let _ = handle(
            &mut state,
            RunnerMsg::DataFilePicked(Err("data.csv: no iterations".into())),
        );
        assert_eq!(
            state.runner_dialog.as_ref().unwrap().note.as_deref(),
            Some("data.csv: no iterations")
        );

        // Closing while nothing runs clears the modal slot again.
        let _ = handle(&mut state, RunnerMsg::Closed);
        assert!(state.runner_dialog.is_none());
        assert_eq!(state.export_dialog_collection, None);
        assert!(!state.modal_open());
    }
}
