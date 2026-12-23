//! The collaboration dialogs: merge-conflict resolution (ours vs theirs,
//! side by side) and one request's Git history (commits, preview, restore)
//! with a per-line blame tab.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Background, Border, Element, Length};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{ConflictChoice, Message, WorkspaceMsg};
use crate::state::workspaces::CollabDialog;
use crate::ui::components::button::{Size, Variant, button_on};
use crate::ui::components::{Surface, scroll};
use crate::ui::theme::{
    HAIRLINE, MONO, RADIUS_SM, SPACE_MD, SPACE_XS, TEXT_CAPTION, TEXT_MD, TEXT_SM, Tokens,
    UI_FONT_MEDIUM,
};

use super::locations::translated_label;
use super::{Dialog, cancel, confirm, note, paragraph, title};

const WIDE_COLLAB: f32 = 780.0;
const PANE_HEIGHT: f32 = 240.0;
const LIST_HEIGHT: f32 = 132.0;

pub(in crate::ui::layout) fn collab_dialog(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(dialog) = &state.collab_dialog else {
        return Space::new().into();
    };
    let close = Message::Workspace(WorkspaceMsg::CollabClosed);
    match dialog {
        CollabDialog::Conflicts {
            files,
            selected,
            error,
        } => {
            let mut list = column![];
            for (index, file) in files.iter().enumerate() {
                let marker = if index == *selected { "● " } else { "○ " };
                let hunks = if file.hunks > 0 {
                    format!(
                        " ({} hunk{})",
                        file.hunks,
                        if file.hunks == 1 { "" } else { "s" }
                    )
                } else {
                    t!("dialog.conflict_deleted_one_side").to_string()
                };
                list = list.push(choice_row(
                    t,
                    format!("{marker}{}{hunks}", file.path),
                    index == *selected,
                    Message::Workspace(WorkspaceMsg::ConflictSelected(index)),
                ));
            }
            let current = files.get(*selected);
            let panes = match current {
                Some(file) => row![
                    pane(t, t!("dialog.ours_pane").to_string(), file.ours.as_deref()),
                    pane(
                        t,
                        t!("dialog.theirs_pane").to_string(),
                        file.theirs.as_deref()
                    ),
                ]
                .spacing(SPACE_MD),
                None => row![],
            };
            let mut body = column![
                paragraph(
                    t,
                    format!(
                        "{} file(s) conflict. Pick a side per file; the resolved file is \
                         written and staged, then commit to finish the merge.",
                        files.len()
                    ),
                ),
                Space::new().height(SPACE_MD),
                scroll::hidden(t, list).height(LIST_HEIGHT.min(36.0 * files.len() as f32)),
                Space::new().height(SPACE_MD),
                panes,
            ];
            if let Some(error) = error {
                body = body.push(note(error.clone(), t.on_raised.status.error));
            }
            let resolve = |choice| Message::Workspace(WorkspaceMsg::ConflictResolve(choice));
            Dialog {
                width: WIDE_COLLAB,
                title: title(t, t!("dialog.conflicts_title").to_string()),
                subtitle: None,
                body: body.into(),
                footer: vec![
                    cancel(t, t!("dialog.close").to_string(), close.clone()),
                    button_on(
                        t,
                        Surface::Raised,
                        t!("dialog.keep_both").to_string(),
                        Variant::Secondary,
                        Size::Large,
                    )
                    .on_press(resolve(ConflictChoice::Both))
                    .into(),
                    button_on(
                        t,
                        Surface::Raised,
                        t!("dialog.use_theirs").to_string(),
                        Variant::Secondary,
                        Size::Large,
                    )
                    .on_press(resolve(ConflictChoice::Theirs))
                    .into(),
                    confirm(
                        t,
                        t!("dialog.use_ours").to_string(),
                        resolve(ConflictChoice::Ours),
                    ),
                ],
                dismiss: close,
            }
            .view(t)
        }
        CollabDialog::RequestHistory {
            request_name,
            path,
            commits,
            selected,
            preview,
            blame,
            show_blame,
            error,
        } => {
            let mut body = column![paragraph(t, path.clone()), Space::new().height(SPACE_MD)];
            let toggle = Message::Workspace(WorkspaceMsg::RequestBlameToggled);
            // Clicking the already-active Blame tab reloads it.
            let blame_click = if *show_blame {
                Message::Workspace(WorkspaceMsg::RequestBlameOpened)
            } else {
                toggle.clone()
            };
            let tabs = row![
                tab_button(
                    t,
                    t!("dialog.commits_tab").to_string(),
                    !*show_blame,
                    toggle
                ),
                tab_button(
                    t,
                    t!("dialog.blame_tab").to_string(),
                    *show_blame,
                    blame_click
                ),
            ]
            .spacing(SPACE_XS);
            body = body.push(tabs).push(Space::new().height(SPACE_MD));

            if *show_blame {
                match blame {
                    Some(Ok(lines)) if !lines.is_empty() => {
                        let mut list = column![];
                        for line in lines {
                            let date = chrono::DateTime::from_timestamp(line.timestamp, 0)
                                .map_or_else(Default::default, |when| {
                                    when.format("%Y-%m-%d").to_string()
                                });
                            list = list.push(
                                text(format!(
                                    "{:>4}  {:<8}  {:<14}  {}  {}",
                                    line.line_no, line.short_id, line.author, date, line.text
                                ))
                                .font(MONO)
                                .size(TEXT_CAPTION)
                                .color(t.text_muted),
                            );
                        }
                        body = body
                            .push(translated_label(
                                t,
                                t!("dialog.committed_version_label").to_string(),
                            ))
                            .push(scroll::both(t, list).height(PANE_HEIGHT));
                    }
                    Some(Ok(_)) => {
                        body = body.push(paragraph(t, t!("dialog.blame_empty").to_string()));
                    }
                    Some(Err(e)) => {
                        body = body.push(note(e.clone(), t.on_raised.status.error));
                    }
                    None => {
                        body = body.push(paragraph(t, t!("dialog.loading_blame").to_string()));
                    }
                }
            } else if commits.is_empty() {
                body = body.push(paragraph(t, t!("dialog.no_commits_touching").to_string()));
            } else {
                let mut list = column![];
                for (index, commit) in commits.iter().enumerate() {
                    let marker = if Some(index) == *selected {
                        "● "
                    } else {
                        "○ "
                    };
                    let summary = commit.message.trim().lines().next().unwrap_or_default();
                    list = list.push(choice_row(
                        t,
                        format!(
                            "{marker}{}  {summary}  — {}",
                            &commit.id[..commit.id.len().min(8)],
                            commit.author
                        ),
                        Some(index) == *selected,
                        Message::Workspace(WorkspaceMsg::HistoryCommitSelected(index)),
                    ));
                }
                body = body
                    .push(scroll::hidden(t, list).height(LIST_HEIGHT))
                    .push(Space::new().height(SPACE_MD))
                    .push(translated_label(
                        t,
                        t!("dialog.version_in_commit_label").to_string(),
                    ))
                    .push(pane(
                        t,
                        t!("dialog.preview").to_string(),
                        preview.as_deref(),
                    ));
            }
            if let Some(error) = error {
                body = body.push(note(error.clone(), t.on_raised.status.error));
            }
            Dialog {
                width: WIDE_COLLAB,
                title: title(
                    t,
                    format!("{}{request_name}'", t!("dialog.history_title_prefix")),
                ),
                subtitle: None,
                body: body.into(),
                footer: vec![
                    cancel(t, t!("dialog.close").to_string(), close.clone()),
                    confirm(
                        t,
                        t!("dialog.restore_this_version").to_string(),
                        selected.map(|_| Message::Workspace(WorkspaceMsg::HistoryRestore)),
                    ),
                ],
                dismiss: close,
            }
            .view(t)
        }
    }
}

