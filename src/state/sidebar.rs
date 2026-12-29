use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use crate::domain::collection::{Collection, SavedRequest};
use crate::domain::environment::AppEnvironment;
use crate::domain::group::ImportedCollection;
use crate::message::SidebarPanel;
use crate::ui::sidebar::collections::TreeCache;
use crate::ui::sidebar::extensions::{ExtConfirm, ExtTab};
use crate::ui::sidebar::history::HistoryCache;

/// How many history entries the History panel lists, as many as are kept.
pub const HISTORY_LISTED: usize = 100;

/// Widget id of the inline rename field; the update handler focuses it.
pub fn rename_input_id() -> iced::widget::Id {
    iced::widget::Id::new("sidebar-rename")
}

/// Widget id of the "New folder" dialog's name field, focused on open.
pub fn folder_name_input_id() -> iced::widget::Id {
    iced::widget::Id::new("folder-dialog-name")
}

/// Widget id of the Create/Clone Collection dialog's name field,
/// focused on open so typing lands in it at once.
pub fn create_collection_name_input_id() -> iced::widget::Id {
    iced::widget::Id::new("create-collection-name")
}

/// Widget id of the Create Collection dialog's folder-name field,
/// focused when its edit pencil opens it.
pub fn create_collection_folder_input_id() -> iced::widget::Id {
    iced::widget::Id::new("create-collection-folder")
}

/// Widget id of the inline "New collection" name field in the Save
/// request / New folder location picker, focused when it opens.
pub fn new_collection_name_input_id() -> iced::widget::Id {
    iced::widget::Id::new("new-collection-name")
}

/// The tree row a rename applies to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RenameTarget {
    Collection {
        id: String,
    },
    Group {
        id: String,
    },
    Request {
        id: String,
        collection_id: String,
    },
    Environment {
        id: String,
    },
    /// A Bruno app / JS file row, by its `CollectionFile` id.
    File {
        id: String,
    },
}

impl RenameTarget {
    pub fn id(&self) -> &str {
        match self {
            RenameTarget::Collection { id }
            | RenameTarget::Group { id }
            | RenameTarget::Request { id, .. }
            | RenameTarget::Environment { id }
            | RenameTarget::File { id } => id,
        }
    }
}

/// An open rename field. Renames apply per keystroke, so the name it
/// started from is kept for Escape to restore.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Rename {
    pub target: RenameTarget,
    pub original: String,
}

/// Where a dragged row lands relative to the row under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DropPosition {
    /// Sibling of the target, placed just above it.
    Before,
    /// Child of the target (folders and collections only), appended last.
    Inside,
    /// Sibling of the target, placed just below it.
    After,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DropTarget {
    pub id: String,
    pub position: DropPosition,
}

/// One press on a tree row, from button-down to button-up.
///
/// A press stays a click until the pointer travels past the drag threshold,
/// so hand jitter still opens the request. The gesture always ends: on
/// release anywhere, on Escape, or when the window loses focus.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TreeDrag {
    pub item: String,
    /// The pointer moved past the threshold: this is a drag, not a click.
    pub active: bool,
    /// Valid drop slot currently under the pointer.
    pub target: Option<DropTarget>,
    /// Ctrl+Shift was held at the press: a click opens the request in
    /// a new tab (Postman) instead of focusing the open one.
    pub open_in_new_tab: bool,
}

impl TreeDrag {
    pub fn pressed(item: String) -> Self {
        Self {
            item,
            active: false,
            target: None,
            open_in_new_tab: false,
        }
    }
}

/// A collection or folder, whose deletion takes everything inside with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteTarget {
    #[allow(dead_code)] // Bruno's Remove replaced collection Delete in the menu
    Collection(String),
    Folder(String),
    /// A Bruno app / JS file row, by its `CollectionFile` id.
    File(String),
}

/// A deletion waiting for confirmation, with what it takes along.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingDelete {
    pub target: DeleteTarget,
    pub name: String,
    pub requests: usize,
}

impl PendingDelete {
    /// "Delete 'Acme API' and its 24 requests?"
    pub fn question(&self) -> String {
        let name = &self.name;
        match self.requests {
            0 => format!("Delete '{name}'?"),
            1 => format!("Delete '{name}' and its request?"),
            n => format!("Delete '{name}' and its {n} requests?"),
        }
    }
}

