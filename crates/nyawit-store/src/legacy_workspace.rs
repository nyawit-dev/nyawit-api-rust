//! The former native workspace format, read once for migration.
//!
//! Before the Bruno model, a workspace was a folder of `*.nyawit.yaml`
//! files carrying UUIDs (`workspace.nyawit.yaml`,
//! `collections/<slug>-<id>/…`, `environments/<slug>-<id>.nyawit.yaml`)
//! with credentials stripped into a local `.nyawit/secrets.json`
//! overlay merged back by id. That format is no longer written or used
//! as a source of truth: opening such a workspace migrates it to the
//! Bruno layout (`workspace.yml` + collection folders +
//! `environments/`), with the native files copied to
//! `.nyawit/native-backup-<millis>/` first and then removed, so nothing
//! is lost and the folder afterwards is a plain Bruno workspace.
//!
//! This module is the only reader of the old format left.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use nyawit_core::domain::collection::{Collection, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::Group;
use nyawit_core::domain::request::KeyValue;
use nyawit_core::secrets::{
    is_credential_name, is_secret_value, strip_secrets, strip_source_secrets,
};
use serde::{Deserialize, Serialize};

use crate::bruno_workspace;
use crate::collection_folder;

/// The legacy workspace manifest file name.
pub const MANIFEST_FILE: &str = "workspace.nyawit.yaml";

#[derive(Debug, Clone, Deserialize)]
struct Manifest {
    name: String,
}

#[derive(Debug, Clone, Deserialize)]
struct CollectionFile {
    #[serde(flatten)]
    collection: Collection,
}

#[derive(Debug, Clone, Deserialize)]
struct FolderFile {
    id: String,
    name: String,
    #[serde(default)]
    sort_order: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct RequestFile {
    #[serde(flatten)]
    request: SavedRequest,
}

#[derive(Debug, Clone, Deserialize)]
struct EnvironmentFile {
    id: String,
    name: String,
    #[serde(default)]
    variables: BTreeMap<String, String>,
}

/// Everything a legacy workspace folder holds, loaded from its files
/// with the local secrets overlay merged back.
#[derive(Debug, Default)]
pub struct LegacyWorkspaceData {
    pub name: String,
    pub collections: Vec<Collection>,
    pub groups: Vec<Group>,
    pub requests: Vec<SavedRequest>,
    pub environments: Vec<AppEnvironment>,
}

/// Whether `root` is a legacy native workspace (has its manifest).
pub fn is_legacy_workspace(root: &Path) -> bool {
    root.join(MANIFEST_FILE).is_file()
}

/// Every `*.nyawit.yaml` under `collections/` and `environments/`,
/// workspace-relative, sorted.
fn native_files(root: &Path) -> Vec<PathBuf> {
    fn collect(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, root, out);
            } else if path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().ends_with(".nyawit.yaml"))
                && let Ok(relative) = path.strip_prefix(root)
            {
                out.push(relative.to_path_buf());
            }
        }
    }
    let mut out = Vec::new();
    collect(&root.join("collections"), root, &mut out);
    collect(&root.join("environments"), root, &mut out);
    out.sort();
    out
}

fn parse_file<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    crate::yaml_from_str(&text)
        .map_err(|e| format!("{} isn't valid Nyawit YAML: {e}", path.display()))
}

