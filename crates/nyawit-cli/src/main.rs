//! `nyawit-cli`: sends the requests of a Nyawit API collection from the
//! command line, for scripts and CI.

mod args;
mod report;
mod source;

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use nyawit_core::domain::collection::Assertion;
use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::model::Request;
use nyawit_core::run::{Runner, SendOptions};
use nyawit_core::script::{
    AssertionResult, Effect, ScriptError, ScriptHost, ScriptInput, VarScopes,
};
use nyawit_http::{ReqwestTransport, TlsOptions, try_build_client};
use nyawit_script::Engine;

use crate::args::{Command, RunOptions, USAGE};
use crate::report::Outcome;

fn main() -> ExitCode {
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
        Ok(Command::Help) => {
            println!("{USAGE}");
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
/// the whole run, so `bru.setVar` runtime variables carry between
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

/// Sends the requests in order, reporting each as it finishes, and returns
/// how many failed.
fn run(options: &RunOptions) -> Result<usize, String> {
    let loaded = source::load(options)?;
    let requests: Vec<(&SavedRequest, Vec<(String, String)>)> = loaded
        .collections
        .iter()
        .flat_map(|collection| {
            let variables: Vec<(String, String)> = collection
                .collection
                .variables
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            collection
                .all_requests()
                .into_iter()
                .map(move |r| (r, variables.clone()))
        })
        .filter(|(r, _)| {
            options
                .request
                .as_ref()
                .is_none_or(|wanted| r.id == *wanted || r.name == *wanted)
        })
        .collect();
    if requests.is_empty() {
        return Err(match &options.request {
            Some(wanted) => format!("no request is called '{wanted}'"),
            None => "the collection has no requests".to_owned(),
        });
    }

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
    let mut env = loaded.env;
    let mut out = io::stdout().lock();
    let mut outcomes = Vec::with_capacity(requests.len());
    let mut collection_vars_by_id: std::collections::HashMap<String, Vec<(String, String)>> =
        std::collections::HashMap::new();
    for (saved, initial_vars) in requests {
        let mut collection_vars = collection_vars_by_id
            .get(&saved.collection_id)
            .cloned()
            .unwrap_or(initial_vars);
        let request = Request::from(saved.clone());
        let scopes = VarScopes {
            collection: collection_vars.clone(),
            ..VarScopes::default()
        };
        let run = runtime.block_on(runner.run_scoped(
            &host,
            &loaded.global,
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
        let outcome = Outcome::new(&saved.name, run);
        if !options.json {
            report::line(&mut out, &outcome).map_err(output_error)?;
        }
        outcomes.push(outcome);
    }
    if options.json {
        report::json(&mut out, &outcomes)
    } else {
        report::summary(&mut out, &outcomes)
    }
    .map_err(output_error)?;
    out.flush().map_err(output_error)?;
    if let Some(path) = &options.html {
        write_file(path, |file| report::html(file, &outcomes))?;
    }
    if let Some(path) = &options.junit {
        write_file(path, |file| report::junit(file, &outcomes))?;
    }
    Ok(report::failures(&outcomes))
}
