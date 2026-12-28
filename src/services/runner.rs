//! In-app collection runner: send a collection's saved requests one after
//! another (the CLI's loop, from the stored requests rather than any tab),
//! once per data-file row when one is chosen, and turn the outcomes into
//! HTML, `JUnit` and JSON reports.
//!
//! The report writers are adapted from `nyawit-cli`'s `report.rs`, which is
//! a binary crate and cannot be imported here; the CLI is unchanged.
//!
//! The dialog's transient state ([`RunnerDialogState`]) lives in
//! `AppState::runner_dialog`: the dialog rides the export dialog's modal
//! slot for rendering (see `ui::layout::dialogs`), but its run state is
//! plain app state. One generation number guards it — starting a run moves
//! it on, and a task that finishes late (a cancelled run, a closed dialog,
//! a newer run) cannot overwrite the dialog that replaced it: closing drops
//! the state, and a reopened dialog draws a fresh generation.

use std::time::Duration;

use nyawit_core::contract::OpenApiContract;
use nyawit_core::data_file::{DataRow, value_text};
use nyawit_core::domain::environment::{AppEnvironment, merged_variables_with_secrets};
use nyawit_core::domain::group::ImportedCollection;
use nyawit_core::domain::model::{Request, Scripts};
use nyawit_core::run::{FlowCursor, Run, Runner, SendOptions};
use nyawit_core::secrets::redact_url;
use nyawit_script::Engine;
use tokio_util::sync::CancellationToken;

use crate::services::http::ReqwestTransport;

/// One counted check of a request: `(label, passed, error)`.
type Check = (String, bool, Option<String>);

/// How one request in a run went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    /// Which data-file iteration sent it, counting from 0.
    pub iteration: usize,
    pub name: String,
    pub method: String,
    /// The URL as sent, query included, with credentials masked.
    pub url: String,
    /// `0` when no response came back.
    pub status: u16,
    pub duration_ms: u64,
    /// Attempts made, counting retries under the measured retry policy
    /// (idempotent methods only, transient statuses/connection
    /// failures, inside the request timeout).
    pub attempts: u32,
    /// Why nothing came back, or why a script didn't run to the end.
    pub error: Option<String>,
    pub tests: Vec<TestOutcome>,
    pub assertions: Vec<AssertionOutcome>,
    /// A pre-request script skipped this request (`skipRequest`): not
    /// sent, and neither passed nor failed.
    pub skipped: bool,
    /// How the exchange broke the chosen OpenAPI contract, when one
    /// was chosen; each is a failed check of its own.
    pub contract_violations: Vec<String>,
    /// No error, a status under 400, and every test and assertion passed.
    pub passed: bool,
}

/// One script test of a run request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestOutcome {
    pub name: String,
    pub passed: bool,
    /// Why it failed, when the script said.
    pub error: Option<String>,
}

/// One declarative assertion of a run request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssertionOutcome {
    pub expression: String,
    pub operator: String,
    pub value: String,
    pub passed: bool,
    /// Why it failed, when there is a reason worth showing.
    pub error: Option<String>,
}

impl AssertionOutcome {
    /// `res.status eq 200`, as Bruno's reports name an assertion.
    fn label(&self) -> String {
        format!("{} {} {}", self.expression, self.operator, self.value)
            .trim()
            .to_owned()
    }
}

impl RunOutcome {
    /// A request fails when nothing came back, a script failed, its status
    /// is 400 or more, one of its tests failed, or the exchange broke
    /// the chosen contract (the CLI's rule). A skipped request is
    /// neither passed nor failed.
    fn from_run(
        iteration: usize,
        name: &str,
        run: Run,
        contract: Option<&OpenApiContract>,
    ) -> Self {
        let skipped = run.skipped;
        let contract_violations: Vec<String> = match (contract, skipped) {
            (Some(contract), false) => {
                let response = run.response.clone().unwrap_or_default();
                let headers: Vec<(String, String)> = response
                    .headers
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                contract
                    .validate_request(
                        run.request.method.as_str(),
                        &run.url,
                        run.sent_content_type.as_deref(),
                        &run.sent_body,
                    )
                    .into_iter()
                    .chain(contract.validate_response(
                        run.request.method.as_str(),
                        &run.url,
                        response.status,
                        &headers,
                        &response.body,
                    ))
                    .map(|violation| violation.to_string())
                    .collect()
            }
            _ => Vec::new(),
        };
        let response = run.response.unwrap_or_default();
        let error = response.error.or(run.pre_request.error).or(run.tests.error);
        let tests: Vec<TestOutcome> = run
            .tests
            .tests
            .into_iter()
            .map(|t| TestOutcome {
                name: t.name,
                passed: t.passed,
                error: t.error,
            })
            .collect();
        let assertions: Vec<AssertionOutcome> = run
            .tests
            .assertions
            .into_iter()
            .map(|a| AssertionOutcome {
                expression: a.expression,
                operator: a.operator,
                value: a.value,
                passed: a.passed,
                error: a.error,
            })
            .collect();
        Self {
            iteration,
            name: name.to_owned(),
            method: run.request.method.as_str().to_owned(),
            url: redact_url(&run.url),
            status: response.status,
            duration_ms: response.duration_ms,
            attempts: response.attempts.max(1),
            passed: !skipped
                && error.is_none()
                && response.status > 0
                && response.status < 400
                && tests.iter().all(|t| t.passed)
                && assertions.iter().all(|a| a.passed)
                && contract_violations.is_empty(),
            error,
            tests,
            assertions,
            skipped,
            contract_violations,
        }
    }
}

impl RunOutcome {
    /// The checks a report counts for this request: its assertions and
    /// tests, each as `(label, passed, error)`. A request with no checks —
    /// or one that failed for a reason no check names, like a 500 with
    /// passing tests — also carries itself as a check, so the failure is
    /// counted and named rather than lost between the tests. (The CLI's
    /// rule, in its `report.rs`.)
    fn checks(&self) -> Vec<Check> {
        let mut checks: Vec<Check> = self
            .assertions
            .iter()
            .map(|a| (a.label(), a.passed, a.error.clone()))
            .chain(
                self.tests
                    .iter()
                    .map(|t| (t.name.clone(), t.passed, t.error.clone())),
            )
            .chain(
                self.contract_violations
                    .iter()
                    .map(|v| (format!("contract: {v}"), false, Some(v.clone()))),
            )
            .collect();
        if self.skipped {
            return checks;
        }
        if checks.is_empty() || (!self.passed && checks.iter().all(|(_, passed, _)| *passed)) {
            checks.push((self.name.clone(), self.passed, self.failure_reason()));
        }
        checks
    }

