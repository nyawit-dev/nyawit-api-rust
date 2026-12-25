use iced::{
    Alignment, Background, Border, Color, Element, Length,
    widget::{Space, button, column, container, row, text},
};

use crate::{
    app::AppState,
    message::{Message, RequestMsg, SseMsg},
    state::tabs::{RequestTabState, SseConfigTab},
    ui::{
        components::hairline,
        icons,
        theme::{MONO, Palette, TEXT_CAPTION, TEXT_SM, Tokens, UI_FONT_MEDIUM},
        widgets::keyed_list::keyed_list,
    },
};

/// Events the feed draws, newest last: a widget each, every frame, so the
/// rest of the kept history waits off screen (the WebSocket feed's cap).
const FEED_SHOWN: usize = 200;

/// Full-height SSE workspace: `Events | Params | Headers | Auth` tabs
/// matching the WebSocket tab layout, with live stream summary metrics in
/// the Events header.
pub fn view<'a>(
    state: &'a AppState,
    tab: &'a RequestTabState,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let sse = &tab.sse;

    let tab_chip = |label: &'static str, target: SseConfigTab| -> Element<'a, Message> {
        let active = sse.active_tab == target;
        button(
            text(label)
                .size(TEXT_SM)
                .font(if active {
                    UI_FONT_MEDIUM
                } else {
                    crate::ui::theme::UI_FONT
                })
                .color(if active { t.accent_text } else { t.text_muted }),
        )
        .padding([5, 12])
        .style(move |_, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if active {
                    t.accent_soft
                } else if hovered {
                    t.hover
                } else {
                    Color::TRANSPARENT
                })),
                text_color: if active { t.accent_text } else { t.text_muted },
                border: Border {
                    color: if active {
                        t.accent_fill
                    } else {
                        Color::TRANSPARENT
                    },
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..Default::default()
            }
        })
        .on_press(Message::Sse(SseMsg::TabSelected(target)))
        .into()
    };

    let tab_bar = container(
        row![
            tab_chip("Events", SseConfigTab::Events),
            tab_chip("Params", SseConfigTab::Params),
            tab_chip("Headers", SseConfigTab::Headers),
            tab_chip("Auth", SseConfigTab::Auth),
            Space::new().width(Length::Fill),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .padding([6, 10])
    .width(Length::Fill);

    let saved_in = tab
        .saved_as
        .as_ref()
        .map(|(collection_id, _)| collection_id.as_str());
    let settings = state.variable_settings(saved_in);

    let body: Element<'a, Message> = match sse.active_tab {
        SseConfigTab::Params => crate::ui::request::params::view(tab, &settings, t),
        SseConfigTab::Headers => {
            crate::ui::request::headers::view(tab, &settings, state.chrome.open_menu.clone(), t)
        }
        SseConfigTab::Auth => {
            let request_key = tab
                .saved_as
                .as_ref()
                .map_or(tab.id.as_str(), |(_, req_id)| req_id.as_str());
            let active_auth: Vec<(String, String)> = state
                .extension_ui
                .installed
                .extensions()
                .iter()
                .filter(|r| {
                    r.kind == nyawit_extensions::ExtensionKind::Auth
                        && state.extension_ui.installed.effective_enabled(&r.id)
                })
                .map(|r| (r.id.clone(), r.name.clone()))
                .collect();
            let selected = state
                .extension_ui
                .request_auth_override
                .get(request_key)
                .map(String::as_str);
            crate::ui::request::auth::view(tab, &settings, request_key, &active_auth, selected, t)
        }
        SseConfigTab::Events => events_view(tab, t),
    };

    column![tab_bar, hairline(t), body]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The event feed of a tab in SSE mode: a status & summary line (connected /
/// reconnecting with count / connecting / disconnected, bytes, last event,
/// error, Copy all, and Clear) over timestamped event cards.
fn events_view<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let sse = &tab.sse;

    let (label, status_color) = if sse.connected {
        ("Connected".to_owned(), Palette::success())
    } else if sse.connecting && sse.reconnect_count > 0 {
        (
            format!("Reconnecting (#{})…", sse.reconnect_count),
            Palette::accent(),
        )
    } else if sse.connecting {
        ("Connecting…".to_owned(), Palette::accent())
    } else {
        ("Disconnected".to_owned(), Palette::text_muted())
    };
    let mut status = row![
        icons::dot(status_color),
        text(label).size(TEXT_CAPTION).color(status_color),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if !sse.events.is_empty() {
        status = status.push(
            text(format!(
                "{} events · {}",
                sse.events.len(),
                nyawit_core::text::human_size(sse.bytes_received)
            ))
            .size(TEXT_CAPTION)
            .color(Palette::text_subtle()),
        );
    }
    if let Some(last) = &sse.last_event_at {
        status = status.push(
            text(format!("last {last}"))
                .size(TEXT_CAPTION)
                .font(MONO)
                .color(Palette::text_subtle()),
        );
    }
    if sse.reconnect_count > 0 {
        status = status.push(
            container(
                text(format!("{} reconnect(s)", sse.reconnect_count))
                    .size(TEXT_CAPTION)
                    .color(t.status.warning),
            )
            .padding([1, 6])
            .style(move |_| container::Style {
                background: Some(Background::Color(iced::Color {
                    a: 0.14,
                    ..t.status.warning
                })),
                border: Border {
                    color: iced::Color {
                        a: 0.35,
                        ..t.status.warning
                    },
                    width: 1.0,
                    radius: 999.0.into(),
                },
                ..Default::default()
            }),
        );
    }
    if let Some(notice) = &sse.notice {
        status = status.push(
            text(notice.as_str())
                .size(TEXT_CAPTION)
                .color(Palette::accent()),
        );
    }
    if let Some(error) = &sse.error {
        status = status.push(
            text(error.as_str())
                .size(TEXT_CAPTION)
                .color(Palette::error()),
        );
    }
    status = status.push(Space::new().width(Length::Fill));
    if !sse.events.is_empty() {
        let all_text = sse
            .events
            .newest_with_time(FEED_SHOWN)
            .map(|(_, ev, ts)| match &ev.id {
                Some(id) => format!("[{ts}] {} (id: {id})\n{}", ev.event, ev.data),
                None => format!("[{ts}] {}\n{}", ev.event, ev.data),
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        status = status
            .push(action_chip(
                "Copy all",
                Message::Request(RequestMsg::CopyText(all_text)),
            ))
            .push(action_chip("Clear", Message::Sse(SseMsg::Clear)));
    }
    let status_bar = container(status).padding([4, 12]);

    let mut feed = column![].spacing(4).padding([8, 10]);
    let hidden = sse.events.len().saturating_sub(FEED_SHOWN);
    if hidden > 0 {
        feed = feed.push(
            text(format!("{hidden} earlier events not shown"))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle()),
        );
    }
    if !sse.events.is_empty() {
        feed = feed.push(
            keyed_list(
                sse.events
                    .newest_with_time(FEED_SHOWN)
                    .map(|(seq, event, ts)| (seq, event_row(event, ts))),
            )
            .spacing(4),
        );
    } else {
        feed = feed.push(
            container(
                text(if sse.connected {
                    "Connected — events sent by the server will appear here".to_owned()
                } else if sse.connecting && sse.reconnect_count > 0 {
                    format!(
                        "Reconnecting (#{}) — events will appear here once the stream is back",
                        sse.reconnect_count
                    )
                } else if sse.connecting {
                    "Connecting — events sent by the server will appear here once connected"
                        .to_owned()
                } else {
                    "Not connected. Hit Connect to open the stream.".to_owned()
                })
                .size(TEXT_SM)
                .color(Palette::text_subtle()),
            )
            .padding([24, 0])
            .center_x(Length::Fill)
            .width(Length::Fill),
        );
    }

    column![
        status_bar,
        crate::ui::components::scroll::vertical(t, feed).height(Length::Fill),
    ]
    .spacing(0)
    .into()
}

/// One received event: timestamp, type, optional id, copy button, and data.
fn event_row<'a>(
    event: &'a crate::services::sse::SseEvent,
    timestamp: &'a str,
) -> Element<'a, Message> {
    let mut header = row![
        text(timestamp)
            .size(TEXT_CAPTION)
            .color(Palette::text_subtle())
            .font(MONO),
        text(event.event.as_str())
            .size(TEXT_CAPTION)
            .color(Palette::accent())
            .font(MONO),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if let Some(id) = &event.id {
        header = header.push(
            text(format!("id: {id}"))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle())
                .font(MONO),
        );
    }
    header = header
        .push(Space::new().width(Length::Fill))
        .push(action_chip(
            "Copy",
            Message::Request(RequestMsg::CopyText(event.data.clone())),
        ));
    container(
        column![
            header,
            text(event.data.as_str())
                .size(12)
                .color(Palette::text())
                .font(MONO),
        ]
        .spacing(2),
    )
    .padding([6, 10])
    .style(|_| container::Style {
        background: Some(Background::Color(Palette::surface_high())),
        border: Border {
            color: Palette::border_subtle(),
            width: 1.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    })
    .max_width(720)
    .into()
}

fn action_chip<'a>(label: &'static str, msg: Message) -> Element<'a, Message> {
    button(text(label).size(TEXT_CAPTION).color(Palette::text_muted()))
        .padding([2, 8])
        .style(|_, status| {
            let hovered = matches!(
                status,
                iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed
            );
            iced::widget::button::Style {
                background: hovered.then_some(Background::Color(Palette::hover())),
                text_color: if hovered {
                    Palette::text()
                } else {
                    Palette::text_muted()
                },
                border: Border {
                    color: Palette::border_subtle(),
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..Default::default()
            }
        })
        .on_press(msg)
        .into()
}
