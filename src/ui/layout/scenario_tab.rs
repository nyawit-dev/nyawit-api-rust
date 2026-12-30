//! The scenario tester as a full tab in the main area (the redesign):
//! the collection tree stays visible on the left, the step cards sit
//! in the middle, and the run panel (320 px) sits on the right.
//!
//! One scenario, two modes: the same steps run as Flow Simulation
//! (prove the flow with one user) or Performance (many users, a load
//! shape, a verdict). Every label is human language first; technical
//! terms ride along as small captions. Edits autosave — there is no
//! Save button — and destructive or big actions confirm first.

use std::time::Duration;

use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::widget::{
    Space, button, column, container, mouse_area, row, slider, text, text_input, toggler,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Point, Rectangle};

use nyawit_core::scenario::{
    LoadPreset, ScenarioMode, ScenarioReport, SeriesPoint, Step, history_compare, parse_duration,
};

use crate::app::AppState;
use crate::i18n::t;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::{ScenarioDialogState, ScenarioReportKind};
use crate::ui::components::banner::{BannerTone, banner};
use crate::ui::components::button::{
    Size as ButtonSize, Variant, button as text_button, button_with_icon,
};
use crate::ui::components::field;
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::menu::panel_style;
use crate::ui::components::{hairline, scroll, tooltip::tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, ICON_MD, LINE_LG, LINE_MD, LINE_SM, MONO, RADIUS_LG, RADIUS_SM, RADIUS_XS, SPACE_2XL,
    SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_CAPTION, TEXT_LG, TEXT_MD, TEXT_SM, TEXT_XL,
    Tokens, UI_FONT_MEDIUM, line,
};

/// The run panel's fixed width, per the redesign mockup.
const PANEL_WIDTH: f32 = 320.0;
/// Below this window width the run panel stacks under the steps.
const STACK_BELOW: f32 = 1150.0;
/// The combined result chart's height.
const CHART_HEIGHT: f32 = 220.0;

fn send(msg: ScenarioMsg) -> Message {
    Message::Scenario(msg)
}

// ── Text helpers ─────────────────────────────────────────────────────────────

fn heading<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_XL)
        .line_height(line(LINE_LG))
        .font(UI_FONT_MEDIUM)
        .color(t.text)
        .into()
}

fn section_title<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_LG)
        .line_height(line(LINE_LG))
        .font(UI_FONT_MEDIUM)
        .color(t.text)
        .into()
}

fn body<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_MD)
        .line_height(line(LINE_MD))
        .color(t.text)
        .into()
}

fn muted<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_MD)
        .line_height(line(LINE_MD))
        .color(t.text_muted)
        .into()
}

fn caption<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_CAPTION)
        .line_height(line(LINE_SM))
        .color(t.text_muted)
        .into()
}

fn mono<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_SM)
        .line_height(line(LINE_SM))
        .font(MONO)
        .color(t.text_muted)
        .into()
}

/// A bordered surface card, the step/panel shell of the mockup.
fn card<'a>(
    t: &'static Tokens,
    content: impl Into<Element<'a, Message>>,
    accent_border: bool,
) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .padding(SPACE_XL)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            text_color: Some(t.text),
            border: Border {
                color: if accent_border { t.accent } else { t.border },
                width: HAIRLINE,
                radius: RADIUS_LG.into(),
            },
            ..Default::default()
        })
        .into()
}

/// The HTTP method chip of a step card / picker row.
fn method_chip<'a>(t: &'static Tokens, method: &str) -> Element<'a, Message> {
    let color = t.methods.for_method(method);
    container(
        text(method.to_owned())
            .size(TEXT_CAPTION)
            .font(UI_FONT_MEDIUM)
            .color(t.on_accent),
    )
    .padding(Padding {
        top: 1.0,
        right: SPACE_MD,
        bottom: 1.0,
        left: SPACE_MD,
    })
    .style(move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            radius: (RADIUS_LG).into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

/// Thousands grouped the way the active language writes them.
fn grouped(value: u64) -> String {
    let separator = if crate::i18n::locale() == "id" {
        '.'
    } else {
        ','
    };
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(ch);
    }
    out
}

/// A percentage with the active language's decimal mark.
fn percent(value: f64) -> String {
    let text = format!("{value:.1}%");
    if crate::i18n::locale() == "id" {
        text.replace('.', ",")
    } else {
        text
    }
}

/// "30 detik" / "2 menit" / "1 jam 5 menit", through the catalog.
fn human_duration(duration: Duration) -> String {
    if duration < Duration::from_secs(1) {
        return t!("scenario.milliseconds", count = duration.as_millis()).into_owned();
    }
    let secs = duration.as_secs();
    if secs < 60 {
        return t!("scenario.seconds", count = secs).into_owned();
    }
    if secs < 3600 {
        let minutes = secs / 60;
        let rest = secs % 60;
        if rest == 0 {
            return t!("scenario.minutes", count = minutes).into_owned();
        }
        return format!(
            "{} {}",
            t!("scenario.minutes", count = minutes),
            t!("scenario.seconds", count = rest)
        );
    }
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    if minutes == 0 {
        return t!("scenario.hours", count = hours).into_owned();
    }
    format!(
        "{} {}",
        t!("scenario.hours", count = hours),
        t!("scenario.minutes", count = minutes)
    )
}

/// Clock-style "2:00" for chart axes and elapsed time.
fn clock(duration: Duration) -> String {
    let secs = duration.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

// ── The tab ──────────────────────────────────────────────────────────────────

pub(super) fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let Some(dialog) = &state.scenario_dialog else {
        return Space::new().into();
    };
    let narrow = state
        .chrome
        .window
        .is_some_and(|window| window.width < STACK_BELOW);
    let content: Element<'a, Message> = if dialog.history_open {
        history_view(dialog, t)
    } else if dialog.selected.is_none() {
        empty_state(dialog, t)
    } else if dialog.report.is_some() && !dialog.running {
        result_view(dialog, t)
    } else {
        editor_view(dialog, t, narrow)
    };
    let page = column![header(dialog, t), hairline(t), content]
        .spacing(0)
        .height(Length::Fill);
    // Confirmations float over the tab; the tab itself is not a modal.
    let overlay = if dialog.delete_confirm_open {
        Some(delete_confirm(dialog, t))
    } else if dialog.load_confirm_open {
        Some(load_confirm(dialog, t))
    } else if dialog.example_preview.is_some() {
        Some(example_preview(dialog, t))
    } else {
        None
    };
    match overlay {
        Some(overlay) => iced::widget::stack![page, overlay].into(),
        None => page.into(),
    }
}

/// Title (renamable in place), autosave + target subtitle, the mode
/// segmented control and the always-visible Run/Stop button.
fn header<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let title: Element<'a, Message> = if dialog.selected.is_some() {
        text_input(&t!("scenario.name_placeholder"), &dialog.rename_text)
            .on_input(|value| send(ScenarioMsg::RenameChanged(value)))
            .on_submit(send(ScenarioMsg::Renamed))
            .width(Length::Fixed(340.0))
            .size(TEXT_XL)
            .padding([SPACE_XS, SPACE_MD])
            .style(move |_, status| field::field(t, status))
            .into()
    } else {
        heading(t, t!("scenario.title").into_owned())
    };
    let autosave = dialog
        .autosave_note
        .clone()
        .unwrap_or_else(|| t!("scenario.autosaved").into_owned());
    let subtitle = if dialog.target_label.is_empty() {
        autosave
    } else {
        format!("{autosave} · {}", dialog.target_label)
    };
    let left = if dialog.selected.is_none() {
        column![title, muted(t, t!("scenario.subtitle").into_owned())].spacing(SPACE_XS)
    } else {
        column![title, caption(t, subtitle)].spacing(SPACE_XS)
    };
    let run = if dialog.running {
        text_button(
            t,
            t!("scenario.stop").into_owned(),
            Variant::Danger,
            ButtonSize::Large,
        )
        .on_press(send(ScenarioMsg::StopRequested))
    } else {
        let can_run = dialog.selected.is_some() && !dialog.draft.steps.is_empty();
        button_with_icon(
            t,
            icons::play(),
            t!("scenario.run").into_owned(),
            Variant::Primary,
            ButtonSize::Large,
        )
        .on_press_maybe(can_run.then(|| send(ScenarioMsg::RunRequested)))
    };
    let mut top = row![left, Space::new().width(Length::Fill)]
        .spacing(SPACE_LG)
        .align_y(Alignment::Center);
    if dialog.selected.is_some() {
        top = top.push(segmented(dialog, t));
        top = top.push(run);
    }
    top = top.push(tooltip(
        t,
        icon_button(t, icons::close(), IconSize::Small).on_press(send(ScenarioMsg::Closed)),
        t!("scenario.close_tab").into_owned(),
        None,
    ));
    let mut head = column![top].spacing(SPACE_MD);
    if dialog.selected.is_some() || !dialog.scenarios.is_empty() {
        head = head.push(scenario_bar(dialog, t));
    }
    if dialog.export_menu_open {
        head = head.push(export_menu(dialog, t));
    }
    container(head)
        .width(Length::Fill)
        .padding(Padding {
            top: SPACE_XL,
            right: SPACE_2XL,
            bottom: SPACE_LG,
            left: SPACE_2XL,
        })
        .into()
}

