//! Git, divided as `IntelliJ` / Android Studio divide it — never all
//! in one menu:
//!
//! * the sidebar is the **Commit window** only: the grouped changes
//!   with their checkboxes, the commit message, Commit and Commit and
//!   Push (plus one slim row naming the active repository, the target
//!   of the commit; clicking it opens the Repositories tab);
//! * the **Git tool window** along the bottom ([`bottom`]) holds the
//!   Log graph with the selected commit's files, and the repositories;
//! * the **branch widget** lives in the status bar and opens the
//!   branch popup ([`branch_popup`]) above it;
//! * **Push / Pull** are dialogs ([`dialog`]) asked from the status
//!   bar, and a conflicted file opens its resolution dialog
//!   ([`conflict_dialog`]) from the Conflicts group;
//! * a file's **diff** is an editor tab ([`changes::diff_tab_view`]).

pub(crate) mod bottom;
pub(crate) mod changes;
mod manage;
mod prompts;
mod repos;

pub(crate) use prompts::{conflict_dialog, dialog};
pub(crate) use repos::branch_popup;

use iced::widget::{Space, column, container, row, text, text_input};
use iced::{Alignment, Background, Element, Length, Padding};

use crate::app::AppState;
use crate::message::{GitMsg, Message};
use crate::ui::components::button::{Size, Variant, button, button_with_icon};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{field, hairline, scroll, tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_SM, HAIRLINE, ICON_SM, SPACE_LG, SPACE_MD, SPACE_XS, TAB_STRIP_HEIGHT, TEXT_CAPTION,
    TEXT_LG, TEXT_SM, Tokens, UI_FONT_MEDIUM,
};

/// The commit message box, focused when a switch prompt sends the user to
/// commit first.
pub const COMMIT_INPUT_ID: &str = "git-commit-message";
/// Widget id of the Git sidebar scrollable, so scroll position is restored
/// when switching back from another panel.
pub const GIT_LIST_ID: &str = "sidebar-git-list";

pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    // IntelliJ's Commit window, fitted to the sidebar: which repository
    // the commit lands in, the grouped changes, then the message with
    // Commit and Commit and Push. The Log, branches, push/pull and
    // conflict settling live in their own places (see the module docs).
    let sections = column![
        prompts::warnings(state, t),
        repository_row(state, t),
        changes::changes(state, t),
        commit_box(state, t),
    ]
    .padding(Padding {
        bottom: SPACE_LG,
        ..Padding::ZERO
    });
    column![
        header(state, t),
        hairline(t),
        scroll::vertical(t, sections)
            .id(GIT_LIST_ID)
            .on_scroll(|v| {
                Message::Sidebar(crate::message::SidebarMsg::GitScrolled(
                    v.absolute_offset().y,
                ))
            })
            .height(Length::Fill),
    ]
    .height(Length::Fill)
    .into()
}

/// The one slim row naming the repository a commit would land in.
/// Clicking it opens the Git window's Repositories tab, where the
/// active repository is switched — the Commit window itself carries
/// no repository management.
fn repository_row<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let repo_name = if let Some(id) = state.git_active_repo.strip_prefix("collection:") {
        state
            .collections
            .iter()
            .find(|c| c.id == id)
            .map_or(crate::i18n::tr("Collection"), |c| c.name.as_str())
    } else if state.git_active_repo == crate::services::repos::WORKSPACE_ID {
        crate::i18n::tr("Workspace")
    } else {
        state
            .git_repos
            .iter()
            .find(|r| r.id == state.git_active_repo)
            .map_or(crate::i18n::tr("Local"), |r| r.name.as_str())
    };
    let row_el = iced::widget::button(
        row![
            icons::folder_git().size(ICON_SM).color(t.text_muted),
            text(repo_name)
                .size(TEXT_SM)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            text(crate::i18n::tr(
                if state.git_active_repo.starts_with("collection:") {
                    "Collection"
                } else if state.git_active_repo == crate::services::repos::WORKSPACE_ID {
                    "Workspace"
                } else {
                    "Repository"
                },
            ))
            .size(crate::ui::theme::TEXT_CAPTION)
            .color(t.text_subtle),
            Space::new().width(Length::Fill),
            icons::chevron_right()
                .size(TEXT_CAPTION)
                .color(t.text_muted),
        ]
        .spacing(SPACE_XS + 2.0)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([SPACE_XS, SPACE_LG])
    .style(move |_, status| {
        use iced::widget::button::Status;
        iced::widget::button::Style {
            background: matches!(status, Status::Hovered | Status::Pressed)
                .then_some(Background::Color(t.hover)),
            text_color: t.text,
            ..Default::default()
        }
    })
    .on_press(Message::Git(GitMsg::SelectGitBottomTab(
        crate::state::git::GitBottomTab::Repositories,
    )));
    tooltip::tooltip(
        t,
        row_el,
        "Repository this commit lands in — click to switch",
        None,
    )
}

