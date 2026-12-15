use std::collections::HashMap;
use std::path::PathBuf;

use iced::Task;
use nyawit_core::domain::request::KeyValue;
use nyawit_core::secrets::{is_secret_value, strip_secrets, strip_source_secrets};
use nyawit_core::store::Workspace;
use nyawit_store::SqliteStore;

use crate::{
    domain::collection::SavedRequest,
    message::Message,
    services::storage,
    state::{session::AppSession, sidebar::SidebarState, tabs::{RequestTabState, TabManager}},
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
    let update_task = Task::perform(crate::services::update::check(env!("CARGO_PKG_VERSION")), |res| match res {
        Ok(opt) => Message::Update(crate::message::UpdateMsg::Checked(Ok(opt))),
        Err(e) => Message::Update(crate::message::UpdateMsg::Checked(Err(e))),
    });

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
    pub groups: Vec<crate::domain::group::Group>,
    pub requests: HashMap<String, Vec<SavedRequest>>,
    pub environments: Vec<crate::domain::environment::AppEnvironment>,
    /// Every saved flow, oldest first, already reconciled with the
    /// workspace files when they exist.
    pub flows: Vec<nyawit_core::domain::flow::Flow>,
    pub history: Vec<crate::domain::history::HistorySummary>,
    /// The session's tabs; `None` when it saved none, so the caller starts
    /// with a fresh tab.
    pub tabs: Option<TabManager>,
    /// The saved session, for `restore_settings`; its tabs are already
    /// taken into `tabs`.
    pub session: Option<AppSession>,
}