/// [Simulasi Flow | Performa]: the same steps, only the panel changes.
fn segmented<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let segment = |label: String, mode: ScenarioMode| {
        let active = dialog.mode == mode;
        button(
            container(
                text(label)
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(if active { t.on_accent } else { t.text_muted }),
            )
            .center_x(Length::Fill),
        )
        .width(Length::Fixed(150.0))
        .padding([SPACE_MD, SPACE_LG])
        .style(move |_, status| {
            let hovered = matches!(status, button::Status::Hovered);
            button::Style {
                background: Some(Background::Color(if active {
                    t.accent_fill
                } else if hovered {
                    t.hover
                } else {
                    Color::TRANSPARENT
                })),
                text_color: if active { t.on_accent } else { t.text_muted },
                border: Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .on_press(send(ScenarioMsg::ModeSelected(mode)))
    };
    container(
        row![
            segment(t!("scenario.flow").into_owned(), ScenarioMode::Flow),
            segment(t!("scenario.load_short").into_owned(), ScenarioMode::Load),
        ]
        .spacing(SPACE_XS),
    )
    .padding(SPACE_XS)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.surface)),
        border: Border {
            color: t.border,
            width: HAIRLINE,
            radius: RADIUS_LG.into(),
        },
        ..Default::default()
    })
    .into()
}

/// Scenario chips plus the quiet actions (history, export, duplicate,
/// migrate, delete) that used to be permanent dialog buttons.
fn scenario_bar<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let mut chips = row![].spacing(SPACE_XS).align_y(Alignment::Center);
    for file in &dialog.scenarios {
        let selected = dialog.selected.as_deref() == Some(file.stem.as_str());
        chips = chips.push(
            button(
                text(file.name.clone())
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(if selected { t.text } else { t.text_muted }),
            )
            .padding([SPACE_XS + 2.0, SPACE_LG])
            .style(move |_, status| {
                let hovered = matches!(status, button::Status::Hovered);
                button::Style {
                    background: Some(Background::Color(if selected {
                        t.accent_soft
                    } else if hovered {
                        t.hover
                    } else {
                        Color::TRANSPARENT
                    })),
                    text_color: t.text,
                    border: Border {
                        radius: RADIUS_SM.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            })
            .on_press(send(ScenarioMsg::Selected(file.stem.clone()))),
        );
    }
    chips = chips.push(tooltip(
        t,
        icon_button(t, icons::plus(), IconSize::Small).on_press(send(ScenarioMsg::EmptyCreated)),
        t!("scenario.empty_button").into_owned(),
        None,
    ));
    let action = |icon: icons::Icon, label: String, msg: ScenarioMsg, enabled: bool| {
        tooltip(
            t,
            icon_button(t, icon, IconSize::Small).on_press_maybe(enabled.then(|| send(msg))),
            label,
            None,
        )
    };
    let has_scenario = dialog.selected.is_some();
    row![
        chips,
        Space::new().width(Length::Fill),
        action(
            icons::history(),
            t!("scenario.history").into_owned(),
            ScenarioMsg::HistoryToggled,
            true,
        ),
        action(
            icons::export(),
            t!("scenario.export").into_owned(),
            ScenarioMsg::ExportMenuToggled,
            dialog.report.is_some(),
        ),
        action(
            icons::copy(),
            t!("scenario.duplicate").into_owned(),
            ScenarioMsg::Duplicated,
            has_scenario,
        ),
        action(
            icons::refresh(),
            t!("scenario.migrate_chain").into_owned(),
            ScenarioMsg::MigrateChain,
            true,
        ),
        action(
            icons::trash(),
            t!("scenario.delete").into_owned(),
            ScenarioMsg::DeleteRequested,
            has_scenario,
        ),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center)
    .into()
}

/// One export menu instead of three rival buttons; each entry says
/// who it is for.
fn export_menu<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let entry = |label: String, hint: String, kind: ScenarioReportKind| {
        button(column![body(t, label), caption(t, hint),].spacing(2))
            .width(Length::Fill)
            .padding([SPACE_MD, SPACE_LG])
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if matches!(status, button::Status::Hovered) {
                        t.hover
                    } else {
                        Color::TRANSPARENT
                    },
                )),
                text_color: t.text,
                border: Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .on_press(send(ScenarioMsg::ExportReport(kind)))
    };
    let mut menu = column![caption(t, t!("scenario.export_title").into_owned())].spacing(SPACE_XS);
    if dialog.report.is_none() {
        menu = menu.push(muted(t, t!("scenario.export_needs_run").into_owned()));
    } else {
        menu = menu
            .push(entry(
                t!("scenario.export_html").into_owned(),
                t!("scenario.export_html_hint").into_owned(),
                ScenarioReportKind::Html,
            ))
            .push(entry(
                t!("scenario.export_json").into_owned(),
                t!("scenario.export_json_hint").into_owned(),
                ScenarioReportKind::Json,
            ))
            .push(entry(
                t!("scenario.export_junit").into_owned(),
                t!("scenario.export_junit_hint").into_owned(),
                ScenarioReportKind::Junit,
            ));
    }
    container(menu)
        .width(Length::Fixed(360.0))
        .padding(SPACE_LG)
        .style(move |_| panel_style(t))
        .into()
}

// ── Empty state (mockup 01) ──────────────────────────────────────────────────

/// No scenario yet: two clear doors — a matched example shown for
/// approval, or an empty scenario composed by hand — and how it works.
fn empty_state<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let has_requests = !dialog.request_choices.is_empty() || !dialog.request_paths.is_empty();
    let mut intro = column![
        section_title(t, t!("scenario.empty_title").into_owned()),
        muted(t, t!("scenario.empty_hint").into_owned()),
    ]
    .spacing(SPACE_MD)
    .align_x(Alignment::Center);
    if has_requests {
        intro = intro.push(
            row![
                button_with_icon(
                    t,
                    icons::play(),
                    t!("scenario.example_button").into_owned(),
                    Variant::Primary,
                    ButtonSize::Large,
                )
                .on_press(send(ScenarioMsg::ExampleRequested)),
                text_button(
                    t,
                    t!("scenario.empty_button").into_owned(),
                    Variant::Secondary,
                    ButtonSize::Large,
                )
                .on_press(send(ScenarioMsg::EmptyCreated)),
            ]
            .spacing(SPACE_LG),
        );
    } else {
        intro = intro.push(muted(t, t!("scenario.no_requests").into_owned()));
    }
    let how = |number: &str, title: String, hint: String| {
        card(
            t,
            column![body(t, format!("{number} · {title}")), caption(t, hint),].spacing(SPACE_MD),
            false,
        )
    };
    let page = column![
        card(
            t,
            container(intro).center_x(Length::Fill).padding(SPACE_2XL),
            false,
        ),
        section_title(t, t!("scenario.how_title").into_owned()),
        row![
            container(how(
                "1",
                t!("scenario.how_steps").into_owned(),
                t!("scenario.how_steps_hint").into_owned(),
            ))
            .width(Length::FillPortion(1)),
            container(how(
                "2",
                t!("scenario.how_run").into_owned(),
                t!("scenario.how_run_hint").into_owned(),
            ))
            .width(Length::FillPortion(1)),
            container(how(
                "3",
                t!("scenario.how_load").into_owned(),
                t!("scenario.how_load_hint").into_owned(),
            ))
            .width(Length::FillPortion(1)),
        ]
        .spacing(SPACE_LG),
    ]
    .spacing(SPACE_2XL);
    scroll::vertical(t, container(page).padding(SPACE_2XL).width(Length::Fill))
        .height(Length::Fill)
        .into()
}

