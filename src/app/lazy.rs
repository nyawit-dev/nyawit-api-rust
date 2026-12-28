//! Lazy folder loading, the VS Code way: the sidebar tree is built from
//! structure and light metadata, a folder's contents load when the folder
//! is opened, and a request's full body loads when it is clicked. Search
//! indexes metadata in the background instead of blocking the window.
//!
//! The safety rule that makes this possible: a save only manages the
//! directories that have been loaded (`loaded_dirs`), and request stubs
//! are preserved by their source path, so a folder that was never opened
//! cannot be deleted or overwritten by a partial tree. Operations that
//! need the whole collection (runner, export, rename/move/delete of a
//! folder, a legacy `.bru` migration) hydrate it first.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long a folder load may take before its row shows a spinner.
/// A folder that opens faster than this never flickers an indicator,
/// the way VS Code's twistie only spins on a slow directory.
pub const SPINNER_DELAY: Duration = Duration::from_millis(120);

use super::AppState;

/// What of each folder collection is only metadata so far.
#[derive(Debug, Clone, Default)]
pub struct LazyCollections {
    /// Group ids whose children have not been loaded yet.
    pub unloaded_groups: HashSet<String>,
    /// Groups whose level is being read off the UI thread right now,
    /// and when the read started (for the delayed row spinner).
    pub loading_groups: HashMap<String, Instant>,
    /// Request ids present only as a metadata stub (name/method/url).
    pub stub_requests: HashSet<String>,
    /// Source path (relative to the collection root) of each stub, so a
    /// scoped save preserves the file it has not read.
    pub stub_paths: HashMap<String, String>,
    /// Per collection, the relative directories whose contents are in
    /// memory (`""` is the collection root). A scoped save manages
    /// exactly these.
    pub loaded_dirs: HashMap<String, BTreeSet<String>>,
    /// Collections still in legacy `.bru` form: browsing is lazy, but
    /// the first write migrates the whole folder, so it hydrates first.
    pub legacy: HashSet<String>,
    /// Background search index: metadata for every request, loaded off
    /// the UI thread after boot. The palette searches this beside the
    /// requests already in memory.
    pub index: Vec<IndexEntry>,
    pub index_ready: bool,
}

/// One request in the background search index.
#[derive(Debug, Clone)]
pub struct IndexEntry {
    pub collection_id: String,
    pub request_id: String,
    pub name: String,
    pub method: String,
    pub url: String,
    /// `Collection / Folder / Subfolder`, for the palette row.
    pub path: String,
    /// Folder chain (names, root-first) and same-name occurrence: where
    /// the request lives, so it can be loaded on demand.
    pub chain: Vec<String>,
}

impl LazyCollections {
    /// Drops every lazy marker for `collection_id` (it was fully loaded,
    /// replaced, or deleted). The caller names its groups and requests,
    /// so this never borrows the whole state.
    pub fn forget_collection(
        &mut self,
        collection_id: &str,
        group_ids: &[String],
        request_ids: &[String],
    ) {
        for group in group_ids {
            self.unloaded_groups.remove(group);
            self.loading_groups.remove(group);
        }
        for id in request_ids {
            self.stub_requests.remove(id);
            self.stub_paths.remove(id);
        }
        self.loaded_dirs.remove(collection_id);
        self.legacy.remove(collection_id);
        self.index.retain(|e| e.collection_id != collection_id);
    }

    /// Follows an id remap (rename/move) so lazy markers keep pointing
    /// at the same files.
    pub fn remap(&mut self, map: &HashMap<String, String>) {
        let remap = |id: &mut String| {
            if let Some(new) = map.get(id.as_str()) {
                id.clone_from(new);
            }
        };
        self.unloaded_groups = self
            .unloaded_groups
            .drain()
            .map(|mut id| {
                remap(&mut id);
                id
            })
            .collect();
        self.loading_groups = self
            .loading_groups
            .drain()
            .map(|(mut id, started)| {
                remap(&mut id);
                (id, started)
            })
            .collect();
        self.stub_requests = self
            .stub_requests
            .drain()
            .map(|mut id| {
                remap(&mut id);
                id
            })
            .collect();
        self.stub_paths = self
            .stub_paths
            .drain()
            .map(|(mut id, path)| {
                remap(&mut id);
                (id, path)
            })
            .collect();
        self.loaded_dirs = self
            .loaded_dirs
            .drain()
            .map(|(mut id, dirs)| {
                remap(&mut id);
                (id, dirs)
            })
            .collect();
        self.legacy = self
            .legacy
            .drain()
            .map(|mut id| {
                remap(&mut id);
                id
            })
            .collect();
        for entry in &mut self.index {
            remap(&mut entry.collection_id);
            remap(&mut entry.request_id);
        }
    }
}

