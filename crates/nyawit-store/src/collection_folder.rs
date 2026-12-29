//! Bruno-style collection folders: one collection, one folder, anywhere.
//!
//! In Bruno's model a collection *is* a folder on disk — there is no
//! central container holding every collection. The folder carries a
//! marker at its root (`bruno.json` or `opencollection.yml`), one YAML
//! file per request in its folder tree, and `environments/` beside them,
//! and it doubles as the git working tree: the repository root is the
//! folder itself (or a monorepo enclosing it), so committing the folder
//! with git commits the collection.
//!
//! This module is that folder for Nyawit API, in pure `OpenCollection`
//! YAML — the format Bruno itself now writes: reading goes through
//! `nyawit_formats`' project importer and writing through its
//! `OpenCollection` tree exporter, so a folder written here opens in
//! Bruno and vice versa. A legacy `.bru` folder Bruno wrote before the
//! YAML format is not opened as it is: the app asks first, and only on
//! the user's agreement migrates it ([`migrate_legacy_bru`]) — the YAML
//! tree is written and the `.bru` files it replaces are removed. Nothing of the app's lives in the
//! folder — no session, no history, no local state at all, exactly as in
//! Bruno: what is in the YAML files is the collection, credentials
//! included when the caller's export options keep them.
//!
//! Writes are incremental and atomic (temp file + rename in the same
//! directory, only files whose content changed), and YAML files the
//! previous write managed but the new tree no longer contains are
//! removed, so a deleted request leaves no orphan file behind.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use nyawit_core::domain::collection::{Collection, RequestExample, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::{Group, ImportedCollection, ImportedGroup};
use nyawit_core::domain::request::HttpMethod;
use nyawit_formats::import::{
    ExportOptions, ImportOutcome, bru, bruno, export_opencollection_tree, import_project,
};

/// Bruno's collection manifest marker at the folder root.
pub const BRUNO_JSON: &str = "bruno.json";
/// The `OpenCollection` root marker at the folder root.
pub const OPENCOLLECTION_YML: &str = "opencollection.yml";
/// Directories never descended into when scanning a collection folder:
/// version control internals, Nyawit API's own local state in a workspace
/// folder, and `node_modules` from neighbouring JS tooling.
const SKIP_DIRS: [&str; 3] = [".git", ".nyawit", "node_modules"];

#[derive(Debug, thiserror::Error)]
pub enum CollectionFolderError {
    #[error("Couldn't {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        source: std::io::Error,
    },
    #[error(
        "{0} isn't a collection folder: it has no {BRUNO_JSON} or {OPENCOLLECTION_YML} at its root"
    )]
    NotCollectionFolder(PathBuf),
    #[error("{0} already holds files but isn't a collection folder; refusing to turn it into one")]
    ForeignFolder(PathBuf),
    #[error("{path} couldn't be used as a collection: {why}")]
    Unreadable { path: String, why: String },
    /// Files changed on disk since this process last read the folder
    /// (or foreign files sit where the save would write): saving
    /// would overwrite or delete work the model never saw, so
    /// nothing was written. Reload the folder, then save again.
    #[error(
        "{path} changed on disk since it was read ({}); nothing was saved — reload the folder first",
        files.join(", ")
    )]
    Conflict { path: String, files: Vec<String> },
}

impl CollectionFolderError {
    fn io(action: &'static str, path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            action,
            path: path.display().to_string(),
            source,
        }
    }
}

type Result<T> = std::result::Result<T, CollectionFolderError>;

/// Whether `root` is a collection folder (has either marker at its root).
pub fn is_collection_folder(root: &Path) -> bool {
    root.join(BRUNO_JSON).is_file() || root.join(OPENCOLLECTION_YML).is_file()
}

/// The on-disk format a new collection is created in, Bruno's
/// Create Collection "File Format" advanced option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CollectionFileFormat {
    /// `OpenCollection` YAML (`opencollection.yml`), Bruno's default.
    #[default]
    OpenCollection,
    /// The legacy BRU format (`bruno.json` + `.bru` files). A folder
    /// created this way migrates to YAML on its first write; a legacy
    /// folder opened from disk asks before migrating.
    Bru,
}

impl CollectionFileFormat {
    /// Bruno's label for the format in its dropdown.
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenCollection => "OpenCollection (YAML)",
            Self::Bru => "BRU Format (.bru)",
        }
    }
}

/// Creates a new collection folder at `root` (with parents), unless one
/// is already there. A non-empty folder without a marker is refused: it
/// may be someone else's project, and Bruno would not claim it either.
pub fn create(root: &Path, name: &str) -> Result<()> {
    create_with_format(root, name, CollectionFileFormat::OpenCollection)
}

/// [`create`] in the format Bruno's advanced options chose.
pub fn create_with_format(root: &Path, name: &str, format: CollectionFileFormat) -> Result<()> {
    // New collections are never created in the legacy format any
    // more: `.bru` is a format this app migrates away from, and
    // creating one would only queue a migration dialog (and a
    // plaintext-secret backup risk) on first open.
    if format == CollectionFileFormat::Bru {
        return Err(CollectionFolderError::Unreadable {
            path: root.display().to_string(),
            why: "new collections are created as OpenCollection YAML; the legacy BRU format is only migrated, never created".to_owned(),
        });
    }
    if is_collection_folder(root) {
        return Ok(());
    }
    if root.is_dir()
        && fs::read_dir(root)
            .map_err(|e| CollectionFolderError::io("read", root, e))?
            .next()
            .is_some()
    {
        return Err(CollectionFolderError::ForeignFolder(root.to_path_buf()));
    }
    fs::create_dir_all(root).map_err(|e| CollectionFolderError::io("create", root, e))?;
    match format {
        CollectionFileFormat::OpenCollection => {
            let manifest = serde_json::json!({
                "opencollection": "1.0.0",
                "info": { "name": name },
                "bundled": false,
                "extensions": { "bruno": { "ignore": ["node_modules", ".git"] } },
            });
            atomic_write(
                &root.join(OPENCOLLECTION_YML),
                &serde_yaml_bw::to_string(&manifest).expect("plain data always serializes"),
            )?;
        }
        CollectionFileFormat::Bru => {
            let manifest = serde_json::json!({
                "version": "1",
                "name": name,
                "type": "collection",
                "ignore": ["node_modules", ".git"],
            });
            atomic_write(
                &root.join(BRUNO_JSON),
                &serde_json::to_string_pretty(&manifest).expect("plain data always serializes"),
            )?;
        }
    }
    // Bruno drops this .gitignore into every collection it creates.
    if !root.join(".gitignore").exists() {
        atomic_write(
            &root.join(".gitignore"),
            "# Secrets\n.env*\n\n# Local app state and migration backups\n.nyawit/\n\n# Dependencies\nnode_modules\n\n# OS files\n.DS_Store\nThumbs.db",
        )?;
    }
    Ok(())
}

/// The folder's own name for a collection with no marker name yet: the
/// last path component, or a plain fallback for a root path.
fn folder_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Collection".to_owned())
}

/// The collection name declared by the folder's marker (`info.name` in
/// `opencollection.yml`, `name` in `bruno.json`), when it has a usable
/// one. Reads only the marker instead of the whole collection, so
/// opening a large folder does not parse every request just to learn
/// its name.
pub fn collection_name(root: &Path) -> String {
    let yml = root.join(OPENCOLLECTION_YML);
    if let Ok(text) = fs::read_to_string(&yml)
        && let Ok(manifest) = crate::yaml_from_str::<serde_json::Value>(&text)
        && let Some(name) = manifest
            .get("info")
            .and_then(|info| info.get("name"))
            .and_then(|name| name.as_str())
        && !name.trim().is_empty()
    {
        return name.to_owned();
    }
    let json = root.join(BRUNO_JSON);
    if let Ok(text) = fs::read_to_string(&json)
        && let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(name) = manifest.get("name").and_then(|name| name.as_str())
        && !name.trim().is_empty()
    {
        return name.to_owned();
    }
    folder_name(root)
}

/// Whether a directory entry is a folder, using the entry's own file
/// type first: on Windows a separate stat per entry is the slow part
/// of walking a big collection. A symlink still asks the filesystem
/// (following links to a directory as before); the callers decide
/// whether following it is allowed.
fn entry_is_dir(entry: &fs::DirEntry) -> bool {
    entry
        .file_type()
        .is_ok_and(|kind| kind.is_dir() || (kind.is_symlink() && entry.path().is_dir()))
}

/// The marker's ignore list (`extensions.bruno.ignore` in
/// `opencollection.yml`, `ignore` in `bruno.json`), normalized to
/// `/`-separated relative paths. An unreadable or unparseable marker
/// yields no entries here; the readers that need the marker itself
/// report that failure on their own path.
fn ignore_entries(root: &Path) -> Vec<String> {
    let normalize = |entry: &str| {
        entry
            .replace('\\', "/")
            .trim()
            .trim_start_matches("./")
            .trim_matches('/')
            .to_owned()
    };
    let yml = root.join(OPENCOLLECTION_YML);
    if yml.is_file() {
        let Ok(text) = fs::read_to_string(&yml) else {
            return Vec::new();
        };
        let Ok(doc) = crate::yaml_from_str::<serde_json::Value>(&text) else {
            return Vec::new();
        };
        return doc
            .pointer("/extensions/bruno/ignore")
            .and_then(|v| v.as_array())
            .map_or_else(Vec::new, |list| {
                list.iter()
                    .filter_map(|v| v.as_str())
                    .map(normalize)
                    .filter(|e| !e.is_empty())
                    .collect()
            });
    }
    let json = root.join(BRUNO_JSON);
    let Ok(text) = fs::read_to_string(&json) else {
        return Vec::new();
    };
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    doc.get("ignore")
        .and_then(|v| v.as_array())
        .map_or_else(Vec::new, |list| {
            list.iter()
                .filter_map(|v| v.as_str())
                .map(normalize)
                .filter(|e| !e.is_empty())
                .collect()
        })
}

/// Whether the `/`-separated path `relative` (below the collection
/// root) is covered by the marker's ignore list: an entry naming the
/// path itself or an ancestor folder covers it, and a bare-name entry
/// (`node_modules`, `.git`) covers that name at any depth, as Bruno
/// reads its own list.
fn is_ignored(entries: &[String], relative: &str) -> bool {
    entries.iter().any(|entry| {
        relative == entry
            || relative
                .strip_prefix(entry.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
            || (!entry.contains('/') && relative.split('/').any(|part| part == entry))
    })
}

/// Every text file of a collection folder as `(relative path, text)`
/// pairs in walk order — the input shape of `nyawit_formats`' project
/// importer. Only `.yml` / `.yaml` / `.json` / legacy `.bru` files are
/// collected, hidden
/// and VCS directories are skipped, and a file that isn't UTF-8 text is
/// skipped rather than failing the whole collection.
fn scan_folder(root: &Path) -> Result<Vec<(String, String)>> {
    const PARALLEL_FROM: usize = 64;
    fn collect(
        dir: &Path,
        root: &Path,
        root_canonical: &Path,
        ignore: &[String],
        visited: &mut HashSet<PathBuf>,
        out: &mut Vec<(String, PathBuf)>,
    ) -> Result<()> {
        let mut entries: Vec<(PathBuf, bool)> = fs::read_dir(dir)
            .map_err(|e| CollectionFolderError::io("read", dir, e))?
            .flatten()
            .map(|entry| {
                let is_dir = entry_is_dir(&entry);
                (entry.path(), is_dir)
            })
            .collect();
        entries.sort();
        for (path, is_dir) in entries {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if is_ignored(ignore, &relative) {
                continue;
            }
            if is_dir {
                // `scenarios/` at the root is reserved for Nyawit API
                // scenario files, like `environments/`: never requests.
                if !(dir == root && name == nyawit_core::scenario::SCENARIOS_DIR)
                    && !SKIP_DIRS.contains(&name.as_str())
                    && !name.starts_with('.')
                    && descendable(&path, root_canonical, visited)
                {
                    collect(&path, root, root_canonical, ignore, visited, out)?;
                }
            } else if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml" | "json" | "bru")
            ) {
                out.push((relative, path));
            }
        }
        Ok(())
    }
    let mut paths = Vec::new();
    let root_canonical = canonical_root(root);
    let mut visited = HashSet::from([root_canonical.clone()]);
    collect(
        root,
        root,
        &root_canonical,
        &ignore_entries(root),
        &mut visited,
        &mut paths,
    )?;
    // Reading thousands of small files one by one is mostly waiting on
    // the filesystem (on Windows, on the antivirus too): read them in
    // parallel, keeping walk order, skipping non-UTF-8 as before.
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(8);
    let read_all = |part: &[(String, PathBuf)]| {
        part.iter()
            .filter_map(|(relative, path)| {
                fs::read_to_string(path)
                    .ok()
                    .map(|text| (relative.clone(), text))
            })
            .collect::<Vec<(String, String)>>()
    };
    if paths.len() < PARALLEL_FROM || threads < 2 {
        return Ok(read_all(&paths));
    }
    let chunk = paths.len().div_ceil(threads);
    let files = std::thread::scope(|scope| {
        let handles: Vec<_> = paths
            .chunks(chunk)
            .map(|part| (part, scope.spawn(|| read_all(part))))
            .collect();
        let mut files = Vec::with_capacity(paths.len());
        for (part, handle) in handles {
            // As in `parallel_scan`: retry a panicked worker's
            // chunk here instead of failing the whole read.
            files.extend(handle.join().unwrap_or_else(|_| read_all(part)));
        }
        files
    });
    Ok(files)
}

/// The relative paths of every file under `root` a write manages —
/// and therefore the only set stale-file cleanup may remove from.
/// A file is managed only when it is recognizably the collection's
/// own: the marker, a parseable `folder.yml`, a parseable environment
/// under `environments/`, or a request the importer would read
/// (YAML or legacy `.bru`; a `.bru` in the set is one the YAML tree
/// replaces — that removal is the format migration). Anything else
/// that happens to live in the folder — a `docker-compose.yml`, a
/// Bruno app, a request kind the importer cannot read, a file that
/// no longer parses — is not the write's to delete: a save must
/// never destroy a file it did not load. Ignored paths (the
/// marker's ignore list) are likewise left entirely alone.
fn managed_yaml_files(root: &Path) -> BTreeSet<String> {
    fn collect(
        dir: &Path,
        root: &Path,
        root_canonical: &Path,
        ignore: &[String],
        visited: &mut HashSet<PathBuf>,
        out: &mut BTreeSet<String>,
    ) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry_is_dir(&entry);
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if is_ignored(ignore, &relative) {
                continue;
            }
            if is_dir {
                if !(dir == root && name == nyawit_core::scenario::SCENARIOS_DIR)
                    && !SKIP_DIRS.contains(&name.as_str())
                    && !name.starts_with('.')
                    && descendable(&path, root_canonical, visited)
                {
                    collect(&path, root, root_canonical, ignore, visited, out);
                }
            } else if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml" | "bru")
            ) && is_managed_file(&path, &relative)
            {
                out.insert(relative);
            }
        }
    }
    let mut files = BTreeSet::new();
    let root_canonical = canonical_root(root);
    let mut visited = HashSet::from([root_canonical.clone()]);
    collect(
        root,
        root,
        &root_canonical,
        &ignore_entries(root),
        &mut visited,
        &mut files,
    );
    files
}

/// Whether the file at `relative` below a collection root is one a
/// write manages (see [`managed_yaml_files`]): recognizably the
/// collection's own and parseable as what it claims to be.
fn is_managed_file(path: &Path, relative: &str) -> bool {
    if relative == OPENCOLLECTION_YML {
        return true;
    }
    if relative.starts_with("scenarios/") {
        // Scenario files are managed as scenarios, not as requests:
        // a collection save leaves them exactly as they are.
        return false;
    }
    let name = relative.rsplit('/').next().unwrap_or(relative);
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    if relative.starts_with("environments/") {
        // An environment document: YAML naming itself or listing
        // variables, or a `.bru` file with a `vars` block. A broken
        // or foreign file here survives the save that could not
        // have loaded it.
        if name.ends_with(".bru") {
            return bru::parse_blocks(&text)
                .iter()
                .any(|block| block.name == "vars" || block.name.starts_with("vars:"));
        }
        return crate::yaml_from_str::<serde_json::Value>(&text).is_ok_and(|doc| {
            doc.get("name").is_some_and(serde_json::Value::is_string)
                || doc
                    .get("variables")
                    .is_some_and(serde_json::Value::is_array)
                || doc
                    .get("info")
                    .and_then(|info| info.get("type"))
                    .and_then(|t| t.as_str())
                    == Some("environment")
        });
    }
    match name {
        "folder.yml" | "folder.yaml" => {
            crate::yaml_from_str::<serde_json::Value>(&text).is_ok_and(|doc| {
                doc.get("info").is_some_and(|info| {
                    info.get("type").and_then(|t| t.as_str()) == Some("folder")
                        || info.get("name").is_some_and(serde_json::Value::is_string)
                })
            })
        }
        "collection.bru" | "folder.bru" => !bru::parse_blocks(&text).is_empty(),
        _ if name.ends_with(".bru") => scan_bru_stub(&text).is_some(),
        _ => scan_yaml_stub(&text).is_some(),
    }
}

/// The app name a YAML document declares, when it is a Bruno app file
/// (`info: {name, type: app}`); `None` for anything else.
pub fn app_name_of(text: &str) -> Option<String> {
    let doc: serde_json::Value = crate::yaml_from_str(text).ok()?;
    let info = doc.get("info")?;
    if info.get("type").and_then(|t| t.as_str()) != Some("app") {
        return None;
    }
    Some(
        info.get("name")
            .and_then(|n| n.as_str())
            .unwrap_or_default()
            .to_owned(),
    )
}

/// One non-request file living in a collection folder, as Bruno lists
/// it in the tree beside folders and requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionFileEntry {
    /// Path relative to the collection root, `/`-separated.
    pub relative: String,
    /// Display name: the app's `info.name`, or the JS file's name.
    pub name: String,
    pub kind: CollectionFileKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionFileKind {
    /// A Bruno app (`info.type: app` YAML with HTML/JS `code`).
    App,
    /// A standalone `.js` script file.
    Js,
}

/// Pushes one file as a collection file entry when it is an app YAML or
/// a JS script. `relative` is root-relative, `/`-separated.
fn push_collection_file(
    path: &Path,
    relative: String,
    name: String,
    out: &mut Vec<CollectionFileEntry>,
) {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("js") => out.push(CollectionFileEntry {
            relative,
            name,
            kind: CollectionFileKind::Js,
        }),
        Some("yml" | "yaml") => {
            if let Ok(text) = fs::read_to_string(path)
                && let Some(app) = app_name_of(&text)
            {
                out.push(CollectionFileEntry {
                    relative,
                    name: if app.trim().is_empty() {
                        path.file_stem()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                    } else {
                        app
                    },
                    kind: CollectionFileKind::App,
                });
            }
        }
        _ => {}
    }
}

/// Every app and JS file in the collection folder at `root`, in walk
/// order. Hidden/VCS directories and `environments/` are skipped, as
/// they are for requests.
pub fn scan_collection_files(root: &Path) -> Vec<CollectionFileEntry> {
    fn collect(
        dir: &Path,
        root: &Path,
        root_canonical: &Path,
        ignore: &[String],
        visited: &mut HashSet<PathBuf>,
        out: &mut Vec<CollectionFileEntry>,
    ) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<(PathBuf, bool)> = entries
            .flatten()
            .map(|e| {
                let is_dir = entry_is_dir(&e);
                (e.path(), is_dir)
            })
            .collect();
        paths.sort();
        for (path, is_dir) in paths {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if is_ignored(ignore, &relative) {
                continue;
            }
            if is_dir {
                if !SKIP_DIRS.contains(&name.as_str())
                    && !name.starts_with('.')
                    && !(dir == root
                        && (name == "environments" || name == nyawit_core::scenario::SCENARIOS_DIR))
                    && descendable(&path, root_canonical, visited)
                {
                    collect(&path, root, root_canonical, ignore, visited, out);
                }
            } else {
                push_collection_file(&path, relative, name, out);
            }
        }
    }
    let mut out = Vec::new();
    let root_canonical = canonical_root(root);
    let mut visited = HashSet::from([root_canonical.clone()]);
    collect(
        root,
        root,
        &root_canonical,
        &ignore_entries(root),
        &mut visited,
        &mut out,
    );
    out
}

/// The app and JS files directly in one collection directory
/// (`relative_dir`, `/`-separated, empty for the root), sorted by path.
/// Unlike [`scan_collection_files`] this does not recurse: a lazily
/// loaded folder level only needs the files it shows itself, so
/// expanding a folder never walks the whole collection.
pub fn scan_collection_files_in_dir(root: &Path, relative_dir: &str) -> Vec<CollectionFileEntry> {
    let dir = if relative_dir.is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative_dir)
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut paths: Vec<(PathBuf, bool)> = entries
        .flatten()
        .map(|e| {
            let is_dir = entry_is_dir(&e);
            (e.path(), is_dir)
        })
        .collect();
    paths.sort();
    let ignore = ignore_entries(root);
    let mut out = Vec::new();
    for (path, is_dir) in paths {
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if (is_dir && (SKIP_DIRS.contains(&name.as_str()) || name.starts_with('.')))
            || is_ignored(&ignore, &relative)
        {
            continue;
        }
        if !is_dir {
            push_collection_file(&path, relative, name, &mut out);
        }
    }
    out
}

/// Bruno's folder "Ignore": adds `relative` (a folder path relative to
/// the collection root) to the marker's ignore list, so the folder is
/// left out of the collection from then on. The files stay on disk.
pub fn ignore_path(root: &Path, relative: &str) -> Result<()> {
    // A marker that does not parse is refused, never rewritten from
    // an empty document: that would erase the collection's name,
    // variables and defaults to add one ignore entry.
    let unreadable = |path: &Path, why: String| CollectionFolderError::Unreadable {
        path: path.display().to_string(),
        why,
    };
    let yml = root.join(OPENCOLLECTION_YML);
    if yml.is_file() {
        let text =
            fs::read_to_string(&yml).map_err(|e| CollectionFolderError::io("read", &yml, e))?;
        let mut doc: serde_json::Value = serde_yaml_bw::from_str(&text)
            .map_err(|e| unreadable(&yml, format!("couldn't parse the marker: {e}")))?;
        if !doc.is_object() {
            return Err(unreadable(
                &yml,
                "the marker is not a YAML mapping".to_owned(),
            ));
        }
        if doc.pointer("/extensions/bruno/ignore").is_none() {
            // Seed the defaults Bruno writes, keeping any other
            // extensions the marker already carries.
            if doc.get("extensions").is_some_and(|v| !v.is_object())
                || doc
                    .pointer("/extensions/bruno")
                    .is_some_and(|v| !v.is_object())
            {
                return Err(unreadable(
                    &yml,
                    "extensions.bruno is not a mapping".to_owned(),
                ));
            }
            if !doc["extensions"].is_object() {
                doc["extensions"] = serde_json::json!({});
            }
            if !doc["extensions"]["bruno"].is_object() {
                doc["extensions"]["bruno"] = serde_json::json!({});
            }
            doc["extensions"]["bruno"]["ignore"] = serde_json::json!(["node_modules", ".git"]);
        }
        let Some(list) = doc
            .pointer_mut("/extensions/bruno/ignore")
            .and_then(|v| v.as_array_mut())
        else {
            return Err(unreadable(
                &yml,
                "extensions.bruno.ignore is not a list".to_owned(),
            ));
        };
        if !list.iter().any(|v| v.as_str() == Some(relative)) {
            list.push(serde_json::Value::String(relative.to_owned()));
        }
        let text = serde_yaml_bw::to_string(&doc).expect("plain data always serializes");
        return atomic_write(&yml, &text);
    }
    let json = root.join(BRUNO_JSON);
    let text =
        fs::read_to_string(&json).map_err(|e| CollectionFolderError::io("read", &json, e))?;
    let mut doc: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| unreadable(&json, format!("couldn't parse the marker: {e}")))?;
    if !doc.is_object() {
        return Err(unreadable(
            &json,
            "the marker is not a JSON object".to_owned(),
        ));
    }
    if doc.get("ignore").is_none() {
        doc["ignore"] = serde_json::json!(["node_modules", ".git"]);
    }
    let Some(list) = doc.get_mut("ignore").and_then(|v| v.as_array_mut()) else {
        return Err(unreadable(&json, "ignore is not a list".to_owned()));
    };
    if !list.iter().any(|v| v.as_str() == Some(relative)) {
        list.push(serde_json::Value::String(relative.to_owned()));
    }
    let text = serde_json::to_string_pretty(&doc).expect("plain data always serializes");
    atomic_write(&json, &text)
}

/// The empty-collection outcome for a folder that holds markers (and
/// maybe environments) but no requests yet — the project importer
/// refuses those, but a just-created collection folder is exactly that.
#[allow(clippy::too_many_lines)]
fn empty_outcome(root: &Path, files: &[(String, String)]) -> ImportOutcome {
    let name = files
        .iter()
        .find(|(path, _)| path == OPENCOLLECTION_YML)
        .and_then(|(_, text)| crate::yaml_from_str::<serde_json::Value>(text).ok())
        .and_then(|manifest| {
            manifest
                .get("info")
                .and_then(|info| info.get("name"))
                .and_then(|name| name.as_str())
                .map(str::to_owned)
        })
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            files
                .iter()
                .find(|(path, _)| path == BRUNO_JSON)
                .and_then(|(_, text)| serde_json::from_str::<serde_json::Value>(text).ok())
                .and_then(|manifest| {
                    manifest
                        .get("name")
                        .and_then(|name| name.as_str())
                        .map(str::to_owned)
                })
                .filter(|name| !name.trim().is_empty())
        })
        .unwrap_or_else(|| folder_name(root));
    let mut environments = Vec::new();
    let mut yaml_stems: BTreeSet<String> = BTreeSet::new();
    for (path, text) in files {
        if path.starts_with("environments/")
            && (path.ends_with(".yml") || path.ends_with(".yaml"))
            && let Ok(outcome) = bruno::import_yaml(text)
        {
            if let Some(stem) = Path::new(path).file_stem().and_then(|s| s.to_str()) {
                yaml_stems.insert(stem.to_owned());
            }
            for mut env in outcome.environments {
                if env.name == "Imported from Bruno"
                    && let Some(stem) = Path::new(path).file_stem().and_then(|s| s.to_str())
                {
                    stem.clone_into(&mut env.name);
                }
                env.is_active = false;
                environments.push(env);
            }
        }
    }
    for (path, text) in files {
        if path.starts_with("environments/") && path.ends_with(".bru") {
            let stem = Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if !yaml_stems.contains(stem) {
                environments.push(nyawit_formats::import::bru::environment_of(text, stem));
            }
        }
    }
    let mut collection = Collection::new(name);
    if let Some((_, text)) = files.iter().find(|(path, _)| path == OPENCOLLECTION_YML)
        && let Ok(manifest) = crate::yaml_from_str::<serde_json::Value>(text)
    {
        collection.docs = match manifest.get("docs") {
            Some(serde_json::Value::Object(map)) => map
                .get("content")
                .and_then(|c| c.as_str())
                .unwrap_or_default()
                .to_owned(),
            Some(serde_json::Value::String(docs)) => docs.clone(),
            _ => String::new(),
        };
        if let Some(info) = manifest.get("info") {
            if let Some(tags) = info.get("tags").and_then(|t| t.as_array()) {
                collection.tags = nyawit_core::domain::tags::normalize_tags(
                    tags.iter().filter_map(|t| t.as_str()),
                );
            }
            collection.description = info
                .get("description")
                .or_else(|| info.get("summary"))
                .map_or_default(|d| match d {
                    serde_json::Value::Object(map) => map
                        .get("content")
                        .and_then(|c| c.as_str())
                        .unwrap_or_default()
                        .to_owned(),
                    serde_json::Value::String(text) => text.clone(),
                    _ => String::new(),
                });
        }
    }
    // Collection variables from the root's request defaults, as the
    // project importer reads them for a folder with requests.
    if let Some((_, text)) = files.iter().find(|(path, _)| path == OPENCOLLECTION_YML)
        && let Ok(manifest) = crate::yaml_from_str::<serde_json::Value>(text)
        && let Some(variables) = manifest
            .get("request")
            .and_then(|request| request.get("variables"))
            .and_then(|variables| variables.as_array())
    {
        for variable in variables {
            let Some(var_name) = variable.get("name").and_then(|n| n.as_str()) else {
                continue;
            };
            let value = variable
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            collection
                .variables
                .insert(var_name.to_owned(), value.to_owned());
            if let Some(description) = variable.get("description").and_then(|d| d.as_str())
                && !description.is_empty()
            {
                collection
                    .variable_descriptions
                    .insert(var_name.to_owned(), description.to_owned());
            }
        }
    }
    if let Some((_, text)) = files.iter().find(|(path, _)| path == OPENCOLLECTION_YML)
        && let Ok(manifest) = crate::yaml_from_str::<serde_json::Value>(text)
    {
        let mut defaults = bruno::defaults_of(&manifest, &mut Vec::new());
        defaults.variables.clear();
        defaults.variable_descriptions.clear();
        collection.defaults = defaults;
        for name in collection.defaults.secret_variables.keys() {
            collection.variables.remove(name);
        }
    }
    ImportOutcome {
        collections: vec![ImportedCollection {
            collection,
            requests: Vec::new(),
            groups: Vec::new(),
        }],
        environments,
        warnings: Vec::new(),
        cookies: Vec::new(),
        operation_ids: Default::default(),
    }
}

