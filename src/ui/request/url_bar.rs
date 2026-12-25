//! The URL row: one 36 px field holding the method menu and the URL, then
//! Send (or Cancel), the "…" menu for import and cURL export, and the
//! environment chip.

use iced::widget::{Space, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use crate::i18n::t;

use crate::domain::environment::AppEnvironment;
use crate::domain::request::HttpMethod;
use crate::message::{AppMsg, MenuId, Message, RequestMsg, SidebarMsg, SidebarPanel, SseMsg};
use crate::state::tabs::RequestTabState;
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::hover_box::hover_box;
use crate::ui::components::icon_button::{IconSize, icon_button_toggled};
use crate::ui::components::menu::{self, Align, Entry, Item};
use crate::ui::components::{Surface, field, status_dot, tooltip};
use crate::ui::icons;
use crate::ui::request::variables::{self, VariableSettings};
use crate::ui::theme::{
    CONTROL_XL, MONO, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_MD, TEXT_SM, Tokens,
};

/// Widget id of the URL editor, for Ctrl+L focus.
pub const URL_EDITOR_ID: &str = "url-bar";

/// Width of the method menu inside the field.
const METHOD_WIDTH: f32 = 92.0;
/// Width of the "…" and environment menus.
const MENU_WIDTH: f32 = 280.0;
/// Width of the per-request timeout field.
const TIMEOUT_WIDTH: f32 = 104.0;

pub fn view<'a>(
    tab: &'a RequestTabState,
    env: Option<&'a AppEnvironment>,
    settings: &VariableSettings,
    environments: &[&'a AppEnvironment],
    open_menu: Option<MenuId>,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let ws = tab.is_websocket();
    let sse = tab.is_sse();
    let grpc = tab.is_grpc();
    let lead: Element<'a, Message> = if ws {
        kind_badge(
            tab,
            open_menu == Some(MenuId::Method),
            t,
            "WS",
            crate::message::RequestKind::WebSocket,
        )
    } else if sse {
        kind_badge(
            tab,
            open_menu == Some(MenuId::Method),
            t,
            "SSE",
            crate::message::RequestKind::Sse,
        )
    } else if grpc {
        kind_badge(
            tab,
            open_menu == Some(MenuId::Method),
            t,
            "gRPC",
            crate::message::RequestKind::Grpc,
        )
    } else {
        method_menu(tab, open_menu == Some(MenuId::Method), t)
    };
    let mut bar = row![url_field(lead, tab, settings, t)]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center)
        .padding([SPACE_MD, SPACE_LG]);
    bar = bar.push(if ws {
        ws_action(tab, t)
    } else if sse {
        sse_action(tab, t)
    } else if grpc {
        // Discover/Call live in the panel below; the bar has no action.
        Space::new().width(0).into()
    } else {
        send_or_cancel(tab, t)
    });
    if !ws && !sse && !grpc {
        bar = bar.push(actions_menu(open_menu == Some(MenuId::UrlActions), t));
    }
    // The environment chip sits a step further out than the other controls.
    bar = bar.push(
        container(env_menu(
            env,
            environments,
            open_menu == Some(MenuId::Environment),
            t,
        ))
        .padding(Padding {
            left: SPACE_MD,
            ..Padding::ZERO
        }),
    );
    let mut outer = column![bar];
    // The per-request timeout sits on its own row under the bar: on the bar
    // itself it (plus the actions menu and env chip) pushed the row past
    // the pane edge at narrow splits, where the URL editor's intrinsic
    // width leaves no room to shrink into. No expanded-URL preview line:
    // `{{variables}}` are coloured in the field itself instead.
    if !ws && !sse && !grpc {
        let mut under = row![timeout_field(tab, t)]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center);
        if tab.custom_method_open || tab.method.is_custom() {
            under = under.push(custom_method_field(tab, t));
        }
        outer = outer.push(container(under).padding(Padding {
            top: 0.0,
            right: SPACE_LG,
            bottom: SPACE_MD,
            left: SPACE_LG,
        }));
    }
    outer.into()
}

