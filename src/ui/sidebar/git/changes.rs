use std::collections::HashMap;

use iced::widget::{Space, checkbox, column, container, hover, row, text, text_input};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use crate::app::AppState;
use crate::domain::collection::Collection;
use crate::message::{GitMsg, Message};
use crate::services::vcs::FileChange;
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{field, hairline, scroll, tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_SM, HAIRLINE, MONO, RADIUS_XS, ROW_HEIGHT, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_CAPTION,
    TEXT_LG, TEXT_MD, TEXT_SM, Tokens,
};
use crate::ui::tree_label::{Face, Measured};
use nyawit_components::git_graph::{
    GitGraphCommit, GitGraphRow, GitLogGraph, git_elbow_in_points, git_elbow_out_points,
    git_lane_color,
};

use super::section;

/// The git file of the global scripts.
const GLOBAL_SCRIPTS_FILE: &str = "global.yml";
const LEGACY_GLOBAL_SCRIPTS_FILE: &str = "global.json";
/// Rows rendered at once; the Log loads more than this (see the git
/// worker's limit) and search filters the loaded set before this cap.
const COMMITS_SHOWN: usize = 100;
const CHANGES_SHOWN: usize = 80;
const COMMIT_FILES_SHOWN: usize = 80;
/// The Log's Changed Files pane, on the right of the commits.
const COMMIT_FILES_PANE: f32 = 320.0;
/// Hash characters shown per commit.
const SHORT_HASH: usize = 7;
/// Author characters shown per commit before the ellipsis.
const AUTHOR_SHOWN: usize = 20;
const CHECKBOX: f32 = 14.0;
/// The Log graph's lane model, colours and elbow geometry come from
/// the shared `GitLogGraph` component in nyawit-components; this file
/// only draws it with iced quads and lays out the commit columns.
/// Column widths for the commit meta, as in Zed's git graph: the
/// message flexes, date/author/hash keep fixed columns.
const DATE_COLUMN: f32 = 118.0;
const AUTHOR_COLUMN: f32 = 138.0;
const HASH_COLUMN: f32 = 64.0;
/// Branch/tag labels drawn per commit; the rest collapse into `+n`.
const REF_LABELS_SHOWN: usize = 3;

/// What a changed file holds, by name: collection files are named by id,
/// and YAML paths read as the workspace tree they came from —
/// `collections/Acme/auth/login.yml` is "Acme / auth / login".
pub fn change_label(
    path: &str,
    collections: &[Collection],
    removed: &HashMap<String, String>,
) -> String {
    if path == GLOBAL_SCRIPTS_FILE || path == LEGACY_GLOBAL_SCRIPTS_FILE {
        return crate::i18n::tr("Global scripts").to_owned();
    }
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if let [file] = segments.as_slice() {
        let id = strip_yaml(file)
            .or_else(|| file.strip_suffix(".json"))
            .unwrap_or(file);
        if let Some(name) = collections
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.clone())
            .or_else(|| removed.get(id).cloned())
        {
            return name;
        }
    }
    friendly_path(&segments)
}

/// `login.yml` as `login`; `None` for a file that is not YAML.
fn strip_yaml(file: &str) -> Option<&str> {
    file.strip_suffix(".yml")
        .or_else(|| file.strip_suffix(".yaml"))
}

/// A repository path as the tree it names, segment by segment.
fn friendly_path(segments: &[&str]) -> String {
    match segments {
        [] => String::new(),
        ["workspace.yml" | "workspace.yaml"] => crate::i18n::tr("Workspace settings").to_owned(),
        ["opencollection.yml" | "opencollection.yaml"] => {
            crate::i18n::tr("Collection settings").to_owned()
        }
        ["folder.yml" | "folder.yaml"] => crate::i18n::tr("Folder settings").to_owned(),
        ["environments", file] => crate::i18n::tr_format(
            "Environment {name}",
            &[("name", strip_yaml(file).unwrap_or(file).to_owned())],
        ),
        ["collections", collection] => (*collection).to_owned(),
        ["collections", collection, rest @ ..] if !rest.is_empty() => {
            format!("{collection} / {}", friendly_path(rest))
        }
        [prefix @ .., "environments", file] if !prefix.is_empty() => crate::i18n::tr_format(
            "{prefix} / Environment {name}",
            &[
                ("prefix", friendly_path(prefix)),
                ("name", strip_yaml(file).unwrap_or(file).to_owned()),
            ],
        ),
        [prefix @ .., "folder.yml" | "folder.yaml"] if !prefix.is_empty() => {
            crate::i18n::tr_format(
                "{prefix} · folder settings",
                &[("prefix", friendly_path(prefix))],
            )
        }
        [prefix @ .., "opencollection.yml" | "opencollection.yaml"] if !prefix.is_empty() => {
            crate::i18n::tr_format(
                "{prefix} · collection settings",
                &[("prefix", friendly_path(prefix))],
            )
        }
        [prefix @ .., file] => {
            let file = strip_yaml(file).unwrap_or(file);
            if prefix.is_empty() {
                file.to_owned()
            } else {
                format!("{} / {file}", friendly_path(prefix))
            }
        }
    }
}

/// The group a changed file sits in, IntelliJ-style: conflicts first,
/// then one group per collection or folder.
pub fn change_group(change: &FileChange) -> String {
    if change.conflicted {
        return crate::i18n::tr("Conflicts").to_owned();
    }
    let segments: Vec<&str> = change.path.split('/').filter(|s| !s.is_empty()).collect();
    match segments.as_slice() {
        ["collections", collection, ..] => (*collection).to_owned(),
        ["environments", ..] => crate::i18n::tr("Environments").to_owned(),
        [
            "workspace.yml"
            | "workspace.yaml"
            | "opencollection.yml"
            | "opencollection.yaml"
            | ".gitignore"
            | "global.yml"
            | "global.json",
        ] => crate::i18n::tr("Workspace").to_owned(),
        [folder, _, ..] => (*folder).to_owned(),
        _ => crate::i18n::tr("Files").to_owned(),
    }
}

/// Changes grouped in first-seen order, conflicts pulled to the front.
fn grouped(changes: &[FileChange]) -> Vec<(String, Vec<&FileChange>)> {
    let mut groups: Vec<(String, Vec<&FileChange>)> = Vec::new();
    for change in changes {
        let name = change_group(change);
        match groups.iter_mut().find(|(group, _)| *group == name) {
            Some((_, files)) => files.push(change),
            None => groups.push((name, vec![change])),
        }
    }
    groups.sort_by_key(|(name, _)| name != crate::i18n::tr("Conflicts"));
    groups
}

