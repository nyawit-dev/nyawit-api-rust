//! Bruno's legacy `.bru` DSL, read-only.
//!
//! Bruno is leaving `.bru` for `OpenCollection` YAML, and so is Nyawit
//! API: nothing here writes `.bru`. A collection folder Bruno wrote in
//! the old format still opens — requests, folders, `collection.bru`
//! defaults and `environments/*.bru` — and the next save rewrites the
//! folder as YAML (see `nyawit_store::collection_folder`), which is the
//! migration Bruno itself offers. Identity is the file's place in the
//! tree, exactly as in Bruno: `.bru` files carry no id, only
//! `meta { name, type, seq }`.
//!
//! The grammar is blocks: `name { … }`, `name:qualifier { … }`, and
//! dictionary rows `key: value` inside them (`~key` is a disabled row).
//! Body, script, test and docs blocks hold raw text, taken verbatim by
//! brace counting that ignores braces inside quotes.

use std::collections::HashMap;

use nyawit_core::domain::{
    collection::{
        Assertion, Collection, ExampleRequest, ExampleResponse, RequestExample, SavedRequest,
    },
    environment::{AppEnvironment, EnvVarMeta},
    group::ImportedCollection,
    request::{
        ApiKeyLocation, AuthType, BinaryBody, BodyType, FormField, FormFieldType, HttpMethod,
        KeyValue, RawBodyType, reconcile_url_params,
    },
};

use super::bruno::network_of;
use super::{Confidence, ImportOutcome};

/// One parsed block: its full name (`body:json`) and raw inner text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub text: String,
}

/// Splits `.bru` text into its top-level blocks, in file order. Text
/// outside blocks (comments, stray lines) is skipped, as Bruno's own
/// parser tolerates it.
pub fn parse_blocks(text: &str) -> Vec<Block> {
    let bytes = text.as_bytes();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        // A block starts with a name at the start of a line (allowing
        // indentation): letters, digits, `-`, `_` and `:` qualifiers,
        // then `{` or `[` (the `vars:secret [ … ]` list form).
        let line_start = i == 0 || bytes[i - 1] == b'\n';
        if line_start {
            let mut j = i;
            while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            let name_start = j;
            while j < bytes.len()
                && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'-' | b'_' | b':'))
            {
                j += 1;
            }
            if j > name_start {
                let name = &text[name_start..j];
                let mut k = j;
                while k < bytes.len() && matches!(bytes[k], b' ' | b'\t') {
                    k += 1;
                }
                if k < bytes.len() && matches!(bytes[k], b'{' | b'[') {
                    let (close, end) = if bytes[k] == b'{' {
                        (b'}', matching(text, k, b'{', b'}'))
                    } else {
                        (b']', matching(text, k, b'[', b']'))
                    };
                    if let Some(end) = end {
                        blocks.push(Block {
                            name: name.to_owned(),
                            text: text[k + 1..end].to_owned(),
                        });
                        i = end + 1;
                        let _ = close;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    blocks
}

/// The index of the bracket matching the one at `open`, counting nested
/// pairs and ignoring brackets inside single, double and backtick
/// quotes (with `\` escapes), so JSON bodies and scripts survive.
fn matching(text: &str, open: usize, left: u8, right: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = open;
    while i < bytes.len() {
        let byte = bytes[i];
        match quote {
            Some(q) => {
                if byte == b'\\' {
                    i += 1;
                } else if byte == q {
                    quote = None;
                }
            }
            None => {
                if matches!(byte, b'\'' | b'"' | b'`') {
                    quote = Some(byte);
                } else if byte == left {
                    depth += 1;
                } else if byte == right {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
            }
        }
        i += 1;
    }
    None
}

/// Dictionary rows of a block: `(key, value, enabled)`. The key runs to
/// the first `:`, so URL values keep their colons; a leading `~` marks
/// the row disabled, as Bruno writes it.
pub fn dictionary(text: &str) -> Vec<(String, String, bool)> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (enabled, line) = match line.strip_prefix('~') {
            Some(rest) => (false, rest.trim_start()),
            None => (true, line),
        };
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        rows.push((key.to_owned(), value.trim().to_owned(), enabled));
    }
    rows
}

/// One dictionary value by key, when present and enabled.
fn dict_get<'a>(rows: &'a [(String, String, bool)], key: &str) -> Option<&'a str> {
    rows.iter()
        .find(|(k, _, enabled)| *enabled && k == key)
        .map(|(_, value, _)| value.as_str())
}

/// Raw block text as Bruno stores it: the common indentation of the
/// non-empty lines removed, leading/trailing blank lines dropped.
fn dedent(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let indent_chars = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.chars().take_while(|c| c.is_whitespace()).count())
        .min()
        .unwrap_or(0);
    let mut out: Vec<String> = lines
        .iter()
        .map(|line| {
            let cut = line
                .char_indices()
                .nth(indent_chars)
                .map_or(line.len(), |(idx, _)| idx);
            if line[..cut].chars().all(char::is_whitespace) {
                line[cut..].to_owned()
            } else {
                line.trim_start().to_owned()
            }
        })
        .collect();
    while out.first().is_some_and(|line| line.trim().is_empty()) {
        out.remove(0);
    }
    while out.last().is_some_and(|line| line.trim().is_empty()) {
        out.pop();
    }
    out.join("\n")
}

fn key_value(key: &str, value: &str, enabled: bool) -> KeyValue {
    KeyValue {
        id: uuid::Uuid::new_v4().to_string(),
        key: key.to_owned(),
        value: value.to_owned(),
        enabled,
    }
}

/// What a `collection.bru` / `folder.bru` hands down to the requests
/// under it: headers, auth, variables and scripts, Bruno's inheritance.
#[derive(Debug, Clone, Default)]
pub struct Defaults {
    pub headers: Vec<KeyValue>,
    pub auth: Option<AuthSetting>,
    pub variables: Vec<(String, String)>,
    pub pre_scripts: Vec<String>,
    pub post_scripts: Vec<String>,
    /// The folder/collection's own docs, description and tags
    /// (`docs {}` block, `meta` rows) — not inherited by requests,
    /// except tags, which Bruno's runner/docs filter inherits.
    pub docs: String,
    pub description: String,
    pub tags: Vec<String>,
}

