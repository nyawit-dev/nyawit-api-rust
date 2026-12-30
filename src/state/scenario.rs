//! Scenario tester tab state: the collection's scenarios, the step
//! editor draft, the run panel (Flow Simulation / Performance-Load),
//! live chart data, the finished report and local history.
//!
//! This is a full tab in the main area, not a modal dialog: the
//! collection tree stays visible beside it. Scenarios live as
//! `scenarios/<name>.yml` in the collection folder, bound to that
//! collection only. Every edit autosaves back to the same file (see
//! [`ScenarioDialogState::autosave`]); there is no Save button, and a
//! run always saves first, so what runs is what is on disk and in Git.
//!
//! The struct keeps its historical name so the app shell and layout do
//! not churn; conceptually it is tab state, not dialog state.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use nyawit_core::scenario::{
    HistoryEntry, LiveSnapshot, LoadPreset, RunControl, Scenario, ScenarioMode, ScenarioReport,
    ThinkTime, parse_duration,
};
use nyawit_store::scenario_files::ScenarioFile;

use crate::i18n::t;

/// Which report file an export writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScenarioReportKind {
    Html,
    Json,
    Junit,
}

/// One request the step picker can add: its scenario reference path,
/// display name, HTTP method (for the chip, and so the example flow
/// never includes a DELETE) and raw URL (for the target host).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioRequestChoice {
    pub path: String,
    pub name: String,
    pub method: String,
    pub url: String,
}

/// The run-panel numbers of one mode, as typed. Each mode keeps its
/// own settings: switching modes restores that mode's numbers exactly
/// as they were left, never silently rewriting them. The scenario
/// file stores the active mode's settings (its single `simulation`
/// block); the other mode's are kept here for the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioRunSettings {
    pub users_text: String,
    pub iterations_text: String,
    pub duration_text: String,
    pub ramp_text: String,
    pub think_text: String,
    pub preset_text: String,
}

impl ScenarioRunSettings {
    /// Flow Simulation defaults: one user, one round, prove the flow.
    pub fn flow_default() -> Self {
        Self {
            users_text: "1".to_owned(),
            iterations_text: "1".to_owned(),
            duration_text: String::new(),
            ramp_text: String::new(),
            think_text: String::new(),
            preset_text: String::new(),
        }
    }

