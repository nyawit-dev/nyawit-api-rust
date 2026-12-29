pub mod bruno_workspace;
pub mod collection_folder;
pub mod collection_registry;
pub mod collection_secrets;
pub mod env_secrets;
pub mod file_store;
pub mod legacy_workspace;
pub mod oauth_tokens;
pub mod panic_log;
pub mod scenario_files;
pub mod templates;

mod data_dir;
mod thread;
mod workspaces;

use std::borrow::Cow;
use std::path::Path;

use nyawit_core::domain::history::{HISTORY_BODY_LIMIT, HistoryEntry};
use nyawit_core::store::{HistoryStore, SessionStore};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub use bruno_workspace::create as create_bruno_workspace;
pub use bruno_workspace::{
    BrunoWorkspaceError, WORKSPACE_YML, WorkspaceCollectionRef, WorkspaceManifest,
};
pub use collection_folder::{
    CollectionFolderError, create as create_collection_folder, is_collection_folder,
};
pub use collection_registry::{
    COLLECTION_FOLDERS_FILE, CollectionFolderInfo, CollectionFolderRegistry,
    CollectionRegistryError,
};
pub use data_dir::{
    AppData, DataDirLock, ReadOnly, create_private_dir, migrate_local_state, open_app_data,
    open_app_data_with_state,
};
pub use file_store::FileStore;
pub use file_store::{
    back_up_session, delete_history_entry, history_entry, history_summaries, prune_history,
    session_array_len,
};
pub use panic_log::install_panic_hook;
pub use thread::StoreThread;
pub use workspaces::{
    DEFAULT_WORKSPACE_NAME, REGISTRY_FILE, WorkspaceError, WorkspaceInfo, WorkspaceRegistry,
};

/// Parse YAML written by older builds (or Bruno) that the stricter
/// `serde_yaml_bw` rejects — duplicate keys, anchors, custom tags.
/// The maintained parser stays first; the legacy one only rescues
/// files that would otherwise read as corrupt and silently fall back
/// to an empty default workspace/collection list.
pub(crate) fn yaml_from_str<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    match serde_yaml_bw::from_str(text) {
        Ok(value) => Ok(value),
        Err(bw_error) => serde_yaml::from_str(text).map_err(|_| bw_error.to_string()),
    }
}

pub fn open(dir: &Path) -> Result<FileStore, nyawit_core::store::StoreError> {
    FileStore::open(dir)
}

pub fn open_with_state(
    dir: &Path,
    state_root: &Path,
) -> Result<FileStore, nyawit_core::store::StoreError> {
    FileStore::open_with_state(dir, state_root)
}

pub fn get_history(store: &FileStore) -> Result<Vec<HistoryEntry>, String> {
    store.recent_history(100).map_err(|e| e.to_string())
}

pub fn add_history<'a>(
    store: &FileStore,
    entry: impl Into<Cow<'a, HistoryEntry>>,
) -> Result<(), String> {
    let mut entry = entry.into().into_owned();
    if entry.has_large_parts(HISTORY_BODY_LIMIT) {
        entry.omit_large_parts(HISTORY_BODY_LIMIT);
    }
    store
        .clone()
        .append_history(entry)
        .map_err(|e| e.to_string())
}

pub fn clear_history(store: &FileStore) -> Result<(), String> {
    store.clone().clear_history().map_err(|e| e.to_string())
}

pub fn save_session<T: Serialize + ?Sized>(store: &FileStore, session: &T) -> Result<(), String> {
    store
        .clone()
        .save_session(session)
        .map_err(|e| e.to_string())
}

pub fn load_session<T: DeserializeOwned>(store: &FileStore) -> Result<Option<T>, String> {
    store.load_session().map_err(|e| e.to_string())
}
