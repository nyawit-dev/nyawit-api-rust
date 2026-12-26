use std::collections::BTreeMap;

use serde_json::Value;

use nyawit_core::domain::{
    collection::{Collection, ExampleRequest, ExampleResponse, RequestExample, SavedRequest},
    group::ImportedCollection,
    request::{ApiKeyLocation, AuthType, BodyType, HttpMethod, KeyValue, RawBodyType},
};

use super::{ImportOutcome, yaml};

type BodyOf = fn(&Value) -> (String, BodyType);

/// An OpenAPI 3.x or Swagger 2.0 spec (JSON or YAML) as one collection with
/// a request per operation.
pub fn import(input: &str) -> Result<ImportOutcome, String> {
    let parsed = parse_spec(input).map_err(|e| format!("Not a valid OpenAPI/Swagger file: {e}"))?;
    // Local `$ref`s are expanded once, up front, so every reader
    // below sees the schema/parameter/response itself instead of a
    // placeholder. External refs cannot be fetched during an
    // import; they stay and are named in a warning.
    let (v, ref_warnings) = dereference(&parsed);

    let obj = v.as_object().ok_or("spec must be a JSON object")?;
    let (base_url, body_of): (String, BodyOf) = if obj.contains_key("openapi") {
        (extract_base_url_oas3(&v), extract_request_body_oas3)
    } else if obj.contains_key("swagger") {
        (extract_base_url_swagger(&v), extract_request_body_swagger)
    } else {
        return Err("not an OpenAPI or Swagger spec (missing 'openapi' or 'swagger' key)".into());
    };

    let info = v
        .get("info")
        .and_then(Value::as_object)
        .ok_or("missing 'info'")?;
    let name = info
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Imported API")
        .to_owned();
    let paths = v
        .get("paths")
        .and_then(Value::as_object)
        .ok_or("missing 'paths'")?;

    let collection = Collection::new(name);
    let mut outcome = ImportOutcome::default();
    outcome.warnings.extend(ref_warnings);
    let security = SecuritySchemes::from_spec(&v);
    let requests = walk_paths(
        &collection.id,
        &base_url,
        paths,
        body_of,
        &security,
        &mut outcome,
    );
    outcome.collections.push(ImportedCollection {
        collection,
        requests,
        groups: Vec::new(),
    });
    Ok(outcome)
}

/// JSON, or else YAML. A file that opens like JSON is held to JSON, so its
/// error says what is wrong with it as JSON.
fn parse_spec(input: &str) -> Result<Value, String> {
    match serde_json::from_str(input) {
        Ok(v) => Ok(v),
        Err(e) if input.trim_start().starts_with(['{', '[']) => Err(format!("Not valid JSON: {e}")),
        Err(_) => yaml::to_json(input).map_err(|e| format!("Not JSON or YAML: {e}")),
    }
}

// ── OpenAPI 3.x ───────────────────────────────────────────────────────────────

fn extract_base_url_oas3(v: &Value) -> String {
    v.get("servers")
        .and_then(|s| s.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.get("url"))
        .and_then(|u| u.as_str())
        .map_or_else(String::new, |u| u.trim_end_matches('/').to_owned())
}

fn extract_request_body_oas3(op: &Value) -> (String, BodyType) {
    let Some(content) = op
        .get("requestBody")
        .and_then(|b| b.get("content"))
        .and_then(Value::as_object)
    else {
        return (String::new(), BodyType::None);
    };
    let preferred = ["application/json", "*/*", "text/plain"];
    for mt in &preferred {
        if let Some(media) = content.get(*mt) {
            let example = build_example_from_schema(media.get("schema"));
            if !example.is_empty() {
                let bt = if *mt == "application/json" || mt.ends_with("+json") {
                    BodyType::Raw(RawBodyType::Json)
                } else {
                    BodyType::Raw(RawBodyType::Text)
                };
                return (example, bt);
            }
        }
    }
    if let Some((_, media)) = content.iter().next() {
        let example = build_example_from_schema(media.get("schema"));
        if !example.is_empty() {
            return (example, BodyType::Raw(RawBodyType::Json));
        }
    }
    (String::new(), BodyType::None)
}

// ── Swagger 2.0 ───────────────────────────────────────────────────────────────

fn extract_base_url_swagger(v: &Value) -> String {
    let scheme = v
        .get("schemes")
        .and_then(|s| s.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.as_str())
        .unwrap_or("https");
    let host = v.get("host").and_then(|h| h.as_str()).unwrap_or("");
    let base = v.get("basePath").and_then(|b| b.as_str()).unwrap_or("");
    if host.is_empty() {
        String::new()
    } else {
        format!("{scheme}://{host}{base}")
            .trim_end_matches('/')
            .to_owned()
    }
}

fn extract_request_body_swagger(op: &Value) -> (String, BodyType) {
    let Some(params) = op.get("parameters").and_then(Value::as_array) else {
        return (String::new(), BodyType::None);
    };
    for p in params {
        if p.get("in").and_then(|i| i.as_str()) == Some("body") {
            let schema = p.get("schema");
            let example = build_example_from_schema(schema);
            if !example.is_empty() {
                return (example, BodyType::Raw(RawBodyType::Json));
            }
        }
    }
    (String::new(), BodyType::None)
}

// ── Shared ────────────────────────────────────────────────────────────────────

