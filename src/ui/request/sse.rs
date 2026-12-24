use iced::{
    Alignment, Background, Border, Element, Length,
    widget::{Space, button, column, container, row, text},
};

use crate::{
    message::{Message, RequestMsg, SseMsg},
    state::tabs::RequestTabState,
    ui::{
        icons,
        theme::{MONO, Palette, TEXT_CAPTION, TEXT_SM},
        widgets::keyed_list::keyed_list,
    },
};

/// Events the feed draws, newest last: a widget each, every frame, so the
/// rest of the kept history waits off screen (the WebSocket feed's cap).
const FEED_SHOWN: usize = 200;

/// The event feed of a tab in SSE mode: a status line (connected /
/// reconnecting with count / connecting / disconnected, plus error,
/// Copy all, and Clear) over timestamped event cards.
pub fn view(tab: &RequestTabState) -> Element<'_, Message> {
    let sse = &tab.sse;
    let t = Palette::tokens();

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
            text(format!("{} events", sse.events.len()))
                .size(TEXT_CAPTION)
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
            .push(action_chip("Copy all", Message::Request(RequestMsg::CopyText(all_text))))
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
                text(if sse.connected || sse.connecting {
                    "Connected — events sent by the server will appear here"
                } else {
                    "Not connected. Hit Connect to open the stream."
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
fn event_row<'a>(event: &'a crate::services::sse::SseEvent, timestamp: &'a str) -> Element<'a, Message> {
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
    button(
        text(label)
            .size(TEXT_CAPTION)
            .color(Palette::text_muted()),
    )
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
