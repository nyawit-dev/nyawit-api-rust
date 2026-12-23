use std::collections::HashMap;

use super::*;
use crate::domain::collection::{Collection, SavedRequest};
use crate::domain::environment::AppEnvironment;
use crate::domain::group::Group;
use crate::message::RequestMsg;
use crate::services::storage;
use crate::test_support::TempDir;

fn app() -> (AppState, TempDir) {
    let dir = TempDir::new("sidebar-delete");
    (crate::app::boot::load(dir.path().to_path_buf()), dir)
}

fn send(state: &mut AppState, msg: SidebarMsg) -> Task<Message> {
    crate::app::update::update(state, Message::Sidebar(msg))
}

/// Collection "acme" holding requests "a" and "b" at its root and "c" and
/// "d" in folder "users", whose subfolder "admins" holds "e".
fn workspace(state: &mut AppState) -> (String, String) {
    let acme = Collection {
        id: "acme".into(),
        name: "Acme API".into(),
        created_at: 0,
        source: None,
        variables: std::collections::BTreeMap::new(),
        variable_descriptions: std::collections::BTreeMap::new(),
        docs: String::new(),
        description: String::new(),
        tags: Vec::new(),
        defaults: Default::default(),
    };
    let users = Group::new("acme".into(), true, "Users".into(), 0);
    let admins = Group::new(users.id.clone(), false, "Admins".into(), 0);
    let mut requests = Vec::new();
    for (name, group) in [
        ("a", None),
        ("b", None),
        ("c", Some(&users.id)),
        ("d", Some(&users.id)),
        ("e", Some(&admins.id)),
    ] {
        let mut request = SavedRequest::new_in_group(
            "acme".into(),
            group.cloned(),
            name.into(),
            i64::try_from(requests.len()).unwrap(),
        );
        request.id = name.into();
        requests.push(request);
    }
    // The collection is a folder in the workspace, as boot reads it.
    let root = state.workspace_dir.join("collections/acme");
    storage::collection_folder::create(&root, "Acme API").unwrap();
    storage::collection_folder::write(
        &root,
        &acme,
        &[users.clone(), admins.clone()],
        &requests,
        Some(&[]),
        nyawit_formats::import::ExportOptions {
            include_secrets: true,
        },
    )
    .unwrap();
    state.folder_collections.insert("acme".into(), root);
    state.collections.push(acme);
    let ids = (users.id.clone(), admins.id.clone());
    state.groups.extend([users, admins]);
    state.requests.insert("acme".into(), requests);
    ids
}

fn request_ids(state: &AppState) -> Vec<&str> {
    state
        .requests
        .values()
        .flatten()
        .map(|r| r.id.as_str())
        .collect()
}

/// Request names in the collection folder on disk (the fixture names
/// its requests a..e, so names stand in for the old stored ids).
fn stored_ids(state: &AppState) -> Vec<String> {
    let Some(root) = state.folder_collections.get("acme") else {
        return Vec::new();
    };
    let mut names: Vec<String> = storage::collection_folder::read(root).map_or_default(|read| {
        read.collections[0]
            .all_requests()
            .into_iter()
            .map(|r| r.name.clone())
            .collect()
    });
    names.sort();
    names
}

#[test]
fn the_confirmation_names_what_goes_and_how_many_requests() {
    let pending = |requests| PendingDelete {
        target: DeleteTarget::Collection("x".into()),
        name: "Acme API".into(),
        requests,
    };
    assert_eq!(pending(0).question(), "Delete 'Acme API'?");
    assert_eq!(pending(1).question(), "Delete 'Acme API' and its request?");
    assert_eq!(
        pending(24).question(),
        "Delete 'Acme API' and its 24 requests?"
    );
}

#[test]
fn collections_and_folders_are_deleted_only_once_confirmed() {
    let (mut state, _dir) = app();
    let (users, _) = workspace(&mut state);
    let _ = send(
        &mut state,
        SidebarMsg::DeleteAsked(DeleteTarget::Folder(users.clone())),
    );
    let pending = state.sidebar.confirm_delete.clone().unwrap();
    assert_eq!(
        pending.question(),
        "Delete 'Users' and its 3 requests?",
        "nested folders count"
    );
    let _ = send(&mut state, SidebarMsg::DeleteCancelled);
    assert_eq!(request_ids(&state).len(), 5, "cancelling keeps everything");

    let _ = send(
        &mut state,
        SidebarMsg::DeleteAsked(DeleteTarget::Folder(users)),
    );
    let _ = send(&mut state, SidebarMsg::DeleteConfirmed);
    assert_eq!(request_ids(&state), ["a", "b"]);
    assert_eq!(stored_ids(&state), ["a", "b"]);
    assert!(state.groups.is_empty());

    let _ = send(
        &mut state,
        SidebarMsg::DeleteAsked(DeleteTarget::Collection("acme".into())),
    );
    assert_eq!(
        state.sidebar.confirm_delete.as_ref().unwrap().question(),
        "Delete 'Acme API' and its 2 requests?"
    );
    let _ = send(&mut state, SidebarMsg::DeleteConfirmed);
    assert!(state.collections.is_empty() && request_ids(&state).is_empty());
}

