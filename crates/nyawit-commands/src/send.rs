//! `request.send`, `runner.run` and `runner.report`: the same runner,
//! scripting engine and transport the CLI uses, bounded by the send
//! permission and the human's allowed-host list. Secret values are
//! restored from local app data for the send itself and never returned.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use nyawit_core::domain::collection::Assertion;
use nyawit_core::domain::environment::{AppEnvironment, flattened, merged_variables};
use nyawit_core::domain::model::{Request, Scripts};
use nyawit_core::run::{FlowCursor, Runner, SendOptions};
use nyawit_core::script::{
    AssertionResult, Effect, ScriptError, ScriptHost, ScriptInput, VarScopes,
};
use nyawit_core::secrets::{
    SECRET_MASK, is_credential_name, mask_secret_text, mask_secret_values, redact_url,
};
use nyawit_http::{ReqwestTransport, TlsOptions, try_build_client};
use nyawit_script::Engine;
use serde_json::{Value, json};

use crate::ops::{Loaded, find_request, load};
use crate::{AllowedCollection, Executor, confined, host_allowed, write_confined};

struct Scripting {
    engine: Engine,
}

impl ScriptHost for Scripting {
    fn run(&self, source: &str, input: ScriptInput) -> Result<Vec<Effect>, ScriptError> {
        self.engine.run(source, input)
    }

    fn assertions(&self, assertions: &[Assertion], input: ScriptInput) -> Vec<AssertionResult> {
        self.engine.assertions(assertions, input)
    }
}

