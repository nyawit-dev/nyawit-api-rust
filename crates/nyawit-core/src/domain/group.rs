use serde::{Deserialize, Serialize};

use super::collection::{Collection, CollectionDefaults, SavedRequest};

/// A folder inside a collection. Groups nest to any depth.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    /// The enclosing collection's id, or the parent group's id when nested.
    pub parent_id: String,
    /// Which kind of id `parent_id` is: both are UUIDs, so it can't be told
    /// from the id alone.
    pub parent_is_collection: bool,
    /// The folder's directory name: its path identity. What the UI
    /// shows is [`Self::label`].
    pub name: String,
    /// `folder.yml`'s `info.name` when it differs from the directory
    /// name (Bruno shows that); empty means "same as `name`".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    /// Manual order among siblings; lower sorts first.
    pub sort_order: i64,
    /// Markdown documentation (Bruno's folder Docs), absent when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub docs: String,
    /// Short description (`info.description`), absent when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Folder tags, inherited by every request under the folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Folder Settings defaults, absent when empty.
    #[serde(default, skip_serializing_if = "CollectionDefaults::is_empty")]
    pub defaults: CollectionDefaults,
}

impl Group {
    /// What the UI shows: `folder.yml`'s name, else the directory's.
    pub fn label(&self) -> &str {
        if self.display_name.is_empty() {
            &self.name
        } else {
            &self.display_name
        }
    }

    /// A new group under `parent_id` with a fresh id.
    pub fn new(
        parent_id: String,
        parent_is_collection: bool,
        name: String,
        sort_order: i64,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            parent_id,
            parent_is_collection,
            name,
            display_name: String::new(),
            sort_order,
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: CollectionDefaults::default(),
        }
    }
}

/// A group together with everything nested inside it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedGroup {
    pub id: String,
    pub parent_id: String,
    pub parent_is_collection: bool,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    pub sort_order: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub docs: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "CollectionDefaults::is_empty")]
    pub defaults: CollectionDefaults,
    pub requests: Vec<SavedRequest>,
    pub groups: Vec<ImportedGroup>,
}

impl From<&ImportedGroup> for Group {
    /// The group alone, without its contents.
    fn from(g: &ImportedGroup) -> Self {
        Self {
            id: g.id.clone(),
            parent_id: g.parent_id.clone(),
            parent_is_collection: g.parent_is_collection,
            name: g.name.clone(),
            display_name: g.display_name.clone(),
            sort_order: g.sort_order,
            docs: g.docs.clone(),
            description: g.description.clone(),
            tags: g.tags.clone(),
            defaults: g.defaults.clone(),
        }
    }
}

impl ImportedGroup {
    /// What the UI shows: `folder.yml`'s name, else the directory's.
    pub fn label(&self) -> &str {
        if self.display_name.is_empty() {
            &self.name
        } else {
            &self.display_name
        }
    }
}

/// A collection together with its whole tree, as imported, exported or
/// synced through git.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedCollection {
    pub collection: Collection,
    pub requests: Vec<SavedRequest>,
    pub groups: Vec<ImportedGroup>,
}

impl ImportedCollection {
    /// `collection` as a tree, from flat `groups` (of any collection) and the
    /// collection's own `requests`, each level in manual order.
    pub fn from_parts(collection: Collection, groups: &[Group], requests: &[SavedRequest]) -> Self {
        Self {
            requests: direct_requests(requests, &collection.id, true),
            groups: subtree(groups, requests, &collection.id, true),
            collection,
        }
    }

