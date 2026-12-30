//! Clean, calm, beginner-friendly Flow canvas.
//!
//! Each card shows only the human story: number/icon, method, name,
//! URL, and live/final status (`✓ 201 · 142ms`). Clicking any card opens
//! the right-hand Step Inspector (with 1-click Response JSON -> variable
//! extraction). A subtle `+` sits on every connector to insert steps in place.

use std::time::Duration;

use iced::widget::{Space, button, column, container, mouse_area, row, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use nyawit_core::scenario::{DiagnosticSeverity, ScenarioMode, Step};

use crate::i18n::t;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::ScenarioDialogState;
use crate::ui::components::banner::{BannerTone, banner};
use crate::ui::components::button::{
    Size as ButtonSize, Variant, button as text_button, button_with_icon,
};
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, ICON_MD, ICON_SM, LINE_SM, RADIUS_LG, RADIUS_SM, SPACE_LG, SPACE_MD,
    SPACE_XS, TEXT_CAPTION, TEXT_MD, TEXT_SM, Tokens, UI_FONT_MEDIUM, line,
};

use super::{
    SPACE_SM, StepStatus, body, caption, card, card_bordered, clock, human_duration, method_chip,
    mono, muted, picker, pill, quick_chip, section_title, send, soft, step_status,
};

pub(super) fn view<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let mut col = column![].spacing(SPACE_MD);

    // 1. Live Flow progress bar while running.
    if dialog.running
        && dialog.mode == ScenarioMode::Flow
        && let Some(snapshot) = dialog.live.lock().expect("live lock").clone()
    {
        col = col.push(flow_live_strip(dialog, t, &snapshot));
    }

    // 2. In-place Flow result summary banner (keeps user right on their steps!).
    if !dialog.running
        && dialog.mode == ScenarioMode::Flow
        && let Some(report) = &dialog.report
    {
        col = col.push(flow_result_strip(dialog, t, report));
    }

    // 3. Helpful 1-line beginner contextual hint.
    if !dialog.draft.steps.is_empty() && !dialog.running {
        let hint = if dialog.mode == ScenarioMode::Load {
            t!("scenario.load_explain").into_owned()
        } else if dialog.report.is_some() {
            t!("scenario.tip_after_run").into_owned()
        } else {
            t!("scenario.tip_before_run").into_owned()
        };
        col = col.push(caption(t, hint));
    }

    // 4. Interactive variable flow chips (only when at least 2 variables flow).
    let flow_vars = dialog.flow_variables();
    if flow_vars.len() >= 2 {
        let mut chain = row![caption(t, t!("scenario.vars_flow_label").into_owned())]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center);
        for (i, (var, _)) in flow_vars.iter().enumerate() {
            if i > 0 {
                chain = chain.push(text("→").size(TEXT_CAPTION).color(t.text_subtle));
            }
            let active = dialog.highlight_var.as_deref() == Some(var.as_str());
            chain = chain.push(quick_chip(
                t,
                var.clone(),
                active,
                send(ScenarioMsg::HighlightVarToggled(var.clone())),
            ));
        }
        col = col.push(chain.wrap());
    }

    if let Some(note) = &dialog.note {
        col = col.push(banner(t, BannerTone::Info, note.clone(), Vec::new()));
    }

    // 5. Empty steps state (clean, no confusing sample button!).
    if dialog.draft.steps.is_empty() {
        col = col.push(card(
            t,
            column![
                section_title(t, t!("scenario.no_steps_title").into_owned()),
                muted(t, t!("scenario.no_steps_hint").into_owned()),
                button_with_icon(
                    t,
                    icons::plus(),
                    t!("scenario.add_step").into_owned(),
                    Variant::Primary,
                    ButtonSize::Large,
                )
                .on_press(send(ScenarioMsg::PickerToggled(true))),
            ]
            .spacing(SPACE_LG),
            false,
        ));
    }

    // 6. Clean vertical step cards connected by subtle insert-here (+) stems.
    // The picker renders INLINE right at `picker_insert_at` when inserting!
    let mut flow = column![].spacing(0);
    for (index, step) in dialog.draft.steps.iter().enumerate() {
        if index > 0 {
            let prev_status = step_status(dialog, &dialog.draft.steps[index - 1]);
            flow = flow.push(connector_with_insert(t, index, prev_status, step.when.is_some()));
        }
        if dialog.picker_open && dialog.picker_insert_at == Some(index) {
            flow = flow.push(Space::new().height(SPACE_XS));
            flow = flow.push(picker::view(dialog, t));
            flow = flow.push(Space::new().height(SPACE_XS));
        }
        flow = flow.push(step_card(dialog, t, index, step));
    }
    if !dialog.draft.steps.is_empty() {
        col = col.push(flow);
    }

    // 7. Bottom picker (only when adding at end or replacing) or "+ Add request" button.
    let picker_at_bottom = dialog.picker_open
        && dialog
            .picker_insert_at
            .is_none_or(|i| i >= dialog.draft.steps.len());
    if picker_at_bottom {
        col = col.push(Space::new().height(SPACE_XS));
        col = col.push(picker::view(dialog, t));
    } else if !dialog.draft.steps.is_empty() && !dialog.picker_open {
        col = col.push(Space::new().height(SPACE_XS));
        col = col.push(
            button(
                container(
                    row![
                        icons::plus().size(ICON_MD).color(t.accent_text),
                        text(t!("scenario.add_step").into_owned())
                            .size(TEXT_MD)
                            .font(UI_FONT_MEDIUM)
                            .color(t.text),
                    ]
                    .spacing(SPACE_MD)
                    .align_y(Alignment::Center),
                )
                .center_x(Length::Fill),
            )
            .width(Length::Fill)
            .padding(SPACE_MD)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if matches!(status, button::Status::Hovered) {
                        t.accent_soft
                    } else {
                        Color::TRANSPARENT
                    },
                )),
                text_color: t.text,
                border: Border {
                    color: if matches!(status, button::Status::Hovered) {
                        t.accent
                    } else {
                        t.border_strong
                    },
                    width: HAIRLINE,
                    radius: RADIUS_LG.into(),
                },
                ..Default::default()
            })
            .on_press(send(ScenarioMsg::PickerToggled(true))),
        );
    }

    // 8. Live load chart under the steps while a load test runs.
    if dialog.running
        && dialog.mode == ScenarioMode::Load
        && let Some(snapshot) = dialog.live.lock().expect("live lock").clone()
    {
        col = col.push(super::load_result::live_block(dialog, t, &snapshot));
    }

    col.into()
}