// ── Editor: steps in the middle, run panel on the right ─────────────────────

fn editor_view<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    narrow: bool,
) -> Element<'a, Message> {
    let steps = steps_column(dialog, t);
    let panel = run_panel(dialog, t);
    if narrow {
        return scroll::vertical(
            t,
            column![steps, panel]
                .spacing(SPACE_XL)
                .padding(SPACE_2XL)
                .width(Length::Fill),
        )
        .height(Length::Fill)
        .into();
    }
    row![
        container(scroll::vertical(t, steps).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill),
        container(scroll::vertical(t, panel).height(Length::Fill))
            .width(Length::Fixed(PANEL_WIDTH))
            .height(Length::Fill),
    ]
    .spacing(SPACE_XL)
    .padding(Padding {
        top: SPACE_XL,
        right: SPACE_2XL,
        bottom: SPACE_2XL,
        left: SPACE_2XL,
    })
    .height(Length::Fill)
    .into()
}

fn steps_column<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let explainer = match dialog.mode {
        ScenarioMode::Flow => t!("scenario.flow_explain").into_owned(),
        ScenarioMode::Load => t!("scenario.load_explain").into_owned(),
    };
    let mut column = column![muted(t, explainer)].spacing(SPACE_LG);
    if let Some(note) = &dialog.note {
        column = column.push(banner(t, BannerTone::Info, note.clone(), Vec::new()));
    }
    if dialog.draft.steps.is_empty() {
        column = column.push(card(
            t,
            column![
                section_title(t, t!("scenario.no_steps_title").into_owned()),
                muted(t, t!("scenario.no_steps_hint").into_owned()),
                row![
                    button_with_icon(
                        t,
                        icons::plus(),
                        t!("scenario.add_step").into_owned(),
                        Variant::Primary,
                        ButtonSize::Large,
                    )
                    .on_press(send(ScenarioMsg::PickerToggled(true))),
                    text_button(
                        t,
                        t!("scenario.example_button").into_owned(),
                        Variant::Secondary,
                        ButtonSize::Large,
                    )
                    .on_press(send(ScenarioMsg::ExampleRequested)),
                ]
                .spacing(SPACE_LG),
            ]
            .spacing(SPACE_LG),
            false,
        ));
    }
    for (index, step) in dialog.draft.steps.iter().enumerate() {
        column = column.push(step_card(dialog, t, index, step));
        if dialog.detail_step == Some(index) {
            column = column.push(step_detail(dialog, t, index, step));
        }
    }
    if dialog.picker_open {
        column = column.push(picker(dialog, t));
    } else if !dialog.draft.steps.is_empty() {
        column = column.push(
            button(
                container(
                    row![
                        icons::plus().size(ICON_MD).color(t.text_muted),
                        text(t!("scenario.add_step").into_owned())
                            .size(TEXT_MD)
                            .font(UI_FONT_MEDIUM)
                            .color(t.text_muted),
                    ]
                    .spacing(SPACE_MD)
                    .align_y(Alignment::Center),
                )
                .center_x(Length::Fill),
            )
            .width(Length::Fill)
            .padding(SPACE_LG)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if matches!(status, button::Status::Hovered) {
                        t.hover
                    } else {
                        Color::TRANSPARENT
                    },
                )),
                text_color: t.text_muted,
                border: Border {
                    color: t.border,
                    width: HAIRLINE,
                    radius: RADIUS_LG.into(),
                },
                ..Default::default()
            })
            .on_press(send(ScenarioMsg::PickerToggled(true))),
        );
    }
    // A load run's live chart sits under the steps it is hammering.
    if dialog.running
        && dialog.mode == ScenarioMode::Load
        && let Some(snapshot) = dialog.live.lock().expect("live lock").clone()
    {
        column = column.push(live_block(t, &snapshot));
    }
    column.into()
}

/// What a step takes from earlier steps and gives to later ones, in
/// words: "ambil: token" / "pakai: token, `jadwal_id`".
fn step_notes(dialog: &ScenarioDialogState, index: usize, step: &Step) -> Vec<String> {
    let mut notes = Vec::new();
    if !step.set.is_empty() {
        let keys: Vec<&str> = step.set.keys().map(String::as_str).collect();
        if keys.contains(&"email") {
            notes.push(t!("scenario.note_unique_email").into_owned());
        } else {
            notes.push(t!("scenario.note_sets", vars = keys.join(", ")).into_owned());
        }
    }
    if !step.extract.is_empty() {
        let vars: Vec<&str> = step.extract.iter().map(|e| e.var.as_str()).collect();
        notes.push(t!("scenario.note_takes", vars = vars.join(", ")).into_owned());
    }
    // Variables this step reads that an earlier step produced.
    let produced: Vec<&str> = dialog.draft.steps[..index]
        .iter()
        .flat_map(|earlier| {
            earlier
                .extract
                .iter()
                .map(|e| e.var.as_str())
                .chain(earlier.set.keys().map(String::as_str))
        })
        .collect();
    let mut haystacks: Vec<String> = step
        .set
        .values()
        .map(std::string::ToString::to_string)
        .collect();
    if let Some(when) = &step.when {
        haystacks.push(when.clone());
    }
    for assert in &step.assert {
        haystacks.push(assert.expression.clone());
    }
    if let Some(request) = &step.request
        && let Some(choice) = dialog
            .request_choices
            .iter()
            .find(|choice| choice.path == *request)
    {
        haystacks.push(choice.url.clone());
    }
    let used: Vec<&str> = produced
        .into_iter()
        .filter(|var| {
            haystacks
                .iter()
                .any(|text| text.contains(&format!("{{{{{var}}}}}")))
        })
        .collect();
    if !used.is_empty() {
        notes.push(t!("scenario.note_uses", vars = used.join(", ")).into_owned());
    }
    notes
}

/// The step's outcome in the live/final summaries, matched by label.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StepStatus {
    Passed,
    Failed,
    Skipped,
}

fn step_status(dialog: &ScenarioDialogState, step: &Step) -> Option<StepStatus> {
    let label = step.label();
    let summary = if dialog.running {
        dialog
            .live
            .lock()
            .expect("live lock")
            .as_ref()
            .and_then(|snapshot| {
                snapshot
                    .steps
                    .iter()
                    .find(|summary| summary.step == label)
                    .map(|summary| (summary.passed, summary.failed, summary.skipped))
            })
    } else {
        dialog.report.as_ref().and_then(|report| {
            report
                .steps
                .iter()
                .find(|summary| summary.step == label)
                .map(|summary| (summary.passed, summary.failed, summary.skipped))
        })
    }?;
    let (passed, failed, skipped) = summary;
    if failed > 0 {
        Some(StepStatus::Failed)
    } else if passed > 0 {
        Some(StepStatus::Passed)
    } else if skipped > 0 {
        Some(StepStatus::Skipped)
    } else {
        None
    }
}

