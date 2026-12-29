//! Whole project folders in and out: a Bruno `OpenCollection` YAML tree
//! (the format Nyawit API writes, as Bruno now does), Bruno's legacy
//! `.bru` tree (read-only; saving migrates it to YAML), and Nyawit API's
//! former native folder format as an import/export shape.
//! The legacy JSON spellings (`*.nyawit.json`) still import: JSON is
//! flow-style YAML, so the same reader takes both.
//!
//! The app walks the folder and hands the files over as `(relative path,
//! text)` pairs in walk order; nothing here touches the filesystem. Import
//! detects the layout by its root marker file. Export writes the native
//! files, the mirrored `OpenCollection` tree, `environments/` in YAML and
//! TOML, and a `README.md`.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};

use nyawit_core::domain::{
    collection::{Assertion, Collection, SavedRequest},
    environment::AppEnvironment,
    group::{ImportedCollection, ImportedGroup},
    request::{
        ApiKeyLocation, AuthType, BodyType, FormField, FormFieldType, HttpMethod, KeyValue,
        RawBodyType, reconcile_url_params,
    },
};
use nyawit_core::secrets::{is_credential_name, is_secret_value};

use super::{ExportOptions, ImportOutcome, bru, bruno, yaml};

/// Root marker files, in detection order.
const MARKERS: [&str; 4] = [
    "nyawit.collection.yml",
    "nyawit.collection.json",
    "opencollection.yml",
    "bruno.json",
];

/// Maps `items` in parallel when there are enough of them to pay for the
/// threads, preserving input order exactly: parsing a large collection
/// (thousands of request files) is the dominant cost of opening it, and
/// each file parses independently. Small collections stay on the calling
/// thread, so nothing changes for them.
fn parallel_map<T, R>(items: &[T], map: impl Fn(&T) -> R + Sync) -> Vec<R>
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
            // taking the whole import down with it: a transient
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

const NATIVE_MANIFEST: &str = "nyawit.collection.yml";
const LEGACY_MANIFEST: &str = "nyawit.collection.json";

/// Export `collection` as a pure `OpenCollection` (Bruno) folder tree:
/// the `opencollection.yml` root, one `.yml` per folder and request, and
/// `environments/<slug>.yml` per environment — no native Nyawit files, no
/// TOML mirror, no README. This is the write half of a Bruno-style
/// collection folder (see `nyawit_store::collection_folder`); the pairs
/// come back sorted by path.
pub fn export_opencollection_tree(
    collection: &ImportedCollection,
    environments: &[AppEnvironment],
    options: ExportOptions,
) -> Vec<(String, String)> {
    let collection = options.apply(collection);
    let collection = &*collection;
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    let mut root = json!({
        "opencollection": "1.0.0",
        "info": bruno::info_value(
            &collection.collection.name,
            None,
            None,
            &collection.collection.tags,
            &collection.collection.description,
        ),
        "bundled": false,
        "extensions": { "bruno": { "ignore": ["node_modules", ".git"] } },
    });
    if let Some(docs) = bruno::docs_object(&collection.collection.docs) {
        root["docs"] = docs;
    }
    {
        let mut variables = collection.collection.variables.clone();
        let mut defaults = collection.collection.defaults.clone();
        if !options.include_secrets {
            for (name, value) in &variables {
                if is_credential_name(name) && is_secret_value(value) {
                    defaults.secret_variables.entry(name.clone()).or_default();
                }
            }
            variables.retain(|name, _| !defaults.secret_variables.contains_key(name));
        }
        bruno::defaults_into(
            &mut root,
            &defaults,
            &variables,
            &collection.collection.variable_descriptions,
        );
    }
    insert_file(
        &mut files,
        "opencollection.yml".to_owned(),
        serde_yaml_bw::to_string(&root).expect("plain data always serializes"),
    );
    opencollection_files(&mut files, &collection.groups, &collection.requests, "");
    for env in environments {
        insert_file(
            &mut files,
            format!("environments/{}.yml", bruno::slug(&env.name)),
            environment_yaml(env, options),
        );
    }
    files.into_iter().collect()
}

/// Import a whole project folder given as `(path, text)` pairs in walk
/// order. Detection, in order: a native `nyawit.collection.yml` (or its
/// legacy `.json` spelling), a legacy Bruno `.bru` tree, or a Bruno
/// `OpenCollection` tree (an `opencollection.yml` root, or a
/// `bruno.json` manifest beside YAML requests). A file that doesn't
/// parse is skipped with a warning; a folder from which no request at
/// all imports is an error.
pub fn import_project(files: &[(String, String)]) -> Result<ImportOutcome, String> {
    let files = relative_files(files);
    if files
        .iter()
        .any(|(path, _)| path == NATIVE_MANIFEST || path == LEGACY_MANIFEST)
    {
        import_native(&files)
    } else if files.iter().any(|(path, _)| {
        path.ends_with(".bru")
            && !path.starts_with("environments/")
            && !path.starts_with("scenarios/")
            && !matches!(basename(path), "collection.bru" | "folder.bru")
    }) && !files.iter().any(|(path, _)| path == "opencollection.yml")
    {
        // A legacy Bruno folder: `bruno.json` beside `.bru` requests and
        // no YAML root yet. Read it as Bruno wrote it; the next save
        // migrates the folder to OpenCollection YAML.
        import_bru_project(&files)
    } else if files
        .iter()
        .any(|(path, _)| path == "opencollection.yml" || path == "bruno.json")
    {
        import_opencollection_project(&files)
    } else {
        Err(
            "no nyawit.collection.yml, opencollection.yml, or bruno.json found in the folder"
                .to_owned(),
        )
    }
}

/// Export `collection` (with `environments`) as a project folder: native
/// `nyawit.collection.yml` + `requests/*.nyawit.yml`, the mirrored
/// `OpenCollection` tree, `environments/<slug>.yml` and `.toml`, and a
/// `README.md`. The pairs come back sorted by path.
pub fn export_project(
    collection: &ImportedCollection,
    environments: &[AppEnvironment],
    options: ExportOptions,
) -> Vec<(String, String)> {
    let collection = options.apply(collection);
    let collection = &*collection;
    let mut files: BTreeMap<String, String> = BTreeMap::new();

    let mut folder_meta: Vec<Value> = Vec::new();
    collect_folder_meta(&collection.groups, &[], &mut folder_meta);
    let manifest = json!({
        "schema_version": "1.0",
        "id": collection.collection.id,
        "name": collection.collection.name,
        "description": collection.collection.description,
        "docs": collection.collection.docs,
        "tags": collection.collection.tags,
        "defaults": serde_json::to_value(&collection.collection.defaults).unwrap_or(Value::Null),
        "folders": folder_meta,
    });
    insert_file(&mut files, NATIVE_MANIFEST.to_owned(), yaml_text(&manifest));

    let mut flat: Vec<(Vec<String>, &SavedRequest)> = Vec::new();
    collect_flat(&collection.requests, &collection.groups, &[], &mut flat);
    for (segments, request) in flat {
        let folder = segments.join("/");
        let path = format!(
            "requests/{}-{}.nyawit.yml",
            native_slug(&request.name),
            short_id(&request.id)
        );
        insert_file(&mut files, path, native_request_yaml(request, &folder));
    }

    let mut root = json!({
        "opencollection": "1.0.0",
        "info": bruno::info_value(
            &collection.collection.name,
            None,
            None,
            &collection.collection.tags,
            &collection.collection.description,
        ),
        "bundled": false,
        "extensions": { "bruno": { "ignore": ["node_modules", ".git"] } },
    });
    if let Some(docs) = bruno::docs_object(&collection.collection.docs) {
        root["docs"] = docs;
    }
    bruno::defaults_into(
        &mut root,
        &collection.collection.defaults,
        &collection.collection.variables,
        &collection.collection.variable_descriptions,
    );
    insert_file(
        &mut files,
        "opencollection.yml".to_owned(),
        serde_yaml_bw::to_string(&root).expect("plain data always serializes"),
    );
    opencollection_files(&mut files, &collection.groups, &collection.requests, "");

    for env in environments {
        let slug = bruno::slug(&env.name);
        insert_file(
            &mut files,
            format!("environments/{slug}.yml"),
            environment_yaml(env, options),
        );
        insert_file(
            &mut files,
            format!("environments/{slug}.toml"),
            environment_toml(env, options),
        );
    }

    insert_file(
        &mut files,
        "README.md".to_owned(),
        project_readme(collection, environments),
    );
    files.into_iter().collect()
}

// ── Paths ─────────────────────────────────────────────────────────────────────

fn normalize_path(path: &str) -> String {
    let mut path = path.replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_owned();
    }
    path.trim_start_matches('/').to_owned()
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn file_stem(path: &str) -> String {
    let name = basename(path);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_owned(),
        _ => name.to_owned(),
    }
}

fn path_segments(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `files` with separators normalized and, when every marker sits under one
/// directory (the walk started above the project), that directory stripped.
fn relative_files(files: &[(String, String)]) -> Vec<(String, String)> {
    let normalized: Vec<String> = files.iter().map(|(path, _)| normalize_path(path)).collect();
    let base = normalized
        .iter()
        .find_map(|path| {
            if MARKERS.contains(&basename(path)) {
                Some(parent_dir(path).to_owned())
            } else {
                None
            }
        })
        .unwrap_or_default();
    let prefix = if base.is_empty() {
        String::new()
    } else {
        format!("{base}/")
    };
    normalized
        .iter()
        .zip(files.iter())
        .map(|(path, (_, text))| {
            let rel = path.strip_prefix(&prefix).unwrap_or(path.as_str());
            (rel.to_owned(), text.clone())
        })
        .collect()
}

// ── Tree building ─────────────────────────────────────────────────────────────

fn insert_request(
    groups: &mut Vec<ImportedGroup>,
    requests: &mut Vec<SavedRequest>,
    collection_id: &str,
    segments: &[String],
    request: SavedRequest,
) {
    insert_into(groups, requests, collection_id, true, segments, request);
}

fn insert_into(
    groups: &mut Vec<ImportedGroup>,
    requests: &mut Vec<SavedRequest>,
    parent_id: &str,
    parent_is_collection: bool,
    segments: &[String],
    mut request: SavedRequest,
) {
    if segments.is_empty() {
        request.group_id = if parent_is_collection {
            None
        } else {
            Some(parent_id.to_owned())
        };
        request.sort_order = i64::try_from(requests.len()).unwrap_or(i64::MAX);
        requests.push(request);
        return;
    }
    let name = segments[0].clone();
    let index = match groups.iter().position(|group| group.name == name) {
        Some(index) => index,
        None => {
            groups.push(ImportedGroup {
                id: uuid::Uuid::new_v4().to_string(),
                parent_id: parent_id.to_owned(),
                parent_is_collection,
                name,
                display_name: String::new(),
                sort_order: i64::try_from(groups.len()).unwrap_or(i64::MAX),
                docs: String::new(),
                description: String::new(),
                tags: Vec::new(),
                defaults: Default::default(),
                requests: Vec::new(),
                groups: Vec::new(),
            });
            groups.len() - 1
        }
    };
    let group = &mut groups[index];
    let group_id = group.id.clone();
    insert_into(
        &mut group.groups,
        &mut group.requests,
        &group_id,
        false,
        &segments[1..],
        request,
    );
}

/// Creates the group chain for `segments` if absent, so empty folders (ones
/// holding only a `folder.yml`) survive the import too.
fn ensure_groups(groups: &mut Vec<ImportedGroup>, collection_id: &str, segments: &[String]) {
    fn ensure_into(
        groups: &mut Vec<ImportedGroup>,
        parent_id: &str,
        parent_is_collection: bool,
        segments: &[String],
    ) {
        if segments.is_empty() {
            return;
        }
        let name = segments[0].clone();
        let index = match groups.iter().position(|group| group.name == name) {
            Some(index) => index,
            None => {
                groups.push(ImportedGroup {
                    id: uuid::Uuid::new_v4().to_string(),
                    parent_id: parent_id.to_owned(),
                    parent_is_collection,
                    name,
                    display_name: String::new(),
                    sort_order: i64::try_from(groups.len()).unwrap_or(i64::MAX),
                    docs: String::new(),
                    description: String::new(),
                    tags: Vec::new(),
                    defaults: Default::default(),
                    requests: Vec::new(),
                    groups: Vec::new(),
                });
                groups.len() - 1
            }
        };
        let group = &mut groups[index];
        let group_id = group.id.clone();
        ensure_into(&mut group.groups, &group_id, false, &segments[1..]);
    }
    ensure_into(groups, collection_id, true, segments);
}

/// Folder docs/description/tags by path, for the native manifest
/// (the native tree has no per-folder file to hold them).
fn collect_folder_meta(groups: &[ImportedGroup], prefix: &[String], out: &mut Vec<Value>) {
    for group in groups {
        let mut segments = prefix.to_vec();
        segments.push(group.name.clone());
        if !group.display_name.is_empty()
            || !group.docs.is_empty()
            || !group.description.is_empty()
            || !group.tags.is_empty()
            || !group.defaults.is_empty()
        {
            out.push(json!({
                "path": segments.join("/"),
                "name": group.display_name,
                "docs": group.docs,
                "description": group.description,
                "tags": group.tags,
                "defaults": serde_json::to_value(&group.defaults).unwrap_or(Value::Null),
            }));
        }
        collect_folder_meta(&group.groups, &segments, out);
    }
}

/// Attaches docs/description/tags to the group at `segments`,
/// creating the chain when it is not there yet.
#[allow(clippy::too_many_arguments)] // one folder.yml meta bundle, applied in one place
fn set_group_meta(
    groups: &mut Vec<ImportedGroup>,
    collection_id: &str,
    segments: &[String],
    display_name: &str,
    docs: String,
    description: String,
    tags: Vec<String>,
    defaults: nyawit_core::domain::collection::CollectionDefaults,
) {
    fn find<'a>(
        groups: &'a mut [ImportedGroup],
        segments: &[String],
    ) -> Option<&'a mut ImportedGroup> {
        let group = groups.iter_mut().find(|g| g.name == segments[0])?;
        if segments.len() == 1 {
            Some(group)
        } else {
            find(&mut group.groups, &segments[1..])
        }
    }
    if segments.is_empty() {
        return;
    }
    ensure_groups(groups, collection_id, segments);
    if let Some(group) = find(groups, segments) {
        // `folder.yml`'s `info.name` is what Bruno shows; the
        // directory segment stays the path identity.
        let display_name = display_name.trim().to_owned();
        group.display_name = if display_name == group.name {
            String::new()
        } else {
            display_name
        };
        group.docs = docs;
        group.description = description;
        group.tags = tags;
        group.defaults = defaults;
    }
}

