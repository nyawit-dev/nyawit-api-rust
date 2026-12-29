//! Pre-request and test scripts, run through a [`ScriptHost`] whatever
//! language implements it.
//!
//! Each phase runs the global script, then the request's own. A script's
//! effects are applied when it ends: environment changes at once, so the next
//! script reads them, and everything else collected in a [`ScriptsOutcome`].
//! Effects a script already asked for before it failed are kept too
//! ([`ScriptError::effects`]): a `test`/`log`/`set_var` before the error
//! stays recorded, exactly as it happened. Only applying pre-request
//! header/body/url/method changes to the outgoing request is gated on
//! the phase succeeding ([`prepare_scoped`]), because a half-prepared
//! request must not be sent as if it were whole.

use std::error::Error;
use std::fmt;

use crate::domain::collection::Assertion;
use crate::domain::environment::AppEnvironment;
use crate::domain::model::{BodyKind, Request};
use crate::domain::request::KeyValue;
use crate::domain::request::{HttpMethod, RawBodyType};
use crate::domain::response::HttpResponse;

/// The variable scopes beside the environment that a script reads, as
/// Bruno names them: the collection's variables, the folder's and the
/// request's own. Nyawit API stores collection variables; folder and
/// request variables are merged into those on import, so those two are
/// normally empty; scripts read the merged collection scope through
/// `get_collection_var`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VarScopes {
    pub collection: Vec<(String, String)>,
    pub folder: Vec<(String, String)>,
    pub request: Vec<(String, String)>,
}

/// What a script can read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptInput {
    pub env: Vec<(String, String)>,
    pub scopes: VarScopes,
    /// The request's enabled headers before it is sent; the response's after.
    pub headers: Vec<(String, String)>,
    /// The request's enabled headers in both phases, for `request.headers`
    /// after the response (when `headers` holds the response's).
    pub request_headers: Vec<(String, String)>,
    pub cookies: Vec<(String, String)>,
    /// The request body, in both phases.
    pub body: String,
    pub url: String,
    /// The request's method as it goes on the wire (`GET`, `POST`, …).
    pub method: String,
    /// The request's name, for `request.name`.
    pub name: String,
    pub response: Option<ScriptResponse>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptResponse {
    pub status: u16,
    pub status_text: String,
    pub body: String,
    /// How long the response took, for `response.response_time_ms`.
    pub response_time_ms: u64,
}

/// Something a script asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    SetEnv {
        name: String,
        value: String,
    },
    /// `delete_env`: the environment variable goes.
    DeleteEnv {
        name: String,
    },
    /// `set_var` / `delete_var`: a runtime variable (`None` deletes).
    /// It rides the environment for `{{variable}}` resolution during the
    /// run without marking it changed, so it is not saved as an
    /// environment variable on its own.
    SetVar {
        name: String,
        value: Option<String>,
    },
    /// `set_collection_var` / `delete_collection_var` (`None` deletes).
    SetCollectionVar {
        name: String,
        value: Option<String>,
    },
    SetHeader {
        name: String,
        value: String,
    },
    /// `delete_header`.
    DeleteHeader {
        name: String,
    },
    SetBody(String),
    /// `set_url`.
    SetUrl(String),
    /// `set_method`, as typed; an unknown method is ignored on apply.
    SetMethod(String),
    Test {
        name: String,
        passed: bool,
        /// Why it failed, when the script said (an `expect` message).
        error: Option<String>,
    },
    Log(String),
    /// `set_next_request(name)`: after this request, the
    /// runner jumps to the named one instead of the next in line.
    /// `None` is `set_next_request(null)`: the iteration ends here.
    SetNextRequest(Option<String>),
    /// `skip_request()`: in a pre-request script, this
    /// request is not sent at all.
    SkipRequest,
}

/// Where a runner goes after a request, as its scripts directed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlowDirective {
    /// The pre-request scripts skipped this request: nothing was sent.
    pub skip: bool,
    /// The next request to run, when a script named one (or ended the
    /// iteration); `None` is the ordinary next in line.
    pub next: Option<NextRequest>,
}

/// A script's choice for what runs next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextRequest {
    /// Jump to the request with this name (the first of that name).
    Named(String),
    /// End the iteration after this request.
    End,
}

/// Why a script didn't run to the end, worded for the user, plus the
/// effects it had already asked for before failing. Those partial
/// effects are applied/recorded like a successful script's (tests,
/// logs, variables, environment), so what the script did before the
/// error is never silently dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError {
    message: String,
    effects: Vec<Effect>,
}

