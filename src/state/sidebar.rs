use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use crate::domain::collection::{Collection, SavedRequest};
use crate::domain::environment::AppEnvironment;
use crate::domain::group::ImportedCollection;
use crate::message::SidebarPanel;
use crate::ui::sidebar::collections::TreeCache;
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

/// The tree row a rename applies to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RenameTarget {
    Collection { id: String },
    Group { id: String },
    Request { id: String, collection_id: String },
    Environment { id: String },
}

impl RenameTarget {
    pub fn id(&self) -> &str {
        match self {
            RenameTarget::Collection { id }
            | RenameTarget::Group { id }
            | RenameTarget::Request { id, .. }
            | RenameTarget::Environment { id } => id,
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
}

impl TreeDrag {
    pub fn pressed(item: String) -> Self {
        Self {
            item,
            active: false,
            target: None,
        }
    }
}

/// A collection or folder, whose deletion takes everything inside with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteTarget {
    Collection(String),
    Folder(String),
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
    /// Tree row whose action menu is open.
    pub context_menu: Option<String>,
    /// Last row pressed and when, for double-click-to-rename.
    pub last_press: Option<(String, Instant)>,
    /// The environment open in the main-area variables editor, if any.
    /// The Environments sidebar is only the list that selects it (Bruno's
    /// split); the editor itself lives in the main area, gated by
    /// [`SidebarState::shows_environment_editor`]. At most one of this and
    /// `coll_editing` is set: the main area holds one editor at a time.
    pub env_editing: Option<String>,
    pub env_edit_rows: Vec<VarRow>,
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
    pub history_cache: RefCell<HistoryCache>,
    pub folder_dialog: Option<FolderDialog>,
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
            context_menu: None,
            last_press: None,
            env_editing: None,
            env_edit_rows: Vec::new(),
            coll_editing: None,
            coll_edit_rows: Vec::new(),
            collapsed: false,
            git_removed_names: HashMap::new(),
            tree_cache: RefCell::default(),
            tree_scroll: 0.0,
            history_cache: RefCell::default(),
            folder_dialog: None,
            confirm_delete: None,
            collection_location: None,
            import_clash: None,
            export_include_secrets: false,
            undo: None,
            deletions: 0,
        }
    }
}
