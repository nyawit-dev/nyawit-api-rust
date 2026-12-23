//! OpenAPI 3.0 export: the inverse of [`super::swagger`].
//!
//! The importer turns a spec into one request per operation, folding query
//! parameters into the URL and building example bodies from schemas. Export
//! undoes exactly that: it pulls the common URL prefix back into `servers`,
//! writes the query and header tables back as parameters, and turns each
//! body into a schema whose example is the body. A spec exported from an
//! imported collection therefore imports to the same requests again.
//!
//! What OpenAPI has no place for — folders, scripts, cookies — is flattened
//! rather than dropped: folders become `tags`, and operation ids come from
//! the collection's source when it was imported from a spec.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value, json};

use nyawit_core::domain::{
    collection::SavedRequest,
    group::ImportedGroup,
    request::{ApiKeyLocation, AuthType, BodyType, RawBodyType, sync_params_from_url},
};

use super::ExportOptions;

/// The collection as an OpenAPI 3.0 JSON document.
pub fn export(
    collection: &nyawit_core::domain::group::ImportedCollection,
    options: ExportOptions,
) -> String {
    serde_json::to_string_pretty(&document(collection, options))
        .expect("plain data always serializes")
}

/// [`export`] as YAML.
pub fn export_yaml(
    collection: &nyawit_core::domain::group::ImportedCollection,
    options: ExportOptions,
) -> String {
    serde_yaml_bw::to_string(&document(collection, options)).expect("plain data always serializes")
}

/// The same document as [`export`], named for callers that also use YAML.
pub fn export_json(
    collection: &nyawit_core::domain::group::ImportedCollection,
    options: ExportOptions,
) -> String {
    export(collection, options)
}

/// What generating would produce, for the preview header: how many
/// paths and operations the document carries. Requests whose URL has
/// no path (a bare `{{baseUrl}}`) still count — they land on `/`.
pub fn summary(
    collection: &nyawit_core::domain::group::ImportedCollection,
    options: ExportOptions,
) -> (usize, usize) {
    let doc = document(collection, options);
    let paths = doc["paths"].as_object();
    let operations = paths.map_or(0, |paths| {
        paths
            .values()
            .filter_map(Value::as_object)
            .map(serde_json::Map::len)
            .sum()
    });
    (paths.map_or(0, serde_json::Map::len), operations)
}

fn document(
    collection: &nyawit_core::domain::group::ImportedCollection,
    options: ExportOptions,
) -> Value {
    // Stripping secrets here keeps credential headers out of the spec's
    // parameter examples, not just out of the security schemes (which carry
    // no values in the first place).
    let imported = options.apply(collection);
    let requests = imported.all_requests();
    let operations = imported
        .collection
        .source
        .as_ref()
        .map_or_else(BTreeMap::new, |source| source.operations.clone());
    let (base, paths) = paths_of(&requests, &imported.groups, &operations);

    let mut doc = json!({
        "openapi": "3.0.3",
        "info": { "title": imported.collection.name, "version": "1.0.0" },
        "paths": paths,
    });
    if !base.is_empty() {
        doc["servers"] = json!([{ "url": base }]);
    }
    let (schemes, security) = security_of(&requests);
    if schemes.as_object().is_some_and(|s| !s.is_empty()) {
        doc["components"] = json!({ "securitySchemes": schemes });
    }
    let _ = security; // Each operation carries its own `security` below.
    doc
}

