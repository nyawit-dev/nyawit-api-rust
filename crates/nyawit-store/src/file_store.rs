use std::collections::HashSet;
use std::path::{Path, PathBuf};

use nyawit_core::domain::collection::{Collection, SavedRequest};
use nyawit_core::domain::environment::{AppEnvironment, is_global_environment};
use nyawit_core::domain::group::Group;
use nyawit_core::domain::history::{HISTORY_BODY_LIMIT, HistoryEntry, HistorySummary};
use nyawit_core::domain::request::KeyValue;
use nyawit_core::secrets::{
    is_credential_name, is_secret_value, strip_secrets, strip_source_secrets,
};
use nyawit_core::store::{
    Change, HistoryStore, SessionStore, StoreError, Workspace, WorkspaceStore,
};
use nyawit_core::time::now_millis;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::file_workspace::{FileWorkspace, FileWorkspaceData, atomic_write};

const LOCAL_DIR: &str = ".nyawit";
const SECRETS_FILE: &str = "secrets.json";
const SESSION_FILE: &str = "session.json";
const HISTORY_FILE: &str = "history.jsonl";
const STATE_FILE: &str = "state.json";
const HISTORY_KEEP: usize = 100;

#[derive(Debug, Clone)]
pub struct FileStore {
    root: PathBuf,
    state_root: PathBuf,
}

impl FileStore {
    pub fn open(root: &Path) -> Result<Self, StoreError> {
        Self::open_with_state(root, root)
    }

    /// Opens with local state (session/history/secrets/state) under
    /// `state_root` instead of the workspace folder — for Bruno
    /// workspaces, whose folders stay pure workspace files. A distinct
    /// state root also means no native workspace files are read or
    /// written: collections arrive from their folders, like Bruno.
    pub fn open_with_state(root: &Path, state_root: &Path) -> Result<Self, StoreError> {
        std::fs::create_dir_all(root)
            .map_err(|e| StoreError::new(format!("cannot create {}: {e}", root.display())))?;
        std::fs::create_dir_all(state_root.join(LOCAL_DIR)).map_err(|e| {
            StoreError::new(format!(
                "cannot create {}: {e}",
                state_root.join(LOCAL_DIR).display()
            ))
        })?;
        Ok(Self {
            root: root.to_path_buf(),
            state_root: state_root.to_path_buf(),
        })
    }

    /// Whether this store also owns native workspace files at `root`
    /// (the classic layout). Bruno workspaces run state-only.
    fn native_files(&self) -> bool {
        self.root == self.state_root
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn state_root(&self) -> &Path {
        &self.state_root
    }

    fn local(&self, name: &str) -> PathBuf {
        self.state_root.join(LOCAL_DIR).join(name)
    }

    fn files(&self) -> Result<FileWorkspace, StoreError> {
        FileWorkspace::open(&self.root, "Workspace").map_err(|e| StoreError::new(e.to_string()))
    }

    fn session_text(&self) -> Option<String> {
        std::fs::read_to_string(self.local(SESSION_FILE)).ok()
    }
}

impl WorkspaceStore for FileStore {
    fn load_workspace(&self) -> Result<Workspace, StoreError> {
        // State-only mode (Bruno workspace): no native files under
        // `root` are read; the app merges folder collections itself.
        let mut data = if self.native_files() {
            self.files()?.load_all().map_err(err)?
        } else {
            FileWorkspaceData::default()
        };
        merge_secrets(&mut data, &read_secrets(&self.state_root));
        let state = read_state(&self.state_root);
        apply_active_environment(&mut data.environments, state.active.as_deref());
        Ok(Workspace {
            collections: data.collections,
            groups: data.groups,
            requests: data.requests,
            environments: data.environments,
        })
    }

    fn apply(&mut self, changes: &[Change]) -> Result<(), StoreError> {
        let mut workspace = self.load_workspace()?;
        // All-or-nothing: changes land in memory first, and only a fully
        // applied snapshot is written back to the files.
        for change in changes {
            apply_change(&mut workspace, change)?;
        }
        self.persist(&workspace)
    }
}

impl FileStore {
    fn persist(&self, workspace: &Workspace) -> Result<(), StoreError> {
        if self.native_files() {
            let mut files = self.files()?;
            files
                .sync_from(
                    &workspace.collections,
                    &workspace.groups,
                    &workspace.requests,
                    &workspace.environments,
                )
                .map_err(err)?;
        }
        let active = workspace
            .environments
            .iter()
            .find(|e| e.is_active)
            .map(|e| e.id.clone());
        write_json(&self.local(STATE_FILE), &LocalState { active })
    }

