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

pub(in crate::app) use collection_menu::apply_collection_files_for_level;
pub(in crate::app) use collection_menu::refresh_collection_files;
pub(in crate::app) use environments::ensure_editor_open;
pub(in crate::app) use environments::save as save_environment;
pub(crate) use extensions::auto_update_task as extensions_auto_update_task;
pub(crate) use extensions::cleanup_task as extensions_cleanup_task;
pub(crate) use extensions::defaults_task as extensions_defaults_task;
pub(crate) use extensions::reconcile;
pub(crate) use extensions::refresh_component_slots;
pub(in crate::app) use tree::finish_rename;
pub(super) use tree::{NEW_COLLECTION, new_collection};

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) -> Task<Message> {
    match msg {
        SidebarMsg::ToggleCollapsed => state.sidebar.collapsed = !state.sidebar.collapsed,
        SidebarMsg::TreeScrolled(y) => state.sidebar.tree_scroll = y,
        SidebarMsg::HistoryScrolled(y) => state.sidebar.history_scroll = y,
        SidebarMsg::GitScrolled(y) => state.sidebar.git_scroll = y,
        SidebarMsg::ExtListScrolled { marketplace, y } => {
            if marketplace {
                state.sidebar.ext_marketplace_scroll = y;
            } else {
                state.sidebar.ext_installed_scroll = y;
            }
        }
        SidebarMsg::EnvScrolled(y) => state.sidebar.env_scroll = y,
        SidebarMsg::EnvEditorScrolled(y) => state.sidebar.env_editor_scroll = y,
        SidebarMsg::EnvCompareScrolled(y) => state.sidebar.env_compare_scroll = y,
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
        SidebarMsg::ExtensionSelected(_)
        | SidebarMsg::ExtensionToggled(_)
        | SidebarMsg::ExtensionTabChanged(_)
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
        | SidebarMsg::ExtensionStorePinnedKeyChanged(_)
        | SidebarMsg::ExtensionChannelChanged(_)
        | SidebarMsg::ExtensionSettingChanged { .. }
        | SidebarMsg::ExtensionRequestAuthChanged { .. }
        | SidebarMsg::ExtensionAllowlistChanged { .. }
        | SidebarMsg::ExtensionAllowedCollectionsChanged { .. }
        | SidebarMsg::ExtensionLocalPollTick
        | SidebarMsg::ExtensionStoreAdded
        | SidebarMsg::ExtensionStoreRemoveAsked(_)
        | SidebarMsg::ExtensionStoreToggled(_)
        | SidebarMsg::ExtensionDetailClosed
        | SidebarMsg::ExtensionNoticeDismissed
        | SidebarMsg::ExtensionStoreCatalogsReady(_)
        | SidebarMsg::ExtensionLocalPathChanged(_)
        | SidebarMsg::ExtensionLocalPickAsked
        | SidebarMsg::ExtensionLocalFolderPicked(_)
        | SidebarMsg::ExtensionLocalInstallAsked
        | SidebarMsg::ExtensionDefaultsReady(_)
        | SidebarMsg::ExtensionDownloadReady(_)
        | SidebarMsg::ExtensionSafeModeToggled
        | SidebarMsg::ExtensionRepairAsked(_)
        | SidebarMsg::ExtensionAutoUpdateTick
        | SidebarMsg::ExtensionCatalogRefreshAsked
        | SidebarMsg::ExtensionUiOpen { .. }
        | SidebarMsg::ExtensionWorkspaceViewOpen { .. }
        | SidebarMsg::ExtensionWorkspaceViewClosed
        | SidebarMsg::ExtensionWorkspaceTabSelected { .. }
        | SidebarMsg::ExtensionWorkspaceTabClosed { .. }
        | SidebarMsg::ExtensionPanelClosed { .. }
        | SidebarMsg::ExtensionUiEvent { .. }
        | SidebarMsg::ExtensionUiResult { .. }
        | SidebarMsg::ExtensionSettingsViewClosed
        | SidebarMsg::ExtensionReportBug(_)
        | SidebarMsg::ExtensionCommandTriggered { .. }
        | SidebarMsg::ExtensionUiActionsReady { .. }
        | SidebarMsg::ExtensionUiInputChanged { .. }
        | SidebarMsg::ExtensionNoticeSet(_)
        | SidebarMsg::ExtensionAutoUpdateCatalogReady(_)
        | SidebarMsg::ExtensionMaintenanceReady(_) => return extensions::handle(state, msg),
        SidebarMsg::HistoryEntryDeleted(id) => history::delete(state, &id),
        SidebarMsg::HistoryPruned(days) => history::prune(state, days),
        SidebarMsg::DeleteAsked(_)
        | SidebarMsg::DeleteConfirmed
        | SidebarMsg::DeleteCancelled
        | SidebarMsg::DeleteRequest { .. }
        | SidebarMsg::EnvironmentDeleted(_)
        | SidebarMsg::UndoDelete
        | SidebarMsg::UndoExpired(_) => return delete::handle(state, msg),
        SidebarMsg::EnvironmentComparePickerOpened(id) => {
            environments::handle(state, SidebarMsg::EnvironmentComparePickerOpened(id));
            if state.sidebar.env_compare_picker.is_some() {
                return iced::widget::operation::focus(
                    crate::ui::sidebar::environments::COMPARE_SEARCH_ID,
                );
            }
        }
        SidebarMsg::EnvironmentSelected(_)
        | SidebarMsg::EnvironmentCreated
        | SidebarMsg::EnvironmentDuplicated(_)
        | SidebarMsg::EnvironmentComparePickerQueryChanged(_)
        | SidebarMsg::EnvironmentComparePickerClosed
        | SidebarMsg::EnvironmentCompareOpened(..)
        | SidebarMsg::EnvironmentCompareClosed
        | SidebarMsg::EnvironmentCompareFilterChanged(_)
        | SidebarMsg::EnvironmentCompareCopy { .. }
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
    let refresh_git = panel == SidebarPanel::Git
        && !state
            .git
            .last_refresh
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(15));
    let environments = panel == SidebarPanel::Environments;
    let flows = panel == SidebarPanel::Flows;
    let load_test = panel == SidebarPanel::LoadTest;
    let extensions_panel = panel == SidebarPanel::Extensions;
    state.sidebar.panel = panel;
    state.sidebar.collapsed = false;
    let restore_scroll: Task<Message> = match &state.sidebar.panel {
        SidebarPanel::Collections if state.sidebar.tree_scroll > 0.0 => {
            iced::widget::operation::scroll_to(
                crate::ui::sidebar::collections::COLLECTIONS_TREE_ID,
                iced::widget::operation::AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(state.sidebar.tree_scroll),
                },
            )
        }
        SidebarPanel::History if state.sidebar.history_scroll > 0.0 => {
            iced::widget::operation::scroll_to(
                crate::ui::sidebar::history::HISTORY_LIST_ID,
                iced::widget::operation::AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(state.sidebar.history_scroll),
                },
            )
        }
        SidebarPanel::Environments if state.sidebar.env_scroll > 0.0 => {
            iced::widget::operation::scroll_to(
                crate::ui::sidebar::environments::ENV_LIST_ID,
                iced::widget::operation::AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(state.sidebar.env_scroll),
                },
            )
        }
        SidebarPanel::Git if state.sidebar.git_scroll > 0.0 => iced::widget::operation::scroll_to(
            crate::ui::sidebar::git::GIT_LIST_ID,
            iced::widget::operation::AbsoluteOffset {
                x: Some(0.0),
                y: Some(state.sidebar.git_scroll),
            },
        ),
        SidebarPanel::Extensions => match state.sidebar.extension_tab {
            crate::ui::sidebar::extensions::ExtTab::Installed
                if state.sidebar.ext_installed_scroll > 0.0 =>
            {
                iced::widget::operation::scroll_to(
                    crate::ui::sidebar::extensions::EXT_INSTALLED_ID,
                    iced::widget::operation::AbsoluteOffset {
                        x: Some(0.0),
                        y: Some(state.sidebar.ext_installed_scroll),
                    },
                )
            }
            crate::ui::sidebar::extensions::ExtTab::Marketplace
                if state.sidebar.ext_marketplace_scroll > 0.0 =>
            {
                iced::widget::operation::scroll_to(
                    crate::ui::sidebar::extensions::EXT_MARKETPLACE_ID,
                    iced::widget::operation::AbsoluteOffset {
                        x: Some(0.0),
                        y: Some(state.sidebar.ext_marketplace_scroll),
                    },
                )
            }
            _ => Task::none(),
        },
        _ => Task::none(),
    };
    if environments {
        // The list alone is half the Bruno split: entering the panel
        // opens an environment's variables in the main area at once.
        environments::ensure_editor_open(state);
    }
    let scenario_task = if flows || load_test {
        let target_mode = if load_test {
            nyawit_core::scenario::ScenarioMode::Load
        } else {
            nyawit_core::scenario::ScenarioMode::Flow
        };
        let open_task = if state.scenario_dialog.is_none()
            && let Some(first_id) = state.collections.first().map(|c| c.id.clone())
        {
            crate::app::update::scenario::handle(
                state,
                crate::message::ScenarioMsg::Opened(first_id),
            )
        } else {
            Task::none()
        };
        if let Some(dialog) = &mut state.scenario_dialog {
            if dialog.mode != target_mode {
                dialog.stash_panel_texts();
                dialog.mode = target_mode;
                dialog.restore_panel_texts();
                dialog.inspector_open = false;
                dialog.picker_open = false;
                dialog.history_open = false;
                dialog.report = None;
                dialog.result_stale = false;
                // Keep the two menus completely separate: never show a Flow file inside Load Test or vice versa.
                if let Some(sel) = dialog.selected.as_deref()
                    && dialog
                        .scenarios
                        .iter()
                        .find(|f| f.stem == sel)
                        .is_some_and(|f| f.mode != target_mode)
                {
                    let name = match target_mode {
                        nyawit_core::scenario::ScenarioMode::Flow => "New flow",
                        nyawit_core::scenario::ScenarioMode::Load => "New load test",
                    };
                    dialog.selected = None;
                    dialog.draft = nyawit_core::scenario::Scenario::new(name);
                    dialog.draft.mode = target_mode;
                    dialog.step_drafts.clear();
                    dialog.rename_text.clear();
                    dialog.dirty = false;
                }
                dialog.revalidate();
            }
        }
        state.sidebar.panel = if load_test {
            SidebarPanel::LoadTest
        } else {
            SidebarPanel::Flows
        };
        open_task
    } else {
        Task::none()
    };
    let refresh_task = if refresh_git {
        Task::done(Message::Git(GitMsg::Refresh))
    } else if extensions_panel {
        // Opening the Extensions panel refreshes stale/cached catalogs
        // while keeping already-Loaded catalogs instant within 5 minutes.
        extensions::fetch_catalog_task(state)
    } else {
        Task::none()
    };
    Task::batch([restore_scroll, refresh_task, scenario_task])
}

#[cfg(test)]
mod open_bench;