/// Loads the workspace whose database lives in `dir`. `may_write` is
/// `false` when the workspace registry itself couldn't be loaded: the data
/// opens, but nothing may be saved over a registry nobody could read.
// One boot path for every workspace shape; splitting it is tracked work.
#[allow(clippy::too_many_lines)]
pub(crate) fn load_workspace(dir: &std::path::Path, may_write: bool) -> LoadedWorkspace {
    // Another running Nyawit API, or data from a newer one, opens read-only:
    // two writers would each overwrite the other's session.
    let (mut db, mut storage_error, data_lock, read_only) = match storage::open_app_data(dir) {
        Ok(data) => (
            Some(SqliteStore::from_connection(data.conn)),
            data.read_only.map(|why| why.to_string()),
            Some(data.lock),
            data.read_only,
        ),
        Err(e) => {
            log::error!("couldn't open the database in {}: {e}", dir.display());
            (None, Some(format!("Couldn't open the database, so nothing is being saved: {e}")), None, None)
        }
    };

    // Read before the store thread starts, in one snapshot: the first frame
    // waits on it either way. A workspace that didn't load opens read-only,
    // so saving can't overwrite what is still on disk.
    let workspace = db.as_ref().map(nyawit_core::store::WorkspaceStore::load_workspace).transpose().unwrap_or_else(|e| {
        log::error!("couldn't load the workspace: {e}");
        storage_error = Some(format!("Couldn't load your collections, so nothing is being saved: {e}"));
        None
    });
    let writable = may_write && db.is_some() && storage_error.is_none();
    let Workspace {
        mut collections,
        mut groups,
        requests: mut saved_requests,
        mut environments,
    } = workspace.unwrap_or_default();
    // Flows aren't part of the `Workspace` snapshot: read them here so the
    // sidebar's Flows section is filled at boot. A read failure only loses
    // the section (the files below may still provide them).
    let mut flows = db
        .as_ref()
        .map(|db| nyawit_store::get_all_flows(db.connection()))
        .transpose()
        .unwrap_or_else(|e| {
            log::error!("couldn't load the flows: {e}");
            None
        })
        .unwrap_or_default();
    // The workspace folder's YAML files are the source of truth (see
    // nyawit_store::file_workspace): when they exist they win over the
    // database cache, with secrets and the active environment merged back
    // from the database; when they don't, the database data is materialized
    // into files once, so the folder becomes committable to git.
    if writable {
        if let Err(e) = sync_file_workspace(
            dir,
            &mut collections,
            &mut groups,
            &mut saved_requests,
            &mut environments,
            &mut flows,
        ) {
            log::error!("couldn't sync the workspace files in {}: {e}", dir.display());
        }
    } else if dir.join("flows").is_dir() {
        // Read-only (or no database): the files still answer, without
        // opening the index or writing anything.
        match nyawit_store::file_workspace::load_flows_from_files(dir) {
            Ok(from_files) => flows = from_files,
            Err(e) => log::warn!("couldn't load the flow files in {}: {e}", dir.display()),
        }
    }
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
        seed_global_environment(dir, &mut db, &flows, &collections, &groups, &saved_requests, &mut environments);
    }
    let mut requests: HashMap<String, Vec<SavedRequest>> =
        collections.iter().map(|c| (c.id.clone(), Vec::new())).collect();
    for request in saved_requests {
        if let Some(bucket) = requests.get_mut(&request.collection_id) {
            bucket.push(request);
        }
    }

    let mut status_message = None;
    let history = db
        .as_ref()
        .map(|db| storage::history_summaries(db.connection(), crate::state::sidebar::HISTORY_LISTED))
        .transpose()
        .unwrap_or_else(|e| {
            log::error!("couldn't load the history: {e}");
            status_message = Some(format!("Your history couldn't be loaded: {e}"));
            None
        })
        .unwrap_or_default();
    let skipped = storage::take_skipped_rows();
    if skipped > 0 {
        let items = if skipped == 1 { "1 saved item" } else { &format!("{skipped} saved items") };
        status_message = Some(format!("{items} couldn't be read; see the log."));
    }

    let mut session: Option<AppSession> = None;
    if let Some(conn) = db.as_ref().map(SqliteStore::connection) {
        match storage::load_session(conn) {
            Ok(saved) => {
                let stored = storage::session_array_len(conn, "$.tabs").ok().flatten().unwrap_or(0);
                let restored = saved.as_ref().map_or(0, |s| s.tabs.len());
                if writable && stored > restored {
                    status_message = Some(keep_session_with_dropped_tabs(conn, stored - restored));
                }
                session = saved;
            }
            Err(e) => status_message = Some(keep_unreadable_session(conn, &e)),
        }
    }
    let store = db.and_then(|db| {
        Store::spawn(db, writable)
            .map_err(|e| storage_error = Some(format!("Couldn't start saving, so nothing is being saved: {e}")))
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
            tabs = Some(TabManager { tabs: restored, active });
        }
        if let Some(env_id) = &sess.active_env_id {
            for env in &mut environments {
                env.is_active = &env.id == env_id;
            }
        }
    }

    LoadedWorkspace {
        store,
        data_lock,
        read_only,
        storage_error,
        status_message,
        collections,
        groups,
        requests,
        environments,
        flows,
        history,
        tabs,
        session,
    }
}

/// Creates the global-scope environment in the database and the workspace
/// files, and puts it in `environments` (in name order, like every load).
/// Only called when the workspace is writable and has no environment with
/// the fixed global id yet. Failures are logged, never propagated: the
/// caller boots without the seed and the next writable boot retries.
fn seed_global_environment(
    dir: &std::path::Path,
    db: &mut Option<SqliteStore>,
    flows: &[nyawit_core::domain::flow::Flow],
    collections: &[crate::domain::collection::Collection],
    groups: &[crate::domain::group::Group],
    requests: &[SavedRequest],
    environments: &mut Vec<crate::domain::environment::AppEnvironment>,
) {
    use nyawit_core::domain::environment::{GLOBAL_ENVIRONMENT_ID, GLOBAL_ENVIRONMENT_NAME};
    use nyawit_core::store::WorkspaceStore as _;

    let global = crate::domain::environment::AppEnvironment {
        id: GLOBAL_ENVIRONMENT_ID.to_owned(),
        name: GLOBAL_ENVIRONMENT_NAME.to_owned(),
        variables: std::collections::HashMap::new(),
        is_active: false,
    };
    match db.as_mut().map(|db| {
        db.apply(&[nyawit_core::store::Change::PutEnvironment(global.clone())])
    }) {
        Some(Ok(())) => {
            let at = environments
                .iter()
                .position(|e| e.name > global.name)
                .unwrap_or(environments.len());
            environments.insert(at, global);
            // The files are the source of truth from the next boot on, so
            // the seed belongs there too — unless the folder is mid-merge,
            // where nothing may be overwritten (see `persist_file_workspace`).
            if !crate::services::vcs::has_conflicts(dir) {
                let written = nyawit_store::file_workspace::FileWorkspace::open(dir, "Workspace")
                    .and_then(|mut files| {
                        files.sync_from_with_flows(collections, groups, requests, environments, flows)
                    });
                if let Err(e) = written {
                    log::warn!("couldn't write the seeded global environment to the workspace files in {}: {e}", dir.display());
                }
            }
        }
        Some(Err(e)) => log::warn!("couldn't seed the global environment in {}: {e}", dir.display()),
        None => log::warn!("couldn't seed the global environment in {}: no database", dir.display()),
    }
}

