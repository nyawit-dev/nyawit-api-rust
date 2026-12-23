//! Git's questions as dialogs of their own, apart from the Commit
//! panel: Push and Pull (triggered from the status bar, as in
//! `IntelliJ`), the other confirmations before anything that can't be
//! undone, and the conflict resolution dialog a conflicted file opens.

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::app::AppState;
use crate::message::{GitMsg, Message};
use crate::state::git::GitPrompt;
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::menu::panel_style;
use crate::ui::theme::{
    MONO, RADIUS_SM, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_CAPTION, TEXT_SM,
    TEXT_XL, Tokens, UI_FONT_MEDIUM,
};

use super::changes::change_label;

/// Changed files named in the switch prompt; the rest are counted.
const CHANGES_NAMED: usize = 5;

/// The open Git question as a modal dialog, if one is waiting. Push
/// and Pull land here too: the status bar asks, this dialog answers,
/// and the Commit panel stays a commit panel.
pub fn dialog<'a>(state: &'a AppState, t: &'static Tokens) -> Option<Element<'a, Message>> {
    let busy = state.git.jobs.is_busy();
    let (title, body, actions): (&'static str, Element<'a, Message>, Element<'a, Message>) =
        match &state.git.prompt {
            None => return None,
            Some(GitPrompt::Init {
                path,
                entries,
                enclosing,
            }) => {
                let mut body = column![
                    text(path.display().to_string())
                        .size(TEXT_CAPTION)
                        .font(MONO)
                        .color(t.text_muted),
                    text(init_note(*entries)).size(TEXT_SM).color(t.text_muted),
                ]
                .spacing(SPACE_XS);
                let mut actions = row![
                    button(t, "Initialize", Variant::Primary, Size::Compact)
                        .on_press_maybe((!busy).then_some(Message::Git(GitMsg::ConfirmInit))),
                    button(t, "Cancel", Variant::Ghost, Size::Compact)
                        .on_press(Message::Git(GitMsg::DismissPrompt)),
                ]
                .spacing(SPACE_XS);
                if let Some(root) = enclosing {
                    body = body.push(
                        text(crate::i18n::tr_format(
                            "It is inside the repository at {path}.",
                            &[("path", root.display().to_string())],
                        ))
                        .size(TEXT_SM)
                        .color(t.text_muted),
                    );
                    actions = actions.push(
                        button(t, "Open that repository", Variant::Secondary, Size::Compact)
                            .on_press(Message::Git(GitMsg::FolderPicked(Some(root.clone())))),
                    );
                }
                (
                    "Initialize a Git repository here?",
                    body.into(),
                    actions.into(),
                )
            }
            Some(GitPrompt::Switch {
                branch, changes, ..
            }) => {
                let names: Vec<String> = changes
                    .iter()
                    .take(CHANGES_NAMED)
                    .map(|path| {
                        change_label(path, &state.collections, &state.sidebar.git_removed_names)
                    })
                    .collect();
                let body = column![
                    text(switch_note(branch, changes.len(), &names))
                        .size(TEXT_SM)
                        .color(t.text_muted)
                ];
                let actions = row![
                    button(t, "Commit first", Variant::Primary, Size::Compact)
                        .on_press(Message::Git(GitMsg::DismissPrompt)),
                    button(t, "Discard changes", Variant::Secondary, Size::Compact).on_press_maybe(
                        (!busy).then_some(Message::Git(GitMsg::DiscardAndSwitch(branch.clone())))
                    ),
                ]
                .spacing(SPACE_XS);
                ("Uncommitted changes", body.into(), actions.into())
            }
            Some(GitPrompt::RemoveRepo {
                id,
                name,
                collections,
            }) => {
                let confirm = |keep_collections| {
                    (!busy).then(|| {
                        Message::Git(GitMsg::ConfirmRemoveRepo {
                            id: id.clone(),
                            keep_collections,
                        })
                    })
                };
                let note = crate::i18n::tr_format(
                    "Its folder and history stay on disk. {collections} collection(s) from {name} are in your workspace: keep them outside git, or remove them too?",
                    &[
                        ("collections", collections.to_string()),
                        ("name", name.clone()),
                    ],
                );
                let actions = row![
                    button(t, "Keep collections", Variant::Primary, Size::Compact)
                        .on_press_maybe(confirm(true)),
                    button(t, "Remove them too", Variant::Secondary, Size::Compact)
                        .on_press_maybe(confirm(false)),
                    button(t, "Cancel", Variant::Ghost, Size::Compact)
                        .on_press(Message::Git(GitMsg::DismissPrompt)),
                ]
                .spacing(SPACE_XS);
                (
                    "Remove this repository from Nyawit API?",
                    text(note).size(TEXT_SM).color(t.text_muted).into(),
                    actions.into(),
                )
            }
            Some(GitPrompt::Discard { path, .. }) => {
                let label =
                    change_label(path, &state.collections, &state.sidebar.git_removed_names);
                let body = column![
                    text(label).size(TEXT_SM).color(t.text),
                    text(path.clone())
                        .size(TEXT_CAPTION)
                        .font(MONO)
                        .color(t.text_muted),
                    text(crate::i18n::tr(
                        "Its uncommitted changes are thrown away. This can't be undone."
                    ))
                    .size(TEXT_SM)
                    .color(t.text_muted),
                ]
                .spacing(SPACE_XS);
                let actions = row![
                    button(t, "Discard", Variant::Danger, Size::Compact)
                        .on_press_maybe((!busy).then_some(Message::Git(GitMsg::ConfirmDiscard))),
                    button(t, "Cancel", Variant::Ghost, Size::Compact)
                        .on_press(Message::Git(GitMsg::DismissPrompt)),
                ]
                .spacing(SPACE_XS);
                ("Discard this file's changes?", body.into(), actions.into())
            }
            Some(GitPrompt::Push {
                branch,
                ahead,
                behind,
                ..
            }) => {
                let body = column![
                    text(push_note(branch, *ahead, *behind))
                        .size(TEXT_SM)
                        .color(t.text_muted)
                ]
                .spacing(SPACE_XS);
                let mut actions = row![].spacing(SPACE_XS);
                if *behind > 0 {
                    actions = actions.push(
                        button(t, "Pull first", Variant::Primary, Size::Compact)
                            .on_press_maybe((!busy).then_some(Message::Git(GitMsg::AskPull))),
                    );
                    actions = actions.push(
                        button(t, "Push anyway", Variant::Secondary, Size::Compact)
                            .on_press_maybe((!busy).then_some(Message::Git(GitMsg::ConfirmPush))),
                    );
                } else {
                    actions = actions.push(
                        button(t, "Push", Variant::Primary, Size::Compact)
                            .on_press_maybe((!busy).then_some(Message::Git(GitMsg::ConfirmPush))),
                    );
                }
                actions = actions.push(
                    button(t, "Cancel", Variant::Ghost, Size::Compact)
                        .on_press(Message::Git(GitMsg::DismissPrompt)),
                );
                ("Push to the remote?", body.into(), actions.into())
            }
            Some(GitPrompt::Pull {
                branch,
                ahead,
                behind,
                uncommitted,
                ..
            }) => {
                let names: Vec<String> = uncommitted
                    .iter()
                    .take(CHANGES_NAMED)
                    .map(|path| {
                        change_label(path, &state.collections, &state.sidebar.git_removed_names)
                    })
                    .collect();
                let body = column![
                    text(pull_note(
                        branch,
                        *ahead,
                        *behind,
                        uncommitted.len(),
                        &names,
                    ))
                    .size(TEXT_SM)
                    .color(t.text_muted)
                ]
                .spacing(SPACE_XS);
                let actions = row![
                    button(t, "Pull", Variant::Primary, Size::Compact)
                        .on_press_maybe((!busy).then_some(Message::Git(GitMsg::ConfirmPull))),
                    button(t, "Cancel", Variant::Ghost, Size::Compact)
                        .on_press(Message::Git(GitMsg::DismissPrompt)),
                ]
                .spacing(SPACE_XS);
                ("Pull from the remote?", body.into(), actions.into())
            }
        };
    Some(modal(
        t,
        title,
        body,
        actions,
        Message::Git(GitMsg::DismissPrompt),
        DIALOG_WIDTH,
    ))
}

/// A centred modal card on the shared modal plumbing (scrim click and
/// Esc dismiss, nothing underneath takes the press).
fn modal<'a>(
    t: &'static Tokens,
    title: &'static str,
    body: Element<'a, Message>,
    actions: Element<'a, Message>,
    dismiss: Message,
    width: f32,
) -> Element<'a, Message> {
    let content = column![
        text(crate::i18n::tr(title))
            .size(TEXT_XL)
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        body,
        row![Space::new().width(Length::Fill), actions]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
    ]
    .spacing(SPACE_XL);
    let card = container(content)
        .width(width)
        .padding(Padding {
            top: SPACE_XL,
            right: SPACE_2XL,
            bottom: SPACE_XL,
            left: SPACE_2XL,
        })
        .style(move |_| panel_style(t));
    crate::ui::widgets::overlay::modal_layer(card, dismiss, move |card| {
        container(column![
            Space::new().height(Length::FillPortion(11)),
            row![
                Space::new().width(Length::Fill),
                card,
                Space::new().width(Length::Fill)
            ],
            Space::new().height(Length::FillPortion(17)),
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.scrim)),
            ..Default::default()
        })
        .into()
    })
}