impl ScriptError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            effects: Vec::new(),
        }
    }

    /// An error carrying the effects collected before it happened.
    pub fn with_effects(message: impl Into<String>, effects: Vec<Effect>) -> Self {
        Self {
            message: message.into(),
            effects,
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// The partial effects from before the failure.
    pub fn effects(&self) -> &[Effect] {
        &self.effects
    }

    /// Split into the message and the partial effects.
    pub fn into_parts(self) -> (String, Vec<Effect>) {
        (self.message, self.effects)
    }
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for ScriptError {}

/// Something that runs a script and reports what it asked for.
pub trait ScriptHost {
    fn run(&self, source: &str, input: ScriptInput) -> Result<Vec<Effect>, ScriptError>;

    /// Evaluates declarative assertions against the response in `input`.
    /// A host that can't run them answers none.
    fn assertions(&self, _assertions: &[Assertion], _input: ScriptInput) -> Vec<AssertionResult> {
        Vec::new()
    }
}

/// How one declarative assertion went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssertionResult {
    pub expression: String,
    pub operator: String,
    pub value: String,
    pub passed: bool,
    /// Why it failed, when there is a reason worth showing.
    pub error: Option<String>,
}

/// Which script ran: a phase's global script or the request's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptSource {
    GlobalPreRequest,
    PreRequest,
    GlobalTest,
    Test,
}

impl ScriptSource {
    /// "Global pre-request script", as its errors name it.
    pub fn label(self) -> &'static str {
        match self {
            Self::GlobalPreRequest => "Global pre-request script",
            Self::PreRequest => "Pre-request script",
            Self::GlobalTest => "Global test script",
            Self::Test => "Test script",
        }
    }
}

/// A line a script printed, and the script that printed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptLog {
    pub source: ScriptSource,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    /// Why it failed, when the script said.
    pub error: Option<String>,
}

/// What a phase's scripts did, together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptsOutcome {
    /// Headers set, in order, to add to the outgoing request.
    pub headers: Vec<(String, String)>,
    /// The body last set, to send instead of the request's.
    pub body: Option<String>,
    /// The URL last set by `set_url`, to send to instead.
    pub url: Option<String>,
    /// The method last set by `set_method`.
    pub method: Option<String>,
    /// Headers `delete_header` removed, in order.
    pub removed_headers: Vec<String>,
    /// Collection variables set or deleted (`None`), in order, for the
    /// caller to keep: the collection itself is the caller's to save.
    pub collection_var_changes: Vec<(String, Option<String>)>,
    /// Runtime variables set or deleted (`None`) by `set_var` /
    /// `delete_var`, in order. They ride the environment for
    /// `{{variable}}` resolution during the run, but they are not
    /// environment variables: a caller persisting the environment
    /// must leave these names out (restoring
    /// [`Self::runtime_vars_before`]), or a runtime value leaks into
    /// the saved environment file.
    pub runtime_var_changes: Vec<(String, Option<String>)>,
    /// What each runtime-touched name held in the environment before
    /// the first `setVar`/`deleteVar` of this phase (`None`: it held
    /// nothing), so persisting callers can put the environment back
    /// exactly as it was for those names.
    pub runtime_vars_before: Vec<(String, Option<String>)>,
    pub tests: Vec<TestResult>,
    /// The declarative assertions' results (test phase only).
    pub assertions: Vec<AssertionResult>,
    /// What the scripts printed, a failed script's earlier ones included.
    pub logs: Vec<ScriptLog>,
    /// Whether a script changed the environment, which then needs saving.
    pub env_changed: bool,
    /// What the scripts directed the runner to do next
    /// (`set_next_request` / `skip_request`); the last word wins.
    pub flow: FlowDirective,
    /// `"<script> error: <why>"` for the script that failed. The scripts
    /// after it didn't run; its own effects from before the error were
    /// still applied/recorded (see [`ScriptError::effects`]).
    pub error: Option<String>,
}

impl ScriptsOutcome {
    /// Puts the runtime-touched names in `env` back to what they
    /// held before this phase, for a copy of the environment that
    /// is about to be persisted: `set_var` values are runtime
    /// state, never saved environment variables. The live
    /// environment keeps them, so `{{variable}}` still resolves.
    pub fn restore_runtime_vars(&self, env: &mut AppEnvironment) {
        for (name, before) in &self.runtime_vars_before {
            match before {
                Some(value) => {
                    env.variables.insert(name.clone(), value.clone());
                }
                None => {
                    env.variables.remove(name);
                }
            }
        }
    }

