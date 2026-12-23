//! The request pane's tab bar. On the Body tab its end holds the Format
//! action and the body-type menu, so the body starts right under the bar.

use std::sync::OnceLock;

use iced::widget::{row, text};
use iced::{Alignment, Element};

use crate::i18n::t;

use crate::domain::request::{BodyType, RawBodyType};
use crate::message::{AppMsg, MenuId, Message, RequestMsg, RequestTab};
use crate::state::tabs::RequestTabState;
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::icon_button::IconSize;
use crate::ui::components::menu::{self, Align, Entry, Item};
use crate::ui::components::tab_bar::{Tab, TabBar};
use crate::ui::components::{icon_button, tooltip};
use crate::ui::icons;
use crate::ui::theme::{SPACE_XS, TEXT_SM, Tokens};

const TABS: [RequestTab; 8] = [
    RequestTab::Params,
    RequestTab::Headers,
    RequestTab::Body,
    RequestTab::Auth,
    RequestTab::Assert,
    RequestTab::Scripts,
    RequestTab::Docs,
    RequestTab::Settings,
];

/// `Tab::new` borrows its label for `'static`, but `t!` returns an owned
/// string, so each locale's label is leaked once into these cells.
static TAB_LABELS_EN: [OnceLock<&'static str>; 8] = [
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
];
static TAB_LABELS_ID: [OnceLock<&'static str>; 8] = [
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
];

fn tab_label(kind: &RequestTab) -> &'static str {
    // Docs/Settings keep English names, as Bruno labels them; the
    // WebSocket variant exists for other surfaces.
    let index = match kind {
        RequestTab::Params => 0,
        RequestTab::Headers => 1,
        RequestTab::Body => 2,
        RequestTab::Auth => 3,
        RequestTab::Assert => 4,
        RequestTab::Scripts => 5,
        RequestTab::Docs => return "Docs",
        RequestTab::Settings => return "Settings",
        RequestTab::WebSocket => return "WebSocket",
    };
    let indonesian = crate::state::session::normalize_locale(crate::i18n::locale()) == "id";
    let cells = if indonesian {
        &TAB_LABELS_ID
    } else {
        &TAB_LABELS_EN
    };
    cells[index].get_or_init(|| {
        Box::leak(
            match kind {
                RequestTab::Params => t!("request.tab.params").to_string(),
                RequestTab::Headers => t!("request.tab.headers").to_string(),
                RequestTab::Body => t!("request.tab.body").to_string(),
                RequestTab::Auth => t!("request.tab.auth").to_string(),
                RequestTab::Assert => t!("request.tab.assert").to_string(),
                RequestTab::Scripts => t!("request.tab.scripts").to_string(),
                // Unreachable: the index match above returns for these.
                RequestTab::Docs | RequestTab::Settings | RequestTab::WebSocket => {
                    unreachable!()
                }
            }
            .into_boxed_str(),
        )
    })
}

/// Postman's body types, in Postman's order.
const BODY_TYPES: [BodyType; 6] = BodyType::ALL;

/// Width of the body-type menu panel (x-www-form-urlencoded fits whole).
const BODY_MENU_WIDTH: f32 = 240.0;

pub fn view<'a>(
    tab: &'a RequestTabState,
    t: &'a Tokens,
    open_menu: Option<MenuId>,
) -> Element<'a, Message> {
    let bar = TABS.iter().fold(
        TabBar::new(t).overflow(
            open_menu == Some(MenuId::RequestTabsOverflow),
            Message::App(AppMsg::MenuToggled(MenuId::RequestTabsOverflow)),
            Message::App(AppMsg::MenuDismissed),
        ),
        |bar, kind| {
            bar.tab(
                Tab::new(
                    tab_label(kind),
                    Message::Request(RequestMsg::TabSelected(kind.clone())),
                )
                .active(&tab.active_request_tab == kind)
                .count(count(tab, kind)),
            )
        },
    );
    match tab.active_request_tab {
        RequestTab::Body => {
            bar.trailing(body_controls(tab, t, open_menu == Some(MenuId::BodyType)))
        }
        RequestTab::Params => bar.trailing(bulk_toggle(
            t,
            tab.params_bulk.is_some(),
            RequestMsg::ParamsBulkToggle,
        )),
        RequestTab::Headers => bar.trailing(bulk_toggle(
            t,
            tab.headers_bulk.is_some(),
            RequestMsg::HeadersBulkToggle,
        )),
        _ => bar,
    }
    .into()
}

