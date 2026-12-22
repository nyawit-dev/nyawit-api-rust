use iced::{
    Alignment, Background, Border, Element, Length,
    widget::{Space, column, container, row, text},
};

use crate::{
    message::Message,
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
/// connecting / disconnected, plus the last stream error) over the events
/// received so far. Read-only — SSE has no send side.
pub fn view(tab: &RequestTabState) -> Element<'_, Message> {
    let sse = &tab.sse;

    let (label, status_color) = if sse.connected {
        ("Connected", Palette::success())
    } else if sse.connecting && sse.notice.is_some() {
        ("Reconnecting…", Palette::accent())
    } else if sse.connecting {
        ("Connecting…", Palette::accent())
    } else {
        ("Disconnected", Palette::text_muted())
    };
    let mut status = row![
        icons::dot(status_color),
        text(label).size(TEXT_CAPTION).color(status_color),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    if !sse.events.is_empty() {
        status = status.push(
            text(format!("{} events", sse.events.len()))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle()),
        );
    }
    if let Some(notice) = &sse.notice {
        status = status.push(
            text(notice.as_str())
                .size(TEXT_CAPTION)
                .color(Palette::accent())
                .width(Length::Fill),
        );
    }
    if let Some(error) = &sse.error {
        status = status.push(
            text(error.as_str())
                .size(TEXT_CAPTION)
                .color(Palette::error())
                .width(Length::Fill),
        );
    }
    status = status.push(Space::new().width(Length::Fill));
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
                    .newest(FEED_SHOWN)
                    .map(|(seq, event)| (seq, event_row(event))),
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
        crate::ui::components::scroll::vertical(crate::ui::theme::Palette::tokens(), feed)
            .height(Length::Fill),
    ]
    .spacing(0)
    .into()
}

/// One received event: its type and id as a caption over its data.
fn event_row(event: &crate::services::sse::SseEvent) -> Element<'_, Message> {
    let mut header = row![
        text(event.event.as_str())
            .size(TEXT_CAPTION)
            .color(Palette::accent())
            .font(MONO),
    ]
    .spacing(8);
    if let Some(id) = &event.id {
        header = header.push(
            text(format!("id: {id}"))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle())
                .font(MONO),
        );
    }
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
