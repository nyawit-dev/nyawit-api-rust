//! `nyawit-cli`: sends the requests of a Nyawit API collection from the
//! command line, for scripts and CI, and runs the git actions of a
//! workspace or collection folder.

// Same global allocator as the GUI binary (see the workspace
// Cargo.toml note): collection runs are allocation-heavy too.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod args;
mod extensions;
mod git;
mod mcp;
mod report;
mod scenario;
mod source;
mod tools;

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use nyawit_core::domain::collection::Assertion;
use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::model::Request;
use nyawit_core::run::{FlowCursor, Runner, SendOptions};
use nyawit_core::script::{
    AssertionResult, Effect, ScriptError, ScriptHost, ScriptInput, VarScopes,
};
use nyawit_http::{ReqwestTransport, TlsOptions, try_build_client};
use nyawit_script::Engine;

use nyawit_core::data_file::{self, DataKind, DataRow};

use crate::args::{Command, DocsOptions, ReportFormat, RunOptions, USAGE, help_for};
use crate::report::Outcome;

fn main() -> ExitCode {
    // A local crash record (version + location + masked message)
    // even under `panic = "abort"`; see `nyawit_store::panic_log`.
    nyawit_store::install_panic_hook(&nyawit_commands::state_dir());
    if log::set_logger(&StderrLog).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    match args::utf8(std::env::args_os().skip(1)).and_then(args::parse) {
        Ok(Command::Run(options)) => match run(&options) {
            Ok(0) => ExitCode::SUCCESS,
            Ok(_) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("nyawit-cli: {e}");
                ExitCode::from(2)
            }
        },
        Ok(Command::Request(options)) => match tools::request(&options) {
            Ok(0) => ExitCode::SUCCESS,
            Ok(_) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("nyawit-cli: {e}");
                ExitCode::from(2)
            }
        },
        Ok(Command::Transfer(options)) => match tools::transfer(&options) {
            Ok(0) => ExitCode::SUCCESS,
            Ok(_) => ExitCode::FAILURE,
            Err(e) => {
                eprintln!("nyawit-cli: {e}");
                ExitCode::from(2)
            }
        },
        Ok(Command::Docs(options)) => match docs(&options) {
            Ok(path) => {
                println!("Documentation generated: {}", path.display());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("nyawit-cli: {e}");
                ExitCode::from(2)
            }
        },
        Ok(Command::Git(options)) => match git::run(&options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("nyawit-cli: {e}");
                ExitCode::from(2)
            }
        },
        Ok(Command::Scenario(options)) => match scenario::run(&options) {
            Ok(0) => ExitCode::SUCCESS,
            Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
            Err(e) => {
                eprintln!("nyawit-cli: {e}");
                ExitCode::from(2)
            }
        },
        Ok(Command::Mcp(options)) => match mcp::run(&options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("nyawit-cli: {e}");
                ExitCode::from(2)
            }
        },
        Ok(Command::Help(topic)) => {
            println!("{}", help_for(topic));
            ExitCode::SUCCESS
        }
        Ok(Command::Version) => {
            println!("nyawit-cli {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("nyawit-cli: {e}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// The library crates' warnings, such as a saved request that couldn't be
/// read, on stderr.
struct StderrLog;

impl log::Log for StderrLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn && metadata.target().starts_with("nyawit")
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("nyawit-cli: {}", record.args());
        }
    }

    fn flush(&self) {}
}

/// The scripting engine, or nothing with `--no-scripts`. One engine for
/// the whole run, so `set_var` runtime variables carry between
/// requests, as Bruno's do.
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

