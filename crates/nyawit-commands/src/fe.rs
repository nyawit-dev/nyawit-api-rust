//! Building a frontend from a collection (MCP review items 4 and 6):
//! JSON Schema inferred from the examples and last responses a
//! collection already holds, a TypeScript client module generated
//! from that schema, and the response-body shaping (`body_mode` /
//! `max_bytes`) that keeps a huge body from eating the agent's
//! context.
//!
//! Inference merges every sample it is given: object properties are
//! unioned, a property missing from some sample stops being
//! `required`, conflicting primitive types become a union, array
//! items merge across elements and samples, and a string that
//! always looks like a date-time / date / uuid / email / uri earns
//! that `format`. One sample can only ever say so much; the result
//! names how many samples each schema came from so the agent knows
//! how much to trust it.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

/// Infers one JSON Schema from every sample value.
pub(crate) fn infer_schema(samples: &[Value]) -> Value {
    let mut merged = Value::Null;
    let mut first = true;
    for sample in samples {
        let schema = schema_of(sample);
        if first {
            merged = schema;
            first = false;
        } else {
            merged = merge_schemas(&merged, &schema);
        }
    }
    if first { json!({}) } else { merged }
}

fn schema_of(value: &Value) -> Value {
    match value {
        Value::Null => json!({"type": "null"}),
        Value::Bool(_) => json!({"type": "boolean"}),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                json!({"type": "integer"})
            } else {
                json!({"type": "number"})
            }
        }
        Value::String(text) => match string_format(text) {
            Some(format) => json!({"type": "string", "format": format}),
            None => json!({"type": "string"}),
        },
        Value::Array(items) => {
            if items.is_empty() {
                json!({"type": "array", "items": {}})
            } else {
                json!({"type": "array", "items": infer_schema(items)})
            }
        }
        Value::Object(map) => {
            let mut properties = Map::new();
            let mut required = Vec::new();
            for (key, item) in map {
                properties.insert(key.clone(), schema_of(item));
                required.push(Value::String(key.clone()));
            }
            let mut schema = json!({"type": "object", "properties": properties});
            if !required.is_empty() {
                schema["required"] = Value::Array(required);
            }
            schema
        }
    }
}

fn string_format(text: &str) -> Option<&'static str> {
    let bytes = text.as_bytes();
    let digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    // 2026-12-27T00:00:00Z / with offset or fraction.
    if text.len() >= 20
        && digit(0)
        && digit(5)
        && digit(8)
        && bytes.get(4) == Some(&b'-')
        && bytes.get(7) == Some(&b'-')
        && bytes.get(10) == Some(&b'T')
        && bytes.get(13) == Some(&b':')
    {
        return Some("date-time");
    }
    if text.len() == 10
        && digit(0)
        && digit(5)
        && digit(8)
        && bytes.get(4) == Some(&b'-')
        && bytes.get(7) == Some(&b'-')
    {
        return Some("date");
    }
    if text.len() == 36
        && [8, 13, 18, 23].iter().all(|i| bytes.get(*i) == Some(&b'-'))
        && text.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
    {
        return Some("uuid");
    }
    if text.contains('@')
        && !text.contains(char::is_whitespace)
        && text
            .rsplit('@')
            .next()
            .is_some_and(|host| host.contains('.'))
    {
        return Some("email");
    }
    if (text.starts_with("https://") || text.starts_with("http://"))
        && !text.contains(char::is_whitespace)
    {
        return Some("uri");
    }
    None
}

