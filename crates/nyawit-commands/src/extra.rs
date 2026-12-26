//! The search, codegen, import/export and bulk-update tools. Same
//! guardrails as every other tool: one allowed collection, checked
//! again by the executor before this runs; secrets never leave
//! (search and codegen work on stripped copies, export never
//! includes secrets) and never enter (imported literal credentials
//! are dropped, bulk patches go through the same credential check
//! as `request.update`). Import/export content travels in the tool
//! call itself or to a confined path inside the collection — no
//! workspace, no other collection, no disk path of the user's.

use std::collections::BTreeSet;

use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::group::{ImportedCollection, ImportedGroup};
use nyawit_core::secrets::{is_credential_name, mask_secret_text, strip_secrets};
use serde_json::{Value, json};

use crate::fe::{self, Endpoint};
use crate::ops::{
    all_paths, apply_defaults, apply_request_fields, chain_of, check_name, ensure_folder,
    find_group, find_group_mut, find_request, load, req_s, requests_at, requests_at_mut, s, save,
    split_path, str_list,
};
use crate::{AllowedCollection, Executor, confined, send, write_confined};

/// Import content cap: a collection file, not a data dump.
const MAX_IMPORT_BYTES: usize = 5_000_000;
/// Requests one import may add.
const MAX_IMPORT_REQUESTS: usize = 1_000;
/// Requests one bulk update may touch.
const MAX_BULK: usize = 500;

pub(crate) fn run(
    executor: &Executor,
    allowed: &AllowedCollection,
    tool: &str,
    args: &Value,
) -> Result<Value, String> {
    match tool {
        "collection.search" => search(allowed, args),
        "request.codegen" => codegen(executor, allowed, args),
        "collection.export" => export(allowed, args),
        "collection.import" => import(allowed, args),
        "request.bulk_update" => bulk_update(allowed, args),
        "collection.schema" => schema(executor, allowed, args),
        "collection.codegen_typescript" => codegen_typescript(executor, allowed, args),
        "collection.bulk_apply" => bulk_apply(allowed, args),
        other => Err(format!("unknown tool '{other}'")),
    }
}

/// The request with every literal credential removed, as search,
/// codegen and `request.to_curl` may see it. `{{variable}}`
/// references stay. Free-text fields (body, scripts, docs,
/// examples) are masked by shape: a login body's literal
/// `"password": "…"` or a script's `token: …` is a credential
/// even though no field name on the request says so, and a search
/// snippet quoting it raw would hand it to the agent.
pub(crate) fn sanitized(request: &SavedRequest) -> SavedRequest {
    let mut clean = request.clone();
    strip_secrets(&mut clean);
    for header in &mut clean.headers {
        if is_credential_name(&header.key)
            && !header.value.is_empty()
            && !header.value.starts_with("{{")
        {
            "••••••".clone_into(&mut header.value);
        }
    }
    for text in [
        &mut clean.body,
        &mut clean.graphql_variables,
        &mut clean.pre_request_script,
        &mut clean.test_script,
        &mut clean.docs,
        &mut clean.description,
    ] {
        *text = mask_secret_text(text);
    }
    for field in &mut clean.form_data_fields {
        if is_credential_name(&field.key)
            && !field.value.is_empty()
            && !field.value.starts_with("{{")
        {
            "••••••".clone_into(&mut field.value);
        }
    }
    for example in &mut clean.examples {
        example.description = mask_secret_text(&example.description);
        example.request.body = mask_secret_text(&example.request.body);
        example.response.body = mask_secret_text(&example.response.body);
        for row in example
            .request
            .headers
            .iter_mut()
            .chain(example.request.params.iter_mut())
            .chain(example.response.headers.iter_mut())
        {
            if is_credential_name(&row.key) && !row.value.is_empty() && !row.value.starts_with("{{")
            {
                "••••••".clone_into(&mut row.value);
            }
        }
    }
    clean
}

fn snippet(text: &str, query_lower: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let at = lower.find(query_lower)?;
    let char_at = lower[..at].chars().count();
    let start = char_at.saturating_sub(40);
    let snippet: String = text.chars().skip(start).take(120).collect();
    Some(snippet.replace('\n', " "))
}

