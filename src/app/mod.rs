use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use iced::{Element, Size};

use crate::{
    domain::{
        collection::{Collection, SavedRequest},
        environment::AppEnvironment,
        history::HistorySummary,
    },
    message::Message,
    state::{sidebar::SidebarState, tabs::TabManager},
};

mod boot;
pub(crate) mod lazy;
pub(crate) mod modal;
pub(crate) mod request_ops;
mod scripting;
mod session;
mod store;
mod subscription;
pub(crate) mod tree;
pub(crate) mod update;
pub(crate) mod win32_dpi;

pub(crate) use boot::data_dir;

/// Bruno's Generate Code dialog: the picked target and the snippet
/// generated for its source, regenerated on every picker change.
#[derive(Debug, Clone)]
pub struct CodegenDialog {
    /// "Generate Code" for a request, "Generate Code - Example" for
    /// an example, as Bruno titles them.
    pub title: String,
    pub source: CodegenSource,
    pub target: nyawit_formats::codegen::CodeTarget,
    /// When set, generates via an installed `codegen` WASM extension id instead
    /// of the built-in `target`.
    pub extension_id: Option<String>,
    pub command: String,
}

/// What a Generate Code dialog generates from.
#[derive(Debug, Clone)]
pub enum CodegenSource {
    /// The active tab (a request, or an example tab's request).
    ActiveTab,
    /// One saved example, from its sidebar menu.
    Example {
        collection_id: String,
        request_id: String,
        index: usize,
    },
}

/// Transient state of the main window's chrome. Never persisted.
#[derive(Debug, Default)]
pub struct Chrome {
    pub open_menu: Option<crate::message::MenuId>,
    pub maximized: bool,
    /// The window's logical size, once known.
    pub window: Option<iced::Size>,
    /// The tab strip's horizontal scroll, for its edge fades.
    pub strip: StripScroll,
    /// Generate Code keeps `{{variables}}` instead of filling them in
    /// (Bruno's Interpolate Variables, inverted).
    pub curl_keep_variables: bool,
    /// The Generate Code target last picked, as Bruno remembers it.
    pub codegen_target: Option<nyawit_formats::codegen::CodeTarget>,
    /// Why the last update check failed, for a quiet note in Settings.
    #[cfg(feature = "self-update")]
    pub update_check_error: Option<String>,
    /// The open `{{variable}}` hover popover, if any.
    pub variable_hover: Option<crate::message::VariableHover>,
}

/// Where the tab strip is scrolled to, as last reported by the strip.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StripScroll {
    pub offset: f32,
    pub viewport: f32,
    pub content: f32,
}

/// Window and layout preferences kept in the session.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WindowPrefs {
    /// Native decorations instead of the custom title row.
    pub system_title_bar: bool,
    /// Request pane width side by side, in px.
    pub request_width: Option<f32>,
    /// Request pane height when stacked, in px.
    pub request_height: Option<f32>,
    /// GraphQL Query pane height in px, once dragged; absent = default share.
    pub graphql_query_height: Option<f32>,
    /// Request pane folded fully away (divider collapse / drag to edge).
    pub request_collapsed: bool,
    /// Response pane folded fully away.
    pub response_collapsed: bool,
}

impl WindowPrefs {
    /// A fresh install: the default geometry, set explicitly so every saved
    /// session carries the sizes and a missing one means a legacy session.
    pub fn fresh() -> Self {
        WindowPrefs {
            system_title_bar: false,
            request_width: Some(crate::ui::theme::REQUEST_PANE.width),
            request_height: Some(crate::ui::theme::REQUEST_PANE.height),
            graphql_query_height: None,
            request_collapsed: false,
            response_collapsed: false,
        }
    }
}

/// Request timeouts below this are taken as a mistake.
const MIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

