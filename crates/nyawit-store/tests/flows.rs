//! Saved flows over SQLite: whole-row JSON, list by collection, delete.

use nyawit_core::domain::flow::{ExtractRule, ExtractSource, Flow};
use nyawit_core::store::{Change, WorkspaceStore};
use nyawit_store::SqliteStore;

fn flow(name: &str, collection_id: &str, created_at: i64) -> Flow {
    let mut flow = Flow::new(name.to_owned(), collection_id.to_owned());
    flow.created_at = created_at;
    flow.push_step("r1".to_owned());
    flow.steps[0].extract.push(ExtractRule {
        source: ExtractSource::BodyJsonPointer("data.token".to_owned()),
        var_name: "token".to_owned(),
    });
    flow
}

#[test]
fn flows_round_trip_and_list_by_collection_oldest_first() {
    let store = SqliteStore::open_in_memory().unwrap();
    let conn = store.connection();
    let later = flow("later", "c1", 20);
    let earlier = flow("earlier", "c1", 10);
    let other = flow("other", "c2", 5);
    nyawit_store::create_flow(conn, &later).unwrap();
    nyawit_store::create_flow(conn, &earlier).unwrap();
    nyawit_store::create_flow(conn, &other).unwrap();

    let in_c1 = nyawit_store::get_flows(conn, "c1").unwrap();
    assert_eq!(in_c1, vec![earlier.clone(), later]);
    assert_eq!(nyawit_store::get_all_flows(conn).unwrap().len(), 3);
    assert_eq!(
        nyawit_store::get_flow(conn, &earlier.id).unwrap(),
        Some(earlier.clone())
    );
    assert_eq!(nyawit_store::get_flow(conn, "missing").unwrap(), None);

    // Replacing keeps one row.
    let mut renamed = earlier.clone();
    renamed.name = "renamed".into();
    nyawit_store::create_flow(conn, &renamed).unwrap();
    assert_eq!(nyawit_store::get_flows(conn, "c1").unwrap().len(), 2);

    nyawit_store::delete_flow(conn, &renamed.id).unwrap();
    assert_eq!(nyawit_store::get_flow(conn, &renamed.id).unwrap(), None);
}

#[test]
fn flows_go_through_the_change_port_and_die_with_their_collection() {
    let mut store = SqliteStore::open_in_memory().unwrap();
    let collection = nyawit_core::domain::collection::Collection {
        id: "c1".into(),
        name: "One".into(),
        created_at: 0,
        source: None,
        variables: std::collections::BTreeMap::new(),
    };
    let flow = flow("login", "c1", 1);
    store
        .apply(&[
            Change::PutCollection(collection),
            Change::PutFlow(Box::new(flow.clone())),
        ])
        .unwrap();
    assert_eq!(
        nyawit_store::get_flows(store.connection(), "c1").unwrap(),
        vec![flow]
    );

    store
        .apply(&[Change::DeleteCollection { id: "c1".into() }])
        .unwrap();
    assert!(
        nyawit_store::get_flows(store.connection(), "c1")
            .unwrap()
            .is_empty()
    );
}
