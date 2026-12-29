//! Sent requests, newest first, under a header per day.

mod model;

use iced::widget::text::Wrapping;
use iced::widget::{Space, column, container, row, text, text_input};
use iced::{Alignment, Background, Element, Length, Padding};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{Message, RequestMsg, SidebarMsg};
use crate::ui::components::button::{Size, Variant, button, button_with_icon};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{field, hairline, scroll, tooltip};
use crate::ui::icons;
use crate::ui::sidebar::collections::METHOD_COLUMN;
use crate::ui::theme::{
    CONTROL_SM, HAIRLINE, LINE_MD, LINE_SM, MONO, ROW_HEIGHT, SPACE_LG, SPACE_MD, SPACE_XL,
    SPACE_XS, TAB_STRIP_HEIGHT, TEXT_CAPTION, TEXT_LG, TEXT_MD, TEXT_SM, Tokens, UI_FONT_MEDIUM,
    line,
};

#[cfg(test)]
pub use model::matches_query;
pub use model::{HistoryCache, split_url};

/// Widget id of the history list scrollable, so scroll position is
/// restored when switching back from another sidebar panel.
pub const HISTORY_LIST_ID: &str = "sidebar-history-list";

pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    if state.history.is_empty() && state.sidebar.history_query.is_empty() {
        return column![header(state, t), hairline(t), empty_state(t)]
            .height(Length::Fill)
            .into();
    }
    column![
        header(state, t),
        hairline(t),
        search_row(state, t),
        hairline(t),
        list(state, t)
    ]
    .height(Length::Fill)
    .into()
}

/// Search (method, URL or status) plus the retention action: delete
/// everything older than 30 days, beside the count it acts on.
fn search_row<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let query = &state.sidebar.history_query;
    let shown = state
        .history
        .iter()
        .filter(|entry| model::matches_query(entry, query.trim()))
        .count();
    let count = if query.trim().is_empty() {
        format!("{} entries", state.history.len())
    } else {
        format!("{shown} of {}", state.history.len())
    };
    let search = text_input("Search method, URL or status", query)
        .on_input(|value| Message::Sidebar(SidebarMsg::HistoryQueryChanged(value)))
        .size(TEXT_SM)
        .padding([SPACE_XS + 2.0, SPACE_MD])
        .style(move |_, status| field::field(t, status));
    let prune = button(t, "Older than 30 days", Variant::Ghost, Size::Compact)
        .on_press(Message::Sidebar(SidebarMsg::HistoryPruned(30)));
    container(
        column![
            search,
            row![
                text(count).size(TEXT_CAPTION).color(t.text_muted),
                Space::new().width(Length::Fill),
                tooltip::tooltip(t, prune, "Delete history older than 30 days", None),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_XS),
    )
    .padding([SPACE_MD, SPACE_LG])
    .into()
}

fn header<'a>(state: &AppState, t: &'static Tokens) -> Element<'a, Message> {
    let clear = button(
        t,
        t!("sidebar.history.clear").to_string(),
        Variant::Ghost,
        Size::Compact,
    )
    .on_press_maybe(
        (!state.history.is_empty()).then_some(Message::Sidebar(SidebarMsg::ClearHistory)),
    );
    container(
        row![
            text(t!("sidebar.history").to_string())
                .size(TEXT_LG)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            tooltip::tooltip(
                t,
                clear,
                t!("sidebar.history.clear_tooltip").to_string(),
                None
            ),
        ]
        .align_y(Alignment::Center),
    )
    .height(TAB_STRIP_HEIGHT - HAIRLINE)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_MD,
        ..Padding::ZERO
    })
    .align_y(Alignment::Center)
    .into()
}

