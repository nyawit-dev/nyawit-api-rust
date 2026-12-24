use std::collections::HashMap;
use std::path::PathBuf;

use iced::Task;
use nyawit_store::FileStore;

use crate::{
    domain::collection::SavedRequest,
    message::Message,
    services::storage,
    state::{
        session::AppSession,
        sidebar::SidebarState,
        tabs::{RequestTabState, TabManager},
    },
};

use super::AppState;
use super::store::Store;

#[cfg(test)]
mod bench;

/// Where the app keeps its database, git repositories and log.
/// `NYAWIT_DATA_DIR` overrides it outright (portable installs, and the CI
/// smoke test, which must boot against a throwaway profile on every OS
/// without depending on where each platform puts the real one).
pub(crate) fn data_dir() -> PathBuf {
    data_dir_from(std::env::var_os("NYAWIT_DATA_DIR"))
}

fn data_dir_from(overridden: Option<std::ffi::OsString>) -> PathBuf {
    if let Some(dir) = overridden.filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("nyawit")
}

/// The CI smoke test's self-exit: with `NYAWIT_SMOKE_EXIT_AFTER_MS` set,
/// the app asks itself to quit that many milliseconds after boot (see
/// `AppMsg::SmokeExit`, which waits for the boot load and writes the
/// ready marker first). Unset — every real run — no task is scheduled.
fn smoke_exit_delay(value: Option<&str>) -> Option<std::time::Duration> {
    value
        .and_then(|value| value.parse::<u64>().ok())
        .map(std::time::Duration::from_millis)
}

fn with_smoke_exit(task: Task<Message>) -> Task<Message> {
    let delay = smoke_exit_delay(std::env::var("NYAWIT_SMOKE_EXIT_AFTER_MS").ok().as_deref());
    match delay {
        Some(delay) => Task::batch([
            task,
            Task::perform(async move { tokio::time::sleep(delay).await }, |()| {
                Message::App(crate::message::AppMsg::SmokeExit(0))
            }),
        ]),
        None => task,
    }
}

/// Which repository the Git panel starts on, Bruno's three shapes: a
/// collection with its own `.git` (collection-level / Connect to Git)
/// starts on itself; otherwise a workspace root carrying `.git`
/// (workspace-level) starts on the workspace, so its collections are
/// never reported as "not a repository" while the workspace repo sits
/// unreachable.
pub(crate) fn default_git_repo(
    collections: &[crate::domain::collection::Collection],
    folder_collections: &std::collections::HashMap<String, PathBuf>,
    workspace_dir: &std::path::Path,
) -> String {
    if let Some(first) = collections.first() {
        let own_git = folder_collections.get(&first.id).is_some_and(|folder| {
            folder.join(".git").exists()
                || nyawit_store::bruno_workspace::read_manifest(workspace_dir).is_ok_and(|m| {
                    m.collections.iter().any(|c| {
                        c.remote.is_some()
                            && (if c.path.is_absolute() {
                                c.path.clone()
                            } else {
                                workspace_dir.join(&c.path)
                            }) == *folder
                    })
                })
        });
        if own_git || !workspace_dir.join(".git").exists() {
            return format!("collection:{}", first.id);
        }
    }
    crate::services::repos::WORKSPACE_ID.to_owned()
}

pub(crate) fn init() -> (AppState, Task<Message>) {
    // The window comes up first, with a loading indicator: reading a
    // large collection (thousands of files) used to happen before the
    // first frame, which on Windows reads as "not responding". The full
    // load runs on a blocking thread; `BootLoaded` swaps the placeholder
    // for the loaded state. The placeholder holds no store and no data
    // lock, so nothing can be saved over the real data meanwhile, and
    // update holds input until the swap.
    let dir = data_dir();
    let state = load_inner(dir.clone(), false);
    // A startup project still holding `.bru` folders is not opened
    // silently any more: the migration dialog asks first, and the
    // load only starts after the user agrees (or not at all). The scan
    // for those folders walks every registered collection folder, so
    // it runs in the background too — the window and its loading
    // indicator come up first, and `BruScanFinished` either raises
    // the dialog or starts the load.
    let extra: Vec<PathBuf> = state
        .collection_folders
        .recent()
        .iter()
        .map(|f| f.path.clone())
        .collect();
    let workspace_dir = state.workspace_dir.clone();
    let scan_task = Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                super::update::bru_folders_in_workspace(&workspace_dir, &extra)
            })
            .await
            .unwrap_or_default()
        },
        |folders| Message::App(crate::message::AppMsg::BruScanFinished(folders)),
    );
    (state, with_smoke_exit(scan_task))
}

/// The background load of the active workspace, landing through
/// `BootLoaded`. Split out of `init` so a startup `.bru` migration
/// can start it after the user agrees.
pub(crate) fn boot_load_task(state: &AppState) -> Task<Message> {
    let workspace_dir = state.workspace_dir.clone();
    let name = state.workspaces.active().name.clone();
    let may_write = state.storage_error.is_none();
    let folders = state.collection_folders.clone();
    let state_root = bruno_state_root(&state.data_dir, &workspace_dir);
    Task::perform(
        async move {
            let loaded = tokio::task::spawn_blocking(move || {
                load_workspace(
                    &workspace_dir,
                    &name,
                    may_write,
                    Some(&folders),
                    &state_root,
                )
            })
            .await;
            if let Ok(loaded) = loaded {
                *boot_result().lock().expect("boot result lock") = Some(loaded);
            }
        },
        |()| Message::App(crate::message::AppMsg::BootLoaded),
    )
}

/// Where the background boot load leaves the loaded workspace for the
/// `BootLoaded` handler: `AppState` is neither `Clone` nor `Debug`, so
/// it cannot ride in a `Message` (neither `Clone` nor `Debug`).
fn boot_result() -> &'static std::sync::Mutex<Option<LoadedWorkspace>> {
    static RESULT: std::sync::OnceLock<std::sync::Mutex<Option<LoadedWorkspace>>> =
        std::sync::OnceLock::new();
    RESULT.get_or_init(|| std::sync::Mutex::new(None))
}

/// Whether `--safe-mode` was passed on the command line (starts
/// with third-party extensions suspended without erasing their
/// saved switches).
pub(crate) fn cli_safe_mode() -> bool {
    static SAFE_MODE: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::args().any(|arg| arg == "--safe-mode"));
    *SAFE_MODE
}

pub(crate) fn take_boot_result() -> Option<LoadedWorkspace> {
    boot_result().lock().expect("boot result lock").take()
}

/// The tasks that start once the real state is in: update check, git
/// branch and identity, and the window frame the session asked for.
pub(crate) fn boot_tasks(state: &AppState) -> Task<Message> {
    #[cfg(feature = "self-update")]
    let update_task = Task::perform(
        crate::services::update::check(env!("CARGO_PKG_VERSION")),
        |res| match res {
            Ok(opt) => Message::Update(crate::message::UpdateMsg::Checked(Ok(opt))),
            Err(e) => Message::Update(crate::message::UpdateMsg::Checked(Err(e))),
        },
    );

    // No network at boot unless opted in; the manual Check in Settings runs
    // its own task. Without `self-update` the package manager delivers updates.
    #[cfg(feature = "self-update")]
    let update_check = if state.auto_check_updates {
        update_task
    } else {
        Task::none()
    };
    #[cfg(not(feature = "self-update"))]
    let update_check = Task::none();
    let frame_task = if state.window_prefs.system_title_bar && !cfg!(target_os = "macos") {
        crate::app::update::window_decorations_toggle()
    } else {
        Task::none()
    };
    // A restored diff tab (or Source control panel) needs the full
    // git state, not just the branch name.
    let git_refresh = if state
        .tabs
        .tabs
        .iter()
        .any(crate::state::tabs::RequestTabState::is_git_diff)
        || state.sidebar.panel == crate::message::SidebarPanel::Git
    {
        Task::done(Message::Git(crate::message::GitMsg::Refresh))
    } else {
        Task::none()
    };
    #[cfg(not(test))]
    nyawit_extensions::CrashGuard::new(&state.data_dir).mark_healthy();
    Task::batch([
        git_refresh,
        update_check,
        // Search metadata indexes in the background, VS Code style: the
        // tree is already up from the shallow load.
        super::lazy::index_task(state),
        crate::app::update::git_branch_task(state),
        crate::app::update::git_default_identity_task(),
        frame_task,
        Task::done(Message::App(crate::message::AppMsg::RefreshNotifications)),
        super::win32_dpi::install_task(),
        crate::app::update::extensions_cleanup_task(state),
        crate::app::update::extensions_defaults_task(state),
        // Periodic extension auto-update check (due-interval,
        // pin, safe mode and permissions honoured in the handler).
        crate::app::update::extensions_auto_update_task(state),
        // Refresh a cached catalog right away if the session reopened
        // straight onto the Extensions panel.
        if state.sidebar.panel == crate::message::SidebarPanel::Extensions {
            Task::done(Message::Sidebar(
                crate::message::SidebarMsg::ExtensionCatalogRefreshAsked,
            ))
        } else {
            Task::none()
        },
    ])
}

/// Everything one workspace's database holds, loaded in one snapshot:
/// collections, groups, requests, environments, history, the session (tabs
/// and settings) and the store thread that writes back to it. Boot builds
/// the app from it; switching workspaces replaces the same fields.
pub(crate) struct LoadedWorkspace {
    pub store: Option<Store>,
    pub data_lock: Option<crate::services::storage::DataDirLock>,
    /// Set when another window holds the workspace, or a newer build wrote
    /// it: it opened read-only.
    pub read_only: Option<storage::ReadOnly>,
    /// Why nothing is being saved, when that is the case.
    pub storage_error: Option<String>,
    pub status_message: Option<String>,
    pub collections: Vec<crate::domain::collection::Collection>,
    /// Which collection lives in which Bruno-style folder (collection id
    /// → folder root), merged from `folders` when given. Those
    /// collections are already in `collections`/`groups`/`requests`;
    /// saves write them back to their own folders, never into this
    /// workspace's files.
    pub folder_collections: HashMap<String, PathBuf>,
    /// Which environment lives in which collection folder (environment
    /// id → folder root), merged from `folders` when given. Those
    /// environments are already in `environments`.
    pub folder_environments: HashMap<String, PathBuf>,
    pub groups: Vec<crate::domain::group::Group>,
    pub requests: HashMap<String, Vec<SavedRequest>>,
    /// Which folder contents are still only metadata (lazy loading).
    pub lazy: super::lazy::LazyCollections,
    pub environments: Vec<crate::domain::environment::AppEnvironment>,
    /// The workspace `.env` file's entries, for `{{process.env.*}}`.
    pub process_env: std::collections::HashMap<String, String>,
    pub history: Vec<crate::domain::history::HistorySummary>,
    /// The saved session, for `restore_settings` and for building the
    /// tabs from its snapshots on the UI thread (`tabs_from_session`):
    /// editors hold `Rc` caches and cannot cross from the background
    /// boot thread.
    pub session: Option<AppSession>,
}

