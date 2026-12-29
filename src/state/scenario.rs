//! Scenario tester dialog state: the collection's scenarios, the step
//! editor draft, the run panel (Flow Simulation / Performance-Load),
//! live chart data, the finished report and local history.
//!
//! Scenarios live as `scenarios/<name>.yml` in the collection folder,
//! bound to that collection only. The draft edits in memory and saves
//! back to the same file; a run always saves first, so what runs is
//! what is on disk and in Git.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use nyawit_core::scenario::{
    HistoryEntry, LiveSnapshot, RunControl, Scenario, ScenarioMode, ScenarioReport,
};
use nyawit_store::scenario_files::ScenarioFile;

/// Which report file an export writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScenarioReportKind {
    Html,
    Json,
    Junit,
}

pub struct ScenarioDialogState {
    pub collection_id: String,
    pub collection_name: String,
    /// The collection folder scenarios live in.
    pub root: PathBuf,
    pub scenarios: Vec<ScenarioFile>,
    /// The selected scenario's stem; `None` before the first create.
    pub selected: Option<String>,
    /// The editor draft of the selected scenario.
    pub draft: Scenario,
    /// Editor detail line per draft step (the text input borrows it;
    /// typing updates it in place so the line never fights the user).
    pub details: Vec<String>,
    pub dirty: bool,
    /// Run-panel mode; defaults from the scenario file.
    pub mode: ScenarioMode,
    pub users_text: String,
    pub iterations_text: String,
    pub duration_text: String,
    pub ramp_text: String,
    pub think_text: String,
    pub preset_text: String,
    /// The human confirmed a load run at a non-local target.
    pub confirm_non_local: bool,
    pub new_name_text: String,
    pub rename_text: String,
    /// Request path chosen for the next added request step.
    pub add_request_text: String,
    /// Request paths of this collection, for the picker and validation.
    pub request_paths: Vec<String>,
    pub validation: Vec<String>,
    pub note: Option<String>,
    pub running: bool,
    pub control: RunControl,
    /// Latest live snapshot, written by the run's progress callback and
    /// read on every frame while running.
    pub live: Arc<Mutex<Option<LiveSnapshot>>>,
    pub report: Option<ScenarioReport>,
    pub history: Vec<HistoryEntry>,
    pub generation: u64,
}

impl ScenarioDialogState {
    pub fn new(
        collection_id: String,
        collection_name: String,
        root: PathBuf,
        request_paths: Vec<String>,
    ) -> Self {
        let scenarios = nyawit_store::scenario_files::list_scenarios(&root);
        let history = nyawit_store::scenario_files::read_history(&root);
        let mut state = Self {
            collection_id,
            collection_name,
            root,
            scenarios,
            selected: None,
            draft: Scenario::new("Scenario"),
            details: Vec::new(),
            dirty: false,
            mode: ScenarioMode::Flow,
            users_text: String::new(),
            iterations_text: String::new(),
            duration_text: String::new(),
            ramp_text: String::new(),
            think_text: String::new(),
            preset_text: String::new(),
            confirm_non_local: false,
            new_name_text: String::new(),
            rename_text: String::new(),
            add_request_text: request_paths.first().cloned().unwrap_or_default(),
            request_paths,
            validation: Vec::new(),
            note: None,
            running: false,
            control: RunControl::new(),
            live: Arc::new(Mutex::new(None)),
            report: None,
            history,
            generation: 0,
        };
        if let Some(first) = state.scenarios.first().map(|file| file.stem.clone()) {
            state.select(&first);
        }
        state
    }

    pub fn refresh_list(&mut self) {
        self.scenarios = nyawit_store::scenario_files::list_scenarios(&self.root);
        self.history = nyawit_store::scenario_files::read_history(&self.root);
    }

    /// Loads a scenario into the editor draft and the run panel.
    pub fn select(&mut self, stem: &str) {
        match nyawit_store::scenario_files::read_scenario(&self.root, stem) {
            Ok((stem, scenario)) => {
                self.mode = scenario.mode;
                self.users_text = scenario.simulation.users.to_string();
                self.iterations_text = scenario.simulation.iterations_per_user.to_string();
                self.duration_text = scenario
                    .simulation
                    .duration
                    .map_or_else(String::new, nyawit_core::scenario::format_duration);
                self.ramp_text =
                    nyawit_core::scenario::format_duration(scenario.simulation.ramp_up);
                self.think_text = if scenario.simulation.think_time.is_zero() {
                    String::new()
                } else {
                    nyawit_core::scenario::format_duration(scenario.simulation.think_time.max)
                };
                self.preset_text = scenario
                    .simulation
                    .preset
                    .map_or_else(String::new, |preset| preset.as_str().to_owned());
                self.rename_text = scenario.info.name.clone();
                self.draft = scenario;
                self.sync_details();
                self.selected = Some(stem);
                self.dirty = false;
                self.note = None;
                self.revalidate();
            }
            Err(why) => {
                self.note = Some(why);
            }
        }
    }

    /// Rebuilds the editor detail lines from the draft.
    pub fn sync_details(&mut self) {
        self.details = self
            .draft
            .steps
            .iter()
            .map(nyawit_core::scenario::step_detail)
            .collect();
    }

    pub fn revalidate(&mut self) {
        if self.details.len() != self.draft.steps.len() {
            self.sync_details();
        }
        let stems: Vec<String> = self
            .scenarios
            .iter()
            .map(|file| file.stem.clone())
            .collect();
        self.validation = self.draft.validate(&self.request_paths, &stems);
    }

    /// Saves the draft to its file. Returns the stem written.
    pub fn save(&mut self) -> Result<String, String> {
        let stem = self
            .selected
            .clone()
            .unwrap_or_else(|| nyawit_core::scenario::scenario_slug(&self.draft.info.name));
        let written = nyawit_store::scenario_files::write_scenario(&self.root, &stem, &self.draft)?;
        self.selected = Some(written.clone());
        self.dirty = false;
        self.refresh_list();
        self.revalidate();
        Ok(written)
    }
}
