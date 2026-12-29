//! Command execution against one allowed collection folder. Every
//! mutation goes read → modify the model → write through the same
//! collection-folder writer the GUI saves with, so files stay valid
//! Bruno/OpenCollection YAML and no raw YAML ever comes from the agent.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use nyawit_core::domain::collection::{
    Assertion, AuthDefaults, CollectionDefaults, ExampleRequest, ExampleResponse, RequestExample,
    SavedRequest,
};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::{Group, ImportedCollection, ImportedGroup};
use nyawit_core::domain::request::{
    ApiKeyLocation, AuthType, BodyType, FormField, FormFieldType, HttpMethod, KeyValue, RawBodyType,
};
use nyawit_core::secrets::{is_credential_name, mask_secret_text, redact_url, strip_secrets};
use serde_json::{Value, json};

use crate::{
    AllowedCollection, Executor, confined, ensure_no_escaping_symlinks, mask_secrets, send,
    write_confined,
};

pub(crate) struct Loaded {
    pub root: PathBuf,
    pub imported: ImportedCollection,
    pub environments: Vec<AppEnvironment>,
}

pub(crate) fn load(allowed: &AllowedCollection) -> Result<Loaded, String> {
    let root = allowed.path.clone();
    if nyawit_store::collection_folder::is_legacy_bru_folder(&root) {
        return Err(
            "this collection is still legacy .bru; the user must open it in Nyawit API and choose migration first"
                .to_owned(),
        );
    }
    // A cloned collection can carry a symlink out of the folder;
    // the agent must never read or write through it.
    ensure_no_escaping_symlinks(&root)?;
    let outcome = nyawit_store::collection_folder::read(&root).map_err(|e| e.to_string())?;
    let imported = outcome
        .collections
        .into_iter()
        .next()
        .ok_or_else(|| "the collection folder holds no collection".to_owned())?;
    Ok(Loaded {
        root,
        imported,
        environments: outcome.environments,
    })
}

pub(crate) fn save(loaded: &Loaded) -> Result<(), String> {
    let groups: Vec<Group> = loaded
        .imported
        .all_groups()
        .into_iter()
        .map(Group::from)
        .collect();
    let requests: Vec<SavedRequest> = loaded
        .imported
        .all_requests()
        .into_iter()
        .cloned()
        .collect();
    nyawit_store::collection_folder::write(
        &loaded.root,
        &loaded.imported.collection,
        &groups,
        &requests,
        Some(&loaded.environments),
        nyawit_formats::import::ExportOptions {
            include_secrets: true,
        },
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

// ---------- argument helpers ----------

pub(crate) fn s<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

pub(crate) fn req_s<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    s(args, key).ok_or_else(|| format!("missing required argument '{key}'"))
}

pub(crate) fn str_list(args: &Value, key: &str) -> Option<Vec<String>> {
    args.get(key).and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect()
    })
}

/// A name the agent may give a folder/request: one path segment, never
/// a traversal, never a reserved marker name.
pub(crate) fn check_name(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name == "."
        || name == ".."
        || name.starts_with('.')
    {
        return Err(format!("'{name}' is not a valid item name"));
    }
    Ok(())
}

/// Splits an item path into folder chain + leaf name. `""` is root.
pub(crate) fn split_path(path: &str) -> Result<(Vec<String>, String), String> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    for part in &parts {
        check_name(part)?;
    }
    match parts.split_last() {
        Some((leaf, chain)) => Ok((
            chain.iter().map(|p| (*p).to_owned()).collect(),
            (*leaf).to_owned(),
        )),
        None => Err("empty item path".to_owned()),
    }
}

pub(crate) fn chain_of(path: &str) -> Result<Vec<String>, String> {
    if path.trim().is_empty() {
        return Ok(Vec::new());
    }
    let parts: Vec<String> = path
        .split('/')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    for part in &parts {
        check_name(part)?;
    }
    Ok(parts)
}

// ---------- tree navigation ----------

pub(crate) fn find_group<'a>(
    groups: &'a [ImportedGroup],
    chain: &[String],
) -> Option<&'a ImportedGroup> {
    let (first, rest) = chain.split_first()?;
    let group = groups.iter().find(|g| &g.name == first)?;
    if rest.is_empty() {
        Some(group)
    } else {
        find_group(&group.groups, rest)
    }
}

pub(crate) fn find_group_mut<'a>(
    groups: &'a mut [ImportedGroup],
    chain: &[String],
) -> Option<&'a mut ImportedGroup> {
    let (first, rest) = chain.split_first()?;
    let group = groups.iter_mut().find(|g| &g.name == first)?;
    if rest.is_empty() {
        Some(group)
    } else {
        find_group_mut(&mut group.groups, rest)
    }
}

/// The request list living at `chain` (root when empty).
pub(crate) fn requests_at<'a>(
    imported: &'a ImportedCollection,
    chain: &[String],
) -> Option<&'a [SavedRequest]> {
    if chain.is_empty() {
        Some(&imported.requests)
    } else {
        find_group(&imported.groups, chain).map(|g| g.requests.as_slice())
    }
}

pub(crate) fn requests_at_mut<'a>(
    imported: &'a mut ImportedCollection,
    chain: &[String],
) -> Option<&'a mut Vec<SavedRequest>> {
    if chain.is_empty() {
        Some(&mut imported.requests)
    } else {
        find_group_mut(&mut imported.groups, chain).map(|g| &mut g.requests)
    }
}

fn groups_at_mut<'a>(
    imported: &'a mut ImportedCollection,
    chain: &[String],
) -> Option<&'a mut Vec<ImportedGroup>> {
    if chain.is_empty() {
        Some(&mut imported.groups)
    } else {
        find_group_mut(&mut imported.groups, chain).map(|g| &mut g.groups)
    }
}

pub(crate) fn find_request<'a>(
    imported: &'a ImportedCollection,
    path: &str,
) -> Result<&'a SavedRequest, String> {
    let (chain, leaf) = split_path(path)?;
    requests_at(imported, &chain)
        .and_then(|requests| requests.iter().find(|r| r.name == leaf))
        .ok_or_else(|| format!("no request at '{path}' in this collection"))
}

fn find_request_mut<'a>(
    imported: &'a mut ImportedCollection,
    path: &str,
) -> Result<&'a mut SavedRequest, String> {
    let (chain, leaf) = split_path(path)?;
    requests_at_mut(imported, &chain)
        .and_then(|requests| requests.iter_mut().find(|r| r.name == leaf))
        .ok_or_else(|| format!("no request at '{path}' in this collection"))
}

