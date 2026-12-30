use crate::services::http::HttpResult;
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub enum Message {
    Sidebar(SidebarMsg),
    Workspace(WorkspaceMsg),
    Request(RequestMsg),
    Response(ResponseMsg),
    WebSocket(WsMsg),
    Sse(SseMsg),
    GraphQLSub(GqlSubMsg),
    Grpc(GrpcMsg),
    Palette(PaletteMsg),
    GlobalSearch(GlobalSearchMsg),
    SaveDialog(SaveDialogMsg),
    Git(GitMsg),
    Import(ImportMsg),
    App(AppMsg),
    Settings(SettingsMsg),
    Layout(LayoutMsg),
    Window(WindowMsg),
    Variable(VariableMsg),
    #[cfg(feature = "self-update")]
    Update(UpdateMsg),
    /// Keyboard modifiers changed. Tracked so a Shift+click in a plain
    /// `text_editor` (URL bar, bulk editors, global scripts) can extend the
    /// selection — iced's editor reports clicks without modifiers.
    ModifiersChanged(iced::keyboard::Modifiers),
    /// The collection runner dialog and its run.
    Runner(RunnerMsg),
    /// The scenario tester dialog (Flow Simulation / Performance-Load).
    Scenario(ScenarioMsg),
    Productivity(ProductivityMsg),
    /// The developer-tools dialog (JWT/Base64/timestamp/UUID/OpenAPI/GraphQL).
    Tools(ToolsMsg),
}

// ── Variable hover ────────────────────────────────────────────────────────────

/// One `{{variable}}` span under the pointer, in window coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct VariableHoverHit {
    pub name: String,
    pub span: iced::Rectangle,
}

/// Which environment layer supplied a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariableEnvironmentKind {
    Active,
    Folder,
    Global,
}

/// The exact layer that wins variable resolution for one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VariableSource {
    Environment {
        id: String,
        name: String,
        kind: VariableEnvironmentKind,
    },
    Collection {
        id: String,
        name: String,
    },
    ProcessEnv,
    Dynamic,
    Unknown,
}

/// A variable as resolution sees it: the raw stored value (never the
/// recursively expanded one, so editing writes back what was stored),
/// whether it must stay masked, and the layer it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedVariable {
    pub value: Option<String>,
    pub secret: bool,
    pub source: VariableSource,
}

