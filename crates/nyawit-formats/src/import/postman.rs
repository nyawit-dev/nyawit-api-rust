//! Postman collections and environments: import of the v2.0 and v2.1
//! collection formats and of environment files, export as v2.1.
//!
//! Descriptions land in `docs` (the full markdown) with the first line
//! as the short `description`, and saved response examples become the
//! request's examples, so both round-trip. Row descriptions on headers
//! or parameters still warn: rows have nowhere to keep them. Collection and folder scripts and auth are inherited by the
//! requests under them, as Postman runs them; on export each request
//! carries the scripts and auth it ended up with. Environments hold no
//! disabled variables, so a disabled one is warned about and left out.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use nyawit_core::domain::{
    collection::{Collection, ExampleRequest, ExampleResponse, RequestExample, SavedRequest},
    environment::AppEnvironment,
    group::{ImportedCollection, ImportedGroup},
    request::{
        ApiKeyLocation, AuthType, BinaryBody, BodyType, FormField, FormFieldType, HttpMethod,
        KeyValue, RawBodyType, reconcile_url_params,
    },
};
use nyawit_core::secrets::{is_credential_name, is_secret_value};
use nyawit_core::text::is_json_document;

use super::{ExportOptions, ImportOutcome};

// ── The Postman format ────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct PostmanCollection {
    info: PostmanInfo,
    item: Vec<PostmanItem>,
    /// Inherited by every folder and request that doesn't set its own.
    auth: Option<PostmanAuth>,
    /// The collection's variables, read by [`variables`].
    variable: Option<Value>,
    /// Collection-level `prerequest`/`test` scripts, read by [`scripts`].
    event: Option<Value>,
}

#[derive(Deserialize)]
struct PostmanInfo {
    name: String,
    description: Option<Value>,
}

/// One entry of an `item` list. Postman tells a folder from a request only
/// by which field is present, so an entry is read loosely first and sorted
/// out in `TryFrom<RawItem>`. That way a broken entry is reported by name,
/// with the real reason, instead of as "did not match any variant".
///
/// Both payloads are boxed: each is hundreds of bytes, mostly unused `Option`s.
#[derive(Deserialize)]
#[serde(try_from = "RawItem")]
enum PostmanItem {
    Folder(Box<PostmanFolder>),
    Request(Box<PostmanRequestItem>),
}

#[derive(Deserialize)]
#[serde(expecting = "a Postman item (a request or a folder)")]
struct RawItem {
    #[serde(default)]
    name: String,
    item: Option<Vec<PostmanItem>>,
    /// Raw JSON, parsed in `try_from`, so its errors can name the item.
    request: Option<Value>,
    /// A folder's auth. A request's auth lives inside `request`.
    auth: Option<Value>,
    /// `prerequest`/`test` scripts, read by [`scripts`].
    event: Option<Value>,
    description: Option<Value>,
    /// Saved response examples, imported as the request's examples.
    response: Option<Value>,
    /// `protocolProfileBehavior`: per-request redirect behaviour.
    #[serde(rename = "protocolProfileBehavior")]
    protocol_profile_behavior: Option<Value>,
}

struct PostmanFolder {
    name: String,
    item: Vec<PostmanItem>,
    auth: Option<PostmanAuth>,
    event: Option<Value>,
    description: Option<Value>,
}

struct PostmanRequestItem {
    name: String,
    request: PostmanRequest,
    event: Option<Value>,
    description: Option<Value>,
    response: Option<Value>,
    protocol_profile_behavior: Option<Value>,
}

/// Why an entry of an `item` list can't be imported. `serde_json` appends the
/// line and column of the entry.
#[derive(Debug)]
enum ItemError {
    /// No `request` and no `item`: neither a request nor a folder.
    Unrecognised { name: String },
    Request {
        name: String,
        reason: serde_json::Error,
    },
    FolderAuth {
        name: String,
        reason: serde_json::Error,
    },
}

impl std::fmt::Display for ItemError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unrecognised { name } => write!(
                f,
                "item \"{name}\" is neither a request nor a folder: it has no \"request\" or \"item\""
            ),
            Self::Request { name, reason } => write!(f, "request \"{name}\" is invalid: {reason}"),
            Self::FolderAuth { name, reason } => {
                write!(f, "folder \"{name}\" has invalid auth: {reason}")
            }
        }
    }
}

impl TryFrom<RawItem> for PostmanItem {
    type Error = ItemError;

    fn try_from(raw: RawItem) -> Result<Self, ItemError> {
        let RawItem {
            name,
            item,
            request,
            auth,
            event,
            description,
            response,
            protocol_profile_behavior,
        } = raw;
        if let Some(item) = item {
            let auth = auth
                .map(serde_json::from_value)
                .transpose()
                .map_err(|reason| ItemError::FolderAuth {
                    name: name.clone(),
                    reason,
                })?;
            return Ok(Self::Folder(Box::new(PostmanFolder {
                name,
                item,
                auth,
                event,
                description,
            })));
        }
        let request = match request {
            // Both schema versions allow the short form `"request": "<url>"`.
            Some(Value::String(url)) => PostmanRequest::from_url(url),
            Some(value) => serde_json::from_value(value).map_err(|reason| ItemError::Request {
                name: name.clone(),
                reason,
            })?,
            None => return Err(ItemError::Unrecognised { name }),
        };
        Ok(Self::Request(Box::new(PostmanRequestItem {
            name,
            request,
            event,
            description,
            response,
            protocol_profile_behavior,
        })))
    }
}

#[derive(Deserialize, Default)]
struct PostmanRequest {
    method: Option<String>,
    url: Option<PostmanUrl>,
    header: Option<PostmanHeaders>,
    body: Option<PostmanBody>,
    auth: Option<PostmanAuth>,
    description: Option<Value>,
}

impl PostmanRequest {
    /// The short form `"request": "<url>"`, which means a plain GET.
    fn from_url(url: String) -> Self {
        Self {
            url: Some(PostmanUrl::Raw(url)),
            ..Self::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PostmanUrl {
    Raw(String),
    Object(Box<PostmanUrlObject>),
}

#[derive(Deserialize)]
struct PostmanUrlObject {
    raw: Option<String>,
    protocol: Option<String>,
    /// Labels (`["api", "example", "com"]`) or the whole host as one string.
    host: Option<Value>,
    port: Option<String>,
    /// Segments, each a string or a `{"value": …}` object, or one string.
    path: Option<Value>,
    query: Option<Vec<PostmanParam>>,
    /// The values of `:name` path segments, read by [`path_variables`].
    variable: Option<Value>,
    hash: Option<String>,
}

impl PostmanUrlObject {
    /// `raw`, or the URL rebuilt from its parts when a file leaves `raw` out.
    fn url(&self) -> String {
        if let Some(raw) = &self.raw {
            return raw.clone();
        }
        let mut url = String::new();
        if let Some(protocol) = &self.protocol {
            url.push_str(protocol);
            url.push_str("://");
        }
        url.push_str(&joined(self.host.as_ref(), "."));
        if let Some(port) = &self.port {
            url.push(':');
            url.push_str(port);
        }
        let path = joined(self.path.as_ref(), "/");
        if !path.is_empty() {
            url.push('/');
            url.push_str(path.trim_start_matches('/'));
        }
        if let Some(hash) = &self.hash
            && !hash.is_empty()
        {
            url.push('#');
            url.push_str(hash.trim_start_matches('#'));
        }
        url
    }
}

/// A host or path given either as one string or as a list of parts.
fn joined(parts: Option<&Value>, separator: &str) -> String {
    let part = |value: &Value| match value {
        Value::String(text) => text.clone(),
        other => other
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    };
    match parts {
        Some(Value::Array(parts)) => parts.iter().map(part).collect::<Vec<_>>().join(separator),
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

#[derive(Deserialize)]
struct PostmanHeader {
    key: String,
    /// Missing or `null` in some exports; read as empty.
    value: Option<Value>,
    #[serde(default)]
    disabled: bool,
    enabled: Option<bool>,
    description: Option<Value>,
}

impl PostmanHeader {
    fn is_disabled(&self) -> bool {
        row_disabled(self.disabled, self.enabled)
    }

    fn value_text(&self) -> String {
        self.value.as_ref().and_then(value_text).unwrap_or_default()
    }
}

/// The `header` field: v2.1 writes a list of rows, v2.0 also allows one
/// `"Key: value"` line per header in a single string.
struct PostmanHeaders(Vec<PostmanHeader>);

impl<'de> Deserialize<'de> for PostmanHeaders {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct HeadersVisitor;

        impl<'de> serde::de::Visitor<'de> for HeadersVisitor {
            type Value = PostmanHeaders;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a sequence of headers, or header lines as one string")
            }

            fn visit_seq<A>(self, seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                Vec::<PostmanHeader>::deserialize(serde::de::value::SeqAccessDeserializer::new(seq))
                    .map(PostmanHeaders)
            }

            fn visit_str<E>(self, text: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(PostmanHeaders(
                    text.lines()
                        .filter_map(|line| line.split_once(':'))
                        .map(|(key, value)| PostmanHeader {
                            key: key.trim().to_owned(),
                            value: Some(Value::String(value.trim().to_owned())),
                            disabled: false,
                            enabled: None,
                            description: None,
                        })
                        .filter(|h| !h.key.is_empty())
                        .collect(),
                ))
            }
        }

        deserializer.deserialize_any(HeadersVisitor)
    }
}

/// Whether a row is off: v2.1 spells it `disabled: true`, v2.0 rows carry
/// `enabled: false` instead.
fn row_disabled(disabled: bool, enabled: Option<bool>) -> bool {
    disabled || enabled == Some(false)
}

/// A query param or an `urlencoded` body field.
#[derive(Deserialize)]
struct PostmanParam {
    key: String,
    value: Option<Value>,
    #[serde(default)]
    disabled: bool,
    enabled: Option<bool>,
    description: Option<Value>,
}

impl PostmanParam {
    fn is_disabled(&self) -> bool {
        row_disabled(self.disabled, self.enabled)
    }

    fn value_text(&self) -> String {
        self.value.as_ref().and_then(value_text).unwrap_or_default()
    }
}

#[derive(Deserialize)]
struct PostmanBody {
    mode: Option<String>,
    raw: Option<String>,
    options: Option<PostmanBodyOptions>,
    formdata: Option<Vec<PostmanFormField>>,
    urlencoded: Option<Vec<PostmanParam>>,
    graphql: Option<PostmanGraphQl>,
    file: Option<PostmanFileBody>,
    #[serde(default)]
    disabled: bool,
}

/// A `file`/`binary` body: the path Postman named, never its bytes.
#[derive(Deserialize)]
struct PostmanFileBody {
    src: Option<String>,
}

#[derive(Deserialize)]
struct PostmanBodyOptions {
    raw: Option<PostmanRawOptions>,
}

/// What a raw body's text is: `json`, `text`, `xml`, `html` or `javascript`.
#[derive(Deserialize)]
struct PostmanRawOptions {
    language: Option<String>,
}

/// Postman's GraphQL body: the query and its variables live side by side. Older
/// exports carry the variables as a JSON *string*, newer ones as an object, so
/// both shapes are accepted and normalised to text.
#[derive(Deserialize)]
struct PostmanGraphQl {
    query: Option<String>,
    variables: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostmanFormField {
    key: String,
    value: Option<String>,
    #[serde(rename = "type", default)]
    field_type: String,
    #[serde(default)]
    disabled: bool,
    enabled: Option<bool>,
    description: Option<Value>,
    /// A file field's path: one string, or a list when it holds several files.
    src: Option<Value>,
    content_type: Option<String>,
}

impl PostmanFormField {
    /// The first file a file field names.
    fn file_name(&self) -> Option<String> {
        match self.src.as_ref()? {
            Value::String(path) => Some(path.clone()),
            Value::Array(paths) => paths.iter().find_map(Value::as_str).map(str::to_owned),
            _ => None,
        }
        .filter(|path| !path.is_empty())
    }
}

/// An `auth` block. Only the settings of schemes Nyawit API can send are read;
/// any other scheme is known by its `type` alone.
#[derive(Deserialize)]
struct PostmanAuth {
    #[serde(rename = "type")]
    kind: String,
    bearer: Option<AuthSettings>,
    basic: Option<AuthSettings>,
    apikey: Option<AuthSettings>,
    jwt: Option<AuthSettings>,
    digest: Option<AuthSettings>,
    ntlm: Option<AuthSettings>,
    awsv4: Option<AuthSettings>,
    oauth1: Option<AuthSettings>,
}

/// One scheme's settings: v2.1 writes a `[{"key", "value"}]` list, v2.0 a
/// plain object.
#[derive(Deserialize)]
#[serde(untagged)]
enum AuthSettings {
    List(Vec<AuthSetting>),
    Map(serde_json::Map<String, Value>),
}

#[derive(Deserialize)]
struct AuthSetting {
    key: String,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    disabled: bool,
}

impl AuthSettings {
    /// The setting `key` as text. Booleans and numbers (`isSecretBase64Encoded:
    /// false`) come back in their JSON spelling.
    fn get(&self, key: &str) -> Option<String> {
        let value = match self {
            Self::List(list) => list
                .iter()
                .find(|s| s.key == key && !s.disabled)
                .map(|s| &s.value),
            Self::Map(map) => map.get(key),
        };
        value_text(value?)
    }
}

/// A setting or variable value as text: numbers and booleans in their JSON
/// spelling, and `null` as nothing.
fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// Whether a `variable` entry is off (`disabled: true` or `enabled: false`).
fn variable_disabled(entry: &Value) -> bool {
    entry
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || entry.get("enabled").and_then(Value::as_bool) == Some(false)
}

/// The `(key, value)` pairs of a `variable` list. An entry without a key, or
/// a list that isn't one, is skipped rather than failing the import. With
/// `keep_disabled`, a disabled entry stays with an empty value: a path
/// variable then becomes a `{{placeholder}}` instead of a literal `:name`.
fn variable_pairs(list: Option<&Value>, keep_disabled: bool) -> Vec<(String, String)> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|v| keep_disabled || !variable_disabled(v))
        .filter_map(|v| {
            let key = v
                .get("key")
                .or_else(|| v.get("id"))
                .and_then(Value::as_str)?;
            let value = if variable_disabled(v) {
                String::new()
            } else {
                v.get("value").and_then(value_text).unwrap_or_default()
            };
            (!key.is_empty()).then(|| (key.to_owned(), value))
        })
        .collect()
}

/// The enabled `(key, value)` pairs of a `variable` list.
fn variables(list: Option<&Value>) -> Vec<(String, String)> {
    variable_pairs(list, false)
}

/// The `(key, value)` pairs of a URL's path variables, disabled ones kept
/// with no value.
fn path_variables(list: Option<&Value>) -> Vec<(String, String)> {
    variable_pairs(list, true)
}

/// The names of a `variable` list's disabled entries, for the warning that
/// an environment can't hold them.
fn disabled_variables(list: Option<&Value>) -> Vec<String> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|v| variable_disabled(v))
        .filter_map(|v| {
            v.get("key")
                .or_else(|| v.get("id"))
                .and_then(Value::as_str)
                .filter(|key| !key.is_empty())
                .map(str::to_owned)
        })
        .collect()
}

