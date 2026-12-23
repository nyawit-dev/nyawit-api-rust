//! `request`, `import`, `export`, `codegen` and `validate`: the CLI
//! parity tools beside `run`. Human-facing, like `run`/`git` — the
//! MCP guardrails bound agents, not the person at their own terminal,
//! but exports still strip secrets unless `--include-secrets` says
//! otherwise, exactly as the GUI's export does.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write as _;

use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::{ImportedCollection, ImportedGroup};
use nyawit_core::domain::request::{
    AuthType, BodyType, FormField, FormFieldType, HttpMethod, KeyValue, RawBodyType,
};
use nyawit_core::run::{Runner, SendOptions};
use nyawit_formats::codegen::CodeLang;
use nyawit_formats::import::ExportOptions;
use nyawit_http::{ReqwestTransport, TlsOptions, try_build_client};

use crate::args::{AdHocOptions, RunOptions, TransferKind, TransferOptions};
use crate::source;

fn kv(rows: &[(String, String)]) -> Vec<KeyValue> {
    rows.iter()
        .enumerate()
        .map(|(index, (key, value))| KeyValue {
            id: format!("cli-{index}"),
            key: key.clone(),
            value: value.clone(),
            enabled: true,
        })
        .collect()
}

fn env_of(vars: &[(String, String)]) -> AppEnvironment {
    AppEnvironment {
        id: "nyawit-cli".to_owned(),
        name: "nyawit-cli".to_owned(),
        variables: vars.iter().cloned().collect::<HashMap<_, _>>(),
        is_active: true,
        var_meta: Default::default(),
        extends: None,
    }
}

/// A saved-request-shaped value from a parsed curl/HTTPie command, so
/// ad-hoc sending and codegen share the collection request pipeline.
/// Parts the parser could not carry are named on stderr, not dropped
/// silently.
pub(crate) fn request_from_curl(command: &str) -> Result<SavedRequest, String> {
    let parsed = match nyawit_formats::import::classify_pasted_command(command) {
        nyawit_formats::import::PastedCommand::Httpie => {
            nyawit_formats::import::httpie::parse(command)
        }
        _ => nyawit_formats::curl::parse(command),
    };
    for note in &parsed.notes {
        eprintln!("nyawit-cli: curl import: {note}");
    }
    let url = parsed
        .url
        .ok_or_else(|| "the command names no URL".to_owned())?;
    let mut request = SavedRequest::new_in("nyawit-cli".to_owned(), "ad-hoc".to_owned());
    request.url = url;
    if let Some(method) = &parsed.method {
        request.method = method
            .parse::<HttpMethod>()
            .map_err(|_| format!("unknown method '{method}' in the command"))?;
    }
    request.headers = kv(&parsed
        .header
        .iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect::<Vec<_>>());
    if !parsed.cookies.is_empty() {
        let cookie = parsed
            .cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
        request.headers.push(KeyValue {
            id: "cli-cookie".to_owned(),
            key: "Cookie".to_owned(),
            value: cookie,
            enabled: true,
        });
    }
    if !parsed.form.is_empty() {
        request.body_type = BodyType::FormData;
        request.form_data_fields = parsed
            .form
            .iter()
            .enumerate()
            .map(|(index, field)| FormField {
                id: format!("cli-form-{index}"),
                key: field.key.clone(),
                value: if field.is_file {
                    String::new()
                } else {
                    field.value.clone()
                },
                field_type: if field.is_file {
                    FormFieldType::File
                } else {
                    FormFieldType::Text
                },
                enabled: true,
                file_name: field.is_file.then(|| field.value.clone()),
                file_data: None,
                mime_type: field.content_type.clone(),
                file_path: field.is_file.then(|| field.value.clone()),
                file_size: None,
            })
            .collect();
    } else if let Some(body) = parsed.body {
        request.body_type = if serde_json::from_str::<serde_json::Value>(&body).is_ok() {
            BodyType::Raw(RawBodyType::Json)
        } else {
            BodyType::Raw(RawBodyType::Text)
        };
        request.body = body;
    }
    match parsed.auth {
        Some(nyawit_formats::curl::CurlAuth::Digest { user, pass }) => {
            request.auth_type = AuthType::Digest;
            request.digest_user = user;
            request.digest_pass = pass;
        }
        Some(_) => {
            eprintln!(
                "nyawit-cli: curl import: the command's auth scheme is not carried; \
                 set it with --bearer/--basic or in a collection"
            );
        }
        None => {}
    }
    Ok(request)
}

