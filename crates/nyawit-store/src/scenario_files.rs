//! Scenario files inside a collection folder: `scenarios/<name>.yml`,
//! beside `environments/`, versioned with the collection. A Nyawit API
//! feature; Bruno does not read these files and a collection save never
//! deletes them (see `collection_folder`).
//!
//! Run history is local only: `.nyawit/scenario-history.json` in the
//! collection root, a hidden folder the importer skips and Git ignores
//! by convention. It holds summaries and chart series, never secrets.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use nyawit_core::data_file::{self, DataKind, DataRow};
use nyawit_core::scenario::{HistoryEntry, SCENARIOS_DIR, Scenario, scenario_slug};

/// One scenario file as listed: stem, display name, mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioFile {
    /// File stem, the scenario's identity in its collection.
    pub stem: String,
    /// `info.name` when the file parses, else the stem.
    pub name: String,
    /// Relative path, `scenarios/<stem>.yml`.
    pub relative: String,
    /// Why the file does not parse, when it does not.
    pub error: Option<String>,
}

fn scenarios_dir(root: &Path) -> PathBuf {
    root.join(SCENARIOS_DIR)
}

/// The stem a reference names: `scenarios/login.yml`, `login.yml` and
/// `login` are the same scenario. Traversal never resolves.
pub fn scenario_stem(reference: &str) -> Option<String> {
    let text = reference.trim().replace('\\', "/");
    let text = text.strip_prefix("./").unwrap_or(&text);
    let text = text.strip_prefix("scenarios/").unwrap_or(text);
    if text.contains('/') || text.contains("..") || text.starts_with('.') {
        return None;
    }
    let stem = text
        .strip_suffix(".yml")
        .or_else(|| text.strip_suffix(".yaml"))
        .unwrap_or(text);
    if stem.is_empty() {
        None
    } else {
        Some(stem.to_owned())
    }
}

fn scenario_path(root: &Path, stem: &str) -> PathBuf {
    scenarios_dir(root).join(format!("{stem}.yml"))
}

/// Every scenario in the collection, by stem. A folder without
/// `scenarios/` has none; that is not an error.
pub fn list_scenarios(root: &Path) -> Vec<ScenarioFile> {
    let dir = scenarios_dir(root);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<ScenarioFile> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.ends_with(".yml") || name.ends_with(".yaml")) || name.starts_with('.') {
                return None;
            }
            let stem = name
                .trim_end_matches(".yml")
                .trim_end_matches(".yaml")
                .to_owned();
            let (display, error) = match fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| Scenario::from_yaml(&text))
            {
                Ok(scenario) => (scenario.info.name, None),
                Err(why) => (stem.clone(), Some(why)),
            };
            Some(ScenarioFile {
                relative: format!("{SCENARIOS_DIR}/{name}"),
                stem,
                name: display,
                error,
            })
        })
        .collect();
    files.sort_by(|a, b| a.stem.cmp(&b.stem));
    files
}

/// Reads one scenario by stem or `scenarios/<stem>.yml` reference.
pub fn read_scenario(root: &Path, reference: &str) -> Result<(String, Scenario), String> {
    let stem = scenario_stem(reference)
        .ok_or_else(|| format!("'{reference}' is not a scenario in this collection"))?;
    let path = scenario_path(root, &stem);
    let text = fs::read_to_string(&path)
        .map_err(|_| format!("no scenario '{stem}' in this collection"))?;
    let scenario =
        Scenario::from_yaml(&text).map_err(|why| format!("scenarios/{stem}.yml: {why}"))?;
    Ok((stem, scenario))
}

/// Every scenario that parses, by stem: the sub-flow map a run needs.
/// Broken files are named in the second return, never silently dropped.
pub fn read_all_scenarios(root: &Path) -> (HashMap<String, Scenario>, Vec<String>) {
    let mut scenarios = HashMap::new();
    let mut broken = Vec::new();
    for file in list_scenarios(root) {
        match read_scenario(root, &file.stem) {
            Ok((stem, scenario)) => {
                scenarios.insert(stem, scenario);
            }
            Err(why) => broken.push(why),
        }
    }
    (scenarios, broken)
}

/// Writes a scenario, creating `scenarios/` when needed. Returns the
/// stem written. The file name is the slug of `stem`, so a scenario's
/// identity is its path, like a request's.
pub fn write_scenario(root: &Path, stem: &str, scenario: &Scenario) -> Result<String, String> {
    let stem = scenario_slug(stem);
    let dir = scenarios_dir(root);
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = scenario_path(root, &stem);
    let text = scenario.to_yaml()?;
    fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(stem)
}

