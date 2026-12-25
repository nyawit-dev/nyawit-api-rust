//! Helpers that lift the flat `collections` / `groups` / `requests` state
//! into trees, and apply trees back down into state + DB. Everything about
//! "whose parent is this" and "what order do siblings render in" lives here
//! so the sidebar view and the import/git flows can't drift apart.

use std::collections::{HashMap, HashSet};

use nyawit_core::store::Change;

use crate::app::AppState;
use crate::domain::collection::{Collection, SavedRequest};
use crate::domain::group::{Group, ImportedCollection};

/// The saved request a tab links to, if it still exists.
pub fn saved_request<'a>(
    requests: &'a HashMap<String, Vec<SavedRequest>>,
    (collection, request): &(String, String),
) -> Option<&'a SavedRequest> {
    requests.get(collection)?.iter().find(|r| &r.id == request)
}

/// Reattaches a tab whose saved link no longer resolves to the request
/// file it came from. Identity is the file's place, so the link breaks
/// whenever the place changes under it: a session saved against the
/// legacy UUID format, a collection folder moved on disk, a rename or
/// move the watcher reloaded. The tab still knows its name and content,
/// so it reattaches to the request it matches — exact content first,
/// then name + method + URL, then a unique name — instead of being
/// treated as an unsaved draft that asks for a location (and, on Save,
/// writes yet another duplicate beside the original). Same-named
/// duplicates are no obstacle: identical ones are interchangeable, and
/// the first content match wins. A tab with no link at all is a genuine
/// draft and is left alone. Returns whether the link now resolves.
pub fn relink_tab(
    requests: &HashMap<String, Vec<SavedRequest>>,
    tab: &mut crate::state::tabs::RequestTabState,
) -> bool {
    let Some(link) = tab.saved_as.clone() else {
        return false;
    };
    if saved_request(requests, &link).is_some() {
        return true;
    }
    // The save dialog names a request after its URL when it has no
    // other name, so that counts as the tab's name too.
    let named = |r: &SavedRequest| r.name == tab.title || r.name == tab.url;
    let mut candidates: Vec<&SavedRequest> =
        requests.values().flatten().filter(|r| named(r)).collect();
    // The link's own collection is the only place an edited tab may
    // reattach by resemblance: a same-named request in another
    // collection is a different file, and attaching there would
    // overwrite it on the next save. Cross-collection reattachment
    // (the folder moved, so the collection id changed) is allowed
    // only when the linked collection is gone entirely and exactly
    // one request elsewhere matches the tab's content exactly.
    // A legacy link may name a collection that no longer exists.
    // When every same-named candidate lives in one collection, that
    // is unambiguously the tab's own; spread across collections, an
    // edited tab reattaches nowhere by resemblance.
    let sole_candidate_collection = {
        let mut found: Option<&str> = None;
        let mut sole = true;
        for r in &candidates {
            match found {
                None => found = Some(r.collection_id.as_str()),
                Some(c) if c != r.collection_id => sole = false,
                _ => {}
            }
        }
        if sole { found.map(str::to_owned) } else { None }
    };
    let own_collection = if requests.contains_key(&link.0) {
        link.0.clone()
    } else {
        sole_candidate_collection.unwrap_or_else(|| link.0.clone())
    };
    let own_collection_gone = !requests.contains_key(&own_collection);
    candidates.retain(|r| r.collection_id == own_collection || own_collection_gone);
    // An edited tab matches nothing exactly; score the same-named
    // candidates by how much of the tab they already hold, so the edit
    // lands back in the file it came from even among duplicates that
    // differ. Identical duplicates tie, and the first of them wins.
    // Scoring reads the body text through `body_text()`, which sees a
    // lazily restored tab's deferred text — relinking at boot must not
    // materialize every tab whose link is only a lazy stub.
    let rows = |rows: &[crate::domain::request::KeyValue]| {
        rows.iter()
            .map(|r| (r.key.clone(), r.value.clone(), r.enabled))
            .collect::<Vec<_>>()
    };
    let score = |r: &SavedRequest| {
        usize::from(r.url == tab.url)
            + usize::from(rows(&r.headers) == rows(&tab.headers))
            + usize::from(r.body == tab.body_text())
            + usize::from(r.body_type == tab.body_type)
            + usize::from(r.auth_type == tab.auth_type)
            + usize::from(r.timeout_ms == tab.timeout_ms)
    };
    let exact_matches: Vec<&SavedRequest> = candidates
        .iter()
        .copied()
        .filter(|r| tab.matches_saved(Some(r)))
        .collect();
    let exact = match exact_matches.as_slice() {
        [only] => Some(*only),
        // Several exact matches in the tab's own collection are
        // interchangeable; across collections they are not proof.
        [first, ..] if first.collection_id == own_collection => Some(*first),
        _ => None,
    };
    let closest = candidates
        .iter()
        .filter(|r| {
            r.collection_id == own_collection
                && r.method == tab.method
                // With the linked collection gone, resemblance alone
                // never attaches to a lone request elsewhere; the
                // legacy duplicates case (several identical files in
                // the one collection) is interchangeable, so the
                // closest of them is the tab's file.
                && (requests.contains_key(&link.0) || candidates.len() > 1)
        })
        .fold(None::<(&&SavedRequest, usize)>, |best, r| {
            let score = score(r);
            match best {
                Some((_, best_score)) if best_score >= score => best,
                _ => Some((r, score)),
            }
        })
        .map(|(r, _)| *r);
    let unique = match candidates.as_slice() {
        [only] if requests.contains_key(&link.0) && only.collection_id == own_collection => {
            Some(*only)
        }
        _ => None,
    };
    let found = exact.or(closest).or(unique);
    match found {
        Some(request) => {
            tab.saved_as = Some((request.collection_id.clone(), request.id.clone()));
            true
        }
        None => false,
    }
}