/// Whether anything of `collection_id` is still only metadata.
pub fn collection_incomplete(state: &AppState, collection_id: &str) -> bool {
    if state.lazy.legacy.contains(collection_id) {
        return true;
    }
    let groups = crate::app::tree::groups_under(state, collection_id);
    if groups
        .iter()
        .any(|g| state.lazy.unloaded_groups.contains(g))
    {
        return true;
    }
    state.requests.get(collection_id).is_some_and(|bucket| {
        bucket
            .iter()
            .any(|r| state.lazy.stub_requests.contains(&r.id))
    })
}

/// The folder chain (names, root-first) of `group_id`.
fn chain_of(state: &AppState, group_id: &str) -> Vec<String> {
    super::boot::group_chain(state, Some(group_id))
}

/// Whether `group_id`'s row should show its loading spinner yet: a
/// level read is in flight and has taken longer than [`SPINNER_DELAY`],
/// so a fast folder opens with no indicator flicker.
pub fn spinner_visible(state: &AppState, group_id: &str) -> bool {
    state
        .lazy
        .loading_groups
        .get(group_id)
        .is_some_and(|started| started.elapsed() >= SPINNER_DELAY)
}

/// Applies one read level to the state. Idempotent: a level a
/// synchronous load already applied (a rename racing the background
/// read) adds nothing twice.
fn apply_level(
    state: &mut AppState,
    group_id: &str,
    collection_id: &str,
    chain: &[String],
    level: nyawit_store::collection_folder::LazyLevel,
) {
    state.lazy.unloaded_groups.remove(group_id);
    state.lazy.loading_groups.remove(group_id);
    state
        .lazy
        .loaded_dirs
        .entry(collection_id.to_owned())
        .or_default()
        .insert(chain.join("/"));
    let known_groups: HashSet<String> = state.groups.iter().map(|g| g.id.clone()).collect();
    for group in level.groups {
        if !known_groups.contains(&group.id) {
            state.groups.push(group);
        }
    }
    state.lazy.unloaded_groups.extend(level.unloaded_groups);
    state.lazy.stub_requests.extend(level.stub_requests);
    state.lazy.stub_paths.extend(level.stub_paths);
    let bucket = state.requests.entry(collection_id.to_owned()).or_default();
    let known: HashSet<String> = bucket.iter().map(|r| r.id.clone()).collect();
    for request in level.requests {
        if !known.contains(&request.id) {
            bucket.push(request);
        }
    }
    if !level.warnings.is_empty() {
        state.status_message = Some(level.warnings.join("; "));
    }
    *state.sidebar.tree_cache.borrow_mut() = Default::default();
}

/// Loads the direct children of an unloaded group (one level: subfolder
/// stubs and request stubs), synchronously. No-op when the group is
/// already loaded or is not a folder collection's. The sidebar's own
/// folder click goes through [`begin_load_group_level`] instead, so
/// the window never waits on the disk; this stays for the operations
/// that need the level before they can proceed.
pub fn load_group_level(state: &mut AppState, group_id: &str) {
    if !state.lazy.unloaded_groups.contains(group_id) {
        return;
    }
    let Some(collection_id) = crate::app::tree::root_collection_of(&state.groups, group_id) else {
        return;
    };
    let Some(root) = state.folder_collections.get(&collection_id).cloned() else {
        return;
    };
    let chain = chain_of(state, group_id);
    match nyawit_store::collection_folder::read_level(&root, &collection_id, Some(group_id), &chain)
    {
        Ok(level) => {
            apply_level(state, group_id, &collection_id, &chain, level);
            let files = nyawit_store::collection_folder::scan_collection_files_in_dir(
                &root,
                &chain.join("/"),
            );
            crate::app::update::apply_collection_files_for_level(
                state,
                &collection_id,
                &chain.join("/"),
                files,
            );
        }
        Err(e) => {
            state.lazy.loading_groups.remove(group_id);
            log::warn!("couldn't load folder {}: {e}", chain.join("/"));
            state.status_message = Some(format!("Couldn't open the folder: {e}"));
        }
    }
}

