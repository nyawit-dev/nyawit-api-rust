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
use nyawit_core::secrets::redact_url;
use nyawit_http::{ReqwestTransport, TlsOptions, try_build_client};
use nyawit_script::Engine;
use serde_json::{Value, json};

use crate::ops::{Loaded, find_request, load};
use crate::{AllowedCollection, Executor, confined, host_allowed};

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
    let host = url_host(&resolved.url).unwrap_or_default();
    if host.is_empty() {
        return Err(format!(
            "the request URL '{}' has no host; set baseUrl in a collection environment",
            redact_url(&resolved.url)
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

fn outcome_json(path: &str, name: &str, run: &nyawit_core::run::Run) -> Value {
    let response = run.response.clone().unwrap_or_default();
    let error = response
        .error
        .clone()
        .or_else(|| run.pre_request.error.clone())
        .or_else(|| run.tests.error.clone());
    let tests: Vec<Value> = run
        .tests
        .tests
        .iter()
        .map(|t| json!({"name": t.name, "passed": t.passed, "error": t.error}))
        .collect();
    let assertions: Vec<Value> = run
        .tests
        .assertions
        .iter()
        .map(|a| {
            json!({
                "expression": a.expression, "operator": a.operator,
                "value": a.value, "passed": a.passed, "error": a.error,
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
                "value": if nyawit_core::secrets::is_credential_name(key) {
                    "••••••".to_owned()
                } else {
                    value.clone()
                },
            })
        })
        .collect();
    headers.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
    json!({
        "path": path,
        "name": name,
        "method": run.request.method.as_str(),
        "url": redact_url(&run.url),
        "status": response.status,
        "status_text": response.status_text,
        "headers": headers,
        "body": response.body,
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
    let loaded = load(allowed)?;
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
    let runner = Runner::new(ReqwestTransport::new(client), SendOptions::default());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the async runtime: {e}"))?;
    let host = Scripting {
        engine: Engine::new(),
    };
    let global = Scripts::default();
    let collection_vars: Vec<(String, String)> = loaded
        .imported
        .collection
        .variables
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let bail = args.get("bail").and_then(Value::as_bool).unwrap_or(false);
    let mut outcomes = Vec::new();
    // Scripts steer a runner walk (setNextRequest / skipRequest); a
    // single request.send has nowhere to jump to, so only its skip
    // shows. The cursor caps a loop that never ends.
    let mut cursor = FlowCursor::new(
        selected.iter().map(|(_, saved)| saved.name.clone()).collect(),
    );
    let mut at = (!selected.is_empty()).then_some(0usize);
    while let Some(index) = at {
        let (path, saved) = &selected[index];
        let scopes = VarScopes {
            collection: collection_vars.clone(),
            ..VarScopes::default()
        };
        let run = runtime.block_on(runner.run_scoped(
            &host,
            &global,
            Request::from(saved.clone()),
            env.as_mut(),
            &scopes,
        ));
        let flow = run.flow.clone();
        let mut outcome = outcome_json(path, &saved.name, &run);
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
        let target = confined(&loaded.root, output)?;
        let text = match format {
            "json" => serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?,
            "junit" => junit(&summary),
            "html" => html_report(&summary),
            other => return Err(format!("unknown report format '{other}'")),
        };
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create report folder: {e}"))?;
        }
        std::fs::write(&target, text).map_err(|e| format!("cannot write report: {e}"))?;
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
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites tests=\"{}\" failures=\"{failures}\">\n<testsuite name=\"nyawit-mcp\" tests=\"{}\" failures=\"{failures}\">\n",
        results.len(),
        results.len()
    );
    for result in &results {
        let name = escape(result["path"].as_str().unwrap_or_default());
        if result["passed"] == json!(true) {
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
            if result["passed"] == json!(true) {
                "passed"
            } else {
                "failed"
            },
        ));
    }
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Nyawit API run report</title></head><body><h1>Run report</h1><p>{} passed, {} failed of {}.</p><table><tr><th>Request</th><th>Method</th><th>Status</th><th>Result</th></tr>{rows}</table></body></html>",
        summary["passed"], summary["failed"], summary["total"]
    )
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