/// A stable id for something in a collection folder, derived from where
/// it lives rather than generated fresh on every read: `OpenCollection`
/// files carry no Nyawit ids, but the app's tabs reference requests by id
/// (`saved_as`), so the same folder must read back with the same ids on
/// every boot. FNV-1a, formatted like the short ids elsewhere.
pub fn stable_id(seed: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in seed.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("oc-{hash:016x}")
}

/// The seed a folder's items derive their ids from: its path, as Bruno
/// identity is where a file lives.
fn root_seed(root: &Path) -> String {
    let canonical = canonical_root(root);
    let seed = canonical.to_string_lossy().replace('\\', "/");
    // Windows filesystems are case-insensitive: `C:\Api` and
    // `c:\api` are one folder and must mint one set of ids.
    #[cfg(windows)]
    let seed = seed.to_ascii_lowercase();
    seed
}

/// The id the collection in folder `root` reads back with.
pub fn collection_id(root: &Path) -> String {
    stable_id(&format!("collection:{}", root_seed(root)))
}

/// The id an environment named `name` in folder `root` reads back with.
pub fn environment_id(root: &Path, name: &str) -> String {
    stable_id(&format!("environment:{}:{name}", root_seed(root)))
}

/// The seed of the group at `chain` (group names root-first, the group
/// itself last) with same-named sibling occurrence `occurrence`.
fn group_seed(root: &Path, chain: &[String], occurrence: usize) -> String {
    let mut seed = root_seed(root);
    for (depth, name) in chain.iter().enumerate() {
        let occ = if depth + 1 == chain.len() {
            occurrence
        } else {
            0
        };
        seed = format!("{seed}/g:{name}#{occ}");
    }
    seed
}

/// The id a group at `chain` in folder `root` reads back with. Only the
/// last segment's occurrence varies; ancestors are taken as the first of
/// their name, which is how the app creates and renames groups.
pub fn group_id(root: &Path, chain: &[String], occurrence: usize) -> String {
    stable_id(&group_seed(root, chain, occurrence))
}

/// The id a request named `name` under the group at `chain` (empty for
/// the collection root) in folder `root` reads back with.
pub fn request_id(root: &Path, chain: &[String], name: &str, occurrence: usize) -> String {
    let seed = if chain.is_empty() {
        root_seed(root)
    } else {
        group_seed(root, chain, 0)
    };
    stable_id(&format!("{seed}/r:{name}#{occurrence}"))
}

/// Rewrites the importer's generated ids in `imported` to stable ones
/// from the folder path and each item's place in the tree (parents
/// before the names inside them, occurrence index for same-named
/// siblings). Environments get the same treatment by name.
fn rekey(root: &Path, imported: &mut ImportOutcome) {
    let root_seed = root_seed(root);
    for collection in &mut imported.collections {
        collection.collection.id = stable_id(&format!("collection:{root_seed}"));
        let collection_id = collection.collection.id.clone();
        walk_requests(&mut collection.requests, &root_seed, None);
        for request in &mut collection.requests {
            request.collection_id.clone_from(&collection_id);
        }
        walk_groups(&mut collection.groups, &root_seed, &collection_id, true);
        fix_request_collections(&mut collection.groups, &collection_id);
    }
    for env in &mut imported.environments {
        env.id = stable_id(&format!("environment:{root_seed}:{}", env.name));
    }
}

fn walk_groups(
    groups: &mut [ImportedGroup],
    seed: &str,
    parent_id: &str,
    parent_is_collection: bool,
) {
    let mut seen_groups: Vec<&str> = Vec::new();
    for group in groups {
        let occurrence = seen_groups.iter().filter(|n| **n == group.name).count();
        seen_groups.push(&group.name);
        let group_seed = format!("{seed}/g:{}#{occurrence}", group.name);
        group.id = stable_id(&group_seed);
        parent_id.clone_into(&mut group.parent_id);
        group.parent_is_collection = parent_is_collection;
        let stable_group_id = group.id.clone();
        walk_requests(&mut group.requests, &group_seed, Some(&stable_group_id));
        walk_groups(&mut group.groups, &group_seed, &stable_group_id, false);
    }
}

fn walk_requests(requests: &mut [SavedRequest], seed: &str, parent_group: Option<&str>) {
    let mut seen: Vec<&str> = Vec::new();
    for request in requests {
        let occurrence = seen.iter().filter(|n| **n == request.name).count();
        seen.push(&request.name);
        request.id = stable_id(&format!("{seed}/r:{}#{occurrence}", request.name));
        // The importer stamped the group id it generated; the group's
        // stable id replaces it, and the request must follow — its
        // `group_id` is how saves and history find their folder.
        if let Some(parent) = parent_group {
            request.group_id = Some(parent.to_owned());
        }
    }
}

fn fix_request_collections(groups: &mut [ImportedGroup], collection_id: &str) {
    for group in groups {
        for request in &mut group.requests {
            collection_id.clone_into(&mut request.collection_id);
        }
        fix_request_collections(&mut group.groups, collection_id);
    }
}

/// Reads the collection folder at `root` through the project importer:
/// groups, requests and environments exactly as Bruno's folder holds
/// them. A folder with markers but no requests reads as an empty
/// collection rather than an error.
pub fn read(root: &Path) -> Result<ImportOutcome> {
    if !is_collection_folder(root) {
        return Err(CollectionFolderError::NotCollectionFolder(
            root.to_path_buf(),
        ));
    }
    let state = bru_folder_state(root);
    if let Some(quarantine) = quarantine_error(root, &state) {
        return Err(quarantine);
    }
    let files = scan_folder(root)?;
    let mut extra_warnings = compatibility_warnings(root, &files);
    if let BruFolderState::Incomplete { kept_bru_files } = state {
        extra_warnings.push(format!(
            "migration incomplete: {} .bru file(s) could not be imported and stay on disk untouched ({})",
            kept_bru_files.len(),
            kept_bru_files.join(", ")
        ));
    }
    let has_requests = files.iter().any(|(path, _)| {
        ((path.ends_with(".yml") || path.ends_with(".yaml")) && path != OPENCOLLECTION_YML
            || path.ends_with(".bru"))
            && !path.starts_with("environments/")
            && !path.starts_with("scenarios/")
            && !matches!(
                Path::new(path).file_name().and_then(|n| n.to_str()),
                Some("folder.yml" | "folder.yaml" | "folder.bru" | "collection.bru")
            )
    });
    if !has_requests {
        let mut outcome = empty_outcome(root, &files);
        outcome.warnings.extend(extra_warnings);
        rekey(root, &mut outcome);
        capture_baseline(root, None);
        return Ok(outcome);
    }
    let mut outcome = import_project(&files).map_err(|why| CollectionFolderError::Unreadable {
        path: root.display().to_string(),
        why,
    })?;
    outcome.warnings.extend(extra_warnings);
    rekey(root, &mut outcome);
    capture_baseline(root, None);
    Ok(outcome)
}

/// A shallow read of a collection folder: the manifest and environments
/// in full, the root requests as stubs, and the first-level folders as
/// group stubs whose children are not loaded yet. This is the lazy-load
/// entry point: opening a large collection costs one directory listing
/// plus a light metadata scan of the root request files, not a parse of
/// every request in the tree.
#[derive(Debug, Clone)]
pub struct ShallowRead {
    /// The collection (name and variables from the manifest), its root
    /// request stubs, its first-level group stubs (empty children), and
    /// the environments in full. Ids are the stable ids [`read`] gives
    /// the same items.
    pub outcome: ImportOutcome,
    /// Ids of the group stubs in `outcome` whose children are not
    /// loaded; [`read_level`] loads one such folder at a time.
    pub unloaded_groups: Vec<String>,
    /// Ids of the root request stubs in `outcome`: name, method, URL and
    /// example names are real, everything else is default until
    /// [`read_request_full`] loads the request.
    pub stub_requests: Vec<String>,
    /// Request id to the relative path of its source file in the folder
    /// (`login.yml` at the root), for every stub in `stub_requests`.
    /// The source file's name need not be the slug of the request name,
    /// so a scoped write preserves these paths (see [`write_scoped`]).
    pub stub_paths: HashMap<String, String>,
    /// A legacy `.bru` folder with no `opencollection.yml` yet: the
    /// migration case, where the caller may prefer a full [`read`] and
    /// a migrating [`write`] over lazy loading.
    pub legacy_bru: bool,
}

/// One directory level of a collection folder, lazily read: the direct
/// child folders as group stubs and the direct child requests as stubs.
#[derive(Debug, Clone)]
pub struct LazyLevel {
    /// Child folder stubs, in display order (folder `seq` when the
    /// folder carries one, then name), children not loaded.
    pub groups: Vec<Group>,
    /// Child request stubs in `seq`/name order, with the stable ids
    /// [`read`] gives the same requests.
    pub requests: Vec<SavedRequest>,
    /// Ids of `groups`, whose children are not loaded yet.
    pub unloaded_groups: Vec<String>,
    /// Ids of `requests`, which are stubs until [`read_request_full`].
    pub stub_requests: Vec<String>,
    /// Request id to the relative path of its source file in the
    /// collection folder (for example `04-auth/login.yml`).
    pub stub_paths: HashMap<String, String>,
    /// Files this level skipped and why (oversized, escaping
    /// symlink): reported, never silently dropped.
    pub warnings: Vec<String>,
}

/// The search-index metadata of one request in a collection folder,
/// from the same light scan the stubs use: no body, auth or headers
/// are parsed to produce it.
#[derive(Debug, Clone)]
pub struct RequestMeta {
    /// The stable id [`read`] gives this request.
    pub id: String,
    /// Folder names from the collection root down to the request's
    /// folder, root-first; empty for a root request.
    pub chain: Vec<String>,
    pub name: String,
    /// The HTTP method as written on the wire (`GET`, `POST`, …).
    pub method: String,
    /// The URL as written in the file; query params declared beside it
    /// are not reconciled into it until the request loads in full.
    pub url: String,
    /// Which request of this name in its folder this is, in `seq`/name
    /// order — the occurrence [`read_request_full`] takes.
    pub occurrence: usize,
}

/// Whether `root` is a legacy `.bru` collection folder (see
/// [`bru_folder_state`]). The app asks before opening one: `.bru` is not
/// a format it opens any more, only one it migrates to YAML with the
/// user's consent.
pub fn is_legacy_bru_folder(root: &Path) -> bool {
    // A mixed folder gates exactly like a legacy one in the CLI,
    // MCP and the app's migration dialog: it must be resolved
    // before anything reads or writes it as plain YAML.
    matches!(
        bru_folder_state(root),
        BruFolderState::Legacy | BruFolderState::Mixed { .. }
    )
}

/// What a legacy `.bru` folder holds, counted from directory entries
/// alone — no file is read, nothing is changed. The migration dialog
/// shows these numbers before the user decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BruFolderInfo {
    pub root: PathBuf,
    /// Every `.bru` file in the folder, environments and
    /// `folder.bru`/`collection.bru` included.
    pub bru_files: usize,
    /// `.bru` request files (not environments, not folder/collection
    /// metadata).
    pub request_files: usize,
    /// `.bru` files under `environments/`.
    pub environment_files: usize,
    /// The folder also carries `opencollection.yml`: a mixed,
    /// quarantined folder rather than a plain legacy one.
    pub mixed: bool,
}

/// Counts the `.bru` files of the legacy folder at `root`, or `None`
/// when it is not a legacy `.bru` folder at all. One directory walk
/// both decides the folder's format state and counts its files.
pub fn legacy_bru_info(root: &Path) -> Option<BruFolderInfo> {
    let bru = bru_files_relative(root);
    if bru.is_empty() {
        return None;
    }
    let mixed = if root.join(OPENCOLLECTION_YML).is_file() {
        let kept = kept_bru_files(root);
        if !bru.iter().any(|file| !kept.contains(file)) {
            // Migrated, with only recorded `.bru` files kept: not legacy.
            return None;
        }
        true
    } else {
        false
    };
    let mut info = BruFolderInfo {
        root: root.to_path_buf(),
        bru_files: bru.len(),
        request_files: 0,
        environment_files: 0,
        mixed,
    };
    for relative in &bru {
        if relative.starts_with("environments") {
            info.environment_files += 1;
        } else {
            let name = relative.rsplit('/').next().unwrap_or(relative.as_str());
            if !matches!(name, "collection.bru" | "folder.bru") {
                info.request_files += 1;
            }
        }
    }
    Some(info)
}

/// One stage of a `.bru` → YAML migration, for the loading dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BruMigrationStage {
    /// Counting the `.bru` files.
    Scanning,
    /// Reading and parsing the whole collection.
    Reading,
    /// Copying the `.bru` files to the backup folder the user asked for.
    BackingUp,
    /// Writing the YAML tree, one file at a time.
    WritingYaml,
    /// Removing the `.bru` files the YAML tree replaces.
    RemovingBru,
    /// Reading the migrated folder back to prove it opens as YAML.
    Verifying,
}

/// A migration progress report: the stage, how many of its files are
/// done, and the file just handled (relative to the folder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BruMigrationProgress {
    pub stage: BruMigrationStage,
    pub done: usize,
    pub total: usize,
    pub current: String,
}

/// What a finished `.bru` → YAML migration did.
#[derive(Debug, Clone)]
pub struct BruMigrationReport {
    pub requests: usize,
    pub folders: usize,
    pub environments: usize,
    /// YAML files the tree holds after the migration.
    pub yaml_files: usize,
    /// `.bru` files removed.
    pub bru_files_removed: usize,
    /// The environments as read from the `.bru` files, secret values
    /// included: the YAML write blanks secret values out of the
    /// folder (Bruno keeps them in local app data), so the caller
    /// stores these locally instead of losing them.
    pub environments_read: Vec<AppEnvironment>,
    /// What the importer could not read (a broken or unsupported
    /// file): those files stay on disk untouched — the write never
    /// removes a file it did not load — and the caller surfaces
    /// these instead of reporting a clean migration.
    pub warnings: Vec<String>,
    /// Where the `.bru` files were backed up before migration, when
    /// the user chose to keep a backup; `None` when they declined.
    pub backup_path: Option<PathBuf>,
    /// Files copied into the backup folder.
    pub backup_files: usize,
    /// Every `.bru` file was migrated; `false` when some stay on
    /// disk (see `kept_bru_files`), recorded persistently in
    /// `.nyawit/migration-status.json`.
    pub complete: bool,
    /// `.bru` files left on disk untouched because the importer
    /// could not read them.
    pub kept_bru_files: Vec<String>,
}

/// Migrates the legacy `.bru` folder at `root` to `OpenCollection`
/// YAML in place, transactionally: the YAML tree is rendered into a
/// staging folder under `.nyawit/`, verified by a full read-back,
/// journaled, swapped in (marker last), the `.bru` files it
/// replaces removed, and the folder read back in full and counted
/// before the journal is dropped. A failure or cancel before the
/// swap rolls the folder back byte-for-byte; a crash after it is
/// resumed from the journal on the next migration call. `.bru`
/// files the importer cannot read stay on disk, recorded in
/// `.nyawit/migration-status.json`, and the report says the
/// migration is incomplete. `bruno.json` is left in place, as
/// Bruno's own migration leaves it. A folder that is not legacy
/// `.bru` is a no-op report of zeroes; a mixed YAML+`.bru` folder
/// without a journal is quarantined and refused.
///
/// This changes the folder on disk: callers ask the user first and
/// never run it on a folder the user refused to migrate.
pub fn migrate_legacy_bru(
    root: &Path,
    progress: &mut dyn FnMut(BruMigrationProgress),
) -> Result<BruMigrationReport> {
    let never = std::sync::atomic::AtomicBool::new(false);
    migrate_legacy_bru_cancellable(root, &never, progress)
}

/// Same as [`migrate_legacy_bru`], honouring `cancel` at every
/// stage, including the write and removal phases: cancelling
/// before the swap rolls back; cancelling during removal stops
/// removing and leaves a journal the next call resumes from.
pub fn migrate_legacy_bru_cancellable(
    root: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(BruMigrationProgress),
) -> Result<BruMigrationReport> {
    migrate_legacy_bru_with_backup(root, false, cancel, progress)
}

/// Same as [`migrate_legacy_bru_cancellable`], with the user's backup
/// choice: when `backup` is true the `.bru` files (and `bruno.json`)
/// are copied to a timestamped backup folder inside `.nyawit/`
/// before anything is written — `.gitignore` is made to cover
/// `.nyawit/` first and the backup is owner-private, so the
/// plaintext copy can never ride an add-everything commit. A
/// backup that cannot be made fails the migration before the
/// folder is touched.
#[allow(clippy::too_many_lines)]
pub fn migrate_legacy_bru_with_backup(
    root: &Path,
    backup: bool,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(BruMigrationProgress),
) -> Result<BruMigrationReport> {
    let cancelled = || CollectionFolderError::Unreadable {
        path: root.display().to_string(),
        why: "migration cancelled".to_owned(),
    };
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(cancelled());
    }
    // A journal from a crashed/cancelled migration resumes first,
    // whatever state the folder is in now.
    if root.join(MIGRATION_JOURNAL).is_file() {
        let mut on_file = |relative: &str, is_removal: bool| {
            progress(BruMigrationProgress {
                stage: if is_removal {
                    BruMigrationStage::RemovingBru
                } else {
                    BruMigrationStage::WritingYaml
                },
                done: 0,
                total: 0,
                current: relative.to_owned(),
            });
        };
        if let Some(outcome) = resume_migration_journal(root, cancel, Some(&mut on_file))? {
            let read_back = read(root)?;
            let imported = read_back.collections.first();
            return Ok(BruMigrationReport {
                requests: imported.map_or(0, |c| c.all_requests().len()),
                folders: imported.map_or(0, |c| c.all_groups().len()),
                environments: read_back.environments.len(),
                yaml_files: outcome.written,
                bru_files_removed: outcome.removed,
                environments_read: read_back.environments,
                warnings: outcome.warnings,
                backup_path: None,
                backup_files: 0,
                complete: outcome.kept_bru_files.is_empty(),
                kept_bru_files: outcome.kept_bru_files,
            });
        }
        // The journal rolled a staged-but-unswapped migration back;
        // fall through and migrate fresh.
    }
    match bru_folder_state(root) {
        BruFolderState::Yaml => {
            return Ok(BruMigrationReport {
                requests: 0,
                folders: 0,
                environments: 0,
                yaml_files: 0,
                bru_files_removed: 0,
                environments_read: Vec::new(),
                warnings: Vec::new(),
                backup_path: None,
                backup_files: 0,
                complete: true,
                kept_bru_files: Vec::new(),
            });
        }
        BruFolderState::Incomplete { kept_bru_files } => {
            return Ok(BruMigrationReport {
                requests: 0,
                folders: 0,
                environments: 0,
                yaml_files: 0,
                bru_files_removed: 0,
                environments_read: Vec::new(),
                warnings: vec![format!(
                    "migration incomplete: {} .bru file(s) stay on disk untouched ({})",
                    kept_bru_files.len(),
                    kept_bru_files.join(", ")
                )],
                backup_path: None,
                backup_files: 0,
                complete: false,
                kept_bru_files,
            });
        }
        BruFolderState::Mixed { .. } => {
            return Err(mixed_quarantine(root).expect("mixed state quarantines"));
        }
        BruFolderState::Legacy => {}
    }
    let info = legacy_bru_info(root).expect("legacy state has info");
    progress(BruMigrationProgress {
        stage: BruMigrationStage::Scanning,
        done: info.bru_files,
        total: info.bru_files,
        current: String::new(),
    });
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(cancelled());
    }
    let outcome = read(root)?;
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(cancelled());
    }
    let mut warnings = outcome.warnings.clone();
    let imported = outcome.collections.into_iter().next().ok_or_else(|| {
        CollectionFolderError::Unreadable {
            path: root.display().to_string(),
            why: "no collection in the folder".to_owned(),
        }
    })?;
    let requests: Vec<SavedRequest> = imported.all_requests().into_iter().cloned().collect();
    let groups: Vec<Group> = imported.all_groups().into_iter().map(Group::from).collect();
    progress(BruMigrationProgress {
        stage: BruMigrationStage::Reading,
        done: requests.len(),
        total: requests.len(),
        current: String::new(),
    });
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(cancelled());
    }
    let (backup_path, backup_files) = if backup {
        let (path, files) = backup_bru_files(root, info.bru_files, cancel, progress)?;
        (Some(path), files)
    } else {
        (None, 0)
    };
    let tree = render_tree(
        root,
        &imported.collection,
        &groups,
        &requests,
        Some(&outcome.environments),
        ExportOptions {
            include_secrets: true,
        },
    )?;
    let secret_files = secret_files_in_tree(
        &tree,
        ExportOptions {
            include_secrets: true,
        },
    );
    if !secret_files.is_empty() {
        warnings.push(format!(
            "literal auth secrets are stored in plaintext in {} — do not commit or push them; use {{{{variables}}}} with secret environment values instead",
            secret_files.join(", ")
        ));
    }
    let yaml_total = tree.len();
    let mut written = 0usize;
    let mut removed = 0usize;
    let outcome_replace = {
        let mut on_file = |relative: &str, is_removal: bool| {
            if is_removal {
                removed += 1;
                progress(BruMigrationProgress {
                    stage: BruMigrationStage::RemovingBru,
                    done: removed,
                    total: info.bru_files,
                    current: relative.to_owned(),
                });
            } else {
                written += 1;
                progress(BruMigrationProgress {
                    stage: BruMigrationStage::WritingYaml,
                    done: written.min(yaml_total),
                    total: yaml_total,
                    current: relative.to_owned(),
                });
            }
        };
        transactional_bru_replace_expected(
            root,
            &tree,
            cancel,
            Some(&mut on_file),
            Some((requests.len(), groups.len(), outcome.environments.len())),
        )?
    };
    warnings.extend(outcome_replace.warnings.clone());
    progress(BruMigrationProgress {
        stage: BruMigrationStage::Verifying,
        done: requests.len(),
        total: requests.len(),
        current: String::new(),
    });
    capture_baseline(root, None);
    Ok(BruMigrationReport {
        requests: requests.len(),
        folders: groups.len(),
        environments: outcome.environments.len(),
        yaml_files: outcome_replace.written,
        bru_files_removed: outcome_replace.removed,
        environments_read: outcome.environments,
        warnings,
        backup_path,
        backup_files,
        complete: outcome_replace.kept_bru_files.is_empty(),
        kept_bru_files: outcome_replace.kept_bru_files,
    })
}

/// What one transactional `.bru` replacement did.
struct BruReplaceOutcome {
    written: usize,
    removed: usize,
    kept_bru_files: Vec<String>,
    warnings: Vec<String>,
}

fn unique_suffix() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn transactional_bru_replace(
    root: &Path,
    tree: &[(String, String)],
    cancel: &std::sync::atomic::AtomicBool,
    progress: Option<&mut WriteProgress<'_>>,
) -> Result<BruReplaceOutcome> {
    transactional_bru_replace_expected(root, tree, cancel, progress, None)
}

/// The staging/journal/swap transaction behind migration and a
/// legacy save. See [`migrate_legacy_bru`] for the contract.
#[allow(clippy::too_many_lines)]
fn transactional_bru_replace_expected(
    root: &Path,
    tree: &[(String, String)],
    cancel: &std::sync::atomic::AtomicBool,
    mut progress: Option<&mut WriteProgress<'_>>,
    expected: Option<(usize, usize, usize)>,
) -> Result<BruReplaceOutcome> {
    let cancelled = || CollectionFolderError::Unreadable {
        path: root.display().to_string(),
        why: "migration cancelled; the folder was rolled back".to_owned(),
    };
    if let Some(outcome) = resume_migration_journal(root, cancel, progress.as_deref_mut())? {
        return Ok(outcome);
    }
    ensure_gitignore_entries(root, &[".nyawit/", ".env*"])?;
    let tree_has_envs = tree
        .iter()
        .any(|(path, _)| path.starts_with("environments/"));
    let mut removable: Vec<String> = Vec::new();
    let mut kept: Vec<String> = Vec::new();
    for relative in bru_files_relative(root) {
        let is_env = relative.starts_with("environments/");
        // A file the importer could not read is never deleted;
        // environment files only go when the tree carries their
        // YAML replacements.
        if (is_env && !tree_has_envs) || !is_managed_file(&root.join(&relative), &relative) {
            kept.push(relative);
        } else {
            removable.push(relative);
        }
    }
    let suffix = unique_suffix();
    let staging_rel = format!(".nyawit/migration-staging-{suffix}");
    let rollback_rel = format!(".nyawit/migration-rollback-{suffix}");
    let staging = root.join(&staging_rel);
    let rollback_dir = root.join(&rollback_rel);
    let cleanup = |root: &Path| {
        let _ = fs::remove_dir_all(root.join(&staging_rel));
        let _ = fs::remove_dir_all(root.join(&rollback_rel));
        let _ = fs::remove_file(root.join(MIGRATION_JOURNAL));
        // Drop the state dir too when nothing (a backup) remains in it.
        let _ = fs::remove_dir(root.join(".nyawit"));
    };
    // Stage and verify the whole tree before touching the folder.
    let stage = (|| -> Result<()> {
        fs::create_dir_all(&staging)
            .map_err(|e| CollectionFolderError::io("create", &staging, e))?;
        make_private(&root.join(".nyawit"), true);
        make_private(&staging, true);
        for (relative, text) in tree {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(cancelled());
            }
            let path = staging.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| CollectionFolderError::io("create", parent, e))?;
            }
            atomic_write(&path, text)?;
        }
        // Full read-back of the staged tree: it must open as YAML
        // and hold the counts the caller expects.
        let staged = read(&staging)?;
        if let Some((want_requests, want_groups, want_envs)) = expected {
            let imported = staged.collections.first();
            let got = (
                imported.map_or(0, |c| c.all_requests().len()),
                imported.map_or(0, |c| c.all_groups().len()),
                staged.environments.len(),
            );
            if got != (want_requests, want_groups, want_envs) {
                return Err(CollectionFolderError::Unreadable {
                    path: root.display().to_string(),
                    why: format!(
                        "staged migration holds {} requests, {} folders, {} environments; expected {want_requests}, {want_groups}, {want_envs} — nothing was changed",
                        got.0, got.1, got.2
                    ),
                });
            }
        }
        Ok(())
    })();
    if let Err(e) = stage {
        cleanup(root);
        return Err(e);
    }
    // Rollback copies: every file the swap overwrites and every
    // `.bru` file it removes, so any later failure restores the
    // folder byte-for-byte.
    let existed: BTreeMap<String, bool> = tree
        .iter()
        .map(|(relative, _)| (relative.clone(), root.join(relative).is_file()))
        .collect();
    let journal = |state: &str| {
        serde_json::json!({
            "version": 1,
            "state": state,
            "staging": staging_rel,
            "rollback": rollback_rel,
            "tree": tree.iter().map(|(relative, text)| serde_json::json!({
                "path": relative,
                "hash": content_hash(text.as_bytes()),
                "existed": existed[relative],
            })).collect::<Vec<_>>(),
            "bru": removable,
            "kept": kept,
            "expected": expected.map(|(r, g, e)| serde_json::json!([r, g, e])),
        })
        .to_string()
    };
    let prepare = (|| -> Result<()> {
        fs::create_dir_all(&rollback_dir)
            .map_err(|e| CollectionFolderError::io("create", &rollback_dir, e))?;
        make_private(&rollback_dir, true);
        for (relative, _) in tree {
            if existed[relative] {
                let to = rollback_dir.join("tree").join(relative);
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| CollectionFolderError::io("create", parent, e))?;
                }
                let bytes = fs::read(root.join(relative))
                    .map_err(|e| CollectionFolderError::io("read", &root.join(relative), e))?;
                atomic_write_bytes(&to, &bytes)?;
                make_private(&to, false);
            }
        }
        for relative in &removable {
            let from = root.join(relative);
            let inside = fs::canonicalize(&from)
                .is_ok_and(|canonical| strip_verbatim(canonical).starts_with(canonical_root(root)));
            if !inside {
                return Err(CollectionFolderError::Unreadable {
                    path: from.display().to_string(),
                    why: "a .bru symlink points outside the collection; refusing to migrate through it"
                        .to_owned(),
                });
            }
            let to = rollback_dir.join("bru").join(relative);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| CollectionFolderError::io("create", parent, e))?;
            }
            let bytes = fs::read(&from).map_err(|e| CollectionFolderError::io("read", &from, e))?;
            atomic_write_bytes(&to, &bytes)?;
            make_private(&to, false);
        }
        let journal_path = root.join(MIGRATION_JOURNAL);
        atomic_write(&journal_path, &journal("staged"))?;
        make_private(&journal_path, false);
        Ok(())
    })();
    if let Err(e) = prepare {
        cleanup(root);
        return Err(e);
    }
    let rollback_swap = |root: &Path| {
        for (relative, _) in tree {
            let path = root.join(relative);
            if existed[relative] {
                if let Ok(bytes) = fs::read(rollback_dir.join("tree").join(relative)) {
                    let _ = atomic_write_bytes(&path, &bytes);
                }
            } else {
                let _ = fs::remove_file(&path);
                prune_empty_dirs(
                    path.parent()
                        .map_or_else(|| root.to_path_buf(), Path::to_path_buf),
                    root,
                    None,
                );
            }
        }
        for relative in &removable {
            let path = root.join(relative);
            if !path.exists()
                && let Ok(bytes) = fs::read(rollback_dir.join("bru").join(relative))
            {
                if let Some(parent) = path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = atomic_write_bytes(&path, &bytes);
            }
        }
    };
    // Swap: every YAML file, the marker last, so the folder reads
    // as legacy until the tree is whole. Cancel/error rolls back.
    let mut ordered: Vec<&(String, String)> = tree.iter().collect();
    ordered.sort_by_key(|(relative, _)| relative == OPENCOLLECTION_YML);
    let mut written = 0usize;
    let swap = (|| -> Result<()> {
        for (relative, text) in &ordered {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(cancelled());
            }
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| CollectionFolderError::io("create", parent, e))?;
            }
            atomic_write(&path, text)?;
            written += 1;
            if let Some(progress) = progress.as_deref_mut() {
                progress(relative, false);
            }
        }
        atomic_write(&root.join(MIGRATION_JOURNAL), &journal("swapped"))?;
        Ok(())
    })();
    if let Err(e) = swap {
        rollback_swap(root);
        cleanup(root);
        return Err(e);
    }
    // Remove the replaced `.bru` files. A cancel here stops
    // removing and leaves the journal: the next migration call
    // resumes exactly here instead of finding a mixed folder.
    let mut removed = 0usize;
    for relative in &removable {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            let _ = atomic_write(&root.join(MIGRATION_JOURNAL), &journal("removing"));
            return Err(CollectionFolderError::Unreadable {
                path: root.display().to_string(),
                why: "migration cancelled during .bru removal; run migration again to resume from the journal"
                    .to_owned(),
            });
        }
        let path = root.join(relative);
        match fs::remove_file(&path) {
            Ok(()) => {
                removed += 1;
                if let Some(progress) = progress.as_deref_mut() {
                    progress(relative, true);
                }
                prune_empty_dirs(
                    path.parent()
                        .map_or_else(|| root.to_path_buf(), Path::to_path_buf),
                    root,
                    None,
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                let _ = atomic_write(&root.join(MIGRATION_JOURNAL), &journal("removing"));
                return Err(CollectionFolderError::io("remove", &path, e));
            }
        }
    }
    // Full read-back and count check before the journal drops: a
    // mismatch rolls everything back, `.bru` files included.
    let verify = (|| -> Result<()> {
        // Kept files are recorded first, so the read-back does not
        // quarantine the folder for the files we chose to keep.
        write_migration_status(root, &kept)?;
        let read_back = read(root)?;
        if let Some((want_requests, want_groups, want_envs)) = expected {
            let imported = read_back.collections.first();
            let got = (
                imported.map_or(0, |c| c.all_requests().len()),
                imported.map_or(0, |c| c.all_groups().len()),
                read_back.environments.len(),
            );
            if got != (want_requests, want_groups, want_envs) {
                return Err(CollectionFolderError::Unreadable {
                    path: root.display().to_string(),
                    why: format!(
                        "migrated folder holds {} requests, {} folders, {} environments; expected {want_requests}, {want_groups}, {want_envs} — rolled back",
                        got.0, got.1, got.2
                    ),
                });
            }
        }
        Ok(())
    })();
    if let Err(e) = verify {
        rollback_swap(root);
        let _ = fs::remove_file(root.join(MIGRATION_STATUS));
        cleanup(root);
        return Err(e);
    }
    cleanup(root);
    let warnings = if kept.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "migration incomplete: {} .bru file(s) could not be imported and stay on disk untouched ({})",
            kept.len(),
            kept.join(", ")
        )]
    };
    Ok(BruReplaceOutcome {
        written,
        removed,
        kept_bru_files: kept,
        warnings,
    })
}