/// The root collection owning `group_id`, walking parent links until a group
/// with `parent_is_collection` is found.
pub fn root_collection_of(groups: &[Group], group_id: &str) -> Option<String> {
    let mut current = group_id;
    // Bounded: a corrupt parent cycle must not hang the UI thread.
    for _ in 0..=groups.len() {
        let group = groups.iter().find(|g| g.id == current)?;
        if group.parent_is_collection {
            return Some(group.parent_id.clone());
        }
        current = &group.parent_id;
    }
    None
}

/// Highest existing `sort_order` among the parent's own request children, +1.
/// New leaves append after their siblings.
pub fn next_request_order(
    requests: &[SavedRequest],
    parent_id: &str,
    parent_is_collection: bool,
) -> i64 {
    requests
        .iter()
        .filter(|r| {
            if parent_is_collection {
                r.group_id.is_none()
            } else {
                r.group_id.as_deref() == Some(parent_id)
            }
        })
        .map(|r| r.sort_order)
        .max()
        .map_or(0, |m| m + 1)
}

/// Highest existing `sort_order` among groups whose parent is `parent`, +1.
pub fn next_group_order(groups: &[Group], parent_id: &str, parent_is_collection: bool) -> i64 {
    groups
        .iter()
        .filter(|g| g.parent_id == parent_id && g.parent_is_collection == parent_is_collection)
        .map(|g| g.sort_order)
        .max()
        .map_or(0, |m| m + 1)
}

/// Rebuild one collection as a tree (its groups carry their requests), the
/// shape importers, exporters and git sync all speak.
pub fn collection_from_state(state: &AppState, col: &Collection) -> ImportedCollection {
    let requests = state.requests.get(&col.id).map_or(&[][..], Vec::as_slice);
    ImportedCollection::from_parts(col.clone(), &state.groups, requests)
}

