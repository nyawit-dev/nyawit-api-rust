pub mod bruno_workspace;
pub mod collection_folder;
pub mod collection_registry;
pub mod file_store;
pub mod file_workspace;
pub mod templates;

mod data_dir;
mod thread;
mod workspaces;

use std::borrow::Cow;
use std::path::Path;

use nyawit_core::domain::collection::{Collection, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::Group;
use nyawit_core::domain::history::{HISTORY_BODY_LIMIT, HistoryEntry};
use nyawit_core::store::{Change, HistoryStore, SessionStore, WorkspaceStore};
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
pub use file_store::{back_up_session, history_entry, history_summaries, session_array_len};
pub use thread::StoreThread;
pub use workspaces::{
    DEFAULT_WORKSPACE_NAME, REGISTRY_FILE, WorkspaceError, WorkspaceInfo, WorkspaceRegistry,
};

pub fn open(dir: &Path) -> Result<FileStore, nyawit_core::store::StoreError> {
    FileStore::open(dir)
}

fn apply_one(store: &FileStore, change: Change) -> Result<(), String> {
    let mut store = store.clone();
    store.apply(&[change]).map_err(|e| e.to_string())
}

fn loaded(store: &FileStore) -> Result<nyawit_core::store::Workspace, String> {
    store.load_workspace().map_err(|e| e.to_string())
}

pub fn get_collections(store: &FileStore) -> Result<Vec<Collection>, String> {
    Ok(loaded(store)?.collections)
}

pub fn create_collection(store: &FileStore, c: &Collection) -> Result<(), String> {
    if loaded(store)?.collections.iter().any(|x| x.id == c.id) {
        return Err("UNIQUE constraint failed: collections.id".to_owned());
    }
    apply_one(store, Change::PutCollection(c.clone()))
}

pub fn update_collection(store: &FileStore, id: &str, name: &str) -> Result<(), String> {
    apply_one(
        store,
        Change::RenameCollection {
            id: id.to_owned(),
            name: name.to_owned(),
        },
    )
}

pub fn delete_collection(store: &FileStore, id: &str) -> Result<(), String> {
    apply_one(store, Change::DeleteCollection { id: id.to_owned() })
}

pub fn get_groups(store: &FileStore) -> Result<Vec<Group>, String> {
    Ok(loaded(store)?.groups)
}

pub fn create_group(store: &FileStore, g: &Group) -> Result<(), String> {
    apply_one(store, Change::AddGroup(g.clone()))
}

pub fn update_group(store: &FileStore, id: &str, name: &str) -> Result<(), String> {
    apply_one(
        store,
        Change::RenameGroup {
            id: id.to_owned(),
            name: name.to_owned(),
        },
    )
}

pub fn update_group_placement(
    store: &FileStore,
    id: &str,
    parent_id: &str,
    parent_is_collection: bool,
    sort_order: i64,
) -> Result<(), String> {
    apply_one(
        store,
        Change::PlaceGroup {
            id: id.to_owned(),
            parent_id: parent_id.to_owned(),
            parent_is_collection,
            sort_order,
        },
    )
}

pub fn delete_group(store: &FileStore, id: &str) -> Result<(), String> {
    apply_one(store, Change::DeleteGroup { id: id.to_owned() })
}

pub fn get_environments(store: &FileStore) -> Result<Vec<AppEnvironment>, String> {
    Ok(loaded(store)?.environments)
}

pub fn save_environment(store: &FileStore, env: &AppEnvironment) -> Result<(), String> {
    apply_one(store, Change::PutEnvironment(env.clone()))
}

pub fn set_active_environment(store: &FileStore, id: Option<&str>) -> Result<(), String> {
    apply_one(
        store,
        Change::ActivateEnvironment {
            id: id.map(str::to_owned),
        },
    )
}

pub fn delete_environment(store: &FileStore, id: &str) -> Result<(), String> {
    apply_one(store, Change::DeleteEnvironment { id: id.to_owned() })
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

pub fn get_requests(store: &FileStore, collection_id: &str) -> Result<Vec<SavedRequest>, String> {
    Ok(loaded(store)?
        .requests
        .into_iter()
        .filter(|r| r.collection_id == collection_id)
        .collect())
}

pub fn create_request(store: &FileStore, req: &SavedRequest) -> Result<(), String> {
    apply_one(store, Change::PutRequest(Box::new(req.clone())))
}

pub fn delete_request(store: &FileStore, id: &str) -> Result<(), String> {
    apply_one(store, Change::DeleteRequest { id: id.to_owned() })
}

pub fn delete_requests_for_collection(
    store: &FileStore,
    collection_id: &str,
) -> Result<(), String> {
    apply_one(
        store,
        Change::DeleteRequestsIn {
            collection_id: collection_id.to_owned(),
        },
    )
}
