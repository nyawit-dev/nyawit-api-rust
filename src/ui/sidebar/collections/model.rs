//! The collections tree flattened into the rows on screen. The cache
//! keys on `AppState::tree_generation`, bumped by `update` for every
//! message that can change these rows, instead of hashing every
//! collection, group and request on every view build.

use std::collections::HashMap;

use crate::app::AppState;
use crate::app::tree::NodeKind;
use crate::domain::collection::SavedRequest;
use crate::domain::group::Group;
use crate::domain::request::HttpMethod;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    /// `refreshable` when it was imported from a URL.
    Collection {
        expanded: bool,
        refreshable: bool,
        /// Bruno shows a Git icon beside a collection linked to its
        /// own repository (Connect to Git / collection-level Git).
        git_connected: bool,
        /// True when the collection folder still uses legacy `.bru` files.
        legacy_bru: bool,
    },
    Folder {
        collection_id: String,
        expanded: bool,
        /// Its level is still being read and has taken long enough to
        /// show the row spinner (see `lazy::SPINNER_DELAY`).
        loading: bool,
    },
    Request {
        collection_id: String,
        method: HttpMethod,
        /// Whether its saved examples show nested under it; `None`
        /// when it has none, so no chevron is drawn.
        examples_expanded: Option<bool>,
    },
    /// A saved response example nested under its request, as Bruno
    /// lists examples in the sidebar.
    Example {
        collection_id: String,
        request_id: String,
        index: usize,
    },
    /// A Bruno app / JS file in the collection or folder.
    File {
        collection_id: String,
        kind: nyawit_store::collection_folder::CollectionFileKind,
    },
    /// Stands in for the children of an open collection or folder that has none.
    Empty { parent_is_collection: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The node's id; for [`RowKind::Empty`], the open parent's.
    pub id: String,
    pub name: String,
    pub depth: usize,
    pub kind: RowKind,
}

impl Row {
    pub fn node_kind(&self) -> Option<NodeKind> {
        match self.kind {
            RowKind::Collection { .. } => Some(NodeKind::Collection),
            RowKind::Folder { .. } => Some(NodeKind::Group),
            RowKind::Request { .. } => Some(NodeKind::Request),
            RowKind::Example { .. } | RowKind::Empty { .. } | RowKind::File { .. } => None,
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(
            self.kind,
            RowKind::Collection { expanded: true, .. } | RowKind::Folder { expanded: true, .. }
        )
    }
}

/// Every visible row, top to bottom: each collection, then (when open) its
/// folders and requests in their saved order, folders first.
pub fn rows(state: &AppState) -> Vec<Row> {
    let index = Index::new(state);
    // Collections Bruno linked to their own Git remote, by folder.
    let linked: std::collections::HashSet<std::path::PathBuf> =
        nyawit_store::bruno_workspace::read_manifest(&state.workspace_dir).map_or_default(|m| {
            m.collections
                .into_iter()
                .filter(|c| c.remote.is_some())
                .map(|c| {
                    if c.path.is_absolute() {
                        c.path
                    } else {
                        state.workspace_dir.join(c.path)
                    }
                })
                .collect()
        });
    let mut out = Vec::new();
    for collection in &state.collections {
        let expanded = state.sidebar.expanded.contains(&collection.id);
        out.push(Row {
            id: collection.id.clone(),
            name: collection.name.clone(),
            depth: 0,
            kind: RowKind::Collection {
                expanded,
                refreshable: collection.source.is_some(),
                git_connected: state
                    .folder_collections
                    .get(&collection.id)
                    .is_some_and(|folder| folder.join(".git").exists() || linked.contains(folder)),
                legacy_bru: state
                    .folder_collections
                    .get(&collection.id)
                    .is_some_and(|folder| {
                        nyawit_store::collection_folder::is_legacy_bru_folder(folder)
                    }),
            },
        });
        if expanded {
            index.push_children(state, &mut out, &collection.id, &collection.id, true, 1);
        }
    }
    out
}

struct Index<'a> {
    folders: HashMap<(&'a str, bool), Vec<&'a Group>>,
    grouped: HashMap<&'a str, Vec<&'a SavedRequest>>,
}

impl<'a> Index<'a> {
    fn new(state: &'a AppState) -> Self {
        let mut folders: HashMap<(&str, bool), Vec<&Group>> = HashMap::new();
        for group in &state.groups {
            folders
                .entry((group.parent_id.as_str(), group.parent_is_collection))
                .or_default()
                .push(group);
        }
        for siblings in folders.values_mut() {
            siblings.sort_by_key(|g| g.sort_order);
        }
        let mut grouped: HashMap<&str, Vec<&SavedRequest>> = HashMap::new();
        for request in state.requests.values().flatten() {
            if let Some(group_id) = request.group_id.as_deref() {
                grouped.entry(group_id).or_default().push(request);
            }
        }
        for siblings in grouped.values_mut() {
            siblings.sort_by_key(|r| r.sort_order);
        }
        Index { folders, grouped }
    }