pub struct AppState {
    pub tabs: TabManager,
    pub chrome: Chrome,
    pub window_prefs: WindowPrefs,
    pub sidebar: SidebarState,
    pub productivity: crate::state::productivity::ProductivityState,
    pub collections: Vec<Collection>,
    /// Folder nodes under collections — `Collection → Backend → Resource`
    /// (issue #53). Flat list; tree shape comes from each group's parent.
    pub groups: Vec<crate::domain::group::Group>,
    pub requests: HashMap<String, Vec<SavedRequest>>,
    /// Which folder contents are still only metadata (lazy loading):
    /// unopened folders and unclicked requests, plus the background
    /// search index. See `lazy`.
    pub lazy: lazy::LazyCollections,
    pub history: Vec<HistorySummary>,
    pub environments: Vec<AppEnvironment>,
    pub http_client: OnceCell<reqwest::Client>,
    /// The storage thread; `None` when the database couldn't be opened.
    /// Every workspace and which is active; the registry file lives in
    /// `data_dir`, each workspace's database in its own directory.
    pub workspaces: nyawit_store::WorkspaceRegistry,
    /// Bruno-style collection folders opened alongside the workspace:
    /// each is a folder anywhere on disk holding one collection in
    /// `OpenCollection` format (see `nyawit_store::collection_folder`).
    /// Their collections are merged into `collections`/`groups`/
    /// `requests` at load and written back to their own folders on save.
    pub collection_folders: nyawit_store::CollectionFolderRegistry,
    /// Which collection lives in which folder, by collection id — the
    /// collections from `collection_folders`, as opposed to the ones the
    /// active workspace folder holds natively.
    pub folder_collections: std::collections::HashMap<String, PathBuf>,
    /// Which environment lives in which collection folder, by
    /// environment id. Folder environments are merged into
    /// `environments` at load and written back to their folder's
    /// `environments/` on save — never into the workspace files.
    pub folder_environments: std::collections::HashMap<String, PathBuf>,
    /// The workspace `.env` file's entries, injected as `process.env.*`
    /// variables at resolve time (Bruno's process-environment variables).
    pub process_env: std::collections::HashMap<String, String>,
    /// The active workspace's directory, where `store`'s database lives.
    /// `data_dir` stays the base: registry, git repositories and log.
    pub workspace_dir: PathBuf,
    /// The open workspace dialog (create, rename or delete), if any.
    pub workspace_dialog: Option<crate::state::workspaces::WorkspaceDialog>,
    /// The `.bru` migration state carrier (always shown as a modal
    /// dialog; a running migration may be minimized to the status bar).
    pub bru_migration_dialog: Option<crate::state::workspaces::BruMigrationDialog>,
    /// Per-project legacy `.bru` migration status (`NotAsked`, `Dismissed`,
    /// `Migrating`, `Done`, `Failed`), keyed by folder path.
    pub bru_migration_states:
        std::collections::BTreeMap<PathBuf, crate::state::workspaces::BruMigrationStatus>,
    /// True when the user explicitly opened the full `.bru` migration detail
    /// dialog from a collection's badge or `…` menu.
    pub bru_migration_detail_open: bool,
    /// Cancellation flag for the currently running background `.bru` migration.
    pub bru_migration_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// The active workspace was not opened at startup because it
    /// holds `.bru` folders the user refused to migrate: the window
    /// holds no store, and only workspace management (switch, create,
    /// open another folder) is available until one opens.
    pub workspace_not_opened: bool,
    /// Environments a startup `.bru` migration read, secret values
    /// included, waiting for the boot load to land so their values
    /// can be restored into local app data.
    pub pending_bru_environments: Vec<crate::domain::environment::AppEnvironment>,
    pub store: Option<store::Store>,
    /// Keeps other Nyawit API processes from writing `data_dir` while this one
    /// runs.
    pub _data_lock: Option<crate::services::storage::DataDirLock>,
    pub data_dir: PathBuf,
    pub status_message: Option<String>,
    /// Explicit tone for `status_message`, recorded with the exact text
    /// it belongs to (see `state::toast`). Direct assignments to
    /// `status_message` simply stop matching and fall back to the
    /// status bar's wording inference.
    pub status_tone: Option<(crate::state::toast::ToastTone, String)>,
    /// Contributed-extension right dock width / bottom dock height in
    /// px, dragged like the sidebar and remembered between sessions.
    pub ext_dock_sidebar_width: f32,
    pub ext_dock_panel_height: f32,
    /// Either extension dock folded to its slim reopen bar.
    pub ext_dock_sidebar_collapsed: bool,
    pub ext_dock_panel_collapsed: bool,
    /// Remembered Flows right inspector width and Load Test left config width/collapse.
    pub flows_panel_width: f32,
    pub load_panel_width: f32,
    pub load_panel_collapsed: bool,
    /// Settings → General: icon micro-motion off (also honoured from
    /// `NYAWIT_REDUCED_MOTION=1` at boot).
    pub reduced_motion: bool,
    /// Recent notifications for the bottom-right notifications
    /// panel, newest last. Status toasts and update events land
    /// Announcements & releases fetched from GitHub.
    pub notifications: Vec<Notification>,
    /// Notification IDs dismissed via Clear (persisted so cleared items never reappear).
    pub dismissed_notifications: HashSet<String>,
    /// True once the GitHub notifications feed has completed at least one fetch.
    pub notifications_fetched: bool,
    /// True while fetching the GitHub notifications feed.
    pub notifications_loading: bool,
    /// Last error from fetching the GitHub notifications feed, if any.
    pub notifications_error: Option<String>,
    /// The bottom-right version panel (detail & updates) is open.
    pub version_panel_open: bool,
    /// The bottom-right notifications panel is open. Separate from
    /// the version panel; opening one closes the other.
    pub notifications_panel_open: bool,
    /// Why the database couldn't be opened. The app then runs on memory
    /// alone, and the status bar says so for as long as it runs.
    pub storage_error: Option<String>,
    /// The modified tab waiting on the discard confirmation, by id.
    pub close_confirm_tab: Option<String>,
    /// Tabs whose last save failed (the queued store write reported
    /// back an error): their in-memory request already holds the
    /// edit, so comparing tab against bucket would call them clean
    /// while disk still holds the old request. They stay dirty —
    /// and quit keeps asking — until a save lands.
    pub save_failed_tabs: HashSet<String>,
    /// Dirty tabs still waiting on their close prompt after a batch
    /// close (Close Others / All / …): the prompt walks this queue
    /// one tab at a time, so no edit is ever dropped silently.
    pub close_confirm_queue: Vec<String>,
    /// Postman's "always open request in new tab" (Settings →
    /// General): a sidebar click opens a second tab instead of
    /// focusing the open one. Off = Bruno's focus behaviour.
    pub always_open_new_tab: bool,
    pub collab_dialog: Option<crate::state::workspaces::CollabDialog>,
    pub git_restore_confirm: Option<String>,
    pub spinner_frame: u32,
    /// The persistent cookie jar every client shares; Settings →
    /// Cookies edits this same jar.
    pub cookie_jar: crate::services::http::SharedCookieJar,
    /// The add-cookie row being typed in Settings → Cookies.
    pub cookie_draft: [String; 4],
    /// The global search & replace dialog, while open.
    pub global_search: Option<GlobalSearchState>,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    pub palette_results: crate::ui::command_palette::Results,
    /// Corpus built once when the palette opens and reused per keystroke;
    /// dropped on close. While the palette is open it is modal, so the
    /// collections/tabs/history it snapshots cannot change under it.
    pub palette_corpus: Option<crate::ui::command_palette::search::OwnedCorpus>,
    /// The open Settings page; `None` when Settings is closed.
    pub settings_page: Option<crate::ui::settings::Page>,
    /// Draft allowed-hosts text per MCP collection handle, while typing.
    pub mcp_hosts_drafts: std::collections::HashMap<String, String>,
    /// This window's MCP server URL, once it is listening.
    pub mcp_server_url: Option<String>,
    /// Last agent seen through the MCP server (name, last tool).
    pub mcp_agent: Option<(String, String)>,
    /// Extensions panel: the user's on/off choice per built-in
    /// extension id. Only overrides of the catalog defaults are kept
    /// (see `ui::sidebar::extensions`), and they persist in the
    /// session like the other settings.
    pub extension_enabled: std::collections::BTreeMap<String, bool>,
    /// Extensions panel: the permission spellings approved for
    /// each switched-on extension, bound to the manifest set at
    /// approval time (see `ui::sidebar::extensions::grant_matches`).
    pub extension_grants: std::collections::BTreeMap<String, Vec<String>>,
    /// Extensions panel state: the `nyawit-extensions` core
    /// registries — stores, catalog cache and installed records
    /// (see `ui::sidebar::extensions`; registry fetch is not
    /// connected yet, so this persists in the session).
    pub extension_ui: crate::ui::sidebar::extensions::ExtUiState,
    pub export_dialog_collection: Option<String>,
    /// The open runner dialog (collection or flow run), if any. Its
    /// rendering rides `export_dialog_collection`'s modal slot, but the
    /// run state itself lives here.
    pub runner_dialog: Option<crate::services::runner::RunnerDialogState>,
    /// The open scenario tester tab, if any: a full tab in the main
    /// area, never a modal.
    pub scenario_dialog: Option<crate::state::scenario::ScenarioDialogState>,
    pub save_dialog: Option<crate::state::sidebar::SaveDialog>,
    pub example_dialog: Option<crate::state::sidebar::ExampleDialog>,
    pub git_log: Vec<crate::services::vcs::CommitInfo>,
    pub git_status: Option<crate::services::vcs::RepoStatus>,
    /// The active repo's branch for the status bar. Read from HEAD at boot
    /// and on every repo switch, so it shows before the full status loads.
    pub git_branch: Option<String>,
    pub git_branches: Vec<crate::services::vcs::BranchInfo>,
    pub git_commit_message: String,
    pub git_remote_input: String,
    pub git_new_branch: String,
    /// The one changed file whose diff is open in the Git panel.
    pub git_diff: Option<crate::state::git::GitFileDiff>,
    pub git: crate::state::git::GitPanel,
    pub git_repos: Vec<crate::services::repos::GitRepo>,
    pub git_active_repo: String,
    pub git_repo_summaries: Vec<crate::message::RepoSummary>,
    pub git_clone_url: String,
    /// Bruno's Generate Code dialog, when open.
    pub codegen_dialog: Option<CodegenDialog>,
    /// The developer-tools dialog (JWT/Base64/timestamp/UUID/OpenAPI/
    /// GraphQL explorer), when open.
    pub tools_dialog: Option<crate::state::tools::ToolsDialog>,
    /// Import-command dialog: clipboard/file import that bypasses text
    /// widgets entirely (pasting megabytes into an input freezes iced's
    /// per-grapheme shaping for minutes — see `URL_GUARD_LEN`).
    pub import_dialog_open: bool,
    /// A background command parse is running (see `ImportCommandParsed`).
    pub importing: bool,
    pub url_import: crate::state::source::UrlImport,
    /// The Refresh dialog of a collection imported from a URL.
    pub refresh: Option<crate::state::source::SourceRefresh>,
    pub git_user_name: String,
    pub git_user_email: String,
    /// Settings → Network: PAC script URL fetched before each send to pick
    /// a proxy per request (`None` = PAC off, environment proxies alone).
    /// Persisted in the session; `pac_url_input` is the field's verbatim
    /// text, like `default_timeout_text`.
    pub pac_url: Option<String>,
    pub pac_url_input: String,
    pub git_history_search: String,
    pub theme_idx: usize,
    /// Split ratio: request panel `FillPortion` (1-99). Response = 100 - `panel_split`.
    pub panel_split: u16,
    /// Sidebar content width in px (issue #53: the sidebar used to be a fixed
    /// 264px and could not be adjusted). Excludes the 48px icon rail.
    pub sidebar_width: f32,
    /// Layout direction: false = top/bottom, true = left/right.
    pub horizontal_layout: bool,
    /// UI zoom multiplier (0.5 – 2.0), applied on top of the monitor's native DPI by iced.
    pub ui_scale: f64,
    /// Auto-update progress for the banner + settings panel. Absent when the
    /// `self-update` feature is compiled out (package-manager builds).
    #[cfg(feature = "self-update")]
    pub update: UpdateState,
    /// Check GitHub releases automatically on launch (issue #57). Off means
    /// zero boot-time network: the manual Check button still works. Absent
    /// without the `self-update` feature.
    #[cfg(feature = "self-update")]
    pub auto_check_updates: bool,
    /// Default request timeout in ms, applied to every request (used to be
    /// configurable per-tab; moved to a single global setting).
    pub default_timeout_ms: u64,
    /// Raw text of the timeout input in the Settings panel.
    pub default_timeout_text: String,