/// One request per operation, the query folded into the URL. Warnings and
/// each request's `operationId` go to `outcome`.
fn walk_paths(
    col_id: &str,
    base_url: &str,
    paths: &serde_json::Map<String, Value>,
    body_of: BodyOf,
    security: &SecuritySchemes<'_>,
    outcome: &mut ImportOutcome,
) -> Vec<SavedRequest> {
    const METHODS: [&str; 8] = [
        "get", "post", "put", "patch", "delete", "head", "options", "trace",
    ];
    let mut out = Vec::new();
    for (path, path_item) in paths {
        let Some(po) = path_item.as_object() else {
            continue;
        };
        for method_str in METHODS {
            let Some(op) = po.get(method_str) else {
                continue;
            };
            let label = format!("{} {path}", method_str.to_uppercase());
            let name = op
                .get("summary")
                .or_else(|| op.get("operationId"))
                .and_then(Value::as_str)
                .map_or_else(|| label.clone(), str::to_owned);
            let mut req = SavedRequest::new_in(col_id.to_owned(), name);
            req.method = method_str.parse().unwrap_or_else(|_| {
                outcome.warnings.push(format!(
                    "{label} uses a method Nyawit API can't send, so it was imported as GET"
                ));
                HttpMethod::Get
            });
            let parameters = merged_parameters(path_item, op);
            req.url = operation_url(base_url, path, &parameters);
            req.params = extract_kv_params(Some(&parameters), "query");
            req.headers = extract_headers(&parameters);
            (req.body, req.body_type) = body_of(op);
            if let Some(description) = op.get("description").and_then(Value::as_str) {
                description.clone_into(&mut req.docs);
            }
            req.examples = extract_examples(op, &req);
            apply_security(&mut req, op, security, &label, outcome);
            if let Some(operation_id) = op.get("operationId").and_then(Value::as_str) {
                outcome
                    .operation_ids
                    .insert(req.id.clone(), operation_id.to_owned());
            }
            out.push(req);
        }
    }
    out
}

// ── Security schemes ──────────────────────────────────────────────────────────

/// The spec's security scheme definitions (OpenAPI 3 `components.securitySchemes`
/// and Swagger 2 `securityDefinitions`, by name) plus the root-level `security`
/// requirement an operation without its own inherits.
struct SecuritySchemes<'a> {
    definitions: BTreeMap<&'a str, &'a Value>,
    root: Option<&'a Value>,
}

impl<'a> SecuritySchemes<'a> {
    fn from_spec(spec: &'a Value) -> Self {
        let mut definitions = BTreeMap::new();
        let containers = [
            spec.get("securityDefinitions"),
            spec.get("components")
                .and_then(|c| c.get("securitySchemes")),
        ];
        for container in containers {
            if let Some(schemes) = container.and_then(Value::as_object) {
                for (name, definition) in schemes {
                    definitions.insert(name.as_str(), definition);
                }
            }
        }
        Self {
            definitions,
            root: spec.get("security"),
        }
    }
}

/// The auth one operation's `security` requirement maps to, if any. The
/// operation's own requirement wins over the root one, and an explicit empty
/// `security: []` (or an empty `{}` requirement) means no auth rather than
/// inheriting the root. Requirements are alternatives, so the first scheme
/// that maps is used; a scheme that can't map is noted once, after the
/// alternatives have had their chance.
fn apply_security(
    req: &mut SavedRequest,
    op: &Value,
    security: &SecuritySchemes<'_>,
    label: &str,
    outcome: &mut ImportOutcome,
) {
    let Some(requirement) = op.get("security").or(security.root) else {
        return;
    };
    let Some(requirements) = requirement.as_array() else {
        outcome.warnings.push(format!(
            "{label} has a security requirement Nyawit API can't read, so it was imported without auth"
        ));
        return;
    };
    let mut unsupported: Option<String> = None;
    for requirement in requirements {
        let Some(schemes) = requirement.as_object() else {
            unsupported.get_or_insert_with(|| {
                format!(
                    "{label} has a security requirement Nyawit API can't read, so it was imported without auth"
                )
            });
            continue;
        };
        for (name, scopes) in schemes {
            let required_scopes: Vec<String> = scopes.as_array().map_or_else(Vec::new, |arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            });
            let Some(definition) = security.definitions.get(name.as_str()) else {
                unsupported.get_or_insert_with(|| {
                    format!(
                        "{label} uses security scheme \"{name}\", which isn't defined in this spec, so it was imported without auth"
                    )
                });
                continue;
            };
            match apply_scheme(req, label, name, definition, &required_scopes) {
                Ok(Some(warning)) => {
                    outcome.warnings.push(warning);
                    return;
                }
                Ok(None) => return,
                Err(warning) => {
                    unsupported.get_or_insert(warning);
                }
            }
        }
    }
    if let Some(warning) = unsupported {
        outcome.warnings.push(warning);
    }
}

