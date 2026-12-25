//! The Manage tab of the Git tool window: stashes, tags and every
//! remote of the active repository, each with its own form and list.
//! Actions queue as git jobs (see `ManageAction`); the lists refresh
//! with the panel.

use iced::widget::{
    Space, button as iced_button, checkbox, column, container, row, text, text_input,
};
use iced::{Alignment, Element, Length, Padding};

use crate::app::AppState;
use crate::message::{GitMsg, Message};
use crate::ui::components::button::{self, Size, Variant, button, button_with_icon};
use crate::ui::components::{field, hairline, scroll, tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    MONO, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_CAPTION, TEXT_LG, TEXT_SM, Tokens,
    UI_FONT_MEDIUM,
};

/// Secondary button with a crisp SVG icon (used where the glyph is missing
/// from the subsetted `lucide.ttf`, e.g. `archive` and `tag`).
fn svg_action_button<'a>(
    t: &'static Tokens,
    icon: impl FnOnce(iced::Color) -> Element<'a, Message>,
    label: &'static str,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let fg = if on_press.is_some() {
        t.text
    } else {
        t.text_subtle
    };
    iced_button(
        row![
            icon(fg),
            text(label).size(TEXT_SM).font(UI_FONT_MEDIUM).color(fg),
        ]
        .spacing(SPACE_XS + 2.0)
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .on_press_maybe(on_press)
    .height(Size::Regular.height())
    .padding([0.0, SPACE_LG])
    .style(move |_, status| button::style(t, Variant::Secondary, status))
    .into()
}

pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let busy = state.git.jobs.is_busy();
    let content = column![
        section(
            t,
            "Stash",
            state.git.stashes.len(),
            stash_form(state, t, busy),
            stash_list(state, t, busy),
        ),
        hairline(t),
        section(
            t,
            "Tags",
            state.git.tags.len(),
            tag_form(state, t, busy),
            tag_list(state, t, busy),
        ),
        hairline(t),
        section(
            t,
            "Remotes",
            state.git.remotes.len(),
            remote_form(state, t, busy),
            remote_list(state, t, busy),
        ),
    ]
    .spacing(SPACE_LG)
    .padding([SPACE_LG, SPACE_XL]);
    scroll::vertical(t, content)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn section<'a>(
    t: &'static Tokens,
    title: &'static str,
    count: usize,
    form: Element<'a, Message>,
    list: Element<'a, Message>,
) -> Element<'a, Message> {
    column![
        row![
            text(title).size(TEXT_LG).font(UI_FONT_MEDIUM).color(t.text),
            text(count.to_string())
                .size(TEXT_CAPTION)
                .color(t.text_subtle),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        form,
        list,
    ]
    .spacing(SPACE_MD)
    .into()
}

fn input<'a>(
    t: &'static Tokens,
    placeholder: &'static str,
    value: &'a str,
    on_input: impl Fn(String) -> Message + 'a,
    width: Length,
) -> Element<'a, Message> {
    text_input(placeholder, value)
        .on_input(on_input)
        .size(TEXT_SM)
        .padding([SPACE_XS + 2.0, SPACE_MD])
        .width(width)
        .style(move |_, status| field::field(t, status))
        .into()
}

fn empty<'a>(t: &'static Tokens, label: &'static str) -> Element<'a, Message> {
    text(label).size(TEXT_SM).color(t.text_muted).into()
}

fn row_line<'a>(
    t: &'static Tokens,
    lead: String,
    detail: String,
    actions: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut line = row![
        text(lead)
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM)
            .color(t.text)
            .wrapping(iced_core::text::Wrapping::None),
        container(
            text(detail)
                .size(TEXT_SM)
                .font(MONO)
                .color(t.text_muted)
                .wrapping(iced_core::text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    for action in actions {
        line = line.push(action);
    }
    container(line)
        .padding(Padding {
            top: SPACE_XS,
            bottom: SPACE_XS,
            ..Padding::ZERO
        })
        .into()
}

fn act<'a>(
    t: &'static Tokens,
    label: &'static str,
    tip: &'static str,
    busy: bool,
    message: GitMsg,
) -> Element<'a, Message> {
    tooltip::tooltip(
        t,
        button(t, label, Variant::Ghost, Size::Compact)
            .on_press_maybe((!busy).then_some(Message::Git(message))),
        tip,
        None,
    )
}

// ── Stash ───────────────────────────────────────────────────────────────────

fn stash_form<'a>(state: &'a AppState, t: &'static Tokens, busy: bool) -> Element<'a, Message> {
    row![
        input(
            t,
            "Stash message (optional)",
            &state.git.manage_stash_message,
            |value| Message::Git(GitMsg::ManageStashMessageChanged(value)),
            Length::FillPortion(2),
        ),
        checkbox(state.git.manage_stash_untracked)
            .label("Include untracked")
            .on_toggle(|_| Message::Git(GitMsg::ManageStashUntrackedToggled))
            .size(14)
            .text_size(TEXT_SM),
        svg_action_button(
            t,
            |color| icons::archive_element(14.0, color),
            "Stash",
            (!busy).then_some(Message::Git(GitMsg::ManageStashPush)),
        ),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center)
    .into()
}