/// One step as a business-story card: number, name, method chip,
/// path, take/use notes, status, and the ⋯ detail toggle.
fn step_card<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    index: usize,
    step: &'a Step,
) -> Element<'a, Message> {
    let selected = dialog.selected_step == Some(index);
    let status = step_status(dialog, step);
    let number_color = match status {
        Some(StepStatus::Failed) => t.status.error,
        Some(StepStatus::Passed) => t.status.success,
        _ => t.accent_soft,
    };
    let number = container(
        text(format!("{}", index + 1))
            .size(TEXT_MD)
            .font(UI_FONT_MEDIUM)
            .color(if status.is_some() && status != Some(StepStatus::Skipped) {
                t.on_accent
            } else {
                t.text
            }),
    )
    .width(Length::Fixed(32.0))
    .height(Length::Fixed(32.0))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(number_color)),
        border: Border {
            radius: 16.0.into(),
            ..Default::default()
        },
        ..Default::default()
    });
    let choice = step.request.as_ref().and_then(|request| {
        dialog
            .request_choices
            .iter()
            .find(|choice| &choice.path == request)
    });
    let mut meta = row![].spacing(SPACE_MD).align_y(Alignment::Center);
    if let Some(choice) = choice {
        meta = meta.push(method_chip(t, &choice.method));
        meta = meta.push(mono(t, choice.url.clone()));
    } else if let Some(request) = &step.request {
        meta = meta.push(mono(t, request.clone()));
        meta = meta.push(caption(t, t!("scenario.broken_reference").into_owned()));
    } else {
        meta = meta.push(caption(
            t,
            t!(&format!("scenario.step_kind_{}", step.kind())).into_owned(),
        ));
    }
    if !step.enabled {
        meta = meta.push(caption(t, t!("scenario.step_disabled").into_owned()));
    }
    let name_color = if step.enabled { t.text } else { t.text_muted };
    let mut main = column![
        text(step.label())
            .size(TEXT_MD)
            .font(UI_FONT_MEDIUM)
            .color(name_color),
        meta,
    ]
    .spacing(SPACE_XS)
    .width(Length::Fill);
    // A failed step explains itself in place.
    if status == Some(StepStatus::Failed)
        && let Some(report) = &dialog.report
        && let Some(result) = report
            .results
            .iter()
            .find(|result| result.step == step.label() && result.status == "failed")
    {
        let mut why = String::new();
        if let Some(code) = result.http_status {
            why.push_str(&format!("HTTP {code}"));
        }
        if let Some(error) = &result.error {
            if !why.is_empty() {
                why.push_str(" · ");
            }
            why.push_str(error);
        }
        if !result.url.is_empty() {
            if !why.is_empty() {
                why.push_str(" · ");
            }
            why.push_str(&result.url);
        }
        if !why.is_empty() {
            main = main.push(
                text(why)
                    .size(TEXT_SM)
                    .line_height(line(LINE_SM))
                    .color(t.status.error),
            );
        }
        if !result.response_excerpt.is_empty() {
            main = main.push(mono(t, result.response_excerpt.clone()));
        }
    }
    let notes = step_notes(dialog, index, step);
    let mut notes_column = column![].spacing(SPACE_XS).align_x(Alignment::End);
    for note in notes {
        notes_column = notes_column.push(
            text(note)
                .size(TEXT_SM)
                .line_height(line(LINE_SM))
                .color(t.accent_text),
        );
    }
    let detail_open = dialog.detail_step == Some(index);
    let content = row![
        number,
        main,
        notes_column,
        tooltip(
            t,
            icon_button(t, icons::ellipsis(), IconSize::Small).on_press(send(
                ScenarioMsg::StepDetailToggled(if detail_open { None } else { Some(index) }),
            )),
            t!("scenario.step_detail").into_owned(),
            None,
        ),
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center);
    let border_color = if status == Some(StepStatus::Failed) {
        t.status.error
    } else if selected {
        t.accent
    } else {
        t.border
    };
    mouse_area(
        container(content)
            .width(Length::Fill)
            .padding(SPACE_XL)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.surface)),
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

/// The technical detail behind a card: rename, on/off, reorder,
/// remove, and what the step extracts/checks/waits for, in words.
fn step_detail<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    index: usize,
    step: &'a Step,
) -> Element<'a, Message> {
    let mut lines = column![].spacing(SPACE_XS);
    for extract in &step.extract {
        lines = lines.push(muted(
            t,
            t!(
                "scenario.detail_extract",
                var = extract.var.clone(),
                from = extract.from.clone()
            )
            .into_owned(),
        ));
    }
    for assert in &step.assert {
        lines = lines.push(muted(
            t,
            t!(
                "scenario.detail_assert",
                expression = assert.expression.clone(),
                operator = assert.operator.clone(),
                value = assert.value.to_string()
            )
            .into_owned(),
        ));
    }
    if let Some(when) = &step.when {
        lines = lines.push(muted(
            t,
            t!("scenario.detail_when", condition = when.clone()).into_owned(),
        ));
    }
    if let Some(delay) = &step.delay {
        lines = lines.push(muted(
            t,
            t!(
                "scenario.detail_delay",
                duration = human_duration(delay.max)
            )
            .into_owned(),
        ));
    }
    if let Some(subflow) = &step.scenario {
        lines = lines.push(muted(
            t,
            t!("scenario.detail_subflow", name = subflow.clone()).into_owned(),
        ));
    }
    if step.script.is_some() {
        lines = lines.push(muted(t, t!("scenario.detail_script").into_owned()));
    }
    let last = dialog.draft.steps.len().saturating_sub(1);
    let controls = row![
        text_input(&t!("scenario.step_name_placeholder"), &step.name)
            .on_input(move |value| send(ScenarioMsg::StepNameChanged(index, value)))
            .width(Length::Fixed(240.0))
            .size(TEXT_MD)
            .padding([SPACE_XS, SPACE_MD])
            .style(move |_, status| field::field(t, status)),
        toggler(step.enabled)
            .on_toggle(move |enabled| send(ScenarioMsg::StepEnabledToggled(index, enabled)))
            .size(20.0)
            .style(move |_, status| switch_style(t, step.enabled, status)),
        caption(t, t!("scenario.step_enabled").into_owned()),
        Space::new().width(Length::Fill),
        tooltip(
            t,
            icon_button(t, icons::arrow_up(), IconSize::Small)
                .on_press_maybe((index > 0).then(|| send(ScenarioMsg::StepMoved(index, true)))),
            t!("scenario.step_move_up").into_owned(),
            None,
        ),
        tooltip(
            t,
            icon_button(t, icons::arrow_down(), IconSize::Small)
                .on_press_maybe((index < last).then(|| send(ScenarioMsg::StepMoved(index, false)))),
            t!("scenario.step_move_down").into_owned(),
            None,
        ),
        text_button(
            t,
            t!("scenario.step_remove").into_owned(),
            Variant::Danger,
            ButtonSize::Regular,
        )
        .on_press(send(ScenarioMsg::StepRemoved(index))),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    card(t, column![controls, lines].spacing(SPACE_LG), true)
}

/// The switch look shared by the step and flow toggles.
fn switch_style(
    t: &'static Tokens,
    on: bool,
    status: iced::widget::toggler::Status,
) -> iced::widget::toggler::Style {
    let hovered = matches!(status, iced::widget::toggler::Status::Hovered { .. });
    iced::widget::toggler::Style {
        background: Background::Color(if on { t.accent_fill } else { t.border_strong }),
        background_border_width: 0.0,
        background_border_color: t.border,
        foreground: Background::Color(if on {
            t.on_accent
        } else if hovered {
            t.text
        } else {
            t.raised
        }),
        foreground_border_width: 0.0,
        foreground_border_color: t.border,
        text_color: None,
        border_radius: None,
        padding_ratio: 0.1,
    }
}