    fn push_children(
        &self,
        state: &AppState,
        out: &mut Vec<Row>,
        collection_id: &str,
        parent: &str,
        parent_is_collection: bool,
        depth: usize,
    ) {
        let folders = self
            .folders
            .get(&(parent, parent_is_collection))
            .map_or(&[][..], Vec::as_slice);
        let requests: Vec<&SavedRequest> = if parent_is_collection {
            let mut root: Vec<&SavedRequest> = state
                .requests
                .get(parent)
                .into_iter()
                .flatten()
                .filter(|r| r.group_id.is_none())
                .collect();
            root.sort_by_key(|r| r.sort_order);
            root
        } else {
            self.grouped.get(parent).cloned().unwrap_or_default()
        };
        let files: Vec<_> = state
            .sidebar
            .collection_files
            .iter()
            .filter(|f| f.parent_id == parent && f.parent_is_collection == parent_is_collection)
            .collect();
        if folders.is_empty() && requests.is_empty() && files.is_empty() {
            // A folder whose level is still reading shows no children
            // yet — not the empty-folder action, which would flash
            // and then be replaced by the real rows.
            if state.lazy.loading_groups.contains_key(parent) {
                return;
            }
            out.push(Row {
                id: parent.to_owned(),
                name: String::new(),
                depth,
                kind: RowKind::Empty {
                    parent_is_collection,
                },
            });
            return;
        }
        for folder in folders {
            let expanded = state.sidebar.expanded.contains(&folder.id);
            out.push(Row {
                id: folder.id.clone(),
                name: folder.label().to_owned(),
                depth,
                kind: RowKind::Folder {
                    collection_id: collection_id.to_owned(),
                    expanded,
                    loading: crate::app::lazy::spinner_visible(state, &folder.id),
                },
            });
            if expanded {
                self.push_children(state, out, collection_id, &folder.id, false, depth + 1);
            }
        }
        for file in files {
            out.push(Row {
                id: file.id.clone(),
                name: file.name.clone(),
                depth,
                kind: RowKind::File {
                    collection_id: file.collection_id.clone(),
                    kind: file.kind,
                },
            });
        }
        for request in requests {
            let examples_expanded = (!request.examples.is_empty())
                .then(|| state.sidebar.expanded_examples.contains(&request.id));
            out.push(Row {
                id: request.id.clone(),
                name: request.name.clone(),
                depth,
                kind: RowKind::Request {
                    collection_id: request.collection_id.clone(),
                    method: request.method.clone(),
                    examples_expanded,
                },
            });
            if examples_expanded == Some(false) {
                continue;
            }
            for (index, example) in request.examples.iter().enumerate() {
                out.push(Row {
                    id: format!("example:{}:{index}", request.id),
                    name: example.name.clone(),
                    depth: depth + 1,
                    kind: RowKind::Example {
                        collection_id: request.collection_id.clone(),
                        request_id: request.id.clone(),
                        index,
                    },
                });
            }
        }
    }
}
