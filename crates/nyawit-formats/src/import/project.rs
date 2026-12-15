//! Whole project folders in and out: Nyawit API's native folder format
//! (`nyawit.collection.json` plus `requests/*.nyawit.json`), a Bruno project
//! (`.bru` tree), and an `OpenCollection` YAML tree.
//!
//! The app walks the folder and hands the files over as `(relative path,
//! text)` pairs in walk order; nothing here touches the filesystem. Import
//! detects the layout by its root marker file. Export writes the native
//! files, the mirrored `OpenCollection` tree, `environments/` in YAML and
//! TOML, and a `README.md`.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};

use nyawit_core::domain::{
    collection::{Collection, SavedRequest},
    environment::AppEnvironment,
    group::{ImportedCollection, ImportedGroup},
    request::{
        ApiKeyLocation, AuthType, BodyType, FormField, FormFieldType, HttpMethod, KeyValue,
        reconcile_url_params,
    },
};
use nyawit_core::secrets::{is_credential_name, is_secret_value};

use super::{ExportOptions, ImportOutcome, bruno, yaml};

/// Root marker files, in detection order.
const MARKERS: [&str; 4] = [
    "nyawit.collection.json",
    "bruno.json",
    "collection.bru",
    "opencollection.yml",
];

/// Import a whole project folder given as `(path, text)` pairs in walk
/// order. Detection, in order: a native `nyawit.collection.json`, a Bruno
/// `bruno.json`/`collection.bru`, or an `OpenCollection` `opencollection.yml`.
/// A file that doesn't parse is skipped with a warning; a folder from which
/// no request at all imports is an error.
pub fn import_project(files: &[(String, String)]) -> Result<ImportOutcome, String> {
    let files = relative_files(files);
    if files
        .iter()
        .any(|(path, _)| path == "nyawit.collection.json")
    {
        import_native(&files)
    } else if files
        .iter()
        .any(|(path, _)| path == "bruno.json" || path == "collection.bru")
    {
        import_bruno_project(&files)
    } else if files.iter().any(|(path, _)| path == "opencollection.yml") {
        import_opencollection_project(&files)
    } else {
        Err("no nyawit.collection.json, bruno.json/collection.bru, or opencollection.yml found in the folder".to_owned())
    }
}

/// Export `collection` (with `environments`) as a project folder: native
/// `nyawit.collection.json` + `requests/*.nyawit.json`, the mirrored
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

    let manifest = json!({
        "schema_version": "1.0",
        "id": collection.collection.id,
        "name": collection.collection.name,
        "description": "",
    });
    insert_file(
        &mut files,
        "nyawit.collection.json".to_owned(),
        pretty_json(&manifest),
    );

    let mut flat: Vec<(Vec<String>, &SavedRequest)> = Vec::new();
    collect_flat(&collection.requests, &collection.groups, &[], &mut flat);
    for (segments, request) in flat {
        let folder = segments.join("/");
        let path = format!(
            "requests/{}-{}.nyawit.json",
            native_slug(&request.name),
            short_id(&request.id)
        );
        insert_file(&mut files, path, native_request_json(request, &folder));
    }

    let root = json!({
        "opencollection": "1.0.0",
        "info": { "name": collection.collection.name },
        "bundled": false,
        "extensions": {},
    });
    insert_file(
        &mut files,
        "opencollection.yml".to_owned(),
        serde_yaml::to_string(&root).expect("plain data always serializes"),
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
                sort_order: i64::try_from(groups.len()).unwrap_or(i64::MAX),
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
/// holding only a `folder.bru`/`folder.yml`) survive the import too.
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
                    sort_order: i64::try_from(groups.len()).unwrap_or(i64::MAX),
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
    }
}