    /// Sets the headers the scripts set on `request`, and makes the body
    /// they set the one it sends.
    fn apply_to(&self, request: &mut Request) {
        for name in &self.removed_headers {
            request
                .headers
                .retain(|row| !(row.enabled && row.key.eq_ignore_ascii_case(name)));
        }
        for (name, value) in &self.headers {
            set_header(&mut request.headers, name, value);
        }
        if let Some(url) = &self.url {
            request.url.clone_from(url);
        }
        if let Some(method) = &self.method
            && let Ok(method) = method.parse::<HttpMethod>()
        {
            request.method = method;
        }
        if let Some(body) = &self.body {
            request.body.text.clone_from(body);
            // The text is the whole body now: a GraphQL request's whole
            // document, and a body at all for one that had none or a form.
            request.body.kind = match request.body.kind {
                BodyKind::Raw(RawBodyType::Json) | BodyKind::GraphQl => {
                    BodyKind::Raw(RawBodyType::Json)
                }
                BodyKind::Raw(kind) => BodyKind::Raw(kind),
                BodyKind::None | BodyKind::FormData | BodyKind::UrlEncoded | BodyKind::Binary => {
                    BodyKind::Raw(RawBodyType::Text)
                }
            };
        }
    }
}

/// Gives the enabled header rows named `name`, in any case, the one
/// `value`: the first of them takes it, under `name`, and the others go. A
/// header the request doesn't send yet is added as a new row.
fn set_header(rows: &mut Vec<KeyValue>, name: &str, value: &str) {
    let named = |row: &KeyValue| row.enabled && row.key.eq_ignore_ascii_case(name);
    let Some(first) = rows.iter().position(named) else {
        rows.push(KeyValue {
            id: uuid::Uuid::new_v4().to_string(),
            key: name.to_owned(),
            value: value.to_owned(),
            enabled: true,
        });
        return;
    };
    let mut index = 0;
    rows.retain(|row| {
        index += 1;
        index - 1 == first || !named(row)
    });
    let row = &mut rows[first];
    name.clone_into(&mut row.key);
    value.clone_into(&mut row.value);
}

impl ScriptInput {
    /// What a pre-request script reads: the request about to be resolved,
    /// so `{{variables}}` are still unfilled, and the body it would send.
    pub fn pre_request(request: &Request, env: Option<&AppEnvironment>) -> Self {
        Self::pre_request_scoped(request, env, &VarScopes::default())
    }

    /// [`Self::pre_request`] with the variable scopes beside the
    /// environment.
    pub fn pre_request_scoped(
        request: &Request,
        env: Option<&AppEnvironment>,
        scopes: &VarScopes,
    ) -> Self {
        Self {
            env: env_pairs(env),
            scopes: scopes.clone(),
            headers: enabled_pairs(&request.headers),
            request_headers: enabled_pairs(&request.headers),
            cookies: cookie_pairs(request),
            body: request.resolve(None).body.sent_text(),
            url: request.url.clone(),
            method: request.method.as_str().to_owned(),
            name: request.name.clone(),
            response: None,
        }
    }

    /// Test scripts read the response's headers, but the request's body and
    /// URL as `env` fills them in: `body()` answers "what did I send".
    pub fn test(request: &Request, env: Option<&AppEnvironment>, response: &HttpResponse) -> Self {
        Sent::of(request, env).input(request, env, response, &VarScopes::default())
    }
}

/// The URL and body text a request went out with.
struct Sent {
    url: String,
    body: String,
}

impl Sent {
    fn of(request: &Request, env: Option<&AppEnvironment>) -> Self {
        let resolved = request.resolve(env);
        Self {
            url: resolved.full_url(),
            body: resolved.body.sent_text(),
        }
    }

    fn input(
        &self,
        request: &Request,
        env: Option<&AppEnvironment>,
        response: &HttpResponse,
        scopes: &VarScopes,
    ) -> ScriptInput {
        ScriptInput {
            env: env_pairs(env),
            scopes: scopes.clone(),
            headers: response
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            request_headers: enabled_pairs(&request.headers),
            cookies: cookie_pairs(request),
            body: self.body.clone(),
            url: self.url.clone(),
            method: request.method.as_str().to_owned(),
            name: request.name.clone(),
            response: Some(ScriptResponse {
                status: response.status,
                status_text: response.status_text.clone(),
                body: response.body.clone(),
                response_time_ms: response.duration_ms,
            }),
        }
    }
}

/// Runs the global pre-request script, then `request`'s own, and unless one
/// failed applies the headers and body they set to `request`, which is then
/// ready to resolve and send.
pub fn prepare(
    host: &impl ScriptHost,
    global: &str,
    request: &mut Request,
    env: Option<&mut AppEnvironment>,
) -> ScriptsOutcome {
    prepare_scoped(host, global, request, env, &VarScopes::default())
}

/// [`prepare`] with the variable scopes beside the environment, which the
/// scripts read through `get_collection_var` and friends.
pub fn prepare_scoped(
    host: &impl ScriptHost,
    global: &str,
    request: &mut Request,
    env: Option<&mut AppEnvironment>,
    scopes: &VarScopes,
) -> ScriptsOutcome {
    let outcome = run_pre_request(host, global, request, env, scopes);
    if outcome.error.is_none() {
        outcome.apply_to(request);
    }
    outcome
}

