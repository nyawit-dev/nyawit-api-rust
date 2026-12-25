use super::clone_name;
use crate::app::AppState;
use crate::domain::collection::{Collection, SavedRequest};
use crate::domain::request::HttpMethod;
use crate::message::{ImportMsg, Message, RequestMsg, SaveDialogMsg, SidebarMsg};
use crate::services::storage;
use crate::state::sidebar::{DropPosition, RenameTarget};
use crate::test_support::TempDir;
use crate::ui::sidebar::collections::{TreeCache, model};

/// A scratch workspace with two open collections: a = [r1, r2], b = [r3].
fn app() -> (AppState, TempDir) {
    let dir = TempDir::new("sidebar-tree");
    let mut state = crate::app::boot::load(dir.path().to_path_buf());
    for (cid, ids) in [("a", vec!["r1", "r2"]), ("b", vec!["r3"])] {
        let collection = Collection {
            id: cid.into(),
            name: cid.into(),
            created_at: 0,
            source: None,
            variables: std::collections::BTreeMap::new(),
            variable_descriptions: std::collections::BTreeMap::new(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        };
        state.collections.push(collection.clone());
        state.sidebar.expanded.insert(cid.into());
        let mut requests = Vec::new();
        for (order, rid) in ids.into_iter().enumerate() {
            let mut r = SavedRequest::new_in_group(
                cid.into(),
                None,
                rid.into(),
                i64::try_from(order).unwrap_or(i64::MAX),
            );
            r.id = rid.into();
            requests.push(r);
        }
        // The collection is a folder in the workspace, as boot reads it.
        let root = state.workspace_dir.join("collections").join(cid);
        storage::collection_folder::create(&root, cid).unwrap();
        storage::collection_folder::write(
            &root,
            &collection,
            &[],
            &requests,
            Some(&[]),
            nyawit_formats::import::ExportOptions {
                include_secrets: true,
            },
        )
        .unwrap();
        state.folder_collections.insert(cid.into(), root.clone());
        state.requests.insert(cid.into(), requests);
        // Registered in workspace.yml, as boot would have left them, so
        // a reload reads the same collections back.
        let mut manifest = storage::bruno_workspace::read_manifest(&state.workspace_dir).unwrap();
        manifest.collections.push(storage::WorkspaceCollectionRef {
            name: cid.into(),
            path: root,
            remote: None,
        });
        storage::bruno_workspace::write_manifest(&state.workspace_dir, &manifest).unwrap();
    }
    (state, dir)
}

fn send(state: &mut AppState, msg: Message) {
    let _ = crate::app::update::update(state, msg);
}

fn side(msg: SidebarMsg) -> Message {
    Message::Sidebar(msg)
}

fn order(state: &AppState, col: &str) -> Vec<String> {
    // After a reload the collection id is its folder's path id; the
    // fixture names collections a/b, so resolve by name then.
    let id = if state.requests.contains_key(col) {
        col.to_owned()
    } else {
        state
            .collections
            .iter()
            .find(|c| c.name == col)
            .expect("the collection")
            .id
            .clone()
    };
    let mut rs: Vec<&SavedRequest> = state.requests[&id].iter().collect();
    rs.sort_by_key(|r| r.sort_order);
    rs.iter().map(|r| r.name.clone()).collect()
}

fn active_request(state: &AppState) -> Option<&str> {
    state
        .tabs
        .active_tab()
        .saved_as
        .as_ref()
        .map(|(_, id)| id.as_str())
}

fn names(state: &AppState) -> Vec<String> {
    model::rows(state).into_iter().map(|r| r.name).collect()
}

#[test]
fn first_clone_of_an_untaken_name_gets_the_copy_suffix() {
    assert_eq!(clone_name("Get user", &["Get user"]), "Get user copy");
}

#[test]
fn repeated_clones_number_upward_ignoring_case() {
    assert_eq!(
        clone_name(
            "Get user",
            &["Get user", "Get user copy", "Get user copy 2"]
        ),
        "Get user copy 3"
    );
    assert_eq!(
        clone_name("Get user", &["Get user", "GET USER COPY"]),
        "Get user copy 2"
    );
}

#[test]
fn a_click_opens_the_request_and_leaves_no_drag_behind() {
    let (mut state, _dir) = app();
    send(&mut state, side(SidebarMsg::ItemPressed("r2".into())));
    assert!(state.sidebar.drag.is_some());
    send(&mut state, side(SidebarMsg::ItemDragEnd));
    assert!(state.sidebar.drag.is_none(), "no lingering move mode");
    assert_eq!(active_request(&state), Some("r2"));

    send(
        &mut state,
        side(SidebarMsg::ItemDragHover {
            id: "r1".into(),
            position: DropPosition::Before,
        }),
    );
    assert_eq!(order(&state, "a"), vec!["r1", "r2"]);
}

#[test]
fn a_drag_across_collections_moves_and_persists() {
    let (mut state, dir) = app();
    send(&mut state, side(SidebarMsg::ItemPressed("r1".into())));
    send(
        &mut state,
        side(SidebarMsg::ItemDragHover {
            id: "r3".into(),
            position: DropPosition::Before,
        }),
    );
    assert!(
        state.sidebar.drag.as_ref().unwrap().target.is_none(),
        "below the threshold nothing is a drop"
    );

    send(&mut state, side(SidebarMsg::ItemDragStarted("r1".into())));
    send(
        &mut state,
        side(SidebarMsg::ItemDragHover {
            id: "r3".into(),
            position: DropPosition::After,
        }),
    );
    assert!(state.sidebar.drag.as_ref().unwrap().target.is_some());
    send(&mut state, side(SidebarMsg::ItemDragEnd));

    assert!(state.sidebar.drag.is_none());
    assert_eq!(order(&state, "a"), vec!["r2"]);
    assert_eq!(order(&state, "b"), vec!["r3", "r1"]);
    assert_ne!(active_request(&state), Some("r1"), "a drop is not a click");

    drop(state);
    let reloaded = crate::app::boot::load(dir.path().to_path_buf());
    assert_eq!(order(&reloaded, "b"), vec!["r3", "r1"]);
    assert_eq!(order(&reloaded, "a"), vec!["r2"]);
}

#[test]
fn invalid_targets_are_not_offered_and_escape_cancels() {
    let (mut state, _dir) = app();
    send(&mut state, side(SidebarMsg::ItemPressed("r1".into())));
    send(&mut state, side(SidebarMsg::ItemDragStarted("r1".into())));
    send(
        &mut state,
        side(SidebarMsg::ItemDragHover {
            id: "r2".into(),
            position: DropPosition::Inside,
        }),
    );
    assert!(
        state.sidebar.drag.as_ref().unwrap().target.is_none(),
        "requests have no inside"
    );

    send(
        &mut state,
        side(SidebarMsg::ItemDragHover {
            id: "b".into(),
            position: DropPosition::Inside,
        }),
    );
    send(&mut state, side(SidebarMsg::ItemDragCancel));
    send(&mut state, side(SidebarMsg::ItemDragEnd));
    assert_eq!(
        order(&state, "a"),
        vec!["r1", "r2"],
        "cancelled: nothing moved"
    );
    assert_ne!(active_request(&state), Some("r1"), "and no click either");
}

#[test]
fn the_backstop_only_touches_active_drags() {
    let (mut state, _dir) = app();
    send(&mut state, side(SidebarMsg::ItemPressed("r1".into())));
    send(
        &mut state,
        side(SidebarMsg::ItemDragStray { pressed: false }),
    );
    assert!(
        state.sidebar.drag.is_some(),
        "a pending press is the row's business"
    );

    send(&mut state, side(SidebarMsg::ItemDragStarted("r1".into())));
    send(
        &mut state,
        side(SidebarMsg::ItemDragHover {
            id: "b".into(),
            position: DropPosition::Inside,
        }),
    );
    send(
        &mut state,
        side(SidebarMsg::ItemDragStray { pressed: false }),
    );
    assert!(state.sidebar.drag.is_none());
    assert_eq!(order(&state, "b"), vec!["r3", "r1"]);

    send(&mut state, side(SidebarMsg::ItemPressed("r2".into())));
    send(&mut state, side(SidebarMsg::ItemDragStarted("r2".into())));
    send(
        &mut state,
        side(SidebarMsg::ItemDragStray { pressed: true }),
    );
    assert!(state.sidebar.drag.is_none());
}

#[test]
fn escape_restores_the_name_a_rename_started_from() {
    let (mut state, _dir) = app();
    send(
        &mut state,
        side(SidebarMsg::RenameStarted(RenameTarget::Collection {
            id: "a".into(),
        })),
    );
    send(&mut state, side(SidebarMsg::RenameEdited("Typed".into())));
    assert_eq!(
        state.collections[0].name, "Typed",
        "renames apply as you type"
    );
    send(&mut state, side(SidebarMsg::CancelRename));
    assert_eq!(state.collections[0].name, "a");
    assert!(state.sidebar.renaming.is_none());
}

#[test]
fn renaming_a_request_retitles_its_open_tab() {
    let (mut state, _dir) = app();
    send(&mut state, side(SidebarMsg::RequestOpened("r1".into())));
    send(
        &mut state,
        side(SidebarMsg::RenameStarted(RenameTarget::Request {
            id: "r1".into(),
            collection_id: "a".into(),
        })),
    );
    send(
        &mut state,
        side(SidebarMsg::RenameEdited("List users".into())),
    );
    send(&mut state, side(SidebarMsg::RenameFinished));
    assert_eq!(state.tabs.active_tab().title, "List users");
    assert!(state.sidebar.renaming.is_none());
}

/// The name of the first request in the collection folder on disk:
/// identity is the file's place, so a rename is read back by position,
/// not by the id it had before.
fn stored_name(state: &AppState, collection: &str, _id: &str) -> String {
    let root = &state.folder_collections[collection];
    let read = storage::collection_folder::read(root).unwrap();
    let mut requests = read.collections[0].all_requests();
    requests.sort_by_key(|r| r.sort_order);
    requests[0].name.clone()
}

#[test]
fn a_rename_is_stored_once_it_finishes_not_per_keystroke() {
    let (mut state, _dir) = app();
    let target = RenameTarget::Request {
        id: "r1".into(),
        collection_id: "a".into(),
    };
    send(&mut state, side(SidebarMsg::RenameStarted(target.clone())));
    for typed in ["L", "Li", "List"] {
        send(&mut state, side(SidebarMsg::RenameEdited(typed.into())));
    }
    assert_eq!(
        state.requests["a"][0].name, "List",
        "the row shows each keystroke"
    );
    assert_eq!(
        stored_name(&state, "a", "r1"),
        "r1",
        "nothing is written while typing"
    );
    send(&mut state, side(SidebarMsg::RenameFinished));
    assert_eq!(stored_name(&state, "a", "r1"), "List");

    send(&mut state, side(SidebarMsg::RenameStarted(target)));
    send(&mut state, side(SidebarMsg::RenameEdited("Gone".into())));
    send(&mut state, side(SidebarMsg::CancelRename));
    assert_eq!(state.requests["a"][0].name, "List");
    assert_eq!(
        stored_name(&state, "a", "r1"),
        "List",
        "a cancelled rename writes nothing"
    );
}

#[test]
fn starting_another_rename_stores_the_one_in_progress() {
    let (mut state, _dir) = app();
    send(
        &mut state,
        side(SidebarMsg::RenameStarted(RenameTarget::Request {
            id: "r1".into(),
            collection_id: "a".into(),
        })),
    );
    send(&mut state, side(SidebarMsg::RenameEdited("First".into())));
    send(
        &mut state,
        side(SidebarMsg::RenameStarted(RenameTarget::Request {
            id: "r2".into(),
            collection_id: "a".into(),
        })),
    );
    assert_eq!(stored_name(&state, "a", "r1"), "First");
}

/// Enter is the only way a rename finishes, so a name typed and left open
/// is still on screen when the window closes.
#[test]
fn closing_the_window_stores_a_rename_left_open() {
    let (mut state, _dir) = app();
    send(
        &mut state,
        side(SidebarMsg::RenameStarted(RenameTarget::Request {
            id: "r1".into(),
            collection_id: "a".into(),
        })),
    );
    send(
        &mut state,
        side(SidebarMsg::RenameEdited("List users".into())),
    );
    crate::app::session::save_before_exit(&mut state);
    assert_eq!(stored_name(&state, "a", "r1"), "List users");
}

/// The tree view rebuilds only when the tree generation (or shape)
/// changes, so every way of changing the workspace must bump it, and
/// the rebuilt rows must show the change.
#[test]
fn every_workspace_mutation_reaches_the_rendered_tree() {
    let (mut state, _dir) = app();
    let mut last = state.tree_generation.get();
    let mut cache = TreeCache::default();
    let mut step = |state: &mut AppState, what: &str, msg: Message| {
        cache.sync(state);
        send(state, msg);
        let now = state.tree_generation.get();
        assert_ne!(now, last, "{what} left the tree generation unchanged");
        last = now;
        let cached: Vec<&str> = cache
            .sync(state)
            .iter()
            .map(|l| l.row.name.as_str())
            .collect();
        assert_eq!(cached, names(state), "{what}: the cached rows are stale");
    };

    step(
        &mut state,
        "create collection",
        side(SidebarMsg::NewCollection),
    );
    assert!(names(&state).contains(&"New Collection".to_owned()));

    step(
        &mut state,
        "create folder",
        side(SidebarMsg::NewGroupIn {
            parent_id: "a".into(),
            parent_is_collection: true,
        }),
    );
    assert!(names(&state).contains(&"New Folder".to_owned()));

    step(
        &mut state,
        "create request",
        side(SidebarMsg::NewRequestIn {
            parent_id: "b".into(),
            parent_is_collection: true,
        }),
    );
    assert!(names(&state).contains(&"New Request".to_owned()));

    send(
        &mut state,
        side(SidebarMsg::RenameStarted(RenameTarget::Collection {
            id: "b".into(),
        })),
    );
    step(
        &mut state,
        "rename",
        side(SidebarMsg::RenameEdited("Billing".into())),
    );
    assert!(names(&state).contains(&"Billing".to_owned()));

    step(
        &mut state,
        "clone",
        side(SidebarMsg::CloneRequest {
            id: "r2".into(),
            collection_id: "a".into(),
        }),
    );
    assert!(names(&state).contains(&"r2 copy".to_owned()));
    send(&mut state, side(SidebarMsg::RenameFinished));

    send(&mut state, side(SidebarMsg::ItemPressed("r1".into())));
    send(&mut state, side(SidebarMsg::ItemDragStarted("r1".into())));
    send(
        &mut state,
        side(SidebarMsg::ItemDragHover {
            id: "r3".into(),
            position: DropPosition::After,
        }),
    );
    step(&mut state, "move", side(SidebarMsg::ItemDragEnd));
    let rows = names(&state);
    let r3 = rows.iter().position(|n| n == "r3").unwrap();
    assert_eq!(
        rows[r3 + 1],
        "r1",
        "the moved request renders after its new sibling"
    );

    step(
        &mut state,
        "delete request",
        side(SidebarMsg::DeleteRequest {
            id: "r2".into(),
            collection_id: "a".into(),
        }),
    );
    assert!(!names(&state).contains(&"r2".to_owned()));

    step(
        &mut state,
        "import",
        Message::Import(ImportMsg::CollectionsImported(
            vec![crate::test_support::sample_collection()].into(),
        )),
    );
    assert!(names(&state).contains(&"Storefront API".to_owned()));

    send(&mut state, side(SidebarMsg::RequestOpened("r3".into())));
    send(
        &mut state,
        Message::Request(RequestMsg::MethodChanged(HttpMethod::Delete)),
    );
    step(
        &mut state,
        "save with Ctrl+S",
        Message::Request(RequestMsg::SaveRequest),
    );
    let r3 = model::rows(&state)
        .into_iter()
        .find(|r| r.id == "r3")
        .unwrap();
    assert!(matches!(
        r3.kind,
        model::RowKind::Request {
            method: HttpMethod::Delete,
            ..
        }
    ));

    send(&mut state, Message::Request(RequestMsg::NewTab));
    send(&mut state, Message::Request(RequestMsg::SaveRequest));
    send(
        &mut state,
        Message::SaveDialog(SaveDialogMsg::NameChanged("Saved here".into())),
    );
    send(
        &mut state,
        Message::SaveDialog(SaveDialogMsg::ParentSelected("a".into())),
    );
    step(
        &mut state,
        "save dialog",
        Message::SaveDialog(SaveDialogMsg::Confirm),
    );
    assert!(names(&state).contains(&"Saved here".to_owned()));

    send(&mut state, side(SidebarMsg::ItemPressed("a".into())));
    step(&mut state, "collapse", side(SidebarMsg::ItemDragEnd));
    send(
        &mut state,
        side(SidebarMsg::DeleteAsked(
            crate::state::sidebar::DeleteTarget::Collection("a".into()),
        )),
    );
    step(
        &mut state,
        "delete collection",
        side(SidebarMsg::DeleteConfirmed),
    );
    assert!(!names(&state).contains(&"Saved here".to_owned()));
}

/// `cargo test --release bench_tree_view -- --ignored --nocapture`
#[test]
#[ignore = "bench: tree view build"]
fn bench_tree_view() {
    let dir = TempDir::new("bench-tree");
    let mut state = crate::app::boot::load(dir.path().to_path_buf());
    state.store = None;
    for c in 0..10 {
        let cid = format!("c{c}");
        state.collections.push(Collection {
            id: cid.clone(),
            name: format!("Collection {c}"),
            created_at: 0,
            source: None,
            variables: std::collections::BTreeMap::new(),
            variable_descriptions: std::collections::BTreeMap::new(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        });
        state.sidebar.expanded.insert(cid.clone());
        for g in 0..5 {
            let group =
                crate::domain::group::Group::new(cid.clone(), true, format!("Folder {g}"), g);
            state.sidebar.expanded.insert(group.id.clone());
            for r in 0..10 {
                let name = format!("Request number {r} in folder {g}");
                let request =
                    SavedRequest::new_in_group(cid.clone(), Some(group.id.clone()), name, r);
                state.requests.entry(cid.clone()).or_default().push(request);
            }
            state.groups.push(group);
        }
    }
    let time = |label: &str, f: &mut dyn FnMut()| {
        let start = std::time::Instant::now();
        for _ in 0..1000 {
            f();
        }
        eprintln!("BENCH {label}: {:?} per build", start.elapsed() / 1000);
    };
    time("tree view, unchanged workspace", &mut || {
        std::hint::black_box(crate::ui::sidebar::collections::view(&state));
    });
    time("tree cache sync, unchanged", &mut || {
        let mut cache = state.sidebar.tree_cache.borrow_mut();
        std::hint::black_box(cache.sync(&state).len());
    });
    let mut flip = false;
    time("tree view after a rename", &mut || {
        flip = !flip;
        state.collections[0].name = if flip { "A".into() } else { "B".into() };
        state
            .tree_generation
            .set(state.tree_generation.get().wrapping_add(1));
        std::hint::black_box(crate::ui::sidebar::collections::view(&state));
    });
}

#[test]
fn show_collection_location_reports_external_and_inside_workspace_folders() {
    use crate::state::sidebar::CollectionLocationKind;
    let (mut state, _dir) = app();
    let external_dir = TempDir::new("tree-location-external");
    let external = external_dir.path().join("servertest");
    let inside = state.workspace_dir.join("collections").join("internal");
    state.collections.push(Collection {
        id: "ext".into(),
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
        .insert("ext".into(), external.clone());
    state.collections.push(Collection {
        id: "in".into(),
        name: "Internal".into(),
        created_at: 0,
        source: None,
        variables: Default::default(),
        variable_descriptions: Default::default(),
        docs: String::new(),
        description: String::new(),
        tags: Vec::new(),
        defaults: Default::default(),
    });
    state.folder_collections.insert("in".into(), inside.clone());

    send(
        &mut state,
        side(SidebarMsg::ShowCollectionLocation("ext".into())),
    );
    assert!(state.modal_open());
    let loc = state.sidebar.collection_location.as_ref().unwrap();
    assert_eq!(loc.path, external);
    assert_eq!(loc.kind, CollectionLocationKind::ExternalFolder);

    send(
        &mut state,
        side(SidebarMsg::ShowCollectionLocation("in".into())),
    );
    let loc = state.sidebar.collection_location.as_ref().unwrap();
    assert_eq!(loc.path, inside);
    assert_eq!(loc.kind, CollectionLocationKind::InsideWorkspace);

    send(&mut state, side(SidebarMsg::CloseCollectionLocation));
    assert!(!state.modal_open());
    assert!(state.sidebar.collection_location.is_none());
}

/// Examples nest under their request collapsed by default, as Bruno
/// lists them behind its chevron; the chevron shows and hides them,
/// and clicking one opens its read-only tab instead of a dialog.
#[test]
fn examples_collapse_under_their_request_and_open_in_a_tab() {
    use crate::domain::collection::{ExampleRequest, ExampleResponse, RequestExample};

    let (mut state, _dir) = app();
    state
        .requests
        .get_mut("a")
        .unwrap()
        .iter_mut()
        .find(|r| r.id == "r1")
        .unwrap()
        .examples
        .push(RequestExample {
            name: "Success".into(),
            description: "ok case".into(),
            request: ExampleRequest {
                url: "http://127.0.0.1/ping".into(),
                ..ExampleRequest::default()
            },
            response: ExampleResponse {
                status: 200,
                status_text: "OK".into(),
                body_type: "json".into(),
                body: r#"{"ok":true}"#.into(),
                ..ExampleResponse::default()
            },
        });

    let rows = model::rows(&state);
    let request_row = rows.iter().find(|r| r.id == "r1").unwrap();
    assert!(matches!(
        request_row.kind,
        model::RowKind::Request {
            examples_expanded: Some(false),
            ..
        }
    ));
    assert!(
        !rows.iter().any(|r| r.id == "example:r1:0"),
        "examples start collapsed, as Bruno lists them"
    );
    let collapsed_generation = state.tree_generation.get();

    send(&mut state, side(SidebarMsg::ExamplesToggled("r1".into())));
    let rows = model::rows(&state);
    assert!(
        rows.iter().any(|r| r.id == "example:r1:0"),
        "the chevron shows the nested example"
    );
    assert!(matches!(
        rows.iter().find(|r| r.id == "r1").unwrap().kind,
        model::RowKind::Request {
            examples_expanded: Some(true),
            ..
        }
    ));
    assert_ne!(
        state.tree_generation.get(),
        collapsed_generation,
        "the tree cache notices the expansion"
    );

    send(&mut state, side(SidebarMsg::ExamplesToggled("r1".into())));
    assert!(
        !model::rows(&state).iter().any(|r| r.id == "example:r1:0"),
        "toggling again hides them"
    );
    send(&mut state, side(SidebarMsg::ExamplesToggled("r1".into())));

    // Clicking the example row opens its tab, not the old dialog.
    send(
        &mut state,
        side(SidebarMsg::ItemPressed("example:r1:0".into())),
    );
    send(&mut state, side(SidebarMsg::ItemDragEnd));
    assert!(state.example_dialog.is_none());
    let tab = state.tabs.active_tab();
    assert!(tab.is_example());
    assert_eq!(tab.title, "Success");

    // Clicking it again focuses the same tab.
    let tab_id = tab.id.clone();
    let count = state.tabs.tabs.len();
    send(
        &mut state,
        side(SidebarMsg::ItemPressed("example:r1:0".into())),
    );
    send(&mut state, side(SidebarMsg::ItemDragEnd));
    assert_eq!(state.tabs.tabs.len(), count);
    assert_eq!(state.tabs.active_tab().id, tab_id);
}

#[test]
fn a_rename_the_folder_cannot_hold_is_refused_and_reverted() {
    let (mut state, _dir) = app();
    // Empty, hidden, a path and a duplicate sibling name all revert.
    for bad in ["", "   ", ".hidden", "a/b", "../../x", "r2", "R2"] {
        send(
            &mut state,
            side(SidebarMsg::RenameStarted(RenameTarget::Request {
                id: "r1".into(),
                collection_id: "a".into(),
            })),
        );
        send(&mut state, side(SidebarMsg::RenameEdited(bad.into())));
        send(&mut state, side(SidebarMsg::RenameFinished));
        assert_eq!(
            state.requests["a"][0].name, "r1",
            "rename to {bad:?} is refused"
        );
        assert!(state.status_message.is_some(), "and says why for {bad:?}");
    }
    // A root folder may not take the reserved environments name.
    let group = crate::domain::group::Group::new("a".into(), true, "users".into(), 0);
    let group_id = group.id.clone();
    state.groups.push(group);
    send(
        &mut state,
        side(SidebarMsg::RenameStarted(RenameTarget::Group {
            id: group_id.clone(),
        })),
    );
    send(
        &mut state,
        side(SidebarMsg::RenameEdited("environments".into())),
    );
    send(&mut state, side(SidebarMsg::RenameFinished));
    assert_eq!(
        state.groups.iter().find(|g| g.id == group_id).unwrap().name,
        "users"
    );
}

/// The reported bug, at message level: open a request from the
/// sidebar, close its tab, click the same request again — it must
/// reopen, every time (Bruno's addTab/focusTab rule).
#[test]
fn a_closed_tab_reopens_from_the_sidebar() {
    let (mut state, _dir) = app();
    let click = |state: &mut AppState| {
        send(state, side(SidebarMsg::ItemPressed("r1".into())));
        send(state, side(SidebarMsg::ItemDragEnd));
    };
    click(&mut state);
    assert_eq!(active_request(&state), Some("r1"));
    let tab_id = state.tabs.active_tab().id.clone();
    send(&mut state, Message::Request(RequestMsg::CloseTab(tab_id)));
    assert_ne!(active_request(&state), Some("r1"), "tab closed");
    // The double-click window must not eat this click: reset it the
    // way time passing would, then also prove a fast click reopens.
    state.sidebar.last_click = None;
    click(&mut state);
    assert_eq!(active_request(&state), Some("r1"), "reopened after close");
    // Clicking the already-open request focuses, never duplicates.
    state.sidebar.last_click = None;
    let count = state.tabs.tabs.len();
    click(&mut state);
    assert_eq!(state.tabs.tabs.len(), count);
    assert_eq!(active_request(&state), Some("r1"));
}

/// Postman's double-click opens a new tab; it never renames. And a
/// rename started from the menu commits when the tab is closed, so
/// the row is a clickable request again afterwards.
#[test]
fn double_click_opens_a_new_tab_and_rename_commits_on_close() {
    let (mut state, _dir) = app();
    let click = |state: &mut AppState| {
        send(state, side(SidebarMsg::ItemPressed("r1".into())));
        send(state, side(SidebarMsg::ItemDragEnd));
    };
    click(&mut state);
    click(&mut state);
    assert_eq!(
        state.tabs.tabs.len(),
        2,
        "second fast click is Postman's double-click: a new tab"
    );
    assert!(state.sidebar.renaming.is_none(), "never a rename");
    assert_eq!(active_request(&state), Some("r1"));

    // Rename from the menu, then close the tab without pressing
    // Enter: the rename commits and the row opens again on click.
    send(
        &mut state,
        side(SidebarMsg::RenameStarted(RenameTarget::Request {
            id: "r1".into(),
            collection_id: "a".into(),
        })),
    );
    assert!(state.sidebar.renaming.is_some());
    let tab_id = state.tabs.active_tab().id.clone();
    send(&mut state, Message::Request(RequestMsg::CloseTab(tab_id)));
    assert!(
        state.sidebar.renaming.is_none(),
        "closing the tab commits the rename (Bruno blur)"
    );
    state.sidebar.last_click = None;
    click(&mut state);
    assert_eq!(active_request(&state), Some("r1"), "row opens again");
}

/// Postman's "always open in new tab" and Ctrl+Shift+click.
#[test]
fn always_open_and_ctrl_shift_click_open_new_tabs() {
    let (mut state, _dir) = app();
    state.always_open_new_tab = true;
    for _ in 0..2 {
        state.sidebar.last_click = None;
        send(&mut state, side(SidebarMsg::ItemPressed("r2".into())));
        send(&mut state, side(SidebarMsg::ItemDragEnd));
    }
    assert_eq!(state.tabs.tabs.len(), 2, "every click a new tab");

    state.always_open_new_tab = false;
    state.sidebar.last_click = None;
    state.keyboard_modifiers =
        iced::keyboard::Modifiers::COMMAND | iced::keyboard::Modifiers::SHIFT;
    send(&mut state, side(SidebarMsg::ItemPressed("r2".into())));
    state.keyboard_modifiers = iced::keyboard::Modifiers::empty();
    send(&mut state, side(SidebarMsg::ItemDragEnd));
    assert_eq!(state.tabs.tabs.len(), 3, "Ctrl+Shift+click: new tab");
}

/// Kelompok 1 kehilangan data: a folder created empty, a request
/// created inside it, and a cloned request must all reach disk at
/// once and survive a restart — a row that only lives in memory, or
/// a save the scoped write silently skips, is data loss.
#[test]
fn created_folder_request_and_clone_reach_disk_and_survive_restart() {
    let (mut state, dir) = app();
    let root = state.workspace_dir.join("collections").join("a");

    send(
        &mut state,
        side(SidebarMsg::NewGroupIn {
            parent_id: "a".into(),
            parent_is_collection: true,
        }),
    );
    let folder_yml = root.join("New Folder").join("folder.yml");
    assert!(folder_yml.is_file(), "empty folder written: {folder_yml:?}");

    let group_id = state
        .groups
        .iter()
        .find(|g| g.name == "New Folder")
        .expect("the new folder")
        .id
        .clone();
    send(
        &mut state,
        side(SidebarMsg::NewRequestIn {
            parent_id: group_id,
            parent_is_collection: false,
        }),
    );
    let request_yml = root.join("New Folder").join("new-request.yml");
    assert!(
        request_yml.is_file(),
        "request in the new folder written: {request_yml:?}"
    );

    send(
        &mut state,
        side(SidebarMsg::CloneRequest {
            id: "r1".into(),
            collection_id: "a".into(),
        }),
    );
    send(&mut state, side(SidebarMsg::RenameFinished));
    let clone_yml = root.join("r1-copy.yml");
    assert!(clone_yml.is_file(), "clone written: {clone_yml:?}");

    let mut reloaded = crate::app::boot::load(dir.path().to_path_buf());
    let folder = reloaded
        .groups
        .iter()
        .find(|g| g.name == "New Folder")
        .expect("folder survives restart")
        .id
        .clone();
    crate::app::lazy::load_group_level(&mut reloaded, &folder);
    let mut names = order(&reloaded, "a");
    names.sort();
    assert_eq!(names, vec!["New Request", "r1", "r1 copy", "r2"]);
}
