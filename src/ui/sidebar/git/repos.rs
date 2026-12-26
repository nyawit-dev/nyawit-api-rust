use iced::widget::{Space, column, container, hover, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::app::AppState;
use crate::message::{GitMsg, Message, RepoHealth};
use crate::services::repos::LOCAL_ID;
use crate::ui::components::button::{Size, Variant, button, button_with_icon};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{field, scroll, status_dot, tooltip, vhairline};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_SM, ICON_SM, MONO, ROW_HEIGHT, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_CAPTION, TEXT_MD,
    TEXT_SM, Tokens,
};

use super::section;

const BRANCHES_SHOWN: usize = 20;
const BRANCH_POPUP_WIDTH: f32 = 340.0;
const BRANCH_POPUP_HEIGHT: f32 = 420.0;

/// The branch popup above the status bar's branch widget, as in
/// `IntelliJ`: local branches first (the active one checked, click to
/// switch), then the remote-tracking ones, then a new-branch field.
pub fn branch_popup<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let idle = !state.git.jobs.is_busy();
    let local: Vec<&crate::services::vcs::BranchInfo> =
        state.git_branches.iter().filter(|b| !b.is_remote).collect();
    let remote: Vec<&crate::services::vcs::BranchInfo> =
        state.git_branches.iter().filter(|b| b.is_remote).collect();
    let mut list = column![
        container(
            row![
                text(crate::i18n::tr("Branches"))
                    .size(TEXT_SM)
                    .font(crate::ui::theme::UI_FONT_MEDIUM)
                    .color(t.text),
                Space::new().width(Length::Fill),
                icon_button(t, icons::close(), IconSize::Small)
                    .on_press(Message::Git(GitMsg::ToggleBranchPopup)),
            ]
            .align_y(Alignment::Center),
        )
        .padding(Padding {
            left: SPACE_MD,
            right: SPACE_XS,
            top: SPACE_XS,
            bottom: SPACE_XS,
        }),
    ]
    .spacing(0);
    if local.is_empty() && remote.is_empty() {
        list = list.push(
            container(
                text(crate::i18n::tr("No branches yet — commit something first"))
                    .size(TEXT_SM)
                    .color(t.text_muted),
            )
            .padding([SPACE_XS, SPACE_MD]),
        );
    }
    for branch in local.iter().take(BRANCHES_SHOWN) {
        list = list.push(branch_row(t, branch, idle));
    }
    if !remote.is_empty() {
        list = list.push(
            container(
                text(crate::i18n::tr("Remote branches"))
                    .size(TEXT_CAPTION)
                    .font(crate::ui::theme::UI_FONT_MEDIUM)
                    .color(t.text_muted),
            )
            .padding(Padding {
                left: SPACE_MD,
                top: SPACE_MD,
                bottom: SPACE_XS,
                ..Padding::ZERO
            }),
        );
        for branch in remote.iter().take(BRANCHES_SHOWN) {
            // Checkout only switches local branches, so a remote row is
            // shown for orientation and never switches.
            list = list.push(branch_row(t, branch, idle));
        }
    }
    let name = text_input(crate::i18n::tr("New branch name"), &state.git_new_branch)
        .on_input(|v| Message::Git(GitMsg::NewBranchNameChanged(v)))
        .on_submit_maybe(idle.then_some(Message::Git(GitMsg::CreateBranch)))
        .size(TEXT_SM)
        .padding([SPACE_XS, SPACE_MD])
        .style(move |_, s| field::field(t, s));
    let create = button(t, "Create", Variant::Secondary, Size::Compact)
        .on_press_maybe(idle.then_some(Message::Git(GitMsg::CreateBranch)));
    list = list.push(
        container(
            row![name, create]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
        )
        .padding([SPACE_MD, SPACE_MD]),
    );
    container(scroll::vertical(t, list).height(Length::Shrink))
        .width(BRANCH_POPUP_WIDTH)
        .max_height(BRANCH_POPUP_HEIGHT)
        .padding([SPACE_XS, 0.0])
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.border,
                width: 1.0,
                radius: crate::ui::theme::RADIUS_SM.into(),
            },
            ..Default::default()
        })
        .into()
}