    pub global_pre_request_editor: iced::widget::text_editor::Content,
    /// Runs before every request's own test script. See
    /// `global_pre_request_editor` for why this is a plain `text_editor`.
    pub global_test_editor: iced::widget::text_editor::Content,
    /// TLS/connection overrides for endpoints a default client can't reach
    /// (self-signed certs, HTTP/2-hostile servers, TLS-version pinning).
    /// See `services::http::TlsOptions` and issue #40.
    pub tls_options: crate::services::http::TlsOptions,
    /// Shortcut chords changed from the stock ones, by action id; an empty
    /// chord disables its action. Persisted in the session.
    pub keybindings: std::collections::BTreeMap<String, String>,
    /// Half-typed chord text per action id (Settings → Shortcuts). Not
    /// persisted: the binding in force only changes once the text parses.
    pub keybinding_drafts: std::collections::BTreeMap<String, String>,
    /// Why the last chord text did not parse, shown under the list.
    pub keybinding_error: Option<String>,
    /// Action id currently capturing the next key press in
    /// Settings → Shortcuts, if any. Not persisted.
    pub keybinding_capture: Option<String>,

    /// The session has changes a manual save (Ctrl+Shift+S / palette)
    /// — or the exit flush — still owes a write for, workspace and
    /// request files included. The periodic session autosave does not
    /// clear it: it writes the snapshot alone, never those files.
    pub session_dirty: bool,
    /// Edits are waiting for the periodic session-snapshot autosave
    /// (`AppMsg::SessionAutosaveTick`). Set together with
    /// `session_dirty`, cleared by the autosave (or a manual save), so
    /// the tick serializes the tabs once per batch of edits instead of
    /// every interval for as long as a manual save stays owed.
    pub session_autosave_pending: bool,
    /// The workspace is still loading in the background (boot shows the
    /// window first); input is held and a loading indicator shows until
    /// `BootLoaded` replaces this placeholder state.
    pub boot_loading: bool,
    /// Generation of the latest background workspace operation (open,
    /// switch, reload): a completion from an older generation is dropped.
    pub workspace_op: u64,
    /// The template environment to activate once a newly created
    /// workspace finishes loading.
    pub pending_active_env: Option<String>,
    /// The collection folder root to expand once a reload lands.
    pub pending_expand_collection: Option<std::path::PathBuf>,
    /// Bumped after every successful watcher reload and after every
    /// write the app itself makes to a watched folder: part of the
    /// watcher subscription's identity, so the stream restarts with a
    /// fresh baseline instead of re-reporting a change it just loaded
    /// (which would reload the workspace forever, ~2 s at a time) or
    /// reporting the app's own writes as external edits. A `Cell` so the
    /// write paths (`&AppState`) can bump it too.
    pub watch_generation: std::cell::Cell<u64>,
    /// Until this instant, watcher reloads stay silent: the writes
    /// boot (and a workspace switch) make itself must not be
    /// announced as "files changed on disk" every start.
    pub watcher_silent_until: Option<std::time::Instant>,
    /// Bumped by `update` for every message that can change the
    /// collections tree; the tree cache keys on it instead of hashing
    /// every collection/group/request on every view build.
    pub tree_generation: std::cell::Cell<u64>,
    /// Fingerprint of each folder collection as last successfully
    /// persisted, so a blanket persist skips collections nobody touched
    /// instead of cloning and rewriting every folder on every save.
    pub persisted_collections: std::collections::HashMap<String, u64>,
    /// Same, for the workspace global environments.
    pub persisted_global_envs: Option<u64>,
    /// Filesystem-derived subscription inputs (workspace-manifest check,
    /// watcher roots, MCP dir), cached across `subscription()` calls,
    /// which iced makes on every frame.
    pub subscription_cache: std::cell::RefCell<subscription::SubscriptionCache>,
    /// Closing the window with several dirty tabs: the quit prompt
    /// (Save all / Discard all / Cancel) is up.
    pub quit_confirm: bool,
    /// A save-dialog save is running for the quit prompt's Save all:
    /// when it lands, the prompt reopens if more dirty tabs remain.
    pub quit_pending: bool,
    /// Current keyboard modifiers (see `Message::ModifiersChanged`).
    pub keyboard_modifiers: iced::keyboard::Modifiers,
}