fn url_field<'a>(
    lead: Element<'a, Message>,
    tab: &'a RequestTabState,
    settings: &VariableSettings,
    t: &'a Tokens,
) -> Element<'a, Message> {
    // A single-line `text_input`, like Bruno/Postman: it scrolls sideways
    // following the caret, so End/Home, selection and copy reach the far
    // end of a long URL. The old `text_editor` (wrapping off) never
    // scrolled horizontally and the tail was unreachable. Pastes still
    // route through `UrlEdited` first, so curl/HTTPie commands and huge
    // pastes go to import instead of landing in the field.
    let padding = Padding {
        left: SPACE_LG,
        right: SPACE_LG,
        ..Padding::ZERO
    };
    let mut input = text_input(t!("request.url_placeholder").as_ref(), &tab.url)
        .id(URL_EDITOR_ID)
        .on_input(|v: String| Message::Request(RequestMsg::UrlChanged(v)))
        .on_paste(|v: String| {
            Message::Request(RequestMsg::UrlEdited(
                iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Paste(
                    std::sync::Arc::new(v),
                )),
            ))
        })
        .font(MONO)
        .size(TEXT_MD)
        .padding(padding)
        .width(Length::Fill)
        .style(move |_, _status| text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            icon: t.text_muted,
            placeholder: t.text_subtle,
            value: t.text,
            selection: field::selection(t),
        });
    if !tab.is_websocket() && !tab.is_sse() && !tab.is_grpc() && !tab.url.trim().is_empty() {
        input = input.on_submit(Message::Request(RequestMsg::Send));
    }
    let editor = variables::input(
        input,
        &tab.url,
        MONO,
        TEXT_MD,
        padding,
        settings,
        variables::hover_message,
    );
    let field = container(
        row![
            lead,
            container(editor).center_y(Length::Fill).width(Length::Fill)
        ]
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .height(CONTROL_XL)
    .width(Length::Fill);
    hover_box(field, move |hovered| container::Style {
        background: Some(Background::Color(t.surface)),
        border: Border {
            color: field::field_border(t, Surface::Canvas, hovered),
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    })
}

fn method_menu<'a>(tab: &'a RequestTabState, open: bool, t: &'a Tokens) -> Element<'a, Message> {
    let trigger = iced::widget::button(
        row![
            text(tab.method.as_str())
                .font(MONO)
                .size(TEXT_SM)
                .color(t.method_color(tab.method.as_str())),
            Space::new().width(Length::Fill),
            icons::chevron_down().size(TEXT_SM).color(t.text_muted),
        ]
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .on_press(Message::App(AppMsg::MenuToggled(MenuId::Method)))
    .width(METHOD_WIDTH)
    .height(Length::Fill)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_MD,
        ..Padding::ZERO
    })
    .style(move |_, status| method_trigger_style(t, status, open));
    let panel = open
        .then(|| menu::scrollable_panel(t, method_entries(tab, t), METHOD_WIDTH + SPACE_LG * 4.0));
    row![
        menu::popover(
            trigger,
            panel,
            Align::Start,
            Message::App(AppMsg::MenuDismissed)
        ),
        crate::ui::components::vsep(t, CONTROL_XL - 2.0),
    ]
    .into()
}

