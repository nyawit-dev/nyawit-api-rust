//! Bruno workspaces: a folder holding several collections under one
//! `workspace.yml` manifest, exactly as Bruno arranges them.
//!
//! ```text
//! my-workspace/
//!   workspace.yml            {opencollection: 1.0.0, info: {name, type: workspace},
//!   │                          collections: [{name, path, remote?}, …]}
//!   environments/            global environments, shared by every collection
//!     development.yml
//!   collections/
//!     auth-service/          a collection folder (see `collection_folder`)
//!       opencollection.yml
//!       environments/
//!       users/
//! ```
//!
//! The manifest lives in the folder, so a cloned workspace carries its
//! own collection list — paths are relative to the workspace root (an
//! absolute path is taken as-is, as Bruno writes for collections opened
//! from elsewhere). A collection entry's `remote` is the separate Git
//! repository Bruno's "Connect to Git" records there; the collection's
//! folder then carries its own `.git` and is excluded from the
//! workspace's. A collection folder also opens on its own, with no
//! workspace around it — that is [`crate::collection_folder`]'s job.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use nyawit_core::domain::environment::AppEnvironment;
use nyawit_formats::import::bruno;
use serde_json::{Value, json};

use crate::collection_folder::stable_id;

/// The workspace manifest file name at a workspace folder's root.
pub const WORKSPACE_YML: &str = "workspace.yml";

/// One collection a workspace manifest lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceCollectionRef {
    pub name: String,
    /// The collection folder, resolved against the workspace root.
    pub path: PathBuf,
    /// The collection's own Git remote, when Bruno linked it separately
    /// ("Connect to Git"); `None` when the workspace's Git tracks it.
    pub remote: Option<String>,
}

/// A parsed `workspace.yml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceManifest {
    pub name: String,
    pub collections: Vec<WorkspaceCollectionRef>,
    /// Top-level keys this build does not model (API specifications,
    /// future Bruno fields), carried through verbatim so rewriting the
    /// manifest for a remote change never drops them.
    pub extra: serde_yaml_bw::Value,
    /// Unknown keys inside `info`, likewise preserved.
    pub info_extra: serde_yaml_bw::Value,
}

fn empty_mapping() -> serde_yaml_bw::Value {
    serde_yaml_bw::Value::Mapping(serde_yaml_bw::Mapping::default())
}

#[derive(Debug, thiserror::Error)]
pub enum BrunoWorkspaceError {
    #[error("Couldn't {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        source: std::io::Error,
    },
    #[error("{0} isn't a Bruno workspace: it has no {WORKSPACE_YML} at its root")]
    NotWorkspace(PathBuf),
    #[error("{0} already holds files but isn't a Bruno workspace; refusing to turn it into one")]
    ForeignFolder(PathBuf),
    #[error("{path} couldn't be used as a workspace: {why}")]
    Unreadable { path: String, why: String },
}

impl BrunoWorkspaceError {
    fn io(action: &'static str, path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            action,
            path: path.display().to_string(),
            source,
        }
    }
}

type Result<T> = std::result::Result<T, BrunoWorkspaceError>;

/// Resolves a manifest path against the workspace root (absolute stays
/// absolute) and normalizes `.`/`..` away lexically, so a collection
/// recorded as `../elsewhere/legacy` resolves to the clean folder path
/// every other part of the app compares against.
fn resolve(root: &Path, raw: &str) -> PathBuf {
    let candidate = PathBuf::from(raw);
    let joined = if candidate.is_absolute() {
        candidate
    } else {
        root.join(candidate)
    };
    normalize(&joined)
}

fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|map| map.get(key))
}

fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

/// Whether `root` is a Bruno workspace: a `workspace.yml` whose `info`
/// says `type: workspace`. Anything else (including a Nyawit-native
/// `workspace.nyawit.yaml`) is not.
pub fn is_workspace(root: &Path) -> bool {
    let Ok(text) = fs::read_to_string(root.join(WORKSPACE_YML)) else {
        return false;
    };
    let Ok(value) = crate::yaml_from_str::<Value>(&text) else {
        return false;
    };
    text_of(field(field(&value, "info").unwrap_or(&Value::Null), "type")) == "workspace"
}

/// Reads the workspace manifest at `root`, resolving every collection
/// path against it. Entries without a path are skipped.
pub fn read_manifest(root: &Path) -> Result<WorkspaceManifest> {
    let path = root.join(WORKSPACE_YML);
    let text = fs::read_to_string(&path).map_err(|e| BrunoWorkspaceError::io("read", &path, e))?;
    let value: Value =
        crate::yaml_from_str(&text).map_err(|why| BrunoWorkspaceError::Unreadable {
            path: path.display().to_string(),
            why,
        })?;
    if !is_workspace(root) {
        return Err(BrunoWorkspaceError::NotWorkspace(root.to_path_buf()));
    }
    let info = field(&value, "info").cloned().unwrap_or(Value::Null);
    let name = text_of(field(&info, "name"));
    let name = if name.trim().is_empty() {
        root.file_name().map_or_else(
            || "Workspace".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        )
    } else {
        name
    };
    let mut collections = Vec::new();
    if let Some(Value::Array(entries)) = field(&value, "collections") {
        for entry in entries {
            let raw_path = text_of(field(entry, "path"));
            if raw_path.trim().is_empty() {
                continue;
            }
            let resolved = resolve(root, &raw_path);
            let remote = text_of(field(entry, "remote"));
            collections.push(WorkspaceCollectionRef {
                name: text_of(field(entry, "name")),
                path: resolved,
                remote: (!remote.trim().is_empty()).then_some(remote),
            });
        }
    }
    // Unknown keys survive the round trip: a manifest Bruno grows new
    // fields in must not lose them the first time Nyawit rewrites it
    // (e.g. to record a collection's remote).
    let yaml_value: serde_yaml_bw::Value = serde_yaml_bw::from_str(&text).unwrap_or_default();
    let extras_of = |value: &serde_yaml_bw::Value, known: &[&str]| {
        let mut extra = serde_yaml_bw::Mapping::new();
        if let serde_yaml_bw::Value::Mapping(map) = value {
            for (key, item) in map {
                if let Some(key_text) = key.as_str()
                    && !known.contains(&key_text)
                {
                    extra.insert(key.clone(), item.clone());
                }
            }
        }
        serde_yaml_bw::Value::Mapping(extra)
    };
    let extra = extras_of(&yaml_value, &["opencollection", "info", "collections"]);
    let info_extra = match yaml_value.get("info") {
        Some(info) => extras_of(info, &["name", "type"]),
        None => empty_mapping(),
    };
    Ok(WorkspaceManifest {
        name,
        collections,
        extra,
        info_extra,
    })
}

