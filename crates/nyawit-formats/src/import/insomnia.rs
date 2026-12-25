//! Insomnia v4 workspace exports (the `*_workspace.json` files Insomnia's
//! "Export Workspace" writes), as collections, folders, environments and
//! requests.
//!
//! An export is a flat `resources` list rather than a tree: every request and
//! folder names its parent by id, so the collection tree is rebuilt here.
//! Descriptions land in `docs` with the first line as the short
//! `description`, a cookie jar's cookies go to the app's persistent
//! jar, and the per-request redirect/encode settings map onto the
//! request's network settings. What Insomnia can hold that Nyawit API
//! can't — API specs, unit tests — becomes a warning rather than
//! vanishing silently. (Insomnia exports hold no saved response
//! examples, so there are none to carry.)

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use nyawit_core::domain::{
    collection::{Collection, SavedRequest},
    environment::AppEnvironment,
    group::{ImportedCollection, ImportedGroup},
    request::{
        ApiKeyLocation, AuthType, BodyType, FormField, FormFieldType, HttpMethod, KeyValue,
        RawBodyType, sync_params_from_url,
    },
};

use super::{Confidence, ImportOutcome};

/// The resource types that become something in a collection. Every other
/// type is counted and warned about once, so one export doesn't fill the
/// warning list with hundreds of the same message.
const REQUEST: &str = "request";
const FOLDER: &str = "request_group";

/// An Insomnia v4 export, as a collection per workspace and an inactive
/// environment per environment resource.
pub fn import(json: &str) -> Result<ImportOutcome, String> {
    let file: Value =
        serde_json::from_str(json).map_err(|e| format!("Invalid Insomnia JSON: {e}"))?;
    if file.get("_type").and_then(Value::as_str) != Some("export") {
        return Err("not an Insomnia export (missing \"_type\": \"export\")".into());
    }
    if let Some(format) = file.get("__export_format").and_then(Value::as_i64)
        && format != 4
    {
        return Err(format!(
            "Insomnia export format {format} is not supported; expected 4"
        ));
    }
    let resources = file
        .get("resources")
        .and_then(Value::as_array)
        .ok_or("missing 'resources'")?;
    let workspaces: Vec<&Value> = resources
        .iter()
        .filter(|r| kind(r) == Some("workspace"))
        .collect();
    if workspaces.is_empty() {
        return Err("no workspace resource found in Insomnia export".into());
    }

    let mut warnings = Vec::new();
    warn_skipped(resources, &mut warnings);
    let environments = import_environments(resources);
    let mut collections = Vec::with_capacity(workspaces.len());
    for workspace in workspaces {
        let id = id_of(workspace);
        let mut collection = Collection::new(
            text_field(workspace, "name")
                .unwrap_or_else(|| "Imported Insomnia Workspace".to_owned()),
        );
        (collection.description, collection.docs) =
            split_description(text_field(workspace, "description").as_deref());
        let mut importer = Importer {
            collection_id: collection.id.clone(),
            resources,
            warnings: &mut warnings,
        };
        let (requests, groups) = importer.children(id, None, &Auth::None);
        collections.push(ImportedCollection {
            collection,
            requests,
            groups,
        });
    }
    if collections.iter().all(|c| c.all_requests().is_empty()) {
        return Err("no requests found in Insomnia export".into());
    }
    Ok(ImportOutcome {
        collections,
        environments,
        warnings,
        cookies: import_cookies(resources),
        ..ImportOutcome::default()
    })
}

/// How sure a file is to be an Insomnia export, from its first few KB.
pub fn sniff(head: &str) -> Confidence {
    let resources = head.contains("\"resources\"") || head.contains("resources:");
    let signature = head.contains("\"__export_format\"")
        || head.contains("\"_type\": \"export\"")
        || head.contains("\"_type\":\"export\"");
    if resources && signature {
        Confidence::Certain
    } else if resources && head.contains("\"_type\"") {
        Confidence::Possible
    } else {
        Confidence::No
    }
}