/// Records (or clears, when `kept` is empty) the persistent
/// incomplete-migration status.
fn write_migration_status(root: &Path, kept: &[String]) -> Result<()> {
    let path = root.join(MIGRATION_STATUS);
    if kept.is_empty() {
        let _ = fs::remove_file(&path);
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| CollectionFolderError::io("create", parent, e))?;
        make_private(parent, true);
    }
    let text = serde_json::json!({
        "complete": false,
        "kept_bru_files": kept,
    })
    .to_string();
    atomic_write(&path, &text)?;
    make_private(&path, false);
    Ok(())
}

/// Resumes or rolls back a journaled migration. `Ok(Some(outcome))`
/// when a swapped migration was finished; `Ok(None)` when there is
/// no journal, or a staged one was rolled back and the caller
/// should migrate fresh.
#[allow(clippy::too_many_lines)] // resume or roll back, every journal state
fn resume_migration_journal(
    root: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    mut progress: Option<&mut WriteProgress<'_>>,
) -> Result<Option<BruReplaceOutcome>> {
    let journal_path = root.join(MIGRATION_JOURNAL);
    let Ok(text) = fs::read_to_string(&journal_path) else {
        return Ok(None);
    };
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Err(CollectionFolderError::Unreadable {
            path: journal_path.display().to_string(),
            why: "the migration journal does not parse; resolve the folder by hand".to_owned(),
        });
    };
    let staging_rel = doc
        .get("staging")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned();
    let rollback_rel = doc
        .get("rollback")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned();
    // Journal paths must stay inside `.nyawit/`: a planted journal
    // must not aim the resume at arbitrary files.
    for rel in [&staging_rel, &rollback_rel] {
        if !rel.starts_with(".nyawit/migration-") || rel.contains("..") {
            return Err(CollectionFolderError::Unreadable {
                path: journal_path.display().to_string(),
                why: "the migration journal points outside .nyawit; refusing to resume it"
                    .to_owned(),
            });
        }
    }
    let staging = root.join(&staging_rel);
    let rollback_dir = root.join(&rollback_rel);
    let tree_entries: Vec<(String, String, bool)> = doc
        .get("tree")
        .and_then(|v| v.as_array())
        .map_or_else(Vec::new, |list| {
            list.iter()
                .filter_map(|entry| {
                    Some((
                        entry.get("path")?.as_str()?.to_owned(),
                        entry.get("hash")?.as_str()?.to_owned(),
                        entry.get("existed")?.as_bool()?,
                    ))
                })
                .collect()
        });
    let bru: Vec<String> =
        doc.get("bru")
            .and_then(|v| v.as_array())
            .map_or_else(Vec::new, |list| {
                list.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            });
    let kept: Vec<String> =
        doc.get("kept")
            .and_then(|v| v.as_array())
            .map_or_else(Vec::new, |list| {
                list.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            });
    let state = doc.get("state").and_then(|v| v.as_str()).unwrap_or("");
    let cleanup = |root: &Path| {
        let _ = fs::remove_dir_all(&staging);
        let _ = fs::remove_dir_all(&rollback_dir);
        let _ = fs::remove_file(root.join(MIGRATION_JOURNAL));
        // Drop the state dir too when nothing (a backup) remains in it.
        let _ = fs::remove_dir(root.join(".nyawit"));
    };
    if state == "staged" {
        // The swap never finished: restore overwritten files,
        // remove created ones, drop the journal, migrate fresh.
        for (relative, _, existed) in &tree_entries {
            let path = root.join(relative);
            if *existed {
                if let Ok(bytes) = fs::read(rollback_dir.join("tree").join(relative)) {
                    let _ = atomic_write_bytes(&path, &bytes);
                }
            } else if fs::read(&path).is_ok_and(|bytes| {
                content_hash(&bytes) == tree_entries_hash(&tree_entries, relative)
            }) {
                let _ = fs::remove_file(&path);
            }
        }
        cleanup(root);
        return Ok(None);
    }
    // Swapped/removing: rewrite any tree file that does not match
    // its journal hash from staging, remove the remaining `.bru`
    // files, verify, and finish.
    let mut written = 0usize;
    for (relative, hash, _) in &tree_entries {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(CollectionFolderError::Unreadable {
                path: root.display().to_string(),
                why: "migration resume cancelled; the journal stays for the next attempt"
                    .to_owned(),
            });
        }
        let path = root.join(relative);
        let current_ok = fs::read(&path).is_ok_and(|bytes| content_hash(&bytes) == *hash);
        if !current_ok {
            let bytes = fs::read(staging.join(relative))
                .map_err(|e| CollectionFolderError::io("read", &staging.join(relative), e))?;
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| CollectionFolderError::io("create", parent, e))?;
            }
            atomic_write_bytes(&path, &bytes)?;
            written += 1;
            if let Some(progress) = progress.as_deref_mut() {
                progress(relative, false);
            }
        }
    }
    let mut removed = 0usize;
    for relative in &bru {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(CollectionFolderError::Unreadable {
                path: root.display().to_string(),
                why: "migration resume cancelled; the journal stays for the next attempt"
                    .to_owned(),
            });
        }
        match fs::remove_file(root.join(relative)) {
            Ok(()) => {
                removed += 1;
                if let Some(progress) = progress.as_deref_mut() {
                    progress(relative, true);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(CollectionFolderError::io("remove", &root.join(relative), e)),
        }
    }
    write_migration_status(root, &kept)?;
    read(root)?;
    cleanup(root);
    let warnings = if kept.is_empty() {
        vec!["resumed and finished an interrupted .bru migration".to_owned()]
    } else {
        vec![format!(
            "resumed an interrupted .bru migration; {} .bru file(s) stay on disk untouched ({})",
            kept.len(),
            kept.join(", ")
        )]
    };
    Ok(Some(BruReplaceOutcome {
        written,
        removed,
        kept_bru_files: kept,
        warnings,
    }))
}

fn tree_entries_hash(entries: &[(String, String, bool)], relative: &str) -> String {
    entries
        .iter()
        .find(|(path, _, _)| path == relative)
        .map_or_else(String::new, |(_, hash, _)| hash.clone())
}

/// Copies every `.bru` file under `root` (plus the root `bruno.json`)
/// into a timestamped backup folder inside `.nyawit/`, preserving
/// relative paths. `.gitignore` covers `.nyawit/` before the first
/// byte is copied and the backup is owner-private: it holds
/// plaintext credentials and must never be committed. Returns the
/// backup folder and how many files it holds.
fn backup_bru_files(
    root: &Path,
    bru_total: usize,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(BruMigrationProgress),
) -> Result<(PathBuf, usize)> {
    ensure_gitignore_entries(root, &[".nyawit/", ".env*"])?;
    let files = bru_files_relative(root);
    // A symlinked `.bru` file leaving the collection would copy a
    // foreign file into the backup (and migration would later
    // delete the link): refuse before copying anything.
    for relative in &files {
        let from = root.join(relative);
        let inside = fs::canonicalize(&from)
            .is_ok_and(|canonical| strip_verbatim(canonical).starts_with(canonical_root(root)));
        if !inside {
            return Err(CollectionFolderError::Unreadable {
                path: from.display().to_string(),
                why: "a .bru symlink points outside the collection; refusing to back up or migrate through it"
                    .to_owned(),
            });
        }
    }
    let marker = root.join(BRUNO_JSON);
    let total = files.len() + usize::from(marker.is_file());
    let dest = backup_destination(root);
    let io_err =
        |action: &'static str, path: &Path, source: std::io::Error| CollectionFolderError::Io {
            action,
            path: path.display().to_string(),
            source,
        };
    fs::create_dir_all(&dest).map_err(|e| io_err("create the backup folder", &dest, e))?;
    make_private(&root.join(".nyawit"), true);
    make_private(&dest, true);
    let mut copied = 0usize;
    let mut copy_one = |from: &Path, relative: &Path| -> Result<()> {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(CollectionFolderError::Unreadable {
                path: root.display().to_string(),
                why: "migration cancelled".to_owned(),
            });
        }
        let to = dest.join(relative);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| io_err("create a backup subfolder", parent, e))?;
            make_private(parent, true);
        }
        let bytes = fs::read(from).map_err(|e| io_err("back up", from, e))?;
        atomic_write_bytes(&to, &bytes)?;
        make_private(&to, false);
        copied += 1;
        progress(BruMigrationProgress {
            stage: BruMigrationStage::BackingUp,
            done: copied,
            total: total.max(bru_total),
            current: relative.display().to_string(),
        });
        Ok(())
    };
    let result = (|| -> Result<()> {
        if marker.is_file() {
            copy_one(&marker, Path::new(BRUNO_JSON))?;
        }
        for relative in &files {
            copy_one(&root.join(relative), Path::new(relative))?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        // A half-made backup must not masquerade as a complete one.
        let _ = fs::remove_dir_all(&dest);
        return Err(e);
    }
    Ok((dest, copied))
}

/// `<root>/.nyawit/bru-backup-YYYYMMDD-HHMMSS`: inside the folder's
/// own local-state directory, which scanning always skips and
/// `.gitignore` now always covers, so the backup itself is never
/// detected as a legacy collection and never committed. A numeric
/// suffix is added when that name is already taken.
fn backup_destination(root: &Path) -> PathBuf {
    let stamp = backup_stamp();
    let parent = root.join(".nyawit");
    let mut dest = parent.join(format!("bru-backup-{stamp}"));
    let mut suffix = 2;
    while dest.exists() {
        dest = parent.join(format!("bru-backup-{stamp}-{suffix}"));
        suffix += 1;
    }
    dest
}

fn backup_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let day_secs = secs % 86_400;
    // Civil-from-days (Howard Hinnant's algorithm), UTC.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        day_secs / 3600,
        (day_secs % 3600) / 60,
        day_secs % 60
    )
}

/// A chain segment the app may hand back: one directory name, never a
/// path. Anything else is refused rather than resolved outside `root`.
fn valid_chain(chain: &[String]) -> bool {
    chain.iter().all(|segment| {
        !segment.is_empty() && segment != "." && segment != ".." && !segment.contains(['/', '\\'])
    })
}

fn chain_dir(root: &Path, chain: &[String]) -> PathBuf {
    let mut dir = root.to_path_buf();
    for segment in chain {
        dir.push(segment);
    }
    dir
}

/// One request file as the light scan sees it, before ids are stamped.
struct StubFile {
    name: String,
    method: HttpMethod,
    url: String,
    /// The ordering key the full importer sorts siblings by: YAML
    /// `(seq - 1).max(0)` with a missing `seq` as 0, `.bru` the raw
    /// `meta.seq` with a missing one last.
    seq_key: i64,
    example_names: Vec<String>,
    /// `info.tags` / `meta` tags, so tag filters work on stubs too.
    tags: Vec<String>,
    path: PathBuf,
    rel_path: String,
}

/// One request of a scanned directory, in display order.
struct ScannedRequest {
    id: String,
    occurrence: usize,
    sort_order: i64,
    stub: StubFile,
}

/// One child folder of a scanned directory, in display order.
struct ScannedGroup {
    id: String,
    name: String,
    display_name: String,
    sort_order: i64,
    docs: String,
    description: String,
    tags: Vec<String>,
    defaults: nyawit_core::domain::collection::CollectionDefaults,
}

struct DirScan {
    groups: Vec<ScannedGroup>,
    requests: Vec<ScannedRequest>,
    /// Files skipped with a reason (oversized, escaping symlink):
    /// a lazy listing reports these instead of hiding a request a
    /// later save could delete as stale.
    skipped: Vec<String>,
}

/// A request file past this size is not light-scanned for a stub:
/// reading it whole to show a tree row would defeat lazy loading.
/// It is reported as skipped, and a full [`read`] still loads it.
const MAX_STUB_BYTES: u64 = 16 * 1024 * 1024;

/// Maps `items` in parallel when there are enough of them to pay for
/// the threads, preserving input order: reading and light-scanning a
/// directory full of request files is mostly filesystem waiting.
fn parallel_scan<T, R>(items: &[T], map: impl Fn(&T) -> R + Sync) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    const PARALLEL_FROM: usize = 64;
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(8);
    if items.len() < PARALLEL_FROM || threads < 2 {
        return items.iter().map(&map).collect();
    }
    let chunk = items.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| {
                (
                    part,
                    scope.spawn(|| part.iter().map(&map).collect::<Vec<R>>()),
                )
            })
            .collect();
        let mut out = Vec::with_capacity(items.len());
        for (part, handle) in handles {
            // A panicked worker (unwind builds; release aborts in
            // the worker) is retried on this thread rather than
            // taking the whole scan down with it: a transient
            // failure succeeds, a deterministic one panics here
            // where the panic hook records it.
            let part_out = handle
                .join()
                .unwrap_or_else(|_| part.iter().map(&map).collect());
            out.extend(part_out);
        }
        out
    })
}

/// Whether `name` is a request file in this format, as the project
/// importer filters them: YAML requests are `.yml`/`.yaml` beside the
/// markers, legacy requests are `.bru` beside the defaults files.
fn is_request_file(name: &str, chain: &[String], legacy_bru: bool) -> bool {
    if legacy_bru {
        name.ends_with(".bru") && !matches!(name, "collection.bru" | "folder.bru")
    } else {
        (name.ends_with(".yml") || name.ends_with(".yaml"))
            && !matches!(name, "folder.yml" | "folder.yaml")
            && !(chain.is_empty() && name == OPENCOLLECTION_YML)
    }
}

/// The `seq` ordering key of the folder at `dir`, from its `folder.yml`
/// `info.seq` or `folder.bru` `meta.seq`; a folder carrying neither
/// sorts after the sequenced ones, by name.
fn folder_seq_key(dir: &Path, legacy_bru: bool) -> i64 {
    if legacy_bru {
        let Ok(text) = fs::read_to_string(dir.join("folder.bru")) else {
            return i64::MAX;
        };
        return bru::meta_of(&text).2.unwrap_or(i64::MAX);
    }
    for name in ["folder.yml", "folder.yaml"] {
        if let Ok(text) = fs::read_to_string(dir.join(name)) {
            return scan_yaml_head(&text)
                .seq
                .map_or(i64::MAX, |seq| (seq - 1).max(0));
        }
    }
    i64::MAX
}

/// A `.bru` defaults block as Settings defaults (store-local copy of the
/// formats conversion, for shallow/lazy reads).
fn bru_defaults(defaults: &bru::Defaults) -> nyawit_core::domain::collection::CollectionDefaults {
    let mut out = nyawit_core::domain::collection::CollectionDefaults {
        headers: defaults.headers.clone(),
        variables: defaults.variables.iter().cloned().collect(),
        pre_request_script: defaults.pre_scripts.join("\n"),
        test_script: defaults.post_scripts.join("\n"),
        ..Default::default()
    };
    if let Some(bru::AuthSetting::Set(auth)) = &defaults.auth {
        let mut probe =
            nyawit_core::domain::collection::SavedRequest::new_in(String::new(), String::new());
        auth.clone().apply_to(&mut probe);
        out.auth = nyawit_core::domain::collection::AuthDefaults::from_request(&probe);
    }
    out.normalize();
    out
}

/// A child folder's docs/description/tags/defaults from its `folder.yml`
/// (Bruno's object docs + `info.tags`) or `folder.bru`.
fn folder_meta(
    dir: &Path,
    legacy_bru: bool,
) -> (
    String,
    String,
    String,
    Vec<String>,
    nyawit_core::domain::collection::CollectionDefaults,
) {
    if legacy_bru {
        let Ok(text) = fs::read_to_string(dir.join("folder.bru")) else {
            return Default::default();
        };
        let mut warnings = Vec::new();
        let defaults = bru::defaults_of(&text, "", &mut warnings);
        let converted = bru_defaults(&defaults);
        return (
            bru::meta_of(&text).0,
            defaults.docs,
            defaults.description,
            defaults.tags,
            converted,
        );
    }
    for name in ["folder.yml", "folder.yaml"] {
        if let Ok(text) = fs::read_to_string(dir.join(name))
            && let Ok(doc) = crate::yaml_from_str::<serde_json::Value>(&text)
        {
            let docs = match doc.get("docs") {
                Some(serde_json::Value::Object(map)) => map
                    .get("content")
                    .and_then(|c| c.as_str())
                    .unwrap_or_default()
                    .to_owned(),
                Some(serde_json::Value::String(docs)) => docs.clone(),
                _ => String::new(),
            };
            let info = doc.get("info");
            let tags = info
                .and_then(|info| info.get("tags"))
                .and_then(|tags| tags.as_array())
                .map_or_default(|tags| {
                    nyawit_core::domain::tags::normalize_tags(
                        tags.iter().filter_map(|tag| tag.as_str()),
                    )
                });
            let description = info
                .and_then(|info| info.get("description").or_else(|| info.get("summary")))
                .map_or_default(|d| match d {
                    serde_json::Value::Object(map) => map
                        .get("content")
                        .and_then(|c| c.as_str())
                        .unwrap_or_default()
                        .to_owned(),
                    serde_json::Value::String(text) => text.clone(),
                    _ => String::new(),
                });
            let defaults = bruno::defaults_of(&doc, &mut Vec::new());
            let display_name = info
                .and_then(|info| info.get("name"))
                .and_then(|name| name.as_str())
                .unwrap_or_default()
                .trim()
                .to_owned();
            return (display_name, docs, description, tags, defaults);
        }
    }
    Default::default()
}

/// Scans one directory of the collection at `root` — the folder at
/// `chain` — without descending: child folders as group stubs in
/// folder-`seq`/name order (or name order alone when `group_seqs` is
/// off, as the background index wants), child requests as stubs in the
/// order the full importer inserts them, so ids, occurrences and
/// `sort_order`s match [`read`]. Directories `scan_folder` skips are
/// skipped here too, `environments` at the root included; every other
/// child directory is a group stub, even an empty one with no
/// `folder.yml` (the full read drops those, a lazy listing shows the
/// folder that is on disk). A request file that isn't UTF-8 or holds
/// no importable http/graphql request is skipped, as in [`read`].
#[allow(clippy::too_many_lines)]
fn scan_dir(root: &Path, chain: &[String], legacy_bru: bool, group_seqs: bool) -> Result<DirScan> {
    let dir = chain_dir(root, chain);
    // The entry's own file type, not a stat per path: on Windows a
    // stat per file in a big folder is the slow part of opening it.
    let mut entries: Vec<(PathBuf, bool)> = fs::read_dir(&dir)
        .map_err(|e| CollectionFolderError::io("read", &dir, e))?
        .flatten()
        .map(|entry| {
            let path = entry.path();
            let is_dir = entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() || (kind.is_symlink() && path.is_dir()));
            (path, is_dir)
        })
        .collect();
    entries.sort();
    let ignore = ignore_entries(root);
    let root_canonical = canonical_root(root);
    let mut skipped: Vec<String> = Vec::new();
    let mut group_names: Vec<String> = Vec::new();
    let mut request_paths: Vec<PathBuf> = Vec::new();
    for (path, is_dir) in entries {
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let relative = if chain.is_empty() {
            name.clone()
        } else {
            format!("{}/{name}", chain.join("/"))
        };
        if is_ignored(&ignore, &relative) {
            continue;
        }
        if is_dir {
            if chain.is_empty()
                && (name == "environments" || name == nyawit_core::scenario::SCENARIOS_DIR)
            {
                continue;
            }
            if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                // A symlinked folder that leaves the collection (or
                // points back at an ancestor, a cycle) is not a
                // group: following it would index — and a save
                // could delete — files outside the folder.
                let canonical = fs::canonicalize(&path).ok().map(strip_verbatim);
                let escapes = canonical
                    .as_ref()
                    .is_none_or(|c| !c.starts_with(&root_canonical));
                let cycle = canonical.as_ref().is_some_and(|c| {
                    let mut ancestor = chain_dir(root, chain);
                    loop {
                        if canonical_root(&ancestor) == *c {
                            break true;
                        }
                        if ancestor == root || !ancestor.pop() {
                            break false;
                        }
                    }
                });
                if escapes || cycle {
                    skipped.push(format!(
                        "{relative}: symlinked folder {} is not followed",
                        if cycle {
                            "forms a cycle"
                        } else {
                            "leaves the collection"
                        }
                    ));
                } else {
                    group_names.push(name);
                }
            }
        } else if is_request_file(&name, chain, legacy_bru) {
            request_paths.push(path);
        }
    }

    // Each subfolder's `seq` is a file read of its own; a folder with
    // many subfolders reads them in parallel, like the requests.
    let seqs = parallel_scan(&group_names, |name| {
        if group_seqs {
            folder_seq_key(&dir.join(name), legacy_bru)
        } else {
            i64::MAX
        }
    });
    let mut groups: Vec<(i64, String)> = seqs.into_iter().zip(group_names).collect();
    groups.sort();
    let groups = groups
        .into_iter()
        .enumerate()
        .map(|(index, (_, name))| {
            let mut group_chain = chain.to_vec();
            group_chain.push(name.clone());
            let (display_name, docs, description, tags, defaults) =
                folder_meta(&dir.join(&name), legacy_bru);
            // `folder.yml`'s name is what Bruno shows; the directory
            // name stays the path identity.
            let display_name = if display_name == name {
                String::new()
            } else {
                display_name
            };
            ScannedGroup {
                // Directory names are unique among siblings, so the
                // same-named occurrence the full read counts is 0.
                id: group_id(root, &group_chain, 0),
                name,
                display_name,
                sort_order: i64::try_from(index).unwrap_or(i64::MAX),
                docs,
                description,
                tags,
                defaults,
            }
        })
        .collect();

    let scanned = parallel_scan(&request_paths, |path| {
        if fs::metadata(path).is_ok_and(|meta| meta.len() > MAX_STUB_BYTES) {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let rel_path = if chain.is_empty() {
                name
            } else {
                format!("{}/{name}", chain.join("/"))
            };
            return Some(Err(CollectionFolderError::Unreadable {
                path: rel_path,
                why: format!(
                    "request file is larger than {} MiB; it loads on a full read, not in the lazy tree",
                    MAX_STUB_BYTES / (1024 * 1024)
                ),
            }));
        }
        let text = fs::read_to_string(path).ok()?;
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let rel_path = if chain.is_empty() {
            name
        } else {
            format!("{}/{name}", chain.join("/"))
        };
        let stub = scan_stub_file(&text, legacy_bru).or_else(|| {
            // The light scan and the importer must agree on what a
            // request is: a file the stub scan cannot classify but
            // the real importer reads is a request, with the
            // importer's own name/method/URL.
            if legacy_bru {
                let mut warnings = Vec::new();
                let request =
                    bru::request_of(&text, "", None, &bru::Defaults::default(), &mut warnings)?;
                Some(StubFile {
                    name: request.name,
                    method: request.method,
                    url: request.url,
                    seq_key: request.sort_order,
                    example_names: request.examples.iter().map(|e| e.name.clone()).collect(),
                    tags: request.tags,
                    path: PathBuf::new(),
                    rel_path: String::new(),
                })
            } else {
                let outcome = bruno::import_yaml(&text).ok()?;
                let request = outcome
                    .collections
                    .into_iter()
                    .flat_map(|c| c.requests)
                    .next()?;
                Some(StubFile {
                    name: request.name,
                    method: request.method,
                    url: request.url,
                    seq_key: (request.sort_order - 1).max(0),
                    example_names: request.examples.iter().map(|e| e.name.clone()).collect(),
                    tags: request.tags,
                    path: PathBuf::new(),
                    rel_path: String::new(),
                })
            }
        });
        if stub.is_none() && !legacy_bru {
            // A YAML file the light scan cannot classify may be a
            // broken request: the full read refuses the whole folder
            // for one, and a lazy listing must not silently hide it
            // where a later save could delete it as stale. Valid YAML
            // that simply is not a request stays skipped, as in read.
            if let Err(e) = serde_yaml_bw::from_str::<serde_yaml_bw::Value>(&text) {
                return Some(Err(CollectionFolderError::Unreadable {
                    path: path.display().to_string(),
                    why: e.to_string(),
                }));
            }
        }
        stub.map(|mut stub| {
            path.clone_into(&mut stub.path);
            stub.rel_path = rel_path;
            Ok(stub)
        })
    });
    let mut stubs: Vec<StubFile> = Vec::new();
    for stub in scanned.into_iter().flatten() {
        match stub {
            Ok(stub) => stubs.push(stub),
            // An oversized file is reported and skipped; a broken
            // YAML file still fails the level, as before, so a save
            // cannot delete what the listing hid.
            Err(CollectionFolderError::Unreadable { path, why }) if why.contains("larger than") => {
                skipped.push(format!("{path}: {why}"));
            }
            Err(e) => return Err(e),
        }
    }
    // The full importer's sibling order: YAML by `seq` then name (file
    // order breaking exact ties, as its stable sort does), `.bru` by
    // `meta.seq` then path.
    if legacy_bru {
        stubs.sort_by(|a, b| a.seq_key.cmp(&b.seq_key).then_with(|| a.path.cmp(&b.path)));
    } else {
        stubs.sort_by(|a, b| {
            a.seq_key
                .cmp(&b.seq_key)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.path.cmp(&b.path))
        });
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    let requests = stubs
        .into_iter()
        .enumerate()
        .map(|(index, stub)| {
            let count = seen.entry(stub.name.clone()).or_default();
            let occurrence = *count;
            *count += 1;
            ScannedRequest {
                id: request_id(root, chain, &stub.name, occurrence),
                occurrence,
                sort_order: i64::try_from(index).unwrap_or(i64::MAX),
                stub,
            }
        })
        .collect();
    Ok(DirScan {
        groups,
        requests,
        skipped,
    })
}

