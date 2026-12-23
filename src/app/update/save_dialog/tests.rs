use super::*;
use crate::domain::collection::Collection;
use crate::domain::group::Group;
use crate::message::RequestMsg;
use crate::services::storage;
use crate::test_support::TempDir;

fn app() -> (AppState, TempDir) {
    let dir = TempDir::new("save-dialog");
    let mut state = crate::app::boot::load(dir.path().to_path_buf());
    for id in ["api", "other"] {
        let collection = Collection {
            id: id.into(),
            name: id.into(),
            created_at: 0,
            source: None,
            variables: std::collections::BTreeMap::new(),
            variable_descriptions: std::collections::BTreeMap::new(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        };
        let root = state.workspace_dir.join("collections").join(id);
        storage::collection_folder::create(&root, id).unwrap();
        state.folder_collections.insert(id.into(), root);
        state.collections.push(collection);
    }
    (state, dir)
}

fn send(state: &mut AppState, msg: Message) {
    let _ = crate::app::update::update(state, msg);
}

fn dialog(state: &mut AppState, msg: SaveDialogMsg) {
    send(state, Message::SaveDialog(msg));
}

fn new_tab_with_url(state: &mut AppState, url: &str) -> String {
    send(state, Message::Request(RequestMsg::NewTab));
    send(state, Message::Request(RequestMsg::UrlChanged(url.into())));
    state.tabs.active_tab().id.clone()
}

fn saved_in(state: &AppState, collection: &str) -> Vec<(String, Option<String>)> {
    state
        .requests
        .get(collection)
        .into_iter()
        .flatten()
        .map(|r| (r.name.clone(), r.group_id.clone()))
        .collect()
}

#[test]
fn without_a_location_nothing_is_saved() {
    let (mut state, _dir) = app();
    new_tab_with_url(&mut state, "https://api.example.com/users");
    send(&mut state, Message::Request(RequestMsg::SaveRequest));
    assert_eq!(
        state.save_dialog.as_ref().unwrap().parent,
        None,
        "no collection is guessed"
    );
    dialog(&mut state, SaveDialogMsg::Confirm);
    assert!(
        state.save_dialog.is_some(),
        "the dialog waits for a location"
    );
    assert!(state.requests.values().all(Vec::is_empty));
}

#[test]
fn the_dialog_saves_the_tab_it_was_opened_for() {
    let (mut state, _dir) = app();
    let first = new_tab_with_url(&mut state, "https://api.example.com/first");
    send(&mut state, Message::Request(RequestMsg::SaveRequest));
    new_tab_with_url(&mut state, "https://api.example.com/second");
    dialog(&mut state, SaveDialogMsg::NameChanged("First".into()));
    dialog(&mut state, SaveDialogMsg::ParentSelected("other".into()));
    dialog(&mut state, SaveDialogMsg::Confirm);
    assert_eq!(saved_in(&state, "other"), [("First".to_owned(), None)]);
    let first = state.tabs.tabs.iter().find(|t| t.id == first).unwrap();
    assert!(first.saved_as.as_ref().is_some_and(|(c, _)| c == "other"));
    assert!(
        state.tabs.active_tab().saved_as.is_none(),
        "the tab in front stays unsaved"
    );
}

#[test]
fn ticking_new_collection_drops_the_picked_folder() {
    let (mut state, _dir) = app();
    let folder = Group::new("api".into(), true, "Users".into(), 0);
    let folder_id = folder.id.clone();
    state.groups.push(folder);
    new_tab_with_url(&mut state, "https://api.example.com/users");
    send(&mut state, Message::Request(RequestMsg::SaveRequest));
    dialog(&mut state, SaveDialogMsg::ParentSelected(folder_id));
    dialog(&mut state, SaveDialogMsg::ToggleNewCollection);
    dialog(
        &mut state,
        SaveDialogMsg::NewCollectionNameChanged("Billing".into()),
    );
    dialog(&mut state, SaveDialogMsg::Confirm);
    let billing = state
        .collections
        .iter()
        .find(|c| c.name == "Billing")
        .unwrap()
        .id
        .clone();
    assert_eq!(saved_in(&state, &billing).len(), 1);
    assert_eq!(
        saved_in(&state, &billing)[0].1,
        None,
        "not filed under the old folder"
    );
    assert!(saved_in(&state, "api").is_empty());
}

#[test]
fn a_tab_whose_collection_is_gone_asks_where_to_save() {
    let (mut state, _dir) = app();
    new_tab_with_url(&mut state, "https://api.example.com/users");
    send(&mut state, Message::Request(RequestMsg::SaveRequest));
    dialog(&mut state, SaveDialogMsg::ParentSelected("api".into()));
    dialog(&mut state, SaveDialogMsg::Confirm);
    assert_eq!(saved_in(&state, "api").len(), 1);

    // Removed behind the tab's back, as a git pull or restore does.
    state.collections.retain(|c| c.id != "api");
    state.requests.remove("api");
    send(&mut state, Message::Request(RequestMsg::SaveRequest));
    assert!(
        state.save_dialog.is_some(),
        "the save asks instead of writing an orphan"
    );
    let root = state.folder_collections["api"].clone();
    let stored = storage::collection_folder::read(&root).unwrap();
    assert_eq!(
        stored.collections[0].all_requests().len(),
        1,
        "only the first save was written"
    );
}

#[test]
fn a_restored_tab_with_a_stale_link_saves_to_its_own_file() {
    // The reported session: same-named duplicates in the collection and
    // a tab restored with a pre-file-identity link that resolves to
    // nothing. Save must write back to its file, not ask for a name and
    // location and write another duplicate.
    let (mut state, _dir) = app();
    let cookie = |id: &str| {
        let mut request =
            crate::domain::collection::SavedRequest::new_in("api".into(), "{{url}}cookies".into());
        request.id = id.into();
        request.url = "{{url}}cookies".into();
        request
    };
    let original = cookie("oc-aaa");
    state
        .requests
        .insert("api".into(), vec![cookie("oc-aaa"), cookie("oc-bbb")]);
    state.tabs.open_request(&original);
    let tab = state.tabs.active_tab_mut();
    tab.saved_as = Some(("legacy-collection".into(), "legacy-request".into()));
    tab.set_url("{{url}}cookies?fresh=1".into());
    tab.modified = true;

    send(&mut state, Message::Request(RequestMsg::SaveRequest));

    assert!(
        state.save_dialog.is_none(),
        "no Name + Location dialog for a tab that came from a file"
    );
    let saved = &state.requests["api"];
    assert_eq!(saved.len(), 2, "no new duplicate was written");
    assert!(
        saved.iter().any(|r| r.url == "{{url}}cookies?fresh=1"),
        "the edit landed in the collection"
    );
    assert!(!state.tabs.active_tab().modified);
}

#[test]
fn a_saved_tab_saves_in_place_keeping_its_folder_and_order() {
    let (mut state, _dir) = app();
    let folder = Group::new("api".into(), true, "Users".into(), 0);
    let folder_id = folder.id.clone();
    state.groups.push(folder);
    new_tab_with_url(&mut state, "https://api.example.com/users");
    send(&mut state, Message::Request(RequestMsg::SaveRequest));
    dialog(&mut state, SaveDialogMsg::ParentSelected(folder_id.clone()));
    dialog(&mut state, SaveDialogMsg::Confirm);
    send(
        &mut state,
        Message::Request(RequestMsg::UrlChanged(
            "https://api.example.com/users?page=2".into(),
        )),
    );
    send(&mut state, Message::Request(RequestMsg::SaveRequest));
    assert!(state.save_dialog.is_none());
    let saved = &state.requests["api"];
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].group_id.as_ref(), Some(&folder_id));
    assert_eq!(saved[0].url, "https://api.example.com/users?page=2");
    assert!(state.sidebar.expanded.contains(&folder_id));
}