// ── Resources ─────────────────────────────────────────────────────────────────

fn kind(resource: &Value) -> Option<&str> {
    resource.get("_type").and_then(Value::as_str)
}

fn id_of(resource: &Value) -> &str {
    resource
        .get("_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn text_field(resource: &Value, key: &str) -> Option<String> {
    resource.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn bool_field(resource: &Value, key: &str) -> bool {
    resource.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// A value as text: numbers and booleans in their JSON spelling, `null` as
/// nothing.
fn value_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

/// A resource belongs to `parent_id` when it names that parent, or, for a
/// workspace, when it has no parent but names the workspace explicitly.
fn in_parent(resource: &Value, parent_id: &str, is_workspace: bool) -> bool {
    match resource.get("parentId").and_then(Value::as_str) {
        Some(parent) => parent == parent_id,
        None => {
            is_workspace
                && resource
                    .get("workspaceId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id == parent_id)
        }
    }
}

fn warn_skipped(resources: &[Value], warnings: &mut Vec<String>) {
    let mut skipped: BTreeMap<&str, usize> = BTreeMap::new();
    for resource in resources {
        match kind(resource) {
            None | Some("workspace" | "environment" | "cookie_jar" | FOLDER | REQUEST) => {}
            Some(other) => *skipped.entry(other).or_default() += 1,
        }
    }
    for (kind, count) in skipped {
        let (plural, they) = if count == 1 {
            ("", "it")
        } else {
            ("s", "they")
        };
        warnings.push(format!(
            "{count} Insomnia {kind} resource{plural} can't be imported, so {they} were skipped"
        ));
    }
}

/// Every environment's `data` map becomes an inactive environment. An empty
/// one is left out: there is nothing to keep.
fn import_environments(resources: &[Value]) -> Vec<AppEnvironment> {
    resources
        .iter()
        .filter(|r| kind(r) == Some("environment"))
        .filter_map(|r| {
            let variables: HashMap<String, String> = r
                .get("data")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(key, value)| (key.clone(), value_text(Some(value))))
                .collect();
            (!variables.is_empty()).then(|| AppEnvironment {
                id: uuid::Uuid::new_v4().to_string(),
                name: text_field(r, "name").unwrap_or("Base Environment".to_owned()),
                variables,
                is_active: false,
                var_meta: Default::default(),
                extends: None,
            })
        })
        .collect()
}

// ── Import ────────────────────────────────────────────────────────────────────

struct Importer<'a> {
    collection_id: String,
    /// The whole export: children are found by `parentId`, not by nesting.
    resources: &'a [Value],
    warnings: &'a mut Vec<String>,
}

impl Importer<'_> {
    /// The direct children of a workspace or folder, in export order. Both
    /// share one sequence so folders and requests stay interleaved.
    fn children(
        &mut self,
        parent_id: &str,
        group_id: Option<&str>,
        inherited: &Auth,
    ) -> (Vec<SavedRequest>, Vec<ImportedGroup>) {
        let is_workspace = group_id.is_none();
        let resources = self.resources;
        let mut requests = Vec::new();
        let mut groups = Vec::new();
        for (order, resource) in (0_i64..).zip(resources) {
            if !in_parent(resource, parent_id, is_workspace) {
                continue;
            }
            match kind(resource) {
                Some(REQUEST) => requests.push(self.request(resource, group_id, order, inherited)),
                Some(FOLDER) => groups.push(self.folder(resource, parent_id, order, inherited)),
                _ => {}
            }
        }
        (requests, groups)
    }

    fn folder(
        &mut self,
        resource: &Value,
        parent_id: &str,
        sort_order: i64,
        inherited: &Auth,
    ) -> ImportedGroup {
        let id = uuid::Uuid::new_v4().to_string();
        let auth = auth_of(
            resource.get("authentication"),
            Some(inherited),
            "folder",
            self.warnings,
        );
        let (requests, groups) = self.children(
            resource.get("_id").and_then(Value::as_str).unwrap_or(""),
            Some(&id),
            &auth,
        );
        let defaults = {
            let mut probe = SavedRequest::new_in(String::new(), String::new());
            auth.clone().apply_to(&mut probe);
            nyawit_core::domain::collection::CollectionDefaults {
                auth: nyawit_core::domain::collection::AuthDefaults::from_request(&probe),
                ..Default::default()
            }
        };
        ImportedGroup {
            parent_id: parent_id.to_owned(),
            parent_is_collection: false,
            name: text_field(resource, "name").unwrap_or("Untitled folder".to_owned()),
            display_name: String::new(),
            sort_order,
            docs: split_description(text_field(resource, "description").as_deref()).1,
            description: split_description(text_field(resource, "description").as_deref()).0,
            tags: Vec::new(),
            defaults,
            requests,
            groups,
            id,
        }
    }

    fn request(
        &mut self,
        resource: &Value,
        group_id: Option<&str>,
        sort_order: i64,
        inherited: &Auth,
    ) -> SavedRequest {
        let name = text_field(resource, "name").unwrap_or("Untitled".to_owned());
        let mut req = SavedRequest::new_in_group(
            self.collection_id.clone(),
            group_id.map(str::to_owned),
            name.clone(),
            sort_order,
        );
        req.method = match text_field(resource, "method").map(|m| m.parse()) {
            None => HttpMethod::Get,
            Some(Ok(method)) => method,
            Some(Err(_)) => {
                self.warnings.push(format!(
                    "\"{name}\" uses {}, which Nyawit API can't send, so it was imported as GET",
                    text_field(resource, "method").unwrap_or_default()
                ));
                HttpMethod::Get
            }
        };
        (req.url, req.params) = url_and_params(resource);
        req.headers = headers(resource);
        let (body, body_type, fields, variables) = body_of(resource);
        req.body = body;
        req.body_type = body_type;
        req.form_data_fields = fields;
        req.graphql_variables = variables;
        auth_of(
            resource.get("authentication"),
            Some(inherited),
            &name,
            self.warnings,
        )
        .apply_to(&mut req);
        (req.description, req.docs) =
            split_description(text_field(resource, "description").as_deref());
        match text_field(resource, "settingFollowRedirects").as_deref() {
            Some("on") => req.network.follow_redirects = true,
            Some("off") => req.network.follow_redirects = false,
            _ => {}
        }
        if let Some(encode) = resource.get("settingEncodeUrl").and_then(Value::as_bool) {
            req.network.encode_url = encode;
        }
        req
    }
}

/// The URL and its query table. Insomnia keeps a query both in `url` and in a
/// `parameters` list: when the list is there it wins, and the URL's own
/// query is dropped so nothing is sent twice.
fn url_and_params(resource: &Value) -> (String, Vec<KeyValue>) {
    let raw = text_field(resource, "url").unwrap_or_default();
    match resource.get("parameters").and_then(Value::as_array) {
        Some(list) => {
            let params = list
                .iter()
                .map(|p| {
                    key_value(
                        &text_field(p, "name").unwrap_or_default(),
                        &value_text(p.get("value")),
                        bool_field(p, "disabled"),
                    )
                })
                .filter(|p| !p.key.is_empty())
                .collect();
            (strip_query(&raw), params)
        }
        None => (strip_query(&raw), sync_params_from_url(&raw, &[])),
    }
}

fn strip_query(url: &str) -> String {
    url.find('?')
        .map_or_else(|| url.to_owned(), |i| url[..i].to_owned())
}

fn key_value(key: &str, value: &str, disabled: bool) -> KeyValue {
    KeyValue {
        id: uuid::Uuid::new_v4().to_string(),
        key: key.to_owned(),
        value: value.to_owned(),
        enabled: !disabled,
    }
}

fn headers(resource: &Value) -> Vec<KeyValue> {
    resource
        .get("headers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|h| {
            (
                text_field(h, "name").unwrap_or_default(),
                value_text(h.get("value")),
                bool_field(h, "disabled"),
            )
        })
        .filter(|(key, _, _)| !key.is_empty())
        .map(|(key, value, disabled)| key_value(&key, &value, disabled))
        .collect()
}