/// The global search & replace dialog's state.
#[derive(Debug, Clone, Default)]
pub struct GlobalSearchState {
    pub query: String,
    pub replacement: String,
    pub case_sensitive: bool,
    pub hits: Vec<nyawit_core::search::SearchHit>,
    /// What the last replace did, or why it didn't run.
    pub status: Option<String>,
}

/// Severity/category badge for a GitHub-backed notification entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationKind {
    #[default]
    Info,
    Warning,
    Security,
}

impl NotificationKind {
    pub fn parse_loose(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "warning" | "warn" => Self::Warning,
            "security" | "critical" | "alert" => Self::Security,
            _ => Self::Info,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "Info",
            Self::Warning => "Warning",
            Self::Security => "Security",
        }
    }
}

/// One announcement/release entry fetched from GitHub.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Notification {
    pub id: String,
    #[serde(default)]
    pub kind: NotificationKind,
    pub title: String,
    pub body: String,
    pub published_at: String,
    pub url: Option<String>,
    #[serde(default)]
    pub read: bool,
}

/// Live stage of an in-progress update installation.
#[cfg(feature = "self-update")]
#[derive(Debug, Clone)]
pub enum InstallStage {
    Downloading { downloaded: u64, total: Option<u64> },
    Verifying,
    Replacing,
}

/// State machine for the self-update flow. Only compiled with the
/// `self-update` feature.
#[cfg(feature = "self-update")]
#[derive(Debug, Clone, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    Available(crate::services::update::UpdateInfo),
    Installing(InstallStage),
    /// Installed `version`; awaiting a restart to take effect.
    Ready(String),
    /// Rolled back to the previous binary; awaiting a restart.
    RolledBack,
    UpToDate,
    Failed(String),
}

/// A state booted from an empty data dir, for tests that render views.
#[cfg(test)]
pub(crate) fn scratch_state(data_dir: PathBuf) -> AppState {
    boot::load(data_dir)
}