    /// Why the request itself failed, when it did.
    fn failure_reason(&self) -> Option<String> {
        if self.passed || self.skipped {
            None
        } else if let Some(error) = &self.error {
            Some(error.clone())
        } else if self.status == 0 {
            Some("no response".to_owned())
        } else if self.status >= 400 {
            Some(format!("HTTP status {}", self.status))
        } else {
            Some("one or more tests failed".to_owned())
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
    /// Collection variables as the scripts left them, by
    /// collection id, for the caller to persist like a single
    /// send's `bru.setCollectionVar` — a run's changes used to
    /// vanish when the dialog closed.
    pub collection_variables: Vec<(String, std::collections::BTreeMap<String, String>)>,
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
/// With `data_rows` non-empty the whole run repeats once per row, as a
/// Bruno data file drives `bru run`: the row's variables overlay every
/// other layer for `{{variables}}` and seed the script runtime, so
/// `bru.getVar` reads them typed. Row names the next row doesn't carry are
/// dropped, row values are never written back into the active environment,
/// and after the run the row names leave the shared engine again so they
/// don't leak into later single sends.
///
/// Scripts steer the walk within each collection: `setNextRequest`
/// jumps (backwards too, for polling loops), `setNextRequest(null)`
/// ends the collection's part of the iteration, and `skipRequest`
/// leaves a request unsent. An unknown jump target or a loop that
/// never ends fails that request and stops the collection's walk.
///
/// Each collection resolves with its own merged scope — `global_env` (the
/// global-scope environment, if stored), then the collection's variables,
/// then `env`, the active environment — rebuilt per collection and
/// iteration from the active environment as the scripts have left it so
/// far. Scripts run against that merged view and carry over within the
/// collection; what they set is written back into `env` alone (the value
/// the run returns), never the global or collection layers, so persisting
/// the result cannot leak another scope's variables into the active
/// environment.
/// Active `auth`-capable extensions passed into the Collection Runner.
#[derive(Debug, Clone)]
pub struct AuthExtensions {
    pub extensions_dir: std::path::PathBuf,
    pub active: Vec<(String, Vec<nyawit_extensions::Permission>)>,
}

#[allow(clippy::too_many_arguments)]
pub async fn run_collection(
    transport: ReqwestTransport,
    collections: Vec<ImportedCollection>,
    global: &Scripts,
    env: Option<AppEnvironment>,
    global_env: Option<AppEnvironment>,
    timeout: Duration,
    cancel: CancellationToken,
    data_rows: Vec<DataRow>,
    contract: Option<OpenApiContract>,
    auth_extensions: Option<AuthExtensions>,
) -> CollectionRun {
    let mut env = env;
    let mut outcomes = Vec::new();
    let mut cancelled = false;
    let rows: Vec<DataRow> = if data_rows.is_empty() {
        vec![DataRow::default()]
    } else {
        data_rows
    };
    let mut previous_row_names: Vec<String> = Vec::new();
    // Collection variables as the scripts leave them, per
    // collection, across requests and iterations: the next
    // request's scope and `{{variable}}` layers read these, and
    // the caller persists them at the end.
    let mut collection_variables: Vec<(String, std::collections::BTreeMap<String, String>)> =
        collections
            .iter()
            .map(|c| (c.collection.id.clone(), c.collection.variables.clone()))
            .collect();
    // Runtime variables (`bru.setVar`) as the scripts leave them.
    // They overlay each request's resolution view, but they are
    // never written back into the active environment: that leak
    // persisted runtime state into the saved environment file.
    let mut runtime_vars: std::collections::BTreeMap<String, Option<String>> =
        std::collections::BTreeMap::new();
    'outer: for (iteration, row) in rows.iter().enumerate() {
        // A data row re-seeds its names each iteration; a stale
        // runtime value from the last row must not shadow it.
        for (name, _) in &row.vars {
            runtime_vars.remove(name);
        }
        for name in &previous_row_names {
            if !row.vars.iter().any(|(key, _)| key == name) {
                Engine::shared().remove_runtime_var(name);
            }
        }
        for (name, value) in &row.vars {
            Engine::shared().set_runtime_var(name, value.clone());
        }
        previous_row_names = row.vars.iter().map(|(name, _)| name.clone()).collect();
        for collection in &collections {
            let requests = collection.requests_with_defaults();
            let mut cursor = FlowCursor::new(
                requests
                    .iter()
                    .map(|(saved, _)| saved.name.clone())
                    .collect(),
            );
            let mut at = (!requests.is_empty()).then_some(0usize);
            while let Some(index) = at {
                let (saved, defaults) = &requests[index];
                if cancel.is_cancelled() {
                    cancelled = true;
                    break 'outer;
                }
                let mut request = Request::from((*saved).clone());
                defaults.apply_to_model(&mut request);
                // Folder/secret variable layers for this request,
                // over the collection variables as the scripts
                // have left them so far.
                let current_collection_vars = collection_variables
                    .iter()
                    .find(|(id, _)| id == &collection.collection.id)
                    .map_or_else(
                        || collection.collection.variables.clone(),
                        |(_, vars)| vars.clone(),
                    );
                let mut scoped = {
                    let mut variables = current_collection_vars.clone();
                    variables.extend(
                        defaults
                            .variables
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone())),
                    );
                    let secret_names: std::collections::BTreeSet<String> = defaults
                        .secret_variables
                        .iter()
                        .filter(|(name, value)| {
                            !value.is_empty() && !defaults.disabled_variables.contains(*name)
                        })
                        .map(|(name, _)| name.clone())
                        .collect();
                    variables.extend(
                        defaults
                            .secret_variables
                            .iter()
                            .filter(|(_, v)| !v.is_empty())
                            .map(|(k, v)| (k.clone(), v.clone())),
                    );
                    for name in &defaults.disabled_variables {
                        variables.remove(name);
                    }
                    let mut merged = merged_variables_with_secrets(
                        &variables,
                        &secret_names,
                        global_env.as_ref(),
                        env.as_ref(),
                    );
                    if !row.vars.is_empty() {
                        let target = merged.get_or_insert_with(|| AppEnvironment {
                            id: "runner-data".to_owned(),
                            name: "runner-data".to_owned(),
                            variables: Default::default(),
                            is_active: true,
                            var_meta: Default::default(),
                            extends: None,
                        });
                        for (name, value) in &row.vars {
                            target.variables.insert(name.clone(), value_text(value));
                            target.var_meta.remove(name);
                        }
                    }
                    // Runtime variables from earlier requests
                    // overlay the resolution view (a token a test
                    // script captured resolves in the next
                    // request) without ever entering the saved
                    // environment.
                    if !runtime_vars.is_empty() {
                        let target = merged.get_or_insert_with(|| AppEnvironment {
                            id: "runner-runtime".to_owned(),
                            name: "runner-runtime".to_owned(),
                            variables: Default::default(),
                            is_active: true,
                            var_meta: Default::default(),
                            extends: None,
                        });
                        for (name, value) in &runtime_vars {
                            match value {
                                Some(value) => {
                                    target.variables.insert(name.clone(), value.clone());
                                }
                                None => {
                                    target.variables.remove(name);
                                }
                            }
                        }
                    }
                    merged
                };
                let per_request = request
                    .timeout_ms
                    .filter(|ms| *ms > 0)
                    .map_or(timeout, Duration::from_millis);
                let runner = Runner::new(
                    transport.clone(),
                    SendOptions {
                        timeout: per_request,
                        ..SendOptions::default()
                    },
                );
                let before = scoped.as_ref().map(|e| e.variables.clone());
                let scopes = nyawit_core::script::VarScopes {
                    collection: current_collection_vars
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                    ..Default::default()
                };
                if let Some(auth) = &auth_extensions
                    && let Err(error) = crate::app::request_ops::apply_auth_extensions_to_request(
                        &auth.extensions_dir,
                        &auth.active,
                        &mut request,
                        scoped.as_ref(),
                    )
                {
                    outcomes.push(RunOutcome {
                        iteration,
                        name: request.name.clone(),
                        method: request.method.as_str().to_owned(),
                        url: redact_url(&request.url),
                        status: 0,
                        duration_ms: 0,
                        attempts: 1,
                        passed: false,
                        error: Some(error),
                        tests: Vec::new(),
                        assertions: Vec::new(),
                        skipped: false,
                        contract_violations: Vec::new(),
                    });
                    at = cursor.advance(index, &Default::default()).unwrap_or(None);
                    continue;
                }
                let run = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => None,
                    run = runner.run_scoped(
                        Engine::shared(),
                        global,
                        request,
                        scoped.as_mut(),
                        &scopes,
                    ) => Some(run),
                };
                let Some(run) = run else {
                    cancelled = true;
                    break 'outer;
                };
                // Collection and runtime changes carry to the next
                // request (and, for collection variables, back to
                // the caller to persist).
                for (name, value) in run
                    .pre_request
                    .collection_var_changes
                    .iter()
                    .chain(run.tests.collection_var_changes.iter())
                {
                    if let Some((_, vars)) = collection_variables
                        .iter_mut()
                        .find(|(id, _)| id == &collection.collection.id)
                    {
                        match value {
                            Some(value) => {
                                vars.insert(name.clone(), value.clone());
                            }
                            None => {
                                vars.remove(name);
                            }
                        }
                    }
                }
                for (name, value) in run
                    .pre_request
                    .runtime_var_changes
                    .iter()
                    .chain(run.tests.runtime_var_changes.iter())
                {
                    runtime_vars.insert(name.clone(), value.clone());
                }
                // Write back only what the scripts changed in the merged
                // view; the lower layers' variables stay theirs, a
                // data row's variables are the row's, runtime
                // (`bru.setVar`) and collection variables belong to
                // their own layers — never the environment's.
                // Deletions write back too: `bru.deleteEnvVar`
                // used to vanish here, so the variable came back
                // on the next request and in the saved file.
                if let (Some(scoped_now), Some(before), Some(active)) =
                    (&scoped, &before, env.as_mut())
                {
                    let excluded = |name: &String| {
                        row.vars.iter().any(|(key, _)| key == name)
                            || runtime_vars.contains_key(name)
                            || run
                                .pre_request
                                .collection_var_changes
                                .iter()
                                .chain(run.tests.collection_var_changes.iter())
                                .any(|(key, _)| key == name)
                    };
                    for (name, value) in &scoped_now.variables {
                        if before.get(name) != Some(value) && !excluded(name) {
                            active.variables.insert(name.clone(), value.clone());
                        }
                    }
                    for name in before.keys() {
                        if !scoped_now.variables.contains_key(name) && !excluded(name) {
                            active.variables.remove(name);
                        }
                    }
                }
                let flow = run.flow.clone();
                let mut outcome =
                    RunOutcome::from_run(iteration, &saved.name, run, contract.as_ref());
                match cursor.advance(index, &flow) {
                    Ok(next) => at = next,
                    Err(why) => {
                        // The jump cannot be taken: this request fails
                        // with the reason, and the walk ends here.
                        outcome.passed = false;
                        outcome.error = Some(match outcome.error.take() {
                            Some(error) => format!("{error}; {why}"),
                            None => why,
                        });
                        at = None;
                    }
                }
                outcomes.push(outcome);
            }
        }
    }
    for name in &previous_row_names {
        Engine::shared().remove_runtime_var(name);
    }
    CollectionRun {
        outcomes,
        env,
        collection_variables,
        cancelled,
    }
}