/// Creates the folder chain if missing; returns nothing, the caller
/// re-borrows. New groups get the collection/group parent ids the
/// writer expects.
pub(crate) fn ensure_folder(imported: &mut ImportedCollection, chain: &[String]) {
    fn walk(
        groups: &mut Vec<ImportedGroup>,
        chain: &[String],
        parent_id: &str,
        parent_is_collection: bool,
    ) {
        let Some((first, rest)) = chain.split_first() else {
            return;
        };
        let index = match groups.iter().position(|g| &g.name == first) {
            Some(index) => index,
            None => {
                groups.push(ImportedGroup {
                    id: uuid::Uuid::new_v4().to_string(),
                    parent_id: parent_id.to_owned(),
                    parent_is_collection,
                    name: first.clone(),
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
        let id = groups[index].id.clone();
        walk(&mut groups[index].groups, rest, &id, false);
    }
    let collection_id = imported.collection.id.clone();
    walk(&mut imported.groups, chain, &collection_id, true);
}

fn tree_json(imported: &ImportedCollection) -> Value {
    fn group_json(group: &ImportedGroup, prefix: &str) -> Value {
        let path = if prefix.is_empty() {
            group.name.clone()
        } else {
            format!("{prefix}/{}", group.name)
        };
        json!({
            "type": "folder",
            "name": group.name,
            "path": path,
            "docs": group.docs,
            "tags": group.tags,
            "folders": group.groups.iter().map(|g| group_json(g, &path)).collect::<Vec<_>>(),
            "requests": group.requests.iter().map(|r| request_summary(r, &path)).collect::<Vec<_>>(),
        })
    }
    json!({
        "folders": imported.groups.iter().map(|g| group_json(g, "")).collect::<Vec<_>>(),
        "requests": imported.requests.iter().map(|r| request_summary(r, "")).collect::<Vec<_>>(),
    })
}

fn request_summary(request: &SavedRequest, prefix: &str) -> Value {
    json!({
        "type": "request",
        "name": request.name,
        "path": if prefix.is_empty() { request.name.clone() } else { format!("{prefix}/{}", request.name) },
        "method": request.method.as_str(),
        "url": redact_url(&request.url),
        "tags": request.tags,
        "examples": request.examples.iter().map(|e| e.name.clone()).collect::<Vec<_>>(),
    })
}

pub(crate) fn all_paths(imported: &ImportedCollection) -> Vec<(String, &SavedRequest)> {
    fn walk<'a>(
        groups: &'a [ImportedGroup],
        prefix: &str,
        out: &mut Vec<(String, &'a SavedRequest)>,
    ) {
        for group in groups {
            let path = if prefix.is_empty() {
                group.name.clone()
            } else {
                format!("{prefix}/{}", group.name)
            };
            for request in &group.requests {
                out.push((format!("{path}/{}", request.name), request));
            }
            walk(&group.groups, &path, out);
        }
    }
    let mut out: Vec<(String, &SavedRequest)> = imported
        .requests
        .iter()
        .map(|r| (r.name.clone(), r))
        .collect();
    walk(&imported.groups, "", &mut out);
    out
}

/// The request as the agent may see it: credentials stripped, credential
/// header values masked, `{{variable}}` references kept.
/// Literal credential fields a save is about to persist into the
/// collection YAML (the agent may not set them — `check_credential`
/// refuses — but a pre-existing GUI-entered secret rides along on
/// every MCP save, and the response must say so instead of letting
/// it reach git unnoticed).
fn literal_secret_warning(request: &SavedRequest) -> Option<String> {
    let fields: [(&str, &str); 8] = [
        ("bearer_token", &request.bearer_token),
        ("basic_pass", &request.basic_pass),
        ("api_key_value", &request.api_key_value),
        ("oauth_client_secret", &request.oauth_client_secret),
        ("oauth_access_token", &request.oauth_access_token),
        ("oauth_refresh_token", &request.oauth_refresh_token),
        ("cookie_string", &request.cookie_string),
        ("jwt_secret", &request.jwt_secret),
    ];
    let names: Vec<&str> = fields
        .iter()
        .filter(|(_, value)| nyawit_core::secrets::is_secret_value(value))
        .map(|(name, _)| *name)
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "warning: this request holds literal secret(s) in {} and the save wrote them to the collection YAML in plain text; move them to a secret environment variable before committing or sharing",
            names.join(", ")
        )
    })
}

fn request_json_with_warning(request: &SavedRequest, path: &str) -> Value {
    let mut value = request_json(request, path);
    if let Some(warning) = literal_secret_warning(request) {
        value["warnings"] = json!([warning]);
    }
    value
}

fn request_json(request: &SavedRequest, path: &str) -> Value {
    let mut clean = request.clone();
    strip_secrets(&mut clean);
    for header in &mut clean.headers {
        if is_credential_name(&header.key)
            && !header.value.is_empty()
            && !header.value.starts_with("{{")
        {
            header.value.clone_from(&"••••••".to_owned());
        }
    }
    let kv = |rows: &[KeyValue]| {
        rows.iter()
            .map(|row| json!({"key": row.key, "value": row.value, "enabled": row.enabled}))
            .collect::<Vec<_>>()
    };
    json!({
        "name": clean.name,
        "path": path,
        "method": clean.method.as_str(),
        "url": clean.url,
        "params": kv(&clean.params),
        "headers": kv(&clean.headers),
        "body_type": body_type_name(clean.body_type),
        // Free text can carry a literal credential (`{"password":
        // …}` in a login body); mask by shape like the audit log.
        "body": mask_secret_text(&clean.body),
        "graphql_variables": mask_secret_text(&clean.graphql_variables),
        "body_file_name": clean.body_file_name,
        // The binary/file body by name and type only: its bytes never
        // leave through this surface.
        "binary_file": {
            "file_name": clean.binary_body.file_name,
            "mime_type": clean.binary_body.mime_type,
            "has_data": clean.binary_body.data.is_some(),
        },
        "form_fields": clean.form_data_fields.iter().map(|f| json!({
            "key": f.key,
            "value": if is_credential_name(&f.key) && !f.value.starts_with("{{") {
                "••••••".to_owned()
            } else {
                f.value.clone()
            },
            "enabled": f.enabled,
        })).collect::<Vec<_>>(),
        "auth_type": clean.auth_type.as_str(),
        "bearer_token": clean.bearer_token,
        "basic_user": clean.basic_user,
        "basic_pass": clean.basic_pass,
        "api_key_name": clean.api_key_name,
        "api_key_value": clean.api_key_value,
        "cookie_string": clean.cookie_string,
        "oauth_grant": clean.oauth_grant,
        "oauth_token_url": clean.oauth_token_url,
        "oauth_auth_url": clean.oauth_auth_url,
        "oauth_device_url": clean.oauth_device_url,
        "oauth_revoke_url": clean.oauth_revoke_url,
        "oauth_client_id": clean.oauth_client_id,
        "oauth_client_secret": clean.oauth_client_secret,
        "oauth_scopes": clean.oauth_scopes,
        "oauth_access_token": clean.oauth_access_token,
        "oauth_refresh_token": clean.oauth_refresh_token,
        "oauth_username": clean.oauth_username,
        "oauth_password": clean.oauth_password,
        "oauth_credentials_placement": clean.oauth_credentials_placement,
        "digest_user": clean.digest_user,
        "digest_pass": clean.digest_pass,
        "jwt_secret": clean.jwt_secret,
        "jwt_subject": clean.jwt_subject,
        "jwt_algo": clean.jwt_algo,
        "aws_access_key_id": clean.aws_access_key_id,
        "aws_secret_access_key": clean.aws_secret_access_key,
        "aws_session_token": clean.aws_session_token,
        "aws_service": clean.aws_service,
        "aws_region": clean.aws_region,
        "aws_profile_name": clean.aws_profile_name,
        "oauth1_consumer_key": clean.oauth1_consumer_key,
        "oauth1_consumer_secret": clean.oauth1_consumer_secret,
        "oauth1_access_token": clean.oauth1_access_token,
        "oauth1_access_token_secret": clean.oauth1_access_token_secret,
        "oauth1_callback_url": clean.oauth1_callback_url,
        "oauth1_signature_method": clean.oauth1_signature_method,
        "oauth1_realm": clean.oauth1_realm,
        "oauth1_placement": clean.oauth1_placement,
        "ntlm_user": clean.ntlm_user,
        "ntlm_pass": clean.ntlm_pass,
        "ntlm_domain": clean.ntlm_domain,
        "timeout_ms": clean.timeout_ms,
        "verify_tls": clean.network.verify_tls,
        "proxy": clean.network.proxy.as_deref().map(mask_secret_text),
        "follow_redirects": clean.network.follow_redirects,
        "max_redirects": clean.network.max_redirects,
        "pre_request_script": mask_secret_text(&clean.pre_request_script),
        "test_script": mask_secret_text(&clean.test_script),
        "assertions": clean.assertions.iter().map(|a| json!({
            "expression": a.expression, "operator": a.operator,
            "value": a.value, "enabled": a.enabled,
        })).collect::<Vec<_>>(),
        "examples": clean.examples.iter().map(example_json).collect::<Vec<_>>(),
        "tags": clean.tags,
        "docs": mask_secret_text(&clean.docs),
        "description": mask_secret_text(&clean.description),
    })
}

fn body_type_name(body_type: BodyType) -> &'static str {
    match body_type {
        BodyType::None => "none",
        BodyType::FormData => "form-data",
        BodyType::UrlEncoded => "x-www-form-urlencoded",
        BodyType::Raw(kind) => kind.language(),
        BodyType::Binary => "binary",
        BodyType::GraphQL => "graphql",
    }
}