pub fn changes<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let changes = state
        .git_status
        .as_ref()
        .map_or(&[][..], |s| s.changes.as_slice());
    let busy = state.git.jobs.is_busy();
    let actions = (!changes.is_empty()).then(|| {
        let mut actions = row![].spacing(SPACE_XS).align_y(Alignment::Center);
        if changes.iter().any(|c| !c.staged && !c.conflicted) {
            actions = actions.push(
                button(t, "Stage all", Variant::Ghost, Size::Compact)
                    .on_press_maybe((!busy).then_some(Message::Git(GitMsg::StageAll))),
            );
        }
        if changes.iter().any(|c| c.staged) {
            actions = actions.push(
                button(t, "Unstage all", Variant::Ghost, Size::Compact)
                    .on_press_maybe((!busy).then_some(Message::Git(GitMsg::UnstageAll))),
            );
        }
        actions.into()
    });
    let mut list = column![section(t, "Changes", Some(changes.len()), actions)];
    if changes.is_empty() {
        list = list.push(note(t, "Nothing to commit"));
    }
    let mut shown = 0;
    for (group, files) in grouped(changes) {
        if shown >= CHANGES_SHOWN {
            break;
        }
        list = list.push(group_header(state, t, &group, &files, busy));
        if state.git.collapsed_groups.contains(&group) {
            continue;
        }
        for change in files {
            if shown >= CHANGES_SHOWN {
                break;
            }
            shown += 1;
            list = list.push(change_row(state, t, change, busy));
        }
    }
    if changes.len() > shown && shown >= CHANGES_SHOWN {
        list = list.push(note_owned(
            t,
            crate::i18n::tr_format(
                "… and {count} more",
                &[("count", (changes.len() - shown).to_string())],
            ),
        ));
    }
    list.into()
}

/// A group header: a checkbox staging or unstaging the whole group, the
/// group name folding it shut, and how much of it is staged.
fn group_header<'a>(
    state: &AppState,
    t: &'static Tokens,
    group: &str,
    files: &[&FileChange],
    busy: bool,
) -> Element<'a, Message> {
    let stageable: Vec<String> = files
        .iter()
        .filter(|c| !c.conflicted)
        .map(|c| c.path.clone())
        .collect();
    let staged = files.iter().filter(|c| c.staged).count();
    let all_staged = !stageable.is_empty() && staged == stageable.len();
    let paths = stageable.clone();
    let check = checkbox(all_staged)
        .on_toggle_maybe((!busy && !stageable.is_empty()).then_some({
            move |staged| {
                Message::Git(GitMsg::SetGroupStaged {
                    paths: paths.clone(),
                    staged,
                })
            }
        }))
        .size(CHECKBOX)
        .spacing(0)
        .style(move |_, status| checkbox_style(t, status));
    let collapsed = state.git.collapsed_groups.contains(group);
    let chevron = if collapsed {
        icons::chevron_right()
    } else {
        icons::chevron_down()
    }
    .size(TEXT_CAPTION)
    .color(t.text_muted);
    let name = iced::widget::button(
        row![
            chevron,
            text(group.to_owned())
                .size(TEXT_SM)
                .font(crate::ui::theme::UI_FONT_MEDIUM)
                .color(t.text),
            text(crate::i18n::tr_format(
                "{staged}/{total} staged",
                &[
                    ("staged", staged.to_string()),
                    ("total", files.len().to_string())
                ]
            ))
            .size(TEXT_CAPTION)
            .color(t.text_subtle),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .padding(0)
    .style(iced::widget::button::text)
    .on_press(Message::Git(GitMsg::ToggleGroup(group.to_owned())));
    container(
        row![check, name]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
    )
    .height(ROW_HEIGHT)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_MD,
        top: SPACE_XS,
        ..Padding::ZERO
    })
    .align_y(Alignment::Center)
    .into()
}

/// One changed file: its stage checkbox, state badge and name (clicking
/// the name opens the file's diff in the editor tab), and a discard button. A conflicted
/// file's name opens its resolution dialog instead; it is not staged or
/// discarded here.
fn change_row<'a>(
    state: &AppState,
    t: &'static Tokens,
    change: &FileChange,
    busy: bool,
) -> Element<'a, Message> {
    let path = change.path.clone();
    let check = checkbox(change.staged)
        .on_toggle_maybe((!busy && !change.conflicted).then_some({
            move |staged| {
                Message::Git(GitMsg::SetStaged {
                    path: path.clone(),
                    staged,
                })
            }
        }))
        .size(CHECKBOX)
        .spacing(0)
        .style(move |_, status| checkbox_style(t, status));
    let check = tooltip::tooltip(
        t,
        check,
        if change.conflicted {
            "Changed on both sides — click the name to settle it"
        } else if change.staged {
            "Staged — click to unstage"
        } else {
            "Click to stage"
        },
        None,
    );
    let discard = tooltip::tooltip(
        t,
        icon_button(t, icons::trash(), IconSize::Small).on_press_maybe(
            (!busy && !change.conflicted)
                .then(|| Message::Git(GitMsg::AskDiscard(change.path.clone()))),
        ),
        "Discard changes",
        None,
    );
    // The file whose diff the editor tab shows stays marked, as the
    // selected file in IntelliJ's Commit window does.
    let selected = state
        .git_diff
        .as_ref()
        .is_some_and(|diff| diff.path == change.path);
    container(
        row![
            check,
            badge(t, change),
            name_button(
                state,
                t,
                change,
                CHECKBOX + 2.0 * CONTROL_SM + 3.0 * SPACE_XS + SPACE_MD,
            ),
            discard,
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .height(ROW_HEIGHT)
    .padding(Padding {
        left: SPACE_LG + SPACE_MD,
        right: SPACE_XS,
        ..Padding::ZERO
    })
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: selected.then_some(Background::Color(t.hover)),
        ..Default::default()
    })
    .into()
}

fn name_button<'a>(
    state: &AppState,
    t: &'static Tokens,
    change: &FileChange,
    reserved: f32,
) -> Element<'a, Message> {
    let label = change_label(
        &change.path,
        &state.collections,
        &state.sidebar.git_removed_names,
    );
    let budget = crate::state::session::clamp_sidebar_width(state.sidebar_width)
        - SPACE_LG
        - SPACE_XS
        - reserved;
    let measured = Measured::new(label, TEXT_MD, Face::Regular);
    let fitted = measured.fitted(budget);
    let name = iced::widget::button(
        container(
            text(fitted.unwrap_or_else(|| measured.into_text()))
                .size(TEXT_MD)
                .color(t.text)
                .wrapping(iced_core::text::Wrapping::None),
        )
        .width(Length::Fill)
        .align_x(Alignment::Start),
    )
    .width(Length::Fill)
    .padding(0)
    .style(iced::widget::button::text)
    .on_press(Message::Git(GitMsg::OpenFileDiff(change.path.clone())));
    tooltip::tooltip(t, name, change.path.clone(), None)
}