/// One branch in the popup. A local branch switches on click; a remote
/// one is labelled and does not switch.
fn branch_row<'a>(
    t: &'static Tokens,
    branch: &'a crate::services::vcs::BranchInfo,
    idle: bool,
) -> Element<'a, Message> {
    let mark: Element<'a, Message> = if branch.is_head {
        icons::check().size(ICON_SM).color(t.accent_text).into()
    } else {
        Space::new().width(ICON_SM).into()
    };
    let mut content = row![
        container(mark).width(CONTROL_SM),
        text(branch.name.as_str())
            .size(TEXT_SM)
            .font(MONO)
            .color(if branch.is_head { t.text } else { t.text_muted }),
    ]
    .align_y(Alignment::Center);
    if branch.is_head {
        content = content.push(
            text(crate::i18n::tr("current"))
                .size(TEXT_CAPTION)
                .color(t.text_subtle),
        );
    } else if branch.is_remote {
        content = content.push(
            text(crate::i18n::tr("remote"))
                .size(TEXT_CAPTION)
                .color(t.text_subtle),
        );
    }
    let switch = (idle && !branch.is_head && !branch.is_remote)
        .then(|| Message::Git(GitMsg::SwitchBranch(branch.name.clone())));
    selectable_row(t, content.spacing(SPACE_MD), switch)
}

