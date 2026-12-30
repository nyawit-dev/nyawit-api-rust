//! Left sidebar panel for the Scenarios / Flow menu item.
//!
//! One clear home for scenarios: pick a collection, browse its
//! scenarios with their latest pass/fail dot, create a new one,
//! or open Run History.

use iced::widget::{Space, button, column, container, pick_list, row, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use crate::app::AppState;
use crate::i18n::t;
use crate::message::{Message, ScenarioMsg, SidebarMsg};
use crate::ui::components::button::{Size as ButtonSize, Variant, button_with_icon};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{hairline, scroll, tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, ICON_MD, ICON_SM, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS,
    TAB_STRIP_HEIGHT, TEXT_CAPTION, TEXT_LG, TEXT_MD, TEXT_SM, Tokens, UI_FONT_MEDIUM,
};

pub const SCENARIO_LIST_ID: &str = "sidebar-scenarios-list";

fn send(msg: ScenarioMsg) -> Message {
    Message::Scenario(msg)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CollectionChoice {
    id: String,
    name: String,
}

impl std::fmt::Display for CollectionChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

pub fn view_for(
    state: &AppState,
    mode: nyawit_core::scenario::ScenarioMode,
) -> Element<'_, Message> {
    let t = state.tokens();
    let header = header_view(state, t, mode);
    let body = if state.collections.is_empty() {
        empty_no_collections(t)
    } else {
        let picker = collection_picker(state, t);
        let list = scenario_list(state, t, mode);
        let footer = history_footer(state, t);
        column![picker, hairline(t), list, hairline(t), footer]
            .height(Length::Fill)
            .into()
    };
    column![header, hairline(t), body]
        .height(Length::Fill)
        .into()
}

fn header_view<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    mode: nyawit_core::scenario::ScenarioMode,
) -> Element<'a, Message> {
    let has_col = !state.collections.is_empty();
    let (title_key, new_key) = match mode {
        nyawit_core::scenario::ScenarioMode::Flow => ("scenario.menu_flows", "scenario.new_flow"),
        nyawit_core::scenario::ScenarioMode::Load => ("scenario.menu_load", "scenario.new_load"),
    };
    let add = tooltip::tooltip(
        t,
        icon_button(t, icons::plus(), IconSize::Small)
            .on_press_maybe(has_col.then(|| send(ScenarioMsg::NewInMode(mode)))),
        t!(new_key).to_string(),
        None,
    );
    container(
        row![
            text(t!(title_key).to_string())
                .size(TEXT_LG)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            add,
        ]
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(TAB_STRIP_HEIGHT))
    .padding(Padding::from([0.0, SPACE_LG]))
    .align_y(Alignment::Center)
    .into()
}

fn collection_picker<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let choices: Vec<CollectionChoice> = state
        .collections
        .iter()
        .map(|c| CollectionChoice {
            id: c.id.clone(),
            name: c.name.clone(),
        })
        .collect();
    let active_id = state
        .scenario_dialog
        .as_ref()
        .map(|d| d.collection_id.as_str())
        .or_else(|| state.collections.first().map(|c| c.id.as_str()));
    let selected = choices
        .iter()
        .find(|c| Some(c.id.as_str()) == active_id)
        .cloned();

    let content: Element<'a, Message> = if choices.len() <= 1 {
        row![
            icons::folder().size(ICON_SM).color(t.text_muted),
            text(
                selected
                    .map_or_else(String::new, |c| c.name)
            )
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center)
        .into()
    } else {
        pick_list(choices, selected, |choice: CollectionChoice| {
            send(ScenarioMsg::CollectionSelected(choice.id))
        })
        .width(Length::Fill)
        .padding([SPACE_XS + 2.0, SPACE_MD])
        .text_size(TEXT_SM)
        .style(move |_, status| {
            use iced::widget::pick_list::Status;
            iced::widget::pick_list::Style {
                text_color: t.text,
                placeholder_color: t.text_subtle,
                handle_color: t.text_muted,
                background: Background::Color(t.surface),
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
        })
        .menu_style(move |_| iced::widget::overlay::menu::Style {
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
        })
        .into()
    };

    container(content)
        .width(Length::Fill)
        .padding([SPACE_MD, SPACE_LG])
        .into()
}