/// Merges two inferred schemas: the schema both samples satisfy.
#[allow(clippy::too_many_lines)] // schema merge rules in one pass
pub(crate) fn merge_schemas(a: &Value, b: &Value) -> Value {
    if a == b {
        return a.clone();
    }
    if a.as_object().is_some_and(Map::is_empty) {
        return b.clone();
    }
    if b.as_object().is_some_and(Map::is_empty) {
        return a.clone();
    }
    let (Some(a_obj), Some(b_obj)) = (a.as_object(), b.as_object()) else {
        return json!({});
    };
    // anyOf unions flatten and de-duplicate.
    if a_obj.contains_key("anyOf") || b_obj.contains_key("anyOf") {
        let mut variants: Vec<Value> = Vec::new();
        for side in [a, b] {
            match side.get("anyOf").and_then(Value::as_array) {
                Some(list) => {
                    for variant in list {
                        push_variant(&mut variants, variant.clone());
                    }
                }
                None => push_variant(&mut variants, side.clone()),
            }
        }
        return if variants.len() == 1 {
            variants.remove(0)
        } else {
            json!({"anyOf": variants})
        };
    }
    let a_type = a_obj.get("type").and_then(Value::as_str);
    let b_type = b_obj.get("type").and_then(Value::as_str);
    match (a_type, b_type) {
        (Some("object"), Some("object")) => {
            let a_props = a_obj.get("properties").and_then(Value::as_object);
            let b_props = b_obj.get("properties").and_then(Value::as_object);
            let mut properties = Map::new();
            let mut keys: Vec<&String> = Vec::new();
            if let Some(props) = a_props {
                keys.extend(props.keys());
            }
            if let Some(props) = b_props {
                for key in props.keys() {
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
            for key in &keys {
                let merged = match (
                    a_props.and_then(|p| p.get(*key)),
                    b_props.and_then(|p| p.get(*key)),
                ) {
                    (Some(x), Some(y)) => merge_schemas(x, y),
                    (Some(x), None) => x.clone(),
                    (None, Some(y)) => y.clone(),
                    (None, None) => json!({}),
                };
                properties.insert((*key).clone(), merged);
            }
            let a_required = required_set(a_obj);
            let b_required = required_set(b_obj);
            let required: Vec<Value> = keys
                .iter()
                .filter(|key| a_required.contains(**key) && b_required.contains(**key))
                .map(|key| Value::String((*key).clone()))
                .collect();
            let mut schema = json!({"type": "object", "properties": properties});
            if !required.is_empty() {
                schema["required"] = Value::Array(required);
            }
            schema
        }
        (Some("array"), Some("array")) => {
            let items = match (a_obj.get("items"), b_obj.get("items")) {
                (Some(x), Some(y)) => merge_schemas(x, y),
                (Some(x), None) => x.clone(),
                (None, Some(y)) => y.clone(),
                (None, None) => json!({}),
            };
            json!({"type": "array", "items": items})
        }
        (Some(x), Some(y)) if x == y => {
            // Same primitive: a format survives only when both agree.
            let mut schema = json!({"type": x});
            if let (Some(fa), Some(fb)) = (
                a_obj.get("format").and_then(Value::as_str),
                b_obj.get("format").and_then(Value::as_str),
            ) && fa == fb
            {
                schema["format"] = json!(fa);
            }
            schema
        }
        // integer + number is just number.
        (Some("integer"), Some("number")) | (Some("number"), Some("integer")) => {
            json!({"type": "number"})
        }
        _ => {
            let mut variants = Vec::new();
            push_variant(&mut variants, a.clone());
            push_variant(&mut variants, b.clone());
            json!({"anyOf": variants})
        }
    }
}

fn required_set(object: &Map<String, Value>) -> Vec<String> {
    object
        .get("required")
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
}

fn push_variant(variants: &mut Vec<Value>, variant: Value) {
    // Merge into an existing variant of the same object/array shape
    // instead of listing near-duplicates.
    let kind = variant
        .get("type")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if matches!(kind.as_deref(), Some("object" | "array"))
        && let Some(existing) = variants
            .iter_mut()
            .find(|v| v.get("type").and_then(Value::as_str) == kind.as_deref())
    {
        *existing = merge_schemas(existing, &variant);
        return;
    }
    if !variants.contains(&variant) {
        variants.push(variant);
    }
}

/// How a response body returns to the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyMode {
    Full,
    Schema,
    Sample,
    None,
}

impl BodyMode {
    pub(crate) fn parse(args: &Value) -> Result<Self, String> {
        match args.get("body_mode").and_then(Value::as_str) {
            None | Some("full") => Ok(Self::Full),
            Some("schema") => Ok(Self::Schema),
            Some("sample") => Ok(Self::Sample),
            Some("none") => Ok(Self::None),
            Some(other) => Err(format!(
                "body_mode must be full, schema, sample or none, not '{other}'"
            )),
        }
    }
}

/// Default body cap: enough for a real API page, small enough that
/// one send cannot eat the agent's whole context.
pub(crate) const DEFAULT_MAX_BODY_BYTES: usize = 64 * 1024;
/// Hard ceiling whatever `max_bytes` asks for.
pub(crate) const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Cap for `return_content` payloads (exports, docs, reports):
/// larger default than a response body, same hard ceiling.
pub(crate) fn return_cap(args: &Value) -> usize {
    args.get("max_bytes")
        .and_then(Value::as_u64)
        .map_or(262_144, |n| usize::try_from(n).unwrap_or(MAX_BODY_BYTES))
        .clamp(1, MAX_BODY_BYTES)
}

pub(crate) fn max_bytes(args: &Value) -> usize {
    args.get("max_bytes")
        .and_then(Value::as_u64)
        .map_or(DEFAULT_MAX_BODY_BYTES, |n| {
            usize::try_from(n).unwrap_or(MAX_BODY_BYTES)
        })
        .clamp(1, MAX_BODY_BYTES)
}

/// Shapes `body` for return: `(text, extra fields)`. The full body
/// is recorded for `example.from_last_response` before shaping, so
/// shaping loses nothing the agent can later ask for by name.
pub(crate) fn shape_body(body: &str, mode: BodyMode, cap: usize) -> (String, Value) {
    match mode {
        BodyMode::None => (
            String::new(),
            json!({"body_mode": "none", "body_bytes": body.len()}),
        ),
        BodyMode::Schema => {
            let schema = serde_json::from_str::<Value>(body).map_or_else(
                |_| json!({"type": "string"}),
                |value| infer_schema(&[value]),
            );
            (
                String::new(),
                json!({"body_mode": "schema", "body_bytes": body.len(), "body_schema": schema}),
            )
        }
        BodyMode::Sample => {
            let sample = sample_of(body);
            let (text, truncated) = truncate_bytes(&sample, cap);
            (
                text,
                json!({"body_mode": "sample", "body_bytes": body.len(), "body_truncated": truncated}),
            )
        }
        BodyMode::Full => {
            let (text, truncated) = truncate_bytes(body, cap);
            let mut extra = json!({"body_bytes": body.len(), "body_truncated": truncated});
            if truncated {
                extra["body_hint"] = json!(
                    "body cut at max_bytes; use body_mode schema or sample, or raise max_bytes"
                );
            }
            (text, extra)
        }
    }
}

/// A representative slice: for JSON, arrays keep their first two
/// items and long strings are cut, recursively; anything else is
/// its first lines.
fn sample_of(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(value) => serde_json::to_string_pretty(&sample_value(&value, 0)).unwrap_or_default(),
        Err(_) => body.lines().take(20).collect::<Vec<_>>().join("\n"),
    }
}

