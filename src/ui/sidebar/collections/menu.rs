use iced::widget::{button, container, row, text};
use iced::{Alignment, Element, Length, Padding};

use rust_i18n::t;

use crate::app::AppState;
use crate::message::{
    FolderDialogMsg, ImportMsg, Message, RefreshMsg, RequestMsg, ResponseMsg, RunnerMsg,
    SidebarMsg, WorkspaceMsg,
};
use crate::state::sidebar::{DeleteTarget, RenameTarget};
use crate::ui::components::menu::{self, Entry, Item};
use crate::ui::components::tooltip::shortcut;
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_LG, ICON_MD, SPACE_MD, SPACE_XS, TEXT_SM, Tokens, UI_FONT, UI_FONT_MEDIUM,
};

use super::model::{Row, RowKind};

const ROW_MENU_WIDTH: f32 = 200.0;
const NEW_MENU_WIDTH: f32 = 320.0;

/// The actions of one tree row, shown under its "…" button.
pub fn row_menu(t: &'static Tokens, row: &Row) -> Element<'static, Message> {
    let side = Message::Sidebar;
    let id = row.id.clone();
    let mut entries: Vec<Entry<'static, Message>> = Vec::new();
    let delete = |msg: SidebarMsg| -> Entry<'static, Message> {
        Item::new(t!("sidebar.action.delete").to_string(), side(msg))
            .icon(icons::trash())
            .styled(t.on_raised.status.error, UI_FONT)
            .into()
    };
    match &row.kind {
        RowKind::Collection { .. } | RowKind::Folder { .. } => {
            let parent_is_collection = matches!(row.kind, RowKind::Collection { .. });
            entries.push(new_request(id.clone(), parent_is_collection));
            entries.push(new_folder(id.clone(), parent_is_collection));
            entries.push(Entry::Separator);
            let target = if parent_is_collection {
                RenameTarget::Collection { id: id.clone() }
            } else {
                RenameTarget::Group { id: id.clone() }
            };
            entries.push(rename(target));
            if let RowKind::Collection {
                refreshable: true, ..
            } = row.kind
            {
                entries.push(refresh(id.clone()));
            }
            if parent_is_collection {
                entries.push(
                    Item::new(
                        t!("sidebar.collections.menu.run_collection").to_string(),
                        Message::Runner(RunnerMsg::Opened(id.clone())),
                    )
                    .icon(icons::play())
                    .into(),
                );
                entries.push(
                    Item::new(
                        t!("sidebar.action.export").to_string(),
                        Message::Import(ImportMsg::OpenExportDialog(id.clone())),
                    )
                    .icon(icons::export())
                    .into(),
                );
                entries.push(
                    Item::new(
                        t!("sidebar.collections.menu.generate_docs").to_string(),
                        Message::Import(ImportMsg::GenerateDocs(id.clone())),
                    )
                    .icon(icons::globe())
                    .into(),
                );
                entries.push(
                    Item::new(
                        t!("sidebar.collections.menu.show_location").to_string(),
                        side(SidebarMsg::ShowCollectionLocation(id.clone())),
                    )
                    .icon(icons::folder())
                    .into(),
                );
                entries.push(
                    Item::new(
                        t!("sidebar.collections.menu.move_into_workspace").to_string(),
                        side(SidebarMsg::MoveToWorkspace(id.clone())),
                    )
                    .icon(icons::folder())
                    .into(),
                );
            }
            entries.push(Entry::Separator);
            entries.push(delete(SidebarMsg::DeleteAsked(if parent_is_collection {
                DeleteTarget::Collection(id)
            } else {
                DeleteTarget::Folder(id)
            })));
        }
        RowKind::Request { collection_id, .. } => {
            entries.push(
                Item::new(
                    t!("sidebar.action.duplicate").to_string(),
                    side(SidebarMsg::CloneRequest {
                        id: id.clone(),
                        collection_id: collection_id.clone(),
                    }),
                )
                .icon(icons::copy())
                .into(),
            );
            entries.push(rename(RenameTarget::Request {
                id: id.clone(),
                collection_id: collection_id.clone(),
            }));
            entries.push(
                Item::new(
                    t!("sidebar.collections.menu.git_history").to_string(),
                    Message::Workspace(WorkspaceMsg::RequestHistoryOpened(id.clone())),
                )
                .icon(icons::history())
                .into(),
            );
            entries.push(Entry::Separator);
            entries.push(delete(SidebarMsg::DeleteRequest {
                id,
                collection_id: collection_id.clone(),
            }));
        }
        // Bruno's example menu, in its order.
        RowKind::Example {
            collection_id,
            request_id,
            index,
        } => {
            let (collection_id, request_id, index) =
                (collection_id.clone(), request_id.clone(), *index);
            entries.push(
                Item::new(
                    "Rename",
                    Message::Response(ResponseMsg::ExampleRenameAsked {
                        collection_id: collection_id.clone(),
                        request_id: request_id.clone(),
                        index,
                    }),
                )
                .icon(icons::edit())
                .into(),
            );
            entries.push(
                Item::new(
                    "Clone",
                    Message::Response(ResponseMsg::ExampleCloneAsked {
                        collection_id: collection_id.clone(),
                        request_id: request_id.clone(),
                        index,
                    }),
                )
                .icon(icons::copy())
                .into(),
            );
            entries.push(
                Item::new(
                    "Generate Code",
                    Message::Response(ResponseMsg::ExampleGenerateCode {
                        collection_id: collection_id.clone(),
                        request_id: request_id.clone(),
                        index,
                    }),
                )
                .icon(icons::code())
                .into(),
            );
            entries.push(Entry::Separator);
            entries.push(
                Item::new(
                    "Delete",
                    Message::Response(ResponseMsg::ExampleDeleteAsked {
                        collection_id,
                        request_id,
                        index,
                    }),
                )
                .icon(icons::trash())
                .styled(t.on_raised.status.error, UI_FONT)
                .into(),
            );
        }
        RowKind::Empty { .. } => {}
    }
    menu::panel(t, entries, ROW_MENU_WIDTH)
}