/// Reconciles the database snapshot with the workspace folder's YAML files.
/// Existing files win (external edits and `git pull` included); credentials
/// and the active environment, which never enter the files, merge back from
/// the database by id. No files yet: the snapshot is written out as files.
fn sync_file_workspace(
    dir: &std::path::Path,
    collections: &mut Vec<crate::domain::collection::Collection>,
    groups: &mut Vec<crate::domain::group::Group>,
    requests: &mut Vec<SavedRequest>,
    environments: &mut Vec<crate::domain::environment::AppEnvironment>,
    flows: &mut Vec<nyawit_core::domain::flow::Flow>,
) -> Result<(), nyawit_store::file_workspace::FileWorkspaceError> {
    use nyawit_store::file_workspace::FileWorkspace;
    let existed = FileWorkspace::is_workspace(dir);
    let mut files = FileWorkspace::open(dir, "Workspace")?;
    if !existed {
        files.sync_from_with_flows(collections, groups, requests, environments, flows)?;
        return Ok(());
    }
    let mut data = files.load_all()?;
    // Flows joined the file format after the other items: a workspace whose
    // files predate them has no flows/ folder, and its empty file list must
    // not wipe the database flows. Materialize those into files instead
    // (syncing the file-loaded data, so external edits still win); once the
    // folder exists — even empty, all flows deleted — the files win.
    let flows_in_files = dir.join("flows").is_dir();
    if !flows_in_files {
        flows.retain(|f| data.collections.iter().any(|c| c.id == f.collection_id));
        files.sync_from_with_flows(
            &data.collections,
            &data.groups,
            &data.requests,
            &data.environments,
            flows,
        )?;
    }
    // Files are the source of truth for everything else; only the values
    // stripped on write come back from the database, by id — the same merge
    // a pulled/restored git collection gets.
    for request in &mut data.requests {
        if let Some(saved) = requests.iter().find(|r| r.id == request.id) {
            keep_request_secrets(request, saved);
        }
    }
    for collection in &mut data.collections {
        if let Some(saved) = collections.iter().find(|c| c.id == collection.id) {
            keep_source_secrets(collection, saved);
        }
    }
    for environment in &mut data.environments {
        if let Some(saved) = environments.iter().find(|e| e.id == environment.id) {
            environment.is_active = saved.is_active;
            for (key, value) in &mut environment.variables {
                if value.is_empty()
                    && let Some(saved_value) = saved.variables.get(key)
                {
                    value.clone_from(saved_value);
                }
            }
        }
    }
    if !data.environments.iter().any(|e| e.is_active)
        && let Some(first) = data
            .environments
            .iter_mut()
            .find(|e| !nyawit_core::domain::environment::is_global_environment(e))
    {
        // A fresh clone/template has no local active environment yet. The
        // global scope never takes the flag by fallback: it is the bottom
        // layer, not the workspace's chosen environment.
        first.is_active = true;
    }
    *collections = data.collections;
    *groups = data.groups;
    *requests = data.requests;
    *environments = data.environments;
    if flows_in_files {
        *flows = data.flows;
    }
    Ok(())
}