fn sample_value(value: &Value, depth: usize) -> Value {
    if depth > 6 {
        return json!("…");
    }
    match value {
        Value::Array(items) => {
            let mut out: Vec<Value> = items
                .iter()
                .take(2)
                .map(|item| sample_value(item, depth + 1))
                .collect();
            if items.len() > 2 {
                out.push(json!(format!("… {} more items", items.len() - 2)));
            }
            Value::Array(out)
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), sample_value(item, depth + 1)))
                .collect(),
        ),
        Value::String(text) if text.chars().count() > 200 => {
            json!(format!("{}…", text.chars().take(200).collect::<String>()))
        }
        other => other.clone(),
    }
}

pub(crate) fn truncate_bytes(text: &str, cap: usize) -> (String, bool) {
    if text.len() <= cap {
        return (text.to_owned(), false);
    }
    let mut end = cap;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

/// One endpoint as the TypeScript generator sees it.
pub(crate) struct Endpoint {
    pub name: String,
    pub path: String,
    pub method: String,
    pub url: String,
    pub request_schema: Option<Value>,
    /// `(status, schema)` per known response, best first.
    pub responses: Vec<(u16, Value)>,
    pub query_params: Vec<String>,
    pub path_params: Vec<String>,
}

/// A TypeScript client module for a whole collection: one interface
/// per request/response shape, one typed function per endpoint, a
/// shared `request` helper with error handling, and credentials
/// taken from options — never baked in. The agent writes this into
/// the frontend it is building; nothing here is saved for it.
#[allow(clippy::too_many_lines)] // one generated client document
pub(crate) fn typescript_client(
    collection: &str,
    base_url_var: &str,
    endpoints: &[Endpoint],
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "// Generated by Nyawit API from the \"{collection}\" collection.\n\
         // Types are inferred from saved examples and last responses;\n\
         // regenerate after the API changes instead of editing by hand.\n\n"
    ));
    out.push_str(
        "export interface NyawitClientOptions {\n  baseUrl: string;\n  /** Bearer token, API key or cookie value, when the API needs one. */\n  token?: string;\n  headers?: Record<string, string>;\n  fetch?: typeof fetch;\n}\n\n\
         export class NyawitApiError extends Error {\n  constructor(\n    public status: number,\n    public body: unknown,\n    message?: string,\n  ) {\n    super(message ?? `Request failed with ${status}`);\n    this.name = \"NyawitApiError\";\n  }\n}\n\n",
    );
    let mut used_names: BTreeMap<String, usize> = BTreeMap::new();
    let mut functions = String::new();
    for endpoint in endpoints {
        let base = pascal_case(&endpoint.name);
        let count = used_names.entry(base.clone()).or_insert(0);
        *count += 1;
        let name = if *count > 1 {
            format!("{base}{count}")
        } else {
            base
        };
        let mut params: Vec<String> = Vec::new();
        for param in &endpoint.path_params {
            params.push(format!("{}: string | number", camel_case(param)));
        }
        let request_type = endpoint.request_schema.as_ref().map(|schema| {
            let type_name = format!("{name}Request");
            out.push_str(&format!(
                "export type {type_name} = {};\n\n",
                ts_type(schema, 0)
            ));
            type_name
        });
        if let Some(type_name) = &request_type {
            params.push(format!("body: {type_name}"));
        }
        if !endpoint.query_params.is_empty() {
            let fields: Vec<String> = endpoint
                .query_params
                .iter()
                .map(|param| format!("{}?: string | number | boolean", ts_key(param)))
                .collect();
            params.push(format!("query?: {{ {} }}", fields.join("; ")));
        }
        let success = endpoint
            .responses
            .iter()
            .find(|(status, _)| (200..300).contains(status))
            .or_else(|| endpoint.responses.first());
        let response_type = match success {
            Some((status, schema)) => {
                let type_name = format!("{name}Response");
                out.push_str(&format!(
                    "/** Response {status} of {} {} */\nexport type {type_name} = {};\n\n",
                    endpoint.method,
                    endpoint.path,
                    ts_type(schema, 0)
                ));
                type_name
            }
            None => "unknown".to_owned(),
        };
        for (status, schema) in &endpoint.responses {
            if Some(*status) != success.map(|(s, _)| *s) && *status >= 400 {
                out.push_str(&format!(
                    "/** Error response {status} of {} {} */\nexport type {name}Error{status} = {};\n\n",
                    endpoint.method,
                    endpoint.path,
                    ts_type(schema, 0)
                ));
            }
        }
        let fn_name = camel_case(&name);
        let url = ts_url(&endpoint.url, base_url_var);
        let mut call_args = vec![
            "options".to_owned(),
            format!("\"{}\"", endpoint.method),
            url,
        ];
        call_args.push(
            request_type
                .as_ref()
                .map_or_else(|| "undefined".to_owned(), |_| "body".to_owned()),
        );
        call_args.push(if endpoint.query_params.is_empty() {
            "undefined".to_owned()
        } else {
            "query".to_owned()
        });
        let signature = if params.is_empty() {
            "options: NyawitClientOptions".to_owned()
        } else {
            format!("options: NyawitClientOptions, {}", params.join(", "))
        };
        functions.push_str(&format!(
            "/** {} {} — {} */\nexport function {fn_name}({signature}): Promise<{response_type}> {{\n  return request<{}>({});\n}}\n\n",
            endpoint.method,
            endpoint.path,
            endpoint.name,
            response_type,
            call_args.join(", ")
        ));
    }
    out.push_str(&functions);
    out.push_str(
        "async function request<T>(\n  options: NyawitClientOptions,\n  method: string,\n  path: string,\n  body?: unknown,\n  query?: Record<string, string | number | boolean | undefined>,\n): Promise<T> {\n  const url = new URL(path, options.baseUrl.endsWith(\"/\") ? options.baseUrl : `${options.baseUrl}/`);\n  for (const [key, value] of Object.entries(query ?? {})) {\n    if (value !== undefined) url.searchParams.set(key, String(value));\n  }\n  const response = await (options.fetch ?? fetch)(url, {\n    method,\n    headers: {\n      ...(body === undefined ? {} : { \"Content-Type\": \"application/json\" }),\n      ...(options.token ? { Authorization: `Bearer ${options.token}` } : {}),\n      ...options.headers,\n    },\n    body: body === undefined ? undefined : JSON.stringify(body),\n  });\n  const text = await response.text();\n  const data: unknown = text ? safeJson(text) : undefined;\n  if (!response.ok) throw new NyawitApiError(response.status, data);\n  return data as T;\n}\n\nfunction safeJson(text: string): unknown {\n  try {\n    return JSON.parse(text) as unknown;\n  } catch {\n    return text;\n  }\n}\n",
    );
    out
}