/// Variables declared beside requests (a `.bru` request's `vars`, a YAML
/// request's defaults) merged into one environment named `name`.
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
    let manifest_text = &files
        .iter()
        .find(|(path, _)| path == "nyawit.collection.json")
        .expect("detection found the manifest")
        .1;
    let manifest: Value = serde_json::from_str(manifest_text)
        .map_err(|e| format!("nyawit.collection.json is not valid JSON: {e}"))?;
    let name = field_text(&manifest, "name");
    let name = if name.trim().is_empty() {
        "Imported from Nyawit API".to_owned()
    } else {
        name
    };
    // The manifest's id is ignored: the imported collection is a new one,
    // as with every other importer.
    let collection = Collection::new(name);

    let mut root_requests: Vec<SavedRequest> = Vec::new();
    let mut root_groups: Vec<ImportedGroup> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut assertions = 0usize;
    let mut docs = 0usize;

    for (path, text) in files {
        if !path.starts_with("requests/") || !path.ends_with(".nyawit.json") {
            continue;
        }
        match parse_native_request(text, &collection.id) {
            Ok(parsed) => {
                assertions += parsed.assertions;
                docs += parsed.docs;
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
    if assertions + docs > 0 {
        warnings.push(format!(
            "{assertions} assertions and {docs} docs couldn't be imported because Nyawit API requests can't store them"
        ));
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
    docs: usize,
    warnings: Vec<String>,
}

#[allow(clippy::too_many_lines)]
fn parse_native_request(text: &str, collection_id: &str) -> Result<ParsedNative, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
    if !root.is_object() {
        return Err("a Nyawit request file is a JSON object".to_owned());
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

    let assertions = root
        .get("assertions")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let docs = if field_text(&root, "docs").trim().is_empty() {
        0
    } else {
        1
    };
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
        docs,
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
            req.body_type = BodyType::Json;
            req.body = content;
        }
        "text" => {
            req.body_type = BodyType::Text;
            req.body = content;
        }
        "graphql" => {
            req.body_type = BodyType::GraphQL;
            req.body = content;
            let variables = body.get("variables").or_else(|| body.get("graphql_variables"));
            req.graphql_variables = variables.map_or_else(String::new, text_of);
        }
        "form" => {
            req.body_type = BodyType::FormData;
            req.body = String::new();
            req.form_data_fields = parse_form_fields(body.get("fields"));
        }
        other => warnings.push(format!(
            "\"{name}\" has a {other} body, which Nyawit API can't send, so it was imported without a body"
        )),
    }
}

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
            req.oauth_client_id = text("client_id");
            req.oauth_client_secret = text("client_secret");
            req.oauth_scopes = scopes_text(auth.get("scopes"));
            req.oauth_access_token = first_text(auth, &["access_token", "accessToken", "token"]);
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

// ── Bruno project ─────────────────────────────────────────────────────────────

#[allow(clippy::too_many_lines)]
fn import_bruno_project(files: &[(String, String)]) -> Result<ImportOutcome, String> {
    let name = bruno_project_name(files);
    let collection = Collection::new(name);

    let mut root_requests: Vec<SavedRequest> = Vec::new();
    let mut root_groups: Vec<ImportedGroup> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut request_variables: HashMap<String, String> = HashMap::new();

    for (path, _) in files {
        if basename(path) == "folder.bru" {
            let segments = path_segments(parent_dir(path));
            ensure_groups(&mut root_groups, &collection.id, &segments);
        }
    }

    let defaults: Vec<&String> = files
        .iter()
        .map(|(path, _)| path)
        .filter(|path| matches!(basename(path), "collection.bru" | "folder.bru"))
        .collect();
    let defaults_with_auth = files
        .iter()
        .filter(|(path, text)| {
            matches!(basename(path), "collection.bru" | "folder.bru")
                && declares_auth_or_headers(text)
        })
        .count();

    for (path, text) in files {
        if !path.ends_with(".bru") || path.starts_with("environments/") {
            continue;
        }
        if matches!(basename(path), "collection.bru" | "folder.bru") {
            continue;
        }
        match bruno::import_bru(text) {
            Ok(outcome) => {
                warnings.extend(outcome.warnings);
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
                for (segments, mut request) in items {
                    request.collection_id.clone_from(&collection.id);
                    insert_request(
                        &mut root_groups,
                        &mut root_requests,
                        &collection.id,
                        &segments,
                        request,
                    );
                }
            }
            Err(e) => warnings.push(format!("skipped {path}: {e}")),
        }
    }

    let mut environments: Vec<AppEnvironment> = Vec::new();
    for (path, text) in files {
        if !path.starts_with("environments/") || !path.ends_with(".bru") {
            continue;
        }
        match bruno::import_bru(text) {
            Ok(outcome) => {
                warnings.extend(outcome.warnings);
                for mut env in outcome.environments {
                    if env.name == "Imported from Bruno" {
                        env.name = file_stem(path);
                    }
                    env.is_active = false;
                    environments.push(env);
                }
            }
            Err(e) => warnings.push(format!("skipped {path}: {e}")),
        }
    }
    merged_environment(
        &mut environments,
        &collection.name.clone(),
        request_variables,
    );

    if defaults_with_auth > 0 {
        warnings.push(format!(
            "{defaults_with_auth} of {} collection/folder defaults files (collection.bru/folder.bru) declare auth or headers, which weren't applied to the requests beside them",
            defaults.len()
        ));
    }
    if count_requests(&root_requests, &root_groups) == 0 {
        return Err("the Bruno project folder holds no importable .bru requests".to_owned());
    }
    Ok(outcome(
        collection,
        root_requests,
        root_groups,
        environments,
        warnings,
    ))
}

fn bruno_project_name(files: &[(String, String)]) -> String {
    for (path, text) in files {
        if path == "bruno.json"
            && let Ok(manifest) = serde_json::from_str::<Value>(text)
        {
            let name = field_text(&manifest, "name");
            if !name.trim().is_empty() {
                return name;
            }
        }
    }
    for (path, text) in files {
        if path == "collection.bru" {
            for line in text.lines() {
                let line = line.trim();
                if let Some(name) = line.strip_prefix("name:") {
                    let name = name.trim();
                    if !name.is_empty() {
                        return name.to_owned();
                    }
                }
            }
        }
    }
    "Imported from Bruno".to_owned()
}

fn declares_auth_or_headers(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        ["auth", "headers"].iter().any(|block| {
            line.strip_prefix(block).is_some_and(|rest| {
                rest.starts_with(':') || rest.starts_with('{') || rest.starts_with(' ')
            })
        })
    })
}