/// The last single deletion, restorable until its toast expires.
#[derive(Debug, Clone)]
pub struct Undo {
    /// Which deletion this is, so the timer of an earlier one can't end it.
    pub seq: u64,
    pub item: Deleted,
}

#[derive(Debug, Clone)]
pub enum Deleted {
    /// A request, where it was in its collection, and the tabs it was open
    /// in.
    Request {
        request: Box<SavedRequest>,
        index: usize,
        tabs: Vec<String>,
    },
    Environment {
        env: AppEnvironment,
        index: usize,
    },
}

impl Deleted {
    pub fn name(&self) -> &str {
        match self {
            Self::Request { request, .. } => &request.name,
            Self::Environment { env, .. } => &env.name,
        }
    }
}

/// Why an imported collection can't simply be added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clash {
    /// It is collection `name` already here, with `requests` requests: it
    /// can replace it or come in as a copy.
    Replaces { name: String, requests: usize },
}

/// An imported collection waiting for its clash to be resolved, and the
/// ones imported with it, still to be added after it.
#[derive(Debug, Clone)]
pub struct ImportClash {
    pub collection: ImportedCollection,
    pub clash: Clash,
    pub queued: Vec<ImportedCollection>,
    /// Requests the batch has added so far, and its import warnings, for
    /// the summary once the last collection is in.
    pub imported: usize,
    pub warnings: Vec<String>,
}

/// Bruno's Create Collection dialog (also its Clone Collection dialog,
/// which is the same form prefilled with "<name> copy"): a name, the
/// parent location it is created under, the folder name derived from
/// the name (editable through the pencil), and — behind Options — the
/// file format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateCollectionDialog {
    /// The collection being cloned, when this is Clone Collection.
    pub clone_of: Option<String>,
    pub name: String,
    /// Parent directory the collection folder is created in, as shown.
    pub location: String,
    pub folder_name: String,
    /// The folder name was typed by hand: it no longer follows `name`.
    pub folder_edited: bool,
    /// The pencil was clicked: the folder name is an input, not a label.
    pub folder_editing: bool,
    /// Options ▸ Show Advanced Options: the File Format picker shows.
    pub advanced: bool,
    pub format: nyawit_store::collection_folder::CollectionFileFormat,
    /// "Collection name is required", shown after a Create attempt.
    pub name_error: bool,
    /// Any other refusal (bad location, folder taken by a file, …).
    pub error: Option<String>,
}

impl CreateCollectionDialog {
    /// Bruno's folder-name derivation: the name as typed, with the
    /// characters a folder name cannot hold replaced by `-`.
    pub fn derive_folder_name(name: &str) -> String {
        let cleaned = name
            .chars()
            .map(|c| {
                if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                    || c.is_control()
                {
                    '-'
                } else {
                    c
                }
            })
            .collect::<String>()
            .trim()
            .trim_matches(['.', ' '])
            .to_owned();
        // Avoid Windows reserved device names so collection creation never fails on disk.
        let stem = cleaned
            .split('.')
            .next()
            .unwrap_or(&cleaned)
            .to_ascii_uppercase();
        if matches!(
            stem.as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        ) {
            format!("{cleaned}-col")
        } else {
            cleaned
        }
    }

    /// Why Create would refuse right now, in Bruno's words where it has
    /// them; `None` when the form is good to create.
    pub fn validation(&self) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some("Collection name is required".to_owned());
        }
        if self.location.trim().is_empty() {
            return Some("Location is required".to_owned());
        }
        if self.folder_name.trim().is_empty() {
            return Some("Folder name is required".to_owned());
        }
        if self.folder_name.contains(['/', '\\']) {
            return Some("Folder name cannot contain path separators".to_owned());
        }
        None
    }
}

/// Which of Bruno's small name dialogs is up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewFileKind {
    /// New App: a standalone app file in the collection/folder.
    App,
    /// New JS File (Bruno's "New Script" dialog, `.js` suffix shown).
    Js,
    /// New Folder (Bruno's dialog, not an inline row).
    Folder,
}

/// Bruno's New App / New Script / New Folder name dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewFileDialog {
    pub kind: NewFileKind,
    pub parent_id: String,
    pub parent_is_collection: bool,
    pub name: String,
    pub error: Option<String>,
}