/// Starts reading an unloaded group's level off the UI thread, the
/// folder click's path: the row expands at once, a spinner joins it
/// after [`SPINNER_DELAY`] if the disk is slow, and the children land
/// as `SidebarMsg::FolderLevelLoaded`. `None` when there is nothing
/// to read (already loaded, already reading, or not a folder
/// collection's group).
pub fn begin_load_group_level(
    state: &mut AppState,
    group_id: &str,
) -> Option<iced::Task<crate::message::Message>> {
    if !state.lazy.unloaded_groups.contains(group_id)
        || state.lazy.loading_groups.contains_key(group_id)
    {
        return None;
    }
    let collection_id = crate::app::tree::root_collection_of(&state.groups, group_id)?;
    let root = state.folder_collections.get(&collection_id).cloned()?;
    let chain = chain_of(state, group_id);
    state
        .lazy
        .loading_groups
        .insert(group_id.to_owned(), Instant::now());
    let group_id = group_id.to_owned();
    Some(iced::Task::perform(
        async move {
            let read_root = root.clone();
            let read_collection = collection_id.clone();
            let read_group = group_id.clone();
            let read_chain = chain.clone();
            let (result, files) = tokio::task::spawn_blocking(move || {
                let result = nyawit_store::collection_folder::read_level(
                    &read_root,
                    &read_collection,
                    Some(&read_group),
                    &read_chain,
                )
                .map_err(|e| e.to_string());
                let files = if result.is_ok() {
                    nyawit_store::collection_folder::scan_collection_files_in_dir(
                        &read_root,
                        &read_chain.join("/"),
                    )
                } else {
                    Vec::new()
                };
                (result, files)
            })
            .await
            .unwrap_or_else(|e| (Err(e.to_string()), Vec::new()));
            crate::message::Message::Sidebar(crate::message::SidebarMsg::FolderLevelLoaded {
                group_id,
                collection_id,
                chain,
                root,
                result: Box::new(result),
                files,
            })
        },
        |message| message,
    ))
}

/// Lands a level [`begin_load_group_level`] read. A result whose
/// workspace or collection has moved on meanwhile (a switch, a
/// watcher reload, a delete) is dropped rather than applied to
/// whatever now carries the id.
#[allow(clippy::too_many_arguments)]
pub fn finish_load_group_level(
    state: &mut AppState,
    group_id: &str,
    collection_id: &str,
    chain: &[String],
    root: &std::path::Path,
    result: Result<nyawit_store::collection_folder::LazyLevel, String>,
    files: Vec<nyawit_store::collection_folder::CollectionFileEntry>,
) {
    state.lazy.loading_groups.remove(group_id);
    let still_there = state.groups.iter().any(|g| g.id == group_id)
        && state
            .folder_collections
            .get(collection_id)
            .is_some_and(|current| current == root);
    if !still_there {
        return;
    }
    match result {
        Ok(level) => {
            apply_level(state, group_id, collection_id, chain, level);
            crate::app::update::apply_collection_files_for_level(
                state,
                collection_id,
                &chain.join("/"),
                files,
            );
        }
        Err(e) => {
            log::warn!("couldn't load folder {}: {e}", chain.join("/"));
            state.status_message = Some(format!("Couldn't open the folder: {e}"));
        }
    }
}

/// Loads every level down to `chain` in `collection_id`, so the group at
/// that chain exists and its contents are in memory.
fn load_chain(state: &mut AppState, collection_id: &str, chain: &[String]) {
    for depth in 1..=chain.len() {
        let prefix = &chain[..depth];
        let group_id = state
            .groups
            .iter()
            .find(|g| {
                crate::app::tree::root_collection_of(&state.groups, &g.id).as_deref()
                    == Some(collection_id)
                    && chain_of(state, &g.id) == prefix
            })
            .map(|g| g.id.clone());
        match group_id {
            Some(id) => load_group_level(state, &id),
            None => return,
        }
    }
}