/// Creates `path` and lets `write` fill it, naming the file on any error.
fn write_file(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> Result<(), String> {
    let mut file =
        File::create(path).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    write(&mut file).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// The iteration rows: a data file's rows when one is given (Bruno's
/// `--csv-file-path` / `--json-file-path`), else `--iteration-count` empty
/// rows. A data file that can't be read or parsed is an error before
/// anything is sent.
fn iteration_rows(options: &RunOptions) -> Result<Vec<DataRow>, String> {
    let (path, kind) = match (&options.csv_file, &options.json_file) {
        (Some(path), None) => (path, DataKind::Csv),
        (None, Some(path)) => (path, DataKind::Json),
        _ => return Ok(vec![DataRow::default(); options.iteration_count]),
    };
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read the data file {}: {e}", path.display()))?;
    data_file::parse(kind, &text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Writes every report file the options asked for.
fn write_reports(options: &RunOptions, outcomes: &[Outcome]) -> Result<(), String> {
    if let Some(path) = &options.reporter_json {
        write_file(path, |file| report::reporter_json(file, outcomes))?;
    }
    if let Some(path) = &options.html {
        write_file(path, |file| report::html(file, outcomes))?;
    }
    if let Some(path) = &options.junit {
        write_file(path, |file| report::junit(file, outcomes))?;
    }
    if let Some(path) = &options.output {
        match options.format {
            ReportFormat::Json => {
                write_file(path, |file| report::reporter_json(file, outcomes))?;
            }
            ReportFormat::Html => write_file(path, |file| report::html(file, outcomes))?,
            ReportFormat::Junit => write_file(path, |file| report::junit(file, outcomes))?,
        }
    }
    Ok(())
}

/// The requests to send, with their collection variables, after the
/// `--request`, `--tests-only` and tag filters. Tags match Bruno:
/// effective tags are the request's own plus its ancestor folders',
/// include is OR, exclude drops, case-sensitive. An empty result from
/// a tag filter is not an error — Bruno's CLI runs zero requests and
/// exits 0 — while an empty collection/`--request` miss still is.
#[allow(clippy::type_complexity)]
fn select_requests<'a>(
    collections: &'a [nyawit_core::domain::group::ImportedCollection],
    options: &RunOptions,
) -> Result<Vec<(&'a SavedRequest, Vec<(String, String)>)>, String> {
    let requests: Vec<(&SavedRequest, Vec<(String, String)>)> = collections
        .iter()
        .flat_map(|collection| {
            let variables: Vec<(String, String)> = collection
                .collection
                .variables
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            collection
                .requests_with_effective_tags()
                .into_iter()
                .filter(move |(_, effective)| {
                    nyawit_core::domain::tags::tags_match(
                        effective,
                        &options.tags,
                        &options.exclude_tags,
                    )
                })
                .map(move |(r, _)| (r, variables.clone()))
        })
        .filter(|(r, _)| {
            options
                .request
                .as_ref()
                .is_none_or(|wanted| r.id == *wanted || r.name == *wanted)
        })
        .filter(|(r, _)| {
            !options.tests_only
                || !r.test_script.trim().is_empty()
                || r.assertions.iter().any(|a| a.enabled)
        })
        .collect();
    if requests.is_empty()
        && options.request.is_none()
        && (!options.tags.is_empty() || !options.exclude_tags.is_empty())
        && collections.iter().any(|c| !c.all_requests().is_empty())
    {
        return Ok(requests);
    }
    if requests.is_empty() {
        return Err(match &options.request {
            Some(wanted) => format!("no request is called '{wanted}'"),
            None if options.tests_only => "no request has a test script or an assertion".to_owned(),
            None => "the collection has no requests".to_owned(),
        });
    }

    Ok(requests)
}

/// Sends the requests in order, once per iteration, reporting each as it
/// finishes, and returns how many failed. A data row's variables overlay
/// the environment for its iteration (over `--env` and `--var`, as in
/// Bruno) and seed the script runtime, so both `{{name}}` and
/// `get_var('name')` read them; names a later row doesn't carry are
/// dropped again. Everything scripts set otherwise carries across
/// requests and iterations, as Bruno's runtime variables do.
#[allow(clippy::too_many_lines)]
fn run(options: &RunOptions) -> Result<usize, String> {
    let contract = match &options.contract_file {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("cannot read the contract {}: {e}", path.display()))?;
            Some(
                nyawit_formats::import::load_openapi_contract(&text)
                    .map_err(|e| format!("{}: {e}", path.display()))?,
            )
        }
        None => None,
    };
    let rows = iteration_rows(options)?;
    let loaded = source::load(options)?;
    let source::Loaded {
        collections,
        global,
        env: loaded_env,
        ..
    } = loaded;
    let requests = select_requests(&collections, options)?;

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

    let output_error = |e: io::Error| format!("cannot write the results: {e}");
    let host = Scripting {
        enabled: options.scripts,
        engine: Engine::new(),
    };
    let mut env = loaded_env;
    let data_dir = options.data_dir.clone().unwrap_or_else(|| {
        dirs::data_dir()
            .unwrap_or_else(|| std::path::PathBuf::from("."))
            .join("nyawit")
    });
    let cli_exts = extensions::CliExtensions::load(
        &data_dir,
        options.extensions_dir.as_deref(),
        options.safe_mode,
    );
    let mut out = io::stdout().lock();
    let mut outcomes = Vec::with_capacity(requests.len() * rows.len());
    let mut collection_vars_by_id: std::collections::HashMap<String, Vec<(String, String)>> =
        std::collections::HashMap::new();
    let mut previous_row_names: Vec<String> = Vec::new();
    let mut sent_any = false;
    'iterations: for (iteration, row) in rows.iter().enumerate() {
        for name in &previous_row_names {
            if !row.vars.iter().any(|(key, _)| key == name) {
                env.variables.remove(name);
                host.engine.remove_runtime_var(name);
            }
        }
        for (name, value) in &row.vars {
            env.variables
                .insert(name.clone(), data_file::value_text(value));
            host.engine.set_runtime_var(name, value.clone());
        }
        previous_row_names = row.vars.iter().map(|(name, _)| name.clone()).collect();
        if rows.len() > 1 && !options.json {
            writeln!(out, "\nIteration: {}", iteration + 1).map_err(output_error)?;
        }
        if options.parallel > 1 {
            let (mut parallel_outcomes, bailed) =
                run_parallel(options, &requests, &global, &env, &row.vars, iteration)?;
            if !options.json {
                for outcome in &parallel_outcomes {
                    report::line(&mut out, outcome).map_err(output_error)?;
                }
                if bailed {
                    writeln!(out, "Bailed after the first failure.").map_err(output_error)?;
                }
            }
            outcomes.append(&mut parallel_outcomes);
            if bailed {
                break 'iterations;
            }
            continue 'iterations;
        }
        // Scripts steer the walk: setNextRequest jumps (backwards too),
        // setNextRequest(null) ends the iteration, skipRequest leaves a
        // request unsent. The cursor caps a loop that never ends.
        let mut cursor = FlowCursor::new(
            requests
                .iter()
                .map(|(saved, _)| saved.name.clone())
                .collect(),
        );
        let mut at = (!requests.is_empty()).then_some(0usize);
        while let Some(index) = at {
            let (saved, initial_vars) = &requests[index];
            if sent_any && !options.delay.is_zero() {
                std::thread::sleep(options.delay);
            }
            sent_any = true;
            let mut collection_vars = collection_vars_by_id
                .get(&saved.collection_id)
                .cloned()
                .unwrap_or_else(|| initial_vars.clone());
            let mut request = Request::from((*saved).clone());
            if let Err(error) = cli_exts.prepare_request(&mut request, &env) {
                let outcome = Outcome {
                    iteration,
                    name: saved.name.clone(),
                    method: request.method.as_str().to_owned(),
                    url: request.url.clone(),
                    status: 0,
                    duration_ms: 0,
                    attempts: 0,
                    size: 0,
                    tests: Vec::new(),
                    assertions: Vec::new(),
                    skipped: false,
                    passed: false,
                    error: Some(error),
                    contract_violations: Vec::new(),
                };
                if !options.json {
                    report::line(&mut out, &outcome).map_err(output_error)?;
                }
                outcomes.push(outcome);
                if options.bail {
                    break 'iterations;
                }
                at = cursor.advance(index, &Default::default()).unwrap_or(None);
                continue;
            }
            let scopes = VarScopes {
                collection: collection_vars.clone(),
                ..VarScopes::default()
            };
            let run = runtime.block_on(runner.run_scoped(
                &host,
                &global,
                request,
                Some(&mut env),
                &scopes,
            ));
            // Collection variables a script set carry to the next request.
            for (name, value) in run
                .pre_request
                .collection_var_changes
                .iter()
                .chain(run.tests.collection_var_changes.iter())
            {
                collection_vars.retain(|(key, _)| key != name);
                if let Some(value) = value {
                    collection_vars.push((name.clone(), value.clone()));
                }
            }
            collection_vars_by_id.insert(saved.collection_id.clone(), collection_vars);
            let flow = run.flow.clone();
            let mut outcome = Outcome::new(iteration, &saved.name, run, contract.as_ref());
            match cursor.advance(index, &flow) {
                Ok(next) => at = next,
                Err(why) => {
                    outcome.passed = false;
                    outcome.error = Some(match outcome.error.take() {
                        Some(error) => format!("{error}; {why}"),
                        None => why,
                    });
                    at = None;
                }
            }
            if !options.json {
                report::line(&mut out, &outcome).map_err(output_error)?;
            }
            let failed = !outcome.passed && !outcome.skipped;
            outcomes.push(outcome);
            if options.bail && failed {
                if !options.json {
                    writeln!(out, "Bailed after the first failure.").map_err(output_error)?;
                }
                break 'iterations;
            }
        }
    }
    if options.json {
        report::json(&mut out, &outcomes)
    } else {
        report::summary(&mut out, &outcomes)
    }
    .map_err(output_error)?;
    out.flush().map_err(output_error)?;
    write_reports(options, &outcomes)?;
    Ok(report::failures(&outcomes))
}