/// An auth block's verdict: set this auth, or inherit the parent's.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)] // transient import value
pub enum AuthSetting {
    Set(Auth),
    Inherit,
}

/// An auth scheme Nyawit API can send, resolved from an `auth:*` block.
#[derive(Debug, Clone)]
pub enum Auth {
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
    OAuth2 {
        token_url: String,
        auth_url: String,
        client_id: String,
        client_secret: String,
        scopes: String,
        access_token: String,
        refresh_token: String,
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
}

impl Auth {
    #[allow(clippy::too_many_lines)]
    pub fn apply_to(self, req: &mut SavedRequest) {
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
            Self::OAuth2 {
                token_url,
                auth_url,
                client_id,
                client_secret,
                scopes,
                access_token,
                refresh_token,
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
                req.oauth_grant = grant;
                req.oauth_credentials_placement = credentials_placement;
                req.oauth_username = username;
                req.oauth_password = password;
                req.auth_type = AuthType::OAuth2;
            }
            Self::Digest { user, pass } => {
                req.digest_user = user;
                req.digest_pass = pass;
                req.auth_type = AuthType::Digest;
            }
            Self::Ntlm { user, pass, domain } => {
                req.ntlm_user = user;
                req.ntlm_pass = pass;
                req.ntlm_domain = domain;
                req.auth_type = AuthType::Ntlm;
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
                req.auth_type = AuthType::AwsV4;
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
                req.auth_type = AuthType::OAuth1;
            }
        }
    }
}

/// The `auth:*` block among `blocks`, resolved. `declared` is the
/// `auth:` row of the method block (`inherit`, `bearer`, …); warnings
/// name schemes Nyawit API can't send, as the YAML importer does.
#[allow(clippy::too_many_lines)]
fn auth_of(
    blocks: &[Block],
    declared: Option<&str>,
    name: &str,
    warnings: &mut Vec<String>,
) -> Option<AuthSetting> {
    match declared {
        Some("inherit") => return Some(AuthSetting::Inherit),
        Some("none") | None if blocks.iter().all(|b| !b.name.starts_with("auth:")) => {
            return declared.map(|_| AuthSetting::Set(Auth::None));
        }
        _ => {}
    }
    if let Some(block) = blocks.iter().find(|b| b.name.starts_with("auth:")) {
        let rows = dictionary(&block.text);
        let get = |key: &str| dict_get(&rows, key).unwrap_or_default().to_owned();
        let auth = match block.name.as_str() {
            "auth:bearer" => Auth::Bearer(get("token")),
            "auth:basic" => Auth::Basic {
                user: get("username"),
                pass: get("password"),
            },
            "auth:apikey" => Auth::ApiKey {
                name: get("key"),
                value: get("value"),
                location: if get("placement") == "queryparams" {
                    ApiKeyLocation::Query
                } else {
                    ApiKeyLocation::Header
                },
            },
            "auth:digest" => Auth::Digest {
                user: get("username"),
                pass: get("password"),
            },
            "auth:ntlm" => Auth::Ntlm {
                user: get("username"),
                pass: get("password"),
                domain: get("domain"),
            },
            "auth:awsv4" => Auth::AwsV4 {
                access_key_id: get("accessKeyId"),
                secret_access_key: get("secretAccessKey"),
                session_token: get("sessionToken"),
                service: get("service"),
                region: get("region"),
                profile_name: get("profileName"),
            },
            "auth:oauth1" => {
                let private_key = get("private_key");
                let (private_key, private_key_type) = match private_key
                    .strip_prefix("@file(")
                    .and_then(|v| v.strip_suffix(')'))
                {
                    Some(path) => (path.to_owned(), "file".to_owned()),
                    None => (private_key, "text".to_owned()),
                };
                Auth::OAuth1 {
                    consumer_key: get("consumer_key"),
                    consumer_secret: get("consumer_secret"),
                    access_token: get("access_token"),
                    access_token_secret: get("token_secret"),
                    callback_url: get("callback_url"),
                    verifier: get("verifier"),
                    signature_method: get("signature_method"),
                    private_key,
                    private_key_type,
                    timestamp: get("timestamp"),
                    nonce: get("nonce"),
                    version: get("version"),
                    realm: get("realm"),
                    placement: get("placement"),
                    include_body_hash: get("include_body_hash") == "true",
                }
            }
            "auth:oauth2" => {
                // Bruno's .bru reader defaults credentials_placement
                // to `body` when the row is absent or empty.
                let placement = get("credentials_placement");
                Auth::OAuth2 {
                    token_url: get("access_token_url"),
                    auth_url: get("authorization_url"),
                    client_id: get("client_id"),
                    client_secret: get("client_secret"),
                    scopes: get("scope"),
                    access_token: get("access_token"),
                    refresh_token: get("refresh_token"),
                    grant: match get("grant_type").as_str() {
                        "authorization_code" => String::new(),
                        other => other.to_owned(),
                    },
                    credentials_placement: if placement.is_empty() {
                        "body".to_owned()
                    } else {
                        placement
                    },
                    username: get("username"),
                    password: get("password"),
                }
            }
            other => {
                let kind = other.trim_start_matches("auth:");
                warnings.push(format!(
                    "\"{name}\" uses {kind} auth, which Nyawit API can't send, so it was imported without auth"
                ));
                return Some(AuthSetting::Set(Auth::None));
            }
        };
        return Some(AuthSetting::Set(auth));
    }
    None
}

/// Bruno's assertion operators, as an `assert` block's value starts with.
fn is_assertion_operator(word: &str) -> bool {
    matches!(
        word,
        "eq" | "neq"
            | "gt"
            | "gte"
            | "lt"
            | "lte"
            | "in"
            | "notIn"
            | "contains"
            | "notContains"
            | "length"
            | "matches"
            | "notMatches"
            | "startsWith"
            | "endsWith"
            | "between"
            | "isEmpty"
            | "isNotEmpty"
            | "isNull"
            | "isUndefined"
            | "isDefined"
            | "isTruthy"
            | "isFalsy"
            | "isJson"
            | "isNumber"
            | "isString"
            | "isBoolean"
            | "isArray"
    )
}