/// `(body, body type, form fields, GraphQL variables)`.
fn body_of(resource: &Value) -> (String, BodyType, Vec<FormField>, String) {
    let Some(body) = resource.get("body").filter(|b| b.is_object()) else {
        return (String::new(), BodyType::None, Vec::new(), String::new());
    };
    let mime = text_field(body, "mimeType")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if mime.is_empty() {
        return (String::new(), BodyType::None, Vec::new(), String::new());
    }
    let text = text_field(body, "text").unwrap_or_default();
    let fields = body.get("params").and_then(Value::as_array);
    if mime.contains("graphql") {
        (text, BodyType::GraphQL, Vec::new(), String::new())
    } else if mime.contains("json") {
        (
            text,
            BodyType::Raw(RawBodyType::Json),
            Vec::new(),
            String::new(),
        )
    } else if mime.contains("x-www-form-urlencoded") {
        let rows = match fields {
            Some(list) => list.iter().map(form_field).collect(),
            None => sync_params_from_url(&format!("?{text}"), &[])
                .into_iter()
                .map(|p| form_field_from_kv(&p))
                .collect(),
        };
        (String::new(), BodyType::FormData, rows, String::new())
    } else if mime.contains("multipart/form-data") {
        let rows = fields
            .into_iter()
            .flatten()
            .map(|p| {
                let mut field = form_field(p);
                if text_field(p, "type").as_deref() == Some("file") {
                    field.field_type = FormFieldType::File;
                    field.file_name = text_field(p, "fileName");
                    field.value.clear();
                }
                field.mime_type = text_field(p, "contentType");
                field
            })
            .collect();
        (String::new(), BodyType::FormData, rows, String::new())
    } else {
        (
            text,
            BodyType::Raw(RawBodyType::Text),
            Vec::new(),
            String::new(),
        )
    }
}