/// The state root for a workspace folder: under the data directory,
/// keyed by the folder — so a workspace folder holds only Bruno
/// workspace files, no `.nyawit/`, exactly as Bruno keeps its state in
/// application data.
pub(crate) fn bruno_state_root(data_dir: &std::path::Path, workspace: &std::path::Path) -> PathBuf {
    nyawit_store::bruno_workspace::state_dir_for(data_dir, workspace)
}

/// Where the active workspace's opened collection folder registry
/// lives: its state directory. Keeping this per-workspace prevents
/// opened collection folders from leaking across unrelated workspaces.
pub(crate) fn collection_registry_dir(
    data_dir: &std::path::Path,
    workspace_dir: &std::path::Path,
) -> PathBuf {
    bruno_state_root(data_dir, workspace_dir)
}

/// Makes `dir` a Bruno workspace folder when it isn't one yet: the
/// `workspace.yml` manifest (listing any collection folders already
/// under `collections/`), plus the `collections/` and `environments/`
/// directories. A fresh default workspace and a folder whose manifest
/// was deleted both land here; an existing manifest is untouched.
pub(crate) fn ensure_bruno_workspace(dir: &std::path::Path, name: &str) -> Result<(), String> {
    if nyawit_store::bruno_workspace::is_workspace(dir) {
        return Ok(());
    }
    for sub in ["collections", "environments"] {
        std::fs::create_dir_all(dir.join(sub))
            .map_err(|e| format!("couldn't create {}: {e}", dir.join(sub).display()))?;
    }
    let mut collections = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir.join("collections")) {
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| nyawit_store::collection_folder::is_collection_folder(path))
            .collect();
        paths.sort();
        for path in paths {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            collections.push(nyawit_store::WorkspaceCollectionRef {
                name,
                path,
                remote: None,
            });
        }
    }
    nyawit_store::bruno_workspace::write_manifest(
        dir,
        &nyawit_store::WorkspaceManifest {
            name: name.to_owned(),
            collections,
            extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
            info_extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
        },
    )
    .map_err(|e| e.to_string())
}

/// Loads the Bruno workspace folder at `dir`: its manifest collections
/// and global environments from their files, plus the registered
/// collection folders beside it. A legacy native workspace migrates to
/// this layout on first writable open. `may_write` is `false` when the
/// workspace registry itself couldn't be loaded: the data opens, but
/// nothing may be saved over a registry nobody could read.
// One boot path for every workspace shape; splitting it is tracked work.
#[allow(clippy::too_many_lines)]
pub(crate) fn load_workspace(
    dir: &std::path::Path,
    name: &str,
    may_write: bool,
    folders: Option<&nyawit_store::CollectionFolderRegistry>,
    state_root: &std::path::Path,
) -> LoadedWorkspace {
    // App state lives outside the workspace folder: migrate any legacy
    // in-folder `.nyawit/` once, then open the store rooted there.
    if state_root != dir
        && let Err(e) = nyawit_store::migrate_local_state(dir, state_root)
    {
        log::warn!("couldn't migrate the local state of {}: {e}", dir.display());
    }
    // Another running Nyawit API, or data from a newer one, opens read-only:
    // two writers would each overwrite the other's session.
    let opened = storage::open_app_data_with_state(dir, state_root);
    let (db, mut storage_error, data_lock, read_only) = match opened {
        Ok(data) => (
            Some(data.store),
            data.read_only.map(|why| why.to_string()),
            Some(data.lock),
            data.read_only,
        ),
        Err(e) => {
            log::error!("couldn't open the store in {}: {e}", dir.display());
            (
                None,
                Some(format!(
                    "Couldn't open the store, so nothing is being saved: {e}"
                )),
                None,
                None,
            )
        }
    };

    let writable = may_write && db.is_some() && storage_error.is_none();
    let mut status_message = None;
    // A legacy native workspace migrates to the Bruno layout on first
    // writable open — native files backed up under `.nyawit/`, then
    // removed — and a folder with no manifest yet becomes a Bruno
    // workspace. The merges below then load everything from folders in
    // this same boot. A failed migration keeps the native files and
    // opens read-only, so nothing is saved over them.
    if writable {
        match nyawit_store::legacy_workspace::migrate(dir) {
            Ok(Some(migration)) => {
                status_message = Some(format!(
                    "Migrated this workspace to Bruno folders ({} collections; native files backed up in {}).",
                    migration.collections,
                    migration.backup.display()
                ));
            }
            Ok(None) => {}
            Err(e) => {
                log::error!(
                    "couldn't migrate the legacy workspace in {}: {e}",
                    dir.display()
                );
                storage_error = Some(format!(
                    "Couldn't migrate this workspace to Bruno folders, so nothing is being saved: {e}"
                ));
            }
        }
        if storage_error.is_none()
            && let Err(e) = ensure_bruno_workspace(dir, name)
        {
            log::error!(
                "couldn't create the Bruno workspace in {}: {e}",
                dir.display()
            );
            storage_error = Some(format!(
                "Couldn't create the workspace files, so nothing is being saved: {e}"
            ));
        }
    }
    let writable = writable && storage_error.is_none();
    let mut collections: Vec<crate::domain::collection::Collection> = Vec::new();
    let mut groups: Vec<crate::domain::group::Group> = Vec::new();
    let mut environments: Vec<crate::domain::environment::AppEnvironment> = Vec::new();
    let mut requests: HashMap<String, Vec<SavedRequest>> = HashMap::new();
    // Bruno-style collection folders registered in the data directory:
    // each holds one collection in OpenCollection format, merged beside
    // the workspace's own, environments included. Folder environments
    // keep their stable ids and are tracked in `folder_environments` so
    // saves write them back to the folder, never to the workspace.
    let mut folder_collections: HashMap<String, PathBuf> = HashMap::new();
    let mut folder_environments: HashMap<String, PathBuf> = HashMap::new();
    // Lazy loading: collection folders read shallow (structure +
    // metadata); folder contents load when opened, request bodies when
    // clicked. `lazy` tracks what is still only metadata.
    let mut lazy = super::lazy::LazyCollections::default();
    if let Some(folders) = folders {
        for info in folders.recent() {
            match nyawit_store::collection_folder::read_shallow(&info.path) {
                Ok(shallow) => {
                    let outcome = shallow.outcome;
                    for env in outcome.environments {
                        if !environments.iter().any(|e| e.id == env.id) {
                            folder_environments.insert(env.id.clone(), info.path.clone());
                            environments.push(env);
                        }
                    }
                    for mut imported in outcome.collections {
                        if collections.iter().any(|c| c.id == imported.collection.id) {
                            continue;
                        }
                        folder_collections
                            .insert(imported.collection.id.clone(), info.path.clone());
                        for group in imported.all_groups() {
                            groups.push(crate::domain::group::Group::from(group));
                        }
                        let bucket = requests.entry(imported.collection.id.clone()).or_default();
                        bucket.append(&mut imported.requests);
                        collect_requests(&mut imported.groups, bucket);
                        lazy.unloaded_groups
                            .extend(shallow.unloaded_groups.iter().cloned());
                        lazy.stub_requests
                            .extend(shallow.stub_requests.iter().cloned());
                        lazy.stub_paths.extend(
                            shallow
                                .stub_paths
                                .iter()
                                .map(|(id, path)| (id.clone(), path.clone())),
                        );
                        lazy.loaded_dirs
                            .entry(imported.collection.id.clone())
                            .or_default()
                            .insert(String::new());
                        if shallow.legacy_bru {
                            lazy.legacy.insert(imported.collection.id.clone());
                        }
                        collections.push(imported.collection);
                    }
                }
                Err(e) => {
                    log::warn!(
                        "couldn't open the collection folder {}: {e}",
                        info.path.display()
                    );
                    status_message = Some(format!(
                        "Couldn't open the collection folder {}: {e}",
                        info.path.display()
                    ));
                }
            }
        }
    }
    // A Bruno workspace folder (`workspace.yml`): the collections its
    // manifest lists, each a folder under it (or wherever its recorded
    // path points), plus the workspace's global environments — merged
    // exactly like registered folders, and written back to those same
    // folders on save.
    if nyawit_store::bruno_workspace::is_workspace(dir) {
        match nyawit_store::bruno_workspace::read_manifest(dir) {
            Ok(manifest) => {
                // Legacy `.bru` folders under `collections/` load even
                // when the manifest does not list them yet — the
                // `.bru` dialog already counts them as part of the
                // project, so opening must actually show them. YAML
                // folders are manifest-driven like Bruno: adopting an
                // unlisted one resurrected a collection the user had
                // just removed (its files stay on disk by design).
                let mut references = manifest.collections.clone();
                if let Ok(entries) = std::fs::read_dir(dir.join("collections")) {
                    let mut unlisted: Vec<PathBuf> = entries
                        .flatten()
                        .map(|entry| entry.path())
                        .filter(|path| {
                            nyawit_store::collection_folder::is_legacy_bru_folder(path)
                                && !references.iter().any(|reference| {
                                    std::fs::canonicalize(&reference.path).ok()
                                        == std::fs::canonicalize(path).ok()
                                })
                        })
                        .collect();
                    unlisted.sort();
                    references.extend(unlisted.into_iter().map(|path| {
                        nyawit_store::WorkspaceCollectionRef {
                            name: String::new(),
                            path,
                            remote: None,
                        }
                    }));
                }
                for reference in &references {
                    let path = &reference.path;
                    let shallow = match nyawit_store::collection_folder::read_shallow(path) {
                        Ok(shallow) => shallow,
                        Err(e) => {
                            // A listed collection that can't be read must
                            // not be saved over by an empty sidebar.
                            log::error!(
                                "couldn't open the collection folder {}: {e}",
                                path.display()
                            );
                            storage_error = Some(format!(
                                "Couldn't load your collections, so nothing is being saved: {e}"
                            ));
                            continue;
                        }
                    };
                    let outcome = shallow.outcome;
                    for env in outcome.environments {
                        if !environments.iter().any(|e| e.id == env.id) {
                            folder_environments.insert(env.id.clone(), path.clone());
                            environments.push(env);
                        }
                    }
                    for mut imported in outcome.collections {
                        if collections.iter().any(|c| c.id == imported.collection.id) {
                            continue;
                        }
                        folder_collections.insert(imported.collection.id.clone(), path.clone());
                        for group in imported.all_groups() {
                            groups.push(crate::domain::group::Group::from(group));
                        }
                        let bucket = requests.entry(imported.collection.id.clone()).or_default();
                        bucket.append(&mut imported.requests);
                        collect_requests(&mut imported.groups, bucket);
                        lazy.unloaded_groups
                            .extend(shallow.unloaded_groups.iter().cloned());
                        lazy.stub_requests
                            .extend(shallow.stub_requests.iter().cloned());
                        lazy.stub_paths.extend(
                            shallow
                                .stub_paths
                                .iter()
                                .map(|(id, path)| (id.clone(), path.clone())),
                        );
                        lazy.loaded_dirs
                            .entry(imported.collection.id.clone())
                            .or_default()
                            .insert(String::new());
                        if shallow.legacy_bru {
                            lazy.legacy.insert(imported.collection.id.clone());
                        }
                        collections.push(imported.collection);
                    }
                }
                for env in nyawit_store::bruno_workspace::global_environments(dir) {
                    if !environments.iter().any(|e| e.id == env.id) {
                        folder_environments.insert(env.id.clone(), dir.to_path_buf());
                        environments.push(env);
                    }
                }
            }
            Err(e) => {
                log::warn!(
                    "couldn't read the Bruno workspace manifest in {}: {e}",
                    dir.display()
                );
                // Like an unreadable collection folder: an empty
                // sidebar must never be saved over the real manifest.
                storage_error = Some(format!(
                    "Couldn't load your collections, so nothing is being saved: {e}"
                ));
                status_message = Some(format!("Couldn't read the workspace manifest: {e}"));
            }
        }
    }
    // Seed the global-scope environment (fixed id "global", the lowest
    // variable layer) when the workspace has no `environments/global.yml`
    // yet. It is registered as a workspace-global environment, so the
    // next persist writes that file; in Bruno it reads as an ordinary
    // environment named "Global".
    if !environments
        .iter()
        .any(|e| e.id == nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID)
    {
        let global = crate::domain::environment::AppEnvironment {
            id: nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID.to_owned(),
            name: nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_NAME.to_owned(),
            variables: HashMap::new(),
            is_active: false,
            var_meta: Default::default(),
            extends: None,
        };
        folder_environments.insert(global.id.clone(), dir.to_path_buf());
        environments.push(global);
    }
    // The active environment this machine last chose, unless the
    // session below names one.
    if let Some(active) = db
        .as_ref()
        .and_then(nyawit_store::FileStore::active_environment)
    {
        for env in &mut environments {
            env.is_active = env.id == active;
        }
    }
    if !environments.iter().any(|e| e.is_active)
        && let Some(first) = environments
            .iter_mut()
            .find(|e| !nyawit_core::domain::environment::is_global_environment(e))
    {
        first.is_active = true;
    }
    let history = db
        .as_ref()
        .map(|db| storage::history_summaries(db, crate::state::sidebar::HISTORY_LISTED))
        .transpose()
        .unwrap_or_else(|e| {
            log::error!("couldn't load the history: {e}");
            status_message = Some(format!("Your history couldn't be loaded: {e}"));
            None
        })
        .unwrap_or_default();
    let mut session: Option<AppSession> = None;
    if let Some(store) = db.as_ref() {
        match storage::load_session(store) {
            Ok(saved) => {
                let stored = storage::session_array_len(store, "$.tabs")
                    .ok()
                    .flatten()
                    .unwrap_or(0);
                let restored = saved.as_ref().map_or(0, |s| s.tabs.len());
                if writable && stored > restored {
                    status_message = Some(keep_session_with_dropped_tabs(store, stored - restored));
                }
                session = saved;
            }
            Err(e) => status_message = Some(keep_unreadable_session(store, &e)),
        }
    }
    let writable = writable && storage_error.is_none();
    let store = db.and_then(|db| {
        Store::spawn(db, writable)
            .map_err(|e| {
                storage_error = Some(format!(
                    "Couldn't start saving, so nothing is being saved: {e}"
                ));
            })
            .ok()
    });

    // The theme must be live before any editor is built below: editors take
    // their colors at construction. `restore_settings` applies the rest.
    if let Some(sess) = &session {
        crate::ui::theme::Palette::set_theme_idx(sess.theme_idx);
    }
    if let Some(sess) = &session
        && let Some(env_id) = &sess.active_env_id
    {
        for env in &mut environments {
            env.is_active = &env.id == env_id;
        }
    }

    // Environment secret values come back from local app data: the
    // environment files carry only the name with `secret: true`, as
    // Bruno writes them, so a restart fills the blanks from the store
    // under the state root — never from the project folder.
    if let Err(e) = nyawit_store::env_secrets::restore(
        state_root,
        dir,
        &mut environments,
        &folder_environments,
        dir,
    ) {
        log::warn!("couldn't restore environment secrets: {e}");
        status_message = Some(format!("Environment secrets couldn't be restored: {e}"));
    }

    // Collection/folder secret values likewise: folders carry names only.
    for collection in &mut collections {
        let owner = folder_collections.get(&collection.id).map_or_else(
            || collection.id.clone(),
            |p| p.to_string_lossy().into_owned(),
        );
        let _ = nyawit_store::collection_secrets::restore_into(
            state_root,
            &owner,
            "",
            &mut collection.defaults.secret_variables,
        );
    }
    {
        // Group -> owning collection, by walking parents.
        let mut owner_of: std::collections::HashMap<String, String> = Default::default();
        for group in &groups {
            let mut current = group;
            let owner = loop {
                if current.parent_is_collection {
                    break folder_collections.get(&current.parent_id).map_or_else(
                        || current.parent_id.clone(),
                        |p| p.to_string_lossy().into_owned(),
                    );
                }
                match groups.iter().find(|g| g.id == current.parent_id) {
                    Some(parent) => current = parent,
                    None => break group.id.clone(),
                }
            };
            owner_of.insert(group.id.clone(), owner);
        }
        for group in &mut groups {
            if let Some(owner) = owner_of.get(&group.id) {
                let _ = nyawit_store::collection_secrets::restore_into(
                    state_root,
                    owner,
                    &group.id,
                    &mut group.defaults.secret_variables,
                );
            }
        }
    }

    // Environment inheritance (`extends`, Bruno-style): flatten each
    // environment against its same-scope siblings — parents first, the
    // child winning. Runtime only; the files keep their `extends` links.
    // Scope is the owning folder (workspace root for native/global envs).
    if environments.len() > 1 {
        let scopes: Vec<String> = environments
            .iter()
            .map(|e| {
                folder_environments.get(&e.id).map_or_else(
                    || dir.to_string_lossy().into_owned(),
                    |p| p.to_string_lossy().into_owned(),
                )
            })
            .collect();
        let snapshot = environments.clone();
        for (idx, env) in environments.iter_mut().enumerate() {
            let candidates: Vec<crate::domain::environment::AppEnvironment> = snapshot
                .iter()
                .zip(&scopes)
                .filter(|(_, scope)| scope.as_str() == scopes[idx].as_str())
                .map(|(candidate, _)| candidate.clone())
                .collect();
            *env = crate::domain::environment::flattened(env, &candidates);
        }
    }
    let process_env = std::fs::read_to_string(dir.join(".env")).map_or_else(
        |_| HashMap::new(),
        |text| crate::domain::environment::parse_dotenv(&text),
    );

    LoadedWorkspace {
        store,
        data_lock,
        read_only,
        storage_error,
        status_message,
        collections,
        folder_collections,
        folder_environments,
        groups,
        requests,
        lazy,
        environments,
        process_env,
        history,
        session,
    }
}