fn example_json(example: &RequestExample) -> Value {
    json!({
        "name": example.name,
        "description": example.description,
        "request": {
            "method": example.request.method.as_str(),
            "url": redact_url(&example.request.url),
            "headers": example.request.headers.iter().map(|h| json!({
                "key": h.key, "value": if is_credential_name(&h.key) && !h.value.starts_with("{{") { "••••••".to_owned() } else { h.value.clone() },
                "enabled": h.enabled,
            })).collect::<Vec<_>>(),
            "body_type": body_type_name(example.request.body_type),
            "body": mask_secret_text(&example.request.body),
        },
        "response": {
            "status": example.response.status,
            "status_text": example.response.status_text,
            // A saved example's response can carry Set-Cookie and
            // friends; they mask like any credential header.
            "headers": example.response.headers.iter().map(|h| json!({
                "key": h.key, "value": if is_credential_name(&h.key) && !h.value.starts_with("{{") { "••••••".to_owned() } else { h.value.clone() },
                "enabled": h.enabled,
            })).collect::<Vec<_>>(),
            "body_type": example.response.body_type,
            "body": mask_secret_text(&example.response.body),
        },
    })
}

/// Credentials may only ever be written as a whole `{{variable}}`.
pub(crate) fn check_credential(field: &str, value: &str) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() || (value.starts_with("{{") && value.ends_with("}}")) {
        Ok(())
    } else {
        Err(format!(
            "'{field}' may only be a {{{{variable}}}} reference; literal secrets are refused — the user fills the value in the GUI"
        ))
    }
}

fn parse_kv(args: &Value, key: &str) -> Option<Vec<KeyValue>> {
    args.get(key).and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(|item| {
                Some(KeyValue {
                    id: uuid::Uuid::new_v4().to_string(),
                    key: item.get("key")?.as_str()?.to_owned(),
                    value: item
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    enabled: item.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                })
            })
            .collect()
    })
}

/// Applies the request fields present in `args` to `request`.
#[allow(clippy::too_many_lines)]
pub(crate) fn apply_request_fields(request: &mut SavedRequest, args: &Value) -> Result<(), String> {
    if let Some(name) = s(args, "name") {
        check_name(name)?;
        request.name.clone_from(&name.trim().to_owned());
    }
    if let Some(method) = s(args, "method") {
        request.method = method
            .parse::<HttpMethod>()
            .map_err(|_| format!("unknown method '{method}'"))?;
    }
    if let Some(url) = s(args, "url") {
        request.url.clone_from(&url.to_owned());
    }
    if let Some(params) = parse_kv(args, "params") {
        request.params = params;
    }
    if let Some(headers) = parse_kv(args, "headers") {
        for header in &headers {
            if is_credential_name(&header.key) {
                check_credential(&header.key, &header.value)?;
            }
        }
        request.headers = headers;
    }
    if let Some(body_type) = s(args, "body_type") {
        request.body_type = match body_type {
            "none" => BodyType::None,
            "form-data" | "form" => BodyType::FormData,
            "x-www-form-urlencoded" | "urlencoded" => BodyType::UrlEncoded,
            "raw" | "json" => BodyType::Raw(RawBodyType::Json),
            "xml" => BodyType::Raw(RawBodyType::Xml),
            "text" => BodyType::Raw(RawBodyType::Text),
            "html" => BodyType::Raw(RawBodyType::Html),
            "javascript" => BodyType::Raw(RawBodyType::JavaScript),
            "graphql" => BodyType::GraphQL,
            "binary" | "file" => BodyType::Binary,
            other => return Err(format!("unknown body_type '{other}'")),
        };
    }
    if let Some(body) = s(args, "body") {
        request.body.clone_from(&body.to_owned());
        if request.body_type == BodyType::None && !body.is_empty() {
            request.body_type = BodyType::Raw(RawBodyType::Json);
        }
    }
    if let Some(name) = s(args, "binary_file_name") {
        request.binary_body.file_name = (!name.trim().is_empty()).then(|| name.trim().to_owned());
    }
    if let Some(mime) = s(args, "binary_mime_type") {
        request.binary_body.mime_type = (!mime.trim().is_empty()).then(|| mime.trim().to_owned());
    }
    if let Some(vars) = s(args, "graphql_variables") {
        request.graphql_variables.clone_from(&vars.to_owned());
    }
    if let Some(fields) = args.get("form_fields").and_then(Value::as_array) {
        request.form_data_fields = fields
            .iter()
            .filter_map(|item| {
                Some(FormField {
                    id: uuid::Uuid::new_v4().to_string(),
                    key: item.get("key")?.as_str()?.to_owned(),
                    value: item
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    field_type: FormFieldType::Text,
                    enabled: item.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                    file_name: None,
                    file_data: None,
                    file_path: None,
                    file_size: None,
                    mime_type: None,
                })
            })
            .collect();
    }
    if let Some(auth) = s(args, "auth_type") {
        request.auth_type = match auth {
            "none" => AuthType::None,
            "basic" => AuthType::Basic,
            "bearer" => AuthType::Bearer,
            "api_key" | "apikey" => AuthType::ApiKey,
            "cookie" => AuthType::Cookie,
            "oauth2" => AuthType::OAuth2,
            "digest" => AuthType::Digest,
            "jwt" | "jwt-user" => AuthType::JwtUser,
            "aws_v4" | "awsv4" => AuthType::AwsV4,
            "oauth1" => AuthType::OAuth1,
            "ntlm" => AuthType::Ntlm,
            other => {
                return Err(format!(
                    "unknown auth_type '{other}'; use none/basic/bearer/api_key/cookie/oauth2/digest/jwt/aws_v4/oauth1/ntlm with {{{{variables}}}} for credentials"
                ));
            }
        };
    }
    // Credential slots: a {{variable}} reference or nothing, for
    // every auth scheme the app can send — never a literal secret.
    for (key, slot) in [
        ("bearer_token", &mut request.bearer_token),
        ("basic_pass", &mut request.basic_pass),
        ("api_key_value", &mut request.api_key_value),
        ("cookie_string", &mut request.cookie_string),
        ("oauth_client_secret", &mut request.oauth_client_secret),
        ("oauth_access_token", &mut request.oauth_access_token),
        ("oauth_refresh_token", &mut request.oauth_refresh_token),
        ("oauth_password", &mut request.oauth_password),
        ("digest_pass", &mut request.digest_pass),
        ("jwt_secret", &mut request.jwt_secret),
        ("aws_secret_access_key", &mut request.aws_secret_access_key),
        ("aws_session_token", &mut request.aws_session_token),
        (
            "oauth1_consumer_secret",
            &mut request.oauth1_consumer_secret,
        ),
        ("oauth1_access_token", &mut request.oauth1_access_token),
        (
            "oauth1_access_token_secret",
            &mut request.oauth1_access_token_secret,
        ),
        ("ntlm_pass", &mut request.ntlm_pass),
    ] {
        if let Some(value) = s(args, key) {
            check_credential(key, value)?;
            slot.clone_from(&value.to_owned());
        }
    }
    // Plain (non-credential) auth fields.
    for (key, slot) in [
        ("basic_user", &mut request.basic_user),
        ("api_key_name", &mut request.api_key_name),
        ("oauth_grant", &mut request.oauth_grant),
        ("oauth_token_url", &mut request.oauth_token_url),
        ("oauth_auth_url", &mut request.oauth_auth_url),
        ("oauth_device_url", &mut request.oauth_device_url),
        ("oauth_revoke_url", &mut request.oauth_revoke_url),
        ("oauth_client_id", &mut request.oauth_client_id),
        ("oauth_scopes", &mut request.oauth_scopes),
        ("oauth_username", &mut request.oauth_username),
        (
            "oauth_credentials_placement",
            &mut request.oauth_credentials_placement,
        ),
        ("digest_user", &mut request.digest_user),
        ("jwt_subject", &mut request.jwt_subject),
        ("jwt_algo", &mut request.jwt_algo),
        ("aws_access_key_id", &mut request.aws_access_key_id),
        ("aws_service", &mut request.aws_service),
        ("aws_region", &mut request.aws_region),
        ("aws_profile_name", &mut request.aws_profile_name),
        ("oauth1_consumer_key", &mut request.oauth1_consumer_key),
        ("oauth1_callback_url", &mut request.oauth1_callback_url),
        (
            "oauth1_signature_method",
            &mut request.oauth1_signature_method,
        ),
        ("oauth1_realm", &mut request.oauth1_realm),
        ("oauth1_placement", &mut request.oauth1_placement),
        ("ntlm_user", &mut request.ntlm_user),
        ("ntlm_domain", &mut request.ntlm_domain),
    ] {
        if let Some(value) = s(args, key) {
            slot.clone_from(&value.to_owned());
        }
    }
    if let Some(timeout) = args.get("timeout_ms").and_then(Value::as_u64) {
        request.timeout_ms = (timeout > 0).then_some(timeout);
    }
    if let Some(verify) = args.get("verify_tls").and_then(Value::as_bool) {
        request.network.verify_tls = Some(verify);
    }
    if let Some(proxy) = s(args, "proxy") {
        // A proxy URL can carry a password; only a variable may.
        if proxy.contains('@') && !proxy.contains("{{") {
            return Err(
                "'proxy' carries credentials; write it as a {{variable}} reference".to_owned(),
            );
        }
        request.network.proxy = (!proxy.is_empty()).then(|| proxy.to_owned());
    }
    if let Some(follow) = args.get("follow_redirects").and_then(Value::as_bool) {
        request.network.follow_redirects = follow;
    }
    if let Some(max) = args.get("max_redirects").and_then(Value::as_u64) {
        request.network.max_redirects = u32::try_from(max).unwrap_or(u32::MAX);
    }
    if let Some(location) = s(args, "api_key_location") {
        request.api_key_location = match location {
            "header" => ApiKeyLocation::Header,
            "query" => ApiKeyLocation::Query,
            other => return Err(format!("unknown api_key_location '{other}'")),
        };
    }
    if let Some(script) = s(args, "pre_request_script") {
        request.pre_request_script.clone_from(&script.to_owned());
    }
    if let Some(script) = s(args, "test_script") {
        request.test_script.clone_from(&script.to_owned());
    }
    if let Some(assertions) = args.get("assertions").and_then(Value::as_array) {
        request.assertions = assertions
            .iter()
            .filter_map(|item| {
                Some(Assertion {
                    expression: item.get("expression")?.as_str()?.to_owned(),
                    operator: item.get("operator")?.as_str()?.to_owned(),
                    value: item
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    enabled: item.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                })
            })
            .collect();
    }
    if let Some(tags) = str_list(args, "tags") {
        request.tags = tags;
    }
    if let Some(docs) = s(args, "docs") {
        request.docs.clone_from(&docs.to_owned());
    }
    if let Some(description) = s(args, "description") {
        request.description.clone_from(&description.to_owned());
    }
    Ok(())
}