/// A stub [`SavedRequest`] from a scanned file: identity, name, method,
/// URL and example names are real; the rest is the empty-request
/// default until the request loads in full.
fn stub_request(
    scanned: &ScannedRequest,
    collection_id: &str,
    group_id: Option<&str>,
) -> SavedRequest {
    let mut request = SavedRequest::new_in_group(
        collection_id.to_owned(),
        group_id.map(str::to_owned),
        scanned.stub.name.clone(),
        scanned.sort_order,
    );
    scanned.id.clone_into(&mut request.id);
    request.method = scanned.stub.method.clone();
    scanned.stub.url.clone_into(&mut request.url);
    request.tags.clone_from(&scanned.stub.tags);
    request.examples = scanned
        .stub
        .example_names
        .iter()
        .map(|name| RequestExample {
            name: name.clone(),
            ..RequestExample::default()
        })
        .collect();
    request
}

/// The manifest-and-environments outcome a shallow read starts from:
/// [`empty_outcome`] over just the marker files and `environments/`,
/// plus a legacy folder's `collection.bru` variables, with stable ids
/// stamped. A just-created or subfolder-only collection therefore
/// reads exactly as [`read`] reads it.
fn shallow_outcome(root: &Path, legacy_bru: bool) -> ImportOutcome {
    fn collect_envs(dir: &Path, prefix: &str, out: &mut Vec<(String, String)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<(PathBuf, bool)> = entries
            .flatten()
            .map(|entry| {
                let is_dir = entry_is_dir(&entry);
                (entry.path(), is_dir)
            })
            .collect();
        paths.sort();
        for (path, is_dir) in paths {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            if is_dir {
                if !SKIP_DIRS.contains(&name.as_str())
                    && !name.starts_with('.')
                    && fs::symlink_metadata(&path).is_ok_and(|meta| !meta.file_type().is_symlink())
                {
                    collect_envs(&path, &format!("{prefix}{name}/"), out);
                }
            } else if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml" | "bru")
            ) && let Ok(text) = fs::read_to_string(&path)
            {
                out.push((format!("{prefix}{name}"), text));
            }
        }
    }
    let mut files: Vec<(String, String)> = Vec::new();
    for name in [OPENCOLLECTION_YML, BRUNO_JSON] {
        if let Ok(text) = fs::read_to_string(root.join(name)) {
            files.push((name.to_owned(), text));
        }
    }
    collect_envs(&root.join("environments"), "environments/", &mut files);
    let mut outcome = empty_outcome(root, &files);
    if legacy_bru && let Ok(text) = fs::read_to_string(root.join("collection.bru")) {
        // Collection variables from `collection.bru`'s defaults, as the
        // `.bru` project importer reads them; folder variables deeper
        // in the tree are not merged in a shallow read.
        let name = outcome.collections[0].collection.name.clone();
        let mut warnings = Vec::new();
        let defaults = bru::defaults_of(&text, &name, &mut warnings);
        outcome.collections[0]
            .collection
            .docs
            .clone_from(&defaults.docs);
        outcome.collections[0]
            .collection
            .description
            .clone_from(&defaults.description);
        outcome.collections[0]
            .collection
            .tags
            .clone_from(&defaults.tags);
        for (key, value) in &defaults.variables {
            outcome.collections[0]
                .collection
                .variables
                .insert(key.clone(), value.clone());
        }
        outcome.collections[0].collection.defaults = bru_defaults(&defaults);
    }
    outcome.collections[0].collection.id = collection_id(root);
    for env in &mut outcome.environments {
        env.id = environment_id(root, &env.name);
    }
    outcome
}

/// Reads the collection folder at `root` shallowly for lazy loading:
/// the manifest (collection name and variables) and `environments/` in
/// full, root requests as stubs, first-level folders as group stubs
/// with unloaded children. Nothing below the first level is read
/// beyond directory names (the legacy-`.bru` detection). An empty
/// folder reads as the empty collection [`read`] returns, and a folder
/// whose requests all live in subfolders reads fine too — the group
/// stubs are there to expand.
pub fn read_shallow(root: &Path) -> Result<ShallowRead> {
    if !is_collection_folder(root) {
        return Err(CollectionFolderError::NotCollectionFolder(
            root.to_path_buf(),
        ));
    }
    let state = bru_folder_state(root);
    if let Some(quarantine) = quarantine_error(root, &state) {
        return Err(quarantine);
    }
    let legacy_bru = state == BruFolderState::Legacy;
    let mut outcome = shallow_outcome(root, legacy_bru);
    let collection_id = outcome.collections[0].collection.id.clone();
    let scan = scan_dir(root, &[], legacy_bru, true)?;
    let unloaded_groups: Vec<String> = scan.groups.iter().map(|group| group.id.clone()).collect();
    let stub_requests: Vec<String> = scan
        .requests
        .iter()
        .map(|request| request.id.clone())
        .collect();
    let stub_paths: HashMap<String, String> = scan
        .requests
        .iter()
        .map(|request| (request.id.clone(), request.stub.rel_path.clone()))
        .collect();
    outcome.collections[0].requests = scan
        .requests
        .iter()
        .map(|request| stub_request(request, &collection_id, None))
        .collect();
    outcome.warnings.extend(scan.skipped.clone());
    if let BruFolderState::Incomplete { kept_bru_files } = state {
        outcome.warnings.push(format!(
            "migration incomplete: {} .bru file(s) stay on disk untouched ({})",
            kept_bru_files.len(),
            kept_bru_files.join(", ")
        ));
    }
    outcome.collections[0].groups = scan
        .groups
        .into_iter()
        .map(|group| ImportedGroup {
            id: group.id,
            parent_id: collection_id.clone(),
            parent_is_collection: true,
            name: group.name,
            display_name: group.display_name,
            sort_order: group.sort_order,
            docs: group.docs,
            description: group.description,
            tags: group.tags,
            defaults: group.defaults,
            requests: Vec::new(),
            groups: Vec::new(),
        })
        .collect();
    capture_baseline(root, Some(&BTreeSet::from([String::new()])));
    Ok(ShallowRead {
        outcome,
        unloaded_groups,
        stub_requests,
        stub_paths,
        legacy_bru,
    })
}

/// Reads one directory level of the collection at `root` for lazy
/// loading: the direct children of the folder at `chain` (folder names
/// root-first, empty for the root itself, whose level matches
/// [`read_shallow`]'s stubs without the manifest and environments).
/// `parent_group_id` is the id of the group at `chain`, or `None` at
/// the root, where child groups parent to `collection_id` and child
/// requests carry no group.
pub fn read_level(
    root: &Path,
    collection_id: &str,
    parent_group_id: Option<&str>,
    chain: &[String],
) -> Result<LazyLevel> {
    if !valid_chain(chain) {
        return Err(CollectionFolderError::Unreadable {
            path: root.display().to_string(),
            why: format!(
                "{} is not a folder chain in the collection",
                chain.join("/")
            ),
        });
    }
    let state = bru_folder_state(root);
    if let Some(quarantine) = quarantine_error(root, &state) {
        return Err(quarantine);
    }
    let legacy_bru = state == BruFolderState::Legacy;
    let scan = scan_dir(root, chain, legacy_bru, true)?;
    let warnings = scan.skipped.clone();
    let unloaded_groups: Vec<String> = scan.groups.iter().map(|group| group.id.clone()).collect();
    let stub_requests: Vec<String> = scan
        .requests
        .iter()
        .map(|request| request.id.clone())
        .collect();
    let stub_paths: HashMap<String, String> = scan
        .requests
        .iter()
        .map(|request| (request.id.clone(), request.stub.rel_path.clone()))
        .collect();
    let groups = scan
        .groups
        .into_iter()
        .map(|group| Group {
            id: group.id,
            parent_id: parent_group_id.unwrap_or(collection_id).to_owned(),
            parent_is_collection: parent_group_id.is_none(),
            name: group.name,
            display_name: group.display_name,
            sort_order: group.sort_order,
            docs: group.docs,
            description: group.description,
            tags: group.tags,
            defaults: group.defaults,
        })
        .collect();
    let requests = scan
        .requests
        .iter()
        .map(|request| stub_request(request, collection_id, parent_group_id))
        .collect();
    capture_baseline(root, Some(&BTreeSet::from([chain.join("/")])));
    Ok(LazyLevel {
        groups,
        requests,
        unloaded_groups,
        stub_requests,
        stub_paths,
        warnings,
    })
}

/// Loads one request in full: the file in the folder at `chain` whose
/// request name is `name`, the `occurrence`-th of that name in
/// `seq`/name order — the stub's identity. The file parses through the
/// real importer (YAML through `import_yaml`; `.bru` through
/// `bru::request_of` with the `collection.bru` and chained `folder.bru`
/// defaults the project importer inherits), so body, auth, headers,
/// scripts and examples are all real. The caller stamps id, collection
/// and group; `sort_order` is the file's `seq` as the importer reads
/// it. `None` when no such request file is there.
pub fn read_request_full(
    root: &Path,
    chain: &[String],
    name: &str,
    occurrence: usize,
) -> Result<Option<SavedRequest>> {
    if !valid_chain(chain) {
        return Ok(None);
    }
    let state = bru_folder_state(root);
    if matches!(state, BruFolderState::Mixed { .. }) {
        return Ok(None);
    }
    let legacy_bru = state == BruFolderState::Legacy;
    let Ok(scan) = scan_dir(root, chain, legacy_bru, false) else {
        return Ok(None);
    };
    let Some(found) = scan
        .requests
        .iter()
        .find(|request| request.stub.name == name && request.occurrence == occurrence)
    else {
        return Ok(None);
    };
    let path = found.stub.path.clone();
    let text =
        fs::read_to_string(&path).map_err(|e| CollectionFolderError::io("read", &path, e))?;
    if legacy_bru {
        // Inherited defaults root-first, as the `.bru` project importer
        // merges them: `collection.bru`, then each `folder.bru` down
        // the chain to the request's own folder.
        let manifest_name = fs::read_to_string(root.join(BRUNO_JSON))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|manifest| {
                manifest
                    .get("name")
                    .and_then(|name| name.as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        let mut warnings = Vec::new();
        let mut defaults = fs::read_to_string(root.join("collection.bru")).map_or_else(
            |_| bru::Defaults::default(),
            |text| bru::defaults_of(&text, &manifest_name, &mut warnings),
        );
        for depth in 1..=chain.len() {
            let dir = chain_dir(root, &chain[..depth]);
            if let Ok(text) = fs::read_to_string(dir.join("folder.bru")) {
                let child = bru::defaults_of(&text, &chain[..depth].join("/"), &mut warnings);
                defaults = bru::merge_defaults(&defaults, child);
            }
        }
        return Ok(bru::request_of(&text, "", None, &defaults, &mut warnings));
    }
    let outcome = bruno::import_yaml(&text).map_err(|why| CollectionFolderError::Unreadable {
        path: path.display().to_string(),
        why,
    })?;
    let mut requests: Vec<SavedRequest> = outcome
        .collections
        .into_iter()
        .flat_map(|collection| collection.requests)
        .collect();
    if requests.is_empty() {
        return Ok(None);
    }
    let index = requests
        .iter()
        .position(|request| request.name == name)
        .unwrap_or(0);
    Ok(Some(requests.swap_remove(index)))
}

/// The search-index metadata of every request in the collection folder
/// at `root`, from the light stub scan of each directory — no request
/// is parsed in full. Ids, chains and occurrences are the ones
/// [`read`] and [`read_request_full`] use, so an index hit loads
/// directly. An unreadable folder (no marker, missing, not a
/// directory) indexes as empty; an unreadable subfolder is skipped.
/// [`index_metadata`] with what the index skipped and why:
/// oversized or unreadable request files are named, so a search
/// that cannot see a request says so instead of silently missing it.
#[derive(Debug, Clone, Default)]
pub struct IndexReport {
    pub metas: Vec<RequestMeta>,
    pub skipped: Vec<String>,
}

pub fn index_metadata(root: &Path) -> Vec<RequestMeta> {
    index_metadata_reported(root).metas
}

pub fn index_metadata_reported(root: &Path) -> IndexReport {
    fn walk(
        root: &Path,
        chain: &[String],
        legacy_bru: bool,
        out: &mut Vec<RequestMeta>,
        skipped: &mut Vec<String>,
    ) {
        let Ok(scan) = scan_dir(root, chain, legacy_bru, false) else {
            return;
        };
        skipped.extend(scan.skipped.iter().cloned());
        for request in &scan.requests {
            out.push(RequestMeta {
                id: request.id.clone(),
                chain: chain.to_vec(),
                name: request.stub.name.clone(),
                method: request.stub.method.as_str().to_owned(),
                url: request.stub.url.clone(),
                occurrence: request.occurrence,
            });
        }
        for group in &scan.groups {
            let mut child = chain.to_vec();
            child.push(group.name.clone());
            walk(root, &child, legacy_bru, out, skipped);
        }
    }
    if !is_collection_folder(root) {
        return IndexReport::default();
    }
    let state = bru_folder_state(root);
    if matches!(state, BruFolderState::Mixed { .. }) {
        return IndexReport::default();
    }
    let legacy_bru = state == BruFolderState::Legacy;
    let mut out = Vec::new();
    let mut skipped = Vec::new();
    walk(root, &[], legacy_bru, &mut out, &mut skipped);
    IndexReport {
        metas: out,
        skipped,
    }
}

/// The light metadata scan of one request file's text: name, method,
/// URL, `seq` ordering key and example names, without parsing body,
/// auth, headers or scripts. `None` for a file the full importer would
/// skip (no http/graphql request, or a request kind Nyawit API can't
/// import).
fn scan_stub_file(text: &str, legacy_bru: bool) -> Option<StubFile> {
    if legacy_bru {
        scan_bru_stub(text)
    } else {
        scan_yaml_stub(text)
    }
}

/// The `.bru` light scan: the `meta` block, the method block's URL and
/// the `example` blocks' names, through the block splitter alone —
/// body, auth, headers and scripts are never converted.
fn scan_bru_stub(text: &str) -> Option<StubFile> {
    let blocks = bru::parse_blocks(text);
    let row = |block: &bru::Block, key: &str| {
        bru::dictionary(&block.text)
            .into_iter()
            .find(|(name, _, enabled)| *enabled && name == key)
            .map(|(_, value, _)| value)
    };
    let meta = blocks.iter().find(|block| block.name == "meta");
    let name = meta
        .and_then(|block| row(block, "name"))
        .unwrap_or_default();
    let kind = meta
        .and_then(|block| row(block, "type"))
        .unwrap_or_default();
    if !matches!(kind.as_str(), "" | "http" | "graphql") {
        return None;
    }
    let seq = meta
        .and_then(|block| row(block, "seq"))
        .and_then(|seq| seq.parse::<i64>().ok());
    let method_block = blocks
        .iter()
        .find(|block| HttpMethod::is_valid_token(&block.name) && row(block, "url").is_some())?;
    let method = method_block
        .name
        .parse::<HttpMethod>()
        .unwrap_or(HttpMethod::Get);
    let url = row(method_block, "url").unwrap_or_default();
    let example_names = blocks
        .iter()
        .filter(|block| block.name == "example")
        .map(|block| row(block, "name").unwrap_or_default())
        .collect();
    Some(StubFile {
        name: if name.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            name
        },
        method,
        url,
        seq_key: seq.unwrap_or(i64::MAX),
        example_names,
        tags: bru::meta_tags(text),
        path: PathBuf::new(),
        rel_path: String::new(),
    })
}

/// What the YAML light scan lifts from one file's head: `info` fields,
/// the `http`/`graphql` method and URL, and example names. The scan is
/// line-based over the block YAML Bruno writes (flow mappings for
/// `info`/`http` and a flow `examples` list are read too); it tracks
/// indentation so nested rows — header names, example request headers,
/// body text — are never mistaken for the fields it wants.
#[derive(Default)]
struct YamlHead {
    name: String,
    kind: String,
    tags: Vec<String>,
    seq: Option<i64>,
    http: Option<YamlEndpoint>,
    graphql: Option<YamlEndpoint>,
    /// The `http` key was present but null, which the full importer
    /// skips outright rather than falling back to `graphql`.
    http_null: bool,
    examples: Option<Vec<String>>,
    http_examples: Option<Vec<String>>,
    has_items: bool,
}

#[derive(Default)]
struct YamlEndpoint {
    method: Option<String>,
    url: Option<String>,
}

/// The examples list being scanned: item names so far and the item in
/// progress, keyed by the dash and item-key indentation so only an
/// item's own `name` row counts.
#[derive(Default)]
struct ExampleScan {
    dash_indent: Option<usize>,
    item_key_indent: usize,
    current: Option<Option<String>>,
    names: Vec<String>,
}

impl ExampleScan {
    fn start_item(&mut self, indent: usize, content: &str) {
        self.finish_item();
        self.dash_indent = Some(indent);
        // The item's keys align where its first key starts, after
        // `- `; a bare dash puts them two columns in.
        let after_dash = content[1..].len() - content[1..].trim_start().len();
        self.item_key_indent = indent + 1 + after_dash.max(1);
        self.current = Some(None);
        let first = content[1..].trim_start();
        if let Some((key, rest)) = split_yaml_key(first)
            && key == "name"
        {
            self.current = Some(Some(yaml_scalar(rest)));
        }
    }

    fn feed(&mut self, indent: usize, content: &str) {
        if self.current.is_some()
            && self.current.as_ref().is_some_and(Option::is_none)
            && indent == self.item_key_indent
            && let Some((key, rest)) = split_yaml_key(content)
            && key == "name"
        {
            self.current = Some(Some(yaml_scalar(rest)));
        }
    }

    fn finish_item(&mut self) {
        if let Some(name) = self.current.take() {
            self.names.push(name.unwrap_or_default());
        }
    }

    fn finish(mut self) -> Vec<String> {
        self.finish_item();
        self.names
    }
}

/// Which top-level section the YAML scan is inside.
#[derive(Clone, Copy, PartialEq, Eq)]
enum YamlSection {
    Info,
    Http,
    Graphql,
    Examples,
    HttpExamples,
    Other,
}

/// Scans the head fields of one `OpenCollection` YAML file. See
/// [`YamlHead`] for what is lifted and what is deliberately not read.
#[allow(clippy::too_many_lines)]
fn scan_yaml_head(text: &str) -> YamlHead {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut head = YamlHead::default();
    let mut section = YamlSection::Other;
    let mut child_indent: Option<usize> = None;
    let mut examples = ExampleScan::default();
    let mut in_tags = false;
    // Closes an examples list being scanned into its slot on `head`.
    macro_rules! close_examples {
        () => {
            if matches!(section, YamlSection::Examples | YamlSection::HttpExamples) {
                let names = std::mem::take(&mut examples).finish();
                if section == YamlSection::Examples {
                    head.examples = Some(names);
                } else {
                    head.http_examples = Some(names);
                }
            }
        };
    }
    for line in text.lines() {
        let indent = line.len() - line.trim_start_matches(' ').len();
        let content = line[indent..].trim_end();
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        if indent == 0 {
            close_examples!();
            child_indent = None;
            in_tags = false;
            if content == "---" || content == "..." || is_yaml_dash(content) {
                section = YamlSection::Other;
                continue;
            }
            let Some((key, rest)) = split_yaml_key(content) else {
                section = YamlSection::Other;
                continue;
            };
            section = match key.as_str() {
                "info" => {
                    if let Some(pairs) = flow_pairs(rest) {
                        apply_info_pairs(&mut head, &pairs);
                    }
                    YamlSection::Info
                }
                "http" | "graphql" => {
                    let null = is_yaml_explicit_null(rest);
                    let endpoint = if key == "http" {
                        head.http_null = null;
                        head.http.get_or_insert_with(YamlEndpoint::default)
                    } else {
                        head.graphql.get_or_insert_with(YamlEndpoint::default)
                    };
                    if let Some(pairs) = flow_pairs(rest) {
                        apply_endpoint_pairs(endpoint, &pairs);
                    }
                    if key == "http" {
                        YamlSection::Http
                    } else {
                        YamlSection::Graphql
                    }
                }
                "examples" => {
                    if let Some(names) = flow_example_names(rest) {
                        head.examples = Some(names);
                        YamlSection::Other
                    } else if is_yaml_explicit_null(rest) {
                        head.examples = Some(Vec::new());
                        YamlSection::Other
                    } else {
                        YamlSection::Examples
                    }
                }
                "items" => {
                    head.has_items = true;
                    YamlSection::Other
                }
                _ => YamlSection::Other,
            };
            continue;
        }
        match section {
            YamlSection::Info | YamlSection::Http | YamlSection::Graphql => {
                let child = *child_indent.get_or_insert(indent);
                if section == YamlSection::Info && in_tags && is_yaml_dash(content) {
                    let item = content[1..].trim();
                    if !item.is_empty() {
                        head.tags.push(yaml_scalar(item));
                    }
                    continue;
                }
                if indent != child || is_yaml_dash(content) {
                    continue;
                }
                if section == YamlSection::Info {
                    in_tags = split_yaml_key(content).is_some_and(|(key, _)| key == "tags");
                }
                let Some((key, rest)) = split_yaml_key(content) else {
                    continue;
                };
                match section {
                    YamlSection::Info => apply_info_field(&mut head, &key, rest),
                    YamlSection::Http if key == "examples" => {
                        if let Some(names) = flow_example_names(rest) {
                            head.http_examples = Some(names);
                        } else if is_yaml_explicit_null(rest) {
                            head.http_examples = Some(Vec::new());
                        } else {
                            section = YamlSection::HttpExamples;
                        }
                    }
                    YamlSection::Http => {
                        let endpoint = head.http.get_or_insert_with(YamlEndpoint::default);
                        apply_endpoint_field(endpoint, &key, rest);
                    }
                    _ => {
                        let endpoint = head.graphql.get_or_insert_with(YamlEndpoint::default);
                        apply_endpoint_field(endpoint, &key, rest);
                    }
                }
            }
            YamlSection::Examples | YamlSection::HttpExamples => {
                // A row back at the `http` child indent ends an
                // `http.examples` list and is an `http` field again.
                if section == YamlSection::HttpExamples
                    && child_indent.is_some_and(|child| indent <= child)
                    && !is_yaml_dash(content)
                {
                    close_examples!();
                    section = YamlSection::Http;
                    if let Some((key, rest)) = split_yaml_key(content) {
                        let endpoint = head.http.get_or_insert_with(YamlEndpoint::default);
                        apply_endpoint_field(endpoint, &key, rest);
                    }
                    continue;
                }
                if is_yaml_dash(content) && examples.dash_indent.is_none_or(|dash| indent == dash) {
                    examples.start_item(indent, content);
                } else if examples.dash_indent.is_some() {
                    examples.feed(indent, content);
                }
            }
            YamlSection::Other => {}
        }
    }
    close_examples!();
    head
}

fn apply_info_pairs(head: &mut YamlHead, pairs: &[(String, String)]) {
    for (key, value) in pairs {
        apply_info_field(head, key, value);
    }
}

fn apply_info_field(head: &mut YamlHead, key: &str, rest: &str) {
    match key {
        "name" => head.name = yaml_scalar(rest),
        "type" => head.kind = yaml_scalar(rest),
        "seq" => head.seq = yaml_seq(rest),
        "tags" => {
            let rest = rest.trim();
            if let Some(inner) = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                head.tags = inner
                    .split(',')
                    .map(|tag| yaml_scalar(tag.trim()))
                    .filter(|tag| !tag.is_empty())
                    .collect();
            } else if !rest.is_empty() {
                head.tags = vec![yaml_scalar(rest)];
            }
        }
        _ => {}
    }
}

fn apply_endpoint_pairs(endpoint: &mut YamlEndpoint, pairs: &[(String, String)]) {
    for (key, value) in pairs {
        apply_endpoint_field(endpoint, key, value);
    }
}

fn apply_endpoint_field(endpoint: &mut YamlEndpoint, key: &str, rest: &str) {
    match key {
        "method" => endpoint.method = Some(yaml_scalar(rest)),
        "url" => endpoint.url = Some(yaml_scalar(rest)),
        _ => {}
    }
}

/// The YAML light scan as a stub, or `None` where the full importer
/// would skip the file: a bundled `items` document (its requests are
/// not one file's stub), a kind Nyawit API can't import, or no
/// http/graphql block at all.
fn scan_yaml_stub(text: &str) -> Option<StubFile> {
    let head = scan_yaml_head(text);
    if head.has_items || !matches!(head.kind.as_str(), "" | "http" | "graphql") {
        return None;
    }
    let (endpoint, examples) = if head.http_null {
        return None;
    } else if let Some(http) = &head.http {
        (http, head.examples.or(head.http_examples))
    } else if let Some(graphql) = &head.graphql {
        (graphql, head.examples)
    } else {
        return None;
    };
    let method = endpoint
        .method
        .as_deref()
        .and_then(|method| method.parse::<HttpMethod>().ok())
        .unwrap_or(HttpMethod::Get);
    Some(StubFile {
        name: if head.name.is_empty() {
            "Untitled".to_owned()
        } else {
            head.name
        },
        method,
        url: endpoint.url.clone().unwrap_or_default(),
        seq_key: head.seq.map_or(0, |seq| (seq - 1).max(0)),
        example_names: examples.unwrap_or_default(),
        tags: nyawit_core::domain::tags::normalize_tags(head.tags.iter().map(String::as_str)),
        path: PathBuf::new(),
        rel_path: String::new(),
    })
}

fn is_yaml_dash(content: &str) -> bool {
    content == "-" || content.starts_with("- ")
}

/// Splits a YAML mapping row into key and raw value text. The colon
/// must end the row or be followed by a space, as YAML requires, so a
/// plain scalar holding a colon is not mistaken for a row.
fn split_yaml_key(content: &str) -> Option<(String, &str)> {
    let bytes = content.as_bytes();
    if matches!(bytes.first(), Some(b'"' | b'\'')) {
        let quote = bytes[0] as char;
        let mut escaped = false;
        for (index, ch) in content.char_indices().skip(1) {
            if escaped {
                escaped = false;
            } else if quote == '"' && ch == '\\' {
                escaped = true;
            } else if ch == quote {
                let rest = content[index + ch.len_utf8()..].trim_start();
                let rest = rest.strip_prefix(':')?;
                if rest.is_empty() || rest.starts_with([' ', '\t']) {
                    return Some((yaml_scalar(&content[..index + ch.len_utf8()]), rest.trim()));
                }
                return None;
            }
        }
        return None;
    }
    for (index, ch) in content.char_indices() {
        if ch == ':'
            && (index + 1 == content.len() || content[index + 1..].starts_with([' ', '\t']))
        {
            let key = content[..index].trim();
            if key.is_empty() {
                return None;
            }
            return Some((key.to_owned(), content[index + 1..].trim()));
        }
    }
    None
}

/// Whether a raw YAML value is null (`~`, `null`, or nothing).
fn is_yaml_null(rest: &str) -> bool {
    let rest = rest.trim();
    rest.is_empty() || matches!(rest, "~" | "null" | "Null" | "NULL")
}

/// Whether a section value is explicitly null: an empty value after
/// `http:` or `examples:` is the block that follows, not a null.
fn is_yaml_explicit_null(rest: &str) -> bool {
    matches!(rest.trim(), "~" | "null" | "Null" | "NULL")
}

/// A raw YAML scalar as its string value: quoted scalars unescaped,
/// plain scalars trimmed with any trailing comment dropped, null as
/// empty — the values the full importer reads for these fields.
fn yaml_scalar(rest: &str) -> String {
    let mut rest = rest.trim();
    // An anchor or tag in front of the value is not part of it.
    for prefix in ['&', '!'] {
        if rest.starts_with(prefix)
            && let Some((_, value)) = rest.split_once(char::is_whitespace)
        {
            rest = value.trim_start();
        }
    }
    if is_yaml_null(rest) {
        return String::new();
    }
    if let Some(quoted) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = quoted.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '"' => break,
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some('0') => out.push('\0'),
                    Some('u') => {
                        let hex: String = chars.by_ref().take(4).collect();
                        if let Some(ch) =
                            u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                        {
                            out.push(ch);
                        }
                    }
                    Some(other) => out.push(other),
                    None => break,
                },
                other => out.push(other),
            }
        }
        return out;
    }
    if let Some(quoted) = rest.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = quoted.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    out.push('\'');
                } else {
                    break;
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    let plain = match rest.find(" #") {
        Some(index) => &rest[..index],
        None => rest,
    };
    plain.trim().to_owned()
}

/// A `seq` value as the full importer reads it: a plain integer only —
/// a quoted or fractional `seq` is no `seq` there either.
fn yaml_seq(rest: &str) -> Option<i64> {
    let rest = rest.trim();
    let plain = match rest.find(" #") {
        Some(index) => &rest[..index],
        None => rest,
    };
    plain.trim().parse::<i64>().ok()
}