/// Builds the session's tabs (editors included) on the calling thread
/// and relinks them to their files: tabs saved against the legacy
/// format carry UUIDs, identity is the file's place now, and a tab whose
/// saved request no longer exists by id reattaches to the request it
/// matches by name and content — same-named duplicates included.
/// The diff a restored Git diff tab reopens on: the tab carries the
/// file, the diff itself is read again by the next git refresh.
pub(crate) fn restored_git_diff(
    tabs: &crate::state::tabs::TabManager,
) -> Option<crate::state::git::GitFileDiff> {
    tabs.tabs
        .iter()
        .find_map(|tab| tab.git_diff_path.clone())
        .map(crate::state::git::GitFileDiff::loading)
}

pub(crate) fn tabs_from_session(
    requests: &HashMap<String, Vec<SavedRequest>>,
    session: &mut Option<AppSession>,
) -> Option<TabManager> {
    let sess = session.as_mut()?;
    // Lazy startup: only the active tab builds its editors now; the
    // rest keep their texts deferred until first activation.
    let restored: Vec<_> = std::mem::take(&mut sess.tabs)
        .into_iter()
        .map(RequestTabState::from_snapshot_deferred)
        .collect();
    if restored.is_empty() {
        return None;
    }
    let active = sess.active_tab.min(restored.len() - 1);
    let mut tabs = TabManager {
        tabs: restored,
        active,
        closed: Vec::new(),
    };
    for tab in &mut tabs.tabs {
        crate::app::tree::relink_tab(requests, tab);
    }
    tabs.tabs[active].materialize_editors();
    Some(tabs)
}

/// Every request in an imported group tree, depth-first, moved out of
/// the tree: boot discards the tree, so cloning thousands of requests
/// here would only double the load's memory and time.
fn collect_requests(
    groups: &mut [crate::domain::group::ImportedGroup],
    out: &mut Vec<SavedRequest>,
) {
    for group in groups {
        out.append(&mut group.requests);
        collect_requests(&mut group.groups, out);
    }
}

/// The groups belonging to `collection_id`: direct children first, then
/// anything nested under a group already claimed, to a fixpoint.
pub(crate) fn groups_of(
    groups: &[crate::domain::group::Group],
    collection_id: &str,
) -> Vec<crate::domain::group::Group> {
    let mut owned: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut changed = true;
    while changed {
        changed = false;
        for group in groups {
            if owned.contains(&group.id) {
                continue;
            }
            let direct = group.parent_is_collection && group.parent_id == collection_id;
            let nested = !group.parent_is_collection && owned.contains(&group.parent_id);
            if direct || nested {
                owned.insert(group.id.clone());
                changed = true;
            }
        }
    }
    groups
        .iter()
        .filter(|group| owned.contains(&group.id))
        .cloned()
        .collect()
}