fn flow_live_strip<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    snapshot: &nyawit_core::scenario::LiveSnapshot,
) -> Element<'a, Message> {
    let enabled = dialog.draft.steps.iter().filter(|s| s.enabled).count().max(1) as f32;
    let passed: u64 = snapshot.steps.iter().map(|s| s.passed).sum();
    let failed: u64 = snapshot.steps.iter().map(|s| s.failed).sum();
    let done = snapshot
        .steps
        .iter()
        .filter(|s| s.passed + s.failed + s.skipped > 0)
        .count() as f32;
    let frac = (done / enabled).clamp(0.08, 1.0);
    let color = if failed > 0 {
        t.status.error
    } else {
        t.accent
    };
    let bar = container(
        container(Space::new().height(Length::Fixed(5.0)))
            .width(Length::FillPortion((frac * 100.0) as u16))
            .style(move |_| container::Style {
                background: Some(Background::Color(color)),
                border: Border {
                    radius: 3.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
    )
    .width(Length::Fill)
    .height(Length::Fixed(5.0))
    .style(move |_| container::Style {
        background: Some(Background::Color(t.border)),
        border: Border {
            radius: 3.0.into(),
            ..Default::default()
        },
        ..Default::default()
    });
    card_bordered(
        t,
        column![
            row![
                icons::dot(color),
                body(t, t!("scenario.flow_running").into_owned()),
                Space::new().width(Length::Fill),
                mono(t, clock(Duration::from_millis(snapshot.elapsed_ms))),
                pill(format!("✓ {passed}"), soft(t.status.success, 0.14), t.status.success, None),
                if failed > 0 {
                    Element::from(pill(format!("✕ {failed}"), soft(t.status.error, 0.14), t.status.error, None))
                } else {
                    Element::from(Space::new())
                },
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
            bar,
        ]
        .spacing(SPACE_SM),
        soft(color, 0.5),
    )
}

fn flow_result_strip<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    report: &nyawit_core::scenario::ScenarioReport,
) -> Element<'a, Message> {
    let passed: u64 = report.steps.iter().map(|s| s.passed).sum();
    let failed: u64 = report.steps.iter().map(|s| s.failed).sum();
    let skipped: u64 = report.steps.iter().map(|s| s.skipped).sum();
    let dur = human_duration(Duration::from_millis(report.duration_ms));
    let (accent, text_line) = if report.cancelled {
        (t.status.warning, t!("scenario.flow_result_stopped", duration = dur).into_owned())
    } else if report.passed {
        (
            t.status.success,
            t!("scenario.flow_result_passed", passed = passed, duration = dur).into_owned(),
        )
    } else {
        (
            t.status.error,
            t!(
                "scenario.flow_result_failed",
                failed = failed,
                passed = passed,
                duration = dur
            )
            .into_owned(),
        )
    };
    let mut r = row![
        icons::dot(accent),
        text(text_line).size(TEXT_SM).font(UI_FONT_MEDIUM).color(accent),
        Space::new().width(Length::Fill),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    if skipped > 0 {
        r = r.push(caption(t, format!("{skipped} dilewati")));
    }
    if dialog.result_stale {
        r = r.push(pill(
            t!("scenario.stale_short").into_owned(),
            soft(t.status.warning, 0.16),
            t.status.warning,
            None,
        ));
    }
    r = r.push(
        text_button(
            t,
            t!("scenario.result_dismiss").into_owned(),
            Variant::Ghost,
            ButtonSize::Compact,
        )
        .on_press(send(ScenarioMsg::ResultDismissed)),
    );
    container(r)
        .width(Length::Fill)
        .padding([SPACE_SM, SPACE_MD])
        .style(move |_| container::Style {
            background: Some(Background::Color(soft(accent, 0.1))),
            border: Border {
                color: soft(accent, 0.4),
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        })
        .into()
}

fn connector_with_insert<'a>(
    t: &'static Tokens,
    insert_at: usize,
    prev_status: Option<StepStatus>,
    conditional: bool,
) -> Element<'a, Message> {
    let color = match prev_status {
        Some(StepStatus::Passed) => t.status.success,
        Some(StepStatus::Failed) => t.status.error,
        _ if conditional => t.status.warning,
        _ => t.border_strong,
    };
    let bar = || {
        container(Space::new().width(Length::Fixed(2.0)).height(Length::Fixed(8.0)))
            .style(move |_| container::Style {
                background: Some(Background::Color(soft(color, 0.65))),
                ..Default::default()
            })
    };
    let insert_btn = button(
        container(
            text("+")
                .size(13.0)
                .font(UI_FONT_MEDIUM)
                .color(t.text_muted),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fill),
    )
    .width(Length::Fixed(20.0))
    .height(Length::Fixed(20.0))
    .padding(0)
    .style(move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hovered {
                t.accent_soft
            } else {
                t.canvas
            })),
            text_color: if hovered { t.accent_text } else { t.text_muted },
            border: Border {
                color: if hovered { t.accent } else { t.border_strong },
                width: HAIRLINE,
                radius: 10.0.into(),
            },
            ..Default::default()
        }
    })
    .on_press(send(ScenarioMsg::PickerInsertAt(insert_at)));

    let stem = column![bar(), insert_btn, bar()].align_x(Alignment::Center).spacing(0);
    let mut r = row![container(stem).width(Length::Fixed(30.0)).align_x(Alignment::Center)]
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: SPACE_LG,
        })
        .spacing(SPACE_SM)
        .align_y(Alignment::Center);
    if conditional {
        r = r.push(
            text(t!("scenario.connector_if").into_owned())
                .size(TEXT_CAPTION)
                .color(t.status.warning),
        );
    }
    r.into()
}

