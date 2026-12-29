//! The scenario tester dialog: the collection's scenarios, the step
//! editor, the two run modes in front (Flow Simulation /
//! Performance-Load), live charts, the step table, history with
//! comparison, and report export.

use iced::widget::{Space, checkbox, column, container, row, text_input};
use iced::{Alignment, Background, Color, Element, Length, Padding};

use nyawit_core::scenario::{ScenarioMode, SeriesPoint, history_compare};

use crate::app::AppState;
use crate::i18n::t;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::ScenarioReportKind;
use crate::ui::components::Surface;
use crate::ui::components::field;
use crate::ui::components::menu::panel_style;
use crate::ui::components::scroll;
use crate::ui::theme::{SPACE_MD, SPACE_XL, SPACE_XS, TEXT_MD, Tokens};

use super::{cancel, confirm, note, panel, paragraph, title};

const DIALOG_WIDTH: f32 = 860.0;
const BODY_HEIGHT: f32 = 560.0;

fn field<'a>(
    t: &'a Tokens,
    placeholder: String,
    value: &'a str,
    on_input: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    text_input(&placeholder, value)
        .on_input(on_input)
        .width(Length::Fill)
        .size(TEXT_MD)
        .padding([SPACE_XS, SPACE_MD])
        .style(move |_, status| field::field_on(t, status, Surface::Raised))
        .into()
}

fn labeled<'a>(
    t: &'a Tokens,
    label: String,
    control: Element<'a, Message>,
) -> Element<'a, Message> {
    column![paragraph(t, label), control]
        .spacing(SPACE_XS)
        .width(Length::FillPortion(1))
        .into()
}

/// One bar chart as rows of filled bars: throughput, p95, error rate
/// or active users over time, from the live or final series.
fn chart<'a>(
    t: &'a Tokens,
    label: String,
    series: &[SeriesPoint],
    pick: fn(&SeriesPoint) -> f64,
    unit: &str,
    color: Color,
) -> Element<'a, Message> {
    let max = series.iter().map(pick).fold(0.0, f64::max).max(1.0);
    let mut bars = row![].spacing(2).align_y(Alignment::End);
    for point in series
        .iter()
        .rev()
        .take(48)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let height = (pick(point) / max * 56.0).max(2.0) as f32;
        bars = bars.push(
            container(Space::new())
                .width(Length::Fixed(10.0))
                .height(Length::Fixed(height))
                .style(move |_| container::Style {
                    background: Some(iced::Background::Color(color)),
                    ..Default::default()
                }),
        );
    }
    column![
        paragraph(t, format!("{label} (max {max:.1}{unit})")),
        container(bars).height(Length::Fixed(60.0)),
    ]
    .spacing(SPACE_XS)
    .into()
}