/// The Repositories tab of the bottom Git tool window: every
/// repository on the left (click to make it the active one), and on
/// the right the active repository's remote plus clone / open-folder.
/// None of this sits in the Commit panel any more.
pub fn repositories<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let idle = !state.git.jobs.is_busy();
    // Bruno's workspace-level repository: listed whenever the
    // workspace root carries `.git`, even though it is never written
    // to the registry file.
    let workspace_repo: Vec<crate::services::repos::GitRepo> =
        if state.workspace_dir.join(".git").exists()
            && !state
                .git_repos
                .iter()
                .any(|r| r.id == crate::services::repos::WORKSPACE_ID)
        {
            vec![crate::services::repos::GitRepo {
                id: crate::services::repos::WORKSPACE_ID.to_owned(),
                name: state.workspaces.active().name.clone(),
                path: state.workspace_dir.clone(),
                remote_url: None,
                collection_ids: Vec::new(),
            }]
        } else {
            Vec::new()
        };
    let mut list = column![section(
        t,
        "Repositories",
        Some(state.collections.len() + state.git_repos.len() + workspace_repo.len()),
        None,
    )];
    // One git repository per collection: each collection's folder under
    // the workspace is committed, pulled and pushed on its own. A
    // collection without a repository yet offers to init one.
    for collection in &state.collections {
        let repo_id = format!("collection:{}", collection.id);
        let active = state.git_active_repo == repo_id;
        let summary = state.git_repo_summaries.iter().find(|s| s.id == repo_id);
        let dot = if active { t.accent } else { t.border_strong };
        let mut content = row![
            container(status_dot::dot(dot))
                .width(CONTROL_SM)
                .center_x(CONTROL_SM),
            text(collection.name.as_str()).size(TEXT_MD).color(t.text),
            text(crate::i18n::tr("Collection"))
                .size(TEXT_CAPTION)
                .color(t.text_subtle),
            Space::new().width(Length::Fill),
        ]
        .spacing(0)
        .align_y(Alignment::Center);
        match summary.map(|s| &s.health) {
            Some(RepoHealth::Ready { branch, changes }) => {
                if *changes > 0 {
                    content = content.push(
                        text(changes.to_string())
                            .size(TEXT_CAPTION)
                            .color(t.status.warning),
                    );
                }
                content = content.push(
                    text(branch.as_str())
                        .size(TEXT_CAPTION)
                        .font(MONO)
                        .color(t.text_subtle),
                );
            }
            Some(RepoHealth::Missing) => {
                content = content.push(
                    text(crate::i18n::tr("Folder missing"))
                        .size(TEXT_CAPTION)
                        .color(t.status.error),
                );
            }
            Some(RepoHealth::NotARepository) => {
                content = content.push(
                    text(crate::i18n::tr("Not a repo"))
                        .size(TEXT_CAPTION)
                        .color(t.status.error),
                );
            }
            Some(RepoHealth::TrackedByParent { branch, .. }) => {
                content = content.push(
                    text(crate::i18n::tr("In workspace repo"))
                        .size(TEXT_CAPTION)
                        .color(t.text_subtle),
                );
                content = content.push(
                    text(branch.as_str())
                        .size(TEXT_CAPTION)
                        .font(MONO)
                        .color(t.text_subtle),
                );
            }
            Some(RepoHealth::Failed(_)) => {
                content = content.push(
                    text(crate::i18n::tr("Unreadable"))
                        .size(TEXT_CAPTION)
                        .color(t.status.error),
                );
            }
            None => {}
        }
        let row_el = selectable_row(
            t,
            content.spacing(SPACE_MD),
            Some(Message::Git(GitMsg::SelectRepo(repo_id.clone()))),
        );
        if matches!(summary.map(|s| &s.health), Some(RepoHealth::NotARepository)) {
            let init = icon_button(t, icons::folder_git(), IconSize::Small)
                .on_press_maybe(idle.then(|| Message::Git(GitMsg::InitRepo(repo_id.clone()))));
            let actions = container(tooltip::tooltip(
                t,
                init,
                "Initialize git for this collection",
                None,
            ))
            .width(Length::Fill)
            .height(ROW_HEIGHT)
            .align_x(Alignment::End)
            .align_y(Alignment::Center)
            .padding(Padding {
                right: SPACE_XS,
                ..Padding::ZERO
            });
            list = list.push(hover(row_el, actions));
        } else {
            list = list.push(row_el);
        }
    }
    for repo in workspace_repo.iter().chain(state.git_repos.iter()) {
        let active = repo.id == state.git_active_repo;
        let summary = state.git_repo_summaries.iter().find(|s| s.id == repo.id);
        let dot = if active { t.accent } else { t.border_strong };
        let mut content = row![
            container(status_dot::dot(dot))
                .width(CONTROL_SM)
                .center_x(CONTROL_SM),
            text(repo.name.clone()).size(TEXT_MD).color(t.text),
            text(crate::i18n::tr(
                if repo.id == crate::services::repos::WORKSPACE_ID {
                    "Workspace"
                } else {
                    "Repository"
                }
            ))
            .size(TEXT_CAPTION)
            .color(t.text_subtle),
            Space::new().width(Length::Fill),
        ]
        .spacing(0)
        .align_y(Alignment::Center);
        match summary.map(|s| &s.health) {
            Some(RepoHealth::Ready { branch, changes }) => {
                if *changes > 0 {
                    content = content.push(
                        text(changes.to_string())
                            .size(TEXT_CAPTION)
                            .color(t.status.warning),
                    );
                }
                content = content.push(
                    text(branch.as_str())
                        .size(TEXT_CAPTION)
                        .font(MONO)
                        .color(t.text_subtle),
                );
            }
            Some(RepoHealth::Missing) => {
                content = content.push(
                    text(crate::i18n::tr("Folder missing"))
                        .size(TEXT_CAPTION)
                        .color(t.status.error),
                );
            }
            Some(RepoHealth::NotARepository) => {
                content = content.push(
                    text(crate::i18n::tr("Not a repo"))
                        .size(TEXT_CAPTION)
                        .color(t.status.error),
                );
            }
            Some(RepoHealth::TrackedByParent { branch, .. }) => {
                content = content.push(
                    text(crate::i18n::tr("In workspace repo"))
                        .size(TEXT_CAPTION)
                        .color(t.text_subtle),
                );
                content = content.push(
                    text(branch.as_str())
                        .size(TEXT_CAPTION)
                        .font(MONO)
                        .color(t.text_subtle),
                );
            }
            Some(RepoHealth::Failed(_)) => {
                content = content.push(
                    text(crate::i18n::tr("Unreadable"))
                        .size(TEXT_CAPTION)
                        .color(t.status.error),
                );
            }
            None => {}
        }
        let row_el = selectable_row(
            t,
            content.spacing(SPACE_MD),
            Some(Message::Git(GitMsg::SelectRepo(repo.id.clone()))),
        );
        if repo.id == LOCAL_ID || repo.id == crate::services::repos::WORKSPACE_ID {
            list = list.push(row_el);
        } else {
            let remove = icon_button(t, icons::close(), IconSize::Small)
                .on_press_maybe(idle.then(|| Message::Git(GitMsg::RemoveRepo(repo.id.clone()))));
            let actions = container(tooltip::tooltip(t, remove, "Remove from Nyawit API", None))
                .width(Length::Fill)
                .height(ROW_HEIGHT)
                .align_x(Alignment::End)
                .align_y(Alignment::Center)
                .padding(Padding {
                    right: SPACE_XS,
                    ..Padding::ZERO
                });
            list = list.push(hover(row_el, actions));
        }
    }
    let url = text_input(crate::i18n::tr("Clone from URL"), &state.git_clone_url)
        .on_input(|v| Message::Git(GitMsg::CloneUrlChanged(v)))
        .on_submit_maybe(idle.then_some(Message::Git(GitMsg::CloneRepo)))
        .size(TEXT_SM)
        .padding([SPACE_XS, SPACE_MD])
        .style(move |_, s| field::field(t, s));
    let clone = button(t, "Clone", Variant::Secondary, Size::Compact)
        .on_press_maybe(idle.then_some(Message::Git(GitMsg::CloneRepo)));
    let open = button_with_icon(
        t,
        icons::folder(),
        "Open folder…",
        Variant::Ghost,
        Size::Compact,
    )
    .on_press_maybe(idle.then_some(Message::Git(GitMsg::OpenFolder)));
    // Bruno's "Connect to Git": when the selected repository is a
    // collection folder inside a Bruno workspace, its remote goes into
    // `workspace.yml` and the folder becomes its own repository.
    let connect_collection = state
        .git_active_repo
        .strip_prefix("collection:")
        .filter(|id| state.folder_collections.contains_key(*id))
        .filter(|_| nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir))
        .map(str::to_owned);
    let mut bottom = column![
        row![url, clone]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        open
    ]
    .spacing(SPACE_XS);
    if let Some(collection_id) = connect_collection {
        let remote = text_input(
            crate::i18n::tr("Remote URL (Connect to Git)"),
            &state.git_remote_input,
        )
        .on_input(|v| Message::Git(GitMsg::RemoteUrlChanged(v)))
        .on_submit_maybe(idle.then_some(Message::Git(GitMsg::ConnectCollectionGit(
            collection_id.clone(),
        ))))
        .size(TEXT_SM)
        .padding([SPACE_XS, SPACE_MD])
        .style(move |_, s| field::field(t, s));
        let connect = button(t, "Connect to Git", Variant::Secondary, Size::Compact)
            .on_press_maybe(idle.then_some(Message::Git(GitMsg::ConnectCollectionGit(
                collection_id.clone(),
            ))));
        // Nothing is created until this is confirmed: connecting
        // makes the collection folder its own git repository, and
        // the user sees the exact `.git` path first. The confirm
        // card goes *above* the remote row it answers: appended
        // below it, it landed under the fold of the scrolling pane
        // and the click looked like it had done nothing (or, worse,
        // like it had already created the repository unseen).
        if state.git.connect_confirm.as_deref() == Some(collection_id.as_str())
            && let Some(root) = state.folder_collections.get(&collection_id)
        {
            let explain = connect_confirm_text(root);
            bottom = bottom.push(
                container(
                    column![
                        text(explain)
                            .size(TEXT_SM)
                            .color(t.text)
                            .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                        row![
                            button(
                                t,
                                "Create repository and connect",
                                Variant::Primary,
                                Size::Compact
                            )
                            .on_press_maybe(idle.then_some(
                                Message::Git(GitMsg::ConfirmConnectCollectionGit(
                                    collection_id.clone()
                                ),)
                            )),
                            button(t, "Cancel", Variant::Ghost, Size::Compact)
                                .on_press(Message::Git(GitMsg::CancelConnectCollectionGit),),
                        ]
                        .spacing(SPACE_XS)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(SPACE_XS),
                )
                .padding(SPACE_MD)
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.surface)),
                    border: Border {
                        color: t.border,
                        width: 1.0,
                        radius: crate::ui::theme::RADIUS_SM.into(),
                    },
                    ..Default::default()
                }),
            );
        }
        bottom = bottom.push(
            row![remote, connect]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
        );
    }
    let left = container(scroll::vertical(t, list).height(Length::Fill))
        .width(REPOSITORIES_PANE)
        .height(Length::Fill);
    let right = container(
        scroll::vertical(
            t,
            column![
                remote_setup(state, t),
                section(t, "Add a repository", None, None),
                container(bottom).padding([SPACE_XS, SPACE_LG]),
            ]
            .padding(Padding {
                bottom: SPACE_LG,
                ..Padding::ZERO
            }),
        )
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill);
    row![left, vhairline(t), right].height(Length::Fill).into()
}