fn step_badge<'a>(
    t: &'static Tokens,
    index: usize,
    kind: &str,
    status: Option<StepStatus>,
) -> Element<'a, Message> {
    let bg = match status {
        Some(StepStatus::Failed) => t.status.error,
        Some(StepStatus::Passed) => t.status.success,
        Some(StepStatus::Skipped) => soft(t.text_muted, 0.2),
        None => match kind {
            "request" => t.accent_soft,
            "set" => soft(t.accent, 0.14),
            "delay" => soft(t.status.warning, 0.14),
            "assert" => soft(t.status.success, 0.14),
            "loop" => soft(t.methods.put, 0.14),
            "scenario" => soft(t.methods.post, 0.14),
            "script" => soft(t.methods.patch, 0.14),
            _ => t.canvas,
        },
    };
    let fg = if matches!(status, Some(StepStatus::Failed | StepStatus::Passed)) {
        t.on_accent
    } else {
        t.text
    };
    let glyph: Element<'a, Message> = match status {
        Some(StepStatus::Passed) => icons::check().size(ICON_SM).color(fg).into(),
        Some(StepStatus::Failed) => icons::close().size(ICON_SM).color(fg).into(),
        _ => match kind {
            "set" => icons::braces().size(ICON_SM).color(t.accent_text).into(),
            "delay" => icons::hourglass().size(ICON_SM).color(t.status.warning).into(),
            "assert" => icons::check().size(ICON_SM).color(t.status.success).into(),
            "loop" => icons::refresh().size(ICON_SM).color(t.methods.put).into(),
            "scenario" => icons::git_branch().size(ICON_SM).color(t.methods.post).into(),
            "script" => icons::code().size(ICON_SM).color(t.methods.patch).into(),
            _ => text(format!("{}", index + 1))
                .size(TEXT_SM)
                .font(UI_FONT_MEDIUM)
                .color(fg)
                .into(),
        },
    };
    container(glyph)
        .width(Length::Fixed(30.0))
        .height(Length::Fixed(30.0))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                radius: 15.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

