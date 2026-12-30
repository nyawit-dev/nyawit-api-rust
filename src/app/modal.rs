//! The modal stack: every surface that owns the keyboard, in the
//! order the layout renders them (first = topmost = the one drawn).
//!
//! Before this, priority was an implicit if-else chain in the layout
//! and `modal_open` was a second hand-kept list — and the two had
//! already drifted: a contributed extension `dialog` panel rendered
//! as a modal card but was missing from `modal_open`, so app
//! shortcuts and Tab traversal stayed live behind it. Both now read
//! this one stack: the layout draws the top, the keyboard gate asks
//! whether the stack is empty, and focus restoration watches the top
//! change.

use super::AppState;

/// One modal surface. Variants are ordered by render priority in
/// [`AppState::modal_stack`], not by declaration order here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModalKind {
    QuitConfirm,
    CloseConfirm,
    Productivity,
    BruMigrationDetail,
    CollectionDialog,
    GlobalSearch,
    Palette,
    GitRestoreConfirm,
    GitDialog,
    GitConflictDialog,
    EnvComparePicker,
    ExportOrRunner,
    ImportClash,
    Refresh,
    DeleteConfirm,
    CollectionLocation,
    FolderDialog,
    ExampleDialog,
    SaveDialog,
    WorkspaceDialog,
    CollabDialog,
    ToolsDialog,
    CodegenDialog,
    ImportDialog,
    Settings,
    /// A contributed extension view docked as `dialog`: a plugin
    /// dialog is a modal like any other, however it was opened.
    PluginDialog,
    /// Extension confirmations and notices.
    ExtensionDialog,
}

impl AppState {
    /// Every modal currently up, topmost first. The layout renders
    /// only the top; the rest wait underneath and surface in this
    /// order as the ones above them close, instead of whichever
    /// if-else branch happened to come first.
    pub(crate) fn modal_stack(&self) -> Vec<ModalKind> {
        let mut stack = Vec::new();
        let mut push = |kind: ModalKind, up: bool| {
            if up {
                stack.push(kind);
            }
        };
        push(ModalKind::QuitConfirm, self.quit_confirm);
        push(ModalKind::CloseConfirm, self.close_confirm_tab.is_some());
        push(ModalKind::Productivity, self.productivity.open);
        push(
            ModalKind::BruMigrationDetail,
            self.bru_migration_detail_open && self.bru_migration_dialog.is_some(),
        );
        push(
            ModalKind::CollectionDialog,
            self.sidebar.create_collection.is_some()
                || self.sidebar.new_file.is_some()
                || self.sidebar.share_collection.is_some()
                || self.sidebar.remove_collection.is_some()
                || self.sidebar.move_workspace.is_some()
                || self.sidebar.info_dialog.is_some()
                || self.sidebar.openapi_dialog.is_some()
                || self.sidebar.collection_settings.is_some(),
        );
        push(ModalKind::GlobalSearch, self.global_search.is_some());
        push(ModalKind::Palette, self.palette_open);
        push(
            ModalKind::GitRestoreConfirm,
            self.git_restore_confirm.is_some(),
        );
        push(ModalKind::GitDialog, self.git.prompt.is_some());
        push(
            ModalKind::GitConflictDialog,
            self.git.conflict_dialog.is_some(),
        );
        push(
            ModalKind::EnvComparePicker,
            self.sidebar.env_compare_picker.is_some(),
        );
        // Scenarios are not a modal: the scenario surface is a full
        // tab in the main area, with the collection tree visible
        // beside it, so it never owns the keyboard or dims the app.
        push(
            ModalKind::ExportOrRunner,
            self.runner_dialog.is_some() || self.export_dialog_collection.is_some(),
        );
        push(ModalKind::ImportClash, self.sidebar.import_clash.is_some());
        push(ModalKind::Refresh, self.refresh.is_some());
        push(
            ModalKind::DeleteConfirm,
            self.sidebar.confirm_delete.is_some(),
        );
        push(
            ModalKind::CollectionLocation,
            self.sidebar.collection_location.is_some(),
        );
        push(
            ModalKind::FolderDialog,
            self.sidebar.folder_dialog.is_some(),
        );
        push(ModalKind::ExampleDialog, self.example_dialog.is_some());
        push(ModalKind::SaveDialog, self.save_dialog.is_some());
        push(ModalKind::WorkspaceDialog, self.workspace_dialog.is_some());
        push(ModalKind::CollabDialog, self.collab_dialog.is_some());
        push(ModalKind::ToolsDialog, self.tools_dialog.is_some());
        push(ModalKind::CodegenDialog, self.codegen_dialog.is_some());
        push(ModalKind::ImportDialog, self.import_dialog_open);
        push(ModalKind::Settings, self.settings_page.is_some());
        push(
            ModalKind::PluginDialog,
            self.sidebar
                .extension_panels
                .iter()
                .any(|panel| panel.placement == nyawit_extensions::ViewPlacement::Dialog),
        );
        push(
            ModalKind::ExtensionDialog,
            self.sidebar.extension_confirm.is_some() || self.sidebar.extension_notice.is_some(),
        );
        stack
    }

