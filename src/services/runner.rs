//! In-app collection runner: send a collection's saved requests one after
//! another (the CLI's loop, from the stored requests rather than any tab),
//! and turn the outcomes into HTML and JUnit reports.
//!
//! The report writers are adapted from `nyawit-cli`'s `report.rs`, which is
//! a binary crate and cannot be imported here; the CLI is unchanged.
//!
//! The dialog's transient state lives in a thread-local slot rather than in
//! `AppState`: the dialog reuses the export dialog's modal slot (see
//! `ui::layout::dialogs`), so it needs no new field there. One generation
//! number guards the slot — opening, closing or starting a run moves it on,
//! and a task that finishes late (a cancelled run, a closed dialog, a newer
//! run) cannot overwrite the dialog that replaced it.

use std::fmt::Write as _;
use std::time::Duration;

use nyawit_core::domain::environment::{AppEnvironment, merged_variables};
use nyawit_core::domain::flow::{Flow, eval_extracts};
use nyawit_core::domain::group::ImportedCollection;
use nyawit_core::domain::model::{Request, Scripts};
use nyawit_core::run::{Run, Runner, SendOptions};
use nyawit_core::secrets::redact_url;
use nyawit_script::Engine;
use tokio_util::sync::CancellationToken;

use crate::services::http::ReqwestTransport;

/// How one request in a run went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    pub name: String,
    pub method: String,
    /// The URL as sent, query included, with credentials masked.
    pub url: String,
    /// `0` when no response came back.
    pub status: u16,
    pub duration_ms: u64,
    /// Why nothing came back, or why a script didn't run to the end.
    pub error: Option<String>,
    pub tests: Vec<TestOutcome>,
    /// Extract rules of a flow step that couldn't be evaluated. Warnings
    /// only: a failed extract never fails its step or stops the flow.
    pub warnings: Vec<String>,
    /// No error, a status under 400, and every test passed.
    pub passed: bool,
}

/// One script test of a run request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestOutcome {
    pub name: String,
    pub passed: bool,
}

impl RunOutcome {
    /// A request fails when nothing came back, a script failed, its status
    /// is 400 or more, or one of its tests failed (the CLI's rule).
    fn from_run(name: &str, run: Run) -> Self {
        let response = run.response.unwrap_or_default();
        let error = response.error.or(run.pre_request.error).or(run.tests.error);
        let tests: Vec<TestOutcome> = run
            .tests
            .tests
            .into_iter()
            .map(|t| TestOutcome {
                name: t.name,
                passed: t.passed,
            })
            .collect();
        Self {
            name: name.to_owned(),
            method: run.request.method.as_str().to_owned(),
            url: redact_url(&run.url),
            status: response.status,
            duration_ms: response.duration_ms,
            passed: error.is_none()
                && response.status > 0
                && response.status < 400
                && tests.iter().all(|t| t.passed),
            error,
            tests,
            warnings: Vec::new(),
        }
    }
}

/// What a finished run hands back: every outcome, the environment as the
/// scripts left it (to persist like a single send's), and whether the user
/// stopped it partway.
#[derive(Debug, Clone)]
pub struct CollectionRun {
    pub outcomes: Vec<RunOutcome>,
    pub env: Option<AppEnvironment>,
    pub cancelled: bool,
}