/// The open variable popover. Transient chrome state, never persisted.
#[derive(Debug, Clone, PartialEq)]
pub struct VariableHover {
    pub name: String,
    pub span: iced::Rectangle,
    pub collection_id: Option<String>,
    pub resolved: ResolvedVariable,
    pub editing: bool,
    pub draft: String,
    /// The pointer is inside the popover card itself, so leaving the
    /// span underneath must not close it.
    pub pinned: bool,
    /// Generation counter: a delayed close only lands if nothing newer
    /// (another span, entering the card) superseded it.
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VariableMsg {
    /// The pointer entered a span (`hit`) or left the span a field was
    /// showing (`left`). Carrying the left span is what keeps fields
    /// from racing: every field sees the same cursor move, so a field
    /// the pointer just left must not clear the popover of the field
    /// it just entered, whichever order they publish in.
    Hovered {
        hit: Option<VariableHoverHit>,
        left: Option<VariableHoverHit>,
    },
    CardEntered,
    CardLeft,
    EditOpened,
    DraftChanged(String),
    Save,
    Cancel,
    Copy,
    Close,
    CloseIfStale(u64),
}

// ── Sidebar ───────────────────────────────────────────────────────────────────

/// The header's "New folder" dialog.
#[derive(Debug, Clone)]
pub enum FolderDialogMsg {
    Opened,
    NameChanged(String),
    /// A collection or folder id.
    ParentSelected(String),
    NewCollectionToggled,
    NewCollectionNameChanged(String),
    Confirmed,
    Closed,
}

/// A failed extension download/install, with the record state
/// needed to undo the record the confirmed plan applied before
/// the download started: `applied` is that record as applied,
/// `previous` the snapshot from before it (`None` for a fresh
/// install, whose record is removed again), and
/// `previous_enabled_override` the session switch override the
/// confirm cleared (an uninstall tombstone), restored as-is.
#[derive(Debug, Clone)]
pub struct ExtensionDownloadFailure {
    /// The extension whose download/install failed.
    pub id: String,
    /// Display name for the panel notice.
    pub name: String,
    /// Why it failed, fit to show.
    pub error: String,
    /// The record as applied by the confirmed plan.
    pub applied: nyawit_extensions::InstalledExtension,
    /// The record before the plan was applied, if any.
    pub previous: Option<Box<nyawit_extensions::InstalledExtension>>,
    /// Session switch override from before the confirm.
    pub previous_enabled_override: Option<bool>,
}

/// Default extensions as delivered to the panel: the registry
/// catalog they came with (when fetched) and their manifests.
pub type ExtensionDefaults = (
    Option<nyawit_extensions::Catalog>,
    Vec<nyawit_extensions::Manifest>,
);

#[derive(Debug, Clone)]
pub enum SidebarMsg {
    PanelSelected(SidebarPanel),
    /// Open the saved request with this id in a tab.
    RequestOpened(String),
    /// Open the request in a second tab even when one is already open
    /// (Postman's Open in New Tab / Ctrl+Shift+click).
    RequestOpenedInNewTab(String),
    /// Show or hide the saved examples nested under the request with
    /// this id (its chevron in the tree).
    #[allow(dead_code)] // kept for tests / internal flows
    ExamplesToggled(String),
    #[allow(dead_code)] // kept for tests / internal flows
    NewCollection,
    /// Bruno's Create Collection dialog.
    CreateCollectionOpened,
    /// Bruno's Clone Collection: the Create dialog prefilled.
    CloneCollectionOpened(String),
    CreateCollectionNameChanged(String),
    CreateCollectionLocationChanged(String),
    CreateCollectionBrowse,
    CreateCollectionLocationPicked(Option<std::path::PathBuf>),
    CreateCollectionFolderNameChanged(String),
    CreateCollectionFolderEditToggled,
    CreateCollectionFolderReset,
    CreateCollectionOptionsToggled,
    CreateCollectionFormatChanged(nyawit_store::collection_folder::CollectionFileFormat),
    CreateCollectionConfirmed,
    CreateCollectionCancelled,
    /// Bruno's New App / New JS File / New Folder name dialog.
    NewFileOpened {
        kind: crate::state::sidebar::NewFileKind,
        parent_id: String,
        parent_is_collection: bool,
    },
    NewFileNameChanged(String),
    NewFileConfirmed,
    NewFileCancelled,
    /// An app / JS file row was clicked: open its editor.
    FileOpened(String),
    FileContentChanged(iced::widget::text_editor::Action),
    FileSaved,
    FilePreviewToggled(bool),
    /// App Preview in the system browser (no HTML engine in-process).
    FilePreviewInBrowser,
    FileEditorClosed,
    /// Bruno's Clone / Copy on a folder, request, app or JS row.
    CloneItem(String),
    CopyItem(String),
    /// Collapse a collection and everything under it (Bruno's Collapse).
    CollapseCollection(String),
    /// Reveal a row's file/folder in the OS file manager.
    RevealItem(String),
    /// Open a terminal in a collection/folder's directory (Ctrl+T).
    OpenTerminal(String),
    /// Bruno's folder Ignore: leave it out of the collection.
    IgnoreFolder(String),
    InfoOpened(String),
    InfoClosed,
    SettingsOpened(String),
    SettingsTabChanged(crate::state::sidebar::SettingsTab),
    SettingsDocsChanged(iced::widget::text_editor::Action),
    SettingsDescriptionChanged(String),
    SettingsTagInputChanged(String),
    SettingsTagAdded,
    SettingsTagRemoved(usize),
    SettingsSaved,
    SettingsClosed,
    /// A scalar collection Settings field by id (preset/proxy/certs/auth…).
    SettingsFieldChanged(String, String),
    SettingsAuthTypeChanged(String),
    SettingsRowChanged(crate::state::sidebar::SettingsRowKind, usize, usize, String),
    SettingsRowAdded(crate::state::sidebar::SettingsRowKind),
    SettingsRowRemoved(crate::state::sidebar::SettingsRowKind, usize),
    SettingsRowToggled(crate::state::sidebar::SettingsRowKind, usize),
    /// Script editor action; `true` = test script, `false` = pre-request.
    SettingsScriptChanged(bool, iced::widget::text_editor::Action),
    ShareOpened(String),
    ShareTabChanged(crate::state::sidebar::ShareTab),
    ShareFormatChanged(crate::state::sidebar::ShareFormat),
    ShareProceed,
    ShareGitInit,
    ShareEmbedCopy,
    ShareClosed,
    /// Bruno's Remove: close the collection, files stay on disk.
    #[cfg_attr(not(test), allow(dead_code))]
    RemoveCollectionAsked(String),
    RemoveCollectionConfirmed,
    RemoveCollectionCancelled,
    MoveWorkspaceConfirmed,
    MoveWorkspaceCancelled,
    OpenApiOpened(String),
    OpenApiTabChanged(bool),
    OpenApiUrlChanged(String),
    OpenApiConnect,
    OpenApiFilePicked(Result<(String, String), String>),
    OpenApiClosed,
    /// Bruno's request-menu Generate Code / Create Example.
    GenerateCodeRequest {
        collection_id: String,
        request_id: String,
    },
    CreateExampleRequest {
        collection_id: String,
        request_id: String,
    },
    NewRequestIn {
        parent_id: String,
        parent_is_collection: bool,
    },
    #[allow(dead_code)] // kept for tests / internal flows
    NewGroupIn {
        parent_id: String,
        parent_is_collection: bool,
    },
    /// Ask before deleting a collection or folder and everything in it.
    DeleteAsked(crate::state::sidebar::DeleteTarget),
    DeleteConfirmed,
    DeleteCancelled,
    /// Deleted at once; the toast offers an undo.
    DeleteRequest {
        id: String,
        collection_id: String,
    },
    UndoDelete,
    /// The undo toast of deletion number `.0` timed out.
    UndoExpired(u64),
    CloneRequest {
        id: String,
        collection_id: String,
    },
    RenameStarted(crate::state::sidebar::RenameTarget),
    /// The open rename field's text changed; applied immediately.
    RenameEdited(String),
    RenameFinished,
    /// Escape: restore the name an open rename started from, and close an
    /// open row menu.
    CancelRename,
    /// Left button went down on a row. A release with no real movement is a
    /// click; travel past the threshold makes it a drag.
    ItemPressed(String),
    ItemDragStarted(String),
    /// During an active drag, the pointer is over `id` in drop slot `position`.
    ItemDragHover {
        id: String,
        position: crate::state::sidebar::DropPosition,
    },
    ItemDragLeave(String),
    /// The pressed row saw the left button go up, wherever the pointer was.
    ItemDragEnd,
    /// Backstop from a global listener for a release (`pressed: false`) or a
    /// new press the pressed row never saw. Only touches an active drag.
    ItemDragStray {
        pressed: bool,
    },
    /// Escape or window focus loss mid-gesture: abandon it, no click.
    ItemDragCancel,
    /// Toggle the action menu of the tree row with this id.
    ContextMenuOpened(String),
    ContextMenuClosed,
    /// A rebindable tree action chord while a row menu is open.
    ContextShortcut(String),
    /// A collection row's "Move into Workspace" (Bruno): move an external
    /// collection folder into the active Bruno workspace's `collections/`.
    MoveToWorkspace(String),
    /// Show a collection's folder location on disk (path, copy, open folder).
    #[allow(dead_code)] // kept for tests / internal flows
    ShowCollectionLocation(String),
    /// Copy the shown collection location path to the clipboard.
    CopyCollectionLocation,
    /// Open the shown collection location in the OS file manager.
    OpenCollectionLocationFolder,
    /// Close the collection location dialog.
    CloseCollectionLocation,
    /// The collections tree scrolled to this vertical offset.
    TreeScrolled(f32),
    /// The history list scrolled to this vertical offset.
    HistoryScrolled(f32),
    /// The Git sidebar list scrolled to this vertical offset.
    GitScrolled(f32),
    /// An Extensions sidebar list scrolled to this vertical offset.
    ExtListScrolled {
        marketplace: bool,
        y: f32,
    },
    EnvScrolled(f32),
    EnvEditorScrolled(f32),
    EnvCompareScrolled(f32),
    /// A folder level read off the UI thread after the folder was
    /// opened; `Err` carries why it could not be read.
    FolderLevelLoaded {
        group_id: String,
        collection_id: String,
        chain: Vec<String>,
        root: std::path::PathBuf,
        result: Box<Result<nyawit_store::collection_folder::LazyLevel, String>>,
        /// App / JS files directly in this folder level, scanned on the
        /// same background thread as the level.
        files: Vec<nyawit_store::collection_folder::CollectionFileEntry>,
    },
    /// Open the history entry with this id in a tab.
    HistoryEntryOpened(String),
    /// The entry `HistoryEntryOpened` asked for; `None` when it was deleted meanwhile.
    HistoryRequestLoaded(Result<Option<Box<crate::domain::history::HistoryEntry>>, String>),
    ClearHistory,
    /// The History panel's search text.
    HistoryQueryChanged(String),
    /// The Extensions panel's search text.
    ExtensionQueryChanged(String),
    /// Open this extension's detail in the main area (VS Code style).
    ExtensionSelected(String),
    /// Switch an extension (installed record, or the built-in
    /// example-auth entry before it is installed) on or off;
    /// recorded in the session.
    ExtensionToggled(String),
    /// Show this Extensions panel section (Installed/Marketplace/Stores).
    ExtensionTabChanged(crate::ui::sidebar::extensions::ExtTab),
    /// Choose which version of a marketplace extension to install
    /// (extension id, version), before installing.
    ExtensionVersionChosen(String, nyawit_extensions::Version),
    /// Close the extension detail in the main area.
    ExtensionDetailClosed,
    /// Ask to install this marketplace extension at the chosen
    /// version; opens the permission approval in its detail.
    ExtensionInstallAsked(String),
    /// Ask to update this installed extension; opens the approval
    /// for the new version's permission set.
    ExtensionUpdateAsked(String),
    /// Ask to uninstall this marketplace extension (built-ins can
    /// only be disabled, never uninstalled).
    ExtensionUninstallAsked(String),
    /// Confirm the pending install/update/uninstall/store removal.
    ExtensionConfirmConfirmed,
    /// Cancel the pending confirmation; nothing changes.
    ExtensionConfirmCancelled,
    /// Pin/unpin an installed extension to its current version.
    ExtensionPinToggled(String),
    /// Ask to roll an installed extension back to its kept
    /// previous version; opens the same permission approval as
    /// install/update for the version landed on.
    ExtensionRollback(String),
    /// The Add Store form's name field.
    ExtensionStoreNameChanged(String),
    /// The Add Store form's URL field.
    ExtensionStoreUrlChanged(String),
    /// The Add Store form's optional pinned Ed25519 public key field.
    ExtensionStorePinnedKeyChanged(String),
    /// Switch marketplace release channel (`Stable` / `Beta`).
    ExtensionChannelChanged(nyawit_extensions::ReleaseChannel),
    /// Update one extension-contributed `[[settings]]` value (persisted in `ExtUiState`).
    ExtensionSettingChanged {
        extension_id: String,
        key: String,
        value: String,
    },
    /// Choose which active `auth` extension signs a request (`None` = all active,
    /// `Some("none")` = skip extension signing, `Some(ext_id)` = only that one).
    ExtensionRequestAuthChanged {
        request_key: String,
        selection: Option<String>,
    },
    /// Update comma-separated domain allowlist for a v0.3 `network` extension.
    ExtensionAllowlistChanged {
        extension_id: String,
        raw_hosts: String,
    },
    /// Update comma-separated scoped collection ids for a v0.3 extension.
    ExtensionAllowedCollectionsChanged {
        extension_id: String,
        raw_collections: String,
    },
    /// Poll a watched local dev extension folder for changes (`DevWatcher`).
    ExtensionLocalPollTick,
    /// Add the custom store from the form.
    ExtensionStoreAdded,
    /// Ask to remove this custom store (the official store stays).
    ExtensionStoreRemoveAsked(String),
    /// Enable/disable a store (the official store included; a
    /// disabled store offers nothing in the marketplace).
    ExtensionStoreToggled(String),
    /// Dismiss the Extensions panel notice line.
    ExtensionNoticeDismissed,
    /// Every enabled store's catalog fetched (or failed), by
    /// store id: successes replace the persisted cache, failures
    /// keep the cached catalog for offline browsing.
    ExtensionStoreCatalogsReady(Vec<(String, Result<Box<nyawit_extensions::Catalog>, String>)>),
    /// The dev/local extension folder path field (Installed tab).
    ExtensionLocalPathChanged(String),
    /// Open the folder picker for a dev/local extension.
    ExtensionLocalPickAsked,
    /// A dev/local extension folder was picked (or the picker
    /// was cancelled): inspect it and open the permission
    /// approval; nothing is copied until confirmed.
    ExtensionLocalFolderPicked(Option<std::path::PathBuf>),
    /// Install the dev/local extension from the typed folder
    /// path; opens the same approval as the picker path.
    ExtensionLocalInstallAsked,
    /// Default extensions ready: auto-downloaded on fresh install
    /// (with the registry catalog), or restored from disk when the
    /// packages are present but their records are missing.
    ExtensionDefaultsReady(Result<Box<ExtensionDefaults>, String>),
    /// One extension archive download finished: `(id, name)` on
    /// success; on failure everything needed to roll the applied
    /// record back automatically and show why in the panel notice.
    ExtensionDownloadReady(Result<(String, String), Box<ExtensionDownloadFailure>>),
    /// Toggle safe mode (CLI `--safe-mode` / test helper; never sticky in GUI).
    #[allow(dead_code)]
    ExtensionSafeModeToggled,
    /// Repair/reinstall this installed extension in one click:
    /// re-download exactly its installed version from its own
    /// store. Opens the permission approval instead when the
    /// release now declares permissions not yet granted.
    ExtensionRepairAsked(String),
    /// Periodic automatic extension update check (boot + hourly
    /// tick; the handler applies the core due-interval, pin, safe
    /// mode and permission rules).
    ExtensionAutoUpdateTick,
    /// Force-refresh every enabled store's catalog from the network.
    ExtensionCatalogRefreshAsked,
    /// Open or refresh a declarative `ui` extension's panel (`render-view`).
    ExtensionUiOpen {
        extension_id: String,
        view_id: String,
    },
    /// Open a declarative `ui` extension view as a standalone panel in the
    /// main workspace area.
    ExtensionWorkspaceViewOpen {
        extension_id: String,
        view_id: String,
        title: String,
    },
    /// Close the active standalone workspace UI extension tab.
    ExtensionWorkspaceViewClosed,
    /// Focus an already-open extension workspace tab.
    ExtensionWorkspaceTabSelected {
        extension_id: String,
        view_id: String,
    },
    /// Close one specific extension workspace tab.
    ExtensionWorkspaceTabClosed {
        extension_id: String,
        view_id: String,
    },
    /// Close one docked extension panel (`sidebar`/`panel`/`dialog`
    /// placement) by its extension and view id.
    ExtensionPanelClosed {
        extension_id: String,
        view_id: String,
    },
    /// Button action emitted by a rendered declarative `UiTree` (`on-ui-event`).
    ExtensionUiEvent {
        extension_id: String,
        view_id: String,
        action_id: String,
    },
    /// Sequence-guarded result from a v0.4 or ui-extension background call,
    /// carrying both an optional updated `UiTree` and any validated `UiAction`s.
    ExtensionUiResult {
        op: u64,
        extension_id: String,
        view_id: String,
        tree: Result<Option<nyawit_extensions::UiTree>, String>,
        actions: Vec<nyawit_extensions::UiAction>,
    },
    /// Close the inline Settings extension view (`ViewPlacement::Settings`).
    ExtensionSettingsViewClosed,
    /// Open a pre-filled bug report issue URL for an extension (id, version, logs).
    ExtensionReportBug(String),
    /// Run a static command contributed by an extension via `[[commands]]`.
    ExtensionCommandTriggered {
        extension_id: String,
        command_id: String,
        title: String,
    },
    /// Execute validated declarative `UiAction`s returned by a v0.4 guest.
    ExtensionUiActionsReady {
        extension_id: String,
        title: String,
        actions: Vec<nyawit_extensions::UiAction>,
    },
    /// Update the live draft text of an interactive extension UI `input` node.
    ExtensionUiInputChanged {
        extension_id: String,
        view_id: String,
        action_id: String,
        value: String,
    },
    /// Set a one-line notice in the Extensions panel (e.g. from async v0.4 actions).
    ExtensionNoticeSet(String),
    /// The catalog fetched for an automatic update check (or the
    /// failure, which stays silent outside the panel: offline is
    /// not an event).
    ExtensionAutoUpdateCatalogReady(Result<Box<nyawit_extensions::Catalog>, String>),
    /// A repair or automatic-update download finished and its
    /// payload is on disk: `(id, name, verb)` where verb is the
    /// past-tense wording ("repaired" / "updated to vX"). The
    /// record is applied only now, after the verified download.
    /// `Err` is `(id, failure)` to show in the panel and outside it.
    ExtensionMaintenanceReady(Result<(String, String, String), (String, String)>),
    /// Delete the one history entry with this id.
    HistoryEntryDeleted(String),
    /// Delete history entries older than this many days.
    HistoryPruned(u32),
    FolderDialog(FolderDialogMsg),
    /// Make the environment with this id the active one (resolution).
    EnvironmentSelected(String),
    EnvironmentCreated,
    EnvironmentDeleted(String),
    /// Duplicate the environment with this id as "<name> copy".
    EnvironmentDuplicated(String),
    /// Open the "Compare with…" picker dialog for this environment id.
    EnvironmentComparePickerOpened(String),
    /// Filter query typed in the "Compare with…" picker dialog.
    EnvironmentComparePickerQueryChanged(String),
    /// Dismiss the "Compare with…" picker dialog without comparing.
    EnvironmentComparePickerClosed,
    /// Compare the first environment against the second in the main area.
    EnvironmentCompareOpened(String, String),
    /// Leave the comparison, back to editing.
    EnvironmentCompareClosed,
    /// Change which rows are shown in the Environment Compare table.
    EnvironmentCompareFilterChanged(crate::state::sidebar::EnvCompareFilter),
    /// Copy one variable's value (and metadata) from one environment to another.
    EnvironmentCompareCopy {
        from_id: String,
        to_id: String,
        key: String,
    },
    /// Open the environment with this id in the main-area variables
    /// editor (the sidebar list only selects; it never expands inline).
    EnvironmentOpened(String),
    EnvironmentVarAdded(String),
    /// Environment id, row id, then the new text.
    EnvironmentVarKeyChanged(String, String, String),
    EnvironmentVarValueChanged(String, String, String),
    EnvironmentVarDescriptionChanged(String, String, String),
    EnvironmentVarRemoved(String, String),
    ToggleCollapsed,
    /// Open the collection-variables editor for the collection with this
    /// id in the main area, replacing any environment editor there.
    CollectionVariablesOpened(String),
    CollectionVarAdded(String),
    /// Collection id, row id, then the new text.
    CollectionVarKeyChanged(String, String, String),
    CollectionVarValueChanged(String, String, String),
    CollectionVarDescriptionChanged(String, String, String),
    CollectionVarRemoved(String, String),
}

/// The workspace switcher in the sidebar header and its dialogs.
#[derive(Debug, Clone)]
pub enum WorkspaceMsg {
    /// Switch to the workspace with this id, reloading everything from its
    /// own database.
    Switch(String),
    CreateOpened,
    CreateNameChanged(String),
    /// Pick a built-in template in the create dialog, by template id.
    CreateTemplateSelected(String),
    /// Create the workspace and switch to it.
    CreateConfirmed,
    RenameOpened(String),
    RenameNameChanged(String),
    RenameConfirmed,
    /// Ask before deleting the workspace with this id and its database.
    DeleteAsked(String),
    DeleteConfirmed,
    DialogClosed,
    /// Bruno-style collection folders: pick a folder to open as a
    /// collection (registered, then merged into the current workspace).
    CollectionFolderPick,
    /// The folder picker's result; `None` when cancelled.
    CollectionFolderPicked(Option<std::path::PathBuf>),
    /// Re-open a registered collection folder (marks it most recent).
    CollectionFolderOpen(std::path::PathBuf),
    /// Forget a registered collection folder (its files are untouched).
    CollectionFolderRemove(std::path::PathBuf),
    /// Open an existing workspace folder (Bruno workspace or a legacy
    /// native one) chosen in a folder picker, like Bruno's Open workspace.
    OpenFolderRequested,
    /// The open-workspace picker's result; `None` when cancelled.
    FolderPickedForOpen(Option<std::path::PathBuf>),
    /// Browse for the create dialog's folder location.
    CreateLocationBrowse,
    /// The location picker's result; `None` when cancelled.
    CreateLocationPicked(Option<std::path::PathBuf>),
    /// Pin or unpin a workspace (Bruno's favorites).
    TogglePin(String),
    /// Close a workspace: forget it without touching its files.
    CloseWorkspace(String),
    /// `git init` at the workspace root (Bruno's workspace-level repo,
    /// tracking every collection in it).
    GitInitWorkspace,
    /// Convert the active workspace-native collection into a
    /// Bruno-style folder under a picked parent folder, then register
    /// it and remove the workspace copy.
    CollectionConvertPick,
    /// The convert picker's result (the parent folder); `None` = cancelled.
    CollectionConvertPicked(Option<std::path::PathBuf>),
    /// Git in the active workspace folder: init, commit its YAML files,
    /// pull (then reload from files), push.
    GitInit,
    GitCommit,
    GitPull,
    GitPush,
    /// Open the merge-conflict resolver for the active workspace folder.
    ConflictsOpened,
    ConflictSelected(usize),
    ConflictResolve(ConflictChoice),
    /// Open the Git history of the saved request with this id.
    RequestHistoryOpened(String),
    HistoryCommitSelected(usize),
    /// Restore the selected history version over the request file.
    HistoryRestore,
    CollabClosed,
    /// Load the per-line blame of the request whose history dialog is open.
    RequestBlameOpened,
    /// The blame lines for that request, or why they could not be read.
    /// Carries the path so a late result cannot land in a different dialog.
    RequestBlameLoaded {
        path: String,
        result: Result<Vec<crate::services::vcs::BlameLine>, String>,
    },
    /// Switch the request dialog between its commit list and blame view.
    RequestBlameToggled,
    /// The user agreed to migrate the `.bru` folder(s) to YAML so the
    /// project can open.
    BruMigrationAgreed,
    /// The backup checkbox in the migration dialog.
    BruMigrationBackupToggled(bool),
    /// The user cancelled: the project is not opened at all.
    BruMigrationRefused,
    /// One progress report from the running `.bru` migration.
    BruMigrationProgress {
        folder_index: usize,
        progress: nyawit_store::collection_folder::BruMigrationProgress,
    },
    /// Cancel the running background `.bru` migration.
    BruMigrationCancelled,
    /// The `.bru` migration finished (or failed); on success the
    /// opening that was waiting continues.
    BruMigrationFinished(Result<BruMigrationSummary, (String, BruMigrationSummary)>),
    /// Open the full migration detail dialog for a specific collection id.
    BruMigrationDetailOpened(String),
    /// Close the migration detail dialog (background progress keeps running in status bar).
    BruMigrationDetailClosed,
    /// Close the unsupported-extension / migration-failed dialog.
    BruMigrationDialogClosed,
    /// The background scan before opening a collection folder finished.
    CollectionOpenScanned {
        op: u64,
        path: std::path::PathBuf,
        scan: crate::state::workspaces::CollectionOpenScan,
    },
    /// The background scan before opening a workspace folder finished.
    WorkspaceOpenScanned {
        op: u64,
        path: std::path::PathBuf,
        scan: crate::state::workspaces::WorkspaceOpenScan,
    },
    /// The off-thread checks before opening a workspace folder finished.
    WorkspaceFolderPrepared {
        op: u64,
        path: std::path::PathBuf,
        prepare: crate::state::workspaces::WorkspaceFolderPrepare,
    },
    /// The background scan for legacy `.bru` folders before a switch.
    SwitchScanned {
        op: u64,
        target: crate::state::workspaces::SwitchScanTarget,
        folders: Vec<crate::state::workspaces::BruFolderSummary>,
    },
    /// The background workspace load for a switch finished.
    SwitchLoaded {
        op: u64,
        id: String,
        dir: std::path::PathBuf,
        name: String,
    },
    /// The background scan for legacy `.bru` folders before a reload.
    ReloadScanned {
        op: u64,
        dir: std::path::PathBuf,
        origin: crate::state::workspaces::ReloadOrigin,
        folders: Vec<crate::state::workspaces::BruFolderSummary>,
    },
    /// The background workspace load for a reload finished.
    ReloadLoaded {
        op: u64,
        dir: std::path::PathBuf,
        origin: crate::state::workspaces::ReloadOrigin,
    },
}

/// What a finished `.bru` migration did, summed over its folders.
/// The environments ride along with their secret values, which the
/// YAML write blanked out of the folder: the handler stores them in
/// local app data so nothing is lost.
pub type BruFolderOutcome = (std::path::PathBuf, Result<(usize, usize, usize), String>);

#[derive(Clone)]
pub struct BruMigrationSummary {
    pub requests: usize,
    pub folders: usize,
    pub yaml_files: usize,
    pub bru_files_removed: usize,
    pub environments: Vec<crate::domain::environment::AppEnvironment>,
    /// Importer warnings from the migrated folders (files that
    /// could not be read and stayed on disk untouched).
    pub warnings: Vec<String>,
    /// Backup folders made before migrating, when chosen.
    pub backups: Vec<std::path::PathBuf>,
    pub backup_files: usize,
    /// Per-folder outcome in migration order: (requests, YAML files,
    /// .bru removed) or the error that stopped that folder. Folders
    /// after a failure were not attempted and are absent.
    pub folder_outcomes: Vec<BruFolderOutcome>,
}

impl std::fmt::Debug for BruMigrationSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BruMigrationSummary")
            .field("requests", &self.requests)
            .field("folders", &self.folders)
            .field("yaml_files", &self.yaml_files)
            .field("bru_files_removed", &self.bru_files_removed)
            .field("environments", &self.environments.len())
            .finish()
    }
}