/// Writes the current collections and environments back to their
/// folders, incrementally (only changed files): each collection to its
/// own folder in `OpenCollection` YAML, the workspace's global
/// environments to `environments/`. Called on a manual save and on
/// workspace operations that rewrite the tree (switch, git).
/// Stores the current environment secret values in local app data
/// (outside the workspace and collection folders), replacing what
/// these environments held there before. Read-only windows never
/// write: another window owns the data. Failures are logged, not
/// fatal — the project files are already safe either way.
pub(crate) fn sync_env_secrets(state: &AppState) {
    if state.store.as_ref().is_none_or(|store| !store.writable()) {
        return;
    }
    let state_root = bruno_state_root(&state.data_dir, &state.workspace_dir);
    if let Err(e) = nyawit_store::env_secrets::sync(
        &state_root,
        &state.workspace_dir,
        &state.environments,
        &state.folder_environments,
        &state.workspace_dir,
    ) {
        log::warn!("couldn't store environment secrets: {e}");
    }
}

/// Drops a deleted environment's stored secrets. Undo brings the
/// environment back in memory and the next sync stores them again.
pub(crate) fn forget_env_secrets(
    state: &AppState,
    env: &crate::domain::environment::AppEnvironment,
) {
    if state.store.as_ref().is_none_or(|store| !store.writable()) {
        return;
    }
    let state_root = bruno_state_root(&state.data_dir, &state.workspace_dir);
    let owner = state
        .folder_environments
        .get(&env.id)
        .unwrap_or(&state.workspace_dir);
    if let Err(e) = nyawit_store::env_secrets::forget_environment(
        &state_root,
        &state.workspace_dir,
        owner,
        &env.name,
    ) {
        log::warn!("couldn't drop environment secrets: {e}");
    }
}

/// Moves a renamed environment's stored secrets to its new name.
pub(crate) fn rename_env_secrets(state: &AppState, owner: &std::path::Path, old: &str, new: &str) {
    if state.store.as_ref().is_none_or(|store| !store.writable()) {
        return;
    }
    let state_root = bruno_state_root(&state.data_dir, &state.workspace_dir);
    if let Err(e) = nyawit_store::env_secrets::rename_environment(
        &state_root,
        &state.workspace_dir,
        owner,
        old,
        new,
    ) {
        log::warn!("couldn't move environment secrets: {e}");
    }
}

/// Hashing writer for persist fingerprints: serialises straight into
/// the hasher, so fingerprinting a collection allocates nothing like
/// the clones + file writes it lets a blanket persist skip.
struct HashWriter(std::collections::hash_map::DefaultHasher);

impl std::io::Write for HashWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use std::hash::Hasher as _;
        self.0.write(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn fingerprint_of<T: serde::Serialize>(value: &T) -> u64 {
    use std::hash::Hasher as _;
    let mut writer = HashWriter(std::collections::hash_map::DefaultHasher::new());
    let _ = serde_json::to_writer(&mut writer, value);
    writer.0.finish()
}

/// Everything a folder-collection write would put on disk, hashed.
/// Groups are hashed whole (any folder edit invalidates every
/// collection's fingerprint — conservative, and still skips the common
/// save where nothing in the tree changed at all).
fn collection_fingerprint(state: &AppState, collection_id: &str, root: &std::path::Path) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut hasher);
    if let Some(collection) = state.collections.iter().find(|c| c.id == collection_id) {
        fingerprint_of(collection).hash(&mut hasher);
    }
    fingerprint_of(&state.groups).hash(&mut hasher);
    if let Some(requests) = state.requests.get(collection_id) {
        fingerprint_of(requests).hash(&mut hasher);
    }
    let envs: Vec<&crate::domain::environment::AppEnvironment> = state
        .environments
        .iter()
        .filter(|env| {
            state
                .folder_environments
                .get(&env.id)
                .is_some_and(|r| r == root)
        })
        .collect();
    fingerprint_of(&envs).hash(&mut hasher);
    if let Some(dirs) = state.lazy.loaded_dirs.get(collection_id) {
        dirs.hash(&mut hasher);
    }
    let mut stubs: Vec<&String> = state.lazy.stub_requests.iter().collect();
    stubs.sort();
    stubs.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn persist_workspace_folders(state: &mut AppState) {
    if state.store.as_ref().is_none_or(|store| !store.writable()) {
        return;
    }
    sync_env_secrets(state);
    // Folder collections write to their own folders; a conflicted folder
    // is skipped — the user resolves it first — without blocking others.
    let folder_collections: Vec<(String, PathBuf)> = state
        .folder_collections
        .iter()
        .map(|(id, root)| (id.clone(), root.clone()))
        .collect();
    for (collection_id, root) in &folder_collections {
        // A legacy `.bru` collection nobody has touched is not migrated
        // by a blanket persist: migration is the first real save's job.
        // Judged from the folder itself, not the lazy marker: replacing
        // the collection in memory (import, refresh, git sync) drops
        // that marker while the folder on disk is still `.bru`.
        if nyawit_store::collection_folder::is_legacy_bru_folder(root)
            && super::lazy::collection_incomplete(state, collection_id)
        {
            continue;
        }
        // Dirty tracking: a collection whose in-memory form hashes to
        // what the last successful persist wrote is not cloned,
        // conflict-scanned or rewritten. The first persist after boot
        // has no baseline and writes as before.
        let fingerprint = collection_fingerprint(state, collection_id, root);
        if state.persisted_collections.get(collection_id) == Some(&fingerprint) {
            continue;
        }
        if crate::services::vcs::has_conflicts(root) {
            log::warn!(
                "collection folder {} has merge conflicts; not writing over it",
                root.display()
            );
            continue;
        }
        if let Err(e) = write_folder_collection(state, collection_id) {
            log::error!(
                "couldn't write the collection folder {}: {e}",
                root.display()
            );
        }
    }
    // The workspace's global environments live in its own
    // `environments/` folder and write back there.
    if nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir)
        && !crate::services::vcs::has_conflicts(&state.workspace_dir)
    {
        let globals: Vec<crate::domain::environment::AppEnvironment> = state
            .environments
            .iter()
            .filter(|env| state.folder_environments.get(&env.id) == Some(&state.workspace_dir))
            .cloned()
            .collect();
        let fingerprint = fingerprint_of(&globals);
        if state.persisted_global_envs == Some(fingerprint) {
            // Unchanged since the last successful write.
        } else if let Err(e) =
            nyawit_store::bruno_workspace::write_global_environments(&state.workspace_dir, &globals)
        {
            log::error!("couldn't write the workspace environments: {e}");
        } else {
            state.persisted_global_envs = Some(fingerprint);
            state
                .watch_generation
                .set(state.watch_generation.get().wrapping_add(1));
        }
    }
}

/// The group-name chain (root-first) containing `group_id`, or empty
/// for the collection root — the path identity seeds derive from.
pub(crate) fn group_chain(state: &AppState, group_id: Option<&str>) -> Vec<String> {
    let mut chain = Vec::new();
    let mut current = group_id.map(str::to_owned);
    while let Some(id) = current {
        let Some(group) = state.groups.iter().find(|g| g.id == id) else {
            break;
        };
        chain.push(group.name.clone());
        current = (!group.parent_is_collection).then(|| group.parent_id.clone());
    }
    chain.reverse();
    chain
}

/// How many same-named request siblings sort before `sort_order` in the
/// same parent: the occurrence index identity seeds carry.
pub(crate) fn request_occurrence(
    state: &AppState,
    collection_id: &str,
    group_id: Option<&str>,
    name: &str,
    sort_order: i64,
    exclude_id: Option<&str>,
) -> usize {
    state.requests.get(collection_id).map_or(0, |bucket| {
        bucket
            .iter()
            .filter(|r| {
                r.name == name
                    && r.group_id.as_deref() == group_id
                    && r.sort_order < sort_order
                    && Some(r.id.as_str()) != exclude_id
            })
            .count()
    })
}

/// The path-derived id a request in a folder collection reads back
/// with, when its collection is a folder; `None` otherwise.
pub(crate) fn folder_request_id(
    state: &AppState,
    collection_id: &str,
    group_id: Option<&str>,
    name: &str,
    sort_order: i64,
    exclude_id: Option<&str>,
) -> Option<String> {
    let root = state.folder_collections.get(collection_id)?;
    let chain = group_chain(state, group_id);
    let occurrence =
        request_occurrence(state, collection_id, group_id, name, sort_order, exclude_id);
    Some(nyawit_store::collection_folder::request_id(
        root, &chain, name, occurrence,
    ))
}

/// Rewrites every reference to the ids in `map` (old → new) after a
/// rename or move changed where files live: groups, requests, open
/// tabs, tree expansion and the environment editor. Identity is the
/// file's place, so the references follow the file.
pub(crate) fn remap_ids(state: &mut AppState, map: &HashMap<String, String>) {
    if map.is_empty() {
        return;
    }
    let remap = |id: &mut String| {
        if let Some(new) = map.get(id.as_str()) {
            id.clone_from(new);
        }
    };
    for collection in &mut state.collections {
        remap(&mut collection.id);
    }
    for group in &mut state.groups {
        remap(&mut group.id);
        remap(&mut group.parent_id);
    }
    let mut requests = std::mem::take(&mut state.requests);
    for (collection_id, bucket) in requests.drain() {
        let mut collection_id = collection_id;
        remap(&mut collection_id);
        let mut bucket = bucket;
        for request in &mut bucket {
            remap(&mut request.id);
            remap(&mut request.collection_id);
            if let Some(group_id) = &mut request.group_id {
                remap(group_id);
            }
        }
        state.requests.insert(collection_id, bucket);
    }
    for tab in &mut state.tabs.tabs {
        if let Some((collection, request)) = &mut tab.saved_as {
            remap(collection);
            remap(request);
        }
        if let Some(example) = &mut tab.example {
            remap(&mut example.collection_id);
            remap(&mut example.request_id);
        }
    }
    state.sidebar.expanded_examples = state
        .sidebar
        .expanded_examples
        .drain()
        .map(|mut id| {
            remap(&mut id);
            id
        })
        .collect();
    state.sidebar.expanded = state
        .sidebar
        .expanded
        .drain()
        .map(|mut id| {
            remap(&mut id);
            id
        })
        .collect();
    if let Some(id) = &mut state.sidebar.env_editing {
        remap(id);
    }
    if let Some(id) = &mut state.sidebar.coll_editing {
        remap(id);
    }
    for env in &mut state.environments {
        remap(&mut env.id);
    }
    state.folder_collections = state
        .folder_collections
        .drain()
        .map(|(mut id, root)| {
            remap(&mut id);
            (id, root)
        })
        .collect();
    state.folder_environments = state
        .folder_environments
        .drain()
        .map(|(mut id, root)| {
            remap(&mut id);
            (id, root)
        })
        .collect();
    state.lazy.remap(map);
    *state.sidebar.tree_cache.borrow_mut() = Default::default();
}

