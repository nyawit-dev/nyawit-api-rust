use std::io::{self, Write};

use nyawit_core::run::Run;
use nyawit_core::secrets::redact_url;
use nyawit_core::text::human_size;
use serde::Serialize;

/// How one request went.
#[derive(Debug, Serialize)]
pub(crate) struct Outcome {
    pub(crate) name: String,
    pub(crate) method: &'static str,
    pub(crate) url: String,
    /// `0` when no response came back.
    pub(crate) status: u16,
    pub(crate) duration_ms: u64,
    pub(crate) size: usize,
    /// Why nothing came back, or why a script didn't run to the end.
    pub(crate) error: Option<String>,
    pub(crate) tests: Vec<TestOutcome>,
    pub(crate) assertions: Vec<AssertionOutcome>,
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

impl Outcome {
    /// A request fails when nothing came back, a script failed, its status
    /// is 400 or more, or one of its tests failed. The URL's credentials are
    /// masked.
    pub(crate) fn new(name: &str, run: Run) -> Self {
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
            name: name.to_owned(),
            method: run.request.method.as_str(),
            url: redact_url(&run.url),
            status: response.status,
            duration_ms: response.duration_ms,
            size: response.body_size,
            passed: error.is_none()
                && response.status < 400
                && tests.iter().all(|t| t.passed)
                && assertions.iter().all(|a| a.passed),
            error,
            tests,
            assertions,
        }
    }
}

