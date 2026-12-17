//! File-based workspaces: the folder is the source of truth.
//!
//! A workspace is a plain folder of nested YAML files in Nyawit's own
//! versioned format (`*.nyawit.yaml`), meant to be committed to git and
//! shared: one file per request, folder, collection and environment, so
//! diffs and merges stay small. `.nyawit/index.json` (gitignored) is a
//! rebuildable cache of file hashes/mtimes and index entries, so opening or
//! searching a large workspace reads the cache, not every file; if it is
//! missing or stale it is rebuilt from the files alone. History, session
//! and secrets stay in local files under `.nyawit/` (also gitignored, see
//! [`crate::file_store`]): credentials are stripped from every workspace
//! file written, exactly as for shared exports.
//!
//! Layout:
//! ```text
//! workspace.nyawit.yaml                 manifest {nyawit: 1, kind: workspace, name}
//! collections/<slug>-<id>/collection.nyawit.yaml
//! collections/<slug>-<id>/<folder>/folder.nyawit.yaml
//! collections/<slug>-<id>/<folder>/<request>.nyawit.yaml
//! environments/<slug>.nyawit.yaml
//! .gitignore                            local state under .nyawit/
//! .nyawit/index.json                    rebuildable index (never committed)
//! .nyawit/secrets.json                  local credentials (never committed)
//! .nyawit/history.jsonl                 run history (never committed)
//! .nyawit/session.json                  tabs and settings (never committed)
//! ```
//! Every write is atomic (temp file + rename in the same directory).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use nyawit_core::domain::collection::{Collection, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::Group;
use nyawit_core::secrets::{is_credential_name, is_secret_value, strip_secrets};
use serde::{Deserialize, Serialize};

/// Current file-format version, in every file's `nyawit:` field.
pub const FORMAT_VERSION: u32 = 1;
/// The workspace manifest file name.
pub const MANIFEST_FILE: &str = "workspace.nyawit.yaml";
const INDEX_DIR: &str = ".nyawit";
const INDEX_FILE: &str = "index.json";
const GITIGNORE: &str = "# Nyawit API local state — never commit\n.nyawit/\nnyawit.lock\nnyawit.log\nworkspaces.yml\nworkspaces.json\n";

/// The on-disk index cache: one record per managed file, with the stamp
/// (`mtime`, `size`) that decided it was unchanged and the content hash
/// `sync_from` compares new content against.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct IndexedFile {
    entry: IndexEntry,
    mtime: i64,
    size: i64,
    hash: String,
}

/// The cache file's envelope; a version mismatch rebuilds it from the
/// workspace files, like a missing or unreadable one.
#[derive(Debug, Serialize, Deserialize)]
struct CachedIndex {
    version: u32,
    files: Vec<IndexedFile>,
}

#[derive(Debug, thiserror::Error)]
pub enum FileWorkspaceError {
    #[error("Couldn't {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} isn't valid Nyawit YAML: {why}")]
    Parse { path: String, why: String },
    #[error("The workspace index couldn't be used: {0}")]
    Index(String),
}

impl FileWorkspaceError {
    fn io(action: &'static str, path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            action,
            path: path.display().to_string(),
            source,
        }
    }
    fn parse(path: &Path, why: impl std::fmt::Display) -> Self {
        Self::Parse {
            path: path.display().to_string(),
            why: why.to_string(),
        }
    }
}