fn env_json(env: &AppEnvironment, with_values: bool) -> Value {
    let mut names: BTreeSet<&String> = env.variables.keys().collect();
    names.extend(env.var_meta.keys());
    json!({
        "name": env.name,
        "extends": env.extends,
        "variables": names.into_iter().map(|name| {
            let meta = env.var_meta.get(name);
            let secret = meta.is_some_and(|m| m.secret)
                || nyawit_store::env_secrets::is_secret_variable(
                    env, name, env.variables.get(name).map_or("", String::as_str));
            let mut entry = json!({
                "name": name,
                "secret": secret,
                "enabled": meta.is_none_or(|m| m.enabled),
                "description": meta.and_then(|m| m.description.clone()),
            });
            if with_values && !secret {
                entry["value"] = json!(env.variables.get(name).cloned().unwrap_or_default());
            }
            entry
        }).collect::<Vec<_>>(),
    })
}

fn reid(group: &mut ImportedGroup) {
    group.id = uuid::Uuid::new_v4().to_string();
    for request in &mut group.requests {
        request.id = uuid::Uuid::new_v4().to_string();
        request.group_id = Some(group.id.clone());
    }
    for child in &mut group.groups {
        child.parent_id.clone_from(&group.id);
        reid(child);
    }
}

/// The deep collection check behind `collection.validate`: every
/// issue an agent building a frontend (or the human reviewing one)
/// would trip over, with severity and path. `valid` means no
/// errors; warnings (no example to type from, a literal credential
/// the user typed) do not block.
#[allow(clippy::too_many_lines)] // every collection check in one report
pub(crate) fn validate_collection(loaded: &Loaded) -> Value {
    let imported = &loaded.imported;
    let mut defined: BTreeSet<String> = imported.collection.variables.keys().cloned().collect();
    defined.extend(imported.collection.defaults.variables.keys().cloned());
    defined.extend(
        imported
            .collection
            .defaults
            .secret_variables
            .keys()
            .cloned(),
    );
    for env in &loaded.environments {
        defined.extend(env.variables.keys().cloned());
        defined.extend(env.var_meta.keys().cloned());
    }
    let mut issues: Vec<Value> = Vec::new();
    let mut issue = |severity: &str, path: &str, message: String| {
        issues.push(json!({"severity": severity, "path": path, "message": message}));
    };
    let mut seen_paths: BTreeSet<String> = BTreeSet::new();
    let mut unresolved: BTreeSet<String> = BTreeSet::new();
    for (path, request) in all_paths(imported) {
        if !seen_paths.insert(path.to_lowercase()) {
            issue(
                "error",
                &path,
                "another request has this path (case-insensitively); paths must be unique"
                    .to_owned(),
            );
        }
        if request.url.trim().is_empty() {
            issue("error", &path, "the URL is empty".to_owned());
        }
        // Variables used anywhere a value can carry one.
        let mut texts: Vec<String> = vec![
            request.url.clone(),
            request.body.clone(),
            request.graphql_variables.clone(),
            request.bearer_token.clone(),
            request.basic_pass.clone(),
            request.api_key_value.clone(),
            request.oauth_client_secret.clone(),
            request.oauth_access_token.clone(),
        ];
        texts.extend(request.headers.iter().map(|h| h.value.clone()));
        texts.extend(request.params.iter().map(|p| p.value.clone()));
        texts.extend(request.form_data_fields.iter().map(|f| f.value.clone()));
        let defaults = defaults_for_path(imported, &path);
        let mut local_defined = defined.clone();
        local_defined.extend(defaults.variables.keys().cloned());
        local_defined.extend(defaults.secret_variables.keys().cloned());
        for text in &texts {
            for name in variable_names(text) {
                if !local_defined.contains(&name) && !name.starts_with('$') {
                    unresolved.insert(name.clone());
                    issue(
                        "warning",
                        &path,
                        format!(
                            "{{{{{name}}}}} is not defined by any collection variable, defaults or collection environment"
                        ),
                    );
                }
            }
        }
        if matches!(request.body_type, BodyType::Raw(RawBodyType::Json))
            && !request.body.trim().is_empty()
            && !request.body.contains("{{")
            && serde_json::from_str::<Value>(&request.body).is_err()
        {
            issue("error", &path, "the JSON body does not parse".to_owned());
        }
        if request.body_type == BodyType::GraphQL
            && !request.graphql_variables.trim().is_empty()
            && !request.graphql_variables.contains("{{")
            && serde_json::from_str::<Value>(&request.graphql_variables).is_err()
        {
            issue(
                "error",
                &path,
                "the GraphQL variables do not parse as JSON".to_owned(),
            );
        }
        // A literal credential in the file: the user may have typed
        // it, but it will be committed with the collection.
        let mut clean = request.clone();
        strip_secrets(&mut clean);
        if clean.bearer_token != request.bearer_token
            || clean.basic_pass != request.basic_pass
            || clean.api_key_value != request.api_key_value
            || clean.oauth_client_secret != request.oauth_client_secret
            || clean.oauth_access_token != request.oauth_access_token
        {
            issue(
                "warning",
                &path,
                "a literal credential is stored in this request; move it to a secret environment variable and reference {{variable}}".to_owned(),
            );
        }
        let mut example_names: BTreeSet<&str> = BTreeSet::new();
        for example in &request.examples {
            if !example_names.insert(example.name.as_str()) {
                issue(
                    "error",
                    &path,
                    format!("two examples are named '{}'", example.name),
                );
            }
            if !(100..=599).contains(&example.response.status) {
                issue(
                    "warning",
                    &path,
                    format!(
                        "example '{}' has status {}, not an HTTP status",
                        example.name, example.response.status
                    ),
                );
            }
        }
        if request.examples.is_empty() {
            issue(
                "warning",
                &path,
                "no saved example: a frontend cannot be typed from this request until one is sent and saved (example.from_last_response) or written".to_owned(),
            );
        }
    }
    let errors = issues.iter().filter(|i| i["severity"] == "error").count();
    json!({
        "valid": errors == 0,
        "requests": imported.all_requests().len(),
        "errors": errors,
        "warnings": issues.len() - errors,
        "issues": issues,
        "unresolved_variables": unresolved.into_iter().collect::<Vec<_>>(),
    })
}