/// One iteration with `--parallel N`: up to N requests in flight,
/// claimed in collection order, reported in collection order. Each
/// worker has its own scripting engine and environment copy, so
/// variables scripts set do not carry between parallel requests
/// (sequential runs keep Bruno's carry-over). `--bail` stops claiming
/// new requests after the first failure; in-flight ones finish.
fn run_parallel(
    options: &RunOptions,
    requests: &[(&SavedRequest, Vec<(String, String)>)],
    global: &nyawit_core::domain::model::Scripts,
    env: &nyawit_core::domain::environment::AppEnvironment,
    row_vars: &[(String, serde_json::Value)],
    iteration: usize,
) -> Result<(Vec<Outcome>, bool), String> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let slots: Mutex<Vec<Option<Outcome>>> =
        Mutex::new((0..requests.len()).map(|_| None).collect());
    let failure: Mutex<Option<String>> = Mutex::new(None);
    let workers = options.parallel.min(requests.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let client = match try_build_client(&TlsOptions {
                    accept_invalid_certs: options.insecure,
                    ..TlsOptions::default()
                }) {
                    Ok(client) => client,
                    Err(e) => {
                        *failure.lock().expect("failure lock") = Some(e);
                        stop.store(true, Ordering::SeqCst);
                        return;
                    }
                };
                let runner = Runner::new(
                    ReqwestTransport::new(client),
                    SendOptions {
                        timeout: options.timeout,
                        ..SendOptions::default()
                    },
                );
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(e) => {
                        *failure.lock().expect("failure lock") =
                            Some(format!("cannot start the async runtime: {e}"));
                        stop.store(true, Ordering::SeqCst);
                        return;
                    }
                };
                let host = Scripting {
                    enabled: options.scripts,
                    engine: Engine::new(),
                };
                for (name, value) in row_vars {
                    host.engine.set_runtime_var(name, value.clone());
                }
                let mut env = env.clone();
                loop {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some((saved, initial_vars)) = requests.get(index) else {
                        return;
                    };
                    let request = Request::from((*saved).clone());
                    let scopes = VarScopes {
                        collection: initial_vars.clone(),
                        ..VarScopes::default()
                    };
                    let run = runtime.block_on(runner.run_scoped(
                        &host,
                        global,
                        request,
                        Some(&mut env),
                        &scopes,
                    ));
                    let outcome = Outcome::new(iteration, &saved.name, run, None);
                    if options.bail && !outcome.passed {
                        stop.store(true, Ordering::SeqCst);
                    }
                    slots.lock().expect("slots lock")[index] = Some(outcome);
                }
            });
        }
    });
    if let Some(error) = failure.into_inner().expect("failure lock") {
        return Err(error);
    }
    let outcomes: Vec<Outcome> = slots
        .into_inner()
        .expect("slots lock")
        .into_iter()
        .flatten()
        .collect();
    let bailed = options.bail && outcomes.iter().any(|outcome| !outcome.passed);
    Ok((outcomes, bailed))
}

