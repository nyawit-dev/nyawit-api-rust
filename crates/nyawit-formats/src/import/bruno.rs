//! Bruno collections: `.bru` request and environment files, and
//! `OpenCollection` YAML (a bundled collection, a single request or an
//! environment), in and out.
//!
//! A single `.bru` file holds one request, so it imports as a collection of
//! one; a whole `.bru` collection exports as the tree of files Bruno keeps
//! on disk. YAML exports as one bundled `OpenCollection` document. Nyawit API
//! requests have no documentation, tags or per-request settings fields and
//! only pre-request and test scripts, so `docs`, tags and non-default
//! `settings` are reported as warnings and Bruno's post-response script and
//! tests share the test script. Auth schemes Nyawit API can't send (digest,
//! NTLM, AWS Signature v4, WSSE, OAuth 1.0, an OAuth 2.0 flow with no saved
//! token) and file bodies likewise import with a warning, without that part.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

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

use super::{Confidence, ExportOptions, ImportOutcome, yaml};

const METHODS: [&str; 9] = [
    "get", "post", "put", "patch", "delete", "head", "options", "trace", "connect",
];

/// A Bruno file in either format, judged by its shape.
pub fn import(text: &str) -> Result<ImportOutcome, String> {
    if looks_like_bru(text) {
        import_bru(text)
    } else {
        import_yaml(text)
    }
}

/// How sure this module is that `head` is a Bruno file, for the registry.
pub(crate) fn sniff(head: &str) -> Confidence {
    if looks_like_bru(head) || looks_like_opencollection(head) {
        Confidence::Certain
    } else if looks_like_yaml_environment(head) {
        Confidence::Possible
    } else {
        Confidence::No
    }
}

fn looks_like_bru(text: &str) -> bool {
    let mut meta = false;
    let mut method = false;
    let mut url = false;
    for line in text.lines().take(80) {
        let line = line.trim();
        if line == "vars {" || line.starts_with("vars:secret [") || line.starts_with("vars:secret{")
        {
            return true;
        }
        if line == "meta {" {
            meta = true;
        } else if METHODS.iter().any(|m| line == format!("{m} {{")) {
            method = true;
        } else if line.starts_with("url:") {
            url = true;
        } else if meta
            && (line.starts_with("type: http")
                || line.starts_with("type: graphql")
                || line.starts_with("type: grpc")
                || line.starts_with("type: websocket"))
        {
            return true;
        }
    }
    meta && method || method && url
}

fn looks_like_opencollection(head: &str) -> bool {
    let top = |key: &str| {
        head.lines()
            .any(|line| line.starts_with(key) && !line.starts_with(char::is_whitespace))
    };
    if top("opencollection:") {
        return true;
    }
    if top("openapi:") || top("swagger:") {
        return false;
    }
    top("info:") && (top("http:") || top("graphql:") || head.contains("type: folder"))
}

fn looks_like_yaml_environment(head: &str) -> bool {
    let top = |key: &str| head.lines().any(|line| line.starts_with(key));
    top("name:") && top("variables:") && head.contains("- name:")
}

// ── Shared conversion ─────────────────────────────────────────────────────────

/// An auth scheme Nyawit API can send, once inheritance is resolved.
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
    Cookie {
        cookies: String,
    },
}

impl Auth {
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
            Self::Cookie { cookies } => {
                req.cookie_string = cookies;
                AuthType::Cookie
            }
        };
    }
}

/// What a request, folder or collection says about its auth: absent is
/// `None` here, and means no auth of its own rather than inheritance, which
/// Bruno always spells `inherit`.
enum AuthSetting {
    Inherit,
    Set(Auth),
}

/// The defaults a collection or folder passes down to the requests in it.
#[derive(Clone, Default)]
struct Inherited {
    auth: Option<Auth>,
    headers: Vec<KeyValue>,
    pre_scripts: Vec<String>,
    post_scripts: Vec<String>,
}

fn key_value(key: &str, value: &str, enabled: bool) -> KeyValue {
    KeyValue {
        id: uuid::Uuid::new_v4().to_string(),
        key: key.to_owned(),
        value: value.to_owned(),
        enabled,
    }
}

fn form_field(
    key: &str,
    value: &str,
    enabled: bool,
    file_name: Option<String>,
    mime_type: Option<String>,
) -> FormField {
    FormField {
        id: uuid::Uuid::new_v4().to_string(),
        key: key.to_owned(),
        value: value.to_owned(),
        field_type: if file_name.is_some() {
            FormFieldType::File
        } else {
            FormFieldType::Text
        },
        enabled,
        file_name,
        file_data: None,
        mime_type,
    }
}

fn environment(name: String, variables: HashMap<String, String>) -> AppEnvironment {
    AppEnvironment {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        variables,
        is_active: false,
    }
}

fn warn_docs(warnings: &mut Vec<String>, name: &str, docs: &str) {
    if !docs.trim().is_empty() {
        warnings.push(format!(
            "\"{name}\" has documentation, which Nyawit API requests can't store, so it was not imported"
        ));
    }
}

fn warn_unsupported_auth(warnings: &mut Vec<String>, name: &str, kind: &str) {
    let kind = match kind {
        "awsv4" => "AWS Signature v4",
        "oauth1" => "OAuth 1.0",
        "oauth2" => "OAuth 2.0",
        "ntlm" => "NTLM",
        "wsse" => "WSSE",
        "jwt" => "JWT",
        other => other,
    };
    warnings.push(format!(
        "\"{name}\" uses {kind} auth, which Nyawit API can't send, so it was imported without auth"
    ));
}

fn warn_tags(warnings: &mut Vec<String>, name: &str, tags: &[String]) {
    let tags: Vec<&str> = tags
        .iter()
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty())
        .collect();
    if !tags.is_empty() {
        warnings.push(format!(
            "\"{name}\" has tags ({}), which Nyawit API requests can't store, so they were not imported",
            tags.join(", ")
        ));
    }
}

/// The `settings` rows that differ from Bruno's defaults, as `key: value`
/// text. Nyawit API has no per-request timeout, redirect or URL-encoding
/// settings, so only the defaults (which Bruno writes into every file)
/// pass silently.
fn non_default_settings(rows: &[(String, String)]) -> Vec<String> {
    rows.iter()
        .filter(|(key, value)| {
            let value = value.trim();
            !matches!(
                (key.as_str(), value),
                ("timeout", "0")
                    | ("followRedirects" | "encodeUrl", "true")
                    | ("maxRedirects", "5")
            )
        })
        .map(|(key, value)| format!("{key}: {}", value.trim()))
        .collect()
}

fn warn_settings(warnings: &mut Vec<String>, name: &str, rows: &[(String, String)]) {
    let settings = non_default_settings(rows);
    if !settings.is_empty() {
        warnings.push(format!(
            "\"{name}\" has request settings Nyawit API can't store ({}), so they were not imported",
            settings.join(", ")
        ));
    }
}

/// An OAuth 2.0 saved access token as the auth Nyawit API can send: a bearer
/// token normally, an API key when Bruno puts the token in the query or
/// under a prefix other than `Bearer`.
fn oauth2_token_auth(
    name: &str,
    token: String,
    placement: &str,
    prefix: &str,
    query_param: &str,
    warnings: &mut Vec<String>,
) -> AuthSetting {
    warnings.push(format!(
        "\"{name}\" uses OAuth 2.0 auth; its saved access token was imported, and the OAuth flow itself was not"
    ));
    if placement.to_ascii_lowercase().starts_with("query") {
        AuthSetting::Set(Auth::ApiKey {
            name: if query_param.is_empty() {
                "access_token".to_owned()
            } else {
                query_param.to_owned()
            },
            value: token,
            location: ApiKeyLocation::Query,
        })
    } else if prefix.is_empty() || prefix == "Bearer" {
        AuthSetting::Set(Auth::Bearer { token })
    } else {
        AuthSetting::Set(Auth::ApiKey {
            name: "Authorization".to_owned(),
            value: format!("{prefix} {token}"),
            location: ApiKeyLocation::Header,
        })
    }
}

/// The auth a request ends up with, resolving `inherit` against its parent.
fn resolve_auth(
    own: Option<AuthSetting>,
    inherited: &Inherited,
    name: &str,
    warnings: &mut Vec<String>,
) -> Auth {
    match own {
        Some(AuthSetting::Set(auth)) => auth,
        Some(AuthSetting::Inherit) => match &inherited.auth {
            Some(auth) => auth.clone(),
            None => {
                warnings.push(format!(
                    "\"{name}\" inherits its auth, but this file holds no collection or folder auth to inherit, so it was imported without auth"
                ));
                Auth::None
            }
        },
        None => Auth::None,
    }
}

/// `headers` with the inherited rows it doesn't already set, parents first.
fn merge_headers(inherited: &[KeyValue], own: Vec<KeyValue>) -> Vec<KeyValue> {
    let mut merged: Vec<KeyValue> = inherited
        .iter()
        .filter(|h| !own.iter().any(|o| o.key.eq_ignore_ascii_case(&h.key)))
        .cloned()
        .collect();
    for header in &mut merged {
        header.id = uuid::Uuid::new_v4().to_string();
    }
    merged.extend(own);
    merged
}

/// Scripts joined in run order, blanks dropped.
fn join_scripts(parts: &[String], own: &str) -> String {
    parts
        .iter()
        .map(String::as_str)
        .chain([own])
        .filter(|script| !script.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// `url` with each `:name` path segment a path param names replaced by its
/// value, or by `{{name}}` when it has none or is disabled.
fn apply_path_params(url: &str, params: &[(String, String, bool)]) -> String {
    if params.is_empty() {
        return url.to_owned();
    }
    let path_end = url.find(['?', '#']).unwrap_or(url.len());
    let (path, rest) = url.split_at(path_end);
    let mut out = String::with_capacity(url.len());
    for (i, segment) in path.split('/').enumerate() {
        if i > 0 {
            out.push('/');
        }
        let param = segment
            .strip_prefix(':')
            .filter(|_| i > 0)
            .and_then(|name| params.iter().find(|(key, _, _)| key == name));
        match param {
            Some((name, value, true)) if !value.is_empty() => out.push_str(value),
            Some((name, _, _)) => {
                out.push_str("{{");
                out.push_str(name);
                out.push_str("}}");
            }
            None => out.push_str(segment),
        }
    }
    out.push_str(rest);
    out
}

/// The URL and params table for a request whose query rows are `query`: the
/// rows are authoritative, so a query already in the URL moves into them
/// instead of being sent twice.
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

fn method_of(method: Option<&str>, name: &str, warnings: &mut Vec<String>) -> HttpMethod {
    match method {
        None => HttpMethod::Get,
        Some(method) => method.parse().unwrap_or_else(|_| {
            warnings.push(format!(
                "\"{name}\" uses {}, which Nyawit API can't send, so it was imported as GET",
                method.to_ascii_uppercase()
            ));
            HttpMethod::Get
        }),
    }
}

/// A body as the fields of a `SavedRequest` it fills.
struct Body {
    body_type: BodyType,
    text: String,
    graphql_variables: String,
    form_fields: Vec<FormField>,
    /// The `Content-Type` Bruno implies for a body kind Nyawit API folds
    /// into text (XML, SPARQL), kept as a header so the wire type survives.
    content_type: Option<&'static str>,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            body_type: BodyType::None,
            text: String::new(),
            graphql_variables: String::new(),
            form_fields: Vec::new(),
            content_type: None,
        }
    }
}

impl Body {
    fn new(body_type: BodyType, text: String) -> Self {
        Self {
            body_type,
            text,
            ..Self::default()
        }
    }

    fn apply_to(self, req: &mut SavedRequest) {
        req.body_type = self.body_type;
        req.body = self.text;
        req.graphql_variables = self.graphql_variables;
        req.form_data_fields = self.form_fields;
        if let Some(content_type) = self.content_type
            && !req
                .headers
                .iter()
                .any(|h| h.key.eq_ignore_ascii_case("content-type"))
        {
            req.headers
                .push(key_value("Content-Type", content_type, true));
        }
    }
}

// ── .bru files ────────────────────────────────────────────────────────────────

/// One `name { … }` block of a `.bru` file, its content as written.
struct Block {
    name: String,
    content: String,
}

impl Block {
    /// The block's `key: value` rows as (key, value, enabled). A leading `~`
    /// disables a row; a value may be a `'''…'''` multiline string or carry
    /// a type annotation (`@number 42`), which is dropped.
    fn rows(&self) -> Vec<(String, String, bool)> {
        self.rows_annotated()
            .into_iter()
            .map(|(key, value, enabled, _)| (key, value, enabled))
            .collect()
    }

