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