const DIALOG_WIDTH: f32 = 480.0;
const CONFLICT_WIDTH: f32 = 760.0;

/// What pushing will do, in plain words.
fn push_note(branch: &str, ahead: usize, behind: usize) -> String {
    if behind > 0 {
        crate::i18n::tr_format(
            "The remote's {branch} has {behind} commit(s) you don't have yet, and you have {ahead} it doesn't. Pull first so both sides combine; pushing now will most likely be refused.",
            &[
                ("branch", branch.to_owned()),
                ("behind", behind.to_string()),
                ("ahead", ahead.to_string()),
            ],
        )
    } else {
        crate::i18n::tr_format(
            "Send {ahead} commit(s) on {branch} to the remote. Anyone pulling afterwards gets them.",
            &[("ahead", ahead.to_string()), ("branch", branch.to_owned())],
        )
    }
}

/// What pulling will do, and which uncommitted files it could collide
/// with, in plain words.
fn pull_note(
    branch: &str,
    ahead: usize,
    behind: usize,
    uncommitted: usize,
    names: &[String],
) -> String {
    let mut note = crate::i18n::tr_format(
        "Bring {behind} new commit(s) on {branch} from the remote into your workspace.",
        &[
            ("behind", behind.to_string()),
            ("branch", branch.to_owned()),
        ],
    );
    if ahead > 0 {
        note.push_str(&crate::i18n::tr_format(
            " Your {ahead} local commit(s) stay; both sides combine.",
            &[("ahead", ahead.to_string())],
        ));
    }
    if uncommitted > 0 {
        let more = uncommitted.saturating_sub(names.len());
        let listed = match more {
            0 => names.join(", "),
            n => crate::i18n::tr_format(
                "{names} and {count} more",
                &[("names", names.join(", ")), ("count", n.to_string())],
            ),
        };
        note.push_str(&crate::i18n::tr_format(" You also have {uncommitted} uncommitted change(s) ({listed}). If the remote changed the same files, you will be asked which version to keep — nothing is overwritten silently.", &[("uncommitted", uncommitted.to_string()), ("listed", listed)]));
    }
    note
}