/// Sends every request of `collections` in order — depth-first, each level
/// in its saved `sort_order`, as [`ImportedCollection::all_requests`] lays
/// them out — through [`Runner::run`], so each request's pre-request and
/// test scripts (and the `global` ones) run and the environment they change
/// carries over to the next request. A request's own typed timeout wins
/// over `timeout`, as on a single send. Stopping `cancel` ends the run
/// between requests, keeping the outcomes gathered so far.
///
/// Each collection resolves with its own merged scope — `global_env` (the
/// global-scope environment, if stored), then the collection's variables,
/// then `env`, the active environment — rebuilt per collection from the
/// active environment as the scripts have left it so far. Scripts run
/// against that merged view and carry over within the collection; what
/// they set is written back into `env` alone (the value the run returns),
/// never the global or collection layers, so persisting the result cannot
/// leak another scope's variables into the active environment.
pub async fn run_collection(
    client: reqwest::Client,
    collections: Vec<ImportedCollection>,
    global: &Scripts,
    env: Option<AppEnvironment>,
    global_env: Option<AppEnvironment>,
    timeout: Duration,
    cancel: CancellationToken,
) -> CollectionRun {
    let mut env = env;
    let mut outcomes = Vec::new();
    let mut cancelled = false;
    'outer: for collection in &collections {
        let mut scoped =
            merged_variables(&collection.collection.variables, global_env.as_ref(), env.as_ref());
        for saved in collection.all_requests() {
            if cancel.is_cancelled() {
                cancelled = true;
                break 'outer;
            }
            let request = Request::from(saved.clone());
            let per_request = request
                .timeout_ms
                .filter(|ms| *ms > 0)
                .map(Duration::from_millis)
                .unwrap_or(timeout);
            let runner = Runner::new(
                ReqwestTransport::new(client.clone()),
                SendOptions {
                    timeout: per_request,
                    ..SendOptions::default()
                },
            );
            let before = scoped.as_ref().map(|e| e.variables.clone());
            let run = tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                run = runner.run(&Engine, global, request, scoped.as_mut()) => Some(run),
            };
            let Some(run) = run else {
                cancelled = true;
                break 'outer;
            };
            // Write back only what the scripts changed in the merged view;
            // the lower layers' variables stay theirs.
            if let (Some(scoped_now), Some(before), Some(active)) =
                (&scoped, &before, env.as_mut())
            {
                for (name, value) in &scoped_now.variables {
                    if before.get(name) != Some(value) {
                        active.variables.insert(name.clone(), value.clone());
                    }
                }
            }
            outcomes.push(RunOutcome::from_run(&saved.name, run));
        }
    }
    CollectionRun {
        outcomes,
        env,
        cancelled,
    }
}

/// Sends `flow`'s steps in order through [`Runner::run`], like
/// [`run_collection`], then evaluates each step's extract rules against
/// its response and binds the values into the environment the next step
/// sends with — after that step's scripts ran, so an extract wins over a
/// test script's `set_env` for the same name. With no active environment
/// the binds land in a scratch one that lives for the run only. A step
/// whose request is gone, and every failed extract, becomes a warning on
/// that step's outcome and the flow carries on. Stopping `cancel` ends
/// the run between (or during) requests, keeping outcomes so far.
pub async fn run_flow(
    client: reqwest::Client,
    flow: &Flow,
    requests_by_id: &std::collections::HashMap<String, nyawit_core::domain::collection::SavedRequest>,
    global: &Scripts,
    env: Option<AppEnvironment>,
    timeout: Duration,
    cancel: CancellationToken,
) -> CollectionRun {
    let mut env = env;
    let mut outcomes = Vec::new();
    let mut cancelled = false;
    for step in &flow.steps {
        if cancel.is_cancelled() {
            cancelled = true;
            break;
        }
        let Some(saved) = requests_by_id.get(&step.request_id) else {
            outcomes.push(RunOutcome {
                name: format!("(missing request {})", step.request_id),
                method: String::new(),
                url: String::new(),
                status: 0,
                duration_ms: 0,
                error: Some("this request is no longer in the collection".to_owned()),
                tests: Vec::new(),
                warnings: Vec::new(),
                passed: false,
            });
            continue;
        };
        let request = Request::from(saved.clone());
        let per_request = request
            .timeout_ms
            .filter(|ms| *ms > 0)
            .map(Duration::from_millis)
            .unwrap_or(timeout);
        let runner = Runner::new(
            ReqwestTransport::new(client.clone()),
            SendOptions {
                timeout: per_request,
                ..SendOptions::default()
            },
        );
        let run = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            run = runner.run(&Engine, global, request, env.as_mut()) => Some(run),
        };
        let Some(run) = run else {
            cancelled = true;
            break;
        };
        let response = run.response.clone();
        let mut outcome = RunOutcome::from_run(&saved.name, run);
        match &response {
            Some(response) => {
                let (bound, warnings) = eval_extracts(response, &step.extract);
                outcome.warnings.extend(warnings);
                if !bound.is_empty() {
                    // No active environment: binds go to a scratch one, so
                    // later steps still expand {{variables}} from them.
                    let env = env.get_or_insert_with(|| AppEnvironment {
                        id: String::new(),
                        name: "Flow".to_owned(),
                        variables: Default::default(),
                        is_active: false,
                    });
                    for (name, value) in bound {
                        env.variables.insert(name, value);
                    }
                }
            }
            None => {
                for rule in &step.extract {
                    outcome.warnings.push(format!(
                        "extract {} → {}: no response came back",
                        rule.describe(),
                        rule.var_name
                    ));
                }
            }
        }
        outcomes.push(outcome);
    }
    CollectionRun {
        outcomes,
        env,
        cancelled,
    }
}

