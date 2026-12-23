mod collection_menu;
mod delete;
mod environments;
mod extensions;
mod folder_dialog;
mod history;
mod tree;

use iced::Task;
use nyawit_core::store::HistoryStore;

use crate::app::AppState;
use crate::message::{GitMsg, Message, SidebarMsg, SidebarPanel};

pub(in crate::app) use collection_menu::refresh_collection_files;
pub(in crate::app) use environments::ensure_editor_open;
pub(in crate::app) use environments::save as save_environment;
pub(in crate::app) use tree::finish_rename;
pub(super) use tree::{NEW_COLLECTION, new_collection};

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
                store.write_with(HistoryStore::clear_history, |e| {
                    Message::App(crate::message::AppMsg::StoreFailed(e))
                });
            }
        }
        SidebarMsg::HistoryQueryChanged(query) => state.sidebar.history_query = query,
        SidebarMsg::ExtensionQueryChanged(query) => state.sidebar.extension_query = query,
        SidebarMsg::ExtensionSelected(id) => {
            if crate::ui::sidebar::extensions::builtin(&id).is_some()
                || state.extension_ui.market_entry(&id).is_some()
                || state.extension_ui.installed(&id).is_some()
            {
                state.sidebar.extension_selected = Some(id);
            }
        }
        SidebarMsg::ExtensionToggled(id) => toggle_extension(state, &id),
        SidebarMsg::ExtensionTabChanged(_)
        | SidebarMsg::ExtensionVersionChosen(..)
        | SidebarMsg::ExtensionInstallAsked(_)
        | SidebarMsg::ExtensionUpdateAsked(_)
        | SidebarMsg::ExtensionUninstallAsked(_)
        | SidebarMsg::ExtensionConfirmConfirmed
        | SidebarMsg::ExtensionConfirmCancelled
        | SidebarMsg::ExtensionPinToggled(_)
        | SidebarMsg::ExtensionRollback(_)
        | SidebarMsg::ExtensionStoreNameChanged(_)
        | SidebarMsg::ExtensionStoreUrlChanged(_)
        | SidebarMsg::ExtensionStoreAdded
        | SidebarMsg::ExtensionStoreRemoveAsked(_)
        | SidebarMsg::ExtensionStoreToggled(_)
        | SidebarMsg::ExtensionDetailClosed
        | SidebarMsg::ExtensionNoticeDismissed => extensions::handle(state, msg),
        SidebarMsg::HistoryEntryDeleted(id) => history::delete(state, &id),
        SidebarMsg::HistoryPruned(days) => history::prune(state, days),
        SidebarMsg::DeleteAsked(_)
        | SidebarMsg::DeleteConfirmed
        | SidebarMsg::DeleteCancelled
        | SidebarMsg::DeleteRequest { .. }
        | SidebarMsg::EnvironmentDeleted(_)
        | SidebarMsg::UndoDelete
        | SidebarMsg::UndoExpired(_) => return delete::handle(state, msg),
        SidebarMsg::EnvironmentSelected(_)
        | SidebarMsg::EnvironmentCreated
        | SidebarMsg::EnvironmentDuplicated(_)
        | SidebarMsg::EnvironmentCompareOpened(..)
        | SidebarMsg::EnvironmentCompareClosed
        | SidebarMsg::EnvironmentOpened(_)
        | SidebarMsg::EnvironmentVarAdded(_)
        | SidebarMsg::EnvironmentVarKeyChanged(..)
        | SidebarMsg::EnvironmentVarValueChanged(..)
        | SidebarMsg::EnvironmentVarDescriptionChanged(..)
        | SidebarMsg::EnvironmentVarRemoved(..)
        | SidebarMsg::CollectionVariablesOpened(_)
        | SidebarMsg::CollectionVarAdded(_)
        | SidebarMsg::CollectionVarKeyChanged(..)
        | SidebarMsg::CollectionVarValueChanged(..)
        | SidebarMsg::CollectionVarDescriptionChanged(..)
        | SidebarMsg::CollectionVarRemoved(..) => environments::handle(state, msg),
        SidebarMsg::CreateCollectionOpened
        | SidebarMsg::CloneCollectionOpened(_)
        | SidebarMsg::CreateCollectionNameChanged(_)
        | SidebarMsg::CreateCollectionLocationChanged(_)
        | SidebarMsg::CreateCollectionBrowse
        | SidebarMsg::CreateCollectionLocationPicked(_)
        | SidebarMsg::CreateCollectionFolderNameChanged(_)
        | SidebarMsg::CreateCollectionFolderEditToggled
        | SidebarMsg::CreateCollectionFolderReset
        | SidebarMsg::CreateCollectionOptionsToggled
        | SidebarMsg::CreateCollectionFormatChanged(_)
        | SidebarMsg::CreateCollectionConfirmed
        | SidebarMsg::CreateCollectionCancelled
        | SidebarMsg::NewFileOpened { .. }
        | SidebarMsg::NewFileNameChanged(_)
        | SidebarMsg::NewFileConfirmed
        | SidebarMsg::NewFileCancelled
        | SidebarMsg::FileOpened(_)
        | SidebarMsg::FileContentChanged(_)
        | SidebarMsg::FileSaved
        | SidebarMsg::FilePreviewToggled(_)
        | SidebarMsg::FilePreviewInBrowser
        | SidebarMsg::FileEditorClosed
        | SidebarMsg::CloneItem(_)
        | SidebarMsg::CopyItem(_)
        | SidebarMsg::CollapseCollection(_)
        | SidebarMsg::RevealItem(_)
        | SidebarMsg::OpenTerminal(_)
        | SidebarMsg::IgnoreFolder(_)
        | SidebarMsg::InfoOpened(_)
        | SidebarMsg::InfoClosed
        | SidebarMsg::SettingsOpened(_)
        | SidebarMsg::SettingsTabChanged(_)
        | SidebarMsg::SettingsDocsChanged(_)
        | SidebarMsg::SettingsSaved
        | SidebarMsg::SettingsClosed
        | SidebarMsg::SettingsDescriptionChanged(_)
        | SidebarMsg::SettingsTagInputChanged(_)
        | SidebarMsg::SettingsTagAdded
        | SidebarMsg::SettingsTagRemoved(_)
        | SidebarMsg::SettingsFieldChanged(..)
        | SidebarMsg::SettingsAuthTypeChanged(_)
        | SidebarMsg::SettingsRowChanged(..)
        | SidebarMsg::SettingsRowAdded(_)
        | SidebarMsg::SettingsRowRemoved(..)
        | SidebarMsg::SettingsRowToggled(..)
        | SidebarMsg::SettingsScriptChanged(..)
        | SidebarMsg::ShareOpened(_)
        | SidebarMsg::ShareTabChanged(_)
        | SidebarMsg::ShareFormatChanged(_)
        | SidebarMsg::ShareProceed
        | SidebarMsg::ShareGitInit
        | SidebarMsg::ShareEmbedCopy
        | SidebarMsg::ShareClosed
        | SidebarMsg::RemoveCollectionAsked(_)
        | SidebarMsg::RemoveCollectionConfirmed
        | SidebarMsg::RemoveCollectionCancelled
        | SidebarMsg::MoveWorkspaceConfirmed
        | SidebarMsg::MoveWorkspaceCancelled
        | SidebarMsg::OpenApiOpened(_)
        | SidebarMsg::OpenApiTabChanged(_)
        | SidebarMsg::OpenApiUrlChanged(_)
        | SidebarMsg::OpenApiConnect
        | SidebarMsg::OpenApiFilePicked(_)
        | SidebarMsg::OpenApiClosed
        | SidebarMsg::GenerateCodeRequest { .. }
        | SidebarMsg::CreateExampleRequest { .. } => {
            return collection_menu::handle(state, msg);
        }
        tree_msg => return tree::handle(state, tree_msg),
    }
    Task::none()
}