impl AppState {
    /// Design tokens of the selected theme. A switched-on theme
    /// extension wins over the built-in index (see
    /// `Palette::set_extension_theme`).
    pub(crate) fn tokens(&self) -> &'static crate::ui::theme::Tokens {
        if crate::ui::theme::Palette::extension_theme_id().is_some() {
            crate::ui::theme::Palette::tokens()
        } else {
            crate::ui::theme::Tokens::for_theme(self.theme_idx)
        }
    }

    /// Raises a status toast with an explicit tone — the typed path
    /// new code should use instead of assigning `status_message` and
    /// letting the status bar guess the tone from the wording.
    pub(crate) fn set_status(
        &mut self,
        tone: crate::state::toast::ToastTone,
        text: impl Into<String>,
    ) {
        let text = text.into();
        self.status_tone = Some((tone, text.clone()));
        self.status_message = Some(text);
    }

    /// A transport over `client` that shares the cookie jar and can
    /// rebuild for a request's own TLS/proxy settings.
    pub(crate) fn transport(
        &self,
        client: reqwest::Client,
    ) -> crate::services::http::ReqwestTransport {
        crate::services::http::ReqwestTransport::with_network(
            client,
            self.tls_options.clone(),
            self.cookie_jar.clone(),
        )
    }

    /// The timeout requests are sent with: the typed one, or the stock one
    /// when it is under [`MIN_TIMEOUT`] (a stale or mistyped setting, `0`
    /// and text included).
    pub(crate) fn request_timeout(&self) -> std::time::Duration {
        let typed = std::time::Duration::from_millis(self.default_timeout_ms);
        if typed >= MIN_TIMEOUT {
            typed
        } else {
            nyawit_core::run::SendOptions::default().timeout
        }
    }

    /// Whether the typed timeout is being replaced by the stock one.
    pub(crate) fn timeout_overridden(&self) -> bool {
        self.request_timeout() != std::time::Duration::from_millis(self.default_timeout_ms)
    }

    pub(crate) fn active_env(&self) -> Option<&AppEnvironment> {
        self.environments.iter().find(|e| e.is_active)
    }

    /// The active environment as resolution sees it: the flattened
    /// runtime view is already the stored one (flattening happens at
    /// load), with the workspace `.env` injected as `process.env.*`.
    pub(crate) fn active_env_for_resolve(&self) -> Option<AppEnvironment> {
        self.active_env()
            .map(|env| crate::domain::environment::with_process_env(env, &self.process_env))
    }

    /// The folder environment(s) belonging to `collection_id`'s folder:
    /// environments whose files live in that collection folder
    /// (`folder_environments` maps them to the folder root). A Bruno
    /// workspace's own globals map to the workspace dir instead and so
    /// never count as a collection's env. Empty for native collections
    /// and unsaved drafts.
    fn collection_folder_envs(&self, collection_id: Option<&str>) -> Vec<&AppEnvironment> {
        let Some(root) = collection_id
            .and_then(|id| self.folder_collections.get(id))
            .filter(|root| *root != &self.workspace_dir)
        else {
            return Vec::new();
        };
        self.environments
            .iter()
            .filter(|env| self.folder_environments.get(&env.id) == Some(root))
            .collect()
    }

    /// Collection Settings defaults in force for a request: collection,
    /// then each ancestor folder root-first, then its own folder.
    pub(crate) fn defaults_for(
        &self,
        collection_id: Option<&str>,
        group_id: Option<&str>,
    ) -> nyawit_core::domain::collection::CollectionDefaults {
        let mut out = collection_id
            .and_then(|id| self.collections.iter().find(|c| c.id == id))
            .map_or_else(Default::default, |c| c.defaults.clone());
        // Chain from the group up to the collection, then apply reversed.
        let mut chain = Vec::new();
        let mut current = group_id.map(str::to_owned);
        while let Some(id) = current {
            let Some(group) = self.groups.iter().find(|g| g.id == id) else {
                break;
            };
            chain.push(group.defaults.clone());
            current = (!group.parent_is_collection).then(|| group.parent_id.clone());
            if chain.len() > 64 {
                break;
            }
        }
        for defaults in chain.iter().rev() {
            out = defaults.merged_over(&out);
        }
        out
    }

    /// All installed, enabled (respecting Safe Mode), healthy,
    /// non-quarantined extensions that carry `capability`
    /// (primary `kind` or `capabilities`) and whose manifest on
    /// disk stays inside the recorded grant (kind, capabilities
    /// and permissions). Sorted by id for deterministic order.
    fn active_capability_extensions(
        &self,
        capability: nyawit_extensions::ExtensionKind,
    ) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        let dir = self.data_dir.join("extensions");
        let mut active: Vec<(String, Vec<nyawit_extensions::Permission>)> = self
            .extension_ui
            .installed
            .extensions()
            .iter()
            .filter(|record| self.extension_ui.installed.effective_enabled(&record.id))
            .filter_map(|record| {
                if nyawit_extensions::is_extension_quarantined(&record.id)
                    || !nyawit_extensions::check_installed_payload(&dir, record).is_healthy()
                {
                    return None;
                }
                let manifest = nyawit_extensions::Manifest::from_path(
                    &dir.join(&record.id).join("extension.toml"),
                )
                .ok()?;
                if !manifest.has_capability(capability) || !record.manifest_within_grant(&manifest)
                {
                    return None;
                }
                Some((record.id.clone(), record.granted_permissions.clone()))
            })
            .collect();
        active.sort_by(|a, b| a.0.cmp(&b.0));
        active
    }

    /// Enabled extensions carrying `capability` that cannot run:
    /// quarantined, corrupt payload, unreadable manifest, or a
    /// manifest wider than the recorded grant. Safe mode and a
    /// stored off switch are the user's own choice and never
    /// count as broken. Callers on a send path must fail closed
    /// on these instead of silently sending unsigned /
    /// untransformed / with a literal dynamic token.
    pub(crate) fn broken_capability_extensions(
        &self,
        capability: nyawit_extensions::ExtensionKind,
    ) -> Vec<(String, String)> {
        if self.extension_ui.installed.safe_mode() {
            return Vec::new();
        }
        let dir = self.data_dir.join("extensions");
        let mut broken: Vec<(String, String)> = self
            .extension_ui
            .installed
            .extensions()
            .iter()
            .filter(|record| record.enabled)
            .filter_map(|record| {
                let manifest = nyawit_extensions::Manifest::from_path(
                    &dir.join(&record.id).join("extension.toml"),
                )
                .ok();
                let carries = manifest
                    .as_ref()
                    .is_some_and(|manifest| manifest.has_capability(capability))
                    || (manifest.is_none() && record.kind == capability);
                if !carries {
                    return None;
                }
                if nyawit_extensions::is_extension_quarantined(&record.id) {
                    let reason = nyawit_extensions::extension_quarantine_reason(&record.id)
                        .unwrap_or_else(|| "repeated failures".to_owned());
                    return Some((
                        record.id.clone(),
                        format!("quarantined after repeated failures ({reason})"),
                    ));
                }
                if let Some(reason) =
                    nyawit_extensions::check_installed_payload(&dir, record).corrupt_reason()
                {
                    return Some((record.id.clone(), reason.to_owned()));
                }
                match manifest {
                    None => Some((
                        record.id.clone(),
                        "its manifest is missing or unreadable".to_owned(),
                    )),
                    Some(manifest) if !record.manifest_within_grant(&manifest) => Some((
                        record.id.clone(),
                        "its manifest declares capabilities or permissions that were never granted; approve it again in Extensions".to_owned(),
                    )),
                    Some(_) => None,
                }
            })
            .collect();
        broken.sort_by(|a, b| a.0.cmp(&b.0));
        broken
    }

    /// All active `auth`-capable extensions.
    pub(crate) fn active_auth_extensions(
        &self,
    ) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        self.active_capability_extensions(nyawit_extensions::ExtensionKind::Auth)
    }

    /// All active `dynamic-variable`-capable extensions.
    pub(crate) fn active_dynamic_var_extensions(
        &self,
    ) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        self.active_capability_extensions(nyawit_extensions::ExtensionKind::DynamicVariable)
    }

    /// All active `codegen`-capable extensions.
    pub(crate) fn active_codegen_extensions(
        &self,
    ) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        self.active_capability_extensions(nyawit_extensions::ExtensionKind::Codegen)
    }

    /// All active `transform`-capable extensions.
    pub(crate) fn active_transform_extensions(
        &self,
    ) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        self.active_capability_extensions(nyawit_extensions::ExtensionKind::Transform)
    }

    /// All active `importer`-capable extensions.
    pub(crate) fn active_importer_extensions(
        &self,
    ) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        self.active_capability_extensions(nyawit_extensions::ExtensionKind::Importer)
    }

    /// All active `exporter`-capable extensions.
    pub(crate) fn active_exporter_extensions(
        &self,
    ) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        self.active_capability_extensions(nyawit_extensions::ExtensionKind::Exporter)
    }

    /// All active `integration`-capable extensions.
    pub(crate) fn active_integration_extensions(
        &self,
    ) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        self.active_capability_extensions(nyawit_extensions::ExtensionKind::Integration)
    }

    /// All active `ui`-capable extensions.
    #[allow(dead_code)]
    pub(crate) fn active_ui_extensions(&self) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        self.active_capability_extensions(nyawit_extensions::ExtensionKind::Ui)
    }

    /// All active `protocol`-capable extensions.
    pub(crate) fn active_protocol_extensions(
        &self,
    ) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        self.active_capability_extensions(nyawit_extensions::ExtensionKind::Protocol)
    }

    /// All active `component`-capable extensions.
    #[allow(dead_code)]
    pub(crate) fn active_component_extensions(
        &self,
    ) -> Vec<(String, Vec<nyawit_extensions::Permission>)> {
        self.active_capability_extensions(nyawit_extensions::ExtensionKind::Component)
    }

    /// Display pairs `(id, name)` for active `importer` extensions in the Import dialog.
    pub(crate) fn active_importer_choices(&self) -> Vec<(String, String)> {
        self.active_importer_extensions()
            .into_iter()
            .map(|(id, _)| {
                let name = self
                    .extension_ui
                    .installed(&id)
                    .map_or_else(|| id.clone(), |r| r.name.clone());
                (id, name)
            })
            .collect()
    }

    /// Display pairs `(id, name)` for active `exporter` extensions in the Export dialog.
    pub(crate) fn active_exporter_choices(&self) -> Vec<(String, String)> {
        self.active_exporter_extensions()
            .into_iter()
            .map(|(id, _)| {
                let name = self
                    .extension_ui
                    .installed(&id)
                    .map_or_else(|| id.clone(), |r| r.name.clone());
                (id, name)
            })
            .collect()
    }

    /// Display labels (`"{name} (ext)"`) paired with extension ids for active
    /// `codegen` extensions in the Generate Code picker.
    pub(crate) fn active_codegen_choices(&self) -> Vec<(String, String)> {
        self.active_codegen_extensions()
            .into_iter()
            .map(|(id, _)| {
                let name = self
                    .extension_ui
                    .installed(&id)
                    .map_or_else(|| id.clone(), |r| r.name.clone());
                (id, format!("{name} (ext)"))
            })
            .collect()
    }

    /// The folder a tab's saved request lives in, if it is saved.
    pub(crate) fn tab_group_id(&self, tab: &crate::state::tabs::RequestTabState) -> Option<String> {
        let (collection_id, request_id) = tab.saved_as.as_ref()?;
        self.requests
            .get(collection_id)?
            .iter()
            .find(|r| &r.id == request_id)
            .and_then(|r| r.group_id.clone())
    }

    /// [`Self::scoped_env_for`] plus folder/secret variable layers.
    pub(crate) fn scoped_env_for_group(
        &self,
        collection_id: Option<&str>,
        group_id: Option<&str>,
    ) -> Option<crate::domain::environment::AppEnvironment> {
        use crate::domain::environment::{
            global_environment, merged_variables_scoped_with_secrets,
        };
        let global = global_environment(&self.environments).cloned();
        let mut variables = collection_id
            .and_then(|id| self.collections.iter().find(|c| c.id == id))
            .map_or_else(Default::default, |c| c.variables.clone());
        let defaults = self.defaults_for(collection_id, group_id);
        variables.extend(defaults.variables);
        // Collection/folder secrets fold into the same layer, but
        // their names go to the merge too, so the merged view marks
        // them secret at the source (see
        // `merged_variables_scoped_with_secrets`) instead of
        // presenting them as ordinary variables.
        let secret_names: std::collections::BTreeSet<String> = defaults
            .secret_variables
            .iter()
            .filter(|(name, value)| {
                !value.is_empty() && !defaults.disabled_variables.contains(*name)
            })
            .map(|(name, _)| name.clone())
            .collect();
        variables.extend(
            defaults
                .secret_variables
                .into_iter()
                .filter(|(_, v)| !v.is_empty()),
        );
        for name in &defaults.disabled_variables {
            variables.remove(name);
        }
        let scoped = self.collection_folder_envs(collection_id);
        let merged = merged_variables_scoped_with_secrets(
            &variables,
            &secret_names,
            global.as_ref(),
            &scoped,
            self.active_env(),
        );
        // `process.env.*` resolves (and is marked secret) even when
        // no other layer defines anything.
        let merged = match merged {
            Some(env) => Some(env),
            None if !self.process_env.is_empty() => {
                Some(crate::domain::environment::AppEnvironment {
                    id: String::new(),
                    name: "Merged".to_owned(),
                    variables: Default::default(),
                    is_active: false,
                    var_meta: Default::default(),
                    extends: None,
                })
            }
            None => None,
        };
        merged.map(|env| crate::domain::environment::with_process_env(&env, &self.process_env))
    }

    /// Resolution view for a request of `collection_id`: workspace
    /// global scope (this workspace's, loaded with it — never another
    /// workspace's), under the collection's variables, under its
    /// folder environments, under the explicitly active environment.
    /// `None` collection (a draft tab) resolves global + active only.
    pub(crate) fn scoped_env_for(
        &self,
        collection_id: Option<&str>,
    ) -> Option<crate::domain::environment::AppEnvironment> {
        self.scoped_env_for_group(collection_id, None)
    }

    /// Variable colouring/hover settings for a request of
    /// `collection_id`: the same layers [`Self::scoped_env_for`]
    /// merges, kept apart so each name knows its winning source.
    pub(crate) fn variable_settings(
        &self,
        collection_id: Option<&str>,
    ) -> crate::ui::request::variables::VariableSettings {
        use crate::domain::environment::global_environment;
        let collection = collection_id.and_then(|id| self.collections.iter().find(|c| c.id == id));
        let scoped = self.collection_folder_envs(collection_id);
        // Folder/secret layers for the active tab when it belongs here.
        let mut merged_collection;
        let collection = match collection {
            Some(collection) => {
                let tab = self.tabs.active_tab();
                let group_id = if tab.saved_as.as_ref().map(|(c, _)| c.as_str()) == collection_id {
                    self.tab_group_id(tab)
                } else {
                    None
                };
                let defaults = self.defaults_for(collection_id, group_id.as_deref());
                merged_collection = collection.clone();
                merged_collection.variables.extend(defaults.variables);
                // Keep the secret names beside the folded values so
                // `settings_from_layers` marks them secret, exactly
                // as the send merge does.
                merged_collection.defaults.secret_variables = defaults
                    .secret_variables
                    .iter()
                    .filter(|(name, value)| {
                        !value.is_empty() && !defaults.disabled_variables.contains(*name)
                    })
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
                merged_collection
                    .variables
                    .extend(merged_collection.defaults.secret_variables.clone());
                for name in &defaults.disabled_variables {
                    merged_collection.variables.remove(name);
                }
                Some(&merged_collection)
            }
            None => None,
        };
        crate::ui::request::variables::settings_from_layers(
            global_environment(&self.environments),
            collection,
            &scoped,
            self.active_env(),
            &self.process_env,
            self.tokens(),
        )
    }

    /// Where an unknown variable is created from the hover popover:
    /// the active environment when one is selected, else the global
    /// scope. Returns its display name for the popover's hint.
    pub(crate) fn variable_create_target_name(&self) -> String {
        use crate::domain::environment::{GLOBAL_ENVIRONMENT_NAME, global_environment};
        if let Some(active) = self.active_env() {
            return active.name.clone();
        }
        global_environment(&self.environments).map_or_else(
            || GLOBAL_ENVIRONMENT_NAME.to_owned(),
            |global| global.name.clone(),
        )
    }

    /// The environments offered for a tab of `collection_id`: this
    /// workspace's own environments (native ones and the Bruno
    /// workspace globals living at its root) plus that collection's
    /// folder environments. Another collection's folder environments
    /// are not offered — they belong to their folder, and choosing
    /// them here would apply one collection's variables to another's
    /// requests.
    pub(crate) fn scoped_environments(
        &self,
        collection_id: Option<&str>,
    ) -> Vec<&crate::domain::environment::AppEnvironment> {
        let root = collection_id.and_then(|id| self.folder_collections.get(id));
        self.environments
            .iter()
            .filter(|env| match self.folder_environments.get(&env.id) {
                None => true,
                Some(owner) => owner == &self.workspace_dir || root == Some(owner),
            })
            .collect()
    }

    /// Queues `changes` on the storage thread, as one transaction.
    /// Environment writes for folder-owned environments are dropped:
    /// their folder is their persistence (written by the save path),
    /// and the workspace store must not gain a shadow copy that would
    /// win over the folder on the next load.
    pub(crate) fn write(&self, changes: Vec<nyawit_core::store::Change>) {
        let changes: Vec<nyawit_core::store::Change> = changes
            .into_iter()
            .filter(|change| match change {
                nyawit_core::store::Change::PutEnvironment(env) => {
                    !self.folder_environments.contains_key(&env.id)
                }
                nyawit_core::store::Change::DeleteEnvironment { id } => {
                    !self.folder_environments.contains_key(id)
                }
                _ => true,
            })
            .collect();
        if let Some(store) = &self.store {
            store.write(changes);
        }
    }

    /// The workspace's file store of its own, once every write queued so
    /// far has landed.
    #[cfg(test)]
    pub(crate) fn db(&self) -> crate::services::storage::FileStore {
        if let Some(store) = &self.store {
            store.flush().expect("queued writes land");
        }
        crate::services::storage::open_with_state(
            &self.workspace_dir,
            &crate::app::boot::bruno_state_root(&self.data_dir, &self.workspace_dir),
        )
        .expect("the store opens")
    }

    /// Lazily build the HTTP client on first use so that TLS cert loading does
    /// not block the initial render.
    ///
    /// The client is cached because it owns the connection pool. It is built
    /// from `tls_options`, so any change there must call
    /// `invalidate_http_client` — otherwise a new setting would silently have
    /// no effect until restart. Fails when TLS can't be set up at all, as
    /// with a broken system certificate store.
    pub(crate) fn http(&self) -> Result<&reqwest::Client, String> {
        if let Some(client) = self.http_client.get() {
            return Ok(client);
        }
        let client = crate::services::http::build_client_with_jar(
            &self.tls_options,
            self.cookie_jar.clone(),
        )?;
        Ok(self.http_client.get_or_init(|| client))
    }

    /// Drops the cached HTTP client so the next request picks up new
    /// `tls_options`. Also clears the pool, which is intended: connections
    /// negotiated under the old TLS settings must not be reused.
    pub(crate) fn invalidate_http_client(&mut self) {
        self.http_client = OnceCell::new();
    }

    /// Whether a code editor that's *currently on screen* has keyboard
    /// focus — used to decide whether Ctrl+Z/Tab should stay scoped to that
    /// editor instead of the app-level undo stack / field-navigation.
    ///
    /// Deliberately does NOT just OR together every editor's
    /// `has_keyboard_focus()` regardless of which UI tab is showing: the
    /// `CodeEditor` widget tracks focus via a single process-wide "last
    /// focused editor" id plus a per-instance flag that's only ever updated
    /// while that instance is actually being rendered. An editor that isn't
    /// currently visible (its widgets aren't in the tree, so nothing can
    /// ever tell it "you lost focus") keeps reporting whatever it last had —
    /// which, in practice, is "focused" forever once you've typed in it even
    /// once. Gating on which tab is actually showing is what makes this
    /// resilient to that staleness.
    pub(crate) fn any_visible_code_editor_focused(&self) -> bool {
        use crate::message::{RequestTab, ResponseTab};

        // Settings covers the window; with its script editors on screen,
        // Ctrl+Z and Tab must not reach the request tab underneath.
        if self.settings_page == Some(crate::ui::settings::Page::General) {
            return true;
        }

        let tab = self.tabs.active_tab();
        if tab.is_grpc() {
            return tab.grpc.request_editor.has_keyboard_focus();
        }
        let request_panel_focused = match tab.active_request_tab {
            RequestTab::Body => {
                tab.body_editor.has_keyboard_focus()
                    || tab.graphql_variables_editor.has_keyboard_focus()
                    || (tab.body_type == crate::domain::request::BodyType::FormData
                        && tab
                            .form_viewers
                            .values()
                            .any(|v| v.editor().has_keyboard_focus()))
            }
            RequestTab::Scripts => {
                tab.pre_request_editor.has_keyboard_focus() || tab.test_editor.has_keyboard_focus()
            }
            RequestTab::Docs => tab.docs_editing && tab.docs_editor.has_keyboard_focus(),
            _ => false,
        };
        let response_panel_focused = matches!(tab.active_response_tab, ResponseTab::Body)
            && tab.response_editor.has_keyboard_focus();

        request_panel_focused || response_panel_focused
    }

    /// Whether undo (or, with `redo`, redo) stays with the focused code
    /// editor instead of going to the request. A body or GraphQL variables
    /// editor with no history left that way gives the key up when the
    /// request's next step that way restores body text, so an import that
    /// rebuilt the editor is undone right where it landed.
    pub(crate) fn code_editor_keeps_history_key(&self, redo: bool) -> bool {
        if !self.any_visible_code_editor_focused() {
            return false;
        }
        let tab = self.tabs.active_tab();
        let (steps, own): (
            &[_],
            fn(&crate::ui::widgets::nyawit_editor::NyawitEditor) -> bool,
        ) = if redo {
            (
                &tab.redo,
                crate::ui::widgets::nyawit_editor::NyawitEditor::can_redo,
            )
        } else {
            (
                &tab.undo,
                crate::ui::widgets::nyawit_editor::NyawitEditor::can_undo,
            )
        };
        let spent = |editor: &crate::ui::widgets::nyawit_editor::NyawitEditor| {
            editor.has_keyboard_focus() && !own(editor)
        };
        let body_editor_spent = tab.active_request_tab == crate::message::RequestTab::Body
            && (spent(&tab.body_editor) || spent(&tab.graphql_variables_editor));
        !(body_editor_spent
            && steps
                .last()
                .is_some_and(crate::state::tabs::EditSnapshot::keeps_body))
    }
}