/// Which report file the runner dialog offers to save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    Html,
    Junit,
}

impl ReportKind {
    pub fn extension(self) -> &'static str {
        match self {
            ReportKind::Html => "html",
            ReportKind::Junit => "xml",
        }
    }
}

/// How many outcomes failed.
pub fn failure_count(outcomes: &[RunOutcome]) -> usize {
    outcomes.iter().filter(|o| !o.passed).count()
}

/// Escapes the five characters that are special in both HTML and XML.
///
/// The entities used here (`&quot;` and the numeric `&#39;` in particular)
/// are valid in both formats, so the same escaping serves the HTML table and
/// the `JUnit` document. Escaping character by character also means already
/// escaped text is never escaped twice.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

/// Duration in seconds, as `JUnit`'s `time` attributes expect.
fn seconds(ms: u64) -> String {
    format!("{:.3}", ms as f64 / 1000.0)
}

/// Why a request is reported as failed, for the `JUnit` `<failure>` message.
fn failure_message(outcome: &RunOutcome) -> String {
    if let Some(error) = &outcome.error {
        error.clone()
    } else if outcome.status == 0 {
        "no response".to_owned()
    } else if outcome.status >= 400 {
        format!("HTTP status {}", outcome.status)
    } else {
        "one or more tests failed".to_owned()
    }
}

/// A standalone HTML page with one table row per request: name, method, URL,
/// status, duration and pass/fail. Every value is escaped before it is
/// written.
pub fn write_html_report(outcomes: &[RunOutcome]) -> String {
    let failed = failure_count(outcomes);
    let noun = if outcomes.len() == 1 {
        "request"
    } else {
        "requests"
    };
    let mut out = String::new();
    let _ = writeln!(out, "<!DOCTYPE html>");
    let _ = writeln!(out, "<html lang=\"en\">");
    let _ = writeln!(out, "<head>");
    let _ = writeln!(out, "  <meta charset=\"utf-8\">");
    let _ = writeln!(out, "  <title>Nyawit API report</title>");
    let _ = writeln!(out, "  <style>");
    let _ = writeln!(out, "    body {{ font-family: sans-serif; margin: 2rem; }}");
    let _ = writeln!(out, "    table {{ border-collapse: collapse; }}");
    let _ = writeln!(
        out,
        "    th, td {{ border: 1px solid #ccc; padding: .4rem .6rem; text-align: left; }}"
    );
    let _ = writeln!(out, "    .pass {{ color: #080; }} .fail {{ color: #c00; }}");
    let _ = writeln!(out, "  </style>");
    let _ = writeln!(out, "</head>");
    let _ = writeln!(out, "<body>");
    let _ = writeln!(out, "  <h1>Nyawit API report</h1>");
    let _ = writeln!(
        out,
        "  <p>{} {}, {} failed</p>",
        outcomes.len(),
        noun,
        failed
    );
    let _ = writeln!(out, "  <table>");
    let _ = writeln!(out, "    <thead>");
    let _ = writeln!(
        out,
        "      <tr><th>Name</th><th>Method</th><th>URL</th><th>Status</th><th>Duration</th><th>Result</th></tr>"
    );
    let _ = writeln!(out, "    </thead>");
    let _ = writeln!(out, "    <tbody>");
    for outcome in outcomes {
        let status = if outcome.status == 0 {
            String::new()
        } else {
            outcome.status.to_string()
        };
        let duration = if outcome.status == 0 {
            String::new()
        } else {
            format!("{} ms", outcome.duration_ms)
        };
        let (class, result) = if outcome.passed {
            ("pass", "PASS")
        } else {
            ("fail", "FAIL")
        };
        let _ = writeln!(out, "      <tr>");
        let _ = writeln!(out, "        <td>{}</td>", escape(&outcome.name));
        let _ = writeln!(out, "        <td>{}</td>", escape(&outcome.method));
        let _ = writeln!(out, "        <td>{}</td>", escape(&outcome.url));
        let _ = writeln!(out, "        <td>{}</td>", escape(&status));
        let _ = writeln!(out, "        <td>{}</td>", escape(&duration));
        let _ = writeln!(out, "        <td class=\"{class}\">{result}</td>");
        let _ = writeln!(out, "      </tr>");
    }
    let _ = writeln!(out, "    </tbody>");
    let _ = writeln!(out, "  </table>");
    let _ = writeln!(out, "</body>");
    let _ = writeln!(out, "</html>");
    out
}