/// The environment a send resolves with: collection variables under the
/// named collection environment (flattened), secret values restored
/// from local app data, temporary variables on top.
pub(crate) fn resolve_env(
    loaded: &Loaded,
    args: &Value,
    state_dir: &Path,
) -> Result<Option<AppEnvironment>, String> {
    let named = args.get("environment").and_then(Value::as_str);
    let mut active = match named {
        Some(name) => {
            let env = loaded
                .environments
                .iter()
                .find(|e| e.name == name)
                .ok_or_else(|| format!("no collection environment named '{name}'"))?;
            Some(flattened(env, &loaded.environments))
        }
        None => None,
    };
    if let Some(env) = &mut active {
        restore_secrets(state_dir, &loaded.root, env);
    }
    let mut merged = merged_variables(&loaded.imported.collection.variables, None, active.as_ref());
    if let Some(vars) = args.get("variables").and_then(Value::as_object) {
        let env = merged.get_or_insert_with(|| AppEnvironment {
            id: "mcp".to_owned(),
            name: "mcp".to_owned(),
            variables: HashMap::new(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        });
        for (key, value) in vars {
            if let Some(value) = value.as_str() {
                env.variables.insert(key.clone(), value.to_owned());
            }
        }
    }
    Ok(merged)
}

/// Masks secret-marked and credential-named values in a resolved
/// environment, for surfaces that resolve a request only to show
/// it (`request.to_curl`, `request.codegen`): masking before
/// resolving means generated text can never carry a real secret
/// out under an innocuous field that referenced it.
/// `{{variable}}` references stay.
pub(crate) fn mask_secret_env_values(env: &mut AppEnvironment) {
    let secret_names: std::collections::BTreeSet<String> = env
        .var_meta
        .iter()
        .filter(|(_, meta)| meta.secret)
        .map(|(name, _)| name.clone())
        .collect();
    for (name, value) in &mut env.variables {
        if secret_names.contains(name) || (is_credential_name(name) && !value.starts_with("{{")) {
            SECRET_MASK.clone_into(value);
        }
    }
}

/// The secret values a send knows, for masking them out of
/// anything returned to the agent: secret-marked and
/// credential-named environment values (restored ones included)
/// and credential-named collection variables. A script error, a
/// test name or a response body echoing one of these must not
/// hand it to the agent.
fn secret_values(
    env: Option<&AppEnvironment>,
    collection_vars: &[(String, String)],
) -> Vec<String> {
    let mut values = Vec::new();
    if let Some(env) = env {
        for (name, value) in &env.variables {
            let secret =
                env.var_meta.get(name).is_some_and(|meta| meta.secret) || is_credential_name(name);
            if secret && !value.is_empty() && !value.starts_with("{{") {
                values.push(value.clone());
            }
        }
    }
    for (name, value) in collection_vars {
        if is_credential_name(name) && !value.is_empty() && !value.starts_with("{{") {
            values.push(value.clone());
        }
    }
    values
}

/// Fills secret slots from the local secret store. The store lives
/// under the workspace state root; the workspace is guessed from the
/// collection layout (`<workspace>/collections/<collection>`) and the
/// plain app-data dir is checked too. Values go into the send only.
fn restore_secrets(state_dir: &Path, root: &Path, env: &mut AppEnvironment) {
    let normalize = |path: &Path| {
        path.to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_owned()
    };
    let owner = normalize(root);
    let mut roots = vec![state_dir.to_path_buf()];
    let workspace = root
        .parent()
        .and_then(|parent| {
            if parent.file_name().is_some_and(|n| n == "collections") {
                parent.parent().map(Path::to_path_buf)
            } else {
                Some(parent.to_path_buf())
            }
        })
        .unwrap_or_else(|| root.to_path_buf());
    roots.push(nyawit_store::bruno_workspace::state_dir_for(
        state_dir, &workspace,
    ));
    for state_root in roots {
        let Ok(secrets) = nyawit_store::env_secrets::load(&state_root) else {
            continue;
        };
        for secret in secrets {
            if secret.owner == owner && secret.environment == env.name {
                let current = env
                    .variables
                    .get(&secret.variable)
                    .cloned()
                    .unwrap_or_default();
                if current.is_empty() {
                    env.variables.insert(secret.variable, secret.value);
                }
            }
        }
    }
}

/// The host a resolved URL would go to, for the allowed-host check.
fn url_host(url: &str) -> Option<String> {
    let after_scheme = url.split("://").nth(1)?;
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    if let Some(rest) = authority.strip_prefix('[') {
        return rest.split(']').next().map(|h| format!("[{h}]"));
    }
    authority.split(':').next().map(str::to_owned)
}

fn check_host(
    allowed: &AllowedCollection,
    request: &Request,
    env: Option<&AppEnvironment>,
) -> Result<(), String> {
    let resolved = request.resolve(env);
    check_url(allowed, &resolved.url)
}

/// Whether sending to `url`'s host is approved. This is the check
/// installed as the send's host guard, so it runs again after the
/// pre-request scripts (which may rewrite the URL or the variables
/// in it), at every redirect hop, and inside `bru.sendRequest` —
/// not only on the saved request before anything runs.
fn check_url(allowed: &AllowedCollection, url: &str) -> Result<(), String> {
    let host = url_host(url).unwrap_or_default();
    if host.is_empty() {
        return Err(format!(
            "the request URL '{}' has no host; set baseUrl in a collection environment",
            redact_url(url)
        ));
    }
    if host_allowed(&allowed.permissions, &host) {
        Ok(())
    } else {
        Err(format!(
            "sending to host '{host}' is not approved for this collection; ask the user to add it to the allowed hosts in the Nyawit API MCP menu"
        ))
    }
}

/// The allowed-host guard for one send/run, shared by the runner
/// (post-script URL, redirect hops) and the script engine
/// (`bru.sendRequest`).
fn host_guard(allowed: &AllowedCollection) -> nyawit_core::run::HostGuard {
    let allowed = allowed.clone();
    std::sync::Arc::new(move |url: &str| check_url(&allowed, url))
}

fn outcome_json(path: &str, name: &str, run: &nyawit_core::run::Run, secrets: &[String]) -> Value {
    // Everything textual that returns to the agent is masked for
    // the secret values this send knew, then by shape: a script
    // error quoting the environment, a test named after a token,
    // or a response body echoing the credential it was sent must
    // not hand the secret to the agent.
    let mask = |text: &str| {
        mask_secret_text(&mask_secret_values(
            text,
            secrets.iter().map(String::as_str),
        ))
    };
    // The body is the data the agent asked the approved host
    // for: only the known secret values come out of it, the rest
    // stays byte-for-byte.
    let mask_body = |text: &str| mask_secret_values(text, secrets.iter().map(String::as_str));
    let response = run.response.clone().unwrap_or_default();
    let error = response
        .error
        .clone()
        .or_else(|| run.pre_request.error.clone())
        .or_else(|| run.tests.error.clone())
        .map(|error| mask(&error));
    let tests: Vec<Value> = run
        .tests
        .tests
        .iter()
        .map(|t| {
            json!({
                "name": mask(&t.name),
                "passed": t.passed,
                "error": t.error.as_deref().map(&mask),
            })
        })
        .collect();
    let assertions: Vec<Value> = run
        .tests
        .assertions
        .iter()
        .map(|a| {
            json!({
                "expression": mask(&a.expression), "operator": a.operator,
                "value": mask(&a.value), "passed": a.passed,
                "error": a.error.as_deref().map(&mask),
            })
        })
        .collect();
    let passed = !run.skipped
        && error.is_none()
        && response.status > 0
        && response.status < 400
        && run.tests.tests.iter().all(|t| t.passed)
        && run.tests.assertions.iter().all(|a| a.passed);
    let mut headers: Vec<Value> = response
        .headers
        .iter()
        .map(|(key, value)| {
            json!({
                "key": key,
                "value": if is_credential_name(key) {
                    SECRET_MASK.to_owned()
                } else {
                    mask_body(value)
                },
            })
        })
        .collect();
    headers.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
    json!({
        "path": path,
        "name": name,
        "method": run.request.method.as_str(),
        "url": mask_body(&redact_url(&run.url)),
        "status": response.status,
        "status_text": mask(&response.status_text),
        "headers": headers,
        "body": mask_body(&response.body),
        "duration_ms": response.duration_ms,
        "size": response.body_size,
        "error": error,
        "tests": tests,
        "assertions": assertions,
        "skipped": run.skipped,
        "passed": passed,
    })
}

fn last_response_path(state_dir: &Path, handle: &str) -> PathBuf {
    state_dir.join(format!("mcp-last-response-{handle}.json"))
}

/// Most request paths whose last response is kept per collection.
const MAX_LAST_RESPONSES: usize = 128;
/// Largest last-response file kept per collection; the oldest
/// entries are evicted to stay under it.
const MAX_LAST_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// Records one path's last response, bounded: at most
/// [`MAX_LAST_RESPONSES`] paths and [`MAX_LAST_RESPONSE_BYTES`] on
/// disk, oldest evicted first. A failure is returned, never
/// swallowed, so the caller can surface it in the tool result.
fn record_last_response(
    state_dir: &Path,
    handle: &str,
    path: &str,
    outcome: &Value,
) -> Result<(), String> {
    let file = last_response_path(state_dir, handle);
    let mut map: serde_json::Map<String, Value> = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    // Monotonic stamp: wall time alone ties on rapid sends, and
    // eviction must know which entry is truly oldest.
    let recorded_at = map
        .values()
        .filter_map(|value| value.get("recorded_at").and_then(Value::as_u64))
        .max()
        .map_or(1, |max| max + 1);
    map.insert(
        path.to_owned(),
        json!({
            "status": outcome["status"],
            "headers": outcome["headers"],
            "body": outcome["body"],
            "recorded_at": recorded_at,
        }),
    );
    // Evict oldest (legacy entries without a stamp count as oldest)
    // until both caps hold; the entry just recorded stays.
    loop {
        let text = Value::Object(map.clone()).to_string();
        if map.len() <= MAX_LAST_RESPONSES && text.len() <= MAX_LAST_RESPONSE_BYTES {
            std::fs::create_dir_all(state_dir)
                .map_err(|e| format!("cannot record the last response: {e}"))?;
            let tmp = file.with_extension("json.tmp");
            std::fs::write(&tmp, &text)
                .and_then(|()| std::fs::rename(&tmp, &file))
                .map_err(|e| format!("cannot record the last response: {e}"))?;
            return Ok(());
        }
        let oldest = map
            .iter()
            .filter(|(key, _)| key.as_str() != path)
            .min_by_key(|(_, value)| {
                value
                    .get("recorded_at")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
            })
            .map(|(key, _)| key.clone());
        match oldest {
            Some(key) => {
                map.remove(&key);
            }
            None => {
                return Err(format!(
                    "last response for '{path}' alone exceeds the {} MiB recording cap; not recorded",
                    MAX_LAST_RESPONSE_BYTES / (1024 * 1024)
                ));
            }
        }
    }
}

pub(crate) fn last_response(state_dir: &Path, handle: &str, path: &str) -> Option<Value> {
    let text = std::fs::read_to_string(last_response_path(state_dir, handle)).ok()?;
    if text.len() > MAX_LAST_RESPONSE_BYTES {
        return None;
    }
    let map: Value = serde_json::from_str(&text).ok()?;
    map.get(path).cloned()
}

#[allow(clippy::too_many_lines)]
pub(crate) fn run(
    executor: &Executor,
    allowed: &AllowedCollection,
    tool: &str,
    args: &Value,
) -> Result<Value, String> {
    let mut loaded = load(allowed)?;
    let mut env = resolve_env(&loaded, args, executor.state_dir())?;

    // Select (path, saved) pairs.
    let selected: Vec<(String, nyawit_core::domain::collection::SavedRequest)> =
        if tool == "request.send" {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing required argument 'path'".to_owned())?;
            vec![(
                path.to_owned(),
                find_request(&loaded.imported, path)?.clone(),
            )]
        } else {
            let folder = args
                .get("folder")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let tags: Vec<String> =
                args.get("tags")
                    .and_then(Value::as_array)
                    .map_or_default(|items| {
                        items
                            .iter()
                            .filter_map(|i| i.as_str().map(str::to_owned))
                            .collect()
                    });
            let exclude: Vec<String> = args
                .get("exclude_tags")
                .and_then(Value::as_array)
                .map_or_default(|items| {
                    items
                        .iter()
                        .filter_map(|i| i.as_str().map(str::to_owned))
                        .collect()
                });
            let with_tags = loaded.imported.requests_with_effective_tags();
            let paths = crate::ops::all_paths(&loaded.imported);
            let mut out = Vec::new();
            for ((saved, effective), (path, _)) in with_tags.iter().zip(paths.iter()) {
                if !folder.is_empty() && !path.starts_with(&format!("{folder}/")) {
                    continue;
                }
                if !nyawit_core::domain::tags::tags_match(effective, &tags, &exclude) {
                    continue;
                }
                out.push((path.clone(), (*saved).clone()));
            }
            out
        };
    if selected.is_empty() {
        return Err("no requests selected to run".to_owned());
    }
    // Every host is checked before anything is sent.
    for (_, saved) in &selected {
        check_host(allowed, &Request::from(saved.clone()), env.as_ref())?;
    }

    let client = try_build_client(&TlsOptions::default())?;
    // The allowed-host list guards the send itself, not just the
    // saved request: the runner re-checks after the pre-request
    // scripts and at redirect hops, and the script engine checks
    // `bru.sendRequest`, so neither a script rewriting the URL
    // nor one sending on its own can reach an unapproved host
    // with the environment's secrets.
    let guard = host_guard(allowed);
    let runner = Runner::new(
        ReqwestTransport::new(client),
        SendOptions {
            host_guard: Some(guard.clone()),
            ..SendOptions::default()
        },
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the async runtime: {e}"))?;
    let host = Scripting {
        engine: Engine::with_send_guard(guard),
    };
    let global = Scripts::default();
    // Collection variables as the scripts leave them: a
    // `bru.setCollectionVar` carries to the next request of the
    // run (scope reads and `{{variable}}` alike), as in the GUI
    // and CLI runners, instead of vanishing after one request.
    let mut collection_vars: Vec<(String, String)> = loaded
        .imported
        .collection
        .variables
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    // Names the environment layer owns: a collection variable of
    // the same name sits under it for `{{variable}}`, so setting
    // the collection one must not override the environment's.
    let env_owned: std::collections::BTreeSet<String> = env.as_ref().map_or_default(|env| {
        env.variables
            .iter()
            .filter(|(name, value)| {
                !collection_vars
                    .iter()
                    .any(|(key, collection_value)| key == *name && collection_value == *value)
            })
            .map(|(name, _)| name.clone())
            .collect()
    });
    let mut collection_vars_changed = false;
    let bail = args.get("bail").and_then(Value::as_bool).unwrap_or(false);
    let mut outcomes = Vec::new();
    // Scripts steer a runner walk (setNextRequest / skipRequest); a
    // single request.send has nowhere to jump to, so only its skip
    // shows. The cursor caps a loop that never ends.
    let mut cursor = FlowCursor::new(
        selected
            .iter()
            .map(|(_, saved)| saved.name.clone())
            .collect(),
    );
    let mut at = (!selected.is_empty()).then_some(0usize);
    while let Some(index) = at {
        let (path, saved) = &selected[index];
        let scopes = VarScopes {
            collection: collection_vars.clone(),
            ..VarScopes::default()
        };
        let mut secrets = secret_values(env.as_ref(), &collection_vars);
        let run = runtime.block_on(runner.run_scoped(
            &host,
            &global,
            Request::from(saved.clone()),
            env.as_mut(),
            &scopes,
        ));
        // A script may have set a new secret-named value and then
        // echoed it in an error or test: mask what the send knows
        // afterwards too, not only what it started with.
        secrets.extend(secret_values(env.as_ref(), &collection_vars));
        // `bru.setCollectionVar` / `deleteCollectionVar` carry to
        // the next request: the scope the next script reads, and
        // `{{variable}}` resolution where the environment does not
        // own the name.
        for (name, value) in run
            .pre_request
            .collection_var_changes
            .iter()
            .chain(run.tests.collection_var_changes.iter())
        {
            collection_vars_changed = true;
            collection_vars.retain(|(key, _)| key != name);
            if let Some(value) = value {
                collection_vars.push((name.clone(), value.clone()));
            }
            if !env_owned.contains(name)
                && let Some(env) = env.as_mut()
            {
                match value {
                    Some(value) => {
                        env.variables.insert(name.clone(), value.clone());
                    }
                    None => {
                        env.variables.remove(name);
                    }
                }
            }
        }
        let flow = run.flow.clone();
        let mut outcome = outcome_json(path, &saved.name, &run, &secrets);
        if tool == "request.send" {
            at = None;
        } else {
            match cursor.advance(index, &flow) {
                Ok(next) => at = next,
                Err(why) => {
                    outcome["passed"] = json!(false);
                    outcome["error"] = json!(match outcome["error"].as_str() {
                        Some(error) => format!("{error}; {why}"),
                        None => why,
                    });
                    at = None;
                }
            }
        }
        if let Err(error) =
            record_last_response(executor.state_dir(), &allowed.handle, path, &outcome)
        {
            // Visible in the tool result, not swallowed: the agent
            // must know example.from_last_response will not find it.
            outcome["last_response_record_error"] = json!(error);
        }
        let failed = outcome["passed"] == json!(false) && outcome["skipped"] != json!(true);
        outcomes.push(outcome);
        if bail && failed {
            break;
        }
    }
    // Collection variables a script set persist like a GUI run's
    // — but only with the write permission: a send-only agent's
    // changes live for the run and no longer. Environment and
    // runtime (`bru.setVar`) changes never persist from here.
    if collection_vars_changed && allowed.permissions.write && !allowed.permissions.read_only {
        loaded.imported.collection.variables = collection_vars.iter().cloned().collect();
        crate::ops::save(&loaded)?;
    }
    let passed = outcomes
        .iter()
        .filter(|o| o["passed"] == json!(true))
        .count();
    let skipped = outcomes
        .iter()
        .filter(|o| o["skipped"] == json!(true))
        .count();
    let summary = json!({
        "total": outcomes.len(),
        "passed": passed,
        "failed": outcomes.len() - passed - skipped,
        "skipped": skipped,
        "results": outcomes,
    });
    if tool == "request.send" {
        return Ok(summary["results"][0].clone());
    }
    if tool == "runner.report" {
        let format = args
            .get("format")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing required argument 'format'".to_owned())?;
        let output = args
            .get("output")
            .and_then(Value::as_str)
            .ok_or_else(|| "missing required argument 'output'".to_owned())?;
        confined(&loaded.root, output)?;
        let text = match format {
            "json" => serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?,
            "junit" => junit(&summary),
            "html" => html_report(&summary),
            other => return Err(format!("unknown report format '{other}'")),
        };
        write_confined(&loaded.root, output, &text)?;
        return Ok(json!({
            "output": output,
            "total": summary["total"],
            "passed": summary["passed"],
            "failed": summary["failed"],
            "skipped": summary["skipped"],
        }));
    }
    Ok(summary)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn junit(summary: &Value) -> String {
    let results = summary["results"].as_array().cloned().unwrap_or_default();
    let failures = summary["failed"].as_u64().unwrap_or(0);
    let skipped = summary["skipped"].as_u64().unwrap_or(0);
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites tests=\"{}\" failures=\"{failures}\" skipped=\"{skipped}\">\n<testsuite name=\"nyawit-mcp\" tests=\"{}\" failures=\"{failures}\" skipped=\"{skipped}\">\n",
        results.len(),
        results.len()
    );
    for result in &results {
        let name = escape(result["path"].as_str().unwrap_or_default());
        if result["skipped"] == json!(true) {
            // Skipped is neither passed nor failed: a `<skipped/>`
            // case, never a `<failure>`.
            out.push_str(&format!(
                "  <testcase name=\"{name}\"><skipped/></testcase>\n"
            ));
        } else if result["passed"] == json!(true) {
            out.push_str(&format!("  <testcase name=\"{name}\"/>\n"));
        } else {
            let message = escape(
                result["error"]
                    .as_str()
                    .unwrap_or("request or its tests failed"),
            );
            out.push_str(&format!(
                "  <testcase name=\"{name}\"><failure message=\"{message}\"/></testcase>\n"
            ));
        }
    }
    out.push_str("</testsuite>\n</testsuites>\n");
    out
}

fn html_report(summary: &Value) -> String {
    let results = summary["results"].as_array().cloned().unwrap_or_default();
    let mut rows = String::new();
    for result in &results {
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            escape(result["path"].as_str().unwrap_or_default()),
            escape(result["method"].as_str().unwrap_or_default()),
            result["status"],
            if result["skipped"] == json!(true) {
                "skipped"
            } else if result["passed"] == json!(true) {
                "passed"
            } else {
                "failed"
            },
        ));
    }
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Nyawit API run report</title></head><body><h1>Run report</h1><p>{} passed, {} failed, {} skipped of {}.</p><table><tr><th>Request</th><th>Method</th><th>Status</th><th>Result</th></tr>{rows}</table></body></html>",
        summary["passed"], summary["failed"], summary["skipped"], summary["total"]
    )
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    use nyawit_core::domain::collection::SavedRequest;
    use nyawit_core::domain::response::HttpResponse;
    use nyawit_core::run::Run;
    use nyawit_core::script::{FlowDirective, ScriptsOutcome, TestResult};

    #[test]
    fn outcome_masks_secret_values_in_body_error_and_tests() {
        let secret = "s3cr3t-token-value";
        let run = Run {
            request: Request::from(SavedRequest::new_in("c".into(), "r".into())),
            url: format!("https://api.example/x?note={secret}"),
            sent_body: String::new(),
            sent_content_type: None,
            pre_request: ScriptsOutcome::default(),
            response: Some(HttpResponse {
                status: 200,
                body: format!("{{\"echo\": \"{secret}\", \"page\": 2}}"),
                ..HttpResponse::default()
            }),
            tests: ScriptsOutcome {
                tests: vec![TestResult {
                    name: format!("token is {secret}"),
                    passed: false,
                    error: Some(format!("expected {secret} to equal other")),
                }],
                error: Some(format!("script saw {secret}")),
                ..ScriptsOutcome::default()
            },
            skipped: false,
            flow: FlowDirective::default(),
        };
        let outcome = outcome_json("r", "r", &run, &[secret.to_owned()]);
        let text = outcome.to_string();
        assert!(!text.contains(secret), "{text}");
        assert!(
            text.contains("\"page\": 2") || text.contains("page"),
            "{text}"
        );
    }

    #[test]
    fn reports_count_skipped_as_skipped_not_failed() {
        let summary = json!({
            "total": 3, "passed": 1, "failed": 1, "skipped": 1,
            "results": [
                {"path": "a", "method": "GET", "status": 200, "passed": true, "skipped": false},
                {"path": "b", "method": "GET", "status": 500, "passed": false, "skipped": false, "error": "boom"},
                {"path": "c", "method": "GET", "status": 0, "passed": false, "skipped": true},
            ],
        });
        let xml = junit(&summary);
        assert!(xml.contains("failures=\"1\" skipped=\"1\""), "{xml}");
        assert!(
            xml.contains("<testcase name=\"c\"><skipped/></testcase>"),
            "{xml}"
        );
        assert_eq!(xml.matches("<failure").count(), 1, "{xml}");
        let html = html_report(&summary);
        assert!(
            html.contains("1 passed, 1 failed, 1 skipped of 3"),
            "{html}"
        );
        assert!(html.contains("<td>skipped</td>"), "{html}");
    }

    #[test]
    fn check_url_judges_the_host_a_script_chose() {
        let allowed = AllowedCollection {
            handle: "h".into(),
            name: "c".into(),
            path: PathBuf::from("/tmp"),
            permissions: crate::Permissions {
                allowed_hosts: vec!["api.example".into()],
                ..crate::Permissions::default()
            },
        };
        assert!(check_url(&allowed, "https://api.example/x").is_ok());
        assert!(check_url(&allowed, "http://localhost:3000/x").is_ok());
        assert!(check_url(&allowed, "https://evil.example/x").is_err());
        assert!(check_url(&allowed, "https://api.example@evil.example/x").is_err());
    }
}