/// Whether writing into the collection folder at `root` must wait
/// for the `.bru` migration choice, asking through the dialog when
/// it has not been declined this session. Every write path into a
/// collection folder goes through here — the folder save and the
/// direct file operations (new/clone/rename/delete/ignore/save a
/// file) alike — so none of them changes a `.bru` folder the user
/// opened without migrating.
pub(crate) fn bru_write_blocked(
    state: &mut AppState,
    collection_id: &str,
    root: &std::path::Path,
) -> bool {
    if !nyawit_store::collection_folder::is_legacy_bru_folder(root) {
        return false;
    }
    let declined = state.bru_save_declined.iter().any(|known| {
        known == root || std::fs::canonicalize(known).ok() == std::fs::canonicalize(root).ok()
    });
    if !declined
        && state.bru_migration_dialog.is_none()
        && let Some(info) = nyawit_store::collection_folder::legacy_bru_info(root)
    {
        state.bru_migration_dialog = Some(crate::state::workspaces::BruMigrationDialog::Ask {
            folders: vec![crate::state::workspaces::BruFolderSummary::of(info)],
            pending: crate::state::workspaces::BruOpenAction::SaveCollection(
                collection_id.to_owned(),
            ),
        });
    }
    true
}

/// [`bru_write_blocked`] for a direct file operation on
/// `collection_id`, with the status line explaining the refusal.
pub(crate) fn bru_file_op_blocked(state: &mut AppState, collection_id: &str) -> bool {
    let Some(root) = state.folder_collections.get(collection_id).cloned() else {
        return false;
    };
    if bru_write_blocked(state, collection_id, &root) {
        state.status_message = Some(
            "This collection is still .bru; file changes wait for the migration choice".to_owned(),
        );
        return true;
    }
    false
}

/// Writes one Bruno-style collection folder from current state, with its
/// own environments — the write a Save makes, immediately, exactly as
/// Bruno writes the request's file when its tab is saved. Auth values go
/// in as-is: the folder is the collection, with no local overlay holding
/// the real values back. Callers check for merge conflicts first.
pub(crate) fn write_folder_collection(
    state: &mut AppState,
    collection_id: &str,
) -> Result<(), String> {
    let root = state
        .folder_collections
        .get(collection_id)
        .cloned()
        .ok_or_else(|| "not a collection folder".to_string())?;
    // A legacy `.bru` folder opened without migrating never migrates
    // silently on save: the first real write asks, through the
    // migration dialog, and only an agreement migrates (then this
    // write lands in YAML, in-memory edits winning). Refusing keeps
    // the edits in memory and the `.bru` files untouched; a folder
    // whose save-migration was already declined this session is not
    // asked again on every keystroke.
    // Judged from the folder itself, not the lazy marker: an import,
    // refresh or git sync that replaced the collection in memory
    // dropped that marker, and its write must still ask first.
    if bru_write_blocked(state, collection_id, &root) {
        return Err("the folder is still .bru; saving waits for the migration choice".to_owned());
    }
    if state.lazy.legacy.contains(collection_id) {
        super::lazy::ensure_collection(state, collection_id);
    }
    let collection = state
        .collections
        .iter()
        .find(|c| c.id == collection_id)
        .ok_or_else(|| "collection not found".to_string())?
        .clone();
    let groups = groups_of(&state.groups, collection_id);
    // Stubs are not written and their files are preserved: a scoped
    // save manages only the directories that have been loaded.
    let requests: Vec<SavedRequest> =
        state
            .requests
            .get(collection_id)
            .map_or_else(Vec::new, |bucket| {
                bucket
                    .iter()
                    .filter(|r| !state.lazy.stub_requests.contains(&r.id))
                    .cloned()
                    .collect()
            });
    let preserve: std::collections::BTreeSet<String> = state
        .requests
        .get(collection_id)
        .map_or_else(Default::default, |bucket| {
            bucket
                .iter()
                .filter(|r| state.lazy.stub_requests.contains(&r.id))
                .filter_map(|r| state.lazy.stub_paths.get(&r.id).cloned())
                .collect()
        });
    let loaded_dirs = state.lazy.loaded_dirs.get(collection_id).cloned();
    let envs: Vec<crate::domain::environment::AppEnvironment> = state
        .environments
        .iter()
        .filter(|env| state.folder_environments.get(&env.id) == Some(&root))
        .cloned()
        .collect();
    nyawit_store::collection_folder::write_scoped(
        &root,
        &collection,
        &groups,
        &requests,
        Some(&envs),
        nyawit_formats::import::ExportOptions {
            include_secrets: true,
        },
        loaded_dirs.as_ref(),
        &preserve,
    )
    .map_err(|e| e.to_string())?;
    // Re-baseline the folder watcher on what was just written, so our
    // own save is never reported back as an external edit, reload and all.
    state
        .watch_generation
        .set(state.watch_generation.get().wrapping_add(1));
    let fingerprint = collection_fingerprint(state, collection_id, &root);
    state
        .persisted_collections
        .insert(collection_id.to_owned(), fingerprint);
    Ok(())
}

/// Whether `state` may write its Bruno workspace folders.
pub(crate) fn bruno_workspace_writable(state: &AppState) -> bool {
    state
        .store
        .as_ref()
        .is_some_and(crate::app::store::Store::writable)
        && nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir)
}

/// Writes `imported` as a new `OpenCollection` folder under the active Bruno
/// workspace's `collections/`, lists it in `workspace.yml`, registers it in
/// `state.folder_collections`, and reads it back so every id is derived from
/// the folder path rather than any foreign ids from an export file.
pub(crate) fn materialize_folder_collection(
    state: &mut AppState,
    imported: &crate::domain::group::ImportedCollection,
) -> Result<crate::domain::group::ImportedCollection, String> {
    let collection = &imported.collection;
    let groups: Vec<crate::domain::group::Group> = imported
        .all_groups()
        .into_iter()
        .map(crate::domain::group::Group::from)
        .collect();
    let requests: Vec<crate::domain::collection::SavedRequest> =
        imported.all_requests().into_iter().cloned().collect();

    let slug = nyawit_formats::import::bruno::slug(&collection.name);
    let collections_dir = state.workspace_dir.join("collections");
    let mut root = collections_dir.join(&slug);
    let mut suffix = 2;
    while root.exists() {
        root = collections_dir.join(format!("{slug}-{suffix}"));
        suffix += 1;
    }
    let created = nyawit_store::collection_folder::create(&root, &collection.name)
        .and_then(|()| {
            nyawit_store::collection_folder::write(
                &root,
                collection,
                &groups,
                &requests,
                None,
                nyawit_formats::import::ExportOptions {
                    include_secrets: true,
                },
            )
            .map(|_| ())
        })
        .map_err(|e| e.to_string())
        .and_then(|()| {
            let mut manifest = nyawit_store::bruno_workspace::read_manifest(&state.workspace_dir)
                .map_err(|e| e.to_string())?;
            manifest
                .collections
                .push(nyawit_store::WorkspaceCollectionRef {
                    name: collection.name.clone(),
                    path: root.clone(),
                    remote: None,
                });
            nyawit_store::bruno_workspace::write_manifest(&state.workspace_dir, &manifest)
                .map_err(|e| e.to_string())
        });
    if let Err(e) = created {
        // Never leave a half-created folder the manifest doesn't list.
        let _ = std::fs::remove_dir_all(&root);
        return Err(e);
    }
    state
        .watch_generation
        .set(state.watch_generation.get().wrapping_add(1));
    let mut read_back = nyawit_store::collection_folder::read(&root)
        .map_err(|e| e.to_string())?
        .collections
        .into_iter()
        .next()
        .ok_or_else(|| "the new collection folder read back empty".to_owned())?;
    // Import provenance has no place in Bruno's files; it stays in
    // memory (and the local state) with operation ids rekeyed to the
    // folder's path ids.
    if let Some(mut source) = imported.collection.source.clone() {
        let mut renamed = std::collections::HashMap::new();
        let mut seen: std::collections::HashMap<&str, usize> = Default::default();
        for request in imported.all_requests() {
            let occurrence = seen.entry(request.name.as_str()).or_default();
            let matches: Vec<_> = read_back
                .all_requests()
                .into_iter()
                .filter(|r| r.name == request.name)
                .collect();
            if let Some(new) = matches.get(*occurrence) {
                renamed.insert(request.id.clone(), new.id.clone());
            }
            *occurrence += 1;
        }
        source.rekey_operations(&renamed);
        read_back.collection.source = Some(source);
    }
    // Deliberately not registered in `collection_folders`: that registry
    // tracks external folders opened via "Open collection folder…", while this
    // collection lives inside this workspace and `workspace.yml` owns it.
    state
        .folder_collections
        .insert(read_back.collection.id.clone(), root);
    {
        let group_ids = crate::app::tree::groups_under(state, &read_back.collection.id);
        let request_ids: Vec<String> = read_back
            .all_requests()
            .iter()
            .map(|r| r.id.clone())
            .collect();
        state
            .lazy
            .forget_collection(&read_back.collection.id, &group_ids, &request_ids);
    }
    Ok(read_back)
}

/// Build the app state from everything persisted under `data_dir`: the
/// workspace registry, the active workspace's database (collections,
/// history, environments, session) and the git repo registry. Separate
/// from `init` so tests can boot against a scratch dir. Data saved before
/// workspaces existed becomes the `Default` workspace in place.
/// The synchronous full load, for tests and benches; the app itself
/// boots through the background load in `init`.
#[cfg(test)]
pub(crate) fn load(data_dir: PathBuf) -> AppState {
    load_inner(data_dir, true)
}