/// "+ Tambah langkah": search this collection's requests, click one,
/// it becomes the next step. Two clicks, no typed paths.
fn picker<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let search = row![
        icons::search().size(ICON_MD).color(t.text_muted),
        text_input(&t!("scenario.picker_search"), &dialog.picker_search)
            .on_input(|value| send(ScenarioMsg::PickerSearchChanged(value)))
            .width(Length::Fill)
            .size(TEXT_MD)
            .padding([SPACE_MD, SPACE_LG])
            .style(move |_, status| field::field(t, status)),
        tooltip(
            t,
            icon_button(t, icons::close(), IconSize::Small)
                .on_press(send(ScenarioMsg::PickerToggled(false))),
            t!("scenario.picker_close").into_owned(),
            None,
        ),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    let mut list = column![].spacing(SPACE_XS);
    let matches = dialog.picker_matches();
    let matches_len = matches.len();
    if dialog.request_choices.is_empty() {
        list = list.push(muted(t, t!("scenario.no_requests").into_owned()));
    } else if matches.is_empty() {
        list = list.push(muted(t, t!("scenario.picker_no_match").into_owned()));
    }
    for choice in matches {
        let path = choice.path.clone();
        list = list.push(
            button(
                row![
                    method_chip(t, &choice.method),
                    body(t, choice.name.clone()),
                    Space::new().width(Length::Fill),
                    mono(t, choice.url.clone()),
                ]
                .spacing(SPACE_LG)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([SPACE_MD, SPACE_LG])
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if matches!(status, button::Status::Hovered) {
                        t.hover
                    } else {
                        Color::TRANSPARENT
                    },
                )),
                text_color: t.text,
                border: Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .on_press(send(ScenarioMsg::RequestPicked(path))),
        );
    }
    let list_height = (matches_len as f32 * 44.0).clamp(44.0, 280.0);
    // The non-request steps ride a quiet secondary row: the picker
    // stays request-first (the mockup), but set/delay/assert/loop/
    // sub-flow/script steps remain reachable without typing YAML.
    let other = |label: String, kind: &'static str| {
        text_button(t, label, Variant::Ghost, ButtonSize::Regular)
            .on_press(send(ScenarioMsg::StepAdded(kind)))
    };
    let others = row![
        other(t!("scenario.add_set").into_owned(), "set"),
        other(t!("scenario.add_delay").into_owned(), "delay"),
        other(t!("scenario.add_assert").into_owned(), "assert"),
        other(t!("scenario.add_loop").into_owned(), "loop"),
        other(t!("scenario.add_subflow").into_owned(), "scenario"),
        other(t!("scenario.add_script").into_owned(), "script"),
    ]
    .spacing(SPACE_XS)
    .wrap();
    card(
        t,
        column![
            section_title(t, t!("scenario.picker_title").into_owned()),
            search,
            scroll::vertical(t, list).height(Length::Fixed(list_height)),
            caption(t, t!("scenario.picker_hint").into_owned()),
            others,
        ]
        .spacing(SPACE_LG),
        true,
    )
}

// ── Run panel (right, 320 px) ────────────────────────────────────────────────

fn run_panel<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let mut column = column![].spacing(SPACE_LG);
    // Validation lives above the panel, never below the fold. Panel
    // errors are part of validation too; show each problem once.
    let panel_errors = dialog.panel_errors();
    for error in &panel_errors {
        column = column.push(banner(t, BannerTone::Error, error.clone(), Vec::new()));
    }
    for error in &dialog.validation {
        if !panel_errors.contains(error) {
            column = column.push(banner(t, BannerTone::Warning, error.clone(), Vec::new()));
        }
    }
    column = column.push(match dialog.mode {
        ScenarioMode::Flow => flow_panel(dialog, t),
        ScenarioMode::Load => load_panel(dialog, t),
    });
    column.into()
}

/// The target block both panels share: environment · host, always.
fn target_block<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let target = if dialog.target_label.is_empty() {
        t!("scenario.target_unknown").into_owned()
    } else {
        dialog.target_label.clone()
    };
    column![
        caption(t, t!("scenario.target").into_owned()),
        body(t, target),
    ]
    .spacing(SPACE_XS)
    .into()
}

/// Flow Simulation: target, one user one round, stop on failure,
/// the status check, Run. Nothing else to configure.
fn flow_panel<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let users: u32 = dialog.users_text.trim().parse().unwrap_or(1);
    let rounds: u32 = dialog.iterations_text.trim().parse().unwrap_or(1);
    let who = t!("scenario.flow_who", users = users, rounds = rounds).into_owned();
    let estimate = dialog
        .estimated_requests()
        .map(|total| t!("scenario.estimated_requests", count = grouped(total)).into_owned());
    let mut content = column![
        section_title(t, t!("scenario.run_panel").into_owned()),
        target_block(dialog, t),
        column![
            caption(t, t!("scenario.users_short").into_owned()),
            container(body(t, who))
                .width(Length::Fill)
                .padding([SPACE_MD, SPACE_LG])
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.canvas)),
                    border: Border {
                        color: t.border,
                        width: HAIRLINE,
                        radius: RADIUS_SM.into(),
                    },
                    ..Default::default()
                }),
        ]
        .spacing(SPACE_XS),
        row![
            body(t, t!("scenario.stop_on_failure").into_owned()),
            Space::new().width(Length::Fill),
            // Flow stops a user at the first failed step by design;
            // the switch shows that behaviour, it is not a setting
            // the panel can silently flip.
            toggler(true)
                .size(20.0)
                .style(move |_, status| switch_style(t, true, status)),
        ]
        .align_y(Alignment::Center),
        column![
            caption(t, t!("scenario.step_check").into_owned()),
            body(t, t!("scenario.step_check_value").into_owned()),
        ]
        .spacing(SPACE_XS),
    ]
    .spacing(SPACE_XL);
    content = content.push(run_button(dialog, t, t!("scenario.run_once").into_owned()));
    if let Some(estimate) = estimate {
        content = content.push(container(caption(t, estimate)).center_x(Length::Fill));
    }
    card(t, content, false)
}

/// Performance: four pictured load shapes, three numbers with
/// sliders, one summary sentence, the pass criteria, the target.
fn load_panel<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let preset = LoadPreset::parse(&dialog.preset_text).unwrap_or(LoadPreset::RampUp);
    let users: u32 = dialog.users_text.trim().parse().unwrap_or(10);
    let ramp = parse_duration(dialog.ramp_text.trim()).unwrap_or(Duration::from_secs(30));
    let duration = parse_duration(dialog.duration_text.trim()).unwrap_or(Duration::from_secs(60));
    let shapes = column![
        row![
            preset_card(t, LoadPreset::Fixed, preset),
            preset_card(t, LoadPreset::RampUp, preset),
        ]
        .spacing(SPACE_MD),
        row![
            preset_card(t, LoadPreset::Spike, preset),
            preset_card(t, LoadPreset::Peak, preset),
        ]
        .spacing(SPACE_MD),
    ]
    .spacing(SPACE_MD);
    let summary = t!(
        "scenario.load_summary_line",
        users = users,
        ramp = human_duration(ramp),
        duration = human_duration(duration)
    )
    .into_owned();
    let thresholds = &dialog.draft.simulation.thresholds;
    let mut criteria: Vec<String> = Vec::new();
    if let Some(max) = thresholds.error_rate_max {
        criteria.push(t!("scenario.pass_error", percent = percent(max.0)).into_owned());
    }
    if let Some(max) = thresholds.p95_max {
        criteria.push(t!("scenario.pass_p95", duration = human_duration(max)).into_owned());
    }
    let mut content = column![
        section_title(t, t!("scenario.load_title").into_owned()),
        shapes,
        slider_row(
            t,
            t!("scenario.users_together").into_owned(),
            format!("{users}"),
            slider(10..=200, users.clamp(10, 200), |value: u32| {
                send(ScenarioMsg::UsersChanged(value.to_string()))
            })
            .step(5u32),
        ),
        slider_row(
            t,
            t!("scenario.ramp_for").into_owned(),
            human_duration(ramp),
            slider(0..=180, ramp.as_secs() as u32, |value: u32| {
                send(ScenarioMsg::RampChanged(format!("{value}s")))
            })
            .step(5u32),
        ),
        slider_row(
            t,
            t!("scenario.total_duration").into_owned(),
            human_duration(duration),
            slider(
                30..=900,
                (duration.as_secs() as u32).clamp(30, 900),
                |value: u32| { send(ScenarioMsg::DurationChanged(format!("{value}s"))) }
            )
            .step(30u32),
        ),
        container(body(t, summary))
            .width(Length::Fill)
            .padding([SPACE_MD, SPACE_LG])
            .style(move |_| container::Style {
                background: Some(Background::Color(t.canvas)),
                border: Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
    ]
    .spacing(SPACE_XL);
    if !criteria.is_empty() {
        content = content.push(
            column![
                caption(t, t!("scenario.pass_if").into_owned()),
                body(t, criteria.join(" · ")),
            ]
            .spacing(SPACE_XS),
        );
    }
    content = content.push(target_block(dialog, t));
    if !dialog.target_is_local {
        content = content.push(caption(t, t!("scenario.target_not_local").into_owned()));
    }
    content = content.push(run_button(dialog, t, t!("scenario.run_load").into_owned()));
    card(t, content, false)
}

/// The panel's big Run/Stop button, full width.
fn run_button<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    label: String,
) -> Element<'a, Message> {
    if dialog.running {
        return text_button(
            t,
            t!("scenario.stop").into_owned(),
            Variant::Danger,
            ButtonSize::Large,
        )
        .width(Length::Fill)
        .on_press(send(ScenarioMsg::StopRequested))
        .into();
    }
    let can_run = !dialog.draft.steps.is_empty();
    button_with_icon(t, icons::play(), label, Variant::Primary, ButtonSize::Large)
        .width(Length::Fill)
        .on_press_maybe(can_run.then(|| send(ScenarioMsg::RunRequested)))
        .into()
}