/// Reverse-DNS application id, and the basename of the installed
/// `.desktop` file (`packaging/linux/io.github.nyawit-dev.nyawit.desktop`).
///
/// On Wayland this is the *only* way a window gets an icon: the compositor
/// ignores the pixel buffer set via `window::Settings::icon` (that is an X11 /
/// Windows mechanism) and instead looks up an installed icon by matching the
/// app id against a `.desktop` file. With this unset — it defaults to an empty
/// string — Nyawit API showed the generic placeholder icon in the dock, task
/// switcher and window list on every Wayland desktop (GNOME, KDE, Sway).
#[cfg(target_os = "linux")]
pub const APP_ID: &str = "io.github.nyawit-dev.nyawit";

/// The window's size on first open.
pub const WINDOW_SIZE: Size = Size::new(1280.0, 800.0);

pub fn run() -> iced::Result {
    // The app draws its own title row. macOS keeps native decorations so
    // the traffic lights stay, with the title bar hidden behind the content.
    let window = iced::window::Settings {
        size: WINDOW_SIZE,
        // Below this the panes, rail and status bar cannot lay out
        // readably even shrunk; dialogs clamp to the viewport inside it.
        min_size: Some(Size::new(720.0, 480.0)),
        icon: app_icon(),
        decorations: cfg!(target_os = "macos"),
        #[cfg(target_os = "linux")]
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: APP_ID.to_owned(),
            ..Default::default()
        },
        #[cfg(target_os = "macos")]
        platform_specific: iced::window::settings::PlatformSpecific {
            title_hidden: true,
            titlebar_transparent: true,
            fullsize_content_view: true,
        },
        ..iced::window::Settings::default()
    };
    let app = iced::daemon(
        move || {
            let (main_id, open_main) = iced::window::open(window.clone());
            let (mut state, init_task) = boot::init();
            state.sidebar.main_window_id = Some(main_id);
            (
                state,
                iced::Task::batch([
                    open_main.map(|_| Message::App(crate::message::AppMsg::Noop)),
                    init_task,
                ]),
            )
        },
        update::update,
        view_window,
    )
    .title(window_title)
    .font(include_bytes!("../../assets/fonts/lucide.ttf").as_slice())
    .font(include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf").as_slice())
    .font(include_bytes!("../../assets/fonts/NotoSans-Regular.ttf").as_slice())
    .font(include_bytes!("../../assets/fonts/NotoSans-Medium.ttf").as_slice());
    // The component library's bundled fonts (Inter + JetBrains Mono
    // with their full weights/italics), so editor surfaces and the
    // component catalog look the same on every machine.
    let app = nyawit_components::fonts::BUNDLED_FONTS
        .iter()
        .filter(|font| font.is_available())
        .fold(app, |app, font| app.font(font.bytes));
    app.default_font(crate::ui::theme::UI_FONT)
        .subscription(subscription::subscription)
        .theme(app_theme)
        .scale_factor(|state: &AppState, _window_id: iced::window::Id| state.ui_scale as f32)
        .run()
}