// ── OpenCollection tree ───────────────────────────────────────────────────────

fn import_opencollection_project(files: &[(String, String)]) -> Result<ImportOutcome, String> {
    let root_text = &files
        .iter()
        .find(|(path, _)| path == "opencollection.yml")
        .expect("detection found the root")
        .1;
    let name = yaml::to_json(root_text).map_or_else(
        |_| "Imported from Bruno".to_owned(),
        |root| {
            let name = root
                .get("info")
                .map_or_else(String::new, |info| field_text(info, "name"));
            if name.trim().is_empty() {
                "Imported from Bruno".to_owned()
            } else {
                name
            }
        },
    );
    let collection = Collection::new(name);

    let mut root_requests: Vec<SavedRequest> = Vec::new();
    let mut root_groups: Vec<ImportedGroup> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut request_variables: HashMap<String, String> = HashMap::new();

    for (path, _) in files {
        if basename(path) == "folder.yml" || basename(path) == "folder.yaml" {
            let segments = path_segments(parent_dir(path));
            ensure_groups(&mut root_groups, &collection.id, &segments);
        }
    }

    for (path, text) in files {
        let is_yaml = path.ends_with(".yml") || path.ends_with(".yaml");
        if !is_yaml
            || path == "opencollection.yml"
            || path.starts_with("environments/")
            || matches!(basename(path), "folder.yml" | "folder.yaml")
        {
            continue;
        }
        match bruno::import_yaml(text) {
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
                    insert_request(
                        &mut root_groups,
                        &mut root_requests,
                        &collection.id,
                        &segments,
                        request,
                    );
                }
            }
            Err(e) => warnings.push(format!("skipped {path}: {e}")),
        }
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

fn pretty_json(value: &Value) -> String {
    format!(
        "{}\n",
        serde_json::to_string_pretty(value).expect("plain data always serializes")
    )
}