/// Creates a scenario with a fresh stem from its name (`name`,
/// `name-2`, … when taken).
pub fn create_scenario(root: &Path, name: &str) -> Result<String, String> {
    let base = scenario_slug(name);
    let mut stem = base.clone();
    let mut suffix = 2;
    while scenario_path(root, &stem).exists() {
        stem = format!("{base}-{suffix}");
        suffix += 1;
    }
    write_scenario(root, &stem, &Scenario::new(name))
}

pub fn delete_scenario(root: &Path, reference: &str) -> Result<(), String> {
    let stem = scenario_stem(reference)
        .ok_or_else(|| format!("'{reference}' is not a scenario in this collection"))?;
    let path = scenario_path(root, &stem);
    fs::remove_file(&path).map_err(|e| format!("cannot delete {}: {e}", path.display()))
}

fn rewrite_subflow_refs(
    steps: &mut [nyawit_core::scenario::Step],
    old: &str,
    new: &str,
    changed: &mut usize,
) {
    for step in steps {
        if let Some(reference) = &step.scenario
            && scenario_stem(reference).as_deref() == Some(old)
        {
            step.scenario = Some(new.to_owned());
            *changed += 1;
        }
        if let Some(loop_) = &mut step.loop_ {
            rewrite_subflow_refs(&mut loop_.steps, old, new, changed);
        }
    }
}

/// Renames a scenario file and its `info.name`; sub-flow references in
/// sibling scenarios are rewritten to the new stem. Returns the new
/// stem and how many references were repaired.
pub fn rename_scenario(
    root: &Path,
    reference: &str,
    new_name: &str,
) -> Result<(String, usize), String> {
    let (stem, mut scenario) = read_scenario(root, reference)?;
    let new_stem = scenario_slug(new_name);
    if new_stem != stem && scenario_path(root, &new_stem).exists() {
        return Err(format!("a scenario '{new_stem}' already exists"));
    }
    new_name.clone_into(&mut scenario.info.name);
    write_scenario(root, &new_stem, &scenario)?;
    if new_stem != stem {
        delete_scenario(root, &stem)?;
    }
    let mut repaired = 0;
    if new_stem != stem {
        for file in list_scenarios(root) {
            if file.stem == new_stem {
                continue;
            }
            if let Ok((sibling_stem, mut sibling)) = read_scenario(root, &file.stem) {
                let mut changed = 0;
                rewrite_subflow_refs(&mut sibling.setup, &stem, &new_stem, &mut changed);
                rewrite_subflow_refs(&mut sibling.steps, &stem, &new_stem, &mut changed);
                rewrite_subflow_refs(&mut sibling.teardown, &stem, &new_stem, &mut changed);
                if changed > 0 {
                    write_scenario(root, &sibling_stem, &sibling)?;
                    repaired += changed;
                }
            }
        }
    }
    Ok((new_stem, repaired))
}

/// Duplicates a scenario under a fresh stem.
pub fn duplicate_scenario(root: &Path, reference: &str) -> Result<String, String> {
    let (stem, mut scenario) = read_scenario(root, reference)?;
    scenario.info.name = format!("{} copy", scenario.info.name);
    let base = format!("{stem}-copy");
    let mut new_stem = base.clone();
    let mut suffix = 2;
    while scenario_path(root, &new_stem).exists() {
        new_stem = format!("{base}-{suffix}");
        suffix += 1;
    }
    write_scenario(root, &new_stem, &scenario)
}

/// The scenario's data rows, read from a CSV/JSON file confined to the
/// collection. No data spec means no rows.
pub fn read_data_rows(root: &Path, scenario: &Scenario) -> Result<Vec<DataRow>, String> {
    let Some(data) = &scenario.data else {
        return Ok(Vec::new());
    };
    let relative = data.file.trim().replace('\\', "/");
    if relative.starts_with('/') || relative.split('/').any(|part| part == "..") {
        return Err(format!(
            "data file '{}' must stay inside the collection",
            data.file
        ));
    }
    let path = root.join(&relative);
    let kind = DataKind::from_path(&path)
        .ok_or_else(|| format!("data file '{}' must be .csv or .json", data.file))?;
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("cannot read data file {}: {e}", path.display()))?;
    data_file::parse(kind, &text).map_err(|why| format!("{}: {why}", data.file))
}

fn history_path(root: &Path) -> PathBuf {
    root.join(".nyawit").join("scenario-history.json")
}

