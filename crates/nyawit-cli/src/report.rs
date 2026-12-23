use std::io::{self, Write};

use nyawit_core::run::Run;
use nyawit_core::secrets::redact_url;
use nyawit_core::text::human_size;
use serde::Serialize;

/// One counted check of a request: `(label, passed, error)`.
type Check = (String, bool, Option<String>);

/// How one request went, in one iteration of the run.
#[derive(Debug, Serialize)]
pub(crate) struct Outcome {
    /// Which iteration sent it, counting from 0 as Bruno's JSON report
    /// counts (`iterationIndex` there).
    pub(crate) iteration: usize,
    pub(crate) name: String,
    pub(crate) method: String,
    pub(crate) url: String,
    /// `0` when no response came back.
    pub(crate) status: u16,
    pub(crate) duration_ms: u64,
    pub(crate) attempts: u32,
    pub(crate) size: usize,
    /// Why nothing came back, or why a script didn't run to the end.
    pub(crate) error: Option<String>,
    pub(crate) tests: Vec<TestOutcome>,
    pub(crate) assertions: Vec<AssertionOutcome>,
    /// A pre-request script skipped this request: not sent, not failed.
    pub(crate) skipped: bool,
    /// How the exchange broke the `--contract` document, when given.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) contract_violations: Vec<String>,
    pub(crate) passed: bool,
}