fn method_trigger_style(
    t: &Tokens,
    status: iced::widget::button::Status,
    open: bool,
) -> iced::widget::button::Style {
    use iced::widget::button::Status;
    let lit = open || matches!(status, Status::Hovered | Status::Pressed);
    iced::widget::button::Style {
        background: lit.then_some(Background::Color(t.surface_hover)),
        border: Border {
            radius: iced::border::Radius::default().left(RADIUS_SM),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn method_entries<'a>(tab: &RequestTabState, t: &'a Tokens) -> Vec<Entry<'a, Message>> {
    let mut entries: Vec<Entry<'a, Message>> = HttpMethod::all()
        .iter()
        .map(|m| {
            Item::new(
                m.as_str(),
                Message::Request(RequestMsg::MethodChanged(m.clone())),
            )
            .styled(t.on_raised.methods.for_method(m.as_str()), MONO)
            .checked(&tab.method == m)
            .into()
        })
        .collect();
    if tab.method.is_custom() {
        entries.push(
            Item::new(
                tab.method.as_str().to_owned(),
                Message::Request(RequestMsg::CustomMethodOpened),
            )
            .styled(t.on_raised.methods.for_method(tab.method.as_str()), MONO)
            .checked(true)
            .into(),
        );
    }
    entries.push(
        Item::new("Custom…", Message::Request(RequestMsg::CustomMethodOpened))
            .checked(tab.custom_method_open && !tab.method.is_custom())
            .into(),
    );
    entries.push(Entry::Separator);
    entries.extend(protocol_entries(tab, t));
    entries
}

/// The custom-method field, under the URL bar while it is open: type any
/// method token (`PROPFIND`, `PURGE`, `QUERY`, …); a valid one becomes
/// the method at once, an invalid one is named and nothing is sent with it.
fn custom_method_field<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let input = &tab.custom_method_input;
    let valid = input.trim().parse::<HttpMethod>().is_ok();
    let hint: Element<'a, Message> = if input.trim().is_empty() {
        text("Any HTTP method token, e.g. PROPFIND, PURGE, QUERY")
            .size(TEXT_SM)
            .color(t.text_subtle)
            .into()
    } else if valid {
        text(format!("Sends as {}", input.trim().to_ascii_uppercase()))
            .size(TEXT_SM)
            .color(t.status.success)
            .into()
    } else {
        text("Not a valid method: letters, digits and -._~ only, no spaces")
            .size(TEXT_SM)
            .color(t.status.error)
            .into()
    };
    row![
        text("Method").size(TEXT_SM).color(t.text_muted),
        text_input("PROPFIND", input)
            .on_input(|v: String| Message::Request(RequestMsg::CustomMethodChanged(v)))
            .font(MONO)
            .size(TEXT_SM)
            .padding([SPACE_XS + 1.0, SPACE_MD])
            .width(Length::Fixed(160.0))
            .style(move |_, s| field::field_on(t, s, Surface::Canvas)),
        hint,
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center)
    .into()
}

fn protocol_icon<'a>(
    kind: crate::message::RequestKind,
    size: f32,
    t: &'a Tokens,
) -> (Element<'a, Message>, iced::Color) {
    use crate::message::RequestKind;
    match kind {
        RequestKind::Http => {
            let color = t.methods.get;
            (icons::globe().size(size).color(color).into(), color)
        }
        RequestKind::WebSocket => {
            let color = t.accent_text;
            (icons::ws_element(size, color), color)
        }
        RequestKind::Sse => {
            let color = t.methods.post;
            (icons::sse_element(size, color), color)
        }
        RequestKind::Grpc => {
            let color = t.methods.put;
            (icons::grpc_element(size, color), color)
        }
    }
}

/// The protocol kinds, for switching this tab between HTTP, WS,
/// SSE and gRPC (the URL scheme is rewritten, the host stays).
fn protocol_entries<'a>(tab: &RequestTabState, t: &'a Tokens) -> Vec<Entry<'a, Message>> {
    crate::message::RequestKind::ALL
        .iter()
        .map(|kind| {
            let (icon, color) = protocol_icon(*kind, 14.0, t);
            Item::new(
                kind.label(),
                Message::Request(RequestMsg::ProtocolChanged(*kind)),
            )
            .lead(icon)
            .styled(color, MONO)
            .checked(tab.kind() == *kind)
            .into()
        })
        .collect()
}

