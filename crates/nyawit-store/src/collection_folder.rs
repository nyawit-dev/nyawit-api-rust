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
//! YAML format opens as it is, and its first save migrates it: the YAML
//! tree is written and the `.bru` files it replaces are removed, the
//! same migration Bruno offers. Nothing of the app's lives in the
//! folder — no session, no history, no local state at all, exactly as in
//! Bruno: what is in the YAML files is the collection, credentials
//! included when the caller's export options keep them.
//!
//! Writes are incremental and atomic (temp file + rename in the same
//! directory, only files whose content changed), and YAML files the
//! previous write managed but the new tree no longer contains are
//! removed, so a deleted request leaves no orphan file behind.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use nyawit_core::domain::collection::{Collection, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::{Group, ImportedCollection, ImportedGroup};
use nyawit_formats::import::{
    ExportOptions, ImportOutcome, bruno, export_opencollection_tree, import_project,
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

/// Creates a new collection folder at `root` (with parents), unless one
/// is already there. A non-empty folder without a marker is refused: it
/// may be someone else's project, and Bruno would not claim it either.
pub fn create(root: &Path, name: &str) -> Result<()> {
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
    // The YAML root marker Bruno now writes; `bruno.json` is the legacy
    // spelling, still read but no longer created.
    let manifest = serde_json::json!({
        "opencollection": "1.0.0",
        "info": { "name": name },
        "bundled": false,
        "extensions": { "bruno": { "ignore": ["node_modules", ".git"] } },
    });
    atomic_write(
        &root.join(OPENCOLLECTION_YML),
        &serde_yaml::to_string(&manifest).expect("plain data always serializes"),
    )?;
    fs::create_dir_all(root.join("environments"))
        .map_err(|e| CollectionFolderError::io("create", &root.join("environments"), e))?;
    // Bruno drops this .gitignore into every collection it creates.
    if !root.join(".gitignore").exists() {
        atomic_write(
            &root.join(".gitignore"),
            "# Secrets\n.env*\n\n# Dependencies\nnode_modules\n\n# OS files\n.DS_Store\nThumbs.db",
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

/// Every text file of a collection folder as `(relative path, text)`
/// pairs in walk order — the input shape of `nyawit_formats`' project
/// importer. Only `.yml` / `.yaml` / `.json` / legacy `.bru` files are
/// collected, hidden
/// and VCS directories are skipped, and a file that isn't UTF-8 text is
/// skipped rather than failing the whole collection.
fn scan_folder(root: &Path) -> Result<Vec<(String, String)>> {
    const PARALLEL_FROM: usize = 64;
    fn collect(dir: &Path, root: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
        let mut entries: Vec<PathBuf> = fs::read_dir(dir)
            .map_err(|e| CollectionFolderError::io("read", dir, e))?
            .flatten()
            .map(|entry| entry.path())
            .collect();
        entries.sort();
        for path in entries {
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            if path.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                    collect(&path, root, out)?;
                }
            } else if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml" | "json" | "bru")
            ) {
                let relative = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((relative, path));
            }
        }
        Ok(())
    }
    let mut paths = Vec::new();
    collect(root, root, &mut paths)?;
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
            .map(|part| scope.spawn(|| read_all(part)))
            .collect();
        let mut files = Vec::with_capacity(paths.len());
        for handle in handles {
            files.extend(handle.join().expect("a scan worker panicked"));
        }
        files
    });
    Ok(files)
}