/// The sidebar header's "New" menu. "New folder" asks where the folder goes.
pub fn new_menu(state: &AppState, t: &'static Tokens) -> Element<'static, Message> {
    // Bruno's "+" menu order: Create Collection, Open Collection,
    // Import Collection, then the request/folder creators.
    let mut entries = vec![
        Item::new(
            t!("sidebar.collections.menu.new_collection").to_string(),
            Message::Sidebar(SidebarMsg::NewCollection),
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
        .shortcut(shortcut("I"))
        .into(),
        Entry::Separator,
        Item::new(
            t!("sidebar.collections.menu.new_request").to_string(),
            Message::Request(RequestMsg::NewTab),
        )
        .icon(icons::file_plus())
        .shortcut(shortcut("T"))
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
        icons::folder().size(ICON_MD).color(t.on_raised.text_muted),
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

fn new_request(parent_id: String, parent_is_collection: bool) -> Entry<'static, Message> {
    Item::new(
        t!("sidebar.collections.menu.new_request").to_string(),
        Message::Sidebar(SidebarMsg::NewRequestIn {
            parent_id,
            parent_is_collection,
        }),
    )
    .icon(icons::file_plus())
    .into()
}

fn new_folder(parent_id: String, parent_is_collection: bool) -> Entry<'static, Message> {
    Item::new(
        t!("sidebar.collections.menu.new_folder").to_string(),
        Message::Sidebar(SidebarMsg::NewGroupIn {
            parent_id,
            parent_is_collection,
        }),
    )
    .icon(icons::folder())
    .into()
}

/// Fetches the collection's source again; for collections imported from a
/// URL.
pub fn refresh_message(collection_id: String) -> Message {
    Message::Import(ImportMsg::Refresh(RefreshMsg::Asked(collection_id)))
}

fn refresh(collection_id: String) -> Entry<'static, Message> {
    Item::new(
        t!("sidebar.action.refresh_from_source").to_string(),
        refresh_message(collection_id),
    )
    .icon(icons::refresh())
    .into()
}

fn rename(target: RenameTarget) -> Entry<'static, Message> {
    Item::new(
        t!("sidebar.action.rename").to_string(),
        Message::Sidebar(SidebarMsg::RenameStarted(target)),
    )
    .icon(icons::edit())
    .into()
}