/// `STATUS  TIME  SIZE  METHOD NAME`, the error after it if any, then a line
/// per failed test.
pub(crate) fn line(out: &mut impl Write, outcome: &Outcome) -> io::Result<()> {
    let (status, time, size) = if outcome.status == 0 {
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
    for assertion in outcome.assertions.iter().filter(|a| !a.passed) {
        let what = format!(
            "{} {} {}",
            assertion.expression, assertion.operator, assertion.value
        );
        match &assertion.error {
            Some(error) => writeln!(out, "{:>29}assertion failed: {} ({error})", "", what.trim())?,
            None => writeln!(out, "{:>29}assertion failed: {}", "", what.trim())?,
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
    writeln!(out, "\n{} {noun}, {failed} failed", outcomes.len())
}

pub(crate) fn json(out: &mut impl Write, outcomes: &[Outcome]) -> io::Result<()> {
    #[derive(Serialize)]
    struct Report<'a> {
        requests: &'a [Outcome],
        total: usize,
        failed: usize,
    }
    let report = Report {
        requests: outcomes,
        total: outcomes.len(),
        failed: failures(outcomes),
    };
    serde_json::to_writer_pretty(&mut *out, &report)?;
    writeln!(out)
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

/// Why a request is reported as failed, for the `JUnit` `<failure>` message.
fn failure_message(outcome: &Outcome) -> String {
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
/// status, duration and pass/fail. Every value is escaped before it is written.
pub(crate) fn html(out: &mut impl Write, outcomes: &[Outcome]) -> io::Result<()> {
    let failed = failures(outcomes);
    let noun = if outcomes.len() == 1 {
        "request"
    } else {
        "requests"
    };
    writeln!(out, "<!DOCTYPE html>")?;
    writeln!(out, "<html lang=\"en\">")?;
    writeln!(out, "<head>")?;
    writeln!(out, "  <meta charset=\"utf-8\">")?;
    writeln!(out, "  <title>Nyawit API report</title>")?;
    writeln!(out, "  <style>")?;
    writeln!(out, "    body {{ font-family: sans-serif; margin: 2rem; }}")?;
    writeln!(out, "    table {{ border-collapse: collapse; }}")?;
    writeln!(
        out,
        "    th, td {{ border: 1px solid #ccc; padding: .4rem .6rem; text-align: left; }}"
    )?;
    writeln!(out, "    .pass {{ color: #080; }} .fail {{ color: #c00; }}")?;
    writeln!(out, "  </style>")?;
    writeln!(out, "</head>")?;
    writeln!(out, "<body>")?;
    writeln!(out, "  <h1>Nyawit API report</h1>")?;
    writeln!(
        out,
        "  <p>{} {}, {} failed</p>",
        outcomes.len(),
        noun,
        failed
    )?;
    writeln!(out, "  <table>")?;
    writeln!(out, "    <thead>")?;
    writeln!(
        out,
        "      <tr><th>Name</th><th>Method</th><th>URL</th><th>Status</th><th>Duration</th><th>Result</th></tr>"
    )?;
    writeln!(out, "    </thead>")?;
    writeln!(out, "    <tbody>")?;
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
        writeln!(out, "      <tr>")?;
        writeln!(out, "        <td>{}</td>", escape(&outcome.name))?;
        writeln!(out, "        <td>{}</td>", escape(outcome.method))?;
        writeln!(out, "        <td>{}</td>", escape(&outcome.url))?;
        writeln!(out, "        <td>{}</td>", escape(&status))?;
        writeln!(out, "        <td>{}</td>", escape(&duration))?;
        writeln!(out, "        <td class=\"{class}\">{result}</td>")?;
        writeln!(out, "      </tr>")?;
    }
    writeln!(out, "    </tbody>")?;
    writeln!(out, "  </table>")?;
    writeln!(out, "</body>")?;
    writeln!(out, "</html>")?;
    Ok(())
}

/// A `JUnit` XML report: one `<testsuite>` holding a `<testcase>` per request,
/// each failed one carrying a `<failure>`. Counts and times are on both the
/// `<testsuites>` and `<testsuite>` elements. All text is XML escaped.
pub(crate) fn junit(out: &mut impl Write, outcomes: &[Outcome]) -> io::Result<()> {
    let failed = failures(outcomes);
    let total: u64 = outcomes.iter().map(|o| o.duration_ms).sum();
    writeln!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>")?;
    writeln!(
        out,
        "<testsuites tests=\"{}\" failures=\"{}\" errors=\"0\" time=\"{}\">",
        outcomes.len(),
        failed,
        seconds(total)
    )?;
    writeln!(
        out,
        "  <testsuite name=\"Nyawit API\" tests=\"{}\" failures=\"{}\" errors=\"0\" skipped=\"0\" time=\"{}\">",
        outcomes.len(),
        failed,
        seconds(total)
    )?;
    for outcome in outcomes {
        writeln!(
            out,
            "    <testcase name=\"{}\" classname=\"{}\" time=\"{}\">",
            escape(&outcome.name),
            escape(outcome.method),
            seconds(outcome.duration_ms)
        )?;
        if !outcome.passed {
            let message = failure_message(outcome);
            let mut details = message.clone();
            for test in outcome.tests.iter().filter(|t| !t.passed) {
                details.push_str("\nfailed: ");
                details.push_str(&test.name);
            }
            for assertion in outcome.assertions.iter().filter(|a| !a.passed) {
                details.push_str("\nassertion failed: ");
                details.push_str(&assertion.expression);
                details.push(' ');
                details.push_str(&assertion.operator);
                details.push(' ');
                details.push_str(&assertion.value);
            }
            writeln!(
                out,
                "      <failure message=\"{}\" type=\"failure\">",
                escape(&message)
            )?;
            writeln!(out, "        {}", escape(&details))?;
            writeln!(out, "      </failure>")?;
        }
        writeln!(out, "    </testcase>")?;
    }
    writeln!(out, "  </testsuite>")?;
    writeln!(out, "</testsuites>")?;
    Ok(())
}

pub(crate) fn failures(outcomes: &[Outcome]) -> usize {
    outcomes.iter().filter(|o| !o.passed).count()
}

#[cfg(test)]
mod tests {
    use nyawit_core::domain::collection::SavedRequest;
    use nyawit_core::domain::response::HttpResponse;
    use nyawit_core::script::{ScriptsOutcome, TestResult};

    use super::*;

    fn outcome(status: u16, error: Option<&str>, tests: &[(&str, bool)]) -> Outcome {
        let request = SavedRequest::new_in("c".into(), "List items".into()).into();
        let run = Run {
            request,
            url: "https://x.io/items".into(),
            pre_request: ScriptsOutcome::default(),
            response: Some(HttpResponse {
                status,
                duration_ms: 12,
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
                        error: None,
                    })
                    .collect(),
                ..ScriptsOutcome::default()
            },
        };
        Outcome::new("List items", run)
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
            "200       12 ms     1.5 KB  GET List items\n                             failed: has id\n"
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
    fn html_report_is_a_table_with_escaped_cells() {
        let mut request = outcome(200, None, &[]);
        request.name = "A & B <x>".into();
        request.url = "https://x.io/?q=\"a\"&r='b'".into();
        let outcomes = [request];
        let printed = printed(|out| html(out, &outcomes));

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
        let outcomes = [request];
        let printed = printed(|out| junit(out, &outcomes));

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
        let outcomes = [request];
        let printed = printed(|out| junit(out, &outcomes));

        assert!(printed.contains("message=\"bad &quot;quote&quot; &amp; &#39;x&#39;\""));
    }
}
