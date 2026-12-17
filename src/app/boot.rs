use std::collections::HashMap;
use std::path::PathBuf;

use iced::Task;
use nyawit_core::store::Workspace;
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
pub(crate) fn data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("nyawit")
}

pub(crate) fn init() -> (AppState, Task<Message>) {
    let state = load(data_dir());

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
    let boot_task = Task::batch([
        update_check,
        crate::app::update::git_branch_task(&state),
        crate::app::update::git_default_identity_task(),
    ]);

    let frame_task = if state.window_prefs.system_title_bar && !cfg!(target_os = "macos") {
        crate::app::update::window_decorations_toggle()
    } else {
        Task::none()
    };
    (state, Task::batch([boot_task, frame_task]))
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
    pub environments: Vec<crate::domain::environment::AppEnvironment>,
    /// The workspace `.env` file's entries, for `{{process.env.*}}`.
    pub process_env: std::collections::HashMap<String, String>,
    pub history: Vec<crate::domain::history::HistorySummary>,
    /// The session's tabs; `None` when it saved none, so the caller starts
    /// with a fresh tab.
    pub tabs: Option<TabManager>,
    /// The saved session, for `restore_settings`; its tabs are already
    /// taken into `tabs`.
    pub session: Option<AppSession>,
}

/// The state root for a Bruno workspace folder: under the data
/// directory, keyed by the folder — so a Bruno workspace folder holds
/// only workspace files, no `.nyawit/`. Native workspaces keep their
/// state in-folder (returns `None`).
pub(crate) fn bruno_state_root(
    data_dir: &std::path::Path,
    workspace: &std::path::Path,
) -> Option<std::path::PathBuf> {
    nyawit_store::bruno_workspace::is_workspace(workspace)
        .then(|| nyawit_store::bruno_workspace::state_dir_for(data_dir, workspace))
}

/// Where the active workspace's opened collection folder registry lives:
/// under its Bruno state directory when it is a Bruno workspace, or in
/// the workspace directory itself for a legacy/default native workspace.
/// Keeping this per-workspace prevents opened collection folders from
/// leaking across unrelated workspaces.
pub(crate) fn collection_registry_dir(
    data_dir: &std::path::Path,
    workspace_dir: &std::path::Path,
) -> PathBuf {
    bruno_state_root(data_dir, workspace_dir).unwrap_or_else(|| workspace_dir.to_path_buf())
}