fn scripts_of(blocks: &[Block]) -> (String, String) {
    let mut pre = String::new();
    let mut post = String::new();
    for block in blocks {
        match block.name.as_str() {
            "script:pre-request" => pre = dedent(&block.text),
            "script:post-response" => post = dedent(&block.text),
            "tests" => {
                let tests = dedent(&block.text);
                if !tests.is_empty() {
                    if !post.is_empty() {
                        post.push('\n');
                    }
                    post.push_str(&tests);
                }
            }
            _ => {}
        }
    }
    (pre, post)
}

/// `vars:pre-request` / `vars:post-response` rows as the script that
/// sets them, mirroring the YAML importer's `runtime.variables`.
fn vars_script(blocks: &[Block], block_name: &str) -> String {
    let mut lines = Vec::new();
    for block in blocks.iter().filter(|b| b.name == block_name) {
        for (key, value, enabled) in dictionary(&block.text) {
            if enabled {
                let key = serde_json::to_string(&key).unwrap_or_else(|_| "\"\"".to_owned());
                let value = serde_json::to_string(&value).unwrap_or_else(|_| "\"\"".to_owned());
                lines.push(format!("bru.setVar({key}, {value});"));
            }
        }
    }
    lines.join("\n")
}

fn join_scripts(parts: &[String], own: &str) -> String {
    let mut all: Vec<&str> = parts
        .iter()
        .map(String::as_str)
        .filter(|part| !part.trim().is_empty())
        .collect();
    if !own.trim().is_empty() {
        all.push(own);
    }
    all.join("\n")
}

/// The defaults one `collection.bru` / `folder.bru` document adds.
pub fn defaults_of(text: &str, name: &str, warnings: &mut Vec<String>) -> Defaults {
    let blocks = parse_blocks(text);
    let mut defaults = Defaults::default();
    for block in &blocks {
        match block.name.as_str() {
            "headers" => {
                defaults.headers = dictionary(&block.text)
                    .iter()
                    .map(|(k, v, enabled)| key_value(k, v, *enabled))
                    .collect();
            }
            "vars:pre-request" => {
                defaults.variables = dictionary(&block.text)
                    .into_iter()
                    .filter(|(_, _, enabled)| *enabled)
                    .map(|(k, v, _)| (k, v))
                    .collect();
            }
            _ => {}
        }
    }
    defaults.docs = docs_of(&blocks);
    defaults.tags = meta_tags(text);
    defaults.description = meta_description(text);
    let declared_auth = blocks
        .iter()
        .find(|b| b.name == "auth")
        .and_then(|b| {
            let rows = dictionary(&b.text);
            dict_get(&rows, "mode").map(str::to_owned)
        });
    defaults.auth = auth_of(&blocks, declared_auth.as_deref(), name, warnings);
    let (pre, post) = scripts_of(&blocks);
    if !pre.is_empty() {
        defaults.pre_scripts.push(pre);
    }
    if !post.is_empty() {
        defaults.post_scripts.push(post);
    }
    defaults
}

/// Merges `child` defaults over `parent` (the nearer folder wins).
pub fn merge_defaults(parent: &Defaults, child: Defaults) -> Defaults {
    let mut merged = parent.clone();
    for header in child.headers {
        match merged
            .headers
            .iter_mut()
            .find(|h| h.key.eq_ignore_ascii_case(&header.key))
        {
            Some(existing) => *existing = header,
            None => merged.headers.push(header),
        }
    }
    if child.auth.is_some() {
        merged.auth = child.auth;
    }
    for (key, value) in child.variables {
        match merged.variables.iter_mut().find(|(k, _)| *k == key) {
            Some(existing) => existing.1 = value,
            None => merged.variables.push((key, value)),
        }
    }
    merged.pre_scripts.extend(child.pre_scripts);
    merged.post_scripts.extend(child.post_scripts);
    if !child.docs.is_empty() {
        merged.docs = child.docs;
    }
    if !child.description.is_empty() {
        merged.description = child.description;
    }
    if !child.tags.is_empty() {
        merged.tags = child.tags;
    }
    merged
}

/// Whether `text` looks like a `.bru` document, for the registry.
pub(crate) fn sniff(head: &str) -> Confidence {
    let blocks = parse_blocks(head);
    let known = blocks.iter().any(|block| {
        matches!(
            block.name.as_str(),
            "meta" | "get" | "post" | "put" | "patch" | "delete" | "head" | "options" | "vars"
        )
    });
    if known
        && blocks
            .iter()
            .any(|block| block.name == "meta" || block.name == "vars")
    {
        Confidence::Certain
    } else {
        Confidence::No
    }
}

/// One `.bru` file on its own: a request becomes a one-request
/// collection, an environment file its environment.
pub fn import(text: &str) -> Result<ImportOutcome, String> {
    let blocks = parse_blocks(text);
    if blocks.iter().any(|block| block.name == "vars") && !blocks.iter().any(|b| b.name == "meta") {
        let env = environment_of(text, "Imported from Bruno");
        return Ok(ImportOutcome {
            environments: vec![env],
            ..ImportOutcome::default()
        });
    }
    let mut warnings = Vec::new();
    let collection = Collection::new("Imported from Bruno".to_owned());
    let request = request_of(
        text,
        &collection.id,
        None,
        &Defaults::default(),
        &mut warnings,
    )
    .ok_or_else(|| "no http or graphql request could be imported from this .bru file".to_owned())?;
    Ok(ImportOutcome {
        collections: vec![ImportedCollection {
            collection,
            requests: vec![request],
            groups: Vec::new(),
        }],
        warnings,
        ..ImportOutcome::default()
    })
}

