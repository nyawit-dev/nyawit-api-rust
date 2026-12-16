//! Built-in workspace templates: a new workspace can start from a small,
//! working set of collections, folders, requests and environments
//! instead of empty. Templates are plain data built fresh (new ids) on
//! every use and written through the file workspace, so the result is
//! ordinary YAML the user owns and can commit. Secrets are only ever
//! `{{variable}}` references; each person fills their own values.

use std::collections::HashMap;
use std::path::Path;

use nyawit_core::domain::collection::{Collection, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::Group;
use nyawit_core::domain::request::{AuthType, BodyType, HttpMethod, KeyValue};

use crate::file_workspace::{FileWorkspace, FileWorkspaceError};

/// One built-in template, as listed in the create-workspace dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
}

/// The templates offered when a workspace is created, blank first.
pub const TEMPLATES: &[WorkspaceTemplate] = &[
    WorkspaceTemplate {
        id: "blank",
        name: "Blank",
        description: "Empty workspace, nothing in it yet.",
    },
    WorkspaceTemplate {
        id: "rest-crud",
        name: "REST CRUD",
        description: "One resource with list, get, create, update and delete, plus local/staging environments.",
    },
    WorkspaceTemplate {
        id: "auth-flow",
        name: "Auth flow",
        description: "Register, login, profile, refresh and logout with bearer auth.",
    },
    WorkspaceTemplate {
        id: "graphql",
        name: "GraphQL",
        description: "Query, mutation and variables against one endpoint.",
    },
];

/// The template with this id, if it is a built-in one.
pub fn template(id: &str) -> Option<&'static WorkspaceTemplate> {
    TEMPLATES.iter().find(|t| t.id == id)
}

/// Everything a template seeds, with fresh ids.
#[derive(Debug, Default)]
pub struct TemplateData {
    pub collections: Vec<Collection>,
    pub groups: Vec<Group>,
    pub requests: Vec<SavedRequest>,
    pub environments: Vec<AppEnvironment>,
}

/// Builds template `id`'s data. Unknown ids build the blank template.
pub fn build(id: &str) -> TemplateData {
    match id {
        "rest-crud" => rest_crud(),
        "auth-flow" => auth_flow(),
        "graphql" => graphql(),
        _ => TemplateData::default(),
    }
}

/// Writes template `id` into the workspace folder at `dir` (creating the
/// manifest and files). Returns how many files were written. The caller
/// then opens the workspace normally; the files are its source of truth.
pub fn apply(dir: &Path, workspace_name: &str, id: &str) -> Result<usize, FileWorkspaceError> {
    let data = build(id);
    let mut files = FileWorkspace::open(dir, workspace_name)?;
    files.sync_from(
        &data.collections,
        &data.groups,
        &data.requests,
        &data.environments,
    )
}

/// Writes template `id` into a Bruno workspace folder at `dir` (whose
/// `workspace.yml` the caller created): one `OpenCollection` folder per
/// template collection under `collections/`, listed in the manifest,
/// and the template's environments as the workspace's global
/// environments. Returns the created folders as `(path, name)` pairs so
/// the caller can register them like any opened collection folder.
pub fn apply_bruno(
    dir: &Path,
    id: &str,
) -> Result<(Vec<(std::path::PathBuf, String)>, Option<String>), String> {
    use crate::bruno_workspace::{
        WorkspaceCollectionRef, read_manifest, write_global_environments, write_manifest,
    };
    use crate::collection_folder;
    use nyawit_formats::import::ExportOptions;

    let data = build(id);
    let mut folders = Vec::new();
    let mut listed = Vec::new();
    for collection in &data.collections {
        let folder = dir.join("collections").join(slug(&collection.name));
        collection_folder::create(&folder, &collection.name).map_err(|e| e.to_string())?;
        let groups: Vec<Group> = data
            .groups
            .iter()
            .filter(|group| root_collection_of(group, &data.groups) == collection.id)
            .cloned()
            .collect();
        collection_folder::write(
            &folder,
            collection,
            &groups,
            &data.requests,
            Some(&[]),
            ExportOptions::default(),
        )
        .map_err(|e| e.to_string())?;
        listed.push(WorkspaceCollectionRef {
            name: collection.name.clone(),
            path: folder.clone(),
            remote: None,
        });
        folders.push((folder, collection.name.clone()));
    }
    write_global_environments(dir, &data.environments).map_err(|e| e.to_string())?;
    let mut manifest = read_manifest(dir).map_err(|e| e.to_string())?;
    manifest.collections.extend(listed);
    write_manifest(dir, &manifest).map_err(|e| e.to_string())?;
    let first_env = data.environments.first().map(|env| env.name.clone());
    Ok((folders, first_env))
}