type Result<T> = std::result::Result<T, FileWorkspaceError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Manifest {
    nyawit: u32,
    kind: String,
    name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CollectionFile {
    nyawit: u32,
    kind: String,
    #[serde(flatten)]
    collection: Collection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FolderFile {
    nyawit: u32,
    kind: String,
    id: String,
    name: String,
    #[serde(default)]
    sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RequestFile {
    nyawit: u32,
    kind: String,
    #[serde(flatten)]
    request: SavedRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EnvironmentFile {
    nyawit: u32,
    kind: String,
    id: String,
    name: String,
    #[serde(default)]
    variables: BTreeMap<String, String>,
}

/// One indexed file: enough to draw a tree and search without reading it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub path: PathBuf,
    pub kind: String,
    pub id: String,
    pub name: String,
    pub collection_id: String,
    pub parent_id: String,
    pub method: String,
    pub url: String,
}

/// Everything a workspace folder holds, loaded from its files.
#[derive(Debug, Default)]
pub struct FileWorkspaceData {
    pub collections: Vec<Collection>,
    pub groups: Vec<Group>,
    pub requests: Vec<SavedRequest>,
    pub environments: Vec<AppEnvironment>,
}

/// A workspace folder plus its index cache.
pub struct FileWorkspace {
    root: PathBuf,
    /// The index cache, sorted by path; kept in step with the files by
    /// [`refresh`](Self::refresh) and persisted to `.nyawit/index.json`.
    cache: Vec<IndexedFile>,
}

impl FileWorkspace {
    /// Whether `root` is a file workspace (has a manifest).
    pub fn is_workspace(root: &Path) -> bool {
        root.join(MANIFEST_FILE).is_file()
    }

    /// Opens (creating if needed) the workspace at `root`: manifest and
    /// `.gitignore` are written when missing, the index is opened or
    /// rebuilt, and only files whose mtime/size changed are re-parsed.
    pub fn open(root: &Path, name: &str) -> Result<Self> {
        fs::create_dir_all(root).map_err(|e| FileWorkspaceError::io("create", root, e))?;
        if !Self::is_workspace(root) {
            let manifest = Manifest {
                nyawit: FORMAT_VERSION,
                kind: "workspace".into(),
                name: name.to_owned(),
            };
            atomic_write(&root.join(MANIFEST_FILE), &to_yaml(&manifest)?)?;
        }
        let gitignore = root.join(".gitignore");
        if !gitignore.exists() {
            atomic_write(&gitignore, GITIGNORE)?;
        }
        let index_dir = root.join(INDEX_DIR);
        fs::create_dir_all(&index_dir)
            .map_err(|e| FileWorkspaceError::io("create", &index_dir, e))?;
        let cache = load_cache(&index_dir.join(INDEX_FILE));
        let mut workspace = Self {
            root: root.to_path_buf(),
            cache,
        };
        workspace.refresh()?;
        Ok(workspace)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The workspace name from the manifest.
    pub fn name(&self) -> Result<String> {
        let text = read(&self.root.join(MANIFEST_FILE))?;
        let manifest: Manifest =
            serde_yaml::from_str(&text).map_err(|e| FileWorkspaceError::parse(&self.root, e))?;
        Ok(manifest.name)
    }

    /// Every indexed entry, from the index alone — no file is read, so a
    /// workspace with thousands of requests lists instantly.
    pub fn entries(&self) -> Result<Vec<IndexEntry>> {
        Ok(self.cache.iter().map(|f| f.entry.clone()).collect())
    }

    /// Search over names and URLs: every whitespace-separated word of the
    /// query must appear in an entry's name or URL (case-insensitive).
    /// Entries are already in path order, which is the result order.
    pub fn search(&self, query: &str) -> Result<Vec<IndexEntry>> {
        let words: Vec<String> = query
            .split_whitespace()
            .map(str::to_ascii_lowercase)
            .collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self
            .cache
            .iter()
            .map(|f| &f.entry)
            .filter(|e| {
                let name = e.name.to_ascii_lowercase();
                let url = e.url.to_ascii_lowercase();
                words.iter().all(|w| name.contains(w) || url.contains(w))
            })
            .take(200)
            .cloned()
            .collect())
    }

    /// Loads one request file by id — the lazy path: opening a request
    /// reads exactly its file.
    pub fn load_request(&self, id: &str) -> Result<Option<SavedRequest>> {
        let Some(path) = self.request_path(id)? else {
            return Ok(None);
        };
        let full = self.root.join(path);
        let file: RequestFile = parse_file(&full)?;
        Ok(Some(file.request))
    }

    /// The workspace-relative path of one request's file, from the index.
    pub fn request_path(&self, id: &str) -> Result<Option<PathBuf>> {
        Ok(self
            .cache
            .iter()
            .find(|f| f.entry.kind == "request" && f.entry.id == id)
            .map(|f| f.entry.path.clone()))
    }

    /// Loads the whole workspace from its files.
    pub fn load_all(&self) -> Result<FileWorkspaceData> {
        let mut data = FileWorkspaceData::default();
        // Folder files carry no parent: nesting on disk is the parent.
        let mut folder_dirs: HashMap<PathBuf, String> = HashMap::new();
        let mut collection_dirs: HashMap<PathBuf, String> = HashMap::new();
        for entry in self.entries()? {
            let full = self.root.join(&entry.path);
            match entry.kind.as_str() {
                "collection" => {
                    let file: CollectionFile = parse_file(&full)?;
                    if let Some(dir) = entry.path.parent() {
                        collection_dirs.insert(dir.to_path_buf(), file.collection.id.clone());
                    }
                    data.collections.push(file.collection);
                }
                "folder" => {
                    let file: FolderFile = parse_file(&full)?;
                    if let Some(dir) = entry.path.parent() {
                        folder_dirs.insert(dir.to_path_buf(), file.id.clone());
                    }
                    data.groups.push(Group {
                        id: file.id,
                        parent_id: String::new(),
                        parent_is_collection: false,
                        name: file.name,
                        sort_order: file.sort_order,
                    });
                }
                "request" => {
                    let file: RequestFile = parse_file(&full)?;
                    data.requests.push(file.request);
                }
                "environment" => {
                    let file: EnvironmentFile = parse_file(&full)?;
                    data.environments.push(AppEnvironment {
                        id: file.id,
                        name: file.name,
                        variables: file.variables.into_iter().collect(),
                        is_active: false,
                        var_meta: Default::default(),
                        extends: None,
                    });
                }
                _ => {}
            }
        }
        // Resolve group parents from the directory nesting.
        let entries = self.entries()?;
        let group_paths: HashMap<&str, &Path> = entries
            .iter()
            .filter(|e| e.kind == "folder")
            .map(|e| (e.id.as_str(), e.path.as_path()))
            .collect();
        for group in &mut data.groups {
            let Some(path) = group_paths.get(group.id.as_str()) else {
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
        Ok(data)
    }

    /// Writes the whole workspace to files, incrementally: a file whose
    /// content hash already matches the index is not rewritten, files for
    /// deleted items are removed, and credentials are stripped. Returns
    /// how many files changed.
    pub fn sync_from(
        &mut self,
        collections: &[Collection],
        groups: &[Group],
        requests: &[SavedRequest],
        environments: &[AppEnvironment],
    ) -> Result<usize> {
        let desired = desired_files(collections, groups, requests, environments)?;
        let changed = self.sync_desired(&desired)?;
        crate::file_store::write_secrets(self.root.as_path(), collections, requests, environments)
            .map_err(|e| FileWorkspaceError::Index(e.to_string()))?;
        Ok(changed)
    }

    fn sync_desired(&mut self, desired: &BTreeMap<String, String>) -> Result<usize> {
        let mut changed = 0;
        let known: HashMap<String, String> = self
            .cache
            .iter()
            .map(|f| {
                (
                    f.entry.path.to_string_lossy().replace('\\', "/"),
                    f.hash.clone(),
                )
            })
            .collect();
        for (relative, content) in desired {
            let hash = hash(content);
            if known.get(relative) == Some(&hash) && self.root.join(relative).exists() {
                continue;
            }
            atomic_write(&self.root.join(relative), content)?;
            changed += 1;
        }
        for path in known.keys() {
            if !desired.contains_key(path) {
                let full = self.root.join(path);
                if full.exists() {
                    fs::remove_file(&full)
                        .map_err(|e| FileWorkspaceError::io("delete", &full, e))?;
                    changed += 1;
                }
            }
        }
        prune_empty_dirs(&self.root.join("collections"));
        prune_empty_dirs(&self.root.join("flows"));
        self.refresh()?;
        Ok(changed)
    }

    /// Paths changed on disk since the index was built (external edits,
    /// `git pull`), without parsing anything: the watcher check.
    pub fn poll_changes(&self) -> Result<Vec<PathBuf>> {
        let on_disk = scan(&self.root)?;
        let known: HashMap<String, (i64, i64)> = self
            .cache
            .iter()
            .map(|f| {
                (
                    f.entry.path.to_string_lossy().replace('\\', "/"),
                    (f.mtime, f.size),
                )
            })
            .collect();
        let mut changed: Vec<PathBuf> = on_disk
            .iter()
            .filter(|(path, stamp)| known.get(*path) != Some(*stamp))
            .map(|(path, _)| PathBuf::from(path))
            .collect();
        for path in known.keys() {
            if !on_disk.contains_key(path) {
                changed.push(PathBuf::from(path));
            }
        }
        changed.sort();
        Ok(changed)
    }

    /// Incrementally reindexes: only new/changed files are parsed, vanished
    /// ones drop out. Returns the changed paths.
    pub fn refresh(&mut self) -> Result<Vec<PathBuf>> {
        let changed = self.poll_changes()?;
        if changed.is_empty() {
            return Ok(changed);
        }
        let on_disk = scan(&self.root)?;
        let changed_set: HashSet<String> = changed
            .iter()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        self.cache.retain(|f| {
            let relative = f.entry.path.to_string_lossy().replace('\\', "/");
            !changed_set.contains(&relative) && on_disk.contains_key(&relative)
        });
        for path in &changed {
            let relative = path.to_string_lossy().replace('\\', "/");
            let Some((mtime, size)) = on_disk.get(&relative) else {
                continue;
            };
            let full = self.root.join(path);
            let text = read(&full)?;
            let entry = index_entry(&relative, &text, &full)?;
            self.cache.push(IndexedFile {
                entry,
                mtime: *mtime,
                size: *size,
                hash: hash(&text),
            });
        }
        self.cache.sort_by(|a, b| a.entry.path.cmp(&b.entry.path));
        self.save_cache()?;
        Ok(changed)
    }

    /// Writes the cache to `.nyawit/index.json`. A cache nobody can read is
    /// rebuilt next open, so a failed write is only worth a warning.
    fn save_cache(&self) -> Result<()> {
        let cache = CachedIndex {
            version: FORMAT_VERSION,
            files: self.cache.clone(),
        };
        let text =
            serde_json::to_string(&cache).map_err(|e| FileWorkspaceError::Index(e.to_string()))?;
        let path = self.root.join(INDEX_DIR).join(INDEX_FILE);
        if let Err(e) = atomic_write(&path, &text) {
            log::warn!("couldn't write the workspace index {}: {e}", path.display());
        }
        Ok(())
    }
}

/// The cache from `path`; empty when missing, unreadable, or from another
/// format version — it is rebuilt from the files either way.
fn load_cache(path: &Path) -> Vec<IndexedFile> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    match serde_json::from_str::<CachedIndex>(&text) {
        Ok(cache) if cache.version == FORMAT_VERSION => cache.files,
        _ => Vec::new(),
    }
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|e| FileWorkspaceError::io("read", path, e))
}

fn parse_file<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    serde_yaml::from_str(&read(path)?).map_err(|e| FileWorkspaceError::parse(path, e))
}

fn to_yaml<T: Serialize>(value: &T) -> Result<String> {
    serde_yaml::to_string(value).map_err(|e| FileWorkspaceError::Parse {
        path: String::new(),
        why: e.to_string(),
    })
}

/// Writes via a temp file in the same directory, then renames over the
/// target: a crash never leaves a half-written workspace file.
pub fn atomic_write(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| FileWorkspaceError::io("create", parent, e))?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&tmp, content).map_err(|e| FileWorkspaceError::io("write", &tmp, e))?;
    fs::rename(&tmp, path).map_err(|e| FileWorkspaceError::io("replace", path, e))
}

