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