    /// Every group in this collection, depth-first (parents before children).
    pub fn all_groups(&self) -> Vec<&ImportedGroup> {
        fn walk<'a>(g: &'a ImportedGroup, out: &mut Vec<&'a ImportedGroup>) {
            out.push(g);
            for child in &g.groups {
                walk(child, out);
            }
        }
        let mut out = Vec::new();
        for g in &self.groups {
            walk(g, &mut out);
        }
        out
    }

    /// Every request in this collection, depth-first.
    pub fn all_requests(&self) -> Vec<&SavedRequest> {
        fn walk<'a>(g: &'a ImportedGroup, out: &mut Vec<&'a SavedRequest>) {
            out.extend(&g.requests);
            for child in &g.groups {
                walk(child, out);
            }
        }
        let mut out: Vec<&SavedRequest> = self.requests.iter().collect();
        for g in &self.groups {
            walk(g, &mut out);
        }
        out
    }

    /// Every request with its effective tags (own plus ancestor
    /// folders'), depth-first — Bruno's runner/docs tag filter input.
    pub fn requests_with_effective_tags(&self) -> Vec<(&SavedRequest, Vec<String>)> {
        fn walk<'a>(
            g: &'a ImportedGroup,
            ancestors: &mut Vec<&'a [String]>,
            out: &mut Vec<(&'a SavedRequest, Vec<String>)>,
        ) {
            ancestors.push(&g.tags);
            for request in &g.requests {
                out.push((
                    request,
                    super::tags::effective_tags(&request.tags, ancestors),
                ));
            }
            for child in &g.groups {
                walk(child, ancestors, out);
            }
            ancestors.pop();
        }
        let mut out: Vec<(&SavedRequest, Vec<String>)> = self
            .requests
            .iter()
            .map(|r| {
                (
                    r,
                    super::tags::normalize_tags(r.tags.iter().map(String::as_str)),
                )
            })
            .collect();
        let mut ancestors = Vec::new();
        for g in &self.groups {
            walk(g, &mut ancestors, &mut out);
        }
        out
    }

    /// Keeps only the requests whose effective tags (own + folder
    /// ancestors, plus `base` tags inherited from above this tree —
    /// a folder Run's ancestors) pass the include/exclude filter,
    /// Bruno's runner semantics. Folders left empty stay, harmless.
    pub fn retain_by_tags(&mut self, include: &[String], exclude: &[String], base: &[String]) {
        fn walk(
            g: &mut ImportedGroup,
            ancestors: &mut Vec<Vec<String>>,
            include: &[String],
            exclude: &[String],
        ) {
            ancestors.push(g.tags.clone());
            let refs: Vec<&[String]> = ancestors.iter().map(Vec::as_slice).collect();
            g.requests.retain(|r| {
                super::tags::tags_match(
                    &super::tags::effective_tags(&r.tags, &refs),
                    include,
                    exclude,
                )
            });
            for child in &mut g.groups {
                walk(child, ancestors, include, exclude);
            }
            ancestors.pop();
        }
        self.requests.retain(|r| {
            super::tags::tags_match(
                &super::tags::effective_tags(&r.tags, &[base]),
                include,
                exclude,
            )
        });
        let mut ancestors = vec![base.to_vec()];
        for g in &mut self.groups {
            walk(g, &mut ancestors, include, exclude);
        }
    }

    /// Tags of the folders above `group_id` (not its own), outermost
    /// first — what a folder Run inherits from its ancestors.
    pub fn ancestor_tags_of(&self, group_id: &str) -> Vec<String> {
        fn walk(g: &ImportedGroup, group_id: &str, trail: &mut Vec<String>) -> bool {
            if g.id == group_id {
                return true;
            }
            let mark = trail.len();
            for tag in &g.tags {
                if !trail.contains(tag) {
                    trail.push(tag.clone());
                }
            }
            if g.groups.iter().any(|c| walk(c, group_id, trail)) {
                return true;
            }
            trail.truncate(mark);
            false
        }
        let mut trail = Vec::new();
        for g in &self.groups {
            if walk(g, group_id, &mut trail) {
                break;
            }
        }
        trail
    }

    /// Every distinct tag in the collection (requests and folders),
    /// normalized, in first-seen order.
    pub fn all_tags(&self) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        let push = |tags: &[String], seen: &mut Vec<String>| {
            for tag in super::tags::normalize_tags(tags.iter().map(String::as_str)) {
                if !seen.contains(&tag) {
                    seen.push(tag);
                }
            }
        };
        push(&self.collection.tags, &mut seen);
        for group in self.all_groups() {
            push(&group.tags, &mut seen);
        }
        for request in self.all_requests() {
            push(&request.tags, &mut seen);
        }
        seen
    }

    /// Every request with the Settings defaults in force for it
    /// (collection, then ancestor folders root-first), depth-first.
    pub fn requests_with_defaults(&self) -> Vec<(&SavedRequest, CollectionDefaults)> {
        fn walk<'a>(
            g: &'a ImportedGroup,
            parent: &CollectionDefaults,
            out: &mut Vec<(&'a SavedRequest, CollectionDefaults)>,
        ) {
            let defaults = g.defaults.merged_over(parent);
            for request in &g.requests {
                out.push((request, defaults.clone()));
            }
            for child in &g.groups {
                walk(child, &defaults, out);
            }
        }
        let mut out: Vec<(&SavedRequest, CollectionDefaults)> = self
            .requests
            .iter()
            .map(|r| (r, self.collection.defaults.clone()))
            .collect();
        for group in &self.groups {
            walk(group, &self.collection.defaults, &mut out);
        }
        out
    }

    /// [`Self::all_requests`], mutably, in the same order.
    pub fn all_requests_mut(&mut self) -> Vec<&mut SavedRequest> {
        fn walk<'a>(g: &'a mut ImportedGroup, out: &mut Vec<&'a mut SavedRequest>) {
            out.extend(&mut g.requests);
            for child in &mut g.groups {
                walk(child, out);
            }
        }
        let mut out: Vec<&mut SavedRequest> = self.requests.iter_mut().collect();
        for g in &mut self.groups {
            walk(g, &mut out);
        }
        out
    }
}