fn header<'a>(state: &AppState, t: &'static Tokens) -> Element<'a, Message> {
    let status: Element<'a, Message> = if state.git.jobs.is_busy() {
        text(crate::i18n::tr("Working…"))
            .size(TEXT_SM)
            .color(t.text_muted)
            .into()
    } else {
        Space::new().into()
    };
    let refresh =
        icon_button(t, icons::refresh(), IconSize::Small).on_press(Message::Git(GitMsg::Refresh));
    container(
        row![
            text(crate::i18n::tr("Commit"))
                .size(TEXT_LG)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            status,
            tooltip::tooltip(t, refresh, "Refresh", None),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .height(TAB_STRIP_HEIGHT - HAIRLINE)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_MD,
        ..Padding::ZERO
    })
    .align_y(Alignment::Center)
    .into()
}

/// The commit message and its buttons, under the changes, as in
/// `IntelliJ`'s Commit window.
fn commit_box<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let status = state.git_status.as_ref();
    let busy = state.git.jobs.is_busy();
    let message = text_input(crate::i18n::tr("Commit message"), &state.git_commit_message)
        .id(COMMIT_INPUT_ID)
        .on_input(|v| Message::Git(GitMsg::CommitMessageChanged(v)))
        .on_submit_maybe((!busy).then_some(Message::Git(GitMsg::Commit)))
        .size(TEXT_SM)
        .padding([SPACE_XS + 2.0, SPACE_MD])
        .style(move |_, s| field::field(t, s));
    let ready = !busy && !state.git_commit_message.trim().is_empty();
    let staged = status.map_or(0, |s| crate::state::git::staged_count(&s.changes));
    let commit = button_with_icon(
        t,
        icons::check(),
        crate::state::git::commit_label(staged),
        Variant::Primary,
        Size::Regular,
    )
    .on_press_maybe(ready.then_some(Message::Git(GitMsg::Commit)))
    .width(Length::Fill);
    let has_remote = status.is_some_and(|s| s.remote_url.is_some());
    let commit_and_push = tooltip::tooltip(
        t,
        button(t, "Commit and Push", Variant::Secondary, Size::Regular)
            .on_press_maybe((ready && has_remote).then_some(Message::Git(GitMsg::CommitAndPush)))
            .width(Length::Fill),
        if has_remote {
            "Commit, then send it to the remote"
        } else {
            "Set a remote first to push"
        },
        None,
    );

    container(
        column![
            message,
            // Stacked full-width: side by side, "Commit (1 staged)" and
            // "Commit and Push" wrap to two lines in a narrow sidebar.
            commit,
            commit_and_push,
            author(state, t),
        ]
        .spacing(SPACE_MD),
    )
    .padding([SPACE_MD, SPACE_LG])
    .into()
}

/// Who the commit will be made as, by the lookup the commit itself uses.
fn author<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let open_settings = Message::Settings(crate::message::SettingsMsg::PageSelected(
        crate::ui::settings::Page::Git,
    ));
    let identity = crate::state::git::commit_identity(
        &state.git_user_name,
        &state.git_user_email,
        state.git.repo_identity.as_ref(),
    );
    match identity {
        Some(identity) => iced::widget::button(
            text(crate::i18n::tr_format(
                "Committing as {name} <{email}>",
                &[
                    ("name", identity.name.clone()),
                    ("email", identity.email.clone()),
                ],
            ))
            .size(TEXT_CAPTION)
            .color(t.text_subtle),
        )
        .padding(0)
        .style(iced::widget::button::text)
        .on_press(open_settings)
        .into(),
        None => button(
            t,
            "Set your name and email to commit",
            Variant::Ghost,
            Size::Compact,
        )
        .on_press(open_settings)
        .into(),
    }
}

/// "↑2 ↓1", "Up to date" — the status bar's ahead/behind label.
pub(crate) fn sync_counts(ahead: usize, behind: usize) -> String {
    match (ahead, behind) {
        (0, 0) => crate::i18n::tr("Up to date").to_owned(),
        (a, 0) => format!("↑{a}"),
        (0, b) => format!("↓{b}"),
        (a, b) => format!("↑{a} ↓{b}"),
    }
}

/// A section title with an optional count: "Changes 5".
fn section<'a>(
    t: &'static Tokens,
    title: &'static str,
    count: Option<usize>,
    end: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut head = row![
        text(crate::i18n::tr(title))
            .size(TEXT_CAPTION)
            .font(UI_FONT_MEDIUM)
            .color(t.text_muted)
    ]
    .spacing(SPACE_XS + 2.0)
    .align_y(Alignment::Center);
    if let Some(n) = count {
        head = head.push(text(n.to_string()).size(TEXT_CAPTION).color(t.text_subtle));
    }
    head = head.push(Space::new().width(Length::Fill));
    if let Some(end) = end {
        head = head.push(end);
    }
    container(head)
        .height(CONTROL_SM + SPACE_MD)
        .padding(Padding {
            left: SPACE_LG,
            right: SPACE_MD,
            top: SPACE_MD,
            ..Padding::ZERO
        })
        .align_y(Alignment::Center)
        .into()
}

#[cfg(test)]
mod tests {
    use super::sync_counts;

    #[test]
    fn sync_counts_read_naturally() {
        assert_eq!(sync_counts(0, 0), "Up to date");
        assert_eq!(sync_counts(2, 0), "↑2");
        assert_eq!(sync_counts(0, 3), "↓3");
        assert_eq!(sync_counts(1, 4), "↑1 ↓4");
    }
}