/// The pre-request scripts in order; the second sees the headers and body
/// the first set.
fn run_pre_request(
    host: &impl ScriptHost,
    global: &str,
    request: &Request,
    env: Option<&mut AppEnvironment>,
    scopes: &VarScopes,
) -> ScriptsOutcome {
    let scripts = [
        (ScriptSource::GlobalPreRequest, global),
        (
            ScriptSource::PreRequest,
            request.scripts.pre_request.as_str(),
        ),
    ];
    run_scripts(host, &scripts, env, |done, env| {
        let scopes = scopes_after(scopes, done);
        if done.headers.is_empty()
            && done.body.is_none()
            && done.url.is_none()
            && done.method.is_none()
            && done.removed_headers.is_empty()
        {
            return ScriptInput::pre_request_scoped(request, env, &scopes);
        }
        let mut so_far = request.clone();
        done.apply_to(&mut so_far);
        ScriptInput::pre_request_scoped(&so_far, env, &scopes)
    })
}

/// Runs the global test script, then `request`'s own, against `response`,
/// then the request's declarative assertions. `request` is the one that
/// was sent, as [`prepare`] left it. (Bruno runs assertions before its
/// tests script but after its post-response script; Nyawit API keeps those
/// two scripts as one, so assertions run after it and read whatever it
/// set.)
pub fn run_tests(
    host: &impl ScriptHost,
    global: &str,
    request: &Request,
    response: &HttpResponse,
    env: Option<&mut AppEnvironment>,
) -> ScriptsOutcome {
    run_tests_scoped(host, global, request, response, env, &VarScopes::default())
}

/// [`run_tests`] with the variable scopes beside the environment.
pub fn run_tests_scoped(
    host: &impl ScriptHost,
    global: &str,
    request: &Request,
    response: &HttpResponse,
    env: Option<&mut AppEnvironment>,
    scopes: &VarScopes,
) -> ScriptsOutcome {
    let scripts = [
        (ScriptSource::GlobalTest, global),
        (ScriptSource::Test, request.scripts.test.as_str()),
    ];
    // As sent, before a test script changes a variable it was sent with.
    let sent = Sent::of(request, env.as_deref());
    let mut env = env;
    let mut outcome = run_scripts(host, &scripts, env.as_deref_mut(), |done, env| {
        sent.input(request, env, response, &scopes_after(scopes, done))
    });
    if outcome.error.is_none() && request.assertions.iter().any(|a| a.enabled) {
        // Assertions see the environment as the test scripts left it, so
        // `get_env` and `{{var}}` in a value read the same pairs.
        let input = sent.input(
            request,
            env.as_deref(),
            response,
            &scopes_after(scopes, &outcome),
        );
        outcome.assertions = host.assertions(&request.assertions, input);
    }
    outcome
}

/// `scopes` with the collection-variable changes `done` made applied, so
/// the next script (and the assertions) read them.
fn scopes_after(scopes: &VarScopes, done: &ScriptsOutcome) -> VarScopes {
    if done.collection_var_changes.is_empty() {
        return scopes.clone();
    }
    let mut out = scopes.clone();
    for (name, value) in &done.collection_var_changes {
        out.collection.retain(|(key, _)| key != name);
        if let Some(value) = value {
            out.collection.push((name.clone(), value.clone()));
        }
    }
    out
}