/// One Bruno app / JS file listed in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionFile {
    /// `file:<collection_id>:<relative path>` — unique in the tree.
    pub id: String,
    pub collection_id: String,
    /// The collection or folder row it sits under.
    pub parent_id: String,
    pub parent_is_collection: bool,
    pub name: String,
    /// Path relative to the collection root, `/`-separated.
    pub relative: String,
    pub kind: nyawit_store::collection_folder::CollectionFileKind,
}

impl CollectionFile {
    pub fn make_id(collection_id: &str, relative: &str) -> String {
        format!("file:{collection_id}:{relative}")
    }
}

/// The main-area editor for one app / JS file: Bruno's Code view, with
/// the app's Preview beside it.
#[derive(Debug, Clone)]
pub struct FileEditor {
    pub file_id: String,
    #[allow(dead_code)]
    pub collection_id: String,
    pub name: String,
    pub path: std::path::PathBuf,
    pub kind: nyawit_store::collection_folder::CollectionFileKind,
    /// The editable code: an app's `code`, or the JS file's whole text.
    pub content: String,
    pub editor: iced::widget::text_editor::Content,
    pub original: String,
    /// App only: Preview instead of Code.
    pub preview: bool,
}

impl FileEditor {
    pub fn dirty(&self) -> bool {
        self.content != self.original
    }
}

/// Bruno's Share Collection dialog tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareTab {
    Git,
    Export,
    Embed,
}

/// Bruno's Share ▸ Export choices, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareFormat {
    /// Bruno Collection (ZIP), Bruno's recommended card.
    Zip,
    /// Single File (YAML).
    SingleYaml,
    Postman,
    OpenApi,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareDialog {
    pub collection_id: String,
    pub tab: ShareTab,
    pub format: ShareFormat,
}

/// Bruno's Remove Collection confirmation: closing, not deleting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveCollection {
    pub collection_id: String,
    pub name: String,
    pub path: std::path::PathBuf,
}

/// Bruno's Move into Workspace confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveWorkspace {
    pub collection_id: String,
    pub name: String,
    pub path: std::path::PathBuf,
    pub destination: std::path::PathBuf,
    pub workspace_name: String,
}

/// Bruno's Info dialog for a folder/request/app/JS row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoDialog {
    pub title: String,
    pub lines: Vec<(String, String)>,
}

/// Bruno's Connect to OpenAPI Spec, as a dialog: a spec file or URL
/// whose operations are synced into the collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenApiDialog {
    pub collection_id: String,
    /// `false` = File, `true` = URL (Bruno's tab order is Workspace,
    /// URL, File; a workspace spec list is the one piece not modelled).
    pub by_url: bool,
    pub url: String,
    pub error: Option<String>,
}

/// The collection Settings view's tabs, Bruno's order. Every tab is
/// editable and persisted (see the view and `settings_saved`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Overview,
    Headers,
    Vars,
    Auth,
    Script,
    Tests,
    Presets,
    Proxy,
    ClientCertificates,
    Secrets,
    Protobuf,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 11] = [
        SettingsTab::Overview,
        SettingsTab::Headers,
        SettingsTab::Vars,
        SettingsTab::Auth,
        SettingsTab::Script,
        SettingsTab::Tests,
        SettingsTab::Presets,
        SettingsTab::Proxy,
        SettingsTab::ClientCertificates,
        SettingsTab::Secrets,
        SettingsTab::Protobuf,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsTab::Overview => "Overview",
            SettingsTab::Headers => "Headers",
            SettingsTab::Vars => "Vars",
            SettingsTab::Auth => "Auth",
            SettingsTab::Script => "Script",
            SettingsTab::Tests => "Tests",
            SettingsTab::Presets => "Presets",
            SettingsTab::Proxy => "Proxy",
            SettingsTab::ClientCertificates => "Client Certificates",
            SettingsTab::Secrets => "Secrets",
            SettingsTab::Protobuf => "Protobuf",
        }
    }
}