/// The rows that will be sent, by the request's own rules: a param needs a
/// key or a value (`?=v` counts), a header needs a name.
fn count(tab: &RequestTabState, kind: &RequestTab) -> usize {
    match kind {
        RequestTab::Params => tab
            .params
            .iter()
            .filter(|p| p.enabled && !p.is_blank())
            .count(),
        RequestTab::Headers => tab
            .headers
            .iter()
            .filter(|h| h.enabled && !h.key.is_empty())
            .count(),
        RequestTab::Assert => tab.assertions.iter().filter(|a| a.enabled).count(),
        // Bruno marks a Docs tab that holds documentation with a dot;
        // the count badge is this bar's nearest equivalent.
        RequestTab::Docs => usize::from(!tab.docs.trim().is_empty()),
        RequestTab::Settings => tab.tags.len(),
        _ => 0,
    }
}

fn bulk_toggle(t: &Tokens, bulk: bool, msg: RequestMsg) -> Element<'_, Message> {
    let label = if bulk {
        t!("request.tab.table_view").to_string()
    } else {
        t!("request.tab.bulk_edit").to_string()
    };
    button(t, label, Variant::Ghost, Size::Compact)
        .on_press(Message::Request(msg))
        .into()
}

fn body_controls<'a>(
    tab: &'a RequestTabState,
    t: &'a Tokens,
    menu_open: bool,
) -> Element<'a, Message> {
    let mut controls = row![].spacing(SPACE_XS).align_y(Alignment::Center);
    if tab.body_type == BodyType::Raw(RawBodyType::Json) {
        controls = controls.push(tooltip(
            t,
            icon_button(t, icons::braces(), IconSize::Small)
                .on_press(Message::Request(RequestMsg::FormatBody)),
            "Format JSON",
            None,
        ));
    }
    controls.push(body_type_menu(tab, t, menu_open)).into()
}

fn body_type_menu<'a>(tab: &'a RequestTabState, t: &'a Tokens, open: bool) -> Element<'a, Message> {
    let trigger = menu::trigger(t, text(body_type_label(tab.body_type)).size(TEXT_SM), open)
        .on_press(Message::App(AppMsg::MenuToggled(MenuId::BodyType)));
    let panel = open.then(|| menu::panel(t, body_type_entries(tab), BODY_MENU_WIDTH));
    tooltip(
        t,
        menu::popover(
            trigger,
            panel,
            Align::End,
            Message::App(AppMsg::MenuDismissed),
        ),
        t!("request.body_type.label").to_string(),
        None,
    )
}

fn body_type_entries<'a>(tab: &RequestTabState) -> Vec<Entry<'a, Message>> {
    let mut entries: Vec<Entry<'a, Message>> = BODY_TYPES
        .iter()
        .map(|kind| {
            // Picking raw again keeps the raw content type already chosen.
            let picked = match (kind, tab.body_type) {
                (BodyType::Raw(_), BodyType::Raw(current)) => BodyType::Raw(current),
                _ => *kind,
            };
            Item::new(
                body_type_label(*kind),
                Message::Request(RequestMsg::BodyTypeChanged(picked)),
            )
            .checked(tab.body_type == *kind || (kind.is_raw() && tab.body_type.is_raw()))
            .into()
        })
        .collect();
    if tab.body_type.is_raw() {
        entries.push(Entry::Separator);
        entries.push(
            Item::new(
                t!("request.body_type.indent_tabs").to_string(),
                Message::Request(RequestMsg::ToggleBodyIndentStyle),
            )
            .checked(tab.body_indent_tabs)
            .into(),
        );
    }
    entries
}

/// The Postman name; a raw body also names its content type, so the
/// trigger never just says "raw" about a JSON body.
pub fn body_type_label(kind: BodyType) -> String {
    match kind {
        BodyType::Raw(raw) => format!("raw · {}", raw.content_type()),
        other => other.label().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_rows_that_will_be_sent() {
        let mut tab = RequestTabState::new();
        let row = |key: &str, enabled| crate::domain::request::KeyValue {
            id: key.to_owned(),
            key: key.to_owned(),
            value: String::new(),
            enabled,
        };
        tab.params = vec![row("page", true), row("", true), row("off", false)];
        assert_eq!(count(&tab, &RequestTab::Params), 1);
        assert_eq!(count(&tab, &RequestTab::Body), 0);
    }

    #[test]
    fn body_types_are_postmans_and_the_indent_toggle_only_for_raw() {
        let labels: Vec<&str> = BODY_TYPES.iter().map(|kind| kind.label()).collect();
        assert_eq!(
            labels,
            [
                "none",
                "form-data",
                "x-www-form-urlencoded",
                "raw",
                "binary",
                "GraphQL"
            ]
        );
        assert_eq!(
            body_type_label(BodyType::Raw(RawBodyType::Xml)),
            "raw · application/xml"
        );
        let mut tab = RequestTabState::new();
        tab.body_type = BodyType::FormData;
        assert_eq!(body_type_entries(&tab).len(), BODY_TYPES.len());
        tab.body_type = BodyType::Raw(RawBodyType::Json);
        assert_eq!(body_type_entries(&tab).len(), BODY_TYPES.len() + 2);
    }
}