/// An `environments/<name>.bru` document: `vars` rows plus the
/// `vars:secret [ … ]` name list (values stay in Bruno's local store,
/// so they import as secret variables with no value).
pub fn environment_of(text: &str, name: &str) -> AppEnvironment {
    let blocks = parse_blocks(text);
    let mut variables: HashMap<String, String> = HashMap::new();
    let mut var_meta: std::collections::BTreeMap<String, EnvVarMeta> = Default::default();
    for block in &blocks {
        match block.name.as_str() {
            "vars" => {
                for (key, value, enabled) in dictionary(&block.text) {
                    variables.insert(key.clone(), value);
                    if !enabled {
                        var_meta.entry(key).or_default().enabled = false;
                    }
                }
            }
            "vars:secret" => {
                for name in block
                    .text
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .filter(|part| !part.is_empty())
                {
                    variables.entry(name.to_owned()).or_default();
                    var_meta.entry(name.to_owned()).or_default().secret = true;
                }
            }
            _ => {}
        }
    }
    AppEnvironment {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.to_owned(),
        variables,
        is_active: false,
        var_meta,
        extends: None,
    }
}

/// The `meta` block's tags, as Bruno's writer spells them:
/// `tags: [\n  smoke\n  regression\n]`, one per line (a single-line
/// comma/space list and a plain `tags: smoke` also read).
pub fn meta_tags(text: &str) -> Vec<String> {
    for block in parse_blocks(text) {
        if block.name != "meta" {
            continue;
        }
        let mut tags: Vec<String> = Vec::new();
        let mut in_list = false;
        for line in block.text.lines() {
            let line = line.trim();
            if in_list {
                if line.starts_with(']') {
                    break;
                }
                let tag = line
                    .trim_end_matches(',')
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'');
                if !tag.is_empty() {
                    tags.push(tag.to_owned());
                }
                continue;
            }
            if let Some(rest) = line.strip_prefix("tags:") {
                let rest = rest.trim();
                if let Some(list) = rest.strip_prefix('[') {
                    let list = list.trim();
                    if let Some(inner) = list.strip_suffix(']') {
                        tags.extend(
                            inner
                                .split(|c: char| c == ',' || c.is_whitespace())
                                .filter(|tag| !tag.is_empty())
                                .map(str::to_owned),
                        );
                    } else {
                        if !list.is_empty() {
                            tags.push(list.trim_end_matches(',').to_owned());
                        }
                        in_list = true;
                    }
                } else if !rest.is_empty() {
                    tags.extend(
                        rest.split(|c: char| c == ',' || c.is_whitespace())
                            .filter(|tag| !tag.is_empty())
                            .map(str::to_owned),
                    );
                }
            }
        }
        return nyawit_core::domain::tags::normalize_tags(tags.iter().map(String::as_str));
    }
    Vec::new()
}

/// The `meta` block's description (or summary) row.
fn meta_description(text: &str) -> String {
    for block in parse_blocks(text) {
        if block.name == "meta" {
            let rows = dictionary(&block.text);
            return dict_get(&rows, "description")
                .or_else(|| dict_get(&rows, "summary"))
                .unwrap_or_default()
                .to_owned();
        }
    }
    String::new()
}

/// The `docs {}` block's text, dedented as Bruno stores it.
fn docs_of(blocks: &[Block]) -> String {
    blocks
        .iter()
        .find(|block| block.name == "docs")
        .map_or_else(String::new, |block| dedent(&block.text))
}

/// The `meta` block's `(name, type, seq)`.
pub fn meta_of(text: &str) -> (String, String, Option<i64>) {
    for block in parse_blocks(text) {
        if block.name == "meta" {
            let rows = dictionary(&block.text);
            return (
                dict_get(&rows, "name").unwrap_or_default().to_owned(),
                dict_get(&rows, "type").unwrap_or_default().to_owned(),
                dict_get(&rows, "seq").and_then(|seq| seq.parse().ok()),
            );
        }
    }
    (String::new(), String::new(), None)
}