fn form_field(p: &Value) -> FormField {
    form_field_from_kv(&key_value(
        &text_field(p, "name").unwrap_or_default(),
        &value_text(p.get("value")),
        bool_field(p, "disabled"),
    ))
}

fn form_field_from_kv(p: &KeyValue) -> FormField {
    FormField {
        id: p.id.clone(),
        key: p.key.clone(),
        value: p.value.clone(),
        field_type: FormFieldType::Text,
        enabled: p.enabled,
        file_name: None,
        file_data: None,
        file_path: None,
        file_size: None,
        mime_type: None,
    }
}

/// An Insomnia description as `(description, docs)`, like Postman's:
/// first line short, full text as docs when it says more.
fn split_description(description: Option<&str>) -> (String, String) {
    let text = description.unwrap_or_default().trim();
    if text.is_empty() {
        return (String::new(), String::new());
    }
    let first = text
        .lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned();
    let docs = if text == first {
        String::new()
    } else {
        text.to_owned()
    };
    (first, docs)
}

/// The cookies of every `cookie_jar` resource, for the app's jar.
fn import_cookies(resources: &[Value]) -> Vec<nyawit_core::cookies::Cookie> {
    resources
        .iter()
        .filter(|r| kind(r) == Some("cookie_jar"))
        .flat_map(|jar| {
            jar.get("cookies")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(|cookie| {
            let name = text_field(cookie, "name")?;
            let domain = text_field(cookie, "domain")?
                .trim_start_matches('.')
                .to_ascii_lowercase();
            if name.is_empty() || domain.is_empty() {
                return None;
            }
            Some(nyawit_core::cookies::Cookie {
                name,
                value: text_field(cookie, "value").unwrap_or_default(),
                domain,
                path: text_field(cookie, "path")
                    .filter(|path| path.starts_with('/'))
                    .unwrap_or_else(|| "/".into()),
                secure: bool_field(cookie, "secure"),
                http_only: bool_field(cookie, "httpOnly"),
                host_only: bool_field(cookie, "hostOnly"),
                expires_at: cookie
                    .get("expires")
                    .and_then(Value::as_str)
                    .and_then(parse_iso8601),
            })
        })
        .collect()
}

/// `2030-01-02T03:04:05.000Z` as Unix seconds (UTC only, as Insomnia
/// writes it).
fn parse_iso8601(text: &str) -> Option<i64> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-');
    let year: i64 = date.next()?.parse().ok()?;
    let month: i64 = date.next()?.parse().ok()?;
    let day: i64 = date.next()?.parse().ok()?;
    let time = time.trim_end_matches('Z');
    let mut time = time.split(':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    let second: i64 = time.next().unwrap_or("0").split('.').next()?.parse().ok()?;
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

// ── Auth ──────────────────────────────────────────────────────────────────────

#[derive(Clone)]
enum Auth {
    None,
    Bearer(String),
    Basic {
        user: String,
        pass: String,
    },
    ApiKey {
        name: String,
        value: String,
        location: ApiKeyLocation,
    },
}

/// Insomnia's `authentication` block. A missing block inherits the parent's;
/// a scheme Nyawit API can't send is warned about and becomes no auth.
fn auth_of(
    auth: Option<&Value>,
    inherited: Option<&Auth>,
    item: &str,
    warnings: &mut Vec<String>,
) -> Auth {
    let Some(auth) = auth else {
        return inherited.cloned().unwrap_or(Auth::None);
    };
    let kind = text_field(auth, "type").unwrap_or_default();
    let setting = |key: &str| value_text(auth.get(key));
    match kind.as_str() {
        "" | "null" => Auth::None,
        "bearer" => Auth::Bearer(setting("token")),
        "basic" => Auth::Basic {
            user: setting("username"),
            pass: setting("password"),
        },
        "header" => Auth::ApiKey {
            name: setting("key"),
            value: setting("value"),
            location: ApiKeyLocation::Header,
        },
        "query" => Auth::ApiKey {
            name: setting("key"),
            value: setting("value"),
            location: ApiKeyLocation::Query,
        },
        other => {
            warnings.push(format!(
                "\"{item}\" uses Insomnia's {other} auth, which Nyawit API can't send, so it was imported without auth"
            ));
            Auth::None
        }
    }
}

impl Auth {
    fn apply_to(self, req: &mut SavedRequest) {
        match self {
            Self::None => req.auth_type = AuthType::None,
            Self::Bearer(token) => {
                req.bearer_token = token;
                req.auth_type = AuthType::Bearer;
            }
            Self::Basic { user, pass } => {
                req.basic_user = user;
                req.basic_pass = pass;
                req.auth_type = AuthType::Basic;
            }
            Self::ApiKey {
                name,
                value,
                location,
            } => {
                req.api_key_name = name;
                req.api_key_value = value;
                req.api_key_location = location;
                req.auth_type = AuthType::ApiKey;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    #[test]
    fn a_workspace_imports_with_folders_requests_auth_and_environments() {
        let outcome = import(&fixture("insomnia-workspace.json")).unwrap();
        assert_eq!(outcome.collections.len(), 1);
        let collection = &outcome.collections[0];
        assert_eq!(collection.collection.name, "Example API");
        assert_eq!(collection.groups.len(), 1);
        assert_eq!(collection.groups[0].name, "Users");
        assert_eq!(collection.groups[0].requests.len(), 2);
        let list = &collection.groups[0].requests[0];
        assert_eq!(list.method, HttpMethod::Get);
        assert_eq!(list.url, "https://api.example.com/users");
        assert_eq!(list.auth_type, AuthType::Bearer);
        assert_eq!(list.bearer_token, "{{token}}");
        assert_eq!(list.params.len(), 1);
        assert_eq!(
            (list.params[0].key.as_str(), list.params[0].value.as_str()),
            ("page", "2")
        );
        assert!(list.params[0].enabled);
        let create = &collection.groups[0].requests[1];
        assert_eq!(create.method, HttpMethod::Post);
        assert_eq!(create.body_type, BodyType::Raw(RawBodyType::Json));
        assert!(create.body.contains("Ada"));
        assert_eq!(create.auth_type, AuthType::ApiKey);
        assert_eq!(create.api_key_name, "X-Api-Key");
        assert_eq!(create.api_key_location, ApiKeyLocation::Header);
        assert_eq!(outcome.environments.len(), 2);
        assert!(outcome.environments.iter().all(|e| !e.is_active));
        let base = outcome
            .environments
            .iter()
            .find(|e| e.name == "Base Environment")
            .unwrap();
        assert_eq!(base.variables["base_url"], "https://api.example.com");
        assert!(outcome.warnings.iter().any(|w| w.contains("api_spec")));
    }

    #[test]
    fn a_broken_export_says_what_is_wrong() {
        assert!(import("{}").unwrap_err().contains("_type"));
        assert!(
            import(r#"{"_type":"export","__export_format":3,"resources":[]}"#)
                .unwrap_err()
                .contains("expected 4")
        );
        assert!(
            import(r#"{"_type":"export","resources":[]}"#)
                .unwrap_err()
                .contains("no workspace")
        );
    }

    #[test]
    fn a_non_http_auth_is_warned_about() {
        let json = r#"{
            "_type": "export", "__export_format": 4,
            "resources": [
                {"_id": "w", "_type": "workspace", "name": "W"},
                {"_id": "r", "_type": "request", "parentId": "w", "name": "Ping",
                 "method": "GET", "url": "https://x.io",
                 "authentication": {"type": "oauth2", "accessTokenUrl": "https://x.io/oauth"}}
            ]
        }"#;
        let outcome = import(json).unwrap();
        assert_eq!(outcome.collections[0].requests[0].auth_type, AuthType::None);
        assert!(outcome.warnings.iter().any(|w| w.contains("oauth2")));
    }

    #[test]
    fn descriptions_settings_and_the_cookie_jar_are_imported() {
        let json = r#"{
            "_type": "export", "__export_format": 4,
            "resources": [
                {"_id": "w", "_type": "workspace", "name": "W",
                 "description": "Workspace docs\n\nMore detail."},
                {"_id": "r", "_type": "request", "parentId": "w", "name": "Ping",
                 "method": "GET", "url": "https://api.example.com/ping",
                 "description": "Health check",
                 "settingFollowRedirects": "off", "settingEncodeUrl": false},
                {"_id": "j", "_type": "cookie_jar", "parentId": "w", "name": "Jar",
                 "cookies": [{"name": "session", "value": "abc",
                              "domain": "api.example.com", "path": "/",
                              "secure": true, "httpOnly": true,
                              "expires": "2030-01-02T03:04:05.000Z"}]}
            ]
        }"#;
        let outcome = import(json).unwrap();
        let collection = &outcome.collections[0];
        assert_eq!(collection.collection.description, "Workspace docs");
        assert!(collection.collection.docs.contains("More detail"));
        let ping = &collection.requests[0];
        assert_eq!(ping.description, "Health check");
        assert!(!ping.network.follow_redirects);
        assert!(!ping.network.encode_url);
        assert_eq!(outcome.cookies.len(), 1);
        assert_eq!(outcome.cookies[0].name, "session");
        assert!(outcome.cookies[0].secure && outcome.cookies[0].http_only);
        assert_eq!(outcome.cookies[0].expires_at, Some(1_893_553_445));
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    }

    #[test]
    fn sniff_claims_insomnia_exports_only() {
        assert_eq!(
            sniff(r#"{"_type":"export","__export_format":4,"resources":[]}"#),
            Confidence::Certain
        );
        assert_eq!(sniff(r#"{"info":{"name":"P"},"item":[]}"#), Confidence::No);
        assert_eq!(sniff(r#"{"_type":"workspace"}"#), Confidence::No);
    }
}
