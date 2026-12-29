//! Pre-request and test scripts for Nyawit API, for the app and the CLI
//! alike.
//!
//! Scripts are written in the nyawit-engine language (the workspace crate
//! `crates/nyawit-engine`, built for Nyawit API) over the standard Nyawit
//! surface: the `request` and `response` maps, `get_env`/`set_env`,
//! `get_var`/`set_var`, `get_header`/`set_header`, `test(name, passed)`,
//! `log(...)`, `send_request(...)`, and friends — see `docs/SCRIPTING.md`.
//! Bruno's `bru.*` and Postman's `pm.*` JavaScript APIs are not supported
//! (the owner's decision): a script still written against them, or in the
//! old nyawit-engine language, is refused with a migration error naming
//! what to write instead, rather than failing mysteriously.
//!
//! Declarative assertions (the Assert tab) evaluate in pure Rust here,
//! with the same 28 operators the tab has always offered.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nyawit_core::domain::collection::Assertion;
use nyawit_core::script::{AssertionResult, Effect, ScriptError, ScriptHost, ScriptInput};
use nyawit_engine::{
    Engine as ScriptEngine, Error as EngineError, Host, Limits, Value as EngineValue,
};
use serde_json::Value;

/// Runs scripts in the nyawit-engine language.
///
/// One `Engine` is one scripting session: runtime variables set with
/// `set_var` are kept in it, so they survive from the pre-request phase
/// to the tests and on to the next request of a run. The app shares
/// [`Engine::shared`]; a CLI run makes its own, so a run's variables
/// don't leak into the next.
#[derive(Clone, Default)]
pub struct Engine {
    runtime_vars: Arc<Mutex<BTreeMap<String, Value>>>,
    /// Judges every `send_request` URL before it leaves. The MCP layer
    /// installs its allowed-host list, so a script cannot send the
    /// environment's secrets to a host the human never approved — the
    /// request's own send is guarded the same way, and this is the
    /// script's side door. `None` (the human's own scripts) approves
    /// everything.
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

    /// An engine whose `send_request` calls must pass `guard` (called
    /// with the full URL; `Err` is the refusal the script sees).
    /// Redirects are not followed under a guard: the guard judges the
    /// URL the script named, and a 3xx comes back to the script instead
    /// of travelling to a host nobody approved.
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

    /// Sets a runtime variable from outside a script, as `set_var`
    /// would: a data-driven run seeds each iteration's row this way, so
    /// `get_var` reads the row's values with their JSON types.
    pub fn set_runtime_var(&self, name: &str, value: Value) {
        if let Ok(mut vars) = self.runtime_vars.lock() {
            vars.insert(name.to_owned(), value);
        }
    }

    /// Removes a runtime variable from outside a script, as
    /// `delete_var` would: a data-driven run drops the previous row's
    /// names the next row doesn't carry, and the app's shared engine
    /// drops a finished run's row names so they don't leak into later
    /// sends.
    pub fn remove_runtime_var(&self, name: &str) {
        if let Ok(mut vars) = self.runtime_vars.lock() {
            vars.remove(name);
        }
    }

    fn runtime_snapshot(&self) -> BTreeMap<String, Value> {
        self.runtime_vars
            .lock()
            .map_or_else(|_| BTreeMap::new(), |vars| vars.clone())
    }
}

impl ScriptHost for Engine {
    fn run(&self, source: &str, input: ScriptInput) -> Result<Vec<Effect>, ScriptError> {
        if let Some(marker) = legacy_marker(source) {
            return Err(ScriptError::new(migration_message(marker)));
        }
        let mut host = ScriptState::new(input, self.runtime_snapshot(), self.send_guard.clone());
        let globals = host.globals();
        let engine = ScriptEngine::new(Limits {
            // send_request and sleep block inside a host call; the
            // wall clock must cover them, as the old 120 s script
            // timeout did. Steps and memory stay at the defaults.
            timeout_ms: 120_000,
            ..Limits::default()
        });
        let result = engine.run(source, globals, &mut host);
        // Runtime variables the script set stay in the session, typed,
        // for the next script and the next request of the run — also
        // when the script then failed: what it already did (test, log,
        // set_var) is recorded, not dropped with the error.
        if let Ok(mut vars) = self.runtime_vars.lock() {
            *vars = host.runtime_vars.clone();
        }
        match result {
            Ok(_) => Ok(host.effects),
            Err(e) => Err(ScriptError::with_effects(e.to_string(), host.effects)),
        }
    }

    fn assertions(&self, assertions: &[Assertion], input: ScriptInput) -> Vec<AssertionResult> {
        let context = AssertionContext::new(&input, &self.runtime_snapshot());
        assertions
            .iter()
            .filter(|a| a.enabled)
            .map(|a| context.evaluate(a))
            .collect()
    }
}

/// One script's state while it runs: what it can read, the mirrors its
/// writes update (so `get_env` after `set_env` reads the new value),
/// and the effects it asked for, in order.
struct ScriptState {
    input: ScriptInput,
    env: BTreeMap<String, String>,
    collection_vars: BTreeMap<String, String>,
    runtime_vars: BTreeMap<String, Value>,
    /// The headers `get_header` reads: the request's before it is sent,
    /// the response's after (as `ScriptInput::headers` carries them),
    /// with this script's own sets and deletes applied.
    headers: Vec<(String, String)>,
    effects: Vec<Effect>,
    send_guard: Option<nyawit_core::run::HostGuard>,
    /// The engine run's deadline, handed over before every host call
    /// so blocking calls (`sleep`, `send_request`) clamp themselves
    /// to the time left instead of outliving the script timeout.
    deadline: Option<Instant>,
}

impl ScriptState {
    fn new(
        input: ScriptInput,
        runtime_vars: BTreeMap<String, Value>,
        send_guard: Option<nyawit_core::run::HostGuard>,
    ) -> Self {
        Self {
            env: input.env.iter().cloned().collect(),
            collection_vars: input.scopes.collection.iter().cloned().collect(),
            headers: input.headers.clone(),
            input,
            runtime_vars,
            effects: Vec::new(),
            send_guard,
            deadline: None,
        }
    }

    /// Time left before the script deadline, when one is set.
    fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    /// The `request` and `response` maps a script starts with. They are
    /// a snapshot: `set_header` and friends report through effects (and
    /// `get_header` reads the mirror), they do not rewrite the map.
    fn globals(&self) -> Vec<(String, EngineValue)> {
        let request = engine_map(vec![
            ("url".into(), text(&self.input.url)),
            ("method".into(), text(&self.input.method)),
            ("name".into(), text(&self.input.name)),
            ("body".into(), text(&self.input.body)),
            ("request_body".into(), text(&self.input.body)),
            (
                "headers".into(),
                pairs_map(&self.input.request_headers, true),
            ),
            ("cookies".into(), pairs_map(&self.input.cookies, false)),
        ]);
        #[allow(clippy::cast_precision_loss)]
        let response_time_ms = self
            .input
            .response
            .as_ref()
            .map_or(0.0, |response| response.response_time_ms as f64);
        let response = match &self.input.response {
            Some(response) => engine_map(vec![
                (
                    "status".into(),
                    EngineValue::Number(f64::from(response.status)),
                ),
                ("status_text".into(), text(&response.status_text)),
                ("body".into(), text(&response.body)),
                ("response_body".into(), text(&response.body)),
                ("headers".into(), pairs_map(&self.input.headers, true)),
                (
                    "response_time_ms".into(),
                    EngineValue::Number(response_time_ms),
                ),
            ]),
            None => EngineValue::Null,
        };
        vec![
            ("request".to_owned(), request),
            ("response".to_owned(), response),
        ]
    }
}

fn text(value: &str) -> EngineValue {
    EngineValue::String(value.to_owned())
}

/// A script map from its entries (the engine's map is a `BTreeMap`).
fn engine_map(entries: Vec<(String, EngineValue)>) -> EngineValue {
    EngineValue::Map(entries.into_iter().collect())
}

/// Header/cookie pairs as a map. Header names are lowercased (HTTP
/// names are case-insensitive, and a script should not have to guess
/// the case the server used); the last of a repeated name wins.
fn pairs_map(pairs: &[(String, String)], lowercase_keys: bool) -> EngineValue {
    let mut map: Vec<(String, EngineValue)> = Vec::new();
    for (name, value) in pairs {
        let name = if lowercase_keys {
            name.to_ascii_lowercase()
        } else {
            name.clone()
        };
        match map.iter_mut().find(|(key, _)| *key == name) {
            Some(slot) => slot.1 = text(value),
            None => map.push((name, text(value))),
        }
    }
    EngineValue::Map(map.into_iter().collect())
}

/// A value as the text an effect carries: a string as itself, anything
/// else as its JSON, so `set_env("id", response_id)` stores `7` and a
/// map stores its JSON document.
fn value_text(value: &EngineValue) -> String {
    match value {
        EngineValue::String(text) => text.clone(),
        EngineValue::Null => "null".to_owned(),
        EngineValue::Number(number) => json_number_text(*number),
        other => engine_to_json(other).to_string(),
    }
}

/// How `log(...)` prints one argument: strings bare, the rest as JSON.
fn display_text(value: &EngineValue) -> String {
    match value {
        EngineValue::String(text) => text.clone(),
        EngineValue::Null => "null".to_owned(),
        EngineValue::Bool(flag) => flag.to_string(),
        EngineValue::Number(number) => json_number_text(*number),
        other => engine_to_json(other).to_string(),
    }
}

fn json_number_text(number: f64) -> String {
    // A whole number reads as itself (`8`, not `8.0`), as it did when
    // values arrived as JSON integers.
    if number.fract() == 0.0 && number.abs() < 9_007_199_254_740_992.0 {
        #[allow(clippy::cast_possible_truncation)]
        return (number as i64).to_string();
    }
    serde_json::Number::from_f64(number).map_or_else(|| number.to_string(), |n| n.to_string())
}