/// Which side of a merge conflict wins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictChoice {
    Ours,
    Theirs,
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarPanel {
    Collections,
    Flows,
    LoadTest,
    History,
    Environments,
    Git,
    Extensions,
}

// ── Request ───────────────────────────────────────────────────────────────────

/// A file picked for upload: only its path and size. The bytes are
/// streamed from disk at send time, however large the file is.
#[derive(Debug, Clone)]
pub struct PickedFile {
    pub name: String,
    pub path: String,
    pub size: u64,
}

impl Message {
    /// This request field edit as a paste: an undo step of its own.
    pub fn pasted(self) -> Self {
        match self {
            Self::Request(edit) => Self::Request(RequestMsg::Pasted(Box::new(edit))),
            other => other,
        }
    }
}

impl PickedFile {
    pub fn size(&self) -> usize {
        usize::try_from(self.size).unwrap_or(usize::MAX)
    }
}

/// One enterprise-auth text field (Digest, NTLM, AWS `SigV4`, OAuth 1.0,
/// and the `OAuth2` grant fields), edited through
/// [`RequestMsg::AuthFieldChanged`] instead of a variant per field.
/// `OAuth1IncludeBodyHash` carries `"true"`/`"false"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthField {
    DigestUser,
    DigestPass,
    NtlmUser,
    NtlmPass,
    NtlmDomain,
    AwsAccessKeyId,
    AwsSecretAccessKey,
    AwsSessionToken,
    AwsService,
    AwsRegion,
    AwsProfileName,
    Oauth1ConsumerKey,
    Oauth1ConsumerSecret,
    Oauth1AccessToken,
    Oauth1AccessTokenSecret,
    Oauth1CallbackUrl,
    Oauth1Verifier,
    Oauth1SignatureMethod,
    Oauth1PrivateKey,
    Oauth1PrivateKeyType,
    Oauth1Timestamp,
    Oauth1Nonce,
    Oauth1Version,
    Oauth1Realm,
    Oauth1Placement,
    OauthDeviceUrl,
    OauthRevokeUrl,
    OauthGrant,
    OauthCredentialsPlacement,
    OauthUsername,
    OauthPassword,
    OAuth1IncludeBodyHash,
}

/// A click in the GraphQL completion menu. The keyboard side (arrows
/// and Enter while the menu is up) is intercepted in the body handler
/// and never travels as a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphQlOverlayMsg {
    /// Candidate `index` was clicked; it becomes active and is applied.
    Selected(usize),
}