/// Writes the manifest at `root` in Bruno's shape. Entries keep the
/// order and relative paths they were read with; a `remote` appears
/// only when the collection has a separate repository.
pub fn write_manifest(root: &Path, manifest: &WorkspaceManifest) -> Result<()> {
    // A manifest that exists but does not parse as a workspace is
    // never regenerated over: it may be a hand-edited or newer
    // Bruno file, and overwriting it would erase its collections.
    let manifest_path = root.join(WORKSPACE_YML);
    if manifest_path.is_file() && !is_workspace(root) {
        return Err(BrunoWorkspaceError::Unreadable {
            path: manifest_path.display().to_string(),
            why: "workspace.yml exists but does not parse as a Bruno workspace; refusing to overwrite it"
                .to_owned(),
        });
    }
    let collections: Vec<Value> = manifest
        .collections
        .iter()
        .map(|reference| {
            // Paths under the workspace go in relative, as Bruno writes
            // them — a cloned workspace resolves them on any machine.
            let written = reference
                .path
                .strip_prefix(root)
                .map_or_else(|_| reference.path.clone(), Path::to_path_buf);
            let mut entry = json!({
                "name": reference.name,
                "path": written.to_string_lossy().replace('\\', "/"),
            });
            if let Some(remote) = &reference.remote {
                entry["remote"] = json!(remote);
            }
            entry
        })
        .collect();
    // Bruno writes the manifest in a fixed key order —
    // opencollection, info, collections, specs, docs — and preserved
    // unknown keys keep their values without disturbing that order:
    // specs/docs take their Bruno slots, anything else follows.
    let extra_value = |key: &str| -> Option<Value> {
        if let serde_yaml_bw::Value::Mapping(extra) = &manifest.extra {
            for (candidate, value) in extra {
                if candidate.as_str() == Some(key) {
                    return Some(serde_json::to_value(value).unwrap_or(Value::Null));
                }
            }
        }
        None
    };
    let mut info = serde_json::Map::new();
    info.insert("name".to_owned(), json!(manifest.name));
    info.insert("type".to_owned(), json!("workspace"));
    if let serde_yaml_bw::Value::Mapping(extra) = &manifest.info_extra {
        for (key, value) in extra {
            if let Some(key) = key.as_str() {
                info.insert(
                    key.to_owned(),
                    serde_json::to_value(value).unwrap_or(Value::Null),
                );
            }
        }
    }
    let mut root_map = serde_json::Map::new();
    root_map.insert("opencollection".to_owned(), json!("1.0.0"));
    root_map.insert("info".to_owned(), Value::Object(info));
    root_map.insert("collections".to_owned(), Value::Array(collections));
    // Bruno's workspace manifest always carries these two keys.
    root_map.insert(
        "specs".to_owned(),
        extra_value("specs").unwrap_or(Value::Null),
    );
    root_map.insert(
        "docs".to_owned(),
        extra_value("docs").unwrap_or_else(|| json!("")),
    );
    if let serde_yaml_bw::Value::Mapping(extra) = &manifest.extra {
        for (key, value) in extra {
            if let Some(key) = key.as_str()
                && key != "specs"
                && key != "docs"
            {
                root_map.insert(
                    key.to_owned(),
                    serde_json::to_value(value).unwrap_or(Value::Null),
                );
            }
        }
    }
    let document = Value::Object(root_map);
    let text = serde_yaml_bw::to_string(&document).expect("plain data always serializes");
    atomic_write(&root.join(WORKSPACE_YML), &text)
}

/// Records (or clears, with `None`) a listed collection's separate Git
/// remote in the manifest — the write behind Bruno's "Connect to Git":
/// the collection then carries its own repository and drops out of the
/// workspace's. `collection_path` resolves exactly as manifest entries
/// do (relative to `root` counts from there).
pub fn set_collection_remote(
    root: &Path,
    collection_path: &Path,
    remote: Option<&str>,
) -> Result<()> {
    if let Some(remote) = remote
        && (remote.trim().to_ascii_lowercase().starts_with("ext::")
            || remote.chars().any(char::is_control))
    {
        return Err(BrunoWorkspaceError::Unreadable {
            path: root.join(WORKSPACE_YML).display().to_string(),
            why: "that remote URL uses a transport that runs a command (ext::); refusing to record it"
                .to_owned(),
        });
    }
    let resolved = resolve(root, &collection_path.to_string_lossy());
    let resolved_canonical = crate::collection_folder::canonical_root(&resolved);
    let mut manifest = read_manifest(root)?;
    let Some(entry) = manifest.collections.iter_mut().find(|reference| {
        reference.path == resolved
            || crate::collection_folder::canonical_root(&reference.path) == resolved_canonical
    }) else {
        return Err(BrunoWorkspaceError::Unreadable {
            path: root.join(WORKSPACE_YML).display().to_string(),
            why: format!(
                "collection {} is not listed in the workspace manifest",
                resolved.display()
            ),
        });
    };
    entry.remote = remote
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned);
    write_manifest(root, &manifest)
}