fn window_title(state: &AppState, window_id: iced::window::Id) -> String {
    if let Some(win) = state
        .sidebar
        .extension_windows
        .iter()
        .find(|w| w.window_id == window_id)
    {
        return win.title.clone();
    }
    "Nyawit API".to_owned()
}

fn app_theme(state: &AppState, _window_id: iced::window::Id) -> iced::Theme {
    crate::ui::theme::Palette::iced_theme_for(state.theme_idx)
}

fn view_window(state: &AppState, window_id: iced::window::Id) -> Element<'_, Message> {
    if state
        .sidebar
        .extension_windows
        .iter()
        .any(|w| w.window_id == window_id)
    {
        return crate::ui::sidebar::extensions::os_window_view(state, state.tokens(), window_id);
    }
    crate::ui::layout::view(state)
}

fn app_icon() -> Option<iced::window::Icon> {
    const ICON_BYTES: &[u8] = include_bytes!("../../public/icon.png");

    let decoded = image::load_from_memory_with_format(ICON_BYTES, image::ImageFormat::Png)
        .map(|img| img.to_rgba8());
    match decoded {
        Ok(rgba) => {
            let (width, height) = rgba.dimensions();
            match iced::window::icon::from_rgba(rgba.into_raw(), width, height) {
                Ok(icon) => Some(icon),
                Err(err) => {
                    log::warn!("could not build the app icon from public/icon.png: {err}");
                    None
                }
            }
        }
        Err(err) => {
            log::warn!("could not decode public/icon.png: {err}");
            None
        }
    }
}