fn ad_hoc_request(options: &AdHocOptions) -> Result<SavedRequest, String> {
    if let Some(command) = &options.curl {
        let mut request = request_from_curl(command)?;
        if let Some(method) = &options.method {
            request.method = method
                .parse::<HttpMethod>()
                .map_err(|_| format!("unknown method '{method}'"))?;
        }
        request.headers.extend(kv(&options.headers));
        request.params.extend(kv(&options.query));
        apply_body_auth(&mut request, options);
        return Ok(request);
    }
    let mut request = SavedRequest::new_in("nyawit-cli".to_owned(), "ad-hoc".to_owned());
    request.url = options.url.clone().unwrap_or_default();
    let method = options.method.clone().unwrap_or_else(|| {
        if options.body.is_some() || !options.form.is_empty() {
            "POST".to_owned()
        } else {
            "GET".to_owned()
        }
    });
    request.method = method
        .parse::<HttpMethod>()
        .map_err(|_| format!("unknown method '{method}'"))?;
    request.headers = kv(&options.headers);
    request.params = kv(&options.query);
    apply_body_auth(&mut request, options);
    Ok(request)
}

fn apply_body_auth(request: &mut SavedRequest, options: &AdHocOptions) {
    if !options.form.is_empty() {
        request.body_type = BodyType::FormData;
        request.form_data_fields = options
            .form
            .iter()
            .enumerate()
            .map(|(index, (key, value))| FormField {
                id: format!("cli-form-{index}"),
                key: key.clone(),
                value: value.clone(),
                field_type: FormFieldType::Text,
                enabled: true,
                file_name: None,
                file_data: None,
                mime_type: None,
                file_path: None,
                file_size: None,
            })
            .collect();
    } else if options.body_type.as_deref() == Some("form")
        && let Some(body) = &options.body
    {
        request.body_type = BodyType::FormData;
        request.form_data_fields = body
            .split('&')
            .filter(|pair| !pair.is_empty())
            .enumerate()
            .map(|(index, pair)| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                FormField {
                    id: format!("cli-form-{index}"),
                    key: key.to_owned(),
                    value: value.to_owned(),
                    field_type: FormFieldType::Text,
                    enabled: true,
                    file_name: None,
                    file_data: None,
                    mime_type: None,
                    file_path: None,
                    file_size: None,
                }
            })
            .collect();
    } else if let Some(body) = &options.body {
        request.body_type = match options.body_type.as_deref() {
            Some("none") => BodyType::None,
            Some("json") => BodyType::Raw(RawBodyType::Json),
            Some("graphql") => BodyType::GraphQL,
            Some("form") => BodyType::FormData,
            Some(_) => BodyType::Raw(RawBodyType::Text),
            None => {
                if serde_json::from_str::<serde_json::Value>(body).is_ok() {
                    BodyType::Raw(RawBodyType::Json)
                } else {
                    BodyType::Raw(RawBodyType::Text)
                }
            }
        };
        request.body.clone_from(body);
    }
    if let Some(token) = &options.bearer {
        request.auth_type = AuthType::Bearer;
        request.bearer_token.clone_from(token);
    }
    if let Some(basic) = &options.basic
        && let Some((user, pass)) = basic.split_once(':')
    {
        request.auth_type = AuthType::Basic;
        user.clone_into(&mut request.basic_user);
        pass.clone_into(&mut request.basic_pass);
    }
}

