//! Scenario tester workspace state: the collection's scenarios,
//! the beginner-friendly Flow canvas, the right-hand Step Inspector
//! with Response JSON click-to-extract, stable text buffers per step
//! (so typing keys and durations never fights the cursor), live chart
//! data, finished report, and local history.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use nyawit_core::scenario::{
    ExecutorKind, FlowDiagnostic, HistoryEntry, LiveSnapshot, LoadPreset, OnFailure, Percent,
    RunControl, Scenario, ScenarioMode, ScenarioReport, Step, StepResult, ThinkTime,
    format_duration, parse_duration,
};
use nyawit_store::scenario_files::ScenarioFile;

use crate::i18n::t;
use crate::message::InspectorTab;

/// Which report file an export writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScenarioReportKind {
    Html,
    Json,
    Junit,
}

/// One request the step picker can add: its scenario reference path,
/// display name, HTTP method and raw URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioRequestChoice {
    pub path: String,
    pub name: String,
    pub method: String,
    pub url: String,
}

/// Stable text buffers for one draft step so editing keys, durations,
/// or JSON assertion values never jumps rows or overwrites mid-typing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StepEditorDraft {
    pub set_rows: Vec<(String, String)>,
    pub override_var_rows: Vec<(String, String)>,
    pub override_header_rows: Vec<(String, String)>,
    pub assert_values: Vec<String>,
    pub think_text: String,
    pub delay_min_text: String,
    pub delay_max_text: String,
    pub loop_max_text: String,
    pub loop_interval_text: String,
}

impl StepEditorDraft {
    pub fn from_step(step: &Step) -> Self {
        Self {
            set_rows: step
                .set
                .iter()
                .map(|(k, v)| (k.clone(), value_to_text(v)))
                .collect(),
            override_var_rows: step
                .request_override
                .vars
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            override_header_rows: step
                .request_override
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            assert_values: step
                .assert
                .iter()
                .map(|a| value_to_text(&a.value))
                .collect(),
            think_text: step
                .think_time
                .map_or_else(String::new, |tt| format_duration(tt.max)),
            delay_min_text: step
                .delay
                .map_or_else(String::new, |d| format_duration(d.min)),
            delay_max_text: step
                .delay
                .map_or_else(String::new, |d| format_duration(d.max)),
            loop_max_text: step
                .loop_
                .as_ref()
                .map_or_else(String::new, |l| l.max_iterations.to_string()),
            loop_interval_text: step
                .loop_
                .as_ref()
                .map_or_else(String::new, |l| format_duration(l.interval)),
        }
    }
}