/// A one-letter change marker: Added, Modified, Deleted, Renamed, or
/// `!` for a file in conflict, with the plain words as its tooltip.
fn badge(t: &'static Tokens, change: &FileChange) -> Element<'static, Message> {
    let (letter, color, words) = if change.conflicted {
        (
            "!",
            t.status.error,
            "Changed on both sides — click the name to settle it",
        )
    } else {
        match change.state.as_str() {
            "new" => ("A", t.status.success, "New file, not in Git yet"),
            "deleted" => ("D", t.status.error, "Deleted"),
            "renamed" => ("R", t.accent_text, "Renamed"),
            _ => ("M", t.status.warning, "Modified"),
        }
    };
    tooltip::tooltip(
        t,
        text(letter)
            .size(TEXT_CAPTION)
            .font(MONO)
            .color(color)
            .width(CONTROL_SM),
        words,
        None,
    )
}

/// How one diff line reads: added, removed, a hunk header, a file
/// header, or context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffLine {
    Added,
    Removed,
    Hunk,
    Header,
    Context,
}

fn diff_line_kind(line: &str) -> DiffLine {
    if line.starts_with("@@") {
        DiffLine::Hunk
    } else if line.starts_with("+++") || line.starts_with("---") {
        DiffLine::Header
    } else if line.starts_with('+') {
        DiffLine::Added
    } else if line.starts_with('-') {
        DiffLine::Removed
    } else if line.starts_with("diff --git")
        || line.starts_with("index ")
        || line.starts_with("new file")
        || line.starts_with("deleted file")
        || line.starts_with("rename ")
        || line.starts_with("similarity ")
        || line.starts_with("Binary files")
        || line.starts_with('\\')
    {
        DiffLine::Header
    } else {
        DiffLine::Context
    }
}

/// The request fields a YAML diff touched, in plain words: "URL",
/// "Method", "Headers"… Read from the keys on changed lines.
fn changed_fields(diff: &str) -> Vec<String> {
    const KNOWN: &[(&str, &str)] = &[
        ("url", "URL"),
        ("method", "Method"),
        ("headers", "Headers"),
        ("params", "Params"),
        ("query", "Params"),
        ("body", "Body"),
        ("auth", "Auth"),
        ("variables", "Variables"),
        ("scripts", "Scripts"),
        ("pre_request_script", "Scripts"),
        ("test_script", "Scripts"),
        ("docs", "Docs"),
        ("description", "Docs"),
        ("tags", "Tags"),
        ("settings", "Settings"),
    ];
    let mut fields: Vec<String> = Vec::new();
    for line in diff.lines() {
        if !matches!(diff_line_kind(line), DiffLine::Added | DiffLine::Removed) {
            continue;
        }
        let body = line[1..].trim_start().trim_start_matches("- ");
        let Some((key, _)) = body.split_once(':') else {
            continue;
        };
        let key = key.trim().trim_matches('"').to_lowercase();
        if key.is_empty() || key.contains(char::is_whitespace) {
            continue;
        }
        // Only the request fields worth naming: a changed header's
        // own name/value keys would drown the summary in noise.
        let Some(label) = KNOWN
            .iter()
            .find(|(known, _)| *known == key)
            .map(|(_, label)| (*label).to_owned())
        else {
            continue;
        };
        if !fields.contains(&label) {
            fields.push(crate::i18n::tr_owned(&label));
        }
        if fields.len() >= 6 {
            break;
        }
    }
    fields
}

/// The Git diff editor tab, after Android Studio's Diff Viewer
/// opened from the Commit window: the file's friendly name and path,
/// the touched request fields, then the committed version read-only
/// on the left and the working copy as a real editor on the right at
/// the main area's full width, removed/added rows tinted, the two
/// sides scrolling together. Editing touches nothing on disk: the
/// header's Save button (or Ctrl+S) writes the file, and until then
/// the header and the tab itself say the edits are unsaved.
pub fn diff_tab_view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let tab = state.tabs.active_tab();
    let path = tab.git_diff_path.as_deref().unwrap_or_default();
    let label = change_label(path, &state.collections, &state.sidebar.git_removed_names);
    let diff = state.git_diff.as_ref().filter(|diff| diff.path == path);
    let fields = diff.map_or_else(Vec::new, |diff| changed_fields(&diff.text));
    let dirty = diff.is_some_and(crate::state::git::GitFileDiff::is_dirty);
    let saving = diff.is_some_and(|diff| diff.saving);
    let editable = diff.is_some_and(|diff| diff.editable);

    let mut title_row = row![
        icons::git_branch().size(TEXT_MD).color(t.text_muted),
        text(label)
            .size(TEXT_LG)
            .font(crate::ui::theme::UI_FONT_MEDIUM)
            .color(t.text),
        text(path.to_owned())
            .size(TEXT_CAPTION)
            .font(MONO)
            .color(t.text_subtle),
        Space::new().width(Length::Fill),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if dirty {
        title_row = title_row.push(
            text(crate::i18n::tr("● Unsaved changes"))
                .size(TEXT_SM)
                .font(crate::ui::theme::UI_FONT_MEDIUM)
                .color(t.status.warning),
        );
    }
    if editable {
        let save = button(
            t,
            if saving { "Saving\u{2026}" } else { "Save" },
            if dirty {
                Variant::Primary
            } else {
                Variant::Secondary
            },
            Size::Compact,
        )
        .on_press_maybe((dirty && !saving).then_some(Message::Git(GitMsg::SaveDiff)));
        title_row = title_row.push(tooltip::tooltip(
            t,
            save,
            crate::i18n::tr("Save this file (Ctrl+S). Editing alone never touches it."),
            None,
        ));
    }
    let mut head = column![title_row].spacing(SPACE_XS);
    if !fields.is_empty() {
        head = head.push(
            text(crate::i18n::tr_format(
                "Changed: {fields}",
                &[("fields", fields.join(", "))],
            ))
            .size(TEXT_SM)
            .color(t.text_muted),
        );
    }
    let header = container(head).padding([SPACE_MD, SPACE_LG]);

    let mut page = column![header, hairline(t)].height(Length::Fill);
    if let Some(diff) = diff {
        if let Some(error) = &diff.error {
            page = page.push(diff_banner(t, error, diff.disk_changed));
            page = page.push(hairline(t));
        } else if let Some(note) = &diff.note {
            page = page.push(diff_note_banner(t, note));
            page = page.push(hairline(t));
        }
    }
    page.push(diff_body(t, diff)).into()
}