/// One scheme definition as the request's auth, with credential values left
/// empty for the user to fill in (a spec carries none). `Ok(Some(warning))`
/// is a scheme that mapped with a caveat; `Err(warning)` is one Nyawit API
/// can't send.
fn apply_scheme(
    req: &mut SavedRequest,
    label: &str,
    name: &str,
    definition: &Value,
    required_scopes: &[String],
) -> Result<Option<String>, String> {
    let unsupported = |what: String| {
        format!(
            "{label} uses security scheme \"{name}\" ({what}), which Nyawit API can't send, so it was imported without auth"
        )
    };
    let text = |field: &str| {
        definition
            .get(field)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    match definition.get("type").and_then(Value::as_str).unwrap_or("") {
        "http" => {
            let scheme = text("scheme");
            if scheme.eq_ignore_ascii_case("basic") {
                req.auth_type = AuthType::Basic;
                Ok(None)
            } else if scheme.eq_ignore_ascii_case("bearer") {
                req.auth_type = AuthType::Bearer;
                Ok(None)
            } else if scheme.eq_ignore_ascii_case("digest") {
                req.auth_type = AuthType::Digest;
                Ok(None)
            } else if scheme.is_empty() {
                Err(unsupported("an HTTP scheme with no name".to_owned()))
            } else {
                Err(unsupported(format!("HTTP scheme \"{scheme}\"")))
            }
        }
        // Swagger 2 spells the same thing without the HTTP wrapper.
        "basic" => {
            req.auth_type = AuthType::Basic;
            Ok(None)
        }
        "apiKey" => {
            let location = match text("in").to_ascii_lowercase().as_str() {
                "header" => ApiKeyLocation::Header,
                "query" => ApiKeyLocation::Query,
                other => {
                    return Err(unsupported(if other.is_empty() {
                        "an API key with no location".to_owned()
                    } else {
                        format!("an API key in \"{other}\"")
                    }));
                }
            };
            req.auth_type = AuthType::ApiKey;
            req.api_key_name = text("name");
            req.api_key_value.clear();
            req.api_key_location = location;
            Ok(None)
        }
        "oauth2" => {
            let (auth_url, token_url, flow_scopes, grant) = oauth2_parts(definition);
            req.auth_type = AuthType::OAuth2;
            req.oauth_auth_url = auth_url;
            req.oauth_token_url = token_url;
            req.oauth_client_id.clear();
            req.oauth_client_secret.clear();
            req.oauth_access_token.clear();
            // The requirement's scopes are the ones this operation needs;
            // only when it names none (as this app's own export writes) fall
            // back to the scopes the flow declares.
            req.oauth_grant = grant;
            req.oauth_scopes = if required_scopes.is_empty() {
                flow_scopes.join(" ")
            } else {
                required_scopes.join(" ")
            };
            Ok(None)
        }
        "openIdConnect" => {
            req.auth_type = AuthType::OAuth2;
            req.oauth_auth_url = text("openIdConnectUrl");
            req.oauth_token_url.clear();
            req.oauth_client_id.clear();
            req.oauth_client_secret.clear();
            req.oauth_access_token.clear();
            req.oauth_scopes = required_scopes.join(" ");
            Ok(Some(format!(
                "{label} uses security scheme \"{name}\" (OpenID Connect), which was imported as OAuth2 without a token URL, so fill in the token URL before sending"
            )))
        }
        other => Err(unsupported(if other.is_empty() {
            "a scheme with no type".to_owned()
        } else {
            format!("a \"{other}\" scheme")
        })),
    }
}

/// An `OAuth2` scheme's `(authorizationUrl, tokenUrl, scopes, grant)`.
/// OpenAPI 3 puts them in `flows`, one set per flow; Swagger 2 puts them
/// on the scheme itself. The authorization-code flow wins, then password
/// and client-credentials (implicit maps to authorization code, the
/// browser flow this app runs), with later flows only filling gaps the
/// earlier ones left.
fn oauth2_parts(definition: &Value) -> (String, String, Vec<String>, String) {
    let mut auth_url = String::new();
    let mut token_url = String::new();
    let mut scopes: Vec<String> = Vec::new();
    let mut grant = String::new();
    match definition.get("flows").and_then(Value::as_object) {
        Some(flows) => {
            for (flow_name, grant_name) in [
                ("authorizationCode", ""),
                ("password", "password"),
                ("clientCredentials", "client_credentials"),
                ("implicit", ""),
            ] {
                if let Some(flow) = flows.get(flow_name) {
                    if grant.is_empty() && auth_url.is_empty() && token_url.is_empty() {
                        grant_name.clone_into(&mut grant);
                    }
                    fill_oauth2(flow, &mut auth_url, &mut token_url, &mut scopes);
                }
            }
            for flow in flows.values() {
                fill_oauth2(flow, &mut auth_url, &mut token_url, &mut scopes);
            }
        }
        None => {
            grant = match definition.get("flow").and_then(Value::as_str) {
                Some("password") => "password".to_owned(),
                Some("application") => "client_credentials".to_owned(),
                _ => String::new(),
            };
            fill_oauth2(definition, &mut auth_url, &mut token_url, &mut scopes);
        }
    }
    (auth_url, token_url, scopes, grant)
}

/// Fill whichever of `auth_url` / `token_url` / `scopes` `flow` still lacks
/// from one flow object.
fn fill_oauth2(
    flow: &Value,
    auth_url: &mut String,
    token_url: &mut String,
    scopes: &mut Vec<String>,
) {
    if auth_url.is_empty() {
        flow.get("authorizationUrl")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .clone_into(auth_url);
    }
    if token_url.is_empty() {
        flow.get("tokenUrl")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .clone_into(token_url);
    }
    if scopes.is_empty() {
        *scopes = scope_names(flow.get("scopes"));
    }
}

/// A flow's scope names: the keys of its `scopes` object (the values are
/// descriptions), or the strings of a `scopes` list.
fn scope_names(scopes: Option<&Value>) -> Vec<String> {
    match scopes {
        Some(Value::Object(map)) => map.keys().cloned().collect(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// The request URL: `{id}` path parameters become `{{id}}`
/// variables (the form the rest of the app resolves), and query
/// parameters live in the params table rather than baked into the
/// URL, so they stay editable rows.
fn operation_url(base_url: &str, path: &str, _parameters: &[Value]) -> String {
    let mut url = format!("{base_url}{path}");
    let mut converted = String::with_capacity(url.len());
    let mut chars = url.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '{' && chars.peek() != Some(&'{') {
            let mut name = String::new();
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == '}' {
                    closed = true;
                    break;
                }
                name.push(inner);
            }
            if closed && !name.is_empty() {
                converted.push_str("{{");
                converted.push_str(&name);
                converted.push_str("}}");
            } else {
                converted.push('{');
                converted.push_str(&name);
            }
        } else {
            converted.push(ch);
        }
    }
    url = converted;
    url
}

/// Path-item parameters with the operation's own winning on the
/// same name+location, as the spec defines.
fn merged_parameters(path_item: &Value, op: &Value) -> Vec<Value> {
    let mut merged: Vec<Value> = Vec::new();
    for source in [path_item, op] {
        if let Some(parameters) = source.get("parameters").and_then(Value::as_array) {
            for parameter in parameters {
                let key = (
                    parameter
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    parameter
                        .get("in")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                );
                merged.retain(|existing| {
                    (
                        existing
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default(),
                        existing
                            .get("in")
                            .and_then(Value::as_str)
                            .unwrap_or_default(),
                    ) != key
                });
                merged.push(parameter.clone());
            }
        }
    }
    merged
}

/// The operation's `responses` as saved examples, so the imported
/// request carries the response shapes a frontend is typed from:
/// status, description, body example (the spec's own example, or
/// one built from the schema) and response headers.
fn extract_examples(op: &Value, req: &SavedRequest) -> Vec<RequestExample> {
    let Some(responses) = op.get("responses").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut examples = Vec::new();
    for (status_key, response) in responses {
        let status: u16 = match status_key.as_str() {
            "default" => 200,
            key => match key.parse() {
                Ok(status) => status,
                Err(_) => continue,
            },
        };
        let description = response
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut body = String::new();
        let mut body_type = String::new();
        // OpenAPI 3 content map, Swagger 2 schema on the response.
        if let Some(content) = response.get("content").and_then(Value::as_object) {
            let preferred = content
                .get("application/json")
                .map(|media| ("application/json", media))
                .or_else(|| {
                    content
                        .iter()
                        .next()
                        .map(|(mime, media)| (mime.as_str(), media))
                });
            if let Some((mime, media)) = preferred {
                body_type = if mime.contains("json") {
                    "json".to_owned()
                } else if mime.contains("xml") {
                    "xml".to_owned()
                } else {
                    "text".to_owned()
                };
                if let Some(example) = media.get("example") {
                    body = example_text(example);
                } else if let Some(examples_map) = media.get("examples").and_then(Value::as_object)
                    && let Some(first) = examples_map.values().next()
                    && let Some(example) = first.get("value")
                {
                    body = example_text(example);
                } else if media.get("schema").is_some() {
                    body = build_example_from_schema(media.get("schema"));
                }
            }
        } else if response.get("schema").is_some() {
            "json".clone_into(&mut body_type);
            body = build_example_from_schema(response.get("schema"));
        }
        let headers: Vec<KeyValue> = response
            .get("headers")
            .and_then(Value::as_object)
            .map_or_else(Vec::new, |headers| {
                headers
                    .iter()
                    .map(|(name, definition)| KeyValue {
                        id: uuid::Uuid::new_v4().to_string(),
                        key: name.clone(),
                        value: definition
                            .get("example")
                            .or_else(|| definition.get("schema").and_then(|s| s.get("example")))
                            .and_then(value_to_string)
                            .unwrap_or_default(),
                        enabled: true,
                    })
                    .collect()
            });
        examples.push(RequestExample {
            name: if description.is_empty() {
                format!("{status}")
            } else {
                format!("{status} {description}")
            },
            description,
            request: ExampleRequest {
                method: req.method.clone(),
                url: req.url.clone(),
                headers: req.headers.clone(),
                params: req.params.clone(),
                body_type: req.body_type,
                body: req.body.clone(),
            },
            response: ExampleResponse {
                status,
                status_text: String::new(),
                headers,
                body_type,
                body,
            },
        });
    }
    examples.sort_by_key(|example| example.response.status);
    examples
}

fn example_text(example: &Value) -> String {
    match example {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// Expand local `$ref`s (`#/components/...`, `#/definitions/...`,
/// any JSON pointer) into the value they name, merging sibling
/// keys over the target. Cycles (a schema containing itself) stop
/// at the repeated ref and become a plain object schema, and a
/// node budget keeps a pathological spec from exploding; external
/// refs are left in place and reported.
#[allow(clippy::too_many_lines)] // $ref expansion with cycle guards
fn dereference(spec: &Value) -> (Value, Vec<String>) {
    fn lookup<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
        let pointer = reference.strip_prefix('#')?;
        if pointer.is_empty() {
            return Some(root);
        }
        let mut current = root;
        for raw in pointer.strip_prefix('/')?.split('/') {
            let key = raw.replace("~1", "/").replace("~0", "~");
            let key = percent_decode(&key);
            current = match current {
                Value::Object(map) => map.get(&key)?,
                Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(current)
    }
    fn percent_decode(text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%'
                && i + 2 < bytes.len()
                && let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16)
            {
                out.push(byte);
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    fn expand(
        value: &Value,
        root: &Value,
        stack: &mut Vec<String>,
        budget: &mut usize,
        warnings: &mut Vec<String>,
    ) -> Value {
        if *budget == 0 {
            return value.clone();
        }
        *budget -= 1;
        match value {
            Value::Object(map) => {
                if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
                    if !reference.starts_with('#') {
                        if !warnings.iter().any(|w| w.contains(reference)) {
                            warnings.push(format!(
                                "external $ref \"{reference}\" was not fetched during import, so what it names is missing; inline it or import the referenced file separately"
                            ));
                        }
                        return value.clone();
                    }
                    if stack.iter().any(|seen| seen == reference) {
                        // A recursive schema: one level is expanded,
                        // the repeat becomes a plain object so the
                        // example builder terminates.
                        return serde_json::json!({"type": "object"});
                    }
                    match lookup(root, reference) {
                        Some(target) => {
                            stack.push(reference.to_owned());
                            let mut expanded = expand(target, root, stack, budget, warnings);
                            stack.pop();
                            if let Value::Object(expanded_map) = &mut expanded {
                                for (key, sibling) in map {
                                    if key != "$ref" {
                                        expanded_map.insert(
                                            key.clone(),
                                            expand(sibling, root, stack, budget, warnings),
                                        );
                                    }
                                }
                            }
                            return expanded;
                        }
                        None => {
                            if !warnings.iter().any(|w| w.contains(reference)) {
                                warnings.push(format!(
                                    "$ref \"{reference}\" does not resolve inside this spec, so what it names is missing"
                                ));
                            }
                            return serde_json::json!({"type": "object"});
                        }
                    }
                }
                Value::Object(
                    map.iter()
                        .map(|(key, item)| {
                            (key.clone(), expand(item, root, stack, budget, warnings))
                        })
                        .collect(),
                )
            }
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| expand(item, root, stack, budget, warnings))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    let mut warnings = Vec::new();
    let mut budget = 200_000usize;
    let expanded = expand(spec, spec, &mut Vec::new(), &mut budget, &mut warnings);
    (expanded, warnings)
}

fn extract_kv_params(raw: Option<&Vec<Value>>, in_type: &str) -> Vec<KeyValue> {
    let Some(arr) = raw else { return vec![] };
    arr.iter()
        .filter(|p| p.get("in").and_then(|i| i.as_str()) == Some(in_type))
        .map(|p| {
            let name = p.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let example = p
                .get("example")
                .or_else(|| p.get("schema").and_then(|s| s.get("default")))
                .or_else(|| p.get("schema").and_then(|s| s.get("example")));
            let value = example.and_then(value_to_string).unwrap_or_default();
            let required = p
                .get("required")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            KeyValue {
                id: uuid::Uuid::new_v4().to_string(),
                key: name.to_owned(),
                value,
                enabled: required,
            }
        })
        .collect()
}

fn extract_headers(parameters: &[Value]) -> Vec<KeyValue> {
    parameters
        .iter()
        .filter(|p| p.get("in").and_then(|i| i.as_str()) == Some("header"))
        .map(|p| {
            let name = p.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let example = p
                .get("example")
                .or_else(|| p.get("schema").and_then(|s| s.get("default")));
            let value = example.and_then(value_to_string).unwrap_or_default();
            let required = p
                .get("required")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            KeyValue {
                id: uuid::Uuid::new_v4().to_string(),
                key: name.to_owned(),
                value,
                enabled: required,
            }
        })
        .collect()
}

/// Build a minimal JSON example body from a schema object.
fn build_example_from_schema(schema: Option<&Value>) -> String {
    let Some(s) = schema else {
        return String::new();
    };
    let example = schema_to_example(s);
    if example.is_null() {
        return String::new();
    }
    serde_json::to_string_pretty(&example).expect("a JSON value always serializes")
}

fn schema_to_example(s: &Value) -> Value {
    if let Some(example) = s.get("example").or_else(|| s.get("default")) {
        return example.clone();
    }
    if let Some(values) = s.get("enum").and_then(Value::as_array)
        && let Some(first) = values.first()
    {
        return first.clone();
    }
    if let Some(all_of) = s.get("allOf").and_then(Value::as_array) {
        // Merge every part's object example; the schema's own
        // properties win last.
        let mut merged = serde_json::Map::new();
        for part in all_of {
            if let Value::Object(map) = schema_to_example(part) {
                merged.extend(map);
            }
        }
        if let Some(props) = s.get("properties").and_then(Value::as_object) {
            for (key, value) in props {
                merged.insert(key.clone(), schema_to_example(value));
            }
        }
        return Value::Object(merged);
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(options) = s.get(key).and_then(Value::as_array)
            && let Some(first) = options.first()
        {
            return schema_to_example(first);
        }
    }
    match s.get("type").and_then(Value::as_str) {
        Some("object") | None if s.get("properties").is_some() => {
            let mut map = serde_json::Map::new();
            if let Some(props) = s.get("properties").and_then(Value::as_object) {
                for (k, v) in props {
                    map.insert(k.clone(), schema_to_example(v));
                }
            } else if let Some(additional) = s.get("additionalProperties")
                && additional.is_object()
            {
                map.insert("key".to_owned(), schema_to_example(additional));
            }
            Value::Object(map)
        }
        Some("array") => {
            let item = s.get("items").map(schema_to_example);
            Value::Array(item.into_iter().collect())
        }
        Some("string") => Value::String(
            match s.get("format").and_then(Value::as_str) {
                Some("date-time") => "2026-01-01T00:00:00Z",
                Some("date") => "2026-01-01",
                Some("uuid") => "00000000-0000-4000-8000-000000000000",
                Some("email") => "user@example.com",
                Some("uri" | "url") => "https://example.com",
                _ => "string",
            }
            .to_owned(),
        ),
        Some("number") => Value::Number(
            serde_json::Number::from_f64(0.0).unwrap_or_else(|| serde_json::Number::from(0)),
        ),
        Some("integer") => Value::Number(serde_json::Number::from(0)),
        Some("boolean") => Value::Bool(false),
        _ => Value::Null,
    }
}

fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null => Some(String::new()),
        _ => Some(v.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn import(input: &str) -> Result<Vec<ImportedCollection>, String> {
        super::import(input).map(|outcome| outcome.collections)
    }

    #[test]
    fn unsupported_methods_import_as_get_with_a_warning() {
        let spec = r#"{"openapi": "3.0.0", "info": {"title": "T"},
            "paths": {"/debug": {"trace": {"summary": "Trace it"}}}}"#;
        let outcome = super::import(spec).unwrap();
        assert_eq!(
            outcome.collections[0].requests[0].method,
            HttpMethod::Custom("TRACE".into())
        );
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    }

    #[test]
    fn operation_ids_are_kept_by_request_id() {
        let spec = r#"{"openapi": "3.0.0", "info": {"title": "T"}, "paths": {
            "/pets": {"get": {"operationId": "listPets", "summary": "List"}, "post": {}}}}"#;
        let outcome = super::import(spec).unwrap();
        let requests = &outcome.collections[0].requests;
        assert_eq!(requests.len(), 2);
        let ids: Vec<(&str, &str)> = outcome
            .operation_ids
            .iter()
            .map(|(id, op)| (id.as_str(), op.as_str()))
            .collect();
        assert_eq!(ids, [(requests[0].id.as_str(), "listPets")]);
    }

    #[test]
    fn real_petstore_oas3() {
        let spec = include_str!("../../tests/fixtures/petstore-oas3.json");
        let result = import(spec);
        assert!(result.is_ok(), "OAS3 Petstore failed: {:?}", result.err());
        let data = result.unwrap();
        assert_eq!(data[0].collection.name, "Swagger Petstore");
        assert!(
            data[0].requests.len() >= 2,
            "expected >= 2 requests, got {}",
            data[0].requests.len()
        );
        let get_pets = &data[0].requests[0];
        assert_eq!(get_pets.method.as_str(), "GET");
        assert!(get_pets.url.contains("petstore.swagger.io"));
        assert!(get_pets.url.contains("/pets"));
    }

    #[test]
    fn real_openapi_generator_sample() {
        let spec = include_str!("../../tests/fixtures/storefront-oas3.json");
        let result = import(spec);
        assert!(result.is_ok(), "Storefront OAS3 failed: {:?}", result.err());
        let data = result.unwrap();
        assert_eq!(data[0].collection.name, "E-commerce API");
        assert!(
            data[0].requests.len() >= 3,
            "expected >= 3 endpoints, got {}",
            data[0].requests.len()
        );
    }

    #[test]
    fn real_petstore_swagger2() {
        let spec = include_str!("../../tests/fixtures/petstore-swagger2.json");
        let result = import(spec);
        assert!(
            result.is_ok(),
            "Swagger 2 Petstore failed: {:?}",
            result.err()
        );
        let data = result.unwrap();
        assert_eq!(data[0].collection.name, "Swagger Petstore");
        assert!(
            data[0].requests.len() > 10,
            "expected many endpoints, got {}",
            data[0].requests.len()
        );
        let has_full_url = data[0]
            .requests
            .iter()
            .any(|r| r.url.contains("petstore.swagger.io"));
        assert!(has_full_url, "expected full URL with host");
    }

    #[test]
    fn openapi_v3_simple() {
        let yaml = r#"
openapi: "3.0.0"
info:
  title: Pet Store
  version: "1.0"
paths:
  /pets:
    get:
      summary: List all pets
      parameters:
        - name: limit
          in: query
          schema:
            type: integer
      responses:
        "200":
          description: OK
    post:
      summary: Create a pet
      requestBody:
        content:
          application/json:
            schema:
              type: object
              properties:
                name:
                  type: string
                species:
                  type: string
      responses:
        "201":
          description: Created
  /pets/{id}:
    get:
      summary: Get pet by ID
      parameters:
        - name: id
          in: path
          required: true
          schema:
            type: string
      responses:
        "200":
          description: OK
"#;
        let result = import(yaml);
        assert!(result.is_ok(), "import failed: {:?}", result.err());
        let data = result.unwrap();
        assert_eq!(data.len(), 1);
        let ic = &data[0];
        let col = &ic.collection;
        let reqs = &ic.requests;
        assert_eq!(col.name, "Pet Store");
        assert_eq!(reqs.len(), 3);
        // GET /pets
        assert_eq!(reqs[0].method.as_str(), "GET");
        assert!(reqs[0].url.contains("/pets"));
        // POST /pets has JSON body
        assert_eq!(reqs[1].method.as_str(), "POST");
        assert_eq!(reqs[1].body_type, BodyType::Raw(RawBodyType::Json));
        assert!(reqs[1].body.contains("name"));
        // GET /pets/{id}
        assert_eq!(reqs[2].method.as_str(), "GET");
        assert!(reqs[2].url.contains("/pets/{{id}}"), "{}", reqs[2].url);
    }

    #[test]
    fn swagger_v2_simple() {
        let json = r#"{
  "swagger": "2.0",
  "info": { "title": "User API", "version": "1.0" },
  "host": "api.example.com",
  "basePath": "/v1",
  "paths": {
    "/users": {
      "get": {
        "summary": "List users",
        "parameters": [
          { "name": "page", "in": "query", "type": "integer", "required": false }
        ],
        "responses": { "200": { "description": "OK" } }
      }
    }
  }
}"#;
        let result = import(json);
        assert!(result.is_ok(), "import failed: {:?}", result.err());
        let data = result.unwrap();
        assert_eq!(data.len(), 1);
        let ic = &data[0];
        let col = &ic.collection;
        let reqs = &ic.requests;
        assert_eq!(col.name, "User API");
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].url.starts_with("https://api.example.com/v1/users"));
    }

    fn by_summary<'a>(requests: &'a [SavedRequest], summary: &str) -> &'a SavedRequest {
        requests
            .iter()
            .find(|r| r.name == summary)
            .unwrap_or_else(|| panic!("no request named {summary}"))
    }

    #[test]
    fn security_fixture_maps_each_scheme_type_to_auth() {
        let spec = include_str!("../../tests/fixtures/openapi-security.json");
        let outcome = super::import(spec).unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let requests = &outcome.collections[0].requests;

        let basic = by_summary(requests, "Basic op");
        assert_eq!(basic.auth_type, AuthType::Basic);
        assert_eq!(basic.basic_user, "");
        assert_eq!(basic.basic_pass, "");

        let bearer = by_summary(requests, "Bearer op");
        assert_eq!(bearer.auth_type, AuthType::Bearer);
        assert_eq!(bearer.bearer_token, "");

        let key_header = by_summary(requests, "ApiKey header op");
        assert_eq!(key_header.auth_type, AuthType::ApiKey);
        assert_eq!(key_header.api_key_name, "X-Api-Key");
        assert_eq!(key_header.api_key_location, ApiKeyLocation::Header);
        assert_eq!(key_header.api_key_value, "");

        let key_query = by_summary(requests, "ApiKey query op");
        assert_eq!(key_query.auth_type, AuthType::ApiKey);
        assert_eq!(key_query.api_key_name, "api_key");
        assert_eq!(key_query.api_key_location, ApiKeyLocation::Query);

        let oauth = by_summary(requests, "OAuth2 op");
        assert_eq!(oauth.auth_type, AuthType::OAuth2);
        assert_eq!(
            oauth.oauth_auth_url,
            "https://auth.example.com/oauth/authorize"
        );
        assert_eq!(
            oauth.oauth_token_url,
            "https://auth.example.com/oauth/token"
        );
        // The operation's requirement scopes, not every scope the flow declares.
        assert_eq!(oauth.oauth_scopes, "read:pets");
        assert_eq!(oauth.oauth_client_id, "");
        assert_eq!(oauth.oauth_client_secret, "");
        assert_eq!(oauth.oauth_access_token, "");

        assert_eq!(by_summary(requests, "Open op").auth_type, AuthType::None);
    }

    #[test]
    fn security_round_trips_through_the_openapi_exporter() {
        use std::collections::BTreeMap;

        use crate::import::ExportOptions;

        fn auth_by_name(collections: &[ImportedCollection]) -> BTreeMap<String, String> {
            collections[0]
                .requests
                .iter()
                .map(|r| {
                    (
                        r.name.clone(),
                        format!(
                            "{:?}|{}|{}|{}|{}|{}",
                            r.auth_type,
                            r.api_key_name,
                            r.api_key_location.as_str(),
                            r.oauth_auth_url,
                            r.oauth_token_url,
                            r.oauth_scopes
                        ),
                    )
                })
                .collect()
        }

        let spec = include_str!("../../tests/fixtures/openapi-security.json");
        let first = super::import(spec).unwrap().collections;
        let exported = crate::import::openapi_export(
            &first[0],
            ExportOptions {
                include_secrets: true,
            },
        );
        let second = super::import(&exported).unwrap().collections;
        assert_eq!(auth_by_name(&first), auth_by_name(&second), "{exported}");
    }

    #[test]
    fn root_security_is_inherited_until_an_operation_overrides_it() {
        let spec = r#"{"openapi": "3.0.0", "info": {"title": "T"},
            "components": {"securitySchemes": {
                "bearerAuth": {"type": "http", "scheme": "bearer"},
                "basicAuth": {"type": "http", "scheme": "basic"}}},
            "security": [{"bearerAuth": []}],
            "paths": {
                "/inherit": {"get": {"summary": "Inherit"}},
                "/none": {"get": {"summary": "Explicit none", "security": []}},
                "/optional": {"get": {"summary": "Optional", "security": [{}]}},
                "/basic": {"get": {"summary": "Basic", "security": [{"basicAuth": []}]}}
            }}"#;
        let outcome = super::import(spec).unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let requests = &outcome.collections[0].requests;
        assert_eq!(by_summary(requests, "Inherit").auth_type, AuthType::Bearer);
        assert_eq!(
            by_summary(requests, "Explicit none").auth_type,
            AuthType::None
        );
        assert_eq!(by_summary(requests, "Optional").auth_type, AuthType::None);
        assert_eq!(by_summary(requests, "Basic").auth_type, AuthType::Basic);
    }

    #[test]
    fn unknown_and_unsupported_schemes_warn_and_import_without_auth() {
        let spec = r#"{"openapi": "3.0.0", "info": {"title": "T"},
            "components": {"securitySchemes": {
                "digestAuth": {"type": "http", "scheme": "digest"}}},
            "paths": {
                "/missing": {"get": {"summary": "Missing", "security": [{"missingAuth": []}]}},
                "/digest": {"get": {"summary": "Digest", "security": [{"digestAuth": []}]}}
            }}"#;
        let outcome = super::import(spec).unwrap();
        let requests = &outcome.collections[0].requests;
        assert_eq!(by_summary(requests, "Missing").auth_type, AuthType::None);
        assert_eq!(by_summary(requests, "Digest").auth_type, AuthType::Digest);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains("missingAuth") && w.contains("GET /missing")),
            "{:?}",
            outcome.warnings
        );
    }

    #[test]
    fn openid_connect_imports_as_oauth2_without_a_token_url() {
        let spec = r#"{"openapi": "3.0.0", "info": {"title": "T"},
            "components": {"securitySchemes": {
                "oidc": {"type": "openIdConnect",
                         "openIdConnectUrl": "https://idp.example.com/.well-known/openid-configuration"}}},
            "paths": {
                "/me": {"get": {"summary": "Me", "security": [{"oidc": ["openid"]}]}}
            }}"#;
        let outcome = super::import(spec).unwrap();
        let req = &outcome.collections[0].requests[0];
        assert_eq!(req.auth_type, AuthType::OAuth2);
        assert_eq!(
            req.oauth_auth_url,
            "https://idp.example.com/.well-known/openid-configuration"
        );
        assert_eq!(req.oauth_token_url, "");
        assert_eq!(req.oauth_scopes, "openid");
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains("OpenID Connect")),
            "{:?}",
            outcome.warnings
        );
    }

    #[test]
    fn oauth2_flow_scopes_are_the_fallback_when_a_requirement_names_none() {
        let spec = r#"{"openapi": "3.0.0", "info": {"title": "T"},
            "components": {"securitySchemes": {
                "oauthClient": {"type": "oauth2", "flows": {
                    "clientCredentials": {
                        "tokenUrl": "https://auth.example.com/token",
                        "scopes": {"billing:read": "Read billing"}}}}}},
            "paths": {
                "/billing": {"get": {"summary": "Billing", "security": [{"oauthClient": []}]}}
            }}"#;
        let outcome = super::import(spec).unwrap();
        let req = &outcome.collections[0].requests[0];
        assert_eq!(req.auth_type, AuthType::OAuth2);
        assert_eq!(req.oauth_auth_url, "");
        assert_eq!(req.oauth_token_url, "https://auth.example.com/token");
        assert_eq!(req.oauth_scopes, "billing:read");
    }

    #[test]
    fn swagger2_security_definitions_map_like_oas3_ones() {
        let spec = r#"{"swagger": "2.0", "info": {"title": "T", "version": "1"},
            "host": "api.example.com",
            "securityDefinitions": {
                "basicDef": {"type": "basic"},
                "keyDef": {"type": "apiKey", "name": "X-Key", "in": "query"},
                "oauthDef": {"type": "oauth2", "flow": "implicit",
                             "authorizationUrl": "https://auth.example.com/authorize",
                             "scopes": {"read": "Read", "write": "Write"}}},
            "security": [{"keyDef": []}],
            "paths": {
                "/basic": {"get": {"summary": "Basic", "security": [{"basicDef": []}]}},
                "/key": {"get": {"summary": "Key"}},
                "/oauth": {"get": {"summary": "Oauth scoped", "security": [{"oauthDef": ["read"]}]}},
                "/oauth-all": {"get": {"summary": "Oauth all", "security": [{"oauthDef": []}]}}
            }}"#;
        let outcome = super::import(spec).unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let requests = &outcome.collections[0].requests;
        assert_eq!(by_summary(requests, "Basic").auth_type, AuthType::Basic);

        let key = by_summary(requests, "Key");
        assert_eq!(key.auth_type, AuthType::ApiKey);
        assert_eq!(key.api_key_name, "X-Key");
        assert_eq!(key.api_key_location, ApiKeyLocation::Query);

        let scoped = by_summary(requests, "Oauth scoped");
        assert_eq!(scoped.auth_type, AuthType::OAuth2);
        assert_eq!(scoped.oauth_auth_url, "https://auth.example.com/authorize");
        assert_eq!(scoped.oauth_token_url, "");
        assert_eq!(scoped.oauth_scopes, "read");

        let all = by_summary(requests, "Oauth all");
        assert_eq!(all.oauth_scopes, "read write");
    }

    #[test]
    fn rejects_invalid_json() {
        let err = import("not json").unwrap_err();
        assert!(err.contains("JSON") || err.contains("YAML"));
    }

    #[test]
    fn refs_responses_and_path_params_survive_import() {
        let spec = r##"{
            "openapi": "3.0.0",
            "info": {"title": "Shop"},
            "servers": [{"url": "http://localhost:3000"}],
            "paths": {
                "/users/{id}": {
                    "parameters": [
                        {"name": "id", "in": "path", "required": true, "schema": {"type": "integer"}},
                        {"$ref": "#/components/parameters/Trace"}
                    ],
                    "get": {
                        "summary": "Get user",
                        "description": "One user by id.",
                        "responses": {
                            "200": {
                                "description": "The user",
                                "content": {"application/json": {"schema": {"$ref": "#/components/schemas/User"}}}
                            },
                            "404": {
                                "description": "Missing",
                                "content": {"application/json": {"example": {"error": "not found"}}}
                            }
                        }
                    }
                }
            },
            "components": {
                "parameters": {
                    "Trace": {"name": "X-Trace", "in": "header", "required": true, "schema": {"type": "string"}}
                },
                "schemas": {
                    "User": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "integer"},
                            "email": {"type": "string", "format": "email"},
                            "role": {"enum": ["admin", "member"]},
                            "friend": {"$ref": "#/components/schemas/User"}
                        }
                    }
                }
            }
        }"##;
        let outcome = super::import(spec).unwrap();
        let request = &outcome.collections[0].requests[0];
        assert_eq!(request.url, "http://localhost:3000/users/{{id}}");
        assert_eq!(request.docs, "One user by id.");
        assert!(
            request.headers.iter().any(|h| h.key == "X-Trace"),
            "path-item $ref parameter: {:?}",
            request.headers
        );
        assert_eq!(request.examples.len(), 2);
        let ok = &request.examples[0];
        assert_eq!(ok.response.status, 200);
        let body: Value = serde_json::from_str(&ok.response.body).unwrap();
        assert_eq!(body["email"], "user@example.com");
        assert_eq!(body["role"], "admin");
        assert!(
            body["friend"].is_object() || body["friend"].is_null(),
            "recursive ref terminates: {body}"
        );
        assert_eq!(request.examples[1].response.status, 404);
        assert!(request.examples[1].response.body.contains("not found"));
    }

    #[test]
    fn external_refs_warn_instead_of_vanishing() {
        let spec = r##"{"openapi": "3.0.0", "info": {"title": "T"}, "paths": {
            "/x": {"get": {"responses": {"200": {"description": "ok",
                "content": {"application/json": {"schema": {"$ref": "other.yaml#/Thing"}}}}}}}}}"##;
        let outcome = super::import(spec).unwrap();
        assert!(
            outcome.warnings.iter().any(|w| w.contains("other.yaml")),
            "{:?}",
            outcome.warnings
        );
    }
}