#[derive(Debug, Clone)]
pub enum RequestMsg {
    UrlChanged(String),
    /// Actions from the URL bar editor. The bar performs nothing itself —
    /// the handler decides per action (see `handle`), which is what lets
    /// huge pastes route to import without ever entering the widget.
    UrlEdited(iced::widget::text_editor::Action),
    MethodChanged(crate::domain::request::HttpMethod),
    /// The custom-method field's text (shown when the method is custom or
    /// "Custom…" was picked); a valid token becomes the method at once.
    CustomMethodChanged(String),
    /// Open the custom-method field ("Custom…" in the method menu).
    CustomMethodOpened,
    /// Pick the file sent as the binary/file body.
    BinaryPickFile,
    /// The picked binary-body file for tab `tab_id`, or why it couldn't be read.
    BinaryFilePicked {
        tab_id: String,
        file: Result<PickedFile, String>,
    },
    /// Remove the picked binary-body file.
    BinaryClear,
    /// The binary body's Content-Type field (empty = octet-stream).
    BinaryMimeChanged(String),
    /// The per-request timeout field's text (empty = app-wide default).
    TimeoutEdited(String),
    TabSelected(RequestTab),
    // Headers
    // Header and param rows go by id: an index from the last frame points
    // at another row once one before it is removed.
    HeaderToggled(String),
    HeaderKeyChanged(String, String),
    HeaderValueChanged(String, String),
    HeaderAdded,
    HeaderRemoved(String),
    /// Typing into the headers table's placeholder row adds a row.
    HeaderAppended(KvField, String),
    HeadersBulkToggle,
    HeadersBulkEdited(iced::widget::text_editor::Action),
    // Params
    ParamToggled(String),
    ParamKeyChanged(String, String),
    ParamValueChanged(String, String),
    ParamAdded,
    ParamRemoved(String),
    /// Typing into the params table's placeholder row adds a row.
    ParamAppended(KvField, String),
    ParamsBulkToggle,
    ParamsBulkEdited(iced::widget::text_editor::Action),
    // Body
    BodyTypeChanged(crate::domain::request::BodyType),
    BodyEdited(crate::ui::widgets::nyawit_editor::Msg),
    GraphQLVariablesEdited(crate::ui::widgets::nyawit_editor::Msg),
    /// Fetch this GraphQL tab's schema by introspection.
    GraphQLFetchSchema,
    /// The introspection fetch landed for `tab_id`.
    GraphQLSchemaFetched {
        tab_id: String,
        result: Result<crate::domain::graphql_schema::GqlSchema, String>,
    },
    /// The GraphQL completion overlay's own interactions.
    GraphQlOverlay(GraphQlOverlayMsg),
    FormFieldAdded,
    FormFieldRemoved(String),
    /// Toggle whether a form field is sent.
    FormFieldEnabledToggled(String),
    FormFieldKeyChanged(String, String),
    FormFieldValueChanged(String, String),
    /// Toggle the expanded (paged) editor for a big form value.
    FormValueExpandToggled(String),
    FormValuePagePrev(String),
    FormValuePageNext(String),
    /// Editor events from an expanded form editor. Content edits write back
    /// into the field value at once (see `FormValueEditor::update_editor`).
    FormValueEdited(String, crate::ui::widgets::nyawit_editor::Msg),
    /// Copy a form field's full value to the clipboard.
    FormValueCopy(String),
    /// URL-bar input too large to be a URL and not a recognized command.
    /// Dropped (the old URL is kept) so megabytes can never sit in the
    /// single-line input and freeze its per-grapheme layout every frame.
    /// Carries the rejected byte length for the status message.
    OversizedUrlRejected(usize),
    // Auth
    AuthTypeChanged(String),
    BearerTokenChanged(String),
    BasicUserChanged(String),
    BasicPassChanged(String),
    ApiKeyNameChanged(String),
    ApiKeyValueChanged(String),
    ApiKeyLocationChanged(String),
    CookieStringChanged(String),
    ToggleBasicPassVisibility,
    // JWT auth
    JwtSecretChanged(String),
    JwtSubjectChanged(String),
    JwtAlgoChanged(String),
    // OAuth2 auth
    OAuthTokenUrlChanged(String),
    OAuthAuthUrlChanged(String),
    OAuthClientIdChanged(String),
    OAuthClientSecretChanged(String),
    OAuthScopesChanged(String),
    OAuthAccessTokenChanged(String),
    /// An enterprise-auth field edited; see [`AuthField`].
    AuthFieldChanged(AuthField, String),
    // Form file upload
    FormFieldTypeToggled(String),
    FormFieldPickFile(String),
    /// A file read for form field `field_id` of tab `tab_id`, or why it
    /// couldn't be.
    BodyFileTusToggled,
    FormFieldFilePicked {
        tab_id: String,
        field_id: String,
        /// The path a pasted command named the file by; `None` when it was
        /// picked in the file dialog.
        pasted_path: Option<String>,
        file: Result<PickedFile, String>,
    },
    // Assert (Bruno's declarative assertions, by row index)
    AssertionAdded,
    AssertionRemoved(usize),
    AssertionToggled(usize),
    AssertionExpressionChanged(usize, String),
    AssertionOperatorChanged(usize, String),
    AssertionValueChanged(usize, String),
    // Docs (Bruno's Docs tab: markdown preview, Edit for the editor)
    DocsEdited(crate::ui::widgets::nyawit_editor::Msg),
    DocsEditToggled,
    DescriptionChanged(String),
    // Tags (Bruno edits them in request Settings)
    TagInputChanged(String),
    TagAdded,
    TagRemoved(usize),
    // Per-request network settings (request Settings tab)
    FollowRedirectsToggled,
    EncodeUrlToggled,
    MaxRedirectsEdited(String),
    /// Cycle TLS verification: inherit → verify → don't verify.
    VerifyTlsCycled,
    ProxyEdited(String),
    // Scripts
    PreRequestScriptEdited(crate::ui::widgets::nyawit_editor::Msg),
    TestScriptEdited(crate::ui::widgets::nyawit_editor::Msg),
    // WebSocket
    WsConnect,
    WsDisconnect,
    WsMessageChanged(String),
    WsSend,
    WsSubprotocolsChanged(String),
    WsBinaryToggled,
    WsClear,
    WsTabSelected(crate::state::tabs::WsConfigTab),
    /// Copy arbitrary text (e.g. a WS/SSE message payload) to the clipboard.
    CopyText(String),
    // Tabs
    NewTab,
    /// Open a new tab preset for `kind` (HTTP, WebSocket, SSE or gRPC), so
    /// those protocols can be started without typing a `ws://`/`sse://`/
    /// `grpc://` URL into an HTTP tab first.
    NewTabOf(RequestKind),
    /// Convert the active tab to `kind` by rewriting its URL scheme
    /// (host, port and path are kept).
    ProtocolChanged(RequestKind),
    /// By tab id: an index would point at another tab once an earlier
    /// close lands.
    CloseTab(String),
    CloseCurrentTab,
    ConfirmCloseTab,
    CancelCloseTab,
    /// The close prompt's Save (as in Bruno): save the asked tab first,
    /// then close it. A tab with no placement opens the save dialog and
    /// closes once that confirms.
    SaveAndCloseTab,
    SwitchTab(usize),
    /// Pin or unpin the tab with this id (pinned tabs group first and
    /// survive Close Others / Close to the Right).
    TogglePinTab(String),
    /// Duplicate the tab with this id as a new unsaved draft after it.
    DuplicateTab(String),
    /// Close every tab but this one and the pinned ones.
    CloseOtherTabs(String),
    /// Close the unpinned tabs after this one.
    CloseTabsToRight(String),
    /// Close the unpinned tabs before this one (Bruno).
    CloseTabsToLeft(String),
    /// Close every tab, pinned included (Bruno/Postman); dirty tabs
    /// still prompt, one after another.
    CloseAllTabs,
    /// Close every tab with no unsaved edits (Bruno's Close Saved).
    CloseSavedTabs,
    /// Move the tab with this id one place left (-1) or right (+1).
    MoveTab(String, i8),
    /// Reopen the most recently closed tab.
    ReopenClosedTab,
    /// Reopen the closed tab at this index of the recently-closed
    /// stack (newest last), from the overflow menu's list.
    ReopenClosedTabAt(usize),
    // Actions
    Send,
    Abort,
    Undo,
    Redo,
    /// A field edit made by pasting: an undo step of its own.
    Pasted(Box<RequestMsg>),
    SaveRequest,
    ImportCurl(String),
    ImportHttpie(String),
    /// A command parsed off the UI thread (clipboard/file import, or a large
    /// URL-bar paste). Applied exactly like a synchronous import; carries the
    /// original byte length for the paste-guard check.
    ImportCommandParsed {
        /// The tab the command was pasted into; the user may have switched
        /// tabs while it parsed.
        tab_id: String,
        parsed: crate::services::curl::ParsedCurl,
        cmd_len: usize,
    },
    /// A background command parse died before producing a result.
    ImportCommandFailed(String),
    /// Import dialog (clipboard/file path that never puts megabytes through
    /// a text widget — see `URL_GUARD_LEN`).
    OpenImportDialog,
    CloseImportDialog,
    ImportFromClipboard,
    /// The clipboard's text, for the tab that was active when the import
    /// was asked for.
    ImportClipboardText {
        tab_id: String,
        text: Option<String>,
    },
    ImportFromFile,
    /// The picked file's name and its bytes, or why they couldn't be read,
    /// for the tab that was active when the import was asked for.
    ImportFileReady {
        tab_id: String,
        file: Option<(String, Result<Vec<u8>, String>)>,
    },
    /// Bruno's `</>`: open the Generate Code dialog for the active tab
    /// (an example tab generates from its example request).
    ExportCurl,
    /// The Generate Code dialog's language picker.
    CodegenLanguageChanged(String),
    /// The Generate Code dialog's variant pill.
    CodegenTargetChanged(nyawit_formats::codegen::CodeTarget),
    /// The Generate Code dialog's "Interpolate Variables" checkbox,
    /// stored inverted as keep-variables.
    CurlKeepVariablesToggled,
    CloseCurlModal,
    CopyCurlToClipboard,
    FormatBody,
    ToggleBodyIndentStyle,
    CommentToggle,
    /// `.1` for tab `.0` rather than the active one: what a code editor's
    /// task sends back (a Ctrl+V clipboard read) can arrive after a tab
    /// switch. Dropped once that tab is closed.
    ForTab(String, Box<RequestMsg>),
    /// Run the `OAuth2` browser flow for the active tab. Appended last so
    /// other in-flight additions keep their positions.
    OAuthGetToken,
    /// Result of the `OAuth2` browser flow (`OAuthGetToken`), or why it
    /// failed. Delivered wrapped in `ForTab` for the tab that asked, so a
    /// tab switch while the browser is open cannot land the token elsewhere.
    OAuthTokenReceived(Result<nyawit_core::oauth::TokenResponse, String>),
    /// Revoke the tab's `OAuth2` tokens at the Revocation URL field's
    /// endpoint (empty = derived from the Access Token URL).
    OAuthRevoke,
    /// Result of `OAuthRevoke`, delivered `ForTab`-wrapped like the
    /// browser flow's result.
    OAuthRevoked(Result<(), String>),
    /// The device authorization endpoint answered (or not): show the
    /// user code and start polling. Delivered wrapped in `ForTab`.
    OAuthDeviceCodeReceived(Result<nyawit_core::oauth::DeviceAuthorization, String>),
    /// Cancel the interactive `OAuth2` flow running on the active tab.
    OAuthCancelFlow,
    /// Show or hide the `OAuth2` form's Advanced fields.
    OAuthAdvancedToggled,
    /// Trade the active tab's refresh token for a fresh access token now.
    OAuthRefreshToken,
    /// Load the locally stored token set for the active tab's token
    /// URL + client id (see `nyawit_store::oauth_tokens`).
    OAuthLoadSavedToken,
}

/// The protocol a tab speaks. There is no persisted field for it: the tab's
/// URL scheme carries it (`ws://`/`wss://`, `sse://`/`sses://`,
/// `grpc://`/`grpcs://`, anything else is HTTP), and presets/converters in
/// `state::tabs` rewrite that scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RequestKind {
    #[default]
    Http,
    WebSocket,
    Sse,
    Grpc,
}

impl RequestKind {
    /// Every kind a "new request" menu offers, HTTP first.
    pub const ALL: [Self; 4] = [Self::Http, Self::WebSocket, Self::Sse, Self::Grpc];

    /// The URL scheme a fresh tab of this kind opens on (empty for HTTP,
    /// whose scheme is optional).
    pub fn preset_url(self) -> &'static str {
        match self {
            Self::Http => "",
            Self::WebSocket => "ws://",
            Self::Sse => "sse://",
            Self::Grpc => "grpc://",
        }
    }

    /// The title a fresh tab of this kind opens with.
    pub fn tab_title(self) -> &'static str {
        match self {
            Self::Http => "New Request",
            Self::WebSocket => "New WebSocket Request",
            Self::Sse => "New SSE Request",
            Self::Grpc => "New gRPC Request",
        }
    }

    /// Short protocol label shown in menus and URL bar badges.
    pub fn label(self) -> &'static str {
        match self {
            Self::Http => "HTTP",
            Self::WebSocket => "WS",
            Self::Sse => "SSE",
            Self::Grpc => "gRPC",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum RequestTab {
    #[default]
    Params,
    Headers,
    Body,
    Auth,
    Assert,
    Scripts,
    Docs,
    Settings,
    WebSocket,
}

// ── Response ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum ResponseMsg {
    TabSelected(ResponseTab),
    CopyBody,
    /// Save the raw bytes of the current binary response to a file.
    SaveBody,
    /// Result of `SaveBody`; `Ok` carries the written path.
    BodySaved(Result<String, String>),
    /// Render the current HTML response in the system browser.
    OpenBodyInBrowser,
    /// Result of `OpenBodyInBrowser`.
    BodyOpened(Result<(), String>),
    ViewerEdited(crate::ui::widgets::nyawit_editor::Msg),
    ConsoleEdited(iced::widget::text_editor::Action),
    /// Copy the whole script log, past what the console shows.
    CopyConsole,
    ClearConsole,
    /// Step the response viewer one page (see `page_starts` in state/tabs).
    ViewerPagePrev,
    ViewerPageNext,
    /// Open (or re-focus) the body find bar — the toolbar button, or Ctrl+F.
    /// Searches the whole body, not just the shown page.
    SearchOpen,
    SearchClose,
    SearchQueryChanged(String),
    /// Typing in the find bar paused: scan for query edit `edit` of tab
    /// `tab_id` unless something newer came first.
    SearchSettled {
        tab_id: String,
        edit: u64,
    },
    /// A background scan of a large body finished (see
    /// `BodySearch::claim_scan`); stale edits are dropped.
    SearchScanned {
        tab_id: String,
        edit: u64,
        matches: Vec<std::ops::Range<usize>>,
        capped: bool,
    },
    SearchToggleCase,
    /// Enter / F3 and Shift+Enter / Shift+F3: step matches, wrapping.
    SearchNext,
    SearchPrev,
    /// Show or hide the raw error on the failure card.
    FailureDetailsToggled,
    /// Bruno's Save Response: name the current response as an example
    /// on its saved request.
    SaveAsExample,
    ExampleNameChanged(String),
    ExampleDescriptionChanged(String),
    ExampleSaveConfirmed,
    ExampleDialogClosed,
    ExampleDeleted,
    /// Bruno's Try: open the example's request in a transient tab and
    /// send it at once.
    ExampleTried,
    /// Bruno's Edit Example on the open example tab: the inline edit
    /// mode (name, description, request, response) with Cancel/Save.
    ExampleEditOpened,
    ExampleEditCancelled,
    ExampleEditSaved,
    ExampleEditNameChanged(String),
    ExampleEditUrlChanged(String),
    ExampleEditMethodChanged(crate::domain::request::HttpMethod),
    ExampleEditBodyTypeChanged(crate::domain::request::BodyType),
    /// The status picker's "200 OK" label.
    ExampleEditStatusChanged(String),
    ExampleEditKvChanged {
        section: ExampleKvSection,
        id: String,
        field: KvField,
        value: String,
    },
    ExampleEditKvRemoved(ExampleKvSection, String),
    ExampleEditKvAppended {
        section: ExampleKvSection,
        field: KvField,
        value: String,
    },
    /// Bruno's Bulk Edit link under an edit-mode table.
    ExampleEditBulkToggled(ExampleKvSection),
    ExampleEditBulkEdited(ExampleKvSection, iced::widget::text_editor::Action),
    ExampleEditDescriptionEdited(iced::widget::text_editor::Action),
    ExampleEditRequestBodyEdited(crate::ui::widgets::nyawit_editor::Msg),
    ExampleEditResponseBodyEdited(crate::ui::widgets::nyawit_editor::Msg),
    /// The example row menu's Rename / Clone / Generate Code / Delete,
    /// as Bruno lists them.
    ExampleRenameAsked {
        collection_id: String,
        request_id: String,
        index: usize,
    },
    ExampleCloneAsked {
        collection_id: String,
        request_id: String,
        index: usize,
    },
    ExampleDeleteAsked {
        collection_id: String,
        request_id: String,
        index: usize,
    },
    ExampleGenerateCode {
        collection_id: String,
        request_id: String,
        index: usize,
    },
    /// The example tab's right pane: response body (`false`) or its
    /// headers (`true`).
    ExamplePaneSelected(bool),
    /// Pointer/selection traffic in the example tab's read-only
    /// request-body editor.
    ExampleRequestBodyEdited(crate::ui::widgets::nyawit_editor::Msg),
    /// Switch the body pane between Body / Table / JSONPath / Diff.
    BodyViewModeChanged(crate::state::response_tools::BodyViewMode),
    /// The JSONPath query field's text.
    QueryChanged(String),
    /// Copy the JSONPath hits as JSON.
    CopyQueryResult,
    /// Sort the table by this column (toggles direction).
    TableColumnClicked(usize),
    /// Diff the current response against this source.
    DiffSourceSelected(crate::state::response_tools::DiffSource),
    /// A history entry's response body, read for the diff base of tab
    /// `tab_id`; `Err` says why it can't be diffed against.
    DiffBaseLoaded {
        tab_id: String,
        label: String,
        body: Result<String, String>,
    },
}