/// The resolution dialog for the one conflicted file the user clicked
/// in the Conflicts group: what happened in plain words, my version
/// beside theirs, and the three ways out. The Commit panel only lists
/// the group; settling lives here, as `IntelliJ` opens its merge tool.
pub fn conflict_dialog<'a>(
    state: &'a AppState,
    t: &'static Tokens,
) -> Option<Element<'a, Message>> {
    let path = state.git.conflict_dialog.as_ref()?;
    let conflict = state.git.conflicts.iter().find(|c| &c.path == path)?;
    let busy = state.git.jobs.is_busy();
    let label = change_label(
        &conflict.path,
        &state.collections,
        &state.sidebar.git_removed_names,
    );
    let explain = match (&conflict.ours, &conflict.theirs) {
        (Some(_), None) => {
            "You changed this file, but the other side deleted it. Keep yours, or accept the deletion?"
        }
        (None, Some(_)) => {
            "You deleted this file, but the other side changed it. Keep your deletion, or take their version?"
        }
        _ if conflict.hunks > 1 => {
            "Both sides changed this file in several places. Pick which version wins, or keep both one after the other."
        }
        _ => {
            "Both sides changed this file. Pick which version wins, or keep both one after the other."
        }
    };
    let resolve = |resolution: crate::services::vcs::Resolution| {
        (!busy).then(|| {
            Message::Git(GitMsg::ResolveConflict {
                path: conflict.path.clone(),
                resolution,
            })
        })
    };
    let remaining = state.git.conflicts.len();
    let footer_note = if remaining > 1 {
        crate::i18n::tr_format(
            "{remaining} conflicted files. After settling every file, commit to finish combining both sides.",
            &[("remaining", remaining.to_string())],
        )
    } else {
        crate::i18n::tr("After settling this file, commit to finish combining both sides.")
            .to_owned()
    };
    let body = column![
        text(label).size(TEXT_SM).font(UI_FONT_MEDIUM).color(t.text),
        text(conflict.path.clone())
            .size(TEXT_CAPTION)
            .font(MONO)
            .color(t.text_muted),
        text(crate::i18n::tr(explain))
            .size(TEXT_SM)
            .color(t.text_muted),
        row![
            version_pane(t, "Mine", conflict.ours.as_deref()),
            version_pane(t, "Theirs", conflict.theirs.as_deref()),
        ]
        .spacing(SPACE_MD),
        text(footer_note).size(TEXT_SM).color(t.text_muted),
    ]
    .spacing(SPACE_MD);
    let actions = row![
        button(t, "Keep mine", Variant::Primary, Size::Compact)
            .on_press_maybe(resolve(crate::services::vcs::Resolution::Ours)),
        button(t, "Use theirs", Variant::Secondary, Size::Compact)
            .on_press_maybe(resolve(crate::services::vcs::Resolution::Theirs)),
        button(t, "Keep both", Variant::Ghost, Size::Compact)
            .on_press_maybe(resolve(crate::services::vcs::Resolution::Both)),
        button(t, "Cancel", Variant::Ghost, Size::Compact)
            .on_press(Message::Git(GitMsg::CloseConflict)),
    ]
    .spacing(SPACE_XS);
    Some(modal(
        t,
        "Conflict — your decision needed",
        body.into(),
        actions.into(),
        Message::Git(GitMsg::CloseConflict),
        CONFLICT_WIDTH,
    ))
}

