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

use crate::ops::{
    all_paths, apply_request_fields, chain_of, check_name, ensure_folder, find_group, find_request,
    load, req_s, requests_at, requests_at_mut, s, save, split_path, str_list,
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
            if is_credential_name(&row.key)
                && !row.value.is_empty()
                && !row.value.starts_with("{{")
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
    let output = req_s(args, "output")?;
    let loaded = load(allowed)?;
    // Never overwrite the collection's own structure (manifest,
    // environments, YAML/BRU request files) or enter `.git`:
    // `write_confined` below enforces both, this early check just
    // fails before the export text is built.
    confined(&loaded.root, output)?;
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
    write_confined(&loaded.root, output, &text)?;
    Ok(json!({
        "output": output,
        "format": format,
        "bytes": text.len(),
        "requests": loaded.imported.all_requests().len(),
        "secrets_included": false,
    }))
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