/// Bruno's collection Settings (its "Collection" tab), as a dialog.
#[derive(Debug, Clone)]
pub struct CollectionSettings {
    pub collection_id: String,
    /// `Some` when the dialog edits a folder (Bruno's folder Docs /
    /// Settings), `None` for the collection itself.
    pub group_id: Option<String>,
    pub tab: SettingsTab,
    /// The documentation draft (collection/folder `docs`).
    pub docs: String,
    pub docs_editor: iced::widget::text_editor::Content,
    pub docs_original: String,
    pub description: String,
    pub tags: Vec<String>,
    pub tag_input: String,
    /// Draft Settings defaults (Headers/Auth/Script/Tests/Presets/
    /// Proxy/Certificates/Protobuf; Vars/Secrets rows below).
    pub defaults: nyawit_core::domain::collection::CollectionDefaults,
    /// Variable rows being edited: (name, value, description).
    pub var_rows: Vec<(String, String, String)>,
    /// Secret variable rows: (name, value). Values persist only in
    /// local app data, never in the collection folder.
    pub secret_rows: Vec<(String, String)>,
    pub pre_editor: iced::widget::text_editor::Content,
    pub test_editor: iced::widget::text_editor::Content,
}

/// Which row list a collection Settings edit touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsRowKind {
    Headers,
    Vars,
    Secrets,
    Assertions,
    ProtoFiles,
    ProtoDirs,
}

/// Where a collection lives on disk, for the Collection Location dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionLocationKind {
    InsideWorkspace,
    ExternalFolder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionLocation {
    pub name: String,
    pub path: std::path::PathBuf,
    pub kind: CollectionLocationKind,
}

/// The Save dialog, for the tab it was opened for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveDialog {
    pub tab_id: String,
    pub name: String,
    /// The picked collection or folder; nothing is guessed.
    pub parent: Option<String>,
    /// The name typed into the inline "New collection" row while it is open.
    pub new_collection: Option<String>,
    /// Opened from the close-tab prompt's Save: the tab this dialog was
    /// opened for closes right after it is saved, as in Bruno.
    pub close_after_save: bool,
}

/// Which of Bruno's example dialogs is up: Save Response as Example,
/// Rename Example, or the Delete Example confirmation. Editing the
/// example itself is the example tab's inline mode, not a dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExampleDialogMode {
    Create,
    Rename,
    Delete,
}

/// Bruno's response-example dialog (see [`ExampleDialogMode`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExampleDialog {
    pub collection_id: String,
    pub request_id: String,
    pub index: Option<usize>,
    pub mode: ExampleDialogMode,
    pub name: String,
    pub description: String,
}

/// The header's "New folder" dialog: a name and where the folder goes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderDialog {
    pub name: String,
    /// The picked collection or folder; nothing is guessed.
    pub parent: Option<String>,
    /// The name typed into the inline "New collection" row while it is open.
    pub new_collection: Option<String>,
}

/// One row of the main-area variables table: a variable, its value and
/// its description. Draft state only — the stored forms are the
/// environment's `variables` + `var_meta` and the collection's
/// `variables` + `variable_descriptions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VarRow {
    pub id: String,
    pub key: String,
    pub value: String,
    pub description: String,
}

impl VarRow {
    /// A blank row with a fresh id.
    pub fn new_empty() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            key: String::new(),
            value: String::new(),
            description: String::new(),
        }
    }
}

/// Filter applied to the Environment Compare table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnvCompareFilter {
    #[default]
    All,
    Changed,
    OnlyLeft,
    OnlyRight,
}

/// One contributed extension view docked outside the main area.
/// The host owns the chrome; `tree` is the guest's declarative
/// body, `None` while the first `render-view` is in flight.
#[derive(Debug, Clone)]
pub struct OpenExtensionPanel {
    pub extension_id: String,
    pub view_id: String,
    pub title: String,
    pub placement: nyawit_extensions::ViewPlacement,
    pub tree: Option<nyawit_extensions::UiTree>,
}

/// A contributed extension view opened as a tab in the main workspace area
/// (`ViewPlacement::Tab`). Multiple tabs may stay open simultaneously.
#[derive(Debug, Clone)]
pub struct OpenExtensionTab {
    pub extension_id: String,
    pub view_id: String,
    pub title: String,
    pub tree: Option<nyawit_extensions::UiTree>,
}

/// A contributed extension view hosted in its own real OS window
/// (`ViewPlacement::Window`, gated by `Permission::UiWindow`).
#[derive(Debug, Clone)]
pub struct OpenExtensionWindow {
    pub window_id: iced::window::Id,
    pub extension_id: String,
    pub view_id: String,
    pub title: String,
    pub tree: Option<nyawit_extensions::UiTree>,
}