/// Calm, clean step card — click anywhere to open the right Step Inspector.
fn step_card<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    index: usize,
    step: &'a Step,
) -> Element<'a, Message> {
    let selected = dialog.inspector_open && dialog.selected_step == Some(index);
    let status = step_status(dialog, step);
    let issues = dialog.step_issues(index);
    let kind = step.kind();
    let badge = step_badge(t, index, kind, status);

    let var_highlighted = dialog.highlight_var.as_deref().is_some_and(|hv| {
        step.set.contains_key(hv)
            || step.extract.iter().any(|e| e.var == hv)
            || step
                .when
                .as_deref()
                .is_some_and(|w| w.contains(&format!("{{{{{hv}}}}}")))
    });

    let choice = step.request.as_ref().and_then(|req| {
        dialog.request_choices.iter().find(|c| &c.path == req)
    });

    let mut sub = row![].spacing(SPACE_SM).align_y(Alignment::Center);
    if let Some(choice) = choice {
        sub = sub.push(method_chip(t, &choice.method));
        sub = sub.push(
            container(
                text(choice.url.clone())
                    .size(TEXT_CAPTION)
                    .font(crate::ui::theme::MONO)
                    .color(t.text_muted)
                    .wrapping(iced::widget::text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        );
    } else if let Some(req) = &step.request {
        sub = sub.push(
            container(
                text(req.clone())
                    .size(TEXT_CAPTION)
                    .font(crate::ui::theme::MONO)
                    .color(t.text_muted)
                    .wrapping(iced::widget::text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        );
        sub = sub.push(
            button(
                text(t!("scenario.broken_reference").into_owned())
                    .size(TEXT_CAPTION)
                    .font(UI_FONT_MEDIUM)
                    .color(t.status.error),
            )
            .padding([2.0, SPACE_SM])
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if matches!(status, button::Status::Hovered) {
                        soft(t.status.error, 0.24)
                    } else {
                        soft(t.status.error, 0.14)
                    },
                )),
                text_color: t.status.error,
                border: Border {
                    color: soft(t.status.error, 0.4),
                    width: HAIRLINE,
                    radius: RADIUS_LG.into(),
                },
                ..Default::default()
            })
            .on_press(send(ScenarioMsg::PickerReplaceStep(index))),
        );
        sub = sub.push(quick_chip(
            t,
            t!("scenario.fix_request").into_owned(),
            false,
            send(ScenarioMsg::PickerReplaceStep(index)),
        ));
    } else {
        let desc = match kind {
            "set" if step.set.contains_key("email") && step.set.contains_key("password") => {
                t!("scenario.note_unique_email").into_owned()
            }
            "delay" => step
                .delay
                .map_or_else(String::new, |d| human_duration(d.max)),
            _ => t!(&format!("scenario.step_kind_{kind}")).into_owned(),
        };
        sub = sub.push(caption(t, desc));
    }
    if !step.enabled {
        sub = sub.push(caption(t, t!("scenario.step_disabled").into_owned()));
    }

    // Concise right-hand status (e.g. `✓ 201 · 142ms` or `ambil: token`).
    let mut right_col = column![].spacing(2).align_x(Alignment::End);
    if let Some(result) = dialog.last_step_result(step) {
        let color = match result.status.as_str() {
            "passed" => t.status.success,
            "failed" => t.status.error,
            _ => t.text_muted,
        };
        let label = match result.http_status {
            Some(code) => format!("{code} · {} ms", result.duration_ms),
            None => format!("{} ms", result.duration_ms),
        };
        right_col = right_col.push(
            text(label)
                .size(TEXT_CAPTION)
                .font(UI_FONT_MEDIUM)
                .color(color),
        );
    } else if !step.extract.is_empty() {
        let vars: Vec<&str> = step.extract.iter().map(|e| e.var.as_str()).collect();
        right_col = right_col.push(pill(
            t!("scenario.note_takes", vars = vars.join(", ")).into_owned(),
            soft(t.status.success, 0.12),
            t.status.success,
            None,
        ));
    }

    let warning_diag = dialog.diagnostics.iter().find(|d| {
        d.step_index == Some(index) && d.severity == DiagnosticSeverity::Warning
    });

    let mut main = column![
        container(
            text(step.label())
                .size(TEXT_MD)
                .font(UI_FONT_MEDIUM)
                .color(if step.enabled { t.text } else { t.text_muted })
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
        container(sub).width(Length::Fill).clip(true),
    ]
    .spacing(3)
    .width(Length::Fill);

    if let Some(diag) = warning_diag {
        main = main.push(
            text(diag.message.clone())
                .size(TEXT_CAPTION)
                .color(t.status.warning),
        );
    }

    // Inline friendly error explanation on failed step cards.
    if status == Some(StepStatus::Failed)
        && let Some(result) = dialog.last_step_result(step)
        && result.status == "failed"
    {
        let hint = friendly_error_hint(result.http_status, result.error.as_deref());
        main = main.push(
            container(
                text(hint)
                    .size(TEXT_CAPTION)
                    .line_height(line(LINE_SM))
                    .color(t.status.error),
            )
            .width(Length::Fill)
            .padding([SPACE_XS, SPACE_SM])
            .style(move |_| container::Style {
                background: Some(Background::Color(soft(t.status.error, 0.08))),
                border: Border {
                    color: soft(t.status.error, 0.3),
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            }),
        );
    }

    let border_color = if status == Some(StepStatus::Failed) || !issues.is_empty() {
        t.status.error
    } else if selected || var_highlighted {
        t.accent
    } else if status == Some(StepStatus::Passed) {
        soft(t.status.success, 0.5)
    } else {
        t.border
    };
    let bg = if selected {
        soft(t.accent, 0.07)
    } else if !step.enabled {
        t.canvas
    } else {
        t.surface
    };

    mouse_area(
        container(
            row![badge, container(main).width(Length::Fill).clip(true), right_col]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([SPACE_MD, SPACE_LG])
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            text_color: Some(t.text),
            border: Border {
                color: border_color,
                width: HAIRLINE,
                radius: RADIUS_LG.into(),
            },
            ..Default::default()
        }),
    )
    .on_press(send(ScenarioMsg::StepSelected(index)))
    .into()
}

fn friendly_error_hint(http_status: Option<u16>, error: Option<&str>) -> String {
    match http_status {
        Some(401) => t!("scenario.hint_http_401").into_owned(),
        Some(403) => t!("scenario.hint_http_403").into_owned(),
        Some(404) => t!("scenario.hint_http_404").into_owned(),
        Some(500..=599) => t!(
            "scenario.hint_http_5xx",
            code = http_status.unwrap_or(500)
        )
        .into_owned(),
        Some(code) => match error {
            Some(err) => format!("HTTP {code} · {err}"),
            None => format!("HTTP {code}"),
        },
        None => error.unwrap_or("Error").to_owned(),
    }
}
