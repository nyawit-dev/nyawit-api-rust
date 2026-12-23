//! The collection runner dialog: run a collection's saved requests in
//! order — once per data-file row when one is chosen — see how each went,
//! and save the HTML, `JUnit` or JSON report.

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Color, Element, Length};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{Message, RunnerMsg};
use crate::services::runner::{self, ReportKind, RunOutcome};
use crate::ui::components::scroll;
use crate::ui::theme::{MONO, SPACE_MD, SPACE_XS, TEXT_SM, Tokens};

use super::{Dialog, WIDE, cancel, confirm, note, panel, paragraph, title};

const TABLE_HEIGHT: f32 = 280.0;
const METHOD_WIDTH: f32 = 64.0;
const STATUS_WIDTH: f32 = 56.0;
const DURATION_WIDTH: f32 = 80.0;
const RESULT_WIDTH: f32 = 52.0;

pub(super) fn runner_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(snapshot) = &state.runner_dialog else {
        return Space::new().into();
    };
    let send = |msg| Message::Runner(msg);
    let close = send(RunnerMsg::Closed);

    let mut body = column![paragraph(t, t!("dialog.runner_intro").to_string(),)].spacing(SPACE_MD);
    if !snapshot.running {
        let mut data_row = row![cancel(
            t,
            t!("dialog.data_file").to_string(),
            send(RunnerMsg::PickDataFile),
        )]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center);
        if let Some(name) = &snapshot.data_file_name {
            data_row = data_row
                .push(paragraph(
                    t,
                    format!(
                        "{name} — {} {}",
                        snapshot.data_rows.len(),
                        if snapshot.data_rows.len() == 1 {
                            "iteration"
                        } else {
                            "iterations"
                        }
                    ),
                ))
                .push(cancel(
                    t,
                    t!("dialog.clear_data_file").to_string(),
                    send(RunnerMsg::ClearDataFile),
                ));
        }
        body = body.push(data_row);
        let mut contract_row = row![cancel(
            t,
            "OpenAPI contract…".to_owned(),
            send(RunnerMsg::PickContractFile),
        )]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center);
        if let Some(name) = &snapshot.contract_name {
            contract_row = contract_row
                .push(paragraph(
                    t,
                    format!(
                        "{name} — {}",
                        snapshot.contract.as_ref().map_or_else(
                            String::new,
                            nyawit_core::contract::OpenApiContract::title
                        )
                    ),
                ))
                .push(cancel(
                    t,
                    "Clear contract".to_owned(),
                    send(RunnerMsg::ClearContractFile),
                ));
        }
        body = body.push(contract_row);
        // Bruno's Filters: Include Tags / Exclude Tags, matching
        // effective tags (folder tags inherited).
        body = body
            .push(paragraph(t, "Filters".to_owned()))
            .push(paragraph(t, "Include Tags".to_owned()))
            .push(crate::ui::request::settings::tags_editor(
                t,
                "e.g. Production ready",
                &snapshot.include_tags,
                &snapshot.include_input,
                |value| Message::Runner(RunnerMsg::IncludeTagInputChanged(value)),
                send(RunnerMsg::IncludeTagAdded),
                |index| Message::Runner(RunnerMsg::IncludeTagRemoved(index)),
            ))
            .push(paragraph(t, "Exclude Tags".to_owned()))
            .push(crate::ui::request::settings::tags_editor(
                t,
                "e.g. Work in progress",
                &snapshot.exclude_tags,
                &snapshot.exclude_input,
                |value| Message::Runner(RunnerMsg::ExcludeTagInputChanged(value)),
                send(RunnerMsg::ExcludeTagAdded),
                |index| Message::Runner(RunnerMsg::ExcludeTagRemoved(index)),
            ));
        if let Some(error) = &snapshot.tag_error {
            body = body.push(note(error.clone(), t.on_raised.status.error));
        }
        if let Some(scoped) = crate::app::update::runner::scoped_collection(state) {
            let total = scoped.all_requests().len();
            let selected = scoped
                .requests_with_effective_tags()
                .iter()
                .filter(|(_, tags)| {
                    nyawit_core::domain::tags::tags_match(
                        tags,
                        &snapshot.include_tags,
                        &snapshot.exclude_tags,
                    )
                })
                .count();
            body = body.push(paragraph(
                t,
                format!("{selected} of {total} requests selected"),
            ));
        }
    }
    if snapshot.running {
        body = body.push(paragraph(t, t!("dialog.running").to_string()));
    }
    if let Some(text_note) = snapshot.note.clone() {
        body = body.push(note(text_note, t.on_raised.status.error));
    }
    if !snapshot.outcomes.is_empty() {
        let noun = if snapshot.outcomes.len() == 1 {
            "request"
        } else {
            "requests"
        };
        body = body
            .push(paragraph(
                t,
                format!(
                    "{} {}, {} failed",
                    snapshot.outcomes.len(),
                    noun,
                    runner::failure_count(&snapshot.outcomes)
                ),
            ))
            .push(panel(
                t,
                scroll::both(t, table(t, &snapshot.outcomes)).height(TABLE_HEIGHT),
            ));
    } else if !snapshot.running {
        body = body.push(paragraph(
            t,
            t!("dialog.runner_no_requests_run").to_string(),
        ));
    }

    let footer = if snapshot.running {
        vec![
            cancel(
                t,
                t!("dialog.cancel_run").to_string(),
                send(RunnerMsg::CancelRequested),
            ),
            cancel(t, t!("dialog.close").to_string(), close.clone()),
        ]
    } else {
        let mut footer = vec![cancel(t, t!("dialog.close").to_string(), close.clone())];
        if !snapshot.outcomes.is_empty() {
            footer.push(cancel(
                t,
                t!("dialog.export_html").to_string(),
                send(RunnerMsg::ExportReport(ReportKind::Html)),
            ));
            footer.push(cancel(
                t,
                t!("dialog.export_junit").to_string(),
                send(RunnerMsg::ExportReport(ReportKind::Junit)),
            ));
            footer.push(cancel(
                t,
                t!("dialog.export_json").to_string(),
                send(RunnerMsg::ExportReport(ReportKind::Json)),
            ));
        }
        footer.push(confirm(
            t,
            if snapshot.outcomes.is_empty() {
                t!("sidebar.collections.menu.run_collection").to_string()
            } else {
                t!("dialog.run_again").to_string()
            },
            send(RunnerMsg::RunRequested),
        ));
        footer
    };

    Dialog {
        width: WIDE,
        title: title(
            t,
            format!(
                "{}{}”",
                t!("dialog.run_title_prefix"),
                snapshot.collection_name
            ),
        ),
        subtitle: None,
        body: body.into(),
        footer,
        dismiss: close,
    }
    .view(t)
}