/// One key-value table of the example edit mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExampleKvSection {
    Params,
    RequestHeaders,
    ResponseHeaders,
}

/// A cell of a key-value table's placeholder row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KvField {
    Key,
    Value,
}

/// The dropdown menus of the main panes. At most one is open at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuId {
    BodyType,
    Method,
    UrlActions,
    Environment,
    /// The tab strip's one chevron: new-request kinds and all open tabs.
    OpenTabs,
    /// The collections sidebar's "New" menu.
    SidebarNew,
    /// The sidebar header's workspace switcher.
    Workspace,
    /// Value suggestions for the header in this row.
    HeaderSuggestions(usize),
    /// Settings → Appearance → Interface zoom.
    SettingsZoom,
    /// The response Diff view's source picker.
    DiffSource,
    /// A tab's right-click context menu, by tab id.
    TabContext(String),
    /// Request pane tabs that do not fit, in the overflow menu.
    RequestTabsOverflow,
    /// Response pane tabs that do not fit, in the overflow menu.
    ResponseTabsOverflow,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum ResponseTab {
    #[default]
    Body,
    Headers,
    Cookies,
    Tests,
}

// ── WebSocket ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
/// Events from a tab's WebSocket stream. Each carries the tab it belongs to:
/// a background tab's socket must never write into whichever tab is in front.
pub enum WsMsg {
    TextFrame {
        tab_id: String,
        text: String,
    },
    BinaryFrame {
        tab_id: String,
        data: Vec<u8>,
    },
    Disconnected {
        tab_id: String,
    },
    /// The socket dropped and is redialling after `delay_ms`; the tab
    /// stays in its connecting state meanwhile.
    Reconnecting {
        tab_id: String,
        attempt: u32,
        delay_ms: u64,
        reason: String,
    },
    Error {
        tab_id: String,
        error: String,
    },
    Handshake {
        tab_id: String,
        sender: mpsc::Sender<nyawit_http::websocket::WsOutgoing>,
        /// The subprotocol the server selected, if any.
        protocol: Option<String>,
    },
    /// A queued frame was written to the socket, or failed to be:
    /// settles the oldest pending sent message in the feed.
    SendSettled {
        tab_id: String,
        ok: bool,
    },
}

// ── Server-Sent Events ────────────────────────────────────────────────────────

/// Events of a tab's SSE stream (an `sse://`/`sses://` URL; see `SseState`),
/// mirroring [`WsMsg`]: the stream messages carry the tab and the connect
/// generation they belong to, so a background tab's events — or a previous
/// stream's late ones — never land in the wrong feed. `Connect` and
/// `Disconnect` name the active tab, which is where the URL bar sends them.
#[derive(Debug, Clone)]
pub enum SseMsg {
    Connect,
    Disconnect,
    Clear,
    TabSelected(crate::state::tabs::SseConfigTab),
    /// The subscription's HTTP request was answered; the stream is open.
    Connected {
        tab_id: String,
        generation: u64,
    },
    /// One dispatched event from tab `tab_id`'s stream.
    EventReceived {
        tab_id: String,
        generation: u64,
        event: crate::services::sse::SseEvent,
    },
    /// Tab `tab_id`'s stream ended; `error` says why when it was not a
    /// clean server-side close.
    Disconnected {
        tab_id: String,
        generation: u64,
        error: Option<String>,
    },
    /// The stream dropped and is redialling after `delay_ms` (with
    /// `Last-Event-ID` when the server sent ids).
    Reconnecting {
        tab_id: String,
        generation: u64,
        attempt: u32,
        delay_ms: u64,
        reason: String,
    },
    /// A stream notice that is not an event (oversized drop, …).
    Notice {
        tab_id: String,
        generation: u64,
        text: String,
    },
}

// ── GraphQL subscription ──────────────────────────────────────────────────────

/// Messages of a tab's GraphQL subscription (the GraphQL body pane's
/// Subscribe button; see `GqlSubState`), mirroring [`SseMsg`]: the
/// controls name the active tab, while stream events carry the tab and
/// the run generation they belong to.
#[derive(Debug, Clone)]
pub enum GqlSubMsg {
    /// Start the active tab's subscription operation over WebSocket.
    Start,
    /// Stop it (protocol stop message + socket close).
    Stop,
    /// Empty the feed without stopping.
    ClearFeed,
    /// Pick the dialect the next Subscribe speaks.
    ProtocolChanged(nyawit_http::graphql_ws::GqlProtocol),
    /// One event from tab `tab_id`'s run.
    Event {
        tab_id: String,
        generation: u64,
        event: nyawit_http::graphql_ws::GqlEvent,
    },
}

// ── gRPC ──────────────────────────────────────────────────────────────────────

/// Messages of a tab's gRPC panel (a `grpc://`/`grpcs://` URL; see
/// `GrpcState`), mirroring [`SseMsg`]: `Discover`/`Call`/`Cancel` and the
/// picker/editor choices name the active tab, while the async results
/// carry the tab and the operation generation they belong to, so a late
/// answer — or one from a cancelled operation — never lands in the wrong
/// tab. Discover/call are plain request/response tasks
/// (`Task::perform`), not subscriptions.
#[derive(Debug, Clone)]
pub enum GrpcMsg {
    /// Ask the server at the active tab's URL for its reflected services.
    Discover,
    /// Call the selected unary method with the request editor's JSON.
    Call,
    /// Abandon any in-flight discover/call (its result is dropped).
    Cancel,
    /// A service name picked in the service picker.
    ServiceSelected(String),
    /// A method entry picked in the method picker (its display label;
    /// streaming methods carry a marker the handler resolves back).
    MethodSelected(String),
    /// An event from the request JSON editor.
    RequestEdited(crate::ui::widgets::nyawit_editor::Msg),
    /// Server reflection finished (or failed) for one Discover.
    Discovered {
        tab_id: String,
        generation: u64,
        result: Result<Vec<crate::services::grpc::GrpcService>, String>,
    },
    /// A unary call finished (or failed) for one Call.
    CallFinished {
        tab_id: String,
        generation: u64,
        result: Result<crate::services::grpc::GrpcUnaryResponse, String>,
    },
    /// The local schema path field changed (empty = reflection).
    SchemaPathChanged(String),
    MaxMessageMbChanged(String),
    GzipToggled,
    /// Open a native file picker for local `.proto` / descriptor set files.
    BrowseSchema,
    /// Send the editor's request messages again on the live stream.
    SendStreamMessage,
    /// Half-close the live stream's request side.
    HalfCloseStream,
    /// The streaming call is live; its handle lands here so Send /
    /// Half-close / Cancel can reach it.
    StreamStarted {
        tab_id: String,
        generation: u64,
        handle: std::sync::Arc<crate::services::grpc::GrpcStreamHandle>,
    },
    /// One event from the streaming call.
    StreamEvent {
        tab_id: String,
        generation: u64,
        event: crate::services::grpc::GrpcStreamEvent,
    },
}