/// A refused save, in the tab beside the edits it refused: the
/// reason, and — when the file changed on disk — the three ways out.
fn diff_banner<'a>(t: &'static Tokens, error: &str, disk_changed: bool) -> Element<'a, Message> {
    let mut banner = column![
        row![
            icons::alert_triangle().size(TEXT_MD).color(t.status.error),
            text(error.to_owned())
                .size(TEXT_SM)
                .color(t.text)
                .width(Length::Fill),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Start),
    ]
    .spacing(SPACE_MD);
    if disk_changed {
        banner = banner.push(
            row![
                button(t, "Reload from disk", Variant::Secondary, Size::Compact)
                    .on_press(Message::Git(GitMsg::ReloadDiff)),
                button(t, "Overwrite with my edits", Variant::Danger, Size::Compact)
                    .on_press(Message::Git(GitMsg::SaveDiffOverwrite)),
                button(t, "Cancel", Variant::Ghost, Size::Compact)
                    .on_press(Message::Git(GitMsg::DismissDiffDiskChanged)),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    }
    container(banner)
        .width(Length::Fill)
        .padding([SPACE_MD, SPACE_LG])
        .style(move |_| container::Style {
            background: Some(Background::Color(tint(t.status.error))),
            ..Default::default()
        })
        .into()
}

/// Why the right side is read-only (deleted, binary, conflicted, …),
/// as a quiet strip under the header.
fn diff_note_banner<'a>(t: &'static Tokens, note: &str) -> Element<'a, Message> {
    container(
        row![
            icons::info().size(TEXT_MD).color(t.text_muted),
            text(note.to_owned())
                .size(TEXT_SM)
                .color(t.text_muted)
                .width(Length::Fill),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Start),
    )
    .width(Length::Fill)
    .padding([SPACE_MD, SPACE_LG])
    .style(move |_| container::Style {
        background: Some(Background::Color(t.surface)),
        ..Default::default()
    })
    .into()
}

/// The two sides under their Before/After titles. A side with no
/// text (a new file's Before, a deleted file's After) says so in
/// its half instead of vanishing, so the pair keeps its shape.
fn diff_body<'a>(
    t: &'static Tokens,
    diff: Option<&'a crate::state::git::GitFileDiff>,
) -> Element<'a, Message> {
    let Some(diff) = diff else {
        return diff_note(
            t,
            crate::i18n::tr("Pick a changed file in Source control to see its diff.").to_owned(),
        );
    };
    if diff.before.is_none() && diff.after.is_none() {
        // Loading, or a side that is not text at all: the patch (or
        // the loading line) is all there is to show.
        return diff_note(t, diff.text.clone());
    }
    let title = |label: String| {
        container(
            text(label)
                .size(TEXT_CAPTION)
                .font(crate::ui::theme::UI_FONT_MEDIUM)
                .color(t.text_subtle),
        )
        .width(Length::FillPortion(1))
        .padding([SPACE_XS, SPACE_LG])
    };
    let titles = row![
        title(crate::i18n::tr("Before · committed").to_owned()),
        title(if diff.editable {
            crate::i18n::tr("After · working copy (editable)").to_owned()
        } else {
            crate::i18n::tr("After · working copy").to_owned()
        }),
    ];
    let before: Element<'a, Message> = match &diff.before {
        Some(editor) => container(
            editor
                .view()
                .map(|msg| Message::Git(GitMsg::DiffBeforeEdited(msg))),
        )
        .width(Length::FillPortion(1))
        .height(Length::Fill)
        .into(),
        None => container(diff_note(
            t,
            crate::i18n::tr("Not in Git yet — this file is new.").to_owned(),
        ))
        .width(Length::FillPortion(1))
        .height(Length::Fill)
        .into(),
    };
    let after: Element<'a, Message> = match &diff.after {
        Some(editor) => container(
            editor
                .view()
                .map(|msg| Message::Git(GitMsg::DiffAfterEdited(msg))),
        )
        .width(Length::FillPortion(1))
        .height(Length::Fill)
        .into(),
        None => container(diff_note(
            t,
            crate::i18n::tr("Deleted in the working tree — nothing to edit.").to_owned(),
        ))
        .width(Length::FillPortion(1))
        .height(Length::Fill)
        .into(),
    };
    column![
        titles,
        hairline(t),
        row![before, crate::ui::components::vhairline(t), after].height(Length::Fill),
    ]
    .height(Length::Fill)
    .into()
}

/// A centred note in place of a diff side: loading, nothing
/// changed, or no file picked yet.
fn diff_note<'a>(t: &'static Tokens, message: String) -> Element<'a, Message> {
    container(
        text(message)
            .size(TEXT_MD)
            .color(t.text_muted)
            .align_x(Alignment::Center),
    )
    .center(Length::Fill)
    .padding([SPACE_MD, SPACE_LG])
    .into()
}

/// A status color as a faint row tint.
fn tint(color: Color) -> Color {
    Color { a: 0.12, ..color }
}

/// The Log tab of the bottom Git tool window: the
/// branch graph and commits on the left at the window's full width, the
/// selected commit's changed files in their own pane on the right.
/// `width` is the tool window's width, for fitting commit summaries.
pub fn history<'a>(state: &'a AppState, t: &'static Tokens, width: f32) -> Element<'a, Message> {
    let search = text_input(crate::i18n::tr("Search commits"), &state.git_history_search)
        .on_input(|v| Message::Git(GitMsg::HistorySearchChanged(v)))
        .size(TEXT_SM)
        .padding([SPACE_XS, SPACE_MD])
        .style(move |_, s| field::field(t, s));
    let commits_width = (width - COMMIT_FILES_PANE).max(240.0);
    let mut list = column![container(search).padding([SPACE_XS, SPACE_LG])];
    let query = state.git_history_search.to_lowercase();
    // The shared GitLogGraph component lays out the lanes: one colour
    // per branch, kept from its tip to where it folds in, the
    // checked-out branch down lane 0. The graph column keeps one
    // width for the whole Log so labels and messages line up.
    let graph_commits: Vec<GitGraphCommit> = state
        .git_log
        .iter()
        .map(|c| {
            let commit = GitGraphCommit::new(c.id.clone(), c.parents.iter().cloned());
            if c.is_head { commit.head() } else { commit }
        })
        .collect();
    let graph_model = GitLogGraph::new(&graph_commits);
    let graph_width = graph_model.width();
    let graph: HashMap<&str, GitGraphRow> = state
        .git_log
        .iter()
        .map(|c| c.id.as_str())
        .zip(graph_model.rows)
        .collect();
    let matches = |c: &crate::services::vcs::CommitInfo| commit_matches(c, &query);
    let matching = state.git_log.iter().filter(|c| matches(c)).count();
    let mut shown = 0;
    for commit in state
        .git_log
        .iter()
        .filter(|c| matches(c))
        .take(COMMITS_SHOWN)
    {
        list = list.push(commit_row(
            state,
            t,
            commit,
            graph.get(commit.id.as_str()),
            graph_width,
            commits_width,
        ));
        shown += 1;
    }
    if shown == 0 {
        list = list.push(note(
            t,
            if query.is_empty() {
                "No commits yet"
            } else {
                "No matching commits"
            },
        ));
    } else if matching > shown {
        list = list.push(note_owned(
            t,
            format!(
                "… {} more loaded commits — search to narrow",
                matching - shown
            ),
        ));
    }
    let commits = container(scroll::vertical(t, list).height(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill);
    row![
        commits,
        crate::ui::components::vhairline(t),
        commit_files_pane(state, t),
    ]
    .height(Length::Fill)
    .into()
}

/// The Log's right pane: the selected commit's changed files, or a hint
/// to pick one, as in `IntelliJ`'s Changed Files pane.
fn commit_files_pane<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let head = container(
        text(crate::i18n::tr("Changed files"))
            .size(TEXT_CAPTION)
            .font(crate::ui::theme::UI_FONT_MEDIUM)
            .color(t.text_muted),
    )
    .padding(Padding {
        left: SPACE_LG,
        top: SPACE_MD,
        bottom: SPACE_XS,
        ..Padding::ZERO
    });
    let body: Element<'a, Message> = if state.git.expanded_commit.is_some() {
        scroll::vertical(t, commit_files(state, t))
            .height(Length::Fill)
            .into()
    } else {
        note(t, "Select a commit to see its files")
    };
    container(column![head, body].height(Length::Fill))
        .width(COMMIT_FILES_PANE)
        .height(Length::Fill)
        .into()
}