/// One request `.bru` document as a [`SavedRequest`], with `defaults`
/// (collection/folder inheritance) applied. `None` when the document
/// holds no request (a folder or environment file).
#[allow(clippy::too_many_lines)]
pub fn request_of(
    text: &str,
    collection_id: &str,
    group_id: Option<&str>,
    defaults: &Defaults,
    warnings: &mut Vec<String>,
) -> Option<SavedRequest> {
    let blocks = parse_blocks(text);
    let (meta_name, meta_type, seq) = meta_of(text);
    let name = if meta_name.trim().is_empty() {
        "Untitled".to_owned()
    } else {
        meta_name
    };
    if !meta_type.is_empty() && !matches!(meta_type.as_str(), "http" | "graphql") {
        warnings.push(format!(
            "\"{name}\" is a {meta_type} request, which Nyawit API can't import, so it was skipped"
        ));
        return None;
    }
    // The method block is named for the method (`get { … }`,
    // `propfind { … }` for a custom one) and holds the url row; the
    // other blocks never do.
    let method_block = blocks.iter().find(|block| {
        HttpMethod::is_valid_token(&block.name)
            && dictionary(&block.text)
                .iter()
                .any(|(key, _, _)| key == "url")
    })?;
    let method = method_block
        .name
        .parse::<HttpMethod>()
        .unwrap_or(HttpMethod::Get);
    let method_rows = dictionary(&method_block.text);
    let url = dict_get(&method_rows, "url").unwrap_or_default().to_owned();
    let body_kind = dict_get(&method_rows, "body").unwrap_or("none").to_owned();
    let declared_auth = dict_get(&method_rows, "auth").map(str::to_owned);

    let mut req = SavedRequest::new_in_group(
        collection_id.to_owned(),
        group_id.map(str::to_owned),
        name.clone(),
        seq.unwrap_or(0),
    );
    req.method = method;

    // Query rows beside the URL, path rows substituted into it, as the
    // YAML importer treats `params`.
    let mut url = url;
    let mut params: Vec<KeyValue> = Vec::new();
    for block in &blocks {
        match block.name.as_str() {
            "params:query" => {
                params = dictionary(&block.text)
                    .iter()
                    .map(|(k, v, enabled)| key_value(k, v, *enabled))
                    .collect();
            }
            "params:path" => {
                let path_rows = dictionary(&block.text);
                let path_end = url.find(['?', '#']).unwrap_or(url.len());
                let (path, rest) = url.split_at(path_end);
                let mut replaced = String::with_capacity(url.len());
                for (i, segment) in path.split('/').enumerate() {
                    if i > 0 {
                        replaced.push('/');
                    }
                    if i > 0
                        && let Some(key) = segment.strip_prefix(':')
                        && let Some(value) = dict_get(&path_rows, key)
                    {
                        replaced.push_str(value);
                    } else {
                        replaced.push_str(segment);
                    }
                }
                replaced.push_str(rest);
                url = replaced;
            }
            _ => {}
        }
    }
    let (url, params) = {
        let (url, merged) = reconcile_url_params(&url, &params);
        (url, merged)
    };
    req.url = url;
    req.params = params;

    let mut headers: Vec<KeyValue> = Vec::new();
    for block in &blocks {
        if block.name == "headers" {
            headers = dictionary(&block.text)
                .iter()
                .map(|(k, v, enabled)| key_value(k, v, *enabled))
                .collect();
        }
    }
    // Inherited headers under the request's own, same-name rows winning.
    let mut merged = defaults.headers.clone();
    for header in headers {
        match merged
            .iter_mut()
            .find(|h| h.key.eq_ignore_ascii_case(&header.key))
        {
            Some(existing) => *existing = header,
            None => merged.push(header),
        }
    }
    req.headers = merged;

    // Body by kind; the method block declares it, the `body:*` block
    // holds it.
    let body_block = |kind: &str| {
        blocks
            .iter()
            .find(|block| block.name == format!("body:{kind}"))
    };
    match body_kind.as_str() {
        "json" => {
            req.body_type = BodyType::Raw(RawBodyType::Json);
            req.body = body_block("json").map_or_else(String::new, |b| dedent(&b.text));
        }
        "text" | "xml" | "sparql" => {
            req.body_type = BodyType::Raw(RawBodyType::Text);
            req.body = body_block(&body_kind).map_or_else(String::new, |b| dedent(&b.text));
            let content_type = match body_kind.as_str() {
                "xml" => Some("application/xml"),
                "sparql" => Some("application/sparql-query"),
                _ => None,
            };
            if let Some(content_type) = content_type
                && !req
                    .headers
                    .iter()
                    .any(|h| h.key.eq_ignore_ascii_case("content-type"))
            {
                req.headers
                    .push(key_value("Content-Type", content_type, true));
            }
        }
        "graphql" => {
            req.body_type = BodyType::GraphQL;
            req.body = body_block("graphql").map_or_else(String::new, |b| dedent(&b.text));
            req.graphql_variables = blocks
                .iter()
                .find(|block| block.name == "body:graphql:vars")
                .map_or_else(String::new, |b| dedent(&b.text));
        }
        "form-urlencoded" | "multipart-form" => {
            req.body_type = if body_kind == "form-urlencoded" {
                BodyType::UrlEncoded
            } else {
                BodyType::FormData
            };
            if let Some(block) = body_block(&body_kind) {
                req.form_data_fields = dictionary(&block.text)
                    .iter()
                    .map(|(key, value, enabled)| {
                        let (field_type, value, file_name, file_path) = match value
                            .strip_prefix("@file(")
                            .and_then(|v| v.strip_suffix(')'))
                        {
                            Some(path) => (
                                FormFieldType::File,
                                String::new(),
                                Some(path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned()),
                                Some(path.to_owned()),
                            ),
                            None => (FormFieldType::Text, value.clone(), None, None),
                        };
                        FormField {
                            id: uuid::Uuid::new_v4().to_string(),
                            key: key.clone(),
                            value,
                            field_type,
                            enabled: *enabled,
                            file_name,
                            file_data: None,
                            file_path,
                            file_size: None,
                            mime_type: None,
                        }
                    })
                    .collect();
            }
        }
        "file" => {
            // Bruno: body:file { file: @file(path)  content-type: … }
            req.body_type = BodyType::Binary;
            if let Some(block) = body_block("file") {
                for (key, value, _) in dictionary(&block.text) {
                    match key.as_str() {
                        "file" => {
                            let path = value
                                .strip_prefix("@file(")
                                .and_then(|v| v.strip_suffix(')'))
                                .unwrap_or(&value);
                            path.clone_into(&mut req.body_file_path);
                            path.rsplit(['/', '\\'])
                                .next()
                                .unwrap_or(path)
                                .clone_into(&mut req.body_file_name);
                        }
                        "content-type" | "contentType" => req.body_file_mime = value,
                        _ => {}
                    }
                }
                req.binary_body = BinaryBody {
                    file_name: (!req.body_file_name.is_empty()).then(|| req.body_file_name.clone()),
                    data: None,
                    mime_type: (!req.body_file_mime.is_empty()).then(|| req.body_file_mime.clone()),
                };
            }
        }
        _ => {}
    }

    match auth_of(&blocks, declared_auth.as_deref(), &name, warnings) {
        Some(AuthSetting::Set(auth)) => auth.apply_to(&mut req),
        Some(AuthSetting::Inherit) | None => {
            if let Some(AuthSetting::Set(auth)) = &defaults.auth {
                auth.clone().apply_to(&mut req);
            }
        }
    }

    let (pre, post) = scripts_of(&blocks);
    let pre_vars = vars_script(&blocks, "vars:pre-request");
    let post_vars = vars_script(&blocks, "vars:post-response");
    req.pre_request_script = join_scripts(&defaults.pre_scripts, &join_scripts(&[pre_vars], &pre));
    let post_own = join_scripts(&[post], &post_vars);
    for block in &blocks {
        if block.name == "assert" {
            // `res.status: eq 200` rows; a `~` row is disabled. The value
            // carries the operator as its first word, as Bruno writes it.
            req.assertions.extend(dictionary(&block.text).iter().map(
                |(key, value, enabled)| {
                    let (operator, rest) = match value.split_once(' ') {
                        Some((operator, rest)) if is_assertion_operator(operator) => {
                            (operator.to_owned(), rest.to_owned())
                        }
                        _ if is_assertion_operator(value) => (value.clone(), String::new()),
                        _ => ("eq".to_owned(), value.clone()),
                    };
                    Assertion {
                        expression: key.clone(),
                        operator,
                        value: rest,
                        enabled: *enabled,
                    }
                },
            ));
        }
        if block.name == "docs" {
            req.docs = dedent(&block.text);
        }
        if block.name == "settings" {
            let rows = dictionary(&block.text);
            if let Some(timeout) = dict_get(&rows, "timeout").and_then(|t| t.parse::<u64>().ok())
                && timeout > 0
            {
                req.timeout_ms = Some(timeout);
            }
            req.network = network_of(
                &rows
                    .iter()
                    .map(|(key, value, _)| (key.clone(), value.clone()))
                    .collect::<Vec<_>>(),
            );
            let other: Vec<&str> = rows
                .iter()
                .map(|(key, _, _)| key.as_str())
                .filter(|key| {
                    !matches!(
                        *key,
                        "timeout"
                            | "followRedirects"
                            | "encodeUrl"
                            | "maxRedirects"
                            | "verifyTls"
                            | "proxy"
                            | "forwardAuthorizationHeader"
                    )
                })
                .collect();
            if !other.is_empty() {
                warnings.push(format!(
                    "\"{name}\" has settings ({}) Nyawit API doesn't carry, so they were not imported",
                    other.join(", ")
                ));
            }
        }
    }
    req.test_script = join_scripts(&defaults.post_scripts, &post_own);
    req.tags = meta_tags(text);
    req.description = meta_description(text);
    req.examples = examples_of(&blocks);
    Some(req)
}