/// Sends one ad-hoc request. Returns the failure count for the exit
/// code: 1 on a transport error, or on status >= 400 with `--fail`.
pub(crate) fn request(options: &AdHocOptions) -> Result<usize, String> {
    let saved = ad_hoc_request(options)?;
    let env = env_of(&options.vars);
    let resolved = saved.resolve(Some(&env));
    let client = try_build_client(&TlsOptions {
        accept_invalid_certs: options.insecure,
        ..TlsOptions::default()
    })?;
    let runner = Runner::new(
        ReqwestTransport::new(client),
        SendOptions {
            timeout: options.timeout,
            ..SendOptions::default()
        },
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the async runtime: {e}"))?;
    let execution = runtime.block_on(runner.execute(resolved));
    let duration_ms = u64::try_from(execution.duration.as_millis()).unwrap_or(u64::MAX);
    match execution.outcome {
        Err(error) => {
            if options.json {
                println!(
                    "{}",
                    serde_json::json!({"error": error.to_string(), "duration_ms": duration_ms})
                );
            } else {
                eprintln!("nyawit-cli: {error}");
            }
            Ok(1)
        }
        Ok(response) => {
            let body = String::from_utf8_lossy(&response.body).into_owned();
            if let Some(path) = &options.output {
                std::fs::write(path, &response.body)
                    .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            }
            if options.json {
                let headers: Vec<_> = response
                    .headers
                    .iter()
                    .map(|(name, value)| serde_json::json!({"name": name, "value": value}))
                    .collect();
                println!(
                    "{}",
                    serde_json::json!({
                        "status": response.status,
                        "reason": response.reason,
                        "headers": headers,
                        "body": body,
                        "duration_ms": duration_ms,
                        "size": response.size.decoded,
                        "truncated": response.truncated,
                    })
                );
            } else {
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "HTTP {} {}", response.status, response.reason);
                for (name, value) in response.headers.iter() {
                    let _ = writeln!(out, "{name}: {value}");
                }
                let _ = writeln!(out);
                if options.output.is_none() {
                    let _ = out.write_all(&response.body);
                    if !response.body.ends_with(b"\n") && !response.body.is_empty() {
                        let _ = writeln!(out);
                    }
                }
            }
            Ok(usize::from(options.fail && response.status >= 400))
        }
    }
}

fn load_transfer(options: &TransferOptions) -> Result<source::Loaded, String> {
    let load_options = RunOptions {
        source: options.source.clone().unwrap_or_default(),
        env: options.env.clone(),
        vars: options.vars.clone(),
        data_dir: options.data_dir.clone(),
        ..RunOptions::default()
    };
    source::load(&load_options)
}

/// Writes `text` to `--output` or stdout.
fn emit(options: &TransferOptions, text: &str) -> Result<(), String> {
    match &options.output {
        Some(path) => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            }
            std::fs::write(path, text)
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            println!("Written: {}", path.display());
            Ok(())
        }
        None => {
            print!("{text}");
            if !text.ends_with('\n') {
                println!();
            }
            Ok(())
        }
    }
}

fn slug(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "collection".to_owned()
    } else {
        slug.to_owned()
    }
}

/// `import`: any supported source in, a Bruno/OpenCollection folder
/// out — the same tree the app writes, secrets stripped.
fn import(options: &TransferOptions) -> Result<(), String> {
    let loaded = load_transfer(options)?;
    if loaded.collections.is_empty() {
        return Err("the source holds no collections to import".to_owned());
    }
    let target = options.output.clone().unwrap_or_default();
    if target.is_dir()
        && std::fs::read_dir(&target).is_ok_and(|mut entries| entries.next().is_some())
        && !options.force
    {
        return Err(format!(
            "{} is not empty; pass --force to write into it anyway",
            target.display()
        ));
    }
    let export = ExportOptions {
        include_secrets: false,
    };
    let multiple = loaded.collections.len() > 1;
    let mut written = 0usize;
    for collection in &loaded.collections {
        let root = if multiple {
            target.join(slug(&collection.collection.name))
        } else {
            target.clone()
        };
        let files = nyawit_formats::import::export_opencollection_tree(
            collection,
            &loaded.environments,
            export,
        );
        for (relative, text) in &files {
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            }
            std::fs::write(&path, text)
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            written += 1;
        }
        println!(
            "Imported '{}' ({} requests) into {}",
            collection.collection.name,
            collection.all_requests().len(),
            root.display()
        );
    }
    println!("{written} files written; secrets were not carried over.");
    Ok(())
}