/// `full` false builds the boot placeholder: registries only, no
/// workspace read, no store, no data lock.
pub(crate) fn load_inner(data_dir: PathBuf, full: bool) -> AppState {
    let (workspaces, registry_error) =
        match nyawit_store::WorkspaceRegistry::load_or_create(&data_dir) {
            Ok(registry) => (registry, None),
            Err(e) => {
                log::error!(
                    "couldn't load the workspace registry in {}: {e}",
                    data_dir.display()
                );
                (
                    nyawit_store::WorkspaceRegistry::fallback(&data_dir),
                    Some(format!(
                        "Couldn't load your workspaces, so nothing is being saved: {e}"
                    )),
                )
            }
        };
    let workspace_dir = workspaces.active_dir();
    // Opened collection folders are scoped per workspace, never shared
    // globally across workspaces.
    let registry_dir = collection_registry_dir(&data_dir, &workspace_dir);
    let collection_folders =
        match nyawit_store::CollectionFolderRegistry::load_or_create(&registry_dir) {
            Ok(registry) => registry,
            Err(e) => {
                log::error!(
                    "couldn't load the collection folder registry in {}: {e}",
                    registry_dir.display()
                );
                nyawit_store::CollectionFolderRegistry::fallback(&registry_dir)
            }
        };
    let state_root = bruno_state_root(&data_dir, &workspace_dir);
    let loaded = if full {
        load_workspace(
            &workspace_dir,
            &workspaces.active().name.clone(),
            registry_error.is_none(),
            Some(&collection_folders),
            &state_root,
        )
    } else {
        LoadedWorkspace {
            store: None,
            data_lock: None,
            read_only: None,
            storage_error: None,
            status_message: None,
            collections: Vec::new(),
            folder_collections: HashMap::new(),
            folder_environments: HashMap::new(),
            groups: Vec::new(),
            requests: HashMap::new(),
            lazy: super::lazy::LazyCollections::default(),
            environments: Vec::new(),
            process_env: HashMap::new(),
            history: Vec::new(),
            session: None,
        }
    };
    let LoadedWorkspace {
        store,
        data_lock,
        storage_error,
        status_message,
        collections,
        folder_collections,
        folder_environments,
        groups,
        requests,
        lazy,
        environments,
        process_env,
        history,
        mut session,
        ..
    } = loaded;
    let tabs = tabs_from_session(&requests, &mut session);
    let git_diff = tabs.as_ref().and_then(restored_git_diff);
    let storage_error = registry_error.or(storage_error);

    let git_repos = if full {
        crate::services::repos::load(&data_dir)
    } else {
        Vec::new()
    };
    let git = if full {
        crate::state::git::GitPanel::load(&data_dir)
    } else {
        crate::state::git::GitPanel::default()
    };
    let git_active_repo = default_git_repo(&collections, &folder_collections, &workspace_dir);

    let cookie_jar = crate::services::http::SharedCookieJar::load(data_dir.join("cookies.json"));
    let mut state = AppState {
        tabs: tabs.unwrap_or_default(),
        chrome: crate::app::Chrome::default(),
        window_prefs: crate::app::WindowPrefs::fresh(),
        sidebar: SidebarState::default(),
        productivity: Default::default(),
        collections,
        groups,
        requests,
        lazy,
        history,
        environments,
        process_env,
        http_client: std::cell::OnceCell::new(),
        workspaces,
        collection_folders,
        folder_collections,
        folder_environments,
        workspace_dir,
        workspace_dialog: None,
        bru_migration_dialog: None,
        bru_without_migration: Vec::new(),
        bru_save_declined: Vec::new(),
        workspace_not_opened: false,
        pending_bru_environments: Vec::new(),
        collab_dialog: None,
        store,
        _data_lock: data_lock,
        data_dir,
        status_message,
        notifications: Vec::new(),
        dismissed_notifications: std::collections::HashSet::new(),
        notifications_fetched: false,
        notifications_loading: false,
        notifications_error: None,
        version_panel_open: false,
        notifications_panel_open: false,
        storage_error,
        close_confirm_tab: None,
        save_failed_tabs: std::collections::HashSet::new(),
        close_confirm_queue: Vec::new(),
        always_open_new_tab: false,
        git_restore_confirm: None,
        spinner_frame: 0,
        cookie_jar,
        cookie_draft: Default::default(),
        global_search: None,
        palette_open: false,
        palette_query: String::new(),
        palette_selected: 0,
        palette_results: Default::default(),
        palette_corpus: None,
        settings_page: None,
        mcp_hosts_drafts: std::collections::HashMap::new(),
        mcp_server_url: None,
        mcp_agent: None,
        extension_enabled: std::collections::BTreeMap::new(),
        extension_grants: std::collections::BTreeMap::new(),
        extension_ui: Default::default(),
        export_dialog_collection: None,
        runner_dialog: None,
        save_dialog: None,
        example_dialog: None,
        git_log: Vec::new(),
        git_status: None,
        git_branch: None,
        git_branches: Vec::new(),
        git_commit_message: String::new(),
        git_remote_input: String::new(),
        git_new_branch: String::new(),
        git_diff,
        git,
        git_repos,
        git_active_repo,
        git_repo_summaries: Vec::new(),
        git_clone_url: String::new(),
        codegen_dialog: None,
        tools_dialog: None,
        import_dialog_open: false,
        importing: false,
        url_import: Default::default(),
        refresh: None,
        git_history_search: String::new(),
        git_user_name: String::new(),
        git_user_email: String::new(),
        pac_url: None,
        pac_url_input: String::new(),
        // Defaults for a first launch; `restore_settings` below overwrites
        // every one of them from a saved session.
        theme_idx: 0,
        panel_split: crate::state::session::default_panel_split(),
        sidebar_width: crate::state::session::default_sidebar_width(),
        horizontal_layout: crate::app::WINDOW_SIZE.width
            >= crate::ui::theme::SIDE_BY_SIDE_MIN_WIDTH,
        ui_scale: crate::state::session::default_ui_scale(),
        #[cfg(feature = "self-update")]
        update: crate::app::UpdateState::Idle,
        #[cfg(feature = "self-update")]
        auto_check_updates: false,
        default_timeout_text: "30000".to_owned(),
        default_timeout_ms: 30_000,
        global_pre_request_editor: iced::widget::text_editor::Content::new(),
        global_test_editor: iced::widget::text_editor::Content::new(),
        tls_options: crate::services::http::TlsOptions::default(),
        keybindings: std::collections::BTreeMap::new(),
        keybinding_drafts: std::collections::BTreeMap::new(),
        keybinding_error: None,
        keybinding_capture: None,
        session_dirty: false,
        boot_loading: !full,
        watch_generation: std::cell::Cell::new(0),
        tree_generation: std::cell::Cell::new(0),
        persisted_collections: std::collections::HashMap::new(),
        persisted_global_envs: None,
        subscription_cache: std::cell::RefCell::new(Default::default()),
        quit_confirm: false,
        quit_pending: false,
        keyboard_modifiers: iced::keyboard::Modifiers::default(),
    };
    if let Some(sess) = &session {
        crate::app::session::restore_settings(&mut state, sess);
    } else if !full {
        // Boot placeholder: paint the first frame in the saved theme
        // (and layout/locale), not the Violet default. The session file
        // is one small JSON read; the workspace itself still loads in
        // the background and `apply` restores everything again. Without
        // this a slow or failed load looked like the app had reset to
        // a black theme with no collections.
        let saved = std::fs::read_to_string(state_root.join(".nyawit/session.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<AppSession>(&text).ok());
        if let Some(sess) = &saved {
            crate::app::session::restore_settings(&mut state, sess);
        }
    }
    state
}

/// Backs up a saved session some of whose tabs this version can't read,
/// before the first save replaces it without them.
fn keep_session_with_dropped_tabs(conn: &FileStore, dropped: usize) -> String {
    let tabs = if dropped == 1 {
        "1 tab"
    } else {
        &format!("{dropped} tabs")
    };
    match storage::back_up_session(conn) {
        Ok(Some(key)) => {
            format!("{tabs} couldn't be restored. The saved session was kept as {key}.")
        }
        Ok(None) => format!("{tabs} couldn't be restored."),
        Err(backup) => format!(
            "{tabs} couldn't be restored, and backing up the saved session failed: {backup}."
        ),
    }
}

/// Backs up a saved session this version can't read, before the first
/// the first save replaces it, and says so in the returned status line.
fn keep_unreadable_session(conn: &FileStore, error: &str) -> String {
    match storage::back_up_session(conn) {
        Ok(Some(key)) => format!(
            "Your tabs couldn't be restored ({error}). The saved session was kept as {key}."
        ),
        Ok(None) => format!("Your tabs couldn't be restored ({error})."),
        Err(backup) => format!(
            "Your tabs couldn't be restored ({error}), and backing up the saved session failed: {backup}."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn default_git_repo_follows_brunos_three_shapes() {
        let dir = TempDir::new("default-git-repo");
        let ws = dir.path().join("api-tim");
        let coll = ws.join("collections/Batamfast");
        std::fs::create_dir_all(&coll).unwrap();
        let collection = crate::domain::collection::Collection::new("Batamfast".to_owned());
        let folders = std::collections::HashMap::from([(collection.id.clone(), coll.clone())]);
        let collections = vec![collection];
        // Collection-level: no workspace .git, collection starts on itself.
        assert!(default_git_repo(&collections, &folders, &ws).starts_with("collection:"));
        // Workspace-level: .git only at the root starts on the workspace.
        std::fs::create_dir_all(ws.join(".git")).unwrap();
        assert_eq!(
            default_git_repo(&collections, &folders, &ws),
            crate::services::repos::WORKSPACE_ID
        );
        // Hybrid: the collection's own .git wins for the first collection.
        std::fs::create_dir_all(coll.join(".git")).unwrap();
        assert!(default_git_repo(&collections, &folders, &ws).starts_with("collection:"));
    }

    #[test]
    fn data_dir_override_and_smoke_delay_parse() {
        assert_eq!(
            data_dir_from(Some("/tmp/nyawit-smoke".into())),
            PathBuf::from("/tmp/nyawit-smoke")
        );
        // Empty means unset: fall back to the platform data dir.
        assert!(data_dir_from(Some(String::new().into())).ends_with("nyawit"));
        assert!(data_dir_from(None).ends_with("nyawit"));
        assert_eq!(
            smoke_exit_delay(Some("1500")),
            Some(std::time::Duration::from_millis(1500))
        );
        assert_eq!(smoke_exit_delay(Some("soon")), None);
        assert_eq!(smoke_exit_delay(None), None);
    }

    /// Boot shows the window before the workspace is read: the
    /// placeholder holds no store or lock (nothing can be saved over the
    /// real data), input is held while it is up, and the background
    /// result then replaces it through `BootLoaded`.
    #[test]
    fn boot_placeholder_holds_input_until_the_background_load_lands() {
        let dir = TempDir::new("boot-placeholder");
        let mut state = load_inner(dir.path().to_path_buf(), false);
        assert!(state.boot_loading);
        assert!(state.store.is_none(), "no store before the load");
        assert!(state._data_lock.is_none(), "no data lock before the load");
        assert!(state.collections.is_empty());

        // Input that would edit the placeholder is held.
        let _ = crate::app::update::update(
            &mut state,
            Message::Sidebar(crate::message::SidebarMsg::NewCollection),
        );
        assert!(state.collections.is_empty(), "held input changed nothing");
        assert!(state.sidebar.folder_dialog.is_none());

        // The background load lands in the boot result slot; BootLoaded
        // swaps it in and clears the loading state.
        let loaded = load_workspace(
            &state.workspace_dir.clone(),
            "Default",
            true,
            Some(&state.collection_folders.clone()),
            &bruno_state_root(dir.path(), &state.workspace_dir.clone()),
        );
        *boot_result().lock().unwrap() = Some(loaded);
        let _ = crate::app::update::update(
            &mut state,
            Message::App(crate::message::AppMsg::BootLoaded),
        );
        assert!(!state.boot_loading, "loading cleared");
        assert!(state.store.is_some(), "the real store is in");
    }

    #[test]
    fn boot_placeholder_paints_the_saved_theme_not_the_default() {
        let dir = TempDir::new("boot-placeholder-theme");
        // First boot creates the workspace + state root layout.
        let state = load_inner(dir.path().to_path_buf(), false);
        let state_root = bruno_state_root(dir.path(), &state.workspace_dir.clone());
        std::fs::create_dir_all(state_root.join(".nyawit")).unwrap();
        std::fs::write(
            state_root.join(".nyawit/session.json"),
            r#"{"tabs":[],"theme_idx":3}"#,
        )
        .unwrap();
        let state = load_inner(dir.path().to_path_buf(), false);
        assert!(state.boot_loading);
        assert_eq!(state.theme_idx, 3, "saved theme, not Violet default");
        assert_eq!(crate::ui::theme::Palette::theme_idx(), 3);
        crate::ui::theme::Palette::set_theme_idx(0);
    }

    #[test]
    fn an_unreadable_session_is_backed_up_before_the_first_save_replaces_it() {
        let dir = TempDir::new("boot-unreadable-session");
        let unreadable = r#"{"tabs": "from a newer version"}"#;
        std::fs::create_dir_all(dir.path().join(".nyawit")).unwrap();
        std::fs::write(dir.path().join(".nyawit/session.json"), unreadable).unwrap();

        let mut state = load(dir.path().to_path_buf());
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.contains("couldn't be restored"), "{status}");
        let key = status
            .split_whitespace()
            .find_map(|word| word.strip_prefix("session_unreadable_"))
            .map(|rest| format!("session_unreadable_{}", rest.trim_end_matches('.')))
            .expect("the status names the backup");

        crate::app::session::persist_session(&mut state);
        let kept = std::fs::read_to_string(
            bruno_state_root(dir.path(), dir.path())
                .join(".nyawit")
                .join(format!("{key}.json")),
        )
        .unwrap();
        assert_eq!(kept, unreadable);
    }

    #[test]
    fn a_second_window_on_the_same_data_is_read_only_and_says_so() {
        let dir = TempDir::new("boot-second-window");
        let mut first = load(dir.path().to_path_buf());
        let second = load(dir.path().to_path_buf());

        assert_eq!(first.storage_error, None);
        let error = second.storage_error.clone().unwrap_or_default();
        assert!(error.contains("already open in another window"), "{error}");
        assert!(!second.store.as_ref().unwrap().writable());
        second.write(vec![nyawit_core::store::Change::PutEnvironment(
            crate::test_support::environments()[0].clone(),
        )]);
        // The first window seeds the global environment at boot, so the
        // workspace holds exactly that one environment file — and
        // nothing the read-only second window tried to write.
        persist_workspace_folders(&mut first);
        let stored = storage::bruno_workspace::global_environments(&first.workspace_dir);
        assert_eq!(
            stored.len(),
            1,
            "the second window can't overwrite the first one's data"
        );
        assert_eq!(
            stored[0].id,
            nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID
        );
    }

    #[test]
    fn the_global_environment_is_seeded_exactly_once() {
        let dir = TempDir::new("boot-global-seed");
        let globals = |state: &AppState| {
            state
                .environments
                .iter()
                .filter(|e| e.id == nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID)
                .count()
        };

        let first = load(dir.path().to_path_buf());
        assert_eq!(
            globals(&first),
            1,
            "a fresh workspace boots with the global scope"
        );
        let seeded =
            nyawit_core::domain::environment::global_environment(&first.environments).unwrap();
        assert_eq!(
            seeded.name,
            nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_NAME
        );
        assert!(!seeded.is_active && seeded.variables.is_empty());
        drop(first);

        // Idempotent across boots, in memory and in the workspace
        // files: the second boot loads the seeded copy (files win
        // there) instead of seeding again.
        let mut second = load(dir.path().to_path_buf());
        assert_eq!(
            globals(&second),
            1,
            "booting again doesn't duplicate the seed"
        );
        persist_workspace_folders(&mut second);
        let stored = storage::bruno_workspace::global_environments(&second.workspace_dir);
        assert_eq!(
            stored
                .iter()
                .filter(|e| e.id == nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID)
                .count(),
            1,
            "the workspace holds one global environment file"
        );
    }

    #[test]
    fn a_session_that_loses_a_tab_on_load_is_backed_up_first() {
        let dir = TempDir::new("boot-dropped-tab");
        let mut saved = serde_json::to_value(crate::test_support::full_session()).unwrap();
        saved["tabs"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"id": "broken", "method": "NOT_A_METHOD"}));
        let conn = storage::open(dir.path()).unwrap();
        nyawit_store::save_session(&conn, &saved).unwrap();
        drop(conn);

        let state = load(dir.path().to_path_buf());

        assert_eq!(state.tabs.tabs.len(), 2, "the readable tabs are restored");
        let status = state.status_message.clone().unwrap_or_default();
        assert!(
            status.starts_with(
                "1 tab couldn't be restored. The saved session was kept as session_unreadable_"
            ),
            "{status}"
        );
    }

    #[test]
    fn a_fresh_data_dir_boots_without_a_status() {
        let dir = TempDir::new("boot-fresh");
        let state = load(dir.path().to_path_buf());
        assert_eq!(state.status_message, None);
        assert_eq!(state.storage_error, None);
    }

    #[test]
    fn a_workspace_that_fails_to_load_opens_read_only() {
        let dir = TempDir::new("boot-bad-workspace");
        let bad = dir.path().join("collections/bad");
        nyawit_store::collection_folder::create(&bad, "Bad").unwrap();
        std::fs::write(bad.join("broken.yml"), "info: [unclosed").unwrap();
        ensure_bruno_workspace(dir.path(), "WS").unwrap();

        let state = load(dir.path().to_path_buf());

        let error = state.storage_error.clone().unwrap_or_default();
        assert!(
            error.starts_with("Couldn't load your collections, so nothing is being saved"),
            "{error}"
        );
        assert!(
            !state.store.as_ref().unwrap().writable(),
            "an empty sidebar can't be saved over the data"
        );
    }

    #[test]
    fn history_with_unreadable_lines_still_boots() {
        let dir = TempDir::new("boot-bad-history");
        std::fs::create_dir_all(dir.path().join(".nyawit")).unwrap();
        std::fs::write(dir.path().join(".nyawit/history.jsonl"), "{not json").unwrap();
        let state = load(dir.path().to_path_buf());
        assert_eq!(state.storage_error, None);
        assert_eq!(state.status_message, None);
    }

    #[test]
    fn a_database_that_cannot_open_is_reported_and_nothing_claims_to_save() {
        let dir = TempDir::new("boot-no-db");
        let blocked = dir.path().join("a-file-not-a-dir");
        std::fs::write(&blocked, b"").unwrap();
        let mut state = load(blocked);
        assert!(state.store.is_none());
        assert!(
            state
                .storage_error
                .as_deref()
                .is_some_and(|e| e.contains("nothing is being saved"))
        );

        state
            .tabs
            .active_tab_mut()
            .set_url("https://example.com".to_owned());
        state.tabs.active_tab_mut().modified = true;
        let _ = crate::app::update::update(
            &mut state,
            crate::message::Message::Request(crate::message::RequestMsg::SaveRequest),
        );
        let _ = crate::app::update::update(
            &mut state,
            crate::message::Message::SaveDialog(crate::message::SaveDialogMsg::Confirm),
        );
        assert!(state.tabs.active_tab().modified, "still unsaved");
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.starts_with("Couldn't save"))
        );
    }

    #[test]
    fn a_failed_write_keeps_the_save_pending_and_says_so() {
        let dir = TempDir::new("boot-read-only");
        let mut state = load(dir.path().to_path_buf());
        // Session writes and workspace writes both fail from here on: the
        // session path and the secrets file path are directories, so the
        // atomic rename onto them fails.
        let state_root = bruno_state_root(dir.path(), dir.path());
        std::fs::create_dir_all(state_root.join(".nyawit/session.json")).unwrap();

        state.session_dirty = true;
        crate::app::session::persist_session(&mut state);
        crate::app::settle(&mut state, Task::none());
        assert!(state.session_dirty, "the next manual save retries");
        assert!(
            state
                .storage_error
                .as_deref()
                .is_some_and(|m| m.starts_with("Couldn't save"))
        );

        state.tabs.active_tab_mut().modified = true;
        let _ = crate::app::update::update(
            &mut state,
            crate::message::Message::Request(crate::message::RequestMsg::SaveRequest),
        );
        let task = crate::app::update::update(
            &mut state,
            crate::message::Message::SaveDialog(crate::message::SaveDialogMsg::Confirm),
        );
        crate::app::settle(&mut state, task);
        // The request itself saves into its collection folder even
        // while the local session state cannot be written.
        assert!(!state.tabs.active_tab().modified);
        assert!(state.session_dirty, "the session save stays pending");
    }

    /// A Bruno-style folder registered in the data dir merges its
    /// collection beside the workspace's own at load, and a save writes
    /// its edits back to the folder — never into the workspace files.
    #[test]
    fn a_registered_collection_folder_merges_at_load_and_saves_to_its_own_folder() {
        let dir = TempDir::new("boot-collection-folder");
        let data_dir = dir.path().join("data");
        let folder = dir.path().join("shared").join("demo");
        nyawit_store::collection_folder::create(&folder, "Demo").unwrap();
        std::fs::write(
            folder.join("login.yml"),
            "info:\n  name: Login\n  type: http\n  seq: 1\n\nhttp:\n  method: POST\n  url: https://x.io/login\n",
        )
        .unwrap();
        let mut registry = nyawit_store::CollectionFolderRegistry::load_or_create(
            &bruno_state_root(&data_dir, &data_dir),
        )
        .unwrap();
        registry.open(&folder, "Demo").unwrap();
        drop(registry);

        let mut state = load(data_dir.clone());
        let collection = state
            .collections
            .iter()
            .find(|c| c.name == "Demo")
            .expect("the folder's collection merged at load")
            .clone();
        assert_eq!(
            state.folder_collections.get(&collection.id),
            Some(&folder),
            "the collection is known to live in the folder"
        );
        let request_id = {
            let requests = state.requests.get(&collection.id).expect("bucket");
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].name, "Login");
            requests[0].id.clone()
        };

        // An in-memory edit saved through the usual path lands in the
        // folder's YAML and nowhere in the workspace files. The request
        // loads in full first, as clicking it would.
        crate::app::lazy::load_request(&mut state, &request_id);
        state.requests.get_mut(&collection.id).unwrap()[0].url = "https://x.io/changed".to_owned();
        persist_workspace_folders(&mut state);
        let text = std::fs::read_to_string(folder.join("login.yml")).unwrap();
        assert!(text.contains("x.io/changed"), "folder updated: {text}");
        assert!(
            !yaml_files(&state.workspace_dir).contains("x.io/changed"),
            "the workspace files must not gain a copy of the folder's request"
        );
        assert!(
            !yaml_files(&state.workspace_dir).contains("Login"),
            "nor the folder collection itself"
        );

        // Rebooting reads the edited folder back under the same ids.
        let rebooted = load(data_dir);
        let again = rebooted.requests.get(&collection.id).expect("bucket");
        assert_eq!(again[0].id, request_id);
        assert_eq!(again[0].url, "https://x.io/changed");
    }

    /// A folder's environments merge at load beside the workspace's, an
    /// edit saves back to the folder's `environments/`, and the store
    /// path never writes a shadow copy into the workspace files.
    #[test]
    fn a_folders_environments_merge_and_save_back_to_the_folder() {
        let dir = TempDir::new("boot-folder-env");
        let data_dir = dir.path().join("data");
        let folder = dir.path().join("shared").join("demo");
        nyawit_store::collection_folder::create(&folder, "Demo").unwrap();
        std::fs::write(
            folder.join("login.yml"),
            "info:\n  name: Login\n  type: http\n  seq: 1\n\nhttp:\n  method: POST\n  url: \"{{baseUrl}}/login\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(folder.join("environments")).unwrap();
        std::fs::write(
            folder.join("environments/dev.yml"),
            "name: dev\nvariables:\n  - name: baseUrl\n    value: https://dev.example\n",
        )
        .unwrap();
        let mut registry = nyawit_store::CollectionFolderRegistry::load_or_create(
            &bruno_state_root(&data_dir, &data_dir),
        )
        .unwrap();
        registry.open(&folder, "Demo").unwrap();
        drop(registry);

        let mut state = load(data_dir);
        let env = state
            .environments
            .iter()
            .find(|e| e.name == "dev")
            .expect("the folder environment merged")
            .clone();
        assert_eq!(
            state.folder_environments.get(&env.id),
            Some(&folder),
            "the environment is known to live in the folder"
        );

        // The store path drops folder-environment writes…
        let mut edited = env.clone();
        edited
            .variables
            .insert("baseUrl".to_owned(), "https://changed.example".to_owned());
        state.write(vec![nyawit_core::store::Change::PutEnvironment(
            edited.clone(),
        )]);
        let _ = state.db();
        assert!(
            !yaml_files(&state.workspace_dir).contains("changed.example"),
            "no shadow copy in the workspace files"
        );

        // …and the save path writes it back to the folder.
        if let Some(env) = state.environments.iter_mut().find(|e| e.name == "dev") {
            env.variables
                .insert("baseUrl".to_owned(), "https://changed.example".to_owned());
        }
        persist_workspace_folders(&mut state);
        let text = std::fs::read_to_string(folder.join("environments/dev.yml")).unwrap();
        assert!(
            text.contains("changed.example"),
            "folder env updated: {text}"
        );
        assert!(
            !yaml_files(&state.workspace_dir).contains("changed.example"),
            "still nothing in the workspace files"
        );
    }

    /// A collection folder environment's secret: the value set in the
    /// app persists in local app data keyed to that folder, the
    /// folder's environment file keeps only the name, and a restart
    /// restores the value.
    #[test]
    fn a_folder_environments_secret_survives_restart_outside_the_folder() {
        let dir = TempDir::new("boot-folder-env-secret");
        let data_dir = dir.path().join("data");
        let folder = dir.path().join("shared").join("demo");
        nyawit_store::collection_folder::create(&folder, "Demo").unwrap();
        std::fs::create_dir_all(folder.join("environments")).unwrap();
        std::fs::write(
            folder.join("environments/dev.yml"),
            "name: dev\nvariables:\n  - name: apiKey\n    secret: true\n",
        )
        .unwrap();
        let mut registry = nyawit_store::CollectionFolderRegistry::load_or_create(
            &bruno_state_root(&data_dir, &data_dir),
        )
        .unwrap();
        registry.open(&folder, "Demo").unwrap();
        drop(registry);

        let mut state = load(data_dir.clone());
        let env = state
            .environments
            .iter_mut()
            .find(|e| e.name == "dev")
            .expect("the folder environment merged");
        assert_eq!(env.variables["apiKey"], "", "no value yet on this machine");
        env.variables
            .insert("apiKey".to_owned(), "folder-s3cret".to_owned());
        persist_workspace_folders(&mut state);

        let text = std::fs::read_to_string(folder.join("environments/dev.yml")).unwrap();
        assert!(!text.contains("folder-s3cret"), "{text}");
        assert!(text.contains("secret: true"), "{text}");
        let stored = nyawit_store::env_secrets::load(&bruno_state_root(
            &state.data_dir,
            &state.workspace_dir,
        ))
        .unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].owner, folder.to_string_lossy().replace('\\', "/"));

        drop(state);
        let rebooted = load(data_dir);
        let env = rebooted
            .environments
            .iter()
            .find(|e| e.name == "dev")
            .expect("the folder environment after restart");
        assert_eq!(env.variables["apiKey"], "folder-s3cret");
    }

    /// Converting a workspace-native collection writes its folder,
    /// registers it, and removes the workspace copy; the reload reads
    /// it back from the folder.
    #[test]
    fn converting_a_workspace_collection_moves_it_into_a_folder() {
        let dir = TempDir::new("convert-collection");
        let data_dir = dir.path().join("data");
        let mut state = load(data_dir.clone());
        let mut collection = crate::domain::collection::Collection::new("ConvertMe".to_owned());
        let old_id = collection.id.clone();
        let mut request =
            SavedRequest::new_in_group(old_id.clone(), None, "ConvertMeReq".to_owned(), 0);
        request.url = "https://x.io/convert".to_owned();
        state
            .requests
            .entry(old_id.clone())
            .or_default()
            .push(request);
        state.collections.push(collection.clone());
        collection.name = "ConvertMe".to_owned();

        let parent = dir.path().join("converted");
        let _ = crate::app::update::update(
            &mut state,
            crate::message::Message::Workspace(
                crate::message::WorkspaceMsg::CollectionConvertPicked(Some(parent.clone())),
            ),
        );

        let folder = parent.join("convertme");
        assert!(
            folder.join("convertmereq.yml").is_file(),
            "folder file written"
        );
        let text = std::fs::read_to_string(folder.join("convertmereq.yml")).unwrap();
        assert!(text.contains("ConvertMeReq"), "{text}");

        let converted = state
            .collections
            .iter()
            .find(|c| c.name == "ConvertMe")
            .expect("still listed, now from the folder");
        assert_eq!(state.folder_collections.get(&converted.id), Some(&folder));
        assert_ne!(converted.id, old_id, "the folder read rekeys the id");
        assert_eq!(state.requests[&converted.id][0].name, "ConvertMeReq");
        assert!(
            !yaml_files(&state.workspace_dir).contains("ConvertMeReq"),
            "the workspace copy is gone"
        );
        assert!(
            state
                .collection_folders
                .recent()
                .iter()
                .any(|f| f.path == folder),
            "and the folder is registered"
        );
    }

    /// The text of every YAML file a workspace folder holds, for asserting
    /// that stripped values never reached disk.
    fn yaml_files(dir: &std::path::Path) -> String {
        fn walk(dir: &std::path::Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n != ".nyawit") {
                        walk(&path, out);
                    }
                } else if path.extension().is_some_and(|e| e == "yaml" || e == "yml") {
                    out.push_str(&std::fs::read_to_string(&path).unwrap());
                }
            }
        }
        let mut out = String::new();
        walk(dir, &mut out);
        out
    }

    #[test]
    fn a_legacy_native_workspace_migrates_at_boot_with_a_backup() {
        let dir = TempDir::new("boot-legacy-migration");
        let collection_dir = dir.path().join("collections/payments-api-col1");
        std::fs::create_dir_all(&collection_dir).unwrap();
        std::fs::write(
            dir.path().join("workspace.nyawit.yaml"),
            "nyawit: 1\nkind: workspace\nname: Team\n",
        )
        .unwrap();
        std::fs::write(
            collection_dir.join("collection.nyawit.yaml"),
            "nyawit: 1\nkind: collection\nid: col-1\nname: Payments API\ncreated_at: 7\n",
        )
        .unwrap();
        std::fs::write(
            collection_dir.join("ping.nyawit.yaml"),
            "nyawit: 1\nkind: request\nid: req-1\ncollection_id: col-1\nsort_order: 1\nname: Ping\nmethod: Get\nurl: https://api.example/ping\nheaders: []\nparams: []\nbody: ''\nbody_type: None\nauth_type: None\nbearer_token: ''\nbasic_user: ''\nbasic_pass: ''\napi_key_name: ''\napi_key_value: ''\napi_key_location: Header\nform_data_fields: []\ncookie_string: ''\ncookies: []\npre_request_script: ''\ntest_script: ''\n",
        )
        .unwrap();

        let state = load(dir.path().to_path_buf());
        assert_eq!(state.storage_error, None);
        assert_eq!(state.collections.len(), 1);
        assert_eq!(state.collections[0].name, "Payments API");
        assert_eq!(state.requests.values().flatten().count(), 1);
        assert!(nyawit_store::bruno_workspace::is_workspace(dir.path()));
        assert!(!collection_dir.exists());
        let backups: Vec<_> = std::fs::read_dir(dir.path().join(".nyawit"))
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("native-backup-")
            })
            .collect();
        assert_eq!(backups.len(), 1, "one migration backup");
        assert!(
            backups[0]
                .path()
                .join("collections/payments-api-col1/ping.nyawit.yaml")
                .is_file()
        );
        let files = yaml_files(dir.path());
        assert!(files.contains("Ping"), "{files}");
        assert!(!files.contains("req-1"), "no legacy id in Bruno files");
    }
}