/// A `.bru` defaults block as collection/folder Settings defaults.
fn bru_defaults_to_collection(
    defaults: &bru::Defaults,
) -> nyawit_core::domain::collection::CollectionDefaults {
    let mut out = nyawit_core::domain::collection::CollectionDefaults {
        headers: defaults.headers.clone(),
        variables: defaults.variables.iter().cloned().collect(),
        pre_request_script: defaults.pre_scripts.join("\n"),
        test_script: defaults.post_scripts.join("\n"),
        ..Default::default()
    };
    if let Some(bru::AuthSetting::Set(auth)) = &defaults.auth {
        let mut probe = SavedRequest::new_in(String::new(), String::new());
        auth.clone().apply_to(&mut probe);
        out.auth = nyawit_core::domain::collection::AuthDefaults::from_request(&probe);
    }
    out.normalize();
    out
}

fn count_requests(requests: &[SavedRequest], groups: &[ImportedGroup]) -> usize {
    requests.len()
        + groups
            .iter()
            .map(|group| count_requests(&group.requests, &group.groups))
            .sum::<usize>()
}

/// `(folder path, request)` pairs flattened out of one imported tree.
fn collect_tree(
    requests: &[SavedRequest],
    groups: &[ImportedGroup],
    prefix: &[String],
    out: &mut Vec<(Vec<String>, SavedRequest)>,
) {
    for request in requests {
        out.push((prefix.to_vec(), request.clone()));
    }
    for group in groups {
        let mut segments = prefix.to_vec();
        segments.push(group.name.clone());
        collect_tree(&group.requests, &group.groups, &segments, out);
    }
}

fn outcome(
    collection: Collection,
    requests: Vec<SavedRequest>,
    groups: Vec<ImportedGroup>,
    environments: Vec<AppEnvironment>,
    warnings: Vec<String>,
) -> ImportOutcome {
    ImportOutcome {
        collections: vec![ImportedCollection {
            collection,
            requests,
            groups,
        }],
        environments,
        warnings,
        ..ImportOutcome::default()
    }
}

fn new_environment(name: String, variables: HashMap<String, String>) -> AppEnvironment {
    AppEnvironment {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        variables,
        is_active: false,
        var_meta: Default::default(),
        extends: None,
    }
}

/// Variables declared beside requests (a YAML request's defaults) merged
/// into one environment named `name`.
fn merged_environment(
    into: &mut Vec<AppEnvironment>,
    name: &str,
    variables: HashMap<String, String>,
) {
    if variables.is_empty() {
        return;
    }
    match into.iter_mut().find(|env| env.name == name) {
        Some(env) => {
            for (key, value) in variables {
                env.variables.entry(key).or_insert(value);
            }
        }
        None => into.push(new_environment(name.to_owned(), variables)),
    }
}

// ── Native format ─────────────────────────────────────────────────────────────

fn import_native(files: &[(String, String)]) -> Result<ImportOutcome, String> {
    let (manifest_name, manifest_text) = files
        .iter()
        .find(|(path, _)| path == NATIVE_MANIFEST || path == LEGACY_MANIFEST)
        .ok_or_else(|| "the collection manifest is missing".to_owned())?;
    let manifest: Value = yaml::to_json(manifest_text)
        .map_err(|e| format!("{manifest_name} is not valid YAML: {e}"))?;
    let name = field_text(&manifest, "name");
    let name = if name.trim().is_empty() {
        "Imported from Nyawit API".to_owned()
    } else {
        name
    };
    // The manifest's id is ignored: the imported collection is a new one,
    // as with every other importer.
    let mut collection = Collection::new(name);
    collection.description = bruno::docs_text(manifest.get("description"));
    collection.docs = bruno::docs_text(manifest.get("docs"));
    collection.tags = bruno::info_tags(&manifest);
    if let Some(defaults) = manifest.get("defaults") {
        collection.defaults = serde_json::from_value(defaults.clone()).unwrap_or_default();
    }

    let mut root_requests: Vec<SavedRequest> = Vec::new();
    let mut root_groups: Vec<ImportedGroup> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut assertions = 0usize;

    for (path, text) in files {
        if !path.starts_with("requests/")
            || !(path.ends_with(".nyawit.yml") || path.ends_with(".nyawit.json"))
        {
            continue;
        }
        match parse_native_request(text, &collection.id) {
            Ok(parsed) => {
                assertions += parsed.assertions;
                warnings.extend(parsed.warnings);
                insert_request(
                    &mut root_groups,
                    &mut root_requests,
                    &collection.id,
                    &parsed.folder,
                    parsed.request,
                );
            }
            Err(e) => warnings.push(format!("skipped {path}: {e}")),
        }
    }
    if assertions > 0 {
        warnings.push(format!(
            "{assertions} assertions in a shape Nyawit API can't read couldn't be imported"
        ));
    }
    if let Some(folders) = manifest.get("folders").and_then(Value::as_array) {
        for folder in folders {
            let segments: Vec<String> = field_text(folder, "path")
                .split('/')
                .map(str::trim)
                .filter(|segment| !segment.is_empty())
                .map(str::to_owned)
                .collect();
            set_group_meta(
                &mut root_groups,
                &collection.id,
                &segments,
                &field_text(folder, "name"),
                bruno::docs_text(folder.get("docs")),
                bruno::docs_text(folder.get("description")),
                bruno::info_tags(folder),
                folder
                    .get("defaults")
                    .and_then(|d| serde_json::from_value(d.clone()).ok())
                    .unwrap_or_default(),
            );
        }
    }
    if count_requests(&root_requests, &root_groups) == 0 {
        return Err(
            "the Nyawit project folder holds no importable requests in requests/".to_owned(),
        );
    }
    let environments = import_environments(files, &mut warnings);
    Ok(outcome(
        collection,
        root_requests,
        root_groups,
        environments,
        warnings,
    ))
}

struct ParsedNative {
    request: SavedRequest,
    folder: Vec<String>,
    assertions: usize,
    warnings: Vec<String>,
}

#[allow(clippy::too_many_lines)]
fn parse_native_request(text: &str, collection_id: &str) -> Result<ParsedNative, String> {
    let root: Value = yaml::to_json(text).map_err(|e| format!("not valid YAML: {e}"))?;
    if !root.is_object() {
        return Err("a Nyawit request file is a YAML object".to_owned());
    }
    let mut warnings = Vec::new();
    let name = {
        let name = field_text(&root, "name");
        if name.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            name
        }
    };
    let method_text = field_text(&root, "method");
    let method_text = if method_text.trim().is_empty() {
        "GET"
    } else {
        method_text.trim()
    };
    let method: HttpMethod = method_text
        .parse()
        .map_err(|_| format!("unknown method `{method_text}`"))?;

    let mut req = SavedRequest::new_in_group(collection_id.to_owned(), None, name.clone(), 0);
    req.method = method;
    let query = parse_rows(root.get("query"));
    (req.url, req.params) = url_and_params(&field_text(&root, "url"), &query);
    req.headers = parse_rows(root.get("headers"));

    apply_native_body(&root, &mut req, &name, &mut warnings);
    apply_native_auth(root.get("auth"), &mut req, &name, &mut warnings);

    req.pre_request_script = field_text(&root, "pre_request_script");
    let post = field_text(&root, "post_response_script");
    req.test_script = if post.is_empty() {
        field_text(&root, "test_script")
    } else {
        post
    };
    if let Some(timeout) = root
        .get("options")
        .and_then(|options| options.get("timeout_ms"))
        .and_then(Value::as_u64)
    {
        req.timeout_ms = Some(timeout);
    }

    // Assertions in Nyawit's own shape (expression/operator/value) are
    // kept; any other shape is counted as lost, as before.
    let mut assertions = 0usize;
    if let Some(rows) = root.get("assertions").and_then(Value::as_array) {
        for row in rows {
            let expression = field_text(row, "expression");
            if expression.is_empty() {
                assertions += 1;
                continue;
            }
            let operator = field_text(row, "operator");
            req.assertions.push(Assertion {
                expression,
                operator: if operator.is_empty() {
                    "eq".to_owned()
                } else {
                    operator
                },
                value: field_text(row, "value"),
                enabled: row.get("enabled").and_then(Value::as_bool).unwrap_or(true)
                    && row.get("disabled").and_then(Value::as_bool) != Some(true),
            });
        }
    }
    req.docs = bruno::docs_text(root.get("docs"));
    req.description = bruno::docs_text(root.get("description"));
    req.tags = bruno::info_tags(&root);
    let folder = field_text(&root, "folder")
        .split('/')
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect();
    Ok(ParsedNative {
        request: req,
        folder,
        assertions,
        warnings,
    })
}

fn apply_native_body(root: &Value, req: &mut SavedRequest, name: &str, warnings: &mut Vec<String>) {
    let Some(body) = root.get("body") else {
        return;
    };
    let kind = field_text(body, "kind").to_ascii_lowercase();
    let content = field_text(body, "content");
    match kind.as_str() {
        "" | "none" => {}
        "json" => {
            req.body_type = BodyType::Raw(RawBodyType::Json);
            req.body = content;
        }
        "text" => {
            req.body_type = BodyType::Raw(RawBodyType::Text);
            req.body = content;
        }
        "xml" => {
            req.body_type = BodyType::Raw(RawBodyType::Xml);
            req.body = content;
        }
        "html" => {
            req.body_type = BodyType::Raw(RawBodyType::Html);
            req.body = content;
        }
        "javascript" => {
            req.body_type = BodyType::Raw(RawBodyType::JavaScript);
            req.body = content;
        }
        "graphql" => {
            req.body_type = BodyType::GraphQL;
            req.body = content;
            let variables = body.get("variables").or_else(|| body.get("graphql_variables"));
            req.graphql_variables = variables.map_or_else(String::new, text_of);
        }
        "file" => {
            req.body_type = BodyType::Binary;
            req.body_file_path = first_text(body, &["path", "file_path", "filePath"]);
            req.body_file_name = first_text(body, &["file_name", "fileName", "name"]);
            req.body_file_mime = first_text(body, &["mime_type", "mimeType", "contentType"]);
            req.body_file_tus = body.get("tus").and_then(Value::as_bool).unwrap_or(false);
        }
        "form" | "form-data" | "formdata" => {
            req.body_type = BodyType::FormData;
            req.body = String::new();
            req.form_data_fields = parse_form_fields(body.get("fields"));
        }
        "urlencoded" | "x-www-form-urlencoded" => {
            req.body_type = BodyType::UrlEncoded;
            req.body = String::new();
            req.form_data_fields = parse_form_fields(body.get("fields"));
        }
        "binary" => {
            // The one file body: a streamed path and/or inline bytes,
            // whichever the file holds (old "file" bodies read above).
            req.body_type = BodyType::Binary;
            req.body = String::new();
            req.body_file_path = first_text(body, &["path", "file_path", "filePath"]);
            req.body_file_name = first_text(body, &["file_name", "fileName", "name"]);
            req.body_file_mime = first_text(body, &["mime_type", "mimeType", "contentType"]);
            req.body_file_tus = body.get("tus").and_then(Value::as_bool).unwrap_or(false);
            let text = |key: &str| {
                let value = field_text(body, key);
                (!value.is_empty()).then_some(value)
            };
            req.binary_body = nyawit_core::domain::request::BinaryBody {
                file_name: text("file_name"),
                data: text("file_data"),
                mime_type: text("mime_type"),
            };
        }
        other => warnings.push(format!(
            "\"{name}\" has a {other} body, which Nyawit API can't send, so it was imported without a body"
        )),
    }
}

