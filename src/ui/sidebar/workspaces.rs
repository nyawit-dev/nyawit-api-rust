//! The workspace switcher above the sidebar panels: the active workspace's
//! name, and a menu listing every workspace most-recent-first with switch,
//! rename and delete, plus creating a new one.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::app::AppState;
use crate::message::{AppMsg, MenuId, Message, WorkspaceMsg};
use crate::ui::components::menu::{self, Align};
use crate::ui::components::tooltip::tooltip;
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_LG, HAIRLINE, ICON_MD, ICON_SM, RADIUS_SM, SPACE_MD, SPACE_XS, TEXT_CAPTION, TEXT_MD,
    TEXT_SM, Tokens, UI_FONT_MEDIUM,
};

const MENU_WIDTH: f32 = 300.0;
/// The rename/delete icon buttons at a row's end.
const ROW_ACTION: f32 = 28.0;

pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let open = state.chrome.open_menu == Some(MenuId::Workspace);
    let active = state.workspaces.active();
    let label = row![
        icons::folder().size(ICON_MD).color(t.accent_text),
        text(active.name.clone())
            .size(TEXT_MD)
            .font(UI_FONT_MEDIUM)
            .color(t.text)
            .wrapping(iced_core::text::Wrapping::None),
        icons::chevron_down().size(ICON_SM).color(t.text_muted),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    let trigger = button(container(label).center_y(Length::Fill))
        .on_press(Message::App(AppMsg::MenuToggled(MenuId::Workspace)))
        .height(CONTROL_LG)
        .padding(Padding::from([0.0, SPACE_MD]))
        .style(move |_, status| trigger_style(t, status, open));
    let trigger = tooltip(t, trigger, "Switch workspace", None);
    let panel = open.then(|| menu(state, t));
    container(menu::popover(
        trigger,
        panel,
        Align::Start,
        Message::App(AppMsg::MenuDismissed),
    ))
    .into()
}