/// Splits flow text at top-level commas, respecting quotes and
/// nested `{}`/`[]`.
fn split_flow_items(text: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some(q) => {
                if q == '"' && ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '{' | '[' => depth += 1,
                '}' | ']' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    items.push(text[start..index].trim().to_owned());
                    start = index + 1;
                }
                _ => {}
            },
        }
    }
    let last = text[start..].trim();
    if !last.is_empty() {
        items.push(last.to_owned());
    }
    items
}

/// The pairs of a flow mapping value (`{name: Login, seq: 1}`), or
/// `None` when the value is not one.
fn flow_pairs(rest: &str) -> Option<Vec<(String, String)>> {
    let inner = rest.trim().strip_prefix('{')?.strip_suffix('}')?;
    let mut pairs = Vec::new();
    for item in split_flow_items(inner) {
        // Flow rows may write the colon tight against a quoted key,
        // JSON-style; `split_yaml_key` covers the spaced form.
        if let Some((key, value)) = split_yaml_key(&item) {
            pairs.push((key, value.to_owned()));
        } else if let Some((key, value)) = item.split_once(':') {
            pairs.push((yaml_scalar(key), value.trim().to_owned()));
        }
    }
    Some(pairs)
}

/// The example names of a flow `examples` list
/// (`[{name: Success}, …]`), or `None` when the value is not one.
fn flow_example_names(rest: &str) -> Option<Vec<String>> {
    let inner = rest.trim().strip_prefix('[')?.strip_suffix(']')?;
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    Some(
        split_flow_items(inner)
            .iter()
            .map(|item| {
                flow_pairs(item)
                    .and_then(|pairs| {
                        pairs
                            .into_iter()
                            .find(|(key, _)| key == "name")
                            .map(|(_, value)| yaml_scalar(&value))
                    })
                    .unwrap_or_default()
            })
            .collect(),
    )
}

/// Writes one collection (flat `groups`/`requests`, as the app holds
/// them) into the folder at `root`, as a pure `OpenCollection` tree. Only
/// files whose content changed are rewritten; managed YAML files the new
/// tree no longer contains are removed and emptied directories pruned.
/// Returns how many files changed (written or removed) — the folder's
/// git sees exactly those paths.
///
/// `environments` is this collection's own environments to write under
/// `environments/`; `None` leaves that directory completely alone (the
/// app still holding environments at workspace level writes folders
/// with `None` so it can never delete environment files it does not
/// own).
///
/// A legacy `.bru` folder is migrated by this write through the
/// same staging/journal transaction as [`migrate_legacy_bru`], never
/// file-by-file. A mixed YAML+`.bru` folder is quarantined and the
/// write refuses. When this process has read the folder before, the
/// save checks the baseline hashes from that read: a file changed
/// on disk since is a [`CollectionFolderError::Conflict`] and
/// nothing is written; a file that appeared since the read is
/// foreign and preserved, never deleted as stale.
///
/// Secrets follow the normal export rule: credential values are
/// blanked unless `options.include_secrets` — a folder meant to be
/// committed must not leak them, so callers writing to a shared
/// folder keep the default. Environment secret values are the
/// exception: they never enter the folder at all, whatever the
/// options say. [`write_report`] names the files a write put
/// literal auth secrets into, for the commit/push warning.
pub fn write(
    root: &Path,
    collection: &Collection,
    groups: &[Group],
    requests: &[SavedRequest],
    environments: Option<&[AppEnvironment]>,
    options: ExportOptions,
) -> Result<usize> {
    Ok(write_report(root, collection, groups, requests, environments, options)?.changed)
}

/// [`write`] with the full [`WriteReport`]: preserved foreign files
/// and files now holding literal auth secrets included.
pub fn write_report(
    root: &Path,
    collection: &Collection,
    groups: &[Group],
    requests: &[SavedRequest],
    environments: Option<&[AppEnvironment]>,
    options: ExportOptions,
) -> Result<WriteReport> {
    write_scoped_report(
        root,
        collection,
        groups,
        requests,
        environments,
        options,
        None,
        &BTreeSet::new(),
    )
}

/// [`write`] scoped to the directories a lazy load has actually loaded,
/// for saving a collection whose deeper folders are still stubs.
///
/// `loaded_dirs` is the set of loaded directory paths relative to
/// `root` (`""` for the root itself, `04-auth` for a folder, `/`
/// between levels); `None` is the unscoped [`write`]. With `Some`, only
/// tree files whose parent directory is loaded are written, and only
/// stale managed files in a loaded directory are removed — files in
/// directories not yet loaded are not touched at all, so the stub tree
/// the caller holds cannot delete or rewrite what it has not read. The
/// root `opencollection.yml` and, when `environments` is `Some`,
/// `environments/*` are always in scope. A child group stub's
/// `folder.yml` lives in the child's own (unloaded) directory, so it is
/// naturally left alone until that folder loads.
///
/// `preserve_paths` names relative file paths that must survive as they
/// are even inside a loaded directory: a tree file at a preserved path
/// is not written, and stale cleanup never removes a preserved path.
/// The caller excludes request stubs from `requests` and preserves
/// their source paths (the `stub_paths` of [`read_shallow`] /
/// [`read_level`]), so saving a loaded folder neither overwrites a
/// not-yet-loaded request's file — whose name need not be the slug of
/// its request name — nor deletes it as stale, and no slug duplicate
/// appears beside it.
#[allow(clippy::too_many_arguments)]
pub fn write_scoped(
    root: &Path,
    collection: &Collection,
    groups: &[Group],
    requests: &[SavedRequest],
    environments: Option<&[AppEnvironment]>,
    options: ExportOptions,
    loaded_dirs: Option<&BTreeSet<String>>,
    preserve_paths: &BTreeSet<String>,
) -> Result<usize> {
    Ok(write_scoped_report(
        root,
        collection,
        groups,
        requests,
        environments,
        options,
        loaded_dirs,
        preserve_paths,
    )?
    .changed)
}

/// [`write_scoped`] with the full [`WriteReport`].
#[allow(clippy::too_many_arguments)]
pub fn write_scoped_report(
    root: &Path,
    collection: &Collection,
    groups: &[Group],
    requests: &[SavedRequest],
    environments: Option<&[AppEnvironment]>,
    options: ExportOptions,
    loaded_dirs: Option<&BTreeSet<String>>,
    preserve_paths: &BTreeSet<String>,
) -> Result<WriteReport> {
    write_scoped_inner(
        root,
        collection,
        groups,
        requests,
        environments,
        options,
        loaded_dirs,
        preserve_paths,
        None,
    )
}

/// Per-file progress callback of [`write_scoped_inner`].
type WriteProgress<'a> = dyn FnMut(&str, bool) + 'a;

/// The YAML tree a write puts in `root`: exporter output with
/// environment secrets blanked, `extends` de-flattened back to the
/// child's own variables, the marker's ignore extras and every
/// file's unknown fields carried over from disk. A corrupt existing
/// marker is refused, never regenerated over.
fn render_tree(
    root: &Path,
    collection: &Collection,
    groups: &[Group],
    requests: &[SavedRequest],
    environments: Option<&[AppEnvironment]>,
    options: ExportOptions,
) -> Result<Vec<(String, String)>> {
    let marker_path = root.join(OPENCOLLECTION_YML);
    if marker_path.is_file() {
        let text = fs::read_to_string(&marker_path)
            .map_err(|e| CollectionFolderError::io("read", &marker_path, e))?;
        if crate::yaml_from_str::<serde_json::Value>(&text).is_err() {
            return Err(CollectionFolderError::Unreadable {
                path: marker_path.display().to_string(),
                why: "the marker does not parse; refusing to regenerate it over the broken file"
                    .to_owned(),
            });
        }
    }
    let owned_requests: Vec<SavedRequest> = requests
        .iter()
        .filter(|request| request.collection_id == collection.id)
        .cloned()
        .collect();
    let imported = ImportedCollection::from_parts(collection.clone(), groups, &owned_requests);
    // Environment secrets never enter the folder, whatever the export
    // options say about request credentials: Bruno writes a secret
    // variable as a name with `secret: true` and keeps the value in
    // local app data (see `env_secrets`), so the folder stays safe to
    // commit. The blanked copy is what the exporter sees.
    let blanked: Vec<AppEnvironment> = environments
        .unwrap_or(&[])
        .iter()
        .map(|env| {
            let mut env = deflattened_env(root, env, environments.unwrap_or(&[]));
            let secrets: Vec<String> = env
                .variables
                .iter()
                .filter(|(name, value)| crate::env_secrets::is_secret_variable(&env, name, value))
                .map(|(name, _)| name.clone())
                .collect();
            for name in secrets {
                env.var_meta.entry(name.clone()).or_default().secret = true;
                if let Some(value) = env.variables.get_mut(&name) {
                    value.clear();
                }
            }
            env
        })
        .collect();
    let tree = export_opencollection_tree(&imported, &blanked, options);
    let tree: Vec<(String, String)> = if environments.is_some() {
        tree
    } else {
        tree.into_iter()
            .filter(|(path, _)| !path.starts_with("environments/"))
            .collect()
    };
    // The regenerated marker must not drop Ignore entries beyond
    // the defaults, and no file may drop fields this build does not
    // model. Collection docs/tags now live in the model and are
    // regenerated from it, so deleting them in the UI deletes them
    // here too.
    let tree: Vec<(String, String)> = tree
        .into_iter()
        .map(|(path, text)| {
            let text = if path == OPENCOLLECTION_YML {
                merge_marker_extras(root, &text)
            } else {
                text
            };
            let text = match fs::read_to_string(root.join(&path)) {
                Ok(existing) if existing != text => merge_unknown_fields(&path, &existing, &text),
                _ => text,
            };
            (path, text)
        })
        .collect();
    // Case-insensitive path collisions (`Auth/folder.yml` beside
    // `auth/folder.yml`, a request slugging to `folder.yml`) would
    // silently overwrite each other on Windows/macOS: refuse the
    // whole write and name them.
    let mut seen: HashMap<String, String> = HashMap::new();
    let mut collisions: Vec<String> = Vec::new();
    for (path, _) in &tree {
        let key = path.to_ascii_lowercase();
        if let Some(first) = seen.get(&key) {
            if first != path {
                collisions.push(format!("{first} / {path}"));
            }
        } else {
            seen.insert(key, path.clone());
        }
        if path.starts_with("environments/") && path.ends_with("/folder.yml") {
            collisions.push(format!("{path} (a group named \"environments\")"));
        }
    }
    if !collisions.is_empty() {
        return Err(CollectionFolderError::Unreadable {
            path: root.display().to_string(),
            why: format!(
                "file names collide on a case-insensitive filesystem: {}",
                collisions.join(", ")
            ),
        });
    }
    Ok(tree)
}

/// `env` reduced to its own variables when it `extends` a parent in
/// `siblings`: boot flattens inheritance for runtime, and writing
/// the flattened copy back would bake the parent's variables into
/// the child and lose the link. A variable the parent also holds
/// with the same value is inherited, unless the child's file on
/// disk already declared it (an explicit override).
fn deflattened_env(
    root: &Path,
    env: &AppEnvironment,
    siblings: &[AppEnvironment],
) -> AppEnvironment {
    let Some(parent_name) = &env.extends else {
        return env.clone();
    };
    let Some(parent) = siblings.iter().find(|s| &s.name == parent_name) else {
        return env.clone();
    };
    // The child's own keys as its file on disk declares them.
    let mut own_keys: BTreeSet<String> = BTreeSet::new();
    if let Ok(entries) = fs::read_dir(root.join("environments")) {
        for entry in entries.flatten() {
            let Ok(text) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(doc) = crate::yaml_from_str::<serde_json::Value>(&text) else {
                continue;
            };
            if doc.get("name").and_then(|n| n.as_str()) != Some(env.name.as_str()) {
                continue;
            }
            if let Some(vars) = doc.get("variables").and_then(|v| v.as_array()) {
                for var in vars {
                    if let Some(name) = var.get("name").and_then(|n| n.as_str()) {
                        own_keys.insert(name.to_owned());
                    }
                }
            }
        }
    }
    let mut out = env.clone();
    out.variables.retain(|name, value| {
        own_keys.contains(name)
            || parent
                .variables
                .get(name)
                .is_none_or(|parent_value| parent_value != value)
    });
    out.var_meta
        .retain(|name, _| out.variables.contains_key(name));
    out
}

/// [`write_scoped`] with a per-file progress callback: `(relative
/// path, removed)` for every tree file processed and every stale file
/// removed, in the order they are handled.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn write_scoped_inner(
    root: &Path,
    collection: &Collection,
    groups: &[Group],
    requests: &[SavedRequest],
    environments: Option<&[AppEnvironment]>,
    options: ExportOptions,
    loaded_dirs: Option<&BTreeSet<String>>,
    preserve_paths: &BTreeSet<String>,
    mut progress: Option<&mut WriteProgress<'_>>,
) -> Result<WriteReport> {
    if !root.is_dir() {
        return Err(CollectionFolderError::NotCollectionFolder(
            root.to_path_buf(),
        ));
    }
    if let Some(quarantine) = mixed_quarantine(root) {
        return Err(quarantine);
    }
    // Relative paths are compared with `/` separators and no trailing
    // slash, whatever spelling the caller collected them in.
    let normalize = |path: &String| path.replace('\\', "/").trim_end_matches('/').to_owned();
    let loaded_dirs: Option<BTreeSet<String>> =
        loaded_dirs.map(|dirs| dirs.iter().map(normalize).collect());
    let preserve_paths: BTreeSet<String> = preserve_paths.iter().map(normalize).collect();
    let in_scope = |relative: &str| match &loaded_dirs {
        None => true,
        Some(dirs) => {
            relative == OPENCOLLECTION_YML
                || (environments.is_some() && relative.starts_with("environments/"))
                || dirs.contains(relative.rsplit_once('/').map_or("", |(parent, _)| parent))
        }
    };

    let tree = render_tree(root, collection, groups, requests, environments, options)?;

    // A legacy folder migrates through the staging transaction,
    // with the model being saved as the tree that lands. A scoped
    // (lazy) write cannot prove the whole tree, so it refuses
    // instead of half-migrating.
    if bru_folder_state(root) == BruFolderState::Legacy {
        if loaded_dirs.is_some() {
            return Err(CollectionFolderError::Unreadable {
                path: root.display().to_string(),
                why: "a legacy .bru folder must be fully loaded and migrated before a scoped save"
                    .to_owned(),
            });
        }
        let never = std::sync::atomic::AtomicBool::new(false);
        let outcome = transactional_bru_replace(root, &tree, &never, progress.as_deref_mut())?;
        capture_baseline(root, None);
        return Ok(WriteReport {
            changed: outcome.written + outcome.removed,
            preserved_foreign: outcome.kept_bru_files.clone(),
            secret_files: secret_files_in_tree(&tree, options),
            warnings: outcome.warnings,
        });
    }

    let new_set: BTreeSet<String> = tree.iter().map(|(path, _)| path.clone()).collect();
    let mut old_set = managed_yaml_files(root);
    if environments.is_none() {
        old_set.retain(|path| !path.starts_with("environments/"));
    }
    let ignore = ignore_entries(root);
    let baseline = baseline_of(root);

    // Baseline preflight: every file this write would overwrite or
    // delete is checked against the hash from the last read. One
    // conflict refuses the whole save — a partial save over an
    // external edit is how work disappears.
    let mut conflicts: Vec<String> = Vec::new();
    let mut preserved_foreign: Vec<String> = Vec::new();
    if let Some(baseline) = &baseline {
        for (relative, text) in &tree {
            if !in_scope(relative)
                || preserve_paths.contains(relative)
                || (relative != OPENCOLLECTION_YML && is_ignored(&ignore, relative))
            {
                continue;
            }
            let path = root.join(relative);
            let Ok(current) = fs::read(&path) else {
                continue;
            };
            if current == text.as_bytes() {
                continue;
            }
            match baseline.get(relative) {
                Some(hash) if *hash == content_hash(&current) => {}
                _ => conflicts.push(relative.clone()),
            }
        }
        for stale in old_set.difference(&new_set) {
            if !in_scope(stale) || preserve_paths.contains(stale) {
                continue;
            }
            match baseline.get(stale) {
                None => preserved_foreign.push(stale.clone()),
                Some(hash) => {
                    let current = fs::read(root.join(stale)).unwrap_or_default();
                    if content_hash(&current) != *hash {
                        conflicts.push(stale.clone());
                    }
                }
            }
        }
    }
    if !conflicts.is_empty() {
        conflicts.sort();
        conflicts.dedup();
        return Err(CollectionFolderError::Conflict {
            path: root.display().to_string(),
            files: conflicts,
        });
    }
    // `.bru` files a migration kept stay kept: a plain save never
    // deletes them as stale, even once they parse again.
    for kept in kept_bru_files(root) {
        if !preserved_foreign.contains(&kept) {
            preserved_foreign.push(kept);
        }
    }
    let preserved: BTreeSet<String> = preserved_foreign.iter().cloned().collect();

    let mut changed = 0;
    for (relative, text) in &tree {
        if !in_scope(relative)
            || preserve_paths.contains(relative)
            || (relative != OPENCOLLECTION_YML && is_ignored(&ignore, relative))
        {
            continue;
        }
        let path = root.join(relative);
        let existing = fs::read_to_string(&path).unwrap_or_default();
        if existing != *text {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| CollectionFolderError::io("create", parent, e))?;
            }
            atomic_write(&path, text)?;
            changed += 1;
        }
        if let Some(progress) = progress.as_deref_mut() {
            progress(relative, false);
        }
    }
    for stale in old_set.difference(&new_set) {
        if !in_scope(stale) || preserve_paths.contains(stale) || preserved.contains(stale) {
            continue;
        }
        let path = root.join(stale);
        fs::remove_file(&path).map_err(|e| CollectionFolderError::io("remove", &path, e))?;
        changed += 1;
        if let Some(progress) = progress.as_deref_mut() {
            progress(stale, true);
        }
        prune_empty_dirs(
            path.parent()
                .map_or_else(|| root.to_path_buf(), Path::to_path_buf),
            root,
            loaded_dirs.as_ref(),
        );
    }
    // Re-baseline on what was just written, in scope only: foreign
    // preserved files stay unbaselined, so the next save preserves
    // them again instead of adopting and later deleting them.
    if let Ok(mut map) = baselines().lock() {
        let entry = map.entry(canonical_root(root)).or_default();
        for (relative, text) in &tree {
            if in_scope(relative) && !preserve_paths.contains(relative) {
                entry.insert(relative.clone(), content_hash(text.as_bytes()));
            }
        }
        for stale in old_set.difference(&new_set) {
            if in_scope(stale) && !preserved.contains(stale) {
                entry.remove(stale);
            }
        }
    }
    let secret_files = secret_files_in_tree(&tree, options);
    let mut warnings = Vec::new();
    if !secret_files.is_empty() {
        warnings.push(format!(
            "literal auth secrets are stored in plaintext in {} — do not commit or push them; use {{{{variables}}}} with secret environment values instead",
            secret_files.join(", ")
        ));
        log::warn!("collection folder {}: {}", root.display(), warnings[0]);
    }
    Ok(WriteReport {
        changed,
        preserved_foreign,
        secret_files,
        warnings,
    })
}

/// Tree files holding literal auth secrets, when the write kept
/// secrets at all.
fn secret_files_in_tree(tree: &[(String, String)], options: ExportOptions) -> Vec<String> {
    if !options.include_secrets {
        return Vec::new();
    }
    tree.iter()
        .filter(|(_, text)| text_has_secret_literal(text))
        .map(|(path, _)| path.clone())
        .collect()
}

/// Carries the existing marker's extra `ignore` entries into the
/// regenerated marker text.
fn merge_marker_extras(root: &Path, regenerated: &str) -> String {
    let existing = fs::read_to_string(root.join(OPENCOLLECTION_YML)).unwrap_or_default();
    if existing.is_empty() {
        return regenerated.to_owned();
    }
    let Ok(old) = crate::yaml_from_str::<serde_json::Value>(&existing) else {
        return regenerated.to_owned();
    };
    let Ok(mut new) = crate::yaml_from_str::<serde_json::Value>(regenerated) else {
        return regenerated.to_owned();
    };
    let mut changed = false;
    if let Some(ignore) = old
        .pointer("/extensions/bruno/ignore")
        .and_then(serde_json::Value::as_array)
    {
        let mut merged: Vec<serde_json::Value> = vec![
            serde_json::Value::String("node_modules".to_owned()),
            serde_json::Value::String(".git".to_owned()),
        ];
        for entry in ignore {
            if !merged.contains(entry) {
                merged.push(entry.clone());
                changed = true;
            }
        }
        if changed {
            new["extensions"]["bruno"]["ignore"] = serde_json::Value::Array(merged);
        }
    }
    if changed {
        serde_yaml_bw::to_string(&new).unwrap_or_else(|_| regenerated.to_owned())
    } else {
        regenerated.to_owned()
    }
}

/// Removes `dir` and its now-empty parents up to `root`. In a scoped
/// write only loaded directories are pruned: an unloaded ancestor is
/// left standing even when it has become empty.
fn prune_empty_dirs(mut dir: PathBuf, root: &Path, loaded_dirs: Option<&BTreeSet<String>>) {
    while dir != root {
        if let Some(dirs) = loaded_dirs {
            let relative = dir.strip_prefix(root).map_or_else(
                |_| String::new(),
                |rel| rel.to_string_lossy().replace('\\', "/"),
            );
            if !dirs.contains(&relative) {
                break;
            }
        }
        if fs::remove_dir(&dir).is_err() {
            break;
        }
        match dir.parent() {
            Some(parent) => dir = parent.to_path_buf(),
            None => break,
        }
    }
}

/// Writes `text` to `path` via a uniquely named temp file in the
/// same directory, fsynced before an atomic rename (and the
/// directory fsynced after, on Unix), so a crash mid-write never
/// leaves a torn or vanished YAML file behind, and two writers in
/// one process never share a temp name.
pub(crate) fn atomic_write(path: &Path, text: &str) -> Result<()> {
    atomic_write_bytes(path, text.as_bytes())
}

fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut last_error = None;
    for _ in 0..16 {
        let unique = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = dir.join(format!(
            ".{}.tmp-{}-{nanos}-{unique}",
            path.file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            std::process::id()
        ));
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(CollectionFolderError::io("write", &tmp, e)),
        };
        let written = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|e| CollectionFolderError::io("write", &tmp, e));
        drop(file);
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        // Keep the replaced file's permissions where the platform
        // has them; a save must not widen a private file.
        #[cfg(unix)]
        if let Ok(meta) = fs::metadata(path) {
            let _ = fs::set_permissions(&tmp, meta.permissions());
        }
        match fs::rename(&tmp, path) {
            Ok(()) => {
                #[cfg(unix)]
                if let Ok(dir_file) = fs::File::open(dir) {
                    let _ = dir_file.sync_all();
                }
                return Ok(());
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                last_error = Some(CollectionFolderError::io("replace", path, e));
            }
        }
    }
    Err(
        last_error.unwrap_or_else(|| CollectionFolderError::Unreadable {
            path: path.display().to_string(),
            why: "could not create a unique temp file".to_owned(),
        }),
    )
}

// ── Canonical identity, baselines, and folder-state guards ────────────────

/// `root` as identity sees it: canonicalized when it exists (symlinks
/// resolved, `.`/`..` gone, the Windows `\\?\` prefix stripped), else
/// made absolute and normalized lexically. Two spellings of one
/// folder — a symlink, a relative path, a `a/../a` detour — are one
/// collection with one set of ids, tabs and secrets.
/// Windows `canonicalize` returns verbatim `\\?\` paths; every
/// comparison against a stripped root must strip the other side
/// too, or nothing is ever "inside" on Windows.
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    }
}

pub fn canonical_root(root: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(root) {
        return strip_verbatim(canonical);
    }
    let absolute = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(root)
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    // Canonicalize the nearest existing ancestor and re-attach the
    // rest: identity must not change when the folder is created.
    // On Windows the lexical form can carry 8.3 short names
    // (`RUNNER~1`) that canonicalize expands once the path exists,
    // which would mint a second identity for the same folder.
    let mut ancestor = out.as_path();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(canonical) = fs::canonicalize(ancestor) {
            let mut resolved = strip_verbatim(canonical);
            for part in rest.iter().rev() {
                resolved.push(part);
            }
            return resolved;
        }
        match (ancestor.parent(), ancestor.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                ancestor = parent;
            }
            _ => return out,
        }
    }
}

/// Whether `path` (a directory about to be descended into) stays
/// inside `root_canonical` and is not a directory already visited:
/// a symlink cycle or a link out of the collection is never followed,
/// so a cloned folder cannot make a scan loop forever or read (and
/// later delete) files outside itself.
fn descendable(path: &Path, root_canonical: &Path, visited: &mut HashSet<PathBuf>) -> bool {
    let Ok(canonical) = fs::canonicalize(path).map(strip_verbatim) else {
        return false;
    };
    if !canonical.starts_with(root_canonical) {
        return false;
    }
    visited.insert(canonical)
}

/// Every `.bru` file under `root`, `/`-separated relative paths,
/// sorted. Symlinked directories are not followed (see
/// [`descendable`]); a symlinked `.bru` file is listed, its target
/// judged by the caller.
fn bru_files_relative(root: &Path) -> Vec<String> {
    fn walk(
        dir: &Path,
        root: &Path,
        root_canonical: &Path,
        ignore: &[String],
        visited: &mut HashSet<PathBuf>,
        out: &mut Vec<String>,
    ) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<(PathBuf, bool)> = entries
            .flatten()
            .map(|e| {
                let is_dir = entry_is_dir(&e);
                (e.path(), is_dir)
            })
            .collect();
        paths.sort();
        for (path, is_dir) in paths {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if is_ignored(ignore, &relative) {
                continue;
            }
            if is_dir {
                if !SKIP_DIRS.contains(&name.as_str())
                    && !name.starts_with('.')
                    && descendable(&path, root_canonical, visited)
                {
                    walk(&path, root, root_canonical, ignore, visited, out);
                }
            } else if name.to_ascii_lowercase().ends_with(".bru") {
                out.push(relative);
            }
        }
    }
    let root_canonical = canonical_root(root);
    let mut visited = HashSet::from([root_canonical.clone()]);
    let mut out = Vec::new();
    walk(
        root,
        root,
        &root_canonical,
        &ignore_entries(root),
        &mut visited,
        &mut out,
    );
    out.sort();
    out
}

/// The persistent record a migration leaves when some `.bru` files
/// could not be imported and stay on disk: which files they are, so
/// the folder reads as "migrated, with these kept" instead of a
/// mixed folder nobody can tell apart from a half-finished crash.
const MIGRATION_STATUS: &str = ".nyawit/migration-status.json";
/// The in-flight migration journal: written before the swap, removed
/// only after verification, so a crash or cancel mid-migration is
/// resumable/rollable-back instead of a silent half-state.
const MIGRATION_JOURNAL: &str = ".nyawit/migration-journal.json";