fn insert_file(files: &mut BTreeMap<String, String>, path: String, content: String) {
    use std::collections::btree_map::Entry;
    let (stem, extension) = match path.rsplit_once('.') {
        Some((stem, extension)) => (stem.to_owned(), extension.to_owned()),
        None => (path.clone(), String::new()),
    };
    if let Entry::Vacant(slot) = files.entry(path) {
        slot.insert(content);
        return;
    }
    for n in 2_u32.. {
        let candidate = if extension.is_empty() {
            format!("{stem}-{n}")
        } else {
            format!("{stem}-{n}.{extension}")
        };
        if let Entry::Vacant(slot) = files.entry(candidate) {
            slot.insert(content);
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

fn native_request_json(request: &SavedRequest, folder: &str) -> String {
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
        "assertions": [],
        "options": {
            "timeout_ms": request.timeout_ms.unwrap_or(30_000),
            "follow_redirects": true,
            "verify_tls": true,
        },
        "docs": "",
        "pre_request_script": request.pre_request_script,
        "post_response_script": request.test_script,
        "folder": folder,
    });
    pretty_json(&value)
}

fn native_body_value(request: &SavedRequest) -> Value {
    match request.body_type {
        BodyType::None => json!({ "kind": "none" }),
        BodyType::Json => json!({ "kind": "json", "content": request.body }),
        BodyType::Text => json!({ "kind": "text", "content": request.body }),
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
        BodyType::FormData => {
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
                    if let Some(mime_type) = &field.mime_type {
                        row["mime_type"] = json!(mime_type);
                    }
                    if let Some(file_data) = &field.file_data {
                        row["file_data"] = json!(file_data);
                    }
                    row
                })
                .collect();
            json!({ "kind": "form", "content": "", "fields": fields })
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
            "token_url": request.oauth_token_url,
            "client_id": request.oauth_client_id,
            "client_secret": request.oauth_client_secret,
            "scopes": request.oauth_scopes,
            "access_token": request.oauth_access_token,
        }),
        AuthType::JwtUser => json!({
            "kind": "jwt",
            "secret": request.jwt_secret,
            "subject": request.jwt_subject,
        }),
        AuthType::Cookie => json!({ "kind": "cookie", "value": request.cookie_string }),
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
    for (seq, group, request) in bruno::ordered(groups, requests) {
        if let Some(group) = group {
            let dir = format!("{prefix}{}/", bruno::slug(&group.name));
            let folder = json!({
                "info": { "name": group.name, "type": "folder" },
                "request": {},
            });
            insert_file(
                files,
                format!("{dir}folder.yml"),
                serde_yaml::to_string(&folder).expect("plain data always serializes"),
            );
            opencollection_files(files, &group.groups, &group.requests, &dir);
        } else if let Some(request) = request {
            let value = bruno::yaml_request(request, seq);
            insert_file(
                files,
                format!("{prefix}{}.yml", bruno::slug(&request.name)),
                serde_yaml::to_string(&value).expect("plain data always serializes"),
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
    let value = json!({
        "name": env.name,
        "variables": effective_variables(env, options)
            .into_iter()
            .map(|(name, value)| json!({ "name": name, "value": value, "description": "" }))
            .collect::<Vec<_>>(),
    });
    serde_yaml::to_string(&value).expect("plain data always serializes")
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

    /// End-to-end check against a real project folder on disk (the Kasir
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
            total >= 30,
            "expected the reference requests, got {total}: {:?}",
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
        r#"{"schema_version":"1.0","id":"ignored-id","name":"Kasir","description":""}"#;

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
        assert_eq!(ic.collection.name, "Kasir");
        assert_ne!(ic.collection.id, "ignored-id");

        let login = find(ic, "Login");
        assert_eq!(login.method, HttpMethod::Post);
        assert_eq!(login.auth_type, AuthType::Bearer);
        assert_eq!(login.bearer_token, "{{token}}");
        assert_eq!(login.body_type, BodyType::Json);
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

        // One aggregate warning for everything assertions/docs lost, and a
        // per-file warning for the broken request.
        let aggregate: Vec<&String> = outcome
            .warnings
            .iter()
            .filter(|w| w.contains("assertions and"))
            .collect();
        assert_eq!(aggregate.len(), 1, "{:?}", outcome.warnings);
        assert!(
            aggregate[0].contains("3 assertions and 2 docs"),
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

    #[test]
    fn a_folder_without_a_marker_is_an_error() {
        let err = import_project(&[("readme.txt".into(), "hi".into())]).unwrap_err();
        assert!(
            err.contains(
                "no nyawit.collection.json, bruno.json/collection.bru, or opencollection.yml found"
            ),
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
        login.body_type = BodyType::Json;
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
            sort_order: 0,
            requests: vec![bearer],
            groups: Vec::new(),
        };
        let groups = vec![
            ImportedGroup {
                id: "g-auth".to_owned(),
                parent_id: collection.id.clone(),
                parent_is_collection: true,
                name: "04-auth".to_owned(),
                sort_order: 0,
                requests: vec![login, oauth, form],
                groups: Vec::new(),
            },
            ImportedGroup {
                id: "g-display".to_owned(),
                parent_id: collection.id.clone(),
                parent_is_collection: true,
                name: "07-display-api".to_owned(),
                sort_order: 1,
                requests: Vec::new(),
                groups: vec![customer],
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
            "nyawit.collection.json",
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
        let files = vec![
            (
                "bruno.json".into(),
                r#"{"version":"1","name":"Bruno Demo","type":"collection"}"#.into(),
            ),
            (
                "collection.bru".into(),
                "auth:bearer {\n  token: x\n}\n\nheaders {\n  X-A: 1\n}\n".into(),
            ),
            (
                "04-auth/folder.bru".into(),
                "meta {\n  name: Auth\n  seq: 1\n}\n".into(),
            ),
            (
                "04-auth/login.bru".into(),
                "meta {\n  name: Login\n  type: http\n  seq: 1\n}\n\npost {\n  url: https://x.io/login\n  body: json\n  auth: bearer\n}\n\nauth:bearer {\n  token: {{token}}\n}\n\nbody:json {\n  {\"u\": \"ada\"}\n}\n".into(),
            ),
            (
                "environments/dev.bru".into(),
                "vars {\n  baseUrl: https://dev.example\n}\n".into(),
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
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains("defaults files")),
            "{:?}",
            outcome.warnings
        );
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
}