fn root_collection_of(group: &Group, groups: &[Group]) -> String {
    if group.parent_is_collection {
        return group.parent_id.clone();
    }
    match groups.iter().find(|g| g.id == group.parent_id) {
        Some(parent) => root_collection_of(parent, groups),
        None => group.parent_id.clone(),
    }
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "collection".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn kv(key: &str, value: &str) -> KeyValue {
    KeyValue {
        id: uuid_like(),
        key: key.to_owned(),
        value: value.to_owned(),
        enabled: true,
    }
}

/// A fresh id without taking a uuid dependency here: collection/request
/// constructors mint their own, rows only need uniqueness within a file.
fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("tpl-{now:x}-{n}")
}

fn request(
    collection: &Collection,
    group: Option<&Group>,
    order: i64,
    name: &str,
    method: HttpMethod,
    url: &str,
) -> SavedRequest {
    let mut req = SavedRequest::new_in_group(
        collection.id.clone(),
        group.map(|g| g.id.clone()),
        name.to_owned(),
        order,
    );
    req.method = method;
    url.clone_into(&mut req.url);
    req
}

fn json_body(req: &mut SavedRequest, body: &str) {
    req.body_type = BodyType::Json;
    body.clone_into(&mut req.body);
    req.headers.push(kv("Content-Type", "application/json"));
}

fn bearer(req: &mut SavedRequest) {
    req.auth_type = AuthType::Bearer;
    "{{token}}".clone_into(&mut req.bearer_token);
}

fn environment(name: &str, vars: &[(&str, &str)], active: bool) -> AppEnvironment {
    AppEnvironment {
        id: uuid_like(),
        name: name.to_owned(),
        variables: vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect::<HashMap<_, _>>(),
        is_active: active,
    }
}

fn rest_crud() -> TemplateData {
    let collection = Collection::new("Items API".to_owned());
    let items = Group::new(collection.id.clone(), true, "Items".to_owned(), 0);
    let mut list = request(
        &collection,
        Some(&items),
        0,
        "List items",
        HttpMethod::Get,
        "{{base_url}}/items",
    );
    list.params.push(kv("page", "1"));
    list.params.push(kv("per_page", "20"));
    let get = request(
        &collection,
        Some(&items),
        1,
        "Get item",
        HttpMethod::Get,
        "{{base_url}}/items/{{item_id}}",
    );
    let mut create = request(
        &collection,
        Some(&items),
        2,
        "Create item",
        HttpMethod::Post,
        "{{base_url}}/items",
    );
    json_body(&mut create, "{\n  \"name\": \"Example item\"\n}");
    "test(\"created\", response.status == 201)".clone_into(&mut create.test_script);
    let mut update = request(
        &collection,
        Some(&items),
        3,
        "Update item",
        HttpMethod::Patch,
        "{{base_url}}/items/{{item_id}}",
    );
    json_body(&mut update, "{\n  \"name\": \"Renamed item\"\n}");
    let delete = request(
        &collection,
        Some(&items),
        4,
        "Delete item",
        HttpMethod::Delete,
        "{{base_url}}/items/{{item_id}}",
    );
    let mut requests = vec![list, get, create, update, delete];
    for req in &mut requests {
        bearer(req);
    }
    TemplateData {
        environments: vec![
            environment(
                "Local",
                &[
                    ("base_url", "http://localhost:3000"),
                    ("token", ""),
                    ("item_id", "1"),
                ],
                true,
            ),
            environment(
                "Staging",
                &[
                    ("base_url", "https://staging.example.com"),
                    ("token", ""),
                    ("item_id", "1"),
                ],
                false,
            ),
        ],
        collections: vec![collection],
        groups: vec![items],
        requests,
    }
}

fn auth_flow() -> TemplateData {
    let collection = Collection::new("Auth API".to_owned());
    let auth = Group::new(collection.id.clone(), true, "Auth".to_owned(), 0);
    let mut register = request(
        &collection,
        Some(&auth),
        0,
        "Register",
        HttpMethod::Post,
        "{{base_url}}/auth/register",
    );
    json_body(
        &mut register,
        "{\n  \"email\": \"{{email}}\",\n  \"password\": \"{{password}}\"\n}",
    );
    let mut login = request(
        &collection,
        Some(&auth),
        1,
        "Login",
        HttpMethod::Post,
        "{{base_url}}/auth/login",
    );
    json_body(
        &mut login,
        "{\n  \"email\": \"{{email}}\",\n  \"password\": \"{{password}}\"\n}",
    );
    "test(\"logged in\", response.status == 200)".clone_into(&mut login.test_script);
    let mut profile = request(
        &collection,
        Some(&auth),
        2,
        "My profile",
        HttpMethod::Get,
        "{{base_url}}/auth/me",
    );
    bearer(&mut profile);
    let mut refresh = request(
        &collection,
        Some(&auth),
        3,
        "Refresh token",
        HttpMethod::Post,
        "{{base_url}}/auth/refresh",
    );
    json_body(
        &mut refresh,
        "{\n  \"refresh_token\": \"{{refresh_token}}\"\n}",
    );
    "test(\"refreshed\", response.status == 200)".clone_into(&mut refresh.test_script);
    let mut logout = request(
        &collection,
        Some(&auth),
        4,
        "Logout",
        HttpMethod::Post,
        "{{base_url}}/auth/logout",
    );
    bearer(&mut logout);
    TemplateData {
        environments: vec![environment(
            "Local",
            &[
                ("base_url", "http://localhost:3000"),
                ("email", "you@example.com"),
                ("password", ""),
                ("token", ""),
                ("refresh_token", ""),
            ],
            true,
        )],
        collections: vec![collection],
        groups: vec![auth],
        requests: vec![register, login, profile, refresh, logout],
    }
}