#[allow(clippy::too_many_lines)] // exhaustive match over auth schemes, one arm each
fn apply_native_auth(
    auth: Option<&Value>,
    req: &mut SavedRequest,
    name: &str,
    warnings: &mut Vec<String>,
) {
    let Some(auth) = auth else {
        return;
    };
    let kind = match auth {
        Value::String(kind) => kind.trim().to_ascii_lowercase(),
        _ => field_text(auth, "kind").to_ascii_lowercase(),
    };
    let text = |key: &str| field_text(auth, key);
    match kind.as_str() {
        "" | "none" => req.auth_type = AuthType::None,
        "bearer" => {
            req.auth_type = AuthType::Bearer;
            req.bearer_token = text("token");
        }
        "basic" => {
            req.auth_type = AuthType::Basic;
            req.basic_user = first_text(auth, &["username", "user"]);
            req.basic_pass = first_text(auth, &["password", "pass"]);
        }
        "apikey" | "api_key" | "api-key" => {
            req.auth_type = AuthType::ApiKey;
            req.api_key_name = first_text(auth, &["name", "key"]);
            req.api_key_value = text("value");
            req.api_key_location = api_key_location(&text("placement"));
        }
        "oauth2" | "oauth" => {
            req.auth_type = AuthType::OAuth2;
            req.oauth_auth_url =
                first_text(auth, &["auth_url", "authorization_url", "authorize_url"]);
            req.oauth_token_url = text("token_url");
            req.oauth_device_url = first_text(auth, &["device_url", "device_authorization_url"]);
            req.oauth_revoke_url = first_text(auth, &["revoke_url", "revocation_url"]);
            req.oauth_client_id = text("client_id");
            req.oauth_client_secret = text("client_secret");
            req.oauth_scopes = scopes_text(auth.get("scopes"));
            req.oauth_access_token = first_text(auth, &["access_token", "accessToken", "token"]);
            req.oauth_grant = text("grant");
            req.oauth_credentials_placement = text("credentials_placement");
            req.oauth_username = text("username");
            req.oauth_password = text("password");
        }
        "digest" => {
            req.auth_type = AuthType::Digest;
            req.digest_user = first_text(auth, &["username", "user"]);
            req.digest_pass = first_text(auth, &["password", "pass"]);
        }
        "ntlm" => {
            req.auth_type = AuthType::Ntlm;
            req.ntlm_user = first_text(auth, &["username", "user"]);
            req.ntlm_pass = first_text(auth, &["password", "pass"]);
            req.ntlm_domain = text("domain");
        }
        "awsv4" => {
            req.auth_type = AuthType::AwsV4;
            req.aws_access_key_id = text("access_key_id");
            req.aws_secret_access_key = text("secret_access_key");
            req.aws_session_token = text("session_token");
            req.aws_service = text("service");
            req.aws_region = text("region");
            req.aws_profile_name = text("profile_name");
        }
        "oauth1" => {
            req.auth_type = AuthType::OAuth1;
            req.oauth1_consumer_key = text("consumer_key");
            req.oauth1_consumer_secret = text("consumer_secret");
            req.oauth1_access_token = text("access_token");
            req.oauth1_access_token_secret = text("access_token_secret");
            req.oauth1_callback_url = text("callback_url");
            req.oauth1_verifier = text("verifier");
            req.oauth1_signature_method = text("signature_method");
            req.oauth1_private_key = text("private_key");
            req.oauth1_private_key_type = text("private_key_type");
            req.oauth1_timestamp = text("timestamp");
            req.oauth1_nonce = text("nonce");
            req.oauth1_version = text("version");
            req.oauth1_realm = text("realm");
            req.oauth1_placement = text("placement");
            req.oauth1_include_body_hash = auth
                .get("include_body_hash")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        }
        "jwt" | "jwt-user" | "jwtuser" => {
            req.auth_type = AuthType::JwtUser;
            req.jwt_secret = text("secret");
            req.jwt_subject = first_text(auth, &["subject", "sub"]);
            let algo = first_text(auth, &["algo", "algorithm"]);
            if !algo.is_empty() {
                req.jwt_algo = algo;
            }
        }
        "cookie" => {
            req.auth_type = AuthType::Cookie;
            req.cookie_string = first_text(auth, &["value", "cookie", "cookies"]);
        }
        other => {
            req.auth_type = AuthType::None;
            warnings.push(format!(
                "\"{name}\" uses {other} auth, which Nyawit API can't send, so it was imported without auth"
            ));
        }
    }
}

fn api_key_location(placement: &str) -> ApiKeyLocation {
    if placement.trim().to_ascii_lowercase().starts_with("query") {
        ApiKeyLocation::Query
    } else {
        ApiKeyLocation::Header
    }
}

fn scopes_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::Array(scopes)) => scopes
            .iter()
            .map(text_of)
            .filter(|scope| !scope.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        Some(other) => text_of(other),
        None => String::new(),
    }
}