/// The defaults at `chain` (collection root when empty), as the
/// agent may see them: credential values masked unless they are
/// `{{variable}}` references, secret variables named only.
pub(crate) fn defaults_json(defaults: &CollectionDefaults, path: &str) -> Value {
    let masked = |value: &str| {
        if value.is_empty() || value.starts_with("{{") {
            value.to_owned()
        } else {
            "••••••".to_owned()
        }
    };
    let mut probe = SavedRequest::new_in(String::new(), String::new());
    defaults.auth.apply_to(&mut probe);
    json!({
        "path": path,
        "headers": defaults.headers.iter().map(|h| json!({
            "key": h.key,
            "value": if is_credential_name(&h.key) { masked(&h.value) } else { h.value.clone() },
            "enabled": h.enabled,
        })).collect::<Vec<_>>(),
        "variables": defaults.variables.iter().map(|(name, value)| json!({
            "name": name,
            "value": if is_credential_name(name) { masked(value) } else { value.clone() },
            "description": defaults.variable_descriptions.get(name),
            "enabled": !defaults.disabled_variables.contains(name),
        })).collect::<Vec<_>>(),
        "secret_variables": defaults.secret_variables.keys().collect::<Vec<_>>(),
        "auth_type": probe.auth_type.as_str(),
        "auth": {
            "bearer_token": masked(&probe.bearer_token),
            "basic_user": probe.basic_user,
            "api_key_name": probe.api_key_name,
            "api_key_value": masked(&probe.api_key_value),
            "oauth_grant": probe.oauth_grant,
            "oauth_token_url": probe.oauth_token_url,
            "oauth_auth_url": probe.oauth_auth_url,
            "oauth_client_id": probe.oauth_client_id,
            "oauth_scopes": probe.oauth_scopes,
            "digest_user": probe.digest_user,
            "jwt_subject": probe.jwt_subject,
            "jwt_algo": probe.jwt_algo,
            "aws_service": probe.aws_service,
            "aws_region": probe.aws_region,
        },
        "pre_request_script": mask_secret_text(&defaults.pre_request_script),
        "test_script": mask_secret_text(&defaults.test_script),
        "assertions": defaults.assertions.iter().map(|a| json!({
            "expression": a.expression, "operator": a.operator,
            "value": a.value, "enabled": a.enabled,
        })).collect::<Vec<_>>(),
        "preset_method": defaults.preset_method,
        "preset_url": defaults.preset_url,
        "preset_body_type": defaults.preset_body_type,
        "proxy_mode": defaults.proxy_mode,
        "proxy_url": mask_secret_text(&defaults.proxy_url),
        "proxy_no_proxy": defaults.proxy_no_proxy,
        "client_cert_path": defaults.client_cert_path,
        "client_key_path": defaults.client_key_path,
        "ca_cert_path": defaults.ca_cert_path,
    })
}

/// Applies the `defaults.set` fields present in `args`.
pub(crate) fn apply_defaults(
    defaults: &mut CollectionDefaults,
    args: &Value,
) -> Result<(), String> {
    if let Some(headers) = parse_kv(args, "headers") {
        for header in &headers {
            if is_credential_name(&header.key) {
                check_credential(&header.key, &header.value)?;
            }
        }
        defaults.headers = headers;
    }
    if let Some(vars) = args.get("variables").and_then(Value::as_object) {
        for (name, value) in vars {
            let value = value.as_str().unwrap_or_default();
            if is_credential_name(name) {
                check_credential(name, value)?;
            }
            defaults.variables.insert(name.clone(), value.to_owned());
            defaults.secret_variables.remove(name);
            defaults.disabled_variables.remove(name);
        }
    }
    if let Some(auth) = args.get("auth") {
        if !auth.is_object() {
            return Err("'auth' must be an object of auth fields".to_owned());
        }
        // Through a probe request, so every credential check
        // request.create applies applies here too.
        let mut probe = SavedRequest::new_in(String::new(), String::new());
        defaults.auth.apply_to(&mut probe);
        apply_request_fields(&mut probe, auth)?;
        defaults.auth = AuthDefaults::from_request(&probe);
    }
    if let Some(script) = s(args, "pre_request_script") {
        defaults.pre_request_script.clone_from(&script.to_owned());
    }
    if let Some(script) = s(args, "test_script") {
        defaults.test_script.clone_from(&script.to_owned());
    }
    if let Some(assertions) = args.get("assertions").and_then(Value::as_array) {
        defaults.assertions = assertions
            .iter()
            .filter_map(|item| {
                Some(Assertion {
                    expression: item.get("expression")?.as_str()?.to_owned(),
                    operator: item.get("operator")?.as_str()?.to_owned(),
                    value: item
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    enabled: item.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                })
            })
            .collect();
    }
    for (key, slot) in [
        ("preset_method", &mut defaults.preset_method),
        ("preset_url", &mut defaults.preset_url),
        ("preset_body_type", &mut defaults.preset_body_type),
        ("proxy_mode", &mut defaults.proxy_mode),
        ("proxy_url", &mut defaults.proxy_url),
        ("proxy_no_proxy", &mut defaults.proxy_no_proxy),
        ("client_cert_path", &mut defaults.client_cert_path),
        ("client_key_path", &mut defaults.client_key_path),
        ("ca_cert_path", &mut defaults.ca_cert_path),
    ] {
        if let Some(value) = s(args, key) {
            if key == "proxy_url" && value.contains('@') && !value.contains("{{") {
                return Err(
                    "'proxy_url' carries credentials; write it as a {{variable}} reference"
                        .to_owned(),
                );
            }
            slot.clone_from(&value.to_owned());
        }
    }
    defaults.normalize();
    Ok(())
}

/// The defaults in force for the request at `path`: collection,
/// then ancestor folders root-first — the same merge the GUI
/// runner applies (`requests_with_defaults`), found by path.
pub(crate) fn defaults_for_path(imported: &ImportedCollection, path: &str) -> CollectionDefaults {
    let (chain, _) = split_path(path).unwrap_or_default();
    let mut defaults = imported.collection.defaults.clone();
    let mut prefix: Vec<String> = Vec::new();
    for segment in &chain {
        prefix.push(segment.clone());
        if let Some(group) = find_group(&imported.groups, &prefix) {
            defaults = group.defaults.merged_over(&defaults);
        }
    }
    defaults
}