#[test]
fn a_saved_tab_keeps_its_request_when_the_dialog_rehomes_it() {
    let (mut state, _dir) = app();
    let folder = Group::new("api".into(), true, "Users".into(), 0);
    let folder_id = folder.id.clone();
    state.groups.push(folder);
    new_tab_with_url(&mut state, "https://api.example.com/users");
    send(&mut state, Message::Request(RequestMsg::SaveRequest));
    dialog(&mut state, SaveDialogMsg::ParentSelected(folder_id.clone()));
    dialog(&mut state, SaveDialogMsg::Confirm);
    let request_id = state.tabs.active_tab().saved_as.clone().unwrap().1;
    assert_eq!(
        saved_in(&state, "api"),
        [(
            "https://api.example.com/users".to_owned(),
            Some(folder_id.clone())
        )]
    );

    // The folder disappears behind the tab's back, so the next save
    // cannot resolve in place and asks for a location instead.
    state.groups.retain(|g| g.id != folder_id);
    send(
        &mut state,
        Message::Request(RequestMsg::UrlChanged(
            "https://api.example.com/users?page=2".into(),
        )),
    );
    send(&mut state, Message::Request(RequestMsg::SaveRequest));
    assert!(state.save_dialog.is_some(), "the save asks for a location");

    dialog(&mut state, SaveDialogMsg::ParentSelected("api".into()));
    dialog(&mut state, SaveDialogMsg::Confirm);

    assert!(state.save_dialog.is_none());
    let saved = &state.requests["api"];
    assert_eq!(
        saved.len(),
        1,
        "no duplicate was written beside the original"
    );
    assert_eq!(saved[0].id, request_id, "the request keeps its id");
    assert_eq!(saved[0].group_id, None, "filed at the chosen root");
    assert_eq!(saved[0].url, "https://api.example.com/users?page=2");
    assert_eq!(
        state.tabs.active_tab().saved_as,
        Some(("api".into(), request_id))
    );
    assert!(!state.tabs.active_tab().modified);
}
