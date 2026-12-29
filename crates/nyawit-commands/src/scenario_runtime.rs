//! The shared scenario runtime every surface runs through: GUI, CLI
//! and MCP build a [`CollectionScenarioExecutor`] over one collection
//! and call [`run_collection_scenario`], so a scenario behaves the same
//! everywhere. The step engine itself lives in `nyawit-core::scenario`;
//! this module is the transport/script adapter plus file loading.
//!
//! Isolation is per virtual user: each user gets its own HTTP client
//! (its own cookie jar), its own nyawit-engine scripting engine and its
//! own environment copy. Scenario variables — the account a register
//! step created, the token its login issued — overlay the environment
//! for that user only, so 100 users registering and logging in cannot
//! see or overwrite each other's session.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nyawit_core::contract::OpenApiContract;
use nyawit_core::domain::collection::{Assertion, CollectionDefaults, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::ImportedCollection;
use nyawit_core::domain::model::{Request, Scripts};
use nyawit_core::run::{HostGuard, Runner, SendOptions};
use nyawit_core::scenario::{
    HistoryEntry, LastResponse, ProgressCallback, RequestOutcome, RunControl, RunOverrides,
    Scenario, ScenarioReport, StepExecutor, resolve_reference, run_scenario, scenario_cycle,
};
use nyawit_core::script::{
    AssertionResult, Effect, ScriptError, ScriptHost, ScriptInput, ScriptResponse, VarScopes,
};
use nyawit_http::{ReqwestTransport, TlsOptions, try_build_client};
use nyawit_script::Engine;

/// How a surface wants scenarios sent.
#[derive(Clone, Default)]
pub struct ScenarioRuntimeConfig {
    /// The resolved environment (collection variables already merged
    /// under it by the caller, as the runner does).
    pub env: Option<AppEnvironment>,
    /// Global pre-request/test scripts.
    pub global: Scripts,
    pub timeout: Duration,
    pub insecure: bool,
    /// MCP's allowed-host guard; `None` for the human's own runs.
    pub host_guard: Option<HostGuard>,
    pub scripts_enabled: bool,
    /// Optional OpenAPI contract checked on every exchange.
    pub contract: Option<OpenApiContract>,
}

impl ScenarioRuntimeConfig {
    pub fn new(env: Option<AppEnvironment>) -> Self {
        Self {
            env,
            global: Scripts::default(),
            timeout: Duration::from_secs(30),
            insecure: false,
            host_guard: None,
            scripts_enabled: true,
            contract: None,
        }
    }
}

struct Scripting {
    enabled: bool,
    engine: Engine,
}

impl ScriptHost for Scripting {
    fn run(&self, source: &str, input: ScriptInput) -> Result<Vec<Effect>, ScriptError> {
        if self.enabled {
            self.engine.run(source, input)
        } else {
            Ok(Vec::new())
        }
    }

    fn assertions(&self, assertions: &[Assertion], input: ScriptInput) -> Vec<AssertionResult> {
        if self.enabled {
            self.engine.assertions(assertions, input)
        } else {
            Vec::new()
        }
    }
}

/// One virtual user's isolated sending state.
struct UserRuntime {
    scripting: Scripting,
    runner: Runner<ReqwestTransport>,
    runtime: tokio::runtime::Runtime,
}

/// Sends a collection's requests for scenario steps, one isolated
/// runtime per virtual user.
pub struct CollectionScenarioExecutor {
    /// (path, request, defaults) for every request of the collection.
    requests: Vec<(String, SavedRequest, CollectionDefaults)>,
    paths: Vec<String>,
    /// File-path alias -> display path (`booking/create` ->
    /// `booking/Create Booking`), so hand-written steps naming the
    /// file on disk resolve like picker-inserted display paths.
    aliases: Vec<(String, String)>,
    collection_vars: Vec<(String, String)>,
    config: ScenarioRuntimeConfig,
    users: Mutex<HashMap<u32, Arc<Mutex<UserRuntime>>>>,
}

impl CollectionScenarioExecutor {
    pub fn new(imported: &ImportedCollection, config: ScenarioRuntimeConfig) -> Self {
        let defaults_by_id: HashMap<String, CollectionDefaults> = imported
            .requests_with_defaults()
            .into_iter()
            .map(|(request, defaults)| (request.id.clone(), defaults))
            .collect();
        let requests: Vec<(String, SavedRequest, CollectionDefaults)> =
            crate::ops::all_paths(imported)
                .into_iter()
                .map(|(path, saved)| {
                    let defaults = defaults_by_id.get(&saved.id).cloned().unwrap_or_default();
                    (path, saved.clone(), defaults)
                })
                .collect();
        let paths = requests.iter().map(|(path, _, _)| path.clone()).collect();
        let collection_vars = imported
            .collection
            .variables
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        Self {
            requests,
            paths,
            aliases: Vec::new(),
            collection_vars,
            config,
            users: Mutex::new(HashMap::new()),
        }
    }

    /// Adds file-path aliases scanned from the collection folder.
    pub fn with_aliases(mut self, aliases: Vec<(String, String)>) -> Self {
        self.aliases = aliases;
        self
    }

    /// The collection's request paths plus file-path aliases, for
    /// validation and the editor.
    pub fn request_paths(&self) -> Vec<String> {
        let mut paths = self.paths.clone();
        for (alias, _) in &self.aliases {
            // An alias that normalizes to a display path (`auth/register`
            // vs `auth/Register`) would read as ambiguous; the display
            // path already resolves it.
            if !paths.iter().any(|path| {
                nyawit_core::scenario::normalize_reference(path)
                    == nyawit_core::scenario::normalize_reference(alias)
            }) {
                paths.push(alias.clone());
            }
        }
        paths
    }

    fn user_runtime(&self, vu: u32) -> Result<Arc<Mutex<UserRuntime>>, String> {
        let mut users = self.users.lock().expect("scenario users lock");
        if let Some(runtime) = users.get(&vu) {
            return Ok(runtime.clone());
        }
        // A fresh client per user: its cookie jar is that user's
        // session and nobody else's.
        let client = try_build_client(&TlsOptions {
            accept_invalid_certs: self.config.insecure,
            ..TlsOptions::default()
        })?;
        let engine = match &self.config.host_guard {
            Some(guard) => Engine::with_send_guard(guard.clone()),
            None => Engine::new(),
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("cannot start the async runtime: {e}"))?;
        let user = Arc::new(Mutex::new(UserRuntime {
            scripting: Scripting {
                enabled: self.config.scripts_enabled,
                engine,
            },
            runner: Runner::new(
                ReqwestTransport::new(client),
                SendOptions {
                    host_guard: self.config.host_guard.clone(),
                    timeout: self.config.timeout,
                    ..SendOptions::default()
                },
            ),
            runtime,
        }));
        users.insert(vu, user.clone());
        Ok(user)
    }

    /// The environment one step resolves with: defaults and collection
    /// variables under the chosen environment, scenario variables on
    /// top. A fresh copy per step; nothing writes back to files.
    fn scoped_env(
        &self,
        defaults: &CollectionDefaults,
        vars: &BTreeMap<String, String>,
    ) -> AppEnvironment {
        let mut env = self.config.env.clone().unwrap_or(AppEnvironment {
            id: "scenario".to_owned(),
            name: "scenario".to_owned(),
            variables: HashMap::new(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        });
        for (name, value) in &defaults.variables {
            env.variables
                .entry(name.clone())
                .or_insert_with(|| value.clone());
        }
        for (name, value) in &defaults.secret_variables {
            if !value.is_empty() {
                env.variables
                    .entry(name.clone())
                    .or_insert_with(|| value.clone());
                env.var_meta.entry(name.clone()).or_default().secret = true;
            }
        }
        for (name, value) in &self.collection_vars {
            env.variables
                .entry(name.clone())
                .or_insert_with(|| value.clone());
        }
        for (name, value) in vars {
            env.variables.insert(name.clone(), value.clone());
        }
        env
    }
}

impl StepExecutor for CollectionScenarioExecutor {
    #[allow(clippy::too_many_lines)] // resolve, scope, send, map outcome
    fn execute(
        &self,
        vu: u32,
        request_reference: &str,
        vars: &BTreeMap<String, String>,
    ) -> RequestOutcome {
        let candidates = self.request_paths();
        let Some(resolved) = resolve_reference(request_reference, &candidates) else {
            return RequestOutcome {
                error: Some(format!(
                    "request '{request_reference}' is not in this collection"
                )),
                ..RequestOutcome::default()
            };
        };
        let path = self
            .aliases
            .iter()
            .find(|(alias, _)| alias == resolved)
            .map_or(resolved, |(_, display)| display);
        let Some((_, saved, defaults)) = self
            .requests
            .iter()
            .find(|(candidate, _, _)| candidate == path)
        else {
            return RequestOutcome {
                error: Some(format!(
                    "request '{request_reference}' is not in this collection"
                )),
                ..RequestOutcome::default()
            };
        };
        let user = match self.user_runtime(vu) {
            Ok(user) => user,
            Err(why) => {
                return RequestOutcome {
                    error: Some(why),
                    ..RequestOutcome::default()
                };
            }
        };
        let mut model = Request::from(saved.clone());
        defaults.apply_to_model(&mut model);
        let mut env = self.scoped_env(defaults, vars);
        let scopes = VarScopes {
            collection: self.collection_vars.clone(),
            folder: defaults
                .variables
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            ..VarScopes::default()
        };
        let mut user = user.lock().expect("scenario user lock");
        // Scenario variables are runtime variables too, so scripts read
        // the token this user's login extracted with get_var.
        for (name, value) in vars {
            user.scripting
                .engine
                .set_runtime_var(name, serde_json::Value::String(value.clone()));
        }
        let UserRuntime {
            scripting,
            runner,
            runtime,
        } = &mut *user;
        let run = runtime.block_on(runner.run_scoped(
            scripting,
            &self.config.global,
            model,
            Some(&mut env),
            &scopes,
        ));
        let contract_violations = match (&self.config.contract, run.skipped) {
            (Some(contract), false) => {
                let response = run.response.clone().unwrap_or_default();
                let headers: Vec<(String, String)> = response
                    .headers
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect();
                contract
                    .validate_request(
                        run.request.method.as_str(),
                        &run.url,
                        run.sent_content_type.as_deref(),
                        &run.sent_body,
                    )
                    .into_iter()
                    .chain(contract.validate_response(
                        run.request.method.as_str(),
                        &run.url,
                        response.status,
                        &headers,
                        &response.body,
                    ))
                    .map(|violation| violation.to_string())
                    .collect()
            }
            _ => Vec::new(),
        };
        let response = run.response.unwrap_or_default();
        RequestOutcome {
            method: run.request.method.as_str().to_owned(),
            url: run.url.clone(),
            status: response.status,
            body: response.body.clone(),
            headers: response
                .headers
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            duration: Duration::from_millis(response.duration_ms),
            error: response.error.or(run.pre_request.error).or(run.tests.error),
            tests: run
                .tests
                .tests
                .into_iter()
                .map(|test| (test.name, test.passed, test.error))
                .collect(),
            assertions: run
                .tests
                .assertions
                .into_iter()
                .map(|assertion| nyawit_core::scenario::AssertionOutcome {
                    expression: assertion.expression,
                    operator: assertion.operator,
                    value: assertion.value,
                    passed: assertion.passed,
                    error: assertion.error,
                })
                .collect(),
            contract_violations,
            skipped: run.skipped,
        }
    }

    fn run_script(
        &self,
        vu: u32,
        source: &str,
        vars: &BTreeMap<String, String>,
        last: Option<&LastResponse>,
    ) -> Result<Vec<(String, String)>, String> {
        let user = self.user_runtime(vu)?;
        let user = user.lock().expect("scenario user lock");
        if !user.scripting.enabled {
            return Err("scripts are disabled for this run".to_owned());
        }
        for (name, value) in vars {
            user.scripting
                .engine
                .set_runtime_var(name, serde_json::Value::String(value.clone()));
        }
        let input = ScriptInput {
            env: vars
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            scopes: VarScopes {
                collection: self.collection_vars.clone(),
                ..VarScopes::default()
            },
            response: last.map(|last| ScriptResponse {
                status: last.status,
                status_text: String::new(),
                body: last.body.clone(),
                response_time_ms: last.duration_ms,
            }),
            ..ScriptInput::default()
        };
        let effects = user
            .scripting
            .engine
            .run(source, input)
            .map_err(|error| error.message().to_owned())?;
        let mut set = Vec::new();
        for effect in effects {
            match effect {
                Effect::SetVar {
                    name,
                    value: Some(value),
                } => {
                    set.push((name, value));
                }
                Effect::SetEnv { name, value } => {
                    set.push((name, value));
                }
                Effect::Test {
                    name,
                    passed: false,
                    error,
                } => {
                    return Err(match error {
                        Some(error) => format!("test '{name}': {error}"),
                        None => format!("test '{name}' failed"),
                    });
                }
                _ => {}
            }
        }
        Ok(set)
    }
}

/// Loads a scenario and its sub-flows from a collection folder,
/// validates it against the collection, and runs it. Validation
/// errors return before anything is sent (the CLI's exit 2). The run
/// is recorded in the collection's local history.
#[allow(clippy::too_many_arguments)]
pub fn run_collection_scenario(
    root: &Path,
    imported: &ImportedCollection,
    reference: &str,
    overrides: &RunOverrides,
    config: ScenarioRuntimeConfig,
    control: &RunControl,
    progress: Option<ProgressCallback>,
    record_history: bool,
) -> Result<ScenarioReport, Vec<String>> {
    let (stem, scenario) =
        nyawit_store::scenario_files::read_scenario(root, reference).map_err(|e| vec![e])?;
    let (subflows, broken) = nyawit_store::scenario_files::read_all_scenarios(root);
    let executor = CollectionScenarioExecutor::new(imported, config)
        .with_aliases(nyawit_store::scenario_files::request_file_aliases(root));
    let stems: Vec<String> = subflows.keys().cloned().collect();
    let mut errors = scenario.validate(&executor.request_paths(), &stems);
    for why in broken {
        errors.push(why);
    }
    if let Some(cycle) = scenario_cycle(&subflows) {
        errors.push(format!("sub-flow cycle: {}", cycle.join(" -> ")));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let data_rows =
        nyawit_store::scenario_files::read_data_rows(root, &scenario).map_err(|e| vec![e])?;
    let report = run_scenario(
        &scenario, &subflows, overrides, data_rows, &executor, control, progress,
    )?;
    if record_history {
        let _ = nyawit_store::scenario_files::record_history(root, HistoryEntry::from(&report));
    }
    let _ = stem;
    Ok(report)
}

/// Validates a scenario in memory against a collection, for the editor.
pub fn validate_scenario(
    scenario: &Scenario,
    imported: &ImportedCollection,
    scenario_stems: &[String],
) -> Vec<String> {
    let paths: Vec<String> = crate::ops::all_paths(imported)
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    scenario.validate(&paths, scenario_stems)
}

/// Display paths plus file-path aliases for a collection folder:
/// what validation and the editor should resolve references against.
pub fn collection_scenario_paths(root: &Path, imported: &ImportedCollection) -> Vec<String> {
    let mut paths = collection_request_paths(imported);
    for (alias, _) in nyawit_store::scenario_files::request_file_aliases(root) {
        if !paths.iter().any(|path| {
            nyawit_core::scenario::normalize_reference(path)
                == nyawit_core::scenario::normalize_reference(&alias)
        }) {
            paths.push(alias);
        }
    }
    paths
}

/// The request paths a collection offers scenarios, in tree order.
pub fn collection_request_paths(imported: &ImportedCollection) -> Vec<String> {
    crate::ops::all_paths(imported)
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}