/// Replaces a request stub with its full contents read from disk.
/// Returns whether the request is fully in memory afterwards.
pub fn load_request(state: &mut AppState, request_id: &str) -> bool {
    if !state.lazy.stub_requests.contains(request_id) {
        return state
            .requests
            .values()
            .flatten()
            .any(|r| r.id == request_id);
    }
    let Some((collection_id, group_id, name, sort_order)) = state
        .requests
        .values()
        .flatten()
        .find(|r| r.id == request_id)
        .map(|r| {
            (
                r.collection_id.clone(),
                r.group_id.clone(),
                r.name.clone(),
                r.sort_order,
            )
        })
    else {
        return false;
    };
    let Some(root) = state.folder_collections.get(&collection_id).cloned() else {
        return false;
    };
    let chain = group_id
        .as_deref()
        .map_or_else(Vec::new, |g| chain_of(state, g));
    // Same-name occurrence among siblings, in the order they display.
    let occurrence = state.requests.get(&collection_id).map_or(0, |bucket| {
        let mut siblings: Vec<_> = bucket
            .iter()
            .filter(|r| r.group_id == group_id && r.name == name)
            .collect();
        siblings.sort_by_key(|r| r.sort_order);
        siblings
            .iter()
            .position(|r| r.id == request_id)
            .unwrap_or(0)
    });
    match nyawit_store::collection_folder::read_request_full(&root, &chain, &name, occurrence) {
        Ok(Some(mut full)) => {
            request_id.clone_into(&mut full.id);
            full.collection_id.clone_from(&collection_id);
            full.group_id.clone_from(&group_id);
            full.sort_order = sort_order;
            if let Some(bucket) = state.requests.get_mut(&collection_id)
                && let Some(slot) = bucket.iter_mut().find(|r| r.id == request_id)
            {
                *slot = full;
            }
            state.lazy.stub_requests.remove(request_id);
            state.lazy.stub_paths.remove(request_id);
            true
        }
        Ok(None) => {
            log::warn!("request {name} vanished from {}", root.display());
            false
        }
        Err(e) => {
            log::warn!("couldn't load request {name}: {e}");
            state.status_message = Some(format!("Couldn't open the request: {e}"));
            false
        }
    }
}