/// Full-text search inside the one allowed collection.
fn search(allowed: &AllowedCollection, args: &Value) -> Result<Value, String> {
    let query = req_s(args, "query")?.trim().to_owned();
    if query.is_empty() {
        return Err("query must not be empty".to_owned());
    }
    if query.len() > 500 {
        return Err("query is too long (500 characters at most)".to_owned());
    }
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(50, |n| usize::try_from(n).unwrap_or(50))
        .clamp(1, 200);
    let folder = s(args, "folder").unwrap_or_default().to_owned();
    let query_lower = query.to_lowercase();
    let loaded = load(allowed)?;
    let mut matches = Vec::new();
    let mut truncated = false;
    for (path, request) in all_paths(&loaded.imported) {
        if !folder.is_empty() && !path.starts_with(&format!("{folder}/")) && path != folder {
            continue;
        }
        let clean = sanitized(request);
        let mut fields: Vec<(&str, String)> = vec![
            ("name", clean.name.clone()),
            ("path", path.clone()),
            ("method", clean.method.as_str().to_owned()),
            ("url", clean.url.clone()),
            ("body", clean.body.clone()),
            ("docs", clean.docs.clone()),
            ("description", clean.description.clone()),
            ("tags", clean.tags.join(" ")),
            ("pre_request_script", clean.pre_request_script.clone()),
            ("test_script", clean.test_script.clone()),
        ];
        for header in &clean.headers {
            fields.push(("header", format!("{}: {}", header.key, header.value)));
        }
        for param in &clean.params {
            fields.push(("param", format!("{}={}", param.key, param.value)));
        }
        for example in &clean.examples {
            fields.push((
                "example",
                format!("{} {}", example.name, example.response.body),
            ));
        }
        for (field, text) in fields {
            if let Some(snippet) = snippet(&text, &query_lower) {
                if matches.len() >= limit {
                    truncated = true;
                    break;
                }
                matches.push(json!({
                    "path": path,
                    "name": clean.name,
                    "method": clean.method.as_str(),
                    "field": field,
                    // Belt over the sanitized fields: a snippet is
                    // raw text around a match, so it is masked by
                    // shape again before it leaves.
                    "snippet": mask_secret_text(&snippet),
                }));
            }
        }
        if truncated {
            break;
        }
    }
    Ok(json!({
        "query": query,
        "matches": matches,
        "truncated": truncated,
    }))
}

/// One request as code, credentials masked: the request is stripped
/// and credential-named or secret environment values are masked
/// before resolving, so generated code can never carry a secret out.
fn codegen(
    executor: &Executor,
    allowed: &AllowedCollection,
    args: &Value,
) -> Result<Value, String> {
    let path = req_s(args, "path")?;
    let language = req_s(args, "language")?;
    let loaded = load(allowed)?;
    let clean = sanitized(find_request(&loaded.imported, path)?);
    let mut env = send::resolve_env(&loaded, args, executor.state_dir())?;
    if let Some(env) = &mut env {
        send::mask_secret_env_values(env);
    }
    if language.eq_ignore_ascii_case("typescript") {
        let endpoints = endpoints(executor, allowed, &loaded, "", true);
        let endpoint = endpoints
            .into_iter()
            .find(|endpoint| endpoint.path == path)
            .ok_or_else(|| format!("no request at '{path}' in this collection"))?;
        let code = fe::typescript_client(&loaded.imported.collection.name, "baseUrl", &[endpoint]);
        return Ok(json!({"language": "typescript", "path": path, "code": code}));
    }
    let model = nyawit_core::domain::model::Request::from(clean);
    let resolved = model.resolve(env.as_ref());
    let code = if language.eq_ignore_ascii_case("curl") {
        nyawit_formats::curl::export(&resolved)?
    } else {
        let lang = nyawit_formats::codegen::CodeLang::parse(language).ok_or_else(|| {
            format!(
                "language must be rust, kotlin, csharp, swift, node, python, javascript, go or curl, not '{language}'"
            )
        })?;
        nyawit_formats::codegen::generate(&resolved, lang)?
    };
    Ok(json!({"language": language, "path": path, "code": code}))
}

