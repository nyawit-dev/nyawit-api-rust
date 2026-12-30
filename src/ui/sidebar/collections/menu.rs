use iced::widget::{button, container, row, text};
use iced::{Alignment, Element, Length, Padding};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{
    FolderDialogMsg, GitMsg, ImportMsg, Message, RefreshMsg, RequestMsg, ResponseMsg, RunnerMsg,
    ScenarioMsg, SidebarMsg, ToolsMsg, WorkspaceMsg,
};
use crate::state::sidebar::{DeleteTarget, NewFileKind, RenameTarget};
use crate::ui::components::menu::{self, Entry, Item};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_LG, ICON_MD, SPACE_MD, SPACE_XS, TEXT_SM, Tokens, UI_FONT, UI_FONT_MEDIUM,
};

use super::model::{Row, RowKind};

const ROW_MENU_WIDTH: f32 = 240.0;
const NEW_MENU_WIDTH: f32 = 320.0;

/// The actions of one tree row, shown under its "…" button, in
/// Bruno 4.4.0's own order per row kind, followed by any contributed
/// extension `[[menus]]` entries matching that row's location.
pub fn row_menu(
    t: &'static Tokens,
    row: &Row,
    contributed: &[crate::app::update::palette::MenuContribution],
) -> Element<'static, Message> {
    let side = Message::Sidebar;
    let id = row.id.clone();
    let mut entries: Vec<Entry<'static, Message>> = Vec::new();
    let item = |label: &str, msg: Message| -> Entry<'static, Message> {
        Item::new(label.to_owned(), msg).into()
    };
    let shortcut_item = |label: &str, action: &str, msg: Message| -> Entry<'static, Message> {
        Item::new(label.to_owned(), msg)
            .shortcut(crate::ui::settings::shortcuts::active_display(action).unwrap_or_default())
            .into()
    };
    let delete = |label: &str, msg: SidebarMsg| -> Entry<'static, Message> {
        Item::new(label.to_owned(), side(msg))
            .styled(t.on_raised.status.error, UI_FONT)
            .into()
    };
    match &row.kind {
        RowKind::Collection {
            refreshable,
            legacy_bru,
            ..
        } => {
            entries.push(shortcut_item(
                "New Request",
                "tree_new_request",
                new_request_msg(id.clone(), true),
            ));
            entries.push(item("New Folder", new_folder_msg(id.clone(), true)));
            entries.push(item(
                "New App",
                new_file_msg(id.clone(), true, NewFileKind::App),
            ));
            entries.push(item(
                "New JS File",
                new_file_msg(id.clone(), true, NewFileKind::Js),
            ));
            entries.push(item("Run", Message::Runner(RunnerMsg::Opened(id.clone()))));
            // The old door into scenarios stays, but the Scenarios
            // group in the tree is the visible one now.
            entries.push(item(
                &format!("{}…", t!("scenario.title")),
                Message::Scenario(ScenarioMsg::Opened(id.clone())),
            ));
            entries.push(shortcut_item(
                "Clone",
                "tree_clone",
                side(SidebarMsg::CloneCollectionOpened(id.clone())),
            ));
            entries.push(item("OpenAPI", side(SidebarMsg::OpenApiOpened(id.clone()))));
            entries.push(item(
                "Generate OpenAPI",
                Message::Tools(ToolsMsg::Opened {
                    tab: crate::state::tools::ToolsTab::OpenApi,
                    collection_id: Some(id.clone()),
                }),
            ));
            entries.push(shortcut_item(
                "Rename",
                "tree_rename",
                side(SidebarMsg::RenameStarted(RenameTarget::Collection {
                    id: id.clone(),
                })),
            ));
            entries.push(item("Share", side(SidebarMsg::ShareOpened(id.clone()))));
            entries.push(item(
                "Generate Docs",
                Message::Import(ImportMsg::GenerateDocs(id.clone())),
            ));
            entries.push(item(
                "Collapse",
                side(SidebarMsg::CollapseCollection(id.clone())),
            ));
            entries.push(item(
                "Reveal In File Manager",
                side(SidebarMsg::RevealItem(id.clone())),
            ));
            entries.push(Entry::Separator);
            entries.push(item(
                "Settings",
                side(SidebarMsg::SettingsOpened(id.clone())),
            ));
            entries.push(shortcut_item(
                "Open in Terminal",
                "tree_open_terminal",
                side(SidebarMsg::OpenTerminal(id.clone())),
            ));
            entries.push(item(
                "Connect to Git",
                Message::Git(GitMsg::ConnectToGitOpened(id.clone())),
            ));
            entries.push(item(
                "Move into Workspace",
                side(SidebarMsg::MoveToWorkspace(id.clone())),
            ));
            if *refreshable {
                entries.push(item("Refresh from Source", refresh_message(id.clone())));
            }
            if *legacy_bru {
                entries.push(
                    Item::new(
                        "Migration…",
                        Message::Workspace(WorkspaceMsg::BruMigrationDetailOpened(id.clone())),
                    )
                    .styled(t.status.warning, UI_FONT_MEDIUM)
                    .into(),
                );
            }
            entries.push(delete(
                "Delete",
                SidebarMsg::DeleteAsked(DeleteTarget::Collection(id.clone())),
            ));
        }
        RowKind::Folder { collection_id, .. } => {
            entries.push(shortcut_item(
                "New Request",
                "tree_new_request",
                new_request_msg(id.clone(), false),
            ));
            entries.push(item("New Folder", new_folder_msg(id.clone(), false)));
            entries.push(item(
                "New App",
                new_file_msg(id.clone(), false, NewFileKind::App),
            ));
            entries.push(item(
                "New JS File",
                new_file_msg(id.clone(), false, NewFileKind::Js),
            ));
            entries.push(item(
                "Run",
                Message::Runner(RunnerMsg::OpenedFolder {
                    collection_id: collection_id.clone(),
                    group_id: id.clone(),
                }),
            ));
            entries.push(shortcut_item(
                "Clone",
                "tree_clone",
                side(SidebarMsg::CloneItem(id.clone())),
            ));
            entries.push(shortcut_item(
                "Copy",
                "tree_copy",
                side(SidebarMsg::CopyItem(id.clone())),
            ));
            entries.push(shortcut_item(
                "Rename",
                "tree_rename",
                side(SidebarMsg::RenameStarted(RenameTarget::Group {
                    id: id.clone(),
                })),
            ));
            entries.push(item(
                "Reveal In File Manager",
                side(SidebarMsg::RevealItem(id.clone())),
            ));
            entries.push(item("Ignore", side(SidebarMsg::IgnoreFolder(id.clone()))));
            entries.push(Entry::Separator);
            entries.push(item("Info", side(SidebarMsg::InfoOpened(id.clone()))));
            entries.push(item(
                "Settings",
                side(SidebarMsg::SettingsOpened(collection_id.clone())),
            ));
            entries.push(shortcut_item(
                "Open in Terminal",
                "tree_open_terminal",
                side(SidebarMsg::OpenTerminal(id.clone())),
            ));
            entries.push(delete(
                "Delete",
                SidebarMsg::DeleteAsked(DeleteTarget::Folder(id.clone())),
            ));
        }
        RowKind::Request { collection_id, .. } => {
            // Postman's sidebar menu leads with the open actions:
            // Open focuses (Bruno) or opens, Open in New Tab always
            // makes a second tab.
            entries.push(item("Open", side(SidebarMsg::RequestOpened(id.clone()))));
            entries.push(item(
                "Open in New Tab",
                side(SidebarMsg::RequestOpenedInNewTab(id.clone())),
            ));
            entries.push(Entry::Separator);
            entries.push(shortcut_item(
                "Clone",
                "tree_clone",
                side(SidebarMsg::CloneItem(id.clone())),
            ));
            entries.push(shortcut_item(
                "Copy",
                "tree_copy",
                side(SidebarMsg::CopyItem(id.clone())),
            ));
            entries.push(shortcut_item(
                "Rename",
                "tree_rename",
                side(SidebarMsg::RenameStarted(RenameTarget::Request {
                    id: id.clone(),
                    collection_id: collection_id.clone(),
                })),
            ));
            entries.push(item(
                "Generate Code",
                side(SidebarMsg::GenerateCodeRequest {
                    collection_id: collection_id.clone(),
                    request_id: id.clone(),
                }),
            ));
            entries.push(item(
                "Create Example",
                side(SidebarMsg::CreateExampleRequest {
                    collection_id: collection_id.clone(),
                    request_id: id.clone(),
                }),
            ));
            entries.push(item(
                "Reveal In File Manager",
                side(SidebarMsg::RevealItem(id.clone())),
            ));
            entries.push(Entry::Separator);
            entries.push(item("Info", side(SidebarMsg::InfoOpened(id.clone()))));
            entries.push(item(
                "Git History",
                Message::Workspace(WorkspaceMsg::RequestHistoryOpened(id.clone())),
            ));
            entries.push(delete(
                "Delete",
                SidebarMsg::DeleteRequest {
                    id: id.clone(),
                    collection_id: collection_id.clone(),
                },
            ));
        }
        RowKind::File { .. } => {
            entries.push(shortcut_item(
                "Clone",
                "tree_clone",
                side(SidebarMsg::CloneItem(id.clone())),
            ));
            entries.push(shortcut_item(
                "Copy",
                "tree_copy",
                side(SidebarMsg::CopyItem(id.clone())),
            ));
            entries.push(shortcut_item(
                "Rename",
                "tree_rename",
                side(SidebarMsg::RenameStarted(RenameTarget::File {
                    id: id.clone(),
                })),
            ));
            entries.push(item(
                "Reveal In File Manager",
                side(SidebarMsg::RevealItem(id.clone())),
            ));
            entries.push(Entry::Separator);
            entries.push(item("Info", side(SidebarMsg::InfoOpened(id.clone()))));
            entries.push(delete(
                "Delete",
                SidebarMsg::DeleteAsked(DeleteTarget::File(id.clone())),
            ));
        }
        RowKind::Example {
            collection_id,
            request_id,
            index,
        } => {
            entries.push(item(
                "Rename",
                Message::Response(ResponseMsg::ExampleRenameAsked {
                    collection_id: collection_id.clone(),
                    request_id: request_id.clone(),
                    index: *index,
                }),
            ));
            entries.push(item(
                "Clone",
                Message::Response(ResponseMsg::ExampleCloneAsked {
                    collection_id: collection_id.clone(),
                    request_id: request_id.clone(),
                    index: *index,
                }),
            ));
            entries.push(item(
                "Generate Code",
                Message::Response(ResponseMsg::ExampleGenerateCode {
                    collection_id: collection_id.clone(),
                    request_id: request_id.clone(),
                    index: *index,
                }),
            ));
            entries.push(Entry::Separator);
            entries.push(
                Item::new(
                    "Delete",
                    Message::Response(ResponseMsg::ExampleDeleteAsked {
                        collection_id: collection_id.clone(),
                        request_id: request_id.clone(),
                        index: *index,
                    }),
                )
                .styled(t.on_raised.status.error, UI_FONT)
                .into(),
            );
        }
        RowKind::Empty { .. } => {}
        // Scenario rows open the scenario tab on click and carry
        // their actions there; they have no tree context menu.
        RowKind::ScenarioGroup { .. }
        | RowKind::Scenario { .. }
        | RowKind::ScenarioEmpty { .. } => {}
    }
    if !contributed.is_empty() {
        entries.push(Entry::Separator);
        for item in contributed {
            entries.push(
                Item::new(
                    item.title.clone(),
                    side(SidebarMsg::ExtensionCommandTriggered {
                        extension_id: item.extension_id.clone(),
                        command_id: item.command_id.clone(),
                        title: item.title.clone(),
                    }),
                )
                .into(),
            );
        }
    }
    menu::scrollable_panel(t, entries, ROW_MENU_WIDTH)
}