/// Apply an imported (or git-synced) collection into state and the database:
/// the collection row, every group, and every request with stable sort orders
/// and group/collection links matching the tree. Re-applying the same
/// collection replaces its old subtree (idempotent).
pub fn insert_collection(state: &mut AppState, imported: ImportedCollection) {
    let exists = state
        .collections
        .iter()
        .any(|c| c.id == imported.collection.id);
    let bruno = crate::app::boot::bruno_workspace_writable(state);
    // In a Bruno workspace, a newly imported collection becomes its own folder
    // under `<workspace>/collections/<slug>/` listed in `workspace.yml`, with
    // fresh path-derived ids rather than any foreign `oc-*` ids from an export.
    let imported = if !exists && bruno {
        match crate::app::boot::materialize_folder_collection(state, &imported) {
            Ok(materialized) => materialized,
            Err(e) => {
                state.status_message = Some(format!(
                    "Couldn't create the collection folder ({e}); the collection wasn't imported."
                ));
                return;
            }
        }
    } else {
        imported
    };

    let col = imported.collection.clone();
    let requests: Vec<SavedRequest> = imported.all_requests().into_iter().cloned().collect();
    let groups: Vec<Group> = imported.all_groups().into_iter().map(Group::from).collect();
    let mut old_group_ids = groups_under(state, &col.id);
    let moved = moved_in(&state.groups, &old_group_ids, &groups);

    if !bruno {
        // One transaction: an import that fails halfway leaves the old tree.
        let mut changes = Vec::with_capacity(
            2 + old_group_ids.len() + moved.len() + groups.len() + requests.len(),
        );
        changes.push(Change::PutCollection(col.clone()));
        changes.push(Change::DeleteRequestsIn {
            collection_id: col.id.clone(),
        });
        changes.extend(
            old_group_ids
                .iter()
                .chain(&moved)
                .map(|id| Change::DeleteGroup { id: id.clone() }),
        );
        changes.extend(groups.iter().cloned().map(Change::AddGroup));
        changes.extend(
            requests
                .iter()
                .map(|r| Change::PutRequest(Box::new(r.clone()))),
        );
        state.write(changes);
    }

    if exists {
        if let Some(existing) = state.collections.iter_mut().find(|c| c.id == col.id) {
            col.name.clone_into(&mut existing.name);
            existing.source.clone_from(&col.source);
            existing.docs.clone_from(&col.docs);
            existing.description.clone_from(&col.description);
            existing.tags.clone_from(&col.tags);
            existing.variables.clone_from(&col.variables);
            // Replace-import takes the whole collection, defaults
            // and variable descriptions included — leaving the old
            // ones behind made the replaced collection keep
            // settings the import had changed or removed.
            existing
                .variable_descriptions
                .clone_from(&col.variable_descriptions);
            existing.defaults.clone_from(&col.defaults);
        }
    } else {
        state.collections.push(col.clone());
    }
    if !moved.is_empty() {
        for bucket in state.requests.values_mut() {
            bucket.retain(|r| r.group_id.as_ref().is_none_or(|g| !moved.contains(g)));
        }
        old_group_ids.extend(moved);
    }
    state.groups.retain(|g| !old_group_ids.contains(&g.id));
    state.groups.extend(groups);
    state.requests.insert(col.id.clone(), requests);
    // The inserted collection is whole in memory: no lazy markers, and
    // every directory counts as loaded for scoped saves.
    {
        let group_ids = groups_under(state, &col.id);
        let request_ids: Vec<String> =
            state.requests.get(&col.id).map_or_else(Vec::new, |bucket| {
                bucket.iter().map(|r| r.id.clone()).collect()
            });
        state
            .lazy
            .forget_collection(&col.id, &group_ids, &request_ids);
        let dirs: std::collections::BTreeSet<String> = group_ids
            .iter()
            .map(|g| crate::app::boot::group_chain(state, Some(g)).join("/"))
            .chain(std::iter::once(String::new()))
            .collect();
        if state.folder_collections.contains_key(&col.id) {
            state.lazy.loaded_dirs.insert(col.id.clone(), dirs);
        }
    }

    if exists
        && bruno
        && state.folder_collections.contains_key(&col.id)
        && let Err(e) = crate::app::boot::write_folder_collection(state, &col.id)
    {
        log::error!("couldn't write the collection folder for {}: {e}", col.id);
    }
}

/// The groups of `incoming` that live in another collection, each with every
/// group under it: a folder moved in from elsewhere. Group ids are unique, so
/// they are deleted, with their requests, before the incoming ones are added.
fn moved_in(groups: &[Group], own: &[String], incoming: &[Group]) -> Vec<String> {
    let incoming: HashSet<&str> = incoming.iter().map(|g| g.id.as_str()).collect();
    let roots: Vec<&str> = groups
        .iter()
        .map(|g| g.id.as_str())
        .filter(|id| incoming.contains(id) && !own.iter().any(|o| o == id))
        .collect();
    groups
        .iter()
        .filter(|g| {
            roots
                .iter()
                .any(|root| group_is_within(groups, &g.id, root))
        })
        .map(|g| g.id.clone())
        .collect()
}