/// Loads the legacy workspace at `root` from its files, secrets merged
/// back from `.nyawit/secrets.json` exactly as the old store did.
pub fn load(root: &Path) -> Result<LegacyWorkspaceData, String> {
    let manifest: Manifest = parse_file(&root.join(MANIFEST_FILE))?;
    let mut data = LegacyWorkspaceData {
        name: manifest.name,
        ..Default::default()
    };
    let mut folder_dirs: HashMap<PathBuf, String> = HashMap::new();
    let mut collection_dirs: HashMap<PathBuf, String> = HashMap::new();
    let mut group_paths: HashMap<String, PathBuf> = HashMap::new();
    for relative in native_files(root) {
        let full = root.join(&relative);
        let file_name = relative
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if relative.starts_with("environments") {
            let file: EnvironmentFile = parse_file(&full)?;
            data.environments.push(AppEnvironment {
                id: file.id,
                name: file.name,
                variables: file.variables.into_iter().collect(),
                is_active: false,
                var_meta: Default::default(),
                extends: None,
            });
        } else if file_name == "collection.nyawit.yaml" {
            let file: CollectionFile = parse_file(&full)?;
            if let Some(dir) = relative.parent() {
                collection_dirs.insert(dir.to_path_buf(), file.collection.id.clone());
            }
            data.collections.push(file.collection);
        } else if file_name == "folder.nyawit.yaml" {
            let file: FolderFile = parse_file(&full)?;
            if let Some(dir) = relative.parent() {
                folder_dirs.insert(dir.to_path_buf(), file.id.clone());
            }
            group_paths.insert(file.id.clone(), relative.clone());
            data.groups.push(Group {
                id: file.id,
                parent_id: String::new(),
                parent_is_collection: false,
                name: file.name,
                display_name: String::new(),
                sort_order: file.sort_order,
                docs: String::new(),
                description: String::new(),
                tags: Vec::new(),
                defaults: Default::default(),
            });
        } else {
            let file: RequestFile = parse_file(&full)?;
            data.requests.push(file.request);
        }
    }
    for group in &mut data.groups {
        let Some(path) = group_paths.get(&group.id) else {
            continue;
        };
        let Some(dir) = path.parent().and_then(Path::parent) else {
            continue;
        };
        if let Some(parent) = folder_dirs.get(dir) {
            group.parent_id = parent.clone();
            group.parent_is_collection = false;
        } else if let Some(collection) = collection_dirs.get(dir) {
            group.parent_id = collection.clone();
            group.parent_is_collection = true;
        }
    }
    data.collections.sort_by_key(|c| c.created_at);
    data.groups.sort_by_key(|g| g.sort_order);
    data.requests.sort_by_key(|r| r.sort_order);
    data.environments.sort_by(|a, b| a.name.cmp(&b.name));
    merge_secrets(&mut data, &read_secrets(root));
    Ok(data)
}

/// What a migration did, for the status line and the log.
#[derive(Debug, Clone)]
pub struct Migration {
    /// Where the native files were copied before removal.
    pub backup: PathBuf,
    pub collections: usize,
    pub environments: usize,
    /// The Bruno layout already existed (a half-finished conversion
    /// from an earlier build), so it was kept as the truth and only the
    /// native files were backed up and removed.
    pub kept_existing_bruno: bool,
}

/// Migrates the legacy native workspace at `root` to the Bruno layout.
/// `Ok(None)` when `root` is not a legacy workspace. The native files
/// are copied to `.nyawit/native-backup-<millis>/` before anything is
/// written or removed; a failure before the backup completes changes
/// nothing, and a failure after it leaves the backup in place.
pub fn migrate(root: &Path) -> Result<Option<Migration>, String> {
    if !is_legacy_workspace(root) {
        return Ok(None);
    }
    let data = load(root)?;
    let backup = back_up(root)?;
    let kept_existing_bruno = bruno_workspace::is_workspace(root);
    if !kept_existing_bruno {
        write_bruno_layout(root, &data)?;
    }
    remove_native_files(root);
    Ok(Some(Migration {
        backup,
        collections: data.collections.len(),
        environments: data.environments.len(),
        kept_existing_bruno,
    }))
}

fn back_up(root: &Path) -> Result<PathBuf, String> {
    let backup = root
        .join(".nyawit")
        .join(format!("native-backup-{}", nyawit_core::time::now_millis()));
    let mut files = vec![PathBuf::from(MANIFEST_FILE)];
    files.extend(native_files(root));
    let secrets = PathBuf::from(".nyawit/secrets.json");
    if root.join(&secrets).is_file() {
        files.push(secrets);
    }
    for relative in files {
        let target = backup.join(&relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("couldn't create {}: {e}", parent.display()))?;
        }
        fs::copy(root.join(&relative), &target).map_err(|e| {
            format!(
                "couldn't back up {} to {}: {e}",
                relative.display(),
                target.display()
            )
        })?;
    }
    Ok(backup)
}

