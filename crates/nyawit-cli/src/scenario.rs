//! `nyawit-cli scenario`: run a collection's scenario in Flow
//! Simulation or Performance/Load mode, list/validate scenarios, read
//! local run history, and migrate an exported request chain. The
//! engine is `nyawit-core::scenario`, shared with the GUI and MCP.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nyawit_commands::scenario_runtime::{
    ScenarioRuntimeConfig, collection_scenario_paths, run_collection_scenario,
};
use nyawit_core::productivity::ChainStep;
use nyawit_core::scenario::{
    ExecutorKind, LiveSnapshot, LoadPreset, RunControl, RunOverrides, ScenarioMode, ThinkTime,
    history_compare, is_local_url, parse_duration, report_html, report_json, report_junit,
    scenario_from_chain,
};

use crate::args::{RunOptions, ScenarioAction, ScenarioOptions};
use crate::source;

/// The collection folder a scenario action works on: the folder
/// itself, or the workspace collection that holds the scenario.
fn collection_root(options: &ScenarioOptions) -> Result<PathBuf, String> {
    let path = Path::new(&options.collection);
    if nyawit_store::collection_folder::is_collection_folder(path) {
        return Ok(path.to_path_buf());
    }
    if nyawit_store::bruno_workspace::is_workspace(path) {
        let manifest =
            nyawit_store::bruno_workspace::read_manifest(path).map_err(|e| e.to_string())?;
        let mut roots = Vec::new();
        for reference in &manifest.collections {
            let root = if reference.path.is_absolute() {
                reference.path.clone()
            } else {
                path.join(&reference.path)
            };
            roots.push(root);
        }
        if let Some(scenario) = &options.scenario {
            for root in &roots {
                if nyawit_store::scenario_files::read_scenario(root, scenario).is_ok() {
                    return Ok(root.clone());
                }
            }
        }
        if roots.len() == 1 {
            return Ok(roots.remove(0));
        }
        return Err(
            "the workspace holds several collections; pass the collection folder itself".to_owned(),
        );
    }
    Err(format!("{} is not a collection folder", path.display()))
}

fn load_collection(options: &ScenarioOptions, root: &Path) -> Result<source::Loaded, String> {
    let run_options = RunOptions {
        source: root.display().to_string(),
        env: options.env.clone(),
        vars: options.vars.clone(),
        data_dir: options.data_dir.clone(),
        ..RunOptions::default()
    };
    source::load(&run_options)
}

pub(crate) fn run(options: &ScenarioOptions) -> Result<i32, String> {
    let root = collection_root(options)?;
    match options.action {
        ScenarioAction::List => list(&root),
        ScenarioAction::Validate => validate(options, &root),
        ScenarioAction::History => history(&root),
        ScenarioAction::MigrateChain => migrate_chain(options, &root),
        ScenarioAction::Run => run_scenario(options, &root),
    }
}

fn list(root: &Path) -> Result<i32, String> {
    let scenarios = nyawit_store::scenario_files::list_scenarios(root);
    if scenarios.is_empty() {
        println!("No scenarios in {}/scenarios yet.", root.display());
        return Ok(0);
    }
    for file in scenarios {
        match &file.error {
            Some(error) => println!("{}  {}  (broken: {error})", file.relative, file.name),
            None => println!("{}  {}", file.relative, file.name),
        }
    }
    Ok(0)
}

fn validate(options: &ScenarioOptions, root: &Path) -> Result<i32, String> {
    let loaded = load_collection(options, root)?;
    let imported = loaded
        .collections
        .first()
        .ok_or("the collection folder holds no collection")?;
    let paths = collection_scenario_paths(root, imported);
    let (subflows, broken) = nyawit_store::scenario_files::read_all_scenarios(root);
    let stems: Vec<String> = subflows.keys().cloned().collect();
    let targets: Vec<String> = match &options.scenario {
        Some(scenario) => vec![scenario.clone()],
        None => stems.clone(),
    };
    let mut errors: Vec<String> = broken;
    for target in &targets {
        match nyawit_store::scenario_files::read_scenario(root, target) {
            Ok((stem, scenario)) => {
                for error in scenario.validate(&paths, &stems) {
                    errors.push(format!("{stem}: {error}"));
                }
            }
            Err(why) => errors.push(why),
        }
    }
    if let Some(cycle) = nyawit_core::scenario::scenario_cycle(&subflows) {
        errors.push(format!("sub-flow cycle: {}", cycle.join(" -> ")));
    }
    if errors.is_empty() {
        println!("{} scenario(s) valid.", targets.len());
        Ok(0)
    } else {
        for error in &errors {
            eprintln!("nyawit-cli: {error}");
        }
        Ok(2)
    }
}