fn engine_to_json(value: &EngineValue) -> Value {
    match value {
        EngineValue::Null => Value::Null,
        EngineValue::Bool(flag) => Value::Bool(*flag),
        EngineValue::Number(number) => {
            serde_json::Number::from_f64(*number).map_or(Value::Null, Value::Number)
        }
        EngineValue::String(text) => Value::String(text.clone()),
        EngineValue::List(items) => Value::Array(items.iter().map(engine_to_json).collect()),
        EngineValue::Map(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), engine_to_json(value)))
                .collect(),
        ),
    }
}

fn json_to_engine(value: &Value) -> EngineValue {
    match value {
        Value::Null => EngineValue::Null,
        Value::Bool(flag) => EngineValue::Bool(*flag),
        Value::Number(number) => EngineValue::Number(number.as_f64().unwrap_or_default()),
        Value::String(text) => EngineValue::String(text.clone()),
        Value::Array(items) => EngineValue::List(items.iter().map(json_to_engine).collect()),
        Value::Object(entries) => EngineValue::Map(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), json_to_engine(value)))
                .collect(),
        ),
    }
}

fn map_get<'a>(value: &'a EngineValue, key: &str) -> Option<&'a EngineValue> {
    match value {
        EngineValue::Map(entries) => entries.get(key),
        _ => None,
    }
}

/// The argument checks every host function shares, worded for the
/// script author: `get_env(name) needs a string name`.
fn name_arg(function: &str, args: &[EngineValue], index: usize) -> Result<String, String> {
    match args.get(index) {
        Some(EngineValue::String(name)) if !name.is_empty() => Ok(name.clone()),
        _ => Err(format!("{function} needs a non-empty string name")),
    }
}

fn value_arg<'a>(
    function: &str,
    args: &'a [EngineValue],
    index: usize,
) -> Result<&'a EngineValue, String> {
    args.get(index)
        .ok_or_else(|| format!("{function} needs a value"))
}

/// A value a setter may store. `null` and non-finite numbers are
/// refused consistently by `set_var`/`set_env`/`set_collection_var`
/// (and the other setters): `set_var(name, null)` used to store a
/// typed null while `set_env(name, null)` stored the text `"null"`,
/// and an infinite number stored as JSON null in one place and the
/// text `"inf"` in another. Deleting is `delete_var`/`delete_env`.
fn storable(function: &str, value: &EngineValue) -> Result<(), String> {
    if matches!(value, EngineValue::Null) {
        let delete = match function {
            "set_env" => "delete_env(name)",
            "set_collection_var" => "delete_collection_var(name)",
            "set_header" => "delete_header(name)",
            _ => "delete_var(name)",
        };
        return Err(format!(
            "{function}(name, null) stores nothing; use {delete} to remove a value"
        ));
    }
    if value.contains_non_finite() {
        return Err(format!(
            "{function}(): non-finite numbers (NaN/infinity) cannot be stored"
        ));
    }
    Ok(())
}

/// Every host function the Nyawit script surface offers, with its
/// argument count range. One table drives three things that must
/// never drift apart: the reserved names the engine protects from
/// shadowing, arity validation, and the unknown-function message.
const HOST_FUNCTIONS: &[(&str, usize, usize)] = &[
    ("get_env", 1, 1),
    ("set_env", 2, 2),
    ("delete_env", 1, 1),
    ("get_var", 1, 1),
    ("set_var", 2, 2),
    ("delete_var", 1, 1),
    ("get_collection_var", 1, 1),
    ("set_collection_var", 2, 2),
    ("delete_collection_var", 1, 1),
    ("get_header", 1, 1),
    ("set_header", 2, 2),
    ("delete_header", 1, 1),
    ("get_cookie", 1, 1),
    ("set_body", 1, 1),
    ("set_url", 1, 1),
    ("set_method", 1, 1),
    ("test", 2, 3),
    ("log", 0, usize::MAX),
    ("print", 0, usize::MAX),
    ("set_next_request", 0, 1),
    ("skip_request", 0, 0),
    ("sleep", 1, 1),
    ("send_request", 1, 1),
];

const HOST_NAMES: &[&str] = &[
    "get_env",
    "set_env",
    "delete_env",
    "get_var",
    "set_var",
    "delete_var",
    "get_collection_var",
    "set_collection_var",
    "delete_collection_var",
    "get_header",
    "set_header",
    "delete_header",
    "get_cookie",
    "set_body",
    "set_url",
    "set_method",
    "test",
    "log",
    "print",
    "set_next_request",
    "skip_request",
    "sleep",
    "send_request",
];

impl Host for ScriptState {
    fn names(&self) -> &'static [&'static str] {
        HOST_NAMES
    }

    fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    fn call(&mut self, name: &str, args: &[EngineValue]) -> Result<EngineValue, EngineError> {
        // The engine's Host contract returns its Error type; the
        // dispatch below words mistakes as plain strings for the
        // script author, wrapped here as host errors (the
        // interpreter fills in the call position).
        self.dispatch(name, args).map_err(EngineError::host)
    }
}

impl ScriptState {
    #[allow(clippy::too_many_lines)] // one match arm per host function, read in order
    fn dispatch(&mut self, name: &str, args: &[EngineValue]) -> Result<EngineValue, String> {
        // Arity is validated for every host function before dispatch,
        // so a wrong argument count is a clear error, not a silently
        // ignored extra argument or a confusing type error.
        if let Some((_, min, max)) = HOST_FUNCTIONS.iter().find(|(known, _, _)| *known == name)
            && (args.len() < *min || args.len() > *max)
        {
            let expected = if min == max {
                format!("{min}")
            } else if *max == usize::MAX {
                format!("at least {min}")
            } else {
                format!("{min} to {max}")
            };
            return Err(format!(
                "{name}() needs {expected} argument(s), given {}",
                args.len()
            ));
        }
        match name {
            "get_env" => {
                let name = name_arg(name, args, 0)?;
                Ok(self.env.get(&name).map_or(EngineValue::Null, |v| text(v)))
            }
            "set_env" => {
                let (name, value) = (name_arg(name, args, 0)?, value_arg(name, args, 1)?);
                storable("set_env", value)?;
                let value = value_text(value);
                self.env.insert(name.clone(), value.clone());
                self.effects.push(Effect::SetEnv { name, value });
                Ok(EngineValue::Null)
            }
            "delete_env" => {
                let name = name_arg(name, args, 0)?;
                self.env.remove(&name);
                self.effects.push(Effect::DeleteEnv { name });
                Ok(EngineValue::Null)
            }
            "get_var" => {
                let name = name_arg(name, args, 0)?;
                Ok(self
                    .runtime_vars
                    .get(&name)
                    .map_or(EngineValue::Null, json_to_engine))
            }
            "set_var" => {
                let (name, value) = (name_arg(name, args, 0)?, value_arg(name, args, 1)?);
                storable("set_var", value)?;
                self.runtime_vars
                    .insert(name.clone(), engine_to_json(value));
                self.effects.push(Effect::SetVar {
                    name,
                    value: Some(value_text(value)),
                });
                Ok(EngineValue::Null)
            }
            "delete_var" => {
                let name = name_arg(name, args, 0)?;
                self.runtime_vars.remove(&name);
                self.effects.push(Effect::SetVar { name, value: None });
                Ok(EngineValue::Null)
            }
            "get_collection_var" => {
                let name = name_arg(name, args, 0)?;
                Ok(self
                    .collection_vars
                    .get(&name)
                    .map_or(EngineValue::Null, |v| text(v)))
            }
            "set_collection_var" => {
                let (name, value) = (name_arg(name, args, 0)?, value_arg(name, args, 1)?);
                storable("set_collection_var", value)?;
                let value = value_text(value);
                self.collection_vars.insert(name.clone(), value.clone());
                self.effects.push(Effect::SetCollectionVar {
                    name,
                    value: Some(value),
                });
                Ok(EngineValue::Null)
            }
            "delete_collection_var" => {
                let name = name_arg(name, args, 0)?;
                self.collection_vars.remove(&name);
                self.effects
                    .push(Effect::SetCollectionVar { name, value: None });
                Ok(EngineValue::Null)
            }
            "get_header" => {
                let name = name_arg(name, args, 0)?;
                Ok(self
                    .headers
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(&name))
                    .map_or(EngineValue::Null, |(_, value)| text(value)))
            }
            "set_header" => {
                let (name, value) = (name_arg(name, args, 0)?, value_arg(name, args, 1)?);
                storable("set_header", value)?;
                let value = value_text(value);
                self.headers
                    .retain(|(key, _)| !key.eq_ignore_ascii_case(&name));
                self.headers.push((name.clone(), value.clone()));
                self.effects.push(Effect::SetHeader { name, value });
                Ok(EngineValue::Null)
            }
            "delete_header" => {
                let name = name_arg(name, args, 0)?;
                self.headers
                    .retain(|(key, _)| !key.eq_ignore_ascii_case(&name));
                self.effects.push(Effect::DeleteHeader { name });
                Ok(EngineValue::Null)
            }
            "get_cookie" => {
                let name = name_arg(name, args, 0)?;
                Ok(self
                    .input
                    .cookies
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map_or(EngineValue::Null, |(_, value)| text(value)))
            }
            "set_body" => {
                let value = value_arg(name, args, 0)?;
                storable("set_body", value)?;
                self.effects.push(Effect::SetBody(value_text(value)));
                Ok(EngineValue::Null)
            }
            "set_url" => {
                let value = value_arg(name, args, 0)?;
                storable("set_url", value)?;
                self.effects.push(Effect::SetUrl(value_text(value)));
                Ok(EngineValue::Null)
            }
            "set_method" => {
                let value = value_arg(name, args, 0)?;
                storable("set_method", value)?;
                self.effects.push(Effect::SetMethod(value_text(value)));
                Ok(EngineValue::Null)
            }
            "test" => {
                let test_name = name_arg(name, args, 0)?;
                let passed = match args.get(1) {
                    Some(EngineValue::Bool(flag)) => *flag,
                    _ => return Err("test(name, passed) needs a boolean passed".to_owned()),
                };
                let error = match args.get(2) {
                    Some(EngineValue::String(message)) if !message.is_empty() => {
                        Some(message.clone())
                    }
                    _ => None,
                };
                self.effects.push(Effect::Test {
                    name: test_name,
                    passed,
                    error,
                });
                Ok(EngineValue::Bool(passed))
            }
            "log" | "print" => {
                let line = args.iter().map(display_text).collect::<Vec<_>>().join(" ");
                self.effects.push(Effect::Log(line));
                Ok(EngineValue::Null)
            }
            "set_next_request" => {
                let next = match args.first() {
                    Some(EngineValue::String(name)) if !name.is_empty() => Some(name.clone()),
                    Some(EngineValue::Null) | None => None,
                    _ => {
                        return Err(
                            "set_next_request(name) needs a request name or null".to_owned()
                        );
                    }
                };
                self.effects.push(Effect::SetNextRequest(next));
                Ok(EngineValue::Null)
            }
            "skip_request" => {
                self.effects.push(Effect::SkipRequest);
                Ok(EngineValue::Null)
            }
            "sleep" => {
                let ms = match args.first() {
                    Some(EngineValue::Number(ms)) if *ms > 0.0 && ms.is_finite() => *ms,
                    _ => return Err("sleep(ms) needs a positive number of milliseconds".into()),
                };
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let mut wait = Duration::from_millis(ms.min(60_000.0) as u64);
                // Clamp to the script deadline: sleeping past it is a
                // limit error from the engine, not a longer run.
                if let Some(remaining) = self.remaining() {
                    wait = wait.min(remaining);
                }
                std::thread::sleep(wait);
                Ok(EngineValue::Null)
            }
            "send_request" => self.send_request(args),
            other => Err(format!(
                "unknown function {other}() — the Nyawit script surface is {} \
                 (see docs/SCRIPTING.md); the language builtins are {}",
                HOST_NAMES.join(", "),
                nyawit_engine::stdlib::BUILTIN_NAMES.join(", ")
            )),
        }
    }
}