/// Selecting the open panel again collapses the sidebar.
fn select_panel(state: &mut AppState, panel: SidebarPanel) -> Task<Message> {
    if state.sidebar.panel == panel && !state.sidebar.collapsed {
        state.sidebar.collapsed = true;
        return Task::none();
    }
    let refresh_git = panel == SidebarPanel::Git;
    let environments = panel == SidebarPanel::Environments;
    state.sidebar.panel = panel;
    state.sidebar.collapsed = false;
    if environments {
        // The list alone is half the Bruno split: entering the panel
        // opens an environment's variables in the main area at once.
        environments::ensure_editor_open(state);
    }
    if refresh_git {
        Task::done(Message::Git(GitMsg::Refresh))
    } else {
        Task::none()
    }
}

#[cfg(test)]
mod open_bench;

/// Switch a built-in extension on/off from the Extensions panel.
/// Only catalog ids, only actionable ones. Switching on records the
/// grant bound to the permission set declared right now (re-approval
/// after a changed set included); off revokes it. A choice restating
/// the default drops the override.
fn toggle_extension(state: &mut AppState, id: &str) {
    use crate::ui::sidebar::extensions as ext_ui;
    if let Some(ext) = ext_ui::builtin(id).filter(|ext| ext.actionable) {
        let on = !ext_ui::is_enabled(&state.extension_enabled, &state.extension_grants, ext);
        if on {
            state
                .extension_grants
                .insert(id.to_owned(), ext_ui::declared_permissions(ext));
        } else {
            state.extension_grants.remove(id);
        }
        if on == ext.default_enabled {
            state.extension_enabled.remove(id);
        } else {
            state.extension_enabled.insert(id.to_owned(), on);
        }
    }
}
