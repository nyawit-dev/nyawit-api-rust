//! Settings → AI / MCP: the human chooses which collections an AI
//! agent may control. Checked collections, and only those, are visible
//! to the agent over MCP; unchecking cuts access on the next tool
//! call. The workspace, secrets and Git stay with the human.

use iced::widget::{Space, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::app::AppState;
use crate::message::{McpPermission, Message, SettingsMsg};
use crate::ui::components::button::{Size, Variant, button_on};
use crate::ui::components::{Surface, field};
use crate::ui::theme::{
    LINE_MD, LINE_SM, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_MD, TEXT_SM, Tokens,
    UI_FONT_MEDIUM, line,
};

use super::{body_text, hint, rows, section, setting_row, switch, switch_maybe};

pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let dir = crate::app::update::settings::mcp_dir(state);
    let config = nyawit_commands::load_config(&dir).unwrap_or_default();
    let audit = nyawit_commands::audit_tail(&dir, 5);
    let last = audit.last();
    let server = state
        .mcp_server_url
        .clone()
        .unwrap_or_else(|| format!("http://127.0.0.1:{}/mcp", config.control_port));
    let agent = state.mcp_agent.as_ref().map_or_else(
        || crate::i18n::tr("no agent connected yet").to_owned(),
        |(name, last)| {
            crate::i18n::tr_format(
                "{name} connected, last tool: {last}",
                &[("name", name.clone()), ("last", last.clone())],
            )
        },
    );
    let status = if !config.enabled {
        crate::i18n::tr("Off (the default) — the MCP server is not running and no AI can connect. Turn it on and check a collection to allow an agent.").to_owned()
    } else if config.collections.is_empty() {
        crate::i18n::tr_format(
            "On, but no collection is checked — an agent sees nothing. Server: {server} ({agent})",
            &[("server", server.clone()), ("agent", agent.clone())],
        )
    } else {
        crate::i18n::tr_format(
            "On — {count} collection(s) allowed{last}",
            &[
                ("count", config.collections.len().to_string()),
                (
                    "last",
                    last.map_or_else(String::new, |entry| {
                        crate::i18n::tr_format(
                            ", last agent call: {tool} ({result})",
                            &[
                                ("tool", entry["tool"].as_str().unwrap_or("?").to_owned()),
                                (
                                    "result",
                                    if entry["ok"] == serde_json::json!(true) {
                                        "ok".to_owned()
                                    } else {
                                        crate::i18n::tr("refused").to_owned()
                                    },
                                ),
                            ],
                        )
                    }),
                ),
            ],
        )
    };

    let mut items: Vec<Element<'a, Message>> = vec![setting_row(
        t,
        "AI access (MCP)",
        "Off by default. When you turn it on, an AI agent connects over MCP and works only inside the collections you check below. The workspace, other collections, secrets and Git stay yours.",
        switch(
            t,
            config.enabled,
            Message::Settings(SettingsMsg::McpEnabledToggled),
        ),
    )];
    let mut collection_rows: Vec<Element<'a, Message>> = Vec::new();
    for collection in &state.collections {
        let root = state.folder_collections.get(&collection.id);
        let handle = root.map(|root| nyawit_commands::handle_for(root));
        let allowed = handle
            .as_ref()
            .and_then(|handle| config.collections.iter().find(|c| &c.handle == handle));
        let checked = allowed.is_some();
        let subtitle = match root {
            Some(_) if checked => crate::i18n::tr("AI may control this collection").to_owned(),
            Some(_) => crate::i18n::tr("Not visible to AI").to_owned(),
            None => {
                crate::i18n::tr("No folder — only folder collections can be allowed").to_owned()
            }
        };
        let mut block = column![
            row![
                column![
                    body_text(t, collection.name.clone()).font(UI_FONT_MEDIUM),
                    hint(t, subtitle),
                ]
                .width(Length::Fill),
                // Only folder collections can be allowed; a
                // non-folder row's switch is visibly disabled, not
                // a live-looking button that does nothing.
                switch_maybe(
                    t,
                    checked,
                    root.map(|_| {
                        Message::Settings(SettingsMsg::McpCollectionToggled(
                            collection.id.clone(),
                        ))
                    }),
                ),
            ]
            .spacing(SPACE_XL)
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_MD);
        if let (Some(allowed), Some(handle)) = (allowed, handle.clone()) {
            let p = &allowed.permissions;
            let chip = |label: &'static str, on: bool, permission: McpPermission| {
                let handle = handle.clone();
                // Under Read-only, Write/Delete are inert: shown
                // muted and not clickable, so toggling them cannot
                // silently flip the stored permission underneath.
                let inert = p.read_only
                    && matches!(permission, McpPermission::Write | McpPermission::Delete);
                iced::widget::button(
                    text(crate::i18n::tr(label))
                        .size(TEXT_SM)
                        .line_height(line(LINE_SM))
                        .color(if on && !inert {
                            t.on_accent
                        } else {
                            t.on_raised.text_muted
                        }),
                )
                .on_press_maybe((!inert).then_some(Message::Settings(
                    SettingsMsg::McpPermissionToggled(handle, permission),
                )))
                .padding([SPACE_XS, SPACE_MD])
                .style(move |_, status| {
                    let hovered = matches!(
                        status,
                        iced::widget::button::Status::Hovered
                            | iced::widget::button::Status::Pressed
                    );
                    iced::widget::button::Style {
                        background: Some(Background::Color(if on && !inert {
                            t.accent_fill
                        } else if hovered && !inert {
                            t.on_raised.hover
                        } else {
                            t.on_raised.selected
                        })),
                        text_color: t.text,
                        border: Border {
                            radius: RADIUS_SM.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                })
            };
            block = block.push(
                row![
                    chip("Read", p.read, McpPermission::Read),
                    chip("Write", p.write && !p.read_only, McpPermission::Write),
                    chip("Delete", p.delete && !p.read_only, McpPermission::Delete),
                    chip("Send", p.send, McpPermission::Send),
                    chip("UI", p.ui, McpPermission::Ui),
                    chip("Read-only", p.read_only, McpPermission::ReadOnly),
                ]
                .spacing(SPACE_XS),
            );
            if p.send {
                let draft = state
                    .mcp_hosts_drafts
                    .get(&handle)
                    .cloned()
                    .unwrap_or_else(|| p.allowed_hosts.join(", "));
                let hosts_handle = handle.clone();
                block = block.push(
                    row![
                        hint(t, "Allowed hosts (localhost always):"),
                        text_input("api.example.com, staging.example.com", &draft)
                            .on_input(move |value| {
                                Message::Settings(SettingsMsg::McpAllowedHostsChanged(
                                    hosts_handle.clone(),
                                    value,
                                ))
                            })
                            .size(TEXT_SM)
                            .padding([SPACE_XS + 1.0, SPACE_MD])
                            .width(Length::Fill)
                            .style(move |_, s| field::field_on(t, s, Surface::Raised)),
                    ]
                    .spacing(SPACE_MD)
                    .align_y(Alignment::Center),
                );
            }
        }
        collection_rows.push(
            container(block)
                .padding(Padding {
                    top: SPACE_MD,
                    right: SPACE_LG,
                    bottom: SPACE_MD,
                    left: SPACE_LG,
                })
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.on_raised.selected)),
                    border: Border {
                        radius: RADIUS_SM.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .into(),
        );
    }
    if collection_rows.is_empty() {
        collection_rows.push(
            hint(
                t,
                "No collections in this workspace yet. Create one, then check it here.",
            )
            .into(),
        );
    }
    items.push(section(
        t,
        "Collections the AI may control",
        "Check a collection to let the agent build inside it — folders, requests, examples, docs, tests. Unchecking cuts access immediately, even mid-session.",
        column(collection_rows).spacing(SPACE_MD),
    ));

    items.push(section(
        t,
        "Status",
        status,
        row![
            button_on(
                t,
                Surface::Raised,
                "Copy server configuration (HTTP)",
                Variant::Primary,
                Size::Regular
            )
            .on_press(Message::Settings(SettingsMsg::McpCopyConfig)),
            button_on(
                t,
                Surface::Raised,
                "Copy stdio configuration",
                Variant::Secondary,
                Size::Regular
            )
            .on_press(Message::Settings(SettingsMsg::McpCopyStdioConfig)),
            button_on(
                t,
                Surface::Raised,
                "New token",
                Variant::Secondary,
                Size::Regular
            )
            .on_press(Message::Settings(SettingsMsg::McpRegenerateToken)),
            button_on(
                t,
                Surface::Raised,
                "Disconnect all AI",
                Variant::Danger,
                Size::Regular
            )
            .on_press(Message::Settings(SettingsMsg::McpDisconnectAll)),
        ]
        .spacing(SPACE_MD),
    ));

    items.push(section(
        t,
        "Server address & token",
        crate::i18n::tr_format(
            "While this window is open it serves MCP itself at {server} (loopback only). Bearer token: {token}",
            &[
                ("server", server.clone()),
                ("token", if config.token.is_empty() {
                    crate::i18n::tr("not issued yet — copy a configuration to issue one").to_owned()
                } else {
                    config.token.clone()
                }),
            ],
        ),
        column![
            hint(t, "When the app is closed, `nyawit-cli mcp` should:"),
            row![
                when_closed_chip(t, &config.when_closed, "headless", "Work headless"),
                when_closed_chip(t, &config.when_closed, "launch", "Open this app"),
                when_closed_chip(t, &config.when_closed, "error", "Ask me to open it"),
            ]
            .spacing(SPACE_XS),
        ]
        .spacing(SPACE_MD),
    ));

    if !audit.is_empty() {
        let lines: Vec<Element<'a, Message>> = audit
            .iter()
            .rev()
            .map(|entry| {
                text(format!(
                    "{}  {}  {}",
                    entry["tool"].as_str().unwrap_or("?"),
                    entry["collection"].as_str().unwrap_or(""),
                    if entry["ok"] == serde_json::json!(true) {
                        "ok"
                    } else {
                        "refused"
                    }
                ))
                .size(TEXT_SM)
                .line_height(line(LINE_SM))
                .color(t.on_raised.text_muted)
                .into()
            })
            .collect();
        items.push(section(
            t,
            "Recent agent activity",
            "Every tool call is recorded in the audit log in app data.",
            column(lines).spacing(SPACE_XS),
        ));
    }
    items.push(
        hint(
            t,
            "Paste the copied configuration into your AI agent (Claude Code, Claude Desktop, OpenCode, Cursor, VS Code), then ask it to write the API docs. Review its work in the Git diff and commit yourself.",
        )
        .into(),
    );
    let _ = (TEXT_MD, LINE_MD, SPACE_XL, Space::new());
    rows(t, items)
}

fn when_closed_chip<'a>(
    t: &'static Tokens,
    current: &str,
    value: &'static str,
    label: &'static str,
) -> Element<'a, Message> {
    let on = current == value;
    iced::widget::button(
        text(crate::i18n::tr(label))
            .size(TEXT_SM)
            .line_height(line(LINE_SM))
            .color(if on {
                t.on_accent
            } else {
                t.on_raised.text_muted
            }),
    )
    .on_press(Message::Settings(SettingsMsg::McpWhenClosedChanged(
        value.to_owned(),
    )))
    .padding([SPACE_XS, SPACE_MD])
    .style(move |_, status| {
        let hovered = matches!(
            status,
            iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed
        );
        iced::widget::button::Style {
            background: Some(Background::Color(if on {
                t.accent_fill
            } else if hovered {
                t.on_raised.hover
            } else {
                t.on_raised.selected
            })),
            text_color: t.text,
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    })
    .into()
}