fn new_request_msg(parent_id: String, parent_is_collection: bool) -> Message {
    Message::Sidebar(SidebarMsg::NewRequestIn {
        parent_id,
        parent_is_collection,
    })
}

fn new_folder_msg(parent_id: String, parent_is_collection: bool) -> Message {
    Message::Sidebar(SidebarMsg::NewFileOpened {
        parent_id,
        parent_is_collection,
        kind: NewFileKind::Folder,
    })
}

fn new_file_msg(parent_id: String, parent_is_collection: bool, kind: NewFileKind) -> Message {
    Message::Sidebar(SidebarMsg::NewFileOpened {
        parent_id,
        parent_is_collection,
        kind,
    })
}

/// Fetches the collection's source again; for collections imported from a
/// URL.
pub fn refresh_message(collection_id: String) -> Message {
    Message::Import(ImportMsg::Refresh(RefreshMsg::Asked(collection_id)))
}

pub fn new_menu(state: &AppState, t: &'static Tokens) -> Element<'static, Message> {
    // Bruno's "+" menu order: Create Collection, Open Collection,
    // Import Collection, then the request/folder creators.
    let mut entries = vec![
        Item::new(
            t!("sidebar.collections.menu.new_collection").to_string(),
            Message::Sidebar(SidebarMsg::CreateCollectionOpened),
        )
        .icon(icons::folder_plus())
        .into(),
        Item::new(
            t!("sidebar.collections.menu.open_project_folder").to_string(),
            Message::Import(ImportMsg::ImportCollectionFolder),
        )
        .icon(icons::folder())
        .into(),
        Item::new(
            t!("sidebar.collections.menu.import_curl").to_string(),
            Message::Request(RequestMsg::OpenImportDialog),
        )
        .icon(icons::import())
        .shortcut(crate::ui::settings::shortcuts::active_display("import_curl").unwrap_or_default())
        .into(),
        Entry::Separator,
        Item::new(
            t!("sidebar.collections.menu.new_request").to_string(),
            Message::Request(RequestMsg::NewTab),
        )
        .icon(icons::file_plus())
        .shortcut(crate::ui::settings::shortcuts::active_display("new_tab").unwrap_or_default())
        .into(),
        Item::new(
            "New WebSocket Request",
            Message::Request(RequestMsg::NewTabOf(crate::message::RequestKind::WebSocket)),
        )
        .icon(icons::file_plus())
        .into(),
        Item::new(
            "New SSE Request",
            Message::Request(RequestMsg::NewTabOf(crate::message::RequestKind::Sse)),
        )
        .icon(icons::file_plus())
        .into(),
        Item::new(
            "New gRPC Request",
            Message::Request(RequestMsg::NewTabOf(crate::message::RequestKind::Grpc)),
        )
        .icon(icons::file_plus())
        .into(),
        Item::new(
            t!("sidebar.collections.menu.new_folder").to_string(),
            Message::Sidebar(SidebarMsg::FolderDialog(FolderDialogMsg::Opened)),
        )
        .icon(icons::folder())
        .into(),
        Entry::Separator,
        Item::new(
            t!("sidebar.action.export").to_string(),
            Message::Import(ImportMsg::ExportAllCollections),
        )
        .icon(icons::export())
        .into(),
        Entry::Separator,
        Entry::Section("COLLECTION FOLDERS".to_owned()),
    ];
    let active_folder = state
        .collection_folders
        .active()
        .map(|info| info.path.as_path());
    for folder in state.collection_folders.recent() {
        entries.push(Entry::Custom(collection_folder_row(
            t,
            folder,
            active_folder == Some(folder.path.as_path()),
        )));
    }
    entries.push(
        Item::new(
            "Open collection folder…",
            Message::Workspace(WorkspaceMsg::CollectionFolderPick),
        )
        .icon(icons::folder())
        .into(),
    );
    entries.push(
        Item::new(
            "Convert active collection to folder…",
            Message::Workspace(WorkspaceMsg::CollectionConvertPick),
        )
        .icon(icons::folder())
        .into(),
    );
    menu::scrollable_panel(t, entries, NEW_MENU_WIDTH)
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
        icons::folder_element(ICON_MD, t.on_raised.text_muted),
        text(folder.name.clone())
            .size(TEXT_SM + 1.0)
            .font(if active { UI_FONT_MEDIUM } else { UI_FONT })
            .color(t.text)
            .width(Length::Fill)
            .wrapping(iced_core::text::Wrapping::None),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if active {
        content = content.push(icons::check().size(TEXT_SM).color(t.accent_text));
    }
    let open = crate::ui::components::tooltip::tooltip(
        t,
        button(container(content).center_y(Length::Fill))
            .on_press(Message::Workspace(WorkspaceMsg::CollectionFolderOpen(
                folder.path.clone(),
            )))
            .width(Length::Fill)
            .height(CONTROL_LG)
            .padding(Padding::from([0.0, SPACE_MD]))
            .style(move |_, status| menu::item_style(t, status)),
        folder.path.display().to_string(),
        None,
    );
    let forget = menu::row_action(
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