/// All ids of groups that live anywhere under `collection_id` (for cascade
/// deletes from the collections panel).
pub fn groups_under(state: &AppState, collection_id: &str) -> Vec<String> {
    state
        .groups
        .iter()
        .filter(|g| root_collection_of(&state.groups, &g.id).as_deref() == Some(collection_id))
        .map(|g| g.id.clone())
        .collect()
}

// ── Drag and drop (issue #53 reorder, issue #68 move) ─────────────────────────

/// The kind of tree row an id names. Ids are UUIDs, unique across kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Collection,
    Group,
    Request,
}

pub fn node_kind(
    collections: &[Collection],
    groups: &[Group],
    requests: &HashMap<String, Vec<SavedRequest>>,
    id: &str,
) -> Option<NodeKind> {
    if collections.iter().any(|c| c.id == id) {
        Some(NodeKind::Collection)
    } else if groups.iter().any(|g| g.id == id) {
        Some(NodeKind::Group)
    } else if requests.values().flatten().any(|r| r.id == id) {
        Some(NodeKind::Request)
    } else {
        None
    }
}

/// Which drop slots a row offers while `dragged` is being dragged, so the
/// row widget only reports (and the view only highlights) drops that are
/// actually allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DropZones {
    /// Above / below the row, as a sibling.
    pub sibling: bool,
    /// Into the row (folders and collections).
    pub inside: bool,
}

/// Slots offered by a `target` row to a `dragged` row. Nothing drops onto
/// itself, and a folder never drops into its own subtree.
pub fn drop_zones(
    dragged: NodeKind,
    target: NodeKind,
    same_row: bool,
    target_in_dragged_subtree: bool,
) -> DropZones {
    if same_row || target_in_dragged_subtree {
        return DropZones::default();
    }
    match (dragged, target) {
        // A request goes before/after another request, or into a container.
        (NodeKind::Request, NodeKind::Request) => DropZones {
            sibling: true,
            inside: false,
        },
        (NodeKind::Request, NodeKind::Group | NodeKind::Collection) => DropZones {
            sibling: false,
            inside: true,
        },
        // A folder reorders among folders or nests into a folder/collection.
        // Request rows render after all folders, so they are no place for one.
        (NodeKind::Group, NodeKind::Group) => DropZones {
            sibling: true,
            inside: true,
        },
        (NodeKind::Group, NodeKind::Collection) => DropZones {
            sibling: false,
            inside: true,
        },
        // Collections have no persisted order, so they are not draggable.
        _ => DropZones::default(),
    }
}

/// Whether `id` is `ancestor` itself or sits anywhere below it.
pub fn group_is_within(groups: &[Group], id: &str, ancestor: &str) -> bool {
    let mut current = id;
    // Bounded walk: a corrupt parent cycle must not hang the UI thread.
    for _ in 0..=groups.len() {
        if current == ancestor {
            return true;
        }
        let Some(g) = groups.iter().find(|g| g.id == current) else {
            return false;
        };
        if g.parent_is_collection {
            return false;
        }
        current = &g.parent_id;
    }
    false
}

/// Where a drop puts the dragged row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropPlan {
    pub parent_id: String,
    pub parent_is_collection: bool,
    /// Root collection of the new parent.
    pub collection_id: String,
    pub anchor: DropAnchor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropAnchor {
    /// Last among the new parent's children of the dragged row's kind.
    Append,
    Before(String),
    After(String),
}