/// Writes `data` as a Bruno workspace in `root`: one collection folder
/// per collection under `collections/`, the environments as workspace
/// globals under `environments/`, and the `workspace.yml` manifest
/// last, so its presence means the layout is complete.
fn write_bruno_layout(root: &Path, data: &LegacyWorkspaceData) -> Result<(), String> {
    let mut listed = Vec::new();
    for collection in &data.collections {
        let slug = nyawit_formats::import::bruno::slug(&collection.name);
        let mut folder = root.join("collections").join(&slug);
        let mut suffix = 2;
        while folder.exists() && !collection_folder::is_collection_folder(&folder) {
            folder = root.join("collections").join(format!("{slug}-{suffix}"));
            suffix += 1;
        }
        collection_folder::create(&folder, &collection.name).map_err(|e| e.to_string())?;
        let groups = groups_of(&data.groups, &collection.id);
        let requests: Vec<SavedRequest> = data
            .requests
            .iter()
            .filter(|request| request.collection_id == collection.id)
            .cloned()
            .collect();
        collection_folder::write(
            &folder,
            collection,
            &groups,
            &requests,
            Some(&[]),
            nyawit_formats::import::ExportOptions {
                include_secrets: true,
            },
        )
        .map_err(|e| e.to_string())?;
        listed.push(bruno_workspace::WorkspaceCollectionRef {
            name: collection.name.clone(),
            path: folder,
            remote: None,
        });
    }
    bruno_workspace::write_global_environments(root, &data.environments)
        .map_err(|e| e.to_string())?;
    let name = if data.name.trim().is_empty() || data.name == "Workspace" {
        root.file_name().map_or_else(
            || "Workspace".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        )
    } else {
        data.name.clone()
    };
    bruno_workspace::write_manifest(
        root,
        &bruno_workspace::WorkspaceManifest {
            name,
            collections: listed,
            extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
            info_extra: serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default()),
        },
    )
    .map_err(|e| e.to_string())
}

fn groups_of(groups: &[Group], collection_id: &str) -> Vec<Group> {
    let mut owned: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut changed = true;
    while changed {
        changed = false;
        for group in groups {
            if owned.contains(&group.id) {
                continue;
            }
            let direct = group.parent_is_collection && group.parent_id == collection_id;
            let nested = !group.parent_is_collection && owned.contains(&group.parent_id);
            if direct || nested {
                owned.insert(group.id.clone());
                changed = true;
            }
        }
    }
    groups
        .iter()
        .filter(|group| owned.contains(&group.id))
        .cloned()
        .collect()
}

/// Removes the native files after a successful migration, pruning
/// directories they emptied. The backup under `.nyawit/` stays.
fn remove_native_files(root: &Path) {
    for relative in native_files(root) {
        let _ = fs::remove_file(root.join(&relative));
    }
    let _ = fs::remove_file(root.join(MANIFEST_FILE));
    let _ = fs::remove_file(root.join(".nyawit/index.json"));
    prune_empty_dirs(&root.join("collections"));
    prune_empty_dirs(&root.join("environments"));
}

fn prune_empty_dirs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.file_name().is_some_and(|n| n != ".git") {
            prune_empty_dirs(&path);
            let _ = fs::remove_dir(&path);
        }
    }
}

// ── Secrets overlay (the old store's merge, kept for migration) ──────

#[derive(Debug, Default, Serialize, Deserialize)]
struct Secrets {
    collections: Vec<Collection>,
    requests: Vec<SavedRequest>,
    environments: Vec<AppEnvironment>,
}

