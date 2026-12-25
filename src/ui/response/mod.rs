//! The response pane.

use iced::Element;
use iced::widget::{column, container};

use nyawit_core::domain::history::HistorySummary;

use crate::message::{MenuId, Message, ResponseTab};
use crate::state::tabs::RequestTabState;
use crate::ui::theme::Tokens;

pub mod body;
pub mod console;
pub mod cookies;
pub mod header;
pub mod headers;
pub mod states;
pub mod tabs;
pub mod tests;
pub mod tools;

/// The whole pane: response tabs only once there is a response to show.
pub fn pane<'a>(
    tab: &'a RequestTabState,
    history: &'a [HistorySummary],
    open_menu: Option<MenuId>,
    t: &'a Tokens,
) -> Element<'a, Message> {
    if tab.is_sse() {
        return sse_summary(tab, t);
    }
    if tab.is_loading {
        return states::loading(tab, t);
    }
    if tab.response.is_none() {
        return states::empty(t);
    }
    if let Some(view) = &tab.response_view
        && let Some(failure) = &view.failure
    {
        return states::failed(tab, failure, &view.status, t);
    }
    // On a narrow pane the header drops its timing/size meta so the
    // tabs, status, and actions all stay reachable.
    let bar_menu = open_menu.clone();
    let bar: Element<'a, Message> = iced::widget::responsive(move |size| {
        let bar = tabs::bar(tab, t, bar_menu.clone());
        let header = if size.width < 420.0 {
            header::trailing_compact(tab, t)
        } else {
            header::trailing(tab, t)
        };
        match header {
            Some(header) => bar.trailing(header).into(),
            None => bar.into(),
        }
    })
    .height(iced::Length::Fixed(crate::ui::theme::TAB_BAR_HEIGHT))
    .into();
    let content = match tab.active_response_tab {
        ResponseTab::Body => {
            // The advanced views (table / JSONPath / diff) sit over the
            // plain body; a binary body has no text to run them on.
            let binary = tab.response.as_ref().is_some_and(|resp| resp.is_binary);
            if binary {
                body::view(tab)
            } else if tab.response_tools.mode == crate::state::response_tools::BodyViewMode::Body {
                column![tools::toolbar(tab, history, open_menu, t), body::view(tab)]
                    .height(iced::Length::Fill)
                    .into()
            } else {
                column![
                    tools::toolbar(tab, history, open_menu, t),
                    tools::view(tab, t)
                ]
                .height(iced::Length::Fill)
                .into()
            }
        }
        ResponseTab::Headers => headers::view(tab),
        ResponseTab::Cookies => cookies::view(tab),
        ResponseTab::Tests => tests::view(tab, t),
    };
    // The bar is pinned to one tab-bar height and the content takes
    // every remaining pixel, so the body toolbar always sits directly
    // under the tabs with no empty band in between.
    column![
        container(bar)
            .height(iced::Length::Fixed(crate::ui::theme::TAB_BAR_HEIGHT))
            .width(iced::Length::Fill),
        container(content)
            .height(iced::Length::Fill)
            .width(iced::Length::Fill),
    ]
    .height(iced::Length::Fill)
    .width(iced::Length::Fill)
    .into()
}

/// Summary card shown in the response pane for SSE tabs so the pane is
/// informative instead of an empty HTTP placeholder.
fn sse_summary<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    use iced::widget::{Space, row, text};
    use iced::{Alignment, Background, Border, Length};

    let sse = &tab.sse;
    let (status_label, status_color) = if sse.connected {
        ("Connected", t.status.success)
    } else if sse.connecting && sse.reconnect_count > 0 {
        ("Reconnecting", t.status.warning)
    } else if sse.connecting {
        ("Connecting", t.accent_text)
    } else if sse.error.is_some() {
        ("Error", t.error_fill)
    } else {
        ("Disconnected", t.text_muted)
    };
    let elapsed = sse.connected_at.map_or_else(
        || "—".to_owned(),
        |started| {
            let secs = started.elapsed().as_secs();
            if secs >= 60 {
                format!("{}m {}s", secs / 60, secs % 60)
            } else {
                format!("{secs}s")
            }
        },
    );
    let last_event = sse
        .events
        .newest_with_time(1)
        .next()
        .map(|(_, ev, ts)| (ev.event.clone(), ts.to_owned(), ev.data.clone()));

    let stat_row = |label: &'static str, value: String| -> Element<'a, Message> {
        row![
            text(label)
                .size(crate::ui::theme::TEXT_SM)
                .color(t.text_muted)
                .width(Length::Fixed(140.0)),
            text(value)
                .size(crate::ui::theme::TEXT_SM)
                .font(crate::ui::theme::MONO)
                .color(t.text),
        ]
        .align_y(Alignment::Center)
        .into()
    };

    let mut card = column![
        row![
            text("SSE Stream Summary")
                .size(crate::ui::theme::TEXT_MD)
                .font(crate::ui::theme::UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            container(
                text(status_label)
                    .size(crate::ui::theme::TEXT_CAPTION)
                    .font(crate::ui::theme::UI_FONT_MEDIUM)
                    .color(status_color),
            )
            .padding([2, 8])
            .style(move |_| container::Style {
                background: Some(Background::Color(iced::Color {
                    a: 0.14,
                    ..status_color
                })),
                border: Border {
                    color: iced::Color {
                        a: 0.4,
                        ..status_color
                    },
                    width: 1.0,
                    radius: 999.0.into(),
                },
                ..Default::default()
            }),
        ]
        .align_y(Alignment::Center),
        crate::ui::components::hairline(t),
        stat_row("Events received", sse.events.len().to_string()),
        stat_row(
            "Payload received",
            nyawit_core::text::human_size(sse.bytes_received),
        ),
        stat_row("Reconnect attempts", sse.reconnect_count.to_string()),
        stat_row("Stream duration", elapsed),
        stat_row(
            "Last event time",
            sse.last_event_at.clone().unwrap_or_else(|| "—".to_owned()),
        ),
    ]
    .spacing(crate::ui::theme::SPACE_MD);

    if let Some((ev_type, ts, data)) = last_event {
        let preview = nyawit_core::text::head_capped(&data, 240);
        card = card
            .push(crate::ui::components::hairline(t))
            .push(
                text(format!("Latest event: {ev_type} ({ts})"))
                    .size(crate::ui::theme::TEXT_CAPTION)
                    .color(t.text_muted),
            )
            .push(
                container(
                    text(preview.to_owned())
                        .size(crate::ui::theme::TEXT_SM)
                        .font(crate::ui::theme::MONO)
                        .color(t.text),
                )
                .width(Length::Fill)
                .padding([8, 10])
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.surface)),
                    border: Border {
                        color: t.border,
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..Default::default()
                }),
            );
    }
    if let Some(error) = &sse.error {
        card = card.push(
            container(
                text(error.clone())
                    .size(crate::ui::theme::TEXT_SM)
                    .color(t.error_fill),
            )
            .width(Length::Fill)
            .padding([8, 10])
            .style(move |_| container::Style {
                background: Some(Background::Color(t.error_soft)),
                border: Border {
                    color: iced::Color {
                        a: 0.45,
                        ..t.error_fill
                    },
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..Default::default()
            }),
        );
    }

    container(
        container(card)
            .max_width(560.0)
            .width(Length::Fill)
            .padding(crate::ui::theme::SPACE_XL)
            .style(move |_| crate::ui::components::card::style(t)),
    )
    .padding(crate::ui::theme::SPACE_2XL)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