fn scenario_list<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    mode: nyawit_core::scenario::ScenarioMode,
) -> Element<'a, Message> {
    let (empty_title, empty_hint, new_btn) = match mode {
        nyawit_core::scenario::ScenarioMode::Flow => (
            "scenario.empty_flows_title",
            "scenario.empty_flows_hint",
            "scenario.new_flow",
        ),
        nyawit_core::scenario::ScenarioMode::Load => (
            "scenario.empty_load_title",
            "scenario.empty_load_hint",
            "scenario.new_load",
        ),
    };
    let Some(dialog) = &state.scenario_dialog else {
        return container(
            text(t!(empty_hint).to_string())
                .size(TEXT_SM)
                .color(t.text_muted),
        )
        .padding(SPACE_XL)
        .height(Length::Fill)
        .into();
    };

    let filtered: Vec<_> = dialog
        .scenarios
        .iter()
        .filter(|file| file.mode == mode)
        .collect();

    if filtered.is_empty() {
        return container(
            column![
                text(t!(empty_title).to_string())
                    .size(TEXT_MD)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text),
                text(t!(empty_hint).to_string())
                    .size(TEXT_CAPTION)
                    .color(t.text_muted),
                Space::new().height(SPACE_XS),
                button_with_icon(
                    t,
                    icons::plus(),
                    t!(new_btn).to_string(),
                    Variant::Secondary,
                    ButtonSize::Regular,
                )
                .width(Length::Fill)
                .on_press(send(ScenarioMsg::NewInMode(mode))),
            ]
            .spacing(SPACE_MD),
        )
        .padding(SPACE_XL)
        .height(Length::Fill)
        .into();
    }

    let mut list = column![].spacing(2).padding([SPACE_XS, SPACE_MD]);
    for file in filtered {
        let active = !dialog.history_open && dialog.selected.as_deref() == Some(file.stem.as_str());
        let last_run = dialog
            .history
            .iter()
            .find(|h| h.scenario == file.name);
        let dot_color = if file.error.is_some() {
            t.status.warning
        } else if let Some(entry) = last_run {
            if entry.passed {
                t.status.success
            } else {
                t.status.error
            }
        } else if active {
            t.accent
        } else {
            t.border_strong
        };
        let subtitle = if let Some(err) = &file.error {
            err.chars().take(40).collect::<String>()
        } else if let Some(entry) = last_run {
            if entry.passed {
                format!(
                    "{} · {} ms",
                    t!("scenario.history_passed"),
                    entry.duration_ms
                )
            } else {
                t!("scenario.history_failed").to_string()
            }
        } else {
            t!("scenario.sidebar_never_run").to_string()
        };
        let stem = file.stem.clone();
        let row_btn = button(
            row![
                if file.error.is_some() {
                    Element::from(icons::alert_triangle().size(ICON_SM).color(t.status.warning))
                } else {
                    icons::dot(dot_color)
                },
                column![
                    text(file.name.clone())
                        .size(TEXT_SM)
                        .font(UI_FONT_MEDIUM)
                        .color(if active { t.text } else { t.text_muted }),
                    text(subtitle)
                        .size(TEXT_CAPTION)
                        .color(if file.error.is_some() {
                            t.status.warning
                        } else {
                            t.text_subtle
                        }),
                ]
                .spacing(1)
                .width(Length::Fill),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([SPACE_XS + 4.0, SPACE_MD])
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if active {
                t.accent_soft
            } else if matches!(status, button::Status::Hovered) {
                t.hover
            } else {
                Color::TRANSPARENT
            })),
            text_color: t.text,
            border: Border {
                color: if active {
                    Color { a: 0.4, ..t.accent }
                } else {
                    Color::TRANSPARENT
                },
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        })
        .on_press(send(ScenarioMsg::Selected(stem)));
        list = list.push(row_btn);
    }

    scroll::vertical(t, list)
        .id(SCENARIO_LIST_ID)
        .height(Length::Fill)
        .into()
}

fn history_footer<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let active = state
        .scenario_dialog
        .as_ref()
        .is_some_and(|d| d.history_open);
    let count = state
        .scenario_dialog
        .as_ref()
        .map_or(0, |d| d.history.len());
    let label = if count > 0 {
        format!("{} ({count})", t!("scenario.history"))
    } else {
        t!("scenario.history").to_string()
    };
    container(
        button(
            row![
                icons::history().size(ICON_MD).color(if active {
                    t.accent_text
                } else {
                    t.text_muted
                }),
                text(label)
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(if active { t.text } else { t.text_muted }),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([SPACE_XS + 4.0, SPACE_MD])
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if active {
                t.accent_soft
            } else if matches!(status, button::Status::Hovered) {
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
        })
        .on_press(send(ScenarioMsg::HistoryToggled)),
    )
    .width(Length::Fill)
    .padding(SPACE_MD)
    .into()
}

fn empty_no_collections<'a>(t: &'static Tokens) -> Element<'a, Message> {
    container(
        column![
            text(t!("scenario.sidebar_no_collection").to_string())
                .size(TEXT_SM)
                .color(t.text_muted),
            button_with_icon(
                t,
                icons::collections(),
                t!("sidebar.collections").to_string(),
                Variant::Secondary,
                ButtonSize::Regular,
            )
            .on_press(Message::Sidebar(SidebarMsg::PanelSelected(
                crate::message::SidebarPanel::Collections,
            ))),
        ]
        .spacing(SPACE_LG),
    )
    .padding(SPACE_XL)
    .height(Length::Fill)
    .into()
}