/// Percent-encode one query component (RFC 3986 unreserved set).
fn percent_encode_component(text: &str) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push('%');
                out.push(DIGITS[(byte >> 4) as usize] as char);
                out.push(DIGITS[(byte & 0x0f) as usize] as char);
            }
        }
    }
    out
}

/// The final URI a `send_request` will actually request: `params`
/// percent-encoded and appended before any `#fragment`. The send
/// guard judges this URI, never the bare `url` — a param value must
/// not smuggle a different host past the guard (`?next=https://…`
/// stays a query value, encoded).
fn build_final_uri(url: &str, params: Option<&EngineValue>) -> Result<String, String> {
    let Some(EngineValue::Map(params)) = params else {
        return Ok(url.to_owned());
    };
    let (base, fragment) = match url.split_once('#') {
        Some((base, fragment)) => (base, Some(fragment)),
        None => (url, None),
    };
    let mut uri = base.to_owned();
    for (name, value) in params {
        if matches!(value, EngineValue::Null) || value.contains_non_finite() {
            return Err(format!(
                "send_request: param {name:?} must not be null or non-finite"
            ));
        }
        uri.push(if uri.contains('?') { '&' } else { '?' });
        uri.push_str(&percent_encode_component(name));
        uri.push('=');
        uri.push_str(&percent_encode_component(&value_text(value)));
    }
    if let Some(fragment) = fragment {
        uri.push('#');
        uri.push_str(fragment);
    }
    Ok(uri)
}

/// Headers a script must not set on `send_request`: they describe the
/// transport, and letting a script forge them desynchronises the
/// request the guard approved from the bytes on the wire.
fn check_send_header(name: &str, value: &EngineValue) -> Result<String, String> {
    if ["host", "content-length", "transfer-encoding"]
        .iter()
        .any(|forbidden| name.eq_ignore_ascii_case(forbidden))
    {
        return Err(format!(
            "send_request: header {name:?} is set by the transport and \
             cannot be set from a script"
        ));
    }
    if matches!(value, EngineValue::Null) || value.contains_non_finite() {
        return Err(format!(
            "send_request: header {name:?} must not be null or non-finite"
        ));
    }
    let value = value_text(value);
    ureq::http::HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| format!("send_request: invalid header name {name:?}"))?;
    ureq::http::HeaderValue::from_str(&value)
        .map_err(|_| format!("send_request: invalid value for header {name:?}"))?;
    Ok(value)
}

impl ScriptState {
    /// `send_request({url, method, headers, body, params, timeout_ms})`
    /// (or `send_request(url)`): one blocking HTTP request, answering
    /// `{status, status_text, headers, body, data}` where `data` is the
    /// body parsed as JSON when it is JSON, else null. A refusal or a
    /// failed send is the script's error, with the reason.
    ///
    /// The guard judges the URL before anything leaves, and under a
    /// guard redirects are not followed — the same rules the request's
    /// own send lives under, because this is the script's side door.
    #[allow(clippy::too_many_lines)] // one linear send: options, guard, request, response
    fn send_request(&mut self, args: &[EngineValue]) -> Result<EngineValue, String> {
        // The script's own string limit: a body the script could not
        // hold as a string is not one it may send or receive either.
        const MAX_SEND_BODY: usize = 1_000_000;
        let options = match args.first() {
            Some(EngineValue::String(url)) => engine_map(vec![("url".to_owned(), text(url))]),
            Some(map @ EngineValue::Map(_)) => map.clone(),
            _ => {
                return Err(
                    "send_request needs a url string or an options map {url, method, \
                     headers, body}"
                        .to_owned(),
                );
            }
        };
        let url = match map_get(&options, "url") {
            Some(EngineValue::String(url)) if !url.is_empty() => url.clone(),
            _ => return Err("send_request needs a url".to_owned()),
        };
        // Build the final URI first (params encoded), then guard it:
        // the guard judges exactly what will be requested.
        let uri = build_final_uri(&url, map_get(&options, "params"))?;
        if let Some(guard) = &self.send_guard {
            guard(&uri).map_err(|why| format!("send_request: {why}"))?;
        }
        let method = match map_get(&options, "method") {
            Some(EngineValue::String(method)) => method.to_ascii_uppercase(),
            _ => "GET".to_owned(),
        };
        // A script may ask for less, never for unbounded: the GUI thread
        // pool and the user's machine are not the script's to park.
        // The script deadline clamps it further.
        let mut timeout =
            match map_get(&options, "timeout_ms").or_else(|| map_get(&options, "timeout")) {
                Some(EngineValue::Number(ms)) if ms.is_finite() => {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let ms = ms.clamp(1.0, 120_000.0) as u64;
                    Duration::from_millis(ms)
                }
                _ => Duration::from_secs(30),
            };
        if let Some(remaining) = self.remaining() {
            timeout = timeout.min(remaining.max(Duration::from_millis(1)));
        }
        // One crypto stack: the same aws-lc provider as
        // reqwest/tonic, not the ring ureq's "rustls" feature bundles.
        let mut config = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false);
        if self.send_guard.is_some() {
            config = config.max_redirects(0);
        }
        let agent: ureq::Agent = config
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::Rustls)
                    .unversioned_rustls_crypto_provider(Arc::new(
                        rustls::crypto::aws_lc_rs::default_provider(),
                    ))
                    .build(),
            )
            .build()
            .into();
        let data = map_get(&options, "body")
            .or_else(|| map_get(&options, "data"))
            .cloned()
            .unwrap_or(EngineValue::Null);
        if data.contains_non_finite() {
            return Err("send_request: body must not contain non-finite numbers".to_owned());
        }
        if !matches!(data, EngineValue::Null | EngineValue::String(_))
            && data.estimated_size() > MAX_SEND_BODY
        {
            return Err(format!(
                "send_request: body is over the {MAX_SEND_BODY}-byte cap"
            ));
        }
        let body = match &data {
            EngineValue::Null => String::new(),
            EngineValue::String(text) => text.clone(),
            other => engine_to_json(other).to_string(),
        };
        if body.len() > MAX_SEND_BODY {
            return Err(format!(
                "send_request: body is {} bytes, over the {MAX_SEND_BODY}-byte cap",
                body.len()
            ));
        }
        let mut builder = ureq::http::Request::builder()
            .method(
                method
                    .parse::<ureq::http::Method>()
                    .map_err(|_| format!("send_request: unknown method {method}"))?,
            )
            .uri(&uri);
        let mut has_content_type = false;
        if let Some(EngineValue::Map(headers)) = map_get(&options, "headers") {
            for (name, value) in headers {
                has_content_type |= name.eq_ignore_ascii_case("content-type");
                let value = check_send_header(name, value)?;
                builder = builder.header(name, value);
            }
        }
        if !has_content_type && !matches!(data, EngineValue::Null | EngineValue::String(_)) {
            builder = builder.header("content-type", "application/json");
        }
        let request = builder
            .body(body)
            .map_err(|e| format!("send_request: {e}"))?;
        let mut response = agent
            .run(request)
            .map_err(|e| format!("send_request: {e}"))?;
        let status = response.status().as_u16();
        let status_text = response
            .status()
            .canonical_reason()
            .unwrap_or_default()
            .to_owned();
        let mut headers: Vec<(String, EngineValue)> = Vec::new();
        for (name, value) in response.headers() {
            if let Ok(value) = value.to_str() {
                let name = name.as_str().to_ascii_lowercase();
                match headers.iter_mut().find(|(key, _)| *key == name) {
                    Some(slot) => slot.1 = text(value),
                    None => headers.push((name, text(value))),
                }
            }
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_SEND_BODY as u64)
            .read_to_string()
            .map_err(|e| format!("send_request: {e}"))?;
        let data = serde_json::from_str::<Value>(&body)
            .map_or(EngineValue::Null, |json| json_to_engine(&json));
        Ok(engine_map(vec![
            ("status".to_owned(), EngineValue::Number(f64::from(status))),
            ("status_text".to_owned(), text(&status_text)),
            (
                "headers".to_owned(),
                EngineValue::Map(headers.into_iter().collect()),
            ),
            ("body".to_owned(), text(&body)),
            ("data".to_owned(), data),
        ]))
    }
}