pub fn value_to_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The run-panel numbers of one mode, as typed. Each mode keeps its
/// own settings for the session.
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
    pub root: PathBuf,
    pub scenarios: Vec<ScenarioFile>,
    pub selected: Option<String>,
    pub draft: Scenario,
    /// Stable text buffers mirroring `draft.steps`.
    pub step_drafts: Vec<StepEditorDraft>,
    pub details: Vec<String>,
    pub dirty: bool,
    pub mode: ScenarioMode,
    pub users_text: String,
    pub iterations_text: String,
    pub duration_text: String,
    pub ramp_text: String,
    pub think_text: String,
    pub preset_text: String,
    pub flow_settings: ScenarioRunSettings,
    pub load_settings: ScenarioRunSettings,
    pub new_name_text: String,
    pub rename_text: String,
    pub add_request_text: String,
    pub request_paths: Vec<String>,
    pub request_choices: Vec<ScenarioRequestChoice>,
    pub validation: Vec<String>,
    pub diagnostics: Vec<FlowDiagnostic>,
    pub note: Option<String>,
    pub running: bool,
    pub control: RunControl,
    pub live: Arc<Mutex<Option<LiveSnapshot>>>,
    pub report: Option<ScenarioReport>,
    pub history: Vec<HistoryEntry>,
    pub generation: u64,
    // ── Progressive-disclosure UI state ──────────────────────────────
    pub picker_open: bool,
    /// When `Some(idx)`, picked request inserts right at `idx`.
    pub picker_insert_at: Option<usize>,
    /// When `Some(idx)`, picked request replaces step `idx`'s target.
    pub picker_replace_step: Option<usize>,
    /// Resizable right-hand panel width (Run panel / Step Inspector).
    pub panel_width: f32,
    pub picker_search: String,
    /// Technical non-request steps in the picker folded by default.
    pub picker_more_open: bool,
    /// Expanded folder keys inside the Flows request tree picker.
    pub picker_expanded_folders: std::collections::HashSet<String>,
    /// Expanded folder keys inside the Load Test request tree checklist.
    pub load_expanded_folders: std::collections::HashSet<String>,
    /// Advanced step options inside Inspector folded by default.
    pub inspector_advanced_open: bool,
    /// Whether Productivity panel has a local chain worth migrating.
    pub has_productivity_chain: bool,
    pub delete_confirm_open: bool,
    pub delete_target_stem: Option<String>,
    pub load_confirm_open: bool,
    pub load_summary: Option<String>,
    pub result_stale: bool,
    pub history_open: bool,
    pub export_menu_open: bool,
    /// Selected step card index (also opens the right Step Inspector).
    pub selected_step: Option<usize>,
    /// Legacy alias kept so existing helpers compile seamlessly.
    pub detail_step: Option<usize>,
    pub inspector_open: bool,
    pub inspector_tab: InspectorTab,
    /// Optional variable name highlighted across producer/consumer cards.
    pub highlight_var: Option<String>,
    pub example_preview: Option<Vec<String>>,
    /// Which matched example preview entries are checked to include.
    pub example_preview_checked: Vec<bool>,
    pub target_label: String,
    pub target_is_local: bool,
    /// Names (never values) of variables inherited from active env & collection.
    pub env_var_names: Vec<String>,
    pub autosave_note: Option<String>,
    /// Flow Simulation advanced options collapsed by default for beginners.
    pub flow_advanced_open: bool,
    pub flow_stop_on_failure: bool,
    /// Fine-grained Load settings collapsed by default.
    pub load_advanced_open: bool,
    pub executor: ExecutorKind,
    pub total_iterations_text: String,
    pub abort_error_text: String,
    pub request_timeout_text: String,
    pub max_users_text: String,
    pub max_duration_text: String,
    pub max_requests_text: String,
    /// Load threshold inputs collapsed behind a clean summary line by default.
    pub threshold_editor_open: bool,
    pub threshold_error_text: String,
    pub threshold_p95_text: String,
    pub threshold_p99_text: String,
    pub threshold_rps_text: String,
    pub series_visible: [bool; 4],
    pub expanded_result_step: Option<String>,
    pub history_filter_current: bool,
    pub history_compare_selected: Vec<usize>,
    /// Search box inside the Load Test request checklist.
    pub load_search: String,
    /// Focused chart series index (`None` = all overlaid scaled to peak).
    pub chart_focus: Option<usize>,
    /// Resizable Load Test left configuration pane width.
    pub load_panel_width: f32,
    /// Collapse the Load Test left pane so the live telemetry fills 100% width.
    pub load_panel_collapsed: bool,
    /// Chart sliding time window in seconds (`0` = All, `30` = last 30s, `60` = last 60s).
    pub load_window_secs: u64,
    /// Request label focused in Load Test dashboard (`None` = All requests).
    pub load_scope_step: Option<String>,
    /// Load Test chart metric (`0` = Users, `1` = Req/s, `2` = p95 latency, `3` = Error %).
    pub load_chart_metric: usize,
    /// Right edge of the panned chart viewport in ms (`None` = follow live / latest edge).
    pub load_chart_pan_ms: Option<u64>,
    /// Step label whose full detail modal dialog is currently open in Load Test.
    pub load_step_dialog: Option<String>,
    /// Whether the Load Test "Add request" modal dialog is open.
    pub load_add_dialog_open: bool,
    /// Response filter in the step detail dialog (`0` = All, `1` = Success, `2` = Failed).
    pub load_response_filter: u8,
    /// Optional HTTP status filter in the step detail dialog (`"200"`, `"401"`, `"ERR"`).
    pub load_status_filter: Option<String>,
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
            step_drafts: Vec::new(),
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
            diagnostics: Vec::new(),
            note: None,
            running: false,
            control: RunControl::new(),
            live: Arc::new(Mutex::new(None)),
            report: None,
            history,
            generation: 0,
            picker_open: false,
            picker_insert_at: None,
            picker_replace_step: None,
            panel_width: 384.0,
            picker_search: String::new(),
            picker_more_open: false,
            picker_expanded_folders: std::collections::HashSet::new(),
            load_expanded_folders: std::collections::HashSet::new(),
            inspector_advanced_open: false,
            has_productivity_chain: false,
            delete_confirm_open: false,
            delete_target_stem: None,
            load_confirm_open: false,
            load_summary: None,
            result_stale: false,
            history_open: false,
            export_menu_open: false,
            selected_step: None,
            detail_step: None,
            inspector_open: false,
            inspector_tab: InspectorTab::Main,
            highlight_var: None,
            example_preview: None,
            example_preview_checked: Vec::new(),
            target_label: String::new(),
            target_is_local: true,
            env_var_names: Vec::new(),
            autosave_note: None,
            flow_advanced_open: false,
            flow_stop_on_failure: true,
            load_advanced_open: false,
            executor: ExecutorKind::RampingVus,
            total_iterations_text: String::new(),
            abort_error_text: String::new(),
            request_timeout_text: String::new(),
            max_users_text: "200".to_owned(),
            max_duration_text: "10m".to_owned(),
            max_requests_text: "100000".to_owned(),
            threshold_editor_open: false,
            threshold_error_text: String::new(),
            threshold_p95_text: String::new(),
            threshold_p99_text: String::new(),
            threshold_rps_text: String::new(),
            series_visible: [true; 4],
            expanded_result_step: None,
            history_filter_current: false,
            history_compare_selected: Vec::new(),
            load_search: String::new(),
            chart_focus: None,
            load_panel_width: 344.0,
            load_panel_collapsed: false,
            load_window_secs: 30,
            load_scope_step: None,
            load_chart_metric: 2,
            load_chart_pan_ms: None,
            load_step_dialog: None,
            load_add_dialog_open: false,
            load_response_filter: 0,
            load_status_filter: None,
        };
    if let Some(first) = state
            .scenarios
            .iter()
            .find(|file| file.mode == state.mode)
            .map(|file| file.stem.clone())
        {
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
                        .map_or_else(String::new, format_duration),
                    ramp_text: if scenario.simulation.ramp_up.is_zero() {
                        String::new()
                    } else {
                        format_duration(scenario.simulation.ramp_up)
                    },
                    think_text: if scenario.simulation.think_time.is_zero() {
                        String::new()
                    } else {
                        format_duration(scenario.simulation.think_time.max)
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
                self.sync_step_drafts();
                self.sync_details();
                self.selected = Some(stem);
                self.dirty = false;
                self.note = None;
                self.picker_open = false;
                self.picker_insert_at = None;
                self.picker_replace_step = None;
                self.picker_search.clear();
                self.delete_confirm_open = false;
                self.delete_target_stem = None;
                self.load_confirm_open = false;
                self.load_summary = None;
                self.history_open = false;
                self.export_menu_open = false;
                self.selected_step = None;
                self.detail_step = None;
                self.inspector_open = false;
                self.inspector_tab = InspectorTab::Main;
                self.highlight_var = None;
                self.example_preview = None;
                self.example_preview_checked.clear();
                self.report = None;
                self.result_stale = false;
                self.autosave_note = None;
                self.expanded_result_step = None;
                self.load_scope_step = None;
                self.load_chart_pan_ms = None;
                self.load_step_dialog = None;
                self.load_add_dialog_open = false;
                self.load_response_filter = 0;
                self.load_status_filter = None;
                self.sync_threshold_texts_from_draft();
                self.sync_load_advanced_from_draft();
                self.sync_flow_stop_from_draft();
                self.revalidate();
            }
            Err(why) => {
                self.note = Some(why);
            }
        }
    }

    pub fn sync_step_drafts(&mut self) {
        self.step_drafts = self
            .draft
            .steps
            .iter()
            .map(StepEditorDraft::from_step)
            .collect();
    }

    pub fn ensure_step_draft(&mut self, index: usize) {
        if self.step_drafts.len() != self.draft.steps.len() {
            self.sync_step_drafts();
        }
        if index < self.draft.steps.len() && self.step_drafts.len() <= index {
            self.step_drafts
                .push(StepEditorDraft::from_step(&self.draft.steps[index]));
        }
    }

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
        if self.step_drafts.len() != self.draft.steps.len() {
            self.sync_step_drafts();
        }
        let stems: Vec<String> = self
            .scenarios
            .iter()
            .map(|file| file.stem.clone())
            .collect();
        self.validation = self.draft.validate(&self.request_paths, &stems);
        self.validation.extend(self.panel_errors());
        self.diagnostics = self.draft.flow_diagnostics(&[]);
    }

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
        if !self.threshold_error_text.trim().is_empty() {
            let raw = self.threshold_error_text.trim().trim_end_matches('%').trim();
            match raw.parse::<f64>() {
                Ok(v) if (0.0..=100.0).contains(&v) => {}
                _ => errors.push(t!("scenario.error_threshold_error").into_owned()),
            }
        }
        for (text, key) in [
            (&self.threshold_p95_text, "scenario.error_threshold_p95"),
            (&self.threshold_p99_text, "scenario.error_threshold_p99"),
        ] {
            if !text.trim().is_empty() && parse_duration(text.trim()).is_err() {
                errors.push(t!(key).into_owned());
            }
        }
        if !self.threshold_rps_text.trim().is_empty() {
            match self.threshold_rps_text.trim().parse::<f64>() {
                Ok(v) if v.is_finite() && v > 0.0 => {}
                _ => errors.push(t!("scenario.error_threshold_rps").into_owned()),
            }
        }
        errors
    }

    pub fn sync_threshold_texts_from_draft(&mut self) {
        let th = &self.draft.simulation.thresholds;
        self.threshold_error_text = th.error_rate_max.map_or_else(String::new, |p| {
            if p.0.fract() == 0.0 {
                format!("{}", p.0 as i64)
            } else {
                format!("{}", p.0)
            }
        });
        self.threshold_p95_text = th.p95_max.map_or_else(String::new, format_duration);
        self.threshold_p99_text = th.p99_max.map_or_else(String::new, format_duration);
        self.threshold_rps_text = th.throughput_min.map_or_else(String::new, |v| {
            if v.fract() == 0.0 {
                format!("{}", v as i64)
            } else {
                format!("{v}")
            }
        });
    }

    pub fn apply_thresholds_to_draft(&mut self) {
        let th = &mut self.draft.simulation.thresholds;
        th.error_rate_max = if self.threshold_error_text.trim().is_empty() {
            None
        } else {
            self.threshold_error_text
                .trim()
                .trim_end_matches('%')
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| (0.0..=100.0).contains(v))
                .map(Percent)
                .or(th.error_rate_max)
        };
        th.p95_max = if self.threshold_p95_text.trim().is_empty() {
            None
        } else {
            parse_duration(self.threshold_p95_text.trim())
                .ok()
                .or(th.p95_max)
        };
        th.p99_max = if self.threshold_p99_text.trim().is_empty() {
            None
        } else {
            parse_duration(self.threshold_p99_text.trim())
                .ok()
                .or(th.p99_max)
        };
        th.throughput_min = if self.threshold_rps_text.trim().is_empty() {
            None
        } else {
            self.threshold_rps_text
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0)
                .or(th.throughput_min)
        };
    }

    pub fn sync_load_advanced_from_draft(&mut self) {
        let sim = &self.draft.simulation;
        self.executor = sim.executor;
        self.total_iterations_text = sim
            .total_iterations
            .map_or_else(String::new, |n| n.to_string());
        self.abort_error_text = sim.abort_on_error_rate.map_or_else(String::new, |p| {
            if p.0.fract() == 0.0 {
                format!("{}", p.0 as i64)
            } else {
                format!("{}", p.0)
            }
        });
        self.request_timeout_text = sim
            .limits
            .request_timeout
            .map_or_else(String::new, format_duration);
        self.max_users_text = sim.limits.max_users.to_string();
        self.max_duration_text = format_duration(sim.limits.max_duration);
        self.max_requests_text = sim.limits.max_requests.to_string();
    }

    pub fn apply_load_advanced_to_draft(&mut self) {
        let sim = &mut self.draft.simulation;
        sim.executor = self.executor;
        sim.total_iterations = if self.total_iterations_text.trim().is_empty() {
            None
        } else {
            self.total_iterations_text
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| *n >= 1)
                .or(sim.total_iterations)
        };
        sim.abort_on_error_rate = if self.abort_error_text.trim().is_empty() {
            None
        } else {
            self.abort_error_text
                .trim()
                .trim_end_matches('%')
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| (0.0..=100.0).contains(v))
                .map(Percent)
                .or(sim.abort_on_error_rate)
        };
        sim.limits.request_timeout = if self.request_timeout_text.trim().is_empty() {
            None
        } else {
            parse_duration(self.request_timeout_text.trim())
                .ok()
                .or(sim.limits.request_timeout)
        };
        if let Ok(u) = self.max_users_text.trim().parse::<u32>()
            && u >= 1
        {
            sim.limits.max_users = u.min(1000);
        }
        if let Ok(d) = parse_duration(self.max_duration_text.trim())
            && !d.is_zero()
        {
            sim.limits.max_duration = d;
        }
        if let Ok(r) = self.max_requests_text.trim().parse::<u64>()
            && r >= 1
        {
            sim.limits.max_requests = r;
        }
    }

    pub fn sync_flow_stop_from_draft(&mut self) {
        let enabled: Vec<_> = self.draft.steps.iter().filter(|s| s.enabled).collect();
        self.flow_stop_on_failure = enabled.is_empty()
            || !enabled
                .iter()
                .all(|s| s.on_failure == Some(OnFailure::Continue));
    }

    /// Variables produced by enabled steps strictly before `index`,
    /// with the producer step's display name for beginner-friendly chips.
    pub fn produced_vars_with_source(&self, index: usize) -> Vec<(String, String)> {
        let mut vars = Vec::new();
        for earlier in self.draft.steps.iter().take(index) {
            if !earlier.enabled {
                continue;
            }
            let src = earlier.label();
            for key in earlier.set.keys() {
                if !vars.iter().any(|(v, _)| v == key) {
                    vars.push((key.clone(), src.clone()));
                }
            }
            for extract in &earlier.extract {
                if !extract.var.trim().is_empty()
                    && !vars.iter().any(|(v, _)| v == &extract.var)
                {
                    vars.push((extract.var.clone(), src.clone()));
                }
            }
        }
        vars
    }

    pub fn flow_variables(&self) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        for (index, step) in self.draft.steps.iter().enumerate() {
            if !step.enabled {
                continue;
            }
            for key in step.set.keys() {
                if !out.iter().any(|(name, _)| name == key) {
                    out.push((key.clone(), index));
                }
            }
            for extract in &step.extract {
                if !extract.var.trim().is_empty()
                    && !out.iter().any(|(name, _)| name == &extract.var)
                {
                    out.push((extract.var.clone(), index));
                }
            }
        }
        out
    }

    pub fn step_issues(&self, index: usize) -> Vec<&str> {
        let prefix = format!("steps[{}]", index + 1);
        self.validation
            .iter()
            .filter(|msg| msg.starts_with(&prefix))
            .map(String::as_str)
            .collect()
    }

    /// Most recent recorded result for `step` (if a report is present).
    pub fn last_step_result(&self, step: &Step) -> Option<&StepResult> {
        let label = step.label();
        self.report
            .as_ref()
            .and_then(|report| report.results.iter().rev().find(|r| r.step == label))
    }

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

    pub fn mark_edited(&mut self) {
        self.dirty = true;
        if self.report.is_some() {
            self.result_stale = true;
        }
    }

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

    pub fn requests_per_round(&self) -> u64 {
        self.draft
            .steps
            .iter()
            .filter(|step| step.enabled && step.request.is_some())
            .count() as u64
    }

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