impl SidebarState {
    pub fn active_extension_workspace_tab(&self) -> Option<&OpenExtensionTab> {
        let idx = self.active_extension_tab?;
        self.extension_workspace_tabs.get(idx)
    }

    pub fn open_extension_workspace_tab(
        &mut self,
        extension_id: String,
        view_id: String,
        title: String,
    ) {
        if let Some(pos) = self
            .extension_workspace_tabs
            .iter()
            .position(|tab| tab.extension_id == extension_id && tab.view_id == view_id)
        {
            self.extension_workspace_tabs[pos].title = title;
            self.active_extension_tab = Some(pos);
        } else {
            self.extension_workspace_tabs.push(OpenExtensionTab {
                extension_id,
                view_id,
                title,
                tree: None,
            });
            self.active_extension_tab = Some(self.extension_workspace_tabs.len() - 1);
        }
    }

    pub fn close_extension_workspace_tab(&mut self, extension_id: &str, view_id: &str) {
        if let Some(pos) = self
            .extension_workspace_tabs
            .iter()
            .position(|tab| tab.extension_id == extension_id && tab.view_id == view_id)
        {
            self.extension_workspace_tabs.remove(pos);
            self.active_extension_tab = if self.extension_workspace_tabs.is_empty() {
                None
            } else {
                let current = self.active_extension_tab.unwrap_or(0);
                Some(current.min(self.extension_workspace_tabs.len() - 1))
            };
        }
    }

    pub fn close_all_extension_workspace_tabs_for(&mut self, extension_id: &str) {
        self.extension_workspace_tabs
            .retain(|tab| tab.extension_id != extension_id);
        self.active_extension_tab = if self.extension_workspace_tabs.is_empty() {
            None
        } else {
            Some(
                self.active_extension_tab
                    .unwrap_or(0)
                    .min(self.extension_workspace_tabs.len() - 1),
            )
        };
    }
}