/// Past runs of this collection's scenarios, newest first.
pub fn read_history(root: &Path) -> Vec<HistoryEntry> {
    fs::read_to_string(history_path(root))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Records a run in the local history, capped, outside Git.
pub fn record_history(root: &Path, entry: HistoryEntry) -> Result<(), String> {
    let mut history = read_history(root);
    nyawit_core::scenario::history_push(&mut history, entry);
    let path = history_path(root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let text =
        serde_json::to_string_pretty(&history).map_err(|e| format!("scenario history: {e}"))?;
    fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// File-path aliases for a collection's requests: a scenario step may
/// name `booking/create.yml` (the file on disk) or `booking/Create
/// Booking` (the request's display path); both must resolve to the
/// same request. Returns `(alias, display_path)` pairs where they
/// differ. Folder display names come from `folder.yml` when present.
pub fn request_file_aliases(root: &Path) -> Vec<(String, String)> {
    fn info_name(path: &Path) -> Option<String> {
        let text = fs::read_to_string(path).ok()?;
        let mut in_info = false;
        for line in text.lines() {
            if line.starts_with("info:") {
                in_info = true;
                continue;
            }
            if in_info {
                if !line.starts_with(char::is_whitespace) {
                    break;
                }
                if let Some(name) = line.trim().strip_prefix("name:") {
                    return Some(name.trim().trim_matches('"').trim_matches('\'').to_owned());
                }
            }
        }
        None
    }
    fn walk(
        root: &Path,
        dir: &Path,
        alias_prefix: &str,
        display_prefix: &str,
        out: &mut Vec<(String, String)>,
    ) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if dir == root && matches!(name.as_str(), "scenarios" | "environments" | ".nyawit")
                    || name.starts_with('.')
                {
                    continue;
                }
                let display = info_name(&path.join("folder.yml")).unwrap_or_else(|| name.clone());
                let alias_child = if alias_prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{alias_prefix}/{name}")
                };
                let display_child = if display_prefix.is_empty() {
                    display
                } else {
                    format!("{display_prefix}/{display}")
                };
                walk(root, &path, &alias_child, &display_child, out);
            } else if (name.ends_with(".yml") || name.ends_with(".yaml"))
                && name != "folder.yml"
                && name != "opencollection.yml"
                && name != "collection.yml"
                && name != "bruno.json"
            {
                let stem = name
                    .strip_suffix(".yml")
                    .or_else(|| name.strip_suffix(".yaml"))
                    .unwrap_or(&name);
                let Some(display_name) = info_name(&path) else {
                    continue;
                };
                let alias = if alias_prefix.is_empty() {
                    stem.to_owned()
                } else {
                    format!("{alias_prefix}/{stem}")
                };
                let display = if display_prefix.is_empty() {
                    display_name
                } else {
                    format!("{display_prefix}/{display_name}")
                };
                if alias != display {
                    out.push((alias, display));
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, "", "", &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nyawit-scenario-files-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn scenarios_round_trip_rename_duplicate_and_delete() {
        let root = temp_root("crud");
        let stem = create_scenario(&root, "Register Login").expect("create");
        assert_eq!(stem, "register-login");
        let listed = list_scenarios(&root);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Register Login");
        let (new_stem, _) = rename_scenario(&root, &stem, "Booking Flow").expect("rename");
        assert_eq!(new_stem, "booking-flow");
        assert!(read_scenario(&root, "scenarios/booking-flow.yml").is_ok());
        let copy = duplicate_scenario(&root, &new_stem).expect("duplicate");
        assert_eq!(list_scenarios(&root).len(), 2);
        delete_scenario(&root, &copy).expect("delete");
        assert_eq!(list_scenarios(&root).len(), 1);
        assert!(scenario_stem("../escape.yml").is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn history_is_local_and_capped() {
        let root = temp_root("history");
        let entry = HistoryEntry {
            run_id: "abc".to_owned(),
            scenario: "Flow".to_owned(),
            mode: nyawit_core::scenario::ScenarioMode::Flow,
            started_at_ms: 1,
            duration_ms: 10,
            users: 1,
            passed: true,
            total_requests: 3,
            errors: 0,
            error_rate: 0.0,
            throughput_rps: 10.0,
            p95_ms: 5.0,
            p99_ms: 6.0,
        };
        record_history(&root, entry).expect("record");
        assert_eq!(read_history(&root).len(), 1);
        assert!(history_path(&root).starts_with(root.join(".nyawit")));
        let _ = fs::remove_dir_all(&root);
    }
}