/// One pictured load shape: its curve drawn, its name under it.
fn preset_card<'a>(
    t: &'static Tokens,
    preset: LoadPreset,
    active: LoadPreset,
) -> Element<'a, Message> {
    let selected = preset == active;
    let label = match preset {
        LoadPreset::Fixed => t!("scenario.shape_fixed").into_owned(),
        LoadPreset::RampUp => t!("scenario.shape_ramp").into_owned(),
        LoadPreset::Spike => t!("scenario.shape_spike").into_owned(),
        LoadPreset::Peak => t!("scenario.shape_peak").into_owned(),
    };
    let curve = canvas::Canvas::new(LoadShape {
        preset,
        color: if selected { t.accent } else { t.text_muted },
    })
    .width(Length::Fill)
    .height(Length::Fixed(44.0));
    button(
        column![
            curve,
            text(label)
                .size(TEXT_SM)
                .font(UI_FONT_MEDIUM)
                .color(if selected { t.text } else { t.text_muted }),
        ]
        .spacing(SPACE_XS)
        .align_x(Alignment::Center),
    )
    .width(Length::FillPortion(1))
    .padding(SPACE_MD)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(t.canvas)),
        text_color: t.text,
        border: Border {
            color: if selected {
                t.accent
            } else if matches!(status, button::Status::Hovered) {
                t.border_strong
            } else {
                t.border
            },
            width: HAIRLINE,
            radius: RADIUS_LG.into(),
        },
        ..Default::default()
    })
    .on_press(send(ScenarioMsg::PresetChanged(preset.as_str().to_owned())))
    .into()
}

/// The load-shape curve: users over time, as the preset compiles it.
struct LoadShape {
    preset: LoadPreset,
    color: Color,
}

impl canvas::Program<Message> for LoadShape {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        let points: &[(f32, f32)] = match self.preset {
            LoadPreset::Fixed => &[(0.06, 0.30), (0.94, 0.30)],
            LoadPreset::RampUp => &[(0.06, 0.82), (0.45, 0.18), (0.94, 0.18)],
            LoadPreset::Spike => &[
                (0.06, 0.72),
                (0.38, 0.72),
                (0.48, 0.14),
                (0.58, 0.72),
                (0.94, 0.72),
            ],
            LoadPreset::Peak => &[(0.06, 0.82), (0.34, 0.18), (0.66, 0.18), (0.94, 0.82)],
        };
        let path = Path::new(|builder| {
            for (index, (x, y)) in points.iter().enumerate() {
                let point = Point::new(x * w, y * h);
                if index == 0 {
                    builder.move_to(point);
                } else {
                    builder.line_to(point);
                }
            }
        });
        frame.stroke(
            &path,
            Stroke::default().with_color(self.color).with_width(2.0),
        );
        vec![frame.into_geometry()]
    }
}

/// A labelled slider with its human value on the right.
fn slider_row<'a>(
    t: &'static Tokens,
    label: String,
    value: String,
    control: iced::widget::Slider<'a, u32, Message>,
) -> Element<'a, Message> {
    column![
        row![
            caption(t, label),
            Space::new().width(Length::Fill),
            text(value).size(TEXT_MD).font(UI_FONT_MEDIUM).color(t.text),
        ]
        .align_y(Alignment::Center),
        control
            .width(Length::Fill)
            .style(move |_, _| slider::Style {
                rail: slider::Rail {
                    backgrounds: (
                        Background::Color(t.accent_fill),
                        Background::Color(t.border_strong),
                    ),
                    width: 6.0,
                    border: Border {
                        radius: 3.0.into(),
                        ..Default::default()
                    },
                },
                handle: slider::Handle {
                    shape: slider::HandleShape::Circle { radius: 9.0 },
                    background: Background::Color(t.text),
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                },
            }),
    ]
    .spacing(SPACE_XS)
    .into()
}

/// Live numbers + the combined chart while a load run is going.
fn live_block<'a>(
    t: &'static Tokens,
    snapshot: &nyawit_core::scenario::LiveSnapshot,
) -> Element<'a, Message> {
    let headline = t!(
        "scenario.live_headline",
        elapsed = clock(Duration::from_millis(snapshot.elapsed_ms)),
        users = snapshot.active_users,
        rps = format!("{:.0}", snapshot.throughput_rps),
        error = percent(snapshot.error_rate)
    )
    .into_owned();
    card(
        t,
        column![
            row![
                section_title(t, t!("scenario.live").into_owned()),
                Space::new().width(Length::Fill),
                muted(t, headline),
            ]
            .align_y(Alignment::Center),
            combined_chart(t, &snapshot.series),
        ]
        .spacing(SPACE_LG),
        false,
    )
}

// ── One combined chart, with a legend ────────────────────────────────────────

/// The four series colours, from the theme so both themes read well.
fn series_colors(t: &'static Tokens) -> [Color; 4] {
    [t.accent, t.methods.get, t.status.warning, t.status.error]
}