#[derive(Debug, Clone)]
pub struct SidebarState {
    pub panel: SidebarPanel,
    pub expanded: HashSet<String>,
    /// Requests whose saved examples show in the tree. Examples are
    /// collapsed by default, as Bruno lists them behind the request's
    /// chevron, so only the expanded ones are recorded, by request id.
    pub expanded_examples: HashSet<String>,
    pub renaming: Option<Rename>,
    pub drag: Option<TreeDrag>,
    /// Last request row clicked and when, for Postman's
    /// double-click-opens-a-new-tab. Never used for rename.
    pub last_click: Option<(String, Instant)>,
    /// Tree row whose action menu is open.
    pub context_menu: Option<String>,
    /// The environment open in the main-area variables editor, if any.
    /// The Environments sidebar is only the list that selects it (Bruno's
    /// split); the editor itself lives in the main area, gated by
    /// [`SidebarState::shows_environment_editor`]. At most one of this and
    /// `coll_editing` is set: the main area holds one editor at a time.
    pub env_editing: Option<String>,
    pub env_edit_rows: Vec<VarRow>,
    /// The environment the open one is compared against in the main
    /// area, if any. Cleared when the editor closes or the compared
    /// environment goes away.
    pub env_compare: Option<String>,
    /// Active filter chip in the Environment Compare page.
    pub env_compare_filter: EnvCompareFilter,
    /// Open "Compare environment" picker dialog: `(source_env_id, query)`.
    pub env_compare_picker: Option<(String, String)>,
    /// The History panel's search text (method, URL or status).
    pub history_query: String,
    /// The Extensions panel's search text.
    pub extension_query: String,
    /// The extension whose detail fills the main area, if any.
    pub extension_selected: Option<String>,
    /// Which Extensions section is showing.
    pub extension_tab: ExtTab,
    /// Version chosen for install, as (extension id, version);
    /// `None` means the latest.
    pub extension_version_choice: Option<(String, nyawit_extensions::Version)>,
    /// Install/update/uninstall/store-removal awaiting confirmation.
    pub extension_confirm: Option<ExtConfirm>,
    /// Add Store form drafts and its validation error.
    pub extension_store_name: String,
    pub extension_store_url: String,
    pub extension_store_pinned_key: String,
    pub extension_store_error: Option<String>,
    /// Selected release channel in Marketplace detail (`Stable` by default).
    pub extension_channel: nyawit_extensions::ReleaseChannel,
    /// Cached `[[settings]]` schema for installed extensions, loaded on select
    /// so `view()` never hits the disk per frame.
    pub extension_settings_schema:
        std::collections::BTreeMap<String, Vec<nyawit_extensions::ContributedSetting>>,
    /// Cached `[[views]]` schema for installed extensions, loaded on select
    /// so `view()` never hits the disk per frame.
    pub extension_views_schema:
        std::collections::BTreeMap<String, Vec<nyawit_extensions::ContributedView>>,
    /// Cached `[[settings_pages]]` schema for installed extensions.
    pub extension_settings_pages_schema:
        std::collections::BTreeMap<String, Vec<nyawit_extensions::ContributedSettingsPage>>,
    /// Cached `[activation]` events declared by installed extensions.
    pub extension_activation_events: std::collections::BTreeMap<String, Vec<String>>,
    /// Stale-op guard, loading flags, and error state for async extension UI views.
    pub extension_ops: crate::state::extensions::ExtensionOpTracker,
    /// Currently expanded inline Settings extension view (`ViewPlacement::Settings`).
    pub extension_settings_view: Option<OpenExtensionTab>,
    /// Cached parsed `README.md` blocks for installed extensions, loaded once
    /// on select so `view()` never hits the disk per frame.
    pub extension_readmes:
        std::collections::BTreeMap<String, Vec<crate::ui::sidebar::extensions::MdBlock>>,
    /// Active dev extension folders watched for live hot-reload polling.
    pub extension_dev_watchers: Vec<(String, nyawit_extensions::DevWatcher)>,
    /// Live draft text for interactive extension UI `input` nodes:
    /// `(extension_id, view_id, action_id) -> draft`.
    pub extension_ui_inputs: std::collections::BTreeMap<(String, String, String), String>,
    /// Dev/local extension folder path draft (Installed tab).
    pub extension_local_path: String,
    /// One-line result of the last Extensions action.
    pub extension_notice: Option<String>,
    /// Live declarative UI panel rendered by an active `ui` extension:
    /// `(extension_id, view_id, tree)`.
    pub extension_ui_panel: Option<(String, String, nyawit_extensions::UiTree)>,
    /// Contributed `ui` extension views opened as tabs in the main workspace area.
    pub extension_workspace_tabs: Vec<OpenExtensionTab>,
    /// Index of the active tab in `extension_workspace_tabs`, when non-empty.
    pub active_extension_tab: Option<usize>,
    /// Every contributed view currently docked outside the main
    /// area (`sidebar` right dock, `panel` bottom dock, `dialog`
    /// modal), in open order. Several may be open at once; the
    /// `tab` placement uses `extension_workspace_tabs`.
    pub extension_panels: Vec<OpenExtensionPanel>,
    /// Secondary OS windows currently hosting `ViewPlacement::Window`
    /// extension screens (managed via `iced::daemon` multi-window).
    pub extension_windows: Vec<OpenExtensionWindow>,
    /// The primary application window id (populated by `boot_daemon`).
    pub main_window_id: Option<iced::window::Id>,
    /// Live declarative `component` overrides keyed by approved slot name
    /// (`sidebar.footer`, `request.banner`, `response.header`, `status.badge`).
    pub extension_component_slots:
        std::collections::BTreeMap<String, (String, nyawit_extensions::UiTree)>,
    /// The collection whose variables editor is open in the main area,
    /// if any, and its draft rows (mirrors the env editor above).
    pub coll_editing: Option<String>,
    pub coll_edit_rows: Vec<VarRow>,
    pub collapsed: bool,
    /// Collection names for files a pending commit deletes, from the last commit.
    pub git_removed_names: HashMap<String, String>,
    /// Derived rows of the collections tree. Behind a `RefCell` because the
    /// view refreshes it when the workspace fingerprint changes, wherever
    /// the change came from.
    pub tree_cache: RefCell<TreeCache>,
    /// How far the collections tree is scrolled; it builds only the rows
    /// near there.
    pub tree_scroll: f32,
    /// How far the history sidebar list is scrolled.
    pub history_scroll: f32,
    /// How far the Git sidebar panel is scrolled.
    pub git_scroll: f32,
    /// How far the Extensions Installed list is scrolled.
    pub ext_installed_scroll: f32,
    /// How far the Extensions Marketplace list is scrolled.
    pub ext_marketplace_scroll: f32,
    /// How far the environments sidebar list is scrolled (for virtualization).
    pub env_scroll: f32,
    /// Scroll offset of the main-area environment variable table.
    pub env_editor_scroll: f32,
    /// Scroll offset of the Compare Environment table.
    pub env_compare_scroll: f32,
    pub history_cache: RefCell<HistoryCache>,
    pub folder_dialog: Option<FolderDialog>,
    pub create_collection: Option<CreateCollectionDialog>,
    pub new_file: Option<NewFileDialog>,
    pub share_collection: Option<ShareDialog>,
    pub remove_collection: Option<RemoveCollection>,
    pub move_workspace: Option<MoveWorkspace>,
    pub info_dialog: Option<InfoDialog>,
    pub openapi_dialog: Option<OpenApiDialog>,
    pub collection_settings: Option<CollectionSettings>,
    /// App / JS files found in the open collection folders.
    pub collection_files: Vec<CollectionFile>,
    pub file_editor: Option<FileEditor>,
    pub confirm_delete: Option<PendingDelete>,
    pub collection_location: Option<CollectionLocation>,
    pub import_clash: Option<ImportClash>,
    /// The Export dialog's "Include secrets", off each time it opens.
    pub export_include_secrets: bool,
    pub undo: Option<Undo>,
    /// Counts deletions, numbering each [`Undo`].
    pub deletions: u64,
}