/// The groups directly under a parent, each with its own subtree.
fn subtree(
    groups: &[Group],
    requests: &[SavedRequest],
    parent_id: &str,
    parent_is_collection: bool,
) -> Vec<ImportedGroup> {
    let mut children: Vec<&Group> = groups
        .iter()
        .filter(|g| g.parent_id == parent_id && g.parent_is_collection == parent_is_collection)
        .collect();
    children.sort_by_key(|g| g.sort_order);
    children
        .into_iter()
        .map(|g| ImportedGroup {
            id: g.id.clone(),
            parent_id: g.parent_id.clone(),
            parent_is_collection: g.parent_is_collection,
            name: g.name.clone(),
            display_name: g.display_name.clone(),
            sort_order: g.sort_order,
            docs: g.docs.clone(),
            description: g.description.clone(),
            tags: g.tags.clone(),
            defaults: g.defaults.clone(),
            requests: direct_requests(requests, &g.id, false),
            groups: subtree(groups, requests, &g.id, false),
        })
        .collect()
}

fn direct_requests(
    requests: &[SavedRequest],
    parent_id: &str,
    parent_is_collection: bool,
) -> Vec<SavedRequest> {
    let mut out: Vec<&SavedRequest> = requests
        .iter()
        .filter(|r| match &r.group_id {
            None => parent_is_collection,
            Some(group) => !parent_is_collection && group == parent_id,
        })
        .collect();
    out.sort_by_key(|r| r.sort_order);
    out.into_iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: &str, parent: &str, parent_is_collection: bool, order: i64) -> Group {
        Group {
            id: id.into(),
            parent_id: parent.into(),
            parent_is_collection,
            name: id.into(),
            display_name: String::new(),
            sort_order: order,
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: CollectionDefaults::default(),
        }
    }

    fn request(id: &str, group: Option<&str>, order: i64) -> SavedRequest {
        let mut request = SavedRequest::new_in("c".into(), id.into());
        request.id = id.into();
        request.group_id = group.map(Into::into);
        request.sort_order = order;
        request
    }

    #[test]
    fn a_tree_is_built_from_flat_parts_in_manual_order() {
        let groups = [
            group("b", "c", true, 2),
            group("a", "c", true, 1),
            group("a1", "a", false, 0),
            group("elsewhere", "other", true, 0),
        ];
        let requests = [
            request("r2", None, 2),
            request("r1", None, 1),
            request("in-a1", Some("a1"), 0),
            request("in-b", Some("b"), 0),
        ];

        let collection = Collection {
            id: "c".into(),
            name: "c".into(),
            created_at: 0,
            source: None,
            variables: Default::default(),
            variable_descriptions: Default::default(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: CollectionDefaults::default(),
        };
        let tree = ImportedCollection::from_parts(collection, &groups, &requests);

        let top: Vec<_> = tree.groups.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(top, ["a", "b"]);
        assert_eq!(tree.groups[0].groups[0].requests[0].id, "in-a1");
        let order: Vec<_> = tree.all_requests().iter().map(|r| r.id.as_str()).collect();
        assert_eq!(order, ["r1", "r2", "in-a1", "in-b"]);
        let mut tree = tree;
        let order_mut: Vec<_> = tree
            .all_requests_mut()
            .into_iter()
            .map(|r| r.id.clone())
            .collect();
        assert_eq!(order_mut, ["r1", "r2", "in-a1", "in-b"]);
    }
}