/// Runs the non-blank `scripts` in order until one fails, each with the
/// input `input` builds from what ran before it and the environment as it
/// left it.
fn run_scripts(
    host: &impl ScriptHost,
    scripts: &[(ScriptSource, &str)],
    mut env: Option<&mut AppEnvironment>,
    mut input: impl FnMut(&ScriptsOutcome, Option<&AppEnvironment>) -> ScriptInput,
) -> ScriptsOutcome {
    let mut outcome = ScriptsOutcome::default();
    for &(script, source) in scripts.iter().filter(|(_, s)| !s.trim().is_empty()) {
        // Partial effects before an error are still applied/recorded: test,
        // log, and set_var that already happened are not silently dropped.
        let (effects, failure) = match host.run(source, input(&outcome, env.as_deref())) {
            Ok(effects) => (effects, None),
            Err(e) => {
                let (message, effects) = e.into_parts();
                (effects, Some(message))
            }
        };
        for effect in effects {
            match effect {
                Effect::SetEnv { name, value } => {
                    if let Some(env) = env.as_deref_mut() {
                        env.variables.insert(name, value);
                        outcome.env_changed = true;
                    }
                }
                Effect::DeleteEnv { name } => {
                    if let Some(env) = env.as_deref_mut()
                        && env.variables.remove(&name).is_some()
                    {
                        outcome.env_changed = true;
                    }
                }
                Effect::SetVar { name, value } => {
                    if let Some(env) = env.as_deref_mut() {
                        if !outcome
                            .runtime_vars_before
                            .iter()
                            .any(|(seen, _)| seen == &name)
                        {
                            outcome
                                .runtime_vars_before
                                .push((name.clone(), env.variables.get(&name).cloned()));
                        }
                        match &value {
                            Some(value) => {
                                env.variables.insert(name.clone(), value.clone());
                            }
                            None => {
                                env.variables.remove(&name);
                            }
                        }
                    }
                    outcome.runtime_var_changes.push((name, value));
                }
                Effect::SetCollectionVar { name, value } => {
                    outcome.collection_var_changes.push((name, value));
                }
                Effect::SetHeader { name, value } => outcome.headers.push((name, value)),
                Effect::DeleteHeader { name } => outcome.removed_headers.push(name),
                Effect::SetBody(body) => outcome.body = Some(body),
                Effect::SetUrl(url) => outcome.url = Some(url),
                Effect::SetMethod(method) => outcome.method = Some(method),
                Effect::Test {
                    name,
                    passed,
                    error,
                } => outcome.tests.push(TestResult {
                    name,
                    passed,
                    error,
                }),
                Effect::Log(text) => outcome.logs.push(ScriptLog {
                    source: script,
                    text,
                }),
                Effect::SetNextRequest(name) => {
                    outcome.flow.next = Some(match name {
                        Some(name) => NextRequest::Named(name),
                        None => NextRequest::End,
                    });
                }
                Effect::SkipRequest => outcome.flow.skip = true,
            }
        }
        if let Some(message) = failure {
            outcome.error = Some(format!("{} error: {message}", script.label()));
            break;
        }
    }
    outcome
}

fn env_pairs(env: Option<&AppEnvironment>) -> Vec<(String, String)> {
    env.map_or_else(Vec::new, |e| {
        e.variables
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    })
}

fn enabled_pairs(rows: &[KeyValue]) -> Vec<(String, String)> {
    rows.iter()
        .filter(|kv| kv.enabled && !kv.key.is_empty())
        .map(|kv| (kv.key.clone(), kv.value.clone()))
        .collect()
}