const REPOSITORIES_PANE: f32 = 440.0;

/// The active repository's remote: its URL when it has one, or the
/// field to set one. This used to sit in the Commit panel; it belongs
/// with the repositories.
fn remote_setup<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let status = state.git_status.as_ref();
    let idle = !state.git.jobs.is_busy();
    let mut body = column![section(t, "Remote", None, None)];
    match status.and_then(|s| s.remote_url.as_deref()) {
        Some(url) => {
            body = body.push(
                container(
                    text(url.to_owned())
                        .size(TEXT_SM)
                        .font(MONO)
                        .color(t.text_muted),
                )
                .padding([SPACE_XS, SPACE_LG]),
            );
        }
        None if state.git_active_repo == LOCAL_ID => {
            body = body.push(
                container(
                    text(crate::i18n::tr("The local repository has no remote."))
                        .size(TEXT_SM)
                        .color(t.text_muted),
                )
                .padding([SPACE_XS, SPACE_LG]),
            );
        }
        None => {
            let remote = text_input(crate::i18n::tr("Remote URL"), &state.git_remote_input)
                .on_input(|v| Message::Git(GitMsg::RemoteUrlChanged(v)))
                .on_submit_maybe(idle.then_some(Message::Git(GitMsg::SetRemote)))
                .size(TEXT_SM)
                .padding([SPACE_XS, SPACE_MD])
                .style(move |_, s| field::field(t, s));
            body = body.push(
                container(
                    row![
                        remote,
                        button(t, "Set remote", Variant::Secondary, Size::Compact)
                            .on_press_maybe(idle.then_some(Message::Git(GitMsg::SetRemote))),
                    ]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center),
                )
                .padding([SPACE_XS, SPACE_LG]),
            );
        }
    }
    body.into()
}