/// Restores the credentials a workspace file left blank from the database
/// copy of the same request. Mirrors `nyawit_git::vcs::secrets::keep_local_secrets`:
/// files win for every other field, a real local secret is never replaced by
/// a blank value, and the credential header/cookie rows are matched by id so
/// edits to other rows still come from the file.
fn keep_request_secrets(theirs: &mut SavedRequest, mine: &SavedRequest) {
    let mut stripped = mine.clone();
    strip_secrets(&mut stripped);
    keep(&mut theirs.bearer_token, &mine.bearer_token);
    keep(&mut theirs.basic_pass, &mine.basic_pass);
    keep(&mut theirs.api_key_value, &mine.api_key_value);
    keep(&mut theirs.jwt_secret, &mine.jwt_secret);
    keep(&mut theirs.cookie_string, &mine.cookie_string);
    keep(&mut theirs.oauth_client_secret, &mine.oauth_client_secret);
    keep(&mut theirs.oauth_access_token, &mine.oauth_access_token);
    keep(&mut theirs.oauth_refresh_token, &mine.oauth_refresh_token);
    if theirs.oauth_expires_at.is_none() {
        theirs.oauth_expires_at = mine.oauth_expires_at;
    }
    keep_rows(&mut theirs.headers, &mine.headers, &stripped.headers);
    keep_rows(&mut theirs.cookies, &mine.cookies, &stripped.cookies);
    keep_rows(&mut theirs.params, &mine.params, &stripped.params);
    if theirs.url == stripped.url {
        // The file kept the passwordless URL, so the local `user:password@`
        // still owns it; an externally edited URL is left alone.
        mine.url.clone_into(&mut theirs.url);
    }
}

/// Restores an imported collection's source header values, which
/// file-workspace writes blank through `strip_source_secrets`. Rows are
/// matched by id; a `{{variable}}` reference in the file is left alone.
fn keep_source_secrets(
    theirs: &mut crate::domain::collection::Collection,
    mine: &crate::domain::collection::Collection,
) {
    let (Some(file_source), Some(local_source)) = (theirs.source.as_mut(), mine.source.as_ref())
    else {
        return;
    };
    let mut stripped = local_source.clone();
    strip_source_secrets(&mut stripped);
    keep_rows(
        &mut file_source.headers,
        &local_source.headers,
        &stripped.headers,
    );
}

/// The local value wins, unless both are `{{variable}}` references: then the
/// file's choice of variable wins. A real local secret is never replaced.
fn keep(theirs: &mut String, mine: &str) {
    let reference_in_file =
        !theirs.trim().is_empty() && !is_secret_value(theirs) && !is_secret_value(mine);
    if !mine.is_empty() && !reference_in_file {
        mine.clone_into(theirs);
    }
}

/// [`keep`] for the rows whose local value stripping blanks, matched by id.
fn keep_rows(theirs: &mut [KeyValue], mine: &[KeyValue], stripped: &[KeyValue]) {
    for row in theirs {
        let local = mine.iter().zip(stripped).find(|(m, _)| m.id == row.id);
        if let Some((mine, stripped)) = local
            && stripped.value != mine.value
        {
            keep(&mut row.value, &mine.value);
        }
    }
}

/// Writes the current collections/environments back to the workspace
/// folder's YAML files, incrementally (only changed files). Called on
/// autosave, workspace switch and exit.
pub(crate) fn persist_file_workspace(state: &AppState) {
    if state.store.as_ref().is_none_or(|store| !store.writable()) {
        return;
    }
    // Never overwrite conflicted files from the database snapshot: the
    // user resolves them first (workspace menu → Resolve merge conflicts).
    if crate::services::vcs::has_conflicts(&state.workspace_dir) {
        log::warn!("workspace files have merge conflicts; not writing over them");
        return;
    }
    let requests: Vec<SavedRequest> = state.requests.values().flatten().cloned().collect();
    let result = nyawit_store::file_workspace::FileWorkspace::open(
        &state.workspace_dir,
        state.workspaces.active().name.as_str(),
    )
    .and_then(|mut files| {
        files.sync_from_with_flows(
            &state.collections,
            &state.groups,
            &requests,
            &state.environments,
            &state.sidebar.flows,
        )
    });
    if let Err(e) = result {
        log::error!(
            "couldn't write the workspace files in {}: {e}",
            state.workspace_dir.display()
        );
    }
}