    /// [`Block::rows`], with each value's type annotation (`number`,
    /// `boolean`, …) kept beside it.
    fn rows_annotated(&self) -> Vec<(String, String, bool, Option<&'static str>)> {
        let mut rows = Vec::new();
        let mut lines = self.content.lines().peekable();
        while let Some(line) = lines.next() {
            let line = line.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let key = key.trim();
            let (key, enabled) = match key.strip_prefix('~') {
                Some(key) => (key.trim(), false),
                None => (key, true),
            };
            let mut value = value.trim().to_owned();
            if let Some(rest) = value.strip_prefix("'''") {
                let mut text = rest.to_owned();
                while !text.contains("'''") {
                    match lines.next() {
                        Some(next) => {
                            text.push('\n');
                            text.push_str(next.trim());
                        }
                        None => break,
                    }
                }
                text.split("'''")
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .clone_into(&mut value);
            }
            let mut annotation = None;
            for kind in ["number", "boolean", "object", "string"] {
                let prefix = format!("@{kind} ");
                if value.starts_with(&prefix) {
                    let start = prefix.len() + value[prefix.len()..].len()
                        - value[prefix.len()..].trim_start().len();
                    value.drain(..start);
                    annotation = Some(kind);
                }
            }
            if !key.is_empty() {
                rows.push((key.to_owned(), value, enabled, annotation));
            }
        }
        rows
    }

    fn get(&self, key: &str) -> Option<String> {
        self.rows()
            .into_iter()
            .find(|(k, _, _)| k == key)
            .map(|(_, value, _)| value)
    }

    /// The block's text with the indentation Bruno writes it at removed.
    fn text(&self) -> String {
        let indent = self
            .content
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| line.len() - line.trim_start().len())
            .min()
            .unwrap_or(0);
        self.content
            .lines()
            .map(|line| line.get(indent..).unwrap_or(line.trim_start()))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned()
    }

    /// The names a `vars:secret [ … ]` block lists, one per line.
    fn names(&self) -> Vec<String> {
        self.content
            .lines()
            .map(|line| line.trim().trim_end_matches(',').trim())
            .filter(|line| !line.is_empty() && !line.starts_with("//"))
            .map(str::to_owned)
            .collect()
    }
}

/// The header of a block line: its name and opening bracket, plus any
/// content written on the same line.
fn block_header(line: &str) -> Option<(String, char, String)> {
    let line = line.trim();
    let open = line.find(['{', '['])?;
    let name = line[..open].trim();
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
        && !name.starts_with(':')
        && !name.ends_with(':')
        && !name.contains("::");
    if !valid {
        return None;
    }
    let bracket = line[open..].chars().next()?;
    let rest = line[open + bracket.len_utf8()..].trim().to_owned();
    Some((name.to_owned(), bracket, rest))
}

/// Braces a line opens minus those it closes, ignoring quoted ones, so a
/// script or JSON body doesn't end its block early.
fn brace_delta(line: &str) -> i32 {
    let mut delta = 0;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in line.chars() {
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' && q != '`' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' | '`' => quote = Some(c),
                '{' => delta += 1,
                '}' => delta -= 1,
                _ => {}
            },
        }
    }
    delta
}

fn parse_blocks(text: &str) -> Result<Vec<Block>, String> {
    let mut blocks = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let Some((name, bracket, rest)) = block_header(line) else {
            let found: String = trimmed.chars().take(60).collect();
            return Err(format!(
                "expected a Bruno block like `meta {{`, found `{found}`"
            ));
        };
        let close = if bracket == '{' { '}' } else { ']' };
        if let Some(inner) = rest.strip_suffix(close) {
            blocks.push(Block {
                name,
                content: inner.trim().to_owned(),
            });
            continue;
        }
        let mut content: Vec<String> = Vec::new();
        if !rest.is_empty() {
            content.push(rest.clone());
        }
        let mut depth = 1 + brace_delta(&rest);
        let mut closed = false;
        for line in lines.by_ref() {
            if line == close.to_string() {
                closed = true;
                break;
            }
            if bracket == '{' {
                depth += brace_delta(line);
                if depth <= 0 && line.trim() == "}" {
                    closed = true;
                    break;
                }
            } else if line.trim() == "]" {
                closed = true;
                break;
            }
            content.push(line.to_owned());
        }
        if !closed {
            return Err(format!("the `{name}` block is never closed"));
        }
        blocks.push(Block {
            name,
            content: content.join("\n"),
        });
    }
    Ok(blocks)
}

fn block<'a>(blocks: &'a [Block], name: &str) -> Option<&'a Block> {
    blocks.iter().find(|b| b.name == name)
}

/// A `.bru` request, environment, or collection/folder defaults file.
// Splitting this parser further is tracked work; the allow is scoped to
// this function rather than the module.
#[allow(clippy::too_many_lines)]
pub fn import_bru(text: &str) -> Result<ImportOutcome, String> {
    let blocks = parse_blocks(text)?;
    if blocks.is_empty() {
        return Err("the file holds no Bruno blocks".to_owned());
    }
    let mut warnings = Vec::new();
    let meta = block(&blocks, "meta");
    let meta_name = meta.and_then(|m| m.get("name")).filter(|n| !n.is_empty());
    let kind = meta.and_then(|m| m.get("type")).unwrap_or_default();
    if matches!(kind.as_str(), "grpc" | "websocket") {
        return Err(format!(
            "this is a Bruno {kind} request, which Nyawit API can't import"
        ));
    }

    let variables = bru_variables(&blocks);

    let Some(method_block) = blocks.iter().find(|b| METHODS.contains(&b.name.as_str())) else {
        return Ok(bru_without_request(
            &blocks,
            meta_name,
            variables,
            &mut warnings,
        ));
    };

    let name = meta_name.unwrap_or_else(|| "Untitled".to_owned());
    let collection = Collection::new("Imported from Bruno".to_owned());
    let seq = meta
        .and_then(|m| m.get("seq"))
        .and_then(|seq| seq.parse::<i64>().ok());
    let mut req = SavedRequest::new_in_group(
        collection.id.clone(),
        None,
        name.clone(),
        seq.map_or(0, |seq| (seq - 1).max(0)),
    );
    req.method = method_of(Some(&method_block.name), &name, &mut warnings);

    let query: Vec<KeyValue> = ["params:query", "query"]
        .iter()
        .filter_map(|n| block(&blocks, n))
        .flat_map(Block::rows)
        .map(|(key, value, enabled)| key_value(&key, &value, enabled))
        .collect();
    let path_params = block(&blocks, "params:path").map_or_else(Default::default, Block::rows);
    let url = method_block.get("url").unwrap_or_default();
    (req.url, req.params) = url_and_params(&apply_path_params(&url, &path_params), &query);
    req.headers = block(&blocks, "headers").map_or_else(Default::default, |b| {
        b.rows()
            .iter()
            .map(|(key, value, enabled)| key_value(key, value, *enabled))
            .collect()
    });

    let auth_mode = method_block.get("auth");
    let own_auth = bru_auth(&blocks, auth_mode.as_deref(), &name, &mut warnings);
    resolve_auth(own_auth, &Inherited::default(), &name, &mut warnings).apply_to(&mut req);

    bru_body(
        &blocks,
        method_block.get("body").as_deref(),
        &name,
        &mut warnings,
    )
    .apply_to(&mut req);

    req.pre_request_script = join_scripts(
        &[bru_vars_script(&blocks, "vars:pre-request")],
        &block_text(&blocks, "script:pre-request"),
    );
    let assertions = bru_assertions(&blocks, &name, &mut warnings);
    req.test_script = join_scripts(
        &[
            block_text(&blocks, "script:post-response"),
            bru_vars_script(&blocks, "vars:post-response"),
            assertions,
        ],
        &block_text(&blocks, "tests"),
    );
    if let Some(docs) = block(&blocks, "docs") {
        warn_docs(&mut warnings, &name, &docs.text());
    }
    if let Some(settings) = block(&blocks, "settings") {
        let rows: Vec<(String, String)> = settings
            .rows()
            .into_iter()
            .map(|(key, value, _)| (key, value))
            .collect();
        warn_settings(&mut warnings, &name, &rows);
    }
    if let Some(tags) = meta.and_then(|m| m.get("tags")) {
        warn_tags(
            &mut warnings,
            &name,
            &tags.split(',').map(str::to_owned).collect::<Vec<_>>(),
        );
    }
    warn_unknown_bru_blocks(&blocks, &mut warnings);

    let environments = (!variables.is_empty())
        .then(|| environment(collection.name.clone(), variables))
        .into_iter()
        .collect();
    Ok(ImportOutcome {
        collections: vec![ImportedCollection {
            collection,
            requests: vec![req],
            groups: Vec::new(),
        }],
        environments,
        warnings,
        ..ImportOutcome::default()
    })
}

/// The variables a `.bru` file's `vars` and `vars:secret` blocks declare.
/// Secret names carry no value in the file, so they come across empty.
fn bru_variables(blocks: &[Block]) -> HashMap<String, String> {
    let mut variables: HashMap<String, String> = HashMap::new();
    if let Some(vars) = block(blocks, "vars") {
        for (key, value, enabled) in vars.rows() {
            if enabled {
                variables.insert(key, value);
            }
        }
    }
    if let Some(secret) = block(blocks, "vars:secret") {
        for name in secret.names() {
            variables.entry(name).or_default();
        }
    }
    variables
}

/// A `.bru` file with no request in it: an environment, or the defaults a
/// collection or folder gives the requests beside it.
fn bru_without_request(
    blocks: &[Block],
    meta_name: Option<String>,
    variables: HashMap<String, String>,
    warnings: &mut Vec<String>,
) -> ImportOutcome {
    let defaults = [
        "auth",
        "headers",
        "script:pre-request",
        "script:post-response",
    ]
    .iter()
    .any(|name| block(blocks, name).is_some())
        || blocks.iter().any(|b| b.name.starts_with("auth:"));
    if !defaults && !variables.is_empty() {
        return ImportOutcome {
            environments: vec![environment(
                meta_name.unwrap_or_else(|| "Imported from Bruno".to_owned()),
                variables,
            )],
            warnings: std::mem::take(warnings),
            ..ImportOutcome::default()
        };
    }
    let collection = Collection::new(meta_name.unwrap_or_else(|| "Imported from Bruno".to_owned()));
    warnings.push(
        "this file holds collection or folder defaults and no request; the requests beside it in Bruno aren't in this file, so none were imported"
            .to_owned(),
    );
    if let Some(docs) = block(blocks, "docs") {
        warn_docs(warnings, &collection.name.clone(), &docs.text());
    }
    if let Some(settings) = block(blocks, "settings") {
        let rows: Vec<(String, String)> = settings
            .rows()
            .into_iter()
            .map(|(key, value, _)| (key, value))
            .collect();
        warn_settings(warnings, &collection.name.clone(), &rows);
    }
    if let Some(tags) = block(blocks, "meta").and_then(|m| m.get("tags")) {
        warn_tags(
            warnings,
            &collection.name.clone(),
            &tags.split(',').map(str::to_owned).collect::<Vec<_>>(),
        );
    }
    let environments = (!variables.is_empty())
        .then(|| environment(collection.name.clone(), variables))
        .into_iter()
        .collect();
    ImportOutcome {
        collections: vec![ImportedCollection {
            collection,
            requests: Vec::new(),
            groups: Vec::new(),
        }],
        environments,
        warnings: std::mem::take(warnings),
        ..ImportOutcome::default()
    }
}

fn block_text(blocks: &[Block], name: &str) -> String {
    block(blocks, name).map_or_else(String::new, Block::text)
}