/// The files the selected commit changed, in the Log's right pane.
fn commit_files<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let Some(expanded) = &state.git.expanded_commit else {
        return Space::new().into();
    };
    let Some(files) = &expanded.files else {
        return note(t, "Loading files…");
    };
    if files.is_empty() {
        return note(t, "No file changes");
    }
    let mut list = column![];
    for change in files.iter().take(COMMIT_FILES_SHOWN) {
        let label = change_label(
            &change.path,
            &state.collections,
            &state.sidebar.git_removed_names,
        );
        let budget = COMMIT_FILES_PANE - SPACE_LG - SPACE_MD - CONTROL_SM - SPACE_MD;
        let measured = Measured::new(label, TEXT_SM, Face::Regular);
        let fitted = measured.fitted(budget);
        let name = text(fitted.unwrap_or_else(|| measured.into_text()))
            .size(TEXT_SM)
            .color(t.text_muted)
            .wrapping(iced_core::text::Wrapping::None);
        list = list.push(
            container(
                row![
                    badge(t, change),
                    tooltip::tooltip(t, name, change.path.clone(), None)
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            )
            .height(ROW_HEIGHT)
            .padding(Padding {
                left: SPACE_LG + SPACE_MD,
                right: SPACE_MD,
                ..Padding::ZERO
            })
            .align_y(Alignment::Center),
        );
    }
    if files.len() > COMMIT_FILES_SHOWN {
        list = list.push(note_owned(
            t,
            format!("… and {} more", files.len() - COMMIT_FILES_SHOWN),
        ));
    }
    list.into()
}

/// The branch/tag labels of one commit as chips, with their total width
/// for fitting the summary beside them, coloured as in `IntelliJ`'s
/// Log: the checked-out branch yellow, local branches green,
/// remote-tracking branches violet, tags yellow, in the theme's own
/// hues. `None` when the commit carries no label.
fn ref_chips<'a>(
    t: &'static Tokens,
    commit: &'a crate::services::vcs::CommitInfo,
) -> (Option<Element<'a, Message>>, f32) {
    use crate::services::vcs::RefKind;
    // Dark ink on the bright fills of a dark theme, white on the deep
    // fills of a light one, as `IntelliJ`'s labels read.
    let on_label = if t.dark {
        Color::from_rgb(0.07, 0.07, 0.09)
    } else {
        Color::WHITE
    };
    let mut labels: Vec<(String, String, Color, Color, Color)> = Vec::new();
    if commit.is_head && !commit.refs.iter().any(|r| r.is_current) {
        labels.push((
            "HEAD".to_owned(),
            crate::i18n::tr("HEAD is detached at this commit").to_owned(),
            t.status.warning,
            on_label,
            t.status.warning,
        ));
    }
    for r in commit.refs.iter().take(REF_LABELS_SHOWN) {
        let (hint, background, foreground, border) = if r.is_current {
            (
                crate::i18n::tr_format("Current branch {name}", &[("name", r.name.clone())]),
                t.status.warning,
                on_label,
                t.status.warning,
            )
        } else {
            match r.kind {
                RefKind::LocalBranch => (
                    crate::i18n::tr_format("Branch {name}", &[("name", r.name.clone())]),
                    t.status.success,
                    on_label,
                    t.status.success,
                ),
                RefKind::RemoteBranch => (
                    crate::i18n::tr_format("Remote branch {name}", &[("name", r.name.clone())]),
                    t.accent,
                    on_label,
                    t.accent,
                ),
                RefKind::Tag => (
                    crate::i18n::tr_format("Tag {name}", &[("name", r.name.clone())]),
                    t.status.warning,
                    on_label,
                    t.status.warning,
                ),
            }
        };
        labels.push((r.name.clone(), hint, background, foreground, border));
    }
    if commit.refs.len() > REF_LABELS_SHOWN {
        let rest = &commit.refs[REF_LABELS_SHOWN..];
        labels.push((
            format!("+{}", rest.len()),
            rest.iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            t.surface,
            t.text_muted,
            t.border,
        ));
    }
    if labels.is_empty() {
        return (None, 0.0);
    }
    let mut width = 0.0;
    let mut chips = row![].spacing(SPACE_XS).align_y(Alignment::Center);
    for (name, hint, background, foreground, border) in labels {
        let shown = if name.chars().count() > 28 {
            let cut: String = name.chars().take(27).collect();
            format!("{cut}…")
        } else {
            name
        };
        width += Measured::new(shown.as_str(), TEXT_CAPTION, Face::Regular).width()
            + 2.0 * (SPACE_XS + 2.0)
            + SPACE_XS;
        let chip = container(
            text(shown)
                .size(TEXT_CAPTION)
                .font(crate::ui::theme::UI_FONT_MEDIUM)
                .color(foreground)
                .wrapping(iced_core::text::Wrapping::None),
        )
        .padding([1.0, SPACE_XS + 2.0])
        .style(move |_| container::Style {
            background: Some(Background::Color(background)),
            border: Border {
                color: border,
                width: HAIRLINE,
                radius: RADIUS_XS.into(),
            },
            ..Default::default()
        });
        chips = chips.push(tooltip::tooltip(t, chip, hint, None));
    }
    (Some(chips.into()), width)
}

/// A lane colour from the shared palette, as an iced colour.
fn lane_color(t: &'static Tokens, color: usize) -> Color {
    let c = git_lane_color(color, t.dark);
    Color::from_rgb8(c.r, c.g, c.b)
}