    /// The modal that owns the keyboard right now, if any.
    pub(crate) fn modal_top(&self) -> Option<ModalKind> {
        self.modal_stack().first().copied()
    }

    /// A dialog, the palette or Settings covers the window and owns
    /// the keyboard.
    pub(crate) fn modal_open(&self) -> bool {
        self.modal_top().is_some()
    }
}

#[cfg(test)]
mod tests {
    use crate::state::sidebar::OpenExtensionPanel;
    use crate::test_support::TempDir;

    #[test]
    fn a_plugin_dialog_panel_is_modal_and_waits_under_settings() {
        let dir = TempDir::new("modal-stack");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        assert!(!state.modal_open());
        state.sidebar.extension_panels.push(OpenExtensionPanel {
            extension_id: "acme.panel".to_owned(),
            view_id: "main".to_owned(),
            title: "Panel".to_owned(),
            placement: nyawit_extensions::ViewPlacement::Dialog,
            tree: None,
        });
        assert!(state.modal_open(), "plugin dialog owns the keyboard");
        assert_eq!(state.modal_top(), Some(super::ModalKind::PluginDialog));
        state.settings_page = Some(crate::ui::settings::Page::General);
        assert_eq!(
            state.modal_stack(),
            [super::ModalKind::Settings, super::ModalKind::PluginDialog],
            "settings renders above; the plugin dialog surfaces after"
        );
        state.settings_page = None;
        state.sidebar.extension_panels.clear();
        assert!(!state.modal_open());
    }

    /// The scenario surface is a full tab in the main area, not a
    /// modal: it leaves the keyboard and the tree live. The export
    /// dialog on its own stays modal.
    #[test]
    fn the_scenario_tab_is_not_modal() {
        let dir = TempDir::new("modal-stack-scenario");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state.scenario_dialog = Some(crate::state::scenario::ScenarioDialogState::new(
            "c".to_owned(),
            "Booking API".to_owned(),
            dir.path().to_path_buf(),
            Vec::new(),
        ));
        assert!(
            !state.modal_open(),
            "scenario tab leaves the keyboard and the tree live"
        );
        state.export_dialog_collection = Some("c".to_owned());
        assert!(state.modal_open(), "export dialog owns the keyboard");
    }

    #[test]
    fn a_sidebar_dock_panel_is_not_modal() {
        let dir = TempDir::new("modal-stack-dock");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state.sidebar.extension_panels.push(OpenExtensionPanel {
            extension_id: "acme.panel".to_owned(),
            view_id: "main".to_owned(),
            title: "Panel".to_owned(),
            placement: nyawit_extensions::ViewPlacement::Sidebar,
            tree: None,
        });
        assert!(!state.modal_open());
    }
}