/// The structured cookies, then the ones in the raw `Cookie` string under
/// Auth: a browser's `Cookie:` header is naturally pasted there, and
/// `cookie()` should find its names too.
fn cookie_pairs(request: &Request) -> Vec<(String, String)> {
    let mut pairs = enabled_pairs(&request.script_cookies);
    pairs.extend(request.auth.cookie.cookies.split(';').filter_map(|part| {
        let (name, value) = part.split_once('=')?;
        let name = name.trim();
        (!name.is_empty()).then(|| (name.to_owned(), value.trim().to_owned()))
    }));
    pairs
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::domain::collection::SavedRequest;

    /// Answers each script by name with canned effects, and records the
    /// input each one was given. A script named `fail` fails.
    #[derive(Default)]
    pub(crate) struct FakeHost {
        pub(crate) effects: Vec<(&'static str, Vec<Effect>)>,
        pub(crate) inputs: RefCell<Vec<(String, ScriptInput)>>,
        pub(crate) assertion_inputs: RefCell<Vec<ScriptInput>>,
    }

    impl ScriptHost for FakeHost {
        fn run(&self, source: &str, input: ScriptInput) -> Result<Vec<Effect>, ScriptError> {
            self.inputs.borrow_mut().push((source.to_owned(), input));
            if source == "fail" {
                return Err(ScriptError::new("line 1: boom"));
            }
            if source == "fail-partial" {
                let effects = self
                    .effects
                    .iter()
                    .find(|(name, _)| *name == source)
                    .map_or_else(Vec::new, |(_, effects)| effects.clone());
                return Err(ScriptError::with_effects("line 2: boom", effects));
            }
            Ok(self
                .effects
                .iter()
                .find(|(name, _)| *name == source)
                .map_or_else(Vec::new, |(_, effects)| effects.clone()))
        }

        fn assertions(&self, assertions: &[Assertion], input: ScriptInput) -> Vec<AssertionResult> {
            self.assertion_inputs.borrow_mut().push(input);
            assertions
                .iter()
                .filter(|a| a.enabled)
                .map(|a| AssertionResult {
                    expression: a.expression.clone(),
                    operator: a.operator.clone(),
                    value: a.value.clone(),
                    passed: true,
                    error: None,
                })
                .collect()
        }
    }

    pub(crate) fn set_env(name: &str, value: &str) -> Effect {
        Effect::SetEnv {
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    pub(crate) fn set_header(name: &str, value: &str) -> Effect {
        Effect::SetHeader {
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    pub(crate) fn env() -> AppEnvironment {
        AppEnvironment {
            id: "e".into(),
            name: "e".into(),
            variables: [("token".to_owned(), "old".to_owned())].into(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        }
    }

    fn request(pre_request: &str, test: &str) -> Request {
        let mut request: Request = SavedRequest::new_in("c".into(), "r".into()).into();
        request.scripts.pre_request = pre_request.to_owned();
        request.scripts.test = test.to_owned();
        request.body.kind = BodyKind::Raw(RawBodyType::Text);
        request.body.text = "typed".to_owned();
        request
    }

    fn row(key: &str, value: &str, enabled: bool) -> KeyValue {
        KeyValue {
            id: key.into(),
            key: key.into(),
            value: value.into(),
            enabled,
        }
    }

    fn rows(rows: &[KeyValue]) -> Vec<(&str, &str, bool)> {
        rows.iter()
            .map(|r| (r.key.as_str(), r.value.as_str(), r.enabled))
            .collect()
    }

    fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    /// `set_header` sets the header: every enabled row of that name, in any
    /// case, becomes the one value, where the first of them was.
    #[test]
    fn set_header_replaces_the_rows_of_that_name_in_place() {
        let host = FakeHost {
            effects: vec![
                ("global", vec![set_header("x-token", "new")]),
                ("own", vec![set_header("X-Added", "1")]),
            ],
            ..FakeHost::default()
        };
        let mut sent = request("own", "");
        sent.headers = vec![
            row("Accept", "*/*", true),
            row("X-Token", "old", true),
            row("X-TOKEN", "older", true),
            row("X-Token", "off", false),
        ];

        assert_eq!(prepare(&host, "global", &mut sent, None).error, None);

        assert_eq!(
            host.inputs.borrow()[1].1.headers,
            pairs(&[("Accept", "*/*"), ("x-token", "new")]),
            "the next script reads the value set"
        );
        assert_eq!(
            rows(&sent.headers),
            [
                ("Accept", "*/*", true),
                ("x-token", "new", true),
                ("X-Token", "off", false),
                ("X-Added", "1", true)
            ]
        );
    }

    /// The body a script sets is the one sent, whatever the request had;
    /// `body()` reads the body that goes out.
    #[test]
    fn set_body_sends_that_body_and_body_reads_what_is_sent() {
        use crate::domain::model::Body;
        let host = FakeHost {
            effects: vec![("global", vec![Effect::SetBody("{\"a\": 1}".into())])],
            ..FakeHost::default()
        };
        for kind in [
            BodyKind::None,
            BodyKind::FormData,
            BodyKind::Raw(RawBodyType::Text),
        ] {
            let mut sent = request("own", "");
            sent.body.kind = kind;
            prepare(&host, "global", &mut sent, None);
            assert_eq!(
                sent.body.effective(),
                Body::Raw {
                    kind: RawBodyType::Text,
                    text: "{\"a\": 1}"
                },
                "{kind:?}"
            );
        }
        let mut graphql = request("own", "");
        graphql.body.kind = BodyKind::GraphQl;
        graphql.body.text = "{ me }".into();
        assert_eq!(
            ScriptInput::pre_request(&graphql, None).body,
            r#"{"query":"{ me }"}"#
        );
        prepare(&host, "global", &mut graphql, None);
        assert_eq!(
            graphql.body.effective(),
            Body::Raw {
                kind: RawBodyType::Json,
                text: "{\"a\": 1}"
            },
            "the whole document"
        );

        let mut none = request("", "");
        none.body.kind = BodyKind::None;
        assert_eq!(
            ScriptInput::pre_request(&none, None).body,
            "",
            "nothing is sent"
        );
    }

    /// In a test script, `body()` and `url()` are what went out, with the
    /// `{{variables}}` filled in as they were sent.
    #[test]
    fn test_scripts_read_the_sent_body_and_url_with_variables_filled_in() {
        let host = FakeHost {
            effects: vec![("global", vec![set_env("token", "changed")])],
            ..FakeHost::default()
        };
        let mut sent = request("", "own");
        sent.url = "{{host}}/items?t={{token}}".into();
        sent.params = vec![row("t", "{{token}}", true)];
        sent.body.kind = BodyKind::Raw(RawBodyType::Json);
        sent.body.text = "{\"token\": \"{{token}}\"}".into();
        let mut env = env();
        env.variables
            .insert("host".into(), "api.example.com".into());

        run_tests(
            &host,
            "global",
            &sent,
            &HttpResponse::default(),
            Some(&mut env),
        );

        let inputs = host.inputs.borrow();
        let own = &inputs[1].1;
        assert_eq!(own.url, "https://api.example.com/items?t=old");
        assert_eq!(
            own.body, "{\"token\": \"old\"}",
            "as sent, before the global test script's change"
        );
    }

    #[test]
    fn the_request_script_sees_what_the_global_one_set() {
        let host = FakeHost {
            effects: vec![(
                "global",
                vec![
                    set_env("token", "new"),
                    set_header("X-A", "1"),
                    Effect::SetBody("from global".into()),
                    Effect::Log("hi".into()),
                ],
            )],
            ..FakeHost::default()
        };
        let mut env = env();

        let outcome = run_pre_request(
            &host,
            "global",
            &request("own", ""),
            Some(&mut env),
            &VarScopes::default(),
        );

        let inputs = host.inputs.borrow();
        let (_, own) = &inputs[1];
        assert_eq!(own.env, [("token".to_owned(), "new".to_owned())]);
        assert_eq!(own.headers, [("X-A".to_owned(), "1".to_owned())]);
        assert_eq!(own.body, "from global");
        assert_eq!(
            inputs[0].1.body, "typed",
            "the global script saw the typed body"
        );
        assert!(outcome.env_changed && outcome.error.is_none());
        assert_eq!(
            outcome.logs,
            [ScriptLog {
                source: ScriptSource::GlobalPreRequest,
                text: "hi".into()
            }]
        );
        assert_eq!(env.variables["token"], "new");
    }

    #[test]
    fn a_failing_script_stops_the_phase_and_names_itself() {
        let host = FakeHost {
            effects: vec![("global", vec![set_env("token", "new")])],
            ..FakeHost::default()
        };
        let mut env = env();

        let outcome = run_pre_request(
            &host,
            "global",
            &request("fail", ""),
            Some(&mut env),
            &VarScopes::default(),
        );
        assert_eq!(
            outcome.error.as_deref(),
            Some("Pre-request script error: line 1: boom")
        );
        assert!(outcome.env_changed, "the global script's change stands");

        let outcome = run_tests(
            &host,
            "fail",
            &request("", "never"),
            &HttpResponse::default(),
            None,
        );
        assert_eq!(
            outcome.error.as_deref(),
            Some("Global test script error: line 1: boom")
        );
        assert_eq!(
            host.inputs.borrow().len(),
            3,
            "the request's test script didn't run"
        );
    }

    #[test]
    fn a_failing_script_keeps_what_the_scripts_before_it_printed() {
        let host = FakeHost {
            effects: vec![("global", vec![Effect::Log("from global".into())])],
            ..FakeHost::default()
        };
        let outcome = run_tests(
            &host,
            "global",
            &request("", "fail"),
            &HttpResponse::default(),
            None,
        );
        assert_eq!(
            outcome.error.as_deref(),
            Some("Test script error: line 1: boom")
        );
        assert_eq!(
            outcome.logs,
            [ScriptLog {
                source: ScriptSource::GlobalTest,
                text: "from global".into()
            }]
        );
    }

    #[test]
    fn blank_scripts_do_not_run_and_no_environment_takes_no_changes() {
        let host = FakeHost {
            effects: vec![("own", vec![set_env("token", "new")])],
            ..FakeHost::default()
        };
        let outcome = run_pre_request(
            &host,
            "  \n",
            &request("own", ""),
            None,
            &VarScopes::default(),
        );
        assert_eq!(host.inputs.borrow().len(), 1);
        assert!(!outcome.env_changed);
    }

    #[test]
    fn test_scripts_read_the_response_and_the_request_body() {
        let host = FakeHost {
            effects: vec![(
                "own",
                vec![Effect::Test {
                    name: "ok".into(),
                    passed: true,
                    error: None,
                }],
            )],
            ..FakeHost::default()
        };
        let mut response = HttpResponse {
            status: 201,
            body: "made".into(),
            ..HttpResponse::default()
        };
        response.headers.insert("x-id".into(), "7".into());

        let outcome = run_tests(&host, "", &request("", "own"), &response, None);

        let input = &host.inputs.borrow()[0].1;
        assert_eq!(input.headers, [("x-id".to_owned(), "7".to_owned())]);
        assert_eq!(input.body, "typed");
        assert_eq!(
            input.response,
            Some(ScriptResponse {
                status: 201,
                status_text: String::new(),
                body: "made".into(),
                response_time_ms: 0,
            })
        );
        assert_eq!(
            outcome.tests,
            [TestResult {
                name: "ok".into(),
                passed: true,
                error: None,
            }]
        );
    }

    #[test]
    fn cookies_come_from_the_list_and_the_raw_cookie_string() {
        let mut request = request("", "");
        request.script_cookies = vec![KeyValue {
            id: "1".into(),
            key: "session".into(),
            value: "abc".into(),
            enabled: true,
        }];
        request.auth.cookie.cookies = "a=1; =skip; b = 2 ;junk".into();
        assert_eq!(
            ScriptInput::pre_request(&request, None).cookies,
            [
                ("session".to_owned(), "abc".to_owned()),
                ("a".to_owned(), "1".to_owned()),
                ("b".to_owned(), "2".to_owned())
            ]
        );
    }

    #[test]
    fn a_failed_phase_leaves_the_request_as_it_was() {
        let host = FakeHost {
            effects: vec![("global", vec![set_header("X-A", "1")])],
            ..FakeHost::default()
        };
        let mut sent = request("own", "");
        assert!(prepare(&host, "global", &mut sent, None).error.is_none());
        assert_eq!(sent.headers.len(), 1);

        let mut failed = request("fail", "");
        assert!(prepare(&host, "global", &mut failed, None).error.is_some());
        assert!(failed.headers.is_empty());
    }

    #[test]
    fn script_changes_apply_to_the_outgoing_request() {
        let outcome = ScriptsOutcome {
            headers: vec![("X-A".into(), "1".into())],
            body: Some("swapped".into()),
            ..ScriptsOutcome::default()
        };
        let mut request = request("", "");
        outcome.apply_to(&mut request);
        assert_eq!(request.body.text, "swapped");
        assert_eq!(
            (request.headers[0].key.as_str(), request.headers[0].enabled),
            ("X-A", true)
        );
    }

    #[test]
    fn runtime_vars_are_recorded_and_restorable_not_environment_changes() {
        let host = FakeHost {
            effects: vec![(
                "own",
                vec![
                    Effect::SetVar {
                        name: "token".into(),
                        value: Some("runtime".into()),
                    },
                    Effect::SetVar {
                        name: "fresh".into(),
                        value: Some("1".into()),
                    },
                    Effect::SetVar {
                        name: "fresh".into(),
                        value: None,
                    },
                ],
            )],
            ..FakeHost::default()
        };
        let mut env = env();
        let outcome = run_pre_request(
            &host,
            "",
            &request("own", ""),
            Some(&mut env),
            &VarScopes::default(),
        );
        // Resolution sees the runtime value, but it is not an
        // environment change to save.
        assert_eq!(env.variables["token"], "runtime");
        assert!(!env.variables.contains_key("fresh"));
        assert!(!outcome.env_changed);
        assert_eq!(outcome.runtime_var_changes.len(), 3);
        // A copy about to persist goes back to the pre-script state.
        let mut saved = env.clone();
        outcome.restore_runtime_vars(&mut saved);
        assert_eq!(saved.variables["token"], "old");
        assert!(!saved.variables.contains_key("fresh"));
    }

    /// Effects asked for before a script fails stay recorded: the test
    /// result, the log line, and the runtime variable survive the error.
    #[test]
    fn partial_effects_before_an_error_are_kept() {
        let host = FakeHost {
            effects: vec![(
                "fail-partial",
                vec![
                    Effect::Test {
                        name: "before".into(),
                        passed: true,
                        error: None,
                    },
                    Effect::Log("hello".into()),
                    Effect::SetVar {
                        name: "saved".into(),
                        value: Some("7".into()),
                    },
                    set_env("token", "fresh"),
                ],
            )],
            ..FakeHost::default()
        };
        let sent = request("", "fail-partial");
        let mut environment = env();
        let outcome = run_tests(
            &host,
            "",
            &sent,
            &HttpResponse::default(),
            Some(&mut environment),
        );
        assert!(outcome.error.is_some());
        assert_eq!(outcome.tests.len(), 1);
        assert_eq!(outcome.tests[0].name, "before");
        assert_eq!(outcome.logs.len(), 1);
        assert_eq!(
            outcome.runtime_var_changes,
            [("saved".to_owned(), Some("7".to_owned()))]
        );
        assert_eq!(environment.variables["token"], "fresh");
        assert_eq!(environment.variables["saved"], "7");
    }

    /// Assertions read the environment as the test scripts left it, not an
    /// empty one: `{{token}}` and `get_env` see the fresh value.
    #[test]
    fn assertions_see_the_environment_after_the_test_script() {
        let host = FakeHost {
            effects: vec![("own-test", vec![set_env("token", "fresh")])],
            ..FakeHost::default()
        };
        let mut sent = request("", "own-test");
        sent.assertions = vec![Assertion::new(
            "res.status".into(),
            "eq".into(),
            "{{token}}".into(),
        )];
        let mut environment = env();
        let outcome = run_tests(
            &host,
            "",
            &sent,
            &HttpResponse::default(),
            Some(&mut environment),
        );
        assert_eq!(outcome.assertions.len(), 1);
        assert_eq!(
            host.assertion_inputs.borrow()[0].env,
            pairs(&[("token", "fresh")])
        );
    }
}
