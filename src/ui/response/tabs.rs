//! The response pane's tab bar.

use std::sync::OnceLock;

use crate::i18n::t;

use crate::message::{AppMsg, MenuId, Message, ResponseMsg, ResponseTab};
use crate::state::tabs::RequestTabState;
use crate::ui::components::tab_bar::{Tab, TabBar};
use crate::ui::theme::Tokens;

const TABS: [ResponseTab; 4] = [
    ResponseTab::Body,
    ResponseTab::Headers,
    ResponseTab::Cookies,
    ResponseTab::Tests,
];

/// `Tab::new` borrows its label for `'static`, but `t!` returns an owned
/// string, so each locale's label is leaked once into these cells.
static TAB_LABELS_EN: [OnceLock<&'static str>; 4] = [
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
];
static TAB_LABELS_ID: [OnceLock<&'static str>; 4] = [
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
];

fn tab_label(kind: &ResponseTab) -> &'static str {
    let index = match kind {
        ResponseTab::Body => 0,
        ResponseTab::Headers => 1,
        ResponseTab::Cookies => 2,
        ResponseTab::Tests => 3,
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
                ResponseTab::Body => t!("response.tab.body").to_string(),
                ResponseTab::Headers => t!("response.tab.headers").to_string(),
                ResponseTab::Cookies => t!("response.tab.cookies").to_string(),
                ResponseTab::Tests => t!("response.tab.tests").to_string(),
            }
            .into_boxed_str(),
        )
    })
}

/// The bar with the pane's tabs; `trailing` goes at its end.
pub fn bar<'a>(
    tab: &'a RequestTabState,
    t: &'a Tokens,
    open_menu: Option<MenuId>,
) -> TabBar<'a, Message> {
    TABS.iter().fold(
        TabBar::new(t).overflow(
            open_menu == Some(MenuId::ResponseTabsOverflow),
            Message::App(AppMsg::MenuToggled(MenuId::ResponseTabsOverflow)),
            Message::App(AppMsg::MenuDismissed),
        ),
        |bar, kind| {
            bar.tab(
                Tab::new(
                    tab_label(kind),
                    Message::Response(ResponseMsg::TabSelected(kind.clone())),
                )
                .active(&tab.active_response_tab == kind)
                .count(count(tab, kind))
                .dot(tests_dot(tab, kind, t)),
            )
        },
    )
}

fn count(tab: &RequestTabState, kind: &ResponseTab) -> usize {
    let headers = || {
        tab.response
            .as_ref()
            .filter(|r| r.status != 0)
            .map(|r| &r.headers)
    };
    match kind {
        ResponseTab::Headers => headers().map_or(0, std::collections::HashMap::len),
        ResponseTab::Cookies => headers().map_or(0, |h| {
            h.keys()
                .filter(|k| k.eq_ignore_ascii_case("set-cookie"))
                .count()
        }),
        ResponseTab::Tests => tab.test_results.len() + tab.assertion_results.len(),
        ResponseTab::Body => 0,
    }
}

/// Green when every test passed, red when any failed or a script errored.
fn tests_dot(tab: &RequestTabState, kind: &ResponseTab, t: &Tokens) -> Option<iced::Color> {
    if *kind != ResponseTab::Tests
        || (tab.test_results.is_empty()
            && tab.assertion_results.is_empty()
            && tab.script_error.is_none())
    {
        return None;
    }
    Some(
        if tab.script_error.is_some()
            || tab.test_results.iter().any(|r| !r.passed)
            || tab.assertion_results.iter().any(|r| !r.passed)
        {
            t.status.error
        } else {
            t.status.success
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_error_marks_the_tests_tab_even_with_no_tests() {
        let t = crate::ui::theme::Palette::tokens();
        let mut tab = RequestTabState::new();
        assert_eq!(tests_dot(&tab, &ResponseTab::Tests, t), None);
        tab.script_error = Some("Test script error: boom".into());
        assert_eq!(
            tests_dot(&tab, &ResponseTab::Tests, t),
            Some(t.status.error)
        );
        assert_eq!(tests_dot(&tab, &ResponseTab::Body, t), None);
    }
}