fn parse_form_fields(value: Option<&Value>) -> Vec<FormField> {
    match value {
        Some(Value::Array(fields)) => fields.iter().filter_map(parse_form_field).collect(),
        Some(Value::Object(map)) => map
            .iter()
            .filter(|(key, _)| !key.is_empty())
            .map(|(key, value)| FormField {
                id: uuid::Uuid::new_v4().to_string(),
                key: key.clone(),
                value: text_of(value),
                field_type: FormFieldType::Text,
                enabled: true,
                file_name: None,
                file_data: None,
                file_path: None,
                file_size: None,
                mime_type: None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_form_field(field: &Value) -> Option<FormField> {
    if !field.is_object() {
        return None;
    }
    let key = first_text(field, &["key", "name"]);
    if key.is_empty() {
        return None;
    }
    let enabled = field.get("enabled").and_then(Value::as_bool) != Some(false)
        && field.get("disabled").and_then(Value::as_bool) != Some(true);
    let kind = first_text(field, &["type", "field_type"]).to_ascii_lowercase();
    let mut file_name = first_text(field, &["file_name", "fileName", "filename", "path"]);
    let file_name = if file_name.is_empty() {
        None
    } else {
        Some(std::mem::take(&mut file_name))
    };
    let mime_type = {
        let mime = first_text(field, &["mime_type", "mimeType", "contentType"]);
        if mime.is_empty() { None } else { Some(mime) }
    };
    let file_data = {
        let data = first_text(field, &["file_data", "fileData"]);
        if data.is_empty() { None } else { Some(data) }
    };
    let value = field_text(field, "value");
    if kind == "file" {
        let (value, file_name) = match file_name {
            Some(file_name) => (value, Some(file_name)),
            None => (String::new(), Some(value)),
        };
        Some(FormField {
            id: uuid::Uuid::new_v4().to_string(),
            key,
            value,
            field_type: FormFieldType::File,
            enabled,
            file_path: file_name
                .as_ref()
                .filter(|name| name.contains(['/', '\\']))
                .cloned(),
            file_size: None,
            file_name,
            file_data,
            mime_type,
        })
    } else {
        Some(FormField {
            id: uuid::Uuid::new_v4().to_string(),
            key,
            value,
            field_type: FormFieldType::Text,
            enabled,
            file_name,
            file_data,
            file_path: None,
            file_size: None,
            mime_type,
        })
    }
}

fn parse_rows(value: Option<&Value>) -> Vec<KeyValue> {
    let mut rows = Vec::new();
    let mut push = |key: String, value: String, enabled: bool| {
        if !key.is_empty() || !value.is_empty() {
            rows.push(KeyValue {
                id: uuid::Uuid::new_v4().to_string(),
                key,
                value,
                enabled,
            });
        }
    };
    match value {
        Some(Value::Array(items)) => {
            for item in items {
                if !item.is_object() {
                    continue;
                }
                let enabled = item.get("enabled").and_then(Value::as_bool) != Some(false)
                    && item.get("disabled").and_then(Value::as_bool) != Some(true);
                push(
                    first_text(item, &["key", "name"]),
                    field_text(item, "value"),
                    enabled,
                );
            }
        }
        Some(Value::Object(map)) => {
            for (key, value) in map {
                push(key.clone(), text_of(value), true);
            }
        }
        _ => {}
    }
    rows
}

/// The URL and params for `url` with query `query`: the rows are
/// authoritative, so a query already in the URL isn't sent twice.
fn url_and_params(url: &str, query: &[KeyValue]) -> (String, Vec<KeyValue>) {
    if query.is_empty() {
        return reconcile_url_params(url, &[]);
    }
    let (before_fragment, fragment) = match url.split_once('#') {
        Some((before, fragment)) => (before, format!("#{fragment}")),
        None => (url, String::new()),
    };
    let base = before_fragment.split('?').next().unwrap_or_default();
    reconcile_url_params(&format!("{base}{fragment}"), query)
}

// ── OpenCollection tree ───────────────────────────────────────────────────────

/// Whether a YAML document is a Bruno app (`info.type: app`).
fn is_app_document(text: &str) -> bool {
    text.contains("type: app")
        && yaml::to_json(text).is_ok_and(|doc| {
            doc.get("info")
                .and_then(|info| info.get("type"))
                .and_then(Value::as_str)
                == Some("app")
        })
}

#[allow(clippy::too_many_lines)]
fn import_opencollection_project(files: &[(String, String)]) -> Result<ImportOutcome, String> {
    // The name comes from the `opencollection.yml` root when there is one,
    // else from a `bruno.json` manifest (Bruno's current folders), else a
    // plain fallback.
    let from_root = files
        .iter()
        .find(|(path, _)| path == "opencollection.yml")
        .and_then(|(_, text)| yaml::to_json(text).ok())
        .and_then(|root| {
            let name = root
                .get("info")
                .map_or_else(String::new, |info| field_text(info, "name"));
            (!name.trim().is_empty()).then_some(name)
        });
    let from_manifest = files
        .iter()
        .find(|(path, _)| path == "bruno.json")
        .and_then(|(_, text)| serde_json::from_str::<Value>(text).ok())
        .map_or_else(String::new, |manifest| field_text(&manifest, "name"));
    let name = from_root
        .or_else(|| (!from_manifest.trim().is_empty()).then_some(from_manifest))
        .unwrap_or_else(|| "Imported from Bruno".to_owned());
    let mut collection = Collection::new(name);
    // Collection docs/description/tags from the root marker, in
    // Bruno's shapes (docs object or legacy scalar).
    if let Some((_, text)) = files.iter().find(|(path, _)| path == "opencollection.yml")
        && let Ok(root) = yaml::to_json(text)
    {
        collection.docs = bruno::docs_text(root.get("docs"));
        let mut root_defaults = bruno::defaults_of(&root, &mut Vec::new());
        root_defaults.variables.clear();
        root_defaults.variable_descriptions.clear();
        collection.defaults = root_defaults;
        if let Some(info) = root.get("info") {
            collection.tags = bruno::info_tags(info);
            collection.description = bruno::info_description(info);
        }
    }
    // Collection-scope variables from the root's request defaults.
    if let Some((_, text)) = files.iter().find(|(path, _)| path == "opencollection.yml")
        && let Ok(root) = yaml::to_json(text)
        && let Some(variables) = root
            .get("request")
            .and_then(|request| request.get("variables"))
            .and_then(Value::as_array)
    {
        for variable in variables {
            let name = field_text(variable, "name");
            if name.is_empty() {
                continue;
            }
            if variable.get("secret").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            collection
                .variables
                .insert(name.clone(), field_text(variable, "value"));
            let description = field_text(variable, "description");
            if !description.is_empty() {
                collection.variable_descriptions.insert(name, description);
            }
        }
    }

    let mut root_requests: Vec<SavedRequest> = Vec::new();
    let mut root_groups: Vec<ImportedGroup> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut request_variables: HashMap<String, String> = HashMap::new();

    for (path, text) in files {
        if basename(path) == "folder.yml" || basename(path) == "folder.yaml" {
            let segments = path_segments(parent_dir(path));
            ensure_groups(&mut root_groups, &collection.id, &segments);
            if let Ok(doc) = yaml::to_json(text) {
                let info = doc.get("info").cloned().unwrap_or(Value::Null);
                set_group_meta(
                    &mut root_groups,
                    &collection.id,
                    &segments,
                    &field_text(&info, "name"),
                    bruno::docs_text(doc.get("docs")),
                    bruno::info_description(&info),
                    bruno::info_tags(&info),
                    bruno::defaults_of(&doc, &mut Vec::new()),
                );
            }
        }
    }

    // Requests insert in `info.seq` order within their folder, as
    // Bruno orders siblings — file names do not decide the tree.
    let mut pending: Vec<(Vec<String>, SavedRequest)> = Vec::new();
    let request_files: Vec<&(String, String)> = files
        .iter()
        .filter(|(path, text)| {
            (path.ends_with(".yml") || path.ends_with(".yaml"))
                && path != "opencollection.yml"
                && !path.starts_with("environments/")
            && !path.starts_with("scenarios/")
                && !matches!(basename(path), "folder.yml" | "folder.yaml")
                // A Bruno app file (`info.type: app`) is a standalone
                // HTML/JS page in the tree, not a request.
                && !is_app_document(text)
        })
        .collect();
    // Each request file parses on its own; the merge below stays
    // sequential and in file order, so warnings and ordering are
    // exactly what the sequential reader produced.
    let parsed = parallel_map(&request_files, |(_, text)| bruno::import_yaml(text));
    for ((path, _), parsed) in request_files.iter().zip(parsed) {
        match parsed {
            Ok(outcome) => {
                let before = warnings.len();
                warnings.extend(outcome.warnings.clone());
                for env in &outcome.environments {
                    for (key, value) in &env.variables {
                        request_variables
                            .entry(key.clone())
                            .or_insert_with(|| value.clone());
                    }
                }
                let mut items = Vec::new();
                for imported in &outcome.collections {
                    collect_tree(
                        &imported.requests,
                        &imported.groups,
                        &path_segments(parent_dir(path)),
                        &mut items,
                    );
                }
                if items.is_empty() && warnings.len() == before {
                    warnings.push(format!(
                        "skipped {path}: no http or graphql request could be imported"
                    ));
                }
                for (segments, mut request) in items {
                    request.collection_id.clone_from(&collection.id);
                    pending.push((segments, request));
                }
            }
            Err(e) => warnings.push(format!("skipped {path}: {e}")),
        }
    }

    pending.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.sort_order.cmp(&b.1.sort_order))
            .then(a.1.name.cmp(&b.1.name))
    });
    for (segments, request) in pending {
        insert_request(
            &mut root_groups,
            &mut root_requests,
            &collection.id,
            &segments,
            request,
        );
    }

    if count_requests(&root_requests, &root_groups) == 0 {
        return Err("the OpenCollection folder holds no importable requests".to_owned());
    }
    let mut environments = import_environments(files, &mut warnings);
    merged_environment(
        &mut environments,
        &collection.name.clone(),
        request_variables,
    );
    Ok(outcome(
        collection,
        root_requests,
        root_groups,
        environments,
        warnings,
    ))
}

/// A legacy Bruno `.bru` tree: `bruno.json` (or `collection.bru`)
/// naming the collection, one `.bru` per request in its folder tree,
/// `folder.bru` defaults inherited down the chain, and
/// `environments/*.bru`. Identity is each file's place in the tree;
/// `meta.seq` orders siblings, as in Bruno.
#[allow(clippy::too_many_lines)]
fn import_bru_project(files: &[(String, String)]) -> Result<ImportOutcome, String> {
    let mut warnings: Vec<String> = Vec::new();
    let from_manifest = files
        .iter()
        .find(|(path, _)| path == "bruno.json")
        .and_then(|(_, text)| serde_json::from_str::<Value>(text).ok())
        .map_or_else(String::new, |manifest| field_text(&manifest, "name"));
    let collection_defaults = files
        .iter()
        .find(|(path, _)| path == "collection.bru")
        .map_or_else(Default::default, |(_, text)| {
            bru::defaults_of(text, &from_manifest, &mut warnings)
        });
    let name = if from_manifest.trim().is_empty() {
        "Imported from Bruno".to_owned()
    } else {
        from_manifest
    };
    let mut collection = Collection::new(name);
    collection.docs.clone_from(&collection_defaults.docs);
    collection
        .description
        .clone_from(&collection_defaults.description);
    collection.tags.clone_from(&collection_defaults.tags);
    for (key, value) in &collection_defaults.variables {
        collection.variables.insert(key.clone(), value.clone());
    }
    collection.defaults = bru_defaults_to_collection(&collection_defaults);

    // Folder defaults by directory, inherited root-first.
    let mut folder_defaults: HashMap<String, bru::Defaults> = HashMap::new();
    for (path, text) in files {
        if basename(path) == "folder.bru" {
            let dir = parent_dir(path).to_owned();
            folder_defaults.insert(dir.clone(), bru::defaults_of(text, &dir, &mut warnings));
        }
    }
    let defaults_for = |dir: &str| {
        let mut merged = collection_defaults.clone();
        let segments = path_segments(dir);
        for depth in 1..=segments.len() {
            let prefix = segments[..depth].join("/");
            if let Some(child) = folder_defaults.get(&prefix) {
                merged = bru::merge_defaults(&merged, child.clone());
            }
        }
        merged
    };

    // Empty folders survive, ordered by their folder.bru seq.
    let mut root_requests: Vec<SavedRequest> = Vec::new();
    let mut root_groups: Vec<ImportedGroup> = Vec::new();
    let mut folder_dirs: Vec<(i64, String)> = files
        .iter()
        .filter(|(path, _)| basename(path) == "folder.bru")
        .map(|(path, text)| {
            (
                bru::meta_of(text).2.unwrap_or(i64::MAX),
                parent_dir(path).to_owned(),
            )
        })
        .collect();
    folder_dirs.sort();
    for (_, dir) in &folder_dirs {
        ensure_groups(&mut root_groups, &collection.id, &path_segments(dir));
        if let Some(defaults) = folder_defaults.get(dir) {
            let meta_name = files
                .iter()
                .find(|(path, _)| parent_dir(path) == dir && basename(path) == "folder.bru")
                .map_or_else(String::new, |(_, text)| bru::meta_of(text).0);
            set_group_meta(
                &mut root_groups,
                &collection.id,
                &path_segments(dir),
                &meta_name,
                defaults.docs.clone(),
                defaults.description.clone(),
                defaults.tags.clone(),
                bru_defaults_to_collection(defaults),
            );
        }
    }

    // Requests in seq order within each directory, so the tree reads
    // back in Bruno's order.
    let mut request_files: Vec<&(String, String)> = files
        .iter()
        .filter(|(path, _)| {
            path.ends_with(".bru")
                && !path.starts_with("environments/")
                && !path.starts_with("scenarios/")
                && !matches!(basename(path), "collection.bru" | "folder.bru")
        })
        .collect();
    request_files.sort_by(|a, b| {
        let seq = |text: &str| bru::meta_of(text).2.unwrap_or(i64::MAX);
        parent_dir(&a.0)
            .cmp(parent_dir(&b.0))
            .then_with(|| seq(&a.1).cmp(&seq(&b.1)))
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut folder_variables: HashMap<String, String> = HashMap::new();
    // Inherited defaults are the same for every request in a directory:
    // merge once per directory, not once per request.
    let mut defaults_cache: HashMap<String, bru::Defaults> = HashMap::new();
    let mut jobs: Vec<(&(String, String), bru::Defaults)> = Vec::with_capacity(request_files.len());
    for file in &request_files {
        let dir = parent_dir(&file.0);
        let defaults = defaults_cache
            .entry(dir.to_owned())
            .or_insert_with(|| defaults_for(dir))
            .clone();
        for (key, value) in &defaults.variables {
            if !collection.variables.contains_key(key) {
                folder_variables
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
            }
        }
        jobs.push((file, defaults));
    }
    // Parse in parallel, insert sequentially in the sorted order above,
    // so the tree and the warnings read exactly as before.
    let collection_id = &collection.id;
    let parsed = parallel_map(&jobs, |((_, text), defaults)| {
        let mut file_warnings = Vec::new();
        let request = bru::request_of(text, collection_id, None, defaults, &mut file_warnings);
        (request, file_warnings)
    });
    for (((path, _), _), (request, file_warnings)) in jobs.iter().zip(parsed) {
        warnings.extend(file_warnings);
        match request {
            Some(request) => insert_request(
                &mut root_groups,
                &mut root_requests,
                &collection.id,
                &path_segments(parent_dir(path)),
                request,
            ),
            None => warnings.push(format!(
                "skipped {path}: no http or graphql request could be imported"
            )),
        }
    }
    if count_requests(&root_requests, &root_groups) == 0 {
        return Err("the Bruno .bru folder holds no importable requests".to_owned());
    }
    if !folder_variables.is_empty() {
        warnings.push(
            "folder variables were merged into the collection variables, so they apply to every request rather than only their folder"
                .to_owned(),
        );
        for (key, value) in folder_variables {
            collection.variables.entry(key).or_insert(value);
        }
    }
    let environments = import_environments(files, &mut warnings);
    Ok(outcome(
        collection,
        root_requests,
        root_groups,
        environments,
        warnings,
    ))
}

// ── Environments ──────────────────────────────────────────────────────────────

/// `environments/*.yml` through the YAML importer; `*.toml` only where no
/// YAML environment of the same name exists. All inactive.
fn import_environments(
    files: &[(String, String)],
    warnings: &mut Vec<String>,
) -> Vec<AppEnvironment> {
    let mut environments = Vec::new();
    let mut yaml_stems: HashSet<String> = HashSet::new();
    for (path, text) in files {
        let is_yaml = path.ends_with(".yml") || path.ends_with(".yaml");
        if !path.starts_with("environments/") || !is_yaml {
            continue;
        }
        yaml_stems.insert(file_stem(path));
        match bruno::import_yaml(text) {
            Ok(outcome) => {
                warnings.extend(outcome.warnings);
                for mut env in outcome.environments {
                    if env.name == "Imported from Bruno" {
                        let stem = file_stem(path);
                        if !stem.is_empty() {
                            env.name = stem;
                        }
                    }
                    env.is_active = false;
                    environments.push(env);
                }
            }
            Err(e) => warnings.push(format!("skipped {path}: {e}")),
        }
    }
    for (path, text) in files {
        if !path.starts_with("environments/") || !path.ends_with(".bru") {
            continue;
        }
        if yaml_stems.contains(&file_stem(path)) {
            continue;
        }
        environments.push(bru::environment_of(text, &file_stem(path)));
    }
    for (path, text) in files {
        if !path.starts_with("environments/") || !path.ends_with(".toml") {
            continue;
        }
        if yaml_stems.contains(&file_stem(path)) {
            continue;
        }
        environments.push(new_environment(
            file_stem(path),
            parse_toml_environment(text),
        ));
    }
    environments
}

/// The TOML subset environments use here: `key = "value"` string pairs in
/// `[variables]` and `[secrets]` (merged), `#` comments ignored, basic
/// string escapes `\"`, `\\`, `\n`, `\t` (plus `\r`, `\u`, `\U`).
fn parse_toml_environment(text: &str) -> HashMap<String, String> {
    let mut variables: HashMap<String, String> = HashMap::new();
    let mut in_scope = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            let section = line.trim_start_matches('[').trim_end_matches(']').trim();
            in_scope = matches!(section, "variables" | "secrets");
            continue;
        }
        if !in_scope {
            continue;
        }
        if let Some((key, value)) = parse_toml_assignment(line) {
            variables.insert(key, value);
        }
    }
    variables
}

fn parse_toml_assignment(line: &str) -> Option<(String, String)> {
    let (key, value) = if line.starts_with('"') {
        let (key, consumed) = parse_toml_string(line)?;
        let rest = line[consumed..].trim_start().strip_prefix('=')?;
        (key, rest.trim_start())
    } else {
        let (key, value) = line.split_once('=')?;
        (key.trim().to_owned(), value.trim_start())
    };
    if key.is_empty() || !value.starts_with('"') {
        return None;
    }
    let (value, _) = parse_toml_string(value)?;
    Some((key, value))
}

/// A TOML basic string at the start of `text`: its value and the byte length
/// consumed (through the closing quote).
fn parse_toml_string(text: &str) -> Option<(String, usize)> {
    let mut value = String::new();
    let mut chars = text.char_indices();
    if chars.next().map(|(_, c)| c) != Some('"') {
        return None;
    }
    while let Some((index, c)) = chars.next() {
        match c {
            '"' => return Some((value, index + 1)),
            '\\' => {
                let (_, escaped) = chars.next()?;
                match escaped {
                    '"' => value.push('"'),
                    '\\' => value.push('\\'),
                    'n' => value.push('\n'),
                    't' => value.push('\t'),
                    'r' => value.push('\r'),
                    'u' | 'U' => {
                        let digits = if escaped == 'u' { 4 } else { 8 };
                        let mut code = 0u32;
                        for _ in 0..digits {
                            let (_, digit) = chars.next()?;
                            code = code.checked_mul(16)?.checked_add(digit.to_digit(16)?)?;
                        }
                        value.push(char::from_u32(code)?);
                    }
                    other => value.push(other),
                }
            }
            other => value.push(other),
        }
    }
    None
}

// ── JSON field helpers ────────────────────────────────────────────────────────

fn text_of(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(_) | Value::Number(_) => value.to_string(),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(value).unwrap_or_default(),
    }
}

fn field_text(value: &Value, key: &str) -> String {
    value.get(key).map_or_else(String::new, text_of)
}

fn first_text(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|key| field_text(value, key))
        .find(|text| !text.is_empty())
        .unwrap_or_default()
}

// ── Export helpers ────────────────────────────────────────────────────────────

fn yaml_text(value: &Value) -> String {
    serde_yaml_bw::to_string(value).expect("plain data always serializes")
}

fn insert_file(files: &mut BTreeMap<String, String>, path: String, content: String) {
    // Occupancy is case-insensitive: `Auth/login.yml` and
    // `auth/login.yml` are one file on Windows/macOS, and the
    // second must take a numbered name instead of overwriting.
    let taken = |candidate: &str, files: &BTreeMap<String, String>| {
        files
            .keys()
            .any(|existing| existing.eq_ignore_ascii_case(candidate))
    };
    if !taken(&path, files) {
        files.insert(path, content);
        return;
    }
    let (stem, extension) = match path.rsplit_once('.') {
        Some((stem, extension)) => (stem.to_owned(), extension.to_owned()),
        None => (path.clone(), String::new()),
    };
    for n in 2_u32.. {
        let candidate = if extension.is_empty() {
            format!("{stem}-{n}")
        } else {
            format!("{stem}-{n}.{extension}")
        };
        if !taken(&candidate, files) {
            files.insert(candidate, content);
            return;
        }
    }
    unreachable!("the counter always finds a free path")
}

/// The `<slug>` of a native request file: Bruno's slug rules cut to 40
/// characters.
fn native_slug(name: &str) -> String {
    let slug = bruno::slug(name);
    let slug: String = slug.chars().take(40).collect();
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "request".to_owned()
    } else {
        slug.to_owned()
    }
}