/// The collection as a shareable file inside itself. Secrets are
/// never included — there is no argument that turns that on.
fn export(allowed: &AllowedCollection, args: &Value) -> Result<Value, String> {
    let format = req_s(args, "format")?;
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
            "writing an export into the collection needs the write permission; use return_content to read it instead"
                .to_owned(),
        );
    }
    let loaded = load(allowed)?;
    // Never overwrite the collection's own structure (manifest,
    // environments, YAML/BRU request files) or enter `.git`:
    // `write_confined` below enforces both, this early check just
    // fails before the export text is built.
    if let Some(output) = output {
        confined(&loaded.root, output)?;
    }
    let options = nyawit_formats::import::ExportOptions {
        include_secrets: false,
    };
    let text = match format {
        "native" => nyawit_formats::import::native_export(&loaded.imported, options),
        "postman" => nyawit_formats::import::postman::export_with_environments(
            &loaded.imported,
            &loaded.environments,
            options,
        ),
        "openapi" => nyawit_formats::import::openapi_export(&loaded.imported, options),
        "openapi-yaml" => nyawit_formats::import::openapi_export_yaml(&loaded.imported, options),
        "bruno" => nyawit_formats::import::export_yaml_with_environments(
            &loaded.imported,
            &loaded.environments,
            options,
        ),
        "har" => nyawit_formats::import::har_export(&loaded.imported, options),
        other => {
            return Err(format!(
                "format must be native, postman, openapi, openapi-yaml, bruno or har, not '{other}'"
            ));
        }
    };
    let mut result = json!({
        "format": format,
        "bytes": text.len(),
        "requests": loaded.imported.all_requests().len(),
        "secrets_included": false,
    });
    if let Some(output) = output {
        write_confined(&loaded.root, output, &text)?;
        result["output"] = json!(output);
        result["written"] = json!(true);
    }
    if return_content {
        let (content, truncated) = fe::truncate_bytes(&text, fe::return_cap(args));
        result["content"] = json!(content);
        result["content_truncated"] = json!(truncated);
        if truncated {
            result["content_hint"] = json!(
                "export cut at max_bytes; raise max_bytes, or write it with output and page through collection.read_output"
            );
        }
    }
    Ok(result)
}

/// Every (folder chain, request) of an imported collection.
fn flatten(
    groups: &[ImportedGroup],
    requests: &[SavedRequest],
    prefix: &[String],
    out: &mut Vec<(Vec<String>, SavedRequest)>,
) {
    for request in requests {
        out.push((prefix.to_vec(), request.clone()));
    }
    for group in groups {
        let mut chain = prefix.to_vec();
        chain.push(group.name.clone());
        flatten(&group.groups, &group.requests, &chain, out);
    }
}

/// Import content (a collection file's text, or a curl/HTTPie
/// command) into this collection, under `folder`. All-or-nothing:
/// duplicates and oversize are refused before anything is written,
/// and literal credentials in the content are dropped.
#[allow(clippy::too_many_lines)] // sequential validate/sanitise/dedupe/write import flow
fn import(allowed: &AllowedCollection, args: &Value) -> Result<Value, String> {
    let content = req_s(args, "content")?;
    if content.len() > MAX_IMPORT_BYTES {
        return Err(format!(
            "content is {} bytes; import takes at most {MAX_IMPORT_BYTES}",
            content.len()
        ));
    }
    let folder = chain_of(s(args, "folder").unwrap_or_default())?;
    let mut loaded = load(allowed)?;

    let (mut incoming, environments, warnings) =
        match nyawit_formats::import::classify_pasted_command(content) {
            nyawit_formats::import::PastedCommand::Other => {
                let outcome = nyawit_formats::import::import_collection(content)?;
                let mut flat = Vec::new();
                for collection in &outcome.collections {
                    flatten(&collection.groups, &collection.requests, &[], &mut flat);
                }
                (flat, outcome.environments, outcome.warnings)
            }
            _ => {
                let parsed = match nyawit_formats::import::classify_pasted_command(content) {
                    nyawit_formats::import::PastedCommand::Httpie => {
                        nyawit_formats::import::httpie::parse(content)
                    }
                    _ => nyawit_formats::curl::parse(content),
                };
                let url = parsed
                    .url
                    .ok_or_else(|| "the command names no URL".to_owned())?;
                let name = s(args, "name")
                    .unwrap_or("Imported request")
                    .trim()
                    .to_owned();
                check_name(&name)?;
                let mut request = SavedRequest::new_in(loaded.imported.collection.id.clone(), name);
                request.url = url;
                if let Some(method) = &parsed.method {
                    request.method = method
                        .parse()
                        .map_err(|_| format!("unknown method '{method}' in the command"))?;
                }
                request.headers = parsed
                    .header
                    .iter()
                    .enumerate()
                    .map(
                        |(index, (key, value))| nyawit_core::domain::request::KeyValue {
                            id: format!("mcp-import-{index}"),
                            key: key.to_owned(),
                            value: value.to_owned(),
                            enabled: true,
                        },
                    )
                    .collect();
                if let Some(body) = parsed.body {
                    request.body_type = nyawit_core::domain::request::BodyType::Raw(
                        nyawit_core::domain::request::RawBodyType::Json,
                    );
                    request.body = body;
                }
                (vec![(Vec::new(), request)], Vec::new(), parsed.notes)
            }
        };
    if incoming.is_empty() {
        return Err("the content holds no requests to import".to_owned());
    }
    if incoming.len() > MAX_IMPORT_REQUESTS {
        return Err(format!(
            "the content holds {} requests; import takes at most {MAX_IMPORT_REQUESTS}",
            incoming.len()
        ));
    }
    for (_, request) in &mut incoming {
        let clean = sanitized(request);
        *request = clean;
        for header in &mut request.headers {
            if header.value == "••••••" {
                header.value = String::new();
            }
        }
        // Imported names may carry '/' or a leading dot, which item
        // paths cannot; fold those to '-' rather than refuse a whole
        // collection for one name.
        let cleaned = request.name.trim().replace(['/', '\\'], "-");
        cleaned
            .trim_start_matches('.')
            .clone_into(&mut request.name);
        if request.name.is_empty() {
            "Imported request".clone_into(&mut request.name);
        }
        check_name(&request.name)?;
    }
    // Duplicate precheck against the destination and within the batch.
    let mut destinations: BTreeSet<String> = BTreeSet::new();
    for (chain, request) in &incoming {
        let mut dest = folder.clone();
        dest.extend(chain.iter().cloned());
        let label = format!("{}/{}", dest.join("/"), request.name);
        if !destinations.insert(label.clone()) {
            return Err(format!("the content itself duplicates '{label}'"));
        }
        if requests_at(&loaded.imported, &dest)
            .is_some_and(|requests| requests.iter().any(|r| r.name == request.name))
        {
            return Err(format!(
                "a request already exists at '{label}'; move or rename it first — nothing was imported"
            ));
        }
    }
    let mut paths = Vec::new();
    for (chain, mut request) in incoming {
        let mut dest = folder.clone();
        dest.extend(chain.iter().map(|segment| {
            segment
                .trim()
                .replace(['/', '\\'], "-")
                .trim_start_matches('.')
                .to_owned()
        }));
        ensure_folder(&mut loaded.imported, &dest);
        request.id = uuid::Uuid::new_v4().to_string();
        request
            .collection_id
            .clone_from(&loaded.imported.collection.id);
        request.group_id = if dest.is_empty() {
            None
        } else {
            find_group(&loaded.imported.groups, &dest).map(|g| g.id.clone())
        };
        let mut label = dest.clone();
        label.push(request.name.clone());
        paths.push(label.join("/"));
        requests_at_mut(&mut loaded.imported, &dest)
            .ok_or_else(|| "destination folder vanished".to_owned())?
            .push(request);
    }
    let mut environments_added = Vec::new();
    for mut env in environments {
        if loaded.environments.iter().any(|e| e.name == env.name) {
            continue;
        }
        env.variables
            .retain(|name, value| !is_credential_name(name) || value.starts_with("{{"));
        env.is_active = false;
        environments_added.push(env.name.clone());
        loaded.environments.push(env);
    }
    save(&loaded)?;
    Ok(json!({
        "imported": paths.len(),
        "paths": paths,
        "environments_added": environments_added,
        "warnings": warnings,
        "secrets_dropped": true,
    }))
}