/// The longest URL prefix shared by every request, cut at a path boundary so
/// each path key starts with `/`. With no shared host, the URLs stay whole in
/// `paths` and `servers` is left out.
fn split_base(urls: &[&str]) -> (String, Vec<String>) {
    if urls.is_empty() {
        return (String::new(), Vec::new());
    }
    let mut prefix = urls[0].to_owned();
    for url in urls.iter().skip(1) {
        while !url.starts_with(&prefix) && !prefix.is_empty() {
            prefix.pop();
        }
    }
    // The authority ends at the first slash after `scheme://` (or after the
    // first slash at all for a template like `{{base_url}}`); only path
    // boundaries past that point may be cut.
    let scheme_end = prefix.find("://").map_or(0, |i| i + 3);
    let authority_end = if scheme_end > 0 {
        prefix[scheme_end..]
            .find('/')
            .map_or(prefix.len(), |i| scheme_end + i)
    } else {
        prefix.find('/').unwrap_or(prefix.len())
    };
    while prefix.len() > authority_end
        && urls.iter().any(|url| {
            !url.get(prefix.len()..)
                .is_some_and(|rest| rest.starts_with('/'))
        })
    {
        let last = prefix[..prefix.len() - 1]
            .rfind('/')
            .unwrap_or(authority_end);
        if last < authority_end {
            prefix.truncate(authority_end);
            break;
        }
        prefix.truncate(last);
    }
    let base = prefix.trim_end_matches('/').to_owned();
    // `https://` trims to `https:`, which is no server at all.
    if prefix.is_empty() || base.is_empty() || base.ends_with(':') {
        return (
            String::new(),
            urls.iter().map(|url| (*url).to_owned()).collect(),
        );
    }
    if base.is_empty() {
        return (
            String::new(),
            urls.iter().map(|url| (*url).to_owned()).collect(),
        );
    }
    let paths = urls
        .iter()
        .map(|url| url.get(prefix.len()..).unwrap_or("").to_owned())
        .collect();
    (base, paths)
}

/// One path item per request, aligned with `requests` by index. A repeated
/// method on the same path has nowhere to go in OpenAPI, so the first one
/// wins, as it does in a spec the importer reads.
fn paths_of(
    requests: &[&SavedRequest],
    groups: &[ImportedGroup],
    operations: &BTreeMap<String, String>,
) -> (String, Value) {
    let (base, paths) = split_base(&requests.iter().map(|r| r.url.as_str()).collect::<Vec<_>>());
    let mut tags = HashMap::new();
    collect_tags(groups, &mut tags);
    let (_, security) = security_of(requests);

    let mut out = Map::new();
    for (req, path) in requests.iter().zip(paths) {
        let path = path.split(['?', '#']).next().unwrap_or("");
        let path = if path.is_empty() { "/" } else { path };
        let operation = operation_of(
            req,
            tags.get(&req.id).map(String::as_str),
            security.get(&req.id).map(String::as_str),
            operations.get(&req.id).map(String::as_str),
        );
        let item = out.entry(path.to_owned()).or_insert_with(|| json!({}));
        let item = item.as_object_mut().expect("an object we just made");
        // OpenAPI path-item keys are the lowercase method names.
        let method = req.method.as_str().to_ascii_lowercase();
        if !item.contains_key(&method) {
            item.insert(method, operation);
        }
    }
    (base, Value::Object(out))
}

/// The nearest folder of each request, for its `tags` hint.
fn collect_tags(groups: &[ImportedGroup], tags: &mut HashMap<String, String>) {
    for group in groups {
        for request in &group.requests {
            tags.insert(request.id.clone(), group.name.clone());
        }
        collect_tags(&group.groups, tags);
    }
}

fn operation_of(
    req: &SavedRequest,
    tag: Option<&str>,
    security: Option<&str>,
    operation_id: Option<&str>,
) -> Value {
    let mut op = json!({ "summary": req.name });
    if let Some(id) = operation_id {
        op["operationId"] = Value::String(id.to_owned());
    }
    if let Some(tag) = tag.filter(|tag| !tag.trim().is_empty()) {
        op["tags"] = json!([tag]);
    }
    if let Some(name) = security {
        op["security"] = json!([{ name: [] }]);
    }

    // The URL owns the enabled query rows; rebuild them from the table so a
    // disabled row survives as `required: false` instead of being sent.
    let mut parameters = Vec::new();
    for param in sync_params_from_url(&req.url, &req.params) {
        parameters.push(json!({
            "name": param.key,
            "in": "query",
            "required": param.enabled,
            "schema": { "type": "string" },
            "example": param.value,
        }));
    }
    for header in &req.headers {
        if header.key.trim().is_empty() {
            continue;
        }
        parameters.push(json!({
            "name": header.key,
            "in": "header",
            "required": header.enabled,
            "schema": { "type": "string" },
            "example": header.value,
        }));
    }
    if !parameters.is_empty() {
        op["parameters"] = Value::Array(parameters);
    }
    if let Some(body) = request_body(req) {
        op["requestBody"] = body;
    }
    op
}

