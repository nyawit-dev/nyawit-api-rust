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

/// One legacy `.bru` folder found while opening a project, with the
/// counts the migration dialog shows before the user decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BruFolderSummary {
    pub path: std::path::PathBuf,
    pub bru_files: usize,
    pub request_files: usize,
    pub environment_files: usize,
}

impl BruFolderSummary {
    pub fn of(info: nyawit_store::collection_folder::BruFolderInfo) -> Self {
        Self {
            path: info.root,
            bru_files: info.bru_files,
            request_files: info.request_files,
            environment_files: info.environment_files,
        }
    }
}

/// What the background scan for opening a collection folder found.
#[derive(Debug, Clone)]
pub enum CollectionOpenScan {
    /// The folder still holds legacy `.bru` files: ask about migration.
    NeedsMigration(Vec<BruFolderSummary>),
    /// Ready to register under `name`, unless another workspace `owner`
    /// already holds the same folder.
    Ready {
        name: String,
        owner: Option<String>,
        /// This open continues a just-finished `.bru` migration: keep
        /// its report dialog and status, and load without clearing them.
        after_migration: bool,
    },
}

/// What the background scan for opening a workspace folder found.
#[derive(Debug, Clone)]
pub enum WorkspaceOpenScan {
    /// A Bruno workspace holding legacy `.bru` folders: ask first.
    WorkspaceFolders(Vec<BruFolderSummary>),
    /// A legacy collection folder: ask about its migration first.
    CollectionFolder(BruFolderSummary),
    /// Nothing to migrate: continue opening the folder.
    Proceed,
}

/// Which workspace a background legacy-folder scan was for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchScanTarget {
    /// The refused startup workspace being reopened.
    ReopenStartup,
    /// Switching to the registered workspace with this id.
    Workspace(String),
}

/// The off-thread checks before opening a workspace folder.
#[derive(Debug, Clone)]
pub enum WorkspaceFolderPrepare {
    Ready(String),
    Refused(String),
}

/// Why a workspace reload from files was started, and what to do when
/// it lands.
#[derive(Debug, Clone)]
pub enum ReloadOrigin {
    /// A full reload replacing the workspace state (`reload_workspace`).
    Full,
    /// The file watcher saw external changes.
    Watcher { changed: usize, silent: bool },
    /// An MCP agent ran a mutating tool.
    Mcp {
        tool: String,
        collection: Option<String>,
    },
    /// A git diff save wrote a workspace file.
    GitDiffSaved {
        before: std::collections::HashMap<String, String>,
        path: String,
        close_after: bool,
    },
}

/// What opening was under way when legacy `.bru` folders were found:
/// after a migration the same opening continues; a refusal abandons
/// it and the project is not opened at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BruOpenAction {
    /// Open this collection folder into the active workspace.
    CollectionFolder(std::path::PathBuf),
    /// Open this workspace folder (registered, then switched to).
    WorkspaceFolder(std::path::PathBuf),
    /// Switch to the registered workspace with this id.
    SwitchWorkspace(String),
    /// The workspace active at startup: its load waits for the answer.
    Boot,
    /// Reload the active workspace from its files (an external change
    /// brought `.bru` folders in).
    Reload,
    /// A save into a collection opened without migration: agreeing
    /// migrates first, then the save lands in YAML; refusing leaves
    /// the edits in memory, unsaved, and the `.bru` files untouched.
    SaveCollection(String),
    /// The opening was abandoned while its migration kept running in
    /// the background (the user switched to another workspace): the
    /// migration still finishes and reports, but nothing opens, saves
    /// or switches when it lands.
    Detached,
}

/// Per-project legacy `.bru` migration lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BruMigrationStatus {
    /// Legacy `.bru` folder detected; user has not been asked / has not acted yet.
    NotAsked,
    /// Background migration is currently running.
    Migrating {
        folder_index: usize,
        folder_count: usize,
        stage: nyawit_store::collection_folder::BruMigrationStage,
        done: usize,
        total: usize,
        current: String,
    },
    /// Migration completed cleanly.
    Done {
        requests: usize,
        yaml_files: usize,
        bru_files_removed: usize,
    },
    /// Migration failed or was cancelled.
    Failed { error: String },
}

/// The `.bru` migration state carrier. The ask, progress and finished
/// report (success or failure) are always modal dialogs; progress can
/// be minimized to the bottom status bar with "Run in background".
#[derive(Debug, Clone)]
pub enum BruMigrationDialog {
    /// "This folder is still .bru; migrate it to YAML to open it?"
    Ask {
        folders: Vec<BruFolderSummary>,
        pending: BruOpenAction,
        /// The user's backup choice: copy the `.bru` files to a
        /// timestamped folder under .nyawit/ before migrating. On by
        /// default; the user can turn it off in the dialog/banner.
        backup: bool,
    },
    /// Migration running: stage, file counts, the file just handled
    /// and a short log of finished steps.
    Progress {
        folders: Vec<BruFolderSummary>,
        pending: BruOpenAction,
        /// Index of the folder being migrated.
        folder_index: usize,
        stage: nyawit_store::collection_folder::BruMigrationStage,
        done: usize,
        total: usize,
        current: String,
        log: Vec<String>,
    },
    /// The user cancelled: the project was not opened, and the
    /// folder was left exactly as it was.
    Unsupported {
        folders: Vec<BruFolderSummary>,
        pending: BruOpenAction,
    },
    /// Migration failed part-way; the error says why.
    Failed {
        folders: Vec<BruFolderSummary>,
        pending: BruOpenAction,
        error: String,
    },
    /// Migration finished: the result report, shown until closed.
    Report {
        folders: Vec<BruFolderSummary>,
        pending: BruOpenAction,
        report: BruMigrationReportView,
    },
}

/// The finished-migration report the user reads and closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BruMigrationReportView {
    pub requests: usize,
    pub yaml_files: usize,
    pub bru_files_removed: usize,
    pub warnings: Vec<String>,
    /// Backup folders made before migrating, one per folder, when
    /// the user chose to keep a backup.
    pub backups: Vec<std::path::PathBuf>,
    pub backup_files: usize,
    /// One result line per folder, in migration order.
    pub folder_results: Vec<String>,
}

impl BruMigrationDialog {
    pub fn pending(&self) -> &BruOpenAction {
        match self {
            Self::Ask { pending, .. }
            | Self::Progress { pending, .. }
            | Self::Unsupported { pending, .. }
            | Self::Failed { pending, .. }
            | Self::Report { pending, .. } => pending,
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