#[cfg(test)]
mod last_response_tests {
    use super::*;

    fn outcome(body: &str) -> Value {
        json!({"status": 200, "headers": [], "body": body})
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyawit-last-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn entries_are_capped_and_oldest_evicted() {
        let dir = temp_dir("cap");
        for i in 0..(MAX_LAST_RESPONSES + 5) {
            record_last_response(&dir, "h", &format!("req-{i}"), &outcome("x")).unwrap();
        }
        let text = std::fs::read_to_string(last_response_path(&dir, "h")).unwrap();
        let map: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(map.as_object().unwrap().len(), MAX_LAST_RESPONSES);
        assert!(
            last_response(&dir, "h", "req-0").is_none(),
            "oldest evicted"
        );
        assert!(
            last_response(&dir, "h", &format!("req-{}", MAX_LAST_RESPONSES + 4)).is_some(),
            "newest kept"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_entry_over_the_byte_cap_is_refused_visibly() {
        let dir = temp_dir("bytes");
        let big = "x".repeat(MAX_LAST_RESPONSE_BYTES + 1);
        let error = record_last_response(&dir, "h", "req", &outcome(&big)).unwrap_err();
        assert!(error.contains("not recorded"), "{error}");
        assert!(last_response(&dir, "h", "req").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_write_failure_is_returned_not_swallowed() {
        // state_dir is a file, so creating the directory must fail.
        let dir = temp_dir("fail");
        let file = dir.join("not-a-dir");
        std::fs::write(&file, "x").unwrap();
        let error = record_last_response(&file, "h", "req", &outcome("x")).unwrap_err();
        assert!(error.contains("cannot record"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
