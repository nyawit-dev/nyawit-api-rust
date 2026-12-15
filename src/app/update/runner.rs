//! The collection runner dialog: run a collection's saved requests in order
//! and save the report. The run itself is one task — the dialog shows a
//! running state until `RunnerMsg::Finished` lands, and cancelling asks the
//! loop to stop between requests, keeping what finished.

use iced::Task;
use nyawit_core::domain::model::Scripts;
use nyawit_core::store::Change;

use crate::app::AppState;
use crate::message::{AppMsg, Message, RunnerMsg};
use crate::services::runner::{self, ReportKind};

pub(super) fn handle(state: &mut AppState, msg: RunnerMsg) -> Task<Message> {
    match msg {
        RunnerMsg::Opened(collection_id) => {
            let Some(collection) = state.collections.iter().find(|c| c.id == collection_id) else {
                return Task::none();
            };
            runner::open_dialog(collection_id.clone(), collection.name.clone());
            // The runner dialog rides the export dialog's modal slot (see
            // `ui::layout::dialogs`): this field is what shows a modal.
            state.export_dialog_collection = Some(collection_id);
            state.sidebar.context_menu = None;
            Task::none()
        }
        RunnerMsg::RunRequested => run(state),
        RunnerMsg::CancelRequested => {
            runner::request_cancel();
            Task::none()
        }
        RunnerMsg::Finished { generation, result } => {
            match result {
                Ok(mut run) => {
                    persist_env(state, run.env.take());
                    let note = run
                        .cancelled
                        .then(|| "Run cancelled — showing the requests that finished.".to_owned());
                    runner::finish_run(generation, run.outcomes, note);
                }
                Err(error) => {
                    runner::finish_run(generation, Vec::new(), Some(error));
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
            let snapshot = runner::dialog_snapshot();
            if snapshot.running {
                runner::request_cancel();
            }
            runner::close_dialog();
            // Only clear the modal slot when it is ours — it carries the
            // runner's collection id while the dialog shows.
            if state.export_dialog_collection == snapshot.collection_id {
                state.export_dialog_collection = None;
            }
            Task::none()
        }
    }
}

/// Starts the open dialog's collection as one task, from the saved requests
/// (never from a tab), with the active environment cloned in so the scripts'
/// changes carry from request to request and land back in it at the end.
fn run(state: &mut AppState) -> Task<Message> {
    let snapshot = runner::dialog_snapshot();
    if snapshot.running || snapshot.collection_id.is_none() {
        return Task::none();
    }
    let collection_id = snapshot.collection_id.clone().expect("checked above");
    let Some(collection) = state.collections.iter().find(|c| c.id == collection_id) else {
        return Task::none();
    };
    let imported = crate::app::tree::collection_from_state(state, collection);
    let global = Scripts {
        pre_request: state.global_pre_request_editor.text(),
        test: state.global_test_editor.text(),
    };
    let env = state.active_env().cloned();
    let global_env =
        nyawit_core::domain::environment::global_environment(&state.environments).cloned();
    let timeout = state.request_timeout();
    let (generation, cancel) = runner::begin_run();
    let client = match state.http() {
        Ok(client) => client.clone(),
        Err(error) => {
            runner::finish_run(
                generation,
                Vec::new(),
                Some(format!("Couldn't set up the HTTP client: {error}")),
            );
            return Task::none();
        }
    };
    Task::perform(
        async move {
            runner::run_collection(client, vec![imported], &global, env, global_env, timeout, cancel).await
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

/// Asks where to save the finished run's report and writes it there.
/// Cancelling the dialog is silent; a failed write is reported.
fn export_report(_state: &AppState, kind: ReportKind) -> Task<Message> {
    let snapshot = runner::dialog_snapshot();
    if snapshot.outcomes.is_empty() {
        return Task::none();
    }
    let content = match kind {
        ReportKind::Html => runner::write_html_report(&snapshot.outcomes),
        ReportKind::Junit => runner::write_junit_report(&snapshot.outcomes),
    };
    let file_name = format!(
        "{}-report.{}",
        report_stem(&snapshot.collection_name),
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
                    },
                    &[kind.extension()],
                )
                .set_title("Save run report")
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
        .map(|ch| if ch.is_alphanumeric() || ch == '-' || ch == '_' { ch } else { '-' })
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
        assert!(runner::dialog_open());
        assert_eq!(runner::dialog_snapshot().collection_name, "Empty");
        assert_eq!(state.export_dialog_collection.as_deref(), Some(id.as_str()));

        // Closing while nothing runs clears the modal slot again.
        let _ = handle(&mut state, RunnerMsg::Closed);
        assert!(!runner::dialog_open());
        assert_eq!(state.export_dialog_collection, None);
    }
}