/// Removes `collection_path` from the manifest at `root`, rewriting
/// `workspace.yml` without it. Returns whether an entry was removed.
/// A folder that is no longer listed is never read back as a workspace
/// collection, so deleting a collection in the app stays deleted
/// across restarts; the folder's files are the caller's to remove.
pub fn remove_collection(root: &Path, collection_path: &Path) -> Result<bool> {
    if !is_workspace(root) {
        return Ok(false);
    }
    let resolved = resolve(root, &collection_path.to_string_lossy());
    let resolved_canon = fs::canonicalize(&resolved).ok();
    let mut manifest = read_manifest(root)?;
    let before = manifest.collections.len();
    manifest.collections.retain(|reference| {
        if reference.path == resolved {
            return false;
        }
        if let (Some(target), Ok(other)) = (&resolved_canon, fs::canonicalize(&reference.path)) {
            return target != &other;
        }
        true
    });
    if manifest.collections.len() == before {
        return Ok(false);
    }
    write_manifest(root, &manifest)?;
    Ok(true)
}

/// Creates a new Bruno workspace at `root` (with parents), unless one is
/// already there. A non-empty folder without a manifest is refused.
pub fn create(root: &Path, name: &str) -> Result<()> {
    if is_workspace(root) {
        return Ok(());
    }
    if root.is_dir()
        && fs::read_dir(root)
            .map_err(|e| BrunoWorkspaceError::io("read", root, e))?
            .next()
            .is_some()
    {
        return Err(BrunoWorkspaceError::ForeignFolder(root.to_path_buf()));
    }
    fs::create_dir_all(root.join("collections"))
        .map_err(|e| BrunoWorkspaceError::io("create", &root.join("collections"), e))?;
    fs::create_dir_all(root.join("environments"))
        .map_err(|e| BrunoWorkspaceError::io("create", &root.join("environments"), e))?;
    if !root.join(".gitignore").exists() {
        atomic_write(
            &root.join(".gitignore"),
            "# Secrets\n.env*\n\n# Local app state (session, history, secret values)\nstate/\n.nyawit/\n\n# Dependencies\nnode_modules\n\n# OS files\n.DS_Store\nThumbs.db",
        )?;
    }
    write_manifest(
        root,
        &WorkspaceManifest {
            name: name.to_owned(),
            collections: Vec::new(),
            extra: empty_mapping(),
            info_extra: empty_mapping(),
        },
    )
}

/// Where a Bruno workspace's app state lives: under the data
/// directory, keyed by the workspace folder's stable hash — so the
/// workspace folder itself carries no `.nyawit/` at all.
pub fn state_dir_for(data_dir: &Path, workspace: &Path) -> PathBuf {
    let key = stable_id(&format!(
        "workspace:{}",
        crate::collection_folder::canonical_root(workspace)
            .to_string_lossy()
            .replace('\\', "/")
    ));
    data_dir.join("state").join(key)
}

fn root_seed(root: &Path) -> String {
    crate::collection_folder::canonical_root(root)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The legacy `.bru` global environment files under `root`, if any:
/// they are migration-gated exactly like a `.bru` collection, and
/// a global-environment save never deletes them silently.
pub fn global_bru_environments(root: &Path) -> Vec<PathBuf> {
    let dir = root.join("environments");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().and_then(|ext| ext.to_str()) == Some("bru")
                && fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_symlink())
        })
        .collect();
    out.sort();
    out
}

/// Renames the manifest entry pointing at collection folder `path`
/// (relative to the workspace, or absolute) to `name`. The folder
/// itself keeps its name, as in Bruno: identity is the path.
pub fn rename_collection_entry(root: &Path, path: &Path, name: &str) -> Result<()> {
    if !is_workspace(root) {
        return Ok(());
    }
    let mut manifest = read_manifest(root)?;
    let mut changed = false;
    for entry in &mut manifest.collections {
        let entry_path = if entry.path.is_absolute() {
            entry.path.clone()
        } else {
            root.join(&entry.path)
        };
        if (entry_path == path
            || crate::collection_folder::canonical_root(&entry_path)
                == crate::collection_folder::canonical_root(path))
            && entry.name != name
        {
            name.clone_into(&mut entry.name);
            changed = true;
        }
    }
    if changed {
        write_manifest(root, &manifest)?;
    }
    Ok(())
}