/// Which report file the runner dialog offers to save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    Html,
    Junit,
    Json,
}

impl ReportKind {
    pub fn extension(self) -> &'static str {
        match self {
            ReportKind::Html => "html",
            ReportKind::Junit => "xml",
            ReportKind::Json => "json",
        }
    }
}

/// How many outcomes failed. A skipped request did not fail.
pub fn failure_count(outcomes: &[RunOutcome]) -> usize {
    outcomes.iter().filter(|o| !o.passed && !o.skipped).count()
}

/// How many iterations the outcomes span (0 for an empty run).
fn iteration_count(outcomes: &[RunOutcome]) -> usize {
    outcomes.iter().map(|o| o.iteration + 1).max().unwrap_or(0)
}

/// The JSON report, in Bruno's `--reporter-json` shape: one entry per iteration
/// with its `results` and `summary` counts. Fields Bruno fills from the
/// wire that a run doesn't keep (request/response headers and bodies) are
/// left out rather than invented; the counts, statuses and test results
/// match Bruno's meanings, except that a request also fails here on a
/// status of 400 or more, as everywhere in Nyawit API.
fn reporter_json_to(out: &mut impl std::io::Write, outcomes: &[RunOutcome]) -> std::io::Result<()> {
    let iterations: Vec<serde_json::Value> = (0..iteration_count(outcomes))
        .map(|iteration| {
            let results: Vec<&RunOutcome> = outcomes
                .iter()
                .filter(|o| o.iteration == iteration)
                .collect();
            serde_json::json!({
                "iterationIndex": iteration,
                "results": results.iter().map(|o| result_json(o)).collect::<Vec<_>>(),
                "summary": summary_json(&results),
            })
        })
        .collect();
    serde_json::to_writer_pretty(&mut *out, &iterations)?;
    writeln!(out)
}