fn list<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let mut cache = state.sidebar.history_cache.borrow_mut();
    let lines = cache.sync(state);
    if lines.is_empty() {
        return container(
            text("No history matches the search")
                .size(TEXT_SM)
                .color(t.text_muted),
        )
        .padding([SPACE_XL, SPACE_LG])
        .into();
    }
    let rows = lines.iter().map(|line| match line {
        model::Line::Day(label) => day_header(t, label),
        model::Line::Entry(entry) => entry_row(t, entry),
    });
    scroll::vertical(t, column(rows).padding([SPACE_XS, 0.0]))
        .id(HISTORY_LIST_ID)
        .on_scroll(|v| Message::Sidebar(SidebarMsg::HistoryScrolled(v.absolute_offset().y)))
        .height(Length::Fill)
        .into()
}

fn day_header(t: &'static Tokens, label: &str) -> Element<'static, Message> {
    container(
        text(label.to_owned())
            .size(TEXT_CAPTION)
            .font(UI_FONT_MEDIUM)
            .color(t.text_muted),
    )
    .height(CONTROL_SM)
    .padding(Padding {
        left: SPACE_MD,
        bottom: SPACE_XS,
        ..Padding::ZERO
    })
    .align_y(Alignment::End)
    .into()
}

fn entry_row(t: &'static Tokens, entry: &model::EntryLine) -> Element<'static, Message> {
    let part = |s: &str, color| {
        text(s.to_owned())
            .size(TEXT_SM)
            .font(MONO)
            .color(color)
            .wrapping(Wrapping::None)
    };
    let mut url = row![part(&entry.path, t.text)]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center);
    if let Some(host) = &entry.host {
        url = url.push(part(host, t.text_muted));
    }
    let content = row![
        text(entry.method.clone())
            .size(TEXT_CAPTION)
            .font(MONO)
            .color(t.method_color(&entry.method))
            .width(*METHOD_COLUMN),
        container(url).width(Length::Fill).clip(true),
        Space::new().width(SPACE_MD),
        text(entry.status.clone())
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM)
            .color(t.status_color(entry.code)),
    ]
    .align_y(Alignment::Center)
    .padding(Padding {
        left: SPACE_MD,
        right: SPACE_MD,
        ..Padding::ZERO
    });
    let open = iced::widget::button(container(content).center_y(Length::Fill))
        .on_press(Message::Sidebar(SidebarMsg::HistoryEntryOpened(
            entry.id.clone(),
        )))
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .padding(0)
        .style(move |_, status| {
            use iced::widget::button::Status;
            iced::widget::button::Style {
                background: matches!(status, Status::Hovered | Status::Pressed)
                    .then_some(Background::Color(t.hover)),
                text_color: t.text,
                ..Default::default()
            }
        });
    let delete = tooltip::tooltip(
        t,
        icon_button(t, icons::trash(), IconSize::Small).on_press(Message::Sidebar(
            SidebarMsg::HistoryEntryDeleted(entry.id.clone()),
        )),
        "Delete this entry",
        None,
    );
    row![
        tooltip::tooltip(t, open, entry.summary.clone(), None),
        delete,
    ]
    .align_y(Alignment::Center)
    .padding(Padding {
        right: SPACE_XS,
        ..Padding::ZERO
    })
    .into()
}

fn empty_state(t: &'static Tokens) -> Element<'static, Message> {
    let new = button_with_icon(
        t,
        icons::file_plus(),
        t!("layout.new_request").to_string(),
        Variant::Secondary,
        Size::Regular,
    )
    .on_press(Message::Request(RequestMsg::NewTab));
    container(
        column![
            text(t!("sidebar.history.empty_title").to_string())
                .size(TEXT_MD)
                .line_height(line(LINE_MD))
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            text(t!("sidebar.history.empty_body").to_string())
                .size(TEXT_SM)
                .line_height(line(LINE_SM))
                .color(t.text_muted),
            Space::new().height(SPACE_XS),
            new,
        ]
        .spacing(SPACE_XS),
    )
    .padding([SPACE_XL, SPACE_LG])
    .into()
}