fn request_body(req: &SavedRequest) -> Option<Value> {
    let (mime, schema) = match req.body_type {
        BodyType::None => return None,
        BodyType::Raw(RawBodyType::Json) => {
            let value: Value =
                serde_json::from_str(&req.body).unwrap_or_else(|_| Value::String(req.body.clone()));
            ("application/json", value_to_schema(&value))
        }
        BodyType::Raw(kind) => (
            kind.content_type(),
            json!({ "type": "string", "example": req.body }),
        ),
        BodyType::GraphQL => (
            "application/graphql",
            json!({ "type": "string", "example": req.body }),
        ),
        BodyType::Binary => (
            if req.body_file_mime.is_empty() {
                req.binary_body
                    .mime_type
                    .as_deref()
                    .unwrap_or("application/octet-stream")
            } else {
                &req.body_file_mime
            },
            json!({ "type": "string", "format": "binary" }),
        ),
        BodyType::FormData | BodyType::UrlEncoded => {
            let mut properties = Map::new();
            for field in &req.form_data_fields {
                if field.key.trim().is_empty() {
                    continue;
                }
                let mut schema = json!({ "type": "string", "example": field.value });
                if field.file_name.is_some() {
                    schema["format"] = json!("binary");
                }
                properties.insert(field.key.clone(), schema);
            }
            let mime = if req.body_type == BodyType::FormData {
                "multipart/form-data"
            } else {
                "application/x-www-form-urlencoded"
            };
            (mime, json!({ "type": "object", "properties": properties }))
        }
    };
    Some(json!({ "content": { mime: { "schema": schema } } }))
}

/// A schema whose example, as the importer builds it, is `value`. Numbers,
/// strings and booleans keep their `example`; objects become `properties`;
/// arrays keep their first item, which is all the importer can rebuild.
fn value_to_schema(value: &Value) -> Value {
    match value {
        Value::Null => json!({ "example": null }),
        Value::Bool(b) => json!({ "type": "boolean", "example": b }),
        Value::Number(n) => json!({
            "type": if n.is_i64() || n.is_u64() { "integer" } else { "number" },
            "example": n,
        }),
        Value::String(text) => json!({ "type": "string", "example": text }),
        Value::Array(items) => json!({
            "type": "array",
            "items": items.first().map(value_to_schema).unwrap_or(json!({})),
        }),
        Value::Object(object) => {
            let properties: Map<String, Value> = object
                .iter()
                .map(|(key, value)| (key.clone(), value_to_schema(value)))
                .collect();
            json!({ "type": "object", "properties": properties })
        }
    }
}