/// `vars:pre-request` and friends as the script that sets them, so the
/// values still reach the request.
fn bru_vars_script(blocks: &[Block], name: &str) -> String {
    let Some(vars) = block(blocks, name) else {
        return String::new();
    };
    vars.rows_annotated()
        .iter()
        .filter(|(_, _, enabled, _)| *enabled)
        .map(|(key, value, _, annotation)| {
            let value = if let Some(rest) = value.strip_prefix("$res") {
                format!("res{rest}")
            } else if let Some(rest) = value.strip_prefix("$req") {
                format!("req{rest}")
            } else if matches!(annotation, Some("number" | "boolean" | "object"))
                && serde_json::from_str::<Value>(value).is_ok()
            {
                value.clone()
            } else {
                json!(value).to_string()
            };
            format!("bru.setVar({}, {value});", json!(key))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// An `assert` block kept as comments in the test script: Nyawit API's
/// scripting has no assertion table to put them in.
fn bru_assertions(blocks: &[Block], name: &str, warnings: &mut Vec<String>) -> String {
    let Some(assert) = block(blocks, "assert") else {
        return String::new();
    };
    let rows: Vec<String> = assert
        .rows()
        .iter()
        .filter(|(_, _, enabled)| *enabled)
        .map(|(key, value, _)| format!("// Bruno assertion: {key}: {value}"))
        .collect();
    if !rows.is_empty() {
        warnings.push(format!(
            "\"{name}\" has Bruno assertions, which were kept as comments in its test script"
        ));
    }
    rows.join("\n")
}

fn warn_unknown_bru_blocks(blocks: &[Block], warnings: &mut Vec<String>) {
    const KNOWN: [&str; 20] = [
        "meta",
        "params:query",
        "params:path",
        "query",
        "headers",
        "auth",
        "vars",
        "vars:secret",
        "vars:pre-request",
        "vars:post-response",
        "script:pre-request",
        "script:post-response",
        "tests",
        "assert",
        "docs",
        "settings",
        "example",
        "body:graphql:vars",
        "grpc",
        "ws",
    ];
    let mut unknown: Vec<&str> = Vec::new();
    for block in blocks {
        let known = KNOWN.contains(&block.name.as_str())
            || METHODS.contains(&block.name.as_str())
            || block.name.starts_with("auth:")
            || block.name.starts_with("body:");
        if !known && !unknown.contains(&block.name.as_str()) {
            unknown.push(&block.name);
        }
    }
    if block(blocks, "example").is_some() {
        warnings.push(
            "saved response examples were not imported: Nyawit API requests can't store them"
                .to_owned(),
        );
    }
    if !unknown.is_empty() {
        warnings.push(format!(
            "Bruno blocks Nyawit API doesn't read were skipped: {}",
            unknown.join(", ")
        ));
    }
}

/// The auth a `.bru` request sets: the mode in its method block, and the
/// matching `auth:<mode>` block's fields.
fn bru_auth(
    blocks: &[Block],
    mode: Option<&str>,
    name: &str,
    warnings: &mut Vec<String>,
) -> Option<AuthSetting> {
    let mode = match mode {
        Some(mode) => mode.to_owned(),
        None => blocks
            .iter()
            .find(|b| b.name.starts_with("auth:"))
            .map(|b| b.name["auth:".len()..].to_owned())?,
    };
    let fields = block(blocks, &format!("auth:{mode}"));
    let field = |key: &str| fields.and_then(|b| b.get(key)).unwrap_or_default();
    Some(match mode.as_str() {
        "inherit" => AuthSetting::Inherit,
        "none" => AuthSetting::Set(Auth::None),
        "bearer" => AuthSetting::Set(Auth::Bearer {
            token: field("token"),
        }),
        "basic" => AuthSetting::Set(Auth::Basic {
            user: field("username"),
            pass: field("password"),
        }),
        "apikey" => AuthSetting::Set(Auth::ApiKey {
            name: field("key"),
            value: field("value"),
            location: api_key_location(&field("placement")),
        }),
        "cookie" => AuthSetting::Set(Auth::Cookie {
            cookies: ["cookie", "cookies", "value"]
                .iter()
                .map(|key| field(key))
                .find(|value| !value.is_empty())
                .unwrap_or_default(),
        }),
        "oauth2" => {
            let token = ["access_token", "accessToken", "token"]
                .iter()
                .map(|key| field(key))
                .find(|token| !token.is_empty());
            match token {
                Some(token) => oauth2_token_auth(
                    name,
                    token,
                    &field("token_placement"),
                    &["token_header_prefix", "token_prefix", "tokenPrefix"]
                        .iter()
                        .map(|key| field(key))
                        .find(|prefix| !prefix.is_empty())
                        .unwrap_or_else(|| "Bearer".to_owned()),
                    &field("token_query_param"),
                    warnings,
                ),
                None => {
                    warn_unsupported_auth(warnings, name, "oauth2");
                    AuthSetting::Set(Auth::None)
                }
            }
        }
        other => {
            warn_unsupported_auth(warnings, name, other);
            AuthSetting::Set(Auth::None)
        }
    })
}

fn api_key_location(placement: &str) -> ApiKeyLocation {
    if placement.to_ascii_lowercase().starts_with("query") {
        ApiKeyLocation::Query
    } else {
        ApiKeyLocation::Header
    }
}

/// A form body. Nyawit API sends a form as multipart only when it has a
/// file field and urlencoded otherwise, so a multipart form of text fields
/// alone (or a urlencoded form carrying a file) changes encoding on the
/// wire; say so rather than let it pass silently.
fn form_body(
    mode: &str,
    form_fields: Vec<FormField>,
    name: &str,
    warnings: &mut Vec<String>,
) -> Body {
    let has_file = form_fields
        .iter()
        .any(|f| f.enabled && f.field_type == FormFieldType::File);
    if mode == "multipart-form" && !has_file && !form_fields.is_empty() {
        warnings.push(format!(
            "\"{name}\" has a multipart form with no file field; Nyawit API sends such a form urlencoded, so its encoding will differ"
        ));
    }
    if mode == "form-urlencoded" && has_file {
        warnings.push(format!(
            "\"{name}\" has a urlencoded form with a file field; Nyawit API sends such a form as multipart, so its encoding will differ"
        ));
    }
    Body {
        form_fields,
        ..Body::new(BodyType::FormData, String::new())
    }
}

/// The body a `.bru` request sends: the mode in its method block, and the
/// matching `body:<mode>` block.
fn bru_body(blocks: &[Block], mode: Option<&str>, name: &str, warnings: &mut Vec<String>) -> Body {
    let mode = match mode {
        Some(mode) => mode.to_owned(),
        None => match blocks
            .iter()
            .find(|b| b.name.starts_with("body:") && b.name != "body:graphql:vars")
        {
            Some(block) => block.name["body:".len()..].to_owned(),
            None => return Body::default(),
        },
    };
    let content = block(blocks, &format!("body:{mode}"));
    match mode.as_str() {
        "none" => Body::default(),
        "json" => Body::new(
            BodyType::Json,
            content.map_or_else(String::new, Block::text),
        ),
        "text" => Body::new(
            BodyType::Text,
            content.map_or_else(String::new, Block::text),
        ),
        "xml" | "sparql" => Body {
            content_type: Some(if mode == "xml" {
                "application/xml"
            } else {
                "application/sparql-query"
            }),
            ..Body::new(
                BodyType::Text,
                content.map_or_else(String::new, Block::text),
            )
        },
        "graphql" => Body {
            graphql_variables: block_text(blocks, "body:graphql:vars"),
            ..Body::new(
                BodyType::GraphQL,
                content.map_or_else(String::new, Block::text),
            )
        },
        "form-urlencoded" | "multipart-form" => form_body(
            &mode,
            content.map_or_else(Default::default, |b| {
                b.rows()
                    .iter()
                    .map(|(key, value, enabled)| bru_form_field(key, value, *enabled))
                    .collect()
            }),
            name,
            warnings,
        ),
        other => {
            warnings.push(format!(
                "\"{name}\" has a {other} body, which Nyawit API can't send, so it was imported without a body"
            ));
            Body::default()
        }
    }
}

/// One form row. A multipart file row is `key: @file(path) @contentType(type)`
/// and a text row may carry the same trailing `@contentType(type)`; the
/// file's content isn't read, so it has to be picked again before sending.
fn bru_form_field(key: &str, value: &str, enabled: bool) -> FormField {
    if let Some(rest) = value.strip_prefix("@file(") {
        let (path, rest) = rest.split_once(')').unwrap_or((rest, ""));
        let mime = rest
            .trim()
            .strip_prefix("@contentType(")
            .and_then(|rest| rest.strip_suffix(')'))
            .map(str::to_owned);
        return form_field(key, "", enabled, Some(path.to_owned()), mime);
    }
    if let Some((text, mime)) = value.rsplit_once(" @contentType(")
        && let Some(mime) = mime.strip_suffix(')')
        && !mime.contains(['(', ')', ' '])
    {
        return form_field(key, text, enabled, None, Some(mime.to_owned()));
    }
    form_field(key, value, enabled, None, None)
}

// ── `OpenCollection` YAML ───────────────────────────────────────────────────────

/// A value as text: numbers and booleans in their YAML spelling, a typed
/// value's inner value, and the selected (or first) of a list of variants.
fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        Value::Bool(_) | Value::Number(_) => Some(value.to_string()),
        Value::Array(variants) => variants
            .iter()
            .find(|v| v.get("selected").and_then(Value::as_bool) == Some(true))
            .or_else(|| variants.first())
            .and_then(|variant| {
                variant
                    .get("value")
                    .map_or_else(|| value_text(variant), value_text)
            }),
        Value::Object(_) => value.get("value").and_then(value_text),
    }
}

fn text_of(value: Option<&Value>) -> String {
    value.and_then(value_text).unwrap_or_default()
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| !v.is_null())
}

/// Rows given as a list of `{name, value, disabled}` objects or as a map.
fn rows(value: Option<&Value>) -> Vec<(String, String, bool)> {
    match value {
        Some(Value::Array(rows)) => rows
            .iter()
            .filter_map(|row| {
                let name = text_of(field(row, "name").or_else(|| field(row, "key")));
                if name.is_empty() {
                    return None;
                }
                let disabled = row
                    .get("disabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || row.get("enabled").and_then(Value::as_bool) == Some(false);
                Some((name, text_of(field(row, "value")), !disabled))
            })
            .collect(),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(name, value)| (name.clone(), text_of(Some(value)), true))
            .collect(),
        _ => Vec::new(),
    }
}

/// The enabled variables of a `variables` list or map. A secret variable
/// with no value in the file comes across empty, ready to be filled in.
fn variables(value: Option<&Value>) -> HashMap<String, String> {
    rows(value)
        .into_iter()
        .filter(|(_, _, enabled)| *enabled)
        .map(|(name, value, _)| (name, value))
        .collect()
}

fn yaml_environments(root: &Value) -> Vec<AppEnvironment> {
    let lists = [
        root.get("config").and_then(|c| c.get("environments")),
        root.get("environments"),
    ];
    let mut environments = Vec::new();
    for list in lists.into_iter().flatten() {
        let Some(list) = list.as_array() else {
            continue;
        };
        for env in list {
            let name = text_of(field(env, "name"));
            if name.is_empty() {
                continue;
            }
            environments.push(environment(name, variables(field(env, "variables"))));
        }
    }
    environments
}

/// A YAML environment file on its own, when `root` is one.
fn yaml_environment_only(root: &Value) -> Option<ImportOutcome> {
    if field(root, "opencollection").is_some()
        || field(root, "items").is_some()
        || field(root, "info").is_some()
        || field(root, "variables").is_none()
    {
        return None;
    }
    let name = text_of(field(root, "name"));
    Some(ImportOutcome {
        environments: vec![environment(
            if name.is_empty() {
                "Imported from Bruno".to_owned()
            } else {
                name
            },
            variables(field(root, "variables")),
        )],
        ..ImportOutcome::default()
    })
}

/// An `OpenCollection` YAML document: a bundled collection, a single request,
/// a folder's defaults, or an environment.
pub fn import_yaml(text: &str) -> Result<ImportOutcome, String> {
    let root = yaml::to_json(text).map_err(|e| format!("not valid YAML: {e}"))?;
    let Some(root) = root.as_object() else {
        return Err("an OpenCollection file is a YAML mapping".to_owned());
    };
    let root = Value::Object(root.clone());
    let mut warnings = Vec::new();

    if let Some(outcome) = yaml_environment_only(&root) {
        return Ok(outcome);
    }

    let info = field(&root, "info").cloned().unwrap_or(Value::Null);
    let single_request = field(&root, "items").is_none()
        && (field(&root, "http").is_some() || field(&root, "graphql").is_some());
    let collection_name = if single_request {
        "Imported from Bruno".to_owned()
    } else {
        let name = text_of(field(&info, "name").or_else(|| field(&root, "name")));
        if name.is_empty() {
            "Imported from Bruno".to_owned()
        } else {
            name
        }
    };
    let collection = Collection::new(collection_name);
    let mut importer = YamlImporter {
        collection_id: collection.id.clone(),
        warnings: Vec::new(),
        folder_variables: HashMap::new(),
    };

    let defaults = field(&root, "request").cloned().unwrap_or(Value::Null);
    let inherited = importer.defaults(&defaults, &root, &Inherited::default());
    let mut collection_variables = variables(field(&defaults, "variables"));

    let (requests, groups) = if single_request {
        let request = importer.request(&root, None, 0, &inherited);
        (request.into_iter().collect(), Vec::new())
    } else {
        match field(&root, "items").and_then(Value::as_array) {
            Some(items) => importer.items(items, None, &inherited),
            None => {
                warnings.push(
                    "this file holds no items; if it is a collection's opencollection.yml, its requests live in the files beside it and none were imported"
                        .to_owned(),
                );
                (Vec::new(), Vec::new())
            }
        }
    };
    warnings.append(&mut importer.warnings);
    if !importer.folder_variables.is_empty() {
        warnings.push(
            "folder variables were merged into the collection's environment, so they apply to every request rather than only their folder"
                .to_owned(),
        );
        for (name, value) in importer.folder_variables {
            collection_variables.entry(name).or_insert(value);
        }
    }
    if let Some(docs) = field(&root, "docs") {
        warn_docs(
            &mut warnings,
            &collection.name.clone(),
            &text_of(Some(docs)),
        );
    }
    if !single_request {
        warn_yaml_info(&mut warnings, &collection.name.clone(), &info);
    }

    let mut environments = yaml_environments(&root);
    if !collection_variables.is_empty() {
        match environments
            .iter_mut()
            .find(|env| env.name == collection.name)
        {
            Some(env) => {
                for (name, value) in collection_variables {
                    env.variables.entry(name).or_insert(value);
                }
            }
            None => environments.push(environment(collection.name.clone(), collection_variables)),
        }
    }

    Ok(ImportOutcome {
        collections: vec![ImportedCollection {
            collection,
            requests,
            groups,
        }],
        environments,
        warnings,
        ..ImportOutcome::default()
    })
}

