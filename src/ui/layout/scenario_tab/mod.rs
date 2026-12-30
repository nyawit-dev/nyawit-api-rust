//! Separate Flows & Load Test workspaces.
//!
//! - `SidebarPanel::Flows` -> sequential Flow canvas + Step Inspector
//! - `SidebarPanel::LoadTest` -> request checklist + parameters + live chart dashboard

mod canvas;
mod chart;
mod empty;
mod history;
mod inspector;
mod load_dashboard;
mod load_result;
mod picker;
mod request_tree;
mod run_panel;

use std::time::Duration;

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use nyawit_core::scenario::{OnFailure, ScenarioMode, Step};

use crate::app::AppState;
use crate::i18n::t;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::{ScenarioDialogState, ScenarioReportKind};
use crate::ui::components::button::{Size as ButtonSize, Variant, button as text_button, button_with_icon};
use crate::ui::components::field;
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::menu::panel_style;
use crate::ui::components::{hairline, scroll, tooltip::tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, LINE_LG, LINE_MD, LINE_SM, MONO, RADIUS_LG, RADIUS_SM, SPACE_2XL, SPACE_LG,
    SPACE_MD, SPACE_XL, SPACE_XS, TEXT_CAPTION, TEXT_LG, TEXT_MD, TEXT_SM, TEXT_XL, Tokens,
    UI_FONT_MEDIUM, line,
};

pub(super) const SPACE_SM: f32 = SPACE_XS + 2.0;
pub(super) const STACK_BELOW: f32 = 1120.0;

pub(super) fn send(msg: ScenarioMsg) -> Message {
    Message::Scenario(msg)
}

pub(super) fn soft(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
}

pub(super) fn heading<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_XL)
        .line_height(line(LINE_LG))
        .font(UI_FONT_MEDIUM)
        .color(t.text)
        .into()
}

pub(super) fn section_title<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_LG)
        .line_height(line(LINE_LG))
        .font(UI_FONT_MEDIUM)
        .color(t.text)
        .into()
}

pub(super) fn body<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_MD)
        .line_height(line(LINE_MD))
        .color(t.text)
        .into()
}

pub(super) fn muted<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_MD)
        .line_height(line(LINE_MD))
        .color(t.text_muted)
        .into()
}

pub(super) fn caption<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_CAPTION)
        .line_height(line(LINE_SM))
        .color(t.text_muted)
        .into()
}

pub(super) fn mono<'a>(t: &'static Tokens, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(TEXT_SM)
        .line_height(line(LINE_SM))
        .font(MONO)
        .color(t.text_muted)
        .into()
}

pub(super) fn pill<'a>(
    label: impl Into<String>,
    bg: Color,
    fg: Color,
    border: Option<Color>,
) -> Element<'a, Message> {
    container(
        text(label.into())
            .size(TEXT_CAPTION)
            .font(UI_FONT_MEDIUM)
            .color(fg),
    )
    .padding(Padding {
        top: 2.0,
        right: SPACE_MD,
        bottom: 2.0,
        left: SPACE_MD,
    })
    .style(move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border.unwrap_or(Color::TRANSPARENT),
            width: if border.is_some() { HAIRLINE } else { 0.0 },
            radius: RADIUS_LG.into(),
        },
        ..Default::default()
    })
    .into()
}

pub(super) fn card<'a>(
    t: &'static Tokens,
    content: impl Into<Element<'a, Message>>,
    accent_border: bool,
) -> Element<'a, Message> {
    card_bordered(t, content, if accent_border { t.accent } else { t.border })
}

pub(super) fn card_bordered<'a>(
    t: &'static Tokens,
    content: impl Into<Element<'a, Message>>,
    border_color: Color,
) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .padding(SPACE_LG)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            text_color: Some(t.text),
            border: Border {
                color: border_color,
                width: HAIRLINE,
                radius: RADIUS_LG.into(),
            },
            ..Default::default()
        })
        .into()
}

pub(super) fn method_chip<'a>(t: &'static Tokens, method: &str) -> Element<'a, Message> {
    if method.trim().is_empty() {
        return pill("REQ", soft(t.text_muted, 0.14), t.text_muted, None);
    }
    let color = t.methods.for_method(method);
    pill(method.to_owned(), color, t.on_accent, None)
}