fn read_secrets(root: &Path) -> Secrets {
    fs::read_to_string(root.join(".nyawit/secrets.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn merge_secrets(data: &mut LegacyWorkspaceData, secrets: &Secrets) {
    for request in &mut data.requests {
        if let Some(local) = secrets.requests.iter().find(|r| r.id == request.id) {
            keep_request_secrets(request, local);
        }
    }
    for collection in &mut data.collections {
        if let Some(local) = secrets.collections.iter().find(|c| c.id == collection.id) {
            keep_source_secrets(collection, local);
            keep_credential_vars(collection.variables.iter_mut(), |k| local.variables.get(k));
        }
    }
    for env in &mut data.environments {
        if let Some(local) = secrets.environments.iter().find(|e| e.id == env.id) {
            keep_credential_vars(env.variables.iter_mut(), |k| local.variables.get(k));
        }
    }
}

fn keep_credential_vars<'a>(
    theirs: impl Iterator<Item = (&'a String, &'a mut String)>,
    mine: impl Fn(&str) -> Option<&'a String>,
) {
    for (key, value) in theirs {
        if value.is_empty()
            && is_credential_name(key)
            && let Some(local) = mine(key)
            && is_secret_value(local)
        {
            value.clone_from(local);
        }
    }
}

fn keep_request_secrets(theirs: &mut SavedRequest, mine: &SavedRequest) {
    let mut stripped = mine.clone();
    strip_secrets(&mut stripped);
    keep(&mut theirs.bearer_token, &mine.bearer_token);
    keep(&mut theirs.basic_pass, &mine.basic_pass);
    keep(&mut theirs.api_key_value, &mine.api_key_value);
    keep(&mut theirs.jwt_secret, &mine.jwt_secret);
    keep(&mut theirs.cookie_string, &mine.cookie_string);
    keep(&mut theirs.oauth_client_secret, &mine.oauth_client_secret);
    keep(&mut theirs.oauth_access_token, &mine.oauth_access_token);
    keep(&mut theirs.oauth_refresh_token, &mine.oauth_refresh_token);
    if theirs.oauth_expires_at.is_none() {
        theirs.oauth_expires_at = mine.oauth_expires_at;
    }
    keep_rows(&mut theirs.headers, &mine.headers, &stripped.headers);
    keep_rows(&mut theirs.cookies, &mine.cookies, &stripped.cookies);
    keep_rows(&mut theirs.params, &mine.params, &stripped.params);
    if theirs.url == stripped.url {
        mine.url.clone_into(&mut theirs.url);
    }
}

fn keep_source_secrets(theirs: &mut Collection, mine: &Collection) {
    let (Some(file_source), Some(local_source)) = (theirs.source.as_mut(), mine.source.as_ref())
    else {
        return;
    };
    let mut stripped = local_source.clone();
    strip_source_secrets(&mut stripped);
    keep_rows(
        &mut file_source.headers,
        &local_source.headers,
        &stripped.headers,
    );
}

fn keep(theirs: &mut String, mine: &str) {
    let reference_in_file =
        !theirs.trim().is_empty() && !is_secret_value(theirs) && !is_secret_value(mine);
    if !mine.is_empty() && !reference_in_file {
        mine.clone_into(theirs);
    }
}

fn keep_rows(theirs: &mut [KeyValue], mine: &[KeyValue], stripped: &[KeyValue]) {
    for row in theirs {
        let local = mine.iter().zip(stripped).find(|(m, _)| m.id == row.id);
        if let Some((mine, stripped)) = local
            && stripped.value != mine.value
        {
            keep(&mut row.value, &mine.value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_testkit::TempDir;

    /// A legacy workspace as the old format wrote it: UUIDs in files,
    /// secrets stripped, overlay holding the real token.
    fn legacy_workspace(root: &Path) {
        let collection_dir = root.join("collections/payments-api-col1");
        let folder_dir = collection_dir.join("invoices-grp1");
        fs::create_dir_all(&folder_dir).unwrap();
        fs::create_dir_all(root.join("environments")).unwrap();
        fs::create_dir_all(root.join(".nyawit")).unwrap();
        fs::write(
            root.join(MANIFEST_FILE),
            "nyawit: 1\nkind: workspace\nname: Team\n",
        )
        .unwrap();
        fs::write(
            collection_dir.join("collection.nyawit.yaml"),
            "nyawit: 1\nkind: collection\nid: col-1\nname: Payments API\ncreated_at: 7\nvariables:\n  host: https://api.example\n",
        )
        .unwrap();
        fs::write(
            folder_dir.join("folder.nyawit.yaml"),
            "nyawit: 1\nkind: folder\nid: grp-1\nname: Invoices\nsort_order: 1\n",
        )
        .unwrap();
        fs::write(
            folder_dir.join("create-invoice.nyawit.yaml"),
            "nyawit: 1\nkind: request\nid: req-1\ncollection_id: col-1\ngroup_id: grp-1\nsort_order: 2\nname: Create invoice\nmethod: Post\nurl: https://api.example/invoices\nheaders: []\nparams: []\nbody: '{}'\nbody_type: Json\nauth_type: Bearer\nbearer_token: ''\nbasic_user: ''\nbasic_pass: ''\napi_key_name: ''\napi_key_value: ''\napi_key_location: Header\nform_data_fields: []\ncookie_string: ''\ncookies: []\npre_request_script: ''\ntest_script: ''\n",
        )
        .unwrap();
        fs::write(
            root.join("environments/staging-env1.nyawit.yaml"),
            "nyawit: 1\nkind: environment\nid: env-1\nname: Staging\nvariables:\n  base_url: https://staging.example\n  api_token: ''\n",
        )
        .unwrap();
        fs::write(
            root.join("environments/global-global.nyawit.yaml"),
            "nyawit: 1\nkind: environment\nid: global\nname: Global\nvariables:\n  region: id\n",
        )
        .unwrap();
        // The secrets overlay, as write_secrets serialized it.
        let mut request = SavedRequest::new_in("col-1".into(), "Create invoice".into());
        request.id = "req-1".into();
        request.bearer_token = "sekret-token".into();
        let secrets = Secrets {
            collections: Vec::new(),
            requests: vec![request],
            environments: vec![AppEnvironment {
                id: "env-1".into(),
                name: "Staging".into(),
                variables: [("api_token".into(), "sekret-env".into())]
                    .into_iter()
                    .collect(),
                is_active: false,
                var_meta: Default::default(),
                extends: None,
            }],
        };
        fs::write(
            root.join(".nyawit/secrets.json"),
            serde_json::to_string(&secrets).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn a_legacy_workspace_migrates_to_bruno_with_a_backup() {
        let dir = TempDir::new("legacy-migration");
        let root = dir.path();
        legacy_workspace(root);
        assert!(is_legacy_workspace(root));

        let migration = migrate(root).unwrap().expect("migrates");
        assert_eq!(migration.collections, 1);
        assert!(!migration.kept_existing_bruno);
        assert!(migration.backup.join(MANIFEST_FILE).is_file());
        assert!(
            migration
                .backup
                .join("collections/payments-api-col1/invoices-grp1/create-invoice.nyawit.yaml")
                .is_file(),
            "native files backed up"
        );

        // The folder is a Bruno workspace now, native files gone.
        assert!(!is_legacy_workspace(root));
        assert!(bruno_workspace::is_workspace(root));
        assert!(!root.join("collections/payments-api-col1").exists());
        let manifest = bruno_workspace::read_manifest(root).unwrap();
        assert_eq!(manifest.name, "Team");
        assert_eq!(manifest.collections.len(), 1);
        let folder = &manifest.collections[0].path;
        assert!(folder.join("opencollection.yml").is_file());
        let request_yaml = fs::read_to_string(folder.join("Invoices/create-invoice.yml")).unwrap();
        assert!(!request_yaml.contains("req-1"), "no UUID: {request_yaml}");
        assert!(
            request_yaml.contains("sekret-token"),
            "the secret overlay value migrated into the file: {request_yaml}"
        );

        // It reads back through the Bruno model, identity from path.
        let outcome = collection_folder::read(folder).unwrap();
        let imported = &outcome.collections[0];
        assert_eq!(imported.collection.name, "Payments API");
        assert_eq!(
            imported.collection.variables["host"], "https://api.example",
            "collection variables survive"
        );
        assert_eq!(imported.all_requests()[0].name, "Create invoice");
        assert_eq!(imported.all_requests()[0].bearer_token, "sekret-token");

        let globals = bruno_workspace::global_environments(root);
        let staging = globals.iter().find(|e| e.name == "Staging").unwrap();
        assert_eq!(staging.variables["base_url"], "https://staging.example");
        let global = globals
            .iter()
            .find(|e| e.id == nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID)
            .expect("global scope recognized");
        assert_eq!(global.variables["region"], "id");

        // Migrating again is a no-op.
        assert!(migrate(root).unwrap().is_none());
    }

    #[test]
    fn a_half_converted_workspace_keeps_bruno_and_drops_native() {
        let dir = TempDir::new("legacy-half-converted");
        let root = dir.path();
        legacy_workspace(root);
        // The earlier conversion already wrote the Bruno layout.
        bruno_workspace::create(root, "Team").unwrap_err();
        fs::write(
            root.join("workspace.yml"),
            "opencollection: 1.0.0\ninfo:\n  name: Team\n  type: workspace\ncollections: []\n",
        )
        .unwrap();
        let migration = migrate(root).unwrap().expect("migrates");
        assert!(migration.kept_existing_bruno);
        assert!(!is_legacy_workspace(root));
        assert!(migration.backup.join(MANIFEST_FILE).is_file());
    }
}