/// A full-width 28 px row that runs `on_press`, if any, when clicked.
fn selectable_row<'a>(
    t: &'static Tokens,
    content: impl Into<Element<'a, Message>>,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    iced::widget::button(container(content).center_y(Length::Fill))
        .on_press_maybe(on_press)
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .padding(Padding {
            left: SPACE_MD,
            right: SPACE_LG,
            ..Padding::ZERO
        })
        .style(move |_, status| {
            use iced::widget::button::Status;
            iced::widget::button::Style {
                background: matches!(status, Status::Hovered | Status::Pressed)
                    .then_some(Background::Color(t.hover)),
                text_color: t.text,
                ..Default::default()
            }
        })
        .into()
}

/// What confirming "Connect to Git" will do, naming the exact
/// `.git` path before anything is created.
fn connect_confirm_text(root: &std::path::Path) -> String {
    let git_dir = root.join(".git");
    if git_dir.exists() {
        crate::i18n::tr_format(
            "This records the remote in workspace.yml and points {root} at it. \
             The repository at {git_dir} already exists; nothing new is created. \
             The collection folder is excluded from the workspace's Git \
             via .gitignore.",
            &[
                ("root", root.display().to_string()),
                ("git_dir", git_dir.display().to_string()),
            ],
        )
    } else {
        crate::i18n::tr_format(
            "This creates a git repository for this collection at {git_dir} \
             (a new .git folder inside {root}), records the remote in \
             workspace.yml, and excludes the collection folder from \
             the workspace's Git via .gitignore.",
            &[
                ("root", root.display().to_string()),
                ("git_dir", git_dir.display().to_string()),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::connect_confirm_text;

    #[test]
    fn the_connect_confirmation_names_the_exact_git_path() {
        let root = std::path::Path::new("/tmp/ws/collections/api");
        let text = connect_confirm_text(root);
        let git_dir = root.join(".git");
        assert!(
            text.contains(&git_dir.display().to_string()),
            "the .git path is spelled out before creation: {text}"
        );
        assert!(text.contains("workspace.yml"), "{text}");
    }
}
