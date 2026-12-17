use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::history::HistoryEntry;
use nyawit_core::store::{Change, HistoryStore, SessionStore, WorkspaceStore};
use nyawit_store::FileStore;
use nyawit_testkit::TempDir;

fn request() -> SavedRequest {
    let mut request = SavedRequest::new_in("col-1".into(), "req-1".into());
    request.name = "Create invoice".into();
    request
}

fn environment(id: &str, active: bool) -> AppEnvironment {
    AppEnvironment {
        id: id.into(),
        name: id.into(),
        variables: Default::default(),
        is_active: active,
        var_meta: Default::default(),
        extends: None,
    }
}

/// Collections live in their folders since the Bruno model; the store
/// keeps only local state, so a workspace snapshot is empty and the
/// active-environment choice is what survives a reopen.
#[test]
fn only_local_state_survives_reopen() {
    let dir = TempDir::new("file-store-state-only");
    let mut store = FileStore::open(dir.path()).unwrap();
    store
        .apply(&[Change::PutEnvironment(environment("env-1", true))])
        .unwrap();
    let reopened = FileStore::open(dir.path()).unwrap();
    assert_eq!(reopened.active_environment().as_deref(), Some("env-1"));
    let workspace = reopened.load_workspace().unwrap();
    assert!(workspace.collections.is_empty());
    assert!(workspace.environments.is_empty());
    assert!(
        !dir.path().join("workspace.nyawit.yaml").exists(),
        "no native manifest is written"
    );

    let mut reopened = reopened;
    reopened
        .apply(&[Change::ActivateEnvironment {
            id: Some("env-2".into()),
        }])
        .unwrap();
    assert_eq!(
        FileStore::open(dir.path())
            .unwrap()
            .active_environment()
            .as_deref(),
        Some("env-2")
    );
    reopened
        .apply(&[Change::DeleteEnvironment { id: "env-2".into() }])
        .unwrap();
    assert_eq!(
        FileStore::open(dir.path()).unwrap().active_environment(),
        None
    );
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