/// A `description` field as text: a plain string, or the
/// `{"content": …, "format": …}` object v2.1 also allows.
fn description_text(description: Option<&Value>) -> String {
    match description {
        Some(Value::String(text)) => text.clone(),
        Some(object) => object
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        None => String::new(),
    }
}

/// A Postman description as Nyawit API's `(description, docs)`: the
/// first non-empty line (markdown heading marks stripped) is the short
/// description; the full text is the docs when it says more than that
/// line.
fn split_description(description: Option<&Value>) -> (String, String) {
    let text = description_text(description);
    let text = text.trim();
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

/// The saved response examples of an item, as request examples. The
/// `originalRequest` a saved example carries becomes the example's
/// request half; without one, the request itself stands in.
fn saved_examples(item: &PostmanRequestItem, req: &SavedRequest) -> Vec<RequestExample> {
    let Some(responses) = item.response.as_ref().and_then(Value::as_array) else {
        return Vec::new();
    };
    responses
        .iter()
        .map(|response| {
            let text = |key: &str| {
                response
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            let original = response.get("originalRequest");
            let example_request = match original {
                Some(original) => {
                    let url = match original.get("url") {
                        Some(Value::String(url)) => url.clone(),
                        Some(object) => object
                            .get("raw")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        None => String::new(),
                    };
                    ExampleRequest {
                        method: original
                            .get("method")
                            .and_then(Value::as_str)
                            .and_then(|m| m.parse().ok())
                            .unwrap_or(HttpMethod::Get),
                        url,
                        headers: header_rows(original.get("header")),
                        params: Vec::new(),
                        body_type: if original
                            .get("body")
                            .and_then(|body| body.get("raw"))
                            .and_then(Value::as_str)
                            .is_some_and(|raw| !raw.is_empty())
                        {
                            BodyType::Raw(RawBodyType::Json)
                        } else {
                            BodyType::None
                        },
                        body: original
                            .get("body")
                            .and_then(|body| body.get("raw"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    }
                }
                None => ExampleRequest {
                    method: req.method.clone(),
                    url: req.url.clone(),
                    headers: req.headers.clone(),
                    params: req.params.clone(),
                    body_type: req.body_type,
                    body: req.body.clone(),
                },
            };
            RequestExample {
                name: {
                    let name = text("name");
                    if name.is_empty() {
                        "Example".into()
                    } else {
                        name
                    }
                },
                description: description_text(response.get("description")),
                request: example_request,
                response: ExampleResponse {
                    status: response
                        .get("code")
                        .and_then(Value::as_u64)
                        .and_then(|code| u16::try_from(code).ok())
                        .unwrap_or_default(),
                    status_text: text("status"),
                    headers: header_rows(response.get("header")),
                    body_type: text("_postman_previewlanguage"),
                    body: text("body"),
                },
            }
        })
        .collect()
}

/// Postman header rows (`[{key, value, disabled}]`) as key-values.
fn header_rows(value: Option<&Value>) -> Vec<KeyValue> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let key = row.get("key").and_then(Value::as_str)?;
            (!key.is_empty()).then(|| {
                key_value(
                    key,
                    row.get("value").and_then(Value::as_str).unwrap_or_default(),
                    row.get("disabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                )
            })
        })
        .collect()
}

/// The `(pre-request, test)` scripts of an `event` list. `exec` is a list
/// of lines (or, in older exports, one string); a disabled event doesn't
/// run in Postman either, so it is skipped without a warning. Anything
/// else an event can hold — another `listen`, a script kept in a file
/// (`src`) — is warned about rather than dropped silently.
fn scripts(
    event: Option<&Value>,
    owner: &str,
    warnings: &mut Vec<String>,
) -> (Vec<String>, Vec<String>) {
    let (mut pre, mut test) = (Vec::new(), Vec::new());
    let Some(events) = event else {
        return (pre, test);
    };
    let Some(events) = events.as_array() else {
        warnings.push(format!(
            "\"{owner}\" has scripts in a shape Nyawit API can't read, so they were not imported"
        ));
        return (pre, test);
    };
    for event in events {
        if variable_disabled(event) {
            continue;
        }
        let listen = event.get("listen").and_then(Value::as_str).unwrap_or("");
        let script = event.get("script");
        if script
            .and_then(|s| s.get("src"))
            .and_then(Value::as_str)
            .is_some_and(|src| !src.is_empty())
        {
            warnings.push(format!(
                "\"{owner}\" has a {listen} script in an external file, which was not imported"
            ));
            continue;
        }
        let code = match script.and_then(|s| s.get("exec")) {
            Some(Value::Array(lines)) => lines
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n"),
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        };
        if code.trim().is_empty() {
            continue;
        }
        match listen {
            "prerequest" => pre.push(code),
            "test" => test.push(code),
            other => warnings.push(format!(
                "\"{owner}\" has a {other} script, which Nyawit API can't run, so it was not imported"
            )),
        }
    }
    (pre, test)
}

/// Scripts joined in run order, blanks dropped.
fn join_scripts(parts: &[String], own: &[String]) -> String {
    parts
        .iter()
        .chain(own)
        .map(String::as_str)
        .filter(|script| !script.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

// ── Import ────────────────────────────────────────────────────────────────────

/// A v2.0 or v2.1 collection file, with warnings for what it held that
/// Nyawit API can't represent. The collection's variables come as an
/// environment named after it.
pub fn import(json: &str) -> Result<ImportOutcome, String> {
    let file: PostmanCollection =
        serde_json::from_str(json).map_err(|e| format!("Invalid Postman JSON: {e}"))?;
    let variables = variables(file.variable.as_ref());
    let disabled = disabled_variables(file.variable.as_ref());
    let (collection, mut warnings) = convert(file);
    for name in disabled {
        warnings.push(format!(
            "collection variable \"{name}\" is disabled, and environments can't hold disabled variables, so it was not imported"
        ));
    }
    let environments = (!variables.is_empty())
        .then(|| AppEnvironment {
            id: uuid::Uuid::new_v4().to_string(),
            name: collection.collection.name.clone(),
            variables: variables.into_iter().collect(),
            is_active: false,
            var_meta: Default::default(),
            extends: None,
        })
        .into_iter()
        .collect();
    Ok(ImportOutcome {
        collections: vec![collection],
        environments,
        warnings,
        ..ImportOutcome::default()
    })
}

/// The collection a parsed file describes, plus warnings about what it
/// held that Nyawit API can't represent.
fn convert(file: PostmanCollection) -> (ImportedCollection, Vec<String>) {
    let mut collection = Collection::new(file.info.name);
    (collection.description, collection.docs) = split_description(file.info.description.as_ref());
    let mut importer = Importer {
        collection_id: collection.id.clone(),
        warnings: Vec::new(),
    };
    let root_auth = importer.auth(file.auth.as_ref(), &Auth::None, &collection.name);
    let (pre_scripts, test_scripts) = scripts(
        file.event.as_ref(),
        &collection.name,
        &mut importer.warnings,
    );
    // Folders become groups, so the imported tree matches what the user sees
    // in Postman.
    let root = Parent {
        group_id: None,
        auth: &root_auth,
        pre_scripts: &pre_scripts,
        test_scripts: &test_scripts,
    };
    {
        let mut probe = SavedRequest::new_in(String::new(), String::new());
        root_auth.clone().apply_to(&mut probe);
        collection.defaults = nyawit_core::domain::collection::CollectionDefaults {
            auth: nyawit_core::domain::collection::AuthDefaults::from_request(&probe),
            pre_request_script: pre_scripts.join("\n"),
            test_script: test_scripts.join("\n"),
            ..Default::default()
        };
    }
    let (requests, groups) = importer.items(root, &file.item);
    let converted = ImportedCollection {
        collection,
        requests,
        groups,
    };
    (converted, importer.warnings)
}

/// One import run: the collection every request belongs to, at any depth,
/// and the warnings collected on the way.
struct Importer {
    collection_id: String,
    warnings: Vec<String>,
}

/// Where converted items attach, and the auth and scripts they inherit
/// from there, outermost first.
#[derive(Clone, Copy)]
struct Parent<'a> {
    /// The enclosing folder's group id; `None` at the collection root.
    group_id: Option<&'a str>,
    auth: &'a Auth,
    pre_scripts: &'a [String],
    test_scripts: &'a [String],
}

impl Importer {
    /// One `item` list as (requests, folders). Both share one ordering
    /// sequence, as they do in Postman.
    fn items(
        &mut self,
        parent: Parent<'_>,
        items: &[PostmanItem],
    ) -> (Vec<SavedRequest>, Vec<ImportedGroup>) {
        let mut requests = Vec::new();
        let mut groups = Vec::new();
        for (order, item) in (0_i64..).zip(items) {
            match item {
                PostmanItem::Request(item) => requests.push(self.request(parent, item, order)),
                PostmanItem::Folder(folder) => groups.push(self.folder(parent, folder, order)),
            }
        }
        (requests, groups)
    }

    fn folder(
        &mut self,
        parent: Parent<'_>,
        folder: &PostmanFolder,
        sort_order: i64,
    ) -> ImportedGroup {
        let id = uuid::Uuid::new_v4().to_string();
        let (description, docs) = split_description(folder.description.as_ref());
        let auth = self.auth(folder.auth.as_ref(), parent.auth, &folder.name);
        let (own_pre, own_test) = scripts(folder.event.as_ref(), &folder.name, &mut self.warnings);
        let mut pre_scripts = parent.pre_scripts.to_vec();
        pre_scripts.extend(own_pre.iter().cloned());
        let mut test_scripts = parent.test_scripts.to_vec();
        test_scripts.extend(own_test.iter().cloned());
        let inside = Parent {
            group_id: Some(&id),
            auth: &auth,
            pre_scripts: &pre_scripts,
            test_scripts: &test_scripts,
        };
        let (requests, groups) = self.items(inside, &folder.item);
        let defaults = {
            let mut probe = SavedRequest::new_in(String::new(), String::new());
            auth.clone().apply_to(&mut probe);
            nyawit_core::domain::collection::CollectionDefaults {
                auth: nyawit_core::domain::collection::AuthDefaults::from_request(&probe),
                pre_request_script: own_pre.join("\n"),
                test_script: own_test.join("\n"),
                ..Default::default()
            }
        };
        ImportedGroup {
            parent_id: parent.group_id.unwrap_or(&self.collection_id).to_owned(),
            parent_is_collection: parent.group_id.is_none(),
            name: folder.name.clone(),
            display_name: String::new(),
            sort_order,
            docs,
            description,
            tags: Vec::new(),
            defaults,
            requests,
            groups,
            id,
        }
    }

    fn request(
        &mut self,
        parent: Parent<'_>,
        item: &PostmanRequestItem,
        sort_order: i64,
    ) -> SavedRequest {
        let r = &item.request;
        // The group id is what places the request inside its folder: the
        // tree is rebuilt from it after the import is saved.
        let mut req = SavedRequest::new_in_group(
            self.collection_id.clone(),
            parent.group_id.map(str::to_owned),
            item.name.clone(),
            sort_order,
        );
        req.method = match r.method.as_deref().map(str::parse) {
            None => HttpMethod::Get,
            Some(Ok(method)) => method,
            Some(Err(_)) => {
                self.warnings.push(format!(
                    "\"{}\" uses {}, which Nyawit API can't send, so it was imported as GET",
                    item.name,
                    r.method.as_deref().unwrap_or_default()
                ));
                HttpMethod::Get
            }
        };
        (req.url, req.params) = url_and_params(r.url.as_ref());
        req.headers = r
            .header
            .iter()
            .flat_map(|headers| headers.0.iter())
            .map(|h| key_value(&h.key, &h.value_text(), h.is_disabled()))
            .collect();
        let (body, body_warning) = ImportedBody::from_postman(r.body.as_ref(), &item.name);
        body.apply_to(&mut req);
        if let Some(warning) = body_warning {
            self.warnings.push(warning);
        }
        self.auth(r.auth.as_ref(), parent.auth, &item.name)
            .apply_to(&mut req);
        let (own_pre, own_test) = scripts(item.event.as_ref(), &item.name, &mut self.warnings);
        req.pre_request_script = join_scripts(parent.pre_scripts, &own_pre);
        req.test_script = join_scripts(parent.test_scripts, &own_test);
        // The description can sit on the item or inside `request`.
        (req.description, req.docs) =
            split_description(item.description.as_ref().or(r.description.as_ref()));
        if let Some(behavior) = &item.protocol_profile_behavior {
            if let Some(follow) = behavior.get("followRedirects").and_then(Value::as_bool) {
                req.network.follow_redirects = follow;
            }
            if let Some(max) = behavior
                .get("maxRedirects")
                .and_then(Value::as_u64)
                .and_then(|max| u32::try_from(max).ok())
            {
                req.network.max_redirects = max;
            }
        }
        if row_descriptions(r) {
            self.warnings.push(format!(
                "\"{}\" has descriptions on its headers or parameters, which Nyawit API can't store, so they were not imported",
                item.name
            ));
        }
        req.examples = saved_examples(item, &req);
        req
    }

    /// The auth `item` ends up with. A Postman item inherits its parent's
    /// auth unless it sets its own, so both a missing block and `inherit`
    /// mean `inherited`.
    fn auth(&mut self, own: Option<&PostmanAuth>, inherited: &Auth, item: &str) -> Auth {
        let Some(own) = own.filter(|a| a.kind != "inherit") else {
            return inherited.clone();
        };
        Auth::from_postman(own).unwrap_or_else(|| {
            self.warnings.push(format!(
                "\"{item}\" uses {} auth, which Nyawit API can't send, so it was imported without auth",
                own.kind
            ));
            Auth::None
        })
    }
}

/// Whether any header, query param or body field of `r` carries a
/// description.
fn row_descriptions(r: &PostmanRequest) -> bool {
    let described = |description: Option<&Value>| !description_text(description).trim().is_empty();
    r.header
        .iter()
        .flat_map(|headers| headers.0.iter())
        .any(|h| described(h.description.as_ref()))
        || match &r.url {
            Some(PostmanUrl::Object(object)) => object
                .query
                .iter()
                .flatten()
                .any(|p| described(p.description.as_ref())),
            _ => false,
        }
        || r.body.as_ref().is_some_and(|body| {
            body.formdata
                .iter()
                .flatten()
                .any(|f| described(f.description.as_ref()))
                || body
                    .urlencoded
                    .iter()
                    .flatten()
                    .any(|p| described(p.description.as_ref()))
        })
}

/// The URL and its params table. A query given as `url.query` moves into the
/// table and out of the URL, so it isn't sent twice, and each path variable
/// is filled in, as Postman sends it.
fn url_and_params(url: Option<&PostmanUrl>) -> (String, Vec<KeyValue>) {
    let object = match url {
        None => return (String::new(), Vec::new()),
        Some(PostmanUrl::Raw(raw)) => return (raw.clone(), Vec::new()),
        Some(PostmanUrl::Object(object)) => object,
    };
    let raw = object.url();
    let params: Vec<KeyValue> = object
        .query
        .iter()
        .flatten()
        .map(|p| key_value(&p.key, &p.value_text(), p.is_disabled()))
        .collect();
    let url = match raw.find('?') {
        Some(i) if !params.is_empty() => raw[..i].to_owned(),
        _ => raw,
    };
    let path_variables = path_variables(object.variable.as_ref());
    (with_path_variables(&url, &path_variables), params)
}

/// `url` with each `/:name` path segment that `variables` names replaced by
/// its value, or by `{{name}}` when it has none, so an environment can fill
/// it in.
fn with_path_variables(url: &str, variables: &[(String, String)]) -> String {
    let path_end = url.find(['?', '#']).unwrap_or(url.len());
    let (path, rest) = url.split_at(path_end);
    let mut out = String::with_capacity(url.len());
    for (i, segment) in path.split('/').enumerate() {
        if i > 0 {
            out.push('/');
        }
        let value = segment
            .strip_prefix(':')
            .filter(|_| i > 0)
            .and_then(|name| variables.iter().find(|(key, _)| key == name));
        match value {
            Some((name, value)) if value.is_empty() => {
                out.push_str("{{");
                out.push_str(name);
                out.push_str("}}");
            }
            Some((_, value)) => out.push_str(value),
            None => out.push_str(segment),
        }
    }
    out.push_str(rest);
    out
}

fn key_value(key: &str, value: &str, disabled: bool) -> KeyValue {
    KeyValue {
        id: uuid::Uuid::new_v4().to_string(),
        key: key.to_owned(),
        value: value.to_owned(),
        enabled: !disabled,
    }
}

fn form_field(key: &str, value: Option<&str>, disabled: bool) -> FormField {
    FormField {
        id: uuid::Uuid::new_v4().to_string(),
        key: key.to_owned(),
        value: value.unwrap_or_default().to_owned(),
        field_type: FormFieldType::Text,
        enabled: !disabled,
        file_name: None,
        file_data: None,
        file_path: None,
        file_size: None,
        mime_type: None,
    }
}

/// A `formdata` row. A file field keeps the path it named as its file name;
/// its content isn't read, so it has to be picked again before sending.
fn formdata_field(f: &PostmanFormField) -> FormField {
    let file = f.field_type == "file";
    FormField {
        field_type: if file {
            FormFieldType::File
        } else {
            FormFieldType::Text
        },
        file_name: if file { f.file_name() } else { None },
        mime_type: f.content_type.clone(),
        ..form_field(
            &f.key,
            f.value.as_deref(),
            row_disabled(f.disabled, f.enabled),
        )
    }
}

/// The body fields of a `SavedRequest`, as one Postman body fills them.
struct ImportedBody {
    body_type: BodyType,
    text: String,
    graphql_variables: String,
    form_fields: Vec<FormField>,
    binary: BinaryBody,
}

impl ImportedBody {
    fn new(body_type: BodyType, text: String) -> Self {
        Self {
            body_type,
            text,
            graphql_variables: String::new(),
            form_fields: Vec::new(),
            binary: BinaryBody::default(),
        }
    }

    fn form(body_type: BodyType, form_fields: Vec<FormField>) -> Self {
        Self {
            form_fields,
            ..Self::new(body_type, String::new())
        }
    }

    /// The body, and a warning when its mode is one Nyawit API can't send
    /// (anything unrecognised): those import as no
    /// body rather than vanishing silently. A disabled body sends nothing
    /// in Postman either, so it is simply no body.
    fn from_postman(body: Option<&PostmanBody>, name: &str) -> (Self, Option<String>) {
        let Some(body) = body.filter(|body| !body.disabled) else {
            return (Self::new(BodyType::None, String::new()), None);
        };
        let converted = match body.mode.as_deref() {
            Some("raw") => {
                let text = body.raw.clone().unwrap_or_default();
                let language = body
                    .options
                    .as_ref()
                    .and_then(|o| o.raw.as_ref())
                    .and_then(|r| r.language.as_deref());
                Self::new(raw_body_type(language, &text), text)
            }
            Some("graphql") => Self::graphql(body.graphql.as_ref()),
            Some("formdata") => Self::form(
                BodyType::FormData,
                body.formdata.iter().flatten().map(formdata_field).collect(),
            ),
            Some("urlencoded") => Self::form(
                BodyType::UrlEncoded,
                body.urlencoded
                    .iter()
                    .flatten()
                    .map(|p| form_field(&p.key, Some(&p.value_text()), p.is_disabled()))
                    .collect(),
            ),
            Some("file" | "binary") => Self {
                binary: BinaryBody {
                    file_name: body
                        .file
                        .as_ref()
                        .and_then(|file| file.src.clone())
                        .filter(|src| !src.is_empty()),
                    data: None,
                    mime_type: None,
                },
                ..Self::new(BodyType::Binary, String::new())
            },
            Some("none") | None => Self::new(BodyType::None, String::new()),
            Some(mode) => {
                return (
                    Self::new(BodyType::None, String::new()),
                    Some(format!(
                        "\"{name}\" has a {mode} body, which Nyawit API can't send, so it was imported without a body"
                    )),
                );
            }
        };
        (converted, None)
    }

    fn graphql(graphql: Option<&PostmanGraphQl>) -> Self {
        let query = graphql.and_then(|g| g.query.clone()).unwrap_or_default();
        let graphql_variables = match graphql.and_then(|g| g.variables.as_ref()) {
            // Postman stores variables as a string in its own exports
            // and as an object in newer ones; both become editor text.
            Some(Value::String(text)) => text.clone(),
            Some(object @ Value::Object(_)) => {
                serde_json::to_string_pretty(object).expect("a JSON value always serializes")
            }
            _ => String::new(),
        };
        Self {
            graphql_variables,
            ..Self::new(BodyType::GraphQL, query)
        }
    }

    fn apply_to(self, req: &mut SavedRequest) {
        req.body_type = self.body_type;
        req.body = self.text;
        req.graphql_variables = self.graphql_variables;
        req.form_data_fields = self.form_fields;
        req.binary_body = self.binary;
    }
}

/// A raw body's type from Postman's `language` (json, xml, text, html,
/// javascript), each kept as its own raw content type. Older exports have
/// no language, so then the text itself decides.
fn raw_body_type(language: Option<&str>, text: &str) -> BodyType {
    let kind = match language {
        Some(language) => RawBodyType::parse(language).unwrap_or(RawBodyType::Text),
        None if is_json_document(text) => RawBodyType::Json,
        None => RawBodyType::Text,
    };
    BodyType::Raw(kind)
}

/// A request's auth once Postman's inheritance is resolved, limited to the
/// schemes Nyawit API can send.
#[derive(Debug, Clone)]
enum Auth {
    None,
    Bearer {
        token: String,
    },
    Basic {
        user: String,
        pass: String,
    },
    ApiKey {
        name: String,
        value: String,
        location: ApiKeyLocation,
    },
    Jwt {
        secret: String,
        subject: String,
    },
    Digest {
        user: String,
        pass: String,
    },
    Ntlm {
        user: String,
        pass: String,
        domain: String,
    },
    AwsV4 {
        access_key_id: String,
        secret_access_key: String,
        session_token: String,
        service: String,
        region: String,
    },
    OAuth1 {
        consumer_key: String,
        consumer_secret: String,
        access_token: String,
        access_token_secret: String,
        signature_method: String,
        timestamp: String,
        nonce: String,
        version: String,
        realm: String,
    },
}

impl Auth {
    /// `auth` as Nyawit API sends it, or `None` for a scheme it can't send
    /// (oauth2's browser flow, edgegrid, …).
    fn from_postman(auth: &PostmanAuth) -> Option<Self> {
        let setting = |settings: &Option<AuthSettings>, key: &str| {
            settings
                .as_ref()
                .and_then(|s| s.get(key))
                .unwrap_or_default()
        };
        match auth.kind.as_str() {
            "noauth" => Some(Self::None),
            "bearer" => Some(Self::Bearer {
                token: setting(&auth.bearer, "token"),
            }),
            "basic" => Some(Self::Basic {
                user: setting(&auth.basic, "username"),
                pass: setting(&auth.basic, "password"),
            }),
            "apikey" => Some(Self::ApiKey {
                name: setting(&auth.apikey, "key"),
                value: setting(&auth.apikey, "value"),
                location: if setting(&auth.apikey, "in") == "query" {
                    ApiKeyLocation::Query
                } else {
                    ApiKeyLocation::Header
                },
            }),
            "jwt" => jwt_from_postman(auth.jwt.as_ref()),
            "digest" => Some(Self::Digest {
                user: setting(&auth.digest, "username"),
                pass: setting(&auth.digest, "password"),
            }),
            "ntlm" => Some(Self::Ntlm {
                user: setting(&auth.ntlm, "username"),
                pass: setting(&auth.ntlm, "password"),
                domain: setting(&auth.ntlm, "domain"),
            }),
            "awsv4" => Some(Self::AwsV4 {
                access_key_id: setting(&auth.awsv4, "accessKey"),
                secret_access_key: setting(&auth.awsv4, "secretKey"),
                session_token: setting(&auth.awsv4, "sessionToken"),
                service: setting(&auth.awsv4, "service"),
                region: setting(&auth.awsv4, "region"),
            }),
            "oauth1" => Some(Self::OAuth1 {
                consumer_key: setting(&auth.oauth1, "consumerKey"),
                consumer_secret: setting(&auth.oauth1, "consumerSecret"),
                access_token: setting(&auth.oauth1, "token"),
                access_token_secret: setting(&auth.oauth1, "tokenSecret"),
                signature_method: setting(&auth.oauth1, "signatureMethod"),
                timestamp: setting(&auth.oauth1, "timestamp"),
                nonce: setting(&auth.oauth1, "nonce"),
                version: setting(&auth.oauth1, "version"),
                realm: setting(&auth.oauth1, "realm"),
            }),
            _ => None,
        }
    }

    fn apply_to(self, req: &mut SavedRequest) {
        req.auth_type = match self {
            Self::None => AuthType::None,
            Self::Bearer { token } => {
                req.bearer_token = token;
                AuthType::Bearer
            }
            Self::Basic { user, pass } => {
                req.basic_user = user;
                req.basic_pass = pass;
                AuthType::Basic
            }
            Self::ApiKey {
                name,
                value,
                location,
            } => {
                req.api_key_name = name;
                req.api_key_value = value;
                req.api_key_location = location;
                AuthType::ApiKey
            }
            Self::Jwt { secret, subject } => {
                req.jwt_secret = secret;
                req.jwt_subject = subject;
                AuthType::JwtUser
            }
            Self::Digest { user, pass } => {
                req.digest_user = user;
                req.digest_pass = pass;
                AuthType::Digest
            }
            Self::Ntlm { user, pass, domain } => {
                req.ntlm_user = user;
                req.ntlm_pass = pass;
                req.ntlm_domain = domain;
                AuthType::Ntlm
            }
            Self::AwsV4 {
                access_key_id,
                secret_access_key,
                session_token,
                service,
                region,
            } => {
                req.aws_access_key_id = access_key_id;
                req.aws_secret_access_key = secret_access_key;
                req.aws_session_token = session_token;
                req.aws_service = service;
                req.aws_region = region;
                AuthType::AwsV4
            }
            Self::OAuth1 {
                consumer_key,
                consumer_secret,
                access_token,
                access_token_secret,
                signature_method,
                timestamp,
                nonce,
                version,
                realm,
            } => {
                req.oauth1_consumer_key = consumer_key;
                req.oauth1_consumer_secret = consumer_secret;
                req.oauth1_access_token = access_token;
                req.oauth1_access_token_secret = access_token_secret;
                req.oauth1_signature_method = signature_method;
                req.oauth1_timestamp = timestamp;
                req.oauth1_nonce = nonce;
                req.oauth1_version = version;
                req.oauth1_realm = realm;
                AuthType::OAuth1
            }
        };
    }
}

/// Postman's "JWT Bearer" scheme, when it is in the one shape Nyawit API signs:
/// HS256 with a plain-text secret, sent as `Authorization: Bearer`, with no
/// extra JWT headers and no claim besides `sub`. (`iat` and `exp` may be
/// there too: Nyawit API sets those itself when it sends.)
fn jwt_from_postman(settings: Option<&AuthSettings>) -> Option<Auth> {
    let setting = |key: &str, default: &str| {
        settings
            .and_then(|s| s.get(key))
            .unwrap_or_else(|| default.to_owned())
    };
    let signs_like_nyawit = setting("algorithm", "HS256") == "HS256"
        && setting("isSecretBase64Encoded", "false") == "false"
        && setting("addTokenTo", "header") == "header"
        && setting("headerPrefix", "Bearer") == "Bearer"
        && json_object(&setting("header", ""))?.is_empty();
    if !signs_like_nyawit {
        return None;
    }
    let claims = json_object(&setting("payload", ""))?;
    if claims
        .keys()
        .any(|claim| !matches!(claim.as_str(), "sub" | "iat" | "exp"))
    {
        return None;
    }
    let subject = match claims.get("sub") {
        None => String::new(),
        Some(Value::String(subject)) => subject.clone(),
        Some(_) => return None,
    };
    Some(Auth::Jwt {
        secret: setting("secret", ""),
        subject,
    })
}

/// `text` as a JSON object; blank text is an empty one.
fn json_object(text: &str) -> Option<serde_json::Map<String, Value>> {
    if text.trim().is_empty() {
        return Some(serde_json::Map::new());
    }
    serde_json::from_str(text).ok()
}

// ── Export ────────────────────────────────────────────────────────────────────

/// The collection as a Postman v2.1 file.
pub fn export(collection: &ImportedCollection, options: ExportOptions) -> String {
    export_with_environments(collection, &[], options)
}

/// [`export`], with `environments`' variables as the collection's
/// `variable` list — the one list a Postman collection holds, so several
/// environments merge into it and a later one wins a repeated name. A
/// credential-named literal goes out as a `secret` variable, with its
/// value left out unless `options` includes secrets.
pub fn export_with_environments(
    collection: &ImportedCollection,
    environments: &[AppEnvironment],
    options: ExportOptions,
) -> String {
    let imported = options.apply(collection);
    let mut col = json!({
        "info": {
            "_postman_id": imported.collection.id,
            "name": imported.collection.name,
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json",
        },
        "item": export_items(&imported.groups, &imported.requests),
    });
    let collection_description = if imported.collection.docs.is_empty() {
        imported.collection.description.clone()
    } else {
        imported.collection.docs.clone()
    };
    if !collection_description.is_empty() {
        col["info"]["description"] = json!(collection_description);
    }
    let variable = exported_variables(environments, options, "string");
    if !variable.is_empty() {
        col["variable"] = Value::Array(variable);
    }

    serde_json::to_string_pretty(&col).expect("a JSON value always serializes")
}

/// `environments`' variables as Postman rows, sorted by name: `key`,
/// `value`, and `type` — `secret` for a credential-named literal (its
/// value blanked unless secrets are included), `plain_type` otherwise
/// (`"string"` in a collection, `"default"` in an environment).
fn exported_variables(
    environments: &[AppEnvironment],
    options: ExportOptions,
    plain_type: &str,
) -> Vec<Value> {
    let mut merged: BTreeMap<&str, &str> = BTreeMap::new();
    for env in environments {
        for (name, value) in &env.variables {
            merged.insert(name, value);
        }
    }
    merged
        .into_iter()
        .map(|(name, value)| {
            let mut row = if is_credential_name(name) && is_secret_value(value) {
                json!({
                    "key": name,
                    "value": if options.include_secrets { value } else { "" },
                    "type": "secret",
                })
            } else {
                json!({ "key": name, "value": value, "type": plain_type })
            };
            if let Some(description) = environments
                .iter()
                .rev()
                .find_map(|env| env.var_meta.get(name))
                .and_then(|meta| meta.description.as_deref())
                .filter(|description| !description.trim().is_empty())
            {
                row["description"] = json!(description);
            }
            row
        })
        .collect()
}

/// One parent's children as a Postman `item` list, folders and requests
/// interleaved by `sort_order` as they were imported; a tie (a collection
/// built in the app, where the two order separately) puts the folder
/// first, as the sidebar shows them.
fn export_items(groups: &[ImportedGroup], requests: &[SavedRequest]) -> Vec<Value> {
    let mut items: Vec<(i64, u8, Value)> = groups
        .iter()
        .map(|group| (group.sort_order, 0, export_group(group)))
        .chain(
            requests
                .iter()
                .map(|request| (request.sort_order, 1, export_request(request))),
        )
        .collect();
    items.sort_by_key(|(order, kind, _)| (*order, *kind));
    items.into_iter().map(|(_, _, item)| item).collect()
}

fn export_group(group: &ImportedGroup) -> Value {
    let mut item =
        json!({ "name": group.name, "item": export_items(&group.groups, &group.requests) });
    let description = if group.docs.is_empty() {
        &group.description
    } else {
        &group.docs
    };
    if !description.is_empty() {
        item["description"] = json!(description);
    }
    item
}

fn export_request(req: &SavedRequest) -> Value {
    let mut headers: Vec<Value> = req
        .headers
        .iter()
        .map(|h| json!({ "key": h.key, "value": h.value, "disabled": !h.enabled }))
        .collect();
    if req.auth_type == AuthType::Cookie {
        // Postman has no cookie auth. The header is what Nyawit API sends for
        // it, so the exported request still carries the session: the raw
        // cookie string, or the enabled cookie rows joined as one.
        let cookies = if req.cookie_string.is_empty() {
            req.cookies
                .iter()
                .filter(|row| row.enabled && !row.key.is_empty())
                .map(|row| format!("{}={}", row.key, row.value))
                .collect::<Vec<_>>()
                .join("; ")
        } else {
            req.cookie_string.clone()
        };
        if !cookies.is_empty() {
            headers.push(json!({ "key": "Cookie", "value": cookies, "disabled": false }));
        }
    }

    let mut item = json!({
        "name": req.name,
        "request": {
            "auth": export_auth(req),
            "method": req.method.as_str(),
            "header": headers,
            "url": export_url(req),
            "body": export_body(req),
        }
    });
    let event = export_events(req);
    if !event.is_empty() {
        item["event"] = Value::Array(event);
    }
    let description = if req.docs.is_empty() {
        &req.description
    } else {
        &req.docs
    };
    if !description.is_empty() {
        item["description"] = json!(description);
    }
    if !req.examples.is_empty() {
        item["response"] = Value::Array(
            req.examples
                .iter()
                .map(|example| {
                    json!({
                        "name": example.name,
                        "originalRequest": {
                            "method": example.request.method.as_str(),
                            "header": example.request.headers.iter().map(|h| json!({
                                "key": h.key, "value": h.value, "disabled": !h.enabled
                            })).collect::<Vec<_>>(),
                            "url": { "raw": example.request.url },
                            "body": { "mode": "raw", "raw": example.request.body },
                        },
                        "status": example.response.status_text,
                        "code": example.response.status,
                        "header": example.response.headers.iter().map(|h| json!({
                            "key": h.key, "value": h.value, "disabled": !h.enabled
                        })).collect::<Vec<_>>(),
                        "body": example.response.body,
                    })
                })
                .collect(),
        );
    }
    if !req.network.follow_redirects || req.network.max_redirects != 5 {
        item["protocolProfileBehavior"] = json!({
            "followRedirects": req.network.follow_redirects,
            "maxRedirects": req.network.max_redirects,
        });
    }
    item
}

/// The request's scripts as Postman `event`s. `exec` is the script split
/// into lines, keeping a trailing empty line so a final newline survives
/// the trip back.
fn export_events(req: &SavedRequest) -> Vec<Value> {
    [
        ("prerequest", &req.pre_request_script),
        ("test", &req.test_script),
    ]
    .into_iter()
    .filter(|(_, script)| !script.trim().is_empty())
    .map(|(listen, script)| {
        json!({
            "listen": listen,
            "script": {
                "exec": script.split('\n').collect::<Vec<_>>(),
                "type": "text/javascript",
            },
        })
    })
    .collect()
}

/// `url.raw` holds only the enabled params, so the `query` list is where a
/// disabled one survives the trip.
fn export_url(req: &SavedRequest) -> Value {
    let (raw, params) = reconcile_url_params(&req.url, &req.params);
    let query: Vec<Value> = params
        .iter()
        .map(|p| json!({ "key": p.key, "value": p.value, "disabled": !p.enabled }))
        .collect();
    if query.is_empty() {
        json!({ "raw": raw })
    } else {
        json!({ "raw": raw, "query": query })
    }
}

fn export_body(req: &SavedRequest) -> Value {
    match req.body_type {
        BodyType::Raw(kind) => raw_body(&req.body, kind.language()),
        BodyType::FormData => export_form(&req.form_data_fields, true),
        BodyType::UrlEncoded => export_form(&req.form_data_fields, false),
        BodyType::GraphQL => json!({
            "mode": "graphql",
            "graphql": {
                "query": req.body,
                "variables": req.graphql_variables,
            },
        }),
        BodyType::Binary => json!({
            "mode": "file",
            "file": { "src": if req.body_file_path.is_empty() {
                req.binary_body.file_name.clone().unwrap_or_default()
            } else {
                req.body_file_path.clone()
            } },
        }),
        BodyType::None => json!({ "mode": "none" }),
    }
}

fn raw_body(text: &str, language: &str) -> Value {
    json!({
        "mode": "raw",
        "raw": text,
        "options": { "raw": { "language": language } },
    })
}

/// form-data goes out as `formdata` (text and file fields mixed),
/// x-www-form-urlencoded as `urlencoded` (text only).
fn export_form(fields: &[FormField], multipart: bool) -> Value {
    if !multipart {
        let rows: Vec<Value> = fields
            .iter()
            .map(|f| json!({ "key": f.key, "value": f.value, "disabled": !f.enabled }))
            .collect();
        return json!({ "mode": "urlencoded", "urlencoded": rows });
    }
    let rows: Vec<Value> = fields
        .iter()
        .map(|f| {
            let field_type = match f.field_type {
                FormFieldType::File => "file",
                FormFieldType::Text => "text",
            };
            let mut row =
                json!({ "key": f.key, "value": f.value, "type": field_type, "disabled": !f.enabled });
            if f.field_type == FormFieldType::File
                && let Some(name) = &f.file_name
            {
                row["src"] = json!(name);
            }
            if let Some(mime) = &f.mime_type {
                row["contentType"] = json!(mime);
            }
            row
        })
        .collect();
    json!({ "mode": "formdata", "formdata": rows })
}

/// The request's auth as a Postman `auth` block. Nyawit API has no auth
/// inheritance, so "no auth" is written as `noauth` instead of being left
/// for Postman to fill from a parent.
fn export_auth(req: &SavedRequest) -> Value {
    let setting = |key: &str, value: &str| json!({ "key": key, "value": value, "type": "string" });
    match req.auth_type {
        // Cookie auth travels as a header; see `export_request`.
        AuthType::None | AuthType::Cookie => json!({ "type": "noauth" }),
        AuthType::Bearer => json!({
            "type": "bearer",
            "bearer": [setting("token", &req.bearer_token)],
        }),
        AuthType::Basic => json!({
            "type": "basic",
            "basic": [
                setting("username", &req.basic_user),
                setting("password", &req.basic_pass),
            ],
        }),
        AuthType::ApiKey => json!({
            "type": "apikey",
            "apikey": [
                setting("key", &req.api_key_name),
                setting("value", &req.api_key_value),
                setting("in", req.api_key_location.as_str()),
            ],
        }),
        // The JWT Nyawit API signs: HS256, `sub` as the only claim it is given,
        // sent as a bearer token.
        AuthType::JwtUser => json!({
            "type": "jwt",
            "jwt": [
                setting("algorithm", "HS256"),
                setting("secret", &req.jwt_secret),
                { "key": "isSecretBase64Encoded", "value": false, "type": "boolean" },
                setting("payload", &json!({ "sub": req.jwt_subject }).to_string()),
                setting("addTokenTo", "header"),
                setting("headerPrefix", "Bearer"),
            ],
        }),
        AuthType::Digest => json!({
            "type": "digest",
            "digest": [
                setting("username", &req.digest_user),
                setting("password", &req.digest_pass),
            ],
        }),
        AuthType::Ntlm => json!({
            "type": "ntlm",
            "ntlm": [
                setting("username", &req.ntlm_user),
                setting("password", &req.ntlm_pass),
                setting("domain", &req.ntlm_domain),
            ],
        }),
        AuthType::AwsV4 => json!({
            "type": "awsv4",
            "awsv4": [
                setting("accessKey", &req.aws_access_key_id),
                setting("secretKey", &req.aws_secret_access_key),
                setting("region", &req.aws_region),
                setting("service", &req.aws_service),
                setting("sessionToken", &req.aws_session_token),
            ],
        }),
        AuthType::OAuth1 => json!({
            "type": "oauth1",
            "oauth1": [
                setting("consumerKey", &req.oauth1_consumer_key),
                setting("consumerSecret", &req.oauth1_consumer_secret),
                setting("token", &req.oauth1_access_token),
                setting("tokenSecret", &req.oauth1_access_token_secret),
                setting("signatureMethod", &req.oauth1_signature_method),
                setting("timestamp", &req.oauth1_timestamp),
                setting("nonce", &req.oauth1_nonce),
                setting("version", &req.oauth1_version),
                setting("realm", &req.oauth1_realm),
            ],
        }),
        AuthType::OAuth2 => json!({
            "type": "oauth2",
            "oauth2": [
                setting("accessToken", &req.oauth_access_token),
                setting("addTokenTo", "header"),
                setting("clientId", &req.oauth_client_id),
                setting("clientSecret", &req.oauth_client_secret),
                setting("callbackUrl", &req.oauth_auth_url),
            ],
        }),
    }
}

// ── Environments ──────────────────────────────────────────────────────────────

/// A Postman environment file (`name` plus `values` rows of
/// `{key, value, enabled, type}`), as an inactive environment with
/// warnings for what it held that an environment can't: disabled
/// variables. Row descriptions ride along in the variable metadata.
/// A `secret` row imports as a plain
/// variable; on export it is written secret again when its name reads as
/// a credential (see [`export_environment`]).
pub fn import_environment(json: &str) -> Result<ImportOutcome, String> {
    let file: Value =
        serde_json::from_str(json).map_err(|e| format!("Invalid Postman environment JSON: {e}"))?;
    let name = file
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "Invalid Postman environment JSON: missing field `name`".to_owned())?;
    // `values` is the environment spelling; accept `variables` too, as
    // some tools write globals that way.
    let values = file
        .get("values")
        .or_else(|| file.get("variables"))
        .and_then(Value::as_array)
        .ok_or_else(|| "Invalid Postman environment JSON: missing field `values`".to_owned())?;
    let mut warnings = Vec::new();
    let mut variables = std::collections::HashMap::new();
    let mut var_meta = std::collections::BTreeMap::new();
    for entry in values {
        let Some(key) = entry
            .get("key")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
        else {
            continue;
        };
        if variable_disabled(entry) {
            warnings.push(format!(
                "\"{key}\" is disabled, and environments can't hold disabled variables, so it was not imported"
            ));
            continue;
        }
        let description = description_text(entry.get("description"));
        if !description.trim().is_empty() {
            var_meta.insert(
                key.to_owned(),
                nyawit_core::domain::environment::EnvVarMeta {
                    description: Some(description.trim().to_owned()),
                    ..Default::default()
                },
            );
        }
        let value = entry.get("value").and_then(value_text).unwrap_or_default();
        variables.insert(key.to_owned(), value);
    }
    Ok(ImportOutcome {
        environments: vec![AppEnvironment {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_owned(),
            variables,
            is_active: false,
            var_meta,
            extends: None,
        }],
        warnings,
        ..ImportOutcome::default()
    })
}

/// The environment as a Postman environment file. Every variable is
/// written enabled, sorted by name; a credential-named literal is a
/// `secret` row, with its value left out unless `options` includes
/// secrets.
pub fn export_environment(environment: &AppEnvironment, options: ExportOptions) -> String {
    let values: Vec<Value> =
        exported_variables(std::slice::from_ref(environment), options, "default")
            .into_iter()
            .map(|mut row| {
                row["enabled"] = json!(true);
                row
            })
            .collect();
    let file = json!({
        "id": environment.id,
        "name": environment.name,
        "values": values,
        "_postman_variable_scope": "environment",
    });
    serde_json::to_string_pretty(&file).expect("a JSON value always serializes")
}

#[cfg(test)]
mod import_export_tests {
    use super::*;
    use nyawit_testkit::{blank_request, form_fields, request_variants, sample_collection};

    /// Round trips compare every field, credentials included.
    const WITH_SECRETS: ExportOptions = ExportOptions {
        include_secrets: true,
    };

    fn fixture(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn import_one(text: &str) -> ImportedCollection {
        let mut collections = import(text).expect("imports").collections;
        assert_eq!(collections.len(), 1);
        collections.remove(0)
    }

    fn storefront() -> ImportedCollection {
        import_one(&fixture("postman-v2.1-storefront.json"))
    }

    fn group<'a>(groups: &'a [ImportedGroup], name: &str) -> &'a ImportedGroup {
        groups
            .iter()
            .find(|g| g.name == name)
            .unwrap_or_else(|| panic!("no folder {name}"))
    }

    fn request<'a>(ic: &'a ImportedCollection, name: &str) -> &'a SavedRequest {
        ic.all_requests()
            .into_iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("no request {name}"))
    }

    fn names(requests: &[SavedRequest]) -> Vec<(&str, i64)> {
        requests
            .iter()
            .map(|r| (r.name.as_str(), r.sort_order))
            .collect()
    }

    fn kvs(rows: &[KeyValue]) -> Vec<(&str, &str, bool)> {
        rows.iter()
            .map(|r| (r.key.as_str(), r.value.as_str(), r.enabled))
            .collect()
    }

    /// The URL and params a tab shows once it opens `r`. The import moves a
    /// query into the params table, so this is how two requests compare.
    fn as_opened(r: &SavedRequest) -> (String, Vec<(String, String, bool)>) {
        let (url, params) = reconcile_url_params(&r.url, &r.params);
        let params = params
            .into_iter()
            .map(|p| (p.key, p.value, p.enabled))
            .collect();
        (url, params)
    }

    fn form_rows(r: &SavedRequest) -> Vec<(String, String, FormFieldType, bool)> {
        r.form_data_fields
            .iter()
            .map(|f| {
                (
                    f.key.clone(),
                    f.value.clone(),
                    f.field_type.clone(),
                    f.enabled,
                )
            })
            .collect()
    }

    /// A collection holding only `req`.
    fn collection_of(req: SavedRequest) -> ImportedCollection {
        ImportedCollection {
            collection: sample_collection().collection,
            requests: vec![req],
            groups: Vec::new(),
        }
    }

    /// `req` exported alone and imported back.
    fn round_trip(req: SavedRequest) -> SavedRequest {
        import_one(&export(&collection_of(req), WITH_SECRETS))
            .requests
            .remove(0)
    }

    // ── v2.1 ──────────────────────────────────────────────────────────────

    #[test]
    fn v2_1_folders_become_nested_groups_in_file_order() {
        let ic = storefront();
        assert_eq!(ic.collection.name, "Storefront API");

        let top: Vec<(&str, i64)> = ic
            .groups
            .iter()
            .map(|g| (g.name.as_str(), g.sort_order))
            .collect();
        assert_eq!(top, [("Auth", 0), ("Catalog", 1)]);
        // Folders and requests share one ordering sequence per parent.
        assert_eq!(
            names(&ic.requests),
            [("Update cart note", 2), ("Delete cart", 3)]
        );

        let auth = group(&ic.groups, "Auth");
        assert_eq!(auth.parent_id, ic.collection.id);
        assert!(auth.parent_is_collection);
        assert_eq!(names(&auth.requests), [("Login", 0), ("Refresh token", 1)]);

        let catalog = group(&ic.groups, "Catalog");
        assert_eq!(names(&catalog.requests), [("Health", 1)]);
        let products = group(&catalog.groups, "Products");
        assert_eq!(products.parent_id, catalog.id);
        assert!(!products.parent_is_collection);
        assert_eq!(products.sort_order, 0);
        assert_eq!(
            names(&products.requests),
            [
                ("List products", 0),
                ("Upload product image", 1),
                ("Search (GraphQL)", 2)
            ]
        );

        assert_eq!(ic.all_requests().len(), 8);
        assert!(
            ic.all_requests()
                .iter()
                .all(|r| r.collection_id == ic.collection.id)
        );
        let mut ids: Vec<&str> = ic.all_groups().iter().map(|g| g.id.as_str()).collect();
        ids.push(&ic.collection.id);
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 4, "collection and group ids are distinct");
    }

    #[test]
    fn v2_1_methods_urls_query_params_and_headers() {
        let ic = storefront();

        let list = request(&ic, "List products");
        assert_eq!(list.method, HttpMethod::Get);
        // The query moves into `params`, so it isn't sent twice.
        assert_eq!(list.url, "{{base_url}}/products");
        assert_eq!(
            kvs(&list.params),
            [
                ("page", "2", true),
                ("limit", "20", true),
                ("sort", "price", false)
            ]
        );
        assert_eq!(
            kvs(&list.headers),
            [
                ("Accept", "application/json", true),
                ("X-Debug", "1", false)
            ]
        );

        assert_eq!(
            request(&ic, "Health").url,
            "{{base_url}}/health",
            "string URL"
        );
        assert!(request(&ic, "Health").params.is_empty());
        assert_eq!(request(&ic, "Delete cart").method, HttpMethod::Delete);
        assert_eq!(request(&ic, "Update cart note").method, HttpMethod::Put);
        assert_eq!(
            request(&ic, "Upload product image").url,
            "{{base_url}}/products/42/images",
            "a path variable takes its value"
        );
    }

    #[test]
    fn collection_variables_import_as_an_environment() {
        let outcome = import(&fixture("postman-v2.1-storefront.json")).unwrap();
        let [env] = outcome.environments.as_slice() else {
            panic!("{:?}", outcome.environments);
        };
        assert_eq!(env.name, outcome.collections[0].collection.name);
        assert!(!env.is_active);
        let mut vars: Vec<(&str, &str)> = env
            .variables
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        vars.sort_unstable();
        assert_eq!(
            vars,
            [("base_url", "https://api.example.com/v1"), ("token", "")]
        );

        let outcome = import(
            r#"{"info": {"name": "c"}, "item": [], "variable": [
                {"key": "n", "value": 3}, {"key": "off", "value": "x", "disabled": true},
                {"value": "keyless"}, "junk"]}"#,
        )
        .unwrap();
        assert_eq!(
            outcome.environments[0].variables,
            [("n".to_owned(), "3".to_owned())].into()
        );
        let outcome = import(r#"{"info": {"name": "c"}, "item": [], "variable": {}}"#).unwrap();
        assert!(outcome.environments.is_empty());
    }

    #[test]
    fn path_variables_take_their_values_or_become_placeholders() {
        let ic = import_one(
            r#"{"info": {"name": "c"}, "item": [{"name": "r", "request": {"method": "GET",
                "url": {"raw": "http://localhost:3000/users/:id/posts/:post/:other?q=1",
                        "query": [{"key": "q", "value": "1"}],
                        "variable": [{"key": "id", "value": "7"}, {"key": "post"}]}}}]}"#,
        );
        assert_eq!(
            ic.requests[0].url,
            "http://localhost:3000/users/7/posts/{{post}}/:other"
        );
    }

    #[test]
    fn v2_1_body_modes() {
        let ic = storefront();

        let login = request(&ic, "Login");
        assert_eq!(login.body_type, BodyType::Raw(RawBodyType::Json));
        assert_eq!(
            login.body,
            "{\n  \"email\": \"{{email}}\",\n  \"password\": \"{{password}}\"\n}"
        );

        let upload = request(&ic, "Upload product image");
        assert_eq!(upload.body_type, BodyType::FormData);
        let fields: Vec<(&str, &str, &FormFieldType, bool)> = upload
            .form_data_fields
            .iter()
            .map(|f| (f.key.as_str(), f.value.as_str(), &f.field_type, f.enabled))
            .collect();
        assert_eq!(
            fields,
            [
                ("caption", "Front view", &FormFieldType::Text, true),
                ("image", "", &FormFieldType::File, true),
                ("draft", "true", &FormFieldType::Text, false),
            ]
        );
        assert!(
            upload
                .form_data_fields
                .iter()
                .all(|f| f.file_data.is_none())
        );

        let search = request(&ic, "Search (GraphQL)");
        assert_eq!(search.body_type, BodyType::GraphQL);
        assert_eq!(
            search.body,
            "query Search($q: String!) {\n  search(q: $q) { id name }\n}"
        );
        assert_eq!(search.graphql_variables, "{\n  \"q\": \"lamp\"\n}");

        let delete = request(&ic, "Delete cart");
        assert_eq!(
            (delete.body_type, delete.body.as_str()),
            (BodyType::None, "")
        );
    }

    #[test]
    fn v2_1_variable_placeholders_survive_verbatim() {
        let ic = storefront();
        for r in ic.all_requests() {
            assert!(r.url.starts_with("{{base_url}}/"), "{}: {}", r.name, r.url);
        }
        assert!(request(&ic, "Login").body.contains("{{password}}"));
    }

    #[test]
    fn graphql_variables_given_as_an_object_become_editor_text() {
        let text = r#"{
            "info": {"name": "G", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item": [{
                "name": "Q",
                "request": {
                    "method": "POST",
                    "url": "https://example.invalid/graphql",
                    "body": {"mode": "graphql", "graphql": {"query": "{ me }", "variables": {"id": 7}}}
                }
            }]
        }"#;
        let ic = import_one(text);
        assert_eq!(ic.requests[0].graphql_variables, "{\n  \"id\": 7\n}");
    }

    // ── v2.0 ──────────────────────────────────────────────────────────────

    #[test]
    fn v2_0_collection_imports() {
        let ic = import_one(&fixture("postman-v2.0-users.json"));
        assert_eq!(ic.collection.name, "Legacy Users API");

        let users = group(&ic.groups, "Users");
        assert_eq!(users.sort_order, 0);
        assert_eq!(
            names(&users.requests),
            [("Get user", 0), ("Create user", 1)]
        );
        assert_eq!(
            names(&ic.requests),
            [("Search users", 1), ("Upload avatar", 2)]
        );

        let get = request(&ic, "Get user");
        assert_eq!(get.method, HttpMethod::Get);
        assert_eq!(get.url, "https://api.example.com/users/1");
        assert_eq!(kvs(&get.headers), [("Accept", "application/json", true)]);
        assert_eq!(
            get.body_type,
            BodyType::None,
            "an empty body object is no body"
        );

        let create = request(&ic, "Create user");
        assert_eq!(create.method, HttpMethod::Post);
        assert_eq!(
            (create.body_type, create.body.as_str()),
            (BodyType::Raw(RawBodyType::Json), "{\"name\": \"Ada\"}")
        );

        let search = request(&ic, "Search users");
        assert_eq!(search.url, "https://api.example.com/users");
        assert_eq!(
            kvs(&search.params),
            [("q", "ada", true), ("active", "true", true)]
        );

        let upload = request(&ic, "Upload avatar");
        assert_eq!(upload.body_type, BodyType::FormData);
        let types: Vec<(&str, &FormFieldType, bool)> = upload
            .form_data_fields
            .iter()
            .map(|f| (f.key.as_str(), &f.field_type, f.enabled))
            .collect();
        assert_eq!(
            types,
            [
                ("avatar", &FormFieldType::File, true),
                ("note", &FormFieldType::Text, true)
            ]
        );
    }

    // ── Export → import ───────────────────────────────────────────────────

    #[test]
    fn export_then_import_keeps_the_tree_and_each_request() {
        let original = sample_collection();
        let back = import_one(&export(&original, WITH_SECRETS));

        assert_eq!(back.collection.name, original.collection.name);
        let tree = |ic: &ImportedCollection| -> Vec<(String, Vec<String>)> {
            ic.all_groups()
                .iter()
                .map(|g| {
                    let mut children: Vec<String> =
                        g.groups.iter().map(|c| c.name.clone()).collect();
                    children.extend(g.requests.iter().map(|r| r.name.clone()));
                    (g.name.clone(), children)
                })
                .collect()
        };
        assert_eq!(tree(&back), tree(&original));
        assert_eq!(back.requests.len(), original.requests.len());

        for want in original.all_requests() {
            let got = request(&back, &want.name);
            assert_eq!(got.method, want.method, "{}", want.name);
            assert_eq!(as_opened(got), as_opened(want), "{}", want.name);
            assert_eq!(kvs(&got.headers), kvs(&want.headers), "{}", want.name);
            assert_eq!(got.body, want.body, "{}", want.name);
            assert_eq!(
                got.graphql_variables, want.graphql_variables,
                "{}",
                want.name
            );
            assert_eq!(got.body_type, want.body_type, "{}", want.name);
            assert_eq!(
                got.pre_request_script, want.pre_request_script,
                "{}",
                want.name
            );
            assert_eq!(got.test_script, want.test_script, "{}", want.name);
            // Only the active body is exported, so form fields only travel
            // with form-data requests.
            if want.body_type == BodyType::FormData {
                assert_eq!(form_rows(got), form_rows(want), "{}", want.name);
            }
        }
    }

    // ── Malformed input ───────────────────────────────────────────────────

    fn import_error(text: &str) -> String {
        match import(text) {
            Ok(_) => panic!("expected an error for {text:?}"),
            Err(e) => {
                assert!(e.starts_with("Invalid Postman JSON: "), "{e}");
                e
            }
        }
    }

    #[test]
    fn malformed_files_are_rejected_with_a_useful_error() {
        let e = import_error("");
        assert!(e.contains("EOF"), "{e}");

        let e = import_error("hello");
        assert!(e.contains("expected value at line 1 column 1"), "{e}");

        let full = fixture("postman-v2.1-storefront.json");
        let e = import_error(&full[..full.len() / 2]);
        assert!(e.contains("EOF while parsing"), "{e}");

        let e = import_error(r#"{"item": []}"#);
        assert!(e.contains("missing field `info`"), "{e}");

        // A Postman v1 collection is a different format altogether.
        let e = import_error(
            r#"{"id": "x", "name": "Old", "order": [], "folders": [], "requests": []}"#,
        );
        assert!(e.contains("missing field `info`"), "{e}");

        let e = import_error(r#"{"info": {"schema": "x"}, "item": []}"#);
        assert!(e.contains("missing field `name`"), "{e}");

        let e = import_error(r#"{"info": {"name": "x"}, "item": 5}"#);
        assert!(e.contains("invalid type: integer `5`"), "{e}");

        let e = import_error(
            r#"{"info": {"name": "x"}, "item": [{"name": "neither folder nor request"}]}"#,
        );
        assert!(
            e.contains(
                "item \"neither folder nor request\" is neither a request nor a folder: \
                 it has no \"request\" or \"item\""
            ),
            "{e}"
        );
        assert!(e.contains("line 1 column"), "points at the item: {e}");

        let e = import_error(
            r#"{"info": {"name": "x"}, "item": [{"name": "Bad headers", "request": {"header": 5}}]}"#,
        );
        assert!(
            e.contains(
                "request \"Bad headers\" is invalid: invalid type: integer `5`, expected a sequence"
            ),
            "{e}"
        );
        assert!(e.contains("line 1 column"), "points at the item: {e}");

        let e = import_error(
            r#"{"info": {"name": "x"}, "item": [{"name": "Admin", "item": [], "auth": {"basic": []}}]}"#,
        );
        assert!(
            e.contains("folder \"Admin\" has invalid auth: missing field `type`"),
            "{e}"
        );

        let e = import_error(r#"{"info": {"name": "x"}, "item": [5]}"#);
        assert!(
            e.contains("expected a Postman item (a request or a folder)"),
            "{e}"
        );

        // A Nyawit API export is not mistaken for a Postman collection.
        let ic = sample_collection();
        let native = crate::import::native_export(&ic, ExportOptions::default());
        import_error(&native);
    }

    // ── Regression guards ─────────────────────────────────────────────────

    #[test]
    fn requests_inside_folders_carry_their_folder_group_id() {
        // The app rebuilds the tree from `group_id` and `parent_id` once the
        // import is saved, so those must match the nesting.
        let ic = storefront();
        assert!(ic.requests.iter().all(|r| r.group_id.is_none()));
        for g in &ic.groups {
            assert_eq!(
                (g.parent_id.as_str(), g.parent_is_collection),
                (ic.collection.id.as_str(), true),
                "{}",
                g.name
            );
        }
        for g in ic.all_groups() {
            for r in &g.requests {
                assert_eq!(
                    r.group_id.as_deref(),
                    Some(g.id.as_str()),
                    "{} in {}",
                    r.name,
                    g.name
                );
            }
            for child in &g.groups {
                assert_eq!(
                    (child.parent_id.as_str(), child.parent_is_collection),
                    (g.id.as_str(), false),
                    "{} in {}",
                    child.name,
                    g.name
                );
            }
        }
    }

    #[test]
    fn request_auth_is_imported() {
        let ic = storefront();
        let bearer = request(&ic, "Update cart note");
        assert_eq!(
            (bearer.auth_type.clone(), bearer.bearer_token.as_str()),
            (AuthType::Bearer, "{{token}}")
        );
        let basic = request(&ic, "Refresh token");
        assert_eq!(basic.auth_type, AuthType::Basic);
        assert_eq!(
            (basic.basic_user.as_str(), basic.basic_pass.as_str()),
            ("storefront-web", "client-secret")
        );
        let api_key = request(&ic, "Upload product image");
        assert_eq!(api_key.auth_type, AuthType::ApiKey);
        assert_eq!(
            (
                api_key.api_key_name.as_str(),
                api_key.api_key_value.as_str()
            ),
            ("X-Api-Key", "{{api_key}}")
        );
        assert_eq!(api_key.api_key_location, ApiKeyLocation::Header);

        let original = sample_collection();
        let back = import_one(&export(&original, WITH_SECRETS));
        for want in original.all_requests() {
            assert_eq!(
                request(&back, &want.name).auth_type,
                want.auth_type,
                "{}",
                want.name
            );
        }
    }

    #[test]
    fn raw_text_body_keeps_its_type() {
        assert_eq!(
            request(&storefront(), "Update cart note").body_type,
            BodyType::Raw(RawBodyType::Text)
        );

        let original = sample_collection();
        let text = original
            .requests
            .iter()
            .find(|r| r.body_type == BodyType::Raw(RawBodyType::Text))
            .unwrap();
        let back = import_one(&export(&original, WITH_SECRETS));
        assert_eq!(
            request(&back, &text.name).body_type,
            BodyType::Raw(RawBodyType::Text)
        );
    }

    #[test]
    fn export_keeps_disabled_params_and_form_fields() {
        let original = sample_collection();
        let by_id = |id: &str| -> SavedRequest {
            original
                .all_requests()
                .into_iter()
                .find(|r| r.id == id)
                .unwrap()
                .clone()
        };
        let back = import_one(&export(&original, WITH_SECRETS));

        let upload = by_id("req-patch");
        let enabled = |r: &SavedRequest| -> Vec<(String, bool)> {
            r.form_data_fields
                .iter()
                .map(|f| (f.key.clone(), f.enabled))
                .collect()
        };
        assert_eq!(
            enabled(request(&back, &upload.name)),
            enabled(&upload),
            "a disabled field must not be sent after a round trip"
        );

        let full = by_id("req-full");
        let got = request(&back, &full.name);
        assert!(
            got.params.iter().any(|p| p.key == "draft" && !p.enabled),
            "disabled param lost: {:?}",
            kvs(&got.params)
        );
    }

    #[test]
    fn request_given_as_a_url_string_imports() {
        let text = r#"{
            "info": {"name": "Short form", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item": [{"name": "Ping", "request": "https://example.invalid/ping"}]
        }"#;
        let ic = import_one(text);
        assert_eq!(ic.requests[0].method, HttpMethod::Get);
        assert_eq!(ic.requests[0].url, "https://example.invalid/ping");
    }

    // ── Auth ──────────────────────────────────────────────────────────────

    /// A request's auth type and the settings that type sends.
    fn active_auth(r: &SavedRequest) -> (AuthType, Vec<&str>) {
        let settings = match r.auth_type {
            AuthType::None => vec![],
            AuthType::Bearer => vec![r.bearer_token.as_str()],
            AuthType::Basic => vec![r.basic_user.as_str(), r.basic_pass.as_str()],
            AuthType::ApiKey => vec![
                r.api_key_name.as_str(),
                r.api_key_value.as_str(),
                r.api_key_location.as_str(),
            ],
            AuthType::JwtUser => vec![
                r.jwt_secret.as_str(),
                r.jwt_subject.as_str(),
                r.jwt_algo.as_str(),
            ],
            AuthType::Cookie => vec![r.cookie_string.as_str()],
            AuthType::OAuth2 => vec![
                r.oauth_access_token.as_str(),
                r.oauth_client_id.as_str(),
                r.oauth_client_secret.as_str(),
            ],
            AuthType::Digest => vec![r.digest_user.as_str(), r.digest_pass.as_str()],
            AuthType::Ntlm => vec![
                r.ntlm_user.as_str(),
                r.ntlm_pass.as_str(),
                r.ntlm_domain.as_str(),
            ],
            AuthType::AwsV4 => vec![
                r.aws_access_key_id.as_str(),
                r.aws_secret_access_key.as_str(),
                r.aws_session_token.as_str(),
                r.aws_service.as_str(),
                r.aws_region.as_str(),
            ],
            AuthType::OAuth1 => vec![
                r.oauth1_consumer_key.as_str(),
                r.oauth1_consumer_secret.as_str(),
                r.oauth1_access_token.as_str(),
                r.oauth1_access_token_secret.as_str(),
                r.oauth1_signature_method.as_str(),
            ],
        };
        (r.auth_type.clone(), settings)
    }

    #[test]
    fn every_auth_postman_can_hold_survives_export_and_import() {
        let mut covered = Vec::new();
        for want in request_variants() {
            if want.auth_type == AuthType::Cookie {
                continue; // Postman has no cookie auth: see the next test.
            }
            if want.auth_type == AuthType::OAuth2 {
                continue; // Postman export keeps only the access token; the flow config has no home there.
            }
            let got = round_trip(want.clone());
            assert_eq!(active_auth(&got), active_auth(&want), "{}", want.name);
            covered.push(active_auth(&want).0);
        }
        for auth in [
            AuthType::None,
            AuthType::Bearer,
            AuthType::Basic,
            AuthType::ApiKey,
            AuthType::JwtUser,
            AuthType::Digest,
            AuthType::Ntlm,
            AuthType::AwsV4,
            AuthType::OAuth1,
        ] {
            assert!(covered.contains(&auth), "{auth:?} not exercised");
        }
        let locations: Vec<ApiKeyLocation> = request_variants()
            .into_iter()
            .filter(|r| r.auth_type == AuthType::ApiKey)
            .map(|r| r.api_key_location)
            .collect();
        assert!(locations.contains(&ApiKeyLocation::Header));
        assert!(locations.contains(&ApiKeyLocation::Query));
    }

    #[test]
    fn cookie_auth_is_exported_as_the_cookie_header_it_sends() {
        let want = request_variants()
            .into_iter()
            .find(|r| r.auth_type == AuthType::Cookie)
            .unwrap();
        let got = round_trip(want.clone());
        assert_eq!(got.auth_type, AuthType::None);
        assert_eq!(kvs(&got.headers), [("Cookie", "sid=xyz", true)]);
    }

    #[test]
    fn auth_is_inherited_from_the_collection_and_folders() {
        let ic = storefront();
        let delete = request(&ic, "Delete cart");
        assert_eq!(
            (delete.auth_type.clone(), delete.bearer_token.as_str()),
            (AuthType::Bearer, "{{token}}"),
            "no auth of its own: the collection's applies"
        );
        assert_eq!(request(&ic, "Health").auth_type, AuthType::Bearer);
        assert_eq!(
            request(&ic, "Login").auth_type,
            AuthType::None,
            "noauth overrides the collection"
        );

        let text = r#"{
            "info": {"name": "Inheritance"},
            "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "root-token"}]},
            "item": [
                {
                    "name": "Admin",
                    "auth": {"type": "basic", "basic": [
                        {"key": "username", "value": "admin"},
                        {"key": "password", "value": "pw"}
                    ]},
                    "item": [
                        {"name": "Silent", "request": {"url": "https://example.invalid/a"}},
                        {"name": "Explicit", "request": {"url": "https://example.invalid/b", "auth": {"type": "inherit"}}},
                        {"name": "Public", "auth": {"type": "noauth"}, "item": [
                            {"name": "Open", "request": "https://example.invalid/c"}
                        ]}
                    ]
                },
                {"name": "Root", "request": {"url": "https://example.invalid/d", "auth": null}}
            ]
        }"#;
        let ic = import_one(text);
        for name in ["Silent", "Explicit"] {
            assert_eq!(
                active_auth(request(&ic, name)),
                (AuthType::Basic, vec!["admin", "pw"]),
                "{name}"
            );
        }
        assert_eq!(request(&ic, "Open").auth_type, AuthType::None);
        assert_eq!(
            active_auth(request(&ic, "Root")),
            (AuthType::Bearer, vec!["root-token"])
        );
    }

    #[test]
    fn v2_0_auth_settings_given_as_an_object_import() {
        let ic = import_one(&fixture("postman-v2.0-users.json"));
        assert_eq!(
            active_auth(request(&ic, "Create user")),
            (AuthType::Basic, vec!["admin", "hunter2"])
        );
        assert_eq!(request(&ic, "Get user").auth_type, AuthType::None);
    }

    #[test]
    fn a_postman_jwt_nyawit_can_sign_imports_as_jwt_auth() {
        let text = r#"{
            "info": {"name": "JWT"},
            "item": [{"name": "Me", "request": {"url": "https://example.invalid/me", "auth": {
                "type": "jwt",
                "jwt": [
                    {"key": "secret", "value": "{{jwt_secret}}"},
                    {"key": "payload", "value": "{\"sub\": \"ada\", \"iat\": 1}"},
                    {"key": "algorithm", "value": "HS256"},
                    {"key": "isSecretBase64Encoded", "value": false},
                    {"key": "addTokenTo", "value": "header"},
                    {"key": "headerPrefix", "value": "Bearer"},
                    {"key": "queryParamKey", "value": "token"},
                    {"key": "header", "value": "{}"}
                ]
            }}}]
        }"#;
        assert_eq!(
            active_auth(&import_one(text).requests[0]),
            (AuthType::JwtUser, vec!["{{jwt_secret}}", "ada", "HS256"])
        );
    }

    #[test]
    fn auth_nyawit_cannot_send_imports_as_none_with_a_warning() {
        let text = r#"{
            "info": {"name": "Odd auth"},
            "item": [
                {"name": "OAuth", "request": {"url": "https://example.invalid", "auth": {
                    "type": "oauth2", "oauth2": [{"key": "accessToken", "value": "t"}]
                }}},
                {"name": "Signed", "auth": {"type": "awsv4"}, "item": [
                    {"name": "Inside", "request": "https://example.invalid/s3"}
                ]},
                {"name": "RS256", "request": {"url": "https://example.invalid", "auth": {
                    "type": "jwt", "jwt": [{"key": "algorithm", "value": "RS256"}]
                }}},
                {"name": "Claims", "request": {"url": "https://example.invalid", "auth": {
                    "type": "jwt", "jwt": [{"key": "payload", "value": "{\"sub\": \"a\", \"role\": \"admin\"}"}]
                }}}
            ]
        }"#;
        let (ic, warnings) = convert(serde_json::from_str(text).unwrap());
        assert_eq!(ic.all_requests().len(), 4);
        assert_eq!(
            ic.all_requests()
                .iter()
                .filter(|r| r.auth_type == AuthType::None)
                .count(),
            3
        );
        assert_eq!(
            ic.all_requests()
                .iter()
                .find(|r| r.name == "Inside")
                .unwrap()
                .auth_type,
            AuthType::AwsV4
        );
        let dropped = |item: &str, kind: &str| {
            format!(
                "\"{item}\" uses {kind} auth, which Nyawit API can't send, so it was imported without auth"
            )
        };
        assert_eq!(
            warnings,
            [
                dropped("OAuth", "oauth2"),
                dropped("RS256", "jwt"),
                dropped("Claims", "jwt"),
            ]
        );
    }

    // ── Bodies ────────────────────────────────────────────────────────────

    #[test]
    fn raw_body_type_follows_the_language_then_the_text() {
        assert_eq!(
            raw_body_type(Some("json"), "{{payload}}"),
            BodyType::Raw(RawBodyType::Json)
        );
        for (language, kind) in [
            ("text", RawBodyType::Text),
            ("xml", RawBodyType::Xml),
            ("html", RawBodyType::Html),
            ("javascript", RawBodyType::JavaScript),
        ] {
            assert_eq!(
                raw_body_type(Some(language), "{\"a\": 1}"),
                BodyType::Raw(kind),
                "{language}"
            );
        }
        assert_eq!(
            raw_body_type(None, "{\"a\": 1}"),
            BodyType::Raw(RawBodyType::Json)
        );
        assert_eq!(
            raw_body_type(None, "[1, 2]"),
            BodyType::Raw(RawBodyType::Json)
        );
        assert_eq!(
            raw_body_type(None, "<note>hi</note>"),
            BodyType::Raw(RawBodyType::Text)
        );
        assert_eq!(raw_body_type(None, ""), BodyType::Raw(RawBodyType::Text));
    }

    #[test]
    fn urlencoded_bodies_import_as_text_form_fields() {
        let ic = storefront();
        let refresh = request(&ic, "Refresh token");
        assert_eq!(refresh.body_type, BodyType::UrlEncoded);
        assert_eq!(
            form_rows(refresh),
            [
                (
                    "grant_type".to_owned(),
                    "refresh_token".to_owned(),
                    FormFieldType::Text,
                    true
                ),
                (
                    "refresh_token".to_owned(),
                    "{{refresh_token}}".to_owned(),
                    FormFieldType::Text,
                    true
                ),
            ]
        );
    }

    #[test]
    fn forms_without_file_fields_round_trip_as_formdata() {
        let mut login = blank_request("req-login", "Log in");
        login.method = HttpMethod::Post;
        login.body_type = BodyType::FormData;
        let text_field = form_fields().remove(0);
        let mut off = text_field.clone();
        off.key = "remember".into();
        off.enabled = false;
        login.form_data_fields = vec![text_field, off];

        let exported: Value =
            serde_json::from_str(&export(&collection_of(login.clone()), WITH_SECRETS)).unwrap();
        assert_eq!(exported["item"][0]["request"]["body"]["mode"], "formdata");

        let got = round_trip(login.clone());
        assert_eq!(got.body_type, BodyType::FormData);
        assert_eq!(form_rows(&got), form_rows(&login));
    }

    #[test]
    fn a_disabled_file_field_keeps_a_form_as_formdata() {
        let upload = request_variants()
            .into_iter()
            .find(|r| r.id == "req-patch")
            .unwrap();
        assert!(
            upload
                .form_data_fields
                .iter()
                .any(|f| f.field_type == FormFieldType::File && !f.enabled)
        );
        let exported: Value =
            serde_json::from_str(&export(&collection_of(upload), WITH_SECRETS)).unwrap();
        assert_eq!(exported["item"][0]["request"]["body"]["mode"], "formdata");
    }

    #[test]
    fn file_fields_import_their_path_and_type() {
        let ic = import_one(
            r#"{"info": {"name": "c"}, "item": [{"name": "up", "request": {"method": "POST",
                "body": {"mode": "formdata", "formdata": [
                    {"key": "caption", "type": "text", "value": "hi"},
                    {"key": "img", "type": "file", "src": "front.png", "contentType": "image/png"}]}}}]}"#,
        );
        let fields = &ic.requests[0].form_data_fields;
        assert_eq!(
            (
                fields[0].file_name.as_deref(),
                fields[0].mime_type.as_deref()
            ),
            (None, None)
        );
        assert_eq!(fields[1].field_type, FormFieldType::File);
        assert_eq!(fields[1].file_name.as_deref(), Some("front.png"));
        assert_eq!(fields[1].mime_type.as_deref(), Some("image/png"));
        assert_eq!(fields[1].file_data, None, "the content is not in the file");
    }

    #[test]
    fn file_fields_keep_their_file_name_and_type_both_ways() {
        let upload = request_variants()
            .into_iter()
            .find(|r| r.id == "req-patch")
            .unwrap();
        let exported: Value =
            serde_json::from_str(&export(&collection_of(upload.clone()), WITH_SECRETS)).unwrap();
        let rows = &exported["item"][0]["request"]["body"]["formdata"];
        assert_eq!(rows[1]["src"], "front.png");
        assert_eq!(rows[1]["contentType"], "image/png");
        assert!(rows[0].get("src").is_none(), "text fields carry no file");

        let back = round_trip(upload);
        let file = &back.form_data_fields[1];
        assert_eq!(file.file_name.as_deref(), Some("front.png"));
        assert_eq!(file.mime_type.as_deref(), Some("image/png"));
    }

    #[test]
    fn a_file_field_listing_several_files_keeps_the_first() {
        let ic = import_one(
            r#"{"info": {"name": "c"}, "item": [{"name": "up", "request": {"method": "POST",
                "body": {"mode": "formdata", "formdata": [
                    {"key": "f", "type": "file", "src": ["/tmp/a.png", "/tmp/b.png"]}]}}}]}"#,
        );
        let field = &ic.requests[0].form_data_fields[0];
        assert_eq!(field.file_name.as_deref(), Some("/tmp/a.png"));
    }

    #[test]
    fn a_url_without_raw_is_rebuilt_from_its_parts() {
        let ic = import_one(
            r#"{"info": {"name": "c"}, "item": [{"name": "r", "request": {"method": "GET",
                "url": {"protocol": "https", "host": ["api", "example", "com"], "port": "8443",
                        "path": ["v1", {"type": "string", "value": "users"}],
                        "query": [{"key": "page", "value": "2"}]}}}]}"#,
        );
        let req = &ic.requests[0];
        assert_eq!(req.url, "https://api.example.com:8443/v1/users");
        assert_eq!(kvs(&req.params), [("page", "2", true)]);
    }

    #[test]
    fn custom_methods_import_as_custom() {
        let outcome = import(
            r#"{"info": {"name": "c"}, "item": [{"name": "Find", "request": {"method": "PROPFIND", "url": "https://x.io"}}]}"#,
        )
        .unwrap();
        assert_eq!(
            outcome.collections[0].requests[0].method,
            HttpMethod::Custom("PROPFIND".into())
        );
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    }

    // ── Scripts, descriptions, variables ──────────────────────────────────

    #[test]
    fn event_scripts_are_inherited_from_collection_and_folders() {
        let outcome = import(&fixture("postman-v2.1-roundtrip.json")).unwrap();
        let ic = &outcome.collections[0];

        let ping = request(ic, "Ping");
        assert!(ping.pre_request_script.contains("run_id"), "collection pre");
        assert!(!ping.pre_request_script.contains("X-Run"), "not in Admin");
        assert!(ping.test_script.contains("status is not 500"));

        let report = request(ic, "Monthly report");
        let pre = &report.pre_request_script;
        assert!(
            pre.find("run_id").unwrap() < pre.find("X-Run").unwrap(),
            "collection script runs before the folder's: {pre}"
        );
        let test = &report.test_script;
        assert!(
            test.find("status is not 500").unwrap() < test.find("has rows").unwrap(),
            "collection test runs before the request's: {test}"
        );

        // The storefront fixture's one test script used to be dropped.
        let storefront = storefront();
        let login = request(&storefront, "Login");
        assert!(login.test_script.contains("pm.environment.set"));
        assert!(
            login.pre_request_script.is_empty(),
            "empty collection event"
        );
    }

    #[test]
    fn scripts_export_as_events_and_come_back() {
        let mut req = blank_request("req-scripted", "Scripted");
        req.url = "https://example.invalid".into();
        req.pre_request_script = "const a = 1;\nconsole.log(a);\n".into();
        req.test_script = "pm.test(\"ok\", function () {});".into();
        let exported: Value =
            serde_json::from_str(&export(&collection_of(req.clone()), WITH_SECRETS)).unwrap();
        let event = &exported["item"][0]["event"];
        assert_eq!(event[0]["listen"], "prerequest");
        assert_eq!(event[0]["script"]["type"], "text/javascript");
        assert_eq!(
            event[0]["script"]["exec"],
            json!(["const a = 1;", "console.log(a);", ""])
        );
        assert_eq!(event[1]["listen"], "test");

        let got = round_trip(req.clone());
        assert_eq!(got.pre_request_script, req.pre_request_script);
        assert_eq!(got.test_script, req.test_script);

        // No scripts, no `event` key.
        let plain = blank_request("req-plain", "Plain");
        let exported: Value =
            serde_json::from_str(&export(&collection_of(plain), WITH_SECRETS)).unwrap();
        assert!(exported["item"][0].get("event").is_none());
    }

    #[test]
    fn disabled_and_foreign_events_are_skipped_with_warnings_where_needed() {
        let outcome = import(
            r#"{"info": {"name": "c"}, "item": [{"name": "r",
                "event": [
                    {"listen": "prerequest", "disabled": true,
                     "script": {"exec": ["off();"]}},
                    {"listen": "test", "script": {"exec": "on();"}},
                    {"listen": "prerequest", "script": {"src": "setup.js"}},
                    {"listen": "mock", "script": {"exec": ["mock();"]}}
                ],
                "request": {"url": "https://example.invalid"}}]}"#,
        )
        .unwrap();
        let req = &outcome.collections[0].requests[0];
        assert_eq!(req.pre_request_script, "");
        assert_eq!(req.test_script, "on();", "exec as one string");
        assert_eq!(
            outcome.warnings,
            [
                "\"r\" has a prerequest script in an external file, which was not imported",
                "\"r\" has a mock script, which Nyawit API can't run, so it was not imported",
            ]
        );
    }

    #[test]
    fn descriptions_and_saved_responses_are_stored_not_warned() {
        let outcome = import(&fixture("postman-v2.1-roundtrip.json")).unwrap();
        assert_eq!(
            outcome.collections[0].collection.description,
            "Every feature the importer should carry."
        );
        let ping = outcome.collections[0]
            .all_requests()
            .into_iter()
            .find(|r| r.name == "Ping")
            .expect("Ping");
        assert_eq!(ping.description, "Plain health check.");
        assert_eq!(ping.examples.len(), 1);
        assert_eq!(ping.examples[0].name, "OK");
        assert_eq!(ping.examples[0].response.status, 200);
        assert_eq!(ping.examples[0].response.body, "{\"ok\": true}");
        for warning in [
            "\"Ping\" has descriptions on its headers or parameters, which Nyawit API can't store, so they were not imported",
            "collection variable \"legacy_host\" is disabled, and environments can't hold disabled variables, so it was not imported",
        ] {
            assert!(
                outcome.warnings.iter().any(|w| w == warning),
                "missing {warning:?} in {:?}",
                outcome.warnings
            );
        }
        // Folder descriptions are stored on the group now, not warned.
        let admin = outcome.collections[0]
            .all_groups()
            .into_iter()
            .find(|g| g.name == "Admin")
            .expect("Admin folder");
        assert!(!admin.description.is_empty());
        // Empty descriptions (the v2.0 fixture is full of them) stay quiet.
        let outcome = import(&fixture("postman-v2.0-users.json")).unwrap();
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    }

    #[test]
    fn fixture_round_trip_keeps_every_request_and_the_variables() {
        let outcome = import(&fixture("postman-v2.1-roundtrip.json")).unwrap();
        let original = outcome.collections[0].clone();
        let exported = export_with_environments(&original, &outcome.environments, WITH_SECRETS);
        let parsed: Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(
            parsed["info"]["schema"],
            "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        );
        // Folders and requests keep their interleaved order.
        let top: Vec<&str> = parsed["item"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            top,
            ["Ping", "Admin", "Login form", "Search", "Note"],
            "Ping was first in the file, before the Admin folder"
        );
        // Collection variables travel, the secret one typed as secret.
        let variable = parsed["variable"].as_array().unwrap();
        let row = |key: &str| variable.iter().find(|v| v["key"] == key).unwrap();
        assert_eq!(row("base_url")["type"], "string");
        assert_eq!(row("api_token")["type"], "secret");
        assert_eq!(row("api_token")["value"], "collection-token");
        assert!(
            variable.iter().all(|v| v["key"] != "legacy_host"),
            "disabled variable was left out on import"
        );

        let back = import(&exported).unwrap();
        let reimported = &back.collections[0];
        assert_eq!(reimported.collection.name, original.collection.name);
        assert_eq!(
            back.environments[0].variables, outcome.environments[0].variables,
            "variables round-trip through the collection"
        );
        let tree = |ic: &ImportedCollection| -> Vec<(String, Vec<String>)> {
            ic.all_groups()
                .iter()
                .map(|g| {
                    let mut children: Vec<(i64, String)> = g
                        .groups
                        .iter()
                        .map(|c| (c.sort_order, c.name.clone()))
                        .chain(g.requests.iter().map(|r| (r.sort_order, r.name.clone())))
                        .collect();
                    children.sort();
                    (
                        g.name.clone(),
                        children.into_iter().map(|(_, name)| name).collect(),
                    )
                })
                .collect()
        };
        assert_eq!(tree(reimported), tree(&original));
        for want in original.all_requests() {
            let got = request(reimported, &want.name);
            assert_eq!(got.method, want.method, "{}", want.name);
            assert_eq!(as_opened(got), as_opened(want), "{}", want.name);
            assert_eq!(kvs(&got.headers), kvs(&want.headers), "{}", want.name);
            assert_eq!(got.body_type, want.body_type, "{}", want.name);
            assert_eq!(got.body, want.body, "{}", want.name);
            assert_eq!(
                got.graphql_variables, want.graphql_variables,
                "{}",
                want.name
            );
            assert_eq!(form_rows(got), form_rows(want), "{}", want.name);
            assert_eq!(active_auth(got), active_auth(want), "{}", want.name);
            assert_eq!(
                got.pre_request_script, want.pre_request_script,
                "{}",
                want.name
            );
            assert_eq!(got.test_script, want.test_script, "{}", want.name);
        }
        // Inherited auth was flattened onto each request, so the second
        // trip is stable too.
        let again = import(&export_with_environments(
            reimported,
            &back.environments,
            WITH_SECRETS,
        ))
        .unwrap();
        for want in reimported.all_requests() {
            let got = request(&again.collections[0], &want.name);
            assert_eq!(active_auth(got), active_auth(want), "{}", want.name);
            assert_eq!(got.test_script, want.test_script, "{}", want.name);
        }
    }

    #[test]
    fn export_without_secrets_blanks_secret_variables_only() {
        let outcome = import(&fixture("postman-v2.1-roundtrip.json")).unwrap();
        let exported = export_with_environments(
            &outcome.collections[0],
            &outcome.environments,
            ExportOptions::default(),
        );
        assert!(!exported.contains("collection-token"), "{exported}");
        let parsed: Value = serde_json::from_str(&exported).unwrap();
        let variable = parsed["variable"].as_array().unwrap();
        let row = |key: &str| variable.iter().find(|v| v["key"] == key).unwrap();
        assert_eq!(row("api_token")["value"], "");
        assert_eq!(row("api_token")["type"], "secret");
        assert_eq!(row("base_url")["value"], "https://api.example.com/v1");
    }

    // ── Environments ──────────────────────────────────────────────────────

    #[test]
    fn environment_fixture_imports_with_warnings_for_what_cant_be_kept() {
        let outcome = import_environment(&fixture("postman-environment.json")).unwrap();
        assert!(outcome.collections.is_empty());
        let [env] = outcome.environments.as_slice() else {
            panic!("{:?}", outcome.environments);
        };
        assert_eq!(env.name, "Production");
        assert!(!env.is_active);
        let mut vars: Vec<(&str, &str)> = env
            .variables
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        vars.sort_unstable();
        assert_eq!(
            vars,
            [
                ("api_token", "prod-token-123"),
                ("base_url", "https://api.example.com/v1"),
                ("empty", ""),
                ("region", "eu-west"),
            ],
            "the disabled variable is left out"
        );
        assert_eq!(
            outcome.warnings,
            [
                "\"debug\" is disabled, and environments can't hold disabled variables, so it was not imported"
            ]
        );
        assert_eq!(
            env.var_meta["region"].description.as_deref(),
            Some("Where the API runs"),
            "the row description is kept"
        );
    }

    #[test]
    fn environment_round_trips_and_secrets_stay_out_by_default() {
        let outcome = import_environment(&fixture("postman-environment.json")).unwrap();
        let env = &outcome.environments[0];

        let exported = export_environment(env, WITH_SECRETS);
        let parsed: Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(parsed["name"], "Production");
        assert_eq!(parsed["_postman_variable_scope"], "environment");
        let values = parsed["values"].as_array().unwrap();
        let keys: Vec<&str> = values.iter().map(|v| v["key"].as_str().unwrap()).collect();
        assert_eq!(keys, ["api_token", "base_url", "empty", "region"], "sorted");
        let token = &values[0];
        assert_eq!(token["type"], "secret");
        assert_eq!(token["value"], "prod-token-123");
        assert_eq!(token["enabled"], true);
        assert_eq!(values[1]["type"], "default");

        let back = import_environment(&exported).unwrap();
        assert_eq!(back.environments[0].name, env.name);
        assert_eq!(back.environments[0].variables, env.variables);
        assert!(back.warnings.is_empty(), "{:?}", back.warnings);

        let shared = export_environment(env, ExportOptions::default());
        assert!(!shared.contains("prod-token-123"), "{shared}");
        let parsed: Value = serde_json::from_str(&shared).unwrap();
        assert_eq!(parsed["values"][0]["value"], "");
        assert_eq!(parsed["values"][0]["type"], "secret");
        assert_eq!(
            parsed["values"][1]["value"], "https://api.example.com/v1",
            "plain variables still travel"
        );
    }

    #[test]
    fn malformed_environments_are_rejected() {
        for (text, needle) in [
            ("hello", "expected value"),
            (r#"{"values": []}"#, "missing field `name`"),
            (r#"{"name": "x"}"#, "missing field `values`"),
            (
                r#"{"info": {"name": "c"}, "item": []}"#,
                "missing field `name`",
            ),
        ] {
            let err = import_environment(text).unwrap_err();
            assert!(
                err.starts_with("Invalid Postman environment JSON: ") && err.contains(needle),
                "{err}"
            );
        }
        // Keyless rows are skipped, numeric values keep their spelling.
        let outcome = import_environment(
            r#"{"name": "n", "values": [{"value": "x"}, {"key": "port", "value": 8080}]}"#,
        )
        .unwrap();
        assert_eq!(
            outcome.environments[0].variables,
            [("port".to_owned(), "8080".to_owned())].into()
        );
    }

    // ── v2.0 shapes and body modes ────────────────────────────────────────

    #[test]
    fn v2_0_header_string_and_enabled_false_rows_import() {
        let ic = import_one(
            r#"{"info": {"name": "c"}, "item": [{"name": "r", "request": {
                "method": "POST", "url": "https://example.invalid",
                "header": "Accept: application/json\nX-Debug: 1",
                "body": {"mode": "formdata", "formdata": [
                    {"key": "on", "value": "1", "type": "text", "enabled": true},
                    {"key": "off", "value": "2", "type": "text", "enabled": false}]}}}]}"#,
        );
        let req = &ic.requests[0];
        assert_eq!(
            kvs(&req.headers),
            [("Accept", "application/json", true), ("X-Debug", "1", true)]
        );
        assert_eq!(
            form_rows(req),
            [
                ("on".to_owned(), "1".to_owned(), FormFieldType::Text, true),
                ("off".to_owned(), "2".to_owned(), FormFieldType::Text, false),
            ]
        );
    }

    #[test]
    fn a_file_body_imports_as_binary() {
        for mode in ["file", "binary"] {
            let outcome = import(&format!(
                r#"{{"info": {{"name": "c"}}, "item": [{{"name": "Up", "request": {{
                    "method": "POST", "url": "https://example.invalid",
                    "body": {{"mode": "{mode}", "file": {{"src": "a.bin"}}}}}}}}]}}"#
            ))
            .unwrap();
            assert_eq!(
                outcome.collections[0].requests[0].body_type,
                BodyType::Binary
            );
            assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        }
        // A disabled body sends nothing, so it needs no warning.
        let outcome = import(
            r#"{"info": {"name": "c"}, "item": [{"name": "r", "request": {
                "method": "POST", "url": "https://example.invalid",
                "body": {"mode": "raw", "raw": "{}", "disabled": true}}}]}"#,
        )
        .unwrap();
        assert_eq!(outcome.collections[0].requests[0].body_type, BodyType::None);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    }

    #[test]
    fn a_disabled_path_variable_becomes_a_placeholder() {
        let ic = import_one(
            r#"{"info": {"name": "c"}, "item": [{"name": "r", "request": {"method": "GET",
                "url": {"raw": "https://example.invalid/users/:id",
                        "variable": [{"key": "id", "value": "7", "disabled": true}]}}}]}"#,
        );
        assert_eq!(ic.requests[0].url, "https://example.invalid/users/{{id}}");
    }
}