pub(super) fn scenario_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.scenario_dialog else {
        return Space::new().into();
    };
    let send = |msg: ScenarioMsg| Message::Scenario(msg);
    let mut body = column![paragraph(t, t!("scenario.intro").to_string())].spacing(SPACE_MD);

    // Scenario list + create.
    let mut list = row![].spacing(SPACE_XS);
    if dialog.scenarios.is_empty() {
        list = list.push(paragraph(t, t!("scenario.no_scenarios").to_string()));
    }
    for file in &dialog.scenarios {
        let selected = dialog.selected.as_deref() == Some(file.stem.as_str());
        let label = if selected {
            format!("● {}", file.name)
        } else {
            file.name.clone()
        };
        list = list.push(cancel(
            t,
            label,
            send(ScenarioMsg::Selected(file.stem.clone())),
        ));
    }
    body = body.push(list);
    body = body.push(
        row![
            field(
                t,
                t!("scenario.new_name").to_string(),
                &dialog.new_name_text,
                |value| Message::Scenario(ScenarioMsg::NewNameChanged(value)),
            ),
            cancel(
                t,
                t!("scenario.create").to_string(),
                send(ScenarioMsg::Created)
            ),
            cancel(
                t,
                t!("scenario.migrate_chain").to_string(),
                send(ScenarioMsg::MigrateChain),
            ),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    );

    if dialog.selected.is_some() {
        body = body.push(
            row![
                field(
                    t,
                    t!("scenario.rename").to_string(),
                    &dialog.rename_text,
                    |value| Message::Scenario(ScenarioMsg::RenameChanged(value)),
                ),
                cancel(
                    t,
                    t!("scenario.rename").to_string(),
                    send(ScenarioMsg::Renamed)
                ),
                cancel(
                    t,
                    t!("scenario.duplicate").to_string(),
                    send(ScenarioMsg::Duplicated),
                ),
                cancel(
                    t,
                    t!("scenario.delete").to_string(),
                    send(ScenarioMsg::Deleted)
                ),
                cancel(t, t!("scenario.save").to_string(), send(ScenarioMsg::Saved)),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );

        // The two modes, in front.
        body = body.push(
            row![
                cancel(
                    t,
                    format!(
                        "{} {}",
                        if dialog.mode == ScenarioMode::Flow {
                            "●"
                        } else {
                            "○"
                        },
                        t!("scenario.flow")
                    ),
                    send(ScenarioMsg::ModeSelected(ScenarioMode::Flow)),
                ),
                cancel(
                    t,
                    format!(
                        "{} {}",
                        if dialog.mode == ScenarioMode::Load {
                            "●"
                        } else {
                            "○"
                        },
                        t!("scenario.load")
                    ),
                    send(ScenarioMsg::ModeSelected(ScenarioMode::Load)),
                ),
                paragraph(
                    t,
                    format!(
                        "{}: max {} users · {} · {} requests",
                        t!("scenario.limits"),
                        dialog.draft.simulation.limits.max_users,
                        nyawit_core::scenario::format_duration(
                            dialog.draft.simulation.limits.max_duration
                        ),
                        dialog.draft.simulation.limits.max_requests,
                    ),
                ),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );

        // Run panel, shaped by the mode.
        body = body.push(paragraph(t, t!("scenario.run_panel").to_string()));
        body = body.push(
            row![
                labeled(
                    t,
                    t!("scenario.users").to_string(),
                    field(t, "100".to_owned(), &dialog.users_text, |value| {
                        Message::Scenario(ScenarioMsg::UsersChanged(value))
                    }),
                ),
                labeled(
                    t,
                    t!("scenario.iterations").to_string(),
                    field(t, "1".to_owned(), &dialog.iterations_text, |value| {
                        Message::Scenario(ScenarioMsg::IterationsChanged(value))
                    }),
                ),
                labeled(
                    t,
                    t!("scenario.think").to_string(),
                    field(t, "500ms".to_owned(), &dialog.think_text, |value| {
                        Message::Scenario(ScenarioMsg::ThinkChanged(value))
                    }),
                ),
            ]
            .spacing(SPACE_MD),
        );
        if dialog.mode == ScenarioMode::Load {
            body = body.push(
                row![
                    labeled(
                        t,
                        t!("scenario.duration").to_string(),
                        field(t, "60s".to_owned(), &dialog.duration_text, |value| {
                            Message::Scenario(ScenarioMsg::DurationChanged(value))
                        }),
                    ),
                    labeled(
                        t,
                        t!("scenario.ramp").to_string(),
                        field(t, "30s".to_owned(), &dialog.ramp_text, |value| {
                            Message::Scenario(ScenarioMsg::RampChanged(value))
                        }),
                    ),
                    labeled(
                        t,
                        t!("scenario.preset").to_string(),
                        field(t, "ramp-up".to_owned(), &dialog.preset_text, |value| {
                            Message::Scenario(ScenarioMsg::PresetChanged(value))
                        }),
                    ),
                ]
                .spacing(SPACE_MD),
            );
            body = body.push(
                checkbox(dialog.confirm_non_local)
                    .label(t!("scenario.confirm_non_local").to_string())
                    .on_toggle(|value| {
                        Message::Scenario(ScenarioMsg::ConfirmNonLocalToggled(value))
                    }),
            );
        }
        for error in &dialog.validation {
            body = body.push(note(error.clone(), t.on_raised.status.error));
        }
        // Live charts while running; the same charts from the final report.
        let live = dialog.live.lock().expect("live lock").clone();
        if dialog.running {
            body = body.push(paragraph(t, t!("scenario.live").to_string()));
            if let Some(snapshot) = &live {
                body = body.push(paragraph(
                    t,
                    format!(
                        "{:.1}s · {} active users · {} requests · {:.1} req/s · p95 {:.0}ms · errors {:.1}%",
                        snapshot.elapsed_ms as f64 / 1000.0,
                        snapshot.active_users,
                        snapshot.total_requests,
                        snapshot.throughput_rps,
                        snapshot.p95_ms,
                        snapshot.error_rate,
                    ),
                ));
                body = body.push(chart(
                    t,
                    "Active users".to_owned(),
                    &snapshot.series,
                    |p| f64::from(p.active_users),
                    "",
                    Color::from_rgb8(46, 125, 50),
                ));
                body = body.push(chart(
                    t,
                    "Throughput".to_owned(),
                    &snapshot.series,
                    |p| p.throughput_rps,
                    " req/s",
                    Color::from_rgb8(21, 101, 192),
                ));
                body = body.push(chart(
                    t,
                    "Latency p95".to_owned(),
                    &snapshot.series,
                    |p| p.p95_ms,
                    "ms",
                    Color::from_rgb8(106, 27, 154),
                ));
                body = body.push(chart(
                    t,
                    "Error rate".to_owned(),
                    &snapshot.series,
                    |p| p.error_rate,
                    "%",
                    Color::from_rgb8(198, 40, 40),
                ));
            }
        }
        if let Some(report) = &dialog.report {
            body = body.push(paragraph(t, t!("scenario.results").to_string()));
            body = body.push(paragraph(
                t,
                format!(
                    "{} · {} users · {} requests · {} errors ({:.2}%) · {:.1} req/s · avg {:.0}ms · p95 {:.0}ms · p99 {:.0}ms",
                    if report.passed { "PASSED" } else { "FAILED" },
                    report.users,
                    report.total_requests,
                    report.errors,
                    report.error_rate,
                    report.throughput_rps,
                    report.latency.avg_ms,
                    report.latency.p95_ms,
                    report.latency.p99_ms,
                ),
            ));
            body = body.push(chart(
                t,
                "Active users".to_owned(),
                &report.series,
                |p| f64::from(p.active_users),
                "",
                Color::from_rgb8(46, 125, 50),
            ));
            body = body.push(chart(
                t,
                "Throughput".to_owned(),
                &report.series,
                |p| p.throughput_rps,
                " req/s",
                Color::from_rgb8(21, 101, 192),
            ));
            body = body.push(chart(
                t,
                "Latency p95".to_owned(),
                &report.series,
                |p| p.p95_ms,
                "ms",
                Color::from_rgb8(106, 27, 154),
            ));
            body = body.push(chart(
                t,
                "Error rate".to_owned(),
                &report.series,
                |p| p.error_rate,
                "%",
                Color::from_rgb8(198, 40, 40),
            ));
            for step in &report.steps {
                body = body.push(paragraph(
                    t,
                    format!(
                        "{} [{}] · {} passed · {} failed · {} skipped · avg {:.0}ms · p95 {:.0}ms · p99 {:.0}ms",
                        step.step,
                        step.kind,
                        step.passed,
                        step.failed,
                        step.skipped,
                        step.latency.avg_ms,
                        step.latency.p95_ms,
                        step.latency.p99_ms,
                    ),
                ));
            }
            for threshold in &report.thresholds {
                body = body.push(paragraph(
                    t,
                    format!(
                        "threshold {}: {} (limit {}) {}",
                        threshold.name,
                        threshold.actual,
                        threshold.limit,
                        if threshold.passed { "passed" } else { "FAILED" }
                    ),
                ));
            }
            if let Some(saturation) = report.saturation_t_ms {
                body = body.push(paragraph(
                    t,
                    format!(
                        "Saturation point (heuristic): {:.1}s",
                        saturation as f64 / 1000.0
                    ),
                ));
            }
            body = body.push(
                row![
                    cancel(
                        t,
                        "Export HTML".to_owned(),
                        send(ScenarioMsg::ExportReport(ScenarioReportKind::Html)),
                    ),
                    cancel(
                        t,
                        "Export JSON".to_owned(),
                        send(ScenarioMsg::ExportReport(ScenarioReportKind::Json)),
                    ),
                    cancel(
                        t,
                        "Export JUnit".to_owned(),
                        send(ScenarioMsg::ExportReport(ScenarioReportKind::Junit)),
                    ),
                ]
                .spacing(SPACE_MD),
            );
        }

        // Step editor: one card per step.
        body = body.push(paragraph(t, t!("scenario.steps").to_string()));
        for (index, step) in dialog.draft.steps.iter().enumerate() {
            let broken = step.request.as_ref().is_some_and(|request| {
                nyawit_core::scenario::resolve_reference(request, &dialog.request_paths).is_none()
            });
            let mut card = column![
                row![
                    paragraph(t, format!("{}. [{}]", index + 1, step.kind())),
                    field(t, "Step name".to_owned(), &step.name, move |value| {
                        Message::Scenario(ScenarioMsg::StepNameChanged(index, value))
                    }),
                    checkbox(step.enabled).on_toggle(move |enabled| {
                        Message::Scenario(ScenarioMsg::StepEnabledToggled(index, enabled))
                    }),
                    cancel(t, "↑".to_owned(), send(ScenarioMsg::StepMoved(index, true))),
                    cancel(
                        t,
                        "↓".to_owned(),
                        send(ScenarioMsg::StepMoved(index, false))
                    ),
                    cancel(t, "✕".to_owned(), send(ScenarioMsg::StepRemoved(index))),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
                field(
                    t,
                    "request path · extract var=$.path / k=v / duration / stem / script".to_owned(),
                    dialog.details.get(index).map_or("", String::as_str),
                    move |value| Message::Scenario(ScenarioMsg::StepDetailChanged(index, value)),
                ),
                field(
                    t,
                    "when: {{booking_id}} != null".to_owned(),
                    step.when.as_deref().unwrap_or_default(),
                    move |value| Message::Scenario(ScenarioMsg::StepWhenChanged(index, value)),
                ),
            ]
            .spacing(SPACE_XS);
            if broken {
                card = card.push(note(
                    "Broken reference: this request is not in the collection.".to_owned(),
                    t.on_raised.status.error,
                ));
            }
            body = body.push(panel(t, card));
        }
        body = body.push(
            row![
                field(
                    t,
                    "Request path in this collection".to_owned(),
                    &dialog.add_request_text,
                    |value| Message::Scenario(ScenarioMsg::AddRequestChanged(value)),
                ),
                cancel(
                    t,
                    t!("scenario.add_request").to_string(),
                    send(ScenarioMsg::StepAdded("request")),
                ),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
        body = body.push(
            row![
                cancel(
                    t,
                    t!("scenario.add_set").to_string(),
                    send(ScenarioMsg::StepAdded("set"))
                ),
                cancel(
                    t,
                    t!("scenario.add_delay").to_string(),
                    send(ScenarioMsg::StepAdded("delay"))
                ),
                cancel(
                    t,
                    t!("scenario.add_assert").to_string(),
                    send(ScenarioMsg::StepAdded("assert"))
                ),
                cancel(
                    t,
                    t!("scenario.add_loop").to_string(),
                    send(ScenarioMsg::StepAdded("loop"))
                ),
                cancel(
                    t,
                    t!("scenario.add_subflow").to_string(),
                    send(ScenarioMsg::StepAdded("scenario"))
                ),
                cancel(
                    t,
                    t!("scenario.add_script").to_string(),
                    send(ScenarioMsg::StepAdded("script"))
                ),
            ]
            .spacing(SPACE_XS),
        );
    }

    if let Some(note_text) = &dialog.note {
        body = body.push(paragraph(t, note_text.clone()));
    }

    // History + comparison of the latest two runs.
    if !dialog.history.is_empty() {
        body = body.push(paragraph(t, t!("scenario.history").to_string()));
        for entry in dialog.history.iter().take(8) {
            body = body.push(paragraph(
                t,
                format!(
                    "{} · {} · {} · {} users · {} requests · {:.2}% errors · p95 {:.0}ms · {:.1} req/s",
                    entry.run_id,
                    entry.scenario,
                    entry.mode.as_str(),
                    entry.users,
                    entry.total_requests,
                    entry.error_rate,
                    entry.p95_ms,
                    entry.throughput_rps,
                ),
            ));
        }
        if dialog.history.len() >= 2 {
            for (metric, older, newer, delta) in
                history_compare(&dialog.history[1], &dialog.history[0])
            {
                body = body.push(paragraph(
                    t,
                    format!("{metric}: {older} -> {newer} ({delta})"),
                ));
            }
        }
    }

    let footer = if dialog.running {
        vec![
            cancel(
                t,
                t!("scenario.stop").to_string(),
                send(ScenarioMsg::StopRequested),
            ),
            cancel(t, "Close".to_owned(), send(ScenarioMsg::Closed)),
        ]
    } else {
        vec![
            cancel(t, "Close".to_owned(), send(ScenarioMsg::Closed)),
            confirm(
                t,
                t!("scenario.run").to_string(),
                dialog
                    .selected
                    .is_some()
                    .then(|| send(ScenarioMsg::RunRequested)),
            ),
        ]
    };
    // A wide card of its own (the shared Dialog row would squeeze it
    // to a third of the window): editor, run panel and charts need
    // the width, clamped by max_width on narrow windows.
    let content = column![
        title(
            t,
            format!("{} — {}", t!("scenario.title"), dialog.collection_name),
        ),
        container(scroll::vertical(t, body.width(Length::Fill)))
            .width(Length::Fill)
            .height(Length::Fixed(BODY_HEIGHT)),
        row![Space::new().width(Length::Fill)]
            .extend(footer)
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD);
    let card = container(content)
        .width(Length::Fill)
        .max_width(DIALOG_WIDTH)
        .padding(Padding {
            top: SPACE_XL,
            right: SPACE_XL,
            bottom: SPACE_XL,
            left: SPACE_XL,
        })
        .style(move |_| panel_style(t));
    crate::ui::widgets::overlay::modal_layer(card, send(ScenarioMsg::Closed), move |card| {
        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill)
            .padding(SPACE_XL)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.scrim)),
                ..Default::default()
            })
            .into()
    })
}
