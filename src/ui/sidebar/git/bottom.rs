//! The Git tool window along the bottom of the app, after `IntelliJ`'s
//! (Alt+9): the Log tab with its branch graph and the selected
//! commit's files, and a Repositories tab. It opens and closes from
//! the status bar and never stacks inside the Commit panel.

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Background, Element, Length, Padding};

use crate::app::AppState;
use crate::message::{GitMsg, LayoutMsg, Message};
use crate::state::git::{GIT_LOG_DEFAULT_HEIGHT, GitBottomTab, clamp_git_log_height};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{hairline, tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_CAPTION, TEXT_SM, Tokens, UI_FONT_MEDIUM,
};

use super::{changes, manage, repos};

const HEADER_HEIGHT: f32 = 34.0;

/// The bottom Git tool window, when open.
pub fn view(state: &AppState) -> Option<Element<'_, Message>> {
    if !state.git.log_open {
        return None;
    }
    let t = state.tokens();
    let body: Element<'_, Message> = match state.git.bottom_tab {
        GitBottomTab::Log => {
            iced::widget::responsive(move |size| changes::history(state, t, size.width)).into()
        }
        GitBottomTab::Repositories => repos::repositories(state, t),
        GitBottomTab::Manage => manage::view(state, t),
    };
    let height = clamp_git_log_height(state.git.log_height.unwrap_or(GIT_LOG_DEFAULT_HEIGHT));
    // The top edge is the drag handle (it draws the hairline itself),
    // as the sidebar's edge is; the height it reports is remembered
    // in the session.
    Some(
        column![
            crate::ui::widgets::bottom_splitter::bottom_splitter(t, height, |px| {
                Message::Layout(LayoutMsg::GitLogResized(px))
            }),
            container(column![header(state, t), hairline(t), body].height(Length::Fill))
                .height(height)
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.canvas)),
                    ..Default::default()
                }),
        ]
        .into(),
    )
}

fn header<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let idle = !state.git.jobs.is_busy();
    let mut head = row![
        text(crate::i18n::tr("Git"))
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        tab(t, "Log", GitBottomTab::Log, state.git.bottom_tab),
        tab(
            t,
            "Repositories",
            GitBottomTab::Repositories,
            state.git.bottom_tab
        ),
        tab(t, "Manage", GitBottomTab::Manage, state.git.bottom_tab),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if state.git.bottom_tab == GitBottomTab::Log {
        head = head.push(
            text(crate::i18n::tr_format(
                "{count} commits",
                &[("count", state.git_log.len().to_string())],
            ))
            .size(TEXT_CAPTION)
            .color(t.text_subtle),
        );
    }
    if state.git.jobs.is_busy() {
        head = head.push(
            text(crate::i18n::tr("Working…"))
                .size(TEXT_SM)
                .color(t.text_muted),
        );
    }
    head = head.push(Space::new().width(Length::Fill));
    // Fetch lives with the Log, as in IntelliJ's Git window toolbar;
    // push and pull ask from the status bar.
    if state
        .git_status
        .as_ref()
        .is_some_and(|s| s.remote_url.is_some())
    {
        head = head.push(tooltip::tooltip(
            t,
            icon_button(t, icons::refresh(), IconSize::Small)
                .on_press_maybe(idle.then_some(Message::Git(GitMsg::Fetch))),
            "Fetch",
            None,
        ));
    }
    head = head.push(tooltip::tooltip(
        t,
        icon_button(t, icons::close(), IconSize::Small)
            .on_press(Message::Git(GitMsg::ToggleGitLog)),
        "Close the Git window",
        None,
    ));
    container(head)
        .height(HEADER_HEIGHT)
        .padding(Padding {
            left: SPACE_LG,
            right: SPACE_MD,
            ..Padding::ZERO
        })
        .align_y(Alignment::Center)
        .into()
}

/// One tool-window tab: the open one is filled, the other is a label
/// that opens it.
fn tab(
    t: &'static Tokens,
    label: &'static str,
    tab: GitBottomTab,
    open: GitBottomTab,
) -> Element<'static, Message> {
    let active = tab == open;
    iced::widget::button(
        text(crate::i18n::tr(label))
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM)
            .color(if active { t.text } else { t.text_muted }),
    )
    .padding([SPACE_XS, SPACE_MD])
    .style(move |_, status| {
        use iced::widget::button::Status;
        iced::widget::button::Style {
            background: (active || matches!(status, Status::Hovered | Status::Pressed))
                .then_some(Background::Color(t.hover)),
            text_color: t.text,
            border: iced::Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    })
    .on_press(Message::Git(GitMsg::SelectGitBottomTab(tab)))
    .into()
}
