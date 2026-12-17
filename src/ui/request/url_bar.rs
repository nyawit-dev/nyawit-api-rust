//! The URL row: one 36 px field holding the method menu and the URL, then
//! Send (or Cancel), the "…" menu for import and cURL export, and the
//! environment chip.

use std::ops::Range;

use iced::advanced::text::highlighter::{Format, Highlighter};
use iced::widget::{Space, column, container, row, text, text_editor, text_input};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use rust_i18n::t;

use crate::domain::environment::AppEnvironment;
use crate::domain::request::HttpMethod;
use crate::message::{AppMsg, MenuId, Message, RequestMsg, SidebarMsg, SidebarPanel, SseMsg};
use crate::state::tabs::RequestTabState;
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::hover_box::hover_box;
use crate::ui::components::icon_button::{IconSize, icon_button_toggled};
use crate::ui::components::menu::{self, Align, Entry, Item};
use crate::ui::components::tooltip::shortcut;
use crate::ui::components::{Surface, field, status_dot, tooltip};
use crate::ui::icons;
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
    resolved_env: Option<&AppEnvironment>,
    environments: &[&'a AppEnvironment],
    open_menu: Option<MenuId>,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let ws = tab.is_websocket();
    let sse = tab.is_sse();
    let grpc = tab.is_grpc();
    let lead: Element<'a, Message> = if ws {
        kind_badge(tab, open_menu == Some(MenuId::Method), t, "WS")
    } else if sse {
        kind_badge(tab, open_menu == Some(MenuId::Method), t, "SSE")
    } else if grpc {
        kind_badge(tab, open_menu == Some(MenuId::Method), t, "gRPC")
    } else {
        method_menu(tab, open_menu == Some(MenuId::Method), t)
    };
    let mut bar = row![url_field(lead, tab, resolved_env, t)]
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
        outer = outer.push(container(timeout_field(tab, t)).padding(Padding {
            top: 0.0,
            right: SPACE_LG,
            bottom: SPACE_MD,
            left: SPACE_LG,
        }));
    }
    if sse {
        // The feed under the bar; the main area (layout) still shows the
        // request/response panes behind it.
        outer = outer.push(
            container(crate::ui::request::sse::view(tab))
                .height(360)
                .width(Length::Fill),
        );
    }
    if grpc {
        // The panel under the bar, like the SSE feed.
        outer = outer.push(
            container(crate::ui::request::grpc::view(tab))
                .height(440)
                .width(Length::Fill),
        );
    }
    outer.into()
}

fn url_field<'a>(
    lead: Element<'a, Message>,
    tab: &'a RequestTabState,
    env: Option<&AppEnvironment>,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let editor = text_editor(&tab.url_editor)
        .id(URL_EDITOR_ID)
        .placeholder(t!("request.url_placeholder").to_string())
        .on_action(|action| Message::Request(RequestMsg::UrlEdited(action)))
        .font(MONO)
        .size(TEXT_MD)
        .height(Length::Shrink)
        .padding([0.0, SPACE_LG])
        .wrapping(iced_core::text::Wrapping::None)
        .highlight_with::<Variables>(variable_settings(env, t), |color, _theme| Format {
            color: Some(*color),
            font: None,
        })
        .style(move |_, _| editor_style(t));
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

fn editor_style(t: &Tokens) -> text_editor::Style {
    text_editor::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        placeholder: t.text_subtle,
        value: t.text,
        selection: field::selection(t),
    }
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
    let panel = open.then(|| menu::panel(t, method_entries(tab, t), METHOD_WIDTH + SPACE_LG * 4.0));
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
    entries.push(Entry::Separator);
    entries.extend(protocol_entries(tab));
    entries
}