/// Build the app state from everything persisted under `data_dir`: the
/// workspace registry, the active workspace's database (collections,
/// history, environments, session) and the git repo registry. Separate
/// from `init` so tests can boot against a scratch dir. Data saved before
/// workspaces existed becomes the `Default` workspace in place.
pub(crate) fn load(data_dir: PathBuf) -> AppState {
    let (workspaces, registry_error) = match nyawit_store::WorkspaceRegistry::load_or_create(&data_dir) {
        Ok(registry) => (registry, None),
        Err(e) => {
            log::error!("couldn't load the workspace registry in {}: {e}", data_dir.display());
            (
                nyawit_store::WorkspaceRegistry::fallback(&data_dir),
                Some(format!("Couldn't load your workspaces, so nothing is being saved: {e}")),
            )
        }
    };
    let workspace_dir = workspaces.active_dir();
    let loaded = load_workspace(&workspace_dir, registry_error.is_none());
    let LoadedWorkspace {
        store,
        data_lock,
        storage_error,
        status_message,
        collections,
        groups,
        requests,
        environments,
        flows,
        history,
        tabs,
        session,
        ..
    } = loaded;
    let storage_error = registry_error.or(storage_error);

    let git_repos = crate::services::repos::load(&data_dir);
    let git = crate::state::git::GitPanel::load(&data_dir);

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
        http_client: std::cell::OnceCell::new(),
        workspaces,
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
        git_active_repo: crate::services::repos::LOCAL_ID.to_owned(),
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
        commit_on_save: false,
        pac_url: None,
        pac_url_input: String::new(),
        // Defaults for a first launch; `restore_settings` below overwrites
        // every one of them from a saved session.
        theme_idx: 0,
        panel_split: crate::state::session::default_panel_split(),
        sidebar_width: crate::state::session::default_sidebar_width(),
        horizontal_layout: crate::app::WINDOW_SIZE.width >= crate::ui::theme::SIDE_BY_SIDE_MIN_WIDTH,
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
        session_changed_at: std::time::Instant::now(),
        keyboard_modifiers: iced::keyboard::Modifiers::default(),
    };
    if let Some(sess) = &session {
        crate::app::session::restore_settings(&mut state, sess);
    }
    // Flows loaded at boot (database reconciled with the workspace files):
    // the section is filled without selecting the panel or refreshing, and
    // the guarded first-load stays off.
    state.sidebar.flows = flows;
    state.sidebar.flows_loaded = true;
    state
}


/// Backs up a saved session some of whose tabs this version can't read,
/// before the first autosave replaces it without them.
fn keep_session_with_dropped_tabs(conn: &storage::Connection, dropped: usize) -> String {
    let tabs = if dropped == 1 { "1 tab" } else { &format!("{dropped} tabs") };
    match storage::back_up_session(conn) {
        Ok(Some(key)) => format!("{tabs} couldn't be restored. The saved session was kept as {key}."),
        Ok(None) => format!("{tabs} couldn't be restored."),
        Err(backup) => format!("{tabs} couldn't be restored, and backing up the saved session failed: {backup}."),
    }
}