fn result_json(outcome: &RunOutcome) -> serde_json::Value {
    serde_json::json!({
        "name": outcome.name,
        "iterationIndex": outcome.iteration,
        "request": { "method": outcome.method, "url": outcome.url },
        "response": {
            "status": outcome.status,
            "responseTime": outcome.duration_ms,
            "duration": outcome.duration_ms,
            "attempts": outcome.attempts,
        },
        "error": outcome.error,
        "status": if outcome.skipped { "skipped" } else if outcome.passed { "pass" } else { "fail" },
        "contractViolations": outcome.contract_violations,
        "assertionResults": outcome.assertions.iter().map(|a| serde_json::json!({
            "lhsExpr": a.expression,
            "rhsExpr": format!("{} {}", a.operator, a.value).trim(),
            "rhsOperand": a.value,
            "operator": a.operator,
            "status": if a.passed { "pass" } else { "fail" },
            "error": a.error,
        })).collect::<Vec<_>>(),
        "testResults": outcome.tests.iter().map(|t| serde_json::json!({
            "description": t.name,
            "status": if t.passed { "pass" } else { "fail" },
            "error": t.error,
        })).collect::<Vec<_>>(),
    })
}

fn summary_json(results: &[&RunOutcome]) -> serde_json::Value {
    let count = |pick: fn(&RunOutcome) -> (usize, usize)| {
        results.iter().fold((0, 0), |(total, passed), outcome| {
            let (t, p) = pick(outcome);
            (total + t, passed + p)
        })
    };
    let (total_tests, passed_tests) =
        count(|o| (o.tests.len(), o.tests.iter().filter(|t| t.passed).count()));
    let (total_assertions, passed_assertions) = count(|o| {
        (
            o.assertions.len(),
            o.assertions.iter().filter(|a| a.passed).count(),
        )
    });
    let passed_requests = results.iter().filter(|o| o.passed).count();
    let skipped_requests = results.iter().filter(|o| o.skipped).count();
    serde_json::json!({
        "totalRequests": results.len(),
        "passedRequests": passed_requests,
        "failedRequests": results.len() - passed_requests - skipped_requests,
        "errorRequests": results.iter().filter(|o| o.error.is_some()).count(),
        "skippedRequests": skipped_requests,
        "totalAssertions": total_assertions,
        "passedAssertions": passed_assertions,
        "failedAssertions": total_assertions - passed_assertions,
        "totalTests": total_tests,
        "passedTests": passed_tests,
        "failedTests": total_tests - passed_tests,
    })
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

/// The HTML report's fixed head: doctype, title and styles.
const HTML_HEAD: &str = "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  <title>Nyawit API report</title>\n  <style>\n    body { font-family: sans-serif; margin: 2rem; }\n    table { border-collapse: collapse; }\n    th, td { border: 1px solid #ccc; padding: .4rem .6rem; text-align: left; }\n    .pass { color: #080; } .fail { color: #c00; } .skip { color: #888; }\n    .checks { margin: .2rem 0; padding-left: 1.2rem; }\n  </style>\n</head>\n<body>\n";

/// A standalone HTML page — no scripts, nothing fetched — with a summary
/// and one section per iteration: a table row per request (name, method,
/// URL, status, duration, result) and its tests and assertions under it.
/// Every value is escaped before it is written.
fn html_to(out: &mut impl std::io::Write, outcomes: &[RunOutcome]) -> std::io::Result<()> {
    let failed = failure_count(outcomes);
    let iterations = iteration_count(outcomes);
    let (total_tests, passed_tests) = outcomes.iter().fold((0, 0), |(total, passed), o| {
        (
            total + o.tests.len() + o.assertions.len(),
            passed
                + o.tests.iter().filter(|t| t.passed).count()
                + o.assertions.iter().filter(|a| a.passed).count(),
        )
    });
    write!(out, "{HTML_HEAD}")?;
    writeln!(out, "  <h1>Nyawit API report</h1>")?;
    writeln!(
        out,
        "  <p>{} requests in {} {}, {} failed; {}/{} tests and assertions passed</p>",
        outcomes.len(),
        iterations,
        if iterations == 1 {
            "iteration"
        } else {
            "iterations"
        },
        failed,
        passed_tests,
        total_tests
    )?;
    for iteration in 0..iterations {
        if iterations > 1 {
            writeln!(out, "  <h2>Iteration {}</h2>", iteration + 1)?;
        }
        writeln!(out, "  <table>")?;
        writeln!(out, "    <thead>")?;
        writeln!(
            out,
            "      <tr><th>Name</th><th>Method</th><th>URL</th><th>Status</th><th>Duration</th><th>Result</th></tr>"
        )?;
        writeln!(out, "    </thead>")?;
        writeln!(out, "    <tbody>")?;
        for outcome in outcomes.iter().filter(|o| o.iteration == iteration) {
            let status = if outcome.status == 0 {
                String::new()
            } else {
                outcome.status.to_string()
            };
            let duration = if outcome.status == 0 {
                String::new()
            } else {
                if outcome.attempts > 1 {
                    format!("{} ms · {} attempts", outcome.duration_ms, outcome.attempts)
                } else {
                    format!("{} ms", outcome.duration_ms)
                }
            };
            let (class, result) = if outcome.skipped {
                ("skip", "SKIP")
            } else if outcome.passed {
                ("pass", "PASS")
            } else {
                ("fail", "FAIL")
            };
            writeln!(out, "      <tr>")?;
            writeln!(out, "        <td>{}</td>", escape(&outcome.name))?;
            writeln!(out, "        <td>{}</td>", escape(&outcome.method))?;
            writeln!(out, "        <td>{}</td>", escape(&outcome.url))?;
            writeln!(out, "        <td>{}</td>", escape(&status))?;
            writeln!(out, "        <td>{}</td>", escape(&duration))?;
            writeln!(out, "        <td class=\"{class}\">{result}</td>")?;
            writeln!(out, "      </tr>")?;
            if !outcome.tests.is_empty()
                || !outcome.assertions.is_empty()
                || !outcome.contract_violations.is_empty()
                || outcome.error.is_some()
            {
                writeln!(out, "      <tr><td colspan=\"6\">")?;
                writeln!(out, "        <ul class=\"checks\">")?;
                if let Some(error) = &outcome.error {
                    writeln!(out, "          <li class=\"fail\">{}</li>", escape(error))?;
                }
                for assertion in &outcome.assertions {
                    check_item(
                        out,
                        &format!("assertion: {}", assertion.label()),
                        assertion.passed,
                        assertion.error.as_deref(),
                    )?;
                }
                for test in &outcome.tests {
                    check_item(out, &test.name, test.passed, test.error.as_deref())?;
                }
                for violation in &outcome.contract_violations {
                    check_item(
                        out,
                        &format!("contract: {violation}"),
                        false,
                        Some(violation),
                    )?;
                }
                writeln!(out, "        </ul>")?;
                writeln!(out, "      </td></tr>")?;
            }
        }
        writeln!(out, "    </tbody>")?;
        writeln!(out, "  </table>")?;
    }
    writeln!(out, "</body>")?;
    writeln!(out, "</html>")?;
    Ok(())
}

fn check_item(
    out: &mut impl std::io::Write,
    label: &str,
    passed: bool,
    error: Option<&str>,
) -> std::io::Result<()> {
    let (class, mark) = if passed {
        ("pass", "✓")
    } else {
        ("fail", "✕")
    };
    match error {
        Some(error) if !passed => writeln!(
            out,
            "          <li class=\"{class}\">{mark} {} — {}</li>",
            escape(label),
            escape(error)
        ),
        _ => writeln!(
            out,
            "          <li class=\"{class}\">{mark} {}</li>",
            escape(label)
        ),
    }
}

/// A `JUnit` XML report in Bruno's shape: one `<testsuite>` per request per
/// iteration, holding a `<testcase>` per assertion and test (plus the
/// request itself when it has no checks, or failed for a reason no check
/// names — see `RunOutcome::checks`). Suite names carry the iteration when
/// there is more than one, so CI tools don't merge the rows. Counts and
/// times are on the root and each suite; all text is XML escaped.
fn junit_to(out: &mut impl std::io::Write, outcomes: &[RunOutcome]) -> std::io::Result<()> {
    let iterations = iteration_count(outcomes);
    let suites: Vec<(&RunOutcome, Vec<Check>)> = outcomes.iter().map(|o| (o, o.checks())).collect();
    let total_tests: usize = suites
        .iter()
        .map(|(outcome, checks)| checks.len() + usize::from(outcome.skipped))
        .sum();
    let total_failures: usize = suites
        .iter()
        .flat_map(|(_, checks)| checks.iter())
        .filter(|(_, passed, _)| !passed)
        .count();
    let total_ms: u64 = outcomes.iter().map(|o| o.duration_ms).sum();
    writeln!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>")?;
    writeln!(
        out,
        "<testsuites tests=\"{total_tests}\" failures=\"{total_failures}\" errors=\"0\" time=\"{}\">",
        seconds(total_ms)
    )?;
    for (outcome, checks) in &suites {
        let failures = checks.iter().filter(|(_, passed, _)| !passed).count();
        let name = if iterations > 1 {
            format!("{} (iteration {})", outcome.name, outcome.iteration + 1)
        } else {
            outcome.name.clone()
        };
        writeln!(
            out,
            "  <testsuite name=\"{}\" errors=\"0\" failures=\"{failures}\" skipped=\"{}\" tests=\"{}\" time=\"{}\">",
            escape(&name),
            usize::from(outcome.skipped),
            checks.len() + usize::from(outcome.skipped),
            seconds(outcome.duration_ms)
        )?;
        writeln!(out, "    <properties>")?;
        writeln!(
            out,
            "      <property name=\"iteration\" value=\"{}\"/>",
            outcome.iteration + 1
        )?;
        writeln!(
            out,
            "      <property name=\"method\" value=\"{}\"/>",
            escape(&outcome.method)
        )?;
        writeln!(
            out,
            "      <property name=\"url\" value=\"{}\"/>",
            escape(&outcome.url)
        )?;
        writeln!(
            out,
            "      <property name=\"status\" value=\"{}\"/>",
            outcome.status
        )?;
        writeln!(out, "    </properties>")?;
        if outcome.skipped {
            writeln!(
                out,
                "    <testcase name=\"{}\" classname=\"{}\" time=\"0.000\"><skipped/></testcase>",
                escape(&outcome.name),
                escape(&outcome.name)
            )?;
        }
        // Bruno divides the request's time among its cases.
        #[allow(clippy::cast_possible_truncation)]
        let case_ms = outcome.duration_ms / checks.len().max(1) as u64;
        for (label, passed, error) in checks {
            if *passed {
                writeln!(
                    out,
                    "    <testcase name=\"{}\" classname=\"{}\" time=\"{}\"/>",
                    escape(label),
                    escape(&outcome.name),
                    seconds(case_ms)
                )?;
            } else {
                let message = error
                    .clone()
                    .or_else(|| outcome.failure_reason())
                    .unwrap_or_else(|| "failed".to_owned());
                writeln!(
                    out,
                    "    <testcase name=\"{}\" classname=\"{}\" time=\"{}\">",
                    escape(label),
                    escape(&outcome.name),
                    seconds(case_ms)
                )?;
                writeln!(
                    out,
                    "      <failure message=\"{}\" type=\"failure\">{}</failure>",
                    escape(&message),
                    escape(&message)
                )?;
                writeln!(out, "    </testcase>")?;
            }
        }
        writeln!(out, "  </testsuite>")?;
    }
    writeln!(out, "</testsuites>")?;
    Ok(())
}

/// The JSON report text (Bruno's `--reporter-json` shape).
pub fn write_json_report(outcomes: &[RunOutcome]) -> String {
    let mut out = Vec::new();
    let _ = reporter_json_to(&mut out, outcomes);
    String::from_utf8_lossy(&out).into_owned()
}

/// The HTML report text: a standalone page, a section per iteration.
pub fn write_html_report(outcomes: &[RunOutcome]) -> String {
    let mut out = Vec::new();
    let _ = html_to(&mut out, outcomes);
    String::from_utf8_lossy(&out).into_owned()
}

/// The `JUnit` XML report text: a suite per request per iteration.
pub fn write_junit_report(outcomes: &[RunOutcome]) -> String {
    let mut out = Vec::new();
    let _ = junit_to(&mut out, outcomes);
    String::from_utf8_lossy(&out).into_owned()
}

// ── The dialog's state ────────────────────────────────────────────────────────

/// Hands out generation numbers no earlier dialog or run has drawn, so a
/// task finishing late cannot land in a reopened dialog that happens to
/// count from the same small numbers. A counter only — every other piece
/// of dialog state lives in [`RunnerDialogState`] itself.
static NEXT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_generation() -> u64 {
    NEXT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// What the runner dialog shows, held in `AppState::runner_dialog` while it
/// is open (collection runs and flow runs alike: the flow dialog reads its
/// last run's outcomes from here). Dropping it (closing the dialog) drops
/// the cancel token with it, so a run still finishing lands on a stale
/// generation — or on no dialog at all — and is dropped.
#[derive(Debug, Clone)]
pub struct RunnerDialogState {
    pub collection_id: String,
    pub collection_name: String,
    /// Bruno's folder Run: only this folder's subtree runs.
    pub group_id: Option<String>,
    pub generation: u64,
    pub running: bool,
    pub outcomes: Vec<RunOutcome>,
    /// The chosen data file's name, when one drives the run's iterations.
    pub data_file_name: Option<String>,
    /// The chosen data file's rows: one iteration each, empty for a plain
    /// single run.
    pub data_rows: Vec<DataRow>,
    /// The chosen OpenAPI contract's file name, when one checks the run.
    pub contract_name: Option<String>,
    /// The chosen contract itself, handed to the run.
    pub contract: Option<OpenApiContract>,
    /// Why the last run could not finish (or was stopped), if it could not.
    pub note: Option<String>,
    /// Bruno's runner Filters: include/exclude tags (effective tags,
    /// folder tags inherited).
    pub include_tags: Vec<String>,
    pub exclude_tags: Vec<String>,
    pub include_input: String,
    pub exclude_input: String,
    /// Bruno's GUI refuses a tag that does not exist; the refusal.
    pub tag_error: Option<String>,
    cancel: Option<CancellationToken>,
}

impl RunnerDialogState {
    /// Opens the dialog on a collection, clearing any earlier run.
    pub fn new(collection_id: String, collection_name: String) -> Self {
        RunnerDialogState {
            collection_id,
            collection_name,
            group_id: None,
            generation: next_generation(),
            running: false,
            outcomes: Vec::new(),
            data_file_name: None,
            data_rows: Vec::new(),
            contract_name: None,
            contract: None,
            note: None,
            include_tags: Vec::new(),
            exclude_tags: Vec::new(),
            include_input: String::new(),
            exclude_input: String::new(),
            tag_error: None,
            cancel: None,
        }
    }

    /// Chooses the data file that drives the next run's iterations.
    pub fn set_data_file(&mut self, name: String, rows: Vec<DataRow>) {
        self.data_file_name = Some(name);
        self.data_rows = rows;
        self.note = None;
    }

    /// Chooses the OpenAPI contract that checks the next run.
    pub fn set_contract(&mut self, name: String, contract: OpenApiContract) {
        self.contract_name = Some(name);
        self.contract = Some(contract);
        self.note = None;
    }

    /// Drops the chosen contract: the next run is unchecked.
    pub fn clear_contract(&mut self) {
        self.contract_name = None;
        self.contract = None;
    }

    /// Drops the chosen data file: the next run is a single iteration.
    pub fn clear_data_file(&mut self) {
        self.data_file_name = None;
        self.data_rows.clear();
    }

    /// Marks a run started and returns its generation and cancel token.
    /// The generation is what [`Self::finish_run`] checks, so only the
    /// latest run lands.
    pub fn begin_run(&mut self) -> (u64, CancellationToken) {
        self.generation = next_generation();
        let cancel = CancellationToken::new();
        self.cancel = Some(cancel.clone());
        self.running = true;
        self.outcomes.clear();
        self.note = None;
        (self.generation, cancel)
    }

    /// Asks the running collection to stop after its current request. The
    /// run still finishes through [`Self::finish_run`] with the outcomes
    /// gathered so far.
    pub fn request_cancel(&self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
    }

    /// Lands a finished run in the dialog. Returns `false` when
    /// `generation` is stale (a newer run started), leaving the dialog as
    /// it is.
    pub fn finish_run(
        &mut self,
        generation: u64,
        outcomes: Vec<RunOutcome>,
        note: Option<String>,
    ) -> bool {
        if self.generation != generation || !self.running {
            return false;
        }
        self.cancel = None;
        self.running = false;
        self.outcomes = outcomes;
        self.note = note;
        true
    }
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
                error: (!passed).then(|| "expected 500 to equal 200".to_owned()),
            })
            .collect();
        let error = error.map(Into::into);
        RunOutcome {
            iteration: 0,
            name: "List items".into(),
            method: "GET".into(),
            url: "https://x.io/items".into(),
            status,
            duration_ms: 12,
            attempts: 1,
            passed: error.is_none() && status > 0 && status < 400 && tests.iter().all(|t| t.passed),
            error,
            tests,
            assertions: Vec::new(),
            contract_violations: Vec::new(),
            skipped: false,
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
        assert!(
            printed.contains("<testsuite name=\"A&amp;B &lt;it&gt;\" errors=\"0\" failures=\"1\"")
        );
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
        assert!(write_html_report(&[]).contains("0 requests in 0 iterations, 0 failed"));
        assert!(write_junit_report(&[]).contains("tests=\"0\" failures=\"0\""));
    }

    #[test]
    fn reports_group_data_iterations() {
        let mut first = outcome(200, None, &[("ok", true)]);
        let mut second = outcome(500, None, &[("ok", false)]);
        second.iteration = 1;
        first.assertions = vec![AssertionOutcome {
            expression: "res.status".into(),
            operator: "eq".into(),
            value: "200".into(),
            passed: true,
            error: None,
        }];
        let outcomes = [first, second];
        let html = write_html_report(&outcomes);
        assert!(html.contains("<h2>Iteration 2</h2>"), "{html}");
        assert!(html.contains("assertion: res.status eq 200"), "{html}");
        let junit = write_junit_report(&outcomes);
        assert!(
            junit.contains("<testsuites tests=\"3\" failures=\"1\""),
            "{junit}"
        );
        assert!(
            junit.contains("name=\"List items (iteration 2)\""),
            "{junit}"
        );
        let report: serde_json::Value =
            serde_json::from_str(&write_json_report(&outcomes)).unwrap();
        assert_eq!(report.as_array().unwrap().len(), 2);
        assert_eq!(report[1]["summary"]["failedRequests"], 1);
        assert_eq!(
            report[0]["results"][0]["assertionResults"][0]["status"],
            "pass"
        );
    }

    #[tokio::test]
    async fn a_data_file_drives_iterations_without_polluting_the_env() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        use nyawit_core::domain::collection::{Collection, SavedRequest};
        use nyawit_core::script::{Effect, ScriptHost, ScriptInput};

        // A local server answering 200 to everything, recording the paths.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (sent, paths) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut buf = [0; 4096];
                let read = stream.read(&mut buf).unwrap();
                let head = String::from_utf8_lossy(&buf[..read]).into_owned();
                sent.send(head.lines().next().unwrap_or_default().to_owned())
                    .unwrap();
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .unwrap();
            }
        });

        let collection = Collection::new("Shop".into());
        let mut request = SavedRequest::new_in(collection.id.clone(), "Echo".into());
        request.url = "{{base}}/echo/{{name}}".into();
        request.test_script =
            "test('row', () => expect(bru.getVar('name')).to.be.a('string'));".into();
        let imported = ImportedCollection {
            collection,
            requests: vec![request],
            groups: Vec::new(),
        };
        let env = AppEnvironment {
            id: "env".into(),
            name: "Local".into(),
            variables: [("base".to_owned(), base)].into(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        };
        let rows = nyawit_core::data_file::parse_csv("name\nalice\nbob\n").unwrap();
        let run = run_collection(
            ReqwestTransport::new(reqwest::Client::new()),
            vec![imported],
            &Scripts::default(),
            Some(env),
            None,
            Duration::from_secs(5),
            CancellationToken::new(),
            rows,
            None,
            None,
        )
        .await;

        assert!(!run.cancelled);
        assert_eq!(run.outcomes.len(), 2);
        assert_eq!(
            (run.outcomes[0].iteration, run.outcomes[1].iteration),
            (0, 1)
        );
        assert!(run.outcomes.iter().all(|o| o.passed), "{:?}", run.outcomes);
        let paths: Vec<String> = paths.try_iter().collect();
        assert!(paths[0].starts_with("GET /echo/alice "), "{paths:?}");
        assert!(paths[1].starts_with("GET /echo/bob "), "{paths:?}");
        // The row variable never landed in the active environment, and it
        // left the shared script runtime when the run ended.
        let env = run.env.expect("the env comes back");
        assert!(!env.variables.contains_key("name"), "{:?}", env.variables);
        let effects = Engine::shared()
            .run(
                "test('gone', () => expect(bru.getVar('name')).to.be.undefined);",
                ScriptInput::default(),
            )
            .unwrap();
        assert!(matches!(
            effects.as_slice(),
            [Effect::Test { passed: true, .. }]
        ));
    }

    #[tokio::test]
    async fn collection_runtime_and_deleted_env_vars_land_in_their_own_layers() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        use nyawit_core::domain::collection::{Collection, SavedRequest};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (sent, paths) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut buf = [0; 4096];
                let read = stream.read(&mut buf).unwrap();
                let head = String::from_utf8_lossy(&buf[..read]).into_owned();
                sent.send(head.lines().next().unwrap_or_default().to_owned())
                    .unwrap();
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .unwrap();
            }
        });

        let collection = Collection::new("Vars".into());
        let mut first = SavedRequest::new_in(collection.id.clone(), "First".into());
        first.url = "{{base}}/first".into();
        first.test_script = "bru.setCollectionVar('coll', 'from-first'); \
                             bru.setVar('runtime', 'runtime-value'); \
                             bru.deleteEnvVar('gone');"
            .into();
        let mut second = SavedRequest::new_in(collection.id.clone(), "Second".into());
        second.url = "{{base}}/second/{{coll}}/{{runtime}}".into();
        second.test_script =
            "test('coll', () => expect(bru.getCollectionVar('coll')).to.equal('from-first'));"
                .into();
        let imported = ImportedCollection {
            collection,
            requests: vec![first, second],
            groups: Vec::new(),
        };
        let env = AppEnvironment {
            id: "env".into(),
            name: "Local".into(),
            variables: [
                ("base".to_owned(), base),
                ("gone".to_owned(), "delete-me".to_owned()),
            ]
            .into(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        };
        let run = run_collection(
            ReqwestTransport::new(reqwest::Client::new()),
            vec![imported],
            &Scripts::default(),
            Some(env),
            None,
            Duration::from_secs(5),
            CancellationToken::new(),
            Vec::new(),
            None,
            None,
        )
        .await;

        assert!(run.outcomes.iter().all(|o| o.passed), "{:?}", run.outcomes);
        let paths: Vec<String> = paths.try_iter().collect();
        assert!(
            paths
                .iter()
                .any(|line| line.starts_with("GET /second/from-first/runtime-value ")),
            "{paths:?}"
        );
        // The collection variable comes back for the caller to
        // persist; the deleted env var stays deleted; the runtime
        // variable never enters the environment to be saved.
        assert_eq!(
            run.collection_variables[0]
                .1
                .get("coll")
                .map(String::as_str),
            Some("from-first")
        );
        let env = run.env.expect("the env comes back");
        assert!(!env.variables.contains_key("gone"), "{:?}", env.variables);
        assert!(
            !env.variables.contains_key("runtime"),
            "{:?}",
            env.variables
        );
    }

    #[test]
    fn a_stale_generation_cannot_land_in_the_dialog() {
        let mut dialog = RunnerDialogState::new("c1".into(), "One".into());
        let (generation, cancel) = dialog.begin_run();
        // Closing drops this state; a reopened dialog is a fresh one, and
        // the closed run's generation must not land in it even once it has
        // a run of its own going.
        let mut reopened = RunnerDialogState::new("c2".into(), "Two".into());
        let (generation2, _) = reopened.begin_run();
        assert_ne!(generation, generation2);
        assert!(!reopened.finish_run(generation, vec![outcome(200, None, &[])], None));
        assert!(reopened.outcomes.is_empty());
        assert!(reopened.running);

        cancel.cancel();
        assert!(reopened.finish_run(generation2, vec![outcome(200, None, &[])], None));
        assert_eq!(reopened.outcomes.len(), 1);
        assert!(!reopened.running);
        // Not running any more: a second landing is dropped too.
        assert!(!reopened.finish_run(generation2, vec![], None));
    }

    #[tokio::test]
    async fn scripts_steer_the_walk_and_a_contract_checks_each_exchange() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        use nyawit_core::domain::collection::{Collection, SavedRequest};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (sent, paths) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut buf = [0; 4096];
                let read = stream.read(&mut buf).unwrap();
                let head = String::from_utf8_lossy(&buf[..read]).into_owned();
                sent.send(head.lines().next().unwrap_or_default().to_owned())
                    .unwrap();
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 9\r\nConnection: close\r\n\r\n{\"id\": 1}",
                    )
                    .unwrap();
            }
        });

        let collection = Collection::new("Flow".into());
        let make = |name: &str, path: &str, pre: &str, test: &str| {
            let mut request = SavedRequest::new_in(collection.id.clone(), name.into());
            request.url = format!("{{{{base}}}}{path}");
            request.pre_request_script = pre.into();
            request.test_script = test.into();
            request
        };
        // First jumps over Second to Third; Third skips itself and ends
        // the iteration, so Fourth never runs.
        let imported = ImportedCollection {
            collection: collection.clone(),
            requests: vec![
                make(
                    "First",
                    "/first",
                    "",
                    "pm.execution.setNextRequest('Third');",
                ),
                make("Second", "/second", "", ""),
                make(
                    "Third",
                    "/third",
                    "pm.execution.skipRequest(); pm.execution.setNextRequest(null);",
                    "",
                ),
                make("Fourth", "/fourth", "", ""),
            ],
            groups: Vec::new(),
        };
        let env = AppEnvironment {
            id: "env".into(),
            name: "Local".into(),
            variables: [("base".to_owned(), base)].into(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        };
        let contract = OpenApiContract::new(serde_json::json!({
            "openapi": "3.0.0",
            "info": {"title": "Flow", "version": "1"},
            "paths": {"/first": {"get": {"responses": {"200": {
                "description": "ok",
                "content": {"application/json": {"schema": {
                    "type": "object", "required": ["id"],
                    "properties": {"id": {"type": "string"}}
                }}}
            }}}}}
        }))
        .unwrap();
        let run = run_collection(
            ReqwestTransport::new(reqwest::Client::new()),
            vec![imported],
            &Scripts::default(),
            Some(env),
            None,
            Duration::from_secs(5),
            CancellationToken::new(),
            Vec::new(),
            Some(contract),
            None,
        )
        .await;

        let names: Vec<&str> = run.outcomes.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["First", "Third"], "{:?}", run.outcomes);
        assert!(run.outcomes[1].skipped && !run.outcomes[1].passed);
        assert_eq!(failure_count(&run.outcomes), 1, "only the contract failure");
        assert!(
            run.outcomes[0]
                .contract_violations
                .iter()
                .any(|v| v.starts_with("$.id:")),
            "{:?}",
            run.outcomes[0].contract_violations
        );
        let paths: Vec<String> = paths.try_iter().collect();
        assert_eq!(paths.len(), 1, "{paths:?}");
        assert!(paths[0].starts_with("GET /first "), "{paths:?}");
        let report: serde_json::Value =
            serde_json::from_str(&write_json_report(&run.outcomes)).unwrap();
        assert_eq!(report[0]["summary"]["skippedRequests"], 1);
        assert_eq!(report[0]["results"][1]["status"], "skipped");
        assert!(write_junit_report(&run.outcomes).contains("<skipped/>"));
        assert!(write_html_report(&run.outcomes).contains("SKIP"));
    }

    #[tokio::test]
    async fn run_collection_signs_requests_with_disk_auth_extension_and_fails_closed() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let dir = crate::test_support::TempDir::new("runner-auth-ext");
        let ext_id = nyawit_extensions::EXAMPLE_AUTH_ID;
        let ext_dir = dir.path().join(ext_id);
        std::fs::create_dir_all(&ext_dir).expect("ext dir");
        std::fs::write(
            ext_dir.join("extension.toml"),
            include_str!(
                "../../crates/nyawit-extensions/examples/extensions/example-auth/extension.toml"
            ),
        )
        .expect("manifest");
        std::fs::write(
            ext_dir.join("example_auth.wasm"),
            nyawit_extensions::example_auth_wasm(),
        )
        .expect("wasm");

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("addr");
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_srv = std::sync::Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while !stop_srv.load(std::sync::atomic::Ordering::Relaxed)
                && std::time::Instant::now() < deadline
            {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 4096];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        tx.send(String::from_utf8_lossy(&buf[..n]).into_owned())
                            .ok();
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let collection = nyawit_core::domain::collection::Collection::new("Demo".into());
        let mut request = nyawit_core::domain::collection::SavedRequest::new_in(
            collection.id.clone(),
            "Signed".into(),
        );
        request.url = format!("http://{addr}/hello");
        let imported = ImportedCollection {
            collection,
            groups: Vec::new(),
            requests: vec![request],
        };
        let auth = AuthExtensions {
            extensions_dir: dir.path().to_path_buf(),
            active: vec![(
                ext_id.to_owned(),
                vec![
                    nyawit_extensions::Permission::AuthSign,
                    nyawit_extensions::Permission::VariablesRead,
                ],
            )],
        };

        // Under the canonical v0.4.0 Component Model host, the upgraded
        // `example_auth.wasm` signs requests cleanly with `X-Nyawit-Signature`.
        let run = run_collection(
            ReqwestTransport::new(reqwest::Client::new()),
            vec![imported.clone()],
            &Scripts::default(),
            None,
            None,
            Duration::from_secs(5),
            CancellationToken::new(),
            Vec::new(),
            None,
            Some(auth.clone()),
        )
        .await;
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        server.join().expect("server thread");
        assert!(run.outcomes[0].passed, "{:?}", run.outcomes);
        let raw = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("received signed request")
            .to_ascii_lowercase();
        assert!(
            raw.contains("x-nyawit-signature:"),
            "unsigned request: {raw}"
        );

        // Corrupting the WASM file must fail closed (no unsigned send).
        std::fs::write(ext_dir.join("example_auth.wasm"), b"broken").expect("corrupt wasm");
        let failed = run_collection(
            ReqwestTransport::new(reqwest::Client::new()),
            vec![imported],
            &Scripts::default(),
            None,
            None,
            Duration::from_secs(5),
            CancellationToken::new(),
            Vec::new(),
            None,
            Some(auth),
        )
        .await;
        assert!(!failed.outcomes[0].passed);
        assert!(
            failed.outcomes[0]
                .error
                .as_deref()
                .is_some_and(|e| e.contains("failed to load")),
            "{:?}",
            failed.outcomes[0]
        );
    }
}