/// Security schemes and the name each request's auth uses. No credential
/// value goes in a scheme: bearer/basic/apiKey describe *how* to send one.
fn security_of(requests: &[&SavedRequest]) -> (Value, HashMap<String, String>) {
    let mut schemes = Map::new();
    let mut used = HashMap::new();
    for req in requests {
        let name = match req.auth_type {
            AuthType::None => continue,
            AuthType::Bearer | AuthType::JwtUser => {
                let name = if req.auth_type == AuthType::JwtUser {
                    "jwtBearerAuth"
                } else {
                    "bearerAuth"
                };
                schemes
                    .entry(name.to_owned())
                    .or_insert_with(|| json!({ "type": "http", "scheme": "bearer" }));
                name.to_owned()
            }
            AuthType::Basic => {
                schemes
                    .entry("basicAuth".to_owned())
                    .or_insert_with(|| json!({ "type": "http", "scheme": "basic" }));
                "basicAuth".to_owned()
            }
            AuthType::ApiKey => {
                let location = match req.api_key_location {
                    ApiKeyLocation::Header => "header",
                    ApiKeyLocation::Query => "query",
                };
                let name = unique_scheme_name(req.api_key_name.as_str(), &schemes);
                schemes.insert(
                    name.clone(),
                    json!({ "type": "apiKey", "in": location, "name": req.api_key_name }),
                );
                name
            }
            AuthType::Cookie => {
                schemes.entry("cookieAuth".to_owned()).or_insert_with(
                    || json!({ "type": "apiKey", "in": "header", "name": "Cookie" }),
                );
                "cookieAuth".to_owned()
            }
            AuthType::Digest => {
                schemes
                    .entry("digestAuth".to_owned())
                    .or_insert_with(|| json!({ "type": "http", "scheme": "digest" }));
                "digestAuth".to_owned()
            }
            // NTLM, AWS SigV4 and OAuth 1.0 have no OpenAPI security
            // scheme; the operation exports without one rather than
            // claiming a scheme it does not use.
            AuthType::Ntlm | AuthType::AwsV4 | AuthType::OAuth1 => continue,
            AuthType::OAuth2 => {
                let scopes: Map<String, Value> = req
                    .oauth_scopes
                    .split_whitespace()
                    .map(|scope| (scope.to_owned(), json!("")))
                    .collect();
                let flow = match req.oauth_grant.as_str() {
                    "client_credentials" => json!({
                        "clientCredentials": {
                            "tokenUrl": req.oauth_token_url,
                            "scopes": scopes,
                        }
                    }),
                    "password" => json!({
                        "password": {
                            "tokenUrl": req.oauth_token_url,
                            "scopes": scopes,
                        }
                    }),
                    _ => json!({
                        "authorizationCode": {
                            "authorizationUrl": req.oauth_auth_url,
                            "tokenUrl": req.oauth_token_url,
                            "scopes": scopes,
                        }
                    }),
                };
                schemes
                    .entry("oauth2Auth".to_owned())
                    .or_insert_with(|| json!({ "type": "oauth2", "flows": flow }));
                "oauth2Auth".to_owned()
            }
        };
        used.insert(req.id.clone(), name);
    }
    (Value::Object(schemes), used)
}

