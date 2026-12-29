//! Bruno collections in `OpenCollection` YAML (a bundled collection, a
//! single request or an environment), in and out. YAML is the format
//! Bruno itself now writes; legacy `.bru` trees are read by
//! [`super::bru`] and migrate to YAML on save.
//!
//! Docs, description and tags at collection, folder and request level
//! round-trip in Bruno's shapes (scalar `docs` on a request, a
//! `{content, type: text/markdown}` object on a folder/collection,
//! `info.tags`/`info.description`). Nyawit API has only pre-request and
//! test scripts, so Bruno's
//! post-response script and tests share the test script. A request's
//! `settings` round-trip: `timeout` as the per-request timeout and
//! `followRedirects`/`encodeUrl`/`maxRedirects` as its network
//! settings, beside Nyawit API's own `verifyTls`/`proxy` rows in the
//! same block (written only when set; Bruno ignores rows it doesn't
//! know, and a Bruno save may drop those two). OAuth 2.0 with its flow config
//! (authorization code, client credentials, password), JWT (HS256),
//! Digest, NTLM, AWS Signature v4 and OAuth 1.0 round-trip as Nyawit API
//! auth; a bare saved OAuth 2.0 token degrades to the bearer/API-key auth
//! that sends it, with a warning. Auth schemes Nyawit API can't send
//! (WSSE, Akamai `EdgeGrid`, implicit OAuth 2.0) and file bodies likewise
//! import with a warning, without that part. File-field *contents* have no `OpenCollection` home (a file row
//! carries a path), so they are not exported.

use std::collections::HashMap;
use std::str::FromStr;

use serde_json::{Value, json};

use nyawit_core::domain::{
    collection::{
        Assertion, AuthDefaults, Collection, CollectionDefaults, ExampleRequest, ExampleResponse,
        RequestExample, SavedRequest,
    },
    environment::AppEnvironment,
    group::{ImportedCollection, ImportedGroup},
    network::NetworkSettings,
    request::{
        ApiKeyLocation, AuthType, BinaryBody, BodyType, FormField, FormFieldType, HttpMethod,
        KeyValue, RawBodyType, reconcile_url_params,
    },
};
use nyawit_core::secrets::{is_credential_name, is_secret_value};

use super::{Confidence, ExportOptions, ImportOutcome, yaml};

/// A Bruno (`OpenCollection` YAML) file, judged by its shape.
pub fn import(text: &str) -> Result<ImportOutcome, String> {
    import_yaml(text)
}

/// How sure this module is that `head` is a Bruno file, for the registry.
pub(crate) fn sniff(head: &str) -> Confidence {
    if looks_like_opencollection(head) {
        Confidence::Certain
    } else if looks_like_yaml_environment(head) {
        Confidence::Possible
    } else {
        Confidence::No
    }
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
    /// OAuth 2.0 with its flow config, as authors write it in Bruno.
    OAuth2 {
        token_url: String,
        auth_url: String,
        client_id: String,
        client_secret: String,
        scopes: String,
        access_token: String,
        refresh_token: String,
        expires_at: Option<u64>,
        grant: String,
        credentials_placement: String,
        username: String,
        password: String,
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
        profile_name: String,
    },
    OAuth1 {
        consumer_key: String,
        consumer_secret: String,
        access_token: String,
        access_token_secret: String,
        callback_url: String,
        verifier: String,
        signature_method: String,
        private_key: String,
        private_key_type: String,
        timestamp: String,
        nonce: String,
        version: String,
        realm: String,
        placement: String,
        include_body_hash: bool,
    },
    Jwt {
        secret: String,
        subject: String,
        algo: String,
    },
}

impl Auth {
    #[allow(clippy::too_many_lines)]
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
            Self::OAuth2 {
                token_url,
                auth_url,
                client_id,
                client_secret,
                scopes,
                access_token,
                refresh_token,
                expires_at,
                grant,
                credentials_placement,
                username,
                password,
            } => {
                req.oauth_token_url = token_url;
                req.oauth_auth_url = auth_url;
                req.oauth_client_id = client_id;
                req.oauth_client_secret = client_secret;
                req.oauth_scopes = scopes;
                req.oauth_access_token = access_token;
                req.oauth_refresh_token = refresh_token;
                req.oauth_expires_at = expires_at;
                req.oauth_grant = grant;
                req.oauth_credentials_placement = credentials_placement;
                req.oauth_username = username;
                req.oauth_password = password;
                AuthType::OAuth2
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
                profile_name,
            } => {
                req.aws_access_key_id = access_key_id;
                req.aws_secret_access_key = secret_access_key;
                req.aws_session_token = session_token;
                req.aws_service = service;
                req.aws_region = region;
                req.aws_profile_name = profile_name;
                AuthType::AwsV4
            }
            Self::OAuth1 {
                consumer_key,
                consumer_secret,
                access_token,
                access_token_secret,
                callback_url,
                verifier,
                signature_method,
                private_key,
                private_key_type,
                timestamp,
                nonce,
                version,
                realm,
                placement,
                include_body_hash,
            } => {
                req.oauth1_consumer_key = consumer_key;
                req.oauth1_consumer_secret = consumer_secret;
                req.oauth1_access_token = access_token;
                req.oauth1_access_token_secret = access_token_secret;
                req.oauth1_callback_url = callback_url;
                req.oauth1_verifier = verifier;
                req.oauth1_signature_method = signature_method;
                req.oauth1_private_key = private_key;
                req.oauth1_private_key_type = private_key_type;
                req.oauth1_timestamp = timestamp;
                req.oauth1_nonce = nonce;
                req.oauth1_version = version;
                req.oauth1_realm = realm;
                req.oauth1_placement = placement;
                req.oauth1_include_body_hash = include_body_hash;
                AuthType::OAuth1
            }
            Self::Jwt {
                secret,
                subject,
                algo,
            } => {
                req.jwt_secret = secret;
                req.jwt_subject = subject;
                req.jwt_algo = algo;
                AuthType::JwtUser
            }
        };
    }
}

/// What a request, folder or collection says about its auth: absent is
/// `None` here, and means no auth of its own rather than inheritance, which
/// Bruno always spells `inherit`.
#[allow(clippy::large_enum_variant)] // transient import value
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
        file_name: file_name
            .as_ref()
            .map(|path| path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()),
        file_data: None,
        file_path: file_name,
        file_size: None,
        mime_type,
    }
}

fn environment_with(
    name: String,
    variables: HashMap<String, String>,
    var_meta: std::collections::BTreeMap<String, nyawit_core::domain::environment::EnvVarMeta>,
    extends: Option<String>,
) -> AppEnvironment {
    AppEnvironment {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        variables,
        is_active: false,
        var_meta,
        extends,
    }
}

/// Docs text from either Bruno shape: a scalar (request) or a
/// `{content, type}` object (folder/collection). A description may
/// likewise be a string or `{content}`.
pub(super) fn docs_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::Object(map)) => map
            .get("content")
            .map_or_default(|content| text_of(Some(content))),
        other => text_of(other),
    }
}

/// `info.tags`: a list of strings (non-strings dropped, as Bruno's
/// normalize does) or a legacy comma-separated string.
pub(super) fn info_tags(info: &Value) -> Vec<String> {
    let raw: Vec<String> = match field(info, "tags") {
        Some(Value::Array(tags)) => tags
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Some(Value::String(tags)) => tags.split(',').map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    nyawit_core::domain::tags::normalize_tags(raw.iter().map(String::as_str))
}

/// `info.description`, falling back to `info.summary` (kept, not lost,
/// when only the summary was written).
pub(super) fn info_description(info: &Value) -> String {
    let description = docs_text(field(info, "description"));
    if description.is_empty() {
        docs_text(field(info, "summary"))
    } else {
        description
    }
}

/// The `info` object Bruno writes, with tags/description when present.
pub(super) fn info_value(
    name: &str,
    kind: Option<&str>,
    seq: Option<i64>,
    tags: &[String],
    description: &str,
) -> Value {
    let mut info = json!({ "name": name });
    if let Some(kind) = kind {
        info["type"] = json!(kind);
    }
    if let Some(seq) = seq {
        info["seq"] = json!(seq);
    }
    let tags = nyawit_core::domain::tags::normalize_tags(tags.iter().map(String::as_str));
    if !tags.is_empty() {
        info["tags"] = json!(tags);
    }
    if !description.is_empty() {
        info["description"] = json!(description);
    }
    info
}

/// Folder/collection docs as Bruno writes them, or `None` when blank
/// (Bruno omits docs whose trimmed content is empty).
pub(super) fn docs_object(docs: &str) -> Option<Value> {
    (!docs.trim().is_empty()).then(|| json!({ "content": docs, "type": "text/markdown" }))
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

/// The `settings` rows Nyawit API doesn't carry, as `key: value` text.
/// `timeout` and the network rows are consumed (see [`yaml_timeout`]
/// and [`network_of`]); `forwardAuthorizationHeader` is read and
/// dropped on purpose — credentials never travel to another host here,
/// whatever the file says.
fn non_default_settings(rows: &[(String, String)]) -> Vec<String> {
    rows.iter()
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                "timeout"
                    | "followRedirects"
                    | "encodeUrl"
                    | "maxRedirects"
                    | "verifyTls"
                    | "proxy"
                    | "forwardAuthorizationHeader"
            )
        })
        .map(|(key, value)| format!("{key}: {}", value.trim()))
        .collect()
}

/// A request's network settings from its `settings` rows. Absent rows
/// are Bruno's defaults; `verifyTls`/`proxy` stay unset (inherit)
/// unless the file names them.
pub(super) fn network_of(rows: &[(String, String)]) -> NetworkSettings {
    let get = |key: &str| {
        rows.iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.trim())
    };
    let boolean = |key: &str| match get(key) {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    };
    let mut network = NetworkSettings::default();
    if let Some(value) = boolean("followRedirects") {
        network.follow_redirects = value;
    }
    if let Some(value) = boolean("encodeUrl") {
        network.encode_url = value;
    }
    if let Some(value) = get("maxRedirects").and_then(|v| v.parse().ok()) {
        network.max_redirects = value;
    }
    network.verify_tls = boolean("verifyTls");
    network.proxy = get("proxy").map(str::to_owned);
    network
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

/// The OAuth 2.0 flow config an `auth` value carries, beside its token.
struct OAuth2Config {
    token_url: String,
    auth_url: String,
    client_id: String,
    client_secret: String,
    scopes: String,
    refresh_token: String,
    expires_at: Option<u64>,
    credentials_placement: String,
    username: String,
    password: String,
}

impl OAuth2Config {
    fn present(&self) -> bool {
        !self.token_url.is_empty()
            || !self.auth_url.is_empty()
            || !self.client_id.is_empty()
            || !self.client_secret.is_empty()
            || !self.scopes.is_empty()
            || !self.refresh_token.is_empty()
            || self.expires_at.is_some()
            || !self.username.is_empty()
            || !self.password.is_empty()
    }
}