/// Resolve a drop of `dragged` onto `target` at `position`, or `None` when
/// that drop is not allowed (onto itself, a folder into its own subtree, a
/// collection, …).
pub fn plan_drop(
    collections: &[Collection],
    groups: &[Group],
    requests: &HashMap<String, Vec<SavedRequest>>,
    dragged: &str,
    target: &str,
    position: crate::state::sidebar::DropPosition,
) -> Option<DropPlan> {
    use crate::state::sidebar::DropPosition;

    let dragged_kind = node_kind(collections, groups, requests, dragged)?;
    let target_kind = node_kind(collections, groups, requests, target)?;
    let in_subtree = dragged_kind == NodeKind::Group
        && target_kind == NodeKind::Group
        && group_is_within(groups, target, dragged);
    let zones = drop_zones(dragged_kind, target_kind, dragged == target, in_subtree);
    let allowed = match position {
        DropPosition::Inside => zones.inside,
        DropPosition::Before | DropPosition::After => zones.sibling,
    };
    if !allowed {
        return None;
    }

    let anchor = match position {
        DropPosition::Inside => DropAnchor::Append,
        DropPosition::Before => DropAnchor::Before(target.to_owned()),
        DropPosition::After => DropAnchor::After(target.to_owned()),
    };

    let (parent_id, parent_is_collection) = match (target_kind, position) {
        (NodeKind::Collection, _) => (target.to_owned(), true),
        (NodeKind::Group, DropPosition::Inside) => (target.to_owned(), false),
        (NodeKind::Group, _) => {
            let g = groups.iter().find(|g| g.id == target)?;
            (g.parent_id.clone(), g.parent_is_collection)
        }
        (NodeKind::Request, _) => {
            let r = requests.values().flatten().find(|r| r.id == target)?;
            match &r.group_id {
                Some(gid) => (gid.clone(), false),
                None => (r.collection_id.clone(), true),
            }
        }
    };
    let collection_id = if parent_is_collection {
        parent_id.clone()
    } else {
        root_collection_of(groups, &parent_id)?
    };
    Some(DropPlan {
        parent_id,
        parent_is_collection,
        collection_id,
        anchor,
    })
}

/// Rows a drop changed, so the caller persists exactly those.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DropOutcome {
    /// Requests whose collection, folder or sort order changed. Their DB rows
    /// are rewritten whole (collection and folder live in columns too).
    pub requests: Vec<String>,
    /// Folders whose parent or sort order changed.
    pub groups: Vec<String>,
    /// Requests that changed collection, with the new collection id — open
    /// tabs linked to them must follow, or a later save would write the
    /// request back into its old collection.
    pub moved_collection: Vec<(String, String)>,
}

/// Ordered ids with `item` inserted at `anchor` (removed first if present).
fn insert_at_anchor(mut ids: Vec<String>, item: &str, anchor: &DropAnchor) -> Vec<String> {
    ids.retain(|id| id != item);
    let index = match anchor {
        DropAnchor::Append => ids.len(),
        DropAnchor::Before(t) => ids.iter().position(|id| id == t).unwrap_or(ids.len()),
        DropAnchor::After(t) => ids
            .iter()
            .position(|id| id == t)
            .map_or(ids.len(), |i| i + 1),
    };
    ids.insert(index, item.to_owned());
    ids
}