/// Makes sure `request_id` is fully in memory, wherever it lives: a stub
/// loads in place; a request in a folder never opened is found through
/// the search index (or a metadata scan when the index is not ready),
/// its folder chain loads level by level, then the request itself.
pub fn ensure_request(state: &mut AppState, collection_id: &str, request_id: &str) -> bool {
    if state
        .requests
        .get(collection_id)
        .is_some_and(|bucket| bucket.iter().any(|r| r.id == request_id))
    {
        return load_request(state, request_id);
    }
    let entry = state
        .lazy
        .index
        .iter()
        .find(|e| e.collection_id == collection_id && e.request_id == request_id)
        .cloned()
        .or_else(|| {
            let root = state.folder_collections.get(collection_id)?;
            let collection_name = state
                .collections
                .iter()
                .find(|c| c.id == collection_id)
                .map_or_else(String::new, |c| c.name.clone());
            nyawit_store::collection_folder::index_metadata(root)
                .into_iter()
                .find(|meta| meta.id == request_id)
                .map(|meta| IndexEntry {
                    collection_id: collection_id.to_owned(),
                    request_id: meta.id,
                    name: meta.name,
                    method: meta.method,
                    url: meta.url,
                    path: std::iter::once(collection_name.as_str())
                        .chain(meta.chain.iter().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join(" / "),
                    chain: meta.chain,
                })
        });
    let Some(entry) = entry else {
        return false;
    };
    load_chain(state, collection_id, &entry.chain);
    load_request(state, request_id)
}

/// Loads a whole collection from disk (full parse), replacing its
/// groups and requests. In-memory requests that were fully loaded and
/// edited but not yet written keep their edits: they win over the disk
/// copy. Used before whole-collection operations and legacy migration.
pub fn ensure_collection(state: &mut AppState, collection_id: &str) {
    if !collection_incomplete(state, collection_id) {
        return;
    }
    let Some(root) = state.folder_collections.get(collection_id).cloned() else {
        return;
    };
    let outcome = match nyawit_store::collection_folder::read(&root) {
        Ok(outcome) => outcome,
        Err(e) => {
            log::warn!("couldn't fully load {}: {e}", root.display());
            return;
        }
    };
    let Some(mut imported) = outcome
        .collections
        .into_iter()
        .find(|c| c.collection.id == collection_id)
    else {
        return;
    };
    // Fully-loaded in-memory requests may carry edits the disk does not
    // have yet (a tab saved into state before its file write landed);
    // stubs never win, they have nothing to keep.
    let edited: HashMap<String, crate::domain::collection::SavedRequest> = state
        .requests
        .get(collection_id)
        .map_or_else(HashMap::new, |bucket| {
            bucket
                .iter()
                .filter(|r| !state.lazy.stub_requests.contains(&r.id))
                .map(|r| (r.id.clone(), r.clone()))
                .collect()
        });
    let mut requests: Vec<crate::domain::collection::SavedRequest> =
        imported.all_requests().into_iter().cloned().collect();
    for request in &mut requests {
        if let Some(edit) = edited.get(&request.id) {
            *request = edit.clone();
        }
    }
    // Requests created in memory that the disk does not know yet stay.
    // A stable on-disk id (`oc-…`) missing from disk was deleted
    // externally: resurrecting it here would undo that deletion on
    // the next save. It only stays when a modified tab still holds
    // unsaved edits for it — then the tab is the user's to save.
    let dirty_tab_requests: HashSet<String> = state
        .tabs
        .tabs
        .iter()
        .filter(|tab| tab.modified)
        .filter_map(|tab| tab.saved_as.as_ref())
        .filter(|(collection, _)| collection == collection_id)
        .map(|(_, request)| request.clone())
        .collect();
    for (id, edit) in &edited {
        if !requests.iter().any(|r| &r.id == id)
            && (!id.starts_with("oc-") || dirty_tab_requests.contains(id))
        {
            requests.push(edit.clone());
        }
    }
    let groups: Vec<crate::domain::group::Group> =
        imported.all_groups().into_iter().map(Into::into).collect();
    // Groups created in memory (a new folder not yet written) stay too.
    let known: HashSet<String> = groups.iter().map(|g| g.id.clone()).collect();
    let mut groups = groups;
    for group in state.groups.iter().filter(|g| {
        crate::app::tree::root_collection_of(&state.groups, &g.id).as_deref() == Some(collection_id)
            && !known.contains(&g.id)
            // Same rule as requests: a stable-id folder missing
            // from disk was deleted externally, not created here.
            && !g.id.starts_with("oc-")
    }) {
        groups.push(group.clone());
    }
    let old_groups = crate::app::tree::groups_under(state, collection_id);
    state.groups.retain(|g| !old_groups.contains(&g.id));
    state.groups.extend(groups);
    if let Some(existing) = state.collections.iter_mut().find(|c| c.id == collection_id) {
        // Collection variables may have been edited in memory; the disk
        // copy only fills what memory does not have.
        for (name, value) in std::mem::take(&mut imported.collection.variables) {
            existing.variables.entry(name).or_insert(value);
        }
    }
    state.requests.insert(collection_id.to_owned(), requests);
    let group_ids = crate::app::tree::groups_under(state, collection_id);
    let request_ids: Vec<String> = state
        .requests
        .get(collection_id)
        .map_or_else(Vec::new, |bucket| {
            bucket.iter().map(|r| r.id.clone()).collect()
        });
    state
        .lazy
        .forget_collection(collection_id, &group_ids, &request_ids);
    // Everything is loaded now: a scoped save manages every directory.
    let dirs: BTreeSet<String> = state
        .groups
        .iter()
        .filter(|g| {
            crate::app::tree::root_collection_of(&state.groups, &g.id).as_deref()
                == Some(collection_id)
        })
        .map(|g| chain_of(state, &g.id).join("/"))
        .chain(std::iter::once(String::new()))
        .collect();
    state
        .lazy
        .loaded_dirs
        .insert(collection_id.to_owned(), dirs);
    *state.sidebar.tree_cache.borrow_mut() = Default::default();
}

/// Loads the subtree under `group_id` level by level (for rename, move
/// and delete of a folder that was never opened).
pub fn ensure_subtree(state: &mut AppState, group_id: &str) {
    let mut queue = vec![group_id.to_owned()];
    while let Some(id) = queue.pop() {
        load_group_level(state, &id);
        for group in state
            .groups
            .iter()
            .filter(|g| g.parent_id == id && !g.parent_is_collection)
        {
            queue.push(group.id.clone());
        }
    }
    // Requests in the subtree load fully too: delete's undo and a
    // rename's rewrite both need their contents.
    let subtree: HashSet<String> = {
        let mut out = HashSet::from([group_id.to_owned()]);
        let mut changed = true;
        while changed {
            changed = false;
            for group in &state.groups {
                if !group.parent_is_collection
                    && out.contains(&group.parent_id)
                    && out.insert(group.id.clone())
                {
                    changed = true;
                }
            }
        }
        out
    };
    let stub_ids: Vec<String> = state
        .requests
        .values()
        .flatten()
        .filter(|r| {
            r.group_id.as_ref().is_some_and(|g| subtree.contains(g))
                && state.lazy.stub_requests.contains(&r.id)
        })
        .map(|r| r.id.clone())
        .collect();
    for id in stub_ids {
        load_request(state, &id);
    }
}

/// After a watcher reload replaced the data side with a shallow read,
/// re-load the levels that were open before, so expansion survives.
pub fn reload_loaded_levels(state: &mut AppState, previous: &HashMap<String, BTreeSet<String>>) {
    for (collection_id, dirs) in previous {
        let mut chains: Vec<Vec<String>> = dirs
            .iter()
            .filter(|dir| !dir.is_empty())
            .map(|dir| dir.split('/').map(str::to_owned).collect())
            .collect();
        chains.sort_by_key(Vec::len);
        for chain in chains {
            load_chain(state, collection_id, &chain);
        }
    }
}

/// The background search-index task: metadata for every folder
/// collection, scanned off the UI thread. Lands as `AppMsg::IndexReady`.
pub fn index_task(state: &AppState) -> iced::Task<crate::message::Message> {
    let roots: Vec<(String, String, PathBuf)> = state
        .folder_collections
        .iter()
        .map(|(id, root)| {
            let name = state
                .collections
                .iter()
                .find(|c| &c.id == id)
                .map_or_else(String::new, |c| c.name.clone());
            (id.clone(), name, root.clone())
        })
        .collect();
    if roots.is_empty() {
        return iced::Task::none();
    }
    iced::Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                let mut entries = Vec::new();
                for (collection_id, collection_name, root) in roots {
                    let report = nyawit_store::collection_folder::index_metadata_reported(&root);
                    for skipped in &report.skipped {
                        log::warn!("search index {}: {skipped}", root.display());
                    }
                    for meta in report.metas {
                        entries.push(IndexEntry {
                            collection_id: collection_id.clone(),
                            request_id: meta.id,
                            name: meta.name,
                            method: meta.method,
                            url: meta.url,
                            path: std::iter::once(collection_name.as_str())
                                .chain(meta.chain.iter().map(String::as_str))
                                .collect::<Vec<_>>()
                                .join(" / "),
                            chain: meta.chain,
                        });
                    }
                }
                entries
            })
            .await
            .unwrap_or_default()
        },
        |entries| crate::message::Message::App(crate::message::AppMsg::IndexReady(entries)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;
    use std::path::Path;

    fn write_file(root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// A collection folder with a root request, folder `alpha` holding a
    /// request, and `alpha/deep` holding another.
    fn fixture(root: &Path) {
        write_file(
            root,
            "opencollection.yml",
            "opencollection: 1.0.0\ninfo:\n  name: Demo\nbundled: false\n",
        );
        write_file(
            root,
            "root-req.yml",
            "info:\n  name: Root Req\n  type: http\n  seq: 1\n\nhttp:\n  method: GET\n  url: https://x.io/root\n",
        );
        write_file(
            root,
            "alpha/folder.yml",
            "info:\n  name: alpha\n  type: folder\n  seq: 2\n",
        );
        write_file(
            root,
            "alpha/in-alpha.yml",
            "info:\n  name: In Alpha\n  type: http\n  seq: 1\n\nhttp:\n  method: GET\n  url: https://x.io/alpha\n",
        );
        write_file(
            root,
            "alpha/deep/folder.yml",
            "info:\n  name: deep\n  type: folder\n  seq: 2\n",
        );
        write_file(
            root,
            "alpha/deep/deep-req.yml",
            "info:\n  name: Deep Req\n  type: http\n  seq: 1\n\nhttp:\n  method: POST\n  url: https://x.io/deep\n  body:\n    type: json\n    data: |-\n      {\"deep\": true}\n",
        );
    }

    /// A state whose one folder collection was shallow-read, the way
    /// boot now loads it.
    fn shallow_state(data: &Path, root: &Path) -> AppState {
        let mut state = crate::app::boot::load(data.to_path_buf());
        let shallow = nyawit_store::collection_folder::read_shallow(root).unwrap();
        let imported = shallow.outcome.collections.into_iter().next().unwrap();
        let collection_id = imported.collection.id.clone();
        state.groups = imported.all_groups().iter().map(|g| (*g).into()).collect();
        state.collections = vec![imported.collection];
        state
            .requests
            .insert(collection_id.clone(), imported.requests);
        state
            .folder_collections
            .insert(collection_id.clone(), root.to_path_buf());
        state.lazy.unloaded_groups = shallow.unloaded_groups.into_iter().collect();
        state.lazy.stub_requests = shallow.stub_requests.into_iter().collect();
        state.lazy.stub_paths = shallow.stub_paths;
        if shallow.legacy_bru {
            state.lazy.legacy.insert(collection_id.clone());
        }
        state
            .lazy
            .loaded_dirs
            .insert(collection_id, [String::new()].into_iter().collect());
        state
    }

    fn group_id(state: &AppState, name: &str) -> String {
        state
            .groups
            .iter()
            .find(|g| g.name == name)
            .unwrap_or_else(|| panic!("group {name} loaded"))
            .id
            .clone()
    }

    fn request_names(state: &AppState) -> Vec<String> {
        state
            .requests
            .values()
            .flatten()
            .map(|r| r.name.clone())
            .collect()
    }

    #[test]
    fn folders_load_level_by_level_and_a_click_loads_the_request() {
        let data = TempDir::new("lazy-levels-data");
        let dir = TempDir::new("lazy-levels");
        let root = dir.path().join("demo");
        fixture(&root);
        let mut state = shallow_state(data.path(), &root);

        // Tree first: the top folder shows, nothing under it is read.
        assert_eq!(request_names(&state), ["Root Req"]);
        let alpha = group_id(&state, "alpha");
        assert!(state.lazy.unloaded_groups.contains(&alpha));

        // Opening alpha loads its level only: its request and the deep
        // folder stub, not the deep request.
        load_group_level(&mut state, &alpha);
        let mut names = request_names(&state);
        names.sort();
        assert_eq!(names, ["In Alpha", "Root Req"]);
        let deep = group_id(&state, "deep");
        assert!(state.lazy.unloaded_groups.contains(&deep));

        // Opening deep, then clicking its request reads the full file.
        load_group_level(&mut state, &deep);
        let deep_req = state
            .requests
            .values()
            .flatten()
            .find(|r| r.name == "Deep Req")
            .unwrap()
            .id
            .clone();
        assert!(state.lazy.stub_requests.contains(&deep_req));
        load_request(&mut state, &deep_req);
        let loaded = state
            .requests
            .values()
            .flatten()
            .find(|r| r.id == deep_req)
            .unwrap();
        assert_eq!(loaded.body, "{\"deep\": true}");
        assert!(!state.lazy.stub_requests.contains(&deep_req));
    }

    #[test]
    fn a_folder_loads_in_the_background_and_the_spinner_waits_its_delay() {
        let data = TempDir::new("lazy-async-data");
        let dir = TempDir::new("lazy-async");
        let root = dir.path().join("demo");
        fixture(&root);
        let mut state = shallow_state(data.path(), &root);
        let alpha = group_id(&state, "alpha");
        let collection_id = state.collections[0].id.clone();

        // The click only marks the folder loading and hands back a
        // task: no children yet, and no spinner before the delay, so
        // a fast folder never flickers one.
        let task = begin_load_group_level(&mut state, &alpha);
        assert!(task.is_some(), "the read is scheduled");
        assert!(state.lazy.loading_groups.contains_key(&alpha));
        assert!(!spinner_visible(&state, &alpha), "no spinner yet");
        assert_eq!(request_names(&state), ["Root Req"]);
        // A second click while reading schedules nothing new.
        assert!(begin_load_group_level(&mut state, &alpha).is_none());

        // Past the delay the spinner shows; the level then lands and
        // the loading state clears with the children in place.
        state.lazy.loading_groups.insert(
            alpha.clone(),
            Instant::now() - SPINNER_DELAY - Duration::from_millis(1),
        );
        assert!(spinner_visible(&state, &alpha));
        let level = nyawit_store::collection_folder::read_level(
            &root,
            &collection_id,
            Some(&alpha),
            &["alpha".to_owned()],
        )
        .unwrap();
        finish_load_group_level(
            &mut state,
            &alpha,
            &collection_id,
            &["alpha".to_owned()],
            &root,
            Ok(level),
            Vec::new(),
        );
        assert!(state.lazy.loading_groups.is_empty());
        assert!(!state.lazy.unloaded_groups.contains(&alpha));
        let mut names = request_names(&state);
        names.sort();
        assert_eq!(names, ["In Alpha", "Root Req"]);

        // A result for a collection that moved on is dropped, not
        // applied to whatever carries the id now.
        let deep = group_id(&state, "deep");
        assert!(begin_load_group_level(&mut state, &deep).is_some());
        finish_load_group_level(
            &mut state,
            &deep,
            &collection_id,
            &["alpha".to_owned(), "deep".to_owned()],
            Path::new("/somewhere/else"),
            Err("gone".to_owned()),
            Vec::new(),
        );
        assert!(state.lazy.loading_groups.is_empty());
        assert!(state.lazy.unloaded_groups.contains(&deep));
        assert!(state.status_message.is_none(), "dropped silently");
    }

    #[test]
    fn saving_with_unopened_folders_never_touches_their_files() {
        let data = TempDir::new("lazy-save-data");
        let dir = TempDir::new("lazy-save");
        let root = dir.path().join("demo");
        fixture(&root);
        let deep_before = fs::read(root.join("alpha/deep/deep-req.yml")).unwrap();
        let alpha_before = fs::read(root.join("alpha/in-alpha.yml")).unwrap();
        let mut state = shallow_state(data.path(), &root);

        // Edit the root request the way a save does, while alpha and
        // deep were never opened.
        let collection_id = state.collections[0].id.clone();
        let root_id = state.requests[&collection_id][0].id.clone();
        load_request(&mut state, &root_id);
        state.requests.get_mut(&collection_id).unwrap()[0].url =
            "https://x.io/root-edited".to_owned();
        crate::app::boot::persist_workspace_folders(&mut state);

        let root_yaml = fs::read_to_string(root.join("root-req.yml")).unwrap();
        assert!(root_yaml.contains("root-edited"), "{root_yaml}");
        assert_eq!(
            fs::read(root.join("alpha/in-alpha.yml")).unwrap(),
            alpha_before,
            "unopened folder file untouched"
        );
        assert_eq!(
            fs::read(root.join("alpha/deep/deep-req.yml")).unwrap(),
            deep_before,
            "nested unopened folder file untouched"
        );
    }

    #[test]
    fn a_legacy_bru_folder_browses_without_migrating_until_a_real_save() {
        let data = TempDir::new("lazy-bru-data");
        let dir = TempDir::new("lazy-bru");
        let root = dir.path().join("legacy");
        write_file(
            &root,
            "bruno.json",
            "{\n  \"version\": \"1\",\n  \"name\": \"Legacy\",\n  \"type\": \"collection\"\n}\n",
        );
        write_file(
            &root,
            "login.bru",
            "meta {\n  name: Login\n  type: http\n  seq: 1\n}\n\npost {\n  url: https://x.io/login\n  body: none\n  auth: none\n}\n",
        );
        write_file(
            &root,
            "sub/inside.bru",
            "meta {\n  name: Inside\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/inside\n  body: none\n  auth: none\n}\n",
        );
        let mut state = shallow_state(data.path(), &root);
        let collection_id = state.collections[0].id.clone();
        assert!(state.lazy.legacy.contains(&collection_id));

        // A blanket persist (some other edit elsewhere) must not
        // migrate a folder nobody touched.
        crate::app::boot::persist_workspace_folders(&mut state);
        assert!(root.join("login.bru").is_file(), "not migrated yet");
        assert!(!root.join("opencollection.yml").exists());

        // A real save does not migrate silently: it asks first.
        assert!(crate::app::boot::write_folder_collection(&mut state, &collection_id).is_err());
        assert!(state.bru_migration_dialog.is_some(), "save asks first");
        assert!(root.join("login.bru").is_file(), "not migrated yet");
        // Agreeing migrates the whole folder, including the
        // subfolder never opened, then the save lands.
        let task = crate::app::update::update(
            &mut state,
            crate::message::Message::Workspace(crate::message::WorkspaceMsg::BruMigrationAgreed),
        );
        crate::app::settle(&mut state, task);
        assert!(!root.join("login.bru").exists(), "migrated");
        assert!(root.join("login.yml").is_file());
        assert!(
            root.join("sub/inside.yml").is_file(),
            "unopened subfolder migrated too"
        );
        assert!(!root.join("sub/inside.bru").exists());
        assert!(!state.lazy.legacy.contains(&collection_id));
    }
}