// ── Git panel ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum GitMsg {
    Refresh,
    /// A background job ended with this message; the next one may start.
    JobFinished(Box<GitMsg>),
    Loaded(Box<GitView>),
    /// The checked-out branch of `repo`, read from HEAD alone.
    BranchLoaded {
        repo: String,
        branch: Option<String>,
    },
    /// The global git identity, read once at start.
    DefaultIdentityLoaded(Option<crate::services::vcs::GitIdentity>),
    SelectRepo(String),
    CloneUrlChanged(String),
    CloneRepo,
    /// Bruno's "Connect to Git" for a collection folder in a Bruno
    /// workspace: record its remote in `workspace.yml`, init its own
    /// repository and exclude it from the workspace's Git.
    /// Ask first: show what connecting will create, write nothing yet.
    ConnectCollectionGit(String),
    /// The user confirmed; create the repository and record the remote.
    ConfirmConnectCollectionGit(String),
    CancelConnectCollectionGit,
    /// Bruno: "Connect to Git" from the collection's own menu —
    /// select that collection's repository and open the Git
    /// window's Repositories tab on its remote field.
    ConnectToGitOpened(String),
    OpenFolder,
    FolderPicked(Option<std::path::PathBuf>),
    /// What the picked folder holds, before anything is added or created.
    FolderProbed {
        path: std::path::PathBuf,
        folder: crate::services::vcs::Folder,
    },
    /// Initialise the folder the panel asked about, then add it.
    ConfirmInit,
    /// Close the panel's question without doing anything.
    DismissPrompt,
    RepoAdded(Box<RepoAddPayload>),
    /// Ask how to remove the repository with this id.
    RemoveRepo(String),
    /// Remove the repository, deleting its collections from the workspace or
    /// keeping them out of every repository.
    ConfirmRemoveRepo {
        id: String,
        keep_collections: bool,
    },
    CommitMessageChanged(String),
    Commit,
    /// Commit, then push in the same job.
    CommitAndPush,
    /// Fold or unfold one group of changes.
    ToggleGroup(String),
    /// Open or close the branch popup above the status bar's branch
    /// widget.
    ToggleBranchPopup,
    /// Close the branch popup (a click outside it, or Esc). Idempotent,
    /// unlike the toggle, so an outside press that also reaches the
    /// branch widget cannot reopen it.
    CloseBranchPopup,
    /// Open or close the bottom Git tool window (the Log).
    ToggleGitLog,
    /// Show this tab of the bottom Git tool window, opening it.
    SelectGitBottomTab(crate::state::git::GitBottomTab),
    /// The bottom window's own tab: clicking the open one closes it.
    ToggleGitBottomTab(crate::state::git::GitBottomTab),
    /// Open the resolution dialog for this conflicted file.
    OpenConflict(String),
    /// Close the conflict resolution dialog without settling anything.
    CloseConflict,
    /// Ask before pushing, with the ahead/behind summary.
    AskPush,
    ConfirmPush,
    /// Ask before pulling, with the ahead/behind summary.
    AskPull,
    ConfirmPull,
    /// Settle one conflicted file: keep mine, theirs, or both.
    ResolveConflict {
        path: String,
        resolution: crate::services::vcs::Resolution,
    },
    RemoteUrlChanged(String),
    SetRemote,
    Fetch,
    /// Make the named collection's folder a git repository.
    InitRepo(String),
    NewBranchNameChanged(String),
    CreateBranch,
    SwitchBranch(String),
    /// The switch was refused: these uncommitted files would be lost.
    SwitchBlocked {
        repo: String,
        generation: u64,
        branch: String,
        changes: Vec<String>,
    },
    /// Switch to the branch anyway, discarding uncommitted edits.
    DiscardAndSwitch(String),
    /// Show this tab's request as git changed it, dropping the tab's edits.
    ReloadTab(String),
    /// Keep this tab's edits over the version git brought in.
    KeepMine(String),
    AskRestore(String),
    CancelRestore,
    RestoreCommit(String),
    /// Stage or unstage one changed file (its checkbox).
    SetStaged {
        path: String,
        staged: bool,
    },
    /// Stage or unstage a whole group of changes (its header checkbox).
    SetGroupStaged {
        paths: Vec<String>,
        staged: bool,
    },
    StageAll,
    UnstageAll,
    /// Ask before discarding this file's uncommitted changes.
    AskDiscard(String),
    /// Discard the file the panel asked about.
    ConfirmDiscard,
    /// Open this file's diff under its row, or close it if it is open.
    /// Open this file's diff in the editor tab (`IntelliJ`'s Diff Viewer
    /// from the Commit window); another file retitles the same tab.
    OpenFileDiff(String),
    DiffLoaded {
        repo: String,
        generation: u64,
        path: String,
        sides: Box<crate::services::vcs::DiffSides>,
    },
    /// An editor event on the diff's read-only Before side (select,
    /// copy, scroll — never an edit).
    DiffBeforeEdited(crate::ui::widgets::nyawit_editor::Msg),
    /// An editor event on the diff's editable After side.
    DiffAfterEdited(crate::ui::widgets::nyawit_editor::Msg),
    /// Save the diff's After side to its file (Ctrl+S in the diff
    /// tab, or its Save button). Explicit: editing alone never
    /// touches the file.
    SaveDiff,
    /// Save anyway over a file that changed on disk since the diff
    /// loaded, as the user picked in the tab's banner.
    SaveDiffOverwrite,
    /// Throw the diff's edits away and read the file as it now is on
    /// disk, as the user picked in the tab's banner.
    ReloadDiff,
    /// Keep editing after a changed-on-disk refusal; the next save
    /// checks the disk again.
    DismissDiffDiskChanged,
    /// The diff save landed; `content` is what the file now holds.
    DiffSaved {
        repo: String,
        generation: u64,
        path: String,
        content: String,
    },
    /// The diff save was refused and nothing was written: invalid
    /// YAML/JSON, a write error, or — with `disk_changed` — a file
    /// that changed on disk since the diff loaded.
    DiffSaveRejected {
        repo: String,
        generation: u64,
        path: String,
        reason: String,
        disk_changed: bool,
    },
    /// Open this history commit's changed files, or close them.
    ToggleCommitFiles(String),
    CommitFilesLoaded {
        repo: String,
        generation: u64,
        commit: String,
        files: Vec<crate::services::vcs::FileChange>,
    },
    Synced(Box<SyncPayload>),
    /// The workspace folder was pulled from git; reload it from its files.
    WorkspacePulled(String),
    HistorySearchChanged(String),
    // Manage tab: stashes, tags, remotes.
    ManageStashMessageChanged(String),
    ManageStashUntrackedToggled,
    ManageStashPush,
    ManageStashApply(usize),
    ManageStashPop(usize),
    ManageStashDrop(usize),
    ManageTagNameChanged(String),
    ManageTagMessageChanged(String),
    ManageCreateTag,
    ManageDeleteTag(String),
    ManageRemoteNameChanged(String),
    ManageRemoteUrlChanged(String),
    ManageAddRemote,
    ManageSaveRemoteUrl,
    /// Start renaming this remote: the name field takes the new name.
    ManageRenameRemoteStarted(String),
    ManageRenameRemoteConfirmed,
    ManageRemoveRemote(String),
    ManageFetchRemote(String),
    ManagePushRemote(String),
    Done(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct RepoSummary {
    pub id: String,
    pub health: RepoHealth,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoHealth {
    Ready {
        branch: String,
        changes: usize,
    },
    /// The folder is gone: moved, deleted or on an unmounted drive.
    Missing,
    /// The folder exists but is no longer a repository.
    NotARepository,
    /// Tracked by an enclosing repository (a collection inside a
    /// workspace repo): not its own repo, and init must not nest one.
    TrackedByParent {
        root: String,
        branch: String,
    },
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct GitView {
    /// The repository and repo-switch generation the view was read for.
    pub repo: String,
    pub generation: u64,
    pub summaries: Vec<RepoSummary>,
    pub status: Option<crate::services::vcs::RepoStatus>,
    pub branches: Vec<crate::services::vcs::BranchInfo>,
    pub log: Vec<crate::services::vcs::CommitInfo>,
    /// Names, from the last commit, of collections whose files were deleted.
    pub removed_names: std::collections::HashMap<String, String>,
    /// What the working tree write had to leave out, for the panel.
    pub warnings: Vec<String>,
    /// Who plain `git commit` would commit as in the repository.
    pub identity: Option<crate::services::vcs::GitIdentity>,
    /// Files both sides changed in the active repository.
    pub conflicts: Vec<crate::services::vcs::ConflictedFile>,
    /// The Manage tab's lists for the active repository.
    pub stashes: Vec<crate::services::vcs::StashInfo>,
    pub tags: Vec<crate::services::vcs::TagInfo>,
    pub remotes: Vec<crate::services::vcs::RemoteInfo>,
}

#[derive(Debug, Clone)]
pub struct RepoAddPayload {
    pub name: String,
    pub path: std::path::PathBuf,
    pub remote_url: Option<String>,
    pub loaded: crate::services::vcs::LoadedCollections,
    pub global_script: Option<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct SyncPayload {
    pub repo_id: String,
    /// The repository's collections as saved when the job started: what
    /// `loaded` replaces.
    pub base: Vec<crate::domain::group::ImportedCollection>,
    pub loaded: crate::services::vcs::LoadedCollections,
    pub label: String,
    pub global_script: Option<(String, String)>,
}

// ── Save dialog ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum SaveDialogMsg {
    Close,
    NameChanged(String),
    ParentSelected(String),
    ToggleNewCollection,
    NewCollectionNameChanged(String),
    Confirm,
}

// ── Command palette ───────────────────────────────────────────────────────────

/// The global search & replace dialog (Ctrl+Shift+H).
#[derive(Debug, Clone)]
pub enum GlobalSearchMsg {
    Open,
    Close,
    QueryChanged(String),
    ReplacementChanged(String),
    CaseSensitiveToggled,
    /// Open the request of hit `index`.
    HitSelected(usize),
    /// Replace every match in every collection.
    ReplaceAll,
}

#[derive(Debug, Clone)]
pub enum PaletteMsg {
    Open,
    Close,
    QueryChanged(String),
    MoveDown,
    MoveUp,
    Confirm,
    ConfirmAt(usize),
    /// The result list scrolled to this vertical offset.
    Scrolled(f32),
}

// ── Import / Export ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClashChoice {
    Replace,
    Copy,
    Skip,
}

#[derive(Debug, Clone)]
pub enum ImportMsg {
    /// Pick a collection file (Bruno, Postman, OpenAPI, HTTPie or Nyawit API) to import.
    ImportCollectionFile,
    /// OS drag-and-drop onto the window (single `.bru`/JSON/YAML file or folder).
    FileDropped(std::path::PathBuf),
    #[allow(dead_code)] // kept for tests / internal flows
    OpenExportDialog(String),
    CloseExportDialog,
    /// The Export dialog's "Include secrets" switch.
    ExportIncludeSecretsToggled,
    ExportCollection(String),
    ExportCollectionNyawit(String),
    /// Export dialog: Bruno `OpenCollection` `.yml` file.
    ExportCollectionBrunoYaml(String),
    ExportAllCollections,
    /// Collection menu: Generate Docs — the standalone HTML page,
    /// credentials masked, saved where the picker says.
    GenerateDocs(String),
    CollectionsImported(crate::services::import::ImportOutcome),
    /// Start card: fill in the sample request and send it.
    SampleRequested,
    /// The answer to an imported collection whose ids are taken.
    ClashResolved(ClashChoice),
    ExportDone(String),
    ExportFailed(String),
    Error(String),
    /// The Import dialog's "From a URL" form.
    Url(UrlMsg),
    /// Fetching a collection's source again.
    Refresh(RefreshMsg),
    /// Pick a project folder to open as a collection (see
    /// `nyawit_formats::import::project::import_project`).
    ImportCollectionFolder,
    /// The folder the project picker chose: a workspace or a legacy
    /// `.bru` collection opens through the migration dialog, anything
    /// else is imported as a project folder.
    ProjectFolderPicked(Option<std::path::PathBuf>),
    /// Export dialog: the collection as a Nyawit project folder.
    ExportCollectionProject(String),
    /// Import dialog: import a collection file through an active `importer` extension.
    ImportWithExtension(String),
    /// Export dialog: export a collection through an active `exporter` extension.
    ExportWithExtension {
        collection_id: String,
        extension_id: String,
    },
}

#[derive(Debug, Clone)]
pub enum UrlMsg {
    UrlChanged(String),
    HeaderNameChanged(String),
    HeaderValueChanged(String),
    Submitted,
    Fetched {
        generation: u64,
        outcome: Result<crate::services::source::Fetched, String>,
    },
}

#[derive(Debug, Clone)]
pub enum RefreshMsg {
    /// Refresh the collection with this id.
    Asked(String),
    Fetched {
        generation: u64,
        outcome: Result<crate::services::source::Fetched, String>,
    },
    /// Replace the collection with what was fetched.
    Confirmed,
    Closed,
}

// ── App-level ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum LayoutMsg {
    ZoomIn,
    ZoomOut,
    ZoomReset,
    /// Drag on the sidebar/main-area splitter (issue #53): new sidebar width.
    SidebarWidthChanged(f32),
    /// Drag on the request/response splitter: the request pane's new width
    /// (side by side) or height (stacked), in px.
    RequestPaneResized(f32),
    /// Drag on the bottom Git tool window's top edge: its new height
    /// in px, remembered between sessions.
    GitLogResized(f32),
    /// Drag on the GraphQL Query/Variables divider: the Query pane's
    /// new height in px, remembered between sessions.
    GraphQLQueryResized(f32),
    /// The divider was dragged hard to an edge: collapse that pane
    /// (`true` = request, `false` = response) fully.
    CollapsePane(bool),
    /// Drag on the extension right dock's left edge: its new width.
    ExtDockSidebarResized(f32),
    /// Drag on the extension bottom dock's top edge: its new height.
    ExtDockPanelResized(f32),
    /// Fold/unfold an extension dock (`true` = right sidebar dock).
    ToggleExtDock(bool),
}

/// The custom title row and window frame.
#[derive(Debug, Clone, Copy)]
pub enum WindowMsg {
    /// A press on empty title-row space: move the window.
    Drag,
    /// A press on the resize border.
    DragResize(iced::window::Direction),
    ToggleMaximize,
    // Constructed only by the non-macOS window controls (macOS uses the
    // system traffic lights); kept unconditional so the update match
    // arms stay platform-independent.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Minimize,
    /// The close button: goes through the same path as a close request.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Close,
    Resized(iced::Size),
    MaximizedChanged(bool),
    /// Settings → General → "Use system title bar".
    SystemTitleBarToggled,
}

#[derive(Debug, Clone)]
pub enum AppMsg {
    HttpResponse {
        generation: u64,
        result: Box<HttpResult>,
    },
    /// One large-transfer progress report for a sending tab.
    TransferProgress {
        generation: u64,
        tab_id: String,
        progress: nyawit_core::run::TransferProgress,
    },
    /// Open a URL or a folder in the system's default app.
    OpenUrl(String),
    /// Opening failed: the status line says why.
    OpenFailed(String),

    ViewerReady {
        generation: u64,
        tab_id: String,
        content_text: String,
        is_json: bool,
    },

    Formatted {
        generation: u64,
        tab_id: String,
        target: FormatTarget,
        text: String,
    },

    SpreadsheetPreviewReady {
        generation: u64,
        tab_id: String,
        result: Result<crate::services::spreadsheet::ParsedSheet, String>,
    },

    FocusNextField,
    FocusPreviousField,
    /// Open `MenuId`, or close it if it is the open one.
    MenuToggled(MenuId),
    /// Close whichever menu is open.
    MenuDismissed,
    /// The tab strip scrolled: offset, visible width and content width.
    TabStripScrolled {
        offset: f32,
        viewport: f32,
        content: f32,
    },
    /// The overflow chevron on a pane tab bar was clicked: scroll that
    /// bar sideways so the hidden tabs come into view.
    /// Window is closing. Unsaved tab edits ask first (the close prompt,
    /// or the quit prompt when several tabs are dirty); nothing is
    /// written on the way out.
    WindowCloseRequested(iced::window::Id),
    /// The quit prompt's Save all: save every dirty tab, then keep
    /// closing (a tab without a placement opens its save dialog).
    QuitSaveAll,
    /// The quit prompt's Discard all: close every dirty tab unsaved.
    QuitDiscardAll,
    /// The quit prompt's Cancel: stay in the window.
    QuitCancel,
    /// Manually save the session (Ctrl+Shift+S / palette): the session
    /// snapshot plus the workspace/request files. Edits mark the
    /// session dirty until this runs (or the exit flush in
    /// `save_before_exit`); the autosave tick below never writes the
    /// workspace files, so it never clears that debt.
    SaveSession,
    /// Periodic autosave of the session snapshot alone (open tabs and
    /// settings, never workspace/request files), subscribed only while
    /// edits are waiting for it, so unsaved tabs survive the process
    /// being killed instead of only a clean close.
    SessionAutosaveTick,
    SpinnerTick,
    /// The background boot load finished; the loaded state waits in
    /// `boot::take_boot_result` (it is neither `Clone` nor `Debug`, so it
    /// cannot ride in the message itself).
    BootLoaded,
    /// CI smoke test only (`NYAWIT_SMOKE_EXIT_AFTER_MS`): quit once the
    /// boot load has landed, writing the ready marker named by
    /// `NYAWIT_SMOKE_READY_FILE` first. The payload counts retries while
    /// the load is still running, so a hung boot reports `boot-timeout`
    /// in the marker instead of hanging the job. Never sent in real runs.
    SmokeExit(u32),
    /// The background startup scan for legacy `.bru` folders finished:
    /// non-empty raises the migration dialog before anything loads,
    /// empty starts the background workspace load.
    BruScanFinished(Vec<crate::state::workspaces::BruFolderSummary>),
    /// The background search index finished scanning request metadata;
    /// the palette searches it beside the requests already in memory.
    IndexReady(Vec<crate::app::lazy::IndexEntry>),
    /// The workspace folder's YAML files changed on disk (an edit in
    /// another editor, a `git pull` in a terminal). Carries the folder the
    /// watcher was watching, so a change from a workspace that is no
    /// longer active can be dropped, and how many files changed.
    WorkspaceFilesChanged {
        dir: std::path::PathBuf,
        changed: usize,
    },
    /// The GUI's own MCP/control server is listening at this URL.
    McpServerStarted(String),
    /// The GUI's MCP/control server stopped: AI access is switched
    /// off (the default), so nothing listens.
    McpServerStopped,
    /// An AI agent connected or ran a tool through the MCP server;
    /// a mutating success reloads the workspace so the change is
    /// visible on screen at once.
    McpAgentActivity {
        tool: String,
        ok: bool,
        mutating: bool,
        agent: Option<String>,
        collection: Option<String>,
    },
    /// A live-window tool (`ui.inspect` / `ui.screenshot`) from an
    /// agent; answered from the real window state.
    McpUiRequest {
        method: String,
        collection: String,
        reply: nyawit_commands::UiReply,
    },
    /// The window screenshot an agent asked for, ready to encode.
    McpScreenshotReady {
        reply: nyawit_commands::UiReply,
        screenshot: Option<iced::window::Screenshot>,
    },
    /// A status-bar toast timed out. Carries the text it was shown for, so a
    /// newer message that replaced it in the meantime is left alone.
    DismissStatus(String),
    /// The bottom-right version was clicked: open the version &
    /// updates panel, or close it. Closes the notifications panel.
    ToggleVersionPanel,
    /// The bottom-right bell was clicked: open the notifications
    /// panel, or close it. Opening marks notifications read and
    /// closes the version panel.
    ToggleNotificationsPanel,
    /// Close whichever bottom-right panel is open (a click outside
    /// it, or Esc). Idempotent, unlike the toggles.
    CloseStatusPanels,
    /// Empty the notifications list in the notifications panel.
    ClearNotifications,
    /// Fetch the latest releases/announcements from GitHub.
    RefreshNotifications,
    /// Result of fetching the GitHub notifications feed.
    NotificationsLoaded(Result<Vec<crate::app::Notification>, String>),
    /// Open a notification's GitHub URL in the system browser.
    OpenNotificationUrl(String),
    /// Ctrl+L: move keyboard focus to the URL bar.
    FocusUrlBar,
    /// Ctrl+Tab / Ctrl+Shift+Tab (and Ctrl+PageDown/PageUp): step to the
    /// next (+1) or previous (-1) open tab, wrapping around.
    CycleTab(i8),
    /// A queued storage write failed once it reached the database.
    StoreFailed(String),
    /// Saving tab `tab_id` as a request failed once it reached the database.
    RequestSaveFailed {
        tab_id: String,
        error: String,
    },
    Noop,
}

/// Which buffer a background [`AppMsg::Formatted`] result should be written to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatTarget {
    RequestBody,
}