fn short_id(id: &str) -> String {
    let short: String = id.chars().filter(|c| *c != '-').take(8).collect();
    if short.is_empty() {
        "request".to_owned()
    } else {
        short
    }
}

fn collect_flat<'a>(
    requests: &'a [SavedRequest],
    groups: &'a [ImportedGroup],
    prefix: &[String],
    out: &mut Vec<(Vec<String>, &'a SavedRequest)>,
) {
    for request in requests {
        out.push((prefix.to_owned(), request));
    }
    for group in groups {
        let mut segments = prefix.to_owned();
        segments.push(group.name.clone());
        collect_flat(&group.requests, &group.groups, &segments, out);
    }
}

fn rows_json(rows: &[KeyValue]) -> Vec<Value> {
    rows.iter()
        .map(|row| json!({ "key": row.key, "value": row.value, "enabled": row.enabled }))
        .collect()
}

fn native_request_yaml(request: &SavedRequest, folder: &str) -> String {
    let value = json!({
        "schema_version": "1.0",
        "id": request.id,
        "name": request.name,
        "method": request.method.as_str(),
        "url": request.url,
        "headers": rows_json(&request.headers),
        "query": rows_json(&request.params),
        "body": native_body_value(request),
        "auth": native_auth_value(request),
        "assertions": request.assertions.iter().map(|a| json!({
            "expression": a.expression,
            "operator": a.operator,
            "value": a.value,
            "enabled": a.enabled,
        })).collect::<Vec<_>>(),
        "options": {
            "timeout_ms": request.timeout_ms.unwrap_or(30_000),
            "follow_redirects": true,
            "verify_tls": true,
        },
        "docs": request.docs,
        "description": request.description,
        "tags": request.tags,
        "pre_request_script": request.pre_request_script,
        "post_response_script": request.test_script,
        "folder": folder,
    });
    yaml_text(&value)
}

fn native_body_value(request: &SavedRequest) -> Value {
    match request.body_type {
        BodyType::None => json!({ "kind": "none" }),
        BodyType::Raw(kind) => json!({ "kind": kind.language(), "content": request.body }),
        BodyType::GraphQL => {
            if request.graphql_variables.is_empty() {
                json!({ "kind": "graphql", "content": request.body })
            } else {
                json!({
                    "kind": "graphql",
                    "content": request.body,
                    "variables": request.graphql_variables,
                })
            }
        }
        BodyType::FormData | BodyType::UrlEncoded => {
            let fields: Vec<Value> = request
                .form_data_fields
                .iter()
                .map(|field| {
                    let mut row = json!({
                        "key": field.key,
                        "value": field.value,
                        "enabled": field.enabled,
                        "type": if field.field_type == FormFieldType::File { "file" } else { "text" },
                    });
                    if let Some(file_name) = &field.file_name {
                        row["file_name"] = json!(file_name);
                    }
                    if let Some(file_path) = &field.file_path {
                        row["file_path"] = json!(file_path);
                    }
                    if let Some(mime_type) = &field.mime_type {
                        row["mime_type"] = json!(mime_type);
                    }
                    if let Some(file_data) = &field.file_data {
                        row["file_data"] = json!(file_data);
                    }
                    row
                })
                .collect();
            let kind = if request.body_type == BodyType::FormData {
                "form"
            } else {
                "urlencoded"
            };
            json!({ "kind": kind, "content": "", "fields": fields })
        }
        BodyType::Binary => {
            // The one file body, both storages: streamed path and inline
            // bytes, whichever are set.
            let mut value = json!({ "kind": "binary", "content": "" });
            if !request.body_file_path.is_empty() {
                value["path"] = json!(request.body_file_path);
            }
            let file_name = if request.body_file_name.is_empty() {
                request.binary_body.file_name.as_deref()
            } else {
                Some(request.body_file_name.as_str())
            };
            if let Some(file_name) = file_name {
                value["file_name"] = json!(file_name);
            }
            let mime_type = if request.body_file_mime.is_empty() {
                request.binary_body.mime_type.as_deref()
            } else {
                Some(request.body_file_mime.as_str())
            };
            if let Some(mime_type) = mime_type {
                value["mime_type"] = json!(mime_type);
            }
            if request.body_file_tus {
                value["tus"] = json!(true);
            }
            if let Some(data) = &request.binary_body.data {
                value["file_data"] = json!(data);
            }
            value
        }
    }
}

fn native_auth_value(request: &SavedRequest) -> Value {
    match request.auth_type {
        AuthType::None => json!({ "kind": "none" }),
        AuthType::Bearer => json!({ "kind": "bearer", "token": request.bearer_token }),
        AuthType::Basic => json!({
            "kind": "basic",
            "username": request.basic_user,
            "password": request.basic_pass,
        }),
        AuthType::ApiKey => {
            let placement = match request.api_key_location {
                ApiKeyLocation::Header => "header",
                ApiKeyLocation::Query => "query",
            };
            json!({
                "kind": "apikey",
                "name": request.api_key_name,
                "value": request.api_key_value,
                "placement": placement,
            })
        }
        AuthType::OAuth2 => json!({
            "kind": "oauth2",
            "auth_url": request.oauth_auth_url,
            "device_url": request.oauth_device_url,
            "revoke_url": request.oauth_revoke_url,
            "token_url": request.oauth_token_url,
            "client_id": request.oauth_client_id,
            "client_secret": request.oauth_client_secret,
            "scopes": request.oauth_scopes,
            "access_token": request.oauth_access_token,
            "grant": request.oauth_grant,
            "credentials_placement": request.oauth_credentials_placement,
            "username": request.oauth_username,
            "password": request.oauth_password,
        }),
        AuthType::Digest => json!({
            "kind": "digest",
            "username": request.digest_user,
            "password": request.digest_pass,
        }),
        AuthType::Ntlm => json!({
            "kind": "ntlm",
            "username": request.ntlm_user,
            "password": request.ntlm_pass,
            "domain": request.ntlm_domain,
        }),
        AuthType::AwsV4 => json!({
            "kind": "awsv4",
            "access_key_id": request.aws_access_key_id,
            "secret_access_key": request.aws_secret_access_key,
            "session_token": request.aws_session_token,
            "service": request.aws_service,
            "region": request.aws_region,
            "profile_name": request.aws_profile_name,
        }),
        AuthType::OAuth1 => json!({
            "kind": "oauth1",
            "consumer_key": request.oauth1_consumer_key,
            "consumer_secret": request.oauth1_consumer_secret,
            "access_token": request.oauth1_access_token,
            "access_token_secret": request.oauth1_access_token_secret,
            "callback_url": request.oauth1_callback_url,
            "verifier": request.oauth1_verifier,
            "signature_method": request.oauth1_signature_method,
            "private_key": request.oauth1_private_key,
            "private_key_type": request.oauth1_private_key_type,
            "timestamp": request.oauth1_timestamp,
            "nonce": request.oauth1_nonce,
            "version": request.oauth1_version,
            "realm": request.oauth1_realm,
            "placement": request.oauth1_placement,
            "include_body_hash": request.oauth1_include_body_hash,
        }),
        AuthType::JwtUser => json!({
            "kind": "jwt",
            "secret": request.jwt_secret,
            "subject": request.jwt_subject,
        }),
        AuthType::Cookie => json!({ "kind": "cookie", "value": request.cookie_string }),
    }
}

/// A folder's directory name: the group's own name, case and dots
/// kept (`CX.API` stays `CX.API`, so migrating a legacy `.bru` folder
/// writes into the folder that is already there instead of leaving a
/// lower-case duplicate beside it), with only the characters no
/// filesystem allows replaced.
fn folder_segment(name: &str) -> String {
    let segment: String = name
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let segment = segment.trim().trim_end_matches('.').trim();
    if segment.is_empty() || segment == "." || segment == ".." {
        "folder".to_owned()
    } else {
        segment.to_owned()
    }
}

/// The `OpenCollection` tree beside the native files: `folder.yml` per
/// folder and one `.yml` per request, built with the same value
/// construction as the bundled YAML export.
fn opencollection_files(
    files: &mut BTreeMap<String, String>,
    groups: &[ImportedGroup],
    requests: &[SavedRequest],
    prefix: &str,
) {
    // Sibling directory segments, case-insensitively: `Auth` and
    // `auth` folders are one directory on Windows/macOS, and a
    // root group named `environments` would vanish into the
    // environments directory. Later siblings take a suffix; the
    // folder.yml label keeps the real name.
    let mut used_segments: std::collections::BTreeSet<String> = Default::default();
    for (seq, group, request) in bruno::ordered(groups, requests) {
        if let Some(group) = group {
            let mut segment = folder_segment(&group.name);
            if prefix.is_empty() && segment.eq_ignore_ascii_case("environments") {
                segment = format!("{segment}-folder");
            }
            let base = segment.clone();
            let mut suffix = 2;
            while !used_segments.insert(segment.to_ascii_lowercase()) {
                segment = format!("{base}-{suffix}");
                suffix += 1;
            }
            let dir = format!("{prefix}{segment}/");
            let mut folder = json!({
                "info": bruno::info_value(
                    group.label(),
                    Some("folder"),
                    Some(seq),
                    &group.tags,
                    &group.description,
                ),
                "request": { "auth": "inherit" },
            });
            if let Some(docs) = bruno::docs_object(&group.docs) {
                folder["docs"] = docs;
            }
            bruno::defaults_into(
                &mut folder,
                &group.defaults,
                &group.defaults.variables,
                &group.defaults.variable_descriptions,
            );
            if group.defaults.auth.is_empty() && folder.get("request").is_none() {
                folder["request"] = json!({ "auth": "inherit" });
            }
            insert_file(
                files,
                format!("{dir}folder.yml"),
                serde_yaml_bw::to_string(&folder).expect("plain data always serializes"),
            );
            opencollection_files(files, &group.groups, &group.requests, &dir);
        } else if let Some(request) = request {
            let value = bruno::yaml_request(request, seq);
            insert_file(
                files,
                format!("{prefix}{}.yml", bruno::slug(&request.name)),
                serde_yaml_bw::to_string(&value).expect("plain data always serializes"),
            );
        }
    }
}

/// An environment's variables sorted by name, credential-named secret
/// values blanked unless `options` keeps secrets (the existing exporters'
/// rule; a value that is only `{{placeholders}}` is not a secret).
fn effective_variables(env: &AppEnvironment, options: ExportOptions) -> Vec<(String, String)> {
    let mut variables: Vec<(&String, &String)> = env.variables.iter().collect();
    variables.sort();
    variables
        .into_iter()
        .map(|(name, value)| {
            let value =
                if !options.include_secrets && is_credential_name(name) && is_secret_value(value) {
                    String::new()
                } else {
                    value.clone()
                };
            (name.clone(), value)
        })
        .collect()
}