fn unique_scheme_name(name: &str, schemes: &Map<String, Value>) -> String {
    let base: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let base = if base.is_empty() {
        "apiKey".to_owned()
    } else {
        base
    };
    if !schemes.contains_key(&base) {
        return base;
    }
    let mut suffix = 1_u64;
    loop {
        let candidate = format!("{base}_{suffix}");
        if !schemes.contains_key(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

#[cfg(test)]
mod tests {
    use nyawit_core::domain::collection::Collection;
    use nyawit_core::domain::group::ImportedCollection;
    use nyawit_core::domain::request::{BodyType, HttpMethod, KeyValue};
    use nyawit_testkit::sample_collection;

    use super::*;
    use crate::import::{ExportOptions, swagger};

    const WITH_SECRETS: ExportOptions = ExportOptions {
        include_secrets: true,
    };

    fn fixture(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// What the importer makes of a request, without ids or ordering noise.
    fn fingerprint(collection: &ImportedCollection) -> Vec<Value> {
        collection
            .all_requests()
            .iter()
            .map(|r| {
                let rows = |rows: &[KeyValue]| -> Vec<Value> {
                    rows.iter()
                        .map(|p| json!([p.key, p.value, p.enabled]))
                        .collect()
                };
                json!({
                    "name": r.name,
                    "method": r.method.as_str(),
                    "url": r.url,
                    "body": r.body,
                    "body_type": format!("{:?}", r.body_type),
                    "headers": rows(&r.headers),
                    "params": rows(&r.params),
                })
            })
            .collect()
    }

    const SPEC: &str = r#"{
        "openapi": "3.0.0",
        "info": { "title": "Pets", "version": "1" },
        "servers": [{ "url": "https://api.example.com/v1" }],
        "paths": {
            "/pets": {
                "get": {
                    "summary": "List pets",
                    "operationId": "listPets",
                    "parameters": [
                        { "name": "limit", "in": "query", "required": true, "example": "10" },
                        { "name": "X-Trace", "in": "header", "required": false, "example": "on" }
                    ]
                },
                "post": {
                    "summary": "Add pet",
                    "requestBody": { "content": { "application/json": { "schema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "example": "Rex" },
                            "age": { "type": "integer", "example": 4 },
                            "ok": { "type": "boolean", "example": true }
                        }
                    } } } }
                }
            }
        }
    }"#;

    #[test]
    fn import_export_import_keeps_the_requests() {
        let first = swagger::import(SPEC).unwrap().collections.remove(0);
        let json = export(&first, WITH_SECRETS);
        let second = swagger::import(&json).unwrap().collections.remove(0);
        assert_eq!(fingerprint(&first), fingerprint(&second), "{json}");
    }

    #[test]
    fn summary_counts_paths_and_operations() {
        let collection = swagger::import(SPEC).unwrap().collections.remove(0);
        assert_eq!(summary(&collection, WITH_SECRETS), (1, 2));
    }

    #[test]
    fn yaml_exports_to_the_same_collection() {
        let first = swagger::import(SPEC).unwrap().collections.remove(0);
        let yaml = export_yaml(&first, WITH_SECRETS);
        assert!(yaml.starts_with("openapi:"), "{yaml}");
        let second = swagger::import(&yaml).unwrap().collections.remove(0);
        assert_eq!(fingerprint(&first), fingerprint(&second), "{yaml}");
    }

    #[test]
    fn an_imported_spec_keeps_its_operation_ids() {
        let outcome = swagger::import(SPEC).unwrap();
        let mut collection = outcome.collections.into_iter().next().unwrap();
        collection.collection.source = Some(nyawit_core::domain::collection::CollectionSource {
            url: String::new(),
            format: "OpenAPI spec".into(),
            fetched_at: 0,
            etag: None,
            last_modified: None,
            headers: Vec::new(),
            operations: outcome.operation_ids,
        });
        let document: Value = serde_json::from_str(&export(&collection, WITH_SECRETS)).unwrap();
        assert_eq!(
            document["paths"]["/pets"]["get"]["operationId"],
            json!("listPets")
        );
    }

    #[test]
    fn a_real_spec_exports_and_imports_back() {
        let first = swagger::import(&fixture("storefront-oas3.json"))
            .unwrap()
            .collections
            .remove(0);
        let text = export(&first, WITH_SECRETS);
        let second = swagger::import(&text).unwrap().collections.remove(0);
        assert_eq!(fingerprint(&first).len(), fingerprint(&second).len());
        let first_names: Vec<_> = first
            .all_requests()
            .iter()
            .map(|r| r.name.clone())
            .collect();
        let second_names: Vec<_> = second
            .all_requests()
            .iter()
            .map(|r| r.name.clone())
            .collect();
        assert_eq!(first_names, second_names);
    }

    #[test]
    fn folders_are_flattened_with_tags() {
        let exported: Value =
            serde_json::from_str(&export(&sample_collection(), WITH_SECRETS)).unwrap();
        let tags = exported["paths"]["/products/42"]["patch"]["tags"][0]
            .as_str()
            .unwrap_or("");
        assert_eq!(tags, "Products");
    }

    #[test]
    fn credential_headers_are_blanked_unless_asked() {
        let mut collection = ImportedCollection {
            collection: Collection::new("T".into()),
            requests: Vec::new(),
            groups: Vec::new(),
        };
        let mut request = nyawit_core::domain::collection::SavedRequest::new_in(
            collection.collection.id.clone(),
            "Ping".into(),
        );
        request.method = HttpMethod::Get;
        request.url = "https://x.io/ping".into();
        request.body_type = BodyType::None;
        request.headers.push(KeyValue {
            id: "h".into(),
            key: "authorization".into(),
            value: "s3cr3t-marker".into(),
            enabled: true,
        });
        collection.requests.push(request);
        let shared = export(&collection, ExportOptions::default());
        assert!(!shared.contains("s3cr3t-marker"), "{shared}");
        assert!(shared.contains("authorization"), "{shared}");
        assert!(export(&collection, WITH_SECRETS).contains("s3cr3t-marker"));
    }

    #[test]
    fn an_empty_collection_is_a_valid_spec() {
        let collection = ImportedCollection {
            collection: Collection::new("Empty".into()),
            requests: Vec::new(),
            groups: Vec::new(),
        };
        let text = export(&collection, ExportOptions::default());
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["openapi"], "3.0.3");
        assert_eq!(value["paths"], json!({}));
        assert!(swagger::import(&text).is_ok());
    }
}