/// `export`: one collection as a shareable file.
fn export(options: &TransferOptions) -> Result<(), String> {
    let loaded = load_transfer(options)?;
    if loaded.collections.is_empty() {
        return Err("the source holds no collections to export".to_owned());
    }
    let format = options.format.as_deref().unwrap_or("native");
    let export = ExportOptions {
        include_secrets: options.include_secrets,
    };
    let first = &loaded.collections[0];
    if loaded.collections.len() > 1 && format != "native" {
        eprintln!(
            "nyawit-cli: the source holds {} collections; exporting the first ('{}') — \
             --format native carries them all",
            loaded.collections.len(),
            first.collection.name
        );
    }
    let text = match format {
        "native" => nyawit_formats::import::native_export_all(&loaded.collections, export),
        "postman" => nyawit_formats::import::postman::export_with_environments(
            first,
            &loaded.environments,
            export,
        ),
        "openapi" => nyawit_formats::import::openapi_export(first, export),
        "openapi-yaml" => nyawit_formats::import::openapi_export_yaml(first, export),
        "bruno" => nyawit_formats::import::export_yaml_with_environments(
            first,
            &loaded.environments,
            export,
        ),
        "har" => nyawit_formats::import::har_export(first, export),
        other => {
            return Err(format!(
                "format must be native, postman, openapi, openapi-yaml, bruno or har, not '{other}'"
            ));
        }
    };
    emit(options, &text)
}

/// `codegen`: one request as ready-to-run code.
fn codegen(options: &TransferOptions) -> Result<(), String> {
    let lang_name = options.lang.as_deref().unwrap_or_default();
    let (saved, env) = if let Some(command) = &options.curl {
        (request_from_curl(command)?, env_of(&options.vars))
    } else {
        let loaded = load_transfer(options)?;
        let all: Vec<&SavedRequest> = loaded
            .collections
            .iter()
            .flat_map(ImportedCollection::all_requests)
            .collect();
        let saved = match &options.request {
            Some(wanted) => all
                .iter()
                .find(|r| &r.name == wanted || &r.id == wanted)
                .map(|r| (*r).clone())
                .ok_or_else(|| format!("no request is called '{wanted}'"))?,
            None if all.len() == 1 => all[0].clone(),
            None => {
                return Err(format!(
                    "the source holds {} requests; name one with --request",
                    all.len()
                ));
            }
        };
        (saved, loaded.env)
    };
    let resolved = saved.resolve(Some(&env));
    let text = if lang_name.eq_ignore_ascii_case("curl") {
        nyawit_formats::curl::export(&resolved)?
    } else {
        let lang = CodeLang::parse(lang_name).ok_or_else(|| {
            format!(
                "lang must be rust, kotlin, csharp, swift, node, python, javascript, go or curl, not '{lang_name}'"
            )
        })?;
        nyawit_formats::codegen::generate(&resolved, lang)?
    };
    emit(options, &text)
}