fn environment_yaml(env: &AppEnvironment, options: ExportOptions) -> String {
    let mut value = json!({
        "name": env.name,
        "variables": effective_variables(env, options)
            .into_iter()
            .map(|(name, value)| {
                let meta = env.var_meta.get(&name);
                let is_secret =
                    meta.is_some_and(|m| m.secret) && !options.include_secrets;
                let mut variable = if is_secret {
                    json!({ "name": name, "secret": true })
                } else {
                    json!({ "name": name, "value": value, "description": "" })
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
            .collect::<Vec<_>>(),
    });
    if let Some(parent) = &env.extends {
        value["extends"] = json!(parent);
    }
    serde_yaml_bw::to_string(&value).expect("plain data always serializes")
}

fn environment_toml(env: &AppEnvironment, options: ExportOptions) -> String {
    let mut out = String::from("[variables]\n");
    for (name, value) in effective_variables(env, options) {
        out.push_str(&toml_key(&name));
        out.push_str(" = ");
        out.push_str(&toml_string(&value));
        out.push('\n');
    }
    out.push_str("\n[secrets]\n");
    out
}

fn toml_key(key: &str) -> String {
    let bare = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare {
        key.to_owned()
    } else {
        toml_string(key)
    }
}

fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn project_readme(collection: &ImportedCollection, environments: &[AppEnvironment]) -> String {
    let list = if environments.is_empty() {
        "- (none)".to_owned()
    } else {
        environments
            .iter()
            .map(|env| {
                format!(
                    "- {} (`environments/{}.yml`)",
                    env.name,
                    bruno::slug(&env.name)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!(
        "# {}\n\nOpen this folder in Nyawit API (import the project folder) or in Bruno to use the collection.\nRequests live in `requests/` in Nyawit API's native format, mirrored as an OpenCollection YAML tree beside them.\nPick an environment below before sending.\n\nEnvironments:\n{list}\n",
        collection.collection.name
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// End-to-end check against a real project folder on disk (the Cashier
    /// reference folder), enabled only when `NYAWIT_PROJECT_FIXTURE_DIR`
    /// names one: imports it, then exports and re-imports it. Skipped
    /// (not failed) in normal runs where the folder is absent.
    #[test]
    fn a_real_project_folder_imports_and_round_trips_when_pointed_at_one() {
        fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, String)>) {
            let mut entries: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .filter_map(Result::ok)
                .collect();
            entries.sort_by_key(std::fs::DirEntry::file_name);
            for entry in entries {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() {
                    if !matches!(
                        name.to_ascii_lowercase().as_str(),
                        ".git" | "node_modules" | "target"
                    ) {
                        walk(&path, root, out);
                    }
                } else if matches!(
                    path.extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .as_str(),
                    "json" | "yml" | "yaml" | "bru" | "toml"
                ) && entry.metadata().is_ok_and(|m| m.len() <= 2_000_000)
                    && let Ok(text) = std::fs::read_to_string(&path)
                {
                    let rel = path
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.push((rel, text));
                }
            }
        }
        let Ok(dir) = std::env::var("NYAWIT_PROJECT_FIXTURE_DIR") else {
            return;
        };
        let root = std::path::PathBuf::from(dir);
        let mut files = Vec::new();
        walk(&root, &root, &mut files);
        assert!(
            !files.is_empty(),
            "fixture folder has no readable project files"
        );
        let outcome = import_project(&files).expect("the reference folder imports");
        let total: usize = outcome
            .collections
            .iter()
            .map(|c| c.all_requests().len())
            .sum();
        assert!(
            total >= 6,
            "expected the project requests, got {total}: {:?}",
            outcome.warnings
        );
        assert!(!outcome.environments.is_empty(), "environments import too");

        let collection = outcome.collections.into_iter().next().unwrap();
        let exported = export_project(
            &collection,
            &[],
            ExportOptions {
                include_secrets: true,
            },
        );
        let again = import_project(&exported).expect("our own export re-imports");
        let again_total: usize = again
            .collections
            .iter()
            .map(|c| c.all_requests().len())
            .sum();
        assert_eq!(again_total, total, "export/import keeps every request");
    }

    fn kv(key: &str, value: &str, enabled: bool) -> KeyValue {
        KeyValue {
            id: format!("kv-{key}"),
            key: key.to_owned(),
            value: value.to_owned(),
            enabled,
        }
    }

    fn rows(rows: &[KeyValue]) -> Vec<(&str, &str, bool)> {
        rows.iter()
            .map(|r| (r.key.as_str(), r.value.as_str(), r.enabled))
            .collect()
    }

    fn find<'a>(ic: &'a ImportedCollection, name: &str) -> &'a SavedRequest {
        ic.all_requests()
            .into_iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("no request {name}"))
    }

    fn group<'a>(groups: &'a [ImportedGroup], name: &str) -> &'a ImportedGroup {
        groups
            .iter()
            .find(|g| g.name == name)
            .unwrap_or_else(|| panic!("no group {name}"))
    }

    const MANIFEST: &str =
        r#"{"schema_version":"1.0","id":"ignored-id","name":"Cashier","description":""}"#;

    fn native_files() -> Vec<(String, String)> {
        let bearer = r##"{
          "schema_version": "1.0", "id": "a1", "name": "Login", "method": "POST",
          "url": "https://x.io/login",
          "headers": [{"key": "Content-Type", "value": "application/json", "enabled": true}],
          "query": [{"key": "a", "value": "1", "enabled": true}, {"key": "off", "value": "2", "enabled": false}],
          "body": {"kind": "json", "content": "{\"u\": \"ada\"}"},
          "auth": {"kind": "bearer", "token": "{{token}}"},
          "assertions": [{"kind": "status_equals", "code": 200}, {"kind": "json_equals", "path": "$.ok", "value": true}],
          "options": {"timeout_ms": 5000, "follow_redirects": true, "verify_tls": true},
          "docs": "# how login works", "pre_request_script": "pre();",
          "post_response_script": "post();", "folder": "04-auth"
        }"##;
        let oauth = r#"{
          "schema_version": "1.0", "id": "a2", "name": "OAuth Ping", "method": "GET",
          "url": "https://x.io/ping", "headers": [], "query": [],
          "body": {"kind": "none"},
          "auth": {"kind": "oauth2", "auth_url": "https://x.io/authorize", "access_token": "tok123"},
          "assertions": [], "options": {"timeout_ms": 30000},
          "docs": "", "pre_request_script": "", "post_response_script": "", "folder": ""
        }"#;
        let nested = r#"{
          "schema_version": "1.0", "id": "a3", "name": "Pair", "method": "GET",
          "url": "https://x.io/pair", "headers": [], "query": [],
          "body": {"kind": "none"},
          "auth": {"kind": "basic", "username": "ada", "password": "hunter2"},
          "assertions": [{"kind": "body_contains", "text": "ok"}],
          "docs": "pair docs", "pre_request_script": "", "post_response_script": "",
          "folder": "07-display-api/01-customer"
        }"#;
        let root_env = "name: local\nvariables:\n  - name: baseUrl\n    value: https://yml.example\n  - name: token\n    value: yml-token\n";
        let toml_env = "[variables]\nbaseUrl = \"https://toml-should-not-win\"\n";
        let toml_only = "[variables]\nbaseUrl = \"https://toml.example\"\napiKey = \"k\" # trailing comment\n\n[secrets]\nsecretKey = \"s\"\n";
        vec![
            ("nyawit.collection.json".into(), MANIFEST.into()),
            ("requests/login-a1.nyawit.json".into(), bearer.into()),
            ("requests/oauth-ping-a2.nyawit.json".into(), oauth.into()),
            ("requests/pair-a3.nyawit.json".into(), nested.into()),
            ("requests/broken-zz.nyawit.json".into(), "{not json".into()),
            ("environments/local.yml".into(), root_env.into()),
            ("environments/local.toml".into(), toml_env.into()),
            ("environments/onlytoml.toml".into(), toml_only.into()),
        ]
    }

    #[test]
    fn native_folder_imports_nested_groups_auths_and_environments() {
        let outcome = import_project(&native_files()).expect("imports");
        let ic = &outcome.collections[0];
        assert_eq!(ic.collection.name, "Cashier");
        assert_ne!(ic.collection.id, "ignored-id");

        let login = find(ic, "Login");
        assert_eq!(login.method, HttpMethod::Post);
        assert_eq!(login.auth_type, AuthType::Bearer);
        assert_eq!(login.bearer_token, "{{token}}");
        assert_eq!(login.body_type, BodyType::Raw(RawBodyType::Json));
        assert_eq!(login.body, "{\"u\": \"ada\"}");
        assert_eq!(login.url, "https://x.io/login?a=1");
        assert_eq!(rows(&login.params), [("a", "1", true), ("off", "2", false)]);
        assert_eq!(login.timeout_ms, Some(5000));
        assert_eq!(login.pre_request_script, "pre();");
        assert_eq!(login.test_script, "post();");

        let auth_group = group(&ic.groups, "04-auth");
        assert!(auth_group.requests.iter().any(|r| r.name == "Login"));
        assert!(auth_group.parent_is_collection);

        let oauth = find(ic, "OAuth Ping");
        assert_eq!(oauth.auth_type, AuthType::OAuth2);
        assert_eq!(oauth.oauth_auth_url, "https://x.io/authorize");
        assert_eq!(oauth.oauth_access_token, "tok123");
        assert_eq!(oauth.oauth_token_url, "");
        assert_eq!(oauth.oauth_client_id, "");

        let display = group(&ic.groups, "07-display-api");
        let customer = group(&display.groups, "01-customer");
        let pair = &customer.requests[0];
        assert_eq!(pair.auth_type, AuthType::Basic);
        assert_eq!(pair.basic_user, "ada");
        assert_eq!(pair.basic_pass, "hunter2");

        // Docs are stored now; one aggregate warning for the assertions
        // in a shape that can't be read, and a per-file warning for the
        // broken request.
        assert_eq!(login.docs, "# how login works");
        assert_eq!(pair.docs, "pair docs");
        let aggregate: Vec<&String> = outcome
            .warnings
            .iter()
            .filter(|w| w.contains("assertions in a shape"))
            .collect();
        assert_eq!(aggregate.len(), 1, "{:?}", outcome.warnings);
        assert!(
            aggregate[0].contains("3 assertions in a shape"),
            "{}",
            aggregate[0]
        );
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains("requests/broken-zz.nyawit.json")),
            "{:?}",
            outcome.warnings
        );

        let local = outcome
            .environments
            .iter()
            .find(|env| env.name == "local")
            .expect("local from yml");
        assert_eq!(local.variables["baseUrl"], "https://yml.example");
        assert_eq!(local.variables["token"], "yml-token");
        let only_toml = outcome
            .environments
            .iter()
            .find(|env| env.name == "onlytoml")
            .expect("toml-only environment");
        assert_eq!(only_toml.variables["baseUrl"], "https://toml.example");
        assert_eq!(only_toml.variables["apiKey"], "k");
        assert_eq!(only_toml.variables["secretKey"], "s");
        assert!(outcome.environments.iter().all(|env| !env.is_active));
    }

    /// The exact shapes Bruno 4.4.0 writes (observed in its GUI):
    /// collection/folder docs are `{content, type}`, request docs a
    /// scalar, tags under `info.tags`, disabled assertions flagged.
    fn bruno_tree_files() -> Vec<(String, String)> {
        vec![
            (
                "opencollection.yml".into(),
                "opencollection: 1.0.0\ninfo:\n  name: Shop API\n  tags:\n    - audit\n  description: Shop collection\nbundled: false\ndocs:\n  content: |-\n    # Shop Collection\n\n    **Collection** documentation.\n  type: text/markdown\n".into(),
            ),
            (
                "users/folder.yml".into(),
                "info:\n  name: users\n  type: folder\n  seq: 1\n  tags:\n    - folder-tag\nrequest:\n  auth: inherit\ndocs:\n  content: |-\n    # Folder users\n\n    All **users** endpoints.\n  type: text/markdown\n".into(),
            ),
            (
                "users/get-users.yml".into(),
                "info:\n  name: Get Users\n  type: http\n  seq: 1\n  tags:\n    - smoke\n    - regression\nhttp:\n  method: GET\n  url: https://x.io/users\nruntime:\n  assertions:\n    - expression: res.status\n      operator: eq\n      value: \"200\"\n    - expression: res.body.ok\n      operator: isTruthy\n      disabled: true\ndocs: |\n  # Get Users\n\n  **Important** content.\n".into(),
            ),
        ]
    }

    #[test]
    fn bruno_tree_docs_tags_and_disabled_assertions_round_trip() {
        let outcome = import_project(&bruno_tree_files()).expect("imports");
        let ic = &outcome.collections[0];
        assert_eq!(ic.collection.tags, ["audit"]);
        assert_eq!(ic.collection.description, "Shop collection");
        assert!(ic.collection.docs.contains("# Shop Collection"));
        let users = group(&ic.groups, "users");
        assert_eq!(users.tags, ["folder-tag"]);
        assert!(users.docs.contains("All **users** endpoints"));
        let req = find(ic, "Get Users");
        assert_eq!(req.tags, ["smoke", "regression"]);
        assert!(req.docs.contains("**Important** content."));
        assert_eq!(req.assertions.len(), 2);
        assert!(req.assertions[0].enabled);
        assert!(!req.assertions[1].enabled, "disabled stays disabled");

        // Save (export tree) keeps Bruno's shapes, and re-importing
        // the saved tree loses nothing.
        let files = export_opencollection_tree(ic, &[], ExportOptions::default());
        let text_of = |path: &str| {
            files
                .iter()
                .find(|(p, _)| p == path)
                .map_or_else(|| panic!("no {path} in {files:?}"), |(_, t)| t.clone())
        };
        let root_yml = text_of("opencollection.yml");
        assert!(root_yml.contains("content:"), "{root_yml}");
        assert!(root_yml.contains("type: text/markdown"), "{root_yml}");
        assert!(root_yml.contains("- audit"), "{root_yml}");
        let folder_yml = text_of("users/folder.yml");
        assert!(folder_yml.contains("- folder-tag"), "{folder_yml}");
        assert!(folder_yml.contains("type: text/markdown"), "{folder_yml}");
        let req_yml = text_of("users/get-users.yml");
        assert!(req_yml.contains("- smoke"), "{req_yml}");
        assert!(req_yml.contains("disabled: true"), "{req_yml}");
        // Request docs stay a scalar, not an object.
        assert!(!req_yml.contains("content:"), "{req_yml}");

        let back = import_project(&files).expect("saved tree imports");
        let back_ic = &back.collections[0];
        assert_eq!(back_ic.collection.tags, ["audit"]);
        assert!(back_ic.collection.docs.contains("# Shop Collection"));
        assert_eq!(group(&back_ic.groups, "users").tags, ["folder-tag"]);
        let back_req = find(back_ic, "Get Users");
        assert_eq!(back_req.tags, ["smoke", "regression"]);
        assert_eq!(back_req.assertions, req.assertions);
        assert!(back_req.docs.contains("**Important** content."));
    }

    #[test]
    fn bru_docs_tags_and_disabled_assertions_migrate_to_yaml() {
        // Written by Bruno 4.4.0's own .bru writer (jsonToBru /
        // jsonToCollectionBru), captured verbatim in shape.
        let files = vec![
            (
                "collection.bru".to_owned(),
                "meta {\n  name: BruStage7\n  type: collection\n  tags: [\n    audit\n]\n}\n\nauth {\n  mode: none\n}\n\ndocs {\n  # Bru collection\n}\n".to_owned(),
            ),
            (
                "users/folder.bru".to_owned(),
                "meta {\n  name: users\n  type: folder\n  seq: 1\n  tags: [\n    folder-tag\n]\n}\n\nauth {\n  mode: inherit\n}\n\ndocs {\n  # Folder users bru\n}\n".to_owned(),
            ),
            (
                "users/get-users.bru".to_owned(),
                "meta {\n  name: Get Users\n  type: http\n  seq: 1\n  tags: [\n    smoke\n    regression\n]\n}\n\nget {\n  url: http://127.0.0.1:18777/users\n  body: none\n  auth: none\n}\n\nassert {\n  res.status: eq 200\n  ~res.body.ok: isTruthy\n}\n\ndocs {\n  # Bru request docs\n\n  **Important** content.\n}\n".to_owned(),
            ),
        ];
        let outcome = import_project(&files).expect("bru imports");
        let ic = &outcome.collections[0];
        assert_eq!(ic.collection.tags, ["audit"]);
        assert!(ic.collection.docs.contains("# Bru collection"));
        assert_eq!(group(&ic.groups, "users").tags, ["folder-tag"]);
        assert!(
            group(&ic.groups, "users")
                .docs
                .contains("# Folder users bru")
        );
        let req = find(ic, "Get Users");
        assert_eq!(req.tags, ["smoke", "regression"]);
        assert!(req.docs.contains("**Important** content."));
        assert_eq!(req.assertions.len(), 2);
        assert!(req.assertions[0].enabled);
        assert!(!req.assertions[1].enabled);

        // Migration save: YAML tree in Bruno's shape, nothing lost.
        let tree = export_opencollection_tree(ic, &[], ExportOptions::default());
        let back = import_project(&tree).expect("migrated tree imports");
        let back_ic = &back.collections[0];
        assert_eq!(back_ic.collection.tags, ["audit"]);
        assert!(back_ic.collection.docs.contains("# Bru collection"));
        assert_eq!(group(&back_ic.groups, "users").tags, ["folder-tag"]);
        let back_req = find(back_ic, "Get Users");
        assert_eq!(back_req.tags, ["smoke", "regression"]);
        assert_eq!(back_req.assertions, req.assertions);
        assert!(back_req.docs.contains("**Important** content."));
    }

    #[test]
    fn a_folder_without_a_marker_is_an_error() {
        let err = import_project(&[("readme.txt".into(), "hi".into())]).unwrap_err();
        assert!(
            err.contains("no nyawit.collection.yml, opencollection.yml, or bruno.json found"),
            "{err}"
        );
        let err =
            import_project(&[("nyawit.collection.json".into(), MANIFEST.into())]).unwrap_err();
        assert!(err.contains("no importable requests"), "{err}");
    }

    #[allow(clippy::too_many_lines)]
    fn fixture_collection() -> (ImportedCollection, Vec<AppEnvironment>) {
        let collection = Collection::new("Demo API".to_owned());

        let mut ping = SavedRequest::new_in_group(collection.id.clone(), None, "Ping".into(), 0);
        ping.method = HttpMethod::Get;
        ping.url = "https://example.com/ping?a=1".to_owned();
        ping.params = vec![kv("a", "1", true)];
        ping.headers = vec![kv("Accept", "application/json", true)];

        let mut login = SavedRequest::new_in_group(collection.id.clone(), None, "Login".into(), 0);
        login.method = HttpMethod::Post;
        login.url = "https://example.com/login".to_owned();
        login.headers = vec![kv("Content-Type", "application/json", true)];
        login.body_type = BodyType::Raw(RawBodyType::Json);
        login.body = "{\"u\": \"ada\"}".to_owned();
        login.auth_type = AuthType::Basic;
        login.basic_user = "ada".to_owned();
        login.basic_pass = "hunter2".to_owned();
        login.pre_request_script = "pre();".to_owned();
        login.test_script = "post();".to_owned();

        let mut oauth =
            SavedRequest::new_in_group(collection.id.clone(), None, "OAuth Call".into(), 1);
        oauth.url = "https://example.com/oauth".to_owned();
        oauth.auth_type = AuthType::OAuth2;
        oauth.oauth_auth_url = "https://example.com/authorize".to_owned();
        oauth.oauth_device_url = "https://example.com/device_authorization".to_owned();
        oauth.oauth_revoke_url = "https://example.com/revoke".to_owned();
        oauth.oauth_grant = "device_code".to_owned();
        oauth.oauth_token_url = "https://example.com/token".to_owned();
        oauth.oauth_client_id = "client".to_owned();
        oauth.oauth_client_secret = "oauth-secret".to_owned();
        oauth.oauth_scopes = "read write".to_owned();
        oauth.oauth_access_token = "access-123".to_owned();

        let mut form = SavedRequest::new_in_group(collection.id.clone(), None, "Upload".into(), 2);
        form.method = HttpMethod::Post;
        form.url = "https://example.com/upload".to_owned();
        form.body_type = BodyType::FormData;
        form.form_data_fields = vec![
            FormField {
                id: "f1".into(),
                key: "title".into(),
                value: "Report".into(),
                field_type: FormFieldType::Text,
                enabled: true,
                file_name: None,
                file_data: None,
                file_path: None,
                file_size: None,
                mime_type: Some("text/plain".into()),
            },
            FormField {
                id: "f2".into(),
                key: "avatar".into(),
                value: String::new(),
                field_type: FormFieldType::File,
                enabled: false,
                file_name: Some("./avatar.png".into()),
                file_data: None,
                file_path: None,
                file_size: None,
                mime_type: Some("image/png".into()),
            },
        ];

        let mut bearer =
            SavedRequest::new_in_group(collection.id.clone(), None, "Bearer Call".into(), 0);
        bearer.url = "https://example.com/bearer".to_owned();
        bearer.auth_type = AuthType::Bearer;
        bearer.bearer_token = "tok-secret-123".to_owned();

        let customer = ImportedGroup {
            id: "g-customer".to_owned(),
            parent_id: "g-display".to_owned(),
            parent_is_collection: false,
            name: "01-customer".to_owned(),
            display_name: String::new(),
            sort_order: 0,
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            requests: vec![bearer],
            groups: Vec::new(),
            defaults: Default::default(),
        };
        let groups = vec![
            ImportedGroup {
                id: "g-auth".to_owned(),
                parent_id: collection.id.clone(),
                parent_is_collection: true,
                name: "04-auth".to_owned(),
                display_name: String::new(),
                sort_order: 0,
                docs: String::new(),
                description: String::new(),
                tags: Vec::new(),
                requests: vec![login, oauth, form],
                groups: Vec::new(),
                defaults: Default::default(),
            },
            ImportedGroup {
                id: "g-display".to_owned(),
                parent_id: collection.id.clone(),
                parent_is_collection: true,
                name: "07-display-api".to_owned(),
                display_name: String::new(),
                sort_order: 1,
                docs: String::new(),
                description: String::new(),
                tags: Vec::new(),
                requests: Vec::new(),
                groups: vec![customer],
                defaults: Default::default(),
            },
        ];
        let env = new_environment(
            "local".to_owned(),
            HashMap::from([
                ("baseUrl".to_owned(), "https://example.com".to_owned()),
                ("token".to_owned(), "s3cret-value".to_owned()),
                ("placeholderToken".to_owned(), "{{myToken}}".to_owned()),
            ]),
        );
        (
            ImportedCollection {
                collection,
                requests: vec![ping],
                groups,
            },
            vec![env],
        )
    }

    #[test]
    fn folder_names_keep_their_case_and_dots() {
        assert_eq!(folder_segment("CX.API"), "CX.API");
        assert_eq!(folder_segment("04-auth"), "04-auth");
        assert_eq!(folder_segment("My Folder"), "My Folder");
        assert_eq!(folder_segment("a/b:c"), "a-b-c");
        assert_eq!(folder_segment(".."), "folder");
    }

    #[test]
    fn export_then_import_round_trips() {
        let (collection, environments) = fixture_collection();
        let files = export_project(
            &collection,
            &environments,
            ExportOptions {
                include_secrets: true,
            },
        );
        let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        let mut sorted = paths.clone();
        sorted.sort_unstable();
        assert_eq!(paths, sorted, "export paths must be sorted");
        for expected in [
            "nyawit.collection.yml",
            "requests/ping-",
            "requests/login-",
            "requests/oauth-call-",
            "requests/upload-",
            "requests/bearer-call-",
            "opencollection.yml",
            "04-auth/folder.yml",
            "04-auth/login.yml",
            "07-display-api/folder.yml",
            "07-display-api/01-customer/folder.yml",
            "07-display-api/01-customer/bearer-call.yml",
            "environments/local.yml",
            "environments/local.toml",
            "README.md",
        ] {
            assert!(
                paths.iter().any(|path| path.contains(expected)),
                "missing {expected}: {paths:?}"
            );
        }

        let back = import_project(&files).expect("export imports back");
        let ic = &back.collections[0];
        assert_eq!(ic.collection.name, "Demo API");

        let ping = find(ic, "Ping");
        assert_eq!(ping.method, HttpMethod::Get);
        assert_eq!(ping.url, "https://example.com/ping?a=1");
        assert_eq!(rows(&ping.params), [("a", "1", true)]);
        assert_eq!(rows(&ping.headers), [("Accept", "application/json", true)]);
        assert_eq!(ping.body_type, BodyType::None);

        let auth_group = group(&ic.groups, "04-auth");
        let login = find(ic, "Login");
        assert_eq!(login.auth_type, AuthType::Basic);
        assert_eq!(login.basic_user, "ada");
        assert_eq!(login.basic_pass, "hunter2");
        assert_eq!(login.body, "{\"u\": \"ada\"}");
        assert_eq!(login.pre_request_script, "pre();");
        assert_eq!(login.test_script, "post();");
        assert!(auth_group.requests.iter().any(|r| r.name == "Login"));

        let oauth = find(ic, "OAuth Call");
        assert_eq!(oauth.auth_type, AuthType::OAuth2);
        assert_eq!(oauth.oauth_auth_url, "https://example.com/authorize");
        assert_eq!(
            oauth.oauth_device_url,
            "https://example.com/device_authorization"
        );
        assert_eq!(oauth.oauth_revoke_url, "https://example.com/revoke");
        assert_eq!(oauth.oauth_grant, "device_code");
        assert_eq!(oauth.oauth_token_url, "https://example.com/token");
        assert_eq!(oauth.oauth_client_id, "client");
        assert_eq!(oauth.oauth_client_secret, "oauth-secret");
        assert_eq!(oauth.oauth_scopes, "read write");
        assert_eq!(oauth.oauth_access_token, "access-123");

        let form = find(ic, "Upload");
        assert_eq!(form.body_type, BodyType::FormData);
        assert_eq!(form.form_data_fields.len(), 2);
        assert_eq!(form.form_data_fields[0].value, "Report");
        assert_eq!(
            form.form_data_fields[0].mime_type.as_deref(),
            Some("text/plain")
        );
        assert_eq!(form.form_data_fields[1].field_type, FormFieldType::File);
        assert_eq!(
            form.form_data_fields[1].file_name.as_deref(),
            Some("./avatar.png")
        );
        assert!(!form.form_data_fields[1].enabled);

        let display = group(&ic.groups, "07-display-api");
        let customer = group(&display.groups, "01-customer");
        assert!(customer.requests.iter().any(|r| r.name == "Bearer Call"));
        assert_eq!(find(ic, "Bearer Call").bearer_token, "tok-secret-123");

        let env = back
            .environments
            .iter()
            .find(|env| env.name == "local")
            .expect("local environment");
        assert_eq!(env.variables["baseUrl"], "https://example.com");
        assert_eq!(env.variables["token"], "s3cret-value");
    }

    #[test]
    fn export_strips_secrets_by_default() {
        let (collection, environments) = fixture_collection();
        let files = export_project(&collection, &environments, ExportOptions::default());
        let all: String = files.iter().map(|(_, text)| text.as_str()).collect();
        for secret in [
            "hunter2",
            "tok-secret-123",
            "s3cret-value",
            "oauth-secret",
            "access-123",
        ] {
            assert!(!all.contains(secret), "secret {secret} leaked:\n{all}");
        }
        // A placeholder-only credential value names where the secret lives,
        // so it stays.
        assert!(all.contains("{{myToken}}"), "{all}");

        let back = import_project(&files).expect("stripped export imports");
        let ic = &back.collections[0];
        assert_eq!(find(ic, "Login").basic_pass, "");
        assert_eq!(find(ic, "Bearer Call").bearer_token, "");
        let env = &back.environments[0];
        assert_eq!(env.variables["token"], "");
        assert_eq!(env.variables["placeholderToken"], "{{myToken}}");
    }

    #[test]
    fn toml_environment_subset_escapes_comments_and_sections() {
        let toml = "\
# leading comment
[variables]
plain = \"value\" # trailing comment
quote = \"a\\\"b\"
slash = \"a\\\\b\"
newline = \"a\\nb\"
tabbed = \"a\\tb\"
hashy = \"a # not a comment\"

[secrets]
secretKey = \"s1\"

[other]
nope = \"x\"
";
        let variables = parse_toml_environment(toml);
        assert_eq!(variables["plain"], "value");
        assert_eq!(variables["quote"], "a\"b");
        assert_eq!(variables["slash"], "a\\b");
        assert_eq!(variables["newline"], "a\nb");
        assert_eq!(variables["tabbed"], "a\tb");
        assert_eq!(variables["hashy"], "a # not a comment");
        assert_eq!(variables["secretKey"], "s1");
        assert!(!variables.contains_key("nope"));
    }

    #[test]
    fn bruno_project_imports_requests_folders_and_environments() {
        // Bruno's current folders: a `bruno.json` manifest beside the
        // `OpenCollection` YAML tree (no `.bru` files, no root document).
        let files = vec![
            (
                "bruno.json".into(),
                r#"{"version":"1","name":"Bruno Demo","type":"collection"}"#.into(),
            ),
            (
                "04-auth/folder.yml".into(),
                "info:\n  name: 04-auth\n  type: folder\n\nrequest: {}\n".into(),
            ),
            (
                "04-auth/login.yml".into(),
                "info:\n  name: Login\n  type: http\n  seq: 1\n\nhttp:\n  method: POST\n  url: https://x.io/login\n  auth:\n    type: bearer\n    token: \"{{token}}\"\n  body:\n    type: json\n    data: |-\n      {\"u\": \"ada\"}\n".into(),
            ),
            (
                "environments/dev.yml".into(),
                "name: dev\nvariables:\n  - name: baseUrl\n    value: https://dev.example\n".into(),
            ),
        ];
        let outcome = import_project(&files).expect("imports");
        let ic = &outcome.collections[0];
        assert_eq!(ic.collection.name, "Bruno Demo");
        let folder = group(&ic.groups, "04-auth");
        let login = &folder.requests[0];
        assert_eq!(login.name, "Login");
        assert_eq!(login.method, HttpMethod::Post);
        assert_eq!(login.auth_type, AuthType::Bearer);
        assert_eq!(login.bearer_token, "{{token}}");
        assert_eq!(login.body, "{\"u\": \"ada\"}");
        let env = outcome
            .environments
            .iter()
            .find(|env| env.name == "dev")
            .expect("dev environment");
        assert_eq!(env.variables["baseUrl"], "https://dev.example");
    }

    #[test]
    fn opencollection_tree_imports_requests_folders_and_environments() {
        let files = vec![
            (
                "opencollection.yml".into(),
                "opencollection: 1.0.0\ninfo:\n  name: OC Demo\nbundled: false\n".into(),
            ),
            (
                "04-auth/folder.yml".into(),
                "info:\n  name: 04-auth\n  type: folder\n\nrequest: {}\n".into(),
            ),
            (
                "04-auth/login.yml".into(),
                "info:\n  name: Login\n  type: http\n  seq: 1\n\nhttp:\n  method: POST\n  url: \"https://x.io/login\"\n  body:\n    type: json\n    data: |-\n      {\"u\": \"ada\"}\n".into(),
            ),
            (
                "environments/local.yml".into(),
                "name: local\nvariables:\n  - name: baseUrl\n    value: https://x.io\n".into(),
            ),
        ];
        let outcome = import_project(&files).expect("imports");
        let ic = &outcome.collections[0];
        assert_eq!(ic.collection.name, "OC Demo");
        let folder = group(&ic.groups, "04-auth");
        assert_eq!(folder.requests[0].name, "Login");
        assert_eq!(folder.requests[0].body, "{\"u\": \"ada\"}");
        assert_eq!(outcome.environments[0].name, "local");
        assert_eq!(outcome.environments[0].variables["baseUrl"], "https://x.io");
    }

    #[test]
    fn legacy_bru_tree_imports_requests_folders_defaults_and_environments() {
        // A Bruno project from before OpenCollection YAML: bruno.json
        // beside .bru requests, folder.bru defaults, environments/*.bru.
        let files = vec![
            (
                "bruno.json".into(),
                r#"{"version":"1","name":"Legacy Demo","type":"collection","ignore":["node_modules"]}"#.into(),
            ),
            (
                "collection.bru".into(),
                "headers {\n  Accept: application/json\n}\n\nvars:pre-request {\n  apiVersion: v2\n}\n".into(),
            ),
            (
                "04-auth/folder.bru".into(),
                "meta {\n  name: 04-auth\n  seq: 1\n}\n\nauth:bearer {\n  token: {{token}}\n}\n".into(),
            ),
            (
                "04-auth/login.bru".into(),
                "meta {\n  name: Login\n  type: http\n  seq: 2\n}\n\npost {\n  url: {{baseUrl}}/login\n  body: json\n  auth: inherit\n}\n\nbody:json {\n  {\"u\": \"ada\"}\n}\n".into(),
            ),
            (
                "04-auth/me.bru".into(),
                "meta {\n  name: Me\n  type: http\n  seq: 1\n}\n\nget {\n  url: {{baseUrl}}/me\n  body: none\n  auth: inherit\n}\n".into(),
            ),
            (
                "environments/dev.bru".into(),
                "vars {\n  baseUrl: https://dev.example\n}\n\nvars:secret [\n  token\n]\n".into(),
            ),
        ];
        let outcome = import_project(&files).expect("imports");
        let ic = &outcome.collections[0];
        assert_eq!(ic.collection.name, "Legacy Demo");
        assert_eq!(ic.collection.variables["apiVersion"], "v2");
        let folder = group(&ic.groups, "04-auth");
        // seq orders siblings: Me (1) before Login (2).
        assert_eq!(folder.requests[0].name, "Me");
        assert_eq!(folder.requests[1].name, "Login");
        let login = &folder.requests[1];
        assert_eq!(login.auth_type, AuthType::Bearer);
        assert_eq!(login.bearer_token, "{{token}}");
        assert!(login.headers.iter().any(|h| h.key == "Accept"));
        let env = &outcome.environments[0];
        assert_eq!(env.name, "dev");
        assert_eq!(env.variables["baseUrl"], "https://dev.example");
        assert!(env.var_meta["token"].secret);
    }

    #[test]
    fn collection_variables_round_trip_through_the_opencollection_root() {
        let mut collection = Collection::new("Vars".to_owned());
        collection
            .variables
            .insert("host".into(), "https://api.example".into());
        collection
            .variable_descriptions
            .insert("host".into(), "the API host".into());
        let imported = ImportedCollection {
            collection,
            requests: Vec::new(),
            groups: Vec::new(),
        };
        let files = export_opencollection_tree(&imported, &[], ExportOptions::default());
        let root = &files
            .iter()
            .find(|(path, _)| path == "opencollection.yml")
            .expect("root")
            .1;
        assert!(root.contains("host"), "{root}");
        assert!(root.contains("the API host"), "{root}");
        assert!(!root.contains("id:"), "no id in the file: {root}");
    }

    /// The two-way Bruno contract: a folder in Bruno's own
    /// `OpenCollection` shape opens here, is edited and saved, and the
    /// files stay plain `OpenCollection` YAML — same structure Bruno
    /// writes, no Nyawit-only fields, no ids — so Bruno opens the
    /// result unchanged, and this importer reads it back identically.
    #[test]
    #[allow(clippy::too_many_lines, clippy::items_after_statements)]
    fn a_bruno_folder_round_trips_as_plain_opencollection_yaml() {
        let bruno_files: Vec<(String, String)> = [
            (
                "opencollection.yml",
                "opencollection: 1.0.0\ninfo:\n  name: Shop API\nbundled: false\nextensions: {}\nrequest:\n  variables:\n    - name: version\n      value: v1\n      description: API version\n",
            ),
            (
                "users/folder.yml",
                "info:\n  name: Users\n  type: folder\nrequest: {}\n",
            ),
            (
                "users/list-users.yml",
                "info:\n  name: List Users\n  type: http\n  seq: 1\nhttp:\n  method: GET\n  url: '{{baseUrl}}/users'\n  headers:\n    - name: Accept\n      value: application/json\n  auth:\n    type: bearer\n    token: '{{token}}'\nexamples:\n  - name: Success\n    description: ok case\n    request:\n      url: https://dev.example/users\n      method: GET\n    response:\n      status: 200\n      statusText: OK\n      headers:\n        - name: content-type\n          value: application/json\n      body:\n        type: json\n        data: '[{\"id\":1}]'\n",
            ),
            (
                "environments/dev.yml",
                "name: dev\nvariables:\n  - name: baseUrl\n    value: https://dev.example\n    description: dev host\n  - name: token\n    secret: true\n  - name: debug\n    value: 'true'\n    enabled: false\n",
            ),
        ]
        .into_iter()
        .map(|(path, text)| (path.to_owned(), text.to_owned()))
        .collect();
        let outcome = import_project(&bruno_files).expect("Bruno folder imports");
        let mut collection = outcome.collections.into_iter().next().unwrap();
        assert_eq!(collection.collection.name, "Shop API");
        assert_eq!(collection.collection.variables["version"], "v1");
        // Edit like the app would: rename + retarget the request.
        let request = &mut collection.groups[0].requests[0];
        request.name = "List All Users".to_owned();
        request.url = "{{baseUrl}}/v1/users".to_owned();

        let files = export_opencollection_tree(
            &collection,
            &outcome.environments,
            ExportOptions::default(),
        );
        let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "environments/dev.yml",
                "opencollection.yml",
                "users/folder.yml",
                "users/list-all-users.yml",
            ],
            "structure identical to Bruno's"
        );
        // Every key in every file is an OpenCollection key: nothing
        // Nyawit-only, and no id anywhere.
        const ALLOWED: &[&str] = &[
            "opencollection",
            "info",
            "name",
            "type",
            "seq",
            "bundled",
            "extensions",
            "request",
            "variables",
            "value",
            "description",
            "secret",
            "disabled",
            "enabled",
            "http",
            "method",
            "url",
            "params",
            "headers",
            "body",
            "auth",
            "data",
            "runtime",
            "scripts",
            "code",
            "settings",
            "timeout",
            "token",
            "username",
            "password",
            "key",
            "placement",
            "grantType",
            "authorizationUrl",
            "accessTokenUrl",
            "clientId",
            "clientSecret",
            "scope",
            "accessToken",
            "refreshToken",
            "expiresAt",
            "subject",
            "algorithm",
            "contentType",
            "extends",
            "docs",
            "items",
            "config",
            "environments",
            "forwardAuthorizationHeader",
            "maxRedirects",
            "followRedirects",
            "encodeUrl",
            "ignore",
            "bruno",
            "statusText",
            "status",
            "response",
            "examples",
        ];
        fn check_keys(value: &serde_yaml_bw::Value, path: &str) {
            match value {
                serde_yaml_bw::Value::Mapping(map) => {
                    for (key, item) in map {
                        let key = key.as_str().expect("string keys");
                        assert!(
                            ALLOWED.contains(&key),
                            "{path}: key {key} is outside the OpenCollection schema"
                        );
                        check_keys(item, path);
                    }
                }
                serde_yaml_bw::Value::Sequence(items) => {
                    for item in &items.elements {
                        check_keys(item, path);
                    }
                }
                _ => {}
            }
        }
        for (path, text) in &files {
            let value: serde_yaml_bw::Value = serde_yaml_bw::from_str(text).expect("valid YAML");
            check_keys(&value, path);
            assert!(!text.contains("nyawit"), "{path} mentions Nyawit: {text}");
        }
        // And it reads back as the edited collection.
        let back = import_project(&files).expect("saved folder re-imports");
        let ic = &back.collections[0];
        assert_eq!(ic.collection.variables["version"], "v1");
        assert_eq!(
            ic.collection.variable_descriptions["version"],
            "API version"
        );
        let request = find(ic, "List All Users");
        assert_eq!(request.url, "{{baseUrl}}/v1/users");
        assert_eq!(request.auth_type, AuthType::Bearer);
        assert_eq!(request.examples.len(), 1, "saved example survives");
        assert_eq!(request.examples[0].name, "Success");
        assert_eq!(request.examples[0].description, "ok case");
        assert_eq!(request.examples[0].response.status, 200);
        assert_eq!(request.examples[0].response.body, "[{\"id\":1}]");
        let env = &back.environments[0];
        assert_eq!(env.variables["baseUrl"], "https://dev.example");
        assert_eq!(
            env.var_meta["baseUrl"].description.as_deref(),
            Some("dev host")
        );
        assert!(env.var_meta["token"].secret);
        assert!(!env.var_meta["debug"].enabled);
    }

    #[test]
    fn case_colliding_and_reserved_group_names_export_to_distinct_folders() {
        let files: Vec<(String, String)> = [
            (
                "opencollection.yml",
                "opencollection: 1.0.0\ninfo:\n  name: Collide\n",
            ),
            (
                "Auth/folder.yml",
                "info:\n  name: Auth\n  type: folder\nrequest: {}\n",
            ),
            (
                "Auth/login.yml",
                "info:\n  name: Login\n  type: http\nhttp:\n  method: GET\n  url: https://example.com/login\n",
            ),
            (
                "auth/folder.yml",
                "info:\n  name: auth\n  type: folder\nrequest: {}\n",
            ),
            (
                "auth/token.yml",
                "info:\n  name: Token\n  type: http\nhttp:\n  method: GET\n  url: https://example.com/token\n",
            ),
        ]
        .into_iter()
        .map(|(path, text)| (path.to_owned(), text.to_owned()))
        .collect();
        let outcome = import_project(&files).expect("imports");
        let collection = outcome.collections.into_iter().next().unwrap();
        let exported = export_opencollection_tree(&collection, &[], ExportOptions::default());
        let paths: Vec<String> = exported.iter().map(|(path, _)| path.clone()).collect();
        let lowered: Vec<String> = paths.iter().map(|p| p.to_ascii_lowercase()).collect();
        let unique: std::collections::HashSet<&String> = lowered.iter().collect();
        assert_eq!(unique.len(), lowered.len(), "no case collisions: {paths:?}");
        assert!(
            paths.iter().filter(|p| p.ends_with("login.yml")).count() == 1
                && paths.iter().filter(|p| p.ends_with("token.yml")).count() == 1,
            "{paths:?}"
        );
    }
}
