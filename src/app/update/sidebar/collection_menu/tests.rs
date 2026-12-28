use super::handle;
use crate::app::AppState;
use crate::message::SidebarMsg;
use crate::state::sidebar::{CreateCollectionDialog, NewFileKind};
use crate::test_support::TempDir;

fn app() -> (AppState, TempDir) {
    let dir = TempDir::new("collection-menu");
    let state = crate::app::boot::load(dir.path().to_path_buf());
    (state, dir)
}

fn send(state: &mut AppState, msg: SidebarMsg) {
    if matches!(msg, SidebarMsg::NewCollection) {
        let _ = crate::app::update::update(state, crate::message::Message::Sidebar(msg));
    } else {
        let task = handle(state, msg);
        crate::app::settle(state, task);
    }
}

#[test]
fn folder_name_derivation_matches_bruno() {
    assert_eq!(
        CreateCollectionDialog::derive_folder_name("toko/api"),
        "toko-api"
    );
    assert_eq!(
        CreateCollectionDialog::derive_folder_name("Toko API"),
        "Toko API"
    );
}

#[test]
fn create_dialog_validates_and_writes_yaml() {
    let (mut state, dir) = app();
    send(&mut state, SidebarMsg::CreateCollectionOpened);
    assert!(state.sidebar.create_collection.is_some());
    send(&mut state, SidebarMsg::CreateCollectionConfirmed);
    assert!(
        state
            .sidebar
            .create_collection
            .as_ref()
            .is_some_and(|d| d.name_error),
        "empty name shows Bruno's required error"
    );
    let location = dir.path().join("picked");
    std::fs::create_dir_all(&location).unwrap();
    send(
        &mut state,
        SidebarMsg::CreateCollectionNameChanged("Toko API".into()),
    );
    send(
        &mut state,
        SidebarMsg::CreateCollectionLocationChanged(location.display().to_string()),
    );
    send(&mut state, SidebarMsg::CreateCollectionFolderEditToggled);
    send(
        &mut state,
        SidebarMsg::CreateCollectionFolderNameChanged("toko-api".into()),
    );
    send(&mut state, SidebarMsg::CreateCollectionConfirmed);
    let root = location.join("toko-api");
    let marker = std::fs::read_to_string(root.join("opencollection.yml")).unwrap();
    assert!(marker.contains("name: Toko API"), "{marker}");
    assert!(!root.join("environments").exists());
    assert!(
        state.collections.iter().any(|c| c.name == "Toko API"),
        "created collection is open"
    );
}

#[test]
fn create_collision_gets_bruno_space_suffix() {
    let (mut state, dir) = app();
    let location = dir.path().join("picked");
    std::fs::create_dir_all(location.join("toko-api")).unwrap();
    send(&mut state, SidebarMsg::CreateCollectionOpened);
    send(
        &mut state,
        SidebarMsg::CreateCollectionNameChanged("toko-api".into()),
    );
    send(
        &mut state,
        SidebarMsg::CreateCollectionLocationChanged(location.display().to_string()),
    );
    send(&mut state, SidebarMsg::CreateCollectionConfirmed);
    assert!(location.join("toko-api 1/opencollection.yml").exists());
}

#[test]
fn create_bru_format_is_refused() {
    let (mut state, dir) = app();
    let location = dir.path().join("picked");
    std::fs::create_dir_all(&location).unwrap();
    send(&mut state, SidebarMsg::CreateCollectionOpened);
    send(
        &mut state,
        SidebarMsg::CreateCollectionNameChanged("Bru Coll".into()),
    );
    send(
        &mut state,
        SidebarMsg::CreateCollectionLocationChanged(location.display().to_string()),
    );
    send(
        &mut state,
        SidebarMsg::CreateCollectionFormatChanged(
            nyawit_store::collection_folder::CollectionFileFormat::Bru,
        ),
    );
    send(&mut state, SidebarMsg::CreateCollectionConfirmed);
    // New collections are OpenCollection YAML only: creating the
    // legacy .bru format is refused and writes no bruno.json.
    assert!(!location.join("Bru Coll/bruno.json").exists());
    assert!(!location.join("Bru Coll/opencollection.yml").exists());
}

#[test]
fn new_app_and_js_files_appear_and_survive_save() {
    let (mut state, _dir) = app();
    send(&mut state, SidebarMsg::NewCollection);
    let collection_id = state.collections[0].id.clone();
    let root = state.folder_collections[&collection_id].clone();
    for (kind, name) in [(NewFileKind::App, "dashboard"), (NewFileKind::Js, "utils")] {
        send(
            &mut state,
            SidebarMsg::NewFileOpened {
                parent_id: collection_id.clone(),
                parent_is_collection: true,
                kind,
            },
        );
        send(&mut state, SidebarMsg::NewFileNameChanged(name.into()));
        send(&mut state, SidebarMsg::NewFileConfirmed);
    }
    assert!(root.join("dashboard.yml").exists());
    assert!(root.join("utils.js").exists());
    assert_eq!(state.sidebar.collection_files.len(), 2);
    // A collection save must not delete the app as a stale request.
    crate::app::boot::persist_workspace_folders(&mut state);
    assert!(root.join("dashboard.yml").exists());
    assert!(root.join("utils.js").exists());
}