fn hash(text: &str) -> String {
    // FNV-1a: enough to tell whether a file's content changed.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Every managed `*.nyawit.yaml` under collections/ and environments/,
/// relative path -> (mtime millis, size).
fn scan(root: &Path) -> Result<HashMap<String, (i64, i64)>> {
    let mut found = HashMap::new();
    for dir in ["collections", "environments"] {
        scan_dir(root, &root.join(dir), &mut found)?;
    }
    Ok(found)
}

fn scan_dir(root: &Path, dir: &Path, found: &mut HashMap<String, (i64, i64)>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let entries = fs::read_dir(dir).map_err(|e| FileWorkspaceError::io("read", dir, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| FileWorkspaceError::io("read", dir, e))?;
        let path = entry.path();
        if path.is_dir() {
            scan_dir(root, &path, found)?;
        } else if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".nyawit.yaml"))
        {
            let meta = entry
                .metadata()
                .map_err(|e| FileWorkspaceError::io("stat", &path, e))?;
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            found.insert(
                relative,
                (mtime, i64::try_from(meta.len()).unwrap_or(i64::MAX)),
            );
        }
    }
    Ok(())
}

fn index_entry(relative: &str, text: &str, full: &Path) -> Result<IndexEntry> {
    let value: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|e| FileWorkspaceError::parse(full, e))?;
    let get = |key: &str| {
        value
            .get(key)
            .and_then(serde_yaml::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Ok(IndexEntry {
        path: PathBuf::from(relative),
        kind: get("kind"),
        id: get("id"),
        name: get("name"),
        collection_id: get("collection_id"),
        parent_id: get("group_id"),
        method: get("method"),
        url: get("url"),
    })
}

/// The workspace-relative directory holding one collection's files.
pub fn collection_rel_dir(name: &str, id: &str) -> String {
    format!("collections/{}-{}", slug(name), short_id(id))
}

fn slug(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.chars() {
        if ch.is_alphanumeric() {
            slug.extend(ch.to_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let slug: String = slug.chars().take(48).collect();
    if slug.is_empty() {
        "unnamed".into()
    } else {
        slug
    }
}

fn short_id(id: &str) -> String {
    id.chars().filter(|c| c.is_alphanumeric()).take(8).collect()
}

/// The files a workspace's data should have: relative path -> content.
/// Folder nesting mirrors the group tree; request files sit beside the
/// folder file of their group. Secrets are stripped throughout.
#[allow(clippy::too_many_lines)]
fn desired_files(
    collections: &[Collection],
    groups: &[Group],
    requests: &[SavedRequest],
    environments: &[AppEnvironment],
) -> Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    let group_by_id: HashMap<&str, &Group> = groups.iter().map(|g| (g.id.as_str(), g)).collect();

    // Directory of each collection and group, built parent-first.
    let mut dirs: HashMap<String, String> = HashMap::new();
    for collection in collections {
        let dir = collection_rel_dir(&collection.name, &collection.id);
        let mut clean = collection.clone();
        if let Some(source) = &mut clean.source {
            nyawit_core::secrets::strip_source_secrets(source);
        }
        // Collection variables ride along in the collection file (the
        // struct is flattened), but credential values stay out of git,
        // exactly as environment files treat them.
        for (name, value) in &mut clean.variables {
            if is_credential_name(name) && is_secret_value(value) {
                value.clear();
            }
        }
        files.insert(
            format!("{dir}/collection.nyawit.yaml"),
            to_yaml(&CollectionFile {
                nyawit: FORMAT_VERSION,
                kind: "collection".into(),
                collection: clean,
            })?,
        );
        dirs.insert(collection.id.clone(), dir);
    }
    let mut pending: Vec<&Group> = groups.iter().collect();
    let mut guard = 0;
    while !pending.is_empty() && guard <= groups.len() {
        guard += 1;
        pending.retain(|group| {
            let Some(parent_dir) = dirs.get(&group.parent_id) else {
                return true;
            };
            let dir = format!("{parent_dir}/{}-{}", slug(&group.name), short_id(&group.id));
            files.insert(
                format!("{dir}/folder.nyawit.yaml"),
                to_yaml(&FolderFile {
                    nyawit: FORMAT_VERSION,
                    kind: "folder".into(),
                    id: group.id.clone(),
                    name: group.name.clone(),
                    sort_order: group.sort_order,
                })
                .unwrap_or_default(),
            );
            dirs.insert(group.id.clone(), dir);
            false
        });
    }
    let _ = group_by_id;

    let mut used: HashSet<String> = HashSet::new();
    for request in requests {
        let parent = request
            .group_id
            .as_deref()
            .unwrap_or(&request.collection_id);
        let Some(dir) = dirs
            .get(parent)
            .or_else(|| dirs.get(&request.collection_id))
        else {
            continue;
        };
        let mut name = format!("{dir}/{}.nyawit.yaml", slug(&request.name));
        if !used.insert(name.clone()) {
            name = format!(
                "{dir}/{}-{}.nyawit.yaml",
                slug(&request.name),
                short_id(&request.id)
            );
            used.insert(name.clone());
        }
        let mut clean = request.clone();
        strip_secrets(&mut clean);
        files.insert(
            name,
            to_yaml(&RequestFile {
                nyawit: FORMAT_VERSION,
                kind: "request".into(),
                request: clean,
            })?,
        );
    }
    for environment in environments {
        let (path, content) = environment_file(environment)?;
        files.insert(path, content);
    }
    Ok(files)
}

fn environment_file(environment: &AppEnvironment) -> Result<(String, String)> {
    let variables: BTreeMap<String, String> = environment
        .variables
        .iter()
        .map(|(key, value)| {
            // Credential values stay in the local database, not in git.
            let value = if is_credential_name(key) && is_secret_value(value) {
                String::new()
            } else {
                value.clone()
            };
            (key.clone(), value)
        })
        .collect();
    Ok((
        format!(
            "environments/{}-{}.nyawit.yaml",
            slug(&environment.name),
            short_id(&environment.id)
        ),
        to_yaml(&EnvironmentFile {
            nyawit: FORMAT_VERSION,
            kind: "environment".into(),
            id: environment.id.clone(),
            name: environment.name.clone(),
            variables,
        })?,
    ))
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

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_core::domain::request::{ApiKeyLocation, AuthType, BodyType, HttpMethod};
    use nyawit_testkit::TempDir;

    fn collection() -> Collection {
        Collection {
            id: "col-1".into(),
            name: "Payments API".into(),
            created_at: 7,
            source: None,
            variables: BTreeMap::new(),
            variable_descriptions: BTreeMap::new(),
        }
    }

    fn group() -> Group {
        Group {
            id: "grp-1".into(),
            parent_id: "col-1".into(),
            parent_is_collection: true,
            name: "Invoices".into(),
            sort_order: 1,
        }
    }

    fn request() -> SavedRequest {
        SavedRequest {
            id: "req-1".into(),
            collection_id: "col-1".into(),
            group_id: Some("grp-1".into()),
            sort_order: 2,
            name: "Create invoice".into(),
            method: HttpMethod::Post,
            url: "https://api.example/invoices".into(),
            headers: Vec::new(),
            params: Vec::new(),
            body: "{}".into(),
            body_type: BodyType::Json,
            graphql_variables: String::new(),
            auth_type: AuthType::Bearer,
            bearer_token: "sekret-token".into(),
            basic_user: String::new(),
            basic_pass: String::new(),
            api_key_name: String::new(),
            api_key_value: String::new(),
            api_key_location: ApiKeyLocation::Header,
            form_data_fields: Vec::new(),
            cookie_string: String::new(),
            cookies: Vec::new(),
            jwt_secret: String::new(),
            jwt_subject: String::new(),
            jwt_algo: "HS256".into(),
            pre_request_script: String::new(),
            test_script: String::new(),
            timeout_ms: None,
            oauth_token_url: String::new(),
            oauth_auth_url: String::new(),
            oauth_client_id: String::new(),
            oauth_client_secret: String::new(),
            oauth_scopes: String::new(),
            oauth_access_token: String::new(),
            oauth_refresh_token: String::new(),
            oauth_expires_at: None,
        }
    }

    fn environment() -> AppEnvironment {
        AppEnvironment {
            id: "env-1".into(),
            name: "Staging".into(),
            variables: [
                ("base_url".into(), "https://staging.example".into()),
                ("api_token".into(), "sekret-env".into()),
            ]
            .into_iter()
            .collect(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        }
    }

    #[test]
    fn nested_yaml_round_trip_without_secrets() {
        let dir = TempDir::new("file-workspace-roundtrip");
        let mut ws = FileWorkspace::open(dir.path(), "Team").unwrap();
        let changed = ws
            .sync_from(&[collection()], &[group()], &[request()], &[environment()])
            .unwrap();
        assert_eq!(changed, 4);
        assert!(dir.path().join(MANIFEST_FILE).exists());
        assert!(dir.path().join(".gitignore").exists());
        let request_file = dir
            .path()
            .join("collections/payments-api-col1/invoices-grp1/create-invoice.nyawit.yaml");
        let text = fs::read_to_string(&request_file).unwrap();
        assert!(text.contains("nyawit: 1"), "{text}");
        assert!(text.contains("kind: request"), "{text}");
        assert!(!text.contains("sekret-token"), "secrets never reach git");
        let env_text =
            fs::read_to_string(dir.path().join("environments/staging-env1.nyawit.yaml")).unwrap();
        assert!(!env_text.contains("sekret-env"), "{env_text}");
        assert!(env_text.contains("staging.example"));

        // Unchanged data writes nothing.
        assert_eq!(
            ws.sync_from(&[collection()], &[group()], &[request()], &[environment()])
                .unwrap(),
            0
        );

        let data = ws.load_all().unwrap();
        assert_eq!(data.collections[0].name, "Payments API");
        assert_eq!(data.groups[0].parent_id, "col-1");
        assert!(data.groups[0].parent_is_collection);
        assert_eq!(data.requests[0].name, "Create invoice");
        assert_eq!(data.requests[0].group_id.as_deref(), Some("grp-1"));
        assert_eq!(
            data.environments[0].variables["base_url"],
            "https://staging.example"
        );
        assert_eq!(
            ws.load_request("req-1").unwrap().unwrap().url,
            "https://api.example/invoices"
        );
        assert_eq!(ws.search("create").unwrap().len(), 1);
        assert_eq!(ws.entries().unwrap().len(), 4);
    }

    #[test]
    fn collection_variables_round_trip_and_absent_when_empty() {
        let dir = TempDir::new("file-workspace-collection-vars");
        let mut ws = FileWorkspace::open(dir.path(), "Team").unwrap();
        let collection_file = dir
            .path()
            .join("collections/payments-api-col1/collection.nyawit.yaml");

        // Empty: the field does not appear at all, as in older files.
        ws.sync_from(&[collection()], &[], &[], &[]).unwrap();
        let text = fs::read_to_string(&collection_file).unwrap();
        assert!(!text.contains("variables"), "{text}");

        let mut with_vars = collection();
        with_vars.variables = BTreeMap::from([
            ("base_url".to_owned(), "https://api.example".to_owned()),
            ("api_token".to_owned(), "sekret-token".to_owned()),
        ]);
        ws.sync_from(&[with_vars], &[], &[], &[]).unwrap();
        let text = fs::read_to_string(&collection_file).unwrap();
        assert!(text.contains("base_url"), "{text}");
        assert!(
            !text.contains("sekret-token"),
            "secrets never reach git: {text}"
        );

        let data = ws.load_all().unwrap();
        assert_eq!(
            data.collections[0].variables["base_url"],
            "https://api.example"
        );
        assert_eq!(data.collections[0].variables["api_token"], "");
    }

    #[test]
    fn external_edits_are_polled_and_reindexed_incrementally() {
        let dir = TempDir::new("file-workspace-watch");
        let mut ws = FileWorkspace::open(dir.path(), "Team").unwrap();
        ws.sync_from(&[collection()], &[group()], &[request()], &[])
            .unwrap();
        assert!(ws.poll_changes().unwrap().is_empty());

        // A teammate's git pull edits one file and deletes another.
        let request_file = dir
            .path()
            .join("collections/payments-api-col1/invoices-grp1/create-invoice.nyawit.yaml");
        let text = fs::read_to_string(&request_file)
            .unwrap()
            .replace("Create invoice", "Create invoice v2");
        fs::write(&request_file, text).unwrap();
        let changed = ws.poll_changes().unwrap();
        assert_eq!(changed.len(), 1);
        ws.refresh().unwrap();
        assert_eq!(ws.search("v2").unwrap().len(), 1);
        assert!(ws.poll_changes().unwrap().is_empty());

        // Deleting the index rebuilds it from the files alone.
        drop(ws);
        fs::remove_dir_all(dir.path().join(INDEX_DIR)).unwrap();
        let ws = FileWorkspace::open(dir.path(), "Team").unwrap();
        assert_eq!(ws.entries().unwrap().len(), 3);
        assert_eq!(ws.load_all().unwrap().requests[0].name, "Create invoice v2");
    }

    #[test]
    fn sync_removes_deleted_items() {
        let dir = TempDir::new("file-workspace-delete");
        let mut ws = FileWorkspace::open(dir.path(), "Team").unwrap();
        ws.sync_from(&[collection()], &[group()], &[request()], &[environment()])
            .unwrap();
        ws.sync_from(&[collection()], &[], &[], &[]).unwrap();
        let data = ws.load_all().unwrap();
        assert_eq!(data.collections.len(), 1);
        assert!(data.requests.is_empty() && data.groups.is_empty() && data.environments.is_empty());
        assert_eq!(ws.entries().unwrap().len(), 1);
    }
}