/// One tab of the request dialog: the active one is filled, the other is a
/// borderless ghost. Both press the same toggle message.
fn tab_button<'a>(
    t: &'static Tokens,
    caption: String,
    active: bool,
    on_press: Message,
) -> Element<'a, Message> {
    button_on(
        t,
        Surface::Raised,
        caption,
        if active {
            Variant::Secondary
        } else {
            Variant::Ghost
        },
        Size::Compact,
    )
    .on_press(on_press)
    .into()
}

/// A selectable list row in a collab dialog.
fn choice_row<'a>(
    t: &'static Tokens,
    text_value: String,
    selected: bool,
    on_press: Message,
) -> Element<'a, Message> {
    button(
        text(text_value)
            .size(TEXT_SM)
            .font(if selected {
                UI_FONT_MEDIUM
            } else {
                crate::ui::theme::UI_FONT
            })
            .color(t.text),
    )
    .on_press(on_press)
    .width(Length::Fill)
    .padding([SPACE_XS + 2.0, SPACE_MD])
    .style(move |_, status| {
        use iced::widget::button::Status;
        iced::widget::button::Style {
            background: (selected || matches!(status, Status::Hovered | Status::Pressed))
                .then_some(Background::Color(t.on_raised.hover)),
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

/// One side of a conflict (or a history preview): a labelled, scrollable
/// mono pane. `None` means that side deleted the file.
fn pane<'a>(t: &'static Tokens, heading: String, content: Option<&'a str>) -> Element<'a, Message> {
    let body: Element<'a, Message> = match content {
        Some(text_value) => scroll::both(
            t,
            container(
                text(text_value.to_owned())
                    .size(TEXT_CAPTION)
                    .font(MONO)
                    .color(t.text_muted),
            )
            .padding(SPACE_MD),
        )
        .height(PANE_HEIGHT)
        .into(),
        None => container(
            text(t!("dialog.deleted_this_side").to_string())
                .size(TEXT_MD)
                .color(t.on_raised.status.error),
        )
        .padding(SPACE_MD)
        .height(PANE_HEIGHT)
        .into(),
    };
    let framed = container(body)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.on_raised.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        });
    column![
        text(heading)
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM)
            .color(t.on_raised.text_muted),
        Space::new().height(SPACE_XS),
        framed,
    ]
    .width(Length::Fill)
    .align_x(Alignment::Start)
    .into()
}