#[allow(clippy::too_many_lines)]
pub(crate) fn run(
    executor: &Executor,
    allowed: &AllowedCollection,
    tool: &str,
    args: &Value,
) -> Result<Value, String> {
    match tool {
        "request.send"
        | "runner.run"
        | "runner.report"
        | "request.probe"
        | "protocol.probe"
        | "request.debug_script" => {
            return send::run(executor, allowed, tool, args);
        }
        "scenario.list" | "scenario.run" | "scenario.report" => {
            return send::scenario(executor, allowed, tool, args);
        }
        "collection.search"
        | "request.codegen"
        | "collection.export"
        | "collection.import"
        | "request.bulk_update"
        | "collection.schema"
        | "collection.codegen_typescript"
        | "collection.bulk_apply" => {
            return crate::extra::run(executor, allowed, tool, args);
        }
        _ => {}
    }
    let mut loaded = load(allowed)?;
    let imported = &mut loaded.imported;
    match tool {
        "collection.info" => Ok(json!({
            "handle": allowed.handle,
            "name": imported.collection.name,
            "description": mask_secret_text(&imported.collection.description),
            "docs": mask_secret_text(&imported.collection.docs),
            "tags": imported.collection.tags,
            "folders": imported.all_groups().len(),
            "requests": imported.all_requests().len(),
            "environments": loaded.environments.iter().map(|e| e.name.clone()).collect::<Vec<_>>(),
        })),
        "collection.tree" => Ok(tree_json(imported)),
        "collection.update_docs" => {
            imported
                .collection
                .docs
                .clone_from(&req_s(args, "docs")?.to_owned());
            if let Some(description) = s(args, "description") {
                imported
                    .collection
                    .description
                    .clone_from(&description.to_owned());
            }
            if let Some(tags) = str_list(args, "tags") {
                imported.collection.tags = tags;
            }
            save(&loaded)?;
            Ok(json!({"updated": true}))
        }
        "collection.variables" => Ok(json!({
            "variables": imported.collection.variables.iter().map(|(name, value)| json!({
                "name": name,
                "value": if is_credential_name(name) && !value.starts_with("{{") { "••••••".to_owned() } else { value.clone() },
                "description": imported.collection.variable_descriptions.get(name),
            })).collect::<Vec<_>>(),
        })),
        "collection.set_variable" => {
            let name = req_s(args, "name")?.trim().to_owned();
            let value = req_s(args, "value")?.to_owned();
            if is_credential_name(&name) {
                check_credential(&name, &value)?;
            }
            imported.collection.variables.insert(name.clone(), value);
            if let Some(description) = s(args, "description") {
                imported
                    .collection
                    .variable_descriptions
                    .insert(name, description.to_owned());
            }
            save(&loaded)?;
            Ok(json!({"updated": true}))
        }
        "collection.validate" => Ok(validate_collection(&loaded)),
        "folder.create" => {
            let parent = chain_of(s(args, "parent").unwrap_or_default())?;
            let name = req_s(args, "name")?;
            let mut chain = parent;
            chain.extend(chain_of(name)?);
            if chain.is_empty() {
                return Err("folder name is empty".to_owned());
            }
            ensure_folder(imported, &chain);
            if let Some(docs) = s(args, "docs")
                && let Some(group) = find_group_mut(&mut imported.groups, &chain)
            {
                group.docs.clone_from(&docs.to_owned());
            }
            save(&loaded)?;
            Ok(json!({"path": chain.join("/"), "created": true}))
        }
        "folder.update_docs" => {
            let chain = chain_of(req_s(args, "path")?)?;
            let group = find_group_mut(&mut imported.groups, &chain)
                .ok_or_else(|| format!("no folder at '{}'", chain.join("/")))?;
            if let Some(docs) = s(args, "docs") {
                group.docs.clone_from(&docs.to_owned());
            }
            if let Some(description) = s(args, "description") {
                group.description.clone_from(&description.to_owned());
            }
            if let Some(tags) = str_list(args, "tags") {
                group.tags = tags;
            }
            save(&loaded)?;
            Ok(json!({"path": chain.join("/"), "updated": true}))
        }
        "item.rename" => {
            let path = req_s(args, "path")?;
            let new_name = req_s(args, "new_name")?.trim().to_owned();
            check_name(&new_name)?;
            let (chain, leaf) = split_path(path)?;
            if let Some(requests) = requests_at_mut(imported, &chain)
                && let Some(request) = requests.iter_mut().find(|r| r.name == leaf)
            {
                request.name.clone_from(&new_name);
            } else {
                let mut folder_chain = chain.clone();
                folder_chain.push(leaf);
                let group = find_group_mut(&mut imported.groups, &folder_chain)
                    .ok_or_else(|| format!("no item at '{path}' in this collection"))?;
                group.name.clone_from(&new_name);
            }
            save(&loaded)?;
            let mut new_chain = chain;
            new_chain.push(new_name);
            Ok(json!({"path": new_chain.join("/"), "renamed": true}))
        }
        "item.move" => {
            let path = req_s(args, "path")?;
            let dest = chain_of(req_s(args, "folder")?)?;
            let (chain, leaf) = split_path(path)?;
            ensure_folder(imported, &dest);
            // Request first, then folder.
            let moved_request = requests_at_mut(imported, &chain).and_then(|requests| {
                requests
                    .iter()
                    .position(|r| r.name == leaf)
                    .map(|index| requests.remove(index))
            });
            if let Some(request) = moved_request {
                let group_id = if dest.is_empty() {
                    None
                } else {
                    find_group(&imported.groups, &dest).map(|g| g.id.clone())
                };
                let mut request = request;
                request.group_id = group_id;
                requests_at_mut(imported, &dest)
                    .ok_or_else(|| "destination folder vanished".to_owned())?
                    .push(request);
            } else {
                let mut folder_chain = chain.clone();
                folder_chain.push(leaf.clone());
                if dest.starts_with(&folder_chain) {
                    return Err("a folder cannot be moved into itself".to_owned());
                }
                let group = groups_at_mut(imported, &chain).and_then(|groups| {
                    groups
                        .iter()
                        .position(|g| g.name == leaf)
                        .map(|index| groups.remove(index))
                });
                let mut group =
                    group.ok_or_else(|| format!("no item at '{path}' in this collection"))?;
                let (parent_id, parent_is_collection) = if dest.is_empty() {
                    (imported.collection.id.clone(), true)
                } else {
                    (
                        find_group(&imported.groups, &dest)
                            .map(|g| g.id.clone())
                            .ok_or_else(|| "destination folder vanished".to_owned())?,
                        false,
                    )
                };
                group.parent_id = parent_id;
                group.parent_is_collection = parent_is_collection;
                groups_at_mut(imported, &dest)
                    .ok_or_else(|| "destination folder vanished".to_owned())?
                    .push(group);
            }
            save(&loaded)?;
            let mut new_path = dest;
            new_path.push(leaf);
            Ok(json!({"path": new_path.join("/"), "moved": true}))
        }
        "item.clone" => {
            let path = req_s(args, "path")?;
            let (chain, leaf) = split_path(path)?;
            if let Some(original) = requests_at(imported, &chain)
                .and_then(|requests| requests.iter().find(|r| r.name == leaf))
                .cloned()
            {
                let mut copy = original;
                copy.id = uuid::Uuid::new_v4().to_string();
                copy.name = format!("{} copy", copy.name);
                let new_name = copy.name.clone();
                requests_at_mut(imported, &chain)
                    .ok_or_else(|| "folder vanished".to_owned())?
                    .push(copy);
                save(&loaded)?;
                let mut new_path = chain;
                new_path.push(new_name);
                return Ok(json!({"path": new_path.join("/"), "cloned": true}));
            }
            let mut folder_chain = chain.clone();
            folder_chain.push(leaf.clone());
            let original = find_group(&imported.groups, &folder_chain)
                .cloned()
                .ok_or_else(|| format!("no item at '{path}' in this collection"))?;
            let mut copy = original;
            copy.name = format!("{} copy", copy.name);
            let new_name = copy.name.clone();
            reid(&mut copy);
            groups_at_mut(imported, &chain)
                .ok_or_else(|| "folder vanished".to_owned())?
                .push(copy);
            save(&loaded)?;
            let mut new_path = chain;
            new_path.push(new_name);
            Ok(json!({"path": new_path.join("/"), "cloned": true}))
        }
        "item.delete" => {
            let path = req_s(args, "path")?;
            let (chain, leaf) = split_path(path)?;
            let removed_request = requests_at_mut(imported, &chain).is_some_and(|requests| {
                let before = requests.len();
                requests.retain(|r| r.name != leaf);
                requests.len() != before
            });
            if !removed_request {
                let removed_folder = groups_at_mut(imported, &chain).is_some_and(|groups| {
                    let before = groups.len();
                    groups.retain(|g| g.name != leaf);
                    groups.len() != before
                });
                if !removed_folder {
                    return Err(format!("no item at '{path}' in this collection"));
                }
            }
            save(&loaded)?;
            Ok(json!({"path": path, "deleted": true}))
        }
        "request.list" => {
            let folder = s(args, "folder").unwrap_or_default();
            let paths = all_paths(imported);
            Ok(json!({
                "requests": paths.iter()
                    .filter(|(path, _)| folder.is_empty() || path.starts_with(&format!("{folder}/")))
                    .map(|(path, request)| {
                        let prefix = path.rsplit_once('/').map_or("", |(p, _)| p);
                        request_summary(request, prefix)
                    })
                    .collect::<Vec<_>>(),
            }))
        }
        "request.get" => {
            let path = req_s(args, "path")?;
            Ok(request_json(find_request(imported, path)?, path))
        }
        "request.create" => {
            let folder = chain_of(s(args, "folder").unwrap_or_default())?;
            let name = req_s(args, "name")?.trim().to_owned();
            check_name(&name)?;
            ensure_folder(imported, &folder);
            if requests_at(imported, &folder)
                .is_some_and(|requests| requests.iter().any(|r| r.name == name))
            {
                return Err(format!(
                    "a request named '{name}' already exists in that folder; use request.update"
                ));
            }
            let mut request = SavedRequest::new_in(imported.collection.id.clone(), name.clone());
            request.group_id = if folder.is_empty() {
                None
            } else {
                find_group(&imported.groups, &folder).map(|g| g.id.clone())
            };
            apply_request_fields(&mut request, args)?;
            requests_at_mut(imported, &folder)
                .ok_or_else(|| "folder vanished".to_owned())?
                .push(request);
            save(&loaded)?;
            let mut path = folder;
            path.push(name);
            let path = path.join("/");
            Ok(request_json_with_warning(
                find_request(&loaded.imported, &path)?,
                &path,
            ))
        }
        "request.update" => {
            let path = req_s(args, "path")?.to_owned();
            let request = find_request_mut(imported, &path)?;
            apply_request_fields(request, args)?;
            let new_name = request.name.clone();
            save(&loaded)?;
            let (chain, _) = split_path(&path)?;
            let mut new_path = chain;
            new_path.push(new_name);
            let new_path = new_path.join("/");
            Ok(request_json_with_warning(
                find_request(&loaded.imported, &new_path)?,
                &new_path,
            ))
        }
        "request.to_curl" => {
            let path = req_s(args, "path")?;
            // Like codegen, and for the same reason: this is a
            // Read tool, so the request is stripped and secret or
            // credential-named environment values are masked
            // *before* resolving — resolving first and masking by
            // shape afterwards would carry a real secret out
            // under any innocuous header or body field that
            // referenced it.
            let request = crate::extra::sanitized(find_request(imported, path)?);
            let mut env = send::resolve_env(&loaded, args, executor.state_dir())?;
            if let Some(env) = &mut env {
                send::mask_secret_env_values(env);
            }
            let model = nyawit_core::domain::model::Request::from(request);
            let resolved = model.resolve(env.as_ref());
            let curl = nyawit_formats::curl::export(&resolved)?;
            Ok(json!({"curl": mask_curl(&curl)}))
        }
        "environment.list" => Ok(json!({
            "environments": loaded.environments.iter().map(|e| env_json(e, false)).collect::<Vec<_>>(),
        })),
        "environment.get" => {
            let name = req_s(args, "name")?;
            let env = loaded
                .environments
                .iter()
                .find(|e| e.name == name)
                .ok_or_else(|| format!("no collection environment named '{name}'"))?;
            Ok(env_json(env, true))
        }
        "environment.create" => {
            let name = req_s(args, "name")?.trim().to_owned();
            check_name(&name)?;
            if loaded.environments.iter().any(|e| e.name == name) {
                return Err(format!("environment '{name}' already exists"));
            }
            let mut env = AppEnvironment {
                id: uuid::Uuid::new_v4().to_string(),
                name: name.clone(),
                variables: Default::default(),
                is_active: false,
                var_meta: Default::default(),
                extends: None,
            };
            if let Some(vars) = args.get("variables").and_then(Value::as_object) {
                for (key, value) in vars {
                    let value = value.as_str().unwrap_or_default();
                    if is_credential_name(key) {
                        check_credential(key, value)?;
                    }
                    env.variables.insert(key.clone(), value.to_owned());
                }
            }
            loaded.environments.push(env);
            save(&loaded)?;
            Ok(json!({"name": name, "created": true}))
        }
        "environment.set_variable" => {
            let env_name = req_s(args, "environment")?;
            let name = req_s(args, "name")?.trim().to_owned();
            let value = req_s(args, "value")?.to_owned();
            if is_credential_name(&name) {
                check_credential(&name, &value)?;
            }
            let env = loaded
                .environments
                .iter_mut()
                .find(|e| e.name == env_name)
                .ok_or_else(|| format!("no collection environment named '{env_name}'"))?;
            if env.var_meta.get(&name).is_some_and(|m| m.secret) {
                return Err(format!(
                    "'{name}' is marked secret; only the user fills secret values in the GUI"
                ));
            }
            env.variables.insert(name.clone(), value);
            if let Some(description) = s(args, "description") {
                env.var_meta.entry(name).or_default().description = Some(description.to_owned());
            }
            save(&loaded)?;
            Ok(json!({"updated": true}))
        }
        "environment.delete_variable" => {
            let env_name = req_s(args, "environment")?;
            let name = req_s(args, "name")?;
            let env = loaded
                .environments
                .iter_mut()
                .find(|e| e.name == env_name)
                .ok_or_else(|| format!("no collection environment named '{env_name}'"))?;
            env.variables.remove(name);
            env.var_meta.remove(name);
            save(&loaded)?;
            Ok(json!({"deleted": true}))
        }
        "environment.delete" => {
            let name = req_s(args, "name")?;
            let before = loaded.environments.len();
            loaded.environments.retain(|e| e.name != name);
            if loaded.environments.len() == before {
                return Err(format!("no collection environment named '{name}'"));
            }
            save(&loaded)?;
            Ok(json!({"deleted": true}))
        }
        "git.status" => git_status(&loaded.root),
        "git.diff" => git_diff(&loaded.root, s(args, "file")),
        "example.list" => {
            let path = req_s(args, "path")?;
            let request = find_request(imported, path)?;
            Ok(json!({
                "examples": request.examples.iter().map(|e| json!({
                    "name": e.name, "status": e.response.status,
                    "description": e.description,
                })).collect::<Vec<_>>(),
            }))
        }
        "example.get" => {
            let path = req_s(args, "path")?;
            let name = req_s(args, "name")?;
            let request = find_request(imported, path)?;
            let example = request
                .examples
                .iter()
                .find(|e| e.name == name)
                .ok_or_else(|| format!("no example named '{name}' on '{path}'"))?;
            Ok(example_json(example))
        }
        "example.create" | "example.update" => {
            let path = req_s(args, "path")?.to_owned();
            let name = req_s(args, "name")?.trim().to_owned();
            check_name(&name)?;
            let request = find_request_mut(imported, &path)?;
            let existing = request.examples.iter().position(|e| e.name == name);
            if tool == "example.create" && existing.is_some() {
                return Err(format!(
                    "example '{name}' already exists; use example.update"
                ));
            }
            let index = match existing {
                Some(index) => index,
                None => {
                    request.examples.push(RequestExample {
                        name: name.clone(),
                        description: String::new(),
                        request: ExampleRequest {
                            method: request.method.clone(),
                            url: request.url.clone(),
                            headers: Vec::new(),
                            params: Vec::new(),
                            body_type: request.body_type,
                            body: request.body.clone(),
                        },
                        response: ExampleResponse {
                            status: 200,
                            status_text: String::new(),
                            headers: Vec::new(),
                            body_type: "json".to_owned(),
                            body: String::new(),
                        },
                    });
                    request.examples.len() - 1
                }
            };
            let example = &mut request.examples[index];
            if let Some(description) = s(args, "description") {
                example.description.clone_from(&description.to_owned());
            }
            if let Some(status) = args.get("status").and_then(Value::as_u64) {
                example.response.status = u16::try_from(status)
                    .map_err(|_| "status must be a valid HTTP status code".to_owned())?;
            }
            if let Some(text) = s(args, "status_text") {
                example.response.status_text.clone_from(&text.to_owned());
            }
            if let Some(headers) = parse_kv(args, "headers") {
                example.response.headers = headers;
            }
            if let Some(body_type) = s(args, "body_type") {
                example.response.body_type.clone_from(&body_type.to_owned());
            }
            if let Some(body) = s(args, "body") {
                example.response.body.clone_from(&body.to_owned());
            }
            let result = example_json(example);
            save(&loaded)?;
            Ok(result)
        }
        "example.delete" => {
            let path = req_s(args, "path")?;
            let name = req_s(args, "name")?;
            let request = find_request_mut(imported, path)?;
            let before = request.examples.len();
            request.examples.retain(|e| e.name != name);
            if request.examples.len() == before {
                return Err(format!("no example named '{name}' on '{path}'"));
            }
            save(&loaded)?;
            Ok(json!({"deleted": true}))
        }
        "example.from_last_response" => {
            let path = req_s(args, "path")?.to_owned();
            let name = req_s(args, "name")?.trim().to_owned();
            check_name(&name)?;
            let last = send::last_response(executor.state_dir(), &allowed.handle, &path)
                .ok_or_else(|| {
                    format!("no response recorded for '{path}'; send it first with request.send")
                })?;
            let request = find_request_mut(imported, &path)?;
            request.examples.retain(|e| e.name != name);
            request.examples.push(RequestExample {
                name: name.clone(),
                description: "From the last response".to_owned(),
                request: ExampleRequest {
                    method: request.method.clone(),
                    url: request.url.clone(),
                    headers: Vec::new(),
                    params: Vec::new(),
                    body_type: request.body_type,
                    body: request.body.clone(),
                },
                response: ExampleResponse {
                    status: u16::try_from(
                        last.get("status").and_then(Value::as_u64).unwrap_or(200),
                    )
                    .unwrap_or(200),
                    status_text: String::new(),
                    headers: last
                        .get("headers")
                        .and_then(Value::as_array)
                        .map_or_default(|rows| {
                            rows.iter()
                                .filter_map(|row| {
                                    Some(KeyValue {
                                        id: uuid::Uuid::new_v4().to_string(),
                                        key: row.get("key")?.as_str()?.to_owned(),
                                        value: row
                                            .get("value")
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_owned(),
                                        enabled: true,
                                    })
                                })
                                .collect()
                        }),
                    body_type: "json".to_owned(),
                    body: last
                        .get("body")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                },
            });
            save(&loaded)?;
            Ok(json!({"name": name, "created": true}))
        }
        "docs.generate" => {
            let output = s(args, "output");
            let return_content = args
                .get("return_content")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if output.is_none() && !return_content {
                return Err(
                    "give 'output' (a path inside the collection), 'return_content': true, or both"
                        .to_owned(),
                );
            }
            if output.is_some() && !(allowed.permissions.write && !allowed.permissions.read_only) {
                return Err(
                    "writing docs into the collection needs the write permission; use return_content to read them instead"
                        .to_owned(),
                );
            }
            if let Some(output) = output {
                confined(&loaded.root, output)?;
            }
            let environments: Vec<AppEnvironment> = match s(args, "environment") {
                Some(name) => loaded
                    .environments
                    .iter()
                    .filter(|e| e.name == name)
                    .cloned()
                    .collect(),
                None => Vec::new(),
            };
            if let Some(name) = s(args, "environment")
                && environments.is_empty()
            {
                return Err(format!("no collection environment named '{name}'"));
            }
            let page = nyawit_formats::docs::generate(
                std::slice::from_ref(&loaded.imported),
                &environments,
            );
            let mut result = json!({"bytes": page.len()});
            if let Some(output) = output {
                write_confined(&loaded.root, output, &page)?;
                result["output"] = json!(output);
                result["written"] = json!(true);
            }
            if return_content {
                let cap = crate::fe::return_cap(args);
                let (content, truncated) = crate::fe::truncate_bytes(&page, cap);
                result["content"] = json!(content);
                result["content_truncated"] = json!(truncated);
            }
            Ok(result)
        }
        "collection.read_output" => {
            let path = req_s(args, "path")?;
            // Same confinement as writes: no .git, no managed
            // collection files, no symlink escape.
            let target = confined(&loaded.root, path)?;
            if crate::is_managed_output(std::path::Path::new(path)) {
                return Err(format!(
                    "'{path}' is part of the collection itself; use the structured tools to read it"
                ));
            }
            let bytes = std::fs::read(&target)
                .map_err(|e| format!("cannot read '{path}' inside the collection: {e}"))?;
            let text = String::from_utf8(bytes)
                .map_err(|_| format!("'{path}' is not UTF-8 text and cannot be returned"))?;
            let offset = args
                .get("offset")
                .and_then(Value::as_u64)
                .map_or(0, |n| usize::try_from(n).unwrap_or(usize::MAX))
                .min(text.len());
            let mut start = offset;
            while start < text.len() && !text.is_char_boundary(start) {
                start += 1;
            }
            let cap = crate::fe::return_cap(args);
            let (content, truncated) = crate::fe::truncate_bytes(&text[start..], cap);
            Ok(json!({
                "path": path,
                "bytes": text.len(),
                "offset": start,
                "content": content,
                "truncated": truncated,
                "next_offset": if truncated { json!(start + content.len()) } else { Value::Null },
            }))
        }
        "defaults.get" => {
            let chain = chain_of(s(args, "path").unwrap_or_default())?;
            if chain.is_empty() {
                Ok(defaults_json(&imported.collection.defaults, ""))
            } else {
                let group = find_group(&imported.groups, &chain)
                    .ok_or_else(|| format!("no folder at '{}'", chain.join("/")))?;
                Ok(defaults_json(&group.defaults, &chain.join("/")))
            }
        }
        "defaults.set" => {
            let chain = chain_of(s(args, "path").unwrap_or_default())?;
            if chain.is_empty() {
                apply_defaults(&mut imported.collection.defaults, args)?;
            } else {
                ensure_folder(imported, &chain);
                let group = find_group_mut(&mut imported.groups, &chain)
                    .ok_or_else(|| format!("no folder at '{}'", chain.join("/")))?;
                apply_defaults(&mut group.defaults, args)?;
            }
            save(&loaded)?;
            let defaults = if chain.is_empty() {
                &loaded.imported.collection.defaults
            } else {
                &find_group(&loaded.imported.groups, &chain)
                    .ok_or_else(|| "folder vanished".to_owned())?
                    .defaults
            };
            Ok(defaults_json(defaults, &chain.join("/")))
        }
        other => Err(format!("unknown tool '{other}'")),
    }
}