/// A `JUnit` XML report: one `<testsuite>` holding a `<testcase>` per request,
/// each failed one carrying a `<failure>`. Counts and times are on both the
/// `<testsuites>` and `<testsuite>` elements. All text is XML escaped.
pub fn write_junit_report(outcomes: &[RunOutcome]) -> String {
    let failed = failure_count(outcomes);
    let total: u64 = outcomes.iter().map(|o| o.duration_ms).sum();
    let mut out = String::new();
    let _ = writeln!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        out,
        "<testsuites tests=\"{}\" failures=\"{}\" errors=\"0\" time=\"{}\">",
        outcomes.len(),
        failed,
        seconds(total)
    );
    let _ = writeln!(
        out,
        "  <testsuite name=\"Nyawit API\" tests=\"{}\" failures=\"{}\" errors=\"0\" skipped=\"0\" time=\"{}\">",
        outcomes.len(),
        failed,
        seconds(total)
    );
    for outcome in outcomes {
        let _ = writeln!(
            out,
            "    <testcase name=\"{}\" classname=\"{}\" time=\"{}\">",
            escape(&outcome.name),
            escape(&outcome.method),
            seconds(outcome.duration_ms)
        );
        if !outcome.passed {
            let message = failure_message(outcome);
            let mut details = message.clone();
            for test in outcome.tests.iter().filter(|t| !t.passed) {
                details.push_str("\nfailed: ");
                details.push_str(&test.name);
            }
            let _ = writeln!(
                out,
                "      <failure message=\"{}\" type=\"failure\">",
                escape(&message)
            );
            let _ = writeln!(out, "        {}", escape(&details));
            let _ = writeln!(out, "      </failure>");
        }
        let _ = writeln!(out, "    </testcase>");
    }
    let _ = writeln!(out, "  </testsuite>");
    let _ = writeln!(out, "</testsuites>");
    out
}

// ── The dialog's slot ─────────────────────────────────────────────────────────

/// What the runner dialog shows, copied out of the slot for one frame.
#[derive(Debug, Clone, Default)]
pub struct DialogSnapshot {
    pub collection_id: Option<String>,
    pub collection_name: String,
    pub running: bool,
    pub outcomes: Vec<RunOutcome>,
    /// Why the last run could not finish (or was stopped), if it could not.
    pub note: Option<String>,
}

#[derive(Debug)]
struct DialogSlot {
    snapshot: DialogSnapshot,
    generation: u64,
    cancel: Option<CancellationToken>,
}

thread_local! {
    /// The dialog lives on the UI thread (iced runs `update` and `view`
    /// there), so a thread-local slot needs no locking — and each test gets
    /// a fresh one instead of racing the others over shared state.
    static SLOT: std::cell::RefCell<DialogSlot> = std::cell::RefCell::new(DialogSlot {
        snapshot: DialogSnapshot {
            collection_id: None,
            collection_name: String::new(),
            running: false,
            outcomes: Vec::new(),
            note: None,
        },
        generation: 0,
        cancel: None,
    });
}