#[test]
fn an_undone_request_comes_back_as_it_was_and_rebinds_its_tabs() {
    let (mut state, _dir) = app();
    let (users, _) = workspace(&mut state);
    let original = state.requests["acme"][3].clone();
    state.tabs.open_request(&original);
    let tab = state.tabs.active_tab().id.clone();

    let expiry = send(
        &mut state,
        SidebarMsg::DeleteRequest {
            id: "d".into(),
            collection_id: "acme".into(),
        },
    );
    assert_eq!(expiry.units(), 1, "the toast times out");
    assert!(!request_ids(&state).contains(&"d") && !stored_ids(&state).contains(&"d".to_owned()));
    let draft = state.tabs.active_tab();
    assert!(
        draft.saved_as.is_none() && draft.modified,
        "the open tab keeps its content as a draft"
    );

    let _ = send(&mut state, SidebarMsg::UndoDelete);
    let restored = &state.requests["acme"][3];
    assert_eq!(
        (restored.id.as_str(), restored.group_id.as_ref()),
        ("d", Some(&users))
    );
    assert_eq!(restored.sort_order, original.sort_order);
    assert!(stored_ids(&state).contains(&"d".to_owned()));
    let tab = state.tabs.tabs.iter().find(|t| t.id == tab).unwrap();
    assert_eq!(tab.saved_as, Some(("acme".into(), "d".into())));
    assert!(!tab.modified);
    assert!(state.sidebar.undo.is_none());
}

/// What was typed into a deleted request's tab stays unsaved once the
/// deletion is undone.
#[test]
fn a_tab_edited_after_its_request_was_deleted_comes_back_modified() {
    let (mut state, _dir) = app();
    workspace(&mut state);
    let request = state.requests["acme"][0].clone();
    state.tabs.open_request(&request);
    let _ = send(
        &mut state,
        SidebarMsg::DeleteRequest {
            id: "a".into(),
            collection_id: "acme".into(),
        },
    );
    let _ = crate::app::update::update(
        &mut state,
        Message::Request(RequestMsg::UrlChanged("https://edited.example".into())),
    );
    let _ = send(&mut state, SidebarMsg::UndoDelete);
    let tab = state.tabs.active_tab();
    assert_eq!(tab.saved_as, Some(("acme".into(), "a".into())));
    assert!(tab.modified);
}

#[test]
fn only_the_latest_deletion_can_be_undone_until_its_toast_expires() {
    let (mut state, _dir) = app();
    workspace(&mut state);
    let _ = send(
        &mut state,
        SidebarMsg::DeleteRequest {
            id: "a".into(),
            collection_id: "acme".into(),
        },
    );
    let first = state.sidebar.undo.as_ref().unwrap().seq;
    let _ = send(
        &mut state,
        SidebarMsg::DeleteRequest {
            id: "b".into(),
            collection_id: "acme".into(),
        },
    );
    let _ = send(&mut state, SidebarMsg::UndoExpired(first));
    assert_eq!(
        state.sidebar.undo.as_ref().unwrap().item.name(),
        "b",
        "an older timer leaves the newer toast"
    );
    let latest = state.sidebar.undo.as_ref().unwrap().seq;
    let _ = send(&mut state, SidebarMsg::UndoExpired(latest));
    assert!(state.sidebar.undo.is_none());
    let _ = send(&mut state, SidebarMsg::UndoDelete);
    assert!(!request_ids(&state).contains(&"b"));
}

#[test]
fn an_undone_environment_comes_back_with_its_values_and_active_state() {
    let (mut state, _dir) = app();
    for (id, active) in [("dev", false), ("prod", true)] {
        let env = AppEnvironment {
            id: id.into(),
            name: id.into(),
            variables: HashMap::from([("token".to_owned(), format!("{id}-secret"))]),
            is_active: active,
            var_meta: Default::default(),
            extends: None,
        };
        state
            .folder_environments
            .insert(env.id.clone(), state.workspace_dir.clone());
        state.environments.push(env);
    }
    crate::app::boot::persist_workspace_folders(&mut state);
    let _ = send(&mut state, SidebarMsg::EnvironmentDeleted("dev".into()));
    // Plus the seeded global environment, present since boot.
    assert_eq!(state.environments.len(), 2);
    let _ = send(&mut state, SidebarMsg::UndoDelete);
    let ids: Vec<&str> = state
        .environments
        .iter()
        .filter(|e| e.id != "global")
        .map(|e| e.id.as_str())
        .collect();
    assert_eq!(ids, ["dev", "prod"]);
    let dev = state.environments.iter().find(|e| e.id == "dev").unwrap();
    assert_eq!(dev.variables["token"], "dev-secret");
    assert!(
        state
            .environments
            .iter()
            .find(|e| e.id == "prod")
            .unwrap()
            .is_active
    );
    crate::app::boot::persist_workspace_folders(&mut state);
    let stored = storage::bruno_workspace::global_environments(&state.workspace_dir);
    assert!(
        stored.iter().any(|e| e.name == "dev"),
        "the undone environment's file is back: {stored:?}"
    );
}