pub(super) fn quick_chip<'a>(
    t: &'static Tokens,
    label: String,
    active: bool,
    on_press: Message,
) -> Element<'a, Message> {
    button(
        text(label)
            .size(TEXT_CAPTION)
            .font(UI_FONT_MEDIUM)
            .color(if active { t.accent_text } else { t.text_muted }),
    )
    .padding([3.0, SPACE_MD])
    .style(move |_, status| button::Style {
        background: Some(Background::Color(if active {
            t.accent_soft
        } else if matches!(status, button::Status::Hovered) {
            t.hover
        } else {
            t.canvas
        })),
        text_color: t.text,
        border: Border {
            color: if active {
                soft(t.accent, 0.5)
            } else {
                t.border
            },
            width: HAIRLINE,
            radius: RADIUS_LG.into(),
        },
        ..Default::default()
    })
    .on_press(on_press)
    .into()
}

pub(super) fn dropdown_style(
    t: &'static Tokens,
    status: iced::widget::pick_list::Status,
) -> iced::widget::pick_list::Style {
    use iced::widget::pick_list::Status;
    iced::widget::pick_list::Style {
        text_color: t.text,
        placeholder_color: t.text_subtle,
        handle_color: t.text_muted,
        background: Background::Color(t.canvas),
        border: Border {
            color: match status {
                Status::Opened { .. } => t.accent,
                Status::Hovered => t.border_strong,
                Status::Active => t.border,
            },
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
    }
}

pub(super) fn dropdown_menu_style(t: &'static Tokens) -> iced::widget::overlay::menu::Style {
    iced::widget::overlay::menu::Style {
        text_color: t.text,
        background: Background::Color(t.raised),
        border: Border {
            color: t.border,
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        selected_text_color: t.on_accent,
        selected_background: Background::Color(t.accent_fill),
        shadow: Default::default(),
    }
}

pub(super) fn switch_style(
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

pub(super) fn grouped(value: u64) -> String {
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

pub(super) fn percent(value: f64) -> String {
    let text = format!("{value:.1}%");
    if crate::i18n::locale() == "id" {
        text.replace('.', ",")
    } else {
        text
    }
}

pub(super) fn human_duration(duration: Duration) -> String {
    if duration < Duration::from_secs(1) {
        return t!("scenario.milliseconds", count = duration.as_millis()).into_owned();
    }
    let en = crate::i18n::locale() != "id";
    let secs = duration.as_secs();
    if secs < 60 {
        if en && secs == 1 {
            return "1 second".to_owned();
        }
        return t!("scenario.seconds", count = secs).into_owned();
    }
    if secs < 3600 {
        let minutes = secs / 60;
        let rest = secs % 60;
        let m_label = if en && minutes == 1 {
            "1 minute".to_owned()
        } else {
            t!("scenario.minutes", count = minutes).into_owned()
        };
        if rest == 0 {
            return m_label;
        }
        let s_label = if en && rest == 1 {
            "1 second".to_owned()
        } else {
            t!("scenario.seconds", count = rest).into_owned()
        };
        return format!("{m_label} {s_label}");
    }
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let h_label = if en && hours == 1 {
        "1 hour".to_owned()
    } else {
        t!("scenario.hours", count = hours).into_owned()
    };
    if minutes == 0 {
        return h_label;
    }
    let m_label = if en && minutes == 1 {
        "1 minute".to_owned()
    } else {
        t!("scenario.minutes", count = minutes).into_owned()
    };
    format!("{h_label} {m_label}")
}

pub(super) fn clock(duration: Duration) -> String {
    let secs = duration.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub(super) fn on_failure_label(policy: Option<OnFailure>) -> String {
    match policy {
        None => t!("scenario.on_failure_default").into_owned(),
        Some(OnFailure::StopUser) => t!("scenario.on_failure_stop_user").into_owned(),
        Some(OnFailure::Continue) => t!("scenario.on_failure_continue").into_owned(),
        Some(OnFailure::StopRun) => t!("scenario.on_failure_stop_run").into_owned(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StepStatus {
    Passed,
    Failed,
    Skipped,
}

pub(super) fn step_status(dialog: &ScenarioDialogState, step: &Step) -> Option<StepStatus> {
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

pub(crate) fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let Some(dialog) = &state.scenario_dialog else {
        return empty::no_collection_state(t);
    };
    let narrow = state
        .chrome
        .window
        .is_some_and(|window| window.width < STACK_BELOW);

    // Two COMPLETELY separate experiences:
    // - Flows menu -> sequential step runner & response inspector
    // - Load Test menu -> request checklist + parameters + live chart dashboard
    let content: Element<'a, Message> = if dialog.history_open {
        history::view(dialog, t)
    } else if dialog.mode == ScenarioMode::Load {
        load_dashboard::view(dialog, t, narrow)
    } else if dialog.selected.is_none() {
        empty::view(dialog, t)
    } else {
        workspace_view(dialog, t, narrow)
    };

    let page = column![header(dialog, t), hairline(t), content]
        .spacing(0)
        .height(Length::Fill);

    let overlay = if dialog.delete_confirm_open {
        Some(delete_confirm(dialog, t))
    } else if dialog.load_confirm_open {
        Some(load_confirm(dialog, t))
    } else if dialog.example_preview.is_some() {
        Some(example_preview(dialog, t))
    } else if dialog.load_add_dialog_open {
        Some(load_dashboard::add_request_dialog(dialog, t))
    } else if let Some(step_name) = &dialog.load_step_dialog {
        Some(load_dashboard::step_detail_dialog(dialog, t, step_name))
    } else {
        None
    };

    match overlay {
        Some(overlay) => iced::widget::stack![page, overlay].into(),
        None => page.into(),
    }
}

fn workspace_view<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    narrow: bool,
) -> Element<'a, Message> {
    let left = canvas::view(dialog, t);
    let right: Element<'a, Message> = if dialog.inspector_open
        && let Some(idx) = dialog.selected_step
        && idx < dialog.draft.steps.len()
    {
        inspector::view(dialog, t, idx)
    } else {
        run_panel::view(dialog, t, narrow)
    };

    if narrow {
        return scroll::vertical(
            t,
            column![left, right]
                .spacing(SPACE_LG)
                .padding(SPACE_LG)
                .width(Length::Fill),
        )
        .height(Length::Fill)
        .into();
    }

    let panel_width = dialog.panel_width.clamp(300.0, 560.0);
    row![
        container(scroll::vertical(t, left).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .padding(Padding {
                top: SPACE_LG,
                right: SPACE_LG,
                bottom: SPACE_LG,
                left: SPACE_XL,
            }),
        right_panel_splitter(t, panel_width, true, |w| send(ScenarioMsg::PanelWidthChanged(w))),
        container(right)
            .width(Length::Fixed(panel_width))
            .height(Length::Fill)
            .clip(true),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .clip(true)
    .into()
}

/// Draggable 1 px divider between split panes.
/// `invert = true` widens the right pane when dragging left (Flows Inspector);
/// `invert = false` widens the left pane when dragging right (Load Test config).
pub(super) fn right_panel_splitter<'a>(
    t: &'static Tokens,
    width: f32,
    invert: bool,
    on_change: fn(f32) -> Message,
) -> Element<'a, Message> {
    use iced::advanced::widget::{self, Tree, Widget};
    use iced::advanced::{Clipboard, Layout, Renderer as _, Shell, layout, mouse, renderer};
    use iced::{Event, Rectangle, Size};

    const GRAB: f32 = 4.0;
    struct Splitter<'b> {
        tokens: &'b Tokens,
        width: f32,
        invert: bool,
        on_change: fn(f32) -> Message,
    }
    #[derive(Default)]
    struct State {
        drag_from: Option<(f32, f32)>,
        hovered: bool,
    }
    fn grab_zone(bounds: Rectangle) -> Rectangle {
        Rectangle {
            x: bounds.x - GRAB,
            width: bounds.width + 2.0 * GRAB,
            ..bounds
        }
    }
    impl Widget<Message, iced::Theme, iced::Renderer> for Splitter<'_> {
        fn tag(&self) -> widget::tree::Tag {
            widget::tree::Tag::of::<State>()
        }
        fn state(&self) -> widget::tree::State {
            widget::tree::State::new(State::default())
        }
        fn size(&self) -> Size<Length> {
            Size::new(Length::Fixed(HAIRLINE), Length::Fill)
        }
        fn layout(
            &mut self,
            _tree: &mut Tree,
            _renderer: &iced::Renderer,
            limits: &layout::Limits,
        ) -> layout::Node {
            layout::atomic(limits, Length::Fixed(HAIRLINE), Length::Fill)
        }
        fn draw(
            &self,
            tree: &Tree,
            renderer: &mut iced::Renderer,
            _theme: &iced::Theme,
            _style: &renderer::Style,
            layout: Layout<'_>,
            _cursor: mouse::Cursor,
            _viewport: &Rectangle,
        ) {
            let state = tree.state.downcast_ref::<State>();
            let b = layout.bounds();
            let (rect, color) = if state.hovered || state.drag_from.is_some() {
                (
                    Rectangle {
                        x: (b.x - 1.0).round(),
                        width: 3.0,
                        ..b
                    },
                    self.tokens.accent,
                )
            } else {
                (b, self.tokens.border)
            };
            renderer.fill_quad(
                renderer::Quad {
                    bounds: rect,
                    ..renderer::Quad::default()
                },
                Background::Color(color),
            );
        }
        fn update(
            &mut self,
            tree: &mut Tree,
            event: &Event,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            _renderer: &iced::Renderer,
            _clipboard: &mut dyn Clipboard,
            shell: &mut Shell<'_, Message>,
            _viewport: &Rectangle,
        ) {
            let state = tree.state.downcast_mut::<State>();
            let zone = grab_zone(layout.bounds());
            match event {
                Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                    let over = cursor.is_over(zone);
                    if state.hovered != over {
                        state.hovered = over;
                        shell.request_redraw();
                    }
                    if let (Some((start_x, start_w)), Some(pos)) =
                        (state.drag_from, cursor.position())
                    {
                        let delta = if self.invert {
                            start_x - pos.x
                        } else {
                            pos.x - start_x
                        };
                        let new_w = (start_w + delta).clamp(264.0, 640.0);
                        shell.publish((self.on_change)(new_w));
                        shell.capture_event();
                    }
                }
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                    if let Some(pos) = cursor.position_in(zone) {
                        let abs_x = pos.x + zone.x;
                        state.drag_from = Some((abs_x, self.width));
                        shell.capture_event();
                        shell.request_redraw();
                    }
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    if state.drag_from.take().is_some() {
                        shell.capture_event();
                        shell.request_redraw();
                    }
                }
                _ => {}
            }
        }
        fn mouse_interaction(
            &self,
            tree: &Tree,
            layout: Layout<'_>,
            cursor: mouse::Cursor,
            _viewport: &Rectangle,
            _renderer: &iced::Renderer,
        ) -> mouse::Interaction {
            let state = tree.state.downcast_ref::<State>();
            if state.drag_from.is_some() || cursor.is_over(grab_zone(layout.bounds())) {
                mouse::Interaction::ResizingHorizontally
            } else {
                mouse::Interaction::default()
            }
        }
    }
    Element::new(Splitter {
        tokens: t,
        width,
        invert,
        on_change,
    })
}

fn header<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let title: Element<'a, Message> = if dialog.selected.is_some() {
        text_input(&t!("scenario.name_placeholder"), &dialog.rename_text)
            .on_input(|value| send(ScenarioMsg::RenameChanged(value)))
            .on_submit(send(ScenarioMsg::Renamed))
            .width(Length::Fixed(260.0))
            .size(TEXT_LG)
            .padding([SPACE_XS, SPACE_MD])
            .style(move |_, status| field::field(t, status))
            .into()
    } else {
        heading(
            t,
            match dialog.mode {
                ScenarioMode::Flow => t!("scenario.menu_flows").into_owned(),
                ScenarioMode::Load => t!("scenario.menu_load").into_owned(),
            },
        )
    };

    let autosave = dialog
        .autosave_note
        .clone()
        .unwrap_or_else(|| t!("scenario.autosaved").into_owned());
    let save_dot = if dialog.dirty {
        t.status.warning
    } else {
        t.status.success
    };

    let left = if dialog.selected.is_none() {
        let subtitle = match dialog.mode {
            ScenarioMode::Flow => t!("scenario.empty_flows_hint").into_owned(),
            ScenarioMode::Load => t!("scenario.empty_load_hint").into_owned(),
        };
        column![title, caption(t, subtitle)].spacing(2)
    } else {
        let mut meta = row![icons::dot(save_dot), caption(t, autosave)]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center);
        if !dialog.target_label.is_empty() {
            let color = if dialog.target_is_local {
                t.status.success
            } else {
                t.status.warning
            };
            meta = meta.push(pill(
                dialog.target_label.clone(),
                soft(color, 0.13),
                color,
                Some(soft(color, 0.3)),
            ));
        }
        column![title, meta].spacing(SPACE_XS)
    };

    let mut top = row![
        container(left).width(Length::Fill).clip(true),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);

    if dialog.selected.is_some() {
        let quiet_action = |icon: icons::Icon, label: String, msg: ScenarioMsg, enabled: bool| {
            tooltip(
                t,
                icon_button(t, icon, IconSize::Small).on_press_maybe(enabled.then(|| send(msg))),
                label,
                None,
            )
        };
        top = top.push(quiet_action(
            icons::export(),
            t!("scenario.export").into_owned(),
            ScenarioMsg::ExportMenuToggled,
            dialog.report.is_some(),
        ));
        top = top.push(quiet_action(
            icons::copy(),
            t!("scenario.duplicate").into_owned(),
            ScenarioMsg::Duplicated,
            true,
        ));
        top = top.push(quiet_action(
            icons::trash(),
            t!("scenario.delete").into_owned(),
            ScenarioMsg::DeleteRequested,
            true,
        ));
    }

    let mut head = column![top].spacing(SPACE_SM);
    if dialog.export_menu_open && !(dialog.mode == ScenarioMode::Load && dialog.report.is_some()) {
        head = head.push(export_menu(dialog, t));
    }

    container(head)
        .width(Length::Fill)
        .clip(true)
        .padding(Padding {
            top: SPACE_MD,
            right: SPACE_XL,
            bottom: SPACE_MD,
            left: SPACE_XL,
        })
        .into()
}