/// The `WS`/`SSE`/`gRPC` lead of a non-HTTP tab: a menu button, so the tab
/// can be converted back to HTTP (or to another protocol) from here.
fn kind_badge<'a>(
    tab: &'a RequestTabState,
    open: bool,
    t: &'a Tokens,
    label: &'a str,
    kind: crate::message::RequestKind,
) -> Element<'a, Message> {
    let (icon, color) = protocol_icon(kind, 13.0, t);
    let trigger = iced::widget::button(
        row![
            icon,
            text(label).font(MONO).size(TEXT_SM).color(color),
            Space::new().width(Length::Fill),
            icons::chevron_down().size(TEXT_SM).color(t.text_muted),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .on_press(Message::App(AppMsg::MenuToggled(MenuId::Method)))
    .width(METHOD_WIDTH)
    .height(Length::Fill)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_MD,
        ..Padding::ZERO
    })
    .style(move |_, status| method_trigger_style(t, status, open));
    let panel = open.then(|| {
        menu::scrollable_panel(t, protocol_entries(tab, t), METHOD_WIDTH + SPACE_LG * 4.0)
    });
    row![
        menu::popover(
            trigger,
            panel,
            Align::Start,
            Message::App(AppMsg::MenuDismissed)
        ),
        crate::ui::components::vsep(t, CONTROL_XL - 2.0),
    ]
    .into()
}

fn send_or_cancel<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let hero = |label, variant| {
        crate::ui::components::button::fixed(t, label, variant, Size::Hero, Size::Hero.min_width())
    };
    if tab.is_loading {
        let cancel = t!("request.cancel").to_string();
        return tooltip(
            t,
            hero(cancel.clone(), Variant::Secondary).on_press(Message::Request(RequestMsg::Abort)),
            cancel,
            crate::ui::settings::shortcuts::active_display("close_dialog"),
        );
    }
    let ready = !tab.url.trim().is_empty();
    let send = t!("request.send").to_string();
    tooltip(
        t,
        hero(send.clone(), Variant::Primary)
            .on_press_maybe(ready.then_some(Message::Request(RequestMsg::Send))),
        send,
        crate::ui::settings::shortcuts::active_display("send_request"),
    )
}

/// The per-request timeout: empty uses the app-wide default from Settings.
fn timeout_field<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let field: iced::widget::TextInput<'a, Message> = text_input(
        t!("request.timeout_placeholder").as_ref(),
        &tab.timeout_input,
    )
    .on_input(|v: String| Message::Request(RequestMsg::TimeoutEdited(v)))
    .size(TEXT_SM)
    .padding([SPACE_XS + 1.0, SPACE_MD])
    .width(TIMEOUT_WIDTH)
    .style(move |_, s| field::field_on(t, s, Surface::Canvas));
    tooltip(t, field, t!("request.timeout_tip").to_string(), None)
}

fn sse_action<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let (label, variant, msg) = if tab.sse.connected {
        (
            t!("request.disconnect").to_string(),
            Variant::Secondary,
            Some(Message::Sse(SseMsg::Disconnect)),
        )
    } else if tab.sse.connecting {
        (t!("request.connecting").to_string(), Variant::Primary, None)
    } else {
        (
            t!("request.connect").to_string(),
            Variant::Primary,
            Some(Message::Sse(SseMsg::Connect)),
        )
    };
    button(t, label, variant, Size::Hero)
        .on_press_maybe(msg)
        .into()
}

fn ws_action<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let (label, variant, msg) = if tab.ws.connected {
        (
            t!("request.disconnect").to_string(),
            Variant::Secondary,
            Some(RequestMsg::WsDisconnect),
        )
    } else if tab.ws.connecting {
        (t!("request.connecting").to_string(), Variant::Primary, None)
    } else {
        (
            t!("request.connect").to_string(),
            Variant::Primary,
            Some(RequestMsg::WsConnect),
        )
    };
    button(t, label, variant, Size::Hero)
        .on_press_maybe(msg.map(Message::Request))
        .into()
}