fn with_slot<R>(f: impl FnOnce(&mut DialogSlot) -> R) -> R {
    SLOT.with(|slot| f(&mut slot.borrow_mut()))
}

/// Whether the runner dialog is open.
pub fn dialog_open() -> bool {
    with_slot(|slot| slot.snapshot.collection_id.is_some())
}

/// The dialog's current state.
pub fn dialog_snapshot() -> DialogSnapshot {
    with_slot(|slot| slot.snapshot.clone())
}

/// Opens the dialog on a collection, clearing any earlier run.
pub fn open_dialog(collection_id: String, collection_name: String) {
    with_slot(|slot| {
        slot.generation = slot.generation.wrapping_add(1);
        slot.cancel = None;
        slot.snapshot = DialogSnapshot {
            collection_id: Some(collection_id),
            collection_name,
            running: false,
            outcomes: Vec::new(),
            note: None,
        };
    });
}

/// Closes the dialog; a run still finishing lands on a stale generation and
/// is dropped.
pub fn close_dialog() {
    with_slot(|slot| {
        slot.generation = slot.generation.wrapping_add(1);
        slot.cancel = None;
        slot.snapshot = DialogSnapshot::default();
    });
}

/// Marks a run started and returns its generation and cancel token. The
/// generation is what [`finish_run`] checks, so only the latest run lands.
pub fn begin_run() -> (u64, CancellationToken) {
    with_slot(|slot| {
        slot.generation = slot.generation.wrapping_add(1);
        let cancel = CancellationToken::new();
        slot.cancel = Some(cancel.clone());
        slot.snapshot.running = true;
        slot.snapshot.outcomes.clear();
        slot.snapshot.note = None;
        (slot.generation, cancel)
    })
}

/// Asks the running collection to stop after its current request. The run
/// still finishes through [`finish_run`] with the outcomes gathered so far.
pub fn request_cancel() {
    with_slot(|slot| {
        if let Some(cancel) = &slot.cancel {
            cancel.cancel();
        }
    });
}