/// Backs up a saved session this version can't read, before the first
/// autosave replaces it, and says so in the returned status line.
fn keep_unreadable_session(conn: &storage::Connection, error: &str) -> String {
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
    fn an_unreadable_session_is_backed_up_before_autosave_replaces_it() {
        let dir = TempDir::new("boot-unreadable-session");
        let unreadable = r#"{"tabs": "from a newer version"}"#;
        storage::open(dir.path())
            .unwrap()
            .execute(
                "INSERT INTO session (key, data, saved_at) VALUES ('current', ?1, 0)",
                [unreadable],
            )
            .unwrap();

        let mut state = load(dir.path().to_path_buf());
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.contains("couldn't be restored"), "{status}");
        let key = status
            .split_whitespace()
            .find_map(|word| word.strip_prefix("session_unreadable_"))
            .map(|rest| format!("session_unreadable_{}", rest.trim_end_matches('.')))
            .expect("the status names the backup");

        crate::app::session::persist_session(&mut state);
        let kept: String = state
            .db()
            .query_row("SELECT data FROM session WHERE key = ?1", [&key], |r| r.get(0))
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
        second.write(vec![nyawit_core::store::Change::PutEnvironment(crate::test_support::environments()[0].clone())]);
        // The first window seeds the global environment at boot, so the
        // store holds exactly that one environment — and nothing the
        // read-only second window tried to write.
        let stored = storage::get_environments(&first.db()).unwrap();
        assert_eq!(stored.len(), 1, "the second window can't overwrite the first one's data");
        assert_eq!(stored[0].id, nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID);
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
        assert_eq!(globals(&first), 1, "a fresh workspace boots with the global scope");
        let seeded = nyawit_core::domain::environment::global_environment(&first.environments).unwrap();
        assert_eq!(seeded.name, nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_NAME);
        assert!(!seeded.is_active && seeded.variables.is_empty());
        drop(first);

        // Idempotent across boots, in memory, in the database and in the
        // workspace files: the second boot loads the seeded copy (files
        // win there) instead of seeding again.
        let second = load(dir.path().to_path_buf());
        assert_eq!(globals(&second), 1, "booting again doesn't duplicate the seed");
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
        saved["tabs"].as_array_mut().unwrap().push(serde_json::json!({"id": "broken", "method": "NOT_A_METHOD"}));
        let conn = storage::open(dir.path()).unwrap();
        nyawit_store::save_session(&conn, &saved).unwrap();
        drop(conn);

        let state = load(dir.path().to_path_buf());

        assert_eq!(state.tabs.tabs.len(), 2, "the readable tabs are restored");
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.starts_with("1 tab couldn't be restored. The saved session was kept as session_unreadable_"), "{status}");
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
        storage::open(dir.path())
            .unwrap()
            .execute("INSERT INTO collections (id, name, created_at) VALUES ('c', 'C', 'not a time')", [])
            .unwrap();

        let state = load(dir.path().to_path_buf());

        let error = state.storage_error.clone().unwrap_or_default();
        assert!(error.starts_with("Couldn't load your collections, so nothing is being saved"), "{error}");
        assert!(!state.store.as_ref().unwrap().writable(), "an empty sidebar can't be saved over the data");
    }

    #[test]
    fn history_that_fails_to_load_and_skipped_rows_are_reported() {
        let dir = TempDir::new("boot-bad-history");
        storage::open(dir.path()).unwrap().execute("DROP TABLE history", []).unwrap();
        let state = load(dir.path().to_path_buf());
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.starts_with("Your history couldn't be loaded"), "{status}");
        assert_eq!(state.storage_error, None);

        let dir = TempDir::new("boot-skipped-rows");
        storage::open(dir.path())
            .unwrap()
            .execute("INSERT INTO requests (id, collection_id, data) VALUES ('bad', 'c', '{not json')", [])
            .unwrap();
        let state = load(dir.path().to_path_buf());
        assert_eq!(state.status_message.as_deref(), Some("1 saved item couldn't be read; see the log."));
    }

    #[test]
    fn a_database_that_cannot_open_is_reported_and_nothing_claims_to_save() {
        let dir = TempDir::new("boot-no-db");
        let blocked = dir.path().join("a-file-not-a-dir");
        std::fs::write(&blocked, b"").unwrap();
        let mut state = load(blocked);
        assert!(state.store.is_none());
        assert!(state.storage_error.as_deref().is_some_and(|e| e.contains("nothing is being saved")));

        state.tabs.active_tab_mut().set_url("https://example.com".to_owned());
        state.tabs.active_tab_mut().modified = true;
        let _ = crate::app::update::update(&mut state, crate::message::Message::Request(crate::message::RequestMsg::SaveRequest));
        let _ = crate::app::update::update(&mut state, crate::message::Message::SaveDialog(crate::message::SaveDialogMsg::Confirm));
        assert!(state.tabs.active_tab().modified, "still unsaved");
        assert!(state.status_message.as_deref().is_some_and(|m| m.starts_with("Couldn't save")));
    }

    #[test]
    fn a_failed_write_keeps_the_save_pending_and_says_so() {
        let dir = TempDir::new("boot-read-only");
        let mut state = load(dir.path().to_path_buf());
        state.store.as_ref().unwrap().now(|store| {
            store
                .connection()
                .execute_batch("PRAGMA query_only = ON")
                .map_err(|e| nyawit_core::store::StoreError::new(e.to_string()))
        });

        state.session_dirty = true;
        crate::app::session::persist_session(&mut state);
        crate::app::settle(&mut state, Task::none());
        assert!(state.session_dirty, "autosave tries again");
        assert!(state.storage_error.as_deref().is_some_and(|m| m.starts_with("Couldn't save")));

        state.tabs.active_tab_mut().modified = true;
        let _ = crate::app::update::update(&mut state, crate::message::Message::Request(crate::message::RequestMsg::SaveRequest));
        let task = crate::app::update::update(&mut state, crate::message::Message::SaveDialog(crate::message::SaveDialogMsg::Confirm));
        crate::app::settle(&mut state, task);
        assert!(state.tabs.active_tab().modified);
        assert!(state.status_message.as_deref().is_some_and(|m| m.starts_with("Couldn't save the request")));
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
    fn sqlite_data_becomes_files_then_files_win_with_secrets_from_the_database() {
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
            let mut store = SqliteStore::open(dir.path()).unwrap();
            store
                .apply(&[
                    Change::PutCollection(collection),
                    Change::PutRequest(Box::new(request)),
                    Change::PutEnvironment(environment),
                ])
                .unwrap();
        }

        // First open: no files yet, so the database snapshot is materialized.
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
        assert!(files.contains("keep-me"), "non-secret values reach the files");

        // Change only a non-secret field in the database: the next open must
        // still show the file's value, not this one.
        {
            let mut store = SqliteStore::open(dir.path()).unwrap();
            store
                .apply(&[Change::RenameRequest {
                    id: "req-migration".into(),
                    name: "Renamed in the database".into(),
                }])
                .unwrap();
        }

        // Reopen: files win for ordinary fields; every stripped secret comes
        // back from the database by request / row / env id.
        let state = load(dir.path().to_path_buf());
        let loaded = state
            .requests
            .values()
            .flatten()
            .next()
            .expect("the request loaded");
        assert_eq!(loaded.name, "Secrets request", "the file wins");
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

    #[test]
    fn flows_are_loaded_at_boot_from_the_database_the_files_and_read_only() {
        use nyawit_core::domain::flow::{ExtractRule, ExtractSource, Flow};
        use nyawit_core::store::Change;

        let dir = TempDir::new("boot-flows");
        let collection = crate::domain::collection::Collection::new("Shop".into());
        let mut flow = Flow::new("Login flow".into(), collection.id.clone());
        flow.id = "flow-boot".into();
        flow.created_at = 5;
        flow.push_step("req-1".into());
        flow.steps[0].extract.push(ExtractRule {
            source: ExtractSource::BodyJsonPointer("data.token".into()),
            var_name: "token".into(),
        });
        {
            let mut store = SqliteStore::open(dir.path()).unwrap();
            store
                .apply(&[
                    Change::PutCollection(collection),
                    Change::PutFlow(Box::new(flow.clone())),
                ])
                .unwrap();
        }
        let flow_file = dir.path().join("flows/login-flow-flowboot.nyawit.yaml");

        // First boot: flows arrive with the snapshot, and a flow file is
        // materialized beside the other items.
        let first = load(dir.path().to_path_buf());
        assert_eq!(first.sidebar.flows, vec![flow.clone()]);
        assert!(first.sidebar.flows_loaded);
        assert!(
            flow_file.exists(),
            "the flow was written to the workspace files"
        );

        // A second window opens read-only, but still lists the flows.
        let second = load(dir.path().to_path_buf());
        assert!(!second.store.as_ref().unwrap().writable());
        assert_eq!(second.sidebar.flows, vec![flow.clone()]);
        drop(second);
        drop(first);

        // A pre-flows workspace (no flows/ folder yet): the database flows
        // survive and are materialized, not wiped by the empty file list.
        std::fs::remove_dir_all(dir.path().join("flows")).unwrap();
        let state = load(dir.path().to_path_buf());
        assert_eq!(state.sidebar.flows, vec![flow.clone()]);
        assert!(
            flow_file.exists(),
            "the flows were materialized into files"
        );
        drop(state);

        // Without a database at all, the flow file alone still loads them.
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(dir.path().join(format!("nyawit.db{suffix}")));
        }
        let state = load(dir.path().to_path_buf());
        assert_eq!(state.sidebar.flows, vec![flow]);
    }
}