/// Users, requests/second, response time and error on one chart —
/// each series scaled to its own peak, named in the legend.
fn combined_chart<'a>(t: &'static Tokens, series: &[SeriesPoint]) -> Element<'a, Message> {
    let labels = [
        t!("scenario.chart_users").into_owned(),
        t!("scenario.chart_rps").into_owned(),
        t!("scenario.chart_latency").into_owned(),
        t!("scenario.chart_error").into_owned(),
    ];
    let colors = series_colors(t);
    let mut legend = row![].spacing(SPACE_XL).align_y(Alignment::Center);
    for (label, color) in labels.into_iter().zip(colors) {
        legend = legend.push(
            row![
                container(
                    Space::new()
                        .width(Length::Fixed(14.0))
                        .height(Length::Fixed(8.0))
                )
                .style(move |_| container::Style {
                    background: Some(Background::Color(color)),
                    border: Border {
                        radius: RADIUS_XS.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                caption(t, label),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    }
    let total_ms = series.last().map_or(0, |point| point.t_ms);
    let chart = canvas::Canvas::new(SeriesChart {
        series: series.to_vec(),
        colors,
        grid: t.border,
    })
    .width(Length::Fill)
    .height(Length::Fixed(CHART_HEIGHT));
    column![
        row![
            body(t, t!("scenario.chart_title").into_owned()),
            Space::new().width(Length::Fill),
            legend,
        ]
        .align_y(Alignment::Center),
        chart,
        row![
            caption(t, "0:00".to_owned()),
            Space::new().width(Length::Fill),
            caption(t, clock(Duration::from_millis(total_ms))),
        ],
    ]
    .spacing(SPACE_MD)
    .into()
}

struct SeriesChart {
    series: Vec<SeriesPoint>,
    colors: [Color; 4],
    grid: Color,
}

impl canvas::Program<Message> for SeriesChart {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        // Quiet horizontal gridlines so the eye can judge height.
        for fraction in [0.25_f32, 0.5, 0.75] {
            let y = h * fraction;
            let line = Path::new(|builder| {
                builder.move_to(Point::new(0.0, y));
                builder.line_to(Point::new(w, y));
            });
            frame.stroke(
                &line,
                Stroke::default()
                    .with_color(Color {
                        a: 0.45,
                        ..self.grid
                    })
                    .with_width(HAIRLINE),
            );
        }
        if self.series.len() < 2 {
            return vec![frame.into_geometry()];
        }
        let total_ms = self.series.last().map_or(1, |point| point.t_ms).max(1) as f32;
        let picks: [fn(&SeriesPoint) -> f64; 4] = [
            |point| f64::from(point.active_users),
            |point| point.throughput_rps,
            |point| point.p95_ms,
            |point| point.error_rate,
        ];
        for (pick, color) in picks.into_iter().zip(self.colors) {
            let peak = self.series.iter().map(pick).fold(0.0_f64, f64::max);
            if peak <= 0.0 {
                continue;
            }
            let path = Path::new(|builder| {
                for (index, point) in self.series.iter().enumerate() {
                    let x = point.t_ms as f32 / total_ms * w;
                    let y = h - (pick(point) / peak) as f32 * (h * 0.88) - h * 0.04;
                    if index == 0 {
                        builder.move_to(Point::new(x, y));
                    } else {
                        builder.line_to(Point::new(x, y));
                    }
                }
            });
            frame.stroke(&path, Stroke::default().with_color(color).with_width(2.0));
        }
        vec![frame.into_geometry()]
    }
}

// ── Result: verdict sentence, four numbers, chart, step table ───────────────

fn result_view<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let Some(report) = &dialog.report else {
        return Space::new().into();
    };
    let mut page = column![].spacing(SPACE_XL);
    if dialog.result_stale {
        page = page.push(banner(
            t,
            BannerTone::Warning,
            t!("scenario.result_stale").into_owned(),
            vec![
                text_button(
                    t,
                    t!("scenario.result_dismiss").into_owned(),
                    Variant::Secondary,
                    ButtonSize::Regular,
                )
                .on_press(send(ScenarioMsg::ResultDismissed))
                .into(),
            ],
        ));
    }
    page = page.push(verdict_banner(dialog, t, report));
    page = page.push(number_cards(t, report));
    page = page.push(card(t, combined_chart(t, &report.series), false));
    page = page.push(step_table(dialog, t, report));
    if !report.thresholds.is_empty() {
        let mut lines =
            column![section_title(t, t!("scenario.pass_if").into_owned())].spacing(SPACE_XS);
        for threshold in &report.thresholds {
            lines = lines.push(muted(
                t,
                format!(
                    "{} {}: {} ({})",
                    if threshold.passed { "✓" } else { "✕" },
                    threshold.name,
                    threshold.actual,
                    threshold.limit
                ),
            ));
        }
        page = page.push(card(t, lines, false));
    }
    page = page.push(
        row![
            text_button(
                t,
                t!("scenario.back_to_steps").into_owned(),
                Variant::Secondary,
                ButtonSize::Large,
            )
            .on_press(send(ScenarioMsg::ResultDismissed)),
            button_with_icon(
                t,
                icons::export(),
                t!("scenario.export").into_owned(),
                Variant::Secondary,
                ButtonSize::Large,
            )
            .on_press(send(ScenarioMsg::ExportMenuToggled)),
            button_with_icon(
                t,
                icons::history(),
                t!("scenario.history").into_owned(),
                Variant::Secondary,
                ButtonSize::Large,
            )
            .on_press(send(ScenarioMsg::HistoryToggled)),
        ]
        .spacing(SPACE_LG),
    );
    scroll::vertical(t, container(page).padding(SPACE_2XL).width(Length::Fill))
        .height(Length::Fill)
        .into()
}

/// The verdict as a sentence a human can act on, not a status code.
fn verdict_banner<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    report: &ScenarioReport,
) -> Element<'a, Message> {
    let duration = human_duration(Duration::from_millis(report.duration_ms));
    let (accent, headline) = if report.cancelled {
        (
            t.status.warning,
            t!(
                "scenario.verdict_stopped",
                users = report.users,
                duration = duration
            )
            .into_owned(),
        )
    } else if report.passed {
        (
            t.status.success,
            t!(
                "scenario.verdict_passed",
                users = report.users,
                duration = duration,
                error = percent(report.error_rate)
            )
            .into_owned(),
        )
    } else {
        (
            t.status.error,
            t!(
                "scenario.verdict_failed",
                users = report.users,
                duration = duration,
                error = percent(report.error_rate)
            )
            .into_owned(),
        )
    };
    let mut detail = dialog.target_label.clone();
    if !report.notes.is_empty() {
        if !detail.is_empty() {
            detail.push_str(" · ");
        }
        detail.push_str(&report.notes.join(" · "));
    }
    container(
        column![
            text(headline)
                .size(TEXT_LG)
                .line_height(line(LINE_LG))
                .font(UI_FONT_MEDIUM)
                .color(accent),
            caption(t, detail),
        ]
        .spacing(SPACE_XS),
    )
    .width(Length::Fill)
    .padding(SPACE_XL)
    .style(move |_| container::Style {
        background: Some(Background::Color(Color { a: 0.14, ..accent })),
        border: Border {
            color: Color { a: 0.55, ..accent },
            width: HAIRLINE,
            radius: RADIUS_LG.into(),
        },
        ..Default::default()
    })
    .into()
}

/// The four numbers that matter, each in human words.
fn number_cards<'a>(t: &'static Tokens, report: &ScenarioReport) -> Element<'a, Message> {
    let number = |label: String, value: String| {
        container(card(
            t,
            column![
                caption(t, label),
                text(value)
                    .size(TEXT_XL)
                    .line_height(line(LINE_LG))
                    .font(UI_FONT_MEDIUM)
                    .color(t.text),
            ]
            .spacing(SPACE_MD),
            false,
        ))
        .width(Length::FillPortion(1))
    };
    row![
        number(
            t!("scenario.number_p95").into_owned(),
            t!(
                "scenario.number_p95_value",
                ms = format!("{:.0}", report.latency.p95_ms)
            )
            .into_owned(),
        ),
        number(
            t!("scenario.chart_rps").into_owned(),
            format!("{:.0}", report.throughput_rps),
        ),
        number(
            t!("scenario.chart_error").into_owned(),
            percent(report.error_rate),
        ),
        number(
            t!("scenario.number_total").into_owned(),
            grouped(report.total_requests),
        ),
    ]
    .spacing(SPACE_LG)
    .into()
}

/// Per-step totals; clicking a row selects that step and shows an
/// example of its failure underneath.
fn step_table<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    report: &'a ScenarioReport,
) -> Element<'a, Message> {
    let mut table =
        column![section_title(t, t!("scenario.per_step").into_owned())].spacing(SPACE_XS);
    for summary in &report.steps {
        let total = summary.passed + summary.failed + summary.skipped;
        let error_rate = if total == 0 {
            0.0
        } else {
            summary.failed as f64 / total as f64 * 100.0
        };
        let draft_index = dialog
            .draft
            .steps
            .iter()
            .position(|step| step.label() == summary.step);
        let selected = draft_index.is_some() && dialog.selected_step == draft_index;
        let error_color = if summary.failed > 0 {
            t.status.warning
        } else {
            t.text_muted
        };
        let row_content = row![
            body(t, summary.step.clone()),
            Space::new().width(Length::Fill),
            muted(t, format!("{}×", grouped(total))),
            muted(
                t,
                t!(
                    "scenario.step_latency",
                    ms = format!("{:.0}", summary.latency.p95_ms)
                )
                .into_owned(),
            ),
            text(t!("scenario.step_error", percent = percent(error_rate)).into_owned())
                .size(TEXT_MD)
                .line_height(line(LINE_MD))
                .color(error_color),
        ]
        .spacing(SPACE_2XL)
        .align_y(Alignment::Center);
        let row_element: Element<'a, Message> = match draft_index {
            Some(index) => button(row_content)
                .width(Length::Fill)
                .padding([SPACE_MD, SPACE_LG])
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(if selected {
                        t.accent_soft
                    } else if matches!(status, button::Status::Hovered) {
                        t.hover
                    } else {
                        t.surface
                    })),
                    text_color: t.text,
                    border: Border {
                        radius: RADIUS_SM.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .on_press(send(ScenarioMsg::StepSelected(index)))
                .into(),
            None => container(row_content)
                .width(Length::Fill)
                .padding([SPACE_MD, SPACE_LG])
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.surface)),
                    border: Border {
                        radius: RADIUS_SM.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .into(),
        };
        table = table.push(row_element);
        if selected
            && summary.failed > 0
            && let Some(result) = report
                .results
                .iter()
                .find(|result| result.step == summary.step && result.status == "failed")
        {
            let mut example =
                column![caption(t, t!("scenario.error_example").into_owned(),)].spacing(SPACE_XS);
            if let Some(code) = result.http_status {
                example = example.push(body(t, format!("HTTP {code} · {}", result.url)));
            }
            if let Some(error) = &result.error {
                example = example.push(muted(t, error.clone()));
            }
            if !result.response_excerpt.is_empty() {
                example = example.push(mono(t, result.response_excerpt.clone()));
            }
            table = table.push(card(t, example, true));
        }
    }
    table.into()
}