fn kept_bru_files(root: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(root.join(MIGRATION_STATUS)) else {
        return Vec::new();
    };
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    doc.get("kept_bru_files")
        .and_then(|v| v.as_array())
        .map_or_else(Vec::new, |list| {
            list.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
}

/// What format state a collection folder is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BruFolderState {
    /// Plain `OpenCollection` YAML (or no `.bru` at all).
    Yaml,
    /// Legacy `.bru`, not yet migrated: the migration-dialog case.
    Legacy,
    /// YAML marker beside `.bru` files no migration recorded: a
    /// half-finished migration or files copied in by hand. The
    /// folder is quarantined — reads and saves refuse — until the
    /// user migrates/resolves it, so the `.bru` requests can never
    /// silently vanish from the tree or be deleted as stale.
    Mixed { bru_files: Vec<String> },
    /// Migrated, with `.bru` files the importer could not read kept
    /// on disk and recorded in `.nyawit/migration-status.json`.
    Incomplete { kept_bru_files: Vec<String> },
}

/// The format state of the folder at `root` (see [`BruFolderState`]).
pub fn bru_folder_state(root: &Path) -> BruFolderState {
    let bru = bru_files_relative(root);
    if bru.is_empty() {
        return BruFolderState::Yaml;
    }
    if !root.join(OPENCOLLECTION_YML).is_file() {
        return BruFolderState::Legacy;
    }
    let kept = kept_bru_files(root);
    let unrecorded: Vec<String> = bru
        .iter()
        .filter(|file| !kept.contains(file))
        .cloned()
        .collect();
    if unrecorded.is_empty() {
        BruFolderState::Incomplete {
            kept_bru_files: kept,
        }
    } else {
        BruFolderState::Mixed {
            bru_files: unrecorded,
        }
    }
}

/// The quarantine refusal for a mixed folder, when it is one.
fn mixed_quarantine(root: &Path) -> Option<CollectionFolderError> {
    quarantine_error(root, &bru_folder_state(root))
}

/// The quarantine refusal for an already-computed folder state, so a
/// caller that also needs the state walks the folder only once.
fn quarantine_error(root: &Path, state: &BruFolderState) -> Option<CollectionFolderError> {
    match state {
        BruFolderState::Mixed { bru_files } => Some(CollectionFolderError::Unreadable {
            path: root.display().to_string(),
            why: format!(
                "this folder mixes OpenCollection YAML with legacy .bru files ({}), so it is quarantined: nothing is read or saved over it until the .bru files are migrated or removed",
                bru_files.join(", ")
            ),
        }),
        _ => None,
    }
}

/// Ensures `root/.gitignore` carries every line in `entries`
/// (creating the file when absent), so local state and migration
/// backups under `.nyawit/` — plaintext `.bru` copies included —
/// can never be committed by an add-everything commit, even in a
/// collection-level repository Bruno created without one.
fn ensure_gitignore_entries(root: &Path, entries: &[&str]) -> Result<()> {
    let path = root.join(".gitignore");
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let missing: Vec<&str> = entries
        .iter()
        .copied()
        .filter(|entry| {
            !existing
                .lines()
                .any(|line| line.trim() == *entry || line.trim() == entry.trim_end_matches('/'))
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("# Local app state and migration backups (may hold secrets)\n");
    for entry in missing {
        text.push_str(entry);
        text.push('\n');
    }
    atomic_write(&path, &text)
}

/// Makes `path` private to the owner on Unix (0700 directory /
/// 0600 file): migration backups hold plaintext credentials.
fn make_private(path: &Path, is_dir: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = if is_dir { 0o700 } else { 0o600 };
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, is_dir);
}

/// Content hash of one file's bytes, for baselines and journals.
fn content_hash(bytes: &[u8]) -> String {
    nyawit_core::auth_sign::sha256_hex(bytes)
}

/// The last-read content hash of every managed file in a folder,
/// keyed by canonical root: the baseline a save checks against, so
/// an external edit (Bruno, an editor, a `git pull`) between read
/// and save is a named conflict, never a silent overwrite, and a
/// file that appeared since the read is foreign — preserved, never
/// deleted as stale. Process-local by design: a fresh process
/// baselines on its first read, exactly when its model is built.
fn baselines() -> &'static Mutex<HashMap<PathBuf, BTreeMap<String, String>>> {
    static MAP: std::sync::OnceLock<Mutex<HashMap<PathBuf, BTreeMap<String, String>>>> =
        std::sync::OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Hashes the managed files of `root` whose parent directory is in
/// `scope` (all of them when `scope` is `None`) into the baseline,
/// replacing entries in that scope and keeping deeper ones a lazy
/// load has not reached yet.
fn capture_baseline(root: &Path, scope: Option<&BTreeSet<String>>) {
    let mut fresh: BTreeMap<String, String> = BTreeMap::new();
    match scope {
        None => {
            for relative in managed_yaml_files(root) {
                if let Ok(bytes) = fs::read(root.join(&relative)) {
                    fresh.insert(relative, content_hash(&bytes));
                }
            }
        }
        Some(dirs) => capture_scoped_baseline(root, dirs, &mut fresh),
    }
    if let Ok(mut map) = baselines().lock() {
        let entry = map.entry(canonical_root(root)).or_default();
        match scope {
            None => *entry = fresh,
            Some(_) => entry.extend(fresh),
        }
    }
}

fn hash_managed_baseline_file(path: &Path, relative: &str, fresh: &mut BTreeMap<String, String>) {
    if matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("yml" | "yaml" | "bru")
    ) && is_managed_file(path, relative)
        && let Ok(bytes) = fs::read(path)
    {
        fresh.insert(relative.to_owned(), content_hash(&bytes));
    }
}

fn walk_baseline_dir(
    dir: &Path,
    root: &Path,
    ignore: &[String],
    root_canonical: &Path,
    visited: &mut HashSet<PathBuf>,
    fresh: &mut BTreeMap<String, String>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry_is_dir(&entry);
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if is_ignored(ignore, &relative) {
            continue;
        }
        if is_dir {
            if !SKIP_DIRS.contains(&name.as_str())
                && !name.starts_with('.')
                && descendable(&path, root_canonical, visited)
            {
                walk_baseline_dir(&path, root, ignore, root_canonical, visited, fresh);
            }
        } else {
            hash_managed_baseline_file(&path, &relative, fresh);
        }
    }
}

fn direct_baseline_files(
    dir: &Path,
    root: &Path,
    ignore: &[String],
    fresh: &mut BTreeMap<String, String>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry_is_dir(&entry) {
            continue;
        }
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if is_ignored(ignore, &relative) {
            continue;
        }
        hash_managed_baseline_file(&path, &relative, fresh);
    }
}

/// Hashes only the managed files a scoped lazy read can see — the
/// marker, everything under `environments/`, and the direct files of
/// each directory in `scope` — instead of walking and parsing every
/// file in the whole collection only to discard the out-of-scope
/// results.
fn capture_scoped_baseline(
    root: &Path,
    scope: &BTreeSet<String>,
    fresh: &mut BTreeMap<String, String>,
) {
    let ignore = ignore_entries(root);
    let root_canonical = canonical_root(root);
    if !is_ignored(&ignore, OPENCOLLECTION_YML) {
        let marker = root.join(OPENCOLLECTION_YML);
        if let Ok(bytes) = fs::read(&marker) {
            fresh.insert(OPENCOLLECTION_YML.to_owned(), content_hash(&bytes));
        }
    }
    let env_dir = root.join("environments");
    if env_dir.is_dir() && !is_ignored(&ignore, "environments") {
        let mut visited = HashSet::from([root_canonical.clone()]);
        if descendable(&env_dir, &root_canonical, &mut visited) {
            walk_baseline_dir(
                &env_dir,
                root,
                &ignore,
                &root_canonical,
                &mut visited,
                fresh,
            );
        }
    }
    for scope_dir in scope {
        if scope_dir.is_empty() {
            direct_baseline_files(root, root, &ignore, fresh);
            continue;
        }
        let mut dir = root.to_path_buf();
        let mut relative_so_far = String::new();
        let mut visited = HashSet::from([root_canonical.clone()]);
        let mut reachable = true;
        for part in scope_dir.split('/').filter(|part| !part.is_empty()) {
            if !relative_so_far.is_empty() {
                relative_so_far.push('/');
            }
            relative_so_far.push_str(part);
            if is_ignored(&ignore, &relative_so_far)
                || part.starts_with('.')
                || SKIP_DIRS.contains(&part)
            {
                reachable = false;
                break;
            }
            dir.push(part);
            if !dir.is_dir() || !descendable(&dir, &root_canonical, &mut visited) {
                reachable = false;
                break;
            }
        }
        if reachable {
            direct_baseline_files(&dir, root, &ignore, fresh);
        }
    }
}

/// Re-baselines `root` from disk in full. Direct file operations
/// that change a collection folder outside [`write`] (rename,
/// delete, ignore) call this afterwards, so the next save does not
/// mistake the app's own operation for an external edit.
pub fn refresh_baseline(root: &Path) {
    capture_baseline(root, None);
}

/// Forgets `root`'s baseline (the folder was removed or replaced):
/// the next save writes without a conflict check, as a first save
/// into a folder this process never read does.
pub fn forget_baseline(root: &Path) {
    if let Ok(mut map) = baselines().lock() {
        map.remove(&canonical_root(root));
    }
}

fn baseline_of(root: &Path) -> Option<BTreeMap<String, String>> {
    baselines()
        .lock()
        .ok()
        .and_then(|map| map.get(&canonical_root(root)).cloned())
}

/// What one [`write_report`] did, beyond the changed-file count:
/// foreign files preserved instead of deleted as stale, and files
/// the write put literal auth secrets into (plaintext in YAML —
/// the caller warns before commit/push; the values never appear
/// here, only the file names).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteReport {
    pub changed: usize,
    pub preserved_foreign: Vec<String>,
    pub secret_files: Vec<String>,
    pub warnings: Vec<String>,
}

/// Whether `text` (a YAML request/folder/marker document) carries a
/// literal credential: an auth-ish key with a non-empty value that
/// is not a `{{variable}}` placeholder, `inherit`, or `none`.
fn text_has_secret_literal(text: &str) -> bool {
    const KEYS: [&str; 14] = [
        "token",
        "password",
        "passwd",
        "secret",
        "clientsecret",
        "client_secret",
        "apikey",
        "api_key",
        "api-key",
        "authorization",
        "cookie",
        "privatekey",
        "private_key",
        "access_token",
    ];
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key
            .trim()
            .trim_start_matches('-')
            .trim()
            .trim_matches('"')
            .to_ascii_lowercase();
        if !KEYS.contains(&key.as_str()) {
            continue;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'');
        if value.is_empty()
            || value == "inherit"
            || value == "none"
            || value == "null"
            || value == "~"
            || value == "true"
            || value == "false"
            || (value.starts_with("{{") && value.ends_with("}}"))
            || value.starts_with('{')
            || value.starts_with('[')
        {
            continue;
        }
        if nyawit_core::secrets::is_secret_value(value) {
            return true;
        }
    }
    false
}

/// The YAML files under `root` holding literal auth secrets in
/// plaintext — what a commit/push warning names. File names only,
/// never values.
pub fn secret_auth_files(root: &Path) -> Vec<String> {
    managed_yaml_files(root)
        .into_iter()
        .filter(|relative| {
            fs::read_to_string(root.join(relative)).is_ok_and(|text| text_has_secret_literal(&text))
        })
        .collect()
}

/// Unknown top-level (and `info`/`http`) keys of the existing
/// document carried into the regenerated one: a field a newer
/// Bruno (or a hand edit) added survives a Nyawit save instead of
/// vanishing, while known keys the model deleted stay deleted.
fn merge_unknown_fields(relative: &str, existing: &str, regenerated: &str) -> String {
    const KNOWN: [&str; 16] = [
        "opencollection",
        "bundled",
        "info",
        "http",
        "graphql",
        "request",
        "runtime",
        "docs",
        "examples",
        "settings",
        "extensions",
        "name",
        "variables",
        "extends",
        "specs",
        "collections",
    ];
    const KNOWN_INFO: [&str; 6] = ["name", "type", "seq", "tags", "description", "summary"];
    let (Ok(old), Ok(mut new)) = (
        crate::yaml_from_str::<serde_json::Value>(existing),
        crate::yaml_from_str::<serde_json::Value>(regenerated),
    ) else {
        return regenerated.to_owned();
    };
    let (Some(old_map), Some(new_map)) = (old.as_object(), new.as_object_mut()) else {
        return regenerated.to_owned();
    };
    let mut changed = false;
    for (key, value) in old_map {
        if !KNOWN.contains(&key.as_str()) && !new_map.contains_key(key) {
            new_map.insert(key.clone(), value.clone());
            changed = true;
        }
    }
    for section in ["info", "http", "graphql"] {
        let (Some(old_section), Some(new_section)) = (
            old_map.get(section).and_then(|v| v.as_object()),
            new_map.get_mut(section).and_then(|v| v.as_object_mut()),
        ) else {
            continue;
        };
        for (key, value) in old_section {
            let known = section == "info" && KNOWN_INFO.contains(&key.as_str());
            if !known && !new_section.contains_key(key) {
                // For http/graphql only truly unknown keys ride
                // along; a known key absent from the regenerated
                // document was deleted in the model. The known set
                // is the exporter's vocabulary.
                const KNOWN_HTTP: [&str; 10] = [
                    "method",
                    "url",
                    "headers",
                    "params",
                    "auth",
                    "body",
                    "query",
                    "variables",
                    "operationName",
                    "extensions",
                ];
                if section != "info" && KNOWN_HTTP.contains(&key.as_str()) {
                    continue;
                }
                new_section.insert(key.clone(), value.clone());
                changed = true;
            }
        }
    }
    let _ = relative;
    if changed {
        serde_yaml_bw::to_string(&new).unwrap_or_else(|_| regenerated.to_owned())
    } else {
        regenerated.to_owned()
    }
}

/// Compatibility warnings for opening `root`: unknown fields a save
/// preserves but this build does not model, and comments / key
/// order a save does not preserve. Capped, with a summary line.
fn compatibility_warnings(root: &Path, files: &[(String, String)]) -> Vec<String> {
    const KNOWN: [&str; 16] = [
        "opencollection",
        "bundled",
        "info",
        "http",
        "graphql",
        "request",
        "runtime",
        "docs",
        "examples",
        "settings",
        "extensions",
        "name",
        "variables",
        "extends",
        "specs",
        "collections",
    ];
    let mut warnings = Vec::new();
    let mut commented = 0usize;
    for (relative, text) in files {
        if !(relative.ends_with(".yml") || relative.ends_with(".yaml")) {
            continue;
        }
        if text.lines().any(|line| line.trim_start().starts_with('#')) {
            commented += 1;
        }
        if let Ok(doc) = crate::yaml_from_str::<serde_json::Value>(text)
            && let Some(map) = doc.as_object()
        {
            for key in map.keys() {
                if !KNOWN.contains(&key.as_str()) && warnings.len() < 20 {
                    warnings.push(format!(
                        "{relative}: field \"{key}\" is not modelled by this build; it is preserved on save"
                    ));
                }
            }
        }
    }
    if commented > 0 {
        warnings.push(format!(
            "{commented} YAML file(s) in {} carry comments; a save preserves unknown fields but not comments or key order",
            root.display()
        ));
    }
    warnings
}

/// Copies a collection folder tree for Clone: everything except
/// `.git`, `.nyawit/` (migration backups and local state),
/// `.env*` (secrets), `node_modules`, and symlinks that leave the
/// source. Returns how many files were copied. The copy is
/// verified file-by-file against the source hashes; a mismatch
/// removes the partial target and errors.
pub fn clone_collection_tree(source: &Path, target: &Path) -> Result<usize> {
    copy_tree_filtered(source, target, true)
}

/// Moves a directory, across filesystems when `rename` cannot:
/// copy, verify every file's hash, then remove the source. A
/// failure leaves the source untouched and removes the partial
/// target. Everything moves, `.git` included — a move is a
/// relocation, not a clone.
pub fn move_dir(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|e| CollectionFolderError::io("create", parent, e))?;
    }
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Cross-device (or a rename the OS refused): copy-verify-delete.
    copy_tree_filtered(from, to, false)?;
    fs::remove_dir_all(from).map_err(|e| CollectionFolderError::io("remove", from, e))
}