/// The `example { … }` blocks: Bruno's saved response examples, nested
/// `request:`/`response:` maps with status and body inside.
fn examples_of(blocks: &[Block]) -> Vec<RequestExample> {
    fn sub<'a>(text: &'a str, key: &str) -> Option<&'a str> {
        let mut offset = 0usize;
        for line in text.split_inclusive('\n') {
            let trimmed = line.trim_start();
            let leading = line.len() - trimmed.len();
            if let Some(after) = trimmed.strip_prefix(key)
                && let Some(after_colon) = after.strip_prefix(':')
            {
                let rest = after_colon.trim_start();
                if rest.starts_with('{') {
                    let open = offset + leading + key.len() + 1 + (after_colon.len() - rest.len());
                    let end = matching(text, open, b'{', b'}')?;
                    return Some(&text[open + 1..end]);
                }
            }
            offset += line.len();
        }
        None
    }
    fn triple_quoted_content(text: &str) -> Option<String> {
        let mut offset = 0usize;
        for line in text.split_inclusive('\n') {
            let trimmed = line.trim_start();
            if let Some(after) = trimmed.strip_prefix("content:") {
                let rest = after.trim_start();
                if let Some(after_open) = rest.strip_prefix("'''") {
                    let leading = line.len() - trimmed.len();
                    let start = offset + leading + "content:".len() + (after.len() - rest.len()) + 3;
                    let _ = after_open;
                    let rel_end = text[start..].find("'''")?;
                    return Some(dedent(&text[start..start + rel_end]));
                }
            }
            offset += line.len();
        }
        None
    }
    fn content(text: &str) -> String {
        if let Some(multi) = triple_quoted_content(text) {
            return multi;
        }
        let rows = dictionary(text);
        let raw = dict_get(&rows, "content").unwrap_or_default();
        dedent(raw.trim().trim_matches('\''))
    }
    fn request_body_of(request: &str, mode: &str) -> String {
        if let Some(block) = sub(request, &format!("body:{mode}")) {
            let inner = dedent(block);
            if !inner.is_empty() {
                return inner;
            }
        }
        if let Some(block) = sub(request, "body") {
            let body = content(block);
            if !body.is_empty() {
                return body;
            }
            return dedent(block);
        }
        String::new()
    }
    blocks
        .iter()
        .filter(|block| block.name == "example")
        .map(|block| {
            let rows = dictionary(&block.text);
            let request = sub(&block.text, "request").unwrap_or_default();
            let response = sub(&block.text, "response").unwrap_or_default();
            let request_rows = dictionary(request);
            let status = sub(response, "status").unwrap_or_default();
            let status_rows = dictionary(status);
            let response_body = sub(response, "body").unwrap_or_default();
            let response_body_rows = dictionary(response_body);
            let mode = dict_get(&request_rows, "mode").unwrap_or("none");
            let request_body = request_body_of(request, mode);
            RequestExample {
                name: dict_get(&rows, "name").unwrap_or_default().to_owned(),
                description: dict_get(&rows, "description")
                    .unwrap_or_default()
                    .to_owned(),
                request: ExampleRequest {
                    method: dict_get(&request_rows, "method")
                        .unwrap_or("get")
                        .parse::<HttpMethod>()
                        .unwrap_or(HttpMethod::Get),
                    url: dict_get(&request_rows, "url")
                        .unwrap_or_default()
                        .to_owned(),
                    headers: match sub(request, "headers") {
                        Some(headers) => dictionary(headers)
                            .iter()
                            .map(|(k, v, e)| key_value(k, v, *e))
                            .collect(),
                        None => Vec::new(),
                    },
                    params: Vec::new(),
                    body_type: match mode {
                        "json" => BodyType::Raw(RawBodyType::Json),
                        "graphql" => BodyType::GraphQL,
                        "file" => BodyType::Binary,
                        "form-urlencoded" => BodyType::UrlEncoded,
                        "multipart-form" => BodyType::FormData,
                        "none" | "" => BodyType::None,
                        _ => BodyType::Raw(RawBodyType::Text),
                    },
                    body: request_body,
                },
                response: ExampleResponse {
                    status: dict_get(&status_rows, "code")
                        .and_then(|code| code.parse().ok())
                        .unwrap_or(200),
                    status_text: dict_get(&status_rows, "text")
                        .unwrap_or_default()
                        .to_owned(),
                    headers: match sub(response, "headers") {
                        Some(headers) => dictionary(headers)
                            .iter()
                            .map(|(k, v, e)| key_value(k, v, *e))
                            .collect(),
                        None => Vec::new(),
                    },
                    body_type: dict_get(&response_body_rows, "type")
                        .unwrap_or_default()
                        .to_owned(),
                    body: content(response_body),
                },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOGIN: &str = r#"meta {
  name: Login
  type: http
  seq: 2
}

post {
  url: {{baseUrl}}/login?debug=1
  body: json
  auth: bearer
}

params:query {
  debug: 1
  ~trace: true
}

headers {
  Accept: application/json
  ~X-Debug: 1
}

body:json {
  {
    "user": "ada",
    "note": "braces } inside { strings"
  }
}

auth:bearer {
  token: {{token}}
}

script:pre-request {
  bru.setVar("ts", Date.now());
}

tests {
  test("ok", function() { expect(res.getStatus()).to.equal(200); });
}

settings {
  timeout: 5000
}
"#;

    #[test]
    fn a_custom_method_block_and_file_body_import() {
        let text = "meta {
  name: Upload
  type: http
  seq: 1
}

propfind {
  url: https://x.io/files
  body: file
  auth: none
}

body:file {
  file: @file(catalog.pdf)
  content-type: application/pdf
}
";
        let outcome = import(text).expect("imports");
        let req = &outcome.collections[0].requests[0];
        assert_eq!(req.method.as_str(), "PROPFIND");
        assert_eq!(req.body_type, BodyType::Binary);
        assert_eq!(req.binary_body.file_name.as_deref(), Some("catalog.pdf"));
        assert_eq!(
            req.binary_body.mime_type.as_deref(),
            Some("application/pdf")
        );
    }

    #[test]
    fn a_request_file_reads_with_no_id_anywhere() {
        let mut warnings = Vec::new();
        let req = request_of(LOGIN, "col", None, &Defaults::default(), &mut warnings).unwrap();
        assert_eq!(req.name, "Login");
        assert_eq!(req.method, HttpMethod::Post);
        assert_eq!(req.sort_order, 2);
        assert_eq!(req.url, "{{baseUrl}}/login?debug=1");
        assert_eq!(req.params.len(), 2);
        assert!(!req.params[1].enabled);
        assert_eq!(req.body_type, BodyType::Raw(RawBodyType::Json));
        assert!(req.body.contains("\"user\": \"ada\""), "{}", req.body);
        assert!(req.body.contains("braces } inside { strings"));
        assert_eq!(req.auth_type, AuthType::Bearer);
        assert_eq!(req.bearer_token, "{{token}}");
        assert_eq!(req.headers.len(), 2);
        assert!(!req.headers[1].enabled);
        assert!(req.pre_request_script.contains("setVar"));
        assert!(req.test_script.contains("expect(res.getStatus())"));
        assert_eq!(req.timeout_ms, Some(5000));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn enterprise_auth_blocks_read_as_bruno_writes_them() {
        let read = |auth: &str, block: &str| {
            let mut warnings = Vec::new();
            let text = format!(
                "meta {{\n  name: X\n  type: http\n  seq: 1\n}}\n\nget {{\n  url: https://x.io\n  body: none\n  auth: {auth}\n}}\n\n{block}\n"
            );
            let req = request_of(&text, "col", None, &Defaults::default(), &mut warnings).unwrap();
            assert!(warnings.is_empty(), "{auth}: {warnings:?}");
            req
        };
        let digest = read("digest", "auth:digest {\n  username: du\n  password: dp\n}");
        assert_eq!(digest.auth_type, AuthType::Digest);
        assert_eq!(digest.digest_user, "du");

        let ntlm = read(
            "ntlm",
            "auth:ntlm {\n  username: nu\n  password: np\n  domain: CORP\n}",
        );
        assert_eq!(ntlm.auth_type, AuthType::Ntlm);
        assert_eq!(ntlm.ntlm_domain, "CORP");

        let aws = read(
            "awsv4",
            "auth:awsv4 {\n  accessKeyId: AKID\n  secretAccessKey: s\n  sessionToken: t\n  service: execute-api\n  region: eu-west-1\n  profileName: work\n}",
        );
        assert_eq!(aws.auth_type, AuthType::AwsV4);
        assert_eq!(aws.aws_region, "eu-west-1");
        assert_eq!(aws.aws_profile_name, "work");

        let oauth1 = read(
            "oauth1",
            "auth:oauth1 {\n  consumer_key: ck\n  consumer_secret: cs\n  access_token: tok\n  token_secret: ts\n  signature_method: HMAC-SHA1\n  placement: query\n  include_body_hash: true\n}",
        );
        assert_eq!(oauth1.auth_type, AuthType::OAuth1);
        assert_eq!(oauth1.oauth1_access_token_secret, "ts");
        assert!(oauth1.oauth1_include_body_hash);

        let cc = read(
            "oauth2",
            "auth:oauth2 {\n  grant_type: client_credentials\n  access_token_url: https://idp/token\n  client_id: cid\n  client_secret: csecret\n  scope: read\n}",
        );
        assert_eq!(cc.auth_type, AuthType::OAuth2);
        assert_eq!(cc.oauth_grant, "client_credentials");
        // Bruno's .bru reader defaults the placement to body.
        assert_eq!(cc.oauth_credentials_placement, "body");
    }

    #[test]
    fn folder_defaults_inherit_and_the_request_wins() {
        let mut warnings = Vec::new();
        let defaults = defaults_of(
            "meta {\n  name: Auth\n  seq: 1\n}\n\nheaders {\n  Accept: text/plain\n  X-Team: core\n}\n\nauth:bearer {\n  token: {{teamToken}}\n}\n",
            "Auth",
            &mut warnings,
        );
        let req = request_of(
            "meta {\n  name: Me\n  type: http\n  seq: 1\n}\n\nget {\n  url: {{baseUrl}}/me\n  body: none\n  auth: inherit\n}\n\nheaders {\n  Accept: application/json\n}\n",
            "col",
            Some("grp"),
            &defaults,
            &mut warnings,
        )
        .unwrap();
        assert_eq!(req.group_id.as_deref(), Some("grp"));
        assert_eq!(req.auth_type, AuthType::Bearer);
        assert_eq!(req.bearer_token, "{{teamToken}}");
        let accept = req.headers.iter().find(|h| h.key == "Accept").unwrap();
        assert_eq!(accept.value, "application/json");
        assert!(req.headers.iter().any(|h| h.key == "X-Team"));
    }

    #[test]
    fn an_environment_file_reads_vars_and_secret_names() {
        let env = environment_of(
            "vars {\n  baseUrl: https://dev.example\n  ~debug: true\n}\n\nvars:secret [\n  token,\n  apiKey\n]\n",
            "dev",
        );
        assert_eq!(env.name, "dev");
        assert_eq!(env.variables["baseUrl"], "https://dev.example");
        assert!(!env.var_enabled("debug"));
        assert!(env.var_meta["token"].secret);
        assert_eq!(env.variables["token"], "");
        assert!(env.var_meta["apiKey"].secret);
    }

    #[test]
    fn a_saved_example_block_reads() {
        let mut warnings = Vec::new();
        let text = r#"meta {
  name: Ping
  type: http
  seq: 1
}

get {
  url: {{baseUrl}}/ping
  body: none
  auth: none
}

example {
  name: Success
  description: ok case
  request: {
    url: https://dev.example/ping
    method: get
    mode: none
  }
  response: {
    status: {
      code: 200
      text: OK
    }
    body: {
      type: json
      content: '''{"ok":true}'''
    }
  }
}
"#;
        let req = request_of(text, "col", None, &Defaults::default(), &mut warnings).unwrap();
        assert_eq!(req.examples.len(), 1);
        assert_eq!(req.examples[0].name, "Success");
        assert_eq!(req.examples[0].response.status, 200);
        assert_eq!(req.examples[0].response.status_text, "OK");
        assert!(req.examples[0].response.body.contains("\"ok\""));
    }

    #[test]
    fn graphql_and_form_bodies_read() {
        let mut warnings = Vec::new();
        let req = request_of(
            "meta {\n  name: Q\n  type: graphql\n  seq: 1\n}\n\npost {\n  url: {{baseUrl}}/graphql\n  body: graphql\n  auth: none\n}\n\nbody:graphql {\n  query { me { id } }\n}\n\nbody:graphql:vars {\n  {\"a\": 1}\n}\n",
            "col",
            None,
            &Defaults::default(),
            &mut warnings,
        )
        .unwrap();
        assert_eq!(req.body_type, BodyType::GraphQL);
        assert!(req.body.contains("query { me"));
        assert_eq!(req.graphql_variables, "{\"a\": 1}");

        let req = request_of(
            "meta {\n  name: Up\n  type: http\n  seq: 1\n}\n\npost {\n  url: {{baseUrl}}/up\n  body: multipart-form\n  auth: none\n}\n\nbody:multipart-form {\n  title: hello\n  file: @file(/tmp/a.png)\n}\n",
            "col",
            None,
            &Defaults::default(),
            &mut warnings,
        )
        .unwrap();
        assert_eq!(req.form_data_fields.len(), 2);
        assert_eq!(req.form_data_fields[1].field_type, FormFieldType::File);
        assert_eq!(
            req.form_data_fields[1].file_path.as_deref(),
            Some("/tmp/a.png")
        );
    }

    #[test]
    fn a_single_file_imports_and_sniffs() {
        assert_eq!(sniff(LOGIN), Confidence::Certain);
        let outcome = import(LOGIN).unwrap();
        assert_eq!(outcome.collections[0].requests[0].name, "Login");
        let env = import("vars {\n  a: b\n}\n").unwrap();
        assert_eq!(env.environments[0].variables["a"], "b");
    }

    #[test]
    fn multiline_example_and_request_body_json_read() {
        let mut warnings = Vec::new();
        let text = r#"meta {
  name: Login
  type: http
  seq: 13
}

post {
  url: {{baseUrl}}/api/v1/login
  body: json
  auth: none
}

example {
  name: error
  request: {
    url: {{baseUrl}}/api/v1/login
    method: POST
    mode: json
    body:json: {
      {
        "Email": ""
      }
    }
  }
  response: {
    status: {
      code: 400
      text: Bad Request
    }
    body: {
      type: text
      content: '''
        {
          "title": "One or more validation errors occurred.",
          "status": 400
        }
      '''
    }
  }
}
"#;
        let req = request_of(text, "col", None, &Defaults::default(), &mut warnings).unwrap();
        assert_eq!(req.examples.len(), 1);
        let ex = &req.examples[0];
        assert!(ex.request.body.contains("\"Email\""), "{}", ex.request.body);
        assert!(
            ex.response.body.contains("validation errors"),
            "{}",
            ex.response.body
        );
        assert!(ex.response.body.contains("\"status\": 400"));
    }

    #[test]
    fn form_urlencoded_auth_mode_none_and_path_params_work() {
        let mut warnings = Vec::new();
        let parent = defaults_of(
            "auth:bearer {\n  token: {{tok}}\n}\n",
            "Root",
            &mut warnings,
        );
        let child = defaults_of("auth {\n  mode: none\n}\n", "Sub", &mut warnings);
        let merged = merge_defaults(&parent, child);
        assert!(matches!(merged.auth, Some(AuthSetting::Set(Auth::None))));

        let text = r#"meta {
  name: Form
  type: http
  seq: 1
}

post {
  url: https://x.io/users/:id/items/:id2
  body: form-urlencoded
  auth: inherit
}

params:path {
  id: 42
  id2: 99
}

body:form-urlencoded {
  a: 1
}
"#;
        let req = request_of(text, "col", None, &merged, &mut warnings).unwrap();
        assert_eq!(req.auth_type, AuthType::None);
        assert_eq!(req.body_type, BodyType::UrlEncoded);
        assert_eq!(req.url, "https://x.io/users/42/items/99");
    }
}