/// The results table: a muted header row, then one row per request.
fn table<'a>(t: &'a Tokens, outcomes: &[RunOutcome]) -> Element<'a, Message> {
    let mut rows = column![
        row![
            cell(t, "#", Length::Fixed(36.0), t.on_raised.text_muted),
            cell(
                t,
                t!("sidebar.rename.placeholder").as_ref(),
                Length::FillPortion(2),
                t.on_raised.text_muted
            ),
            cell(
                t,
                t!("dialog.runner_method").as_ref(),
                Length::Fixed(METHOD_WIDTH),
                t.on_raised.text_muted
            ),
            cell(
                t,
                t!("dialog.runner_url").as_ref(),
                Length::FillPortion(3),
                t.on_raised.text_muted
            ),
            cell(
                t,
                t!("dialog.runner_status").as_ref(),
                Length::Fixed(STATUS_WIDTH),
                t.on_raised.text_muted
            ),
            cell(
                t,
                t!("dialog.runner_duration").as_ref(),
                Length::Fixed(DURATION_WIDTH),
                t.on_raised.text_muted
            ),
            cell(
                t,
                t!("dialog.runner_result").as_ref(),
                Length::Fixed(RESULT_WIDTH),
                t.on_raised.text_muted
            ),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center)
    ]
    .spacing(SPACE_XS);
    for outcome in outcomes {
        rows = rows.push(outcome_row(t, outcome));
    }
    container(rows).padding([SPACE_MD, SPACE_MD]).into()
}