/// The author's initials for the avatar disc, first letters of the
/// first two words.
fn author_initials(author: &str) -> String {
    let initials: String = author
        .split_whitespace()
        .take(2)
        .filter_map(|word| word.chars().next())
        .collect::<String>()
        .to_uppercase();
    if initials.is_empty() {
        "?".to_owned()
    } else {
        initials
    }
}

/// A stable avatar colour for an author, from the lane palette by a
/// hash of the email, so the same author keeps the same disc.
fn author_color(t: &'static Tokens, email: &str) -> Color {
    let hash = email.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(b as usize)
    });
    lane_color(t, hash)
}

/// "22 Dec 2026 20:01" in local time, the Log's date column.
fn commit_date(timestamp: i64) -> String {
    chrono::DateTime::from_timestamp(timestamp, 0).map_or_default(|then| {
        then.with_timezone(&chrono::Local)
            .format("%d %b %Y %H:%M")
            .to_string()
    })
}

fn commit_row<'a>(
    state: &AppState,
    t: &'static Tokens,
    commit: &'a crate::services::vcs::CommitInfo,
    graph: Option<&GitGraphRow>,
    graph_width: f32,
    width: f32,
) -> Element<'a, Message> {
    let hash: String = commit.id.chars().take(SHORT_HASH).collect();
    let date = commit_date(commit.timestamp);
    let author = short_author(&commit.author);
    let expanded = state
        .git
        .expanded_commit
        .as_ref()
        .is_some_and(|e| e.id == commit.id);
    // Fixed meta columns as in Zed's git graph; the narrowest windows
    // drop the author, then the date, before squeezing the message.
    let show_author = width >= 720.0;
    let show_date = width >= 560.0;
    let meta_width = HASH_COLUMN
        + if show_author { AUTHOR_COLUMN } else { 0.0 }
        + if show_date { DATE_COLUMN } else { 0.0 };
    let (chips, chips_width) = ref_chips(t, commit);
    // Row padding, the graph, chips, meta columns, the gaps before
    // chips/message and the list scrollbar.
    let budget = width - SPACE_LG - SPACE_MD - graph_width - chips_width - meta_width - 32.0;
    let summary = commit.message.trim().lines().next().unwrap_or_default();
    let label = Measured::new(summary, TEXT_MD, Face::Regular);
    let fitted = label.fitted(budget);
    // The message itself is the row's click target, right after the
    // labels; clicking opens the commit's files in the right pane.
    let summary = iced::widget::button(
        text(fitted.unwrap_or_else(|| label.into_text()))
            .size(TEXT_MD)
            .color(t.text)
            .wrapping(iced_core::text::Wrapping::None),
    )
    .padding(0)
    .style(iced::widget::button::text)
    .on_press(Message::Git(GitMsg::ToggleCommitFiles(commit.id.clone())));
    let strip: Element<'a, Message> = match graph {
        Some(row) => Element::new(GraphWidget {
            row: row.clone(),
            tokens: t,
            is_head: commit.is_head,
            width: graph_width,
            selected: expanded,
        }),
        None => Space::new().width(graph_width).into(),
    };
    let mut line = row![strip].align_y(Alignment::Center);
    if let Some(chips) = chips {
        line = line.push(container(chips).padding(Padding {
            left: SPACE_MD - 2.0,
            ..Padding::ZERO
        }));
    }
    line = line
        .push(container(summary).padding(Padding {
            left: SPACE_MD - 2.0,
            ..Padding::ZERO
        }))
        .push(Space::new().width(Length::Fill));
    if show_date {
        line = line.push(crate::ui::components::vsep(t, ROW_HEIGHT)).push(
            container(
                text(date)
                    .size(TEXT_CAPTION)
                    .color(t.text_muted)
                    .wrapping(iced_core::text::Wrapping::None),
            )
            .width(DATE_COLUMN)
            .padding(Padding {
                left: SPACE_MD,
                ..Padding::ZERO
            }),
        );
    }
    if show_author {
        let avatar = container(
            text(author_initials(&commit.author))
                .size(9.0)
                .font(crate::ui::theme::UI_FONT_MEDIUM)
                .color(if t.dark {
                    Color::from_rgb(0.07, 0.07, 0.09)
                } else {
                    Color::WHITE
                }),
        )
        .width(18.0)
        .height(18.0)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(author_color(t, &commit.author_email))),
            border: Border {
                radius: 9.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });
        line = line.push(crate::ui::components::vsep(t, ROW_HEIGHT)).push(
            container(
                row![
                    avatar,
                    text(author)
                        .size(TEXT_CAPTION)
                        .color(t.text_muted)
                        .wrapping(iced_core::text::Wrapping::None)
                ]
                .spacing(SPACE_XS + 2.0)
                .align_y(Alignment::Center),
            )
            .width(AUTHOR_COLUMN)
            .padding(Padding {
                left: SPACE_MD,
                ..Padding::ZERO
            }),
        );
    }
    line = line.push(crate::ui::components::vsep(t, ROW_HEIGHT)).push(
        container(
            text(hash)
                .size(TEXT_CAPTION)
                .font(MONO)
                .color(t.text_muted)
                .wrapping(iced_core::text::Wrapping::None),
        )
        .width(HASH_COLUMN)
        .padding(Padding {
            left: SPACE_MD,
            ..Padding::ZERO
        }),
    );
    let base = container(line)
        .height(ROW_HEIGHT)
        .padding(Padding {
            left: SPACE_LG,
            right: SPACE_MD,
            ..Padding::ZERO
        })
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: expanded.then_some(Background::Color(t.accent_soft)),
            ..Default::default()
        });
    let restore = icon_button(t, icons::rotate_ccw(), IconSize::Small).on_press_maybe(
        (!state.git.jobs.is_busy()).then(|| Message::Git(GitMsg::AskRestore(commit.id.clone()))),
    );
    let actions = container(tooltip::tooltip(t, restore, "Restore this commit", None))
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .align_x(Alignment::End)
        .align_y(Alignment::Center)
        .padding(Padding {
            // Left of the meta columns, over the message's tail.
            right: meta_width + SPACE_MD,
            ..Padding::ZERO
        })
        .style(move |_| container::Style {
            background: Some(Background::Color(Color::TRANSPARENT)),
            ..Default::default()
        });
    hover(base, actions)
}

/// The Log graph of one commit row, drawn from the shared
/// `GitLogGraph` model as Zed draws its git graph: every branch a
/// vivid lane of its own, continuous vertical lines, branch and
/// merge elbows bending in rounded quarter-circles into the commit
/// dot, the dot a ring in the branch colour. Adjacent rows share
/// the same lane centres, so lines meet at the row boundary without
/// a gap.
///
/// Drawn with the renderer's own quads rather than canvas geometry,
/// which the software renderer fallback silently drops.
struct GraphWidget {
    row: GitGraphRow,
    tokens: &'static Tokens,
    is_head: bool,
    width: f32,
    selected: bool,
}