fn history(root: &Path) -> Result<i32, String> {
    let history = nyawit_store::scenario_files::read_history(root);
    if history.is_empty() {
        println!("No scenario runs recorded yet.");
        return Ok(0);
    }
    for entry in &history {
        println!(
            "{}  {}  {}  {} users  {} requests  {:.2}% errors  p95 {:.0}ms  {:.1} req/s",
            entry.run_id,
            entry.scenario,
            entry.mode.as_str(),
            entry.users,
            entry.total_requests,
            entry.error_rate,
            entry.p95_ms,
            entry.throughput_rps,
        );
    }
    if history.len() >= 2 {
        println!("\nLatest two runs compared (older -> newer):");
        for (metric, older, newer, delta) in history_compare(&history[1], &history[0]) {
            println!("  {metric}: {older} -> {newer} ({delta})");
        }
    }
    Ok(0)
}

fn migrate_chain(options: &ScenarioOptions, root: &Path) -> Result<i32, String> {
    let chain_file = options
        .chain_file
        .as_ref()
        .ok_or("scenario migrate-chain needs --chain <FILE.json>")?;
    let text = std::fs::read_to_string(chain_file)
        .map_err(|e| format!("cannot read {}: {e}", chain_file.display()))?;
    let chain: Vec<ChainStep> = serde_json::from_str(&text)
        .map_err(|e| format!("{} is not a chain export: {e}", chain_file.display()))?;
    let loaded = load_collection(options, root)?;
    let imported = loaded
        .collections
        .first()
        .ok_or("the collection folder holds no collection")?;
    let paths = collection_scenario_paths(root, imported);
    // Chain keys are collection-id + request-id; resolve by request id
    // first, then by the captured name.
    let by_id: std::collections::HashMap<String, String> = imported
        .all_requests()
        .iter()
        .filter_map(|saved| {
            paths
                .iter()
                .find(|path| {
                    path.rsplit('/').next() == Some(saved.name.as_str())
                        || path.as_str() == saved.name
                })
                .map(|path| (saved.id.clone(), path.clone()))
        })
        .collect();
    let name = options.name.as_deref().unwrap_or("Migrated chain");
    let (scenario, unresolved) = scenario_from_chain(name, &chain, |step| {
        let request_id = step.key.rsplit('\u{1f}').next().unwrap_or_default();
        by_id.get(request_id).cloned().or_else(|| {
            paths
                .iter()
                .find(|path| path.rsplit('/').next() == Some(step.name.as_str()))
                .cloned()
        })
    });
    if scenario.steps.is_empty() {
        return Err(format!(
            "no chain step resolves in this collection (unresolved: {})",
            unresolved.join(", ")
        ));
    }
    let stem = nyawit_store::scenario_files::write_scenario(
        root,
        &nyawit_core::scenario::scenario_slug(name),
        &scenario,
    )?;
    println!(
        "Wrote scenarios/{stem}.yml with {} steps.",
        scenario.steps.len()
    );
    if !unresolved.is_empty() {
        eprintln!(
            "nyawit-cli: unresolved chain steps left out: {}",
            unresolved.join(", ")
        );
    }
    Ok(0)
}