// ── Settings ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum SettingsMsg {
    /// Open Settings on this page, or switch to it.
    PageSelected(crate::ui::settings::Page),
    Closed,
    ThemeChanged(usize),
    /// Select a specific theme variant contributed by an enabled `theme` extension.
    ExtensionThemeSelected {
        extension_id: String,
        path: String,
    },
    /// Select an icon theme variant contributed by an enabled `icons` extension (`None` = built-in).
    ExtensionIconsSelected(Option<(String, String)>),
    /// Select a component style token pack (`components.json`) contributed by an
    /// enabled `component` extension (`None` = built-in metrics).
    ExtensionComponentStyleSelected(Option<(String, String)>),
    /// Toggle whether an enabled extension's snippet pack is active in the script editor.
    ExtensionSnippetPackToggled(String),
    /// Choose which enabled `component` extension fills an overridable chrome slot
    /// (`None` = Auto/first enabled, `Some("none")` = hidden, `Some(id)` = exact id).
    ExtensionComponentSlotSelected {
        slot: String,
        extension_id: Option<String>,
    },
    /// Choose the global default `auth` extension policy (`None` = all active,
    /// `Some("none")` = off by default, `Some(id)` = only that extension).
    ExtensionDefaultAuthSelected(Option<String>),
    LayoutDirectionToggled,
    /// Postman's "always open request in new tab": a sidebar click
    /// opens a second tab instead of focusing the open one.
    AlwaysOpenNewTabToggled,
    /// Settings → General → "Reduce motion".
    ReducedMotionToggled,
    ZoomSelected(f64),
    DefaultTimeoutChanged(String),
    GitNameChanged(String),
    GitEmailChanged(String),
    GlobalPreRequestScriptEdited(iced::widget::text_editor::Action),
    GlobalTestScriptEdited(iced::widget::text_editor::Action),
    /// Toggle one of the TLS/connection workarounds (issue #40).
    TlsOptionToggled(TlsOption),
    /// The custom CA PEM path, typed (empty clears it).
    TlsCaCertPathChanged(String),
    /// The mTLS client certificate PEM path, typed (empty clears it).
    TlsClientCertPathChanged(String),
    /// The mTLS client key PEM path, typed (empty clears it).
    TlsClientKeyPathChanged(String),
    /// A shortcut chord being typed for an editable action id (empty =
    /// disable it). The half-typed text is kept as a draft; the binding in
    /// force only changes once the text parses.
    KeybindingEdited(String, String),
    /// Start (or, for the same action, cancel) capturing the next key
    /// press as this action's chord.
    KeybindingCaptureStarted(String),
    /// A chord captured from a real key press for the capturing action.
    KeybindingCaptured(String),
    /// Disable one action's shortcut.
    KeybindingDisabled(String),
    /// One action back to its stock chord.
    KeybindingReset(String),
    /// Every editable action back to its stock chord.
    KeybindingsReset,
    /// The PAC script URL, typed (empty turns PAC off).
    PacUrlChanged(String),
    #[cfg(feature = "self-update")]
    AutoCheckUpdatesToggled,
    /// Settings → General: the interface language, `"en"` or `"id"`
    /// (anything else falls back to English; see
    /// `state::session::normalize_locale`).
    LocaleChanged(String),
    /// Settings → AI / MCP: the master switch for agent access.
    McpEnabledToggled,
    /// Check/uncheck a collection (by collection id) for AI control.
    /// Unchecking cuts that collection's access immediately.
    McpCollectionToggled(String),
    /// Toggle one permission of an allowed collection (by handle).
    McpPermissionToggled(String, McpPermission),
    /// The allowed-hosts text for a collection (by handle), typed.
    McpAllowedHostsChanged(String, String),
    /// Copy the HTTP MCP configuration (this app's own server).
    McpCopyConfig,
    /// Copy the stdio MCP configuration (`nyawit-cli mcp` bridge).
    McpCopyStdioConfig,
    /// Copy the configuration in one agent's own shape
    /// (agent name, stdio bridge instead of HTTP).
    McpCopyAgentConfig(String, bool),
    /// Apply the "AI builds the frontend" preset to a collection
    /// (by handle): read + write + send, localhost only.
    McpFrontendPreset(String),
    /// Check the MCP setup end to end and report in the status line.
    McpTestConnection,
    /// What `nyawit-cli mcp` does while the app is closed.
    McpWhenClosedChanged(String),
    /// Issue a fresh token; the old one stops working at once.
    McpRegenerateToken,
    /// Disconnect every AI session and uncheck every collection.
    McpDisconnectAll,
    /// Settings → Cookies: delete the cookie at this row.
    CookieRemoved(usize),
    /// Settings → Cookies: delete every cookie.
    CookiesCleared,
    /// Settings → Cookies: a draft field of the add-cookie row.
    CookieDraftChanged(CookieDraftField, String),
    /// Settings → Cookies: add the drafted cookie to the jar.
    CookieAdded,
}

/// One field of the add-cookie row in Settings → Cookies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CookieDraftField {
    Name,
    Value,
    Domain,
    Path,
}

/// One per-collection MCP permission, for `SettingsMsg::McpPermissionToggled`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpPermission {
    Read,
    Write,
    Delete,
    Send,
    Ui,
    ReadOnly,
    /// Sends are GET/HEAD only.
    GetOnly,
    /// Localhost sends may use any port (off: pin it in allowed hosts).
    LocalhostAnyPort,
    /// Hostnames may resolve to private/loopback addresses.
    PrivateHosts,
}

/// The individual TLS/connection settings, for `SettingsMsg::TlsOptionToggled`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TlsOption {
    AcceptInvalidCerts,
    Http1Only,
    ForceTls12,
    ForceTls13,
}

// ── Auto-update ───────────────────────────────────────────────────────────────

/// Messages for the in-app updater. The enum (and its `Message::Update`
/// carrier) only exists in builds with the `self-update` feature; in a
/// package-manager build the whole update flow is compiled out.
#[cfg(feature = "self-update")]
#[derive(Debug, Clone)]
pub enum UpdateMsg {
    /// Start a background check against GitHub releases.
    Check,
    /// Result of a check: `Some` when a newer version exists.
    Checked(Result<Option<crate::services::update::UpdateInfo>, String>),
    /// Download + replace the binary.
    Install,
    /// Streaming progress event from the active update install.
    Progress(crate::services::update::InstallEvent),
    /// Result of an install: the new version on success.
    Installed(Result<String, String>),
    /// Swap the running binary with the previous one the last update
    /// kept beside it (`nyawit-previous`).
    Rollback,
    /// Result of a rollback: the path now holding the version that was
    /// running, on success.
    RolledBack(Result<std::path::PathBuf, String>),
    /// Relaunch into the updated (or rolled-back) binary.
    Restart,
}

// ── Collection runner ─────────────────────────────────────────────────────────

/// Messages for the in-app collection runner dialog: open it on a collection,
/// run its saved requests in order, and save the HTML/JUnit report.
/// The productivity panel: chaining, favorites/pinned/tag filter, bulk
/// edit and the faker catalog. Request identity is
/// `nyawit_core::productivity::request_key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProductivityMsg {
    Opened,
    Closed,
    TabSelected(crate::state::productivity::ProductivityTab),
    QueryChanged(String),
    TagFilterChanged(String),
    OnlyFavoritesToggled(bool),
    OnlyPinnedToggled(bool),
    FavoriteToggled(String),
    PinToggled(String),
    SelectedToggled(String, bool),
    SelectFiltered,
    ClearSelection,
    OpenRequest(String),
    AddSelectedToChain,
    AddToChain(String),
    ChainStepEnabled(usize, bool),
    ChainStepMoved(usize, bool),
    ChainStepRemoved(usize),
    ChainExtractVarChanged(usize, String),
    ChainExtractPathChanged(usize, String),
    ChainCleared,
    ChainRun,
    ChainFinished(Vec<crate::state::productivity::ChainOutcome>),
    BulkFieldChanged(BulkField, String),
    BulkApplied,
    FakerRegenerated,
    FakerInserted(String),
}

/// One bulk-edit draft field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkField {
    AddTags,
    RemoveTags,
    HeaderName,
    HeaderValue,
    RemoveHeader,
    UrlFrom,
    UrlTo,
    Method,
}

#[derive(Debug, Clone)]
pub enum RunnerMsg {
    /// Open the runner dialog on the collection with this id.
    Opened(String),
    /// Open the runner on one folder of a collection (Bruno's folder Run).
    OpenedFolder {
        collection_id: String,
        group_id: String,
    },
    /// Send the open dialog's collection from the beginning.
    RunRequested,
    /// Ask for a CSV/JSON data file to drive the run's iterations.
    PickDataFile,
    /// The picked data file, read and parsed: its name and rows, or why
    /// it couldn't be used.
    DataFilePicked(Result<(String, Vec<nyawit_core::data_file::DataRow>), String>),
    /// Drop the chosen data file.
    ClearDataFile,
    /// Ask for an OpenAPI contract file to check the run against.
    PickContractFile,
    /// The picked contract, read and parsed: its name and the contract,
    /// or why it couldn't be used.
    ContractFilePicked(Result<(String, nyawit_core::contract::OpenApiContract), String>),
    /// Drop the chosen contract.
    ClearContractFile,
    /// Bruno's runner Filters (Include/Exclude Tags).
    IncludeTagInputChanged(String),
    IncludeTagAdded,
    IncludeTagRemoved(usize),
    ExcludeTagInputChanged(String),
    ExcludeTagAdded,
    ExcludeTagRemoved(usize),
    /// Stop the run after the request currently in flight.
    CancelRequested,
    /// A run finished, under the generation it started with; `Err` when it
    /// could not start at all.
    Finished {
        generation: u64,
        result: Result<crate::services::runner::CollectionRun, String>,
    },
    /// Save the finished run's report of this kind.
    ExportReport(crate::services::runner::ReportKind),
    /// Result of `ExportReport`; `Ok` carries the written path.
    ReportSaved(Result<String, String>),
    /// Close the dialog, stopping any run still going.
    Closed,
}