/// When an OAuth 2.0 access token expires, as epoch seconds: an absolute
/// `expiresAt` as written, or a relative `expiresIn` counted from now.
fn oauth2_expires_at<F: Fn(&str) -> String>(field_text: &F) -> Option<u64> {
    let absolute = ["expiresAt", "expires_at"]
        .iter()
        .map(|key| field_text(key))
        .find_map(|text| text.trim().parse::<u64>().ok());
    if absolute.is_some() {
        return absolute;
    }
    let relative = ["expiresIn", "expires_in"]
        .iter()
        .map(|key| field_text(key))
        .find_map(|text| text.trim().parse::<u64>().ok())?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    Some(now.saturating_add(relative))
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
fn resolve_auth(own: Option<AuthSetting>, inherited: &Inherited) -> Auth {
    match own {
        Some(AuthSetting::Set(auth)) => auth,
        // Bruno writes `auth: inherit` on every new request; with no
        // collection or folder auth above it, that simply means none.
        Some(AuthSetting::Inherit) => inherited.auth.clone().unwrap_or(Auth::None),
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
    // A request exported after an earlier import already carries the
    // inherited scripts at its head; joining again would run them twice.
    let inherited = parts.join("\n");
    let own = own
        .strip_prefix(&inherited)
        .map_or(own, |rest| rest.strip_prefix('\n').unwrap_or(rest));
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
    file_path: String,
    file_name: String,
    file_mime: String,
    /// Upload the file body over tus (Nyawit API's own flag; Bruno
    /// has no equivalent, so it rides as an extra field Bruno
    /// ignores and a Bruno save may drop).
    file_tus: bool,
    /// The binary/file body (name and type; bytes are not in the file,
    /// as with a form file field, so the file is picked again on open).
    binary: BinaryBody,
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
            file_path: String::new(),
            file_name: String::new(),
            file_mime: String::new(),
            file_tus: false,
            binary: BinaryBody::default(),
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
        req.body_file_path = self.file_path;
        req.body_file_name = self.file_name;
        req.body_file_mime = self.file_mime;
        req.body_file_tus = self.file_tus;
        req.binary_body = self.binary;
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

fn api_key_location(placement: &str) -> ApiKeyLocation {
    if placement.to_ascii_lowercase().starts_with("query") {
        ApiKeyLocation::Query
    } else {
        ApiKeyLocation::Header
    }
}

/// A form body, in the encoding Bruno named: multipart is form-data,
/// urlencoded is x-www-form-urlencoded. A urlencoded form carrying a
/// file field can't send that field; say so rather than drop it silently.
fn form_body(
    mode: &str,
    form_fields: Vec<FormField>,
    name: &str,
    warnings: &mut Vec<String>,
) -> Body {
    let has_file = form_fields
        .iter()
        .any(|f| f.enabled && f.field_type == FormFieldType::File);
    if mode == "form-urlencoded" && has_file {
        warnings.push(format!(
            "\"{name}\" has a urlencoded form with a file field; x-www-form-urlencoded sends text only, so the file field will not be sent"
        ));
    }
    Body {
        form_fields,
        ..Body::new(
            if mode == "form-urlencoded" {
                BodyType::UrlEncoded
            } else {
                BodyType::FormData
            },
            String::new(),
        )
    }
}

// ── OpenCollection YAML ───────────────────────────────────────────────────────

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

/// An environment file's variables with their metadata, keeping
/// disabled rows (resolution skips them) instead of dropping them.
fn variables_with_meta(
    value: Option<&Value>,
) -> (
    HashMap<String, String>,
    std::collections::BTreeMap<String, nyawit_core::domain::environment::EnvVarMeta>,
) {
    use nyawit_core::domain::environment::EnvVarMeta;
    let mut out = HashMap::new();
    let mut var_meta = std::collections::BTreeMap::new();
    if let Some(Value::Array(rows)) = value {
        for row in rows {
            let name = text_of(field(row, "name").or_else(|| field(row, "key")));
            if name.is_empty() {
                continue;
            }
            let disabled = row
                .get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || row.get("enabled").and_then(Value::as_bool) == Some(false);
            let meta = EnvVarMeta {
                enabled: !disabled,
                secret: row.get("secret").and_then(Value::as_bool).unwrap_or(false),
                var_type: {
                    let kind = text_of(field(row, "type"));
                    (!kind.is_empty()).then_some(kind)
                },
                description: {
                    let text = text_of(field(row, "description"));
                    (!text.is_empty()).then_some(text)
                },
            };
            if meta != EnvVarMeta::default() {
                var_meta.insert(name.clone(), meta);
            }
            out.insert(name, text_of(field(row, "value")));
        }
    } else {
        out.extend(variables(value));
    }
    (out, var_meta)
}

fn extends_of(value: &Value) -> Option<String> {
    let parent = text_of(field(value, "extends"));
    (!parent.is_empty()).then_some(parent)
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
            let (vars, meta) = variables_with_meta(field(env, "variables"));
            environments.push(environment_with(name, vars, meta, extends_of(env)));
        }
    }
    environments
}

/// A YAML environment file on its own, when `root` is one.
fn yaml_environment_only(root: &Value) -> Option<ImportOutcome> {
    // Bruno creates an environment as just `name: dev` before any
    // variable is added; that is an environment too.
    if field(root, "opencollection").is_some()
        || field(root, "items").is_some()
        || field(root, "info").is_some()
        || (field(root, "variables").is_none() && field(root, "name").is_none())
    {
        return None;
    }
    let name = text_of(field(root, "name"));
    let (vars, meta) = variables_with_meta(field(root, "variables"));
    Some(ImportOutcome {
        environments: vec![environment_with(
            if name.is_empty() {
                "Imported from Bruno".to_owned()
            } else {
                name
            },
            vars,
            meta,
            extends_of(root),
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
    let mut collection = Collection::new(collection_name);
    let mut importer = YamlImporter {
        collection_id: collection.id.clone(),
        warnings: Vec::new(),
        folder_variables: HashMap::new(),
    };

    let defaults = field(&root, "request").cloned().unwrap_or(Value::Null);
    // A single request file's own runtime scripts are the request's, not
    // collection defaults it also inherits: reading them as both ran
    // every script twice.
    let inherited = if single_request {
        Inherited::default()
    } else {
        importer.defaults(&defaults, &root, &Inherited::default())
    };
    // Collection-scope variables (`request.variables` at the root, as
    // Bruno's collection defaults carry them) belong to the collection
    // itself — the middle variable layer — with their descriptions.
    let (collection_variables, collection_meta) =
        variables_with_meta(field(&defaults, "variables"));
    let mut collection_variables: HashMap<String, String> = collection_variables;

    let (requests, groups) = if single_request {
        let request = importer.request(&root, None, seq_of(&info, 0), &inherited);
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
            "folder variables were merged into the collection variables, so they apply to every request rather than only their folder"
                .to_owned(),
        );
        for (name, value) in importer.folder_variables {
            collection_variables.entry(name).or_insert(value);
        }
    }
    if !single_request {
        collection.docs = docs_text(field(&root, "docs"));
        collection.tags = info_tags(&info);
        collection.description = info_description(&info);
        let mut root_defaults = defaults_of(&root, &mut warnings);
        // Root variables live on the collection itself (existing layer).
        root_defaults.variables.clear();
        root_defaults.variable_descriptions.clear();
        collection.defaults = root_defaults;
    }

    let environments = yaml_environments(&root);
    for (name, value) in collection_variables {
        collection.variables.entry(name).or_insert(value);
    }
    for (name, meta) in collection_meta {
        if let Some(description) = meta.description {
            collection
                .variable_descriptions
                .entry(name)
                .or_insert(description);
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

/// The per-request timeout a `settings` value carries, in milliseconds:
/// Bruno's `timeout: 0` (and an absent or unparseable row) is the app-wide
/// default, which Nyawit API stores as `None`.
fn yaml_timeout(rows: &[(String, String)]) -> Option<u64> {
    rows.iter()
        .find(|(key, _)| key == "timeout")
        .and_then(|(_, value)| value.trim().parse::<u64>().ok())
        .filter(|timeout| *timeout > 0)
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
        // A collection/folder timeout does not inherit in Nyawit API:
        // only a request's own `settings.timeout` is stored.
        let owner_timeout = [field(owner, "settings"), field(request, "settings")]
            .into_iter()
            .flatten()
            .any(|settings| yaml_timeout(&yaml_settings_rows(Some(settings))).is_some());
        if owner_timeout {
            self.warnings.push(format!(
                "\"{owner_name}\" has a timeout setting, which Nyawit API requests do not inherit, so it was not imported"
            ));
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
        let inside = self.defaults(&defaults, item, inherited);
        let folder_defaults = defaults_of(item, &mut self.warnings);
        let docs = docs_text(field(item, "docs"));
        let tags = info_tags(info);
        let description = info_description(info);
        let children = field(item, "items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let (requests, groups) = self.items(&children, Some(&id), &inside);
        ImportedGroup {
            parent_id: parent_id.unwrap_or(&self.collection_id).to_owned(),
            parent_is_collection: parent_id.is_none(),
            name,
            display_name: String::new(),
            sort_order,
            docs,
            description,
            tags,
            defaults: folder_defaults,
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
        resolve_auth(own_auth, inherited).apply_to(&mut req);

        yaml_body(&http, &name, &mut self.warnings).apply_to(&mut req);

        let (pre, post) = self.scripts(item, &name);
        req.pre_request_script = join_scripts(&inherited.pre_scripts, &pre);
        req.test_script = join_scripts(&inherited.post_scripts, &post);
        req.assertions = yaml_assertions(item);
        req.docs = docs_text(field(item, "docs"));
        req.tags = info_tags(&info);
        req.description = info_description(&info);
        let settings_rows =
            yaml_settings_rows(field(item, "settings").or_else(|| field(&http, "settings")));
        warn_settings(&mut self.warnings, &name, &settings_rows);
        req.timeout_ms = yaml_timeout(&settings_rows);
        req.network = network_of(&settings_rows);
        req.examples = yaml_examples(field(item, "examples").or_else(|| field(&http, "examples")));
        Some(req)
    }

    /// The pre-request and post-response/test scripts of an item. Its
    /// declarative assertions are read separately ([`yaml_assertions`]).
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
                var_scripts.extend(
                    vars.iter()
                        .filter_map(|var| yaml_var_script(var, None, name, &mut self.warnings)),
                );
            }
            Some(Value::Object(phases)) => {
                for (phase, vars) in phases {
                    if let Some(vars) = vars.as_array() {
                        var_scripts.extend(vars.iter().filter_map(|var| {
                            yaml_var_script(var, Some(phase), name, &mut self.warnings)
                        }));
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
                    if let Some(script) = yaml_action_script(action, name, &mut self.warnings) {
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
        (join_scripts(&pre, ""), join_scripts(&post, ""))
    }
}

/// An item's declarative assertions (`runtime.assertions`), Bruno's
/// Assert-tab rows: expression, operator, value, `disabled: true` when
/// off. A row without an expression is dropped.
fn yaml_assertions(item: &Value) -> Vec<Assertion> {
    let runtime = field(item, "runtime").cloned().unwrap_or(Value::Null);
    let Some(assertions) = field(&runtime, "assertions").and_then(Value::as_array) else {
        return Vec::new();
    };
    assertions
        .iter()
        .filter_map(|a| {
            let expression = text_of(field(a, "expression"));
            if expression.is_empty() {
                return None;
            }
            let operator = text_of(field(a, "operator"));
            Some(Assertion {
                expression,
                operator: if operator.is_empty() {
                    "eq".to_owned()
                } else {
                    operator
                },
                value: text_of(field(a, "value")),
                enabled: a.get("disabled").and_then(Value::as_bool) != Some(true),
            })
        })
        .collect()
}

/// Whether a runtime phase runs after the response.
fn post_phase(phase: &str) -> bool {
    let phase = phase.to_ascii_lowercase();
    phase.contains("after") || phase.contains("post") || phase.contains("test")
}

/// The script setting one variable, as (runs after the response, code).
fn set_var_script(name: &str, value: &str, scope: &str, phase: &str) -> (bool, String) {
    // Generated scripts are written in the nyawit-engine language.
    // There is no folder-variable setter in that surface (folder
    // variables read merged into the collection scope), so a folder
    // row lands in the collection layer, the closest persisted one;
    // the caller warns about that widening (see `yaml_var_script`).
    let setter = match scope.to_ascii_lowercase().as_str() {
        "environment" | "env" => "set_env",
        "collection" | "folder" => "set_collection_var",
        _ => "set_var",
    };
    (
        post_phase(phase),
        format!("{setter}({}, {value});", json!(name)),
    )
}

/// Whether `rest` is a plain member/index path (`id`, `a.b[0]`,
/// `['x y']`), the only shape reference translation understands.
/// Anything else (`id + 1`, `id.toString()`) is an expression, and
/// translating its head would silently read a missing field as null.
fn path_like(rest: &str) -> bool {
    let mut chars = rest.chars().peekable();
    // First segment may be a bare name (body paths) or a bracket.
    if chars
        .peek()
        .is_some_and(|c| c.is_alphabetic() || *c == '_' || *c == '$')
    {
        while chars
            .peek()
            .is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        {
            chars.next();
        }
    }
    loop {
        match chars.next() {
            None => return true,
            Some('.') => {
                if !chars
                    .peek()
                    .is_some_and(|c| c.is_alphabetic() || *c == '_' || *c == '$')
                {
                    return false;
                }
                while chars
                    .peek()
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
                {
                    chars.next();
                }
            }
            Some('[') => {
                let mut closed = false;
                for ch in chars.by_ref() {
                    if ch == ']' {
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return false;
                }
            }
            Some(_) => return false,
        }
    }
}

/// A runtime variable's value as a script expression: an `expression`, a
/// `$res`/`$req` reference, or a literal. References are translated to
/// the nyawit-engine surface the generated script runs in:
/// `$res.body.id` reads the JSON body, `$res.status` the status,
/// `$res.statusText`/`$res.responseTime` map to the response map's
/// `status_text`/`response_time_ms`, `$req.url` the request. An
/// expression that cannot be translated is carried verbatim **with an
/// import warning** naming it — never silently turned into a read of
/// a missing field (null) — and the migration error at run time then
/// tells the author to rewrite it.
fn var_value_script(
    var: &Value,
    var_name: &str,
    request_name: &str,
    warnings: &mut Vec<String>,
) -> String {
    fn reference(text: &str) -> Option<String> {
        // Bruno writes both `$res.body.id` and bare `res.body.token`.
        let text = text.strip_prefix('$').unwrap_or(text);
        if let Some(rest) = text.strip_prefix("res.body.") {
            return path_like(rest).then(|| format!("json_get(response.body, {})", json!(rest)));
        }
        if let Some(rest) = text.strip_prefix("res.body[") {
            let path = format!("[{rest}");
            return path_like(&path).then(|| format!("json_get(response.body, {})", json!(path)));
        }
        if text == "res.body" {
            return Some("json_parse(response.body)".to_owned());
        }
        // `res.`/`req.` only — never `response.`/`request.` already
        // written in the new surface. Bruno's camelCase response
        // fields map to the response map's snake_case names.
        for (old, new, fields) in [
            (
                "res",
                "response",
                [
                    ("statusText", "status_text"),
                    ("responseTime", "response_time_ms"),
                ],
            ),
            ("req", "request", [("", ""), ("", "")]),
        ] {
            if let Some(rest) = text.strip_prefix(old)
                && (rest.is_empty() || rest.starts_with(['.', '[']))
            {
                if rest.is_empty() {
                    return Some(new.to_owned());
                }
                if !path_like(rest) {
                    return None;
                }
                let mut rest = rest.to_owned();
                for (camel, snake) in fields {
                    if !camel.is_empty()
                        && let Some(tail) = rest.strip_prefix(&format!(".{camel}"))
                        && (tail.is_empty() || tail.starts_with(['.', '[']))
                    {
                        rest = format!(".{snake}{tail}");
                        break;
                    }
                }
                return Some(format!("{new}{rest}"));
            }
        }
        None
    }
    fn looks_like_javascript(text: &str) -> bool {
        [
            "bru.", "pm.", "res.", "req.", "$res", "$req", "console.", "=>", "function", "const ",
            "var ", "JSON.", "expect(", "await ", "async ", "===", "!==",
        ]
        .iter()
        .any(|marker| text.contains(marker))
    }
    let mut warn_untranslated = |expression: &str| {
        warnings.push(format!(
            "\"{}\" sets variable \"{var_name}\" from the expression `{expression}`, \
             which Nyawit API could not translate to its script language; it was \
             carried verbatim and must be rewritten by hand",
            if request_name.is_empty() {
                "a request"
            } else {
                request_name
            }
        ));
    };
    if let Some(expression) = field(var, "expression") {
        let expression = text_of(Some(expression));
        if let Some(translated) = reference(&expression) {
            return translated;
        }
        if looks_like_javascript(&expression) {
            warn_untranslated(&expression);
        }
        return expression;
    }
    match field(var, "value") {
        Some(Value::String(text)) => {
            if let Some(translated) = reference(text) {
                translated
            } else {
                if (text.starts_with("$res") || text.starts_with("$req"))
                    && looks_like_javascript(text)
                {
                    warn_untranslated(text);
                }
                json!(text).to_string()
            }
        }
        Some(value) => value.to_string(),
        None => json!("").to_string(),
    }
}

/// One `runtime.variables` row as the script that sets it. A
/// folder-scope row warns: the script surface has no folder setter,
/// so it lands in the collection layer and applies collection-wide.
fn yaml_var_script(
    var: &Value,
    phase: Option<&str>,
    request_name: &str,
    warnings: &mut Vec<String>,
) -> Option<(bool, String)> {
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
    let scope = text_of(field(var, "scope"));
    if scope.eq_ignore_ascii_case("folder") {
        warnings.push(format!(
            "\"{}\" sets folder variable \"{name}\", but Nyawit API scripts have no \
             folder-variable setter, so it is stored as a collection variable and \
             applies to every request rather than only its folder",
            if request_name.is_empty() {
                "a request"
            } else {
                request_name
            }
        ));
    }
    Some(set_var_script(
        &name,
        &var_value_script(var, &name, request_name, warnings),
        &scope,
        &phase,
    ))
}

/// One `runtime.actions` set-variable action as the script that sets it.
fn yaml_action_script(
    action: &Value,
    request_name: &str,
    warnings: &mut Vec<String>,
) -> Option<(bool, String)> {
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
    if scope.eq_ignore_ascii_case("folder") {
        warnings.push(format!(
            "\"{}\" sets folder variable \"{name}\", but Nyawit API scripts have no \
             folder-variable setter, so it is stored as a collection variable and \
             applies to every request rather than only its folder",
            if request_name.is_empty() {
                "a request"
            } else {
                request_name
            }
        ));
    }
    Some(set_var_script(
        &name,
        &var_value_script(&source, &name, request_name, warnings),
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
#[allow(clippy::too_many_lines)]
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
        "jwt" => {
            let algo = first_text(&["algorithm", "algo"]);
            let algo = if algo.is_empty() {
                "HS256".to_owned()
            } else {
                algo
            };
            if algo.eq_ignore_ascii_case("HS256") {
                AuthSetting::Set(Auth::Jwt {
                    secret: field_text("secret"),
                    subject: field_text("subject"),
                    algo,
                })
            } else {
                warn_unsupported_auth(warnings, name, "jwt");
                AuthSetting::Set(Auth::None)
            }
        }
        "digest" => AuthSetting::Set(Auth::Digest {
            user: field_text("username"),
            pass: field_text("password"),
        }),
        "ntlm" => AuthSetting::Set(Auth::Ntlm {
            user: field_text("username"),
            pass: field_text("password"),
            domain: field_text("domain"),
        }),
        "awsv4" => AuthSetting::Set(Auth::AwsV4 {
            access_key_id: field_text("accessKeyId"),
            secret_access_key: field_text("secretAccessKey"),
            session_token: field_text("sessionToken"),
            service: field_text("service"),
            region: field_text("region"),
            profile_name: field_text("profileName"),
        }),
        "oauth1" => AuthSetting::Set(Auth::OAuth1 {
            consumer_key: field_text("consumerKey"),
            consumer_secret: field_text("consumerSecret"),
            access_token: field_text("accessToken"),
            access_token_secret: field_text("accessTokenSecret"),
            callback_url: field_text("callbackUrl"),
            verifier: field_text("verifier"),
            signature_method: field_text("signatureMethod"),
            private_key: oauth1_private_key(value, &nested),
            private_key_type: oauth1_private_key_type(value, &nested, &field_text),
            timestamp: field_text("timestamp"),
            nonce: field_text("nonce"),
            version: field_text("version"),
            realm: field_text("realm"),
            placement: field_text("placement"),
            include_body_hash: field(value, "includeBodyHash")
                .or_else(|| field(&nested, "includeBodyHash"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }),
        "oauth2" => yaml_oauth2_auth(value, &nested, name, warnings, &field_text, &first_text),
        other => {
            warn_unsupported_auth(warnings, name, other);
            AuthSetting::Set(Auth::None)
        }
    })
}

/// Bruno writes an OAuth 1.0 private key as `{type, value}` in YAML
/// (older writers used a plain string beside `privateKeyType`).
fn oauth1_private_key(value: &Value, nested: &Value) -> String {
    for holder in [nested, value] {
        match field(holder, "privateKey") {
            Some(key @ Value::Object(_)) => {
                let text = text_of(field(key, "value"));
                if !text.is_empty() {
                    return text;
                }
            }
            Some(other) => {
                let text = text_of(Some(other));
                if !text.is_empty() {
                    return text;
                }
            }
            None => {}
        }
    }
    String::new()
}

fn oauth1_private_key_type<F: Fn(&str) -> String>(
    value: &Value,
    nested: &Value,
    field_text: &F,
) -> String {
    for holder in [nested, value] {
        if let Some(key) = field(holder, "privateKey")
            && key.is_object()
        {
            let kind = text_of(field(key, "type"));
            if !kind.is_empty() {
                return kind;
            }
        }
    }
    field_text("privateKeyType")
}

/// The auth an `oauth2` value sets: the full flow config when one is
/// present, else the saved token degraded to what sends it.
#[allow(clippy::too_many_lines)]
fn yaml_oauth2_auth<F1, F2>(
    value: &Value,
    nested: &Value,
    name: &str,
    warnings: &mut Vec<String>,
    field_text: &F1,
    first_text: &F2,
) -> AuthSetting
where
    F1: Fn(&str) -> String,
    F2: Fn(&[&str]) -> String,
{
    let token = first_text(&["accessToken", "access_token", "token"]);
    // The flow config Nyawit API runs (authorization code + PKCE): with any
    // of it present the request keeps its OAuth 2.0 auth instead of
    // degrading to the token's bearer/API-key shape.
    // Bruno's YAML shape nests the client under `credentials` and the
    // resource owner under `resourceOwner`, tagged by `flow`; older
    // Nyawit files wrote the same fields flat with `grantType`. Both
    // read here, flat first when both are present.
    let credentials = field(value, "credentials")
        .or_else(|| field(nested, "credentials"))
        .cloned()
        .unwrap_or(Value::Null);
    let owner = field(value, "resourceOwner")
        .or_else(|| field(nested, "resourceOwner"))
        .cloned()
        .unwrap_or(Value::Null);
    let nested_text = |holder: &Value, key: &str| text_of(field(holder, key));
    let pick = |flat: String, nested_value: String| {
        if flat.is_empty() { nested_value } else { flat }
    };
    let config = OAuth2Config {
        token_url: first_text(&[
            "accessTokenUrl",
            "access_token_url",
            "tokenUrl",
            "token_url",
        ]),
        auth_url: first_text(&["authorizationUrl", "authorization_url"]),
        client_id: pick(
            first_text(&["clientId", "client_id"]),
            nested_text(&credentials, "clientId"),
        ),
        client_secret: pick(
            first_text(&["clientSecret", "client_secret"]),
            nested_text(&credentials, "clientSecret"),
        ),
        scopes: first_text(&["scope", "scopes"]),
        refresh_token: first_text(&["refreshToken", "refresh_token"]),
        expires_at: oauth2_expires_at(field_text),
        credentials_placement: pick(
            first_text(&["credentialsPlacement", "credentials_placement"]),
            nested_text(&credentials, "placement"),
        ),
        username: pick(first_text(&["username"]), nested_text(&owner, "username")),
        password: pick(first_text(&["password"]), nested_text(&owner, "password")),
    };
    let flow = first_text(&["flow"]);
    let grant = if flow.is_empty() {
        first_text(&["grantType", "grant_type"])
    } else {
        match flow.to_ascii_lowercase().as_str() {
            "resource_owner_password_credentials" => "password".to_owned(),
            other => other.to_owned(),
        }
    };
    let known_grant = grant.is_empty()
        || matches!(
            grant.to_ascii_lowercase().as_str(),
            "authorization_code" | "authorization-code" | "client_credentials" | "password"
        );
    if config.present() && known_grant {
        return AuthSetting::Set(Auth::OAuth2 {
            token_url: config.token_url,
            auth_url: config.auth_url,
            client_id: config.client_id,
            client_secret: config.client_secret,
            scopes: config.scopes,
            access_token: token,
            refresh_token: config.refresh_token,
            expires_at: config.expires_at,
            // Authorization code is the model's default grant.
            grant: match grant.to_ascii_lowercase().as_str() {
                "authorization_code" | "authorization-code" => String::new(),
                other => other.to_owned(),
            },
            // The model's empty placement is the Basic header; the
            // writer spells it out for Bruno, the reader folds it back.
            credentials_placement: match config.credentials_placement.as_str() {
                "basic_auth_header" => String::new(),
                _ => config.credentials_placement,
            },
            username: config.username,
            password: config.password,
        });
    }
    if token.is_empty() {
        warn_unsupported_auth(warnings, name, "oauth2");
        return AuthSetting::Set(Auth::None);
    }
    let prefix_keys = [
        "tokenHeaderPrefix",
        "token_header_prefix",
        "tokenPrefix",
        "token_prefix",
    ];
    let prefix = if prefix_keys
        .iter()
        .any(|key| field(nested, key).is_some() || field(value, key).is_some())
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
        "json" => Body::new(BodyType::Raw(RawBodyType::Json), body_text(&data)),
        "text" => Body::new(BodyType::Raw(RawBodyType::Text), body_text(&data)),
        "xml" => Body::new(BodyType::Raw(RawBodyType::Xml), body_text(&data)),
        "sparql" => Body {
            content_type: Some("application/sparql-query"),
            ..Body::new(BodyType::Raw(RawBodyType::Text), body_text(&data))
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
        "file" => {
            // OpenCollection: data is a list of {filePath, contentType,
            // selected} (or a plain path string in older files).
            let entry = match &data {
                Value::Array(entries) => entries
                    .iter()
                    .find(|e| e.get("selected").and_then(Value::as_bool) == Some(true))
                    .or_else(|| entries.first())
                    .cloned()
                    .unwrap_or(Value::Null),
                other => other.clone(),
            };
            let path = match &entry {
                Value::String(path) => path.clone(),
                _ => text_of(
                    field(&entry, "filePath")
                        .or_else(|| field(&entry, "path"))
                        .or_else(|| field(&entry, "value")),
                ),
            };
            Body {
                binary: yaml_binary_body(&data),
                file_name: path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned(),
                file_path: path,
                file_mime: text_of(
                    field(&entry, "contentType").or_else(|| field(&entry, "content-type")),
                ),
                file_tus: entry.get("tus").and_then(Value::as_bool) == Some(true),
                ..Body::new(BodyType::Binary, String::new())
            }
        }
        "binary" => Body {
            binary: yaml_binary_body(&data),
            ..Body::new(BodyType::Binary, String::new())
        },
        other => {
            warnings.push(format!(
                "\"{name}\" has a {other} body, which Nyawit API can't send, so it was imported without a body"
            ));
            Body::default()
        }
    }
}

/// A `file` body: Bruno writes a list of `{filePath, contentType,
/// selected}`; a single object of that shape reads the same.
fn yaml_binary_body(data: &Value) -> BinaryBody {
    let item = match data {
        Value::Array(items) => items
            .iter()
            .find(|item| item.get("selected").and_then(Value::as_bool) == Some(true))
            .or_else(|| items.first()),
        other => Some(other),
    };
    let Some(item) = item else {
        return BinaryBody::default();
    };
    let name = text_of(
        field(item, "filePath")
            .or_else(|| field(item, "fileName"))
            .or_else(|| field(item, "name")),
    );
    let mime = text_of(field(item, "contentType").or_else(|| field(item, "mimeType")));
    BinaryBody {
        file_name: (!name.is_empty()).then_some(name),
        data: None,
        mime_type: (!mime.is_empty()).then_some(mime),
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
pub fn slug(name: &str) -> String {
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

fn yaml_body_mode(req: &SavedRequest) -> &'static str {
    match req.body_type {
        BodyType::None => "none",
        BodyType::Raw(RawBodyType::Json) => "json",
        BodyType::Raw(RawBodyType::Xml) => "xml",
        // Bruno has no HTML/JavaScript body kind; they export as text
        // (their Content-Type header row, when set, keeps the wire type).
        // A text body whose Content-Type says SPARQL exports as that
        // Bruno body kind, which is how it most likely arrived.
        BodyType::Raw(_) => {
            let content_type = req
                .headers
                .iter()
                .find(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"))
                .map(|h| h.value.trim().to_ascii_lowercase());
            match content_type.as_deref() {
                Some("application/sparql-query") => "sparql",
                _ => "text",
            }
        }
        BodyType::GraphQL => "graphql",
        BodyType::Binary => "file",
        BodyType::FormData => "multipart-form",
        BodyType::UrlEncoded => "form-urlencoded",
    }
}

/// The URL as an `OpenCollection` item writes it, and the query rows beside
/// it: the rows hold the query, so the URL doesn't repeat it.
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
        "info": info_value(
            &collection.collection.name,
            None,
            None,
            &collection.collection.tags,
            &collection.collection.description,
        ),
        "items": yaml_items(&collection.groups, &collection.requests),
    });
    if let Some(docs) = docs_object(&collection.collection.docs) {
        root["docs"] = docs;
    }
    {
        // Credential-named collection variables blank like env secrets.
        let mut variables = collection.collection.variables.clone();
        if !options.include_secrets {
            for (name, value) in &mut variables {
                if is_credential_name(name) && is_secret_value(value) {
                    value.clear();
                }
            }
        }
        let mut defaults = collection.collection.defaults.clone();
        if !options.include_secrets {
            for name in variables
                .iter()
                .filter(|(_, v)| v.is_empty())
                .map(|(n, _)| n.clone())
                .collect::<Vec<_>>()
            {
                if collection
                    .collection
                    .variables
                    .get(&name)
                    .is_some_and(|v| !v.is_empty())
                {
                    defaults.secret_variables.entry(name).or_default();
                }
            }
            variables.retain(|name, _| {
                !defaults.secret_variables.contains_key(name)
                    || collection
                        .collection
                        .variables
                        .get(name)
                        .is_none_or(std::string::String::is_empty)
            });
        }
        defaults_into(
            &mut root,
            &defaults,
            &variables,
            &collection.collection.variable_descriptions,
        );
    }
    if !environments.is_empty() {
        root["config"] = json!({
            "environments": environments.iter().map(|env| {
                let mut entry = json!({
                    "name": env.name,
                    "variables": exported_variables(env, options).into_iter().map(|(name, value, secret)| {
                        let meta = env.var_meta.get(&name);
                        let is_secret = secret
                            || (meta.is_some_and(|m| m.secret) && !options.include_secrets);
                        let mut variable = if is_secret {
                            json!({ "name": name, "secret": true })
                        } else {
                            json!({ "name": name, "value": value.unwrap_or_default() })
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
                    }).collect::<Vec<_>>(),
                });
                if let Some(parent) = &env.extends {
                    entry["extends"] = json!(parent);
                }
                entry
            }).collect::<Vec<_>>(),
        });
    }
    serde_yaml_bw::to_string(&root).expect("plain data always serializes")
}

/// Collection/folder Settings defaults as Bruno YAML: headers/auth/vars in
/// `request`, scripts/assertions in `runtime`, and the settings Bruno has
/// no home for (presets, proxy, certificates, protobuf, secret names) in
/// `extensions.nyawit`, which Bruno ignores. Secret values never write.
#[allow(clippy::too_many_lines)] // one defaults document, section by section
pub fn defaults_into(
    owner: &mut Value,
    defaults: &CollectionDefaults,
    variables: &std::collections::BTreeMap<String, String>,
    descriptions: &std::collections::BTreeMap<String, String>,
) {
    let mut request = json!({});
    if !defaults.headers.is_empty() {
        request["headers"] = json!(yaml_rows(&defaults.headers));
    }
    if !defaults.auth.is_empty() {
        let mut probe = SavedRequest::new_in(String::new(), String::new());
        defaults.auth.apply_to(&mut probe);
        request["auth"] = yaml_auth_value(&probe);
    }
    let mut vars: Vec<Value> = variables
        .iter()
        .map(|(name, value)| {
            let mut row = json!({ "name": name, "value": value });
            if defaults.disabled_variables.contains(name) {
                row["enabled"] = json!(false);
            }
            if let Some(d) = descriptions.get(name) {
                row["description"] = json!(d);
            }
            row
        })
        .collect();
    for name in defaults.secret_variables.keys() {
        if !variables.contains_key(name) {
            let mut row = json!({ "name": name, "secret": true });
            if defaults.disabled_variables.contains(name) {
                row["enabled"] = json!(false);
            }
            vars.push(row);
        }
    }
    if !vars.is_empty() {
        request["variables"] = json!(vars);
    }
    if request.as_object().is_some_and(|o| !o.is_empty()) {
        // A folder whose defaults carry headers/variables but no
        // auth of its own still inherits auth from its parent:
        // replacing `request` wholesale used to drop the
        // `auth: inherit` the folder document started with.
        if defaults.auth.is_empty()
            && owner
                .get("request")
                .and_then(|r| r.get("auth"))
                .and_then(|a| a.as_str())
                == Some("inherit")
        {
            request["auth"] = json!("inherit");
        }
        owner["request"] = request;
    }
    let mut scripts = Vec::new();
    if !defaults.pre_request_script.is_empty() {
        scripts.push(json!({ "type": "before-request", "code": defaults.pre_request_script }));
    }
    if !defaults.test_script.is_empty() {
        scripts.push(json!({ "type": "tests", "code": defaults.test_script }));
    }
    let assertions: Vec<Value> = defaults
        .assertions
        .iter()
        .map(|a| {
            let mut row = json!({ "expression": a.expression, "operator": a.operator });
            if !a.value.is_empty() {
                row["value"] = json!(a.value);
            }
            if !a.enabled {
                row["disabled"] = json!(true);
            }
            row
        })
        .collect();
    if !scripts.is_empty() || !assertions.is_empty() {
        let mut runtime = json!({});
        if !scripts.is_empty() {
            runtime["scripts"] = json!(scripts);
        }
        if !assertions.is_empty() {
            runtime["assertions"] = json!(assertions);
        }
        owner["runtime"] = runtime;
    }
    let mut ext = json!({});
    for (key, value) in [
        ("presetMethod", &defaults.preset_method),
        ("presetUrl", &defaults.preset_url),
        ("presetBodyType", &defaults.preset_body_type),
        ("proxyMode", &defaults.proxy_mode),
        ("proxyUrl", &defaults.proxy_url),
        ("proxyNoProxy", &defaults.proxy_no_proxy),
        ("clientCertPath", &defaults.client_cert_path),
        ("clientKeyPath", &defaults.client_key_path),
        ("caCertPath", &defaults.ca_cert_path),
    ] {
        if !value.is_empty() {
            ext[key] = json!(value);
        }
    }
    if !defaults.proto_files.is_empty() {
        ext["protoFiles"] = json!(defaults.proto_files);
    }
    if !defaults.proto_import_dirs.is_empty() {
        ext["protoImportDirs"] = json!(defaults.proto_import_dirs);
    }
    if ext.as_object().is_some_and(|o| !o.is_empty()) {
        if owner.get("extensions").is_none() {
            owner["extensions"] = json!({});
        }
        owner["extensions"]["nyawit"] = ext;
    }
}

/// The inverse of [`defaults_into`] for one owner (collection root or
/// folder). Variables are returned inside the defaults; the collection
/// root's caller moves them to `Collection::variables`.
pub fn defaults_of(owner: &Value, warnings: &mut Vec<String>) -> CollectionDefaults {
    let request = field(owner, "request").cloned().unwrap_or(Value::Null);
    let mut defaults = CollectionDefaults {
        headers: rows(field(&request, "headers"))
            .iter()
            .map(|(k, v, e)| key_value(k, v, *e))
            .collect(),
        ..CollectionDefaults::default()
    };
    if let Some(auth) = field(&request, "auth") {
        let name = text_of(field(owner, "info").and_then(|i| field(i, "name")));
        if let Some(AuthSetting::Set(auth)) = yaml_auth(auth, &name, warnings) {
            let mut probe = SavedRequest::new_in(String::new(), String::new());
            auth.apply_to(&mut probe);
            defaults.auth = AuthDefaults::from_request(&probe);
        }
    }
    if let Some(Value::Array(vars)) = field(&request, "variables") {
        for row in vars {
            let name = text_of(field(row, "name").or_else(|| field(row, "key")));
            if name.is_empty() {
                continue;
            }
            if row.get("disabled").and_then(Value::as_bool) == Some(true)
                || row.get("enabled").and_then(Value::as_bool) == Some(false)
            {
                defaults.disabled_variables.insert(name.clone());
            }
            if row.get("secret").and_then(Value::as_bool) == Some(true) {
                defaults.secret_variables.entry(name).or_default();
            } else {
                defaults
                    .variables
                    .insert(name.clone(), text_of(field(row, "value")));
                let desc = text_of(field(row, "description"));
                if !desc.is_empty() {
                    defaults.variable_descriptions.insert(name, desc);
                }
            }
        }
    }
    // Scripts beside the defaults (`runtime.scripts`) or inside them.
    let mut importer = YamlImporter {
        collection_id: String::new(),
        warnings: Vec::new(),
        folder_variables: HashMap::new(),
    };
    for source in [owner, &request] {
        let (pre, post) = importer.scripts(source, "");
        if !pre.is_empty() && !defaults.pre_request_script.contains(&pre) {
            defaults.pre_request_script =
                join_scripts(&[defaults.pre_request_script.clone()], &pre);
        }
        if !post.is_empty() && !defaults.test_script.contains(&post) {
            defaults.test_script = join_scripts(&[defaults.test_script.clone()], &post);
        }
    }
    warnings.append(&mut importer.warnings);
    defaults.assertions = yaml_assertions(owner);
    if let Some(ext) = field(owner, "extensions").and_then(|e| field(e, "nyawit")) {
        let get = |k: &str| text_of(field(ext, k));
        defaults.preset_method = get("presetMethod");
        defaults.preset_url = get("presetUrl");
        defaults.preset_body_type = get("presetBodyType");
        defaults.proxy_mode = get("proxyMode");
        defaults.proxy_url = get("proxyUrl");
        defaults.proxy_no_proxy = get("proxyNoProxy");
        defaults.client_cert_path = get("clientCertPath");
        defaults.client_key_path = get("clientKeyPath");
        defaults.ca_cert_path = get("caCertPath");
        let list = |k: &str| {
            field(ext, k).and_then(Value::as_array).map_or_default(|a| {
                a.iter()
                    .map(|v| text_of(Some(v)))
                    .filter(|v| !v.is_empty())
                    .collect()
            })
        };
        defaults.proto_files = list("protoFiles");
        defaults.proto_import_dirs = list("protoImportDirs");
    }
    defaults.normalize();
    defaults
}

fn yaml_items(groups: &[ImportedGroup], requests: &[SavedRequest]) -> Vec<Value> {
    ordered(groups, requests)
        .into_iter()
        .map(|(seq, group, request)| match (group, request) {
            (Some(group), _) => {
                let mut item = json!({
                    "info": info_value(
                        group.label(),
                        Some("folder"),
                        Some(seq),
                        &group.tags,
                        &group.description,
                    ),
                    "items": yaml_items(&group.groups, &group.requests),
                });
                if let Some(docs) = docs_object(&group.docs) {
                    item["docs"] = docs;
                }
                defaults_into(
                    &mut item,
                    &group.defaults,
                    &group.defaults.variables,
                    &group.defaults.variable_descriptions,
                );
                if group.defaults.auth.is_empty() && item.get("request").is_none() {
                    item["request"] = json!({ "auth": "inherit" });
                }
                item
            }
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

#[allow(clippy::too_many_lines)]
fn yaml_auth_value(req: &SavedRequest) -> Value {
    // Bruno's writer omits empty fields; the reader defaults them.
    fn filled(pairs: &[(&str, &String)]) -> Value {
        let mut object = serde_json::Map::new();
        for (key, value) in pairs {
            if !value.is_empty() {
                object.insert((*key).to_owned(), json!(value));
            }
        }
        Value::Object(object)
    }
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
                ApiKeyLocation::Query => "query",
            },
        }),
        AuthType::Digest => {
            let mut auth = json!({ "type": "digest" });
            for (key, value) in [
                ("username", &req.digest_user),
                ("password", &req.digest_pass),
            ] {
                if !value.is_empty() {
                    auth[key] = json!(value);
                }
            }
            auth
        }
        AuthType::Ntlm => {
            let mut auth = json!({ "type": "ntlm" });
            for (key, value) in [
                ("username", &req.ntlm_user),
                ("password", &req.ntlm_pass),
                ("domain", &req.ntlm_domain),
            ] {
                if !value.is_empty() {
                    auth[key] = json!(value);
                }
            }
            auth
        }
        AuthType::AwsV4 => {
            let mut auth = json!({ "type": "awsv4" });
            for (key, value) in [
                ("accessKeyId", &req.aws_access_key_id),
                ("secretAccessKey", &req.aws_secret_access_key),
                ("sessionToken", &req.aws_session_token),
                ("service", &req.aws_service),
                ("region", &req.aws_region),
                ("profileName", &req.aws_profile_name),
            ] {
                if !value.is_empty() {
                    auth[key] = json!(value);
                }
            }
            auth
        }
        AuthType::OAuth1 => {
            let mut auth = json!({ "type": "oauth1" });
            for (key, value) in [
                ("consumerKey", &req.oauth1_consumer_key),
                ("consumerSecret", &req.oauth1_consumer_secret),
                ("accessToken", &req.oauth1_access_token),
                ("accessTokenSecret", &req.oauth1_access_token_secret),
                ("callbackUrl", &req.oauth1_callback_url),
                ("verifier", &req.oauth1_verifier),
                ("signatureMethod", &req.oauth1_signature_method),
                ("timestamp", &req.oauth1_timestamp),
                ("nonce", &req.oauth1_nonce),
                ("version", &req.oauth1_version),
                ("realm", &req.oauth1_realm),
                ("placement", &req.oauth1_placement),
            ] {
                if !value.is_empty() {
                    auth[key] = json!(value);
                }
            }
            if !req.oauth1_private_key.is_empty() {
                auth["privateKey"] = json!({
                    "type": if req.oauth1_private_key_type.is_empty() {
                        "text"
                    } else {
                        &req.oauth1_private_key_type
                    },
                    "value": req.oauth1_private_key,
                });
            }
            if req.oauth1_include_body_hash {
                auth["includeBodyHash"] = json!(true);
            }
            auth
        }
        AuthType::OAuth2 => {
            // Bruno's YAML shape: `flow` plus nested `credentials`
            // (and `resourceOwner` for the password grant). The saved
            // tokens ride along as extra keys Bruno ignores, so a
            // Nyawit round trip keeps them where they were typed.
            let flow = match req.oauth_grant.as_str() {
                "client_credentials" => "client_credentials",
                "password" => "resource_owner_password_credentials",
                _ => "authorization_code",
            };
            let mut auth = json!({ "type": "oauth2", "flow": flow });
            for (key, value) in [
                ("authorizationUrl", &req.oauth_auth_url),
                ("accessTokenUrl", &req.oauth_token_url),
                ("scope", &req.oauth_scopes),
            ] {
                if !value.is_empty() {
                    auth[key] = json!(value);
                }
            }
            // Bruno's reader leaves an absent placement empty, which
            // its sender treats as `body`; spell the default out so a
            // file we write sends credentials the way we do. The
            // tokenConfig/settings are what Bruno's writer emits and
            // its CLI needs to attach the fetched token at all.
            let placement = if req.oauth_credentials_placement.is_empty() {
                "basic_auth_header"
            } else {
                &req.oauth_credentials_placement
            };
            let mut credentials = filled(&[
                ("clientId", &req.oauth_client_id),
                ("clientSecret", &req.oauth_client_secret),
            ]);
            if let Some(object) = credentials.as_object_mut() {
                object.insert("placement".to_owned(), json!(placement));
            }
            auth["credentials"] = credentials;
            auth["tokenConfig"] = json!({
                "source": "access_token",
                "placement": { "header": "Bearer" },
            });
            if flow != "authorization_code" {
                auth["settings"] = json!({ "autoFetchToken": true });
            }
            if flow == "resource_owner_password_credentials" {
                let owner = filled(&[
                    ("username", &req.oauth_username),
                    ("password", &req.oauth_password),
                ]);
                if owner.as_object().is_some_and(|o| !o.is_empty()) {
                    auth["resourceOwner"] = owner;
                }
            }
            for (key, value) in [
                ("accessToken", &req.oauth_access_token),
                ("refreshToken", &req.oauth_refresh_token),
            ] {
                if !value.is_empty() {
                    auth[key] = json!(value);
                }
            }
            if let Some(expires_at) = req.oauth_expires_at {
                auth["expiresAt"] = json!(expires_at);
            }
            auth
        }
        AuthType::JwtUser => json!({
            "type": "jwt",
            "secret": req.jwt_secret,
            "subject": req.jwt_subject,
            "algorithm": req.jwt_algo,
        }),
        AuthType::None => json!({ "type": "none" }),
        AuthType::Cookie => json!({ "type": "none" }),
    }
}

fn yaml_body_value(req: &SavedRequest) -> Value {
    match req.body_type {
        BodyType::None => json!({ "type": "none" }),
        BodyType::Raw(_) => json!({ "type": yaml_body_mode(req), "data": req.body }),
        BodyType::GraphQL => {
            let variables: Value = serde_json::from_str(&req.graphql_variables)
                .unwrap_or_else(|_| json!(req.graphql_variables));
            json!({ "type": "graphql", "data": req.body, "variables": variables })
        }
        BodyType::FormData | BodyType::UrlEncoded => json!({
            "type": yaml_body_mode(req),
            "data": req.form_data_fields.iter().map(|field| {
                let mut row = if field.field_type == FormFieldType::File {
                    json!({
                        "name": field.key,
                        "value": field
                            .file_path
                            .clone()
                            .or_else(|| field.file_name.clone())
                            .unwrap_or_default(),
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
        BodyType::Binary => {
            // One file body: the streamed path when set, else the inline
            // file's name for the user to pick again.
            let path = if req.body_file_path.is_empty() {
                req.binary_body.file_name.clone().unwrap_or_default()
            } else {
                req.body_file_path.clone()
            };
            let mime = if req.body_file_mime.is_empty() {
                req.binary_body.mime_type.clone()
            } else {
                Some(req.body_file_mime.clone())
            };
            let mut item = json!({ "filePath": path, "selected": true });
            if let Some(mime) = mime {
                item["contentType"] = json!(mime);
            }
            if req.body_file_tus {
                item["tus"] = json!(true);
            }
            json!({ "type": "file", "data": [item] })
        }
    }
}

/// Bruno's saved response examples on a request, in the shape
/// `@usebruno/filestore` writes: name/description, the request as sent,
/// and the response (status, statusText, headers, body type + data).
fn yaml_examples(value: Option<&Value>) -> Vec<RequestExample> {
    let Some(Value::Array(examples)) = value else {
        return Vec::new();
    };
    examples
        .iter()
        .map(|example| {
            let request = field(example, "request").cloned().unwrap_or(Value::Null);
            let response = field(example, "response").cloned().unwrap_or(Value::Null);
            let body = field(&request, "body").cloned().unwrap_or(Value::Null);
            let response_body = field(&response, "body").cloned().unwrap_or(Value::Null);
            RequestExample {
                name: text_of(field(example, "name")),
                description: text_of(field(example, "description")),
                request: ExampleRequest {
                    method: HttpMethod::from_str(
                        &text_of(field(&request, "method")).to_ascii_uppercase(),
                    )
                    .unwrap_or(HttpMethod::Get),
                    url: text_of(field(&request, "url")),
                    headers: rows(field(&request, "headers"))
                        .iter()
                        .map(|(k, v, e)| key_value(k, v, *e))
                        .collect(),
                    params: rows(field(&request, "params"))
                        .iter()
                        .map(|(k, v, e)| key_value(k, v, *e))
                        .collect(),
                    body_type: body_type_of(&text_of(field(&body, "type"))),
                    body: text_of(field(&body, "data").or_else(|| field(&body, "content"))),
                },
                response: ExampleResponse {
                    status: field(&response, "status")
                        .and_then(Value::as_u64)
                        .and_then(|status| u16::try_from(status).ok())
                        .unwrap_or(200),
                    status_text: text_of(
                        field(&response, "statusText").or_else(|| field(&response, "status_text")),
                    ),
                    headers: rows(field(&response, "headers"))
                        .iter()
                        .map(|(k, v, e)| key_value(k, v, *e))
                        .collect(),
                    body_type: text_of(field(&response_body, "type")),
                    body: text_of(
                        field(&response_body, "data").or_else(|| field(&response_body, "content")),
                    ),
                },
            }
        })
        .collect()
}

fn body_type_of(name: &str) -> BodyType {
    match name.to_ascii_lowercase().as_str() {
        "json" => BodyType::Raw(RawBodyType::Json),
        "xml" => BodyType::Raw(RawBodyType::Xml),
        "graphql" => BodyType::GraphQL,
        "multipart-form" | "formdata" | "form" => BodyType::FormData,
        "form-urlencoded" => BodyType::UrlEncoded,
        "file" | "binary" => BodyType::Binary,
        "none" | "" => BodyType::None,
        _ => BodyType::Raw(RawBodyType::Text),
    }
}

fn body_type_name(body_type: BodyType) -> &'static str {
    match body_type {
        BodyType::None => "none",
        BodyType::Raw(RawBodyType::Json) => "json",
        BodyType::Raw(RawBodyType::Xml) => "xml",
        BodyType::Raw(_) => "text",
        BodyType::GraphQL => "graphql",
        BodyType::FormData => "multipart-form",
        BodyType::UrlEncoded => "form-urlencoded",
        BodyType::Binary => "file",
    }
}

/// Examples as Bruno writes them in the request file.
fn yaml_examples_value(examples: &[RequestExample]) -> Value {
    Value::Array(
        examples
            .iter()
            .map(|example| {
                let mut value = json!({ "name": example.name });
                if !example.description.is_empty() {
                    value["description"] = json!(example.description);
                }
                let mut request = json!({
                    "url": example.request.url,
                    "method": example.request.method.as_str(),
                });
                if !example.request.headers.is_empty() {
                    request["headers"] = Value::Array(yaml_rows(&example.request.headers));
                }
                if !example.request.params.is_empty() {
                    request["params"] = Value::Array(
                        example
                            .request
                            .params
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
                if example.request.body_type != BodyType::None || !example.request.body.is_empty() {
                    request["body"] = json!({
                        "type": body_type_name(example.request.body_type),
                        "data": example.request.body,
                    });
                }
                value["request"] = request;
                let mut response = json!({ "status": example.response.status });
                if !example.response.status_text.is_empty() {
                    response["statusText"] = json!(example.response.status_text);
                }
                if !example.response.headers.is_empty() {
                    response["headers"] = Value::Array(yaml_rows(&example.response.headers));
                }
                response["body"] = json!({
                    "type": if example.response.body_type.is_empty() {
                        "text"
                    } else {
                        example.response.body_type.as_str()
                    },
                    "data": example.response.body,
                });
                value["response"] = response;
                value
            })
            .collect(),
    )
}

pub(super) fn yaml_request(req: &SavedRequest, seq: i64) -> Value {
    let (url, params) = export_url(req);
    let mut http = json!({
        "method": req.method.as_str(),
        "url": url,
        "auth": yaml_auth_value(req),
    });
    let headers = export_headers(req);
    if !headers.is_empty() {
        http["headers"] = Value::Array(yaml_rows(&headers));
    }
    if req.body_type != BodyType::None {
        http["body"] = yaml_body_value(req);
    }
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

    let mut settings = json!({
        "encodeUrl": req.network.encode_url,
        "timeout": req.timeout_ms.unwrap_or(0),
        "followRedirects": req.network.follow_redirects,
        "maxRedirects": req.network.max_redirects,
        "forwardAuthorizationHeader": false,
    });
    if let Some(verify) = req.network.verify_tls {
        settings["verifyTls"] = json!(verify);
    }
    if let Some(proxy) = &req.network.proxy {
        settings["proxy"] = json!(proxy);
    }
    let mut item = json!({
        "info": info_value(&req.name, Some("http"), Some(seq), &req.tags, &req.description),
        "http": http,
        // Bruno writes the request settings at the top level, defaults
        // included; timeout 0 is the app-wide default.
        "settings": settings,
    });
    let mut scripts = Vec::new();
    if !req.pre_request_script.is_empty() {
        scripts.push(json!({ "type": "before-request", "code": req.pre_request_script }));
    }
    if !req.test_script.is_empty() {
        scripts.push(json!({ "type": "tests", "code": req.test_script }));
    }
    let assertions: Vec<Value> = req
        .assertions
        .iter()
        .map(|a| {
            let mut row = json!({ "expression": a.expression, "operator": a.operator });
            if !a.value.is_empty() {
                row["value"] = json!(a.value);
            }
            if !a.enabled {
                row["disabled"] = json!(true);
            }
            row
        })
        .collect();
    if !scripts.is_empty() || !assertions.is_empty() {
        let mut runtime = json!({});
        if !scripts.is_empty() {
            runtime["scripts"] = json!(scripts);
        }
        if !assertions.is_empty() {
            runtime["assertions"] = json!(assertions);
        }
        item["runtime"] = runtime;
    }
    if !req.examples.is_empty() {
        item["examples"] = yaml_examples_value(&req.examples);
    }
    if !req.docs.trim().is_empty() {
        item["docs"] = json!(req.docs);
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
    fn var_expressions_map_camel_case_fields_and_warn_when_untranslated() {
        let mut warnings = Vec::new();
        let value = |expression: &str, warnings: &mut Vec<String>| {
            var_value_script(
                &json!({"expression": expression}),
                "saved",
                "Login",
                warnings,
            )
        };
        assert_eq!(
            value("$res.statusText", &mut warnings),
            "response.status_text"
        );
        assert_eq!(
            value("res.responseTime", &mut warnings),
            "response.response_time_ms"
        );
        assert_eq!(
            value("$res.body.user.id", &mut warnings),
            "json_get(response.body, \"user.id\")"
        );
        assert!(warnings.is_empty(), "{warnings:?}");

        // An expression that is not a plain path is warned about and
        // carried verbatim, never silently read as a missing field.
        let carried = value("res.body.id + 1", &mut warnings);
        assert_eq!(carried, "res.body.id + 1");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("could not translate"), "{warnings:?}");
        assert!(warnings[0].contains("saved"), "{warnings:?}");
    }

    #[test]
    fn a_custom_method_and_file_body_round_trip_through_yaml() {
        let text = "\
info:
  name: Upload
  type: http
  seq: 1
http:
  method: PROPFIND
  url: https://x.io/files
  body:
    type: file
    data:
      - filePath: catalog.pdf
        contentType: application/pdf
        selected: true
";
        let outcome = import_yaml(text).expect("imports");
        let req = request(&outcome.collections[0], "Upload");
        assert_eq!(req.method.as_str(), "PROPFIND");
        assert!(req.method.is_custom());
        assert_eq!(req.body_type, BodyType::Binary);
        assert_eq!(req.binary_body.file_name.as_deref(), Some("catalog.pdf"));
        assert_eq!(
            req.binary_body.mime_type.as_deref(),
            Some("application/pdf")
        );
        // The bytes never enter the collection file.
        assert!(req.binary_body.data.is_none());

        let yaml = export_yaml(&outcome.collections[0], WITH_SECRETS);
        assert!(yaml.contains("method: PROPFIND"), "{yaml}");
        assert!(yaml.contains("type: file"), "{yaml}");
        assert!(yaml.contains("catalog.pdf"), "{yaml}");
        let again = import_yaml(&yaml).expect("re-imports");
        let req = request(&again.collections[0], "Upload");
        assert_eq!(req.method.as_str(), "PROPFIND");
        assert_eq!(req.body_type, BodyType::Binary);
        assert_eq!(req.binary_body.file_name.as_deref(), Some("catalog.pdf"));
    }

    #[test]
    fn a_tus_file_body_and_a_disabled_variable_survive_a_yaml_round_trip() {
        let text = "\
info:
  name: Upload
  type: http
  seq: 1
http:
  method: POST
  url: https://x.io/files
  body:
    type: file
    data:
      - filePath: big.bin
        selected: true
        tus: true
";
        let outcome = import_yaml(text).expect("imports");
        let req = request(&outcome.collections[0], "Upload");
        assert!(req.body_file_tus, "tus reads from the file body");
        let yaml = export_yaml(&outcome.collections[0], WITH_SECRETS);
        assert!(yaml.contains("tus: true"), "{yaml}");
        let again = import_yaml(&yaml).expect("re-imports");
        assert!(request(&again.collections[0], "Upload").body_file_tus);

        // A disabled collection variable keeps its value and its
        // disabled flag instead of coming back enabled.
        let root: Value = serde_json::json!({
            "request": { "variables": [
                { "name": "host", "value": "https://x.io" },
                { "name": "legacy", "value": "https://old.io", "enabled": false },
            ]},
        });
        let defaults = defaults_of(&root, &mut Vec::new());
        assert_eq!(defaults.variables["legacy"], "https://old.io");
        assert!(defaults.disabled_variables.contains("legacy"));
        assert!(!defaults.disabled_variables.contains("host"));
        let mut owner = serde_json::json!({});
        defaults_into(
            &mut owner,
            &defaults,
            &defaults.variables,
            &defaults.variable_descriptions,
        );
        let vars = owner["request"]["variables"].as_array().unwrap();
        let legacy = vars.iter().find(|v| v["name"] == "legacy").unwrap();
        assert_eq!(legacy["enabled"], serde_json::json!(false));
        let host = vars.iter().find(|v| v["name"] == "host").unwrap();
        assert!(host.get("enabled").is_none(), "{host}");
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
        assert_eq!(login.body_type, BodyType::UrlEncoded);
        assert_eq!(login.form_data_fields[0].value, "ada@example.com");

        let dev = outcome
            .environments
            .iter()
            .find(|env| env.name == "dev")
            .expect("dev environment");
        assert_eq!(dev.variables["baseUrl"], "https://dev.example.com");
        assert_eq!(dev.variables["token"], "");
        // Collection variables belong to the collection, not an
        // environment named after it.
        assert_eq!(ic.collection.variables["version"], "v2");
        assert_eq!(ic.groups[0].defaults.variables["pageSize"], "25");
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

    #[allow(clippy::too_many_lines)]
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
        assert_eq!(got.timeout_ms, want.timeout_ms, "{}", want.name);
        assert_eq!(got.oauth_token_url, want.oauth_token_url, "{}", want.name);
        assert_eq!(got.oauth_auth_url, want.oauth_auth_url, "{}", want.name);
        assert_eq!(got.oauth_client_id, want.oauth_client_id, "{}", want.name);
        assert_eq!(
            got.oauth_client_secret, want.oauth_client_secret,
            "{}",
            want.name
        );
        assert_eq!(got.oauth_scopes, want.oauth_scopes, "{}", want.name);
        assert_eq!(
            got.oauth_access_token, want.oauth_access_token,
            "{}",
            want.name
        );
        assert_eq!(
            got.oauth_refresh_token, want.oauth_refresh_token,
            "{}",
            want.name
        );
        assert_eq!(got.oauth_expires_at, want.oauth_expires_at, "{}", want.name);
        assert_eq!(got.jwt_secret, want.jwt_secret, "{}", want.name);
        assert_eq!(got.jwt_subject, want.jwt_subject, "{}", want.name);
        assert_eq!(got.jwt_algo, want.jwt_algo, "{}", want.name);
        assert_eq!(got.digest_user, want.digest_user, "{}", want.name);
        assert_eq!(got.digest_pass, want.digest_pass, "{}", want.name);
        assert_eq!(got.ntlm_user, want.ntlm_user, "{}", want.name);
        assert_eq!(got.ntlm_pass, want.ntlm_pass, "{}", want.name);
        assert_eq!(got.ntlm_domain, want.ntlm_domain, "{}", want.name);
        assert_eq!(
            got.aws_access_key_id, want.aws_access_key_id,
            "{}",
            want.name
        );
        assert_eq!(
            got.aws_secret_access_key, want.aws_secret_access_key,
            "{}",
            want.name
        );
        assert_eq!(
            got.aws_session_token, want.aws_session_token,
            "{}",
            want.name
        );
        assert_eq!(got.aws_service, want.aws_service, "{}", want.name);
        assert_eq!(got.aws_region, want.aws_region, "{}", want.name);
        assert_eq!(got.aws_profile_name, want.aws_profile_name, "{}", want.name);
        assert_eq!(
            got.oauth1_consumer_key, want.oauth1_consumer_key,
            "{}",
            want.name
        );
        assert_eq!(
            got.oauth1_consumer_secret, want.oauth1_consumer_secret,
            "{}",
            want.name
        );
        assert_eq!(
            got.oauth1_access_token, want.oauth1_access_token,
            "{}",
            want.name
        );
        assert_eq!(
            got.oauth1_access_token_secret, want.oauth1_access_token_secret,
            "{}",
            want.name
        );
        assert_eq!(
            got.oauth1_callback_url, want.oauth1_callback_url,
            "{}",
            want.name
        );
        assert_eq!(got.oauth1_verifier, want.oauth1_verifier, "{}", want.name);
        assert_eq!(
            got.oauth1_signature_method, want.oauth1_signature_method,
            "{}",
            want.name
        );
        assert_eq!(
            got.oauth1_private_key, want.oauth1_private_key,
            "{}",
            want.name
        );
        assert_eq!(
            got.oauth1_private_key_type, want.oauth1_private_key_type,
            "{}",
            want.name
        );
        assert_eq!(got.oauth1_timestamp, want.oauth1_timestamp, "{}", want.name);
        assert_eq!(got.oauth1_nonce, want.oauth1_nonce, "{}", want.name);
        assert_eq!(got.oauth1_version, want.oauth1_version, "{}", want.name);
        assert_eq!(got.oauth1_realm, want.oauth1_realm, "{}", want.name);
        assert_eq!(got.oauth1_placement, want.oauth1_placement, "{}", want.name);
        assert_eq!(
            got.oauth1_include_body_hash, want.oauth1_include_body_hash,
            "{}",
            want.name
        );
        assert_eq!(got.oauth_grant, want.oauth_grant, "{}", want.name);
        assert_eq!(
            got.oauth_credentials_placement, want.oauth_credentials_placement,
            "{}",
            want.name
        );
        assert_eq!(got.oauth_username, want.oauth_username, "{}", want.name);
        assert_eq!(got.oauth_password, want.oauth_password, "{}", want.name);
    }

    #[test]
    fn scripts_and_assertions_round_trip_through_yaml() {
        let mut req = SavedRequest::new_in("c".into(), "Ping".into());
        req.url = "https://x.io/ping".into();
        req.pre_request_script = "bru.setVar('a', 1);".into();
        req.test_script = "test('ok', () => expect(res.status).to.equal(200));".into();
        req.assertions = vec![
            Assertion::new("res.status".into(), "eq".into(), "200".into()),
            Assertion::new("res.body.ok".into(), "isTruthy".into(), String::new()),
            Assertion {
                enabled: false,
                ..Assertion::new("res.status".into(), "eq".into(), "500".into())
            },
        ];
        let collection = ImportedCollection {
            collection: Collection::new("C".into()),
            requests: vec![req.clone()],
            groups: Vec::new(),
        };
        let text = export_yaml(&collection, WITH_SECRETS);
        assert!(text.contains("assertions:"), "{text}");
        let outcome = import_yaml(&text).expect("imports");
        let back = &outcome.collections[0].requests[0];
        assert_eq!(back.pre_request_script, req.pre_request_script);
        assert_eq!(back.test_script, req.test_script);
        assert_eq!(back.assertions, req.assertions);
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
    #[allow(clippy::too_many_lines)]
    fn a_fidelity_bundle_warns_about_what_it_cant_store_and_round_trips() {
        let outcome = import_yaml(&fixture("bruno-fidelity.yml")).expect("imports");
        let ic = &outcome.collections[0];
        let warnings = outcome.warnings.join("\n");
        {
            let expected = "OAuth 2.0";
            assert!(warnings.contains(expected), "{expected}:\n{warnings}");
        }
        // Default settings on First pass silently.
        assert!(
            !warnings.contains("\"First\" has request settings"),
            "{warnings}"
        );
        // A non-default timeout is stored, not warned about; Bruno's
        // `timeout: 0` is the app-wide default (`None`).
        assert!(
            !warnings.contains("timeout: 5000"),
            "timeout is stored now:\n{warnings}"
        );
        assert_eq!(request(ic, "Nested Basic").timeout_ms, Some(5000));
        // Network settings are stored now, not warned about.
        assert!(!warnings.contains("followRedirects"), "{warnings}");
        assert!(!request(ic, "Nested Basic").network.follow_redirects);
        assert!(!request(ic, "Nested Basic").network.encode_url);
        // Saved response examples are stored now, not warned about.
        let examples = &request(ic, "Nested Basic").examples;
        assert_eq!(examples.len(), 1);
        assert_eq!(examples[0].name, "ok");
        assert_eq!(examples[0].response.status, 200);
        assert_eq!(request(ic, "First").timeout_ms, None);
        // Docs/tags/description have a home now: stored, not warned.
        assert_eq!(ic.collection.tags, ["audit"]);
        assert_eq!(
            ic.collection.description,
            "Collection description that cannot be stored."
        );
        assert_eq!(ic.groups[0].tags, ["folder-tag"]);
        assert_eq!(request(ic, "Nested Basic").tags, ["nested"]);
        assert_eq!(request(ic, "Nested Basic").docs, "Nested documentation.");
        assert!(!warnings.contains("tags ("), "{warnings}");
        assert!(!warnings.contains("documentation"), "{warnings}");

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
        assert_eq!(nested.body_type, BodyType::Raw(RawBodyType::Xml));
        assert_eq!(nested.body, "<note>hi</note>");
        // The Content-Type is the raw type now, not a header row.
        assert!(
            !rows(&nested.headers)
                .iter()
                .any(|(k, _, _)| *k == "Content-Type"),
            "{:?}",
            nested.headers
        );
        assert!(
            nested
                .pre_request_script
                .contains("set_var(\"tenant\", \"acme\");")
        );
        assert!(nested.pre_request_script.contains("collectionPre();"));
        assert!(nested.pre_request_script.contains("folderPre();"));
        assert!(!nested.pre_request_script.contains("SHOULD_NOT_APPEAR"));
        assert!(
            nested
                .test_script
                .contains("set_var(\"userId\", json_get(response.body, \"id\"));")
        );
        assert!(
            nested
                .test_script
                .contains("set_env(\"savedToken\", json_get(response.body, \"token\"));")
        );
        assert_eq!(
            nested.assertions,
            [Assertion {
                expression: "res.status".into(),
                operator: "eq".into(),
                value: "200".into(),
                enabled: true,
            }]
        );

        let digest = request(ic, "Digest File");
        assert_eq!(digest.auth_type, AuthType::Digest);
        assert_eq!(digest.digest_user, "digest-user");
        assert_eq!(digest.digest_pass, "{{digestPass}}");
        assert_eq!(digest.body_type, BodyType::Binary);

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
        assert_eq!(ic.collection.variables["version"], "v9");
        assert_eq!(ic.groups[0].defaults.variables["folderVar"], "folder-value");

        // YAML round trip: everything the domain holds survives, cookie auth
        // travels as a Cookie header (Bruno has no cookie auth mode), and
        // the interleaved seq order is kept.
        let text = export_yaml_with_environments(ic, &outcome.environments, WITH_SECRETS);
        assert!(text.contains("type: xml"), "{text}");
        assert!(text.contains("type: sparql"), "{text}");
        let back = import_yaml(&text).expect("export imports");
        let back_ic = &back.collections[0];
        assert_eq!(back_ic.groups[0].sort_order, 1);
        assert_eq!(back_ic.collection.tags, ["audit"]);
        assert_eq!(back_ic.groups[0].tags, ["folder-tag"]);
        assert_eq!(request(back_ic, "Nested Basic").tags, ["nested"]);
        assert_eq!(
            request(back_ic, "Nested Basic").docs,
            "Nested documentation."
        );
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
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn enterprise_auth_reads_bruno_yaml_and_round_trips() {
        // The shapes Bruno 4.4's filestore writes, observed from its
        // own mapping: flat fields for digest/ntlm/awsv4/oauth1, and
        // `flow` + nested `credentials` for oauth2.
        let text = "\
opencollection: 1.0.0
info:
  name: Enterprise
items:
  - info:
      name: Digest Req
      type: http
      seq: 1
    http:
      method: GET
      url: https://x.io/digest
      auth:
        type: digest
        username: \"{{digestUser}}\"
        password: \"{{digestPass}}\"
  - info:
      name: NTLM Req
      type: http
      seq: 2
    http:
      method: GET
      url: https://x.io/ntlm
      auth:
        type: ntlm
        username: nu
        password: np
        domain: CORP
  - info:
      name: AWS Req
      type: http
      seq: 3
    http:
      method: GET
      url: https://x.io/aws
      auth:
        type: awsv4
        accessKeyId: AKID
        secretAccessKey: awssecret
        sessionToken: awstoken
        service: execute-api
        region: eu-west-1
        profileName: work
  - info:
      name: OAuth1 Req
      type: http
      seq: 4
    http:
      method: GET
      url: https://x.io/oauth1
      auth:
        type: oauth1
        consumerKey: ck
        consumerSecret: cs
        accessToken: o1tok
        accessTokenSecret: o1secret
        callbackUrl: https://app/cb
        verifier: ver
        signatureMethod: HMAC-SHA256
        privateKey:
          type: text
          value: pk
        timestamp: '123'
        nonce: nn
        version: '1.0'
        realm: realm
        placement: query
        includeBodyHash: true
  - info:
      name: CC Req
      type: http
      seq: 5
    http:
      method: GET
      url: https://x.io/cc
      auth:
        type: oauth2
        flow: client_credentials
        accessTokenUrl: https://idp/token
        credentials:
          clientId: cid
          clientSecret: csecret
          placement: body
        scope: read write
  - info:
      name: Password Req
      type: http
      seq: 6
    http:
      method: GET
      url: https://x.io/pw
      auth:
        type: oauth2
        flow: resource_owner_password_credentials
        accessTokenUrl: https://idp/token
        credentials:
          clientId: cid
          clientSecret: csecret
        resourceOwner:
          username: owner
          password: ownerpass
        scope: read
";
        let outcome = import_yaml(text).expect("imports");
        assert!(
            !outcome.warnings.iter().any(|w| w.contains("can't send")),
            "{:?}",
            outcome.warnings
        );
        let ic = &outcome.collections[0];
        let digest = request(ic, "Digest Req");
        assert_eq!(digest.auth_type, AuthType::Digest);
        assert_eq!(digest.digest_user, "{{digestUser}}");
        assert_eq!(digest.digest_pass, "{{digestPass}}");
        let ntlm = request(ic, "NTLM Req");
        assert_eq!(ntlm.auth_type, AuthType::Ntlm);
        assert_eq!(ntlm.ntlm_domain, "CORP");
        let aws = request(ic, "AWS Req");
        assert_eq!(aws.auth_type, AuthType::AwsV4);
        assert_eq!(aws.aws_access_key_id, "AKID");
        assert_eq!(aws.aws_profile_name, "work");
        let oauth1 = request(ic, "OAuth1 Req");
        assert_eq!(oauth1.auth_type, AuthType::OAuth1);
        assert_eq!(oauth1.oauth1_consumer_key, "ck");
        assert_eq!(oauth1.oauth1_private_key, "pk");
        assert_eq!(oauth1.oauth1_private_key_type, "text");
        assert!(oauth1.oauth1_include_body_hash);
        let cc = request(ic, "CC Req");
        assert_eq!(cc.auth_type, AuthType::OAuth2);
        assert_eq!(cc.oauth_grant, "client_credentials");
        assert_eq!(cc.oauth_token_url, "https://idp/token");
        assert_eq!(cc.oauth_client_id, "cid");
        assert_eq!(cc.oauth_credentials_placement, "body");
        let pw = request(ic, "Password Req");
        assert_eq!(pw.oauth_grant, "password");
        assert_eq!(pw.oauth_username, "owner");
        assert_eq!(pw.oauth_password, "ownerpass");

        // And back out: Bruno's shapes again, every field kept.
        let exported = export_yaml_with_environments(ic, &[], WITH_SECRETS);
        for needle in [
            "type: digest",
            "type: ntlm",
            "type: awsv4",
            "type: oauth1",
            "flow: client_credentials",
            "flow: resource_owner_password_credentials",
            "credentials:",
            "resourceOwner:",
        ] {
            assert!(exported.contains(needle), "{needle} in:\n{exported}");
        }
        let back = import_yaml(&exported).expect("export imports");
        let back_ic = &back.collections[0];
        for want in ic.all_requests() {
            assert_same_request(want, request(back_ic, &want.name));
        }
    }

    #[test]
    fn unsupported_auth_and_oauth_prefixes_map_with_warnings() {
        for (kind, want) in [
            ("digest", AuthType::Digest),
            ("ntlm", AuthType::Ntlm),
            ("awsv4", AuthType::AwsV4),
            ("oauth1", AuthType::OAuth1),
        ] {
            let text = format!(
                "info:\n  name: X\n  type: http\n  seq: 1\nhttp:\n  method: GET\n  url: https://x.io\n  auth:\n    type: {kind}\n    username: u\n"
            );
            let outcome = import_yaml(&text).expect("imports");
            assert_eq!(
                request(&outcome.collections[0], "X").auth_type,
                want,
                "{kind}"
            );
            assert!(
                !outcome.warnings.iter().any(|w| w.contains("can't send")),
                "{kind}: {:?}",
                outcome.warnings
            );
        }
        for kind in ["wsse", "akamai-edgegrid"] {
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

        let kept = export_yaml_with_environments(ic, &outcome.environments, WITH_SECRETS);
        assert!(kept.contains("hunter2"), "{kept}");
        assert!(kept.contains("s3cret"), "{kept}");
    }

    fn saved(name: &str) -> SavedRequest {
        let mut req = SavedRequest::new_in("col-test".to_owned(), name.to_owned());
        req.url = "https://x.io/ping".to_owned();
        req
    }

    #[test]
    fn oauth2_config_and_jwt_round_trip_through_yaml() {
        let mut oauth = saved("OAuth");
        oauth.auth_type = AuthType::OAuth2;
        oauth.oauth_auth_url = "https://x.io/authorize".to_owned();
        oauth.oauth_token_url = "https://x.io/token".to_owned();
        oauth.oauth_client_id = "cid".to_owned();
        oauth.oauth_client_secret = "csecret".to_owned();
        oauth.oauth_scopes = "read write".to_owned();
        oauth.oauth_access_token = "at".to_owned();
        oauth.oauth_refresh_token = "rt".to_owned();
        oauth.oauth_expires_at = Some(1_900_000_000);
        oauth.timeout_ms = Some(12_345);

        let mut jwt = saved("Jwt");
        jwt.sort_order = 1;
        jwt.auth_type = AuthType::JwtUser;
        jwt.jwt_secret = "shh".to_owned();
        jwt.jwt_subject = "ada".to_owned();
        jwt.jwt_algo = "HS256".to_owned();

        let ic = ImportedCollection {
            collection: Collection {
                id: "col-test".to_owned(),
                name: "Round Trip".to_owned(),
                created_at: 0,
                source: None,
                variables: std::collections::BTreeMap::new(),
                variable_descriptions: std::collections::BTreeMap::new(),
                docs: String::new(),
                description: String::new(),
                tags: Vec::new(),
                defaults: Default::default(),
            },
            requests: vec![oauth, jwt],
            groups: Vec::new(),
        };
        let text = export_yaml_with_environments(&ic, &[], WITH_SECRETS);
        let back = import_yaml(&text).expect("export imports");
        let back_ic = &back.collections[0];
        for want in ic.all_requests() {
            assert_same_request(want, request(back_ic, &want.name));
        }
        assert!(
            back.warnings.is_empty(),
            "nothing was lost silently: {:?}",
            back.warnings
        );
    }

    #[test]
    fn oauth2_config_without_a_token_and_jwt_import_as_their_auth() {
        let text = "\
info:
  name: Needs Login
  type: http
  seq: 1
http:
  method: GET
  url: https://x.io
  auth:
    type: oauth2
    authorizationUrl: https://x.io/authorize
    accessTokenUrl: https://x.io/token
    clientId: cid
    scope: read
";
        let outcome = import_yaml(text).expect("imports");
        let req = request(&outcome.collections[0], "Needs Login");
        assert_eq!(req.auth_type, AuthType::OAuth2);
        assert_eq!(req.oauth_auth_url, "https://x.io/authorize");
        assert_eq!(req.oauth_token_url, "https://x.io/token");
        assert_eq!(req.oauth_client_id, "cid");
        assert_eq!(req.oauth_scopes, "read");
        assert!(req.oauth_access_token.is_empty());
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);

        let text = "\
info:
  name: Signed
  type: http
  seq: 1
http:
  method: GET
  url: https://x.io
  auth:
    type: jwt
    secret: shh
    subject: ada
";
        let outcome = import_yaml(text).expect("imports");
        let req = request(&outcome.collections[0], "Signed");
        assert_eq!(req.auth_type, AuthType::JwtUser);
        assert_eq!(req.jwt_secret, "shh");
        assert_eq!(req.jwt_subject, "ada");
        assert_eq!(req.jwt_algo, "HS256");

        let text = text.replace("subject: ada", "algorithm: RS256\n    subject: ada");
        let outcome = import_yaml(&text).expect("imports");
        let req = request(&outcome.collections[0], "Signed");
        assert_eq!(req.auth_type, AuthType::None, "RS256 cannot be sent");
        assert!(
            outcome.warnings.iter().any(|w| w.contains("JWT auth")),
            "{:?}",
            outcome.warnings
        );
    }
}
