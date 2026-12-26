use iced::{
    Alignment, Background, Border, Color, Element, Length,
    widget::{Space, button, column, container, row, text, text_input},
};

use crate::{
    app::AppState,
    message::{Message, RequestMsg},
    state::tabs::{RequestTabState, WsConfigTab, WsFrame, WsMessage},
    ui::{
        components::hairline,
        icons,
        theme::{MONO, Palette, TEXT_CAPTION, TEXT_SM, Tokens, UI_FONT_MEDIUM},
        widgets::keyed_list::keyed_list,
    },
};

/// Messages the feed draws, newest last: a widget each, every frame, so
/// the rest of the kept history waits off screen.
const FEED_SHOWN: usize = 200;

/// Widget id of the message draft field.
pub const DRAFT_INPUT_ID: &str = "ws-draft";

pub fn view<'a>(
    state: &'a AppState,
    tab: &'a RequestTabState,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let ws = &tab.ws;

    let tab_chip = |label: &'static str, target: WsConfigTab| -> Element<'a, Message> {
        let active = ws.active_tab == target;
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
        .on_press(Message::Request(RequestMsg::WsTabSelected(target)))
        .into()
    };

    let tab_bar = container(
        row![
            tab_chip("Messages", WsConfigTab::Messages),
            tab_chip("Params", WsConfigTab::Params),
            tab_chip("Headers", WsConfigTab::Headers),
            tab_chip("Auth", WsConfigTab::Auth),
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

    let body: Element<'a, Message> = match ws.active_tab {
        WsConfigTab::Params => crate::ui::request::params::view(tab, &settings, t),
        WsConfigTab::Headers => {
            crate::ui::request::headers::view(tab, &settings, state.chrome.open_menu.clone(), t)
        }
        WsConfigTab::Auth => {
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
        WsConfigTab::Messages => messages_view(tab, t),
    };

    column![tab_bar, hairline(t), body]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn messages_view<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let ws = &tab.ws;

    let status_color = if ws.connected {
        Palette::success()
    } else if ws.connecting && ws.reconnect_count > 0 {
        t.status.warning
    } else {
        Palette::text_muted()
    };
    let mut status_row = row![
        icons::dot(status_color),
        text(if ws.connected {
            "Connected".to_owned()
        } else if ws.connecting && ws.reconnect_count > 0 {
            format!("Reconnecting (#{})…", ws.reconnect_count)
        } else if ws.connecting {
            "Connecting…".to_owned()
        } else {
            "Disconnected".to_owned()
        })
        .size(TEXT_CAPTION)
        .color(status_color),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if !ws.messages.is_empty() {
        status_row = status_row.push(
            text(format!("{} messages", ws.messages.len()))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle()),
        );
    }
    if let Some(protocol) = &ws.protocol {
        status_row = status_row.push(
            text(format!("protocol: {protocol}"))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle()),
        );
    }
    if ws.reconnect_count > 0 {
        status_row = status_row.push(
            text(format!("{} reconnect(s)", ws.reconnect_count))
                .size(TEXT_CAPTION)
                .color(t.status.warning),
        );
    }
    status_row = status_row.push(Space::new().width(Length::Fill));
    if !ws.messages.is_empty() {
        let all_text = ws
            .messages
            .newest(FEED_SHOWN)
            .map(|(_, m)| {
                let dir = if m.frame == WsFrame::Sent { "->" } else { "<-" };
                format!("[{}] {dir} {}", m.timestamp, m.text)
            })
            .collect::<Vec<_>>()
            .join("\n");
        status_row = status_row
            .push(action_chip(
                "Copy all",
                Message::Request(RequestMsg::CopyText(all_text)),
            ))
            .push(action_chip("Clear", Message::Request(RequestMsg::WsClear)));
    }
    let status_bar = container(status_row).padding([4, 12]);
    let status_bar = if let Some(notice) = &ws.notice {
        container(
            column![
                status_bar,
                text(notice.as_str())
                    .size(TEXT_CAPTION)
                    .color(Palette::accent()),
            ]
            .spacing(2),
        )
        .padding([0, 12])
    } else {
        container(status_bar)
    };

    let mut feed = column![].spacing(4).padding([8, 10]);
    let hidden = ws.messages.len().saturating_sub(FEED_SHOWN);
    if hidden > 0 {
        feed = feed.push(
            text(format!("{hidden} earlier messages not shown"))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle()),
        );
    }
    if !ws.messages.is_empty() {
        feed = feed.push(
            keyed_list(
                ws.messages
                    .newest(FEED_SHOWN)
                    .map(|(seq, msg)| (seq, message_bubble(msg))),
            )
            .spacing(4),
        );
    } else {
        feed = feed.push(
            container(
                text(if ws.connected {
                    "Connected — send a message to start the feed".to_owned()
                } else if ws.connecting && ws.reconnect_count > 0 {
                    format!(
                        "Reconnecting (#{}) — messages will appear here once the socket is back",
                        ws.reconnect_count
                    )
                } else if ws.connecting {
                    "Connecting — send a message once the socket is open".to_owned()
                } else {
                    "Not connected. Hit Connect to open the socket.".to_owned()
                })
                .size(TEXT_SM)
                .color(Palette::text_subtle()),
            )
            .padding([24, 0])
            .center_x(Length::Fill)
            .width(Length::Fill),
        );
    }

    let options_row = row![
        text("Subprotocols")
            .size(TEXT_CAPTION)
            .color(Palette::text_muted()),
        text_input("comma-separated, e.g. chat, super", &ws.subprotocols_input)
            .on_input(|s| Message::Request(RequestMsg::WsSubprotocolsChanged(s)))
            .size(12)
            .padding([5, 8])
            .width(Length::Fixed(260.0))
            .style(crate::ui::styles::field_input),
        action_chip(
            if ws.binary_draft {
                "Binary (hex) ✓"
            } else {
                "Binary (hex)"
            },
            Message::Request(RequestMsg::WsBinaryToggled),
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .padding([4, 10]);

    let send_row = row![
        text_input(
            if ws.binary_draft {
                "Hex bytes to send, e.g. de ad be ef…"
            } else {
                "Message to send…"
            },
            &ws.draft,
        )
        .id(DRAFT_INPUT_ID)
        .on_input(|s| Message::Request(RequestMsg::WsMessageChanged(s)))
        .on_submit(Message::Request(RequestMsg::WsSend))
        .size(12)
        .padding([8, 10])
        .width(Length::Fill)
        .style(crate::ui::styles::field_input),
        button(
            row![
                icons::send().size(12).color(Color::WHITE),
                text("Send").size(TEXT_SM).color(Color::WHITE),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .on_press(Message::Request(RequestMsg::WsSend))
        .style(send_style)
        .padding([8, 14]),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .padding([8, 10]);

    column![
        status_bar,
        crate::ui::components::scroll::vertical(t, feed).height(Length::Fill),
        options_row,
        container(send_row).style(|_| container::Style {
            background: Some(Background::Color(Palette::background())),
            border: Border {
                color: Palette::border_subtle(),
                width: 1.0,
                radius: 0.0.into()
            },
            ..Default::default()
        }),
    ]
    .spacing(0)
    .height(Length::Fill)
    .into()
}

/// Chat-style bubble: outgoing on the right in accent, incoming on the left,
/// with timestamp and a quick Copy button.
fn message_bubble(msg: &WsMessage) -> Element<'_, Message> {
    let (bg, border_color, label, label_color) = if msg.frame == WsFrame::Sent {
        (
            Palette::accent_soft(),
            Color {
                a: 0.3,
                ..Palette::accent()
            },
            if msg.failed {
                "→ failed"
            } else if msg.pending {
                "→ queued…"
            } else {
                "→ sent"
            },
            if msg.failed {
                Palette::error()
            } else {
                Palette::accent()
            },
        )
    } else {
        (
            Palette::surface_high(),
            Palette::border_subtle(),
            "← recv",
            Palette::success(),
        )
    };

    let bubble = container(
        column![
            row![
                text(label).size(TEXT_CAPTION).color(label_color),
                text(msg.timestamp.as_str())
                    .size(TEXT_CAPTION)
                    .font(MONO)
                    .color(Palette::text_subtle()),
                Space::new().width(Length::Fill),
                action_chip(
                    "Copy",
                    Message::Request(RequestMsg::CopyText(msg.text.clone())),
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(msg.text.as_str())
                .size(12)
                .color(if msg.frame == WsFrame::Binary {
                    Palette::text_muted()
                } else {
                    Palette::text()
                })
                .font(MONO),
        ]
        .spacing(2),
    )
    .padding([6, 10])
    .style(move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    })
    .max_width(560);

    let aligned: Element<Message> = if msg.frame == WsFrame::Sent {
        row![Space::new().width(Length::Fill), bubble].into()
    } else {
        row![bubble, Space::new().width(Length::Fill)].into()
    };
    container(aligned).width(Length::Fill).into()
}

fn action_chip<'a>(label: &'static str, msg: Message) -> Element<'a, Message> {
    button(text(label).size(TEXT_CAPTION).color(Palette::text_muted()))
        .padding([2, 8])
        .style(|_, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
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

fn send_style(_t: &iced::Theme, s: iced::widget::button::Status) -> iced::widget::button::Style {
    let accent = Palette::accent();
    iced::widget::button::Style {
        background: Some(Background::Color(match s {
            iced::widget::button::Status::Hovered => Palette::accent_hover(),
            _ => accent,
        })),
        text_color: Color::WHITE,
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        // No blurred shadow: the tiny-skia fallback renderer
        // draws a quad's shadow pixmap without the damage clip
        // mask, so every partial redraw darkens the panel
        // interior that was not repainted (the env-menu
        // footer and palette list turned black over time).
        // Elevation reads from the border and raised surface.
        shadow: iced::Shadow::default(),
        ..Default::default()
    }
}