// ── Developer tools ───────────────────────────────────────────────────────────

/// Messages for the tools dialog: JWT decode/verify, Base64, Unix
/// timestamps, UUIDs, OpenAPI generation from a collection, and the
/// GraphQL schema explorer.
#[derive(Debug, Clone)]
pub enum ToolsMsg {
    /// Open the dialog on this tab. `collection_id` preselects the
    /// OpenAPI tab's collection (the collection menu passes its own).
    Opened {
        tab: crate::state::tools::ToolsTab,
        collection_id: Option<String>,
    },
    Closed,
    TabSelected(crate::state::tools::ToolsTab),
    JwtInputChanged(String),
    JwtSecretChanged(String),
    Base64InputChanged(String),
    Base64ModeChanged(crate::state::tools::Base64Mode),
    Base64UrlSafeToggled(bool),
    /// Swap input and output (and flip the mode), the usual converter move.
    Base64Swapped,
    TimestampInputChanged(String),
    /// Fill the timestamp input with the current time.
    TimestampNow,
    UuidGenerate,
    UuidInputChanged(String),
    /// Copy this text to the clipboard.
    Copy(String),
    OpenApiCollectionSelected(String),
    OpenApiFormatChanged(bool),
    OpenApiSecretsToggled(bool),
    OpenApiSave,
    OpenApiSaved(Result<String, String>),
    GqlSearchChanged(String),
    GqlTypeSelected(String),
    /// Read an introspection JSON document from the clipboard and
    /// parse it into the explorer (pasting megabytes into an input
    /// would freeze shaping; the clipboard bypasses the widget).
    GqlPasteFromClipboard,
    GqlClipboardRead(Option<String>),
    /// Fetch the schema from the active GraphQL tab's endpoint.
    GqlFetchFromTab,
    /// Build the starter snippet for this field of the selected type.
    GqlFieldSelected(String),
    /// Insert the snippet into the active tab's query and close.
    GqlInsertSnippet,
}

// ── Scenario tester ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtractField {
    Var,
    From,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssertField {
    Expression,
    Operator,
    Value,
}

/// Active tab inside the right-hand Step Inspector drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InspectorTab {
    #[default]
    Main,
    Response,
}

/// Messages for the scenario tester workspace: the left rail panel,
/// the beginner-friendly Flow canvas, the right-hand Step Inspector
/// with Response JSON click-to-extract, and Performance/Load runs.
#[derive(Debug, Clone)]
pub enum ScenarioMsg {
    /// Switch the left rail to Scenarios and select this collection.
    Opened(String),
    #[allow(dead_code)]
    Closed,
    /// Change which collection the Scenarios sidebar lists.
    CollectionSelected(String),
    Selected(String),
    /// Create an empty scenario and open the step picker on it.
    EmptyCreated,
    /// Create a clean empty Flow or Load Test directly.
    NewInMode(nyawit_core::scenario::ScenarioMode),
    /// Toggle whether a collection request is checked for the Load Test.
    #[allow(dead_code)]
    LoadRequestToggled(String),
    /// Filter text for the Load Test request checklist.
    LoadSearchChanged(String),
    /// Focus a single metric on the Load Test chart (`None` = all scaled).
    #[allow(dead_code)]
    ChartFocusChanged(Option<usize>),
    /// Create a new scenario with a guided 1-request start.
    #[allow(dead_code)]
    QuickStartRequested,
    /// Match a Register → Booking example from this collection's
    /// requests and show it for approval; creates nothing yet.
    #[allow(dead_code)]
    ExampleRequested,
    /// Create the scenario from the approved example preview.
    ExampleApproved,
    /// Toggle whether a matched example request is included.
    ExamplePreviewToggled(usize),
    /// Drop the example preview without creating anything.
    ExampleDismissed,
    RenameChanged(String),
    Renamed,
    Duplicated,
    /// Ask to delete the selected scenario: shows the confirmation.
    DeleteRequested,
    /// Delete a specific scenario stem (from the sidebar list).
    #[allow(dead_code)]
    DeleteStemRequested(String),
    /// The confirmation's confirm button: the only delete path.
    DeleteConfirmed,
    DeleteCancelled,
    #[allow(dead_code)]
    ModeSelected(nyawit_core::scenario::ScenarioMode),
    UsersChanged(String),
    IterationsChanged(String),
    DurationChanged(String),
    RampChanged(String),
    ThinkChanged(String),
    PresetChanged(String),
    FlowQuickPreset {
        users: u32,
        iterations: u32,
    },
    FlowAdvancedToggled,
    FlowStopOnFailureToggled(bool),
    #[allow(dead_code)]
    ThresholdEditorToggled,
    #[allow(dead_code)]
    ThresholdErrorChanged(String),
    #[allow(dead_code)]
    ThresholdP95Changed(String),
    #[allow(dead_code)]
    ThresholdP99Changed(String),
    #[allow(dead_code)]
    ThresholdRpsChanged(String),
    ThresholdQuickPreset,
    #[allow(dead_code)]
    LoadAdvancedToggled,
    #[allow(dead_code)]
    ExecutorChanged(nyawit_core::scenario::ExecutorKind),
    #[allow(dead_code)]
    TotalIterationsChanged(String),
    #[allow(dead_code)]
    AbortErrorChanged(String),
    #[allow(dead_code)]
    RequestTimeoutChanged(String),
    #[allow(dead_code)]
    MaxUsersChanged(String),
    #[allow(dead_code)]
    MaxDurationChanged(String),
    #[allow(dead_code)]
    MaxRequestsChanged(String),
    /// Open or close the "+ Add step" request picker.
    PickerToggled(bool),
    /// Open the picker to insert right at `index`.
    PickerInsertAt(usize),
    /// Open the picker to replace step `index`'s request target.
    PickerReplaceStep(usize),
    /// Drag-resize the right-hand panel width.
    PanelWidthChanged(f32),
    PickerSearchChanged(String),
    /// Toggle technical non-request steps inside the picker.
    PickerMoreToggled,
    /// Expand or collapse a folder in the Flows request tree picker.
    PickerFolderToggled(String),
    /// Expand or collapse a folder in the Load Test request tree checklist.
    LoadFolderToggled(String),
    /// Drag-resize the Load Test left configuration pane width.
    LoadPanelWidthChanged(f32),
    /// Collapse or expand the Load Test left configuration pane for full-width telemetry.
    LoadPanelCollapsedToggled,
    /// Sliding time window for Load Test chart (`0` = All, `30` = 30s, `60` = 60s).
    LoadWindowChanged(u64),
    /// Scope Load Test KPIs, chart, and preview to `None` (All requests) or a single request label.
    LoadScopeChanged(Option<String>),
    /// Primary metric plotted on the Load Test chart (`0` = Users, `1` = Req/s, `2` = p95, `3` = Error %).
    LoadChartMetricChanged(usize),
    /// Pan the Load Test chart viewport (`None` = auto-follow latest edge, `Some(end_ms)` = pinned).
    LoadChartPanChanged(Option<u64>),
    /// Open or close the Load Test step detail modal dialog.
    #[allow(dead_code)]
    LoadStepDialogChanged(Option<String>),
    /// Add a single request from the tree into the Load Test (no checkboxes; each row gets its own settings).
    LoadRequestAdded(String),
    /// Open or close the Load Test "Add request" modal dialog.
    LoadAddDialogToggled(bool),
    /// Filter samples in the Load Test step detail dialog (`0` = All, `1` = Success, `2` = Failed).
    LoadResponseFilterChanged(u8),
    /// Optional HTTP status code filter inside the step detail dialog (e.g. `"200"`, `"401"`, `"ERR"`).
    LoadStatusFilterChanged(Option<String>),
    /// Per-request custom variable overrides (`{{key}}` -> value) scoped to this step.
    #[allow(dead_code)]
    StepOverrideVarAdded(usize),
    #[allow(dead_code)]
    StepOverrideVarChanged(usize, usize, bool, String),
    #[allow(dead_code)]
    StepOverrideVarRemoved(usize, usize),
    /// Per-request direct URL / body / header overrides.
    #[allow(dead_code)]
    StepOverrideUrlChanged(usize, String),
    #[allow(dead_code)]
    StepOverrideBodyChanged(usize, String),
    #[allow(dead_code)]
    StepOverrideHeaderAdded(usize),
    #[allow(dead_code)]
    StepOverrideHeaderChanged(usize, usize, bool, String),
    #[allow(dead_code)]
    StepOverrideHeaderRemoved(usize, usize),
    /// A request was clicked in the picker: insert it as a step.
    RequestPicked(String),
    /// Add a non-request step (identity/set/delay/assert/loop/sub-flow/script).
    StepAdded(&'static str),
    StepDuplicated(usize),
    StepRemoved(usize),
    StepMoved(usize, bool),
    StepNameChanged(usize, String),
    StepEnabledToggled(usize, bool),
    #[allow(dead_code)]
    StepRequestChanged(usize, String),
    StepWhenChanged(usize, String),
    StepOnFailureChanged(usize, Option<nyawit_core::scenario::OnFailure>),
    StepThinkChanged(usize, String),
    StepExtractAdded(usize),
    StepExtractRemoved(usize, usize),
    StepExtractChanged(usize, usize, ExtractField, String),
    StepExtractOptionalToggled(usize, usize, bool),
    /// One-click extract from a JSON leaf inside a Flow step's Response!
    ExtractFromResponse {
        step_index: usize,
        var_name: String,
        json_path: String,
    },
    /// Jump to and open the original saved request in Collections.
    OpenSourceRequest(String),
    /// Copy `{{var}}` to clipboard from a variable chip.
    CopyVarTemplate(String),
    StepAssertAdded(usize),
    /// Add a beginner-friendly 1-click check preset (`ok`, `has_data`, `fast`).
    StepAssertPresetAdded(usize, &'static str),
    StepAssertRemoved(usize, usize),
    StepAssertChanged(usize, usize, AssertField, String),
    StepSetAdded(usize),
    StepSetRemoved(usize, usize),
    StepSetKeyChanged(usize, usize, String),
    StepSetValueChanged(usize, usize, String),
    StepDelayMinChanged(usize, String),
    StepDelayMaxChanged(usize, String),
    StepDelayPreset(usize, u64),
    StepLoopMaxChanged(usize, String),
    StepLoopIntervalChanged(usize, String),
    StepLoopUntilChanged(usize, String),
    StepLoopRequestChanged(usize, String),
    StepSubflowChanged(usize, String),
    StepScriptChanged(usize, String),
    /// Select a step card and open it in the right Step Inspector.
    StepSelected(usize),
    /// Switch tab inside the right Step Inspector.
    InspectorTabSelected(InspectorTab),
    /// Toggle the folded Advanced section inside the Step Inspector.
    InspectorAdvancedToggled,
    /// Run a 1-user, 1-round smoke check before committing to a load run.
    SmokeCheckRequested,
    /// Close the Step Inspector and return to the Run panel.
    InspectorClosed,
    /// Open (`Some(index)`) or close (`None`) a step's inspector.
    #[allow(dead_code)]
    StepDetailToggled(Option<usize>),
    /// Highlight a variable's producer and consumer cards on the canvas.
    HighlightVarToggled(String),
    /// Toggle visibility of one series on the combined chart.
    #[allow(dead_code)]
    ChartSeriesToggled(usize),
    /// Expand or collapse a step's full breakdown in the result table.
    #[allow(dead_code)]
    ResultStepToggled(String),
    RunRequested,
    /// The load confirmation's confirm button: run the load now.
    LoadConfirmed,
    LoadCancelled,
    StopRequested,
    Finished {
        generation: u64,
        result: Result<Box<nyawit_core::scenario::ScenarioReport>, String>,
    },
    /// Dismiss the shown load report.
    ResultDismissed,
    HistoryToggled,
    HistoryFilterToggled,
    HistoryCompareToggled(usize),
    ExportMenuToggled,
    ExportReport(crate::state::scenario::ScenarioReportKind),
    ReportSaved(Result<String, String>),
    MigrateChain,
}