impl<Theme, Renderer> iced::advanced::widget::Widget<Message, Theme, Renderer> for GraphWidget
where
    Renderer: iced::advanced::renderer::Renderer,
{
    fn size(&self) -> iced::Size<Length> {
        iced::Size::new(Length::Fixed(self.width), Length::Fixed(ROW_HEIGHT))
    }

    fn layout(
        &mut self,
        _tree: &mut iced::advanced::widget::Tree,
        _renderer: &Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        iced::advanced::layout::atomic(limits, Length::Fixed(self.width), Length::Fixed(ROW_HEIGHT))
    }

    fn draw(
        &self,
        _tree: &iced::advanced::widget::Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        _cursor: iced::advanced::mouse::Cursor,
        _viewport: &iced::Rectangle,
    ) {
        use iced::{Point, Rectangle};

        let style = nyawit_components::git_graph::GitGraphStyle::default();
        let area = layout.bounds();
        let centre = area.y + area.height / 2.0;
        let x = |lane: usize| area.x + style.lane_x(lane);
        let dot = Point::new(x(self.row.lane), centre);
        let quad = |renderer: &mut Renderer, bounds: Rectangle, color: Color, radius: f32| {
            renderer.fill_quad(
                iced::advanced::renderer::Quad {
                    bounds,
                    border: Border {
                        radius: radius.into(),
                        ..Border::default()
                    },
                    ..Default::default()
                },
                Background::Color(color),
            );
        };
        let vertical = |renderer: &mut Renderer, lane: usize, color: usize, from: f32, to: f32| {
            quad(
                renderer,
                Rectangle {
                    x: x(lane) - style.line_width / 2.0,
                    y: from,
                    width: style.line_width,
                    height: to - from,
                },
                lane_color(self.tokens, color),
                0.0,
            );
        };
        // A rounded elbow from the shared model, stamped densely
        // along its points so it reads as one smooth line, never
        // dashed.
        let elbow = |renderer: &mut Renderer, points: &[(f32, f32)], color: usize| {
            let fill = lane_color(self.tokens, color);
            for pair in points.windows(2) {
                let (x1, y1) = pair[0];
                let (x2, y2) = pair[1];
                let steps = ((x2 - x1).abs().max((y2 - y1).abs()) as usize).max(1);
                for step in 0..=steps {
                    let t = step as f32 / steps as f32;
                    quad(
                        renderer,
                        Rectangle {
                            x: x1 + (x2 - x1) * t - style.line_width / 2.0,
                            y: y1 + (y2 - y1) * t - style.line_width / 2.0,
                            width: style.line_width,
                            height: style.line_width,
                        },
                        fill,
                        style.line_width / 2.0,
                    );
                }
            }
        };
        // Passing lanes first, straight through the whole row.
        for seg in &self.row.passing {
            vertical(renderer, seg.lane, seg.color, area.y, area.y + area.height);
        }
        // Lanes arriving at the dot: straight down its own lane, a
        // rounded elbow in from a folding branch's lane.
        for seg in &self.row.incoming {
            if seg.lane == self.row.lane {
                vertical(renderer, seg.lane, seg.color, area.y, centre);
            } else {
                elbow(
                    renderer,
                    &git_elbow_in_points(
                        (x(seg.lane), area.y),
                        (dot.x, dot.y),
                        style.corner_radius,
                    ),
                    seg.color,
                );
            }
        }
        // Lanes leaving the dot toward the parents: straight down its
        // own lane, a rounded elbow out to a merge's second parent.
        for seg in &self.row.outgoing {
            if seg.lane == self.row.lane {
                vertical(renderer, seg.lane, seg.color, centre, area.y + area.height);
            } else {
                elbow(
                    renderer,
                    &git_elbow_out_points(
                        (dot.x, dot.y),
                        (x(seg.lane), area.y + area.height),
                        style.corner_radius,
                    ),
                    seg.color,
                );
            }
        }
        // The dot on top of the lines: a ring in the branch colour
        // with the row's background inside, as Zed draws it; the
        // checked-out commit is filled, ringed in the background so
        // an elbow arriving level does not bleed into it.
        let backdrop = if self.selected {
            self.tokens.accent_soft
        } else {
            self.tokens.canvas
        };
        let color = lane_color(self.tokens, self.row.color);
        let ring = style.dot_radius;
        for (radius, fill) in [(ring + 1.0, backdrop), (ring, color)] {
            quad(
                renderer,
                Rectangle {
                    x: dot.x - radius,
                    y: dot.y - radius,
                    width: radius * 2.0,
                    height: radius * 2.0,
                },
                fill,
                radius,
            );
        }
        if !self.is_head {
            let radius = ring - 1.8;
            quad(
                renderer,
                Rectangle {
                    x: dot.x - radius,
                    y: dot.y - radius,
                    width: radius * 2.0,
                    height: radius * 2.0,
                },
                backdrop,
                radius,
            );
        }
    }
}

/// An author name short enough for the history row.
fn short_author(author: &str) -> String {
    let author = author.trim();
    if author.chars().count() <= AUTHOR_SHOWN {
        return author.to_owned();
    }
    let cut: String = author.chars().take(AUTHOR_SHOWN - 1).collect();
    let cut = cut.trim_end();
    format!("{cut}…")
}

fn checkbox_style(
    t: &'static Tokens,
    status: iced::widget::checkbox::Status,
) -> iced::widget::checkbox::Style {
    use iced::widget::checkbox::Status;
    let checked = matches!(
        status,
        Status::Active { is_checked: true }
            | Status::Hovered { is_checked: true }
            | Status::Disabled { is_checked: true }
    );
    iced::widget::checkbox::Style {
        background: Background::Color(if checked { t.accent_fill } else { t.surface }),
        icon_color: t.on_accent,
        border: Border {
            color: if checked {
                t.accent_fill
            } else {
                t.border_strong
            },
            width: if checked { 0.0 } else { HAIRLINE },
            radius: RADIUS_XS.into(),
        },
        text_color: None,
    }
}

fn note<'a>(t: &'static Tokens, message: &'static str) -> Element<'a, Message> {
    note_owned(t, message.to_owned())
}

fn note_owned<'a>(t: &'static Tokens, message: String) -> Element<'a, Message> {
    container(
        text(crate::i18n::tr_owned(&message))
            .size(TEXT_SM)
            .color(t.text_muted),
    )
    .height(ROW_HEIGHT)
    .padding([0.0, SPACE_LG])
    .align_y(Alignment::Center)
    .into()
}

/// Whether a commit matches the Log's search `query` (already
/// lowercase): message, hash, author, or a branch/tag label, so typing
/// a branch name finds its tip even when the message never says it.
fn commit_matches(commit: &crate::services::vcs::CommitInfo, query: &str) -> bool {
    contains_ignore_case(&commit.message, query)
        || contains_ignore_case(&commit.id, query)
        || contains_ignore_case(&commit.author, query)
        || commit
            .refs
            .iter()
            .any(|r| contains_ignore_case(&r.name, query))
}