    fn read_history(&self) -> Vec<HistoryEntry> {
        let Ok(text) = std::fs::read_to_string(self.local(HISTORY_FILE)) else {
            return Vec::new();
        };
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| match serde_json::from_str::<HistoryEntry>(line) {
                Ok(entry) => Some(entry),
                Err(e) => {
                    log::warn!("skipping unreadable history entry: {e}");
                    None
                }
            })
            .collect()
    }

    fn write_history(&self, entries: &[HistoryEntry]) -> Result<(), StoreError> {
        let mut text = String::new();
        for entry in entries {
            text.push_str(
                &serde_json::to_string(entry).map_err(|e| StoreError::new(e.to_string()))?,
            );
            text.push('\n');
        }
        write_text(&self.local(HISTORY_FILE), &text)
    }
}

impl HistoryStore for FileStore {
    fn recent_history(&self, limit: usize) -> Result<Vec<HistoryEntry>, StoreError> {
        let mut entries = self.read_history();
        entries.sort_by_key(|e| std::cmp::Reverse(e.timestamp));
        entries.truncate(limit);
        Ok(entries)
    }

    fn append_history(&mut self, mut entry: HistoryEntry) -> Result<(), StoreError> {
        if entry.has_large_parts(HISTORY_BODY_LIMIT) {
            entry.omit_large_parts(HISTORY_BODY_LIMIT);
        }
        let mut entries = self.read_history();
        if let Some(existing) = entries.iter_mut().find(|e| e.id == entry.id) {
            *existing = entry;
        } else {
            entries.push(entry);
        }
        entries.sort_by_key(|e| e.timestamp);
        if entries.len() > HISTORY_KEEP {
            entries.drain(..entries.len() - HISTORY_KEEP);
        }
        self.write_history(&entries)
    }

    fn clear_history(&mut self) -> Result<(), StoreError> {
        write_text(&self.local(HISTORY_FILE), "")
    }
}

impl SessionStore for FileStore {
    fn save_session<S: Serialize + ?Sized>(&mut self, session: &S) -> Result<(), StoreError> {
        let text = serde_json::to_string(session).map_err(|e| StoreError::new(e.to_string()))?;
        write_text(&self.local(SESSION_FILE), &text)
    }

    fn load_session<S: DeserializeOwned>(&self) -> Result<Option<S>, StoreError> {
        match self.session_text() {
            None => Ok(None),
            Some(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| StoreError::new(e.to_string())),
        }
    }
}

pub fn history_entry(store: &FileStore, id: &str) -> Result<Option<HistoryEntry>, String> {
    Ok(store.read_history().into_iter().find(|e| e.id == id))
}

pub fn history_summaries(store: &FileStore, limit: usize) -> Result<Vec<HistorySummary>, String> {
    store
        .recent_history(limit)
        .map(|entries| entries.iter().map(HistoryEntry::summary).collect())
        .map_err(|e| e.to_string())
}

pub fn back_up_session(store: &FileStore) -> Result<Option<String>, String> {
    let source = store.local(SESSION_FILE);
    if !source.is_file() {
        return Ok(None);
    }
    let key = format!("session_unreadable_{}", now_millis());
    std::fs::copy(&source, store.local(&format!("{key}.json")))
        .map_err(|e| format!("cannot back up {}: {e}", source.display()))?;
    Ok(Some(key))
}

pub fn session_array_len(store: &FileStore, path: &str) -> Result<Option<usize>, String> {
    let Some(text) = store.session_text() else {
        return Ok(None);
    };
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Ok(None);
    };
    for key in path
        .trim_start_matches('$')
        .split('.')
        .filter(|k| !k.is_empty())
    {
        match value.get(key) {
            Some(next) => value = next.clone(),
            None => return Ok(None),
        }
    }
    Ok(value.as_array().map(Vec::len))
}

fn err(e: impl std::fmt::Display) -> StoreError {
    StoreError::new(e.to_string())
}