/// A marker that only a Bruno/Postman JavaScript script or a script in
/// the old nyawit-engine language carries. Scripts are nyawit-engine
/// now; one still written against the old surfaces gets a migration
/// error instead of a mysterious parse failure.
///
/// Detection reads code only: string literals and comments (`//` and
/// `/* */`) are blanked first, markers match on token boundaries (so
/// `myreq.`, `expectation(`, and `header_name` are not markers), and
/// names the script itself declares (`let res = {...}; res.status`,
/// `fn header(x) {...}`) are the user's own, not the old surface.
fn legacy_marker(source: &str) -> Option<&'static str> {
    let code = blank_strings_and_comments(source);
    let declared = declared_names(&code);

    // Dotted old-surface roots: `bru.`, `pm.`, `req.`, `res.`, ...
    for root in ["bru", "pm", "postman", "console", "req", "res"] {
        if !declared.iter().any(|name| name == root) && dotted_use(&code, root) {
            return Some(match root {
                "bru" => "bru.",
                "pm" => "pm.",
                "postman" => "postman.",
                "console" => "console.",
                "req" => "req.",
                _ => "res.",
            });
        }
    }
    // Bare old-surface calls and globals, unless the script defines
    // its own function/variable with that name.
    for name in [
        "expect",
        "require",
        "fetch",
        "setTimeout",
        "setInterval",
        "header",
        "cookie",
    ] {
        if !declared.iter().any(|declared| declared == name) && bare_call(&code, name) {
            return Some(match name {
                "expect" => "expect(",
                "require" => "require(",
                "fetch" => "fetch(",
                "setTimeout" => "setTimeout(",
                "setInterval" => "setInterval(",
                "header" => "header(",
                _ => "cookie(",
            });
        }
    }
    for name in [
        "responseBody",
        "responseCode",
        "XMLHttpRequest",
        "Promise",
        "process",
        "module",
        "exports",
        "globalThis",
        "window",
        "document",
    ] {
        if !declared.iter().any(|declared| declared == name) && word_use(&code, name) {
            return Some(match name {
                "responseBody" => "responseBody",
                "responseCode" => "responseCode",
                "XMLHttpRequest" => "XMLHttpRequest",
                "Promise" => "Promise",
                "process" => "process",
                "module" => "module",
                "exports" => "exports",
                "globalThis" => "globalThis",
                "window" => "window",
                _ => "document",
            });
        }
    }
    // Dotted standard-library roots JavaScript scripts reach for.
    for root in [
        "JSON", "Object", "Array", "Math", "Date", "Number", "String",
    ] {
        if !declared.iter().any(|name| name == root) && dotted_use(&code, root) {
            return Some(match root {
                "JSON" => "JSON.",
                "Object" => "Object.",
                "Array" => "Array.",
                "Math" => "Math.",
                "Date" => "Date.",
                "Number" => "Number.",
                _ => "String.",
            });
        }
    }
    // JavaScript-only syntax, on token boundaries.
    for (marker, label) in [
        ("=>", "=>"),
        ("===", "==="),
        ("!==", "!=="),
        ("?.", "?."),
        ("??", "??"),
        ("...", "..."),
        ("**", "**"),
        ("++", "++"),
        ("--", "--"),
        ("`", "`"),
        ("tests[", "tests["),
    ] {
        if marker == "tests[" && declared.iter().any(|name| name == "tests") {
            continue;
        }
        if code.contains(marker) {
            return Some(label);
        }
    }
    // JavaScript-only keywords in keyword position.
    for keyword in [
        "const",
        "var",
        "function",
        "class",
        "extends",
        "new",
        "typeof",
        "instanceof",
        "void",
        "delete",
        "yield",
        "await",
        "async",
        "switch",
        "debugger",
        "import",
        "export",
    ] {
        if !declared.iter().any(|name| name == keyword) && keyword_use(&code, keyword) {
            return Some(match keyword {
                "const" => "const",
                "var" => "var",
                "function" => "function",
                "class" => "class",
                "extends" => "extends",
                "new" => "new",
                "typeof" => "typeof",
                "instanceof" => "instanceof",
                "void" => "void",
                "delete" => "delete",
                "yield" => "yield",
                "await" => "await",
                "async" => "async",
                "switch" => "switch",
                "debugger" => "debugger",
                "import" => "import",
                _ => "export",
            });
        }
    }
    None
}