/// Loads the workspace whose database lives in `dir`. `may_write` is
/// `false` when the workspace registry itself couldn't be loaded: the data
/// opens, but nothing may be saved over a registry nobody could read.
// One boot path for every workspace shape; splitting it is tracked work.
#[allow(clippy::too_many_lines)]
pub(crate) fn load_workspace(
    dir: &std::path::Path,
    may_write: bool,
    folders: Option<&nyawit_store::CollectionFolderRegistry>,
    state_root: Option<&std::path::Path>,
) -> LoadedWorkspace {
    // A Bruno workspace keeps its app state outside its folder (the
    // folder is pure workspace files): migrate any legacy in-folder
    // `.nyawit/` once, then open the store rooted there.
    if let Some(state_root) = state_root
        && state_root != dir
        && let Err(e) = nyawit_store::migrate_local_state(dir, state_root)
    {
        log::warn!("couldn't migrate the local state of {}: {e}", dir.display());
    }
    // Another running Nyawit API, or data from a newer one, opens read-only:
    // two writers would each overwrite the other's session.
    let opened = match state_root {
        Some(state_root) => storage::open_app_data_with_state(dir, state_root),
        None => storage::open_app_data(dir),
    };
    let (mut db, mut storage_error, data_lock, read_only) = match opened {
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

    // Read before the store thread starts, in one snapshot: the first frame
    // waits on it either way. A workspace that didn't load opens read-only,
    // so saving can't overwrite what is still on disk.
    let workspace = db
        .as_ref()
        .map(nyawit_core::store::WorkspaceStore::load_workspace)
        .transpose()
        .unwrap_or_else(|e| {
            log::error!("couldn't load the workspace: {e}");
            storage_error = Some(format!(
                "Couldn't load your collections, so nothing is being saved: {e}"
            ));
            None
        });
    let writable = may_write && db.is_some() && storage_error.is_none();
    let Workspace {
        mut collections,
        mut groups,
        requests: saved_requests,
        mut environments,
    } = workspace.unwrap_or_default();
    // Seed the global-scope environment (fixed id "global", the lowest
    // variable layer) once, so the scope is usable from the UI: new
    // environments always get fresh UUIDs. Only a writable workspace is
    // seeded — a read-only window loads the seeded copy the first window
    // wrote, or none. A failed write only loses the seed for this boot
    // (it is retried next time); boot never fails over it. Seeding runs
    // after the file sync above, which replaces `environments` wholesale
    // when files exist, so the seed lands in the list the app actually
    // uses and is written through to both stores before the store thread
    // starts (the database directly, the files incrementally).
    if writable
        && !environments
            .iter()
            .any(|e| e.id == nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID)
    {
        seed_global_environment(&mut db, &mut environments);
    }
    let mut requests: HashMap<String, Vec<SavedRequest>> = collections
        .iter()
        .map(|c| (c.id.clone(), Vec::new()))
        .collect();
    for request in saved_requests {
        if let Some(bucket) = requests.get_mut(&request.collection_id) {
            bucket.push(request);
        }
    }

    let mut status_message = None;
    // A legacy native workspace converts to Bruno folders on first
    // writable open: each collection becomes a folder under
    // `collections/`, environments become workspace globals, and a
    // `workspace.yml` manifest is written — the merges below then load
    // everything from those folders in this same boot. The native files
    // stay on disk untouched as the fallback; a failed conversion keeps
    // the native workspace exactly as it was.
    if writable
        && nyawit_store::file_workspace::FileWorkspace::is_workspace(dir)
        && !nyawit_store::bruno_workspace::is_workspace(dir)
        && !collections.is_empty()
    {
        match convert_native_workspace(dir, &collections, &groups, &requests, &environments) {
            Ok(()) => {
                collections.clear();
                groups.clear();
                requests.clear();
                environments.clear();
                status_message = Some(
                    "Converted this workspace to Bruno folders (workspace.yml written; the old native files are kept)."
                        .to_owned(),
                );
            }
            Err(e) => {
                log::warn!(
                    "couldn't convert the native workspace in {}: {e}",
                    dir.display()
                );
            }
        }
    }
    // Bruno-style collection folders registered in the data directory:
    // each holds one collection in OpenCollection format, merged beside
    // the workspace's own, environments included. Folder environments
    // keep their stable ids and are tracked in `folder_environments` so
    // saves write them back to the folder, never to the workspace.
    let mut folder_collections: HashMap<String, PathBuf> = HashMap::new();
    let mut folder_environments: HashMap<String, PathBuf> = HashMap::new();
    if let Some(folders) = folders {
        for info in folders.recent() {
            match nyawit_store::collection_folder::read(&info.path) {
                Ok(outcome) => {
                    for env in outcome.environments {
                        if !environments.iter().any(|e| e.id == env.id) {
                            folder_environments.insert(env.id.clone(), info.path.clone());
                            environments.push(env);
                        }
                    }
                    for imported in outcome.collections {
                        if collections.iter().any(|c| c.id == imported.collection.id) {
                            continue;
                        }
                        folder_collections
                            .insert(imported.collection.id.clone(), info.path.clone());
                        requests
                            .entry(imported.collection.id.clone())
                            .or_default()
                            .extend(imported.requests.iter().cloned());
                        let mut folder_requests = Vec::new();
                        collect_requests(&imported.groups, &mut folder_requests);
                        if let Some(bucket) = requests.get_mut(&imported.collection.id) {
                            bucket.extend(folder_requests);
                        }
                        for group in imported.all_groups() {
                            groups.push(crate::domain::group::Group::from(group));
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
                for reference in &manifest.collections {
                    let path = &reference.path;
                    let Ok(outcome) = nyawit_store::collection_folder::read(path) else {
                        continue;
                    };
                    for env in outcome.environments {
                        if !environments.iter().any(|e| e.id == env.id) {
                            folder_environments.insert(env.id.clone(), path.clone());
                            environments.push(env);
                        }
                    }
                    for imported in outcome.collections {
                        if collections.iter().any(|c| c.id == imported.collection.id) {
                            continue;
                        }
                        folder_collections.insert(imported.collection.id.clone(), path.clone());
                        requests
                            .entry(imported.collection.id.clone())
                            .or_default()
                            .extend(imported.requests.iter().cloned());
                        let mut folder_requests = Vec::new();
                        collect_requests(&imported.groups, &mut folder_requests);
                        if let Some(bucket) = requests.get_mut(&imported.collection.id) {
                            bucket.extend(folder_requests);
                        }
                        for group in imported.all_groups() {
                            groups.push(crate::domain::group::Group::from(group));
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
                status_message = Some(format!("Couldn't read the workspace manifest: {e}"));
            }
        }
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
    let mut tabs = None;
    if let Some(sess) = session.as_mut() {
        let restored: Vec<_> = std::mem::take(&mut sess.tabs)
            .into_iter()
            .map(RequestTabState::from_snapshot)
            .collect();
        if !restored.is_empty() {
            let active = sess.active_tab.min(restored.len() - 1);
            tabs = Some(TabManager {
                tabs: restored,
                active,
            });
        }
        if let Some(env_id) = &sess.active_env_id {
            for env in &mut environments {
                env.is_active = &env.id == env_id;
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
        environments,
        process_env,
        history,
        tabs,
        session,
    }
}

/// Creates the global-scope environment in the database and the workspace
fn seed_global_environment(
    db: &mut Option<FileStore>,
    environments: &mut Vec<crate::domain::environment::AppEnvironment>,
) {
    use nyawit_core::domain::environment::{GLOBAL_ENVIRONMENT_ID, GLOBAL_ENVIRONMENT_NAME};
    use nyawit_core::store::WorkspaceStore as _;

    let global = crate::domain::environment::AppEnvironment {
        id: GLOBAL_ENVIRONMENT_ID.to_owned(),
        name: GLOBAL_ENVIRONMENT_NAME.to_owned(),
        variables: std::collections::HashMap::new(),
        is_active: false,
        var_meta: Default::default(),
        extends: None,
    };
    match db
        .as_mut()
        .map(|db| db.apply(&[nyawit_core::store::Change::PutEnvironment(global.clone())]))
    {
        Some(Ok(())) => {
            let at = environments
                .iter()
                .position(|e| e.name > global.name)
                .unwrap_or(environments.len());
            environments.insert(at, global);
        }
        Some(Err(e)) => log::warn!("couldn't seed the global environment: {e}"),
        None => log::warn!("couldn't seed the global environment: no store"),
    }
}

/// Every request in an imported group tree, depth-first.
fn collect_requests(groups: &[crate::domain::group::ImportedGroup], out: &mut Vec<SavedRequest>) {
    for group in groups {
        out.extend(group.requests.iter().cloned());
        collect_requests(&group.groups, out);
    }
}

/// Writes a loaded native workspace out as Bruno folders plus a
/// `workspace.yml` manifest and global environments — the one-time
/// conversion the boot path runs for a legacy workspace (see the call
/// site). Native files are left exactly as they were.
fn convert_native_workspace(
    dir: &std::path::Path,
    collections: &[crate::domain::collection::Collection],
    groups: &[crate::domain::group::Group],
    requests: &HashMap<String, Vec<SavedRequest>>,
    environments: &[crate::domain::environment::AppEnvironment],
) -> Result<(), String> {
    let name = dir.file_name().map_or_else(
        || "Workspace".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    nyawit_store::bruno_workspace::create(dir, &name).map_err(|e| e.to_string())?;
    let mut listed = Vec::new();
    for collection in collections {
        let folder = dir
            .join("collections")
            .join(nyawit_formats::import::bruno::slug(&collection.name));
        nyawit_store::collection_folder::create(&folder, &collection.name)
            .map_err(|e| e.to_string())?;
        let bucket = requests.get(&collection.id).cloned().unwrap_or_default();
        let own_groups = groups_of(groups, &collection.id);
        nyawit_store::collection_folder::write(
            &folder,
            collection,
            &own_groups,
            &bucket,
            Some(&[]),
            nyawit_formats::import::ExportOptions {
                include_secrets: true,
            },
        )
        .map_err(|e| e.to_string())?;
        listed.push(nyawit_store::bruno_workspace::WorkspaceCollectionRef {
            name: collection.name.clone(),
            path: folder,
            remote: None,
        });
    }
    nyawit_store::bruno_workspace::write_global_environments(dir, environments)
        .map_err(|e| e.to_string())?;
    let manifest = nyawit_store::bruno_workspace::WorkspaceManifest {
        name,
        collections: listed,
        extra: serde_yaml::Value::Mapping(serde_yaml::Mapping::default()),
        info_extra: serde_yaml::Value::Mapping(serde_yaml::Mapping::default()),
    };
    nyawit_store::bruno_workspace::write_manifest(dir, &manifest).map_err(|e| e.to_string())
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

/// Writes the current collections/environments back to their files,
/// incrementally (only changed files): workspace-native collections to
/// the workspace folder's YAML, Bruno-style folder collections to their
/// own folders in `OpenCollection` format. Called on a manual save and
/// on workspace operations that rewrite the tree (switch, git).
pub(crate) fn persist_file_workspace(state: &AppState) {
    if state.store.as_ref().is_none_or(|store| !store.writable()) {
        return;
    }
    // Never overwrite conflicted files from the database snapshot: the
    // user resolves them first (workspace menu → Resolve merge conflicts).
    let workspace_conflicted = crate::services::vcs::has_conflicts(&state.workspace_dir)
        || state.collections.iter().any(|c| {
            !state.folder_collections.contains_key(&c.id)
                && crate::services::vcs::has_conflicts(&state.workspace_dir.join(
                    nyawit_store::file_workspace::collection_rel_dir(&c.name, &c.id),
                ))
        });
    // A Bruno workspace folder holds OpenCollection folders, not native
    // workspace files: the native sync below would write its own format
    // (and manifest) into a folder Bruno owns, so a Bruno-only workspace
    // skips it — its collections write through their folders instead.
    let bruno_only_workspace = nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir)
        && !nyawit_store::file_workspace::FileWorkspace::is_workspace(&state.workspace_dir);
    if workspace_conflicted {
        log::warn!("workspace files have merge conflicts; not writing over them");
    } else if bruno_only_workspace {
        log::debug!("Bruno workspace: skipping the native workspace sync");
    } else {
        let native: Vec<&crate::domain::collection::Collection> = state
            .collections
            .iter()
            .filter(|c| !state.folder_collections.contains_key(&c.id))
            .collect();
        let native_groups: Vec<crate::domain::group::Group> = native
            .iter()
            .flat_map(|c| groups_of(&state.groups, &c.id))
            .collect();
        let requests: Vec<SavedRequest> = state
            .requests
            .iter()
            .filter(|(collection_id, _)| !state.folder_collections.contains_key(*collection_id))
            .flat_map(|(_, bucket)| bucket.iter().cloned())
            .collect();
        let native_collections: Vec<crate::domain::collection::Collection> =
            native.iter().map(|c| (*c).clone()).collect();
        let native_envs: Vec<crate::domain::environment::AppEnvironment> = state
            .environments
            .iter()
            .filter(|env| !state.folder_environments.contains_key(&env.id))
            .cloned()
            .collect();
        let result = nyawit_store::file_workspace::FileWorkspace::open(
            &state.workspace_dir,
            state.workspaces.active().name.as_str(),
        )
        .and_then(|mut files| {
            files.sync_from(&native_collections, &native_groups, &requests, &native_envs)
        });
        if let Err(e) = result {
            log::error!(
                "couldn't write the workspace files in {}: {e}",
                state.workspace_dir.display()
            );
        } else {
            // Our own writes re-baseline the watcher: its next baseline
            // is taken from the files as just written, so it never
            // reports them back as external edits.
            state
                .watch_generation
                .set(state.watch_generation.get().wrapping_add(1));
        }
    }
    // Folder collections write to their own folders; a conflicted folder
    // is skipped the same way, without blocking the others.
    for (collection_id, root) in &state.folder_collections {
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
    // A Bruno workspace's global environments live in its own
    // `environments/` folder and write back there.
    if nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir) {
        let globals: Vec<crate::domain::environment::AppEnvironment> = state
            .environments
            .iter()
            .filter(|env| state.folder_environments.get(&env.id) == Some(&state.workspace_dir))
            .cloned()
            .collect();
        if let Err(e) =
            nyawit_store::bruno_workspace::write_global_environments(&state.workspace_dir, &globals)
        {
            log::error!("couldn't write the workspace environments: {e}");
        }
    }
}

/// Writes one Bruno-style collection folder from current state, with its
/// own environments — the write a Save makes, immediately, exactly as
/// Bruno writes the request's file when its tab is saved. Auth values go
/// in as-is: the folder is the collection, with no local overlay holding
/// the real values back. Callers check for merge conflicts first.
pub(crate) fn write_folder_collection(state: &AppState, collection_id: &str) -> Result<(), String> {
    let root = state
        .folder_collections
        .get(collection_id)
        .cloned()
        .ok_or_else(|| "not a collection folder".to_string())?;
    let collection = state
        .collections
        .iter()
        .find(|c| c.id == collection_id)
        .ok_or_else(|| "collection not found".to_string())?;
    let groups = groups_of(&state.groups, collection_id);
    let requests = state
        .requests
        .get(collection_id)
        .cloned()
        .unwrap_or_default();
    let envs: Vec<crate::domain::environment::AppEnvironment> = state
        .environments
        .iter()
        .filter(|env| state.folder_environments.get(&env.id) == Some(&root))
        .cloned()
        .collect();
    nyawit_store::collection_folder::write(
        &root,
        collection,
        &groups,
        &requests,
        Some(&envs),
        nyawit_formats::import::ExportOptions {
            include_secrets: true,
        },
    )
    .map_err(|e| e.to_string())?;
    // Re-baseline the folder watcher on what was just written, so our
    // own save is never reported back as an external edit, reload and all.
    state
        .watch_generation
        .set(state.watch_generation.get().wrapping_add(1));
    Ok(())
}

/// Whether `state` persists directly to a Bruno workspace (`workspace.yml` +
/// `collections/` folders) rather than a legacy native `FileWorkspace`.
pub(crate) fn bruno_only_workspace(state: &AppState) -> bool {
    state
        .store
        .as_ref()
        .is_some_and(crate::app::store::Store::writable)
        && nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir)
        && !nyawit_store::file_workspace::FileWorkspace::is_workspace(&state.workspace_dir)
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
    let read_back = nyawit_store::collection_folder::read(&root)
        .map_err(|e| e.to_string())?
        .collections
        .into_iter()
        .next()
        .ok_or_else(|| "the new collection folder read back empty".to_owned())?;
    // Deliberately not registered in `collection_folders`: that registry
    // tracks external folders opened via "Open collection folder…", while this
    // collection lives inside this workspace and `workspace.yml` owns it.
    state
        .folder_collections
        .insert(read_back.collection.id.clone(), root);
    Ok(read_back)
}

/// Build the app state from everything persisted under `data_dir`: the
/// workspace registry, the active workspace's database (collections,
/// history, environments, session) and the git repo registry. Separate
/// from `init` so tests can boot against a scratch dir. Data saved before
/// workspaces existed becomes the `Default` workspace in place.
pub(crate) fn load(data_dir: PathBuf) -> AppState {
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
    let mut collection_folders =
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
    let loaded = load_workspace(
        &workspace_dir,
        registry_error.is_none(),
        Some(&collection_folders),
        state_root.as_deref(),
    );
    // If `load_workspace` converted a native workspace into a Bruno
    // workspace on this boot, rebind its registry to the new Bruno state dir.
    let actual_registry_dir = collection_registry_dir(&data_dir, &workspace_dir);
    if actual_registry_dir != registry_dir {
        collection_folders.rebind(&actual_registry_dir);
        if !collection_folders.recent().is_empty()
            && let Err(e) = collection_folders.save()
        {
            log::warn!(
                "couldn't migrate collection folders to {}: {e}",
                actual_registry_dir.display()
            );
        }
    }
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
        environments,
        process_env,
        history,
        tabs,
        session,
        ..
    } = loaded;
    let storage_error = registry_error.or(storage_error);

    let git_repos = crate::services::repos::load(&data_dir);
    let git = crate::state::git::GitPanel::load(&data_dir);
    let git_active_repo = collections.first().map_or_else(
        || crate::services::repos::WORKSPACE_ID.to_owned(),
        |c| format!("collection:{}", c.id),
    );

    let mut state = AppState {
        tabs: tabs.unwrap_or_default(),
        chrome: crate::app::Chrome::default(),
        window_prefs: crate::app::WindowPrefs::fresh(),
        sidebar: SidebarState::default(),
        collections,
        groups,
        requests,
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
        collab_dialog: None,
        store,
        _data_lock: data_lock,
        data_dir,
        status_message,
        storage_error,
        close_confirm_tab: None,
        git_restore_confirm: None,
        spinner_frame: 0,
        palette_open: false,
        palette_query: String::new(),
        palette_selected: 0,
        palette_results: Default::default(),
        settings_page: None,
        export_dialog_collection: None,
        runner_dialog: None,
        save_dialog: None,
        git_log: Vec::new(),
        git_status: None,
        git_branch: None,
        git_branches: Vec::new(),
        git_commit_message: String::new(),
        git_remote_input: String::new(),
        git_new_branch: String::new(),
        git_diff: None,
        git,
        git_repos,
        git_active_repo,
        git_repo_summaries: Vec::new(),
        git_clone_url: String::new(),
        curl_modal_open: false,
        curl_modal_command: String::new(),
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
        session_dirty: false,
        watch_generation: std::cell::Cell::new(0),
        quit_confirm: false,
        quit_pending: false,
        keyboard_modifiers: iced::keyboard::Modifiers::default(),
    };
    if let Some(sess) = &session {
        crate::app::session::restore_settings(&mut state, sess);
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
    use nyawit_core::store::WorkspaceStore as _;

    use super::*;
    use crate::test_support::TempDir;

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
        let kept = std::fs::read_to_string(dir.path().join(".nyawit").join(format!("{key}.json")))
            .unwrap();
        assert_eq!(kept, unreadable);
    }

    #[test]
    fn a_second_window_on_the_same_data_is_read_only_and_says_so() {
        let dir = TempDir::new("boot-second-window");
        let first = load(dir.path().to_path_buf());
        let second = load(dir.path().to_path_buf());

        assert_eq!(first.storage_error, None);
        let error = second.storage_error.clone().unwrap_or_default();
        assert!(error.contains("already open in another window"), "{error}");
        assert!(!second.store.as_ref().unwrap().writable());
        second.write(vec![nyawit_core::store::Change::PutEnvironment(
            crate::test_support::environments()[0].clone(),
        )]);
        // The first window seeds the global environment at boot, so the
        // store holds exactly that one environment — and nothing the
        // read-only second window tried to write.
        let stored = storage::get_environments(&first.db()).unwrap();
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

        // Idempotent across boots, in memory, in the database and in the
        // workspace files: the second boot loads the seeded copy (files
        // win there) instead of seeding again.
        let second = load(dir.path().to_path_buf());
        assert_eq!(
            globals(&second),
            1,
            "booting again doesn't duplicate the seed"
        );
        let stored = storage::get_environments(&second.db()).unwrap();
        assert_eq!(
            stored
                .iter()
                .filter(|e| e.id == nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID)
                .count(),
            1,
            "the store holds one global environment"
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
        let bad = dir.path().join("collections/bad/collection.nyawit.yaml");
        std::fs::create_dir_all(bad.parent().unwrap()).unwrap();
        std::fs::write(&bad, "id: [unclosed").unwrap();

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
        std::fs::create_dir_all(dir.path().join(".nyawit/session.json")).unwrap();
        let _ = std::fs::remove_file(dir.path().join(".nyawit/secrets.json"));
        std::fs::create_dir_all(dir.path().join(".nyawit/secrets.json")).unwrap();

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
        assert!(state.tabs.active_tab().modified);
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.starts_with("Couldn't save the request"))
        );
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
        let mut registry =
            nyawit_store::CollectionFolderRegistry::load_or_create(&data_dir).unwrap();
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
        // folder's YAML and nowhere in the workspace files.
        state.requests.get_mut(&collection.id).unwrap()[0].url = "https://x.io/changed".to_owned();
        persist_file_workspace(&state);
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
        let mut registry =
            nyawit_store::CollectionFolderRegistry::load_or_create(&data_dir).unwrap();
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
        persist_file_workspace(&state);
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
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "yaml") {
                    out.push_str(&std::fs::read_to_string(&path).unwrap());
                }
            }
        }
        let mut out = String::new();
        walk(dir, &mut out);
        out
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn files_hold_the_workspace_and_secrets_merge_back() {
        use nyawit_core::store::Change;

        let dir = TempDir::new("boot-file-migration");

        // The pre-file-workspace shape: a collection whose source has a
        // literal auth header, a request with every kind of secret, and an
        // active environment whose token is a secret.
        let mut collection = crate::domain::collection::Collection::new("Migration".into());
        collection.id = "col-migration".into();
        collection.source = Some(crate::domain::collection::CollectionSource {
            url: "https://x.io/openapi.json".into(),
            format: "OpenAPI spec".into(),
            fetched_at: 1,
            etag: None,
            last_modified: None,
            headers: vec![crate::test_support::kv(
                "s-auth",
                "Authorization",
                "Bearer source-secret",
                true,
            )],
            operations: Default::default(),
        });
        let mut request = crate::test_support::blank_request("req-migration", "Secrets request");
        request.collection_id = collection.id.clone();
        request.url = "https://me:password-secret@x.io/a".into();
        request.bearer_token = "bearer-secret".into();
        request.basic_pass = "basic-secret".into();
        request.api_key_value = "key-secret".into();
        request.jwt_secret = "jwt-secret".into();
        request.cookie_string = "sid=cookie-string-secret".into();
        request.headers = vec![
            crate::test_support::kv("h-auth", "Authorization", "Bearer header-secret", true),
            crate::test_support::kv("h-debug", "X-Debug", "keep-me", true),
        ];
        request.cookies = vec![crate::test_support::kv(
            "c-session",
            "session",
            "cookie-row-secret",
            true,
        )];
        let mut environment = crate::test_support::environments()[0].clone();
        environment.id = "env-migration".into();
        environment
            .variables
            .insert("token".into(), "env-token-secret".into());
        environment.is_active = true;

        {
            let mut store = FileStore::open(dir.path()).unwrap();
            store
                .apply(&[
                    Change::PutCollection(collection),
                    Change::PutRequest(Box::new(request)),
                    Change::PutEnvironment(environment),
                ])
                .unwrap();
        }

        // First open: the store's writes already landed as files.
        {
            let state = load(dir.path().to_path_buf());
            assert_eq!(state.storage_error, None);
            assert_eq!(state.requests.values().flatten().count(), 1);
        }
        let files = yaml_files(dir.path());
        for secret in [
            "bearer-secret",
            "basic-secret",
            "key-secret",
            "jwt-secret",
            "cookie-string-secret",
            "cookie-row-secret",
            "header-secret",
            "password-secret",
            "source-secret",
            "env-token-secret",
        ] {
            assert!(!files.contains(secret), "{secret} was written to a file");
        }
        assert!(
            files.contains("keep-me"),
            "non-secret values reach the files"
        );

        // Edit a non-secret field directly in the request's YAML file.
        {
            let mut stack = vec![dir.path().join("collections")];
            let mut edited = false;
            while let Some(d) = stack.pop() {
                for entry in std::fs::read_dir(&d).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().is_some_and(|e| e == "yaml") {
                        let text = std::fs::read_to_string(&path).unwrap();
                        if text.contains("Secrets request") {
                            std::fs::write(
                                &path,
                                text.replace("Secrets request", "Edited in the file"),
                            )
                            .unwrap();
                            edited = true;
                        }
                    }
                }
            }
            assert!(edited, "the request file was found and edited");
        }

        // Reopen: the file edit wins for ordinary fields; every stripped
        // secret comes back from the local secrets file by id.
        let state = load(dir.path().to_path_buf());
        let loaded = state
            .requests
            .values()
            .flatten()
            .next()
            .expect("the request loaded");
        assert_eq!(loaded.name, "Edited in the file", "the file wins");
        assert_eq!(loaded.bearer_token, "bearer-secret");
        assert_eq!(loaded.basic_pass, "basic-secret");
        assert_eq!(loaded.api_key_value, "key-secret");
        assert_eq!(loaded.jwt_secret, "jwt-secret");
        assert_eq!(loaded.cookie_string, "sid=cookie-string-secret");
        assert_eq!(loaded.url, "https://me:password-secret@x.io/a");
        assert_eq!(
            loaded
                .headers
                .iter()
                .find(|r| r.id == "h-auth")
                .unwrap()
                .value,
            "Bearer header-secret"
        );
        assert_eq!(
            loaded
                .headers
                .iter()
                .find(|r| r.id == "h-debug")
                .unwrap()
                .value,
            "keep-me"
        );
        assert_eq!(
            loaded
                .cookies
                .iter()
                .find(|r| r.id == "c-session")
                .unwrap()
                .value,
            "cookie-row-secret"
        );
        assert_eq!(
            state.collections[0]
                .source
                .as_ref()
                .unwrap()
                .headers
                .iter()
                .find(|r| r.id == "s-auth")
                .unwrap()
                .value,
            "Bearer source-secret"
        );
        let env = state
            .environments
            .iter()
            .find(|e| e.id == "env-migration")
            .unwrap();
        assert!(env.is_active);
        assert_eq!(
            env.variables.get("token").map(String::as_str),
            Some("env-token-secret")
        );
        assert_eq!(
            env.variables.get("base_url").map(String::as_str),
            Some("http://localhost:8080")
        );
    }
}