impl SidebarState {
    /// Whether the main area shows the variables editor (or, with no
    /// environments at all, its create prompt) instead of the request
    /// view: the Environments panel is open and an environment or the
    /// collection variables are selected in its list. Switching rail
    /// panel or collapsing the sidebar returns the main area to the
    /// request view while keeping the selection for the way back;
    /// switching request tab clears the selection instead (see
    /// `app::update`), so the list stays but the request shows.
    pub fn shows_environment_editor(&self, no_environments: bool) -> bool {
        self.panel == SidebarPanel::Environments
            && !self.collapsed
            && (self.env_editing.is_some() || self.coll_editing.is_some() || no_environments)
    }

    /// Closes the main-area variables editor, whichever kind is open.
    pub fn close_environment_editor(&mut self) {
        self.env_editing = None;
        self.env_edit_rows.clear();
        self.env_compare = None;
        self.env_compare_filter = EnvCompareFilter::All;
        self.env_compare_picker = None;
        self.coll_editing = None;
        self.coll_edit_rows.clear();
    }

    /// Brings the open environment's rows up to date with its stored
    /// variables, which a script's `set_env` may have changed: each key's
    /// first row takes the stored value, keys gone from the environment
    /// lose their rows, and new keys get one. Blank rows and later
    /// duplicates stay as typed.
    pub fn sync_env_rows(&mut self, environments: &[AppEnvironment]) {
        let Some(env) = self
            .env_editing
            .as_ref()
            .and_then(|id| environments.iter().find(|e| &e.id == id))
        else {
            return;
        };
        let mut seen = HashSet::new();
        self.env_edit_rows.retain_mut(|row| {
            let key = row.key.trim();
            if key.is_empty() || !seen.insert(key.to_owned()) {
                return true;
            }
            let stored = env.variables.get(key);
            if let Some(stored) = stored {
                row.value.clone_from(stored);
                row.description = env
                    .var_meta
                    .get(key)
                    .and_then(|meta| meta.description.clone())
                    .unwrap_or_default();
            }
            stored.is_some()
        });
        let added = variable_rows(
            env.variables
                .iter()
                .filter(|(key, _)| !seen.contains(key.as_str())),
            |key| {
                env.var_meta
                    .get(key)
                    .and_then(|meta| meta.description.clone())
            },
        );
        self.env_edit_rows.extend(added);
    }

    /// [`Self::sync_env_rows`] for the open collection-variables editor:
    /// first rows take the collection's stored values, keys gone from the
    /// collection lose their rows, and new keys get one.
    pub fn sync_coll_rows(&mut self, collections: &[Collection]) {
        let Some(collection) = self
            .coll_editing
            .as_ref()
            .and_then(|id| collections.iter().find(|c| &c.id == id))
        else {
            return;
        };
        let mut seen = HashSet::new();
        self.coll_edit_rows.retain_mut(|row| {
            let key = row.key.trim();
            if key.is_empty() || !seen.insert(key.to_owned()) {
                return true;
            }
            let stored = collection.variables.get(key);
            if let Some(stored) = stored {
                row.value.clone_from(stored);
                row.description = collection
                    .variable_descriptions
                    .get(key)
                    .cloned()
                    .unwrap_or_default();
            }
            stored.is_some()
        });
        let added = variable_rows(
            collection
                .variables
                .iter()
                .filter(|(key, _)| !seen.contains(key.as_str())),
            |key| collection.variable_descriptions.get(key).cloned(),
        );
        self.coll_edit_rows.extend(added);
    }
}