fn check_duplicates(
    groups: &[ImportedGroup],
    requests: &[SavedRequest],
    prefix: &str,
) -> Result<(), String> {
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for request in requests {
        if !names.insert(request.name.as_str()) {
            return Err(format!(
                "the batch would leave two requests named '{}' in '{}'; nothing was changed",
                request.name,
                if prefix.is_empty() {
                    "the root"
                } else {
                    prefix
                }
            ));
        }
    }
    for group in groups {
        let path = if prefix.is_empty() {
            group.name.clone()
        } else {
            format!("{prefix}/{}", group.name)
        };
        check_duplicates(&group.groups, &group.requests, &path)?;
    }
    Ok(())
}

/// Many request updates, all-or-nothing: every path is checked and
/// every patch applied to a copy first; one save writes the batch.
fn bulk_update(allowed: &AllowedCollection, args: &Value) -> Result<Value, String> {
    let updates = args
        .get("updates")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing required argument 'updates' (an array)".to_owned())?;
    if updates.is_empty() {
        return Err("updates must not be empty".to_owned());
    }
    if updates.len() > MAX_BULK {
        return Err(format!(
            "updates holds {} entries; bulk update takes at most {MAX_BULK}",
            updates.len()
        ));
    }
    let mut loaded = load(allowed)?;
    let mut working: ImportedCollection = loaded.imported.clone();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut updated_paths = Vec::new();
    for update in updates {
        let path = update
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| "every update needs a 'path'".to_owned())?
            .to_owned();
        if !seen.insert(path.clone()) {
            return Err(format!(
                "'{path}' appears twice in updates; nothing was changed"
            ));
        }
        let (chain, leaf) = split_path(&path)?;
        let request = requests_at_mut(&mut working, &chain)
            .and_then(|requests| requests.iter_mut().find(|r| r.name == leaf))
            .ok_or_else(|| format!("no request at '{path}' in this collection"))?;
        if let Some(patch) = update.get("patch") {
            if !patch.is_object() {
                return Err(format!("the patch for '{path}' must be an object"));
            }
            crate::validate::validate_args(
                "request.bulk_update patch",
                &json!({
                    "type": "object",
                    "properties": crate::registry::request_fields(),
                    "additionalProperties": false,
                }),
                patch,
            )
            .map_err(|e| format!("{path}: {e}; nothing was changed"))?;
            apply_request_fields(request, patch).map_err(|e| format!("{path}: {e}"))?;
        }
        if let Some(tags) = str_list(update, "add_tags") {
            for tag in tags {
                if !request.tags.contains(&tag) {
                    request.tags.push(tag);
                }
            }
        }
        if let Some(tags) = str_list(update, "remove_tags") {
            request.tags.retain(|tag| !tags.contains(tag));
        }
        let mut new_path = chain;
        new_path.push(request.name.clone());
        updated_paths.push(new_path.join("/"));
    }
    // A rename in the batch must not collide inside its folder.
    check_duplicates(&working.groups, &working.requests, "")?;
    loaded.imported = working;
    save(&loaded)?;
    Ok(json!({"updated": updated_paths.len(), "paths": updated_paths}))
}

