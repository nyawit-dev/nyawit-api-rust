use iced::Element;

use rust_i18n::t;

use crate::message::{
    FolderDialogMsg, ImportMsg, Message, RefreshMsg, RequestMsg, RunnerMsg, SidebarMsg,
    WorkspaceMsg,
};
use crate::state::sidebar::{DeleteTarget, RenameTarget};
use crate::ui::components::menu::{self, Entry, Item};
use crate::ui::components::tooltip::shortcut;
use crate::ui::icons;
use crate::ui::theme::{Tokens, UI_FONT};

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
        RowKind::Empty { .. } => {}
    }
    menu::panel(t, entries, ROW_MENU_WIDTH)
}

/// The sidebar header's "New" menu. "New folder" asks where the folder goes.
pub fn new_menu(t: &'static Tokens) -> Element<'static, Message> {
    let entries = vec![
        Item::new(
            t!("sidebar.collections.menu.new_request").to_string(),
            Message::Request(RequestMsg::NewTab),
        )
        .icon(icons::file_plus())
        .shortcut(shortcut("T"))
        .into(),
        Item::new(
            "New WebSocket request",
            Message::Request(RequestMsg::NewTabOf(crate::message::RequestKind::WebSocket)),
        )
        .icon(icons::file_plus())
        .into(),
        Item::new(
            "New SSE request",
            Message::Request(RequestMsg::NewTabOf(crate::message::RequestKind::Sse)),
        )
        .icon(icons::file_plus())
        .into(),
        Item::new(
            "New gRPC request",
            Message::Request(RequestMsg::NewTabOf(crate::message::RequestKind::Grpc)),
        )
        .icon(icons::file_plus())
        .into(),
        Item::new(
            t!("sidebar.collections.menu.new_collection").to_string(),
            Message::Sidebar(SidebarMsg::NewCollection),
        )
        .icon(icons::folder_plus())
        .into(),
        Item::new(
            t!("sidebar.collections.menu.new_folder").to_string(),
            Message::Sidebar(SidebarMsg::FolderDialog(FolderDialogMsg::Opened)),
        )
        .icon(icons::folder())
        .into(),
        Entry::Separator,
        Item::new(
            t!("sidebar.collections.menu.import_curl").to_string(),
            Message::Request(RequestMsg::OpenImportDialog),
        )
        .icon(icons::import())
        .shortcut(shortcut("I"))
        .into(),
        Item::new(
            t!("sidebar.collections.menu.open_project_folder").to_string(),
            Message::Import(ImportMsg::ImportCollectionFolder),
        )
        .icon(icons::folder())
        .into(),
        Item::new(
            t!("sidebar.action.export").to_string(),
            Message::Import(ImportMsg::ExportAllCollections),
        )
        .icon(icons::export())
        .into(),
    ];
    menu::panel(t, entries, NEW_MENU_WIDTH)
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