/// One side of a conflict, capped so a huge file stays a preview.
fn version_pane<'a>(
    t: &'static Tokens,
    title: &'static str,
    content: Option<&str>,
) -> Element<'a, Message> {
    let preview: String = match content {
        Some(content) => {
            crate::services::format::head_capped(content, CONFLICT_PREVIEW_BYTES).to_owned()
        }
        None => crate::i18n::tr("(deleted on this side)").to_owned(),
    };
    let body = container(
        crate::ui::components::scroll::vertical(
            t,
            container(
                text(preview)
                    .size(TEXT_CAPTION)
                    .font(MONO)
                    .color(t.text_muted),
            )
            .padding(SPACE_MD),
        )
        .height(Length::Fill),
    )
    .height(CONFLICT_PANE_HEIGHT)
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.surface)),
        border: Border {
            color: t.border,
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    });
    column![
        text(crate::i18n::tr(title))
            .size(TEXT_CAPTION)
            .font(UI_FONT_MEDIUM)
            .color(t.text_muted),
        body,
    ]
    .spacing(SPACE_XS)
    .width(Length::Fill)
    .into()
}

const CONFLICT_PANE_HEIGHT: f32 = 220.0;
const CONFLICT_PREVIEW_BYTES: usize = 8 * 1024;

/// What initialising will do to a folder holding `entries` entries.
fn init_note(entries: usize) -> String {
    match entries {
        0 => crate::i18n::tr(
            "The folder is empty. Nyawit API adds a .git folder and one file per collection.",
        )
        .to_owned(),
        n => crate::i18n::tr_format(
            "The folder is not empty: it holds {n} item(s). Nyawit API adds a .git folder and one file per collection next to them, and never changes files it didn't write.",
            &[("n", n.to_string())],
        ),
    }
}

fn switch_note(branch: &str, count: usize, names: &[String]) -> String {
    let more = count.saturating_sub(names.len());
    let listed = match more {
        0 => names.join(", "),
        n => crate::i18n::tr_format(
            "{names} and {count} more",
            &[("names", names.join(", ")), ("count", n.to_string())],
        ),
    };
    crate::i18n::tr_format(
        "Switching to {branch} would overwrite {count} uncommitted change(s): {listed}. Commit them first, or discard them and switch.",
        &[
            ("branch", branch.to_owned()),
            ("count", count.to_string()),
            ("listed", listed.to_owned()),
        ],
    )
}