struct YamlImporter {
    collection_id: String,
    warnings: Vec<String>,
    folder_variables: HashMap<String, String>,
}

/// A YAML `settings` value as rows for [`warn_settings`].
fn yaml_settings_rows(value: Option<&Value>) -> Vec<(String, String)> {
    match value {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(key, value)| (key.clone(), text_of(Some(value))))
            .collect(),
        _ => Vec::new(),
    }
}

/// Warn about the `info` fields Nyawit API can't store: tags and a
/// description.
fn warn_yaml_info(warnings: &mut Vec<String>, name: &str, info: &Value) {
    let tags: Vec<String> = match field(info, "tags") {
        Some(Value::Array(tags)) => tags.iter().map(|tag| text_of(Some(tag))).collect(),
        Some(Value::String(tags)) => tags.split(',').map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    warn_tags(warnings, name, &tags);
    for key in ["description", "summary"] {
        if let Some(text) = field(info, key) {
            warn_docs(warnings, name, &text_of(Some(text)));
        }
    }
}

impl YamlImporter {
    /// The defaults `request` (a collection's or folder's) adds to
    /// `inherited`, with the scripts beside it in `owner`.
    fn defaults(&mut self, request: &Value, owner: &Value, inherited: &Inherited) -> Inherited {
        let mut next = inherited.clone();
        if let Some(auth) = field(request, "auth") {
            let name = text_of(field(owner, "info").and_then(|info| field(info, "name")));
            match yaml_auth(auth, &name, &mut self.warnings) {
                Some(AuthSetting::Set(auth)) => next.auth = Some(auth),
                Some(AuthSetting::Inherit) | None => {}
            }
        }
        let headers: Vec<KeyValue> = rows(field(request, "headers"))
            .iter()
            .map(|(key, value, enabled)| key_value(key, value, *enabled))
            .collect();
        next.headers = merge_headers(&next.headers, headers);
        let owner_name = text_of(field(owner, "info").and_then(|info| field(info, "name")));
        for settings in [field(owner, "settings"), field(request, "settings")] {
            warn_settings(
                &mut self.warnings,
                &owner_name,
                &yaml_settings_rows(settings),
            );
        }
        // Scripts live beside the defaults (`runtime.scripts`) or inside
        // them (`request.scripts`), depending on the writer.
        for source in [owner, request] {
            let (pre, post) = self.scripts(source, "");
            if !pre.is_empty() && !next.pre_scripts.contains(&pre) {
                next.pre_scripts.push(pre);
            }
            if !post.is_empty() && !next.post_scripts.contains(&post) {
                next.post_scripts.push(post);
            }
        }
        next
    }

    fn items(
        &mut self,
        items: &[Value],
        group_id: Option<&str>,
        inherited: &Inherited,
    ) -> (Vec<SavedRequest>, Vec<ImportedGroup>) {
        let mut requests = Vec::new();
        let mut groups = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let info = field(item, "info").cloned().unwrap_or(Value::Null);
            let kind = text_of(field(&info, "type"));
            let sort_order = seq_of(&info, index);
            if kind == "folder" || (kind.is_empty() && field(item, "items").is_some()) {
                groups.push(self.folder(item, &info, group_id, sort_order, inherited));
            } else if kind.is_empty() || kind == "http" || kind == "graphql" {
                if let Some(request) = self.request(item, group_id, sort_order, inherited) {
                    requests.push(request);
                }
            } else {
                let name = text_of(field(&info, "name"));
                self.warnings.push(format!(
                    "\"{name}\" is a {kind} request, which Nyawit API can't import, so it was skipped"
                ));
            }
        }
        (requests, groups)
    }

    fn folder(
        &mut self,
        item: &Value,
        info: &Value,
        parent_id: Option<&str>,
        sort_order: i64,
        inherited: &Inherited,
    ) -> ImportedGroup {
        let id = uuid::Uuid::new_v4().to_string();
        let name = text_of(field(info, "name"));
        let defaults = field(item, "request").cloned().unwrap_or(Value::Null);
        for (key, value) in variables(field(&defaults, "variables")) {
            self.folder_variables.entry(key).or_insert(value);
        }
        let inside = self.defaults(&defaults, item, inherited);
        if let Some(docs) = field(item, "docs") {
            warn_docs(&mut self.warnings, &name, &text_of(Some(docs)));
        }
        warn_yaml_info(&mut self.warnings, &name, info);
        let children = field(item, "items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let (requests, groups) = self.items(&children, Some(&id), &inside);
        ImportedGroup {
            parent_id: parent_id.unwrap_or(&self.collection_id).to_owned(),
            parent_is_collection: parent_id.is_none(),
            name,
            sort_order,
            requests,
            groups,
            id,
        }
    }

    fn request(
        &mut self,
        item: &Value,
        group_id: Option<&str>,
        sort_order: i64,
        inherited: &Inherited,
    ) -> Option<SavedRequest> {
        let info = field(item, "info").cloned().unwrap_or(Value::Null);
        let name = {
            let name = text_of(field(&info, "name"));
            if name.is_empty() {
                "Untitled".to_owned()
            } else {
                name
            }
        };
        let http = field(item, "http")
            .or_else(|| field(item, "graphql"))
            .cloned()
            .unwrap_or(Value::Null);
        if http.is_null() {
            self.warnings.push(format!(
                "\"{name}\" holds no http request, so it was skipped"
            ));
            return None;
        }
        let mut req = SavedRequest::new_in_group(
            self.collection_id.clone(),
            group_id.map(str::to_owned),
            name.clone(),
            sort_order,
        );
        req.method = method_of(
            field(&http, "method").and_then(Value::as_str),
            &name,
            &mut self.warnings,
        );

        let (query, path_params) = yaml_params(field(&http, "params"));
        let url = text_of(field(&http, "url"));
        (req.url, req.params) = url_and_params(&apply_path_params(&url, &path_params), &query);
        let own_headers: Vec<KeyValue> = rows(field(&http, "headers"))
            .iter()
            .map(|(key, value, enabled)| key_value(key, value, *enabled))
            .collect();
        req.headers = merge_headers(&inherited.headers, own_headers);

        let own_auth =
            field(&http, "auth").and_then(|auth| yaml_auth(auth, &name, &mut self.warnings));
        resolve_auth(own_auth, inherited, &name, &mut self.warnings).apply_to(&mut req);

        yaml_body(&http, &name, &mut self.warnings).apply_to(&mut req);

        let (pre, post) = self.scripts(item, &name);
        req.pre_request_script = join_scripts(&inherited.pre_scripts, &pre);
        req.test_script = join_scripts(&inherited.post_scripts, &post);
        if let Some(docs) = field(item, "docs") {
            warn_docs(&mut self.warnings, &name, &text_of(Some(docs)));
        }
        warn_yaml_info(&mut self.warnings, &name, &info);
        warn_settings(
            &mut self.warnings,
            &name,
            &yaml_settings_rows(field(item, "settings").or_else(|| field(&http, "settings"))),
        );
        let examples = field(item, "examples").or_else(|| field(&http, "examples"));
        if examples.is_some_and(|examples| match examples {
            Value::Array(examples) => !examples.is_empty(),
            Value::Object(examples) => !examples.is_empty(),
            _ => true,
        }) {
            self.warnings.push(format!(
                "\"{name}\" has saved response examples, which Nyawit API requests can't store, so they were not imported"
            ));
        }
        Some(req)
    }

    /// The pre-request and post-response/test scripts of an item, with its
    /// assertions kept as comments after the tests.
    #[allow(clippy::too_many_lines)]
    fn scripts(&mut self, item: &Value, name: &str) -> (String, String) {
        let runtime = field(item, "runtime").cloned().unwrap_or(Value::Null);
        let mut pre = Vec::new();
        let mut post = Vec::new();
        let lists = [field(&runtime, "scripts"), field(item, "scripts")];
        for list in lists.into_iter().flatten() {
            match list {
                Value::Array(scripts) => {
                    for script in scripts {
                        if script.get("disabled").and_then(Value::as_bool) == Some(true)
                            || script.get("enabled").and_then(Value::as_bool) == Some(false)
                        {
                            continue;
                        }
                        let kind = text_of(field(script, "type"));
                        let code = text_of(field(script, "code").or_else(|| field(script, "data")));
                        match kind.as_str() {
                            "before-request" | "pre-request" => pre.push(code),
                            "after-response" | "post-response" | "tests" | "test" => {
                                post.push(code);
                            }
                            _ => {}
                        }
                    }
                }
                Value::Object(map) => {
                    for (kind, code) in map {
                        match kind.as_str() {
                            "before-request" | "pre-request" => pre.push(text_of(Some(code))),
                            "after-response" | "post-response" | "tests" | "test" => {
                                post.push(text_of(Some(code)));
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        // Runtime variables and set-variable actions are Bruno's declarative
        // `vars:pre-request`/`vars:post-response`; keep them as the script
        // that sets them, in their phase.
        let mut var_scripts: Vec<(bool, String)> = Vec::new();
        match field(&runtime, "variables") {
            Some(Value::Array(vars)) => {
                var_scripts.extend(vars.iter().filter_map(|var| yaml_var_script(var, None)));
            }
            Some(Value::Object(phases)) => {
                for (phase, vars) in phases {
                    if let Some(vars) = vars.as_array() {
                        var_scripts.extend(
                            vars.iter()
                                .filter_map(|var| yaml_var_script(var, Some(phase))),
                        );
                    }
                }
            }
            _ => {}
        }
        if let Some(actions) = field(&runtime, "actions").and_then(Value::as_array) {
            let mut unknown: Vec<String> = Vec::new();
            for action in actions {
                if action.get("disabled").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                let kind = text_of(field(action, "type"));
                if matches!(kind.as_str(), "set-variable" | "setVariable" | "set-var") {
                    if let Some(script) = yaml_action_script(action) {
                        var_scripts.push(script);
                    }
                } else if !kind.is_empty() && !unknown.contains(&kind) {
                    unknown.push(kind);
                }
            }
            if !unknown.is_empty() {
                self.warnings.push(format!(
                    "\"{}\" has Bruno runtime actions Nyawit API can't run ({}), so they were not imported",
                    if name.is_empty() { "a request" } else { name },
                    unknown.join(", ")
                ));
            }
        }
        let mut pre_vars = Vec::new();
        for (post_phase, script) in var_scripts {
            if post_phase {
                post.push(script);
            } else {
                pre_vars.push(script);
            }
        }
        pre_vars.extend(pre);
        pre = pre_vars;
        if let Some(assertions) = field(&runtime, "assertions").and_then(Value::as_array) {
            let rows: Vec<String> = assertions
                .iter()
                .filter(|a| a.get("disabled").and_then(Value::as_bool) != Some(true))
                .map(|a| {
                    format!(
                        "// Bruno assertion: {} {} {}",
                        text_of(field(a, "expression")),
                        text_of(field(a, "operator")),
                        text_of(field(a, "value"))
                    )
                })
                .collect();
            if !rows.is_empty() {
                if !name.is_empty() {
                    self.warnings.push(format!(
                        "\"{name}\" has Bruno assertions, which were kept as comments in its test script"
                    ));
                }
                post.push(rows.join("\n"));
            }
        }
        (join_scripts(&pre, ""), join_scripts(&post, ""))
    }
}

/// Whether a runtime phase runs after the response.
fn post_phase(phase: &str) -> bool {
    let phase = phase.to_ascii_lowercase();
    phase.contains("after") || phase.contains("post") || phase.contains("test")
}

/// The script setting one variable, as (runs after the response, code).
fn set_var_script(name: &str, value: &str, scope: &str, phase: &str) -> (bool, String) {
    let setter = match scope.to_ascii_lowercase().as_str() {
        "environment" | "env" => "bru.setEnvVar",
        "collection" => "bru.setCollectionVar",
        "folder" => "bru.setFolderVar",
        _ => "bru.setVar",
    };
    (
        post_phase(phase),
        format!("{setter}({}, {value});", json!(name)),
    )
}

/// A runtime variable's value as a script expression: an `expression`, a
/// `$res`/`$req` reference, or a literal.
fn var_value_script(var: &Value) -> String {
    if let Some(expression) = field(var, "expression") {
        let expression = text_of(Some(expression));
        if let Some(rest) = expression.strip_prefix("$res") {
            return format!("res{rest}");
        }
        if let Some(rest) = expression.strip_prefix("$req") {
            return format!("req{rest}");
        }
        return expression;
    }
    match field(var, "value") {
        Some(Value::String(text)) => {
            if let Some(rest) = text.strip_prefix("$res") {
                format!("res{rest}")
            } else if let Some(rest) = text.strip_prefix("$req") {
                format!("req{rest}")
            } else {
                json!(text).to_string()
            }
        }
        Some(value) => value.to_string(),
        None => json!("").to_string(),
    }
}

/// One `runtime.variables` row as the script that sets it.
fn yaml_var_script(var: &Value, phase: Option<&str>) -> Option<(bool, String)> {
    if var.get("disabled").and_then(Value::as_bool) == Some(true)
        || var.get("enabled").and_then(Value::as_bool) == Some(false)
    {
        return None;
    }
    let name = text_of(field(var, "name").or_else(|| field(var, "key")));
    if name.is_empty() {
        return None;
    }
    let phase = phase.map_or_else(
        || {
            text_of(
                field(var, "phase")
                    .or_else(|| field(var, "type"))
                    .or_else(|| field(var, "when")),
            )
        },
        str::to_owned,
    );
    Some(set_var_script(
        &name,
        &var_value_script(var),
        &text_of(field(var, "scope")),
        &phase,
    ))
}

/// One `runtime.actions` set-variable action as the script that sets it.
fn yaml_action_script(action: &Value) -> Option<(bool, String)> {
    let variable = field(action, "variable").cloned().unwrap_or(Value::Null);
    let (name, scope) = match &variable {
        Value::String(name) => (name.clone(), text_of(field(action, "scope"))),
        _ => (
            text_of(field(&variable, "name").or_else(|| field(&variable, "key"))),
            text_of(field(&variable, "scope").or_else(|| field(action, "scope"))),
        ),
    };
    if name.is_empty() {
        return None;
    }
    let selector = field(action, "selector").cloned().unwrap_or(Value::Null);
    let source = if field(&selector, "expression").is_some() {
        selector
    } else {
        action.clone()
    };
    Some(set_var_script(
        &name,
        &var_value_script(&source),
        &scope,
        &text_of(field(action, "phase").or_else(|| field(action, "when"))),
    ))
}

fn seq_of(info: &Value, index: usize) -> i64 {
    info.get("seq")
        .and_then(Value::as_i64)
        .map_or(i64::try_from(index).unwrap_or(i64::MAX), |seq| {
            (seq - 1).max(0)
        })
}

/// Query rows and path params from an `http.params` list (each row typed
/// `query` or `path`) or a `{query: […], path: […]}` map.
fn yaml_params(value: Option<&Value>) -> (Vec<KeyValue>, Vec<(String, String, bool)>) {
    let mut query = Vec::new();
    let mut path = Vec::new();
    match value {
        Some(Value::Array(params)) => {
            for param in params {
                let name = text_of(field(param, "name").or_else(|| field(param, "key")));
                if name.is_empty() {
                    continue;
                }
                let value = text_of(field(param, "value"));
                let enabled = param.get("disabled").and_then(Value::as_bool) != Some(true);
                if text_of(field(param, "type")) == "path" {
                    path.push((name, value, enabled));
                } else {
                    query.push(key_value(&name, &value, enabled));
                }
            }
        }
        Some(Value::Object(map)) => {
            for (name, value, enabled) in rows(map.get("query")) {
                query.push(key_value(&name, &value, enabled));
            }
            path = rows(map.get("path"));
        }
        _ => {}
    }
    (query, path)
}

/// The auth an `OpenCollection` `auth` value sets, as a string (`inherit`) or
/// an object tagged by `type`.
fn yaml_auth(value: &Value, name: &str, warnings: &mut Vec<String>) -> Option<AuthSetting> {
    if let Some(kind) = value.as_str() {
        return Some(match kind {
            "inherit" => AuthSetting::Inherit,
            _ => AuthSetting::Set(Auth::None),
        });
    }
    let kind = text_of(field(value, "type"));
    // Credentials sit flat under `auth` or nested under the scheme's own
    // name (`auth: {type: basic, basic: {username: …}}`), by writer.
    let nested = field(value, &kind).cloned().unwrap_or(Value::Null);
    let field_text = |key: &str| {
        let nested_value = text_of(field(&nested, key));
        if nested_value.is_empty() {
            text_of(field(value, key))
        } else {
            nested_value
        }
    };
    let first_text = |keys: &[&str]| {
        keys.iter()
            .map(|key| field_text(key))
            .find(|value| !value.is_empty())
            .unwrap_or_default()
    };
    Some(match kind.as_str() {
        "inherit" => AuthSetting::Inherit,
        "none" | "" => AuthSetting::Set(Auth::None),
        "bearer" => AuthSetting::Set(Auth::Bearer {
            token: field_text("token"),
        }),
        "basic" => AuthSetting::Set(Auth::Basic {
            user: field_text("username"),
            pass: field_text("password"),
        }),
        "apikey" => AuthSetting::Set(Auth::ApiKey {
            name: first_text(&["key", "name"]),
            value: field_text("value"),
            location: api_key_location(&field_text("placement")),
        }),
        "cookie" => AuthSetting::Set(Auth::Cookie {
            cookies: first_text(&["cookie", "cookies", "value"]),
        }),
        "oauth2" => {
            let token = first_text(&["accessToken", "access_token", "token"]);
            if token.is_empty() {
                warn_unsupported_auth(warnings, name, "oauth2");
                AuthSetting::Set(Auth::None)
            } else {
                let prefix_keys = [
                    "tokenHeaderPrefix",
                    "token_header_prefix",
                    "tokenPrefix",
                    "token_prefix",
                ];
                let prefix = if prefix_keys
                    .iter()
                    .any(|key| field(&nested, key).is_some() || field(value, key).is_some())
                {
                    first_text(&prefix_keys)
                } else {
                    "Bearer".to_owned()
                };
                oauth2_token_auth(
                    name,
                    token,
                    &first_text(&["tokenPlacement", "token_placement"]),
                    &prefix,
                    &first_text(&["tokenQueryParam", "token_query_param"]),
                    warnings,
                )
            }
        }
        other => {
            warn_unsupported_auth(warnings, name, other);
            AuthSetting::Set(Auth::None)
        }
    })
}

/// The body an `OpenCollection` `http` object sends.
fn yaml_body(http: &Value, name: &str, warnings: &mut Vec<String>) -> Body {
    let Some(body) = field(http, "body") else {
        if let Some(query) = field(http, "query") {
            return Body {
                graphql_variables: graphql_variables(field(http, "variables")),
                ..Body::new(BodyType::GraphQL, text_of(Some(query)))
            };
        }
        return Body::default();
    };
    let body = match body {
        Value::Array(variants) => {
            if variants.len() > 1 {
                warnings.push(format!(
                    "\"{name}\" has {} body variants; only the first was imported",
                    variants.len()
                ));
            }
            match variants.first() {
                Some(body) => body.clone(),
                None => return Body::default(),
            }
        }
        other => other.clone(),
    };
    let kind = text_of(field(&body, "type"));
    let data = field(&body, "data").cloned().unwrap_or(Value::Null);
    match kind.as_str() {
        "none" | "" => Body::default(),
        "json" => Body::new(BodyType::Json, body_text(&data)),
        "text" => Body::new(BodyType::Text, body_text(&data)),
        "xml" | "sparql" => Body {
            content_type: Some(if kind == "xml" {
                "application/xml"
            } else {
                "application/sparql-query"
            }),
            ..Body::new(BodyType::Text, body_text(&data))
        },
        "graphql" => {
            let (query, variables) = match &data {
                Value::Object(_) => (
                    text_of(field(&data, "query")),
                    field(&data, "variables").cloned(),
                ),
                _ => (
                    body_text(&data),
                    field(&body, "variables")
                        .or_else(|| field(http, "variables"))
                        .cloned(),
                ),
            };
            Body {
                graphql_variables: graphql_variables(variables.as_ref()),
                ..Body::new(BodyType::GraphQL, query)
            }
        }
        "form-urlencoded" | "multipart-form" => {
            form_body(&kind, yaml_form_fields(&data), name, warnings)
        }
        other => {
            warnings.push(format!(
                "\"{name}\" has a {other} body, which Nyawit API can't send, so it was imported without a body"
            ));
            Body::default()
        }
    }
}

fn body_text(data: &Value) -> String {
    match data {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Object(_) | Value::Array(_) => {
            serde_json::to_string_pretty(data).expect("a JSON value always serializes")
        }
        other => other.to_string(),
    }
}

fn graphql_variables(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(object @ Value::Object(_)) => {
            serde_json::to_string_pretty(object).expect("a JSON value always serializes")
        }
        _ => String::new(),
    }
}

fn yaml_form_fields(data: &Value) -> Vec<FormField> {
    let Some(entries) = data.as_array() else {
        return rows(Some(data))
            .iter()
            .map(|(key, value, enabled)| form_field(key, value, *enabled, None, None))
            .collect();
    };
    entries
        .iter()
        .filter_map(|row| {
            let name = text_of(field(row, "name").or_else(|| field(row, "key")));
            if name.is_empty() {
                return None;
            }
            let enabled = row.get("disabled").and_then(Value::as_bool) != Some(true);
            let mime = field(row, "contentType")
                .map(|mime| text_of(Some(mime)))
                .filter(|mime| !mime.is_empty());
            let value = field(row, "value").cloned().unwrap_or(Value::Null);
            if text_of(field(row, "type")) == "file" {
                let path = match &value {
                    Value::Array(paths) => paths.first().map(|p| text_of(Some(p))),
                    _ => Some(text_of(Some(&value))),
                }
                .filter(|path| !path.is_empty());
                Some(form_field(&name, "", enabled, path, mime))
            } else {
                Some(form_field(
                    &name,
                    &text_of(Some(&value)),
                    enabled,
                    None,
                    mime,
                ))
            }
        })
        .collect()
}

// ── Export ────────────────────────────────────────────────────────────────────

/// A file name for `name`: lower-case words joined by `-`, never empty and
/// never a name Windows reserves for a device.
pub(super) fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    let out: String = out.chars().take(64).collect();
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "request".to_owned()
    } else if matches!(
        out,
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    ) {
        format!("{out}-file")
    } else {
        out.to_owned()
    }
}

/// `path`, or the same with `-2`, `-3`, … before its extension, whichever
/// `used` doesn't hold yet.
fn unique_path(path: String, used: &mut HashSet<String>) -> String {
    if used.insert(path.clone()) {
        return path;
    }
    let (stem, extension) = match path.rsplit_once('.') {
        Some((stem, extension)) => (stem.to_owned(), format!(".{extension}")),
        None => (path.clone(), String::new()),
    };
    for n in 2.. {
        let candidate = format!("{stem}-{n}{extension}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!("the counter always finds a free path")
}

/// One parent's children in `sort_order`, folders and requests interleaved
/// as Bruno's `seq` interleaves them (a folder wins a tie, which is how a
/// collection built in the app numbers its two kinds), each with the `seq`
/// Bruno orders it by.
pub(super) fn ordered<'a>(
    groups: &'a [ImportedGroup],
    requests: &'a [SavedRequest],
) -> Vec<(i64, Option<&'a ImportedGroup>, Option<&'a SavedRequest>)> {
    let mut children: Vec<(i64, bool, Option<&ImportedGroup>, Option<&SavedRequest>)> = groups
        .iter()
        .map(|group| (group.sort_order, true, Some(group), None))
        .chain(
            requests
                .iter()
                .map(|request| (request.sort_order, false, None, Some(request))),
        )
        .collect();
    children.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    children
        .into_iter()
        .enumerate()
        .map(|(index, (_, _, group, request))| {
            (i64::try_from(index).unwrap_or(i64::MAX) + 1, group, request)
        })
        .collect()
}

/// An environment's variables as an export writes them: (name, value,
/// secret). Without secrets, a credential-named literal value goes out as a
/// secret name with no value, the way Bruno keeps secrets out of the file.
fn exported_variables(
    env: &AppEnvironment,
    options: ExportOptions,
) -> Vec<(String, Option<String>, bool)> {
    let mut variables: Vec<(&String, &String)> = env.variables.iter().collect();
    variables.sort();
    variables
        .into_iter()
        .map(|(name, value)| {
            if !options.include_secrets && is_credential_name(name) && is_secret_value(value) {
                (name.clone(), None, true)
            } else {
                (name.clone(), Some(value.clone()), false)
            }
        })
        .collect()
}

/// The collection as a Bruno `.bru` tree: (path, content) pairs to write
/// under the collection's folder, `bruno.json` first.
pub fn export_bru(
    collection: &ImportedCollection,
    options: ExportOptions,
) -> Vec<(String, String)> {
    export_bru_with_environments(collection, &[], options)
}

/// [`export_bru`], with `environments` written under `environments/`.
pub fn export_bru_with_environments(
    collection: &ImportedCollection,
    environments: &[AppEnvironment],
    options: ExportOptions,
) -> Vec<(String, String)> {
    let collection = options.apply(collection);
    let mut files = Vec::new();
    let mut used = HashSet::new();
    let manifest = json!({
        "version": "1",
        "name": collection.collection.name,
        "type": "collection",
        "ignore": ["node_modules", ".git"],
    });
    files.push((
        unique_path("bruno.json".to_owned(), &mut used),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&manifest).expect("a JSON value always serializes")
        ),
    ));
    for env in environments {
        let path = unique_path(format!("environments/{}.bru", slug(&env.name)), &mut used);
        files.push((path, bru_environment(env, options)));
    }
    bru_files(
        &collection.groups,
        &collection.requests,
        "",
        &mut files,
        &mut used,
    );
    files
}

fn bru_files(
    groups: &[ImportedGroup],
    requests: &[SavedRequest],
    prefix: &str,
    files: &mut Vec<(String, String)>,
    used: &mut HashSet<String>,
) {
    for (seq, group, request) in ordered(groups, requests) {
        if let Some(group) = group {
            let folder = format!("{prefix}{}/", slug(&group.name));
            let path = unique_path(format!("{folder}folder.bru"), used);
            files.push((path, bru_folder(group, seq)));
            bru_files(&group.groups, &group.requests, &folder, files, used);
        } else if let Some(request) = request {
            let path = unique_path(format!("{prefix}{}.bru", slug(&request.name)), used);
            files.push((path, bru_request(request, seq)));
        }
    }
}

fn bru_folder(group: &ImportedGroup, seq: i64) -> String {
    format!(
        "meta {{\n  name: {}\n  seq: {seq}\n}}\n",
        single_line(&group.name)
    )
}

fn bru_environment(env: &AppEnvironment, options: ExportOptions) -> String {
    let variables = exported_variables(env, options);
    let mut out = String::new();
    let plain: Vec<_> = variables.iter().filter(|(_, _, secret)| !secret).collect();
    if !plain.is_empty() {
        out.push_str("vars {\n");
        for (name, value, _) in plain {
            let _ = writeln!(
                out,
                "  {}: {}",
                single_line(name),
                single_line(value.as_deref().unwrap_or_default())
            );
        }
        out.push_str("}\n");
    }
    let secret: Vec<_> = variables.iter().filter(|(_, _, secret)| *secret).collect();
    if !secret.is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("vars:secret [\n");
        for (name, _, _) in secret {
            let _ = writeln!(out, "  {}", single_line(name));
        }
        out.push_str("]\n");
    }
    if out.is_empty() {
        out.push_str("vars {\n}\n");
    }
    out
}

/// `text` on one line, for a `key: value` row.
fn single_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn bru_rows(out: &mut String, block: &str, rows: &[KeyValue]) {
    if rows.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n{block} {{");
    for row in rows {
        let _ = writeln!(
            out,
            "  {}{}: {}",
            if row.enabled { "" } else { "~" },
            single_line(&row.key),
            single_line(&row.value)
        );
    }
    out.push_str("}\n");
}

fn bru_block(out: &mut String, block: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n{block} {{");
    for line in text.lines() {
        if line.is_empty() {
            out.push('\n');
        } else {
            let _ = writeln!(out, "  {line}");
        }
    }
    out.push_str("}\n");
}

/// The auth mode a request exports as, and its `auth:<mode>` rows. Cookie
/// auth travels as a header and JWT signing has no Bruno mode, so both
/// export as no auth here.
fn bru_auth_mode(req: &SavedRequest) -> (&'static str, Vec<(&'static str, String)>) {
    match req.auth_type {
        AuthType::Bearer => ("bearer", vec![("token", req.bearer_token.clone())]),
        // An OAuth2 access token is a bearer token on the wire; the flow
        // that produced it has no Bruno equivalent here.
        AuthType::OAuth2 => ("bearer", vec![("token", req.oauth_access_token.clone())]),
        AuthType::Basic => (
            "basic",
            vec![
                ("username", req.basic_user.clone()),
                ("password", req.basic_pass.clone()),
            ],
        ),
        AuthType::ApiKey => (
            "apikey",
            vec![
                ("key", req.api_key_name.clone()),
                ("value", req.api_key_value.clone()),
                (
                    "placement",
                    match req.api_key_location {
                        ApiKeyLocation::Header => "header".to_owned(),
                        ApiKeyLocation::Query => "queryparams".to_owned(),
                    },
                ),
            ],
        ),
        AuthType::None | AuthType::Cookie | AuthType::JwtUser => ("none", Vec::new()),
    }
}

fn bru_body_mode(req: &SavedRequest) -> &'static str {
    match req.body_type {
        BodyType::None => "none",
        BodyType::Json => "json",
        // A text body whose Content-Type says XML or SPARQL exports as that
        // Bruno body kind, which is how it most likely arrived.
        BodyType::Text => {
            let content_type = req
                .headers
                .iter()
                .find(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"))
                .map(|h| h.value.trim().to_ascii_lowercase());
            match content_type.as_deref() {
                Some("application/xml" | "text/xml") => "xml",
                Some("application/sparql-query") => "sparql",
                _ => "text",
            }
        }
        BodyType::GraphQL => "graphql",
        BodyType::FormData => {
            if req
                .form_data_fields
                .iter()
                .any(|f| f.field_type == FormFieldType::File)
            {
                "multipart-form"
            } else {
                "form-urlencoded"
            }
        }
    }
}

/// The URL as a `.bru` file writes it, and the query rows beside it: the
/// rows hold the query, so the URL doesn't repeat it.
fn export_url(req: &SavedRequest) -> (String, Vec<KeyValue>) {
    let (url, params) = reconcile_url_params(&req.url, &req.params);
    if params.is_empty() {
        return (url, params);
    }
    let (before_fragment, fragment) = match url.split_once('#') {
        Some((before, fragment)) => (before, format!("#{fragment}")),
        None => (url.as_str(), String::new()),
    };
    let base = before_fragment.split('?').next().unwrap_or_default();
    (format!("{base}{fragment}"), params)
}

fn export_headers(req: &SavedRequest) -> Vec<KeyValue> {
    let mut headers = req.headers.clone();
    if req.auth_type == AuthType::Cookie
        && !req.cookie_string.is_empty()
        && !headers
            .iter()
            .any(|h| h.enabled && h.key.eq_ignore_ascii_case("cookie"))
    {
        headers.push(key_value("Cookie", &req.cookie_string, true));
    }
    headers
}

fn bru_request(req: &SavedRequest, seq: i64) -> String {
    let (url, params) = export_url(req);
    let (auth_mode, auth_rows) = bru_auth_mode(req);
    let body_mode = bru_body_mode(req);
    let mut out = format!(
        "meta {{\n  name: {}\n  type: http\n  seq: {seq}\n}}\n\n{} {{\n  url: {}\n  body: {body_mode}\n  auth: {auth_mode}\n}}\n",
        single_line(&req.name),
        req.method.as_str().to_ascii_lowercase(),
        single_line(&url),
    );
    bru_rows(&mut out, "params:query", &params);
    bru_rows(&mut out, "headers", &export_headers(req));
    if !auth_rows.is_empty() {
        let _ = writeln!(out, "\nauth:{auth_mode} {{");
        for (key, value) in auth_rows {
            let _ = writeln!(out, "  {key}: {}", single_line(&value));
        }
        out.push_str("}\n");
    }
    match req.body_type {
        BodyType::Json => bru_block(&mut out, "body:json", &req.body),
        BodyType::Text => bru_block(&mut out, &format!("body:{body_mode}"), &req.body),
        BodyType::GraphQL => {
            bru_block(&mut out, "body:graphql", &req.body);
            bru_block(&mut out, "body:graphql:vars", &req.graphql_variables);
        }
        BodyType::FormData => {
            let rows: Vec<KeyValue> = req
                .form_data_fields
                .iter()
                .map(|field| {
                    let value = if field.field_type == FormFieldType::File {
                        let mut value =
                            format!("@file({})", field.file_name.as_deref().unwrap_or_default());
                        if let Some(mime) = &field.mime_type {
                            let _ = write!(value, " @contentType({mime})");
                        }
                        value
                    } else if let Some(mime) = &field.mime_type {
                        format!("{} @contentType({mime})", field.value)
                    } else {
                        field.value.clone()
                    };
                    key_value(&field.key, &value, field.enabled)
                })
                .collect();
            bru_rows(&mut out, &format!("body:{body_mode}"), &rows);
        }
        BodyType::None => {}
    }
    bru_block(&mut out, "script:pre-request", &req.pre_request_script);
    bru_block(&mut out, "tests", &req.test_script);
    out
}

/// The collection as one bundled `OpenCollection` YAML document.
pub fn export_yaml(collection: &ImportedCollection, options: ExportOptions) -> String {
    export_yaml_with_environments(collection, &[], options)
}

/// [`export_yaml`], with `environments` under `config.environments`.
pub fn export_yaml_with_environments(
    collection: &ImportedCollection,
    environments: &[AppEnvironment],
    options: ExportOptions,
) -> String {
    let collection = options.apply(collection);
    let mut root = json!({
        "opencollection": "1.0.0",
        "info": { "name": collection.collection.name },
        "items": yaml_items(&collection.groups, &collection.requests),
    });
    if !environments.is_empty() {
        root["config"] = json!({
            "environments": environments.iter().map(|env| {
                json!({
                    "name": env.name,
                    "variables": exported_variables(env, options).into_iter().map(|(name, value, secret)| {
                        if secret {
                            json!({ "name": name, "secret": true })
                        } else {
                            json!({ "name": name, "value": value.unwrap_or_default() })
                        }
                    }).collect::<Vec<_>>(),
                })
            }).collect::<Vec<_>>(),
        });
    }
    serde_yaml::to_string(&root).expect("plain data always serializes")
}

fn yaml_items(groups: &[ImportedGroup], requests: &[SavedRequest]) -> Vec<Value> {
    ordered(groups, requests)
        .into_iter()
        .map(|(seq, group, request)| match (group, request) {
            (Some(group), _) => json!({
                "info": { "name": group.name, "type": "folder", "seq": seq },
                "items": yaml_items(&group.groups, &group.requests),
            }),
            (_, Some(request)) => yaml_request(request, seq),
            (None, None) => unreachable!("ordered yields a group or a request"),
        })
        .collect()
}

fn yaml_rows(rows: &[KeyValue]) -> Vec<Value> {
    rows.iter()
        .map(|row| {
            let mut value = json!({ "name": row.key, "value": row.value });
            if !row.enabled {
                value["disabled"] = json!(true);
            }
            value
        })
        .collect()
}

fn yaml_auth_value(req: &SavedRequest) -> Value {
    match req.auth_type {
        AuthType::Bearer => json!({ "type": "bearer", "token": req.bearer_token }),
        AuthType::Basic => json!({
            "type": "basic",
            "username": req.basic_user,
            "password": req.basic_pass,
        }),
        AuthType::ApiKey => json!({
            "type": "apikey",
            "key": req.api_key_name,
            "value": req.api_key_value,
            "placement": match req.api_key_location {
                ApiKeyLocation::Header => "header",
                ApiKeyLocation::Query => "queryparams",
            },
        }),
        AuthType::OAuth2 => json!({ "type": "bearer", "token": req.oauth_access_token }),
        AuthType::None | AuthType::Cookie | AuthType::JwtUser => json!({ "type": "none" }),
    }
}

fn yaml_body_value(req: &SavedRequest) -> Value {
    match req.body_type {
        BodyType::None => json!({ "type": "none" }),
        BodyType::Json => json!({ "type": "json", "data": req.body }),
        BodyType::Text => json!({ "type": bru_body_mode(req), "data": req.body }),
        BodyType::GraphQL => {
            let variables: Value = serde_json::from_str(&req.graphql_variables)
                .unwrap_or_else(|_| json!(req.graphql_variables));
            json!({ "type": "graphql", "data": req.body, "variables": variables })
        }
        BodyType::FormData => json!({
            "type": bru_body_mode(req),
            "data": req.form_data_fields.iter().map(|field| {
                let mut row = if field.field_type == FormFieldType::File {
                    json!({
                        "name": field.key,
                        "value": field.file_name.clone().unwrap_or_default(),
                        "type": "file",
                    })
                } else {
                    json!({ "name": field.key, "value": field.value, "type": "text" })
                };
                if !field.enabled {
                    row["disabled"] = json!(true);
                }
                if let Some(mime) = &field.mime_type {
                    row["contentType"] = json!(mime);
                }
                row
            }).collect::<Vec<_>>(),
        }),
    }
}

pub(super) fn yaml_request(req: &SavedRequest, seq: i64) -> Value {
    let (url, params) = export_url(req);
    let mut http = json!({
        "method": req.method.as_str(),
        "url": url,
        "headers": yaml_rows(&export_headers(req)),
        "body": yaml_body_value(req),
        "auth": yaml_auth_value(req),
    });
    if !params.is_empty() {
        http["params"] = Value::Array(
            params
                .iter()
                .map(|param| {
                    let mut row = json!({
                        "name": param.key,
                        "value": param.value,
                        "type": "query",
                    });
                    if !param.enabled {
                        row["disabled"] = json!(true);
                    }
                    row
                })
                .collect(),
        );
    }
    let mut item = json!({
        "info": { "name": req.name, "type": "http", "seq": seq },
        "http": http,
    });
    let mut scripts = Vec::new();
    if !req.pre_request_script.is_empty() {
        scripts.push(json!({ "type": "before-request", "code": req.pre_request_script }));
    }
    if !req.test_script.is_empty() {
        scripts.push(json!({ "type": "tests", "code": req.test_script }));
    }
    if !scripts.is_empty() {
        item["runtime"] = json!({ "scripts": scripts });
    }
    item
}

#[cfg(test)]
mod tests {
    use super::*;

    const WITH_SECRETS: ExportOptions = ExportOptions {
        include_secrets: true,
    };

    fn fixture(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn request<'a>(ic: &'a ImportedCollection, name: &str) -> &'a SavedRequest {
        ic.all_requests()
            .into_iter()
            .find(|r| r.name == name)
            .unwrap_or_else(|| panic!("no request {name}"))
    }

    fn rows(rows: &[KeyValue]) -> Vec<(&str, &str, bool)> {
        rows.iter()
            .map(|r| (r.key.as_str(), r.value.as_str(), r.enabled))
            .collect()
    }

    #[test]
    fn a_bru_request_imports_with_its_scripts_and_a_docs_warning() {
        let outcome = import_bru(&fixture("bruno-create-user.bru")).expect("imports");
        let ic = &outcome.collections[0];
        let req = request(ic, "Create User");
        assert_eq!(req.method, HttpMethod::Post);
        assert_eq!(req.sort_order, 1);
        assert_eq!(req.url, "{{baseUrl}}/users/42?notify=true");
        assert_eq!(
            rows(&req.params),
            [("notify", "true", true), ("dryRun", "true", false)]
        );
        assert_eq!(
            rows(&req.headers),
            [
                ("Content-Type", "application/json", true),
                ("X-Trace", "{{traceId}}", true),
                ("X-Debug", "1", false),
            ]
        );
        assert_eq!(req.auth_type, AuthType::Bearer);
        assert_eq!(req.bearer_token, "{{token}}");
        assert_eq!(req.body_type, BodyType::Json);
        assert!(req.body.contains("\"name\": \"Ada\""), "{}", req.body);
        assert!(req.pre_request_script.contains("bru.setVar(\"traceId\""));
        assert!(req.test_script.contains("bru.setVar(\"userId\""));
        assert!(req.test_script.contains("creates the user"));
        assert!(
            req.test_script
                .contains("// Bruno assertion: res.status: eq 201")
        );
        assert!(
            outcome.warnings.iter().any(|w| w.contains("documentation")),
            "{:?}",
            outcome.warnings
        );
    }

    #[test]
    fn a_bru_environment_imports_its_vars_and_secret_names() {
        let outcome = import_bru(&fixture("bruno-environment.bru")).expect("imports");
        assert!(outcome.collections.is_empty());
        let env = &outcome.environments[0];
        assert_eq!(env.variables["baseUrl"], "https://api.example.com");
        assert_eq!(env.variables["version"], "v2");
        assert_eq!(env.variables["token"], "");
        assert_eq!(env.variables["apiKey"], "");
        assert!(!env.variables.contains_key("region"));
    }

    #[test]
    fn bru_auth_and_body_variants_map_to_the_domain() {
        let text = "\
meta {
  name: Upload
  type: http
  seq: 1
}

post {
  url: https://x.io/upload
  body: multipart-form
  auth: apikey
}

auth:apikey {
  key: api_key
  value: {{apiKey}}
  placement: queryparams
}

body:multipart-form {
  title: Report
  avatar: @file(./avatar.png) @contentType(image/png)
  ~note: draft
}
";
        let outcome = import_bru(text).expect("imports");
        let req = request(&outcome.collections[0], "Upload");
        assert_eq!(req.auth_type, AuthType::ApiKey);
        assert_eq!(req.api_key_location, ApiKeyLocation::Query);
        assert_eq!(req.body_type, BodyType::FormData);
        assert_eq!(req.form_data_fields[0].value, "Report");
        let file = &req.form_data_fields[1];
        assert_eq!(file.field_type, FormFieldType::File);
        assert_eq!(file.file_name.as_deref(), Some("./avatar.png"));
        assert_eq!(file.mime_type.as_deref(), Some("image/png"));
        assert!(!req.form_data_fields[2].enabled);

        let xml = text
            .replace("body: multipart-form", "body: xml")
            .replace("auth: apikey", "auth: oauth2");
        let xml = format!(
            "{}\nbody:xml {{\n  <note>hi</note>\n}}\n",
            xml.split("body:multipart-form").next().unwrap()
        );
        let outcome = import_bru(&xml).expect("imports");
        let req = request(&outcome.collections[0], "Upload");
        assert_eq!(req.body_type, BodyType::Text);
        assert_eq!(req.body, "<note>hi</note>");
        assert_eq!(req.auth_type, AuthType::None);
        assert!(
            outcome.warnings.iter().any(|w| w.contains("OAuth 2.0")),
            "{:?}",
            outcome.warnings
        );
    }

    #[test]
    fn inherited_auth_without_a_parent_warns() {
        let text = "meta {\n  name: Me\n  type: http\n  seq: 1\n}\n\nget {\n  url: https://x.io/me\n  body: none\n  auth: inherit\n}\n";
        let outcome = import_bru(text).expect("imports");
        assert_eq!(
            request(&outcome.collections[0], "Me").auth_type,
            AuthType::None
        );
        assert!(
            outcome.warnings.iter().any(|w| w.contains("inherits")),
            "{:?}",
            outcome.warnings
        );
    }

    #[test]
    fn an_opencollection_bundle_imports_its_tree_and_environments() {
        let outcome = import_yaml(&fixture("bruno-opencollection.yml")).expect("imports");
        let ic = &outcome.collections[0];
        assert_eq!(ic.collection.name, "Storefront API");
        assert_eq!(ic.groups[0].name, "Users");
        assert_eq!(ic.groups[0].groups[0].name, "Admin");

        let list = request(ic, "List Users");
        assert_eq!(list.group_id.as_deref(), Some(ic.groups[0].id.as_str()));
        assert_eq!(list.auth_type, AuthType::Bearer);
        assert_eq!(list.bearer_token, "{{token}}");
        assert_eq!(rows(&list.headers), [("Accept", "application/json", true)]);
        assert_eq!(
            rows(&list.params),
            [("page", "1", true), ("verbose", "true", false)]
        );
        assert!(list.test_script.contains("lists users"));

        let delete = request(ic, "Delete User");
        assert_eq!(delete.url, "{{baseUrl}}/users/7");
        assert_eq!(delete.auth_type, AuthType::Basic);
        assert_eq!(delete.basic_user, "admin");

        let search = request(ic, "Search");
        assert_eq!(search.body_type, BodyType::GraphQL);
        assert!(search.body.contains("query Search"));
        assert!(search.graphql_variables.contains("\"term\": \"boots\""));

        let login = request(ic, "Login");
        assert_eq!(login.auth_type, AuthType::None);
        assert_eq!(login.body_type, BodyType::FormData);
        assert_eq!(login.form_data_fields[0].value, "ada@example.com");

        let dev = outcome
            .environments
            .iter()
            .find(|env| env.name == "dev")
            .expect("dev environment");
        assert_eq!(dev.variables["baseUrl"], "https://dev.example.com");
        assert_eq!(dev.variables["token"], "");
        let collection_env = outcome
            .environments
            .iter()
            .find(|env| env.name == "Storefront API")
            .expect("collection variables environment");
        assert_eq!(collection_env.variables["version"], "v2");
        assert_eq!(collection_env.variables["pageSize"], "25");
    }

    #[test]
    fn a_single_yaml_request_and_environment_import() {
        let request_text = "\
info:
  name: Ping
  type: http
  seq: 1
http:
  method: GET
  url: https://x.io/ping
  auth:
    type: bearer
    token: \"{{token}}\"
";
        let outcome = import(request_text).expect("imports");
        let req = request(&outcome.collections[0], "Ping");
        assert_eq!(req.auth_type, AuthType::Bearer);

        let env_text = "name: local\nvariables:\n  - name: baseUrl\n    value: http://localhost:3000\n  - name: apiKey\n    secret: true\n";
        let outcome = import_yaml(env_text).expect("imports");
        assert!(outcome.collections.is_empty());
        assert_eq!(
            outcome.environments[0].variables["baseUrl"],
            "http://localhost:3000"
        );
        assert_eq!(outcome.environments[0].variables["apiKey"], "");
    }

    fn assert_same_request(want: &SavedRequest, got: &SavedRequest) {
        assert_eq!(got.name, want.name);
        assert_eq!(got.method, want.method);
        assert_eq!(got.url, want.url, "{}", want.name);
        assert_eq!(rows(&got.headers), rows(&want.headers), "{}", want.name);
        assert_eq!(rows(&got.params), rows(&want.params), "{}", want.name);
        assert_eq!(got.auth_type, want.auth_type, "{}", want.name);
        assert_eq!(got.bearer_token, want.bearer_token, "{}", want.name);
        assert_eq!(got.basic_user, want.basic_user, "{}", want.name);
        assert_eq!(got.basic_pass, want.basic_pass, "{}", want.name);
        assert_eq!(got.api_key_name, want.api_key_name, "{}", want.name);
        assert_eq!(got.api_key_value, want.api_key_value, "{}", want.name);
        assert_eq!(got.api_key_location, want.api_key_location, "{}", want.name);
        assert_eq!(got.cookie_string, want.cookie_string, "{}", want.name);
        assert_eq!(got.sort_order, want.sort_order, "{}", want.name);
        assert_eq!(got.body_type, want.body_type, "{}", want.name);
        assert_eq!(got.body, want.body, "{}", want.name);
        assert_eq!(
            got.graphql_variables, want.graphql_variables,
            "{}",
            want.name
        );
        assert_eq!(
            got.form_data_fields
                .iter()
                .map(|f| {
                    (
                        f.key.as_str(),
                        f.value.as_str(),
                        f.enabled,
                        f.file_name.as_deref(),
                        f.mime_type.as_deref(),
                    )
                })
                .collect::<Vec<_>>(),
            want.form_data_fields
                .iter()
                .map(|f| {
                    (
                        f.key.as_str(),
                        f.value.as_str(),
                        f.enabled,
                        f.file_name.as_deref(),
                        f.mime_type.as_deref(),
                    )
                })
                .collect::<Vec<_>>(),
            "{}",
            want.name
        );
        assert_eq!(
            got.pre_request_script, want.pre_request_script,
            "{}",
            want.name
        );
        assert_eq!(got.test_script, want.test_script, "{}", want.name);
    }

    #[test]
    fn a_yaml_export_imports_back_with_its_tree_and_environments() {
        let outcome = import_yaml(&fixture("bruno-opencollection.yml")).expect("imports");
        let ic = &outcome.collections[0];
        let text = export_yaml_with_environments(ic, &outcome.environments, WITH_SECRETS);
        let back = import_yaml(&text).expect("export imports");
        let back_ic = &back.collections[0];
        assert_eq!(back_ic.collection.name, ic.collection.name);
        assert_eq!(back_ic.groups[0].name, "Users");
        assert_eq!(back_ic.groups[0].groups[0].name, "Admin");
        for want in ic.all_requests() {
            assert_same_request(want, request(back_ic, &want.name));
        }
        let dev = back
            .environments
            .iter()
            .find(|env| env.name == "dev")
            .expect("dev environment");
        assert_eq!(dev.variables["baseUrl"], "https://dev.example.com");
    }

    #[test]
    fn a_bru_export_imports_back_file_by_file() {
        let outcome = import_yaml(&fixture("bruno-opencollection.yml")).expect("imports");
        let ic = &outcome.collections[0];
        let files = export_bru_with_environments(ic, &outcome.environments, WITH_SECRETS);
        let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        assert!(paths.contains(&"bruno.json"), "{paths:?}");
        assert!(paths.contains(&"users/folder.bru"), "{paths:?}");
        assert!(paths.contains(&"users/list-users.bru"), "{paths:?}");
        assert!(paths.contains(&"users/admin/delete-user.bru"), "{paths:?}");
        assert!(paths.contains(&"environments/dev.bru"), "{paths:?}");

        let mut imported = Vec::new();
        let mut environments = Vec::new();
        for (path, content) in &files {
            if path.ends_with(".bru") && !path.ends_with("folder.bru") {
                let outcome = import_bru(content)
                    .unwrap_or_else(|e| panic!("{path} imports: {e}\n{content}"));
                imported.extend(
                    outcome
                        .collections
                        .into_iter()
                        .flat_map(|ic| ic.all_requests().into_iter().cloned().collect::<Vec<_>>()),
                );
                environments.extend(outcome.environments);
            }
        }
        for want in ic.all_requests() {
            let got = imported
                .iter()
                .find(|r| r.name == want.name)
                .unwrap_or_else(|| panic!("no request {}", want.name));
            assert_same_request(want, got);
        }
        assert!(
            environments
                .iter()
                .any(|env| env.variables.get("baseUrl").map(String::as_str)
                    == Some("https://dev.example.com")),
            "{environments:?}"
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn a_fidelity_bundle_warns_about_what_it_cant_store_and_round_trips() {
        let outcome = import_yaml(&fixture("bruno-fidelity.yml")).expect("imports");
        let ic = &outcome.collections[0];
        let warnings = outcome.warnings.join("\n");
        for expected in [
            "tags (audit)",
            "tags (folder-tag)",
            "tags (nested)",
            "documentation",
            "timeout: 5000",
            "followRedirects: false",
            "encodeUrl: false",
            "saved response examples",
            "digest auth",
            "file body",
            "multipart form with no file field",
            "OAuth 2.0",
            "folder variables were merged",
        ] {
            assert!(warnings.contains(expected), "{expected}:\n{warnings}");
        }
        // Default settings on First pass silently.
        assert!(
            !warnings.contains("\"First\" has request settings"),
            "{warnings}"
        );

        // Folders and requests interleave by seq, at the top and inside Mid.
        assert_eq!(request(ic, "First").sort_order, 0);
        assert_eq!(ic.groups[0].name, "Mid");
        assert_eq!(ic.groups[0].sort_order, 1);
        assert_eq!(request(ic, "OAuth Query").sort_order, 2);
        assert_eq!(request(ic, "Cookie Auth").sort_order, 3);
        assert_eq!(request(ic, "Sparql Query").sort_order, 4);

        let first = request(ic, "First");
        assert_eq!(first.auth_type, AuthType::Bearer);
        assert!(first.pre_request_script.contains("collectionPre();"));

        let nested = request(ic, "Nested Basic");
        assert_eq!(nested.auth_type, AuthType::Basic);
        assert_eq!(nested.basic_user, "admin2");
        assert_eq!(nested.body_type, BodyType::Text);
        assert_eq!(nested.body, "<note>hi</note>");
        assert!(
            rows(&nested.headers).contains(&("Content-Type", "application/xml", true)),
            "{:?}",
            nested.headers
        );
        assert!(
            nested
                .pre_request_script
                .contains("bru.setVar(\"tenant\", \"acme\");")
        );
        assert!(nested.pre_request_script.contains("collectionPre();"));
        assert!(nested.pre_request_script.contains("folderPre();"));
        assert!(!nested.pre_request_script.contains("SHOULD_NOT_APPEAR"));
        assert!(
            nested
                .test_script
                .contains("bru.setVar(\"userId\", res.body.id);")
        );
        assert!(
            nested
                .test_script
                .contains("bru.setEnvVar(\"savedToken\", res.body.token);")
        );
        assert!(
            nested
                .test_script
                .contains("// Bruno assertion: res.status eq 200")
        );

        let digest = request(ic, "Digest File");
        assert_eq!(digest.auth_type, AuthType::None);
        assert_eq!(digest.body_type, BodyType::None);

        let oauth = request(ic, "OAuth Query");
        assert_eq!(oauth.auth_type, AuthType::ApiKey);
        assert_eq!(oauth.api_key_name, "access_token");
        assert_eq!(oauth.api_key_location, ApiKeyLocation::Query);
        assert_eq!(
            oauth.form_data_fields[0].mime_type.as_deref(),
            Some("text/plain")
        );
        assert!(!oauth.form_data_fields[1].enabled);
        assert!(oauth.test_script.contains("oauthPost();"));
        assert!(oauth.test_script.contains("oauthTest();"));

        let cookie = request(ic, "Cookie Auth");
        assert_eq!(cookie.auth_type, AuthType::Cookie);
        assert_eq!(cookie.cookie_string, "session=abc; theme=dark");

        let sparql = request(ic, "Sparql Query");
        assert!(
            rows(&sparql.headers).contains(&("Content-Type", "application/sparql-query", true)),
            "{:?}",
            sparql.headers
        );

        let dev = outcome
            .environments
            .iter()
            .find(|env| env.name == "dev")
            .expect("dev environment");
        assert_eq!(dev.variables["apiKey"], "");
        let collection_env = outcome
            .environments
            .iter()
            .find(|env| env.name == "Fidelity API")
            .expect("collection variables environment");
        assert_eq!(collection_env.variables["version"], "v9");
        assert_eq!(collection_env.variables["folderVar"], "folder-value");

        // YAML round trip: everything the domain holds survives, cookie auth
        // travels as a Cookie header (Bruno has no cookie auth mode), and
        // the interleaved seq order is kept.
        let text = export_yaml_with_environments(ic, &outcome.environments, WITH_SECRETS);
        assert!(text.contains("type: xml"), "{text}");
        assert!(text.contains("type: sparql"), "{text}");
        let back = import_yaml(&text).expect("export imports");
        let back_ic = &back.collections[0];
        assert_eq!(back_ic.groups[0].sort_order, 1);
        for want in ic.all_requests() {
            if want.name == "Cookie Auth" {
                continue;
            }
            assert_same_request(want, request(back_ic, &want.name));
        }
        let back_cookie = request(back_ic, "Cookie Auth");
        assert_eq!(back_cookie.auth_type, AuthType::None);
        assert!(
            rows(&back_cookie.headers).contains(&("Cookie", "session=abc; theme=dark", true)),
            "{:?}",
            back_cookie.headers
        );

        // The .bru tree keeps the same interleaving and body kinds.
        let files = export_bru_with_environments(ic, &outcome.environments, WITH_SECRETS);
        let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        let at = |path: &str| paths.iter().position(|p| *p == path).expect(path);
        assert!(at("first.bru") < at("mid/folder.bru"), "{paths:?}");
        assert!(at("mid/folder.bru") < at("oauth-query.bru"), "{paths:?}");
        assert!(at("oauth-query.bru") < at("cookie-auth.bru"), "{paths:?}");
        let nested_bru = &files[at("mid/nested-basic.bru")].1;
        assert!(nested_bru.contains("body: xml"), "{nested_bru}");
        assert!(nested_bru.contains("body:xml {"), "{nested_bru}");
        assert!(nested_bru.contains("seq: 1"), "{nested_bru}");
        let folder_bru = &files[at("mid/folder.bru")].1;
        assert!(folder_bru.contains("seq: 2"), "{folder_bru}");
    }

    #[test]
    fn a_fidelity_bru_request_warns_and_round_trips() {
        let outcome = import_bru(&fixture("bruno-fidelity.bru")).expect("imports");
        let req = request(&outcome.collections[0], "Bru Fidelity");
        let warnings = outcome.warnings.join("\n");
        for expected in [
            "tags (alpha, beta)",
            "timeout: 2500",
            "followRedirects: false",
            "documentation",
            "assertions",
        ] {
            assert!(warnings.contains(expected), "{expected}:\n{warnings}");
        }
        assert_eq!(req.sort_order, 2);
        assert_eq!(req.auth_type, AuthType::Cookie);
        assert_eq!(req.cookie_string, "session=abc; theme=dark");
        assert_eq!(req.form_data_fields[0].value, "Report");
        assert_eq!(
            req.form_data_fields[0].mime_type.as_deref(),
            Some("text/plain")
        );
        assert_eq!(
            req.form_data_fields[1].file_name.as_deref(),
            Some("./avatar.png")
        );
        assert!(
            req.pre_request_script
                .contains("bru.setVar(\"count\", 42);")
        );
        assert!(
            req.pre_request_script
                .contains("bru.setVar(\"flag\", true);")
        );
        assert!(
            req.pre_request_script
                .contains("bru.setVar(\"label\", \"hello\");")
        );
        assert!(
            req.test_script
                .contains("bru.setVar(\"saved\", res.body.id);")
        );

        let files = export_bru(&outcome.collections[0], WITH_SECRETS);
        let exported = &files
            .iter()
            .find(|(path, _)| path == "bru-fidelity.bru")
            .expect("request file")
            .1;
        assert!(exported.contains("body: multipart-form"), "{exported}");
        assert!(
            exported.contains("title: Report @contentType(text/plain)"),
            "{exported}"
        );
        assert!(
            exported.contains("Cookie: session=abc; theme=dark"),
            "{exported}"
        );
        let back = import_bru(exported).expect("export imports");
        let back_req = request(&back.collections[0], "Bru Fidelity");
        assert_eq!(back_req.form_data_fields[0].value, "Report");
        assert_eq!(
            back_req.form_data_fields[0].mime_type.as_deref(),
            Some("text/plain")
        );
        assert_eq!(back_req.pre_request_script, req.pre_request_script);
        assert_eq!(back_req.test_script, req.test_script);
        // Cookie auth has no Bruno mode, so it comes back as a header.
        assert_eq!(back_req.auth_type, AuthType::None);
        assert!(
            rows(&back_req.headers).contains(&("Cookie", "session=abc; theme=dark", true)),
            "{:?}",
            back_req.headers
        );
    }

    #[test]
    fn unsupported_auth_and_oauth_prefixes_map_with_warnings() {
        for kind in ["digest", "ntlm", "awsv4", "wsse", "oauth1"] {
            let text = format!(
                "info:\n  name: X\n  type: http\n  seq: 1\nhttp:\n  method: GET\n  url: https://x.io\n  auth:\n    type: {kind}\n    username: u\n"
            );
            let outcome = import_yaml(&text).expect("imports");
            assert_eq!(
                request(&outcome.collections[0], "X").auth_type,
                AuthType::None,
                "{kind}"
            );
            assert!(
                outcome.warnings.iter().any(|w| w.contains("can't send")),
                "{kind}: {:?}",
                outcome.warnings
            );
        }
        let text = "\
info:
  name: Prefixed
  type: http
  seq: 1
http:
  method: GET
  url: https://x.io
  auth:
    type: oauth2
    accessToken: tok123
    tokenPlacement: header
    tokenHeaderPrefix: Token
";
        let outcome = import_yaml(text).expect("imports");
        let req = request(&outcome.collections[0], "Prefixed");
        assert_eq!(req.auth_type, AuthType::ApiKey);
        assert_eq!(req.api_key_name, "Authorization");
        assert_eq!(req.api_key_value, "Token tok123");
        assert_eq!(req.api_key_location, ApiKeyLocation::Header);
    }

    #[test]
    fn exports_strip_secrets_unless_asked_to_keep_them() {
        let mut outcome = import_yaml(&fixture("bruno-opencollection.yml")).expect("imports");
        let delete = outcome.collections[0]
            .all_requests_mut()
            .into_iter()
            .find(|r| r.name == "Delete User")
            .expect("Delete User");
        delete.basic_pass = "hunter2".to_owned();
        outcome.environments[0]
            .variables
            .insert("token".to_owned(), "s3cret".to_owned());
        let ic = &outcome.collections[0];

        let yaml =
            export_yaml_with_environments(ic, &outcome.environments, ExportOptions::default());
        assert!(!yaml.contains("hunter2"), "{yaml}");
        assert!(!yaml.contains("s3cret"), "{yaml}");
        assert!(yaml.contains("{{token}}"), "{yaml}");

        let bru: String =
            export_bru_with_environments(ic, &outcome.environments, ExportOptions::default())
                .into_iter()
                .map(|(_, content)| content)
                .collect();
        assert!(!bru.contains("hunter2"), "{bru}");
        assert!(!bru.contains("s3cret"), "{bru}");
        assert!(bru.contains("vars:secret"), "{bru}");
        assert!(bru.contains("{{token}}"), "{bru}");

        let kept = export_yaml_with_environments(ic, &outcome.environments, WITH_SECRETS);
        assert!(kept.contains("hunter2"), "{kept}");
        assert!(kept.contains("s3cret"), "{kept}");
    }
}