fn write_text(path: &Path, text: &str) -> Result<(), StoreError> {
    atomic_write(path, text).map_err(|e| StoreError::new(e.to_string()))?;
    restrict_owner_only(path);
    Ok(())
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let text = serde_json::to_string_pretty(value).map_err(|e| StoreError::new(e.to_string()))?;
    write_text(path, &text)
}

#[cfg(unix)]
fn restrict_owner_only(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_owner_only(_path: &Path) {}

// â”€â”€ Local state: active environment â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[derive(Debug, Default, Serialize, Deserialize)]
struct LocalState {
    #[serde(default)]
    active: Option<String>,
}

fn read_state(root: &Path) -> LocalState {
    std::fs::read_to_string(root.join(LOCAL_DIR).join(STATE_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn apply_active_environment(environments: &mut [AppEnvironment], active: Option<&str>) {
    for env in environments.iter_mut() {
        env.is_active = active == Some(env.id.as_str());
    }
    if !environments.iter().any(|e| e.is_active)
        && let Some(first) = environments.iter_mut().find(|e| !is_global_environment(e))
    {
        // A fresh clone has no local active environment yet. The global
        // scope never takes the flag by fallback: it is the bottom layer.
        first.is_active = true;
    }
}

// â”€â”€ Secrets overlay â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[derive(Debug, Default, Serialize, Deserialize)]
struct Secrets {
    collections: Vec<Collection>,
    requests: Vec<SavedRequest>,
    environments: Vec<AppEnvironment>,
}

pub(crate) fn write_secrets(
    root: &Path,
    collections: &[Collection],
    requests: &[SavedRequest],
    environments: &[AppEnvironment],
) -> Result<(), StoreError> {
    let secrets = Secrets {
        collections: collections.to_vec(),
        requests: requests.to_vec(),
        environments: environments.to_vec(),
    };
    write_json(&root.join(LOCAL_DIR).join(SECRETS_FILE), &secrets)
}

fn read_secrets(root: &Path) -> Secrets {
    std::fs::read_to_string(root.join(LOCAL_DIR).join(SECRETS_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn merge_secrets(data: &mut FileWorkspaceData, secrets: &Secrets) {
    for request in &mut data.requests {
        if let Some(local) = secrets.requests.iter().find(|r| r.id == request.id) {
            keep_request_secrets(request, local);
        }
    }
    for collection in &mut data.collections {
        if let Some(local) = secrets.collections.iter().find(|c| c.id == collection.id) {
            keep_source_secrets(collection, local);
            keep_credential_vars(collection.variables.iter_mut(), |k| local.variables.get(k));
        }
    }
    for env in &mut data.environments {
        if let Some(local) = secrets.environments.iter().find(|e| e.id == env.id) {
            keep_credential_vars(env.variables.iter_mut(), |k| local.variables.get(k));
        }
    }
}

fn keep_credential_vars<'a>(
    theirs: impl Iterator<Item = (&'a String, &'a mut String)>,
    mine: impl Fn(&str) -> Option<&'a String>,
) {
    for (key, value) in theirs {
        if value.is_empty()
            && is_credential_name(key)
            && let Some(local) = mine(key)
            && is_secret_value(local)
        {
            value.clone_from(local);
        }
    }
}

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
        mine.url.clone_into(&mut theirs.url);
    }
}

fn keep_source_secrets(theirs: &mut Collection, mine: &Collection) {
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

fn keep(theirs: &mut String, mine: &str) {
    let reference_in_file =
        !theirs.trim().is_empty() && !is_secret_value(theirs) && !is_secret_value(mine);
    if !mine.is_empty() && !reference_in_file {
        mine.clone_into(theirs);
    }
}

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

// â”€â”€ Change application â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// Stores a request in the workspace — unless its collection is not this
/// workspace's. A request of a Bruno-style collection folder (registered
/// in the data directory, merged into app state at load) is not this
/// workspace's to store: its folder is its persistence, written by the
/// app's save path. Dropping the change here keeps the workspace files
/// free of a phantom copy that would shadow the folder on the next load.
fn put_request(workspace: &mut Workspace, request: &SavedRequest) {
    if workspace
        .collections
        .iter()
        .any(|c| c.id == request.collection_id)
    {
        match workspace.requests.iter_mut().find(|r| r.id == request.id) {
            Some(existing) => *existing = request.clone(),
            None => workspace.requests.push(request.clone()),
        }
    }
}

fn apply_change(workspace: &mut Workspace, change: &Change) -> Result<(), StoreError> {
    match change {
        Change::PutCollection(collection) => match workspace
            .collections
            .iter_mut()
            .find(|c| c.id == collection.id)
        {
            // As the old upsert: identity and creation time stay, the rest
            // is replaced.
            Some(existing) => {
                existing.name.clone_from(&collection.name);
                existing.source.clone_from(&collection.source);
                existing.variables.clone_from(&collection.variables);
            }
            None => workspace.collections.push(collection.clone()),
        },
        Change::RenameCollection { id, name } => {
            if let Some(c) = workspace.collections.iter_mut().find(|c| &c.id == id) {
                c.name.clone_from(name);
            }
        }
        Change::DeleteCollection { id } => {
            let doomed: HashSet<String> = descendants(&workspace.groups, id, true)
                .into_iter()
                .collect();
            workspace.groups.retain(|g| !doomed.contains(&g.id));
            workspace.requests.retain(|r| {
                r.collection_id != *id && r.group_id.as_ref().is_none_or(|g| !doomed.contains(g))
            });
            workspace.collections.retain(|c| &c.id != id);
        }
        Change::AddGroup(group) => {
            if workspace.groups.iter().any(|g| g.id == group.id) {
                return Err(StoreError::new("UNIQUE constraint failed: groups.id"));
            }
            workspace.groups.push(group.clone());
        }
        Change::RenameGroup { id, name } => {
            if let Some(g) = workspace.groups.iter_mut().find(|g| &g.id == id) {
                g.name.clone_from(name);
            }
        }
        Change::PlaceGroup {
            id,
            parent_id,
            parent_is_collection,
            sort_order,
        } => {
            if let Some(g) = workspace.groups.iter_mut().find(|g| &g.id == id) {
                g.parent_id.clone_from(parent_id);
                g.parent_is_collection = *parent_is_collection;
                g.sort_order = *sort_order;
            }
        }
        Change::DeleteGroup { id } => {
            let mut doomed: HashSet<String> = descendants(&workspace.groups, id, false)
                .into_iter()
                .collect();
            doomed.insert(id.clone());
            workspace.groups.retain(|g| !doomed.contains(&g.id));
            workspace
                .requests
                .retain(|r| r.group_id.as_ref().is_none_or(|g| !doomed.contains(g)));
        }
        Change::PutRequest(request) => put_request(workspace, request),
        Change::RenameRequest { id, name } => {
            if let Some(r) = workspace.requests.iter_mut().find(|r| &r.id == id) {
                r.name.clone_from(name);
            }
        }
        Change::DeleteRequest { id } => workspace.requests.retain(|r| &r.id != id),
        Change::DeleteRequestsIn { collection_id } => {
            workspace
                .requests
                .retain(|r| &r.collection_id != collection_id);
        }
        Change::PutEnvironment(env) => {
            let activate = env.is_active;
            match workspace.environments.iter_mut().find(|e| e.id == env.id) {
                Some(existing) => *existing = env.clone(),
                None => workspace.environments.push(env.clone()),
            }
            if activate {
                for other in &mut workspace.environments {
                    other.is_active = other.id == env.id;
                }
            }
        }
        Change::ActivateEnvironment { id } => {
            for env in &mut workspace.environments {
                env.is_active = id.as_deref() == Some(env.id.as_str());
            }
        }
        Change::DeleteEnvironment { id } => {
            workspace.environments.retain(|e| &e.id != id);
        }
    }
    Ok(())
}

fn descendants(groups: &[Group], parent_id: &str, parent_is_collection: bool) -> Vec<String> {
    let mut claimed: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    let mut changed = true;
    while changed {
        changed = false;
        for g in groups {
            if claimed.contains(g.id.as_str()) {
                continue;
            }
            let direct = g.parent_id == parent_id && g.parent_is_collection == parent_is_collection;
            let nested = !g.parent_is_collection && claimed.contains(g.parent_id.as_str());
            if direct || nested {
                claimed.insert(&g.id);
                out.push(g.id.clone());
                changed = true;
            }
        }
    }
    out
}