#[allow(clippy::too_many_lines)] // flags, run, reporters, summary
fn run_scenario(options: &ScenarioOptions, root: &Path) -> Result<i32, String> {
    let reference = options
        .scenario
        .as_deref()
        .ok_or("scenario run needs a scenario")?;
    let (_, scenario) = nyawit_store::scenario_files::read_scenario(root, reference)?;
    let loaded = load_collection(options, root)?;
    let imported = loaded
        .collections
        .first()
        .ok_or("the collection folder holds no collection")?
        .clone();
    let mode = match &options.mode {
        Some(text) => Some(
            ScenarioMode::parse(text)
                .ok_or_else(|| format!("--mode '{text}' is not flow or load"))?,
        ),
        None => None,
    };
    let effective_mode = mode.unwrap_or(scenario.mode);
    // A load run at someone else's server needs the human's explicit
    // confirmation; a flow run is a handful of requests.
    if effective_mode == ScenarioMode::Load && !options.yes {
        let env = &loaded.env;
        let non_local: Vec<String> = imported
            .all_requests()
            .iter()
            .map(|saved| nyawit_core::template::substitute(&saved.url, Some(env)))
            .filter(|url| url.contains("://") && !is_local_url(url))
            .collect();
        if !non_local.is_empty() {
            return Err(format!(
                "load mode against a non-local target ({}) needs --yes to confirm",
                non_local[0]
            ));
        }
    }
    let duration = |text: &Option<String>| -> Result<Option<std::time::Duration>, String> {
        text.as_deref().map(parse_duration).transpose()
    };
    let overrides = RunOverrides {
        mode,
        executor: match &options.executor {
            Some(text) => Some(ExecutorKind::parse(text).ok_or_else(|| {
                format!("--executor '{text}' is not per-vu-iterations, constant-vus, ramping-vus or shared-iterations")
            })?),
            None => None,
        },
        users: options.users,
        iterations_per_user: options.iterations,
        total_iterations: None,
        duration: duration(&options.duration)?,
        ramp_up: duration(&options.ramp_up)?,
        preset: match &options.preset {
            Some(text) => Some(LoadPreset::parse(text).ok_or_else(|| {
                format!("--preset '{text}' is not fixed, ramp-up, spike or peak")
            })?),
            None => None,
        },
        think_time: duration(&options.think_time)?.map(ThinkTime::fixed),
        max_users_cap: None,
    };
    let contract = None;
    let config = ScenarioRuntimeConfig {
        env: Some(loaded.env.clone()),
        global: loaded.global.clone(),
        timeout: options.timeout,
        insecure: options.insecure,
        host_guard: None,
        scripts_enabled: options.scripts,
        contract,
    };
    let control = RunControl::new();
    let progress = if options.json {
        None
    } else {
        Some(Arc::new(|snapshot: LiveSnapshot| {
            let _ = writeln!(
                std::io::stderr(),
                "[{:>5.1}s] users {} · {} requests · {:.1} req/s · p95 {:.0}ms · errors {:.1}%",
                snapshot.elapsed_ms as f64 / 1000.0,
                snapshot.active_users,
                snapshot.total_requests,
                snapshot.throughput_rps,
                snapshot.p95_ms,
                snapshot.error_rate,
            );
        }) as nyawit_core::scenario::ProgressCallback)
    };
    let report = run_collection_scenario(
        root, &imported, reference, &overrides, config, &control, progress, true,
    )
    .map_err(|errors| errors.join("\n"))?;
    if let Some(path) = &options.reporter_json {
        std::fs::write(path, report_json(&report))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    if let Some(path) = &options.html {
        std::fs::write(path, report_html(&report))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    if let Some(path) = &options.junit {
        std::fs::write(path, report_junit(&report))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    if options.json {
        println!("{}", report_json(&report));
    } else {
        println!(
            "{} ({}) — {}",
            report.scenario,
            match report.mode {
                ScenarioMode::Flow => "Flow Simulation",
                ScenarioMode::Load => "Performance/Load",
            },
            if report.passed { "PASSED" } else { "FAILED" }
        );
        println!(
            "{} users · {} requests · {} errors ({:.2}%) · {:.1} req/s · avg {:.0}ms · p95 {:.0}ms · p99 {:.0}ms · {:.1}s",
            report.users,
            report.total_requests,
            report.errors,
            report.error_rate,
            report.throughput_rps,
            report.latency.avg_ms,
            report.latency.p95_ms,
            report.latency.p99_ms,
            report.duration_ms as f64 / 1000.0,
        );
        for step in &report.steps {
            println!(
                "  {:<32} {} passed · {} failed · {} skipped · p95 {:.0}ms",
                step.step, step.passed, step.failed, step.skipped, step.latency.p95_ms
            );
        }
        for threshold in &report.thresholds {
            println!(
                "  threshold {}: {} (limit {}) {}",
                threshold.name,
                threshold.actual,
                threshold.limit,
                if threshold.passed { "passed" } else { "FAILED" }
            );
        }
        if let Some(t) = report.saturation_t_ms {
            println!("  saturation point (heuristic): {:.1}s", t as f64 / 1000.0);
        }
        for note in &report.notes {
            println!("  note: {note}");
        }
        for result in report
            .results
            .iter()
            .filter(|result| result.status == "failed")
            .take(10)
        {
            println!(
                "  failed: {} (user {}) {}",
                result.step,
                result.vu,
                result.error.as_deref().unwrap_or_default()
            );
        }
    }
    Ok(report.exit_code())
}