#[derive(Debug, Serialize)]
pub(crate) struct TestOutcome {
    pub(crate) name: String,
    pub(crate) passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct AssertionOutcome {
    pub(crate) expression: String,
    pub(crate) operator: String,
    pub(crate) value: String,
    pub(crate) passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

impl AssertionOutcome {
    /// `res.status eq 200`, as Bruno's reports name an assertion.
    fn label(&self) -> String {
        format!("{} {} {}", self.expression, self.operator, self.value)
            .trim()
            .to_owned()
    }
}

impl Outcome {
    /// A request fails when nothing came back, a script failed, its status
    /// is 400 or more, or one of its tests or assertions failed. The URL's
    /// credentials are masked.
    pub(crate) fn new(
        iteration: usize,
        name: &str,
        run: Run,
        contract: Option<&nyawit_core::contract::OpenApiContract>,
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
            size: response.body_size,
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

    /// The checks a report counts for this request: its assertions and
    /// tests, each as `(label, passed, error)`. A request with no checks —
    /// or one that failed for a reason no check names, like a 500 with
    /// passing tests — also carries itself as a check, so the failure is
    /// counted and named rather than lost between the tests.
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

    /// Why the request itself failed, when it did: the error, the status,
    /// or the checks.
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

/// How many iterations the outcomes span (0 for an empty run).
fn iteration_count(outcomes: &[Outcome]) -> usize {
    outcomes.iter().map(|o| o.iteration + 1).max().unwrap_or(0)
}

/// `STATUS  TIME  SIZE  METHOD NAME`, the error after it if any, then a line
/// per failed test and assertion.
pub(crate) fn line(out: &mut impl Write, outcome: &Outcome) -> io::Result<()> {
    let (status, time, size) = if outcome.skipped {
        ("SKIP".to_owned(), "-".to_owned(), "-".to_owned())
    } else if outcome.status == 0 {
        ("ERR".to_owned(), "-".to_owned(), "-".to_owned())
    } else {
        (
            outcome.status.to_string(),
            format!("{} ms", outcome.duration_ms),
            human_size(outcome.size),
        )
    };
    write!(
        out,
        "{status:<6} {time:>8}  {size:>9}  {} {}",
        outcome.method, outcome.name
    )?;
    match &outcome.error {
        Some(error) => writeln!(out, "  {error}")?,
        None => writeln!(out)?,
    }
    for test in outcome.tests.iter().filter(|t| !t.passed) {
        match &test.error {
            Some(error) => writeln!(out, "{:>29}failed: {} ({error})", "", test.name)?,
            None => writeln!(out, "{:>29}failed: {}", "", test.name)?,
        }
    }
    for violation in &outcome.contract_violations {
        writeln!(out, "{:>29}contract: {violation}", "")?;
    }
    for assertion in outcome.assertions.iter().filter(|a| !a.passed) {
        match &assertion.error {
            Some(error) => writeln!(
                out,
                "{:>29}assertion failed: {} ({error})",
                "",
                assertion.label()
            )?,
            None => writeln!(out, "{:>29}assertion failed: {}", "", assertion.label())?,
        }
    }
    Ok(())
}

pub(crate) fn summary(out: &mut impl Write, outcomes: &[Outcome]) -> io::Result<()> {
    let failed = failures(outcomes);
    let noun = if outcomes.len() == 1 {
        "request"
    } else {
        "requests"
    };
    let iterations = iteration_count(outcomes);
    if iterations > 1 {
        writeln!(
            out,
            "\n{} {noun} in {iterations} iterations, {failed} failed",
            outcomes.len()
        )
    } else {
        writeln!(out, "\n{} {noun}, {failed} failed", outcomes.len())
    }
}

/// The `--json` stdout report: every outcome flat, with its iteration.
pub(crate) fn json(out: &mut impl Write, outcomes: &[Outcome]) -> io::Result<()> {
    #[derive(Serialize)]
    struct Report<'a> {
        requests: &'a [Outcome],
        total: usize,
        failed: usize,
        iterations: usize,
    }
    let report = Report {
        requests: outcomes,
        total: outcomes.len(),
        failed: failures(outcomes),
        iterations: iteration_count(outcomes),
    };
    serde_json::to_writer_pretty(&mut *out, &report)?;
    writeln!(out)
}

/// The `--reporter-json` file, in Bruno's shape: one entry per iteration
/// with its `results` and `summary` counts. Fields Bruno fills from the
/// wire that a run doesn't keep (request/response headers and bodies) are
/// left out rather than invented; the counts, statuses and test results
/// match Bruno's meanings, except that a request also fails here on a
/// status of 400 or more, as everywhere in Nyawit API.
pub(crate) fn reporter_json(out: &mut impl Write, outcomes: &[Outcome]) -> io::Result<()> {
    let iterations: Vec<serde_json::Value> = (0..iteration_count(outcomes))
        .map(|iteration| {
            let results: Vec<&Outcome> = outcomes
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

fn result_json(outcome: &Outcome) -> serde_json::Value {
    serde_json::json!({
        "name": outcome.name,
        "iterationIndex": outcome.iteration,
        "request": { "method": outcome.method, "url": outcome.url },
        "response": {
            "status": outcome.status,
            "responseTime": outcome.duration_ms,
            "duration": outcome.duration_ms,
            "attempts": outcome.attempts,
            "size": outcome.size,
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

fn summary_json(results: &[&Outcome]) -> serde_json::Value {
    let count = |pick: fn(&Outcome) -> (usize, usize)| {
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
pub(crate) fn escape(text: &str) -> String {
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
#[allow(clippy::too_many_lines)] // one report page emitted top to bottom
pub(crate) fn html(out: &mut impl Write, outcomes: &[Outcome]) -> io::Result<()> {
    let failed = failures(outcomes);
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
                format!("{} ms", outcome.duration_ms)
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
    out: &mut impl Write,
    label: &str,
    passed: bool,
    error: Option<&str>,
) -> io::Result<()> {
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
/// names — see [`Outcome::checks`]). Suite names carry the iteration when
/// there is more than one, so CI tools don't merge the rows. Counts and
/// times are on the root and each suite; all text is XML escaped.
pub(crate) fn junit(out: &mut impl Write, outcomes: &[Outcome]) -> io::Result<()> {
    let iterations = iteration_count(outcomes);
    let suites: Vec<(&Outcome, Vec<Check>)> = outcomes.iter().map(|o| (o, o.checks())).collect();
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

pub(crate) fn failures(outcomes: &[Outcome]) -> usize {
    outcomes.iter().filter(|o| !o.passed && !o.skipped).count()
}

#[cfg(test)]
mod tests {
    use nyawit_core::domain::collection::SavedRequest;
    use nyawit_core::domain::response::HttpResponse;
    use nyawit_core::script::{AssertionResult, ScriptsOutcome, TestResult};

    use super::*;

    fn outcome(status: u16, error: Option<&str>, tests: &[(&str, bool)]) -> Outcome {
        outcome_in(0, status, error, tests, &[])
    }

    fn outcome_in(
        iteration: usize,
        status: u16,
        error: Option<&str>,
        tests: &[(&str, bool)],
        assertions: &[(&str, bool)],
    ) -> Outcome {
        let request = SavedRequest::new_in("c".into(), "List items".into()).into();
        let run = Run {
            request,
            url: "https://x.io/items".into(),
            sent_body: String::new(),
            sent_content_type: None,
            skipped: false,
            flow: Default::default(),
            pre_request: ScriptsOutcome::default(),
            response: Some(HttpResponse {
                status,
                duration_ms: 12,
                attempts: 1,
                body_size: 1536,
                error: error.map(Into::into),
                ..HttpResponse::default()
            }),
            tests: ScriptsOutcome {
                tests: tests
                    .iter()
                    .map(|(name, passed)| TestResult {
                        name: (*name).to_owned(),
                        passed: *passed,
                        error: (!passed).then(|| "expected 500 to equal 200".to_owned()),
                    })
                    .collect(),
                assertions: assertions
                    .iter()
                    .map(|(expression, passed)| AssertionResult {
                        expression: (*expression).to_owned(),
                        operator: "eq".into(),
                        value: "200".into(),
                        passed: *passed,
                        error: (!passed).then(|| "expected 500 to equal 200".to_owned()),
                    })
                    .collect(),
                ..ScriptsOutcome::default()
            },
        };
        Outcome::new(iteration, "List items", run, None)
    }

    fn printed(write: impl Fn(&mut Vec<u8>) -> io::Result<()>) -> String {
        let mut out = Vec::new();
        write(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_line_shows_status_time_size_name_and_failed_tests() {
        assert_eq!(
            printed(|out| line(out, &outcome(200, None, &[]))),
            "200       12 ms     1.5 KB  GET List items\n"
        );
        assert_eq!(
            printed(|out| line(out, &outcome(0, Some("Connection failed: refused"), &[]))),
            "ERR           -          -  GET List items  Connection failed: refused\n"
        );
        assert_eq!(
            printed(|out| line(out, &outcome(200, None, &[("ok", true), ("has id", false)]))),
            "200       12 ms     1.5 KB  GET List items\n                             failed: has id (expected 500 to equal 200)\n"
        );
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
        assert_eq!(failures(&outcomes), 3);
        assert_eq!(
            printed(|out| summary(out, &outcomes)),
            "\n5 requests, 3 failed\n"
        );
    }

    #[test]
    fn escape_covers_all_five_markup_characters_once() {
        assert_eq!(escape("a&b<c>d\"e'f"), "a&amp;b&lt;c&gt;d&quot;e&#39;f");
        assert_eq!(escape("&amp;"), "&amp;amp;");
        assert_eq!(escape(""), "");
    }

    #[test]
    fn html_report_groups_iterations_and_lists_checks() {
        let mut first = outcome_in(0, 200, None, &[("ok", true)], &[("res.status", true)]);
        first.name = "A & B <x>".into();
        first.url = "https://x.io/?q=\"a\"&r='b'".into();
        let second = outcome_in(1, 500, None, &[("ok", false)], &[]);
        let outcomes = [first, second];
        let printed = printed(|out| html(out, &outcomes));

        assert!(printed.starts_with("<!DOCTYPE html>\n<html lang=\"en\">"));
        assert!(printed.contains("2 requests in 2 iterations, 1 failed"));
        assert!(printed.contains("<h2>Iteration 1</h2>"));
        assert!(printed.contains("<h2>Iteration 2</h2>"));
        assert!(printed.contains("A &amp; B &lt;x&gt;"));
        assert!(printed.contains("https://x.io/?q=&quot;a&quot;&amp;r=&#39;b&#39;"));
        assert!(printed.contains("assertion: res.status eq 200"));
        assert!(printed.contains("✕ ok — expected 500 to equal 200"));
        assert!(printed.ends_with("</html>\n"));
    }

    #[test]
    fn junit_counts_checks_per_request_and_iteration() {
        // Iteration 1: assertion + test pass. Iteration 2: the test fails.
        // Iteration 3: no checks and a 500 — the request itself is the case.
        let outcomes = [
            outcome_in(0, 200, None, &[("ok", true)], &[("res.status", true)]),
            outcome_in(1, 500, None, &[("ok", false)], &[("res.status", false)]),
            outcome_in(2, 500, None, &[], &[]),
        ];
        let printed = printed(|out| junit(out, &outcomes));

        assert!(printed.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(
            printed.contains("<testsuites tests=\"5\" failures=\"3\""),
            "{printed}"
        );
        assert!(printed.contains("name=\"List items (iteration 1)\""));
        assert!(printed.contains("failures=\"0\" skipped=\"0\" tests=\"2\""));
        assert!(printed.contains("failures=\"2\" skipped=\"0\" tests=\"2\""));
        assert!(printed.contains("failures=\"1\" skipped=\"0\" tests=\"1\""));
        assert!(printed.contains("<testcase name=\"res.status eq 200\""));
        assert!(printed.contains("<testcase name=\"ok\""));
        assert!(printed.contains("<testcase name=\"List items\""));
        assert!(
            printed.contains("<failure message=\"expected 500 to equal 200\" type=\"failure\">")
        );
        assert!(printed.contains("<failure message=\"HTTP status 500\" type=\"failure\">"));
        assert!(printed.ends_with("</testsuites>\n"));
    }

    #[test]
    fn junit_a_failed_request_with_passing_tests_still_counts() {
        let outcomes = [outcome(500, None, &[("ok", true)])];
        let printed = printed(|out| junit(out, &outcomes));
        assert!(
            printed.contains("<testsuites tests=\"2\" failures=\"1\""),
            "{printed}"
        );
        assert!(printed.contains("<failure message=\"HTTP status 500\""));
    }

    #[test]
    fn junit_escapes_quotes_in_a_failure_message() {
        let outcomes = [outcome(0, Some("bad \"quote\" & 'x'"), &[])];
        let printed = printed(|out| junit(out, &outcomes));

        assert!(printed.contains("message=\"bad &quot;quote&quot; &amp; &#39;x&#39;\""));
    }

    #[test]
    fn reporter_json_is_brunos_iteration_shape() {
        let outcomes = [
            outcome_in(0, 200, None, &[("ok", true)], &[("res.status", true)]),
            outcome_in(1, 500, None, &[("ok", false)], &[]),
        ];
        let printed = printed(|out| reporter_json(out, &outcomes));
        let report: serde_json::Value = serde_json::from_str(&printed).unwrap();
        let iterations = report.as_array().unwrap();
        assert_eq!(iterations.len(), 2);
        assert_eq!(iterations[0]["iterationIndex"], 0);
        assert_eq!(iterations[0]["summary"]["totalRequests"], 1);
        assert_eq!(iterations[0]["summary"]["passedTests"], 1);
        assert_eq!(iterations[0]["summary"]["passedAssertions"], 1);
        assert_eq!(iterations[0]["results"][0]["status"], "pass");
        assert_eq!(
            iterations[0]["results"][0]["assertionResults"][0]["lhsExpr"],
            "res.status"
        );
        assert_eq!(iterations[1]["summary"]["failedRequests"], 1);
        assert_eq!(iterations[1]["results"][0]["status"], "fail");
        assert_eq!(
            iterations[1]["results"][0]["testResults"][0]["error"],
            "expected 500 to equal 200"
        );
    }
}