/// The workspace's global environments: every environment document under
/// `<root>/environments/`, with the stable ids the folder rekeying uses
/// for collection environments, so a global env keeps its id across
/// reads and saves write it back to this same folder.
pub fn global_environments(root: &Path) -> Vec<AppEnvironment> {
    let dir = root.join("environments");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml" | "bru")
            ) && fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_symlink())
        })
        .collect();
    // YAML first: a legacy `.bru` environment beside its migrated YAML
    // twin is the same environment, and the YAML one wins.
    paths.sort_by_key(|path| {
        (
            path.extension().and_then(|ext| ext.to_str()) == Some("bru"),
            path.clone(),
        )
    });
    let seed = root_seed(root);
    let mut environments: Vec<AppEnvironment> = Vec::new();
    for path in paths {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default()
            .to_owned();
        let read: Vec<AppEnvironment> =
            if path.extension().and_then(|ext| ext.to_str()) == Some("bru") {
                vec![nyawit_formats::import::bru::environment_of(&text, &stem)]
            } else {
                match bruno::import_yaml(&text) {
                    Ok(outcome) => outcome.environments,
                    Err(_) => continue,
                }
            };
        for mut env in read {
            if environments.iter().any(|e| e.name == env.name) {
                continue;
            }
            // `environments/global.yml` named "Global" is Nyawit API's
            // global scope, the lowest variable layer; in Bruno it is
            // simply an environment with that name.
            env.id = if stem == "global"
                && env.name == nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_NAME
            {
                nyawit_core::domain::environment::GLOBAL_ENVIRONMENT_ID.to_owned()
            } else {
                stable_id(&format!("environment:{seed}:{}", env.name))
            };
            env.is_active = false;
            environments.push(env);
        }
    }
    environments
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
        "environment".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Whether the file at `path` parses as an environment document:
/// YAML naming itself or listing variables, or a `.bru` file with a
/// `vars` block.
fn is_environment_file(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    if path.extension().and_then(|ext| ext.to_str()) == Some("bru") {
        return nyawit_formats::import::bru::parse_blocks(&text)
            .iter()
            .any(|block| block.name == "vars" || block.name.starts_with("vars:"));
    }
    crate::yaml_from_str::<Value>(&text).is_ok_and(|doc| {
        doc.get("name").is_some_and(serde_json::Value::is_string)
            || doc
                .get("variables")
                .is_some_and(serde_json::Value::is_array)
            || doc
                .get("info")
                .and_then(|info| info.get("type"))
                .and_then(|t| t.as_str())
                == Some("environment")
    })
}

/// Writes the workspace's global environments under
/// `<root>/environments/`, one file per environment; managed files the
/// set no longer contains are removed. Credential-named variables go
/// out as `secret: true` with no value, as Bruno writes them.
#[allow(clippy::too_many_lines)] // one write pass over the environment set
pub fn write_global_environments(root: &Path, environments: &[AppEnvironment]) -> Result<()> {
    let dir = root.join("environments");
    fs::create_dir_all(&dir).map_err(|e| BrunoWorkspaceError::io("create", &dir, e))?;
    // Existing documents by environment name: their own variable
    // keys (for `extends` de-flattening) and unknown fields (which
    // a save preserves) come from disk, not the flattened model.
    let mut existing_docs: std::collections::HashMap<String, Value> =
        std::collections::HashMap::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml")
            ) && let Ok(text) = fs::read_to_string(&path)
                && let Ok(doc) = crate::yaml_from_str::<Value>(&text)
                && let Some(name) = doc.get("name").and_then(|n| n.as_str())
            {
                existing_docs.insert(name.to_owned(), doc);
            }
        }
    }
    let mut written: BTreeSet<String> = BTreeSet::new();
    for env in environments {
        // De-flatten `extends`: a variable the parent holds with
        // the same value is inherited, not the child's own, unless
        // the child's file already declared it.
        let parent = env
            .extends
            .as_ref()
            .and_then(|name| environments.iter().find(|s| &s.name == name));
        let own_keys: BTreeSet<String> = existing_docs
            .get(&env.name)
            .and_then(|doc| doc.get("variables"))
            .and_then(|vars| vars.as_array())
            .map_or_else(BTreeSet::new, |vars| {
                vars.iter()
                    .filter_map(|var| var.get("name").and_then(|n| n.as_str()))
                    .map(str::to_owned)
                    .collect()
            });
        let variables: Vec<Value> = env
            .variables
            .iter()
            .filter(|(name, value)| match parent {
                None => true,
                Some(parent) => {
                    own_keys.contains(*name)
                        || parent
                            .variables
                            .get(*name)
                            .is_none_or(|parent_value| parent_value != *value)
                }
            })
            .map(|(name, value)| {
                let meta = env.var_meta.get(name);
                let is_secret = meta.is_some_and(|m| m.secret)
                    || (nyawit_core::secrets::is_credential_name(name)
                        && nyawit_core::secrets::is_secret_value(value));
                let mut variable = if is_secret {
                    json!({ "name": name, "secret": true })
                } else {
                    json!({ "name": name, "value": value })
                };
                if let Some(meta) = meta {
                    if !meta.enabled {
                        variable["enabled"] = json!(false);
                    }
                    if let Some(kind) = &meta.var_type {
                        variable["type"] = json!(kind);
                    }
                    if let Some(description) = &meta.description {
                        variable["description"] = json!(description);
                    }
                    if meta.secret && !is_secret {
                        variable["secret"] = json!(true);
                    }
                }
                variable
            })
            .collect();
        let mut document = json!({ "name": env.name, "variables": variables });
        if let Some(parent) = &env.extends {
            document["extends"] = json!(parent);
        }
        // Unknown fields of the existing document ride along.
        if let Some(existing) = existing_docs.get(&env.name).and_then(|d| d.as_object()) {
            for (key, value) in existing {
                if !matches!(key.as_str(), "name" | "variables" | "extends")
                    && document.get(key).is_none()
                {
                    document[key] = value.clone();
                }
            }
        }
        let text = serde_yaml_bw::to_string(&document).expect("plain data always serializes");
        // Two names can slug alike ("Dev!" / "Dev?"): the second
        // takes a numbered file instead of overwriting the first.
        // The document carries the real name, so reading back is
        // unaffected by which numbered file an environment sits in.
        let base = slug(&env.name);
        let mut relative = format!("{base}.yml");
        let mut suffix = 2;
        while written.contains(&relative) {
            relative = format!("{base}-{suffix}.yml");
            suffix += 1;
        }
        atomic_write(&dir.join(&relative), &text)?;
        written.insert(relative);
    }
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let stale = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    // A legacy `.bru` environment is never deleted
                    // here: removing it is migration, which is
                    // gated on the user's choice, not a side effect
                    // of saving global environments. Only a YAML
                    // file that parses as an environment is stale:
                    // a broken or foreign file here was never
                    // loaded, so this write must not delete it.
                    matches!(ext, "yml" | "yaml")
                        && path
                            .file_name()
                            .is_none_or(|n| !written.contains(&n.to_string_lossy().into_owned()))
                        && is_environment_file(&path)
                });
            if stale {
                fs::remove_file(&path).map_err(|e| BrunoWorkspaceError::io("remove", &path, e))?;
            }
        }
    }
    Ok(())
}