fn graphql() -> TemplateData {
    let collection = Collection::new("GraphQL API".to_owned());
    let mut query = request(
        &collection,
        None,
        0,
        "Viewer query",
        HttpMethod::Post,
        "{{base_url}}/graphql",
    );
    query.body_type = BodyType::GraphQL;
    "query Viewer {\n  viewer {\n    id\n    name\n  }\n}".clone_into(&mut query.body);
    "{}".clone_into(&mut query.graphql_variables);
    bearer(&mut query);
    let mut mutation = request(
        &collection,
        None,
        1,
        "Update name mutation",
        HttpMethod::Post,
        "{{base_url}}/graphql",
    );
    mutation.body_type = BodyType::GraphQL;
    "mutation UpdateName($name: String!) {\n  updateName(name: $name) {\n    id\n    name\n  }\n}"
        .clone_into(&mut mutation.body);
    "{\n  \"name\": \"New name\"\n}".clone_into(&mut mutation.graphql_variables);
    bearer(&mut mutation);
    TemplateData {
        environments: vec![environment(
            "Local",
            &[("base_url", "http://localhost:4000"), ("token", "")],
            true,
        )],
        collections: vec![collection],
        groups: Vec::new(),
        requests: vec![query, mutation],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_testkit::TempDir;

    #[test]
    fn every_template_builds_and_applies_as_files() {
        for tpl in TEMPLATES {
            let dir = TempDir::new("template-apply");
            let written = apply(dir.path(), "From template", tpl.id).unwrap();
            let files = FileWorkspace::open(dir.path(), "From template").unwrap();
            let data = files.load_all().unwrap();
            let built = build(tpl.id);
            assert_eq!(
                data.collections.len(),
                built.collections.len(),
                "{}",
                tpl.id
            );
            assert_eq!(data.requests.len(), built.requests.len(), "{}", tpl.id);
            assert_eq!(
                data.environments.len(),
                built.environments.len(),
                "{}",
                tpl.id
            );
            if tpl.id == "blank" {
                assert_eq!(written, 0);
            } else {
                assert!(written > 0, "{}", tpl.id);
                assert!(
                    data.requests.iter().all(|r| r.url.contains("{{base_url}}")),
                    "{}: urls use the environment",
                    tpl.id
                );
            }
        }
    }

    #[test]
    fn every_template_also_applies_as_bruno_folders() {
        for tpl in TEMPLATES.iter().filter(|tpl| tpl.id != "blank") {
            let dir = TempDir::new("template-apply-bruno");
            let root = dir.path().join("ws");
            crate::bruno_workspace::create(&root, "Bruno WS").unwrap();
            let (folders, _first_env) = apply_bruno(&root, tpl.id).unwrap();
            let built = build(tpl.id);
            assert_eq!(folders.len(), built.collections.len(), "{}", tpl.id);

            // The manifest lists every seeded collection, and each
            // folder reads back with the template's requests.
            let manifest = crate::bruno_workspace::read_manifest(&root).unwrap();
            assert_eq!(
                manifest.collections.len(),
                built.collections.len(),
                "{}",
                tpl.id
            );
            for (path, _name) in &folders {
                assert!(
                    crate::collection_folder::is_collection_folder(path),
                    "{path:?}"
                );
            }
            let outcome = crate::collection_folder::read(&folders[0].0).unwrap();
            let first_id = &built.collections[0].id;
            let want = built
                .requests
                .iter()
                .filter(|r| &r.collection_id == first_id)
                .count();
            assert_eq!(
                outcome.collections[0].all_requests().len(),
                want,
                "{}",
                tpl.id
            );
            assert_eq!(
                crate::bruno_workspace::global_environments(&root).len(),
                built.environments.len(),
                "{}: template environments are the workspace globals",
                tpl.id
            );
            assert!(
                !root.join("workspace.nyawit.yaml").exists(),
                "{}: no native manifest in a Bruno workspace",
                tpl.id
            );
        }
    }

    #[test]
    fn template_ids_are_fresh_each_build() {
        let a = build("rest-crud");
        let b = build("rest-crud");
        assert_ne!(a.collections[0].id, b.collections[0].id);
        assert_ne!(a.requests[0].id, b.requests[0].id);
        assert_eq!(a.requests.len(), 5);
        assert!(template("auth-flow").is_some());
        assert!(template("nope").is_none());
    }
}
