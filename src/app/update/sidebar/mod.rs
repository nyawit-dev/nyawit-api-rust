mod delete;
mod environments;
mod folder_dialog;
mod history;
mod mock;
mod tree;

use iced::Task;
use nyawit_core::store::HistoryStore;

use crate::app::AppState;
use crate::message::{GitMsg, Message, SidebarMsg, SidebarPanel};

pub(super) use tree::{NEW_COLLECTION, new_collection};
pub(in crate::app) use tree::finish_rename;

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) -> Task<Message> {
    match msg {
        SidebarMsg::ToggleCollapsed => state.sidebar.collapsed = !state.sidebar.collapsed,
        SidebarMsg::TreeScrolled(y) => state.sidebar.tree_scroll = y,
        SidebarMsg::PanelSelected(panel) => return select_panel(state, panel),
        SidebarMsg::HistoryEntryOpened(id) => return history::open(state, id),
        SidebarMsg::HistoryRequestLoaded(result) => history::loaded(state, result),
        SidebarMsg::FolderDialog(msg) => return folder_dialog::handle(state, msg),
        SidebarMsg::ClearHistory => {
            state.history.clear();
            if let Some(store) = &state.store {
                store.write_with(HistoryStore::clear_history, |e| Message::App(crate::message::AppMsg::StoreFailed(e)));
            }
        }
        SidebarMsg::DeleteAsked(_)
        | SidebarMsg::DeleteConfirmed
        | SidebarMsg::DeleteCancelled
        | SidebarMsg::DeleteRequest { .. }
        | SidebarMsg::EnvironmentDeleted(_)
        | SidebarMsg::UndoDelete
        | SidebarMsg::UndoExpired(_) => return delete::handle(state, msg),
        SidebarMsg::EnvironmentSelected(_)
        | SidebarMsg::EnvironmentCreated
        | SidebarMsg::EnvironmentToggleEdit(_)
        | SidebarMsg::EnvironmentVarAdded(_)
        | SidebarMsg::EnvironmentVarKeyChanged(..)
        | SidebarMsg::EnvironmentVarValueChanged(..)
        | SidebarMsg::EnvironmentVarRemoved(..)
        | SidebarMsg::CollectionVarToggleEdit(_)
        | SidebarMsg::CollectionVarAdded(_)
        | SidebarMsg::CollectionVarKeyChanged(..)
        | SidebarMsg::CollectionVarValueChanged(..)
        | SidebarMsg::CollectionVarRemoved(..) => environments::handle(state, msg),
        SidebarMsg::Mock(msg) => return mock::handle(state, msg),
        tree_msg => return tree::handle(state, tree_msg),
    }
    Task::none()
}

/// Selecting the open panel again collapses the sidebar. Selecting
/// Collections also triggers a flows load when boot didn't already do
/// one, guarded by `flows_loaded`.
fn select_panel(state: &mut AppState, panel: SidebarPanel) -> Task<Message> {
    let load_flows = panel == SidebarPanel::Collections && !state.sidebar.flows_loaded;
    if load_flows {
        state.sidebar.flows_loaded = true;
    }
    let load = if load_flows {
        super::flow::load_task(state)
    } else {
        Task::none()
    };
    if state.sidebar.panel == panel && !state.sidebar.collapsed {
        state.sidebar.collapsed = true;
        return load;
    }
    let refresh_git = panel == SidebarPanel::Git;
    state.sidebar.panel = panel;
    state.sidebar.collapsed = false;
    if refresh_git {
        Task::batch([load, Task::done(Message::Git(GitMsg::Refresh))])
    } else {
        load
    }
}

#[cfg(test)]
mod open_bench;