/// The endpoint URL as a TS template: `{{baseUrl}}` and the origin
/// come off (the client's `baseUrl` supplies them), path params
/// become `${param}` interpolations.
fn ts_url(url: &str, base_url_var: &str) -> String {
    let mut path = url.to_owned();
    for prefix in [
        format!("{{{{{base_url_var}}}}}"),
        "{{baseUrl}}".to_owned(),
        "{{base_url}}".to_owned(),
    ] {
        if let Some(rest) = path.strip_prefix(&prefix) {
            path = rest.to_owned();
            break;
        }
    }
    if let Some(scheme_end) = path.find("://")
        && let Some(slash) = path[scheme_end + 3..].find('/')
    {
        path = path[scheme_end + 3 + slash..].to_owned();
    }
    let path = path.split(['?', '#']).next().unwrap_or("").to_owned();
    let mut out = String::new();
    let mut rest = path.as_str();
    while let Some(start) = rest.find(['{', ':']) {
        let (head, tail) = rest.split_at(start);
        out.push_str(head);
        if tail.starts_with("{{")
            && let Some(end) = tail.find("}}")
        {
            let var = tail[2..end].trim();
            out.push_str(&format!("${{{}}}", camel_case(var)));
            rest = &tail[end + 2..];
            continue;
        }
        if tail.starts_with('{')
            && let Some(end) = tail.find('}')
        {
            let var = tail[1..end].trim();
            out.push_str(&format!("${{{}}}", camel_case(var)));
            rest = &tail[end + 1..];
            continue;
        }
        // `:name` path param, only at a segment boundary.
        let after_colon = &tail[1..];
        let name_len = after_colon
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .map(char::len_utf8)
            .sum::<usize>();
        if name_len > 0 && (head.is_empty() || head.ends_with('/')) {
            out.push_str(&format!("${{{}}}", camel_case(&after_colon[..name_len])));
            rest = &after_colon[name_len..];
        } else {
            out.push_str(&tail[..1]);
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    let path = out.trim_start_matches('/');
    format!("`{path}`")
}

/// Path parameter names in a URL template: `{id}`, `:id`, and
/// `{{id}}` in a path segment (but not the leading `{{baseUrl}}`).
pub(crate) fn path_params_of(url: &str) -> Vec<String> {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let mut params = Vec::new();
    for segment in path.split('/') {
        let name = if segment.starts_with("{{") && segment.ends_with("}}") && segment.len() > 4 {
            Some(segment[2..segment.len() - 2].trim())
        } else if segment.starts_with('{') && segment.ends_with('}') && segment.len() > 2 {
            Some(segment[1..segment.len() - 1].trim())
        } else {
            segment.strip_prefix(':')
        };
        if let Some(name) = name
            && !name.is_empty()
            && !matches!(name, "baseUrl" | "base_url" | "baseURL")
            && !params.iter().any(|p: &String| p == name)
        {
            params.push(name.to_owned());
        }
    }
    params
}

fn ts_type(schema: &Value, depth: usize) -> String {
    if depth > 8 {
        return "unknown".to_owned();
    }
    if let Some(variants) = schema.get("anyOf").and_then(Value::as_array) {
        let parts: Vec<String> = variants.iter().map(|v| ts_type(v, depth + 1)).collect();
        return parts.join(" | ");
    }
    if let Some(variants) = schema.get("oneOf").and_then(Value::as_array) {
        let parts: Vec<String> = variants.iter().map(|v| ts_type(v, depth + 1)).collect();
        return parts.join(" | ");
    }
    if let Some(values) = schema.get("enum").and_then(Value::as_array) {
        let parts: Vec<String> = values
            .iter()
            .map(|v| match v {
                Value::String(text) => format!("\"{}\"", text.replace('"', "\\\"")),
                other => other.to_string(),
            })
            .collect();
        if !parts.is_empty() {
            return parts.join(" | ");
        }
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("string") => "string".to_owned(),
        Some("integer" | "number") => "number".to_owned(),
        Some("boolean") => "boolean".to_owned(),
        Some("null") => "null".to_owned(),
        Some("array") => {
            let items = schema
                .get("items")
                .map_or_else(|| "unknown".to_owned(), |items| ts_type(items, depth + 1));
            if items.contains(" | ") || items.contains('{') {
                format!("Array<{items}>")
            } else {
                format!("{items}[]")
            }
        }
        Some("object") => {
            let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
                return "Record<string, unknown>".to_owned();
            };
            if properties.is_empty() {
                return "Record<string, unknown>".to_owned();
            }
            let required =
                required_set(schema.as_object().expect("schema with a type is an object"));
            let indent = "  ".repeat(depth + 1);
            let closing = "  ".repeat(depth);
            let fields: Vec<String> = properties
                .iter()
                .map(|(key, value)| {
                    let optional = if required.iter().any(|r| r == key) {
                        ""
                    } else {
                        "?"
                    };
                    format!(
                        "{indent}{}{optional}: {};",
                        ts_key(key),
                        ts_type(value, depth + 1)
                    )
                })
                .collect();
            format!("{{\n{}\n{closing}}}", fields.join("\n"))
        }
        _ => "unknown".to_owned(),
    }
}

fn ts_key(key: &str) -> String {
    let valid = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !key.chars().next().is_some_and(|c| c.is_ascii_digit());
    if valid {
        key.to_owned()
    } else {
        format!("\"{}\"", key.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

pub(crate) fn pascal_case(text: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            if upper {
                out.extend(ch.to_uppercase());
                upper = false;
            } else {
                out.push(ch);
            }
        } else {
            upper = true;
        }
    }
    if out.is_empty() || out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("Request{out}")
    } else {
        out
    }
}

pub(crate) fn camel_case(text: &str) -> String {
    let pascal = pascal_case(text);
    let mut chars = pascal.chars();
    match chars.next() {
        Some(first) => first.to_ascii_lowercase().to_string() + chars.as_str(),
        None => "request".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inference_merges_samples_and_drops_missing_required() {
        let schema = infer_schema(&[
            json!({"id": 1, "name": "a", "tags": ["x"], "created_at": "2026-12-27T00:00:00Z"}),
            json!({"id": 2, "name": null, "tags": [], "extra": true}),
        ]);
        assert_eq!(schema["properties"]["id"]["type"], "integer");
        assert_eq!(
            schema["properties"]["name"]["anyOf"][0]["type"], "string",
            "{schema}"
        );
        assert_eq!(schema["properties"]["tags"]["items"]["type"], "string");
        assert_eq!(schema["properties"]["created_at"]["format"], "date-time");
        let required: Vec<&str> = schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(required.contains(&"id"), "{required:?}");
        assert!(!required.contains(&"extra"), "{required:?}");
        assert!(!required.contains(&"created_at"), "{required:?}");
    }

    #[test]
    fn integer_and_number_merge_to_number() {
        let schema = infer_schema(&[json!(1), json!(1.5)]);
        assert_eq!(schema["type"], "number");
    }

    #[test]
    fn body_modes_shape_and_cap() {
        let body = format!("{{\"items\": [{}]}}", "1,".repeat(5000));
        let (text, extra) = shape_body(&body, BodyMode::Full, 100);
        assert_eq!(text.len(), 100);
        assert_eq!(extra["body_truncated"], true);
        let (_, extra) = shape_body("{\"a\": 1}", BodyMode::Schema, 100);
        assert_eq!(extra["body_schema"]["properties"]["a"]["type"], "integer");
        let (text, _) = shape_body("[1,2,3,4]", BodyMode::Sample, 1000);
        assert!(text.contains("more items"), "{text}");
        let (text, extra) = shape_body("hello", BodyMode::None, 100);
        assert!(text.is_empty() && extra["body_bytes"] == 5);
    }

    #[test]
    fn typescript_client_has_types_functions_and_no_secret() {
        let endpoints = vec![Endpoint {
            name: "List users".to_owned(),
            path: "users/List users".to_owned(),
            method: "GET".to_owned(),
            url: "{{baseUrl}}/users/{id}".to_owned(),
            request_schema: None,
            responses: vec![
                (200, infer_schema(&[json!({"id": 1, "email": "a@b.co"})])),
                (404, infer_schema(&[json!({"error": "no"})])),
            ],
            query_params: vec!["page".to_owned()],
            path_params: vec!["id".to_owned()],
        }];
        let code = typescript_client("Shop", "baseUrl", &endpoints);
        for needle in [
            "export type ListUsersResponse",
            "email: string",
            "export type ListUsersError404",
            "export function listUsers(options: NyawitClientOptions, id: string | number",
            "`users/${id}`",
            "NyawitApiError",
        ] {
            assert!(code.contains(needle), "{needle} missing:\n{code}");
        }
    }

    #[test]
    fn path_params_cover_brace_colon_and_variable_forms() {
        assert_eq!(
            path_params_of("{{baseUrl}}/users/{id}/posts/:postId?x=1"),
            ["id", "postId"]
        );
        assert_eq!(
            path_params_of("https://api.example.com/health"),
            Vec::<String>::new()
        );
    }
}