fn variable_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        names.push(after[..end].trim().to_owned());
        rest = &after[end + 2..];
    }
    names
}

fn mask_curl(curl: &str) -> String {
    // The exporter already resolved variables, so the command can
    // carry real values in headers, cookies, basic auth, the query
    // string and the body: mask every credential shape, not just
    // three header names.
    mask_secret_text(curl)
}

/// Repo root containing `root`, walking up like git itself; the agent
/// only ever sees paths relative to its collection.
fn repo_root(root: &Path) -> Option<PathBuf> {
    let mut dir = root.to_path_buf();
    loop {
        if dir.join(".git").exists() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn git_status(root: &Path) -> Result<Value, String> {
    let Some(repo) = repo_root(root) else {
        return Ok(json!({"repository": false, "changes": []}));
    };
    let status = nyawit_git::vcs::status(&repo).map_err(|e| e.to_string())?;
    let prefix = root
        .strip_prefix(&repo)
        .map_or_default(|p| p.to_string_lossy().replace('\\', "/"));
    let changes: Vec<Value> = status
        .changes
        .iter()
        .filter_map(|change| {
            let relative = if prefix.is_empty() {
                change.path.clone()
            } else {
                change.path.strip_prefix(&format!("{prefix}/"))?.to_owned()
            };
            Some(json!({
                "path": relative,
                "state": change.state,
                "staged": change.staged,
                "unstaged": change.unstaged,
                "conflicted": change.conflicted,
            }))
        })
        .collect();
    Ok(json!({
        "repository": true,
        "branch": status.branch,
        "changes": changes,
    }))
}

fn git_diff(root: &Path, file: Option<&str>) -> Result<Value, String> {
    let Some(repo) = repo_root(root) else {
        return Ok(json!({"repository": false, "diff": ""}));
    };
    let prefix = root
        .strip_prefix(&repo)
        .map_or_default(|p| p.to_string_lossy().replace('\\', "/"));
    let diff = match file {
        Some(file) => {
            // `.git/config` carries the remote URL and its token;
            // repository internals are never the agent's to read.
            // `confined` refuses a `.git` component (and a symlink
            // into one) — named here so the refusal is deliberate,
            // not incidental.
            confined(root, file)?;
            let repo_path = if prefix.is_empty() {
                file.to_owned()
            } else {
                format!("{prefix}/{file}")
            };
            nyawit_git::vcs::file_diff(&repo, &repo_path).map_err(|e| e.to_string())?
        }
        None => {
            // Whole-repo diff filtered to this collection's hunks: keep
            // only file sections under the collection prefix.
            let whole = nyawit_git::vcs::working_diff(&repo).map_err(|e| e.to_string())?;
            if prefix.is_empty() {
                whole
            } else {
                let mut kept = String::new();
                let mut keep = false;
                for line in whole.lines() {
                    if let Some(rest) = line.strip_prefix("diff --git ") {
                        keep = rest.contains(&format!(" b/{prefix}/"))
                            || rest.contains(&format!(" a/{prefix}/"));
                    }
                    if keep {
                        kept.push_str(line);
                        kept.push('\n');
                    }
                }
                kept
            }
        }
    };
    Ok(mask_secrets(&json!({"repository": true, "diff": diff})))
}