/// Apply `plan` to the in-memory tree (no DB access — see `DropOutcome`).
/// Siblings at the destination are renumbered 0..n in their new order.
pub fn apply_drop(
    groups: &mut [Group],
    requests: &mut HashMap<String, Vec<SavedRequest>>,
    dragged: &str,
    plan: &DropPlan,
) -> DropOutcome {
    let mut outcome = DropOutcome::default();
    let new_group_id = (!plan.parent_is_collection).then(|| plan.parent_id.clone());

    if groups.iter().any(|g| g.id == dragged) {
        let old_collection = root_collection_of(groups, dragged);
        if let Some(g) = groups.iter_mut().find(|g| g.id == dragged) {
            plan.parent_id.clone_into(&mut g.parent_id);
            g.parent_is_collection = plan.parent_is_collection;
        }
        // Renumber the destination's folders with the dragged one placed.
        let mut siblings: Vec<&Group> = groups
            .iter()
            .filter(|g| {
                g.id != dragged
                    && g.parent_id == plan.parent_id
                    && g.parent_is_collection == plan.parent_is_collection
            })
            .collect();
        siblings.sort_by_key(|g| g.sort_order);
        let ids: Vec<String> = siblings.iter().map(|g| g.id.clone()).collect();
        let order = insert_at_anchor(ids, dragged, &plan.anchor);
        for (i, id) in order.iter().enumerate() {
            if let Some(g) = groups.iter_mut().find(|g| &g.id == id)
                && (g.sort_order != i64::try_from(i).unwrap_or(i64::MAX) || g.id == dragged)
            {
                g.sort_order = i as i64;
                outcome.groups.push(g.id.clone());
            }
        }
        // A folder that changes collection takes its whole subtree's
        // requests along: they carry their collection id themselves.
        if old_collection.as_deref() != Some(plan.collection_id.as_str()) {
            let subtree: Vec<String> = groups
                .iter()
                .filter(|g| group_is_within(groups, &g.id, dragged))
                .map(|g| g.id.clone())
                .collect();
            let mut moving = Vec::new();
            for bucket in requests.values_mut() {
                let mut i = 0;
                while i < bucket.len() {
                    let in_subtree = bucket[i]
                        .group_id
                        .as_ref()
                        .is_some_and(|gid| subtree.contains(gid));
                    if in_subtree {
                        moving.push(bucket.remove(i));
                    } else {
                        i += 1;
                    }
                }
            }
            let dest = requests.entry(plan.collection_id.clone()).or_default();
            for mut r in moving {
                plan.collection_id.clone_into(&mut r.collection_id);
                outcome.requests.push(r.id.clone());
                outcome
                    .moved_collection
                    .push((r.id.clone(), plan.collection_id.clone()));
                dest.push(r);
            }
        }
        return outcome;
    }

    // A request: lift it out of its bucket, re-parent, renumber the
    // destination's requests with it placed.
    let mut lifted = None;
    for bucket in requests.values_mut() {
        if let Some(i) = bucket.iter().position(|r| r.id == dragged) {
            lifted = Some(bucket.remove(i));
            break;
        }
    }
    let Some(mut req) = lifted else {
        return outcome;
    };
    if req.collection_id != plan.collection_id {
        outcome
            .moved_collection
            .push((req.id.clone(), plan.collection_id.clone()));
    }
    plan.collection_id.clone_into(&mut req.collection_id);
    req.group_id.clone_from(&new_group_id);
    let dest = requests.entry(plan.collection_id.clone()).or_default();
    let mut siblings: Vec<&SavedRequest> =
        dest.iter().filter(|r| r.group_id == new_group_id).collect();
    siblings.sort_by_key(|r| r.sort_order);
    let ids: Vec<String> = siblings.iter().map(|r| r.id.clone()).collect();
    let order = insert_at_anchor(ids, dragged, &plan.anchor);
    dest.push(req);
    for (i, id) in order.iter().enumerate() {
        if let Some(r) = dest.iter_mut().find(|r| &r.id == id)
            && (r.sort_order != i as i64 || r.id == dragged)
        {
            r.sort_order = i as i64;
            outcome.requests.push(r.id.clone());
        }
    }
    outcome
}

#[cfg(test)]
mod drop_tests {
    use super::*;
    use crate::state::sidebar::DropPosition;

    struct Fixture {
        collections: Vec<Collection>,
        groups: Vec<Group>,
        requests: HashMap<String, Vec<SavedRequest>>,
    }