/// `docs generate`: the standalone HTML page for the source's
/// collections, environments only when asked for (`--envs`/`--all-envs`,
/// minus `--exclude-envs`), as Bruno reads them. The page masks every
/// credential value; see `nyawit_formats::docs`.
fn docs(options: &DocsOptions) -> Result<std::path::PathBuf, String> {
    let load_options = RunOptions {
        source: options.source.clone().unwrap_or_else(|| ".".to_owned()),
        data_dir: options.data_dir.clone(),
        ..RunOptions::default()
    };
    let loaded = source::load(&load_options)?;
    if loaded.collections.is_empty() {
        return Err("the source has no collections to document".to_owned());
    }
    for wanted in options.envs.iter().chain(&options.exclude_envs) {
        if !loaded.environments.iter().any(|env| &env.name == wanted) {
            return Err(format!("no environment is called '{wanted}'"));
        }
    }
    let environments: Vec<_> = loaded
        .environments
        .iter()
        .filter(|env| options.all_envs || options.envs.contains(&env.name))
        .filter(|env| !options.exclude_envs.contains(&env.name))
        .cloned()
        .collect();
    let page = nyawit_formats::docs::generate_filtered(
        &loaded.collections,
        &environments,
        &options.tags,
        &options.exclude_tags,
    );
    let path = options.output.clone().unwrap_or_else(|| {
        let name = loaded.collections[0]
            .collection
            .name
            .replace(['/', '\\'], "-");
        std::path::PathBuf::from(format!("{name}-documentation.html"))
    });
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    std::fs::write(&path, page).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}