fn copy_tree_filtered(source: &Path, target: &Path, for_clone: bool) -> Result<usize> {
    fn collect(
        dir: &Path,
        source: &Path,
        for_clone: bool,
        out: &mut Vec<(String, PathBuf)>,
    ) -> Result<()> {
        let entries = fs::read_dir(dir).map_err(|e| CollectionFolderError::io("read", dir, e))?;
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let relative = path
                .strip_prefix(source)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if for_clone
                && (name == ".git"
                    || name == ".nyawit"
                    || name == "node_modules"
                    || name.starts_with(".env"))
            {
                continue;
            }
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| CollectionFolderError::io("read", &path, e))?;
            if meta.file_type().is_symlink() {
                // A link is copied as its target's content only
                // when the target stays inside the source; an
                // escaping link is skipped for a clone and refused
                // for a move (deleting the source would orphan it).
                let inside = fs::canonicalize(&path).is_ok_and(|canonical| {
                    strip_verbatim(canonical).starts_with(canonical_root(source))
                });
                if !inside {
                    if for_clone {
                        continue;
                    }
                    return Err(CollectionFolderError::Unreadable {
                        path: path.display().to_string(),
                        why: "a symlink points outside the folder; move it by hand first"
                            .to_owned(),
                    });
                }
                if path.is_dir() {
                    collect(&path, source, for_clone, out)?;
                } else {
                    out.push((relative, path));
                }
            } else if meta.is_dir() {
                collect(&path, source, for_clone, out)?;
            } else if meta.is_file() {
                out.push((relative, path));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    collect(source, source, for_clone, &mut files)?;
    let result = (|| -> Result<usize> {
        fs::create_dir_all(target).map_err(|e| CollectionFolderError::io("create", target, e))?;
        for (relative, from) in &files {
            let to = target.join(relative);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| CollectionFolderError::io("create", parent, e))?;
            }
            let bytes = fs::read(from).map_err(|e| CollectionFolderError::io("read", from, e))?;
            atomic_write_bytes(&to, &bytes)?;
            let copied = fs::read(&to).map_err(|e| CollectionFolderError::io("read", &to, e))?;
            if content_hash(&copied) != content_hash(&bytes) {
                return Err(CollectionFolderError::Unreadable {
                    path: to.display().to_string(),
                    why: "the copy does not match the source; the partial copy was removed"
                        .to_owned(),
                });
            }
        }
        Ok(files.len())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(target);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_core::domain::request::{BodyType, HttpMethod, RawBodyType};
    use nyawit_testkit::TempDir;

    fn sample_env() -> AppEnvironment {
        AppEnvironment {
            id: "env1".to_owned(),
            name: "dev".to_owned(),
            variables: [("baseUrl".to_owned(), "https://dev.example".to_owned())]
                .into_iter()
                .collect(),
            is_active: false,
            var_meta: Default::default(),
            extends: None,
        }
    }

    fn sample_request() -> SavedRequest {
        let mut request = SavedRequest::new_in_group("col".to_owned(), None, "r1".to_owned(), 0);
        request.name = "Login".to_owned();
        request.method = HttpMethod::Post;
        request.url = "https://x.io/login".to_owned();
        request.body_type = BodyType::Raw(RawBodyType::Json);
        request.body = "{\"u\": \"ada\"}".to_owned();
        request
    }

    #[test]
    fn bruno_docs_tags_and_assertions_survive_a_save() {
        // Bruno 4.4.0's own file shapes, as its GUI wrote them.
        let dir = TempDir::new("collection-folder-docs-tags");
        let root = dir.path().join("shop");
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join(OPENCOLLECTION_YML),
            "opencollection: 1.0.0\ninfo:\n  name: Shop API\n  tags:\n    - audit\nbundled: false\ndocs:\n  content: |-\n    # Shop Collection\n  type: text/markdown\n",
        )
        .unwrap();
        fs::write(
            root.join("users/folder.yml"),
            "info:\n  name: users\n  type: folder\n  seq: 1\n  tags:\n    - folder-tag\nrequest:\n  auth: inherit\ndocs:\n  content: |-\n    # Folder users\n  type: text/markdown\n",
        )
        .unwrap();
        fs::write(
            root.join("users/get-users.yml"),
            "info:\n  name: Get Users\n  type: http\n  seq: 1\n  tags:\n    - smoke\n    - regression\nhttp:\n  method: GET\n  url: https://x.io/users\nruntime:\n  assertions:\n    - expression: res.status\n      operator: eq\n      value: \"200\"\n    - expression: res.body.ok\n      operator: isTruthy\n      disabled: true\ndocs: |\n  # Get Users\n",
        )
        .unwrap();

        // Lazy shallow read already carries folder meta + stub tags.
        let shallow = read_shallow(&root).unwrap();
        let shallow_ic = &shallow.outcome.collections[0];
        assert_eq!(shallow_ic.collection.tags, ["audit"]);
        assert!(shallow_ic.collection.docs.contains("# Shop Collection"));
        assert_eq!(shallow_ic.groups[0].tags, ["folder-tag"]);
        assert!(shallow_ic.groups[0].docs.contains("# Folder users"));

        let outcome = read(&root).unwrap();
        let imported = &outcome.collections[0];
        let req = imported.all_requests()[0].clone();
        assert_eq!(req.tags, ["smoke", "regression"]);
        assert_eq!(req.assertions.len(), 2);
        assert!(!req.assertions[1].enabled);
        let groups: Vec<Group> = imported.all_groups().into_iter().map(Group::from).collect();
        write(
            &root,
            &imported.collection,
            &groups,
            std::slice::from_ref(&req),
            None,
            ExportOptions::default(),
        )
        .unwrap();

        // Saving from Nyawit does not strip Bruno's docs/tags, and
        // keeps Bruno's shapes (docs object at collection/folder,
        // scalar at request, disabled assertion flagged).
        let marker = fs::read_to_string(root.join(OPENCOLLECTION_YML)).unwrap();
        assert!(marker.contains("content:"), "{marker}");
        assert!(marker.contains("type: text/markdown"), "{marker}");
        assert!(marker.contains("- audit"), "{marker}");
        let folder = fs::read_to_string(root.join("users/folder.yml")).unwrap();
        assert!(folder.contains("- folder-tag"), "{folder}");
        assert!(folder.contains("# Folder users"), "{folder}");
        let request_file = fs::read_to_string(root.join("users/get-users.yml")).unwrap();
        assert!(request_file.contains("- smoke"), "{request_file}");
        assert!(request_file.contains("disabled: true"), "{request_file}");
        assert!(!request_file.contains("content:"), "{request_file}");

        let back = read(&root).unwrap();
        let back_ic = &back.collections[0];
        assert_eq!(back_ic.collection.tags, ["audit"]);
        assert_eq!(back_ic.groups[0].tags, ["folder-tag"]);
        assert_eq!(back_ic.all_requests()[0].tags, ["smoke", "regression"]);
        assert_eq!(back_ic.all_requests()[0].assertions, req.assertions);

        // Deleting collection docs in the model deletes them on disk.
        let mut collection = imported.collection.clone();
        collection.docs.clear();
        write(
            &root,
            &collection,
            &groups,
            std::slice::from_ref(&req),
            None,
            ExportOptions::default(),
        )
        .unwrap();
        let marker = fs::read_to_string(root.join(OPENCOLLECTION_YML)).unwrap();
        assert!(!marker.contains("Shop Collection"), "{marker}");
    }

    #[test]
    fn create_makes_a_yaml_marked_folder_and_refuses_foreign_ones() {
        let dir = TempDir::new("collection-folder-create");
        let root = dir.path().join("payments");
        create(&root, "Payments").unwrap();
        assert!(is_collection_folder(&root));
        assert!(root.join(OPENCOLLECTION_YML).is_file());
        assert!(!root.join(BRUNO_JSON).exists(), "no legacy marker created");
        assert!(
            !root.join("environments").exists(),
            "Bruno creates no environments folder"
        );
        // Creating again over our own folder is a no-op.
        create(&root, "Payments").unwrap();

        let empty = read(&root).unwrap();
        assert_eq!(empty.collections.len(), 1);
        assert_eq!(empty.collections[0].collection.name, "Payments");
        assert!(empty.collections[0].requests.is_empty());

        let foreign = dir.path().join("foreign");
        fs::create_dir_all(&foreign).unwrap();
        fs::write(foreign.join("notes.txt"), "hi").unwrap();
        assert!(matches!(
            create(&foreign, "Nope"),
            Err(CollectionFolderError::ForeignFolder(_))
        ));
        assert!(!is_collection_folder(&foreign));
        assert!(matches!(
            read(&foreign),
            Err(CollectionFolderError::NotCollectionFolder(_))
        ));
    }

    /// Environment secrets stay out of the folder even when the caller
    /// keeps request credentials: the file carries the name with
    /// `secret: true`, the value lives in local app data.
    #[test]
    fn environment_secrets_never_enter_the_folder() {
        let dir = TempDir::new("collection-folder-env-secrets");
        let root = dir.path().join("demo");
        create(&root, "Demo").unwrap();
        let mut collection = Collection::new("Demo".to_owned());
        collection.id = "col".to_owned();
        let mut env = sample_env();
        env.variables
            .insert("apiKey".to_owned(), "s3cret-value".to_owned());
        env.variables
            .insert("token".to_owned(), "cred-value".to_owned());
        env.var_meta.insert(
            "apiKey".to_owned(),
            nyawit_core::domain::environment::EnvVarMeta {
                secret: true,
                ..Default::default()
            },
        );
        write(
            &root,
            &collection,
            &[],
            &[],
            Some(&[env]),
            ExportOptions {
                include_secrets: true,
            },
        )
        .unwrap();
        let text = fs::read_to_string(root.join("environments/dev.yml")).unwrap();
        assert!(!text.contains("s3cret-value"), "{text}");
        assert!(!text.contains("cred-value"), "{text}");
        assert!(text.contains("secret: true"), "{text}");
        assert!(text.contains("https://dev.example"), "{text}");

        let outcome = read(&root).unwrap();
        let env = &outcome.environments[0];
        assert_eq!(env.variables["apiKey"], "");
        assert!(env.var_meta["apiKey"].secret);
        assert_eq!(env.variables["token"], "");
        assert!(env.var_meta["token"].secret);
    }

    #[test]
    fn write_then_read_round_trips_requests_groups_and_environments() {
        let dir = TempDir::new("collection-folder-round-trip");
        let root = dir.path().join("demo");
        create(&root, "Demo").unwrap();

        let mut collection = Collection::new("Demo".to_owned());
        collection.id = "col".to_owned();
        let env = sample_env();
        let changed = write(
            &root,
            &collection,
            &[],
            &[sample_request()],
            Some(&[env]),
            ExportOptions::default(),
        )
        .unwrap();
        assert!(changed >= 2, "request + environment written: {changed}");
        assert!(root.join("login.yml").is_file(), "{}", root.display());
        assert!(root.join("environments/dev.yml").is_file());

        let outcome = read(&root).unwrap();
        let read_back = &outcome.collections[0];
        assert_eq!(read_back.collection.name, "Demo");
        assert_eq!(read_back.requests.len(), 1);
        assert_eq!(read_back.requests[0].name, "Login");
        assert_eq!(read_back.requests[0].method, HttpMethod::Post);
        assert_eq!(read_back.requests[0].body, "{\"u\": \"ada\"}");
        assert_eq!(outcome.environments.len(), 1);
        assert_eq!(outcome.environments[0].name, "dev");
        assert_eq!(
            outcome.environments[0].variables["baseUrl"],
            "https://dev.example"
        );
        // Ids are stable across reads: tabs reference requests by id, and
        // OpenCollection files carry no Nyawit ids of their own.
        let reread = read(&root).unwrap();
        assert_eq!(reread.collections[0].collection.id, read_back.collection.id);
        assert_eq!(
            reread.collections[0].requests[0].id,
            read_back.requests[0].id
        );
        assert_eq!(reread.environments[0].id, outcome.environments[0].id);

        // Writing the same tree again changes nothing on disk.
        let again = write(
            &root,
            &collection,
            &[],
            &[sample_request()],
            Some(&[sample_env()]),
            ExportOptions::default(),
        )
        .unwrap();
        assert_eq!(again, 0, "an unchanged tree rewrites no file");

        // Removing the request removes its file and nothing else lingers.
        let changed = write(
            &root,
            &collection,
            &[],
            &[],
            Some(&[]),
            ExportOptions::default(),
        )
        .unwrap();
        assert!(changed >= 2, "request + environment removed: {changed}");
        assert!(!root.join("login.yml").exists());
        assert!(!root.join("environments/dev.yml").exists());
        let outcome = read(&root).unwrap();
        assert!(outcome.collections[0].requests.is_empty());
    }

    /// Regression: `rekey` rewrites group ids to stable ones; a grouped
    /// request must follow its group's new id, or saves/history cannot
    /// find the folder the request lives in.
    #[test]
    fn grouped_requests_carry_their_groups_stable_id() {
        let dir = TempDir::new("collection-folder-group-id");
        let root = dir.path().join("demo");
        create(&root, "Demo").unwrap();

        let mut collection = Collection::new("Demo".to_owned());
        collection.id = "col".to_owned();
        let group = Group::new("col".to_owned(), true, "Items".to_owned(), 0);
        let mut request = sample_request();
        request.collection_id = "col".to_owned();
        request.group_id = Some(group.id.clone());
        write(
            &root,
            &collection,
            &[group],
            &[request],
            Some(&[]),
            ExportOptions::default(),
        )
        .unwrap();

        let outcome = read(&root).unwrap();
        let ic = &outcome.collections[0];
        let items = ic
            .all_groups()
            .into_iter()
            .find(|g| g.name == "Items")
            .expect("the Items group reads back");
        let listed = ic
            .all_requests()
            .into_iter()
            .find(|r| r.name == "Login")
            .expect("the grouped request reads back");
        assert_eq!(
            listed.group_id.as_deref(),
            Some(items.id.as_str()),
            "the request's group_id is its group's stable id"
        );
    }

    #[test]
    fn reads_a_handwritten_bruno_folder() {
        let dir = TempDir::new("collection-folder-bruno");
        let root = dir.path().join("handmade");
        fs::create_dir_all(root.join("04-auth")).unwrap();
        fs::create_dir_all(root.join("environments")).unwrap();
        fs::write(
            root.join("bruno.json"),
            r#"{"version":"1","name":"Bruno Demo","type":"collection"}"#,
        )
        .unwrap();
        fs::write(
            root.join("04-auth/login.yml"),
            "info:\n  name: Login\n  type: http\n  seq: 1\n\nhttp:\n  method: POST\n  url: https://x.io/login\n",
        )
        .unwrap();
        fs::write(
            root.join("environments/dev.yml"),
            "name: dev\nvariables:\n  - name: baseUrl\n    value: https://dev.example\n",
        )
        .unwrap();

        let outcome = read(&root).unwrap();
        let imported = &outcome.collections[0];
        assert_eq!(imported.collection.name, "Bruno Demo");
        assert_eq!(imported.groups.len(), 1);
        assert_eq!(imported.groups[0].name, "04-auth");
        assert_eq!(imported.groups[0].requests[0].name, "Login");
        assert_eq!(
            outcome.environments[0].variables["baseUrl"],
            "https://dev.example"
        );
    }

    #[test]
    fn a_legacy_bru_folder_reads_in_place_and_saving_migrates_it_to_yaml() {
        let dir = TempDir::new("collection-folder-bru-migration");
        let root = dir.path().join("legacy");
        fs::create_dir_all(root.join("04-auth")).unwrap();
        fs::create_dir_all(root.join("environments")).unwrap();
        fs::write(
            root.join("bruno.json"),
            r#"{"version":"1","name":"Legacy","type":"collection"}"#,
        )
        .unwrap();
        fs::write(
            root.join("04-auth/folder.bru"),
            "meta {\n  name: 04-auth\n  seq: 1\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("04-auth/login.bru"),
            "meta {\n  name: Login\n  type: http\n  seq: 1\n}\n\npost {\n  url: {{baseUrl}}/login\n  body: json\n  auth: bearer\n}\n\nbody:json {\n  {\"u\": \"ada\"}\n}\n\nauth:bearer {\n  token: {{token}}\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("environments/dev.bru"),
            "vars {\n  baseUrl: https://dev.example\n}\n\nvars:secret [\n  token\n]\n",
        )
        .unwrap();

        let outcome = read(&root).unwrap();
        let imported = &outcome.collections[0];
        assert_eq!(imported.collection.name, "Legacy");
        let login = imported.all_requests()[0].clone();
        assert_eq!(login.name, "Login");
        assert_eq!(outcome.environments[0].name, "dev");
        let groups: Vec<Group> = imported
            .all_groups()
            .into_iter()
            .map(|g| Group {
                id: g.id.clone(),
                parent_id: g.parent_id.clone(),
                parent_is_collection: g.parent_is_collection,
                name: g.name.clone(),
                display_name: String::new(),
                sort_order: g.sort_order,
                docs: String::new(),
                description: String::new(),
                tags: Vec::new(),
                defaults: Default::default(),
            })
            .collect();

        // Saving migrates: YAML tree in, .bru files out, identity kept.
        write(
            &root,
            &imported.collection,
            &groups,
            std::slice::from_ref(&login),
            Some(&outcome.environments),
            ExportOptions::default(),
        )
        .unwrap();
        assert!(root.join(OPENCOLLECTION_YML).is_file());
        assert!(root.join("04-auth/login.yml").is_file());
        assert!(root.join("04-auth/folder.yml").is_file());
        assert!(root.join("environments/dev.yml").is_file());
        assert!(
            !root.join("04-auth/login.bru").exists(),
            ".bru migrated away"
        );
        assert!(!root.join("04-auth/folder.bru").exists());
        assert!(!root.join("environments/dev.bru").exists());
        let yaml = fs::read_to_string(root.join("04-auth/login.yml")).unwrap();
        assert!(!yaml.contains("id:"), "no id in the file: {yaml}");
        assert!(yaml.contains("name: Login"), "{yaml}");

        let reread = read(&root).unwrap();
        assert_eq!(reread.collections[0].collection.id, imported.collection.id);
        assert_eq!(reread.collections[0].all_requests()[0].id, login.id);
        assert_eq!(reread.environments[0].id, outcome.environments[0].id);
        assert_eq!(
            reread.environments[0].variables["baseUrl"],
            "https://dev.example"
        );
        assert!(reread.environments[0].var_meta["token"].secret);
    }

    #[test]
    fn migrate_legacy_bru_reports_progress_and_leaves_yaml_folders_alone() {
        let dir = TempDir::new("collection-folder-bru-migrate-progress");
        let root = dir.path().join("legacy");
        fs::create_dir_all(root.join("auth")).unwrap();
        fs::create_dir_all(root.join("environments")).unwrap();
        fs::write(
            root.join("bruno.json"),
            r#"{"version":"1","name":"Legacy","type":"collection"}"#,
        )
        .unwrap();
        fs::write(
            root.join("auth/login.bru"),
            "meta {\n  name: Login\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/login\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("environments/dev.bru"),
            "vars {\n  baseUrl: https://dev.example\n}\n",
        )
        .unwrap();

        // Counting changes nothing on disk.
        let info = legacy_bru_info(&root).expect("a legacy folder");
        assert_eq!(info.bru_files, 3);
        assert_eq!(info.request_files, 2);
        assert_eq!(info.environment_files, 1);
        assert!(root.join("ping.bru").is_file());

        let mut stages = Vec::new();
        let report = migrate_legacy_bru(&root, &mut |p| stages.push(p)).unwrap();
        assert_eq!(report.requests, 2);
        assert_eq!(report.environments, 1);
        assert_eq!(report.bru_files_removed, 3);
        assert!(
            report.yaml_files >= 4,
            "marker + requests + env: {report:?}"
        );
        assert!(root.join(OPENCOLLECTION_YML).is_file());
        assert!(root.join("auth/login.yml").is_file());
        assert!(!root.join("auth/login.bru").exists());
        assert!(!is_legacy_bru_folder(&root));
        assert!(legacy_bru_info(&root).is_none());
        // Every stage reported, writing/removing per file.
        for stage in [
            BruMigrationStage::Scanning,
            BruMigrationStage::Reading,
            BruMigrationStage::WritingYaml,
            BruMigrationStage::RemovingBru,
            BruMigrationStage::Verifying,
        ] {
            assert!(
                stages.iter().any(|p| p.stage == stage),
                "stage {stage:?} reported: {stages:?}"
            );
        }
        assert!(
            stages
                .iter()
                .any(|p| p.stage == BruMigrationStage::WritingYaml && p.current == "ping.yml"),
            "per-file writing progress: {stages:?}"
        );

        // Migrating an already-YAML folder is a no-op.
        let again = migrate_legacy_bru(&root, &mut |_| {}).unwrap();
        assert_eq!(again.requests, 0);
        assert_eq!(again.bru_files_removed, 0);
        assert!(root.join("ping.yml").is_file());
    }

    #[test]
    fn migrate_legacy_bru_cancellable_stops_before_writing_to_disk() {
        let dir = TempDir::new("collection-folder-bru-cancel");
        let root = dir.path().join("legacy");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("bruno.json"),
            r#"{"version":"1","name":"Legacy","type":"collection"}"#,
        )
        .unwrap();
        fs::write(
            root.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
        )
        .unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(true);
        let err = migrate_legacy_bru_cancellable(&root, &cancel, &mut |_| {})
            .expect_err("must abort when cancelled");
        assert!(err.to_string().contains("cancelled"), "{err}");
        assert!(root.join("ping.bru").is_file());
        assert!(!root.join("ping.yml").exists());
    }

    #[test]
    fn migrate_with_backup_copies_bru_files_and_without_backup_keeps_none() {
        let write_legacy = |root: &Path| {
            fs::create_dir_all(root.join("environments")).unwrap();
            fs::write(
                root.join("bruno.json"),
                r#"{"version":"1","name":"Legacy","type":"collection"}"#,
            )
            .unwrap();
            fs::write(
                root.join("ping.bru"),
                "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
            )
            .unwrap();
            fs::write(
                root.join("environments/dev.bru"),
                "vars {\n  baseUrl: https://dev.example\n}\n",
            )
            .unwrap();
        };

        // Backup chosen: originals copied under .nyawit before YAML.
        let dir = TempDir::new("collection-folder-bru-backup");
        let root = dir.path().join("legacy");
        write_legacy(&root);
        let never = std::sync::atomic::AtomicBool::new(false);
        let mut stages = Vec::new();
        let report =
            migrate_legacy_bru_with_backup(&root, true, &never, &mut |p| stages.push(p.stage))
                .unwrap();
        let backup = report.backup_path.clone().expect("a backup folder");
        assert!(backup.starts_with(root.join(".nyawit")), "{backup:?}");
        assert_eq!(report.backup_files, 3);
        assert!(backup.join("bruno.json").is_file());
        assert!(backup.join("ping.bru").is_file());
        assert!(backup.join("environments/dev.bru").is_file());
        assert!(stages.contains(&BruMigrationStage::BackingUp));
        assert!(root.join("ping.yml").is_file());
        assert!(!root.join("ping.bru").exists());
        // The backup itself is never detected as a legacy folder.
        assert!(legacy_bru_info(&root).is_none());

        // Backup declined: no backup folder at all.
        let dir = TempDir::new("collection-folder-bru-no-backup");
        let root = dir.path().join("legacy");
        write_legacy(&root);
        let report = migrate_legacy_bru_with_backup(&root, false, &never, &mut |_| {}).unwrap();
        assert!(report.backup_path.is_none());
        assert_eq!(report.backup_files, 0);
        // `.nyawit/` may hold the migration status journal, but no
        // backup copy of the .bru originals was kept.
        let kept_backup = fs::read_dir(root.join(".nyawit")).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("bru-backup-")
            })
        });
        assert!(!kept_backup);
        assert!(root.join("ping.yml").is_file());
    }

    /// A nested YAML collection: root requests, two first-level folders
    /// whose `folder.yml` seq reverses their name order, a deeper
    /// folder, same-named requests, examples and an environment.
    fn nested_collection(root: &Path) {
        fs::create_dir_all(root.join("zeta/deep")).unwrap();
        fs::create_dir_all(root.join("alpha-dir")).unwrap();
        fs::create_dir_all(root.join("environments")).unwrap();
        fs::write(
            root.join(OPENCOLLECTION_YML),
            "opencollection: 1.0.0\ninfo:\n  name: Demo\nbundled: false\nrequest:\n  variables:\n    - name: baseUrl\n      value: https://x.io\n      description: Where it runs\n",
        )
        .unwrap();
        fs::write(
            root.join("environments/dev.yml"),
            "name: dev\nvariables:\n  - name: baseUrl\n    value: https://dev.example\n",
        )
        .unwrap();
        fs::write(
            root.join("alpha.yml"),
            "info:\n  name: Alpha\n  type: http\n  seq: 1\n\nhttp:\n  method: GET\n  url: https://x.io/alpha\n",
        )
        .unwrap();
        fs::write(
            root.join("beta.yml"),
            "info:\n  name: Beta\n  type: http\n  seq: 3\n\nhttp:\n  method: POST\n  url: \"{{baseUrl}}/beta\"\n  headers:\n    - name: Accept\n      value: application/json\n  auth:\n    type: bearer\n    token: \"{{token}}\"\n  body:\n    type: json\n    data: |-\n      {\"b\": 1}\n\nexamples:\n  - name: Success\n    description: ok case\n    request:\n      url: https://x.io/beta\n      method: POST\n      headers:\n        - name: content-type\n          value: application/json\n    response:\n      status: 200\n  - description: bad case\n    name: Failure\n    response:\n      status: 500\n",
        )
        .unwrap();
        fs::write(
            root.join("zeta/folder.yml"),
            "info:\n  name: zeta\n  type: folder\n  seq: 2\n\nrequest:\n  auth: inherit\n",
        )
        .unwrap();
        fs::write(
            root.join("alpha-dir/folder.yml"),
            "info:\n  name: alpha-dir\n  type: folder\n  seq: 4\n\nrequest:\n  auth: inherit\n",
        )
        .unwrap();
        fs::write(
            root.join("zeta/inner.yml"),
            "info:\n  name: Inner\n  type: http\n  seq: 1\n\nhttp:\n  method: PUT\n  url: \"{{baseUrl}}/inner\"\n  auth:\n    type: bearer\n    token: \"{{innerToken}}\"\n  body:\n    type: json\n    data: |-\n      {\"inner\": true}\n",
        )
        .unwrap();
        for (file, seq, which) in [("dup-a.yml", 2, "first"), ("dup-b.yml", 3, "second")] {
            fs::write(
                root.join("zeta").join(file),
                format!(
                    "info:\n  name: Dup\n  type: http\n  seq: {seq}\n\nhttp:\n  method: GET\n  url: https://x.io/dup\n  body:\n    type: json\n    data: |-\n      {{\"which\": \"{which}\"}}\n"
                ),
            )
            .unwrap();
        }
        fs::write(
            root.join("zeta/deep/folder.yml"),
            "info:\n  name: deep\n  type: folder\n  seq: 4\n\nrequest:\n  auth: inherit\n",
        )
        .unwrap();
        fs::write(
            root.join("zeta/deep/deeper.yml"),
            "info:\n  name: Deep\n  type: http\n  seq: 1\n\nhttp:\n  method: DELETE\n  url: https://x.io/deep\n",
        )
        .unwrap();
        fs::write(
            root.join("alpha-dir/in-alpha.yml"),
            "info:\n  name: In Alpha\n  type: http\n  seq: 1\n\nhttp:\n  method: GET\n  url: https://x.io/in-alpha\n",
        )
        .unwrap();
    }

    #[test]
    fn a_folder_shows_its_folder_yml_name_not_its_directory() {
        let dir = TempDir::new("collection-folder-display-name");
        let root = dir.path().join("demo");
        fs::create_dir_all(root.join("04-auth")).unwrap();
        fs::write(
            root.join(OPENCOLLECTION_YML),
            "opencollection: 1.0.0\ninfo:\n  name: Demo\nbundled: false\n",
        )
        .unwrap();
        fs::write(
            root.join("04-auth/folder.yml"),
            "info:\n  name: Auth\n  type: folder\n  seq: 1\n",
        )
        .unwrap();
        fs::write(
            root.join("04-auth/login.yml"),
            "info:\n  name: Login\n  type: http\n  seq: 1\n\nhttp:\n  method: GET\n  url: https://x.io/login\n",
        )
        .unwrap();
        let outcome = read(&root).unwrap();
        let group = &outcome.collections[0].groups[0];
        assert_eq!(group.name, "04-auth", "the directory is the identity");
        assert_eq!(group.label(), "Auth", "folder.yml names it for the UI");
        let shallow = read_shallow(&root).unwrap();
        assert_eq!(shallow.outcome.collections[0].groups[0].label(), "Auth");
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn shallow_reads_root_stubs_and_folder_stubs_only() {
        let dir = TempDir::new("collection-folder-shallow");
        let root = dir.path().join("demo");
        nested_collection(&root);

        let shallow = read_shallow(&root).unwrap();
        assert!(!shallow.legacy_bru);
        let imported = &shallow.outcome.collections[0];
        assert_eq!(imported.collection.name, "Demo");
        assert_eq!(imported.collection.variables["baseUrl"], "https://x.io");
        assert_eq!(
            imported.collection.variable_descriptions["baseUrl"],
            "Where it runs"
        );
        assert_eq!(shallow.outcome.environments.len(), 1);
        assert_eq!(shallow.outcome.environments[0].name, "dev");
        assert_eq!(
            shallow.outcome.environments[0].variables["baseUrl"],
            "https://dev.example"
        );

        // Root requests are stubs in seq order; nothing below the first
        // level is loaded.
        let names: Vec<&str> = imported.requests.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "Beta"]);
        assert_eq!(
            imported
                .requests
                .iter()
                .map(|r| r.sort_order)
                .collect::<Vec<_>>(),
            [0, 1]
        );
        assert_eq!(
            shallow.stub_requests,
            imported
                .requests
                .iter()
                .map(|r| r.id.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(shallow.stub_paths[&imported.requests[0].id], "alpha.yml");
        assert_eq!(shallow.stub_paths[&imported.requests[1].id], "beta.yml");
        let beta = &imported.requests[1];
        assert_eq!(beta.method, HttpMethod::Post);
        assert_eq!(beta.url, "{{baseUrl}}/beta");
        assert!(beta.body.is_empty(), "a stub carries no body");
        assert!(beta.headers.is_empty(), "a stub carries no headers");
        let example_names: Vec<&str> = beta.examples.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(example_names, ["Success", "Failure"]);
        assert_eq!(
            beta.examples[0].response.status, 0,
            "example stubs are names only"
        );

        // First-level folders are group stubs in folder-seq order,
        // children unloaded; deeper items do not appear at all.
        let group_names: Vec<&str> = imported.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(group_names, ["zeta", "alpha-dir"]);
        assert_eq!(
            imported
                .groups
                .iter()
                .map(|g| g.sort_order)
                .collect::<Vec<_>>(),
            [0, 1]
        );
        assert_eq!(
            shallow.unloaded_groups,
            imported
                .groups
                .iter()
                .map(|g| g.id.clone())
                .collect::<Vec<_>>()
        );
        assert!(imported.groups.iter().all(|g| {
            g.requests.is_empty()
                && g.groups.is_empty()
                && g.parent_is_collection
                && g.parent_id == imported.collection.id
        }));
        let all_names: Vec<&str> = imported
            .all_requests()
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(all_names, ["Alpha", "Beta"]);

        // Stub ids are the full read's ids for the same items.
        let full = read(&root).unwrap();
        let full_imported = &full.collections[0];
        assert_eq!(imported.collection.id, full_imported.collection.id);
        assert_eq!(shallow.outcome.environments[0].id, full.environments[0].id);
        for stub in &imported.requests {
            let same = full_imported
                .requests
                .iter()
                .find(|r| r.name == stub.name)
                .unwrap();
            assert_eq!(stub.id, same.id, "{}", stub.name);
            assert_eq!(stub.sort_order, same.sort_order, "{}", stub.name);
            assert_eq!(stub.collection_id, same.collection_id);
            assert_eq!(stub.group_id, same.group_id);
        }
        for stub in &imported.groups {
            let same = full_imported
                .groups
                .iter()
                .find(|g| g.name == stub.name)
                .unwrap();
            assert_eq!(stub.id, same.id, "{}", stub.name);
        }
    }

    #[test]
    fn read_level_opens_one_level_and_read_request_full_loads_the_request() {
        let dir = TempDir::new("collection-folder-level");
        let root = dir.path().join("demo");
        nested_collection(&root);
        let shallow = read_shallow(&root).unwrap();
        let collection_id = shallow.outcome.collections[0].collection.id.clone();
        let zeta_id = shallow.outcome.collections[0].groups[0].id.clone();

        // The root level matches the shallow stubs.
        let root_level = read_level(&root, &collection_id, None, &[]).unwrap();
        assert_eq!(root_level.stub_requests, shallow.stub_requests);
        assert_eq!(root_level.unloaded_groups, shallow.unloaded_groups);
        assert_eq!(root_level.stub_paths, shallow.stub_paths);

        let level =
            read_level(&root, &collection_id, Some(&zeta_id), &["zeta".to_owned()]).unwrap();
        let names: Vec<&str> = level.requests.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Inner", "Dup", "Dup"]);
        assert!(
            level
                .requests
                .iter()
                .all(|r| r.group_id.as_deref() == Some(zeta_id.as_str()))
        );
        assert_eq!(level.stub_paths[&level.requests[0].id], "zeta/inner.yml");
        assert_ne!(level.requests[1].id, level.requests[2].id);
        assert_eq!(level.groups.len(), 1);
        assert_eq!(level.groups[0].name, "deep");
        assert_eq!(level.groups[0].parent_id, zeta_id);
        assert!(!level.groups[0].parent_is_collection);
        assert_eq!(level.unloaded_groups, [level.groups[0].id.clone()]);

        // Level stub ids are the full read's ids, duplicates included.
        let full = read(&root).unwrap();
        let full_zeta = full.collections[0]
            .groups
            .iter()
            .find(|g| g.name == "zeta")
            .unwrap();
        for (stub, same) in level.requests.iter().zip(&full_zeta.requests) {
            assert_eq!(stub.id, same.id, "{}", stub.name);
            assert_eq!(stub.sort_order, same.sort_order, "{}", stub.name);
        }
        assert_eq!(level.groups[0].id, full_zeta.groups[0].id);

        // One request loads in full, body and auth included; the
        // same-named occurrence picks the right file.
        let inner = read_request_full(&root, &["zeta".to_owned()], "Inner", 0)
            .unwrap()
            .expect("Inner loads");
        assert_eq!(inner.method, HttpMethod::Put);
        assert_eq!(inner.body, "{\"inner\": true}");
        assert_eq!(inner.bearer_token, "{{innerToken}}");
        let first = read_request_full(&root, &["zeta".to_owned()], "Dup", 0)
            .unwrap()
            .unwrap();
        let second = read_request_full(&root, &["zeta".to_owned()], "Dup", 1)
            .unwrap()
            .unwrap();
        assert!(first.body.contains("first"), "{}", first.body);
        assert!(second.body.contains("second"), "{}", second.body);
        assert!(
            read_request_full(&root, &["zeta".to_owned()], "Dup", 2)
                .unwrap()
                .is_none()
        );
        assert!(
            read_request_full(&root, &["zeta".to_owned()], "Missing", 0)
                .unwrap()
                .is_none()
        );
        let deep = read_request_full(&root, &["zeta".to_owned(), "deep".to_owned()], "Deep", 0)
            .unwrap()
            .expect("Deep loads");
        assert_eq!(deep.method, HttpMethod::Delete);
    }

    #[test]
    fn index_metadata_ids_match_the_full_read() {
        let dir = TempDir::new("collection-folder-index");
        let root = dir.path().join("demo");
        nested_collection(&root);

        let meta = index_metadata(&root);
        let full = read(&root).unwrap();
        let mut meta_ids: Vec<&str> = meta.iter().map(|m| m.id.as_str()).collect();
        let mut full_ids: Vec<&str> = full.collections[0]
            .all_requests()
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        meta_ids.sort_unstable();
        full_ids.sort_unstable();
        assert_eq!(meta_ids, full_ids);
        assert_eq!(meta.len(), 7);

        let inner = meta.iter().find(|m| m.name == "Inner").unwrap();
        assert_eq!(inner.chain, ["zeta"]);
        assert_eq!(inner.method, "PUT");
        assert_eq!(inner.url, "{{baseUrl}}/inner");
        assert_eq!(inner.occurrence, 0);
        let deep = meta.iter().find(|m| m.name == "Deep").unwrap();
        assert_eq!(deep.chain, ["zeta", "deep"]);
        let occurrences: Vec<usize> = meta
            .iter()
            .filter(|m| m.name == "Dup")
            .map(|m| m.occurrence)
            .collect();
        assert_eq!(occurrences, [0, 1]);
        let alpha = meta.iter().find(|m| m.name == "Alpha").unwrap();
        assert!(alpha.chain.is_empty());

        assert!(index_metadata(&dir.path().join("missing")).is_empty());
        let foreign = dir.path().join("foreign");
        fs::create_dir_all(&foreign).unwrap();
        assert!(index_metadata(&foreign).is_empty());
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn write_scoped_preserves_stub_files_and_unloaded_directories() {
        let dir = TempDir::new("collection-folder-write-scoped");
        let root = dir.path().join("demo");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(
            root.join(OPENCOLLECTION_YML),
            "opencollection: 1.0.0\ninfo:\n  name: Demo\nbundled: false\n",
        )
        .unwrap();
        fs::write(
            root.join("alpha.yml"),
            "info:\n  name: Alpha\n  type: http\n  seq: 1\n\nhttp:\n  method: GET\n  url: https://x.io/old\n",
        )
        .unwrap();
        // The stub's source file is not the slug of its request name.
        fs::write(
            root.join("custom-name.yml"),
            "info:\n  name: Stubbed\n  type: http\n  seq: 2\n\nhttp:\n  method: POST\n  url: https://x.io/stubbed\n  body:\n    type: json\n    data: |-\n      {\"keep\": true}\n",
        )
        .unwrap();
        fs::write(
            root.join("sub/folder.yml"),
            "info:\n  name: sub\n  type: folder\n  seq: 3\n\nrequest:\n  auth: inherit\n",
        )
        .unwrap();
        fs::write(
            root.join("sub/inside.yml"),
            "info:\n  name: Inside\n  type: http\n  seq: 1\n\nhttp:\n  method: GET\n  url: https://x.io/inside\n",
        )
        .unwrap();
        // Managed files no tree contains: stale in the loaded root,
        // untouchable in the unloaded subfolder.
        fs::write(root.join("notes.yml"), "just: notes\n").unwrap();
        fs::write(root.join("sub/notes.yml"), "just: notes\n").unwrap();
        let stub_before = fs::read(root.join("custom-name.yml")).unwrap();
        let folder_before = fs::read(root.join("sub/folder.yml")).unwrap();
        let inside_before = fs::read(root.join("sub/inside.yml")).unwrap();
        let sub_notes_before = fs::read(root.join("sub/notes.yml")).unwrap();

        let shallow = read_shallow(&root).unwrap();
        let imported = &shallow.outcome.collections[0];
        let collection = imported.collection.clone();
        let alpha_stub = imported
            .requests
            .iter()
            .find(|r| r.name == "Alpha")
            .unwrap()
            .clone();
        let stubbed_id = imported
            .requests
            .iter()
            .find(|r| r.name == "Stubbed")
            .unwrap()
            .id
            .clone();
        // The app loads Alpha in full and changes it, excludes the
        // Stubbed stub from the requests it passes, and preserves the
        // stub's source path.
        let mut alpha = read_request_full(&root, &[], "Alpha", 0).unwrap().unwrap();
        alpha.id = alpha_stub.id.clone();
        alpha.collection_id = collection.id.clone();
        alpha.group_id = None;
        alpha.sort_order = alpha_stub.sort_order;
        alpha.url = "https://x.io/new".to_owned();
        let groups: Vec<Group> = imported.groups.iter().map(Group::from).collect();
        let loaded: BTreeSet<String> = [String::new()].into_iter().collect();
        let preserve: BTreeSet<String> = [shallow.stub_paths[&stubbed_id].clone()]
            .into_iter()
            .collect();
        assert_eq!(shallow.stub_paths[&stubbed_id], "custom-name.yml");
        let changed = write_scoped(
            &root,
            &collection,
            &groups,
            &[alpha],
            Some(&[]),
            ExportOptions::default(),
            Some(&loaded),
            &preserve,
        )
        .unwrap();
        assert!(changed >= 1, "the changed root request is written");

        let alpha_yaml = fs::read_to_string(root.join("alpha.yml")).unwrap();
        assert!(alpha_yaml.contains("https://x.io/new"), "{alpha_yaml}");
        assert_eq!(
            fs::read(root.join("custom-name.yml")).unwrap(),
            stub_before,
            "the preserved stub file is byte-for-byte intact"
        );
        assert!(
            !root.join("stubbed.yml").exists(),
            "no slug duplicate appears beside the stub file"
        );
        assert_eq!(
            fs::read(root.join("sub/folder.yml")).unwrap(),
            folder_before
        );
        assert_eq!(
            fs::read(root.join("sub/inside.yml")).unwrap(),
            inside_before
        );
        assert_eq!(
            fs::read(root.join("sub/notes.yml")).unwrap(),
            sub_notes_before,
            "stale cleanup does not reach unloaded directories"
        );
        assert!(
            root.join("notes.yml").exists(),
            "a foreign YAML file is never deleted by a save"
        );
    }

    #[test]
    fn shallow_reads_a_legacy_bru_folder_and_full_load_inherits_defaults() {
        let dir = TempDir::new("collection-folder-shallow-bru");
        let root = dir.path().join("legacy");
        fs::create_dir_all(root.join("auth")).unwrap();
        fs::create_dir_all(root.join("environments")).unwrap();
        fs::write(
            root.join("bruno.json"),
            r#"{"version":"1","name":"Legacy","type":"collection"}"#,
        )
        .unwrap();
        fs::write(
            root.join("collection.bru"),
            "vars:pre-request {\n  baseUrl: https://dev.example\n}\n\nauth:bearer {\n  token: {{collectionToken}}\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("login.bru"),
            "meta {\n  name: Login\n  type: http\n  seq: 1\n}\n\npost {\n  url: {{baseUrl}}/login\n  body: none\n  auth: inherit\n}\n\nexample {\n  name: Success\n  response: {\n    status: {\n      code: 200\n    }\n  }\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("auth/folder.bru"),
            "meta {\n  name: auth\n  seq: 2\n}\n\nheaders {\n  X-Team: core\n}\n\nauth:bearer {\n  token: {{folderToken}}\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("auth/me.bru"),
            "meta {\n  name: Me\n  type: http\n  seq: 1\n}\n\nget {\n  url: {{baseUrl}}/me\n  body: none\n  auth: inherit\n}\n",
        )
        .unwrap();
        fs::write(
            root.join("environments/dev.bru"),
            "vars {\n  baseUrl: https://dev.example\n}\n",
        )
        .unwrap();

        let shallow = read_shallow(&root).unwrap();
        assert!(shallow.legacy_bru);
        let imported = &shallow.outcome.collections[0];
        assert_eq!(imported.collection.name, "Legacy");
        assert_eq!(
            imported.collection.variables["baseUrl"], "https://dev.example",
            "collection.bru variables ride along"
        );
        assert_eq!(imported.requests.len(), 1);
        assert_eq!(imported.requests[0].name, "Login");
        assert_eq!(imported.requests[0].method, HttpMethod::Post);
        assert_eq!(imported.requests[0].examples[0].name, "Success");
        assert_eq!(shallow.stub_paths[&imported.requests[0].id], "login.bru");
        assert_eq!(imported.groups.len(), 1);
        assert_eq!(imported.groups[0].name, "auth");
        assert_eq!(shallow.outcome.environments[0].name, "dev");

        // The full load inherits folder.bru over collection.bru.
        let me = read_request_full(&root, &["auth".to_owned()], "Me", 0)
            .unwrap()
            .expect("Me loads");
        assert_eq!(me.bearer_token, "{{folderToken}}");
        assert!(me.headers.iter().any(|h| h.key == "X-Team"));
        let login = read_request_full(&root, &[], "Login", 0).unwrap().unwrap();
        assert_eq!(login.bearer_token, "{{collectionToken}}");
        assert_eq!(login.examples[0].response.status, 200);
    }

    #[test]
    fn shallow_reads_empty_and_subfolder_only_folders() {
        let dir = TempDir::new("collection-folder-shallow-empty");
        let root = dir.path().join("empty");
        create(&root, "Empty").unwrap();
        let shallow = read_shallow(&root).unwrap();
        assert!(!shallow.legacy_bru);
        assert_eq!(shallow.outcome.collections[0].collection.name, "Empty");
        assert!(shallow.outcome.collections[0].requests.is_empty());
        assert!(shallow.outcome.collections[0].groups.is_empty());
        assert!(shallow.unloaded_groups.is_empty());
        assert!(shallow.stub_requests.is_empty());
        assert!(shallow.stub_paths.is_empty());

        // Requests only in a subfolder: shallow succeeds with the
        // folder stub, where a full importer would demand requests.
        let nested = dir.path().join("nested-only");
        fs::create_dir_all(nested.join("only")).unwrap();
        fs::write(
            nested.join(OPENCOLLECTION_YML),
            "opencollection: 1.0.0\ninfo:\n  name: Nested Only\nbundled: false\n",
        )
        .unwrap();
        fs::write(
            nested.join("only/req.yml"),
            "info:\n  name: Only\n  type: http\n  seq: 1\n\nhttp:\n  method: GET\n  url: https://x.io/only\n",
        )
        .unwrap();
        let shallow = read_shallow(&nested).unwrap();
        assert!(shallow.outcome.collections[0].requests.is_empty());
        assert_eq!(shallow.outcome.collections[0].groups.len(), 1);
        assert_eq!(shallow.outcome.collections[0].groups[0].name, "only");
        assert_eq!(shallow.unloaded_groups.len(), 1);
    }

    /// Load bench on a synthetic collection the size of a real large one
    /// (1,421 requests in 193 folders, 11 environments), in both the YAML
    /// and legacy `.bru` spellings:
    /// `cargo test -p nyawit-store bench_large_collection_read -- --ignored --nocapture`
    #[test]
    #[ignore = "bench: large synthetic collection read"]
    #[allow(clippy::too_many_lines)]
    fn bench_large_collection_read() {
        for legacy in [false, true] {
            let dir = TempDir::new(if legacy { "bench-bru" } else { "bench-yaml" });
            let root = dir.path().join("big");
            fs::create_dir_all(root.join("environments")).unwrap();
            if legacy {
                fs::write(
                    root.join("bruno.json"),
                    r#"{"version":"1","name":"Big","type":"collection"}"#,
                )
                .unwrap();
            } else {
                fs::write(
                    root.join(OPENCOLLECTION_YML),
                    "opencollection: 1.0.0\ninfo:\n  name: Big\nbundled: false\n",
                )
                .unwrap();
            }
            for env in 0..11 {
                if legacy {
                    fs::write(
                        root.join(format!("environments/env{env}.bru")),
                        "vars {\n  baseUrl: https://x.io\n  token: abc\n}\n",
                    )
                    .unwrap();
                } else {
                    fs::write(
                        root.join(format!("environments/env{env}.yml")),
                        "name: env\nvariables:\n  - name: baseUrl\n    value: https://x.io\n  - name: token\n    value: abc\n",
                    )
                    .unwrap();
                }
            }
            let mut made = 0;
            for folder in 0..193 {
                let dir_path = root.join(format!("area-{}/folder-{folder}", folder % 5));
                fs::create_dir_all(&dir_path).unwrap();
                if legacy {
                    fs::write(
                        dir_path.join("folder.bru"),
                        format!("meta {{\n  name: folder-{folder}\n  seq: {folder}\n}}\n"),
                    )
                    .unwrap();
                } else {
                    fs::write(
                        dir_path.join("folder.yml"),
                        format!(
                            "info:\n  name: folder-{folder}\n  type: folder\n\nrequest: {{}}\n"
                        ),
                    )
                    .unwrap();
                }
                let count = if folder < 70 { 8 } else { 7 };
                for i in 0..count {
                    if made >= 1421 {
                        break;
                    }
                    made += 1;
                    if legacy {
                        fs::write(
                            dir_path.join(format!("request-{i}.bru")),
                            format!(
                                "meta {{\n  name: Request {folder}-{i}\n  type: http\n  seq: {i}\n}}\n\nget {{\n  url: {{{{baseUrl}}}}/items/{folder}/{i}\n  body: json\n  auth: bearer\n}}\n\nheaders {{\n  Accept: application/json\n  X-Trace: {{{{trace}}}}\n}}\n\nbody:json {{\n  {{\"id\": {i}, \"name\": \"item-{folder}-{i}\"}}\n}}\n\nauth:bearer {{\n  token: {{{{token}}}}\n}}\n"
                            ),
                        )
                        .unwrap();
                    } else {
                        fs::write(
                            dir_path.join(format!("request-{i}.yml")),
                            format!(
                                "info:\n  name: Request {folder}-{i}\n  type: http\n  seq: {i}\n\nhttp:\n  method: GET\n  url: \"{{{{baseUrl}}}}/items/{folder}/{i}\"\n  headers:\n    - name: Accept\n      value: application/json\n    - name: X-Trace\n      value: \"{{{{trace}}}}\"\n  auth:\n    type: bearer\n    token: \"{{{{token}}}}\"\n  body:\n    type: json\n    data: |-\n      {{\"id\": {i}, \"name\": \"item-{folder}-{i}\"}}\n"
                            ),
                        )
                        .unwrap();
                    }
                }
            }
            assert_eq!(made, 1421);
            for run in 1..=3 {
                let start = std::time::Instant::now();
                let outcome = read(&root).unwrap();
                let elapsed = start.elapsed();
                assert_eq!(outcome.collections[0].all_requests().len(), 1421);
                assert_eq!(outcome.environments.len(), 11);
                eprintln!(
                    "BENCH read {} run {run}: {elapsed:?}",
                    if legacy { ".bru" } else { "yaml" }
                );
            }
            if !legacy {
                // The lazy path over the same tree: shallow open, one
                // first-level folder opened, one request loaded in
                // full. The root holds only the five area folders, so
                // the shallow read parses no request at all.
                for run in 1..=3 {
                    let start = std::time::Instant::now();
                    let shallow = read_shallow(&root).unwrap();
                    let shallow_elapsed = start.elapsed();
                    assert_eq!(shallow.unloaded_groups.len(), 5);
                    assert!(shallow.stub_requests.is_empty());
                    assert_eq!(shallow.outcome.environments.len(), 11);
                    let collection_id = shallow.outcome.collections[0].collection.id.clone();
                    let area_id = shallow.unloaded_groups[0].clone();
                    let start = std::time::Instant::now();
                    let level = read_level(
                        &root,
                        &collection_id,
                        Some(&area_id),
                        &["area-0".to_owned()],
                    )
                    .unwrap();
                    let level_elapsed = start.elapsed();
                    assert_eq!(level.unloaded_groups.len(), 39);
                    let start = std::time::Instant::now();
                    let request = read_request_full(
                        &root,
                        &["area-0".to_owned(), "folder-0".to_owned()],
                        "Request 0-0",
                        0,
                    )
                    .unwrap()
                    .expect("the benched request loads");
                    let full_elapsed = start.elapsed();
                    assert_eq!(request.name, "Request 0-0");
                    eprintln!(
                        "BENCH lazy yaml run {run}: shallow {shallow_elapsed:?}, level {level_elapsed:?}, request_full {full_elapsed:?}"
                    );
                }
            }
        }
    }

    /// Opening one folder that itself holds many requests with real
    /// bodies and saved examples — the click a user feels:
    /// `cargo test -p nyawit-store bench_big_folder_open -- --ignored --nocapture`
    #[test]
    #[ignore = "bench: opening one big folder level"]
    fn bench_big_folder_open() {
        let dir = TempDir::new("bench-big-folder");
        let root = dir.path().join("big");
        let folder = root.join("CX.API");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            root.join(OPENCOLLECTION_YML),
            "opencollection: 1.0.0\ninfo:\n  name: Big\nbundled: false\n",
        )
        .unwrap();
        fs::write(
            folder.join("folder.yml"),
            "info:\n  name: CX.API\n  type: folder\n  seq: 1\n",
        )
        .unwrap();
        // 40 subfolders beside 400 requests with ~8 KB bodies and a
        // saved example each, like a real API folder.
        for sub in 0..40 {
            let sub_dir = folder.join(format!("sub-{sub}"));
            fs::create_dir_all(&sub_dir).unwrap();
            fs::write(
                sub_dir.join("folder.yml"),
                format!("info:\n  name: sub-{sub}\n  type: folder\n  seq: {sub}\n"),
            )
            .unwrap();
        }
        let body = (0..120)
            .map(|i| format!("      \"field{i}\": \"value-{i}-xxxxxxxxxxxxxxxxxxxx\""))
            .collect::<Vec<_>>()
            .join(",\n");
        for i in 0..400 {
            fs::write(
                folder.join(format!("request-{i}.yml")),
                format!(
                    "info:\n  name: Request {i}\n  type: http\n  seq: {i}\n\nhttp:\n  method: POST\n  url: \"{{{{cx_api_base_url}}}}/items/{i}\"\n  headers:\n    - name: Accept\n      value: application/json\n  body:\n    type: json\n    data: |-\n      {{\n{body}\n      }}\n\nexamples:\n  - name: Success\n    response:\n      status: 200\n      body:\n        type: json\n        data: |-\n          {{\n{body}\n          }}\n"
                ),
            )
            .unwrap();
        }
        let shallow = read_shallow(&root).unwrap();
        let collection_id = shallow.outcome.collections[0].collection.id.clone();
        let group_id = shallow.unloaded_groups[0].clone();
        for run in 1..=5 {
            let start = std::time::Instant::now();
            let level = read_level(
                &root,
                &collection_id,
                Some(&group_id),
                &["CX.API".to_owned()],
            )
            .unwrap();
            eprintln!(
                "BENCH big folder open run {run}: {:?} ({} requests, {} subfolders)",
                start.elapsed(),
                level.requests.len(),
                level.groups.len()
            );
            assert_eq!(level.requests.len(), 400);
            assert_eq!(level.groups.len(), 40);
        }
    }

    #[test]
    fn create_and_write_leave_no_app_state_in_the_folder() {
        let dir = TempDir::new("collection-folder-pure");
        let root = dir.path().join("demo");
        create(&root, "Demo").unwrap();
        let mut collection = Collection::new("Demo".to_owned());
        collection.id = "col".to_owned();
        write(
            &root,
            &collection,
            &[],
            &[sample_request()],
            Some(&[sample_env()]),
            ExportOptions::default(),
        )
        .unwrap();
        assert!(!root.join(".nyawit").exists(), "no local state directory");
        // The only extra file is Bruno's own .gitignore, verbatim.
        let gitignore = std::fs::read_to_string(root.join(".gitignore")).unwrap();
        assert!(gitignore.contains("# Secrets"), "{gitignore}");
        assert!(gitignore.contains(".env*"), "{gitignore}");
    }

    #[test]
    fn values_are_written_as_the_export_options_say_and_read_back_as_written() {
        let dir = TempDir::new("collection-folder-plain-values");
        let root = dir.path().join("demo");
        create(&root, "Demo").unwrap();

        let mut collection = Collection::new("Demo".to_owned());
        collection.id = "col".to_owned();
        let mut request = sample_request();
        request.collection_id = "col".to_owned();
        request.auth_type = nyawit_core::domain::request::AuthType::Bearer;
        request.bearer_token = "plain-token".to_owned();

        // Kept: written into the YAML as-is, like Bruno writes it, and
        // read back from that same file — no local overlay involved.
        write(
            &root,
            &collection,
            &[],
            &[request.clone()],
            Some(&[]),
            ExportOptions {
                include_secrets: true,
            },
        )
        .unwrap();
        let yaml = fs::read_to_string(root.join("login.yml")).unwrap();
        assert!(yaml.contains("plain-token"), "{yaml}");
        let outcome = read(&root).unwrap();
        assert_eq!(
            outcome.collections[0].requests[0].bearer_token,
            "plain-token"
        );

        // Blanked by the caller: gone from the file, and nothing hidden
        // in the folder brings it back.
        write(
            &root,
            &collection,
            &[],
            &[request],
            Some(&[]),
            ExportOptions::default(),
        )
        .unwrap();
        let yaml = fs::read_to_string(root.join("login.yml")).unwrap();
        assert!(!yaml.contains("plain-token"), "{yaml}");
        let outcome = read(&root).unwrap();
        assert!(outcome.collections[0].requests[0].bearer_token.is_empty());
        assert!(!root.join(".nyawit").exists());
    }

    #[test]
    fn an_ignored_folder_is_not_read_and_its_files_survive_a_save() {
        let dir = TempDir::new("collection-folder-ignore");
        let root = dir.path().join("demo");
        create(&root, "Demo").unwrap();
        let mut collection = Collection::new("Demo".to_owned());
        collection.id = "col".to_owned();
        write(
            &root,
            &collection,
            &[],
            &[sample_request()],
            Some(&[]),
            ExportOptions::default(),
        )
        .unwrap();
        fs::create_dir_all(root.join("archive")).unwrap();
        fs::write(
            root.join("archive/old.yml"),
            "info:\n  name: Old\n  type: http\n  seq: 1\nhttp:\n  method: GET\n  url: https://x.io/old\n",
        )
        .unwrap();
        ignore_path(&root, "archive").unwrap();

        // Neither the full read nor the lazy scan sees it.
        let outcome = read(&root).unwrap();
        assert_eq!(outcome.collections[0].requests.len(), 1);
        assert!(
            outcome.collections[0]
                .all_requests()
                .iter()
                .all(|r| r.name != "Old")
        );
        let shallow = read_shallow(&root).unwrap();
        assert!(shallow.outcome.collections[0].groups.is_empty());
        assert!(index_metadata(&root).iter().all(|m| m.name != "Old"));

        // And the next save leaves its files exactly as they were.
        let before = fs::read_to_string(root.join("archive/old.yml")).unwrap();
        write(
            &root,
            &collection,
            &[],
            &[sample_request()],
            Some(&[]),
            ExportOptions::default(),
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(root.join("archive/old.yml")).unwrap(),
            before
        );
        let marker = fs::read_to_string(root.join(OPENCOLLECTION_YML)).unwrap();
        assert!(marker.contains("archive"), "{marker}");
    }

    #[test]
    fn a_save_never_deletes_foreign_or_broken_files() {
        let dir = TempDir::new("collection-folder-foreign");
        let root = dir.path().join("demo");
        create(&root, "Demo").unwrap();
        let mut collection = Collection::new("Demo".to_owned());
        collection.id = "col".to_owned();
        write(
            &root,
            &collection,
            &[],
            &[sample_request()],
            Some(&[sample_env()]),
            ExportOptions::default(),
        )
        .unwrap();
        // A neighbour's compose file, a request file that no longer
        // parses, a broken .bru and a broken environment: none of
        // them was loaded, so none of them is the save's to delete.
        fs::write(
            root.join("docker-compose.yml"),
            "services:\n  db:\n    image: postgres\n",
        )
        .unwrap();
        fs::write(root.join("broken.yml"), "info: [unclosed\n").unwrap();
        fs::write(root.join("broken.bru"), "this is not a bru file {{{").unwrap();
        fs::write(root.join("environments/broken.yml"), "name: [unclosed\n").unwrap();
        // A stray .bru beside YAML quarantines the folder: the save
        // refuses instead of deleting or overwriting anything.
        let refused = write(
            &root,
            &collection,
            &[],
            &[sample_request()],
            Some(&[sample_env()]),
            ExportOptions::default(),
        );
        assert!(refused.is_err(), "mixed YAML+.bru folder is quarantined");
        for kept in [
            "docker-compose.yml",
            "broken.yml",
            "broken.bru",
            "environments/broken.yml",
        ] {
            assert!(
                root.join(kept).is_file(),
                "{kept} survives the refused save"
            );
        }
        // Without the .bru, the save proceeds and still deletes none
        // of the foreign or broken files it never loaded.
        fs::remove_file(root.join("broken.bru")).unwrap();
        write(
            &root,
            &collection,
            &[],
            &[sample_request()],
            Some(&[sample_env()]),
            ExportOptions::default(),
        )
        .unwrap();
        for kept in [
            "docker-compose.yml",
            "broken.yml",
            "environments/broken.yml",
        ] {
            assert!(root.join(kept).is_file(), "{kept} survives the save");
        }
    }

    #[test]
    fn ignore_refuses_a_marker_that_does_not_parse() {
        let dir = TempDir::new("collection-folder-ignore-corrupt");
        let root = dir.path().join("demo");
        fs::create_dir_all(&root).unwrap();
        let corrupt = "info: [unclosed\n";
        fs::write(root.join(OPENCOLLECTION_YML), corrupt).unwrap();
        assert!(ignore_path(&root, "archive").is_err());
        assert_eq!(
            fs::read_to_string(root.join(OPENCOLLECTION_YML)).unwrap(),
            corrupt,
            "the marker is left exactly as it was"
        );
    }

    #[test]
    fn migration_reports_unreadable_files_and_leaves_them_on_disk() {
        let dir = TempDir::new("collection-folder-bru-migrate-warnings");
        let root = dir.path().join("legacy");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("bruno.json"),
            r#"{"version":"1","name":"Legacy","type":"collection"}"#,
        )
        .unwrap();
        fs::write(
            root.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
        )
        .unwrap();
        fs::write(root.join("broken.bru"), "not a request at all {{{").unwrap();
        let report = migrate_legacy_bru(&root, &mut |_| {}).unwrap();
        assert_eq!(report.requests, 1);
        assert!(
            !report.warnings.is_empty(),
            "the unreadable file is reported: {report:?}"
        );
        assert!(
            root.join("broken.bru").is_file(),
            "and stays on disk untouched"
        );
        assert!(!root.join("ping.bru").exists(), "the migrated one goes");
    }

    #[test]
    fn mixed_yaml_and_bru_folder_is_quarantined() {
        let dir = TempDir::new("collection-folder-mixed");
        let root = dir.path().join("mixed");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join(OPENCOLLECTION_YML),
            "opencollection: 1.0.0\ninfo:\n  name: Mixed\nbundled: false\n",
        )
        .unwrap();
        fs::write(
            root.join("ping.yml"),
            "info:\n  name: Ping\n  type: http\n  seq: 1\nhttp:\n  method: GET\n  url: https://x.io/ping\n",
        )
        .unwrap();
        fs::write(
            root.join("pong.bru"),
            "meta {\n  name: Pong\n  type: http\n  seq: 2\n}\n\nget {\n  url: https://x.io/pong\n}\n",
        )
        .unwrap();
        assert!(matches!(
            bru_folder_state(&root),
            BruFolderState::Mixed { .. }
        ));
        assert!(is_legacy_bru_folder(&root), "mixed gates like legacy");
        assert!(legacy_bru_info(&root).is_some_and(|info| info.mixed));
        let err = read(&root).expect_err("mixed folder must not read as plain YAML");
        assert!(err.to_string().contains("quarantined"), "{err}");
        assert!(read_shallow(&root).is_err());
        assert!(migrate_legacy_bru(&root, &mut |_| {}).is_err());
        // Nothing was touched.
        assert!(root.join("pong.bru").is_file());
        assert!(root.join("ping.yml").is_file());
    }

    #[test]
    fn save_refuses_external_edit_and_preserves_foreign_file() {
        let dir = TempDir::new("collection-folder-baseline");
        let root = dir.path().join("api");
        create(&root, "Api").unwrap();
        let outcome = read(&root).unwrap();
        let collection = outcome.collections[0].collection.clone();
        let request = sample_request();
        let mut request = request;
        request.collection_id.clone_from(&collection.id);
        write(
            &root,
            &collection,
            &[],
            std::slice::from_ref(&request),
            None,
            ExportOptions::default(),
        )
        .unwrap();
        // A foreign request appears on disk (Bruno/editor), and the
        // saved request is edited externally.
        fs::write(
            root.join("foreign.yml"),
            "info:\n  name: Foreign\n  type: http\n  seq: 9\nhttp:\n  method: GET\n  url: https://x.io/foreign\n",
        )
        .unwrap();
        let login = root.join("login.yml");
        let edited = fs::read_to_string(&login)
            .unwrap()
            .replace("https://x.io/login", "https://x.io/changed-elsewhere");
        fs::write(&login, &edited).unwrap();
        let err = write(
            &root,
            &collection,
            &[],
            std::slice::from_ref(&request),
            None,
            ExportOptions::default(),
        )
        .expect_err("external edit must conflict, not be overwritten");
        assert!(
            matches!(err, CollectionFolderError::Conflict { .. }),
            "{err}"
        );
        assert_eq!(fs::read_to_string(&login).unwrap(), edited);
        assert!(root.join("foreign.yml").is_file(), "foreign file preserved");
        // Reload, then save: the foreign file is known now and the
        // model that does not contain it still must not delete it
        // in the same save that first sees it as foreign... after a
        // full read it is part of the collection, so use a fresh
        // foreign file for the preserve check.
        let _ = read(&root).unwrap();
        fs::write(
            root.join("foreign2.yml"),
            "info:\n  name: Foreign2\n  type: http\n  seq: 10\nhttp:\n  method: GET\n  url: https://x.io/foreign2\n",
        )
        .unwrap();
        let report = write_report(
            &root,
            &collection,
            &[],
            std::slice::from_ref(&request),
            None,
            ExportOptions::default(),
        )
        .unwrap();
        assert!(
            report
                .preserved_foreign
                .contains(&"foreign2.yml".to_owned()),
            "{report:?}"
        );
        assert!(root.join("foreign2.yml").is_file());
    }

    #[test]
    fn migration_keeps_unreadable_bru_and_records_incomplete_status() {
        let dir = TempDir::new("collection-folder-migrate-kept");
        let root = dir.path().join("legacy");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("bruno.json"),
            r#"{"version":"1","name":"Legacy","type":"collection"}"#,
        )
        .unwrap();
        fs::write(
            root.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n}\n",
        )
        .unwrap();
        fs::write(root.join("broken.bru"), "not a request at all {{{").unwrap();
        let report = migrate_legacy_bru(&root, &mut |_| {}).unwrap();
        assert!(!report.complete);
        assert_eq!(report.kept_bru_files, ["broken.bru"]);
        assert!(root.join("broken.bru").is_file());
        assert!(root.join(".nyawit/migration-status.json").is_file());
        assert!(!root.join(MIGRATION_JOURNAL).exists(), "journal dropped");
        assert!(matches!(
            bru_folder_state(&root),
            BruFolderState::Incomplete { .. }
        ));
        // The migrated folder still opens, with the kept file named.
        let outcome = read(&root).unwrap();
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains("migration incomplete")),
            "{:?}",
            outcome.warnings
        );
        // And a plain save does not delete the kept file.
        let imported = &outcome.collections[0];
        let requests: Vec<SavedRequest> = imported.all_requests().into_iter().cloned().collect();
        write(
            &root,
            &imported.collection,
            &[],
            &requests,
            None,
            ExportOptions::default(),
        )
        .unwrap();
        assert!(root.join("broken.bru").is_file());
    }

    #[test]
    fn migration_cancel_during_write_rolls_back() {
        let dir = TempDir::new("collection-folder-migrate-cancel-write");
        let root = dir.path().join("legacy");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("bruno.json"),
            r#"{"version":"1","name":"Legacy","type":"collection"}"#,
        )
        .unwrap();
        for name in ["a", "b", "c"] {
            fs::write(
                root.join(format!("{name}.bru")),
                format!(
                    "meta {{\n  name: {name}\n  type: http\n  seq: 1\n}}\n\nget {{\n  url: https://x.io/{name}\n}}\n"
                ),
            )
            .unwrap();
        }
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut progress = |p: BruMigrationProgress| {
            if p.stage == BruMigrationStage::WritingYaml {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        };
        let err = migrate_legacy_bru_with_backup(&root, false, &cancel, &mut progress)
            .expect_err("cancel during write must abort");
        assert!(err.to_string().contains("cancelled"), "{err}");
        // Rolled back: .bru files intact, no YAML tree, no journal.
        for name in ["a", "b", "c"] {
            assert!(root.join(format!("{name}.bru")).is_file());
            assert!(!root.join(format!("{name}.yml")).exists());
        }
        assert!(!root.join(OPENCOLLECTION_YML).exists());
        assert!(!root.join(MIGRATION_JOURNAL).exists());
        assert_eq!(bru_folder_state(&root), BruFolderState::Legacy);
    }

    #[test]
    fn backup_is_gitignored_and_secret_files_are_named() {
        let dir = TempDir::new("collection-folder-backup-ignore");
        let root = dir.path().join("legacy");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("bruno.json"),
            r#"{"version":"1","name":"Legacy","type":"collection"}"#,
        )
        .unwrap();
        fs::write(
            root.join("ping.bru"),
            "meta {\n  name: Ping\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/ping\n  auth: bearer\n}\n\nauth:bearer {\n  token: literal-secret-value\n}\n",
        )
        .unwrap();
        let never = std::sync::atomic::AtomicBool::new(false);
        let report = migrate_legacy_bru_with_backup(&root, true, &never, &mut |_| {}).unwrap();
        let gitignore = fs::read_to_string(root.join(".gitignore")).unwrap();
        assert!(
            gitignore.lines().any(|l| l.trim() == ".nyawit/"),
            "{gitignore}"
        );
        assert!(report.backup_path.is_some());
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("plaintext") && w.contains("ping.yml")),
            "{:?}",
            report.warnings
        );
        assert_eq!(secret_auth_files(&root), ["ping.yml"]);
    }

    #[test]
    fn create_refuses_the_bru_format() {
        let dir = TempDir::new("collection-folder-create-bru");
        let root = dir.path().join("nope");
        assert!(create_with_format(&root, "Nope", CollectionFileFormat::Bru).is_err());
        assert!(!root.join("bruno.json").exists());
    }

    #[test]
    fn unknown_fields_survive_a_save() {
        let dir = TempDir::new("collection-folder-unknown-fields");
        let root = dir.path().join("api");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join(OPENCOLLECTION_YML),
            "opencollection: 1.0.0\ninfo:\n  name: Api\nbundled: false\nfutureField: keep-me\n",
        )
        .unwrap();
        fs::write(
            root.join("ping.yml"),
            "info:\n  name: Ping\n  type: http\n  seq: 1\n  futureInfo: yes\nhttp:\n  method: GET\n  url: https://x.io/ping\n  futureHttp: 42\nfutureTop:\n  nested: true\n",
        )
        .unwrap();
        let outcome = read(&root).unwrap();
        assert!(
            outcome.warnings.iter().any(|w| w.contains("futureTop")),
            "{:?}",
            outcome.warnings
        );
        let imported = &outcome.collections[0];
        let requests: Vec<SavedRequest> = imported.all_requests().into_iter().cloned().collect();
        write(
            &root,
            &imported.collection,
            &[],
            &requests,
            None,
            ExportOptions::default(),
        )
        .unwrap();
        let ping = fs::read_to_string(root.join("ping.yml")).unwrap();
        assert!(ping.contains("futureTop"), "{ping}");
        assert!(ping.contains("futureInfo"), "{ping}");
        assert!(ping.contains("futureHttp"), "{ping}");
        let marker = fs::read_to_string(root.join(OPENCOLLECTION_YML)).unwrap();
        assert!(marker.contains("futureField"), "{marker}");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_root_spellings_share_ids() {
        let dir = TempDir::new("collection-folder-canonical");
        let root = dir.path().join("real");
        create(&root, "Real").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert_eq!(collection_id(&root), collection_id(&link));
        assert_eq!(
            collection_id(&root),
            collection_id(&dir.path().join("real/../real"))
        );
    }

    #[test]
    fn clone_excludes_state_and_secrets_and_move_preserves_everything() {
        let dir = TempDir::new("clone-move");
        let source = dir.path().join("source");
        create(&source, "Source").unwrap();
        fs::write(source.join("ping.yml"), "info:\n  name: Ping\n").unwrap();
        fs::create_dir_all(source.join(".nyawit/bru-backup-x")).unwrap();
        fs::write(source.join(".nyawit/bru-backup-x/ping.bru"), "secret").unwrap();
        fs::write(source.join(".env"), "TOKEN=literal\n").unwrap();
        fs::create_dir_all(source.join(".git")).unwrap();
        fs::write(source.join(".git/config"), "x").unwrap();
        let cloned = dir.path().join("cloned");
        clone_collection_tree(&source, &cloned).unwrap();
        assert!(cloned.join("ping.yml").is_file());
        assert!(!cloned.join(".nyawit").exists());
        assert!(!cloned.join(".env").exists());
        assert!(!cloned.join(".git").exists());
        let moved = dir.path().join("moved");
        move_dir(&source, &moved).unwrap();
        assert!(!source.exists());
        assert!(moved.join(".git/config").is_file());
        assert!(moved.join(".env").is_file());
    }
}