    fn col(id: &str) -> Collection {
        Collection {
            id: id.to_owned(),
            name: id.to_owned(),
            created_at: 0,
            source: None,
            variables: std::collections::BTreeMap::new(),
            variable_descriptions: std::collections::BTreeMap::new(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        }
    }

    fn group(id: &str, parent: &str, parent_is_collection: bool, order: i64) -> Group {
        Group {
            id: id.to_owned(),
            parent_id: parent.to_owned(),
            parent_is_collection,
            name: id.to_owned(),
            display_name: String::new(),
            sort_order: order,
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        }
    }

    fn req(id: &str, col: &str, group: Option<&str>, order: i64) -> SavedRequest {
        let mut r =
            SavedRequest::new_in_group(col.to_owned(), group.map(str::to_owned), id.into(), order);
        r.id = id.to_owned();
        r
    }

    /// c1: [g1: [g2: [r3]], r1, r2]   c2: [r4]
    fn fixture() -> Fixture {
        let mut requests = HashMap::new();
        requests.insert(
            "c1".to_owned(),
            vec![
                req("r1", "c1", None, 0),
                req("r2", "c1", None, 1),
                req("r3", "c1", Some("g2"), 0),
            ],
        );
        requests.insert("c2".to_owned(), vec![req("r4", "c2", None, 0)]);
        Fixture {
            collections: vec![col("c1"), col("c2")],
            groups: vec![group("g1", "c1", true, 0), group("g2", "g1", false, 0)],
            requests,
        }
    }

    impl Fixture {
        fn plan(&self, dragged: &str, target: &str, pos: DropPosition) -> Option<DropPlan> {
            plan_drop(
                &self.collections,
                &self.groups,
                &self.requests,
                dragged,
                target,
                pos,
            )
        }

        fn drop(&mut self, dragged: &str, target: &str, pos: DropPosition) -> DropOutcome {
            let plan = self.plan(dragged, target, pos).expect("drop allowed");
            apply_drop(&mut self.groups, &mut self.requests, dragged, &plan)
        }

        fn req(&self, id: &str) -> &SavedRequest {
            self.requests
                .values()
                .flatten()
                .find(|r| r.id == id)
                .expect("request exists")
        }

        /// Request ids directly under a parent, in render order.
        fn order(&self, collection: &str, group: Option<&str>) -> Vec<String> {
            let mut rs: Vec<&SavedRequest> = self.requests[collection]
                .iter()
                .filter(|r| r.group_id.as_deref() == group)
                .collect();
            rs.sort_by_key(|r| r.sort_order);
            rs.iter().map(|r| r.id.clone()).collect()
        }
    }

    #[test]
    fn reorders_requests_within_a_parent() {
        let mut f = fixture();
        f.drop("r2", "r1", DropPosition::Before);
        assert_eq!(f.order("c1", None), vec!["r2", "r1"]);
        f.drop("r2", "r1", DropPosition::After);
        assert_eq!(f.order("c1", None), vec!["r1", "r2"]);
    }

    #[test]
    fn moves_a_request_into_a_folder_of_the_same_collection() {
        let mut f = fixture();
        let out = f.drop("r1", "g1", DropPosition::Inside);
        assert_eq!(f.req("r1").group_id.as_deref(), Some("g1"));
        assert_eq!(f.order("c1", Some("g1")), vec!["r1"]);
        assert_eq!(f.order("c1", None), vec!["r2"]);
        assert!(out.requests.contains(&"r1".to_owned()));
        assert!(out.moved_collection.is_empty());
    }

    #[test]
    fn moves_a_request_into_another_collection() {
        let mut f = fixture();
        let out = f.drop("r3", "r4", DropPosition::Before);
        let r3 = f.req("r3");
        assert_eq!(r3.collection_id, "c2");
        assert_eq!(r3.group_id, None);
        assert_eq!(f.order("c2", None), vec!["r3", "r4"]);
        assert!(f.requests["c1"].iter().all(|r| r.id != "r3"));
        assert_eq!(
            out.moved_collection,
            vec![("r3".to_owned(), "c2".to_owned())]
        );
    }

    #[test]
    fn drops_a_request_on_a_collection_header_appends_at_its_root() {
        let mut f = fixture();
        f.drop("r3", "c2", DropPosition::Inside);
        assert_eq!(f.order("c2", None), vec!["r4", "r3"]);
    }

    #[test]
    fn a_folder_cannot_move_into_its_own_subtree() {
        let f = fixture();
        assert!(f.plan("g1", "g2", DropPosition::Inside).is_none());
        assert!(f.plan("g1", "g1", DropPosition::Inside).is_none());
        assert!(f.plan("g1", "g2", DropPosition::Before).is_none());
    }

    #[test]
    fn invalid_slots_are_rejected() {
        let f = fixture();
        // Requests have no inside; folders don't land among requests;
        // collections are not draggable; nothing drops onto itself.
        assert!(f.plan("r1", "r2", DropPosition::Inside).is_none());
        assert!(f.plan("g2", "r1", DropPosition::Before).is_none());
        assert!(f.plan("c1", "c2", DropPosition::Before).is_none());
        assert!(f.plan("r1", "r1", DropPosition::Before).is_none());
        assert!(f.plan("r1", "c1", DropPosition::Before).is_none());
    }

    #[test]
    fn moving_a_folder_across_collections_carries_its_requests() {
        let mut f = fixture();
        let out = f.drop("g2", "c2", DropPosition::Inside);
        let g2 = f.groups.iter().find(|g| g.id == "g2").unwrap();
        assert_eq!(g2.parent_id, "c2");
        assert!(g2.parent_is_collection);
        let r3 = f.req("r3");
        assert_eq!(r3.collection_id, "c2");
        assert_eq!(r3.group_id.as_deref(), Some("g2"), "stays in its folder");
        assert!(out.groups.contains(&"g2".to_owned()));
        assert_eq!(
            out.moved_collection,
            vec![("r3".to_owned(), "c2".to_owned())]
        );
        assert_eq!(root_collection_of(&f.groups, "g2").as_deref(), Some("c2"));
    }

    #[test]
    fn reorders_folders_among_siblings() {
        let mut f = fixture();
        f.groups.push(group("g3", "c1", true, 1));
        f.drop("g3", "g1", DropPosition::Before);
        let mut top: Vec<&Group> = f
            .groups
            .iter()
            .filter(|g| g.parent_id == "c1" && g.parent_is_collection)
            .collect();
        top.sort_by_key(|g| g.sort_order);
        let ids: Vec<&str> = top.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, vec!["g3", "g1"]);
    }