fn trigger_style(
    t: &Tokens,
    status: iced::widget::button::Status,
    open: bool,
) -> iced::widget::button::Style {
    use iced::widget::button::Status;
    let hovered = open || matches!(status, Status::Hovered | Status::Pressed);
    iced::widget::button::Style {
        background: hovered.then_some(Background::Color(t.hover)),
        text_color: t.text,
        border: Border {
            radius: RADIUS_SM.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn menu(state: &AppState, t: &'static Tokens) -> Element<'static, Message> {
    let active_id = state.workspaces.active_id();
    let deletable = state.workspaces.workspaces().len() > 1;
    let mut rows = column![
        container(
            text("WORKSPACES")
                .size(TEXT_CAPTION)
                .font(UI_FONT_MEDIUM)
                .color(t.on_raised.text_muted),
        )
        .padding(Padding {
            top: SPACE_XS,
            right: SPACE_MD,
            bottom: SPACE_XS,
            left: SPACE_MD,
        }),
    ];
    for workspace in state.workspaces.recent() {
        rows = rows.push(workspace_row(
            t,
            workspace,
            workspace.id == active_id,
            deletable && workspace.id != active_id,
        ));
    }
    let separator = container(Space::new().width(Length::Fill).height(HAIRLINE)).style(move |_| {
        container::Style {
            background: Some(Background::Color(t.on_raised.border)),
            ..Default::default()
        }
    });
    rows = rows
        .push(container(separator).padding([SPACE_XS, 0.0]))
        .push(new_workspace_row(t))
        .push(git_row(
            t,
            "Open workspace…",
            WorkspaceMsg::OpenFolderRequested,
        ));
    // Bruno-style collection folders opened beside the workspace, most
    // recently opened first; forgetting one never touches its files.
    rows = rows.push(
        container(
            text("COLLECTION FOLDERS")
                .size(TEXT_CAPTION)
                .font(UI_FONT_MEDIUM)
                .color(t.on_raised.text_muted),
        )
        .padding(Padding {
            top: SPACE_XS,
            right: SPACE_MD,
            bottom: SPACE_XS,
            left: SPACE_MD,
        }),
    );
    let active_folder = state
        .collection_folders
        .active()
        .map(|info| info.path.clone());
    for folder in state.collection_folders.recent() {
        rows = rows.push(collection_folder_row(
            t,
            folder,
            active_folder.as_deref() == Some(folder.path.as_path()),
        ));
    }
    rows = rows
        .push(git_row(
            t,
            "Open collection folder…",
            WorkspaceMsg::CollectionFolderPick,
        ))
        .push(git_row(
            t,
            "Convert active collection to folder…",
            WorkspaceMsg::CollectionConvertPick,
        ))
        .push(git_row(
            t,
            "Git: init collection repo",
            WorkspaceMsg::GitInit,
        ))
        .push(git_row(
            t,
            "Git: init workspace repo",
            WorkspaceMsg::GitInitWorkspace,
        ))
        .push(git_row(
            t,
            "Git: commit collection",
            WorkspaceMsg::GitCommit,
        ))
        .push(git_row(t, "Git: pull collection", WorkspaceMsg::GitPull))
        .push(git_row(t, "Git: push collection", WorkspaceMsg::GitPush))
        .push(git_row(
            t,
            "Git: resolve merge conflicts…",
            WorkspaceMsg::ConflictsOpened,
        ));
    // The rows can outgrow a short window (many workspaces, folders and
    // the git actions below them): scroll inside the popover's height
    // cap instead of spilling past the window's bottom edge.
    container(crate::ui::components::scroll::vertical(
        t,
        rows.width(Length::Fill),
    ))
    .padding(SPACE_XS + HAIRLINE)
    .width(MENU_WIDTH)
    .style(move |_| menu::panel_style(t))
    .into()
}

/// One workspace: clicking the name switches to it (the active one is
/// checked), with rename and — unless it is active or the last one —
/// delete at the end.
fn workspace_row(
    t: &'static Tokens,
    workspace: &nyawit_store::WorkspaceInfo,
    active: bool,
    deletable: bool,
) -> Element<'static, Message> {
    let mut content = row![
        icons::folder().size(ICON_MD).color(t.on_raised.text_muted),
        text(workspace.name.clone())
            .size(TEXT_SM + 1.0)
            .font(if active {
                UI_FONT_MEDIUM
            } else {
                crate::ui::theme::UI_FONT
            })
            .color(t.text)
            .width(Length::Fill)
            .wrapping(iced_core::text::Wrapping::None),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if active {
        content = content.push(icons::check().size(TEXT_SM).color(t.accent_text));
    }
    let switch = button(container(content).center_y(Length::Fill))
        .on_press(Message::Workspace(WorkspaceMsg::Switch(
            workspace.id.clone(),
        )))
        .width(Length::Fill)
        .height(CONTROL_LG)
        .padding(Padding::from([0.0, SPACE_MD]))
        .style(move |_, status| row_style(t, status));
    let rename = row_action(
        t,
        icons::edit(),
        format!("Rename '{}'", workspace.name),
        Message::Workspace(WorkspaceMsg::RenameOpened(workspace.id.clone())),
        false,
    );
    // An external workspace (opened by folder) closes instead of
    // deleting — close forgets it and leaves every file in place.
    let delete: Element<'static, Message> = if deletable && workspace.dir.is_absolute() {
        row_action(
            t,
            icons::close(),
            format!("Close '{}' (files stay)", workspace.name),
            Message::Workspace(WorkspaceMsg::CloseWorkspace(workspace.id.clone())),
            false,
        )
    } else if deletable {
        row_action(
            t,
            icons::trash(),
            format!("Delete '{}'", workspace.name),
            Message::Workspace(WorkspaceMsg::DeleteAsked(workspace.id.clone())),
            true,
        )
    } else {
        Space::new().width(ROW_ACTION).into()
    };
    let pin_label = if workspace.pinned { "Pinned" } else { "Pin" };
    let pin = button(
        container(
            text(pin_label)
                .size(TEXT_CAPTION)
                .color(if workspace.pinned {
                    t.accent_text
                } else {
                    t.on_raised.text_muted
                }),
        )
        .center_y(Length::Fill),
    )
    .on_press(Message::Workspace(WorkspaceMsg::TogglePin(
        workspace.id.clone(),
    )))
    .padding(Padding::from([0.0, SPACE_XS]))
    .style(move |_, status| row_style(t, status));
    row![switch, pin, rename, delete]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center)
        .into()
}

fn new_workspace_row(t: &'static Tokens) -> Element<'static, Message> {
    let content = row![
        icons::plus().size(ICON_MD).color(t.on_raised.text_muted),
        text("New workspace…").size(TEXT_SM + 1.0).color(t.text),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    button(container(content).center_y(Length::Fill))
        .on_press(Message::Workspace(WorkspaceMsg::CreateOpened))
        .width(Length::Fill)
        .height(CONTROL_LG)
        .padding(Padding::from([0.0, SPACE_MD]))
        .style(move |_, status| row_style(t, status))
        .into()
}

/// One registered collection folder: clicking opens it (the active one
/// is checked), the trash forgets it — the folder's files and git
/// history stay exactly where they are.
fn collection_folder_row(
    t: &'static Tokens,
    folder: &nyawit_store::CollectionFolderInfo,
    active: bool,
) -> Element<'static, Message> {
    let mut content = row![
        icons::folder().size(ICON_MD).color(t.on_raised.text_muted),
        text(folder.name.clone())
            .size(TEXT_SM + 1.0)
            .font(if active {
                UI_FONT_MEDIUM
            } else {
                crate::ui::theme::UI_FONT
            })
            .color(t.text)
            .width(Length::Fill)
            .wrapping(iced_core::text::Wrapping::None),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if active {
        content = content.push(icons::check().size(TEXT_SM).color(t.accent_text));
    }
    let open = button(container(content).center_y(Length::Fill))
        .on_press(Message::Workspace(WorkspaceMsg::CollectionFolderOpen(
            folder.path.clone(),
        )))
        .width(Length::Fill)
        .height(CONTROL_LG)
        .padding(Padding::from([0.0, SPACE_MD]))
        .style(move |_, status| row_style(t, status));
    let forget = row_action(
        t,
        icons::trash(),
        format!("Forget '{}'", folder.name),
        Message::Workspace(WorkspaceMsg::CollectionFolderRemove(folder.path.clone())),
        true,
    );
    row![open, forget]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center)
        .into()
}

fn git_row(t: &'static Tokens, label: &str, msg: WorkspaceMsg) -> Element<'static, Message> {
    let content = row![
        icons::folder().size(ICON_MD).color(t.on_raised.text_muted),
        text(label.to_owned()).size(TEXT_SM + 1.0).color(t.text),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    button(container(content).center_y(Length::Fill))
        .on_press(Message::Workspace(msg))
        .width(Length::Fill)
        .height(CONTROL_LG)
        .padding(Padding::from([0.0, SPACE_MD]))
        .style(move |_, status| row_style(t, status))
        .into()
}

/// A menu row's hover fill, as in the standard menu panel.
fn row_style(t: &Tokens, status: iced::widget::button::Status) -> iced::widget::button::Style {
    use iced::widget::button::Status;
    iced::widget::button::Style {
        background: matches!(status, Status::Hovered | Status::Pressed)
            .then_some(Background::Color(t.on_raised.hover)),
        text_color: t.text,
        border: Border {
            radius: RADIUS_SM.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A small icon button on the raised menu surface.
fn row_action(
    t: &'static Tokens,
    icon: iced::widget::Text<'static>,
    label: String,
    on_press: Message,
    danger: bool,
) -> Element<'static, Message> {
    let btn = button(
        container(icon.size(ICON_MD))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .on_press(on_press)
    .width(ROW_ACTION)
    .height(ROW_ACTION)
    .padding(0)
    .style(move |_, status| {
        use iced::widget::button::Status;
        let hovered = matches!(status, Status::Hovered | Status::Pressed);
        iced::widget::button::Style {
            background: hovered.then_some(Background::Color(t.on_raised.hover)),
            text_color: if danger && hovered {
                t.on_raised.status.error
            } else if hovered {
                t.text
            } else {
                t.on_raised.text_muted
            },
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    });
    tooltip(t, btn, label, None)
}

#[cfg(test)]
mod tests {
    use iced::advanced::renderer::Headless;
    use iced::advanced::widget::{Id, Operation};
    use iced::{Pixels, Rectangle};
    use iced_runtime::user_interface::{Cache, UserInterface};

    /// Every text in a frame of the main window.
    #[derive(Default)]
    struct Texts(Vec<String>);

    impl Operation for Texts {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }

        fn text(&mut self, _id: Option<&Id>, _bounds: Rectangle, text: &str) {
            self.0.push(text.to_owned());
        }
    }

    fn texts(element: iced::Element<'_, crate::message::Message>) -> Vec<String> {
        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        let mut ui = UserInterface::build(
            element,
            iced::Size::new(1280.0, 800.0),
            Cache::default(),
            &mut renderer,
        );
        let mut texts = Texts::default();
        ui.operate(&renderer, &mut texts);
        texts.0
    }

    #[test]
    fn the_switcher_shows_the_active_workspace_and_its_menu_lists_them_recent_first() {
        let dir = crate::test_support::TempDir::new("workspace-switcher-view");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let work = state.workspaces.create("Work").unwrap();
        state.workspaces.open(&work.id).unwrap();

        let shown = texts(crate::ui::layout::view(&state));
        assert!(
            shown.iter().any(|t| t == "Work"),
            "the active name shows: {shown:?}"
        );

        // The menu is a popover overlay, so it is built on its own here.
        let shown = texts(super::menu(&state, state.tokens()));
        let position = |name: &str| shown.iter().position(|t| t == name);
        assert!(position("WORKSPACES").is_some(), "{shown:?}");
        assert!(position("New workspace…").is_some(), "{shown:?}");
        // Work was opened last, so it lists before Default.
        let work_at = shown.iter().rposition(|t| t == "Work").unwrap();
        let default_at = position("Default").expect("Default is listed");
        assert!(work_at < default_at, "recent first: {shown:?}");
    }
}
