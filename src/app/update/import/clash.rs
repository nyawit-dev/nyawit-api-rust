//! Imported collections that would land on one already here. Identity
//! is the folder's place, so a re-import is recognised by name: it may
//! replace the collection here, come in as a copy, or be skipped —
//! nothing is overwritten unasked. Foreign ids in the import are
//! rekeyed to the folder path on the way in.

use crate::app::AppState;
use crate::app::tree::insert_collection;
use crate::domain::group::{ImportedCollection, ImportedGroup};
use crate::message::ClashChoice;
use crate::state::sidebar::{Clash, ImportClash};

/// Adds `collections` in order until one clashes; that one waits for an
/// answer with the rest queued behind it. Once all are in, the status line
/// sums up the batch.
pub(super) fn add(
    state: &mut AppState,
    collections: Vec<ImportedCollection>,
    mut imported: usize,
    warnings: Vec<String>,
) {
    let mut rest = collections.into_iter();
    while let Some(collection) = rest.next() {
        match clash(state, &collection) {
            None => {
                imported += collection.all_requests().len();
                insert_collection(state, collection);
            }
            Some(clash) => {
                state.sidebar.import_clash = Some(ImportClash {
                    collection,
                    clash,
                    queued: rest.collect(),
                    imported,
                    warnings,
                });
                return;
            }
        }
    }
    state.status_message = Some(super::import_summary(imported, &warnings));
}

pub(super) fn resolve(state: &mut AppState, choice: ClashChoice) {
    let Some(pending) = state.sidebar.import_clash.take() else {
        return;
    };
    let requests = pending.collection.all_requests().len();
    let added = match (choice, &pending.clash) {
        (ClashChoice::Replace, Clash::Replaces { .. }) => {
            replace_collection(state, pending.collection);
            requests
        }
        (ClashChoice::Copy, _) => {
            let copy = as_copy(state, pending.collection);
            insert_collection(state, copy);
            requests
        }
        _ => 0,
    };
    add(
        state,
        pending.queued,
        pending.imported + added,
        pending.warnings,
    );
}

fn clash(state: &AppState, imported: &ImportedCollection) -> Option<Clash> {
    let existing = state.collections.iter().find(|c| {
        c.id == imported.collection.id || c.name.eq_ignore_ascii_case(&imported.collection.name)
    })?;
    Some(Clash::Replaces {
        name: existing.name.clone(),
        requests: state.requests.get(&existing.id).map_or(0, Vec::len),
    })
}

/// Points every grouped request at `collection_id`, recursively.
fn rekey_group_requests(groups: &mut [ImportedGroup], collection_id: &str) {
    for group in groups {
        for request in &mut group.requests {
            collection_id.clone_into(&mut request.collection_id);
        }
        rekey_group_requests(&mut group.groups, collection_id);
    }
}

/// Replaces the collection here that `imported` names: its folder is
/// written from the import and read back, so ids are the folder's own.
fn replace_collection(state: &mut AppState, imported: ImportedCollection) {
    let existing = state
        .collections
        .iter()
        .find(|c| {
            c.id == imported.collection.id || c.name.eq_ignore_ascii_case(&imported.collection.name)
        })
        .map(|c| c.id.clone());
    if let Some(existing_id) = existing
        && let Some(root) = state.folder_collections.get(&existing_id).cloned()
    {
        // Replacing a legacy `.bru` collection is a save into its
        // folder: land the replacement in memory and let the guarded
        // folder write ask about migration first, instead of writing
        // YAML over the `.bru` files unasked. Agreeing migrates and
        // saves the replacement; refusing keeps it in memory only.
        if nyawit_store::collection_folder::is_legacy_bru_folder(&root) {
            let mut imported = imported;
            imported.collection.id.clone_from(&existing_id);
            for request in &mut imported.requests {
                request.collection_id.clone_from(&existing_id);
            }
            rekey_group_requests(&mut imported.groups, &existing_id);
            insert_collection(state, imported);
            return;
        }
        let groups: Vec<crate::domain::group::Group> = imported
            .all_groups()
            .into_iter()
            .map(crate::domain::group::Group::from)
            .collect();
        let mut requests: Vec<crate::domain::collection::SavedRequest> =
            imported.all_requests().into_iter().cloned().collect();
        for request in &mut requests {
            request.collection_id.clone_from(&existing_id);
        }
        let mut collection = imported.collection.clone();
        collection.id.clone_from(&existing_id);
        let written = nyawit_store::collection_folder::write(
            &root,
            &collection,
            &groups,
            &requests,
            None,
            nyawit_formats::import::ExportOptions {
                include_secrets: true,
            },
        );
        if written.is_ok()
            && let Ok(read) = nyawit_store::collection_folder::read(&root)
            && let Some(read_back) = read.collections.into_iter().next()
        {
            insert_collection(state, read_back);
            return;
        }
    }
    insert_collection(state, imported);
}

/// `imported` with fresh ids throughout, links between them kept, and
/// " copy" after its name when that name is taken.
fn as_copy(state: &AppState, mut imported: ImportedCollection) -> ImportedCollection {
    let id = fresh();
    if state
        .collections
        .iter()
        .any(|c| c.name == imported.collection.name)
    {
        imported.collection.name.push_str(" copy");
    }
    let old_ids = request_ids(&imported);
    imported.collection.id.clone_from(&id);
    for request in &mut imported.requests {
        request.id = fresh();
        request.collection_id.clone_from(&id);
        request.group_id = None;
    }
    for group in &mut imported.groups {
        remint(group, &id, true, &id);
    }
    let renamed = old_ids.into_iter().zip(request_ids(&imported)).collect();
    if let Some(source) = &mut imported.collection.source {
        source.rekey_operations(&renamed);
    }
    imported
}