pub(super) fn export_menu<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
) -> Element<'a, Message> {
    let entry = |label: String, hint: String, kind: ScenarioReportKind| {
        button(column![body(t, label), caption(t, hint)].spacing(2))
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
    let mut menu = column![
        row![
            caption(t, t!("scenario.export_title").into_owned()),
            Space::new().width(Length::Fill),
            icon_button(t, icons::close(), IconSize::Small)
                .on_press(send(ScenarioMsg::ExportMenuToggled)),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_XS);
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

pub(super) fn run_button<'a>(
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

// ── Confirmations ────────────────────────────────────────────────────────────

struct Confirm {
    title: String,
    cancel_label: String,
    cancel: ScenarioMsg,
    confirm_label: String,
    confirm: ScenarioMsg,
    danger: bool,
}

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

fn delete_confirm<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let name = dialog
        .delete_target_stem
        .as_deref()
        .and_then(|stem| dialog.scenarios.iter().find(|f| f.stem == stem))
        .map_or_else(|| dialog.draft.info.name.clone(), |f| f.name.clone());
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

fn example_preview<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
) -> Element<'a, Message> {
    let mut steps =
        column![muted(t, t!("scenario.example_preview_title").into_owned())].spacing(SPACE_MD);
    if let Some(preview) = &dialog.example_preview {
        for (index, line) in preview.iter().enumerate() {
            let checked = dialog
                .example_preview_checked
                .get(index)
                .copied()
                .unwrap_or(true);
            steps = steps.push(
                row![
                    iced::widget::checkbox(checked)
                        .on_toggle(move |_| send(ScenarioMsg::ExamplePreviewToggled(index)))
                        .size(16.0),
                    body(t, line.clone()),
                ]
                .spacing(SPACE_MD)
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