fn actions_menu(open: bool, t: &Tokens) -> Element<'_, Message> {
    let trigger = icon_button_toggled(t, icons::ellipsis(), IconSize::Large, open)
        .on_press(Message::App(AppMsg::MenuToggled(MenuId::UrlActions)));
    let panel = open.then(|| {
        menu::panel(
            t,
            vec![
                Item::new(
                    t!("request.actions.import_curl").to_string(),
                    Message::Request(RequestMsg::OpenImportDialog),
                )
                .icon(icons::import())
                .shortcut(
                    crate::ui::settings::shortcuts::active_display("import_curl")
                        .unwrap_or_default(),
                )
                .into(),
                Item::new(
                    t!("dialog.copy_as_curl").to_string(),
                    Message::Request(RequestMsg::ExportCurl),
                )
                .icon(icons::curl())
                .shortcut(
                    crate::ui::settings::shortcuts::active_display("copy_as_curl")
                        .unwrap_or_default(),
                )
                .into(),
            ],
            MENU_WIDTH,
        )
    });
    tooltip(
        t,
        menu::popover(
            trigger,
            panel,
            Align::End,
            Message::App(AppMsg::MenuDismissed),
        ),
        t!("request.actions.tooltip").to_string(),
        None,
    )
}

fn env_menu<'a>(
    env: Option<&'a AppEnvironment>,
    environments: &[&'a AppEnvironment],
    open: bool,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let (dot, name) = match env {
        Some(e) => (t.status.success, e.name.clone()),
        None => (t.text_subtle, t!("request.env.none").to_string()),
    };
    let trigger = iced::widget::button(
        row![
            status_dot::dot(dot),
            text(name).size(TEXT_SM),
            icons::chevron_down().size(TEXT_SM).color(t.text_muted),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .on_press(Message::App(AppMsg::MenuToggled(MenuId::Environment)))
    .height(CONTROL_XL)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_MD,
        ..Padding::ZERO
    })
    .style(move |_, status| env_chip_style(t, status, open));
    let panel = open.then(|| {
        menu::scrollable_panel_with_footer(
            t,
            env_entries(env, environments),
            env_footer_entries(),
            MENU_WIDTH,
        )
    });
    let popover = menu::popover(
        trigger,
        panel,
        Align::End,
        Message::App(AppMsg::MenuDismissed),
    );
    if open {
        // No trigger tooltip while the menu is open: the bubble
        // floats exactly where the panel opens, so it painted a
        // dark strip over the panel's top rows (the "dropdown
        // partly black after scrolling" report — the bubble stayed
        // while its text was covered by the panel).
        popover
    } else {
        tooltip(t, popover, t!("request.env.label").to_string(), None)
    }
}

fn env_chip_style(
    t: &Tokens,
    status: iced::widget::button::Status,
    open: bool,
) -> iced::widget::button::Style {
    use iced::widget::button::Status;
    let lit = open || matches!(status, Status::Hovered | Status::Pressed);
    iced::widget::button::Style {
        background: lit.then_some(Background::Color(t.hover)),
        text_color: t.text,
        border: Border {
            color: t.border,
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    }
}

fn env_entries<'a>(
    active: Option<&AppEnvironment>,
    environments: &[&'a AppEnvironment],
) -> Vec<Entry<'a, Message>> {
    let select = |id: &str| Message::Sidebar(SidebarMsg::EnvironmentSelected(id.to_owned()));
    let mut entries: Vec<Entry<'a, Message>> = environments
        .iter()
        .map(|e| {
            Item::new(e.name.as_str(), select(&e.id))
                .checked(active.is_some_and(|a| a.id == e.id))
                .into()
        })
        .collect();
    entries.push(
        Item::new(t!("request.env.none").to_string(), select(""))
            .checked(active.is_none())
            .into(),
    );
    entries
}

fn env_footer_entries<'a>() -> Vec<Entry<'a, Message>> {
    vec![
        Entry::Separator,
        Item::new(
            t!("request.env.manage").to_string(),
            Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::Environments)),
        )
        .icon(icons::environments())
        .into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(id: &str, name: &str) -> AppEnvironment {
        AppEnvironment {
            id: id.to_owned(),
            name: name.to_owned(),
            variables: std::collections::HashMap::new(),
            is_active: false,
            var_meta: Default::default(),
            extends: None,
        }
    }

    #[test]
    fn the_environment_menu_lists_each_environment_then_none_and_manage() {
        let envs = [env("a", "Local"), env("b", "Staging")];
        assert_eq!(env_entries(Some(&envs[0]), &[&envs[0], &envs[1]]).len(), 3);
        assert_eq!(env_footer_entries().len(), 2);
    }
}