/// Lands a finished run in the dialog. Returns `false` when `generation` is
/// stale (the dialog closed, or a newer run started), leaving the dialog as
/// it is.
pub fn finish_run(generation: u64, outcomes: Vec<RunOutcome>, note: Option<String>) -> bool {
    with_slot(|slot| {
        if slot.generation != generation {
            return false;
        }
        slot.cancel = None;
        slot.snapshot.running = false;
        slot.snapshot.outcomes = outcomes;
        slot.snapshot.note = note;
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(status: u16, error: Option<&str>, tests: &[(&str, bool)]) -> RunOutcome {
        let tests: Vec<TestOutcome> = tests
            .iter()
            .map(|(name, passed)| TestOutcome {
                name: (*name).to_owned(),
                passed: *passed,
            })
            .collect();
        let error = error.map(Into::into);
        RunOutcome {
            name: "List items".into(),
            method: "GET".into(),
            url: "https://x.io/items".into(),
            status,
            duration_ms: 12,
            passed: error.is_none() && status > 0 && status < 400 && tests.iter().all(|t| t.passed),
            error,
            tests,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn failures_are_errors_statuses_from_400_and_failed_tests() {
        let outcomes = [
            outcome(200, None, &[("ok", true)]),
            outcome(399, None, &[]),
            outcome(400, None, &[]),
            outcome(0, Some("x"), &[]),
            outcome(200, None, &[("no", false)]),
        ];
        assert_eq!(failure_count(&outcomes), 3);
    }

    #[test]
    fn escape_covers_all_five_markup_characters_once() {
        assert_eq!(escape("a&b<c>d\"e'f"), "a&amp;b&lt;c&gt;d&quot;e&#39;f");
        assert_eq!(escape("&amp;"), "&amp;amp;");
        assert_eq!(escape(""), "");
    }

    #[test]
    fn html_report_is_a_table_with_escaped_cells() {
        let mut request = outcome(200, None, &[]);
        request.name = "A & B <x>".into();
        request.url = "https://x.io/?q=\"a\"&r='b'".into();
        let printed = write_html_report(std::slice::from_ref(&request));

        assert!(printed.starts_with("<!DOCTYPE html>\n<html lang=\"en\">"));
        assert!(printed.contains("<table>"));
        assert!(printed.contains("<th>Name</th><th>Method</th><th>URL</th>"));
        assert!(printed.contains("A &amp; B &lt;x&gt;"));
        assert!(printed.contains("https://x.io/?q=&quot;a&quot;&amp;r=&#39;b&#39;"));
        assert!(printed.contains("class=\"pass\">PASS"));
        assert!(printed.ends_with("</html>\n"));
    }

    #[test]
    fn junit_report_has_suites_cases_and_escaped_failure() {
        let mut request = outcome(500, None, &[]);
        request.name = "A&B <it>".into();
        let printed = write_junit_report(std::slice::from_ref(&request));

        assert!(printed.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(printed.contains("<testsuites tests=\"1\" failures=\"1\""));
        assert!(printed.contains("<testsuite name=\"Nyawit API\" tests=\"1\" failures=\"1\""));
        assert!(printed.contains("name=\"A&amp;B &lt;it&gt;\""));
        assert!(printed.contains("<testcase name="));
        assert!(printed.contains("<failure message=\"HTTP status 500\" type=\"failure\">"));
        assert!(printed.contains("</failure>"));
        assert!(printed.contains("</testcase>"));
        assert!(printed.ends_with("</testsuites>\n"));
    }

    #[test]
    fn junit_escapes_quotes_in_a_failure_message() {
        let request = outcome(0, Some("bad \"quote\" & 'x'"), &[]);
        let printed = write_junit_report(std::slice::from_ref(&request));

        assert!(printed.contains("message=\"bad &quot;quote&quot; &amp; &#39;x&#39;\""));
    }

    #[test]
    fn an_empty_run_reports_zero_requests() {
        assert!(write_html_report(&[]).contains("0 requests, 0 failed"));
        assert!(write_junit_report(&[]).contains("tests=\"0\" failures=\"0\""));
    }

    #[test]
    fn a_stale_generation_cannot_land_in_the_dialog() {
        open_dialog("c1".into(), "One".into());
        let (generation, cancel) = begin_run();
        close_dialog();
        assert!(!dialog_open());
        assert!(!finish_run(generation, vec![outcome(200, None, &[])], None));
        assert!(dialog_snapshot().outcomes.is_empty());

        open_dialog("c2".into(), "Two".into());
        let (generation, _) = begin_run();
        cancel.cancel();
        assert!(finish_run(generation, vec![outcome(200, None, &[])], None));
        assert_eq!(dialog_snapshot().outcomes.len(), 1);
        assert!(!dialog_snapshot().running);
        close_dialog();
    }

    /// Drives a future that never waits on I/O (the missing-request and
    /// empty-flow paths send nothing).
    fn block_on<F: Future>(future: F) -> F::Output {
        use std::pin::pin;
        use std::task::{Context, Poll, Waker};
        let mut future = pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
                return out;
            }
        }
    }

    #[test]
    fn a_flow_step_whose_request_is_gone_warns_and_the_flow_carries_on() {
        use nyawit_core::domain::flow::Flow;
        let mut flow = Flow::new("F".into(), "c".into());
        flow.push_step("gone".into());
        flow.push_step("also-gone".into());
        let run = block_on(run_flow(
            reqwest::Client::new(),
            &flow,
            &Default::default(),
            &Scripts::default(),
            None,
            Duration::from_secs(1),
            CancellationToken::new(),
        ));
        assert_eq!(run.outcomes.len(), 2);
        assert!(run.outcomes.iter().all(|o| !o.passed && o.error.is_some()));
        assert!(!run.cancelled);
    }

    #[test]
    fn an_empty_flow_runs_nothing() {
        use nyawit_core::domain::flow::Flow;
        let flow = Flow::new("F".into(), "c".into());
        let run = block_on(run_flow(
            reqwest::Client::new(),
            &flow,
            &Default::default(),
            &Scripts::default(),
            None,
            Duration::from_secs(1),
            CancellationToken::new(),
        ));
        assert!(run.outcomes.is_empty() && !run.cancelled);
    }
}