    #[test]
    fn subtree_check_survives_a_parent_cycle() {
        // Corrupt data (a <-> b) must not hang the walk.
        let groups = vec![group("a", "b", false, 0), group("b", "a", false, 0)];
        assert!(!group_is_within(&groups, "a", "zzz"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_import_updates_defaults_and_variable_descriptions() {
        let dir = crate::test_support::TempDir::new("insert-replace");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let mut first = crate::test_support::sample_collection();
        first
            .collection
            .defaults
            .variables
            .insert("host".into(), "https://old.example".into());
        first
            .collection
            .variable_descriptions
            .insert("host".into(), "old description".into());
        insert_collection(&mut state, first);
        let id = state.collections[0].id.clone();

        let mut second = crate::test_support::sample_collection();
        second.collection.id.clone_from(&id);
        second
            .collection
            .defaults
            .variables
            .insert("host".into(), "https://new.example".into());
        second
            .collection
            .variable_descriptions
            .insert("host".into(), "new description".into());
        insert_collection(&mut state, second);

        let collection = state.collections.iter().find(|c| c.id == id).unwrap();
        assert_eq!(
            collection.defaults.variables["host"], "https://new.example",
            "defaults follow the replacing import"
        );
        assert_eq!(
            collection.variable_descriptions["host"], "new description",
            "variable descriptions follow the replacing import"
        );
    }

    #[test]
    fn relink_never_attaches_an_edited_tab_to_another_collection() {
        let dir = crate::test_support::TempDir::new("relink-scope");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let mut mine = SavedRequest::new_in("mine".into(), "Health".into());
        mine.id = "mine-req".into();
        mine.url = "https://x.io/health".into();
        let mut theirs = SavedRequest::new_in("theirs".into(), "Health".into());
        theirs.id = "their-req".into();
        theirs.url = "https://x.io/health".into();
        state.requests.insert("mine".into(), vec![mine.clone()]);
        state.requests.insert("theirs".into(), vec![theirs]);
        state.tabs.open_request(&mine);
        // The link broke and the tab carries an edit: resemblance to
        // the other collection's same-named request must not attach
        // it there, where a save would overwrite that file.
        {
            let tab = state.tabs.active_tab_mut();
            tab.saved_as = Some(("mine".into(), "gone".into()));
            tab.set_url("https://x.io/health".into());
            tab.reset_body_editor("edited");
        }
        let requests = state.requests.clone();
        assert!(relink_tab(&requests, state.tabs.active_tab_mut()));
        assert_eq!(
            state.tabs.active_tab().saved_as,
            Some(("mine".into(), "mine-req".into())),
            "reattaches inside its own collection only"
        );

        // With its own collection gone and only a resembling (not
        // identical) request elsewhere, it stays unattached.
        state.requests.remove("mine");
        state.tabs.active_tab_mut().saved_as = Some(("mine".into(), "gone".into()));
        let requests = state.requests.clone();
        assert!(!relink_tab(&requests, state.tabs.active_tab_mut()));
        assert_eq!(
            state.tabs.active_tab().saved_as,
            Some(("mine".into(), "gone".into()))
        );
    }
}