/// Names the script declares itself: `let x`, `fn x`, `for x`, and
/// function parameters. Their uses are the user's, not markers.
fn declared_names(code: &str) -> Vec<String> {
    let idents = ident_spans(code);
    let mut declared = Vec::new();
    for (index, (name, _)) in idents.iter().enumerate() {
        match name.as_str() {
            "let" | "for" => {
                if let Some((next, _)) = idents.get(index + 1) {
                    declared.push(next.clone());
                }
            }
            "fn" => {
                // `fn name(params)` or `fn(params)`: the name (when
                // present) and every parameter are declared.
                let mut cursor = index + 1;
                if let Some((next, _)) = idents.get(cursor)
                    && code[idents[index].1..].contains('(')
                {
                    // A name only when it is not itself a parameter:
                    // it directly follows `fn` before any `(`.
                    let between = &code[idents[index].1..idents[cursor].1 - next.len()];
                    if !between.contains('(') {
                        declared.push(next.clone());
                        cursor += 1;
                    }
                }
                // Parameters: identifiers between the first `(` after
                // `fn` and its matching `)`.
                if let Some(open) = code[idents[index].1..].find('(') {
                    let open = idents[index].1 + open;
                    if let Some(close) = code[open..].find(')') {
                        let close = open + close;
                        for (param, at) in &idents[cursor..] {
                            if *at > open && *at < close {
                                declared.push(param.clone());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    declared
}

/// Identifier spans in `code`: (name, byte offset just past the name).
fn ident_spans(code: &str) -> Vec<(String, usize)> {
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;
    for (at, ch) in code.char_indices() {
        let ident_char = ch.is_alphanumeric() || ch == '_' || ch == '$';
        match (start, ident_char) {
            (None, true) if !ch.is_ascii_digit() => start = Some(at),
            (Some(begin), false) => {
                spans.push((code[begin..at].to_owned(), at));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(begin) = start {
        spans.push((code[begin..].to_owned(), code.len()));
    }
    spans
}

fn is_ident_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

/// Whether `word` appears in `code` on token boundaries, not after a
/// dot (a member named like a keyword is the user's own).
fn word_positions<'a>(code: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    code.match_indices(word).filter_map(move |(at, _)| {
        let before_ok = code[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !is_ident_char(c) && c != '.');
        let after_ok = code[at + word.len()..]
            .chars()
            .next()
            .is_none_or(|c| !is_ident_char(c));
        (before_ok && after_ok).then_some(at)
    })
}

fn word_use(code: &str, word: &str) -> bool {
    word_positions(code, word).next().is_some()
}

/// `root.` or `root[` on a token boundary.
fn dotted_use(code: &str, root: &str) -> bool {
    word_positions(code, root)
        .any(|at| code[at + root.len()..].trim_start().starts_with(['.', '[']))
}

/// `name(` as a bare call on a token boundary.
fn bare_call(code: &str, name: &str) -> bool {
    word_positions(code, name).any(|at| code[at + name.len()..].trim_start().starts_with('('))
}

/// A JavaScript keyword in keyword position: followed by a name,
/// `(`, `{`, or an operator — not a map key (`{const: 1}`), member,
/// or variable the script declared with that name.
fn keyword_use(code: &str, keyword: &str) -> bool {
    word_positions(code, keyword).any(|at| {
        let rest = code[at + keyword.len()..].trim_start();
        // Map key or label: `{const: 1}` is data, not a declaration.
        if rest.starts_with(':') {
            return false;
        }
        match keyword {
            // `const x =`, `var x`, `class X`, `function f(`,
            // `function(`, `new X`, `extends X`, `switch (`.
            "const" | "var" | "class" | "extends" | "new" | "switch" => rest
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '('),
            "function" => {
                rest.starts_with('(')
                    || rest
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphabetic() || c == '_')
            }
            "async" => {
                rest.starts_with("fn") || rest.contains("=>") || {
                    let head: String = rest.chars().take(16).collect();
                    head.contains('(')
                }
            }
            "import" | "export" => rest
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '{' || c == '('),
            _ => true,
        }
    })
}

/// `source` with string literal contents and comments replaced by
/// spaces, so marker detection reads code, not text a script prints
/// or comments out. A backtick is left in place: template literals
/// are JavaScript, and the backtick itself is the marker.
fn blank_strings_and_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' | '\'' | '`' => {
                out.push(if c == '`' { '`' } else { ' ' });
                let mut escaped = false;
                for inner in chars.by_ref() {
                    out.push(if inner == '\n' { '\n' } else { ' ' });
                    if escaped {
                        escaped = false;
                    } else if inner == '\\' {
                        escaped = true;
                    } else if inner == c {
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => {
                out.push(' ');
                for inner in chars.by_ref() {
                    if inner == '\n' {
                        out.push('\n');
                        break;
                    }
                    out.push(' ');
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                out.push(' ');
                out.push(' ');
                chars.next();
                let mut previous = '\0';
                for inner in chars.by_ref() {
                    out.push(if inner == '\n' { '\n' } else { ' ' });
                    if previous == '*' && inner == '/' {
                        break;
                    }
                    previous = inner;
                }
            }
            _ => out.push(c),
        }
    }
    out
}

fn migration_message(marker: &str) -> String {
    format!(
        "this script uses `{marker}`, from the old JavaScript (Bruno/Postman) or \
         old nyawit-engine surface, which Nyawit API no longer runs — scripts are \
         written in the nyawit-engine language now. Rewrite it with the Nyawit \
         surface: request/response maps, get_env/set_env, get_var/set_var, \
         get_collection_var/set_collection_var, get_header/set_header, set_body, \
         set_url, set_method, test(name, passed), log(...), send_request(...). \
         Example: test(\"status 200\", response.status == 200). \
         See docs/SCRIPTING.md."
    )
}

/// What an assertion expression read. `Undefined` (a name or field that
/// is not there) is kept apart from JSON `null`, because the Assert
/// tab has separate operators for the two.
#[derive(Debug, Clone, PartialEq)]
enum AValue {
    Undefined,
    Json(Value),
}

impl AValue {
    fn describe(&self) -> String {
        match self {
            Self::Undefined => "undefined".to_owned(),
            Self::Json(Value::String(text)) => format!("{text:?}"),
            Self::Json(value) => value.to_string(),
        }
    }

    fn as_number(&self) -> Option<f64> {
        match self {
            Self::Json(Value::Number(number)) => number.as_f64(),
            Self::Json(Value::String(text)) => text.trim().parse().ok(),
            _ => None,
        }
    }

    fn as_text(&self) -> Option<String> {
        match self {
            Self::Json(Value::String(text)) => Some(text.clone()),
            Self::Json(Value::Number(number)) => Some(number.to_string()),
            Self::Json(Value::Bool(flag)) => Some(flag.to_string()),
            _ => None,
        }
    }
}

/// The names an assertion expression and its `{{variables}}` read: the
/// request, the response, and every variable in scope (runtime over
/// environment over collection, as resolution reads them).
struct AssertionContext {
    input: ScriptInput,
    runtime_vars: BTreeMap<String, Value>,
}

impl AssertionContext {
    fn new(input: &ScriptInput, runtime_vars: &BTreeMap<String, Value>) -> Self {
        Self {
            input: input.clone(),
            runtime_vars: runtime_vars.clone(),
        }
    }

    /// A variable by name, in resolution order.
    fn variable(&self, name: &str) -> Option<Value> {
        if let Some(value) = self.runtime_vars.get(name) {
            return Some(value.clone());
        }
        let mut pairs = self
            .input
            .env
            .iter()
            .chain(&self.input.scopes.collection)
            .chain(&self.input.scopes.folder)
            .chain(&self.input.scopes.request);
        pairs
            .find(|(key, _)| key == name)
            .map(|(_, value)| Value::String(value.clone()))
    }

    /// `{{name}}` filled in from the variables in scope; an unknown
    /// name stays as typed, as resolution leaves it.
    fn interpolate(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find("{{") {
            out.push_str(&rest[..open]);
            let after = &rest[open + 2..];
            match after.find("}}") {
                Some(close) => {
                    let name = after[..close].trim();
                    match self.variable(name) {
                        Some(Value::String(value)) => out.push_str(&value),
                        Some(value) => out.push_str(&value.to_string()),
                        None => out.push_str(&rest[open..open + 2 + close + 2]),
                    }
                    rest = &after[close + 2..];
                }
                None => {
                    out.push_str(&rest[open..]);
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out
    }

    /// The response body as a value: parsed JSON when it is JSON, the
    /// raw text otherwise.
    fn response_body(&self) -> Value {
        let body = self
            .input
            .response
            .as_ref()
            .map_or("", |response| response.body.as_str());
        serde_json::from_str(body).unwrap_or_else(|_| Value::String(body.to_owned()))
    }

    fn request_body(&self) -> Value {
        serde_json::from_str(&self.input.body)
            .unwrap_or_else(|_| Value::String(self.input.body.clone()))
    }

    fn headers_value(pairs: &[(String, String)]) -> Value {
        Value::Object(
            pairs
                .iter()
                .map(|(name, value)| (name.to_ascii_lowercase(), Value::String(value.clone())))
                .collect(),
        )
    }

    /// One root of an expression path: `res`/`response`, `req`/`request`,
    /// or a bare variable name.
    fn root(&self, name: &str) -> AValue {
        match name {
            "res" | "response" => match &self.input.response {
                Some(response) => AValue::Json(serde_json::json!({
                    "status": response.status,
                    "statusText": response.status_text,
                    "status_text": response.status_text,
                    "body": self.response_body(),
                    "response_body": self.response_body(),
                    "headers": Self::headers_value(&self.input.headers),
                    "responseTime": response.response_time_ms,
                    "response_time_ms": response.response_time_ms,
                    "url": self.input.url,
                })),
                None => AValue::Undefined,
            },
            "req" | "request" => AValue::Json(serde_json::json!({
                "url": self.input.url,
                "method": self.input.method,
                "name": self.input.name,
                "body": self.request_body(),
                "request_body": self.request_body(),
                "headers": Self::headers_value(&self.input.request_headers),
            })),
            other => self.variable(other).map_or(AValue::Undefined, AValue::Json),
        }
    }

    /// An assertion expression: a path (`res.body.items[0].id`,
    /// `res.headers['content-type']`, a bare variable, optionally
    /// deeper), or a literal. Anything else is an error worth showing,
    /// not a silent failure.
    fn expression(&self, raw: &str) -> Result<AValue, String> {
        let text = raw.trim();
        if text.is_empty() {
            return Err("the assertion expression is empty".to_owned());
        }
        if let Some(literal) = parse_literal(text) {
            return Ok(literal);
        }
        let mut segments = Vec::new();
        let mut rest = text;
        // The root name.
        let root_end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(rest.len());
        if root_end == 0 {
            return Err(format!(
                "cannot read assertion expression {raw:?}: write a path like \
                 res.status or res.body.id"
            ));
        }
        let root = &rest[..root_end];
        rest = &rest[root_end..];
        while !rest.is_empty() {
            if let Some(after_dot) = rest.strip_prefix('.') {
                let end = after_dot
                    .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                    .unwrap_or(after_dot.len());
                if end == 0 {
                    return Err(format!("cannot read assertion expression {raw:?}"));
                }
                segments.push(Segment::Key(after_dot[..end].to_owned()));
                rest = &after_dot[end..];
            } else if let Some(after_bracket) = rest.strip_prefix('[') {
                let Some(close) = after_bracket.find(']') else {
                    return Err(format!("cannot read assertion expression {raw:?}"));
                };
                let inside = after_bracket[..close].trim();
                if let Ok(index) = inside.parse::<usize>() {
                    segments.push(Segment::Index(index));
                } else if let Some(key) = unquote(inside) {
                    segments.push(Segment::Key(key));
                } else {
                    return Err(format!("cannot read assertion expression {raw:?}"));
                }
                rest = &after_bracket[close + 1..];
            } else {
                return Err(format!(
                    "cannot read assertion expression {raw:?}: write a path like \
                     res.status or res.body.id"
                ));
            }
        }
        let mut value = self.root(root);
        for segment in segments {
            value = match (value, segment) {
                (AValue::Json(Value::Object(map)), Segment::Key(key)) => map
                    .get(&key)
                    .cloned()
                    .map_or(AValue::Undefined, AValue::Json),
                (AValue::Json(Value::Array(items)), Segment::Index(index)) => items
                    .get(index)
                    .cloned()
                    .map_or(AValue::Undefined, AValue::Json),
                (AValue::Json(Value::Array(items)), Segment::Key(key)) => {
                    // `res.body.tags.length` reads as it did in JavaScript.
                    if key == "length" {
                        AValue::Json(Value::from(items.len()))
                    } else {
                        AValue::Undefined
                    }
                }
                (AValue::Json(Value::String(text)), Segment::Key(key)) if key == "length" => {
                    AValue::Json(Value::from(text.chars().count()))
                }
                _ => AValue::Undefined,
            };
        }
        Ok(value)
    }

    /// The right-hand side as typed: `true`/`false`/`null`/`undefined`,
    /// a quoted string and a number are literals; anything else is text
    /// with `{{variables}}` and `${path}` filled in.
    fn rhs(&self, raw: &str) -> AValue {
        let text = self.interpolate(raw).trim().to_owned();
        if let Some(literal) = parse_literal(&text) {
            return literal;
        }
        AValue::Json(Value::String(self.fill_paths(&text)))
    }

    /// `${res.status}` inside a right-hand-side text.
    fn fill_paths(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find("${") {
            out.push_str(&rest[..open]);
            let after = &rest[open + 2..];
            match after.find('}') {
                Some(close) => {
                    match self.expression(&after[..close]) {
                        Ok(AValue::Json(Value::String(value))) => out.push_str(&value),
                        Ok(AValue::Json(value)) => out.push_str(&value.to_string()),
                        _ => out.push_str(&rest[open..open + 2 + close + 1]),
                    }
                    rest = &after[close + 1..];
                }
                None => {
                    out.push_str(&rest[open..]);
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out
    }

    fn evaluate(&self, assertion: &Assertion) -> AssertionResult {
        let (passed, error) = match self.check(assertion) {
            Ok(()) => (true, None),
            Err(why) => (false, Some(why)),
        };
        AssertionResult {
            expression: assertion.expression.clone(),
            operator: assertion.operator.clone(),
            value: assertion.value.clone(),
            passed,
            error,
        }
    }

    #[allow(clippy::too_many_lines)] // one match arm per assertion operator
    fn check(&self, assertion: &Assertion) -> Result<(), String> {
        let lhs = self.expression(&assertion.expression)?;
        let operator = assertion.operator.as_str();
        let fail = |want: &str| -> String { format!("expected {} {want}", lhs.describe()) };
        match operator {
            "isEmpty" => is_empty(&lhs)
                .then_some(())
                .ok_or_else(|| fail("to be empty")),
            "isNotEmpty" => (!is_empty(&lhs))
                .then_some(())
                .ok_or_else(|| fail("to not be empty")),
            "isNull" => (lhs == AValue::Json(Value::Null))
                .then_some(())
                .ok_or_else(|| fail("to be null")),
            "isUndefined" => (lhs == AValue::Undefined)
                .then_some(())
                .ok_or_else(|| fail("to be undefined")),
            "isDefined" => (lhs != AValue::Undefined)
                .then_some(())
                .ok_or_else(|| fail("to be defined")),
            // Truthiness, as the language judges it: only undefined,
            // null, false, 0, and the empty string are falsy; a
            // non-empty string, a number, and any list/map are truthy.
            "isTruthy" => is_truthy(&lhs)
                .then_some(())
                .ok_or_else(|| fail("to be truthy")),
            "isFalsy" => (!is_truthy(&lhs))
                .then_some(())
                .ok_or_else(|| fail("to be falsy")),
            "isJson" => is_json(&lhs)
                .then_some(())
                .ok_or_else(|| fail("to be JSON")),
            "isNumber" => matches!(lhs, AValue::Json(Value::Number(_)))
                .then_some(())
                .ok_or_else(|| fail("to be a number")),
            "isString" => matches!(lhs, AValue::Json(Value::String(_)))
                .then_some(())
                .ok_or_else(|| fail("to be a string")),
            "isBoolean" => matches!(lhs, AValue::Json(Value::Bool(_)))
                .then_some(())
                .ok_or_else(|| fail("to be a boolean")),
            "isArray" => matches!(lhs, AValue::Json(Value::Array(_)))
                .then_some(())
                .ok_or_else(|| fail("to be an array")),
            "in" | "notIn" => {
                let mut text = assertion.value.trim();
                if text.starts_with('[') && text.ends_with(']') {
                    text = &text[1..text.len() - 1];
                }
                let options: Vec<AValue> = split_top_level_commas(text)
                    .iter()
                    .map(|part| self.rhs(part.trim()))
                    .collect();
                let found = options.iter().any(|option| values_equal(&lhs, option));
                let want = format!(
                    "to be one of [{}]",
                    options
                        .iter()
                        .map(AValue::describe)
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                if found == (operator == "in") {
                    Ok(())
                } else if operator == "in" {
                    Err(fail(&want))
                } else {
                    Err(fail(&format!(
                        "to not be one of [{}]",
                        want.trim_start_matches("to be one of [")
                            .trim_end_matches(']')
                    )))
                }
            }
            "between" => {
                let bounds: Vec<AValue> = split_top_level_commas(&assertion.value)
                    .iter()
                    .map(|part| self.rhs(part.trim()))
                    .collect();
                let (Some(value), Some(low), Some(high)) = (
                    lhs.as_number(),
                    bounds.first().and_then(AValue::as_number),
                    bounds.get(1).and_then(AValue::as_number),
                ) else {
                    return Err(fail(&format!("to be a number between {}", assertion.value)));
                };
                (low <= value && value <= high)
                    .then_some(())
                    .ok_or_else(|| fail(&format!("to be between {low} and {high}")))
            }
            "matches" | "notMatches" => {
                let mut pattern = self.interpolate(assertion.value.trim());
                if pattern.starts_with('/') && pattern.ends_with('/') && pattern.len() > 1 {
                    pattern = pattern[1..pattern.len() - 1].to_owned();
                }
                let regex = regex::Regex::new(&pattern)
                    .map_err(|e| format!("the pattern {pattern:?} is not a regex: {e}"))?;
                // A missing field fails both ways: matching against
                // the empty string would let `res.body.missing
                // matches /^$/` pass on a field that is not there.
                let Some(text) = lhs.as_text() else {
                    return Err(fail(&format!("to be present text matching /{pattern}/")));
                };
                let matched = regex.is_match(&text);
                if matched == (operator == "matches") {
                    Ok(())
                } else {
                    Err(fail(&format!(
                        "to {}match /{pattern}/",
                        if operator == "matches" { "" } else { "not " }
                    )))
                }
            }
            "eq" | "neq" | "gt" | "gte" | "lt" | "lte" | "contains" | "notContains" | "length"
            | "startsWith" | "endsWith" => {
                let rhs = self.rhs(&assertion.value);
                Self::compare(operator, &lhs, &rhs)
            }
            other => Err(format!(
                "unknown assertion operator {other:?} — the Assert tab offers eq, neq, \
                 gt, gte, lt, lte, in, notIn, contains, notContains, length, matches, \
                 notMatches, startsWith, endsWith, between, isEmpty, isNotEmpty, isNull, \
                 isUndefined, isDefined, isTruthy, isFalsy, isJson, isNumber, isString, \
                 isBoolean, isArray"
            )),
        }
    }

    fn compare(operator: &str, lhs: &AValue, rhs: &AValue) -> Result<(), String> {
        let fail = |want: String| format!("expected {} {want}", lhs.describe());
        match operator {
            "eq" => values_equal(lhs, rhs)
                .then_some(())
                .ok_or_else(|| fail(format!("to equal {}", rhs.describe()))),
            "neq" => (!values_equal(lhs, rhs))
                .then_some(())
                .ok_or_else(|| fail(format!("to not equal {}", rhs.describe()))),
            "gt" | "gte" | "lt" | "lte" => {
                let ordering = match (lhs.as_number(), rhs.as_number()) {
                    (Some(left), Some(right)) => left.partial_cmp(&right),
                    _ => match (lhs.as_text(), rhs.as_text()) {
                        (Some(left), Some(right)) => Some(left.cmp(&right)),
                        _ => None,
                    },
                };
                let (word, holds) = match operator {
                    "gt" => ("above", ordering == Some(std::cmp::Ordering::Greater)),
                    "gte" => (
                        "at least",
                        matches!(
                            ordering,
                            Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
                        ),
                    ),
                    "lt" => ("below", ordering == Some(std::cmp::Ordering::Less)),
                    _ => (
                        "at most",
                        matches!(
                            ordering,
                            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
                        ),
                    ),
                };
                holds
                    .then_some(())
                    .ok_or_else(|| fail(format!("to be {word} {}", rhs.describe())))
            }
            "contains" | "notContains" => {
                if matches!(lhs, AValue::Undefined) {
                    return Err(fail(format!(
                        "to be present and contain {}",
                        rhs.describe()
                    )));
                }
                let found = match (&lhs, rhs) {
                    (AValue::Json(Value::String(text)), _) => {
                        rhs.as_text().is_some_and(|needle| text.contains(&needle))
                    }
                    (AValue::Json(Value::Array(items)), AValue::Json(needle)) => {
                        items.iter().any(|item| json_equal(item, needle))
                    }
                    (AValue::Json(Value::Object(map)), _) => {
                        rhs.as_text().is_some_and(|key| map.contains_key(&key))
                    }
                    _ => false,
                };
                if found == (operator == "contains") {
                    Ok(())
                } else {
                    Err(fail(format!(
                        "to {}contain {}",
                        if operator == "contains" { "" } else { "not " },
                        rhs.describe()
                    )))
                }
            }
            "length" => {
                let length = match lhs {
                    AValue::Json(Value::String(text)) => Some(text.chars().count()),
                    AValue::Json(Value::Array(items)) => Some(items.len()),
                    AValue::Json(Value::Object(map)) => Some(map.len()),
                    _ => None,
                };
                let want = rhs.as_number();
                match (length, want) {
                    #[allow(clippy::cast_precision_loss)]
                    (Some(length), Some(want)) if (length as f64 - want).abs() < f64::EPSILON => {
                        Ok(())
                    }
                    _ => Err(fail(format!("to have length {}", rhs.describe()))),
                }
            }
            "startsWith" | "endsWith" => {
                let holds = match (lhs.as_text(), rhs.as_text()) {
                    (Some(text), Some(part)) if operator == "startsWith" => text.starts_with(&part),
                    (Some(text), Some(part)) => text.ends_with(&part),
                    _ => false,
                };
                holds.then_some(()).ok_or_else(|| {
                    fail(format!(
                        "to {} {}",
                        if operator == "startsWith" {
                            "start with"
                        } else {
                            "end with"
                        },
                        rhs.describe()
                    ))
                })
            }
            _ => unreachable!("compare only takes the binary operators"),
        }
    }
}

enum Segment {
    Key(String),
    Index(usize),
}

/// `true`/`false`/`null`/`undefined`, a quoted string, or a number, as
/// a literal; `None` when the text is none of those. A number too big
/// to hold exactly stays text, as it did before.
fn parse_literal(text: &str) -> Option<AValue> {
    match text {
        "true" => return Some(AValue::Json(Value::Bool(true))),
        "false" => return Some(AValue::Json(Value::Bool(false))),
        "null" => return Some(AValue::Json(Value::Null)),
        "undefined" => return Some(AValue::Undefined),
        _ => {}
    }
    if let Some(unquoted) = unquote(text) {
        return Some(AValue::Json(Value::String(unquoted)));
    }
    if !text.is_empty()
        && let Ok(number) = text.parse::<f64>()
        && number.is_finite()
    {
        #[allow(clippy::cast_precision_loss)]
        if number.abs() > 9_007_199_254_740_991.0 {
            return Some(AValue::Json(Value::String(text.to_owned())));
        }
        return serde_json::Number::from_f64(number).map(|n| AValue::Json(Value::Number(n)));
    }
    None
}

fn unquote(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() >= 2
        && (bytes[0] == b'"' || bytes[0] == b'\'')
        && bytes[bytes.len() - 1] == bytes[0]
    {
        Some(text[1..text.len() - 1].to_owned())
    } else {
        None
    }
}

/// Truthiness as the script language judges it.
fn is_truthy(value: &AValue) -> bool {
    match value {
        AValue::Undefined => false,
        AValue::Json(Value::Null) => false,
        AValue::Json(Value::Bool(flag)) => *flag,
        AValue::Json(Value::Number(number)) => {
            number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan())
        }
        AValue::Json(Value::String(text)) => !text.is_empty(),
        AValue::Json(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// Split on commas that are not inside quotes or brackets, so an
/// `in` list like `'a,b', "c,d", [1,2]` parses as three options,
/// not five fragments.
fn split_top_level_commas(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut depth = 0usize;
    for ch in text.chars() {
        match quote {
            Some(open) => {
                current.push(ch);
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == open {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    current.push(ch);
                }
                '[' | '{' | '(' => {
                    depth += 1;
                    current.push(ch);
                }
                ']' | '}' | ')' => {
                    depth = depth.saturating_sub(1);
                    current.push(ch);
                }
                ',' if depth == 0 => {
                    parts.push(std::mem::take(&mut current));
                }
                _ => current.push(ch),
            },
        }
    }
    parts.push(current);
    parts
}

fn is_empty(value: &AValue) -> bool {
    match value {
        AValue::Undefined => true,
        AValue::Json(Value::Null) => true,
        AValue::Json(Value::String(text)) => text.is_empty(),
        AValue::Json(Value::Array(items)) => items.is_empty(),
        AValue::Json(Value::Object(map)) => map.is_empty(),
        AValue::Json(_) => false,
    }
}

fn is_json(value: &AValue) -> bool {
    match value {
        AValue::Json(Value::Object(_) | Value::Array(_)) => true,
        AValue::Json(Value::String(text)) => {
            matches!(
                serde_json::from_str::<Value>(text),
                Ok(Value::Object(_) | Value::Array(_))
            )
        }
        _ => false,
    }
}

/// Equality as the tab judges it: numbers by value, everything else
/// strictly (a string is not the number it spells), lists and maps
/// deep.
fn values_equal(left: &AValue, right: &AValue) -> bool {
    match (left, right) {
        (AValue::Undefined, AValue::Undefined) => true,
        (AValue::Json(left), AValue::Json(right)) => json_equal(left, right),
        _ => false,
    }
}

fn json_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| json_equal(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| json_equal(value, other)))
        }
        _ => left == right,
    }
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
                body: "{\"id\": 7, \"tags\": [\"x\", \"y\"], \"ok\": true, \"note\": null}".into(),
                response_time_ms: 42,
            }),
            ..ScriptInput::default()
        }
    }

    fn state() -> ScriptState {
        ScriptState::new(input(), BTreeMap::new(), None)
    }

    fn s(text: &str) -> EngineValue {
        EngineValue::String(text.to_owned())
    }

    #[test]
    #[allow(clippy::too_many_lines)] // the whole host surface, exercised in order
    fn host_surface_reads_writes_and_reports_effects() {
        let mut host = state();
        assert_eq!(host.call("get_env", &[s("token")]).unwrap(), s("env-token"));
        assert_eq!(
            host.call("get_env", &[s("missing")]).unwrap(),
            EngineValue::Null
        );
        host.call("set_env", &[s("next"), EngineValue::Number(8.0)])
            .unwrap();
        assert_eq!(host.call("get_env", &[s("next")]).unwrap(), s("8"));
        host.call("delete_env", &[s("next")]).unwrap();
        assert_eq!(
            host.call("get_env", &[s("next")]).unwrap(),
            EngineValue::Null
        );

        host.call("set_var", &[s("saved"), EngineValue::Number(7.0)])
            .unwrap();
        assert_eq!(
            host.call("get_var", &[s("saved")]).unwrap(),
            EngineValue::Number(7.0),
            "runtime variables keep their type"
        );
        host.call("delete_var", &[s("saved")]).unwrap();
        assert_eq!(
            host.call("get_var", &[s("saved")]).unwrap(),
            EngineValue::Null
        );

        assert_eq!(
            host.call("get_collection_var", &[s("coll")]).unwrap(),
            s("from-collection")
        );
        host.call("set_collection_var", &[s("coll"), s("changed")])
            .unwrap();
        host.call("delete_collection_var", &[s("coll")]).unwrap();

        assert_eq!(
            host.call("get_header", &[s("Content-Type")]).unwrap(),
            s("application/json")
        );
        host.call("set_header", &[s("X-Token"), s("env-token")])
            .unwrap();
        assert_eq!(
            host.call("get_header", &[s("x-token")]).unwrap(),
            s("env-token")
        );
        host.call("delete_header", &[s("X-Token")]).unwrap();
        assert_eq!(
            host.call("get_header", &[s("X-Token")]).unwrap(),
            EngineValue::Null
        );

        host.call("set_body", &[s("{\"a\": 2}")]).unwrap();
        host.call("set_url", &[s("https://api.example/other")])
            .unwrap();
        host.call("set_method", &[s("PUT")]).unwrap();
        assert_eq!(
            host.call("test", &[s("created"), EngineValue::Bool(true)])
                .unwrap(),
            EngineValue::Bool(true)
        );
        host.call("test", &[s("broken"), EngineValue::Bool(false), s("why")])
            .unwrap();
        host.call("log", &[s("made"), EngineValue::Number(201.0)])
            .unwrap();
        host.call("print", &[s("also made")]).unwrap();
        host.call("set_next_request", &[s("Next")]).unwrap();
        host.call("set_next_request", &[EngineValue::Null]).unwrap();
        host.call("skip_request", &[]).unwrap();

        assert_eq!(
            host.effects,
            [
                Effect::SetEnv {
                    name: "next".into(),
                    value: "8".into()
                },
                Effect::DeleteEnv {
                    name: "next".into()
                },
                Effect::SetVar {
                    name: "saved".into(),
                    value: Some("7".into())
                },
                Effect::SetVar {
                    name: "saved".into(),
                    value: None
                },
                Effect::SetCollectionVar {
                    name: "coll".into(),
                    value: Some("changed".into())
                },
                Effect::SetCollectionVar {
                    name: "coll".into(),
                    value: None
                },
                Effect::SetHeader {
                    name: "X-Token".into(),
                    value: "env-token".into()
                },
                Effect::DeleteHeader {
                    name: "X-Token".into()
                },
                Effect::SetBody("{\"a\": 2}".into()),
                Effect::SetUrl("https://api.example/other".into()),
                Effect::SetMethod("PUT".into()),
                Effect::Test {
                    name: "created".into(),
                    passed: true,
                    error: None
                },
                Effect::Test {
                    name: "broken".into(),
                    passed: false,
                    error: Some("why".into())
                },
                Effect::Log("made 201".into()),
                Effect::Log("also made".into()),
                Effect::SetNextRequest(Some("Next".into())),
                Effect::SetNextRequest(None),
                Effect::SkipRequest,
            ]
        );
    }

    #[test]
    fn script_log_print_test_set_var_reach_the_host_as_effects() {
        // Regression: log/print must not be swallowed by an engine
        // builtin; they, test, and set_var are host calls whose
        // effects the app applies (Console, test results, variables).
        let engine = Engine::new();
        let effects = engine
            .run(
                "log(\"hello\", 201); print(\"also\"); \
                 test(\"created\", response.status == 201); \
                 set_var(\"saved\", 7);",
                input(),
            )
            .unwrap();
        assert_eq!(
            effects,
            [
                Effect::Log("hello 201".into()),
                Effect::Log("also".into()),
                Effect::Test {
                    name: "created".into(),
                    passed: true,
                    error: None
                },
                Effect::SetVar {
                    name: "saved".into(),
                    value: Some("7".into())
                },
            ]
        );
    }

    #[test]
    fn partial_effects_and_runtime_vars_survive_a_script_error() {
        let engine = Engine::new();
        let err = engine
            .run(
                "test(\"before\", true); log(\"hello\"); set_var(\"saved\", 7); \
                 assert(false, \"boom\");",
                input(),
            )
            .expect_err("script must fail");
        assert!(err.to_string().contains("boom"), "{err}");
        assert_eq!(
            err.effects(),
            [
                Effect::Test {
                    name: "before".into(),
                    passed: true,
                    error: None
                },
                Effect::Log("hello".into()),
                Effect::SetVar {
                    name: "saved".into(),
                    value: Some("7".into())
                },
            ]
        );
        // The runtime variable is in the session for the next script.
        let effects = engine
            .run("log(get_var(\"saved\"));", input())
            .expect("next script runs");
        assert_eq!(effects, [Effect::Log("7".into())]);
    }

    #[test]
    fn host_arity_unknown_and_reserved_names_are_clear() {
        let engine = Engine::new();
        for source in [
            "get_env()",
            "get_env(\"a\", \"b\")",
            "set_var(\"a\")",
            "skip_request(1)",
            "sleep()",
            "send_request()",
            "test(\"x\")",
        ] {
            let err = engine.run(source, input()).expect_err(source);
            assert!(err.to_string().contains("argument"), "{source}: {err}");
        }
        let err = engine
            .run("no_such_function(1)", input())
            .expect_err("unknown function");
        let message = err.to_string();
        for name in HOST_NAMES {
            assert!(message.contains(name), "missing {name}: {message}");
        }
        assert!(message.contains("json_parse"), "{message}");
        // Host/builtin/global names cannot be shadowed.
        for source in [
            "let set_var = 1;",
            "let len = 1;",
            "let response = 1;",
            "fn test(x) { return x; }",
            "response = 1;",
            "let x = 1; let x = 2;",
        ] {
            assert!(engine.run(source, input()).is_err(), "{source}");
        }
        // Member access on a null response (pre-request) reads null.
        let mut pre = input();
        pre.response = None;
        let effects = engine
            .run("log(response.status);", pre)
            .expect("null member reads null");
        assert_eq!(effects, [Effect::Log("null".into())]);
    }

    #[test]
    fn set_var_and_set_env_reject_null_and_non_finite_consistently() {
        let engine = Engine::new();
        for source in [
            "set_var(\"a\", null);",
            "set_env(\"a\", null);",
            "set_collection_var(\"a\", null);",
        ] {
            let err = engine.run(source, input()).expect_err(source);
            assert!(err.to_string().contains("delete_"), "{source}: {err}");
        }
        let mut host = state();
        for function in ["set_var", "set_env"] {
            assert!(
                host.call(function, &[s("a"), EngineValue::Number(f64::INFINITY)])
                    .is_err(),
                "{function} must reject infinity"
            );
            assert!(
                host.call(
                    function,
                    &[
                        s("a"),
                        EngineValue::List(vec![EngineValue::Number(f64::NAN)])
                    ]
                )
                .is_err(),
                "{function} must reject nested NaN"
            );
        }
    }

    #[test]
    fn send_request_final_uri_encoding_and_forbidden_headers() {
        let params = engine_map(vec![
            ("next".into(), s("https://evil.example/?a=b&c=d")),
            ("q".into(), s("a b")),
        ]);
        let uri =
            build_final_uri("https://api.example/items#frag", Some(&params)).expect("uri builds");
        assert_eq!(
            uri,
            "https://api.example/items?next=https%3A%2F%2Fevil.example%2F%3Fa%3Db%26c%3Dd&q=a%20b#frag"
        );
        for header in ["Host", "content-length", "Transfer-Encoding"] {
            assert!(
                check_send_header(header, &s("x")).is_err(),
                "{header} must be refused"
            );
        }
        assert!(check_send_header("x-token", &s("abc")).is_ok());
        assert!(check_send_header("x-token", &EngineValue::Null).is_err());
    }

    #[test]
    fn migration_detection_ignores_comments_strings_and_user_names() {
        for source in [
            "// bru.setEnvVar('a', 'b')\nset_env(\"a\", \"b\");",
            "/* pm.test('x', () => {}) */ test(\"x\", true);",
            "log(\"const x = res.body; // not code\");",
            "let res = {status: 200}; test(\"ok\", res.status == 200);",
            "let req = {url: \"x\"}; log(req.url);",
            "fn header(name) { return name; } log(header(\"x\"));",
            "let expectation = 1; log(expectation);",
            "let myreq = {url: \"x\"}; log(myreq.url);",
            "let data = {const: 1, function: 2}; log(data.const);",
            "let tests = [1, 2]; log(tests[0]);",
        ] {
            assert_eq!(legacy_marker(source), None, "{source}");
        }
        for source in [
            "var x = 1;",
            "function f() { return 1; }",
            "class Foo {}",
            "let x = new Date();",
            "if (typeof x === 'string') {}",
            "let y = a ?? b;",
            "let y = a?.b;",
            "x++;",
            "let s = `hello ${name}`;",
            "fetch('https://api.example');",
            "JSON.parse(response.body);",
            "const data = JSON.parse(res.body);",
            "async function f() { await g(); }",
        ] {
            assert!(legacy_marker(source).is_some(), "{source}");
        }
    }

    #[test]
    fn host_surface_names_its_mistakes() {
        let mut host = state();
        assert!(
            host.call("get_env", &[])
                .unwrap_err()
                .message()
                .contains("get_env")
        );
        assert!(host.call("test", &[s("x")]).is_err());
        assert!(
            host.call("bru.getEnvVar", &[s("token")])
                .unwrap_err()
                .message()
                .contains("unknown function")
        );
        assert!(host.call("send_request", &[engine_map(vec![])]).is_err());
    }

    #[test]
    fn globals_carry_the_request_and_response_maps() {
        let globals = state().globals();
        let request = &globals[0].1;
        assert_eq!(
            map_get(request, "url"),
            Some(&s("https://api.example/items"))
        );
        assert_eq!(map_get(request, "method"), Some(&s("POST")));
        let response = &globals[1].1;
        assert_eq!(
            map_get(response, "status"),
            Some(&EngineValue::Number(201.0))
        );
        assert_eq!(map_get(response, "status_text"), Some(&s("Created")));
        assert_eq!(
            map_get(response, "response_time_ms"),
            Some(&EngineValue::Number(42.0))
        );
        assert!(map_get(response, "response_body").is_some());
    }

    #[test]
    fn old_scripts_get_a_migration_error_not_a_mystery() {
        for source in [
            "bru.setEnvVar('a', 'b')",
            "pm.test('x', function () {})",
            "console.log(res.status)",
            "const id = res.body.id;",
            "test('x', () => true)",
            "log(header(\"x-token\"))",
            "set_env(\"a\", header(\"x\"))",
        ] {
            let marker = legacy_marker(source).unwrap_or_else(|| panic!("{source}"));
            assert!(
                migration_message(marker).contains("nyawit-engine"),
                "{source}"
            );
        }
        for source in [
            "set_env(\"a\", get_env(\"token\"))",
            "test(\"status 200\", response.status == 200)",
            "log(\"bru. is just text here\")",
            "set_header(\"X-A\", get_collection_var(\"coll\"))",
        ] {
            assert_eq!(legacy_marker(source), None, "{source}");
        }
    }

    #[test]
    fn assertions_cover_all_28_operators() {
        let engine = Engine::new();
        engine.set_runtime_var("seeded", Value::from(7));
        let cases: &[(&str, &str, &str, bool)] = &[
            ("res.status", "eq", "201", true),
            ("res.status", "eq", "200", false),
            ("res.status", "neq", "200", true),
            ("res.body.id", "gt", "1", true),
            ("res.body.id", "gte", "7", true),
            ("res.body.id", "lt", "10", true),
            ("res.body.id", "lte", "7", true),
            ("res.status", "in", "[200, 201]", true),
            ("res.status", "notIn", "404, 500", true),
            ("res.body.tags", "contains", "x", true),
            ("res.body.tags", "notContains", "z", true),
            ("res.body.tags", "length", "2", true),
            ("res.statusText", "matches", "/^Creat/", true),
            ("res.statusText", "notMatches", "Fail", true),
            ("res.statusText", "startsWith", "Crea", true),
            ("res.statusText", "endsWith", "ted", true),
            ("res.responseTime", "between", "10, 100", true),
            ("res.body.missing", "isEmpty", "", true),
            ("res.body.tags", "isNotEmpty", "", true),
            ("res.body.note", "isNull", "", true),
            ("res.body.missing", "isUndefined", "", true),
            ("res.body.id", "isDefined", "", true),
            ("res.body.ok", "isTruthy", "", true),
            ("res.body.ok", "isFalsy", "", false),
            ("res.body", "isJson", "", true),
            ("res.body.id", "isNumber", "", true),
            ("res.statusText", "isString", "", true),
            ("res.body.ok", "isBoolean", "", true),
            ("res.body.tags", "isArray", "", true),
            // Paths, variables and interpolation keep working.
            ("res.body.tags[1]", "eq", "y", true),
            ("res.headers['content-type']", "contains", "json", true),
            ("req.method", "eq", "POST", true),
            ("response.status", "eq", "201", true),
            ("seeded", "eq", "7", true),
            ("token", "eq", "env-token", true),
            ("res.body.id", "eq", "{{seeded}}", true),
            ("res.body.id", "eq", "not-a-number", false),
            // Truthiness, not strictly the boolean.
            ("res.body.id", "isTruthy", "", true),
            ("res.statusText", "isTruthy", "", true),
            ("res.body.missing", "isFalsy", "", true),
            ("res.body.note", "isFalsy", "", true),
            // A missing field fails matches/contains/startsWith and
            // their negations, instead of matching the empty string.
            ("res.body.missing", "matches", "/^$/", false),
            ("res.body.missing", "notMatches", "x", false),
            ("res.body.missing", "contains", "x", false),
            ("res.body.missing", "notContains", "x", false),
            ("res.body.missing", "startsWith", "", false),
            ("res.body.missing", "endsWith", "", false),
            // `in` lists parse quoted commas as one option.
            ("res.statusText", "in", "'Crea,ted', Created", true),
            ("res.body.tags[0]", "in", "'x,y', x", true),
        ];
        let assertions: Vec<Assertion> = cases
            .iter()
            .map(|(expression, operator, value, _)| {
                Assertion::new(
                    (*expression).to_owned(),
                    (*operator).to_owned(),
                    (*value).to_owned(),
                )
            })
            .collect();
        let results = engine.assertions(&assertions, input());
        assert_eq!(results.len(), cases.len());
        for (result, case) in results.iter().zip(cases) {
            assert_eq!(
                result.passed, case.3,
                "{} {} {} -> {:?}",
                case.0, case.1, case.2, result.error
            );
            assert_eq!(result.error.is_some(), !case.3, "{case:?}");
        }
        // A disabled assertion is skipped, an unknown operator fails
        // with its reason, and a broken expression says how to write one.
        let extra = vec![
            Assertion {
                enabled: false,
                ..Assertion::new("res.status".into(), "eq".into(), "500".into())
            },
            Assertion::new("res.status".into(), "approx".into(), "201".into()),
            Assertion::new("res.status == 201".into(), "eq".into(), "true".into()),
        ];
        let results = engine.assertions(&extra, input());
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|r| !r.passed && r.error.is_some()));
    }
}