/// A Bruno-workspace folder collection: deleting it must take its
/// folder, its manifest entry, its registry entry and its environments
/// with it, or the next load (which reads the manifest) resurrects it.
#[test]
fn deleting_a_folder_collection_removes_its_folder_manifest_entry_and_registry_entry() {
    let (mut state, _dir) = app();
    let root = state.workspace_dir.join("collections").join("satu");
    nyawit_store::collection_folder::create(&root, "Satu").unwrap();
    let manifest = nyawit_store::bruno_workspace::WorkspaceManifest {
        name: "WS".to_owned(),
        collections: vec![nyawit_store::bruno_workspace::WorkspaceCollectionRef {
            name: "Satu".to_owned(),
            path: root.clone(),
            remote: None,
        }],
        extra: serde_yaml_bw::Value::Mapping(Default::default()),
        info_extra: serde_yaml_bw::Value::Mapping(Default::default()),
    };
    nyawit_store::bruno_workspace::write_manifest(&state.workspace_dir, &manifest).unwrap();
    state.collections.push(Collection {
        id: "satu-fold".into(),
        name: "Satu".into(),
        created_at: 0,
        source: None,
        variables: Default::default(),
        variable_descriptions: Default::default(),
        docs: String::new(),
        description: String::new(),
        tags: Vec::new(),
        defaults: Default::default(),
    });
    state
        .folder_collections
        .insert("satu-fold".to_owned(), root.clone());
    state.collection_folders.open(&root, "Satu").unwrap();
    state.environments.push(AppEnvironment {
        id: "folder-env".into(),
        name: "Folder env".into(),
        variables: Default::default(),
        is_active: false,
        var_meta: Default::default(),
        extends: None,
    });
    state
        .folder_environments
        .insert("folder-env".to_owned(), root.clone());
    assert!(root.exists(), "the folder collection starts on disk");

    let _ = send(
        &mut state,
        SidebarMsg::DeleteAsked(DeleteTarget::Collection("satu-fold".into())),
    );
    let _ = send(&mut state, SidebarMsg::DeleteConfirmed);

    assert!(!root.exists(), "its folder is removed from disk");
    let manifest = nyawit_store::bruno_workspace::read_manifest(&state.workspace_dir).unwrap();
    assert!(
        manifest.collections.is_empty(),
        "its manifest entry is gone"
    );
    assert!(
        state
            .collection_folders
            .recent()
            .iter()
            .all(|folder| folder.path != root),
        "its opened-folders registry entry is gone"
    );
    assert!(
        state.environments.iter().all(|e| e.id != "folder-env"),
        "its folder environments go with it"
    );
    assert!(state.collections.is_empty());
    assert!(!state.folder_collections.contains_key("satu-fold"));
}

#[test]
fn deleting_an_external_folder_collection_unlinks_it_without_deleting_files_on_disk() {
    let (mut state, _dir) = app();
    // Outside the workspace folder entirely: deleting unlinks it.
    let external_dir = TempDir::new("sidebar-delete-external");
    let external = external_dir.path().join("servertest");
    nyawit_store::collection_folder::create(&external, "Servertest").unwrap();
    state.collections.push(Collection {
        id: "ext-fold".into(),
        name: "Servertest".into(),
        created_at: 0,
        source: None,
        variables: Default::default(),
        variable_descriptions: Default::default(),
        docs: String::new(),
        description: String::new(),
        tags: Vec::new(),
        defaults: Default::default(),
    });
    state
        .folder_collections
        .insert("ext-fold".to_owned(), external.clone());
    state
        .collection_folders
        .open(&external, "Servertest")
        .unwrap();

    let _ = send(
        &mut state,
        SidebarMsg::DeleteAsked(DeleteTarget::Collection("ext-fold".into())),
    );
    let _ = send(&mut state, SidebarMsg::DeleteConfirmed);

    assert!(
        external.exists(),
        "external collection folder on disk must not be deleted"
    );
    assert!(
        state
            .collection_folders
            .recent()
            .iter()
            .all(|folder| folder.path != external)
    );
    assert!(state.collections.is_empty());
}

#[test]
fn tabs_of_a_deleted_collection_save_through_the_dialog_not_into_a_ghost() {
    let (mut state, _dir) = app();
    workspace(&mut state);
    let request = state.requests["acme"][0].clone();
    state.tabs.open_request(&request);
    let _ = send(
        &mut state,
        SidebarMsg::DeleteAsked(DeleteTarget::Collection("acme".into())),
    );
    let _ = send(&mut state, SidebarMsg::DeleteConfirmed);
    let _ = crate::app::update::update(&mut state, Message::Request(RequestMsg::SaveRequest));
    assert!(state.save_dialog.is_some(), "the save asks where to put it");
    assert!(
        stored_ids(&state).is_empty(),
        "nothing was written under the deleted collection"
    );
}