    /// Performance defaults: a small, visible starting load.
    pub fn load_default() -> Self {
        Self {
            users_text: "10".to_owned(),
            iterations_text: "1".to_owned(),
            duration_text: "60s".to_owned(),
            ramp_text: "30s".to_owned(),
            think_text: String::new(),
            preset_text: "ramp-up".to_owned(),
        }
    }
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
    /// Flow Simulation's own run-panel settings.
    pub flow_settings: ScenarioRunSettings,
    /// Performance's own run-panel settings.
    pub load_settings: ScenarioRunSettings,
    pub new_name_text: String,
    pub rename_text: String,
    /// Request path chosen for the next added request step.
    pub add_request_text: String,
    /// Request paths of this collection, for the picker and validation.
    pub request_paths: Vec<String>,
    /// The same requests with name/method/URL, for picker chips, the
    /// example matcher and the target host.
    pub request_choices: Vec<ScenarioRequestChoice>,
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
    // ── Tab-surface state (the redesign) ─────────────────────────────
    /// The "+ Add step" request picker is open.
    pub picker_open: bool,
    /// Search text inside the picker.
    pub picker_search: String,
    /// The delete-scenario confirmation is showing. Deleting only
    /// ever happens from its confirm button.
    pub delete_confirm_open: bool,
    /// The big/non-local load confirmation is showing.
    pub load_confirm_open: bool,
    /// Human summary shown inside the load confirmation (target,
    /// users, duration, estimated requests).
    pub load_summary: Option<String>,
    /// The shown report no longer matches the current configuration:
    /// it is the previous run's result, and is labelled as such.
    pub result_stale: bool,
    /// The run-history tab/panel is open.
    pub history_open: bool,
    /// The export menu (HTML/JSON/JUnit) is open.
    pub export_menu_open: bool,
    /// The step card the user selected, if any.
    pub selected_step: Option<usize>,
    /// The step whose technical detail sheet is open, if any.
    pub detail_step: Option<usize>,
    /// Example steps matched from this collection's requests, shown
    /// for the user to approve before anything is created. `None`
    /// when no preview is waiting.
    pub example_preview: Option<Vec<String>>,
    /// "environment · host" the run will hit, always visible.
    pub target_label: String,
    /// Whether every referenced target host is local. Unknown hosts
    /// count as non-local, so the load confirmation still appears.
    pub target_is_local: bool,
    /// Autosave indicator text ("Saved automatically", or why not).
    pub autosave_note: Option<String>,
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
        let flow_settings = ScenarioRunSettings::flow_default();
        let load_settings = ScenarioRunSettings::load_default();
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
            users_text: flow_settings.users_text.clone(),
            iterations_text: flow_settings.iterations_text.clone(),
            duration_text: flow_settings.duration_text.clone(),
            ramp_text: flow_settings.ramp_text.clone(),
            think_text: flow_settings.think_text.clone(),
            preset_text: flow_settings.preset_text.clone(),
            flow_settings,
            load_settings,
            new_name_text: String::new(),
            rename_text: String::new(),
            add_request_text: request_paths.first().cloned().unwrap_or_default(),
            request_paths,
            request_choices: Vec::new(),
            validation: Vec::new(),
            note: None,
            running: false,
            control: RunControl::new(),
            live: Arc::new(Mutex::new(None)),
            report: None,
            history,
            generation: 0,
            picker_open: false,
            picker_search: String::new(),
            delete_confirm_open: false,
            load_confirm_open: false,
            load_summary: None,
            result_stale: false,
            history_open: false,
            export_menu_open: false,
            selected_step: None,
            detail_step: None,
            example_preview: None,
            target_label: String::new(),
            target_is_local: true,
            autosave_note: None,
        };
        if let Some(first) = state.scenarios.first().map(|file| file.stem.clone()) {
            state.select(&first);
        } else {
            state.revalidate();
        }
        state
    }

    pub fn refresh_list(&mut self) {
        self.scenarios = nyawit_store::scenario_files::list_scenarios(&self.root);
        self.history = nyawit_store::scenario_files::read_history(&self.root);
    }

    /// Loads a scenario into the editor draft and the run panel. The
    /// file's mode and numbers seed that mode's settings; the other
    /// mode starts from its own defaults, untouched.
    pub fn select(&mut self, stem: &str) {
        match nyawit_store::scenario_files::read_scenario(&self.root, stem) {
            Ok((stem, scenario)) => {
                self.mode = scenario.mode;
                let from_file = ScenarioRunSettings {
                    users_text: scenario.simulation.users.to_string(),
                    iterations_text: scenario.simulation.iterations_per_user.to_string(),
                    duration_text: scenario
                        .simulation
                        .duration
                        .map_or_else(String::new, nyawit_core::scenario::format_duration),
                    ramp_text: if scenario.simulation.ramp_up.is_zero() {
                        String::new()
                    } else {
                        nyawit_core::scenario::format_duration(scenario.simulation.ramp_up)
                    },
                    think_text: if scenario.simulation.think_time.is_zero() {
                        String::new()
                    } else {
                        nyawit_core::scenario::format_duration(scenario.simulation.think_time.max)
                    },
                    preset_text: scenario
                        .simulation
                        .preset
                        .map_or_else(String::new, |preset| preset.as_str().to_owned()),
                };
                match self.mode {
                    ScenarioMode::Flow => {
                        self.flow_settings = from_file;
                        self.load_settings = ScenarioRunSettings::load_default();
                    }
                    ScenarioMode::Load => {
                        self.load_settings = from_file;
                        self.flow_settings = ScenarioRunSettings::flow_default();
                    }
                }
                self.restore_panel_texts();
                self.rename_text = scenario.info.name.clone();
                self.draft = scenario;
                self.sync_details();
                self.selected = Some(stem);
                self.dirty = false;
                self.note = None;
                self.picker_open = false;
                self.picker_search.clear();
                self.delete_confirm_open = false;
                self.load_confirm_open = false;
                self.load_summary = None;
                self.history_open = false;
                self.export_menu_open = false;
                self.selected_step = None;
                self.detail_step = None;
                self.example_preview = None;
                self.report = None;
                self.result_stale = false;
                self.autosave_note = None;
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
        // Run-panel mistakes are validation too, shown beside the
        // fields and above the Run button, never swallowed.
        self.validation.extend(self.panel_errors());
    }

    /// What is wrong with the run-panel numbers right now, in the
    /// user's language. Empty means the panel can run as typed.
    pub fn panel_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let max_users = match self.mode {
            ScenarioMode::Flow => 20,
            ScenarioMode::Load => self.draft.simulation.limits.max_users.max(1),
        };
        match self.users_text.trim().parse::<u32>() {
            Ok(users) if (1..=max_users).contains(&users) => {}
            _ => errors.push(t!("scenario.error_users_range", max = max_users).into_owned()),
        }
        if self.mode == ScenarioMode::Flow
            && !matches!(self.iterations_text.trim().parse::<u32>(), Ok(n) if n >= 1)
        {
            errors.push(t!("scenario.error_iterations").into_owned());
        }
        for (text, key) in [
            (&self.duration_text, "scenario.error_duration"),
            (&self.ramp_text, "scenario.error_ramp"),
            (&self.think_text, "scenario.error_think"),
        ] {
            if !text.trim().is_empty() && parse_duration(text.trim()).is_err() {
                errors.push(t!(key).into_owned());
            }
        }
        if !self.preset_text.trim().is_empty() && LoadPreset::parse(&self.preset_text).is_none() {
            errors.push(t!("scenario.error_preset").into_owned());
        }
        errors
    }

    /// Copies the panel texts into the current mode's stored settings.
    pub fn stash_panel_texts(&mut self) {
        let settings = ScenarioRunSettings {
            users_text: self.users_text.clone(),
            iterations_text: self.iterations_text.clone(),
            duration_text: self.duration_text.clone(),
            ramp_text: self.ramp_text.clone(),
            think_text: self.think_text.clone(),
            preset_text: self.preset_text.clone(),
        };
        match self.mode {
            ScenarioMode::Flow => self.flow_settings = settings,
            ScenarioMode::Load => self.load_settings = settings,
        }
    }

    /// Shows the current mode's stored settings in the panel, exactly
    /// as they were left.
    pub fn restore_panel_texts(&mut self) {
        let settings = match self.mode {
            ScenarioMode::Flow => &self.flow_settings,
            ScenarioMode::Load => &self.load_settings,
        };
        self.users_text = settings.users_text.clone();
        self.iterations_text = settings.iterations_text.clone();
        self.duration_text = settings.duration_text.clone();
        self.ramp_text = settings.ramp_text.clone();
        self.think_text = settings.think_text.clone();
        self.preset_text = settings.preset_text.clone();
    }

    /// Writes the panel numbers that parse into the draft simulation,
    /// so autosave persists them in the scenario file. A field that
    /// does not parse leaves the draft value alone and is reported by
    /// [`Self::panel_errors`] instead of being silently replaced.
    pub fn apply_panel_to_draft(&mut self) {
        self.draft.mode = self.mode;
        if let Ok(users) = self.users_text.trim().parse::<u32>()
            && users >= 1
        {
            self.draft.simulation.users = users;
        }
        if let Ok(iterations) = self.iterations_text.trim().parse::<u32>()
            && iterations >= 1
        {
            self.draft.simulation.iterations_per_user = iterations;
        }
        self.draft.simulation.duration = if self.duration_text.trim().is_empty() {
            None
        } else {
            parse_duration(self.duration_text.trim())
                .ok()
                .or(self.draft.simulation.duration)
        };
        self.draft.simulation.ramp_up = if self.ramp_text.trim().is_empty() {
            std::time::Duration::ZERO
        } else {
            parse_duration(self.ramp_text.trim()).unwrap_or(self.draft.simulation.ramp_up)
        };
        self.draft.simulation.think_time = if self.think_text.trim().is_empty() {
            ThinkTime::default()
        } else {
            parse_duration(self.think_text.trim())
                .map_or(self.draft.simulation.think_time, ThinkTime::fixed)
        };
        self.draft.simulation.preset = if self.preset_text.trim().is_empty() {
            None
        } else {
            LoadPreset::parse(&self.preset_text).or(self.draft.simulation.preset)
        };
    }

    /// Marks the draft edited: unsaved, and any shown report is now
    /// the previous run's result, not this configuration's.
    pub fn mark_edited(&mut self) {
        self.dirty = true;
        if self.report.is_some() {
            self.result_stale = true;
        }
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

    /// Autosave after an edit. Only an existing scenario file is
    /// written; before the first create there is nothing to save to,
    /// and the indicator says so instead of inventing a file.
    pub fn autosave(&mut self) {
        if self.selected.is_none() {
            self.autosave_note = Some(t!("scenario.autosave_pending_create").into_owned());
            return;
        }
        match self.save() {
            Ok(_) => {
                self.autosave_note = Some(t!("scenario.autosaved").into_owned());
            }
            Err(why) => {
                self.autosave_note = Some(t!("scenario.autosave_failed").into_owned());
                self.note = Some(why);
            }
        }
    }

    /// The picker rows matching the search text (name, path or
    /// method), in collection order.
    pub fn picker_matches(&self) -> Vec<&ScenarioRequestChoice> {
        let needle = self.picker_search.trim().to_ascii_lowercase();
        self.request_choices
            .iter()
            .filter(|choice| {
                needle.is_empty()
                    || choice.name.to_ascii_lowercase().contains(&needle)
                    || choice.path.to_ascii_lowercase().contains(&needle)
                    || choice.method.to_ascii_lowercase().contains(&needle)
            })
            .collect()
    }

    /// Enabled request steps one round sends.
    pub fn requests_per_round(&self) -> u64 {
        self.draft
            .steps
            .iter()
            .filter(|step| step.enabled && step.request.is_some())
            .count() as u64
    }

    /// Estimated total requests for the panel as typed. Flow is exact
    /// (users × rounds × steps); a timed load run depends on server
    /// speed, so it reports `None` and the UI shows per-round instead.
    pub fn estimated_requests(&self) -> Option<u64> {
        let users = self.users_text.trim().parse::<u64>().ok()?;
        match self.mode {
            ScenarioMode::Flow => {
                let rounds = self.iterations_text.trim().parse::<u64>().ok()?;
                Some(users * rounds * self.requests_per_round())
            }
            ScenarioMode::Load => None,
        }
    }
}