/// Every endpoint of the collection (or one folder) with its
/// inferred request/response schemas, from saved examples and the
/// last recorded response. Bodies are sanitized before inference,
/// so a credential in an example body cannot leak into a schema
/// example or a generated type.
fn endpoints(
    executor: &Executor,
    allowed: &AllowedCollection,
    loaded: &crate::ops::Loaded,
    folder: &str,
    include_last_response: bool,
) -> Vec<Endpoint> {
    let mut out = Vec::new();
    for (path, request) in all_paths(&loaded.imported) {
        if !folder.is_empty() && !path.starts_with(&format!("{folder}/")) && path != folder {
            continue;
        }
        let clean = sanitized(request);
        let request_schema = request_body_schema(&clean);
        let mut by_status: std::collections::BTreeMap<u16, Vec<Value>> =
            std::collections::BTreeMap::new();
        for example in &clean.examples {
            if let Ok(value) = serde_json::from_str::<Value>(&example.response.body) {
                by_status
                    .entry(example.response.status)
                    .or_default()
                    .push(value);
            } else if !example.response.body.trim().is_empty() {
                by_status
                    .entry(example.response.status)
                    .or_default()
                    .push(Value::String(example.response.body.clone()));
            }
        }
        if include_last_response
            && let Some(last) = send::last_response(executor.state_dir(), &allowed.handle, &path)
        {
            let status = last
                .get("status")
                .and_then(Value::as_u64)
                .and_then(|s| u16::try_from(s).ok())
                .unwrap_or(200);
            if let Some(body) = last.get("body").and_then(Value::as_str)
                && let Ok(value) = serde_json::from_str::<Value>(body)
            {
                by_status.entry(status).or_default().push(value);
            }
        }
        let responses: Vec<(u16, Value)> = by_status
            .into_iter()
            .map(|(status, samples)| (status, fe::infer_schema(&samples)))
            .collect();
        let mut query_params: Vec<String> = clean
            .params
            .iter()
            .filter(|p| p.enabled && !p.key.trim().is_empty())
            .map(|p| p.key.clone())
            .collect();
        if let Some((_, query)) = clean.url.split_once('?') {
            for pair in query.split('&') {
                if let Some((key, _)) = pair.split_once('=')
                    && !key.is_empty()
                    && !query_params.iter().any(|q| q == key)
                {
                    query_params.push(key.to_owned());
                }
            }
        }
        out.push(Endpoint {
            name: clean.name.clone(),
            path: path.clone(),
            method: clean.method.as_str().to_owned(),
            url: clean.url.clone(),
            request_schema,
            responses,
            query_params,
            path_params: fe::path_params_of(&clean.url),
        });
    }
    out
}

fn request_body_schema(request: &SavedRequest) -> Option<Value> {
    use nyawit_core::domain::request::BodyType;
    match request.body_type {
        BodyType::None => None,
        BodyType::FormData | BodyType::UrlEncoded => {
            let mut properties = serde_json::Map::new();
            let mut required = Vec::new();
            for field in &request.form_data_fields {
                if field.key.trim().is_empty() {
                    continue;
                }
                properties.insert(
                    field.key.clone(),
                    if field.file_name.is_some() {
                        json!({"type": "string", "format": "binary"})
                    } else {
                        json!({"type": "string"})
                    },
                );
                if field.enabled {
                    required.push(json!(field.key));
                }
            }
            let mut schema = json!({"type": "object", "properties": properties});
            if !required.is_empty() {
                schema["required"] = Value::Array(required);
            }
            Some(schema)
        }
        BodyType::GraphQL => Some(json!({
            "type": "object",
            "properties": {
                "query": {"type": "string"},
                "variables": serde_json::from_str::<Value>(&request.graphql_variables)
                    .map_or_else(|_| json!({"type": "object"}), |v| fe::infer_schema(&[v])),
            },
            "required": ["query"],
        })),
        BodyType::Binary => Some(json!({"type": "string", "format": "binary"})),
        BodyType::Raw(_) => {
            if request.body.trim().is_empty() {
                None
            } else {
                Some(
                    serde_json::from_str::<Value>(&request.body)
                        .map_or_else(|_| json!({"type": "string"}), |v| fe::infer_schema(&[v])),
                )
            }
        }
    }
}

