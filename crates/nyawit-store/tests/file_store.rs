use nyawit_core::domain::collection::{Collection, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::Group;
use nyawit_core::domain::history::HistoryEntry;
use nyawit_core::store::{Change, HistoryStore, SessionStore, WorkspaceStore};
use nyawit_store::FileStore;
use nyawit_testkit::TempDir;

fn collection() -> Collection {
    Collection {
        id: "col-1".into(),
        name: "Payments API".into(),
        created_at: 7,
        source: None,
        variables: Default::default(),
        variable_descriptions: Default::default(),
    }
}

fn group() -> Group {
    Group {
        id: "grp-1".into(),
        parent_id: "col-1".into(),
        parent_is_collection: true,
        name: "Invoices".into(),
        sort_order: 1,
    }
}

fn request() -> SavedRequest {
    let mut request = SavedRequest::new_in("col-1".into(), "req-1".into());
    request.group_id = Some("grp-1".into());
    request.name = "Create invoice".into();
    request.bearer_token = "sekret-token".into();
    request
}

fn environment(id: &str, active: bool) -> AppEnvironment {
    AppEnvironment {
        id: id.into(),
        name: id.into(),
        variables: [("api_token".into(), "sekret-env".into())]
            .into_iter()
            .collect(),
        is_active: active,
        var_meta: Default::default(),
        extends: None,
    }
}

#[test]
fn changes_land_in_files_and_survive_reopen() {
    let dir = TempDir::new("file-store-roundtrip");
    let mut store = FileStore::open(dir.path()).unwrap();
    store
        .apply(&[
            Change::PutCollection(collection()),
            Change::AddGroup(group()),
            Change::PutRequest(Box::new(request())),
            Change::PutEnvironment(environment("env-1", true)),
        ])
        .unwrap();

    let reopened = FileStore::open(dir.path()).unwrap();
    let workspace = reopened.load_workspace().unwrap();
    assert_eq!(workspace.collections.len(), 1);
    assert_eq!(workspace.groups[0].parent_id, "col-1");
    assert_eq!(workspace.requests.len(), 1);
    assert_eq!(
        workspace.requests[0].bearer_token, "sekret-token",
        "the local secret is merged back"
    );
    assert!(workspace.environments[0].is_active);
    assert_eq!(
        workspace.environments[0].variables["api_token"], "sekret-env",
        "environment credentials merge back too"
    );

    let yaml = std::fs::read_to_string(
        dir.path()
            .join("collections/payments-api-col1/invoices-grp1/create-invoice.nyawit.yaml"),
    )
    .unwrap();
    assert!(
        !yaml.contains("sekret-token"),
        "secrets never reach the files: {yaml}"
    );
}

#[test]
fn a_failed_change_batch_writes_nothing() {
    let dir = TempDir::new("file-store-atomic");
    let mut store = FileStore::open(dir.path()).unwrap();
    let result = store.apply(&[
        Change::PutCollection(collection()),
        Change::AddGroup(group()),
        Change::AddGroup(group()),
    ]);
    assert!(result.is_err());
    let reopened = FileStore::open(dir.path()).unwrap();
    let workspace = reopened.load_workspace().unwrap();
    assert!(workspace.collections.is_empty() && workspace.groups.is_empty());
}

#[test]
fn deleting_a_collection_takes_its_groups_and_requests() {
    let dir = TempDir::new("file-store-delete");
    let mut store = FileStore::open(dir.path()).unwrap();
    store
        .apply(&[
            Change::PutCollection(collection()),
            Change::AddGroup(group()),
            Change::PutRequest(Box::new(request())),
        ])
        .unwrap();
    store
        .apply(&[Change::DeleteCollection { id: "col-1".into() }])
        .unwrap();
    let workspace = FileStore::open(dir.path())
        .unwrap()
        .load_workspace()
        .unwrap();
    assert!(workspace.collections.is_empty());
    assert!(workspace.groups.is_empty() && workspace.requests.is_empty());
}

#[test]
fn history_round_trips_and_clears() {
    let dir = TempDir::new("file-store-history");
    let mut store = FileStore::open(dir.path()).unwrap();
    for i in 0..3 {
        let mut entry = HistoryEntry::new(request(), 200 + i, i64::from(i));
        entry.timestamp = 100 + i64::from(i);
        store.append_history(entry).unwrap();
    }
    assert_eq!(store.recent_history(2).unwrap().len(), 2);
    assert_eq!(store.recent_history(10).unwrap()[0].timestamp, 102);

    let reopened = FileStore::open(dir.path()).unwrap();
    assert_eq!(reopened.recent_history(10).unwrap().len(), 3);

    let mut reopened = reopened;
    reopened.clear_history().unwrap();
    assert!(reopened.recent_history(10).unwrap().is_empty());
}

#[test]
fn session_round_trips_and_unreadable_ones_are_backed_up() {
    let dir = TempDir::new("file-store-session");
    let mut store = FileStore::open(dir.path()).unwrap();
    assert!(store.load_session::<String>().unwrap().is_none());
    store
        .save_session(&serde_json::json!({ "tabs": [1] }))
        .unwrap();
    let loaded: serde_json::Value = store.load_session().unwrap().unwrap();
    assert_eq!(loaded["tabs"][0], 1);

    std::fs::write(dir.path().join(".nyawit/session.json"), "not json").unwrap();
    assert!(store.load_session::<serde_json::Value>().is_err());
    let key = nyawit_store::back_up_session(&store).unwrap().unwrap();
    assert!(
        dir.path()
            .join(".nyawit")
            .join(format!("{key}.json"))
            .is_file()
    );
}