/// The collection the variables editor targets: the active tab's saved
/// collection (`saved_collection`), else the first collection.
pub fn variables_editor_collection<'a>(
    collections: &'a [Collection],
    saved_collection: Option<&str>,
) -> Option<&'a Collection> {
    collections
        .iter()
        .find(|c| Some(c.id.as_str()) == saved_collection)
        .or_else(|| collections.first())
}

/// Editor rows for `variables`, sorted by name, each carrying the
/// description `description` finds for its key.
pub fn variable_rows<'a>(
    variables: impl Iterator<Item = (&'a String, &'a String)>,
    description: impl Fn(&str) -> Option<String>,
) -> Vec<VarRow> {
    let mut rows: Vec<VarRow> = variables
        .map(|(key, value)| VarRow {
            key: key.clone(),
            value: value.clone(),
            description: description(key).unwrap_or_default(),
            ..VarRow::new_empty()
        })
        .collect();
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    rows
}

/// Whether row `index` repeats the key of an earlier row, which wins.
pub fn shadowed(rows: &[VarRow], index: usize) -> bool {
    let key = rows[index].key.trim();
    !key.is_empty() && rows[..index].iter().any(|r| r.key.trim() == key)
}

impl Default for SidebarState {
    fn default() -> Self {
        Self {
            panel: SidebarPanel::Collections,
            expanded: HashSet::new(),
            expanded_examples: HashSet::new(),
            renaming: None,
            drag: None,
            last_click: None,
            context_menu: None,
            env_editing: None,
            env_edit_rows: Vec::new(),
            env_compare: None,
            env_compare_filter: EnvCompareFilter::All,
            env_compare_picker: None,
            history_query: String::new(),
            extension_query: String::new(),
            extension_selected: None,
            extension_tab: ExtTab::default(),
            extension_version_choice: None,
            extension_confirm: None,
            extension_store_name: String::new(),
            extension_store_url: String::new(),
            extension_store_pinned_key: String::new(),
            extension_store_error: None,
            extension_channel: nyawit_extensions::ReleaseChannel::Stable,
            extension_settings_schema: std::collections::BTreeMap::new(),
            extension_views_schema: std::collections::BTreeMap::new(),
            extension_settings_pages_schema: std::collections::BTreeMap::new(),
            extension_activation_events: std::collections::BTreeMap::new(),
            extension_ops: crate::state::extensions::ExtensionOpTracker::default(),
            extension_settings_view: None,
            extension_readmes: std::collections::BTreeMap::new(),
            extension_dev_watchers: Vec::new(),
            extension_ui_inputs: std::collections::BTreeMap::new(),
            extension_local_path: String::new(),
            extension_notice: None,
            extension_ui_panel: None,
            extension_workspace_tabs: Vec::new(),
            active_extension_tab: None,
            extension_panels: Vec::new(),
            extension_windows: Vec::new(),
            main_window_id: None,
            extension_component_slots: std::collections::BTreeMap::new(),
            coll_editing: None,
            coll_edit_rows: Vec::new(),
            collapsed: false,
            git_removed_names: HashMap::new(),
            tree_cache: RefCell::default(),
            tree_scroll: 0.0,
            history_scroll: 0.0,
            git_scroll: 0.0,
            ext_installed_scroll: 0.0,
            ext_marketplace_scroll: 0.0,
            env_scroll: 0.0,
            env_editor_scroll: 0.0,
            env_compare_scroll: 0.0,
            history_cache: RefCell::default(),
            folder_dialog: None,
            create_collection: None,
            new_file: None,
            share_collection: None,
            remove_collection: None,
            move_workspace: None,
            info_dialog: None,
            openapi_dialog: None,
            collection_settings: None,
            collection_files: Vec::new(),
            file_editor: None,
            confirm_delete: None,
            collection_location: None,
            import_clash: None,
            export_include_secrets: false,
            undo: None,
            deletions: 0,
        }
    }
}