/// `collection.schema`: the inferred contract of the whole
/// collection, for building a typed frontend.
fn schema(executor: &Executor, allowed: &AllowedCollection, args: &Value) -> Result<Value, String> {
    let loaded = load(allowed)?;
    let folder = s(args, "folder").unwrap_or_default();
    let include_last = args
        .get("include_last_response")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let endpoints = endpoints(executor, allowed, &loaded, folder, include_last);
    Ok(json!({
        "collection": loaded.imported.collection.name,
        "endpoints": endpoints.iter().map(|endpoint| json!({
            "name": endpoint.name,
            "path": endpoint.path,
            "method": endpoint.method,
            "url": endpoint.url,
            "path_params": endpoint.path_params,
            "query_params": endpoint.query_params,
            "request_schema": endpoint.request_schema,
            "responses": endpoint.responses.iter().map(|(status, schema)| json!({
                "status": status,
                "schema": schema,
            })).collect::<Vec<_>>(),
            "typed": !endpoint.responses.is_empty(),
        })).collect::<Vec<_>>(),
        "untyped": endpoints.iter()
            .filter(|endpoint| endpoint.responses.is_empty())
            .map(|endpoint| endpoint.path.clone())
            .collect::<Vec<_>>(),
        "hint": "Endpoints in 'untyped' have no example or last response yet; send them and save example.from_last_response, then ask again.",
    }))
}

/// `collection.codegen_typescript`: one typed client module.
fn codegen_typescript(
    executor: &Executor,
    allowed: &AllowedCollection,
    args: &Value,
) -> Result<Value, String> {
    let loaded = load(allowed)?;
    let folder = s(args, "folder").unwrap_or_default();
    let base_var = s(args, "base_url_variable").unwrap_or("baseUrl");
    let endpoints = endpoints(executor, allowed, &loaded, folder, true);
    let code = fe::typescript_client(&loaded.imported.collection.name, base_var, &endpoints);
    Ok(json!({
        "language": "typescript",
        "collection": loaded.imported.collection.name,
        "endpoints": endpoints.len(),
        "untyped": endpoints.iter()
            .filter(|endpoint| endpoint.responses.is_empty())
            .map(|endpoint| endpoint.path.clone())
            .collect::<Vec<_>>(),
        "code": code,
    }))
}