/// Writes `text` to `path` atomically (unique temp, fsync, rename):
/// the collection folder's writer, shared so every YAML file in a
/// workspace gets the same crash behaviour.
fn atomic_write(path: &Path, text: &str) -> Result<()> {
    crate::collection_folder::atomic_write(path, text).map_err(|e| {
        BrunoWorkspaceError::Unreadable {
            path: path.display().to_string(),
            why: e.to_string(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_testkit::TempDir;

    #[test]
    fn create_writes_a_bruno_workspace_manifest_and_refuses_foreign_folders() {
        let dir = TempDir::new("bruno-workspace-create");
        let root = dir.path().join("my-workspace");
        create(&root, "My Workspace").unwrap();
        assert!(is_workspace(&root));
        assert!(root.join("collections").is_dir());
        assert!(root.join("environments").is_dir());
        let manifest = read_manifest(&root).unwrap();
        assert_eq!(manifest.name, "My Workspace");
        assert!(manifest.collections.is_empty());
        // Creating again over our own workspace is a no-op.
        create(&root, "My Workspace").unwrap();

        let foreign = dir.path().join("foreign");
        fs::create_dir_all(&foreign).unwrap();
        fs::write(foreign.join("notes.txt"), "hi").unwrap();
        assert!(matches!(
            create(&foreign, "Nope"),
            Err(BrunoWorkspaceError::ForeignFolder(_))
        ));
        assert!(!is_workspace(&foreign));
    }

    #[test]
    fn the_manifest_round_trips_collections_and_remotes_with_relative_paths() {
        let dir = TempDir::new("bruno-workspace-manifest");
        let root = dir.path().join("ws");
        create(&root, "WS").unwrap();
        let manifest = WorkspaceManifest {
            name: "WS".to_owned(),
            collections: vec![
                WorkspaceCollectionRef {
                    name: "auth-service".to_owned(),
                    path: root.join("collections/auth-service"),
                    remote: None,
                },
                WorkspaceCollectionRef {
                    name: "payment-service".to_owned(),
                    path: root.join("collections/payment-service"),
                    remote: Some("https://github.com/x/pay.git".to_owned()),
                },
            ],
            extra: empty_mapping(),
            info_extra: empty_mapping(),
        };
        write_manifest(&root, &manifest).unwrap();
        let text = fs::read_to_string(root.join(WORKSPACE_YML)).unwrap();
        assert!(text.contains("type: workspace"), "{text}");
        assert!(text.contains("collections/auth-service"), "{text}");
        assert!(text.contains("https://github.com/x/pay.git"), "{text}");

        let back = read_manifest(&root).unwrap();
        assert_eq!(back.name, manifest.name);
        assert_eq!(back.collections, manifest.collections);
        // Bruno always writes specs/docs; they come back as preserved keys.
        assert!(back.extra.get("specs").is_some());
        assert_eq!(back.extra.get("docs").and_then(|v| v.as_str()), Some(""));
    }

    #[test]
    fn unknown_manifest_fields_survive_a_rewrite() {
        let dir = TempDir::new("bruno-workspace-passthrough");
        let root = dir.path().join("ws");
        fs::create_dir_all(root.join("collections/auth")).unwrap();
        fs::write(
            root.join(WORKSPACE_YML),
            "opencollection: 1.0.0\ninfo:\n  name: \"ws\"\n  type: workspace\n  description: kept\napis:\n  - name: petstore\n    path: specs/petstore.yml\ncollections:\n  - name: \"auth\"\n    path: \"collections/auth\"\n",
        )
        .unwrap();
        let manifest = read_manifest(&root).unwrap();
        set_collection_remote(
            &root,
            &root.join("collections/auth"),
            Some("https://github.com/x/auth.git"),
        )
        .unwrap();
        let text = fs::read_to_string(root.join(WORKSPACE_YML)).unwrap();
        assert!(text.contains("petstore"), "apis survive: {text}");
        assert!(
            text.contains("description: kept"),
            "info extras survive: {text}"
        );
        assert!(text.contains("https://github.com/x/auth.git"), "{text}");
        let _ = manifest;
    }

    #[test]
    fn a_collections_remote_is_recorded_in_the_manifest() {
        let dir = TempDir::new("bruno-workspace-remote");
        let root = dir.path().join("ws");
        create(&root, "WS").unwrap();
        let mut manifest = read_manifest(&root).unwrap();
        manifest.collections.push(WorkspaceCollectionRef {
            name: "auth".to_owned(),
            path: root.join("collections/auth"),
            remote: None,
        });
        write_manifest(&root, &manifest).unwrap();

        set_collection_remote(
            &root,
            Path::new("collections/auth"),
            Some("https://github.com/x/auth.git"),
        )
        .unwrap();
        let back = read_manifest(&root).unwrap();
        assert_eq!(
            back.collections[0].remote.as_deref(),
            Some("https://github.com/x/auth.git")
        );

        set_collection_remote(&root, &root.join("collections/auth"), None).unwrap();
        let back = read_manifest(&root).unwrap();
        assert_eq!(
            back.collections[0].remote, None,
            "cleared back to workspace-tracked"
        );

        assert!(set_collection_remote(&root, Path::new("collections/nope"), Some("x")).is_err());
    }

    #[test]
    fn removing_a_collection_drops_its_manifest_entry() {
        let dir = TempDir::new("bruno-workspace-remove-collection");
        let root = dir.path().join("ws");
        create(&root, "WS").unwrap();
        let mut manifest = read_manifest(&root).unwrap();
        for name in ["satu", "dua"] {
            manifest.collections.push(WorkspaceCollectionRef {
                name: name.to_owned(),
                path: root.join("collections").join(name),
                remote: None,
            });
        }
        write_manifest(&root, &manifest).unwrap();

        // By relative path, as a manifest entry resolves.
        assert!(remove_collection(&root, Path::new("collections/satu")).unwrap());
        let back = read_manifest(&root).unwrap();
        assert_eq!(
            back.collections
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["dua"],
            "only the deleted collection leaves the manifest"
        );
        // Already gone (or never listed): no rewrite, no error.
        assert!(!remove_collection(&root, Path::new("collections/satu")).unwrap());
        assert!(!remove_collection(&root, &root.join("collections/nope")).unwrap());
    }

    /// A workspace laid out exactly as Bruno's own documentation shows
    /// (`workspace.yml` at the root, `collections/<name>/` folders with
    /// an `opencollection.yml` each, a global `environments/`), plus a
    /// collection living outside the workspace by relative path.
    #[test]
    fn reads_a_workspace_laid_out_like_bruno_s() {
        let dir = TempDir::new("bruno-interop-read");
        let root = dir.path().join("my-workspace");
        let auth = root.join("collections/auth-service");
        let outside = dir.path().join("elsewhere/legacy");
        for folder in [&auth, &outside] {
            fs::create_dir_all(folder.join("users")).unwrap();
            fs::create_dir_all(folder.join("environments")).unwrap();
        }
        fs::create_dir_all(root.join("environments")).unwrap();
        fs::write(
            root.join(WORKSPACE_YML),
            "opencollection: 1.0.0\ninfo:\n  name: \"my-workspace\"\n  type: workspace\n\ncollections:\n  - name: \"auth-service\"\n    path: \"collections/auth-service\"\n  - name: \"legacy-proxy\"\n    path: \"../elsewhere/legacy\"\n",
        )
        .unwrap();
        fs::write(
            root.join("environments/development.yml"),
            "name: development\nvariables:\n  - name: baseUrl\n    value: https://dev.example.com\n",
        )
        .unwrap();
        fs::write(
            auth.join("opencollection.yml"),
            "opencollection: 1.0.0\ninfo:\n  name: \"auth-service\"\n  type: collection\n",
        )
        .unwrap();
        fs::write(
            auth.join("users/create-user.yml"),
            "info:\n  name: create-user\n  type: http\n  seq: 1\nhttp:\n  method: POST\n  url: \"{{baseUrl}}/users\"\n  body:\n    type: json\n    data: \"{\\\"name\\\": \\\"ada\\\"}\"\n",
        )
        .unwrap();
        fs::write(
            auth.join("environments/local.yml"),
            "name: local\nvariables:\n  - name: baseUrl\n    value: http://localhost:3000\n",
        )
        .unwrap();
        fs::write(
            outside.join("bruno.json"),
            "{\"version\": \"1\", \"name\": \"legacy-proxy\", \"type\": \"collection\"}",
        )
        .unwrap();
        fs::write(
            outside.join("ping.yml"),
            "info:\n  name: ping\n  type: http\n  seq: 1\nhttp:\n  method: GET\n  url: https://legacy.example/ping\n",
        )
        .unwrap();

        assert!(is_workspace(&root));
        let manifest = read_manifest(&root).unwrap();
        assert_eq!(manifest.name, "my-workspace");
        assert_eq!(manifest.collections.len(), 2);
        assert_eq!(manifest.collections[0].path, auth);
        assert_eq!(
            manifest.collections[1].path, outside,
            "relative paths resolve out of the workspace"
        );

        let globals = global_environments(&root);
        assert_eq!(globals.len(), 1);
        assert_eq!(globals[0].name, "development");
        assert_eq!(globals[0].variables["baseUrl"], "https://dev.example.com");

        let outcome = crate::collection_folder::read(&auth).unwrap();
        assert_eq!(outcome.collections[0].collection.name, "auth-service");
        assert_eq!(outcome.collections[0].all_requests().len(), 1);
        assert_eq!(outcome.collections[0].all_requests()[0].name, "create-user");
        assert_eq!(outcome.environments[0].name, "local");

        let outside_outcome = crate::collection_folder::read(&outside).unwrap();
        assert_eq!(
            outside_outcome.collections[0].all_requests()[0].name,
            "ping"
        );
    }

    /// What Nyawit writes for a Bruno workspace is the shape Bruno
    /// opens: relative collection paths in `workspace.yml`, an
    /// `opencollection.yml` at each collection root, global
    /// environments under the workspace root.
    #[test]
    fn a_workspace_nyawit_writes_has_the_shape_bruno_opens() {
        let dir = TempDir::new("bruno-interop-write");
        let root = dir.path().join("ws");
        create(&root, "WS").unwrap();
        let applied = crate::templates::apply_bruno(&root, "rest-crud").unwrap();
        let folders = &applied.folders;
        assert!(!folders.is_empty());

        let manifest_text = fs::read_to_string(root.join(WORKSPACE_YML)).unwrap();
        assert!(manifest_text.contains("type: workspace"), "{manifest_text}");
        assert!(
            manifest_text.contains("collections/items-api"),
            "collection paths are workspace-relative: {manifest_text}"
        );
        assert!(
            !manifest_text.contains(&root.to_string_lossy().into_owned()),
            "no absolute paths: {manifest_text}"
        );

        for (folder, _name) in folders {
            assert!(
                folder.join("opencollection.yml").is_file(),
                "collection root manifest: {folder:?}"
            );
            assert!(
                !folder.join("environments").exists(),
                "Bruno creates no environments folder"
            );
        }
        assert!(
            root.join("environments/local.yml").is_file(),
            "template envs are workspace globals"
        );
        assert!(crate::bruno_workspace::is_workspace(&root));
    }

    #[test]
    fn state_lives_outside_the_workspace_folder_and_migrates_once() {
        use nyawit_core::store::SessionStore as _;

        let dir = TempDir::new("bruno-workspace-state");
        let workspace = dir.path().join("ws");
        let state = state_dir_for(dir.path(), &workspace);

        // Legacy state from before the split moves over exactly once.
        fs::create_dir_all(workspace.join(".nyawit")).unwrap();
        fs::write(workspace.join(".nyawit/session.json"), "{\"tab\":1}").unwrap();
        crate::data_dir::migrate_local_state(&workspace, &state).unwrap();
        assert_eq!(
            fs::read_to_string(state.join(".nyawit/session.json")).unwrap(),
            "{\"tab\":1}"
        );
        fs::write(state.join(".nyawit/session.json"), "{\"tab\":2}").unwrap();
        crate::data_dir::migrate_local_state(&workspace, &state).unwrap();
        assert_eq!(
            fs::read_to_string(state.join(".nyawit/session.json")).unwrap(),
            "{\"tab\":2}",
            "an existing state home is never overwritten"
        );

        let mut store = crate::FileStore::open_with_state(&workspace, &state).unwrap();
        store
            .save_session(&serde_json::json!({ "tab": 3 }))
            .unwrap();
        let loaded: Option<serde_json::Value> = store.load_session().unwrap();
        assert_eq!(loaded.unwrap()["tab"], 3);
        assert!(
            state.join(".nyawit/session.json").is_file(),
            "the session landed in the state home"
        );
    }

    #[test]
    fn global_environments_read_stable_ids_and_write_back() {
        let dir = TempDir::new("bruno-workspace-envs");
        let root = dir.path().join("ws");
        create(&root, "WS").unwrap();
        fs::write(
            root.join("environments/development.yml"),
            "name: development\nvariables:\n  - name: baseUrl\n    value: https://dev.example\n  - name: apiKey\n    secret: true\n",
        )
        .unwrap();

        let envs = global_environments(&root);
        assert_eq!(envs.len(), 1);
        assert_eq!(envs[0].name, "development");
        assert_eq!(envs[0].variables["baseUrl"], "https://dev.example");
        assert_eq!(
            envs[0].variables["apiKey"], "",
            "a secret carries no value in the file"
        );
        let reread = global_environments(&root);
        assert_eq!(reread[0].id, envs[0].id, "global env ids are stable");

        let mut env = envs[0].clone();
        env.variables
            .insert("apiKey".to_owned(), "plain-secret".to_owned());
        write_global_environments(&root, &[env]).unwrap();
        let text = fs::read_to_string(root.join("environments/development.yml")).unwrap();
        assert!(
            !text.contains("plain-secret"),
            "credential values stay out: {text}"
        );
        assert!(text.contains("secret: true"), "{text}");

        // A file for an environment no longer in the set is removed.
        write_global_environments(&root, &[]).unwrap();
        assert!(!root.join("environments/development.yml").exists());
    }

    /// The workspace-level Bruno contract: a workspace folder exactly
    /// as Bruno 3+ writes it (`workspace.yml` + `collections/` +
    /// `environments/`) opens here directly, is edited and saved, and
    /// stays Bruno's structure — same file names, same manifest keys,
    /// unknown Bruno keys preserved, nothing of Nyawit's inside — so
    /// Bruno opens the result unchanged.
    #[test]
    fn a_bruno_workspace_round_trips_in_brunos_own_structure() {
        let dir = TempDir::new("bruno-workspace-roundtrip");
        let root = dir.path().join("my-workspace");
        let collection = root.join("collections/auth-service");
        fs::create_dir_all(collection.join("users")).unwrap();
        fs::create_dir_all(root.join("environments")).unwrap();
        fs::write(
            root.join("workspace.yml"),
            "opencollection: 1.0.0\ninfo:\n  name: git-tutorial\n  type: workspace\ncollections:\n  - name: auth-service\n    path: collections/auth-service\n    remote: https://github.com/example/auth-service.git\nspecs:\n  - name: auth-api\n    path: apispec/auth-api.yaml\n",
        )
        .unwrap();
        fs::write(
            collection.join("opencollection.yml"),
            "opencollection: 1.0.0\ninfo:\n  name: auth-service\nbundled: false\nextensions: {}\n",
        )
        .unwrap();
        fs::write(
            collection.join("users/get-user.yml"),
            "info:\n  name: Get User\n  type: http\n  seq: 1\nhttp:\n  method: GET\n  url: '{{baseUrl}}/users/1'\n  auth:\n    type: none\n",
        )
        .unwrap();
        fs::write(
            root.join("environments/development.yml"),
            "name: development\nvariables:\n  - name: baseUrl\n    value: https://dev.example\n    enabled: true\n    secret: false\n    type: text\n    description: dev host\n",
        )
        .unwrap();

        // Opens directly: manifest, collection and global env as Bruno
        // left them.
        assert!(is_workspace(&root));
        let manifest = read_manifest(&root).unwrap();
        assert_eq!(manifest.name, "git-tutorial");
        assert_eq!(manifest.collections.len(), 1);
        assert_eq!(manifest.collections[0].path, collection);
        assert_eq!(
            manifest.collections[0].remote.as_deref(),
            Some("https://github.com/example/auth-service.git")
        );
        let read = crate::collection_folder::read(&collection).unwrap();
        assert_eq!(read.collections[0].collection.name, "auth-service");
        assert_eq!(read.collections[0].all_requests().len(), 1);
        let envs = global_environments(&root);
        assert_eq!(envs[0].variables["baseUrl"], "https://dev.example");

        // Edit and save: rename the workspace, add a collection entry,
        // change the global environment.
        let mut manifest = manifest;
        manifest.name = "renamed".to_owned();
        manifest.collections.push(WorkspaceCollectionRef {
            name: "payment-service".to_owned(),
            path: root.join("collections/payment-service"),
            remote: None,
        });
        write_manifest(&root, &manifest).unwrap();
        let mut env = envs[0].clone();
        env.variables
            .insert("baseUrl".to_owned(), "https://staging.example".to_owned());
        write_global_environments(&root, &[env]).unwrap();

        // Still Bruno's structure and keys; the unknown `specs` Bruno
        // wrote survives, and nothing Nyawit-only appeared.
        let text = fs::read_to_string(root.join("workspace.yml")).unwrap();
        let value: serde_yaml_bw::Value = serde_yaml_bw::from_str(&text).unwrap();
        let keys: Vec<&str> = value
            .as_mapping()
            .unwrap()
            .keys()
            .map(|key| key.as_str().unwrap())
            .collect();
        assert_eq!(
            keys,
            ["opencollection", "info", "collections", "specs", "docs"]
        );
        assert!(text.contains("name: renamed"), "{text}");
        assert!(text.contains("path: collections/payment-service"), "{text}");
        assert!(text.contains("apispec/auth-api.yaml"), "{text}");
        assert!(!text.contains("nyawit"), "{text}");
        assert!(
            !root.join(".nyawit").exists(),
            "no local state in the folder"
        );
        let env_text = fs::read_to_string(root.join("environments/development.yml")).unwrap();
        assert!(env_text.contains("https://staging.example"), "{env_text}");
        assert!(env_text.contains("description: dev host"), "{env_text}");

        // And it reads back as the edited workspace.
        let back = read_manifest(&root).unwrap();
        assert_eq!(back.name, "renamed");
        assert_eq!(back.collections.len(), 2);
        assert_eq!(
            global_environments(&root)[0].variables["baseUrl"],
            "https://staging.example"
        );
    }

    #[test]
    fn global_environments_with_colliding_slugs_do_not_overwrite_each_other() {
        let dir = TempDir::new("bruno-workspace-env-slugs");
        let root = dir.path().join("ws");
        create(&root, "WS").unwrap();
        let env = |name: &str, host: &str| AppEnvironment {
            id: name.to_owned(),
            name: name.to_owned(),
            variables: [("baseUrl".to_owned(), host.to_owned())]
                .into_iter()
                .collect(),
            is_active: false,
            var_meta: Default::default(),
            extends: None,
        };
        // Both slug to "dev"; a broken neighbour file rides along.
        fs::write(root.join("environments/broken.yml"), "name: [unclosed\n").unwrap();
        write_global_environments(
            &root,
            &[
                env("Dev!", "https://one.example"),
                env("Dev?", "https://two.example"),
            ],
        )
        .unwrap();
        let back = global_environments(&root);
        assert_eq!(back.len(), 2, "both environments survive: {back:?}");
        let hosts: Vec<&str> = back
            .iter()
            .map(|e| e.variables["baseUrl"].as_str())
            .collect();
        assert!(hosts.contains(&"https://one.example"), "{hosts:?}");
        assert!(hosts.contains(&"https://two.example"), "{hosts:?}");
        assert!(
            root.join("environments/broken.yml").is_file(),
            "a file that never loaded is not deleted by the write"
        );
    }

    #[test]
    fn a_broken_manifest_is_never_overwritten_and_bru_globals_survive_a_save() {
        let dir = TempDir::new("bruno-workspace-broken");
        let root = dir.path().join("ws");
        create(&root, "WS").unwrap();
        let manifest = root.join(WORKSPACE_YML);
        fs::write(&manifest, "collections: [unclosed\n").unwrap();
        let parsed = WorkspaceManifest {
            name: "WS".to_owned(),
            collections: Vec::new(),
            extra: empty_mapping(),
            info_extra: empty_mapping(),
        };
        assert!(write_manifest(&root, &parsed).is_err());
        assert_eq!(
            fs::read_to_string(&manifest).unwrap(),
            "collections: [unclosed\n",
            "the broken manifest is left byte-for-byte"
        );
        // A global .bru environment is listed by the gate and a
        // YAML save never deletes it as a side effect.
        fs::create_dir_all(root.join("environments")).unwrap();
        fs::write(
            root.join("environments/legacy.bru"),
            "vars {\n  baseUrl: https://legacy.example\n}\n",
        )
        .unwrap();
        assert_eq!(
            global_bru_environments(&root),
            [root.join("environments/legacy.bru")]
        );
        write_global_environments(&root, &[]).unwrap();
        assert!(root.join("environments/legacy.bru").is_file());
    }
}