/// The protocol kinds, for switching this tab between HTTP, WebSocket,
/// SSE and gRPC (the URL scheme is rewritten, the host stays).
fn protocol_entries<'a>(tab: &RequestTabState) -> Vec<Entry<'a, Message>> {
    crate::message::RequestKind::ALL
        .iter()
        .map(|kind| {
            Item::new(
                kind.label(),
                Message::Request(RequestMsg::ProtocolChanged(*kind)),
            )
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
) -> Element<'a, Message> {
    let trigger = iced::widget::button(
        row![
            text(label).font(MONO).size(TEXT_SM).color(t.accent_text),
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
    let panel = open.then(|| menu::panel(t, protocol_entries(tab), METHOD_WIDTH + SPACE_LG * 4.0));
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
            Some("Esc".to_owned()),
        );
    }
    let ready = !tab.url.trim().is_empty();
    let send = t!("request.send").to_string();
    tooltip(
        t,
        hero(send.clone(), Variant::Primary)
            .on_press_maybe(ready.then_some(Message::Request(RequestMsg::Send))),
        send,
        Some(shortcut("Enter")),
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
                .shortcut(shortcut("I"))
                .into(),
                Item::new(
                    t!("dialog.copy_as_curl").to_string(),
                    Message::Request(RequestMsg::ExportCurl),
                )
                .icon(icons::curl())
                .shortcut(shortcut("E"))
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
    let panel = open.then(|| menu::panel(t, env_entries(env, environments), MENU_WIDTH));
    tooltip(
        t,
        menu::popover(
            trigger,
            panel,
            Align::End,
            Message::App(AppMsg::MenuDismissed),
        ),
        t!("request.env.label").to_string(),
        None,
    )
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
    entries.push(Entry::Separator);
    entries.push(
        Item::new(
            t!("request.env.manage").to_string(),
            Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::Environments)),
        )
        .icon(icons::environments())
        .into(),
    );
    entries
}

/// Colouring for `{{variables}}` in the URL field: a name the resolved
/// environment (workspace global, the collection's own environments,
/// or the active one — what a send would use) or a dynamic token
/// resolves gets the accent, an unknown name the error colour, so a
/// typo is visible before sending.
#[derive(Debug, Clone, PartialEq)]
struct VariableSettings {
    resolved: Color,
    unresolved: Color,
    names: Vec<String>,
}

fn variable_settings(env: Option<&AppEnvironment>, t: &Tokens) -> VariableSettings {
    let mut names: Vec<String> =
        env.map_or_else(Vec::new, |env| env.variables.keys().cloned().collect());
    names.sort();
    VariableSettings {
        resolved: t.accent_text,
        unresolved: t.status.error,
        names,
    }
}

/// `{{name}}` spans in `line` with whether `name` resolves; mirrors the
/// template engine: whitespace inside the braces is ignored, a name holds
/// no braces, unclosed braces stay plain.
fn variable_spans(line: &str, names: &[String]) -> Vec<(Range<usize>, bool)> {
    const DYNAMIC: [&str; 6] = [
        "$guid",
        "$uuid",
        "$timestamp",
        "$timestampMs",
        "$randomInt",
        "$randomString",
    ];
    let mut spans = Vec::new();
    let mut rest = line;
    let mut base = 0usize;
    while let Some(open) = rest.find("{{") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else { break };
        let inner = &after[..close];
        if inner.contains('{') || inner.contains('}') {
            // Not a placeholder; keep scanning past this opening.
            base += open + 2;
            rest = after;
            continue;
        }
        let name = inner.trim();
        let resolved = DYNAMIC.contains(&name) || names.iter().any(|known| known == name);
        spans.push((base + open..base + open + 2 + close + 2, resolved));
        base += open + 2 + close + 2;
        rest = &rest[open + 2 + close + 2..];
    }
    spans
}

struct Variables {
    settings: VariableSettings,
    line: usize,
}

impl Highlighter for Variables {
    type Settings = VariableSettings;
    type Highlight = Color;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, Color)>;

    fn new(settings: &Self::Settings) -> Self {
        Self {
            settings: settings.clone(),
            line: 0,
        }
    }

    fn update(&mut self, settings: &Self::Settings) {
        self.settings = settings.clone();
        self.line = 0;
    }

    fn change_line(&mut self, line: usize) {
        self.line = self.line.min(line);
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        self.line += 1;
        variable_spans(line, &self.settings.names)
            .into_iter()
            .map(|(range, resolved)| {
                (
                    range,
                    if resolved {
                        self.settings.resolved
                    } else {
                        self.settings.unresolved
                    },
                )
            })
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn current_line(&self) -> usize {
        self.line
    }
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
    fn variables_are_spanned_and_classified_by_resolution() {
        let names = vec!["url".to_owned()];
        assert_eq!(
            variable_spans("{{url}}/api/{{missing}}/{{$guid}}", &names),
            vec![(0..7, true), (12..23, false), (24..33, true)]
        );
        assert_eq!(variable_spans("{{ url }}", &names), vec![(0..9, true)]);
        assert!(variable_spans("{{unclosed", &names).is_empty());
        assert!(variable_spans("plain", &names).is_empty());
    }

    #[test]
    fn the_environment_menu_lists_each_environment_then_none_and_manage() {
        let envs = [env("a", "Local"), env("b", "Staging")];
        assert_eq!(env_entries(Some(&envs[0]), &[&envs[0], &envs[1]]).len(), 5);
    }
}