fn outcome_row<'a>(t: &'a Tokens, outcome: &RunOutcome) -> Element<'a, Message> {
    let status = if outcome.status == 0 {
        "—".to_owned()
    } else {
        outcome.status.to_string()
    };
    let duration = if outcome.attempts > 1 {
        format!("{} ms · {} attempts", outcome.duration_ms, outcome.attempts)
    } else {
        format!("{} ms", outcome.duration_ms)
    };
    let (result, result_color) = if outcome.skipped {
        ("SKIP", t.on_raised.text_muted)
    } else if outcome.passed {
        ("PASS", t.status.success)
    } else {
        ("FAIL", t.on_raised.status.error)
    };
    let failed_tests: Vec<String> = outcome
        .contract_violations
        .iter()
        .map(|violation| format!("contract: {violation}"))
        .chain(
            outcome
                .tests
                .iter()
                .filter(|test| !test.passed)
                .map(|test| test.name.clone()),
        )
        .chain(
            outcome
                .assertions
                .iter()
                .filter(|assertion| !assertion.passed)
                .map(|assertion| {
                    format!(
                        "{} {} {}",
                        assertion.expression, assertion.operator, assertion.value
                    )
                    .trim()
                    .to_owned()
                }),
        )
        .collect();
    let mut row = row![
        cell(
            t,
            format!("{}", outcome.iteration + 1).as_str(),
            Length::Fixed(36.0),
            t.on_raised.text_muted
        ),
        cell(t, outcome.name.as_str(), Length::FillPortion(2), t.text),
        cell(
            t,
            outcome.method.as_str(),
            Length::Fixed(METHOD_WIDTH),
            t.text
        ),
        cell(
            t,
            outcome.url.as_str(),
            Length::FillPortion(3),
            t.on_raised.text_muted
        ),
        cell(t, status.as_str(), Length::Fixed(STATUS_WIDTH), t.text),
        cell(
            t,
            duration.as_str(),
            Length::Fixed(DURATION_WIDTH),
            t.on_raised.text_muted
        ),
        cell(t, result, Length::Fixed(RESULT_WIDTH), result_color),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if let Some(error) = &outcome.error {
        row = row.push(cell(
            t,
            error.as_str(),
            Length::Fill,
            t.on_raised.status.error,
        ));
    } else if !failed_tests.is_empty() {
        row = row.push(cell(
            t,
            format!("failed: {}", failed_tests.join(", ")).as_str(),
            Length::Fill,
            t.on_raised.status.error,
        ));
    }
    row.into()
}

/// One table cell: mono small text on one line, so a long URL scrolls sideways
/// instead of stretching the row.
fn cell<'a>(_t: &'a Tokens, value: &str, width: Length, color: Color) -> Element<'a, Message> {
    container(
        text(value.to_owned())
            .font(MONO)
            .size(TEXT_SM)
            .color(color)
            .wrapping(iced_core::text::Wrapping::None),
    )
    .width(width)
    .into()
}

#[cfg(test)]
mod tests {
    use crate::message::RunnerMsg;
    use crate::services::runner::{self, RunOutcome, TestOutcome};

    fn outcome(passed: bool) -> RunOutcome {
        RunOutcome {
            iteration: 0,
            name: "List items".into(),
            method: "GET".into(),
            url: "https://x.io/items?a&b".into(),
            status: 200,
            duration_ms: 12,
            attempts: 1,
            error: None,
            tests: vec![TestOutcome {
                name: "ok".into(),
                passed,
                error: None,
            }],
            assertions: Vec::new(),
            skipped: false,
            contract_violations: Vec::new(),
            passed,
        }
    }

    #[test]
    fn the_runner_dialog_renders_idle_running_and_finished() {
        let dir = crate::test_support::TempDir::new("runner-view");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let mut collection = crate::domain::collection::Collection::new("Shop".into());
        collection.id = "c".into();
        state.collections.push(collection);
        // Closed: nothing to draw.
        let _ = super::runner_dialog(&state);

        state.runner_dialog = Some(runner::RunnerDialogState::new("c".into(), "Shop".into()));
        let _ = super::runner_dialog(&state);
        // With a data file chosen, its name and iteration count show.
        state
            .runner_dialog
            .as_mut()
            .expect("the dialog is open")
            .set_data_file(
                "data.csv".into(),
                nyawit_core::data_file::parse_csv("name\nalice\nbob\n").unwrap(),
            );
        let _ = super::runner_dialog(&state);

        let (generation, _) = state
            .runner_dialog
            .as_mut()
            .expect("the dialog is open")
            .begin_run();
        let _ = super::runner_dialog(&state);

        state
            .runner_dialog
            .as_mut()
            .expect("the dialog is open")
            .finish_run(
                generation,
                vec![outcome(true), outcome(false)],
                Some("Run cancelled".into()),
            );
        assert_eq!(
            crate::app::update::update(
                &mut state,
                crate::message::Message::Runner(RunnerMsg::RunRequested)
            )
            .units(),
            1,
            "running again starts exactly one task"
        );
        let _ = super::runner_dialog(&state);
        state.runner_dialog = None;
    }
}