/// Runs `task` to the end, feeding each message it produces, and those of
/// storage writes that failed meanwhile, back through `update` as the
/// runtime would, until nothing is left to run.
#[cfg(test)]
pub(crate) fn settle(state: &mut AppState, task: iced::Task<crate::message::Message>) {
    use futures_util::StreamExt;

    let mut messages: Vec<crate::message::Message> = match iced_runtime::task::into_stream(task) {
        Some(stream) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a test runtime")
            .block_on(
                stream
                    .filter_map(|action| async move {
                        match action {
                            iced_runtime::Action::Output(message) => Some(message),
                            _ => None,
                        }
                    })
                    .collect(),
            ),
        None => Vec::new(),
    };
    messages.extend(
        state
            .store
            .as_ref()
            .map_or_else(Default::default, store::Store::failed_so_far),
    );
    for message in messages {
        let next = crate::app::update::update(state, message);
        settle(state, next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_runner_dialog_counts_as_a_modal_on_its_own() {
        let dir = crate::test_support::TempDir::new("modal-runner");
        let mut state = scratch_state(dir.path().to_path_buf());
        assert!(!state.modal_open(), "nothing is up");

        state.runner_dialog = Some(crate::services::runner::RunnerDialogState::new(
            "c".into(),
            "Shop".into(),
        ));
        assert!(
            state.modal_open(),
            "the runner dialog covers the window even before the export slot is set"
        );

        state.runner_dialog = None;
        assert!(!state.modal_open(), "closing it hands the keyboard back");
    }
}