/// The relative paths of every collection file under `root` — YAML and
/// legacy `.bru` (VCS and local state directories excluded) — the set a
/// write manages, and therefore the set stale-file cleanup may remove
/// from. A `.bru` file in the set is one the YAML tree replaces: that
/// removal is the format migration.
fn managed_yaml_files(root: &Path) -> BTreeSet<String> {
    fn collect(dir: &Path, root: &Path, out: &mut BTreeSet<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                    collect(&path, root, out);
                }
            } else if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml" | "bru")
            ) {
                out.insert(
                    path.strip_prefix(root)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    let mut files = BTreeSet::new();
    collect(root, root, &mut files);
    files
}

/// The empty-collection outcome for a folder that holds markers (and
/// maybe environments) but no requests yet — the project importer
/// refuses those, but a just-created collection folder is exactly that.
fn empty_outcome(root: &Path, files: &[(String, String)]) -> ImportOutcome {
    let name = files
        .iter()
        .find(|(path, _)| path == OPENCOLLECTION_YML)
        .and_then(|(_, text)| serde_yaml::from_str::<serde_json::Value>(text).ok())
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
    for (path, text) in files {
        if path.starts_with("environments/") && path.ends_with(".bru") {
            let stem = Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            environments.push(nyawit_formats::import::bru::environment_of(text, stem));
            continue;
        }
        if path.starts_with("environments/")
            && (path.ends_with(".yml") || path.ends_with(".yaml"))
            && let Ok(outcome) = bruno::import_yaml(text)
        {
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
    // Collection variables from the root's request defaults, as the
    // project importer reads them for a folder with requests.
    let mut collection = Collection::new(name);
    if let Some((_, text)) = files.iter().find(|(path, _)| path == OPENCOLLECTION_YML)
        && let Ok(manifest) = serde_yaml::from_str::<serde_json::Value>(text)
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
    ImportOutcome {
        collections: vec![ImportedCollection {
            collection,
            requests: Vec::new(),
            groups: Vec::new(),
        }],
        environments,
        warnings: Vec::new(),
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
    root.to_string_lossy().replace('\\', "/")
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
    let root_seed = root.to_string_lossy().replace('\\', "/");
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
    let files = scan_folder(root)?;
    let has_requests = files.iter().any(|(path, _)| {
        ((path.ends_with(".yml") || path.ends_with(".yaml")) && path != OPENCOLLECTION_YML
            || path.ends_with(".bru"))
            && !path.starts_with("environments/")
            && !matches!(
                Path::new(path).file_name().and_then(|n| n.to_str()),
                Some("folder.yml" | "folder.yaml" | "folder.bru" | "collection.bru")
            )
    });
    if !has_requests {
        let mut outcome = empty_outcome(root, &files);
        rekey(root, &mut outcome);
        return Ok(outcome);
    }
    let mut outcome = import_project(&files).map_err(|why| CollectionFolderError::Unreadable {
        path: root.display().to_string(),
        why,
    })?;
    rekey(root, &mut outcome);
    Ok(outcome)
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
/// The tree carries `opencollection.yml`, so a legacy `.bru` folder is
/// migrated to YAML by this write (its `.bru` files are removed as
/// stale). Secrets follow the normal
/// export rule: credential values are blanked unless
/// `options.include_secrets` — a folder meant to be committed must not
/// leak them, so callers writing to a shared folder keep the default.
pub fn write(
    root: &Path,
    collection: &Collection,
    groups: &[Group],
    requests: &[SavedRequest],
    environments: Option<&[AppEnvironment]>,
    options: ExportOptions,
) -> Result<usize> {
    if !root.is_dir() {
        return Err(CollectionFolderError::NotCollectionFolder(
            root.to_path_buf(),
        ));
    }
    let owned_requests: Vec<SavedRequest> = requests
        .iter()
        .filter(|request| request.collection_id == collection.id)
        .cloned()
        .collect();
    let imported = ImportedCollection::from_parts(collection.clone(), groups, &owned_requests);
    let no_envs: &[AppEnvironment] = &[];
    let tree = export_opencollection_tree(&imported, environments.unwrap_or(no_envs), options);
    let tree: Vec<(String, String)> = if environments.is_some() {
        tree
    } else {
        tree.into_iter()
            .filter(|(path, _)| !path.starts_with("environments/"))
            .collect()
    };
    let new_set: BTreeSet<String> = tree.iter().map(|(path, _)| path.clone()).collect();
    let mut old_set = managed_yaml_files(root);
    if environments.is_none() {
        old_set.retain(|path| !path.starts_with("environments/"));
    }

    let mut changed = 0;
    for (relative, text) in &tree {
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
    }
    for stale in old_set.difference(&new_set) {
        let path = root.join(stale);
        fs::remove_file(&path).map_err(|e| CollectionFolderError::io("remove", &path, e))?;
        changed += 1;
        prune_empty_dirs(
            path.parent()
                .map_or_else(|| root.to_path_buf(), Path::to_path_buf),
            root,
        );
    }
    // The tree always carries `opencollection.yml`, so the folder is
    // marked in the current format even when it arrived as a legacy
    // `bruno.json` + `.bru` folder; the old manifest is left in place.
    Ok(changed)
}

fn prune_empty_dirs(mut dir: PathBuf, root: &Path) {
    while dir != root && fs::remove_dir(&dir).is_ok() {
        match dir.parent() {
            Some(parent) => dir = parent.to_path_buf(),
            None => break,
        }
    }
}

/// Writes `text` to `path` via a temp file in the same directory and a
/// rename, so a crash mid-write never leaves a torn YAML file behind.
fn atomic_write(path: &Path, text: &str) -> Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        path.file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        std::process::id()
    ));
    fs::write(&tmp, text).map_err(|e| CollectionFolderError::io("write", &tmp, e))?;
    fs::rename(&tmp, path).map_err(|e| CollectionFolderError::io("replace", path, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_core::domain::request::{BodyType, HttpMethod};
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
        request.body_type = BodyType::Json;
        request.body = "{\"u\": \"ada\"}".to_owned();
        request
    }

    #[test]
    fn create_makes_a_yaml_marked_folder_and_refuses_foreign_ones() {
        let dir = TempDir::new("collection-folder-create");
        let root = dir.path().join("payments");
        create(&root, "Payments").unwrap();
        assert!(is_collection_folder(&root));
        assert!(root.join(OPENCOLLECTION_YML).is_file());
        assert!(!root.join(BRUNO_JSON).exists(), "no legacy marker created");
        assert!(root.join("environments").is_dir());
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
            .find(|g| g.name == "items")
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
                sort_order: g.sort_order,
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

    /// Load bench on a synthetic collection the size of a real large one
    /// (1,421 requests in 193 folders, 11 environments), in both the YAML
    /// and legacy `.bru` spellings:
    /// `cargo test -p nyawit-store bench_large_collection_read -- --ignored --nocapture`
    #[test]
    #[ignore = "bench: large synthetic collection read"]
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
}