fn request_ids(collection: &ImportedCollection) -> Vec<String> {
    collection
        .all_requests()
        .iter()
        .map(|r| r.id.clone())
        .collect()
}

fn remint(
    group: &mut ImportedGroup,
    parent_id: &str,
    parent_is_collection: bool,
    collection_id: &str,
) {
    group.id = fresh();
    parent_id.clone_into(&mut group.parent_id);
    group.parent_is_collection = parent_is_collection;
    for request in &mut group.requests {
        request.id = fresh();
        collection_id.clone_into(&mut request.collection_id);
        request.group_id = Some(group.id.clone());
    }
    let id = group.id.clone();
    for child in &mut group.groups {
        remint(child, &id, false, collection_id);
    }
}

fn fresh() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tree::root_collection_of;
    use crate::message::{ImportMsg, Message};
    use crate::test_support::TempDir;

    fn app() -> (AppState, TempDir) {
        let dir = TempDir::new("import-clash");
        (crate::app::boot::load(dir.path().to_path_buf()), dir)
    }

    fn import(state: &mut AppState, collections: Vec<ImportedCollection>) {
        let _ = crate::app::update::update(
            state,
            Message::Import(ImportMsg::CollectionsImported(collections.into())),
        );
    }

    fn answer(state: &mut AppState, choice: ClashChoice) {
        let _ =
            crate::app::update::update(state, Message::Import(ImportMsg::ClashResolved(choice)));
    }

    fn ids(state: &AppState, collection: &str) -> Vec<String> {
        let mut ids: Vec<String> = state.requests[collection]
            .iter()
            .map(|r| r.id.clone())
            .collect();
        ids.sort();
        ids
    }

    #[test]
    fn a_re_import_asks_before_replacing_the_collection_here() {
        let (mut state, _dir) = app();
        let original = nyawit_testkit::sample_collection();
        import(&mut state, vec![original.clone()]);
        let id = state.collections[0].id.clone();
        let mut changed = original.clone();
        changed.requests.truncate(1);
        changed.groups.clear();
        import(&mut state, vec![changed]);
        let pending = state.sidebar.import_clash.as_ref().expect("asks first");
        assert_eq!(
            pending.clash,
            Clash::Replaces {
                name: "Storefront API".into(),
                requests: original.all_requests().len()
            }
        );
        assert_eq!(
            state.requests[&id].len(),
            original.all_requests().len(),
            "nothing replaced yet"
        );
        answer(&mut state, ClashChoice::Replace);
        assert_eq!(state.requests[&id].len(), 1);
        assert!(state.sidebar.import_clash.is_none());
    }

    #[test]
    fn a_copy_gets_fresh_ids_and_keeps_its_folders() {
        let (mut state, _dir) = app();
        let original = nyawit_testkit::sample_collection();
        import(&mut state, vec![original.clone()]);
        let id = state.collections[0].id.clone();
        let before = ids(&state, &id);
        import(&mut state, vec![original.clone()]);
        answer(&mut state, ClashChoice::Copy);
        assert_eq!(ids(&state, &id), before, "the collection here is untouched");
        let copy = state
            .collections
            .iter()
            .find(|c| c.id != id)
            .expect("a second collection");
        assert_eq!(copy.name, "Storefront API copy");
        let copied = &state.requests[&copy.id];
        assert_eq!(copied.len(), before.len());
        assert!(copied.iter().all(|r| !before.contains(&r.id)));
        for request in copied {
            if let Some(group) = &request.group_id {
                assert_eq!(
                    root_collection_of(&state.groups, group).as_deref(),
                    Some(copy.id.as_str()),
                    "folder links follow the copy"
                );
            }
        }
    }

    #[test]
    fn foreign_ids_under_another_name_import_as_their_own_collection() {
        let (mut state, _dir) = app();
        let original = nyawit_testkit::sample_collection();
        import(&mut state, vec![original.clone()]);
        let id = state.collections[0].id.clone();
        let mut other = original.clone();
        other.collection.id = "other".into();
        other.collection.name = "Other".into();
        import(&mut state, vec![other]);
        assert!(
            state.sidebar.import_clash.is_none(),
            "path identity rekeys foreign ids; no clash"
        );
        assert_eq!(state.collections.len(), 2);
        assert_eq!(ids(&state, &id).len(), original.all_requests().len());
    }

    #[test]
    fn collections_after_a_clash_wait_for_its_answer() {
        let (mut state, _dir) = app();
        let original = nyawit_testkit::sample_collection();
        import(&mut state, vec![original.clone()]);
        let mut fresh_one = as_copy(&state, original.clone());
        fresh_one.collection.name = "Fresh".into();
        let fresh_id = fresh_one.collection.id.clone();
        import(&mut state, vec![original, fresh_one]);
        assert!(!state.collections.iter().any(|c| c.name == "Fresh"));
        answer(&mut state, ClashChoice::Skip);
        let fresh = state
            .collections
            .iter()
            .find(|c| c.name == "Fresh")
            .expect("the queued collection imports after the answer");
        let fresh_requests = state.requests[&fresh.id].len();
        let _ = fresh_id;
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.starts_with(&format!("Imported {fresh_requests} requests"))),
            "the skipped one isn't counted: {:?}",
            state.status_message
        );
    }
}