/// One validation finding.
struct Finding {
    level: &'static str,
    collection: String,
    path: String,
    message: String,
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

fn check_group(
    collection: &ImportedCollection,
    groups: &[ImportedGroup],
    requests: &[SavedRequest],
    prefix: &str,
    defined: &BTreeSet<String>,
    findings: &mut Vec<Finding>,
) {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for request in requests {
        *seen.entry(request.name.as_str()).or_default() += 1;
    }
    for (name, count) in seen {
        if count > 1 {
            findings.push(Finding {
                level: "error",
                collection: collection.collection.name.clone(),
                path: prefix.to_owned(),
                message: format!("{count} requests share the name '{name}' in one folder"),
            });
        }
    }
    for request in requests {
        let path = if prefix.is_empty() {
            request.name.clone()
        } else {
            format!("{prefix}/{}", request.name)
        };
        let mut push = |level: &'static str, message: String| {
            findings.push(Finding {
                level,
                collection: collection.collection.name.clone(),
                path: path.clone(),
                message,
            });
        };
        if request.url.trim().is_empty() {
            push("error", "URL is empty".to_owned());
        }
        if request.body_type == BodyType::Raw(RawBodyType::Json)
            && !request.body.trim().is_empty()
            && !request.body.contains("{{")
            && serde_json::from_str::<serde_json::Value>(&request.body).is_err()
        {
            push("error", "JSON body does not parse".to_owned());
        }
        if request.body_type == BodyType::GraphQL
            && !request.graphql_variables.trim().is_empty()
            && !request.graphql_variables.contains("{{")
            && serde_json::from_str::<serde_json::Value>(&request.graphql_variables).is_err()
        {
            push("error", "GraphQL variables do not parse as JSON".to_owned());
        }
        let mut texts = vec![request.url.as_str(), request.body.as_str()];
        texts.extend(request.headers.iter().map(|h| h.value.as_str()));
        texts.extend(request.params.iter().map(|p| p.value.as_str()));
        let mut unresolved: BTreeSet<String> = BTreeSet::new();
        for text in texts {
            for name in variable_names(text) {
                if !defined.contains(&name) && !name.starts_with('$') {
                    unresolved.insert(name);
                }
            }
        }
        for name in unresolved {
            push(
                "warning",
                format!("{{{{{name}}}}} is not defined by any environment or collection variable"),
            );
        }
    }
    for group in groups {
        let path = if prefix.is_empty() {
            group.name.clone()
        } else {
            format!("{prefix}/{}", group.name)
        };
        check_group(
            collection,
            &group.groups,
            &group.requests,
            &path,
            defined,
            findings,
        );
    }
}

/// `validate`: parse + structural checks. Returns the failure count:
/// errors always, warnings too under `--strict`.
fn validate(options: &TransferOptions) -> Result<usize, String> {
    let loaded = load_transfer(options)?;
    if loaded.collections.is_empty() {
        return Err("the source holds no collections".to_owned());
    }
    let mut defined: BTreeSet<String> = loaded.env.variables.keys().cloned().collect();
    for env in &loaded.environments {
        defined.extend(env.variables.keys().cloned());
        defined.extend(env.var_meta.keys().cloned());
    }
    let mut findings = Vec::new();
    let mut requests = 0usize;
    for collection in &loaded.collections {
        let mut defined = defined.clone();
        defined.extend(collection.collection.variables.keys().cloned());
        requests += collection.all_requests().len();
        check_group(
            collection,
            &collection.groups,
            &collection.requests,
            "",
            &defined,
            &mut findings,
        );
    }
    let errors = findings.iter().filter(|f| f.level == "error").count();
    let warnings = findings.len() - errors;
    if options.json {
        println!(
            "{}",
            serde_json::json!({
                "collections": loaded.collections.len(),
                "requests": requests,
                "errors": errors,
                "warnings": warnings,
                "findings": findings.iter().map(|f| serde_json::json!({
                    "level": f.level, "collection": f.collection,
                    "path": f.path, "message": f.message,
                })).collect::<Vec<_>>(),
            })
        );
    } else {
        for finding in &findings {
            println!(
                "{}: {}/{}{}",
                finding.level,
                finding.collection,
                if finding.path.is_empty() {
                    String::new()
                } else {
                    format!("{}: ", finding.path)
                },
                finding.message
            );
        }
        println!(
            "{} collection(s), {requests} request(s): {errors} error(s), {warnings} warning(s)",
            loaded.collections.len()
        );
    }
    Ok(errors + if options.strict { warnings } else { 0 })
}

/// Dispatches import/export/codegen/validate; the return is the
/// exit-code failure count (validate only, the rest are 0 or error).
pub(crate) fn transfer(options: &TransferOptions) -> Result<usize, String> {
    match options.kind {
        Some(TransferKind::Import) => import(options).map(|()| 0),
        Some(TransferKind::Export) => export(options).map(|()| 0),
        Some(TransferKind::Codegen) => codegen(options).map(|()| 0),
        Some(TransferKind::Validate) => validate(options),
        None => Err("missing command".to_owned()),
    }
}