/// Substring test against an already-lowercase `needle`, without
/// allocating a lowercase copy of every commit each frame.
fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    needle.is_empty()
        || haystack
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collection(id: &str, name: &str) -> Collection {
        Collection {
            id: id.into(),
            name: name.into(),
            created_at: 0,
            source: None,
            variables: std::collections::BTreeMap::new(),
            variable_descriptions: std::collections::BTreeMap::new(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        }
    }

    #[test]
    fn changed_files_are_named_by_their_collection() {
        let collections = vec![collection("c1", "Acme API")];
        let removed = HashMap::from([("c2".to_owned(), "Old API".to_owned())]);
        assert_eq!(change_label("c1.json", &collections, &removed), "Acme API");
        assert_eq!(change_label("c2.json", &collections, &removed), "Old API");
        assert_eq!(
            change_label("global.json", &collections, &removed),
            "Global scripts"
        );
        assert_eq!(change_label("notes.md", &collections, &removed), "notes.md");
    }

    #[test]
    fn yaml_paths_read_as_the_tree_they_name() {
        let label = |path| change_label(path, &[], &HashMap::new());
        assert_eq!(
            label("collections/Acme/auth/login.yml"),
            "Acme / auth / login"
        );
        assert_eq!(label("collections/Acme/login.yml"), "Acme / login");
        assert_eq!(label("environments/prod.yml"), "Environment prod");
        assert_eq!(
            label("collections/Acme/environments/prod.yml"),
            "Acme / Environment prod"
        );
        assert_eq!(label("workspace.yml"), "Workspace settings");
        assert_eq!(label("opencollection.yml"), "Collection settings");
        assert_eq!(
            label("collections/Acme/opencollection.yml"),
            "Acme / Collection settings"
        );
        assert_eq!(label("folder.yml"), "Folder settings");
        assert_eq!(
            label("collections/Acme/auth/folder.yml"),
            "Acme / auth · folder settings"
        );
        // A collection folder's own repository: paths start at the folder.
        assert_eq!(label("auth/login.yml"), "auth / login");
        assert_eq!(label("login.yaml"), "login");
        assert_eq!(label(".gitignore"), ".gitignore");
    }

    #[test]
    fn diff_lines_are_classed_by_their_marker() {
        assert_eq!(diff_line_kind("+  url: https://x"), DiffLine::Added);
        assert_eq!(diff_line_kind("-  url: https://y"), DiffLine::Removed);
        assert_eq!(diff_line_kind("@@ -1,3 +1,3 @@"), DiffLine::Hunk);
        assert_eq!(diff_line_kind("+++ b/login.yml"), DiffLine::Header);
        assert_eq!(diff_line_kind("--- a/login.yml"), DiffLine::Header);
        assert_eq!(diff_line_kind("diff --git a/x b/x"), DiffLine::Header);
        assert_eq!(diff_line_kind("  name: login"), DiffLine::Context);
    }

    #[test]
    fn authors_are_shortened_for_the_row() {
        assert_eq!(short_author("Ada"), "Ada");
        assert_eq!(
            short_author("  Ada Lovelace Byron King  "),
            "Ada Lovelace Byron…"
        );
    }

    fn file(path: &str, conflicted: bool) -> FileChange {
        FileChange {
            path: path.into(),
            state: "modified".into(),
            staged: false,
            unstaged: true,
            conflicted,
        }
    }

    #[test]
    fn changes_group_by_collection_with_conflicts_first() {
        assert_eq!(
            change_group(&file("collections/Acme/auth/login.yml", false)),
            "Acme"
        );
        assert_eq!(
            change_group(&file("environments/prod.yml", false)),
            "Environments"
        );
        assert_eq!(change_group(&file("workspace.yml", false)), "Workspace");
        assert_eq!(change_group(&file("auth/login.yml", false)), "auth");
        assert_eq!(change_group(&file("login.yml", false)), "Files");
        let changes = vec![
            file("collections/Acme/login.yml", false),
            file("collections/Acme/auth.yml", true),
            file("collections/Beta/login.yml", false),
            file("collections/Acme/logout.yml", false),
        ];
        let groups = grouped(&changes);
        let names: Vec<&str> = groups.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Conflicts", "Acme", "Beta"]);
        assert_eq!(groups[1].1.len(), 2);
    }

    #[test]
    fn changed_fields_name_the_request_parts() {
        let diff = "-url: https://old\n+url: https://new\n-method: GET\n+method: POST\n headers:\n-  Accept: a\n+  Accept: b\n";
        assert_eq!(changed_fields(diff), ["URL", "Method"]);
        assert!(changed_fields(" name: login\n").is_empty());
    }

    #[test]
    fn the_log_graph_comes_from_the_shared_component() {
        // The lane model itself is tested in nyawit-components; here
        // the Log's own pieces: date column and avatar initials.
        assert_eq!(author_initials("Nyawit Dev"), "ND");
        assert_eq!(author_initials("Ringga"), "R");
        assert_eq!(author_initials("  "), "?");
        let date = commit_date(1_000_000);
        assert_eq!(date.len(), "12 Jan 1970 13:46".len(), "{date}");
        assert!(date.contains("1970"), "{date}");
    }

    #[test]
    fn log_search_matches_labels_as_well_as_messages() {
        use crate::services::vcs::{RefKind, RefLabel};
        let commit = crate::services::vcs::CommitInfo {
            id: "abc123".into(),
            message: "reconnect".into(),
            timestamp: 0,
            author: "Ada".into(),
            author_email: "ada@example.invalid".into(),
            parents: Vec::new(),
            refs: vec![
                RefLabel {
                    name: "experiment/websocket".into(),
                    kind: RefKind::LocalBranch,
                    is_current: false,
                },
                RefLabel {
                    name: "origin/main".into(),
                    kind: RefKind::RemoteBranch,
                    is_current: false,
                },
            ],
            is_head: false,
        };
        assert!(commit_matches(&commit, "reconnect"));
        assert!(commit_matches(&commit, "websocket"));
        assert!(commit_matches(&commit, "origin"));
        assert!(commit_matches(&commit, "ada"));
        assert!(!commit_matches(&commit, "hotfix"));
    }

    #[test]
    fn search_matches_case_insensitively() {
        assert!(contains_ignore_case("Fix: Handle NULL input", "null"));
        assert!(contains_ignore_case("ABCDEF0123", "abcdef"));
        assert!(contains_ignore_case("anything", ""));
        assert!(!contains_ignore_case("fix: typo", "feature"));
        assert!(!contains_ignore_case("short", "much longer needle"));
    }
}