// ── History, its own tab ─────────────────────────────────────────────────────

fn history_view<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let mut page = column![
        row![
            section_title(t, t!("scenario.history").into_owned()),
            Space::new().width(Length::Fill),
            text_button(
                t,
                t!("scenario.back").into_owned(),
                Variant::Secondary,
                ButtonSize::Regular,
            )
            .on_press(send(ScenarioMsg::HistoryToggled)),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_LG);
    if dialog.history.is_empty() {
        page = page.push(card(
            t,
            muted(t, t!("scenario.history_empty").into_owned()),
            false,
        ));
    }
    for entry in &dialog.history {
        let verdict = if entry.passed {
            t!("scenario.history_passed").into_owned()
        } else {
            t!("scenario.history_failed").into_owned()
        };
        let mode = match entry.mode {
            ScenarioMode::Flow => t!("scenario.flow").into_owned(),
            ScenarioMode::Load => t!("scenario.load_short").into_owned(),
        };
        page = page.push(card(
            t,
            row![
                column![
                    body(t, entry.scenario.clone()),
                    caption(
                        t,
                        format!(
                            "{} · {} · {}",
                            entry.run_id,
                            mode,
                            human_duration(Duration::from_millis(entry.duration_ms))
                        ),
                    ),
                ]
                .spacing(SPACE_XS)
                .width(Length::Fill),
                muted(
                    t,
                    t!(
                        "scenario.history_line",
                        users = entry.users,
                        requests = grouped(entry.total_requests),
                        error = percent(entry.error_rate),
                        ms = format!("{:.0}", entry.p95_ms)
                    )
                    .into_owned(),
                ),
                text(verdict)
                    .size(TEXT_MD)
                    .font(UI_FONT_MEDIUM)
                    .color(if entry.passed {
                        t.status.success
                    } else {
                        t.status.error
                    }),
            ]
            .spacing(SPACE_XL)
            .align_y(Alignment::Center),
            false,
        ));
    }
    // The latest two runs side by side, only here — never forced on
    // the result view.
    if dialog.history.len() >= 2 {
        let mut compare = column![section_title(
            t,
            t!("scenario.history_compare").into_owned(),
        )]
        .spacing(SPACE_XS);
        for (metric, older, newer, delta) in history_compare(&dialog.history[1], &dialog.history[0])
        {
            compare = compare.push(
                row![
                    muted(t, metric),
                    Space::new().width(Length::Fill),
                    mono(t, format!("{older} → {newer}")),
                    mono(t, delta),
                ]
                .spacing(SPACE_XL),
            );
        }
        page = page.push(card(t, compare, false));
    }
    scroll::vertical(t, container(page).padding(SPACE_2XL).width(Length::Fill))
        .height(Length::Fill)
        .into()
}

// ── Confirmations ────────────────────────────────────────────────────────────

/// One confirmation's words and messages, bundled so the three
/// callers read as data, not positional arguments.
struct Confirm {
    title: String,
    cancel_label: String,
    cancel: ScenarioMsg,
    confirm_label: String,
    confirm: ScenarioMsg,
    danger: bool,
}

/// A centred confirmation card over a scrim; Esc/scrim dismisses
/// with the cancel message, never the confirm one.
fn confirm_dialog<'a>(
    t: &'static Tokens,
    confirm: Confirm,
    body_content: Element<'a, Message>,
) -> Element<'a, Message> {
    let Confirm {
        title,
        cancel_label,
        cancel,
        confirm_label,
        confirm,
        danger,
    } = confirm;
    let content = column![
        section_title(t, title),
        body_content,
        row![
            Space::new().width(Length::Fill),
            text_button(t, cancel_label, Variant::Secondary, ButtonSize::Large)
                .on_press(send(cancel.clone())),
            text_button(
                t,
                confirm_label,
                if danger {
                    Variant::Danger
                } else {
                    Variant::Primary
                },
                ButtonSize::Large,
            )
            .on_press(send(confirm)),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_XL);
    let card = container(content)
        .width(Length::Fill)
        .max_width(480.0)
        .padding(SPACE_2XL)
        .style(move |_| panel_style(t));
    crate::ui::widgets::overlay::modal_layer(card, send(cancel), move |card| {
        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .center(Length::Fill)
            .padding(SPACE_2XL)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.scrim)),
                ..Default::default()
            })
            .into()
    })
}

/// Deleting a scenario always asks first, naming what goes away.
fn delete_confirm<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let name = dialog.draft.info.name.clone();
    confirm_dialog(
        t,
        Confirm {
            title: t!("scenario.delete_confirm_title", name = name).into_owned(),
            cancel_label: t!("scenario.cancel").into_owned(),
            cancel: ScenarioMsg::DeleteCancelled,
            confirm_label: t!("scenario.delete").into_owned(),
            confirm: ScenarioMsg::DeleteConfirmed,
            danger: true,
        },
        muted(t, t!("scenario.delete_confirm_body").into_owned()),
    )
}

/// One meaningful confirmation for a big or non-local load run,
/// carrying the human summary of what is about to happen.
fn load_confirm<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let summary = dialog.load_summary.clone().unwrap_or_else(|| {
        t!(
            "scenario.load_confirm_summary",
            users = dialog.users_text.trim(),
            target = dialog.target_label.clone()
        )
        .into_owned()
    });
    confirm_dialog(
        t,
        Confirm {
            title: t!("scenario.load_confirm_title").into_owned(),
            cancel_label: t!("scenario.cancel").into_owned(),
            cancel: ScenarioMsg::LoadCancelled,
            confirm_label: t!("scenario.run_load").into_owned(),
            confirm: ScenarioMsg::LoadConfirmed,
            danger: false,
        },
        column![
            body(t, summary),
            muted(t, t!("scenario.load_confirm_hint").into_owned()),
        ]
        .spacing(SPACE_MD)
        .into(),
    )
}

/// The matched example, shown step by step for approval before
/// anything is created. Nothing is guessed silently.
fn example_preview<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
) -> Element<'a, Message> {
    let mut steps =
        column![muted(t, t!("scenario.example_preview_title").into_owned())].spacing(SPACE_MD);
    if let Some(preview) = &dialog.example_preview {
        for (index, line) in preview.iter().enumerate() {
            steps = steps.push(
                row![
                    text(format!("{}", index + 1))
                        .size(TEXT_MD)
                        .font(UI_FONT_MEDIUM)
                        .color(t.accent_text),
                    body(t, line.clone()),
                ]
                .spacing(SPACE_LG)
                .align_y(Alignment::Center),
            );
        }
    }
    confirm_dialog(
        t,
        Confirm {
            title: t!("scenario.example_button").into_owned(),
            cancel_label: t!("scenario.cancel").into_owned(),
            cancel: ScenarioMsg::ExampleDismissed,
            confirm_label: t!("scenario.example_approve").into_owned(),
            confirm: ScenarioMsg::ExampleApproved,
            danger: false,
        },
        steps.into(),
    )
}