/// `collection.bulk_apply`: many operations, validated and applied
/// to a copy, saved once. The executor already holds the
/// collection lock for the whole call, so no other MCP session can
/// interleave a write between the copy and the save.
#[allow(clippy::too_many_lines)]
fn bulk_apply(allowed: &AllowedCollection, args: &Value) -> Result<Value, String> {
    let operations = args
        .get("operations")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing required argument 'operations' (an array)".to_owned())?;
    if operations.is_empty() {
        return Err("operations must not be empty".to_owned());
    }
    if operations.len() > MAX_BULK {
        return Err(format!(
            "operations holds {} entries; bulk apply takes at most {MAX_BULK}",
            operations.len()
        ));
    }
    let mut loaded = load(allowed)?;
    let mut working: ImportedCollection = loaded.imported.clone();
    let mut environments = loaded.environments.clone();
    let mut applied: Vec<Value> = Vec::new();
    for (index, operation) in operations.iter().enumerate() {
        let fail =
            |message: String| format!("operation {}: {message}; nothing was changed", index + 1);
        let op = operation
            .get("op")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("missing 'op'".to_owned()))?;
        match op {
            "create_folder" => {
                let parent = chain_of(s(operation, "parent").unwrap_or_default()).map_err(fail)?;
                let name = operation
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail("create_folder needs 'name'".to_owned()))?;
                let mut chain = parent;
                chain.extend(chain_of(name).map_err(fail)?);
                ensure_folder(&mut working, &chain);
                if let Some(docs) = s(operation, "docs")
                    && let Some(group) = find_group_mut(&mut working.groups, &chain)
                {
                    group.docs.clone_from(&docs.to_owned());
                }
                applied.push(json!({"op": op, "path": chain.join("/")}));
            }
            "create_request" => {
                let folder = chain_of(s(operation, "folder").unwrap_or_default()).map_err(fail)?;
                let request_args = operation
                    .get("request")
                    .ok_or_else(|| fail("create_request needs 'request'".to_owned()))?;
                crate::validate::validate_args(
                    "create_request request",
                    &json!({
                        "type": "object",
                        "properties": crate::registry::request_fields(),
                        "required": ["name", "method", "url"],
                        "additionalProperties": false,
                    }),
                    request_args,
                )
                .map_err(fail)?;
                let name = req_s(request_args, "name").map_err(fail)?.trim().to_owned();
                check_name(&name).map_err(fail)?;
                ensure_folder(&mut working, &folder);
                if requests_at(&working, &folder)
                    .is_some_and(|requests| requests.iter().any(|r| r.name == name))
                {
                    return Err(fail(format!(
                        "a request named '{name}' already exists in that folder"
                    )));
                }
                let mut request = SavedRequest::new_in(working.collection.id.clone(), name.clone());
                request.group_id = if folder.is_empty() {
                    None
                } else {
                    find_group(&working.groups, &folder).map(|g| g.id.clone())
                };
                apply_request_fields(&mut request, request_args).map_err(fail)?;
                requests_at_mut(&mut working, &folder)
                    .ok_or_else(|| fail("folder vanished".to_owned()))?
                    .push(request);
                let mut path = folder;
                path.push(name);
                applied.push(json!({"op": op, "path": path.join("/")}));
            }
            "update_request" => {
                let path = req_s(operation, "path").map_err(fail)?.to_owned();
                let patch = operation
                    .get("request")
                    .ok_or_else(|| fail("update_request needs 'request'".to_owned()))?;
                crate::validate::validate_args(
                    "update_request request",
                    &json!({
                        "type": "object",
                        "properties": crate::registry::request_fields(),
                        "additionalProperties": false,
                    }),
                    patch,
                )
                .map_err(fail)?;
                let (chain, leaf) = split_path(&path).map_err(fail)?;
                let request = requests_at_mut(&mut working, &chain)
                    .and_then(|requests| requests.iter_mut().find(|r| r.name == leaf))
                    .ok_or_else(|| fail(format!("no request at '{path}'")))?;
                apply_request_fields(request, patch).map_err(fail)?;
                applied.push(json!({"op": op, "path": path}));
            }
            "delete_item" => {
                if !(allowed.permissions.delete && !allowed.permissions.read_only) {
                    return Err(fail(
                        "delete_item needs the delete permission for this collection".to_owned(),
                    ));
                }
                let path = req_s(operation, "path").map_err(fail)?.to_owned();
                let (chain, leaf) = split_path(&path).map_err(fail)?;
                let removed = requests_at_mut(&mut working, &chain).is_some_and(|requests| {
                    let before = requests.len();
                    requests.retain(|r| r.name != leaf);
                    requests.len() != before
                });
                if !removed {
                    return Err(fail(format!(
                        "no request at '{path}' (folders are not deleted in a batch)"
                    )));
                }
                applied.push(json!({"op": op, "path": path}));
            }
            "create_example" => {
                let path = req_s(operation, "path").map_err(fail)?.to_owned();
                let example = operation
                    .get("example")
                    .ok_or_else(|| fail("create_example needs 'example'".to_owned()))?;
                let name = req_s(example, "name").map_err(fail)?.trim().to_owned();
                check_name(&name).map_err(fail)?;
                let status = example
                    .get("status")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| fail("create_example needs example.status".to_owned()))?;
                let (chain, leaf) = split_path(&path).map_err(fail)?;
                let request = requests_at_mut(&mut working, &chain)
                    .and_then(|requests| requests.iter_mut().find(|r| r.name == leaf))
                    .ok_or_else(|| fail(format!("no request at '{path}'")))?;
                if request.examples.iter().any(|e| e.name == name) {
                    return Err(fail(format!("example '{name}' already exists on '{path}'")));
                }
                request
                    .examples
                    .push(nyawit_core::domain::collection::RequestExample {
                        name: name.clone(),
                        description: s(example, "description").unwrap_or_default().to_owned(),
                        request: nyawit_core::domain::collection::ExampleRequest {
                            method: request.method.clone(),
                            url: request.url.clone(),
                            headers: Vec::new(),
                            params: Vec::new(),
                            body_type: request.body_type,
                            body: request.body.clone(),
                        },
                        response: nyawit_core::domain::collection::ExampleResponse {
                            status: u16::try_from(status).map_err(|_| {
                                fail("example.status is not an HTTP status".to_owned())
                            })?,
                            status_text: s(example, "status_text").unwrap_or_default().to_owned(),
                            headers: Vec::new(),
                            body_type: s(example, "body_type").unwrap_or("json").to_owned(),
                            body: s(example, "body").unwrap_or_default().to_owned(),
                        },
                    });
                applied.push(json!({"op": op, "path": path, "name": name}));
            }
            "update_docs" => {
                let docs = req_s(operation, "docs").map_err(fail)?.to_owned();
                let path = s(operation, "path").unwrap_or_default();
                if path.is_empty() {
                    working.collection.docs = docs;
                    if let Some(description) = s(operation, "description") {
                        working
                            .collection
                            .description
                            .clone_from(&description.to_owned());
                    }
                    if let Some(tags) = str_list(operation, "tags") {
                        working.collection.tags = tags;
                    }
                } else {
                    let chain = chain_of(path).map_err(fail)?;
                    let group = find_group_mut(&mut working.groups, &chain)
                        .ok_or_else(|| fail(format!("no folder at '{path}'")))?;
                    group.docs = docs;
                    if let Some(description) = s(operation, "description") {
                        group.description.clone_from(&description.to_owned());
                    }
                    if let Some(tags) = str_list(operation, "tags") {
                        group.tags = tags;
                    }
                }
                applied.push(json!({"op": op, "path": path}));
            }
            "set_defaults" => {
                let defaults_args = operation
                    .get("defaults")
                    .ok_or_else(|| fail("set_defaults needs 'defaults'".to_owned()))?;
                let chain = chain_of(s(operation, "path").unwrap_or_default()).map_err(fail)?;
                if chain.is_empty() {
                    apply_defaults(&mut working.collection.defaults, defaults_args)
                        .map_err(fail)?;
                } else {
                    ensure_folder(&mut working, &chain);
                    let group = find_group_mut(&mut working.groups, &chain)
                        .ok_or_else(|| fail(format!("no folder at '{}'", chain.join("/"))))?;
                    apply_defaults(&mut group.defaults, defaults_args).map_err(fail)?;
                }
                applied.push(json!({"op": op, "path": chain.join("/")}));
            }
            "create_environment" => {
                let name = req_s(operation, "name").map_err(fail)?.trim().to_owned();
                check_name(&name).map_err(fail)?;
                if environments.iter().any(|e| e.name == name) {
                    return Err(fail(format!("environment '{name}' already exists")));
                }
                let mut env = nyawit_core::domain::environment::AppEnvironment {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: name.clone(),
                    variables: Default::default(),
                    is_active: false,
                    var_meta: Default::default(),
                    extends: None,
                };
                if let Some(vars) = operation.get("variables").and_then(Value::as_object) {
                    for (key, value) in vars {
                        let value = value.as_str().unwrap_or_default();
                        if is_credential_name(key) {
                            crate::ops::check_credential(key, value).map_err(fail)?;
                        }
                        env.variables.insert(key.clone(), value.to_owned());
                    }
                }
                environments.push(env);
                applied.push(json!({"op": op, "name": name}));
            }
            "set_environment_variable" => {
                let env_name = req_s(operation, "environment").map_err(fail)?;
                let name = req_s(operation, "name").map_err(fail)?.trim().to_owned();
                let value = req_s(operation, "value").map_err(fail)?.to_owned();
                if is_credential_name(&name) {
                    crate::ops::check_credential(&name, &value).map_err(fail)?;
                }
                let env = environments
                    .iter_mut()
                    .find(|e| e.name == env_name)
                    .ok_or_else(|| fail(format!("no collection environment named '{env_name}'")))?;
                if env.var_meta.get(&name).is_some_and(|m| m.secret) {
                    return Err(fail(format!(
                        "'{name}' is marked secret; only the user fills secret values in the GUI"
                    )));
                }
                env.variables.insert(name.clone(), value);
                applied.push(json!({"op": op, "environment": env_name, "name": name}));
            }
            "set_variable" => {
                let name = req_s(operation, "name").map_err(fail)?.trim().to_owned();
                let value = req_s(operation, "value").map_err(fail)?.to_owned();
                if is_credential_name(&name) {
                    crate::ops::check_credential(&name, &value).map_err(fail)?;
                }
                working.collection.variables.insert(name.clone(), value);
                applied.push(json!({"op": op, "name": name}));
            }
            other => return Err(fail(format!("unknown op '{other}'"))),
        }
    }
    check_duplicates(&working.groups, &working.requests, "")
        .map_err(|e| format!("{e}; nothing was changed"))?;
    loaded.imported = working;
    loaded.environments = environments;
    save(&loaded)?;
    Ok(json!({"applied": applied.len(), "operations": applied}))
}
