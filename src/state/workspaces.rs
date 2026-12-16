//! The workspace dialogs: create and rename ask for a name, delete asks
//! for confirmation. A refused name keeps the dialog open with the reason.

/// Widget id of the workspace name field, focused when a dialog opens.
pub fn workspace_name_input_id() -> iced::widget::Id {
    iced::widget::Id::new("workspace-dialog-name")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceDialog {
    Create {
        name: String,
        /// Built-in template id (`nyawit_store::templates`), "blank" for none.
        template: String,
        /// Where the workspace folder goes when the user browsed to a
        /// location; `None` keeps the app-data default under the registry.
        location: Option<std::path::PathBuf>,
        error: Option<String>,
    },
    Rename {
        id: String,
        name: String,
        error: Option<String>,
    },
    Delete {
        id: String,
        name: String,
        error: Option<String>,
    },
}

impl WorkspaceDialog {
    /// The name being typed, for the create and rename dialogs.
    pub fn typed_name_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Create { name, .. } | Self::Rename { name, .. } => Some(name),
            Self::Delete { .. } => None,
        }
    }
}

/// The collaboration dialogs: resolving merge conflicts in workspace
/// files, and one request's Git history.
#[derive(Debug, Clone)]
pub enum CollabDialog {
    Conflicts {
        files: Vec<crate::services::vcs::ConflictedFile>,
        selected: usize,
        error: Option<String>,
    },
    RequestHistory {
        request_name: String,
        /// Workspace-relative path of the request file.
        path: String,
        commits: Vec<crate::services::vcs::FileCommit>,
        selected: Option<usize>,
        /// The selected commit's version of the file, for preview.
        preview: Option<String>,
        /// Per-line blame of the committed file, loaded on demand.
        blame: Option<Result<Vec<crate::services::vcs::BlameLine>, String>>,
        /// Whether the blame view is shown instead of the commit list.
        show_blame: bool,
        error: Option<String>,
    },
}