fn stash_list<'a>(state: &'a AppState, t: &'static Tokens, busy: bool) -> Element<'a, Message> {
    if state.git.stashes.is_empty() {
        return empty(t, "No stashes. Stash uncommitted work to set it aside.");
    }
    let mut list = column![].spacing(SPACE_XS);
    for stash in &state.git.stashes {
        list = list.push(row_line(
            t,
            format!("stash@{{{}}}", stash.index),
            stash.message.clone(),
            vec![
                act(
                    t,
                    "Apply",
                    "Apply and keep the entry",
                    busy,
                    GitMsg::ManageStashApply(stash.index),
                ),
                act(
                    t,
                    "Pop",
                    "Apply and drop the entry",
                    busy,
                    GitMsg::ManageStashPop(stash.index),
                ),
                act(
                    t,
                    "Drop",
                    "Drop without applying",
                    busy,
                    GitMsg::ManageStashDrop(stash.index),
                ),
            ],
        ));
    }
    list.into()
}

// ── Tags ────────────────────────────────────────────────────────────────────

fn tag_form<'a>(state: &'a AppState, t: &'static Tokens, busy: bool) -> Element<'a, Message> {
    row![
        input(
            t,
            "Tag name, e.g. v1.2.0",
            &state.git.manage_tag_name,
            |value| Message::Git(GitMsg::ManageTagNameChanged(value)),
            Length::FillPortion(1),
        ),
        input(
            t,
            "Message (optional, makes it annotated)",
            &state.git.manage_tag_message,
            |value| Message::Git(GitMsg::ManageTagMessageChanged(value)),
            Length::FillPortion(2),
        ),
        svg_action_button(
            t,
            |color| icons::tag_element(14.0, color),
            "Tag HEAD",
            (!busy).then_some(Message::Git(GitMsg::ManageCreateTag)),
        ),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center)
    .into()
}

fn tag_list<'a>(state: &'a AppState, t: &'static Tokens, busy: bool) -> Element<'a, Message> {
    if state.git.tags.is_empty() {
        return empty(t, "No tags yet. Tag HEAD to mark a release.");
    }
    let mut list = column![].spacing(SPACE_XS);
    for tag in &state.git.tags {
        let detail = match &tag.message {
            Some(message) => format!("{} · {message}", short(&tag.commit)),
            None => short(&tag.commit).to_owned(),
        };
        list = list.push(row_line(
            t,
            tag.name.clone(),
            detail,
            vec![act(
                t,
                "Delete",
                "Delete the local tag",
                busy,
                GitMsg::ManageDeleteTag(tag.name.clone()),
            )],
        ));
    }
    list.into()
}

fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

// ── Remotes ─────────────────────────────────────────────────────────────────

fn remote_form<'a>(state: &'a AppState, t: &'static Tokens, busy: bool) -> Element<'a, Message> {
    let renaming = state.git.manage_rename_from.is_some();
    let mut form = row![
        input(
            t,
            "Name, e.g. upstream",
            &state.git.manage_remote_name,
            |value| Message::Git(GitMsg::ManageRemoteNameChanged(value)),
            Length::FillPortion(1),
        ),
        input(
            t,
            "URL",
            &state.git.manage_remote_url,
            |value| Message::Git(GitMsg::ManageRemoteUrlChanged(value)),
            Length::FillPortion(2),
        ),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if renaming {
        form = form.push(
            button(t, "Rename", Variant::Primary, Size::Regular).on_press_maybe(
                (!busy).then_some(Message::Git(GitMsg::ManageRenameRemoteConfirmed)),
            ),
        );
    } else {
        form = form
            .push(
                button_with_icon(
                    t,
                    icons::plus(),
                    "Add remote",
                    Variant::Secondary,
                    Size::Regular,
                )
                .on_press_maybe((!busy).then_some(Message::Git(GitMsg::ManageAddRemote))),
            )
            .push(
                button(t, "Save URL", Variant::Ghost, Size::Regular)
                    .on_press_maybe((!busy).then_some(Message::Git(GitMsg::ManageSaveRemoteUrl))),
            );
    }
    let hint: Element<'a, Message> = if let Some(old) = &state.git.manage_rename_from {
        text(format!("Renaming {old}: type the new name, then Rename."))
            .size(TEXT_CAPTION)
            .color(t.text_muted)
            .into()
    } else {
        Space::new().height(0.0).into()
    };
    column![form, hint].spacing(SPACE_XS).into()
}

fn remote_list<'a>(state: &'a AppState, t: &'static Tokens, busy: bool) -> Element<'a, Message> {
    if state.git.remotes.is_empty() {
        return empty(t, "No remotes. Add one to fetch and push.");
    }
    let mut list = column![].spacing(SPACE_XS);
    for remote in &state.git.remotes {
        list = list.push(row_line(
            t,
            remote.name.clone(),
            remote.url.clone(),
            vec![
                act(
                    t,
                    "Fetch",
                    "Fetch this remote",
                    busy,
                    GitMsg::ManageFetchRemote(remote.name.clone()),
                ),
                act(
                    t,
                    "Push",
                    "Push the current branch to this remote",
                    busy,
                    GitMsg::ManagePushRemote(remote.name.clone()),
                ),
                act(
                    t,
                    "Rename",
                    "Rename this remote",
                    busy,
                    GitMsg::ManageRenameRemoteStarted(remote.name.clone()),
                ),
                act(
                    t,
                    "Remove",
                    "Remove this remote and its tracking branches",
                    busy,
                    GitMsg::ManageRemoveRemote(remote.name.clone()),
                ),
            ],
        ));
    }
    list.into()
}