#[test]
fn remove_keeps_files_on_disk() {
    let (mut state, dir) = app();
    send(&mut state, SidebarMsg::NewCollection);
    let collection_id = state.collections[0].id.clone();
    let root = state.folder_collections[&collection_id].clone();
    send(
        &mut state,
        SidebarMsg::RemoveCollectionAsked(collection_id.clone()),
    );
    assert!(state.sidebar.remove_collection.is_some());
    send(&mut state, SidebarMsg::RemoveCollectionConfirmed);
    assert!(root.join("opencollection.yml").exists());
    assert!(
        !state.collections.iter().any(|c| c.id == collection_id),
        "collection closed"
    );
    // Reopening must not resurrect it from its folder under
    // collections/: YAML collections are manifest-driven.
    let reopened = crate::app::boot::load(dir.path().to_path_buf());
    assert!(
        !reopened.collections.iter().any(|c| c.id == collection_id),
        "removed collection stays removed after reopen"
    );
}

#[test]
fn ignore_folder_writes_marker_and_leaves_tree() {
    let (mut state, _dir) = app();
    send(&mut state, SidebarMsg::NewCollection);
    let collection_id = state.collections[0].id.clone();
    let root = state.folder_collections[&collection_id].clone();
    send(
        &mut state,
        SidebarMsg::NewFileOpened {
            parent_id: collection_id,
            parent_is_collection: true,
            kind: NewFileKind::Folder,
        },
    );
    send(&mut state, SidebarMsg::NewFileNameChanged("users".into()));
    send(&mut state, SidebarMsg::NewFileConfirmed);
    assert!(
        root.join("users").exists(),
        "folder on disk before ignore: {:?}",
        std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>()
    );
    let folder_id = state.groups[0].id.clone();
    send(&mut state, SidebarMsg::IgnoreFolder(folder_id));
    let marker = std::fs::read_to_string(root.join("opencollection.yml")).unwrap();
    assert!(marker.contains("users"), "{marker}");
    assert!(root.join("users").exists(), "files stay");
}

#[test]
fn remove_closes_its_environments_and_refuses_dirty_tabs() {
    let (mut state, _dir) = app();
    send(&mut state, SidebarMsg::NewCollection);
    let collection_id = state.collections[0].id.clone();
    let root = state.folder_collections[&collection_id].clone();
    // A folder environment of this collection, and a dirty tab of it.
    state
        .environments
        .push(crate::domain::environment::AppEnvironment {
            id: "col-env".into(),
            name: "ColEnv".into(),
            variables: [("apiKey".to_owned(), "col-secret".to_owned())].into(),
            is_active: false,
            var_meta: Default::default(),
            extends: None,
        });
    state
        .folder_environments
        .insert("col-env".into(), root.clone());
    let mut request =
        crate::domain::collection::SavedRequest::new_in(collection_id.clone(), "Health".into());
    request.id = "req".into();
    request.url = "https://x.io/health".into();
    state
        .requests
        .insert(collection_id.clone(), vec![request.clone()]);
    state.tabs.open_request(&request);
    state
        .tabs
        .active_tab_mut()
        .set_url("https://x.io/changed".into());
    state.tabs.active_tab_mut().modified = true;

    send(
        &mut state,
        SidebarMsg::RemoveCollectionAsked(collection_id.clone()),
    );
    send(&mut state, SidebarMsg::RemoveCollectionConfirmed);
    assert!(
        state.collections.iter().any(|c| c.id == collection_id),
        "a dirty tab blocks the removal instead of being closed silently"
    );

    // Discard the edit; now the removal goes through and takes the
    // collection's environment with it (not left as a global).
    state
        .tabs
        .active_tab_mut()
        .set_url("https://x.io/health".into());
    state.tabs.active_tab_mut().modified = false;
    send(
        &mut state,
        SidebarMsg::RemoveCollectionAsked(collection_id.clone()),
    );
    send(&mut state, SidebarMsg::RemoveCollectionConfirmed);
    assert!(!state.collections.iter().any(|c| c.id == collection_id));
    assert!(
        !state.environments.iter().any(|e| e.id == "col-env"),
        "the folder environment closes with its collection"
    );
    assert!(!state.folder_environments.contains_key("col-env"));
}