pub fn warnings<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    if state.git.warnings.is_empty() {
        return Space::new().into();
    }
    let lines = state
        .git
        .warnings
        .iter()
        .fold(column![].spacing(SPACE_XS), |list, line| {
            list.push(text(line.as_str()).size(TEXT_SM).color(t.status.warning))
        });
    container(lines)
        .padding([SPACE_XS, SPACE_LG])
        .width(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_folder_is_called_out_before_initialising() {
        assert!(init_note(0).starts_with("The folder is empty"));
        let note = init_note(12);
        assert!(
            note.contains("not empty") && note.contains("12 item(s)"),
            "{note}"
        );
    }

    #[test]
    fn the_switch_prompt_names_the_changes() {
        let names = vec!["Storefront API".to_owned(), "Auth".to_owned()];
        assert_eq!(
            switch_note("feature", 2, &names),
            "Switching to feature would overwrite 2 uncommitted change(s): Storefront API, Auth. Commit them first, or discard them and switch."
        );
        assert!(switch_note("main", 9, &names).contains("Storefront API, Auth and 7 more"));
    }

    #[test]
    fn push_and_pull_notes_say_what_happens() {
        assert!(push_note("main", 2, 0).starts_with("Send 2 commit(s) on main"));
        let behind = push_note("main", 1, 3);
        assert!(behind.contains("3 commit(s) you don't have"), "{behind}");
        assert!(behind.contains("Pull first"), "{behind}");
        let pull = pull_note("main", 1, 2, 0, &[]);
        assert!(pull.contains("Bring 2 new commit(s)"), "{pull}");
        assert!(pull.contains("Your 1 local commit(s) stay"), "{pull}");
        let risky = pull_note("main", 0, 1, 7, &["Login".to_owned(), "Auth".to_owned()]);
        assert!(risky.contains("7 uncommitted change(s)"), "{risky}");
        assert!(risky.contains("Login, Auth and 5 more"), "{risky}");
        assert!(risky.contains("nothing is overwritten silently"), "{risky}");
    }

    #[test]
    fn prompts_render() {
        let dir = crate::test_support::TempDir::new("git-prompts");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let t = state.tokens();
        state.git.prompt = Some(GitPrompt::Init {
            path: dir.path().to_path_buf(),
            entries: 3,
            enclosing: None,
        });
        assert!(dialog(&state, t).is_some());
        state.git.prompt = Some(GitPrompt::Switch {
            repo: "local".into(),
            generation: 0,
            branch: "feature".into(),
            changes: vec!["col-1.json".into()],
        });
        assert!(dialog(&state, t).is_some());
        state.git.prompt = Some(GitPrompt::RemoveRepo {
            id: "r".into(),
            name: "API".into(),
            collections: 2,
        });
        assert!(dialog(&state, t).is_some());
        state.git.prompt = Some(GitPrompt::Discard {
            repo: "local".into(),
            generation: 0,
            path: "collections/Acme/auth/login.yml".into(),
        });
        assert!(dialog(&state, t).is_some());
        state.git.prompt = Some(GitPrompt::Push {
            repo: "local".into(),
            generation: 0,
            branch: "main".into(),
            ahead: 2,
            behind: 1,
        });
        assert!(dialog(&state, t).is_some());
        state.git.prompt = Some(GitPrompt::Pull {
            repo: "local".into(),
            generation: 0,
            branch: "main".into(),
            ahead: 1,
            behind: 2,
            uncommitted: vec!["collections/Acme/login.yml".into()],
        });
        assert!(dialog(&state, t).is_some());
        state.git.prompt = None;
        state
            .git
            .conflicts
            .push(crate::services::vcs::ConflictedFile {
                path: "collections/Acme/login.yml".into(),
                ours: Some("url: mine".into()),
                theirs: Some("url: theirs".into()),
                base: None,
                working: None,
                hunks: 1,
            });
        assert!(conflict_dialog(&state, t).is_none(), "closed until clicked");
        state.git.conflict_dialog = Some("collections/Acme/login.yml".into());
        assert!(conflict_dialog(&state, t).is_some());
        state.git.warnings.push("x.json can't be read".into());
        let _ = warnings(&state, t);
    }
}
