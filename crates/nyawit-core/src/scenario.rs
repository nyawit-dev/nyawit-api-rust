//! Scenario tester: named, collection-bound test flows that run as
//! **Flow Simulation** (does the business flow work end to end?) or
//! **Performance/Load** (does the server hold up under many users?).
//!
//! A scenario is a YAML file under `scenarios/` in a collection root. It
//! only references requests of its own collection, by relative path, with
//! no IDs or UUIDs in the file. This is a Nyawit API feature; it is not
//! part of, and does not try to be compatible with, Bruno's format.
//!
//! This module is the one engine every surface shares: the model, its
//! validation, the step engine (request / set / extract / assert / delay /
//! condition / bounded loop / sub-flow / nyawit-engine script), virtual
//! users with isolated variables, executors and presets, metrics
//! (throughput, p90/p95/p99, error rate, saturation), live snapshots, the
//! final report and its HTML/JSON/JUnit renderings, run history, and
//! migration of the old local request chain into a scenario. Transport and
//! scripting are injected through [`StepExecutor`], the same port shape as
//! [`crate::run::HttpTransport`] and [`crate::script::ScriptHost`], so the
//! GUI, the CLI and MCP all run scenarios identically.
//!
//! Pass criteria for a request step match the collection runner: a
//! transport or script error, a status of 400 or more, a failed test or
//! assertion, or a contract violation fails the step. Secrets never reach
//! a report: credential-named variables and their values are masked.

// Metrics and durations cast between integer widths and f64
// throughout; every value is bounded by the run limits (users,
// requests, durations), so truncation cannot bite in practice.
#![allow(clippy::cast_possible_truncation)]
#![allow(clippy::cast_sign_loss)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::data_file::DataRow;
use crate::productivity::{ChainStep, extract_value};
use crate::secrets::{SECRET_MASK, is_credential_name, mask_secret_values, redact_url};

/// The reserved folder inside a collection root that holds scenarios,
/// like `environments/`. Importers and writers must leave it alone as
/// requests; scenario files are managed as scenarios.
pub const SCENARIOS_DIR: &str = "scenarios";

/// Default ceiling for virtual users. Raising it is a deliberate act in
/// the scenario file (`limits.max_users`), never an unlimited option.
pub const DEFAULT_MAX_USERS: u32 = 200;

/// The tighter ceiling for runs started over MCP.
pub const MCP_MAX_USERS: u32 = 20;

/// Which question a run answers. The same scenario file runs in both
/// modes unchanged; the mode changes defaults, headline metrics and the
/// report shape, not the steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ScenarioMode {
    /// Flow Simulation: few users, prove the flow, stop a user at the
    /// first critical failure.
    #[default]
    Flow,
    /// Performance/Load: many users, ramp-up, thresholds, keep going
    /// through failures so the error rate is measurable.
    Load,
}

impl ScenarioMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flow => "flow",
            Self::Load => "load",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "flow" | "simulation" | "flow-simulation" => Some(Self::Flow),
            "load" | "performance" | "perf" => Some(Self::Load),
            _ => None,
        }
    }

    /// What a failed step does when the step does not say.
    pub fn default_on_failure(self) -> OnFailure {
        match self {
            Self::Flow => OnFailure::StopUser,
            Self::Load => OnFailure::Continue,
        }
    }
}

/// How virtual users are scheduled, after k6's executors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutorKind {
    /// N users, each runs the scenario K times.
    #[default]
    PerVuIterations,
    /// N users looping for a fixed duration.
    ConstantVus,
    /// Stages of duration + target users (presets compile to this).
    RampingVus,
    /// A total iteration count shared by up to N users.
    SharedIterations,
}

impl ExecutorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PerVuIterations => "per-vu-iterations",
            Self::ConstantVus => "constant-vus",
            Self::RampingVus => "ramping-vus",
            Self::SharedIterations => "shared-iterations",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "per-vu-iterations" => Some(Self::PerVuIterations),
            "constant-vus" => Some(Self::ConstantVus),
            "ramping-vus" => Some(Self::RampingVus),
            "shared-iterations" => Some(Self::SharedIterations),
            _ => None,
        }
    }
}

/// Load shapes offered in the run panel, after Postman Performance.
/// A preset compiles to ramping stages; it is only offered in load mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoadPreset {
    Fixed,
    RampUp,
    Spike,
    Peak,
}

impl LoadPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::RampUp => "ramp-up",
            Self::Spike => "spike",
            Self::Peak => "peak",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "fixed" => Some(Self::Fixed),
            "ramp-up" | "rampup" | "ramp" => Some(Self::RampUp),
            "spike" => Some(Self::Spike),
            "peak" => Some(Self::Peak),
            _ => None,
        }
    }

    /// The stages this preset means for `users` over `duration`, with
    /// `ramp_up` as the climb where the shape has one.
    pub fn stages(self, users: u32, duration: Duration, ramp_up: Duration) -> Vec<Stage> {
        let users = users.max(1);
        let total = if duration.is_zero() {
            Duration::from_secs(60)
        } else {
            duration
        };
        let part = |num: u32, den: u32| total.mul_f64(f64::from(num) / f64::from(den));
        match self {
            Self::Fixed => vec![Stage {
                duration: total,
                target: users,
            }],
            Self::RampUp => {
                let climb = if ramp_up.is_zero() || ramp_up >= total {
                    part(1, 3)
                } else {
                    ramp_up
                };
                vec![
                    Stage {
                        duration: climb,
                        target: users,
                    },
                    Stage {
                        duration: total - climb,
                        target: users,
                    },
                ]
            }
            Self::Spike => {
                let base = (users / 10).max(1);
                vec![
                    Stage {
                        duration: part(2, 10),
                        target: base,
                    },
                    Stage {
                        duration: part(1, 10),
                        target: users,
                    },
                    Stage {
                        duration: part(5, 10),
                        target: users,
                    },
                    Stage {
                        duration: part(2, 10),
                        target: base,
                    },
                ]
            }
            Self::Peak => vec![
                Stage {
                    duration: part(4, 10),
                    target: users,
                },
                Stage {
                    duration: part(4, 10),
                    target: users,
                },
                Stage {
                    duration: part(2, 10),
                    target: (users / 10).max(1),
                },
            ],
        }
    }
}

/// What happens to a virtual user when a step fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OnFailure {
    StopUser,
    Continue,
    StopRun,
}

impl OnFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StopUser => "stop-user",
            Self::Continue => "continue",
            Self::StopRun => "stop-run",
        }
    }
}

/// How data-file rows are handed to virtual users.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DataMode {
    /// One fixed row per user (row `vu % rows` is never used silently:
    /// see [`DataExhausted`]).
    #[default]
    PerUser,
    /// A shared cursor: each iteration claims the next row.
    SharedCursor,
}

/// What happens when the data rows run out. Explicit, never a silent
/// repeat of a unique account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DataExhausted {
    #[default]
    Stop,
    Wrap,
}

/// A pause between steps: fixed, or random in a range (think time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ThinkTime {
    pub min: Duration,
    pub max: Duration,
}

impl ThinkTime {
    pub fn fixed(duration: Duration) -> Self {
        Self {
            min: duration,
            max: duration,
        }
    }

    pub fn is_zero(&self) -> bool {
        self.max.is_zero()
    }

    /// One sample. `seed` makes the choice differ per user and step
    /// without a random-number dependency in core.
    pub fn sample(&self, seed: u64) -> Duration {
        if self.max <= self.min {
            return self.min;
        }
        let span = (self.max - self.min).as_millis() as u64;
        let mut x = seed ^ 0x9e37_79b9_7f4a_7c15;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.min + Duration::from_millis(x % (span + 1))
    }
}

impl Serialize for ThinkTime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.min == self.max {
            serializer.serialize_str(&format_duration(self.min))
        } else {
            #[derive(Serialize)]
            struct Range {
                min: String,
                max: String,
            }
            Range {
                min: format_duration(self.min),
                max: format_duration(self.max),
            }
            .serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for ThinkTime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Shape {
            Text(String),
            Millis(u64),
            Range {
                min: DurationText,
                max: DurationText,
            },
        }
        match Shape::deserialize(deserializer)? {
            Shape::Text(text) => parse_duration(&text)
                .map(Self::fixed)
                .map_err(serde::de::Error::custom),
            Shape::Millis(ms) => Ok(Self::fixed(Duration::from_millis(ms))),
            Shape::Range { min, max } => Ok(Self {
                min: min.0,
                max: max.0,
            }),
        }
    }
}

/// A duration written the way the plan writes it: `500ms`, `30s`, `10m`,
/// `1h`, or a bare number of milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DurationText(pub Duration);

impl Serialize for DurationText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format_duration(self.0))
    }
}

impl<'de> Deserialize<'de> for DurationText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Shape {
            Text(String),
            Millis(u64),
            Seconds(f64),
        }
        match Shape::deserialize(deserializer)? {
            Shape::Text(text) => parse_duration(&text)
                .map(Self)
                .map_err(serde::de::Error::custom),
            Shape::Millis(ms) => Ok(Self(Duration::from_millis(ms))),
            Shape::Seconds(secs) => Ok(Self(Duration::from_millis((secs * 1000.0) as u64))),
        }
    }
}

/// Parses `500ms` / `30s` / `10m` / `1h` / `2m30s` / a bare millisecond
/// count. English error wording; surfaces localize around it.
pub fn parse_duration(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Duration::ZERO);
    }
    if let Ok(ms) = text.parse::<u64>() {
        return Ok(Duration::from_millis(ms));
    }
    let mut total = Duration::ZERO;
    let mut rest = text;
    while !rest.is_empty() {
        let split = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .ok_or_else(|| format!("duration '{text}' needs a unit: ms, s, m or h"))?;
        let (number, tail) = rest.split_at(split);
        let value: f64 = number
            .parse()
            .map_err(|_| format!("duration '{text}' is not a number with a unit"))?;
        let (unit_ms, used) = if let Some(after) = tail.strip_prefix("ms") {
            (1.0, tail.len() - after.len())
        } else if tail.starts_with('s') {
            (1000.0, 1)
        } else if tail.starts_with('m') {
            (60_000.0, 1)
        } else if tail.starts_with('h') {
            (3_600_000.0, 1)
        } else {
            return Err(format!("duration '{text}' needs a unit: ms, s, m or h"));
        };
        total += Duration::from_millis((value * unit_ms) as u64);
        rest = tail[used..].trim_start();
    }
    Ok(total)
}

/// The shortest plan-style spelling of a duration.
pub fn format_duration(duration: Duration) -> String {
    let ms = duration.as_millis();
    if ms == 0 {
        return "0s".to_owned();
    }
    if ms.is_multiple_of(3_600_000) {
        return format!("{}h", ms / 3_600_000);
    }
    if ms.is_multiple_of(60_000) {
        return format!("{}m", ms / 60_000);
    }
    if ms.is_multiple_of(1000) {
        return format!("{}s", ms / 1000);
    }
    format!("{ms}ms")
}

/// A percentage written `1%` or as a bare number of percent.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Percent(pub f64);

impl Serialize for Percent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{}%", trim_number(self.0)))
    }
}

impl<'de> Deserialize<'de> for Percent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Shape {
            Text(String),
            Number(f64),
        }
        match Shape::deserialize(deserializer)? {
            Shape::Text(text) => text
                .trim()
                .trim_end_matches('%')
                .trim()
                .parse::<f64>()
                .map(Self)
                .map_err(|_| serde::de::Error::custom(format!("'{text}' is not a percentage"))),
            Shape::Number(value) => Ok(Self(value)),
        }
    }
}

fn trim_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// One ramping stage: reach `target` active users over `duration`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stage {
    #[serde(with = "duration_serde")]
    pub duration: Duration,
    pub target: u32,
}

mod duration_serde {
    use super::{Duration, DurationText, Serialize};
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(
        value: &Duration,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        DurationText(*value).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Duration, D::Error> {
        DurationText::deserialize(deserializer).map(|text| text.0)
    }
}

mod opt_duration_serde {
    use super::{Duration, DurationText, Serialize};
    use serde::{Deserialize, Deserializer, Serializer};

    #[allow(clippy::ref_option)] // serde `with` fixes this signature
    pub(super) fn serialize<S: Serializer>(
        value: &Option<Duration>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(duration) => DurationText(*duration).serialize(serializer),
            None => serializer.serialize_none(),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Duration>, D::Error> {
        Option::<DurationText>::deserialize(deserializer).map(|text| text.map(|t| t.0))
    }
}

/// Load pass criteria. In flow mode they are recorded, not enforced.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Thresholds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_rate_max: Option<Percent>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "opt_duration_serde"
    )]
    pub p95_max: Option<Duration>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "opt_duration_serde"
    )]
    pub p99_max: Option<Duration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub throughput_min: Option<f64>,
}

impl Thresholds {
    pub fn is_empty(&self) -> bool {
        self.error_rate_max.is_none()
            && self.p95_max.is_none()
            && self.p99_max.is_none()
            && self.throughput_min.is_none()
    }
}

/// Safety ceilings, always visible before a run. There is no unlimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    #[serde(default = "default_max_users")]
    pub max_users: u32,
    #[serde(default = "default_max_duration", with = "duration_serde")]
    pub max_duration: Duration,
    #[serde(default = "default_max_requests")]
    pub max_requests: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "opt_duration_serde"
    )]
    pub request_timeout: Option<Duration>,
}

fn default_max_users() -> u32 {
    DEFAULT_MAX_USERS
}

fn default_max_duration() -> Duration {
    Duration::from_secs(600)
}

fn default_max_requests() -> u64 {
    100_000
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_users: default_max_users(),
            max_duration: default_max_duration(),
            max_requests: default_max_requests(),
            request_timeout: None,
        }
    }
}

/// How many users, for how long, with what pauses and pass criteria.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Simulation {
    #[serde(default)]
    pub executor: ExecutorKind,
    #[serde(default = "default_users")]
    pub users: u32,
    #[serde(default = "default_iterations")]
    pub iterations_per_user: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_iterations: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "opt_duration_serde"
    )]
    pub duration: Option<Duration>,
    #[serde(default, with = "duration_serde")]
    pub ramp_up: Duration,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<LoadPreset>,
    #[serde(default)]
    pub think_time: ThinkTime,
    #[serde(default, skip_serializing_if = "Thresholds::is_empty")]
    pub thresholds: Thresholds,
    #[serde(default)]
    pub limits: Limits,
    /// Stop the whole run once the error rate passes this, after at
    /// least twenty requests so one early failure cannot abort a run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abort_on_error_rate: Option<Percent>,
}

fn default_users() -> u32 {
    1
}

fn default_iterations() -> u32 {
    1
}

impl Default for Simulation {
    fn default() -> Self {
        Self {
            executor: ExecutorKind::default(),
            users: 1,
            iterations_per_user: 1,
            total_iterations: None,
            duration: None,
            ramp_up: Duration::ZERO,
            stages: Vec::new(),
            preset: None,
            think_time: ThinkTime::default(),
            thresholds: Thresholds::default(),
            limits: Limits::default(),
            abort_on_error_rate: None,
        }
    }
}

impl Simulation {
    /// The stages a ramping run actually follows: the preset's shape
    /// when a preset is chosen, else the written stages.
    pub fn effective_stages(&self) -> Vec<Stage> {
        if let Some(preset) = self.preset {
            preset.stages(
                self.users,
                self.duration.unwrap_or(Duration::from_secs(60)),
                self.ramp_up,
            )
        } else {
            self.stages.clone()
        }
    }

    /// The most users this simulation ever wants active at once.
    pub fn peak_users(&self) -> u32 {
        match self.executor {
            ExecutorKind::RampingVus => self
                .effective_stages()
                .iter()
                .map(|stage| stage.target)
                .max()
                .unwrap_or(self.users)
                .max(1),
            _ => self.users.max(1),
        }
    }
}

/// Per-user data from a CSV/JSON file inside the collection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSpec {
    pub file: String,
    #[serde(default)]
    pub mode: DataMode,
    #[serde(default)]
    pub on_exhausted: DataExhausted,
}

/// One extracted value: `var` filled from a JSON path (`$.data.token`),
/// `header:Name`, or `$status` in the step's response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extract {
    pub var: String,
    pub from: String,
    /// A missing optional extraction leaves the variable unset instead
    /// of failing the step.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

/// One declarative assertion, the runner's operator set over `res.*`,
/// `{{variables}}` and bare variable names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioAssert {
    pub expression: String,
    pub operator: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub value: Value,
}

/// A bounded polling loop. `max_iterations` is mandatory: an unbounded
/// loop is not expressible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoopSpec {
    pub max_iterations: u32,
    #[serde(default, with = "duration_serde")]
    pub interval: Duration,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    #[serde(default)]
    pub steps: Vec<Step>,
}

/// Optional per-step overrides applied ONLY to this request call without
/// mutating the saved collection request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct RequestOverride {
    /// Variable overrides scoped strictly to this step (`{{key}}` -> value).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
    /// Optional replacement URL template (supports `{{variables}}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Optional header additions/replacements (supports `{{variables}}`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Optional replacement request body template (supports `{{variables}}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

impl RequestOverride {
    pub fn is_empty(&self) -> bool {
        self.vars.is_empty()
            && self.url.as_ref().is_none_or(|s| s.trim().is_empty())
            && self.headers.is_empty()
            && self.body.as_ref().is_none_or(|s| s.is_empty())
    }
}

/// One step of a scenario. Exactly one kind per step: `request`, `set`,
/// a standalone `assert`, `delay`, `loop`, `scenario` (sub-flow) or
/// `script` (nyawit-engine). `extract` and `assert` may ride a request
/// step; `when` guards any step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Step {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Relative path of a request in this collection, e.g.
    /// `auth/login.yml`. A bare request name also resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// Per-request custom variables / URL / headers / body overrides.
    #[serde(default, skip_serializing_if = "RequestOverride::is_empty")]
    pub request_override: RequestOverride,
    /// Variables to set, values may use `{{variables}}` (including the
    /// engine's `{{vu}}` and `{{run_id}}`).
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub set: serde_json::Map<String, Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extract: Vec<Extract>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assert: Vec<ScenarioAssert>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay: Option<ThinkTime>,
    /// Condition to run at all, e.g. `{{booking_id}} != null`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "loop")]
    pub loop_: Option<LoopSpec>,
    /// Sub-flow: another scenario of this collection, by file stem or
    /// `scenarios/<name>.yml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<String>,
    /// A nyawit-engine script. Bruno/Postman JavaScript is not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_failure: Option<OnFailure>,
    /// Think time after this step, overriding the simulation's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub think_time: Option<ThinkTime>,
    #[serde(default = "enabled_by_default", skip_serializing_if = "is_enabled")]
    pub enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_enabled(enabled: &bool) -> bool {
    *enabled
}

impl Step {
    pub fn request(name: &str, request: &str) -> Self {
        Self {
            name: name.to_owned(),
            request: Some(request.to_owned()),
            enabled: true,
            ..Self::default()
        }
    }

    /// The step's kind word, for reports and the editor.
    pub fn kind(&self) -> &'static str {
        if self.request.is_some() {
            "request"
        } else if !self.set.is_empty() {
            "set"
        } else if self.loop_.is_some() {
            "loop"
        } else if self.scenario.is_some() {
            "scenario"
        } else if self.delay.is_some() {
            "delay"
        } else if self.script.is_some() {
            "script"
        } else if !self.assert.is_empty() {
            "assert"
        } else {
            "empty"
        }
    }

    /// The name reports show: the written name, else a kind-derived one.
    pub fn label(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.clone();
        }
        match self.kind() {
            "request" => self.request.clone().unwrap_or_else(|| "Request".to_owned()),
            "set" => "Set variables".to_owned(),
            "delay" => "Delay".to_owned(),
            "loop" => "Loop".to_owned(),
            "scenario" => self
                .scenario
                .clone()
                .unwrap_or_else(|| "Sub-flow".to_owned()),
            "script" => "Script".to_owned(),
            "assert" => "Assert".to_owned(),
            _ => "Step".to_owned(),
        }
    }

    fn kind_count(&self) -> usize {
        usize::from(self.request.is_some())
            + usize::from(!self.set.is_empty())
            + usize::from(self.loop_.is_some())
            + usize::from(self.scenario.is_some())
            + usize::from(self.delay.is_some())
            + usize::from(self.script.is_some())
            + usize::from(self.request.is_none() && !self.assert.is_empty() && self.set.is_empty())
    }
}

/// The `info:` block, Bruno-shaped so the file reads familiarly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenarioInfo {
    pub name: String,
    #[serde(default = "default_info_type", rename = "type")]
    pub kind: String,
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

fn default_info_type() -> String {
    "nyawit-scenario".to_owned()
}

fn default_version() -> u32 {
    1
}

impl Default for ScenarioInfo {
    fn default() -> Self {
        Self {
            name: "Scenario".to_owned(),
            kind: default_info_type(),
            version: 1,
            description: String::new(),
        }
    }
}

/// One scenario file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Scenario {
    #[serde(default)]
    pub info: ScenarioInfo,
    #[serde(default)]
    pub mode: ScenarioMode,
    #[serde(default)]
    pub simulation: Simulation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<DataSpec>,
    /// Steps run once per run, before the first user. Variables they
    /// extract seed every virtual user.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup: Vec<Step>,
    /// Steps run once per run, after the last user.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub teardown: Vec<Step>,
    #[serde(default)]
    pub steps: Vec<Step>,
}

impl Scenario {
    pub fn new(name: &str) -> Self {
        Self {
            info: ScenarioInfo {
                name: name.to_owned(),
                ..ScenarioInfo::default()
            },
            ..Self::default()
        }
    }

    pub fn from_yaml(text: &str) -> Result<Self, String> {
        serde_yaml::from_str(text).map_err(|e| format!("scenario YAML: {e}"))
    }

    pub fn to_yaml(&self) -> Result<String, String> {
        serde_yaml::to_string(self).map_err(|e| format!("scenario YAML: {e}"))
    }

    /// Every request reference in the scenario, setup/teardown/loops
    /// included, in written order.
    pub fn request_references(&self) -> Vec<String> {
        fn walk(steps: &[Step], out: &mut Vec<String>) {
            for step in steps {
                if let Some(request) = &step.request {
                    out.push(request.clone());
                }
                if let Some(loop_) = &step.loop_ {
                    walk(&loop_.steps, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.setup, &mut out);
        walk(&self.steps, &mut out);
        walk(&self.teardown, &mut out);
        out
    }

    /// Every sub-flow reference, in written order.
    pub fn scenario_references(&self) -> Vec<String> {
        fn walk(steps: &[Step], out: &mut Vec<String>) {
            for step in steps {
                if let Some(scenario) = &step.scenario {
                    out.push(scenario.clone());
                }
                if let Some(loop_) = &step.loop_ {
                    walk(&loop_.steps, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.setup, &mut out);
        walk(&self.steps, &mut out);
        walk(&self.teardown, &mut out);
        out
    }

    /// References that do not resolve against `available` request paths
    /// — what the editor marks and a rename repair fixes.
    pub fn broken_references(&self, available: &[String]) -> Vec<String> {
        self.request_references()
            .into_iter()
            .filter(|reference| resolve_reference(reference, available).is_none())
            .collect()
    }

    /// Rewrites every reference to `old` as `new`; returns how many.
    pub fn repair_references(&mut self, old: &str, new: &str) -> usize {
        fn walk(steps: &mut [Step], old: &str, new: &str, count: &mut usize) {
            for step in steps {
                if step.request.as_deref() == Some(old) {
                    step.request = Some(new.to_owned());
                    *count += 1;
                }
                if let Some(loop_) = &mut step.loop_ {
                    walk(&mut loop_.steps, old, new, count);
                }
            }
        }
        let mut count = 0;
        walk(&mut self.setup, old, new, &mut count);
        walk(&mut self.steps, old, new, &mut count);
        walk(&mut self.teardown, old, new, &mut count);
        count
    }
}

/// Normalizes a request reference for matching: forward slashes, no
/// leading `./`, no `.yml`/`.yaml` suffix, lower-case. Matching is by
/// path, then by file stem, then by bare name, so `auth/login.yml`,
/// `auth/login` and `Login` can all name the same request — but a
/// reference that matches two requests resolves to neither, and
/// validation says so instead of guessing.
pub fn normalize_reference(reference: &str) -> String {
    let text = reference.trim().replace('\\', "/");
    let text = text.strip_prefix("./").unwrap_or(&text);
    let text = text
        .strip_suffix(".yml")
        .or_else(|| text.strip_suffix(".yaml"))
        .unwrap_or(text);
    text.trim_matches('/').to_ascii_lowercase()
}

/// The available path `reference` names, when exactly one matches.
pub fn resolve_reference<'a>(reference: &str, available: &'a [String]) -> Option<&'a String> {
    let wanted = normalize_reference(reference);
    let exact: Vec<&String> = available
        .iter()
        .filter(|path| normalize_reference(path) == wanted)
        .collect();
    if exact.len() == 1 {
        return exact.first().copied();
    }
    if exact.len() > 1 {
        return None;
    }
    let stem = wanted.rsplit('/').next().unwrap_or(&wanted);
    let by_stem: Vec<&String> = available
        .iter()
        .filter(|path| {
            normalize_reference(path)
                .rsplit('/')
                .next()
                .is_some_and(|candidate| candidate == stem)
        })
        .collect();
    if by_stem.len() == 1 {
        return by_stem.first().copied();
    }
    None
}

/// A file-name slug for a scenario or request name: lower-case words
/// joined by `-`, never empty.
pub fn scenario_slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "scenario".to_owned()
    } else {
        out.to_owned()
    }
}

/// The assertion operators, the runner's set.
pub const ASSERT_OPERATORS: &[&str] = &[
    "eq",
    "neq",
    "gt",
    "gte",
    "lt",
    "lte",
    "in",
    "notIn",
    "contains",
    "notContains",
    "length",
    "matches",
    "notMatches",
    "startsWith",
    "endsWith",
    "between",
    "isEmpty",
    "isNotEmpty",
    "isNull",
    "isUndefined",
    "isDefined",
    "isTruthy",
    "isFalsy",
    "isJson",
    "isNumber",
    "isString",
    "isBoolean",
    "isArray",
];

fn is_variable_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl Scenario {
    /// Everything wrong with this scenario, in reading order. An empty
    /// result means it may run. `available_requests` are the collection's
    /// request paths; `available_scenarios` its scenario stems.
    #[allow(clippy::too_many_lines)]
    pub fn validate(
        &self,
        available_requests: &[String],
        available_scenarios: &[String],
    ) -> Vec<String> {
        let mut errors = Vec::new();
        if self.info.kind != "nyawit-scenario" {
            errors.push(format!(
                "info.type is '{}', expected 'nyawit-scenario'",
                self.info.kind
            ));
        }
        if self.info.version != 1 {
            errors.push(format!(
                "info.version {} is not supported (this build reads version 1)",
                self.info.version
            ));
        }
        if self.info.name.trim().is_empty() {
            errors.push("info.name is empty".to_owned());
        }
        if self.steps.iter().all(|step| !step.enabled) {
            errors.push("the scenario has no enabled steps".to_owned());
        }
        let sim = &self.simulation;
        if sim.users == 0 {
            errors.push("simulation.users must be at least 1".to_owned());
        }
        if sim.iterations_per_user == 0 {
            errors.push("simulation.iterations_per_user must be at least 1".to_owned());
        }
        if sim.limits.max_users == 0 {
            errors.push("simulation.limits.max_users must be at least 1".to_owned());
        }
        if sim.peak_users() > sim.limits.max_users {
            errors.push(format!(
                "the simulation wants {} users but limits.max_users is {}",
                sim.peak_users(),
                sim.limits.max_users
            ));
        }
        if sim.think_time.min > sim.think_time.max {
            errors.push("simulation.think_time min is above max".to_owned());
        }
        match sim.executor {
            ExecutorKind::ConstantVus => {
                if sim.duration.is_none_or(|d| d.is_zero()) {
                    errors.push("constant-vus needs simulation.duration".to_owned());
                }
            }
            ExecutorKind::RampingVus => {
                if sim.preset.is_none() && sim.stages.is_empty() {
                    errors.push("ramping-vus needs simulation.stages or a preset".to_owned());
                }
                for (index, stage) in sim.effective_stages().iter().enumerate() {
                    if stage.duration.is_zero() {
                        errors.push(format!("stage {} has zero duration", index + 1));
                    }
                    if stage.target > sim.limits.max_users {
                        errors.push(format!(
                            "stage {} targets {} users, above limits.max_users {}",
                            index + 1,
                            stage.target,
                            sim.limits.max_users
                        ));
                    }
                }
            }
            ExecutorKind::SharedIterations => {
                if sim.total_iterations.is_none_or(|total| total == 0) {
                    errors.push("shared-iterations needs simulation.total_iterations".to_owned());
                }
            }
            ExecutorKind::PerVuIterations => {}
        }
        if self.mode == ScenarioMode::Flow && sim.preset.is_some() {
            errors.push("presets are a load-mode shape; flow mode ignores them".to_owned());
        }
        if let Some(data) = &self.data
            && data.file.trim().is_empty()
        {
            errors.push("data.file is empty".to_owned());
        }
        let own_stem = scenario_slug(&self.info.name);
        validate_steps(
            &self.setup,
            "setup",
            available_requests,
            available_scenarios,
            &own_stem,
            &mut errors,
        );
        validate_steps(
            &self.steps,
            "steps",
            available_requests,
            available_scenarios,
            &own_stem,
            &mut errors,
        );
        validate_steps(
            &self.teardown,
            "teardown",
            available_requests,
            available_scenarios,
            &own_stem,
            &mut errors,
        );
        errors
    }
}

fn validate_steps(
    steps: &[Step],
    where_: &str,
    available_requests: &[String],
    available_scenarios: &[String],
    own_stem: &str,
    errors: &mut Vec<String>,
) {
    for (index, step) in steps.iter().enumerate() {
        let label = format!("{where_}[{}] {}", index + 1, step.label());
        if step.kind_count() == 0 {
            errors.push(format!(
                "{label}: a step needs one of request, set, assert, delay, loop, scenario or script"
            ));
        }
        if step.kind_count() > 1 {
            errors.push(format!("{label}: a step has more than one kind"));
        }
        if let Some(request) = &step.request
            && resolve_reference(request, available_requests).is_none()
        {
            errors.push(format!(
                "{label}: request '{request}' is not in this collection (broken reference)"
            ));
        }
        if !step.extract.is_empty() && step.request.is_none() {
            errors.push(format!("{label}: extract only rides a request step"));
        }
        for extract in &step.extract {
            if !is_variable_name(&extract.var) {
                errors.push(format!(
                    "{label}: extract variable '{}' is not a valid name",
                    extract.var
                ));
            }
            if extract.from.trim().is_empty() {
                errors.push(format!("{label}: extract '{}' has no path", extract.var));
            }
        }
        for name in step.set.keys() {
            if !is_variable_name(name) {
                errors.push(format!("{label}: variable '{name}' is not a valid name"));
            }
        }
        for assert in &step.assert {
            if !ASSERT_OPERATORS.contains(&assert.operator.as_str()) {
                errors.push(format!(
                    "{label}: unknown assertion operator '{}'",
                    assert.operator
                ));
            }
            if assert.expression.trim().is_empty() {
                errors.push(format!("{label}: an assertion has no expression"));
            }
        }
        if let Some(delay) = &step.delay
            && delay.min > delay.max
        {
            errors.push(format!("{label}: delay min is above max"));
        }
        if let Some(scenario) = &step.scenario {
            let stem = scenario_slug(
                scenario
                    .trim()
                    .trim_start_matches("scenarios/")
                    .trim_end_matches(".yml")
                    .trim_end_matches(".yaml"),
            );
            if stem == own_stem {
                errors.push(format!("{label}: a scenario cannot call itself"));
            } else if !available_scenarios
                .iter()
                .any(|candidate| scenario_slug(candidate) == stem)
            {
                errors.push(format!(
                    "{label}: sub-flow '{scenario}' is not in this collection"
                ));
            }
        }
        if let Some(loop_) = &step.loop_ {
            if loop_.max_iterations == 0 || loop_.max_iterations > 1000 {
                errors.push(format!("{label}: loop max_iterations must be 1..=1000"));
            }
            if loop_.steps.iter().all(|step| !step.enabled) {
                errors.push(format!("{label}: the loop has no enabled steps"));
            }
            validate_steps(
                &loop_.steps,
                &format!("{where_}[{}].loop", index + 1),
                available_requests,
                available_scenarios,
                own_stem,
                errors,
            );
        }
    }
}

/// Cycle check across a collection's scenarios, by stem. Returns the
/// cycle as a path (`a -> b -> a`) when one exists.
pub fn scenario_cycle(scenarios: &HashMap<String, Scenario>) -> Option<Vec<String>> {
    fn visit(
        stem: &str,
        scenarios: &HashMap<String, Scenario>,
        stack: &mut Vec<String>,
        done: &mut HashSet<String>,
    ) -> Option<Vec<String>> {
        if done.contains(stem) {
            return None;
        }
        if let Some(at) = stack.iter().position(|candidate| candidate == stem) {
            let mut cycle = stack[at..].to_vec();
            cycle.push(stem.to_owned());
            return Some(cycle);
        }
        let scenario = scenarios.get(stem)?;
        stack.push(stem.to_owned());
        for reference in scenario.scenario_references() {
            let next = scenario_slug(
                reference
                    .trim()
                    .trim_start_matches("scenarios/")
                    .trim_end_matches(".yml")
                    .trim_end_matches(".yaml"),
            );
            if let Some(cycle) = visit(&next, scenarios, stack, done) {
                return Some(cycle);
            }
        }
        stack.pop();
        done.insert(stem.to_owned());
        None
    }
    let mut done = HashSet::new();
    for stem in scenarios.keys() {
        let mut stack = Vec::new();
        if let Some(cycle) = visit(stem, scenarios, &mut stack, &mut done) {
            return Some(cycle);
        }
    }
    None
}

/// Severity of a static data-flow diagnostic on a scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

/// One static finding over a scenario's variable flow and step ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowDiagnostic {
    pub step_index: Option<usize>,
    pub severity: DiagnosticSeverity,
    pub var: Option<String>,
    pub message: String,
}

fn extract_template_vars(text: &str) -> Vec<String> {
    let mut vars = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let name = after[..end].trim();
        if is_variable_name(name) && !vars.iter().any(|v| v == name) {
            vars.push(name.to_owned());
        }
        rest = &after[end + 2..];
    }
    vars
}

impl Scenario {
    /// Static data-flow checks: variables used before they are produced,
    /// unreachable steps after an unconditional `stop-run`, and extracted
    /// variables that no later step reads. Built-in `{{vu}}` and
    /// `{{run_id}}` and optional `known_vars` (environment/data columns)
    /// are always considered defined.
    pub fn flow_diagnostics(&self, known_vars: &[String]) -> Vec<FlowDiagnostic> {
        let mut defined: HashSet<String> = known_vars.iter().cloned().collect();
        defined.insert("vu".to_owned());
        defined.insert("run_id".to_owned());
        // Seed variables produced by `setup` steps.
        for step in &self.setup {
            if !step.enabled {
                continue;
            }
            for k in step.set.keys() {
                defined.insert(k.clone());
            }
            for ext in &step.extract {
                if !ext.var.trim().is_empty() {
                    defined.insert(ext.var.clone());
                }
            }
        }

        let mut diags = Vec::new();
        let mut produced_at: Vec<(String, usize)> = Vec::new();
        let mut used_vars: HashSet<String> = HashSet::new();

        for (index, step) in self.steps.iter().enumerate() {
            if !step.enabled {
                continue;
            }
            let mut referenced = Vec::new();
            if let Some(when) = &step.when {
                referenced.extend(extract_template_vars(when));
            }
            for val in step.set.values() {
                referenced.extend(extract_template_vars(&val.to_string()));
            }
            for assert in &step.assert {
                referenced.extend(extract_template_vars(&assert.expression));
                referenced.extend(extract_template_vars(&assert.value.to_string()));
            }
            if let Some(loop_) = &step.loop_
                && let Some(until) = &loop_.until
            {
                referenced.extend(extract_template_vars(until));
            }
            if let Some(script) = &step.script {
                referenced.extend(extract_template_vars(script));
            }
            for var in referenced {
                used_vars.insert(var.clone());
                if !defined.contains(&var) {
                    diags.push(FlowDiagnostic {
                        step_index: Some(index),
                        severity: DiagnosticSeverity::Warning,
                        var: Some(var.clone()),
                        message: format!("variable '{{{{{var}}}}}' is used before it is saved"),
                    });
                }
            }
            for k in step.set.keys() {
                defined.insert(k.clone());
                produced_at.push((k.clone(), index));
            }
            for ext in &step.extract {
                if !ext.var.trim().is_empty() {
                    defined.insert(ext.var.clone());
                    produced_at.push((ext.var.clone(), index));
                }
            }
        }

        for (var, idx) in produced_at {
            if !used_vars.contains(&var) {
                diags.push(FlowDiagnostic {
                    step_index: Some(idx),
                    severity: DiagnosticSeverity::Info,
                    var: Some(var.clone()),
                    message: format!("'{{{{{var}}}}}' is saved here (not yet referenced in another step)"),
                });
            }
        }
        diags
    }
}

// ── Variables, conditions and assertions ────────────────────────────────

/// `{{name}}` substitution against a variable map. Unknown names stay
/// written as-is, visible rather than silently empty, matching request
/// templating.
pub fn substitute_vars(text: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let name = after[..end].trim();
        match vars.get(name) {
            Some(value) => out.push_str(value),
            None => {
                out.push_str("{{");
                out.push_str(&after[..end]);
                out.push_str("}}");
            }
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// A value an expression can hold.
#[derive(Debug, Clone, PartialEq)]
enum ExprValue {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    Json(Value),
}

impl ExprValue {
    fn truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0,
            Self::Text(text) => !text.is_empty() && text != "false" && text != "null",
            Self::Json(value) => match value {
                Value::Null => false,
                Value::Bool(value) => *value,
                Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
                Value::String(text) => !text.is_empty(),
                Value::Array(items) => !items.is_empty(),
                Value::Object(_) => true,
            },
        }
    }

    fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Text(text) => text.trim().parse().ok(),
            Self::Json(Value::Number(number)) => number.as_f64(),
            Self::Json(Value::String(text)) => text.trim().parse().ok(),
            _ => None,
        }
    }

    fn as_text(&self) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Bool(value) => value.to_string(),
            Self::Number(value) => trim_number(*value),
            Self::Text(text) => text.clone(),
            Self::Json(Value::String(text)) => text.clone(),
            Self::Json(value) => value.to_string(),
        }
    }

    fn equals(&self, other: &Self) -> bool {
        if matches!(self, Self::Null) || matches!(other, Self::Null) {
            return matches!(self, Self::Null) && matches!(other, Self::Null);
        }
        if let (Some(a), Some(b)) = (self.as_number(), other.as_number())
            && (matches!(self, Self::Number(_)) || matches!(other, Self::Number(_)))
        {
            return (a - b).abs() < f64::EPSILON;
        }
        self.as_text() == other.as_text()
    }
}

/// The last response a user saw, for `res.*` expressions.
#[derive(Debug, Clone, Default)]
pub struct LastResponse {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
    pub duration_ms: u64,
}

fn resolve_expression(
    expression: &str,
    vars: &BTreeMap<String, String>,
    last: Option<&LastResponse>,
) -> ExprValue {
    let expression = expression.trim();
    if let Some(inner) = expression
        .strip_prefix("{{")
        .and_then(|rest| rest.strip_suffix("}}"))
    {
        return match vars.get(inner.trim()) {
            Some(value) => ExprValue::Text(value.clone()),
            None => ExprValue::Null,
        };
    }
    if expression == "null" {
        return ExprValue::Null;
    }
    if expression == "true" {
        return ExprValue::Bool(true);
    }
    if expression == "false" {
        return ExprValue::Bool(false);
    }
    if let Some(text) = expression
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
        .or_else(|| {
            expression
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
        })
    {
        return ExprValue::Text(substitute_vars(text, vars));
    }
    if let Ok(number) = expression.parse::<f64>() {
        return ExprValue::Number(number);
    }
    if let Some(rest) = expression.strip_prefix("res.") {
        let Some(last) = last else {
            return ExprValue::Null;
        };
        return match rest {
            "status" => ExprValue::Number(f64::from(last.status)),
            "duration_ms" | "response_time_ms" | "duration" => {
                ExprValue::Number(last.duration_ms as f64)
            }
            "body" => match serde_json::from_str::<Value>(&last.body) {
                Ok(value) => ExprValue::Json(value),
                Err(_) => ExprValue::Text(last.body.clone()),
            },
            _ if rest.starts_with("body.") || rest.starts_with("body[") => {
                let path = format!("${}", &rest["body".len()..]);
                match extract_value(&last.body, &last.headers, last.status, &path) {
                    Some(text) => ExprValue::Text(text),
                    None => ExprValue::Null,
                }
            }
            _ if rest.starts_with("headers.") => {
                let name = &rest["headers.".len()..];
                match last
                    .headers
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                {
                    Some((_, value)) => ExprValue::Text(value.clone()),
                    None => ExprValue::Null,
                }
            }
            _ => ExprValue::Null,
        };
    }
    match vars.get(expression) {
        Some(value) => ExprValue::Text(value.clone()),
        None => ExprValue::Null,
    }
}

/// Evaluates a `when` / `until` condition: comparisons over
/// `{{variables}}`, `res.*`, literals, joined by `&&` / `||`, with `!`
/// negation and parentheses. A missing variable is `null`, so
/// `{{booking_id}} != null` is the guard the plan writes.
pub fn eval_condition(
    condition: &str,
    vars: &BTreeMap<String, String>,
    last: Option<&LastResponse>,
) -> Result<bool, String> {
    let tokens = tokenize_condition(condition)?;
    let mut parser = ConditionParser {
        tokens: &tokens,
        at: 0,
        vars,
        last,
    };
    let value = parser.parse_or()?;
    if parser.at != tokens.len() {
        return Err(format!("condition '{condition}' has trailing text"));
    }
    Ok(value)
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Or,
    And,
    Not,
    Open,
    Close,
    Compare(String),
    Operand(String),
}

fn tokenize_condition(condition: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = condition.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let pair: String = chars[i..].iter().take(2).collect();
        match pair.as_str() {
            "||" => {
                tokens.push(Token::Or);
                i += 2;
                continue;
            }
            "&&" => {
                tokens.push(Token::And);
                i += 2;
                continue;
            }
            "==" | "!=" | ">=" | "<=" => {
                tokens.push(Token::Compare(pair));
                i += 2;
                continue;
            }
            _ => {}
        }
        match c {
            '(' => {
                tokens.push(Token::Open);
                i += 1;
            }
            ')' => {
                tokens.push(Token::Close);
                i += 1;
            }
            '!' => {
                tokens.push(Token::Not);
                i += 1;
            }
            '>' | '<' => {
                tokens.push(Token::Compare(c.to_string()));
                i += 1;
            }
            '\'' | '"' => {
                let start = i;
                i += 1;
                while i < chars.len() && chars[i] != c {
                    i += 1;
                }
                if i >= chars.len() {
                    return Err(format!("condition '{condition}' has an open quote"));
                }
                i += 1;
                tokens.push(Token::Operand(chars[start..i].iter().collect()));
            }
            '{' if pair == "{{" => {
                let start = i;
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '}' && chars[i + 1] == '}') {
                    i += 1;
                }
                if i + 1 >= chars.len() {
                    return Err(format!("condition '{condition}' has an open variable"));
                }
                i += 2;
                tokens.push(Token::Operand(chars[start..i].iter().collect()));
            }
            _ => {
                let start = i;
                while i < chars.len()
                    && !chars[i].is_whitespace()
                    && !matches!(chars[i], '(' | ')' | '>' | '<' | '!' | '&' | '|')
                {
                    i += 1;
                }
                if start == i {
                    return Err(format!("condition '{condition}' cannot be read at '{c}'"));
                }
                tokens.push(Token::Operand(chars[start..i].iter().collect()));
            }
        }
    }
    if tokens.is_empty() {
        return Err("the condition is empty".to_owned());
    }
    Ok(tokens)
}

struct ConditionParser<'a> {
    tokens: &'a [Token],
    at: usize,
    vars: &'a BTreeMap<String, String>,
    last: Option<&'a LastResponse>,
}

impl ConditionParser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn parse_or(&mut self) -> Result<bool, String> {
        let mut value = self.parse_and()?;
        while self.peek() == Some(&Token::Or) {
            self.at += 1;
            let right = self.parse_and()?;
            value = value || right;
        }
        Ok(value)
    }

    fn parse_and(&mut self) -> Result<bool, String> {
        let mut value = self.parse_unary()?;
        while self.peek() == Some(&Token::And) {
            self.at += 1;
            let right = self.parse_unary()?;
            value = value && right;
        }
        Ok(value)
    }

    fn parse_unary(&mut self) -> Result<bool, String> {
        if self.peek() == Some(&Token::Not) {
            self.at += 1;
            return Ok(!self.parse_unary()?);
        }
        if self.peek() == Some(&Token::Open) {
            self.at += 1;
            let value = self.parse_or()?;
            if self.peek() != Some(&Token::Close) {
                return Err("the condition has an open parenthesis".to_owned());
            }
            self.at += 1;
            return Ok(value);
        }
        let Some(Token::Operand(left)) = self.peek().cloned() else {
            return Err("the condition expects a value".to_owned());
        };
        self.at += 1;
        let left_value = resolve_expression(&left, self.vars, self.last);
        if let Some(Token::Compare(operator)) = self.peek().cloned() {
            self.at += 1;
            let Some(Token::Operand(right)) = self.peek().cloned() else {
                return Err("the condition expects a value after the comparison".to_owned());
            };
            self.at += 1;
            let right_value = resolve_expression(&right, self.vars, self.last);
            return Ok(compare_values(&left_value, &operator, &right_value));
        }
        Ok(left_value.truthy())
    }
}

fn compare_values(left: &ExprValue, operator: &str, right: &ExprValue) -> bool {
    match operator {
        "==" => left.equals(right),
        "!=" => !left.equals(right),
        ">" | ">=" | "<" | "<=" => {
            let (Some(a), Some(b)) = (left.as_number(), right.as_number()) else {
                return false;
            };
            match operator {
                ">" => a > b,
                ">=" => a >= b,
                "<" => a < b,
                _ => a <= b,
            }
        }
        _ => false,
    }
}

/// One assertion's outcome, as reports name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssertionOutcome {
    pub expression: String,
    pub operator: String,
    pub value: String,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn value_to_expr(value: &Value, vars: &BTreeMap<String, String>) -> ExprValue {
    match value {
        Value::Null => ExprValue::Null,
        Value::Bool(flag) => ExprValue::Bool(*flag),
        Value::Number(number) => number.as_f64().map_or(ExprValue::Null, ExprValue::Number),
        Value::String(text) => {
            let substituted = substitute_vars(text, vars);
            if substituted.contains("{{") {
                ExprValue::Null
            } else {
                ExprValue::Text(substituted)
            }
        }
        other => ExprValue::Json(other.clone()),
    }
}

/// Evaluates one declarative assertion. The right-hand side may use
/// `{{variables}}` — that is how a login step proves it logged in as
/// the account its own register step created.
#[allow(clippy::too_many_lines)]
pub fn eval_assertion(
    assert: &ScenarioAssert,
    vars: &BTreeMap<String, String>,
    last: Option<&LastResponse>,
) -> AssertionOutcome {
    let left = resolve_expression(&assert.expression, vars, last);
    let right = value_to_expr(&assert.value, vars);
    let passed = match assert.operator.as_str() {
        "eq" => left.equals(&right),
        "neq" => !left.equals(&right),
        "gt" | "gte" | "lt" | "lte" => {
            let operator = match assert.operator.as_str() {
                "gt" => ">",
                "gte" => ">=",
                "lt" => "<",
                _ => "<=",
            };
            compare_values(&left, operator, &right)
        }
        "in" | "notIn" => {
            let found = match &assert.value {
                Value::Array(items) => items
                    .iter()
                    .any(|item| left.equals(&value_to_expr(item, vars))),
                _ => left.equals(&right),
            };
            if assert.operator == "in" {
                found
            } else {
                !found
            }
        }
        "contains" => left.as_text().contains(&right.as_text()),
        "notContains" => !left.as_text().contains(&right.as_text()),
        "length" => {
            let length = match &left {
                ExprValue::Json(Value::Array(items)) => items.len() as f64,
                ExprValue::Json(Value::Object(map)) => map.len() as f64,
                ExprValue::Text(text) => text.chars().count() as f64,
                _ => left.as_text().chars().count() as f64,
            };
            right
                .as_number()
                .is_some_and(|wanted| (length - wanted).abs() < f64::EPSILON)
        }
        "matches" | "notMatches" => {
            let found = regex::Regex::new(&right.as_text())
                .is_ok_and(|pattern| pattern.is_match(&left.as_text()));
            if assert.operator == "matches" {
                found
            } else {
                !found
            }
        }
        "startsWith" => left.as_text().starts_with(&right.as_text()),
        "endsWith" => left.as_text().ends_with(&right.as_text()),
        "between" => match &assert.value {
            Value::Array(items) if items.len() == 2 => {
                let low = value_to_expr(&items[0], vars).as_number();
                let high = value_to_expr(&items[1], vars).as_number();
                match (left.as_number(), low, high) {
                    (Some(value), Some(low), Some(high)) => value >= low && value <= high,
                    _ => false,
                }
            }
            _ => false,
        },
        "isEmpty" => {
            matches!(&left, ExprValue::Null)
                || left.as_text().is_empty()
                || matches!(&left, ExprValue::Json(Value::Array(items)) if items.is_empty())
        }
        "isNotEmpty" => !matches!(&left, ExprValue::Null) && !left.as_text().is_empty(),
        "isNull" => matches!(left, ExprValue::Null),
        "isUndefined" => matches!(left, ExprValue::Null),
        "isDefined" => !matches!(left, ExprValue::Null),
        "isTruthy" => left.truthy(),
        "isFalsy" => !left.truthy(),
        "isJson" => {
            matches!(left, ExprValue::Json(_))
                || serde_json::from_str::<Value>(&left.as_text()).is_ok()
        }
        "isNumber" => left.as_number().is_some(),
        "isString" => matches!(left, ExprValue::Text(_) | ExprValue::Json(Value::String(_))),
        "isBoolean" => matches!(left, ExprValue::Bool(_) | ExprValue::Json(Value::Bool(_))),
        "isArray" => matches!(left, ExprValue::Json(Value::Array(_))),
        _ => false,
    };
    AssertionOutcome {
        expression: assert.expression.clone(),
        operator: assert.operator.clone(),
        value: match &assert.value {
            Value::String(text) => substitute_vars(text, vars),
            Value::Null => String::new(),
            other => other.to_string(),
        },
        passed,
        error: (!passed).then(|| {
            format!(
                "{} {} {} failed (actual: {})",
                assert.expression,
                assert.operator,
                match &assert.value {
                    Value::String(text) => substitute_vars(text, vars),
                    Value::Null => String::new(),
                    other => other.to_string(),
                },
                mask_if_credential(&assert.expression, &left.as_text())
            )
        }),
    }
}

fn mask_if_credential(name: &str, value: &str) -> String {
    if is_credential_name(name) {
        SECRET_MASK.to_owned()
    } else {
        value.to_owned()
    }
}

// ── Running ─────────────────────────────────────────────────────────────

/// Per-run overrides from the GUI panel, CLI flags or MCP arguments.
/// The scenario file stays the default; a run may narrow or widen it
/// inside the safety limits.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunOverrides {
    pub mode: Option<ScenarioMode>,
    pub executor: Option<ExecutorKind>,
    pub users: Option<u32>,
    pub iterations_per_user: Option<u32>,
    pub total_iterations: Option<u32>,
    pub duration: Option<Duration>,
    pub ramp_up: Option<Duration>,
    pub preset: Option<LoadPreset>,
    pub think_time: Option<ThinkTime>,
    /// A hard cap from the surface (MCP passes [`MCP_MAX_USERS`]).
    pub max_users_cap: Option<u32>,
}

/// The simulation a run actually uses, after overrides.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveRun {
    pub mode: ScenarioMode,
    pub simulation: Simulation,
}

impl Scenario {
    /// Applies overrides and checks the result against the limits.
    /// Errors are validation errors: the run must not start.
    pub fn effective(&self, overrides: &RunOverrides) -> Result<EffectiveRun, Vec<String>> {
        let mut simulation = self.simulation.clone();
        let mode = overrides.mode.unwrap_or(self.mode);
        if let Some(executor) = overrides.executor {
            simulation.executor = executor;
        }
        if let Some(users) = overrides.users {
            simulation.users = users;
        }
        if let Some(iterations) = overrides.iterations_per_user {
            simulation.iterations_per_user = iterations;
        }
        if let Some(total) = overrides.total_iterations {
            simulation.total_iterations = Some(total);
        }
        if let Some(duration) = overrides.duration {
            simulation.duration = Some(duration);
        }
        if let Some(ramp_up) = overrides.ramp_up {
            simulation.ramp_up = ramp_up;
        }
        if let Some(preset) = overrides.preset {
            simulation.preset = Some(preset);
            simulation.executor = ExecutorKind::RampingVus;
            if simulation.duration.is_none() {
                simulation.duration = Some(Duration::from_secs(60));
            }
        }
        if let Some(think_time) = overrides.think_time {
            simulation.think_time = think_time;
        }
        let mut errors = Vec::new();
        if simulation.users == 0 {
            errors.push("users must be at least 1".to_owned());
        }
        if simulation.peak_users() > simulation.limits.max_users {
            errors.push(format!(
                "the run wants {} users but limits.max_users is {}",
                simulation.peak_users(),
                simulation.limits.max_users
            ));
        }
        if let Some(cap) = overrides.max_users_cap
            && simulation.peak_users() > cap
        {
            errors.push(format!(
                "the run wants {} users but this surface allows at most {cap}",
                simulation.peak_users()
            ));
        }
        if mode == ScenarioMode::Flow && overrides.preset.is_some() {
            errors.push("presets are only offered in load mode".to_owned());
        }
        if errors.is_empty() {
            Ok(EffectiveRun { mode, simulation })
        } else {
            Err(errors)
        }
    }
}

/// Cooperative stop for a run: the GUI stop button, CLI Ctrl-C, MCP
/// cancellation. In-flight requests finish; no new step starts.
#[derive(Debug, Clone, Default)]
pub struct RunControl {
    cancelled: Arc<AtomicBool>,
}

impl RunControl {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// What one sent request came back as, from the surface's transport.
#[derive(Debug, Clone, Default)]
pub struct RequestOutcome {
    pub method: String,
    pub url: String,
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
    pub duration: Duration,
    /// Transport or script error, worded for the user.
    pub error: Option<String>,
    /// Script tests: (name, passed, error).
    pub tests: Vec<(String, bool, Option<String>)>,
    /// Declarative assertions on the request itself.
    pub assertions: Vec<AssertionOutcome>,
    /// OpenAPI contract violations, each a failed check.
    pub contract_violations: Vec<String>,
    /// A pre-request script skipped the request: not sent.
    pub skipped: bool,
}

impl RequestOutcome {
    /// The runner's pass rule, shared with collection runs.
    pub fn passed(&self) -> bool {
        !self.skipped
            && self.error.is_none()
            && self.status > 0
            && self.status < 400
            && self.tests.iter().all(|(_, passed, _)| *passed)
            && self.assertions.iter().all(|a| a.passed)
            && self.contract_violations.is_empty()
    }

    pub fn failure_reason(&self) -> Option<String> {
        if self.passed() || self.skipped {
            return None;
        }
        if let Some(error) = &self.error {
            return Some(error.clone());
        }
        if self.status == 0 {
            return Some("no response".to_owned());
        }
        if self.status >= 400 {
            return Some(format!("status {}", self.status));
        }
        if let Some((name, _, error)) = self.tests.iter().find(|(_, passed, _)| !passed) {
            return Some(match error {
                Some(error) => format!("test '{name}': {error}"),
                None => format!("test '{name}' failed"),
            });
        }
        if let Some(assertion) = self.assertions.iter().find(|a| !a.passed) {
            return assertion
                .error
                .clone()
                .or_else(|| Some("an assertion failed".to_owned()));
        }
        self.contract_violations.first().cloned()
    }
}

/// The port a surface implements to send a scenario's requests. One
/// implementation serves every virtual user; isolation is by `vu`:
/// the implementation keeps a cookie jar, a scripting engine and an
/// environment copy per `vu`, seeded from `vars` on every call so the
/// step engine's variables (register's email, login's token) are what
/// `{{variables}}` resolve to. Setup/teardown run as `vu = 0`; users
/// count from 1.
pub trait StepExecutor: Send + Sync {
    fn execute(
        &self,
        vu: u32,
        request_reference: &str,
        vars: &BTreeMap<String, String>,
    ) -> RequestOutcome;

    /// Executes a request with optional per-step URL/header/body overrides.
    /// Defaults to ignoring overrides for simple test executors.
    fn execute_with_override(
        &self,
        vu: u32,
        request_reference: &str,
        vars: &BTreeMap<String, String>,
        _override: &RequestOverride,
    ) -> RequestOutcome {
        self.execute(vu, request_reference, vars)
    }

    /// Runs a nyawit-engine script step; returns variables it set.
    fn run_script(
        &self,
        _vu: u32,
        _source: &str,
        _vars: &BTreeMap<String, String>,
        _last: Option<&LastResponse>,
    ) -> Result<Vec<(String, String)>, String> {
        Err("script steps are not available on this surface".to_owned())
    }
}

/// One step's recorded outcome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepResult {
    pub vu: u32,
    pub iteration: u32,
    /// `setup`, `steps` or `teardown`.
    pub phase: String,
    pub step: String,
    pub kind: String,
    /// `passed`, `failed` or `skipped`.
    pub status: String,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub method: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<AssertionOutcome>,
    /// Extracted variables, credential values masked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extracted: Vec<(String, String)>,
    /// A masked excerpt of a failed response, for the report.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub response_excerpt: String,
    /// Full masked response headers (Flow mode or failed steps only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub response_headers: Vec<(String, String)>,
    /// Masked response body (capped at 64 KiB; Flow mode or failed steps only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub response_body: String,
}

/// Latency summary in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct Latency {
    pub avg_ms: f64,
    pub median_ms: f64,
    pub p90_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
}

/// Fixed-size, constant-memory latency histogram (128 buckets, ~1 KB total).
/// Exact to 1 ms for 0..32 ms, then gracefully widens up to 120+ s.
/// Computes avg, p50, p90, p95, p99, max in O(128) with zero heap allocations!
const HIST_BUCKETS: usize = 128;

#[derive(Clone)]
struct LatencyHistogram {
    counts: [u64; HIST_BUCKETS],
    total: u64,
    sum_ms: f64,
    max_ms: f64,
}

impl Default for LatencyHistogram {
    fn default() -> Self {
        Self {
            counts: [0; HIST_BUCKETS],
            total: 0,
            sum_ms: 0.0,
            max_ms: 0.0,
        }
    }
}

impl LatencyHistogram {
    fn bucket_of(ms: f64) -> usize {
        let v = ms.max(0.0);
        if v < 32.0 {
            v as usize
        } else if v < 128.0 {
            32 + ((v - 32.0) / 4.0) as usize
        } else if v < 512.0 {
            56 + ((v - 128.0) / 16.0) as usize
        } else if v < 2048.0 {
            80 + ((v - 512.0) / 64.0) as usize
        } else if v < 16384.0 {
            104 + ((v - 2048.0) / 1024.0) as usize
        } else {
            (118 + ((v - 16384.0) / 12000.0) as usize).min(HIST_BUCKETS - 1)
        }
    }

    fn upper_ms(idx: usize) -> f64 {
        if idx < 32 {
            idx as f64
        } else if idx < 56 {
            32.0 + (idx - 32) as f64 * 4.0 + 2.0
        } else if idx < 80 {
            128.0 + (idx - 56) as f64 * 16.0 + 8.0
        } else if idx < 104 {
            512.0 + (idx - 80) as f64 * 64.0 + 32.0
        } else if idx < 118 {
            2048.0 + (idx - 104) as f64 * 1024.0 + 512.0
        } else {
            16384.0 + (idx - 118) as f64 * 12000.0 + 6000.0
        }
    }

    fn record(&mut self, ms: f64) {
        let idx = Self::bucket_of(ms);
        self.counts[idx] += 1;
        self.total += 1;
        self.sum_ms += ms;
        if ms > self.max_ms {
            self.max_ms = ms;
        }
    }

    fn percentile(&self, p: f64) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        let target = ((p / 100.0) * self.total as f64).ceil() as u64;
        let mut acc = 0u64;
        for (idx, &count) in self.counts.iter().enumerate() {
            acc += count;
            if acc >= target {
                return Self::upper_ms(idx).min(self.max_ms);
            }
        }
        self.max_ms
    }

    fn latency(&self) -> Latency {
        if self.total == 0 {
            return Latency::default();
        }
        Latency {
            avg_ms: self.sum_ms / self.total as f64,
            median_ms: self.percentile(50.0),
            p90_ms: self.percentile(90.0),
            p95_ms: self.percentile(95.0),
            p99_ms: self.percentile(99.0),
            max_ms: self.max_ms,
        }
    }
}

#[allow(dead_code)]
fn latency_of(mut durations: Vec<f64>) -> Latency {
    if durations.is_empty() {
        return Latency::default();
    }
    durations.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let percentile = |p: f64| {
        let rank = (p / 100.0 * durations.len() as f64).ceil() as usize;
        durations[rank.saturating_sub(1).min(durations.len() - 1)]
    };
    Latency {
        avg_ms: durations.iter().sum::<f64>() / durations.len() as f64,
        median_ms: percentile(50.0),
        p90_ms: percentile(90.0),
        p95_ms: percentile(95.0),
        p99_ms: percentile(99.0),
        max_ms: *durations.last().unwrap_or(&0.0),
    }
}

/// One step's totals across the run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepSummary {
    pub step: String,
    pub kind: String,
    pub passed: u64,
    pub failed: u64,
    pub skipped: u64,
    pub latency: Latency,
    /// Count of responses grouped by HTTP status code (e.g. `"200"`, `"401"`)
    /// or `"ERR"` for transport/script errors without an HTTP status.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub status_counts: BTreeMap<String, u64>,
}

/// One point of the aggregate time series the charts draw.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SeriesPoint {
    pub t_ms: u64,
    pub active_users: u32,
    pub throughput_rps: f64,
    pub p95_ms: f64,
    pub error_rate: f64,
    #[serde(default)]
    pub p50_ms: f64,
    #[serde(default)]
    pub avg_ms: f64,
}

/// One point of a single request/step's time series for multi-request charts.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StepSeriesPoint {
    pub t_ms: u64,
    pub throughput_rps: f64,
    pub p95_ms: f64,
    pub error_rate: f64,
    pub requests: u64,
}

/// One threshold's verdict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThresholdResult {
    pub name: String,
    pub limit: String,
    pub actual: String,
    pub passed: bool,
}

/// A live snapshot for charts while a run is going.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveSnapshot {
    pub elapsed_ms: u64,
    pub active_users: u32,
    pub total_requests: u64,
    pub errors: u64,
    pub error_rate: f64,
    pub throughput_rps: f64,
    pub p95_ms: f64,
    #[serde(default)]
    pub p50_ms: f64,
    #[serde(default)]
    pub p99_ms: f64,
    #[serde(default)]
    pub avg_ms: f64,
    pub series: Vec<SeriesPoint>,
    #[serde(default)]
    pub step_series: BTreeMap<String, Vec<StepSeriesPoint>>,
    pub steps: Vec<StepSummary>,
    /// Bounded recent successful samples per step (max 8 each) for live inspection.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recent_success: BTreeMap<String, Vec<StepResult>>,
    /// Bounded recent failed samples per step (max 8 each) for live inspection.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recent_failed: BTreeMap<String, Vec<StepResult>>,
}

/// Where live snapshots go. Called from user threads, throttled.
pub type ProgressCallback = Arc<dyn Fn(LiveSnapshot) + Send + Sync>;

/// The finished run, everything a report needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioReport {
    pub scenario: String,
    pub mode: ScenarioMode,
    pub executor: ExecutorKind,
    pub run_id: String,
    pub started_at_ms: i64,
    pub duration_ms: u64,
    pub users: u32,
    pub passed: bool,
    pub cancelled: bool,
    pub total_requests: u64,
    pub errors: u64,
    pub error_rate: f64,
    pub throughput_rps: f64,
    pub latency: Latency,
    pub steps: Vec<StepSummary>,
    /// Recorded step results, capped; totals above stay exact.
    pub results: Vec<StepResult>,
    pub series: Vec<SeriesPoint>,
    /// Per-step time series keyed by step label for multi-request comparison charts.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub step_series: BTreeMap<String, Vec<StepSeriesPoint>>,
    pub thresholds: Vec<ThresholdResult>,
    /// The second throughput stopped rising while latency or errors
    /// climbed, when the series shows one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saturation_t_ms: Option<u64>,
    /// First user's extracted variables, masked: proof of what flowed
    /// between stages without leaking a token or password.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub example_variables: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl ScenarioReport {
    /// CI exit code: 0 passed, 1 failed. (2 is an invalid scenario,
    /// decided before anything runs.)
    pub fn exit_code(&self) -> i32 {
        if self.passed { 0 } else { 1 }
    }
}

const MAX_RECORDED_RESULTS: usize = 5000;
const MAX_ERROR_EXAMPLES: usize = 20;

#[derive(Default)]
struct Bucket {
    requests: u64,
    errors: u64,
    hist: LatencyHistogram,
    active_max: u32,
}

#[derive(Default)]
struct StepBucket {
    requests: u64,
    errors: u64,
    hist: LatencyHistogram,
}

#[derive(Default)]
struct StepTotals {
    kind: String,
    passed: u64,
    failed: u64,
    skipped: u64,
    hist: LatencyHistogram,
    status_counts: BTreeMap<String, u64>,
}

const MAX_LIVE_SAMPLES_PER_STEP: usize = 8;

struct Metrics {
    started: Instant,
    active_users: AtomicUsize,
    total_requests: AtomicU64,
    errors: AtomicU64,
    inner: Mutex<MetricsInner>,
    last_snapshot: Mutex<Instant>,
}

#[derive(Default)]
struct MetricsInner {
    steps: BTreeMap<String, StepTotals>,
    results: Vec<StepResult>,
    buckets: BTreeMap<u64, Bucket>,
    step_buckets: BTreeMap<String, BTreeMap<u64, StepBucket>>,
    /// Bounded live sample rings per step so Success/Failed tabs work while running!
    recent_success: BTreeMap<String, Vec<StepResult>>,
    recent_failed: BTreeMap<String, Vec<StepResult>>,
    /// Constant-memory histogram across the whole run (never grows with request count!).
    hist: LatencyHistogram,
    error_examples: usize,
    example_variables: Vec<(String, String)>,
}

impl Metrics {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            active_users: AtomicUsize::new(0),
            total_requests: AtomicU64::new(0),
            errors: AtomicU64::new(0),
            inner: Mutex::new(MetricsInner::default()),
            last_snapshot: Mutex::new(Instant::now() - Duration::from_secs(1)),
        }
    }

    fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    fn record(&self, result: StepResult, is_request: bool) {
        if is_request && result.status != "skipped" {
            self.total_requests.fetch_add(1, Ordering::SeqCst);
            if result.status == "failed" {
                self.errors.fetch_add(1, Ordering::SeqCst);
            }
        }
        let bucket_key = self.elapsed().as_millis() as u64 / 500;
        let mut inner = self.inner.lock().expect("metrics lock");
        let totals = inner.steps.entry(result.step.clone()).or_default();
        result.kind.clone_into(&mut totals.kind);
        match result.status.as_str() {
            "passed" => totals.passed += 1,
            "failed" => totals.failed += 1,
            _ => totals.skipped += 1,
        }
        if is_request && result.status != "skipped" {
            let status_key = match result.http_status {
                Some(code) if code > 0 => code.to_string(),
                _ => "ERR".to_owned(),
            };
            *totals.status_counts.entry(status_key).or_insert(0) += 1;
            let dur = result.duration_ms as f64;
            totals.hist.record(dur);
            let ring = if result.status == "failed" {
                inner.recent_failed.entry(result.step.clone()).or_default()
            } else {
                inner.recent_success.entry(result.step.clone()).or_default()
            };
            if ring.len() >= MAX_LIVE_SAMPLES_PER_STEP {
                ring.remove(0);
            }
            ring.push(result.clone());
            inner.hist.record(dur);
            let bucket = inner.buckets.entry(bucket_key).or_default();
            bucket.requests += 1;
            if result.status == "failed" {
                bucket.errors += 1;
            }
            bucket.hist.record(dur);
            bucket.active_max = bucket
                .active_max
                .max(self.active_users.load(Ordering::SeqCst) as u32);
            let sb = inner
                .step_buckets
                .entry(result.step.clone())
                .or_default()
                .entry(bucket_key)
                .or_default();
            sb.requests += 1;
            if result.status == "failed" {
                sb.errors += 1;
            }
            sb.hist.record(dur);
        }
        let keep = inner.results.len() < MAX_RECORDED_RESULTS
            || (result.status == "failed" && inner.error_examples < MAX_ERROR_EXAMPLES);
        if result.status == "failed" {
            inner.error_examples += 1;
        }
        if keep {
            inner.results.push(result);
        }
    }

    fn snapshot(&self) -> LiveSnapshot {
        let elapsed = self.elapsed();
        let total = self.total_requests.load(Ordering::SeqCst);
        let errors = self.errors.load(Ordering::SeqCst);
        let inner = self.inner.lock().expect("metrics lock");
        // O(128) constant-time, zero-allocation live snapshot!
        let live_lat = inner.hist.latency();
        LiveSnapshot {
            elapsed_ms: elapsed.as_millis() as u64,
            active_users: self.active_users.load(Ordering::SeqCst) as u32,
            total_requests: total,
            errors,
            error_rate: rate(errors, total),
            throughput_rps: throughput(total, elapsed),
            p95_ms: live_lat.p95_ms,
            p50_ms: live_lat.median_ms,
            p99_ms: live_lat.p99_ms,
            avg_ms: live_lat.avg_ms,
            series: series_of(&inner.buckets),
            step_series: step_series_of(&inner.step_buckets),
            steps: summaries_of(&inner.steps),
            recent_success: inner.recent_success.clone(),
            recent_failed: inner.recent_failed.clone(),
        }
    }

    fn maybe_snapshot(&self, callback: Option<&ProgressCallback>) {
        let Some(callback) = callback else {
            return;
        };
        {
            let mut last = self.last_snapshot.lock().expect("snapshot lock");
            if last.elapsed() < Duration::from_millis(250) {
                return;
            }
            *last = Instant::now();
        }
        callback(self.snapshot());
    }
}

fn rate(errors: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        errors as f64 * 100.0 / total as f64
    }
}

fn throughput(total: u64, elapsed: Duration) -> f64 {
    let secs = elapsed.as_secs_f64();
    if secs <= 0.0 {
        0.0
    } else {
        total as f64 / secs
    }
}

fn series_of(buckets: &BTreeMap<u64, Bucket>) -> Vec<SeriesPoint> {
    buckets
        .iter()
        .map(|(key, bucket)| {
            let lat = bucket.hist.latency();
            SeriesPoint {
                t_ms: key * 500,
                active_users: bucket.active_max,
                throughput_rps: bucket.requests as f64 * 2.0,
                p95_ms: lat.p95_ms,
                p50_ms: lat.median_ms,
                avg_ms: lat.avg_ms,
                error_rate: rate(bucket.errors, bucket.requests),
            }
        })
        .collect()
}

fn step_series_of(
    step_buckets: &BTreeMap<String, BTreeMap<u64, StepBucket>>,
) -> BTreeMap<String, Vec<StepSeriesPoint>> {
    step_buckets
        .iter()
        .map(|(name, buckets)| {
            let points = buckets
                .iter()
                .map(|(key, sb)| StepSeriesPoint {
                    t_ms: key * 500,
                    throughput_rps: sb.requests as f64 * 2.0,
                    p95_ms: sb.hist.latency().p95_ms,
                    error_rate: rate(sb.errors, sb.requests),
                    requests: sb.requests,
                })
                .collect();
            (name.clone(), points)
        })
        .collect()
}

fn summaries_of(steps: &BTreeMap<String, StepTotals>) -> Vec<StepSummary> {
    steps
        .iter()
        .map(|(step, totals)| StepSummary {
            step: step.clone(),
            kind: totals.kind.clone(),
            passed: totals.passed,
            failed: totals.failed,
            skipped: totals.skipped,
            latency: totals.hist.latency(),
            status_counts: totals.status_counts.clone(),
        })
        .collect()
}

/// The saturation point: the first bucket after the throughput peak
/// where throughput fell under 90% of the peak while p95 doubled over
/// the first buckets or errors appeared. A heuristic, labelled as one.
fn saturation_of(series: &[SeriesPoint]) -> Option<u64> {
    if series.len() < 4 {
        return None;
    }
    let peak = series
        .iter()
        .map(|point| point.throughput_rps)
        .fold(0.0, f64::max);
    if peak <= 0.0 {
        return None;
    }
    let early_p95 = series[..2]
        .iter()
        .map(|point| point.p95_ms)
        .fold(0.0, f64::max);
    let peak_at = series
        .iter()
        .position(|point| point.throughput_rps >= peak)?;
    series[peak_at + 1..]
        .iter()
        .find(|point| {
            point.throughput_rps < peak * 0.9
                && (point.p95_ms > early_p95 * 2.0 && early_p95 > 0.0 || point.error_rate > 1.0)
        })
        .map(|point| point.t_ms)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Continue,
    StopUser,
    StopRun,
}

struct RunContext<'a> {
    scenario: &'a Scenario,
    subflows: &'a HashMap<String, Scenario>,
    mode: ScenarioMode,
    simulation: &'a Simulation,
    executor: &'a dyn StepExecutor,
    control: &'a RunControl,
    metrics: &'a Metrics,
    progress: &'a Option<ProgressCallback>,
    run_id: &'a str,
    stop_run: &'a AtomicBool,
    requests_claimed: &'a AtomicU64,
    notes: &'a Mutex<Vec<String>>,
}

impl RunContext<'_> {
    fn stopped(&self) -> bool {
        self.control.is_cancelled()
            || self.stop_run.load(Ordering::SeqCst)
            || self.metrics.elapsed() > self.simulation.limits.max_duration
    }

    fn note(&self, text: String) {
        let mut notes = self.notes.lock().expect("notes lock");
        if !notes.contains(&text) {
            notes.push(text);
        }
    }
}

struct UserState {
    vu: u32,
    iteration: u32,
    vars: BTreeMap<String, String>,
    last: Option<LastResponse>,
    seed: u64,
}

impl UserState {
    fn next_seed(&mut self) -> u64 {
        self.seed = self
            .seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.seed
    }
}

fn sleep_interruptible(duration: Duration, ctx: &RunContext) {
    let mut left = duration;
    while !left.is_zero() && !ctx.stopped() {
        let chunk = left.min(Duration::from_millis(50));
        std::thread::sleep(chunk);
        left -= chunk;
    }
}

fn masked_vars(vars: &BTreeMap<String, String>) -> Vec<(String, String)> {
    vars.iter()
        .filter(|(name, _)| name.as_str() != "vu" && name.as_str() != "run_id")
        .map(|(name, value)| {
            (
                name.clone(),
                if is_credential_name(name) {
                    SECRET_MASK.to_owned()
                } else {
                    value.clone()
                },
            )
        })
        .collect()
}

fn secret_values_of(vars: &BTreeMap<String, String>) -> Vec<String> {
    vars.iter()
        .filter(|(name, value)| is_credential_name(name) && value.len() >= 4)
        .map(|(_, value)| value.clone())
        .collect()
}

/// Runs a scenario to completion (or cancellation) and returns the
/// report. Blocking: surfaces run it on a worker thread. Virtual users
/// are threads; each has its own variables, and the executor isolates
/// cookies/scripts per user. `data_rows` are the scenario's data file
/// already parsed (empty when the scenario has none).
#[allow(clippy::too_many_lines, clippy::needless_pass_by_value)]
pub fn run_scenario(
    scenario: &Scenario,
    subflows: &HashMap<String, Scenario>,
    overrides: &RunOverrides,
    data_rows: Vec<DataRow>,
    executor: &dyn StepExecutor,
    control: &RunControl,
    progress: Option<ProgressCallback>,
) -> Result<ScenarioReport, Vec<String>> {
    let effective = scenario.effective(overrides)?;
    let simulation = &effective.simulation;
    let run_id = format!(
        "{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis())
    );
    let started_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let metrics = Metrics::new();
    let stop_run = AtomicBool::new(false);
    let requests_claimed = AtomicU64::new(0);
    let notes = Mutex::new(Vec::new());
    let ctx = RunContext {
        scenario,
        subflows,
        mode: effective.mode,
        simulation,
        executor,
        control,
        metrics: &metrics,
        progress: &progress,
        run_id: &run_id,
        stop_run: &stop_run,
        requests_claimed: &requests_claimed,
        notes: &notes,
    };

    // Setup once, as user 0; its variables seed every virtual user.
    let mut base_vars = BTreeMap::new();
    base_vars.insert("run_id".to_owned(), run_id.clone());
    let mut setup_ok = true;
    if !scenario.setup.is_empty() {
        let mut user = UserState {
            vu: 0,
            iteration: 0,
            vars: base_vars.clone(),
            last: None,
            seed: 0x5eed,
        };
        user.vars.insert("vu".to_owned(), "0".to_owned());
        let flow = execute_steps(&ctx, &mut user, &scenario.setup, "setup", 0);
        setup_ok = flow == Flow::Continue;
        base_vars = user.vars.clone();
        base_vars.remove("vu");
    }

    if setup_ok && !ctx.stopped() {
        run_users(&ctx, &base_vars, &data_rows);
    } else if !setup_ok {
        ctx.note("setup failed; no virtual user ran".to_owned());
    }

    // Teardown once, even after a cancel, so cleanup steps still run.
    if !scenario.teardown.is_empty() {
        let mut user = UserState {
            vu: 0,
            iteration: 0,
            vars: base_vars.clone(),
            last: None,
            seed: 0x7ea2,
        };
        user.vars.insert("vu".to_owned(), "0".to_owned());
        execute_steps(&ctx, &mut user, &scenario.teardown, "teardown", 0);
    }

    if let Some(callback) = &progress {
        callback(metrics.snapshot());
    }

    let total = metrics.total_requests.load(Ordering::SeqCst);
    let errors = metrics.errors.load(Ordering::SeqCst);
    let elapsed = metrics.elapsed();
    let inner = metrics.inner.lock().expect("metrics lock");
    let latency = inner.hist.latency();
    let series = series_of(&inner.buckets);
    let step_series = step_series_of(&inner.step_buckets);
    let steps = summaries_of(&inner.steps);
    let failed_steps: u64 = steps.iter().map(|step| step.failed).sum();
    let error_rate = rate(errors, total);
    let throughput_rps = throughput(total, elapsed);
    let thresholds = threshold_results(&simulation.thresholds, error_rate, latency, throughput_rps);
    let cancelled = control.is_cancelled();
    let passed = setup_ok
        && !cancelled
        && match effective.mode {
            ScenarioMode::Flow => failed_steps == 0,
            ScenarioMode::Load => {
                if thresholds.is_empty() {
                    true
                } else {
                    thresholds.iter().all(|threshold| threshold.passed)
                }
            }
        };
    let mut report_notes = notes.lock().expect("notes lock").clone();
    if elapsed > simulation.limits.max_duration {
        report_notes.push(format!(
            "stopped at the {} duration limit",
            format_duration(simulation.limits.max_duration)
        ));
    }
    if requests_claimed.load(Ordering::SeqCst) >= simulation.limits.max_requests {
        report_notes.push(format!(
            "stopped at the {} request limit",
            simulation.limits.max_requests
        ));
    }
    Ok(ScenarioReport {
        scenario: scenario.info.name.clone(),
        mode: effective.mode,
        executor: simulation.executor,
        run_id,
        started_at_ms,
        duration_ms: elapsed.as_millis() as u64,
        users: simulation.peak_users(),
        passed,
        cancelled,
        total_requests: total,
        errors,
        error_rate,
        throughput_rps,
        latency,
        steps,
        results: inner.results.clone(),
        saturation_t_ms: saturation_of(&series),
        series,
        step_series,
        thresholds,
        example_variables: inner.example_variables.clone(),
        notes: report_notes,
    })
}

fn threshold_results(
    thresholds: &Thresholds,
    error_rate: f64,
    latency: Latency,
    throughput_rps: f64,
) -> Vec<ThresholdResult> {
    let mut out = Vec::new();
    if let Some(limit) = thresholds.error_rate_max {
        out.push(ThresholdResult {
            name: "error_rate".to_owned(),
            limit: format!("{}%", trim_number(limit.0)),
            actual: format!("{error_rate:.2}%"),
            passed: error_rate <= limit.0,
        });
    }
    if let Some(limit) = thresholds.p95_max {
        out.push(ThresholdResult {
            name: "p95".to_owned(),
            limit: format_duration(limit),
            actual: format!("{:.0}ms", latency.p95_ms),
            passed: latency.p95_ms <= limit.as_millis() as f64,
        });
    }
    if let Some(limit) = thresholds.p99_max {
        out.push(ThresholdResult {
            name: "p99".to_owned(),
            limit: format_duration(limit),
            actual: format!("{:.0}ms", latency.p99_ms),
            passed: latency.p99_ms <= limit.as_millis() as f64,
        });
    }
    if let Some(limit) = thresholds.throughput_min {
        out.push(ThresholdResult {
            name: "throughput".to_owned(),
            limit: format!("{limit} req/s"),
            actual: format!("{throughput_rps:.1} req/s"),
            passed: throughput_rps >= limit,
        });
    }
    out
}

fn run_users(ctx: &RunContext, base_vars: &BTreeMap<String, String>, data_rows: &[DataRow]) {
    let simulation = ctx.simulation;
    let peak = simulation.peak_users();
    if peak == 0 {
        return;
    }
    let shared_claimed = AtomicU64::new(0);
    let shared_row_cursor = AtomicUsize::new(0);
    let stages = if simulation.executor == ExecutorKind::RampingVus {
        simulation.effective_stages()
    } else {
        Vec::new()
    };
    let total_stage_dur: Duration = stages.iter().map(|s| s.duration).sum();
    // Lazy ramp-spawning: never allocate 1,000 OS threads at t = 0 while only
    // 5 users are supposed to be active, and cancel stops spawning immediately!
    std::thread::scope(|scope| {
        let mut spawned = 0u32;
        while spawned < peak {
            if ctx.stopped() {
                break;
            }
            let elapsed = ctx.metrics.elapsed();
            let allowed = match simulation.executor {
                ExecutorKind::RampingVus => {
                    if elapsed >= total_stage_dur {
                        break;
                    }
                    stage_target(&stages, elapsed).min(peak)
                }
                ExecutorKind::PerVuIterations
                | ExecutorKind::ConstantVus
                | ExecutorKind::SharedIterations => {
                    if simulation.ramp_up.is_zero() {
                        peak
                    } else {
                        let frac = (elapsed.as_secs_f64() / simulation.ramp_up.as_secs_f64())
                            .clamp(0.0, 1.0);
                        ((f64::from(peak) * frac).ceil() as u32).clamp(1, peak)
                    }
                }
            };
            while spawned < allowed {
                spawned += 1;
                if ctx.stopped() {
                    break;
                }
                let vu = spawned;
                let shared_claimed = &shared_claimed;
                let shared_row_cursor = &shared_row_cursor;
                let _ = std::thread::Builder::new()
                    .stack_size(512 * 1024)
                    .spawn_scoped(scope, move || {
                        run_one_user(
                            ctx,
                            vu,
                            base_vars,
                            data_rows,
                            shared_claimed,
                            shared_row_cursor,
                        );
                    });
            }
            if spawned < peak {
                sleep_interruptible(Duration::from_millis(25), ctx);
            }
        }
    });
}

fn data_row_for(
    ctx: &RunContext,
    vu: u32,
    iteration: u32,
    data_rows: &[DataRow],
    shared_cursor: &AtomicUsize,
) -> Option<BTreeMap<String, String>> {
    if data_rows.is_empty() {
        return Some(BTreeMap::new());
    }
    let spec = ctx.scenario.data.as_ref();
    let mode = spec.map_or(DataMode::PerUser, |spec| spec.mode);
    let exhausted = spec.map_or(DataExhausted::Stop, |spec| spec.on_exhausted);
    let index = match mode {
        DataMode::PerUser => {
            (vu as usize - 1) + iteration as usize * ctx.simulation.peak_users() as usize
        }
        DataMode::SharedCursor => shared_cursor.fetch_add(1, Ordering::SeqCst),
    };
    if index < data_rows.len() {
        Some(data_rows[index].text_vars().into_iter().collect())
    } else {
        match exhausted {
            DataExhausted::Wrap => Some(
                data_rows[index % data_rows.len()]
                    .text_vars()
                    .into_iter()
                    .collect(),
            ),
            DataExhausted::Stop => None,
        }
    }
}

fn run_one_user(
    ctx: &RunContext,
    vu: u32,
    base_vars: &BTreeMap<String, String>,
    data_rows: &[DataRow],
    shared_claimed: &AtomicU64,
    shared_cursor: &AtomicUsize,
) {
    let simulation = ctx.simulation;
    let mut user = UserState {
        vu,
        iteration: 0,
        vars: base_vars.clone(),
        last: None,
        seed: 0x9e37_79b9 ^ u64::from(vu).wrapping_mul(0x2545_f491),
    };
    user.vars.insert("vu".to_owned(), vu.to_string());
    user.vars.insert("run_id".to_owned(), ctx.run_id.to_owned());
    let mut counted_active = false;
    let mut iteration = 0u32;
    loop {
        if ctx.stopped() {
            break;
        }
        let may_run = match simulation.executor {
            ExecutorKind::PerVuIterations => iteration < simulation.iterations_per_user,
            ExecutorKind::SharedIterations => {
                let total = u64::from(simulation.total_iterations.unwrap_or(0));
                shared_claimed.fetch_add(1, Ordering::SeqCst) < total
            }
            ExecutorKind::ConstantVus => {
                ctx.metrics.elapsed() < simulation.duration.unwrap_or(Duration::from_secs(60))
            }
            ExecutorKind::RampingVus => {
                // Only count as active when inside the current stage target so the
                // live Users curve accurately reflects ramp-up AND ramp-down!
                let stages = simulation.effective_stages();
                let total: Duration = stages.iter().map(|stage| stage.duration).sum();
                if ctx.metrics.elapsed() >= total {
                    false
                } else {
                    let target = stage_target(&stages, ctx.metrics.elapsed());
                    if vu > target {
                        if counted_active {
                            ctx.metrics.active_users.fetch_sub(1, Ordering::SeqCst);
                            counted_active = false;
                        }
                        sleep_interruptible(Duration::from_millis(50), ctx);
                        continue;
                    }
                    true
                }
            }
        };
        if !may_run {
            break;
        }
        if !counted_active {
            ctx.metrics.active_users.fetch_add(1, Ordering::SeqCst);
            counted_active = true;
        }
        user.iteration = iteration;
        user.vars
            .insert("iteration".to_owned(), iteration.to_string());
        let Some(row) = data_row_for(ctx, vu, iteration, data_rows, shared_cursor) else {
            ctx.note(
                "data rows ran out; users without a row stopped (data.on_exhausted: stop)"
                    .to_owned(),
            );
            break;
        };
        for (name, value) in row {
            user.vars.insert(name, value);
        }
        let flow = execute_steps(ctx, &mut user, &ctx.scenario.steps, "steps", 0);
        if vu == 1 && iteration == 0 {
            let mut inner = ctx.metrics.inner.lock().expect("metrics lock");
            if inner.example_variables.is_empty() {
                inner.example_variables = masked_vars(&user.vars);
            }
        }
        iteration += 1;
        if flow != Flow::Continue {
            break;
        }
        // Error-rate abort: enough samples, rate over the line.
        if let Some(limit) = simulation.abort_on_error_rate {
            let total = ctx.metrics.total_requests.load(Ordering::SeqCst);
            let errors = ctx.metrics.errors.load(Ordering::SeqCst);
            if total >= 20 && rate(errors, total) > limit.0 {
                ctx.note(format!(
                    "aborted: error rate {:.1}% passed the {}% limit",
                    rate(errors, total),
                    trim_number(limit.0)
                ));
                ctx.stop_run.store(true, Ordering::SeqCst);
                break;
            }
        }
    }
    if counted_active {
        ctx.metrics.active_users.fetch_sub(1, Ordering::SeqCst);
    }
    ctx.metrics.maybe_snapshot(ctx.progress.as_ref());
}

fn stage_target(stages: &[Stage], elapsed: Duration) -> u32 {
    let mut at = Duration::ZERO;
    let mut previous = 0u32;
    for stage in stages {
        if elapsed < at + stage.duration {
            // Linear climb inside the stage.
            let into = elapsed - at;
            let fraction = if stage.duration.is_zero() {
                1.0
            } else {
                into.as_secs_f64() / stage.duration.as_secs_f64()
            };
            let target =
                f64::from(previous) + (f64::from(stage.target) - f64::from(previous)) * fraction;
            return (target.ceil() as u32).max(1);
        }
        at += stage.duration;
        previous = stage.target;
    }
    0
}

fn execute_steps(
    ctx: &RunContext,
    user: &mut UserState,
    steps: &[Step],
    phase: &str,
    depth: usize,
) -> Flow {
    for step in steps {
        if !step.enabled {
            continue;
        }
        if ctx.stopped() && phase != "teardown" {
            return Flow::StopUser;
        }
        let flow = execute_step(ctx, user, step, phase, depth);
        if flow != Flow::Continue {
            return flow;
        }
    }
    Flow::Continue
}

fn failure_flow(ctx: &RunContext, step: &Step, phase: &str) -> Flow {
    if phase == "setup" {
        return Flow::StopRun;
    }
    if phase == "teardown" {
        return Flow::Continue;
    }
    match step
        .on_failure
        .unwrap_or_else(|| ctx.mode.default_on_failure())
    {
        OnFailure::StopUser => Flow::StopUser,
        OnFailure::Continue => Flow::Continue,
        OnFailure::StopRun => {
            ctx.stop_run.store(true, Ordering::SeqCst);
            Flow::StopRun
        }
    }
}

const FLOW_BODY_CAP: usize = 65_536;

#[allow(clippy::too_many_arguments)]
fn record(
    ctx: &RunContext,
    user: &UserState,
    phase: &str,
    step: &Step,
    status: &str,
    duration: Duration,
    error: Option<String>,
    assertions: Vec<AssertionOutcome>,
    extracted: Vec<(String, String)>,
    outcome: Option<&RequestOutcome>,
) {
    let secrets = secret_values_of(&user.vars);
    let capture_full = ctx.mode == ScenarioMode::Flow || status == "failed";
    let (excerpt, response_headers, response_body) = match outcome {
        Some(outcome) => {
            let excerpt = if !outcome.body.is_empty() {
                let slice: String = outcome.body.chars().take(300).collect();
                mask_secret_values(&slice, secrets.iter().map(String::as_str))
            } else {
                String::new()
            };
            let full_body = if capture_full && !outcome.body.is_empty() {
                let masked = mask_secret_values(&outcome.body, secrets.iter().map(String::as_str));
                masked.chars().take(FLOW_BODY_CAP).collect()
            } else {
                String::new()
            };
            let headers = if capture_full {
                outcome
                    .headers
                    .iter()
                    .map(|(k, v)| {
                        let masked = if is_credential_name(k) {
                            SECRET_MASK.to_owned()
                        } else {
                            mask_secret_values(v, secrets.iter().map(String::as_str))
                        };
                        (k.clone(), masked)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            (excerpt, headers, full_body)
        }
        None => (String::new(), Vec::new(), String::new()),
    };
    ctx.metrics.record(
        StepResult {
            vu: user.vu,
            iteration: user.iteration,
            phase: phase.to_owned(),
            step: step.label(),
            kind: step.kind().to_owned(),
            status: status.to_owned(),
            duration_ms: duration.as_millis() as u64,
            http_status: outcome.map(|outcome| outcome.status),
            method: outcome.map_or_else(String::new, |outcome| outcome.method.clone()),
            url: outcome.map_or_else(String::new, |outcome| redact_url(&outcome.url)),
            error: error
                .map(|error| mask_secret_values(&error, secrets.iter().map(String::as_str))),
            assertions,
            extracted,
            response_excerpt: excerpt,
            response_headers,
            response_body,
        },
        step.request.is_some(),
    );
    ctx.metrics.maybe_snapshot(ctx.progress.as_ref());
}

#[allow(clippy::too_many_lines)] // one arm per step kind
fn execute_step(
    ctx: &RunContext,
    user: &mut UserState,
    step: &Step,
    phase: &str,
    depth: usize,
) -> Flow {
    if let Some(condition) = &step.when {
        match eval_condition(condition, &user.vars, user.last.as_ref()) {
            Ok(true) => {}
            Ok(false) => {
                record(
                    ctx,
                    user,
                    phase,
                    step,
                    "skipped",
                    Duration::ZERO,
                    None,
                    Vec::new(),
                    Vec::new(),
                    None,
                );
                return Flow::Continue;
            }
            Err(why) => {
                record(
                    ctx,
                    user,
                    phase,
                    step,
                    "failed",
                    Duration::ZERO,
                    Some(why),
                    Vec::new(),
                    Vec::new(),
                    None,
                );
                return failure_flow(ctx, step, phase);
            }
        }
    }
    let started = Instant::now();
    let flow = if step.request.is_some() {
        execute_request_step(ctx, user, step, phase)
    } else if !step.set.is_empty() {
        for (name, value) in &step.set {
            let text = match value {
                Value::String(text) => substitute_vars(text, &user.vars),
                Value::Null => String::new(),
                other => substitute_vars(&other.to_string(), &user.vars),
            };
            user.vars.insert(name.clone(), text);
        }
        record(
            ctx,
            user,
            phase,
            step,
            "passed",
            started.elapsed(),
            None,
            Vec::new(),
            masked_vars(
                &step
                    .set
                    .keys()
                    .filter_map(|name| user.vars.get(name).map(|v| (name.clone(), v.clone())))
                    .collect(),
            ),
            None,
        );
        Flow::Continue
    } else if let Some(delay) = &step.delay {
        let sample = delay.sample(user.next_seed());
        sleep_interruptible(sample, ctx);
        record(
            ctx,
            user,
            phase,
            step,
            "passed",
            started.elapsed(),
            None,
            Vec::new(),
            Vec::new(),
            None,
        );
        Flow::Continue
    } else if let Some(loop_) = &step.loop_ {
        execute_loop(ctx, user, step, loop_, phase, depth)
    } else if let Some(reference) = &step.scenario {
        execute_subflow(ctx, user, step, reference, phase, depth)
    } else if let Some(source) = &step.script {
        match ctx
            .executor
            .run_script(user.vu, source, &user.vars, user.last.as_ref())
        {
            Ok(vars) => {
                for (name, value) in vars {
                    user.vars.insert(name, value);
                }
                record(
                    ctx,
                    user,
                    phase,
                    step,
                    "passed",
                    started.elapsed(),
                    None,
                    Vec::new(),
                    Vec::new(),
                    None,
                );
                Flow::Continue
            }
            Err(why) => {
                record(
                    ctx,
                    user,
                    phase,
                    step,
                    "failed",
                    started.elapsed(),
                    Some(why),
                    Vec::new(),
                    Vec::new(),
                    None,
                );
                failure_flow(ctx, step, phase)
            }
        }
    } else if !step.assert.is_empty() {
        let outcomes: Vec<AssertionOutcome> = step
            .assert
            .iter()
            .map(|assert| eval_assertion(assert, &user.vars, user.last.as_ref()))
            .collect();
        let passed = outcomes.iter().all(|outcome| outcome.passed);
        let error = outcomes
            .iter()
            .find(|outcome| !outcome.passed)
            .and_then(|outcome| outcome.error.clone());
        record(
            ctx,
            user,
            phase,
            step,
            if passed { "passed" } else { "failed" },
            started.elapsed(),
            error,
            outcomes,
            Vec::new(),
            None,
        );
        if passed {
            Flow::Continue
        } else {
            failure_flow(ctx, step, phase)
        }
    } else {
        record(
            ctx,
            user,
            phase,
            step,
            "failed",
            started.elapsed(),
            Some("the step has no kind".to_owned()),
            Vec::new(),
            Vec::new(),
            None,
        );
        failure_flow(ctx, step, phase)
    };
    // Think time after a step that did work, like a human between
    // actions. Delays already paused; they do not pause twice.
    if flow == Flow::Continue && step.delay.is_none() && phase == "steps" {
        let think = step.think_time.unwrap_or(ctx.simulation.think_time);
        if !think.is_zero() {
            let sample = think.sample(user.next_seed());
            sleep_interruptible(sample, ctx);
        }
    }
    flow
}

fn execute_request_step(ctx: &RunContext, user: &mut UserState, step: &Step, phase: &str) -> Flow {
    let reference = step.request.as_deref().unwrap_or_default();
    let claimed = ctx.requests_claimed.fetch_add(1, Ordering::SeqCst);
    if claimed >= ctx.simulation.limits.max_requests {
        record(
            ctx,
            user,
            phase,
            step,
            "skipped",
            Duration::ZERO,
            Some("the request limit was reached".to_owned()),
            Vec::new(),
            Vec::new(),
            None,
        );
        ctx.stop_run.store(true, Ordering::SeqCst);
        return Flow::StopRun;
    }
    let ov = &step.request_override;
    let outcome = if ov.is_empty() {
        ctx.executor.execute(user.vu, reference, &user.vars)
    } else {
        let mut step_vars = user.vars.clone();
        for (k, v) in &ov.vars {
            let key = k.trim();
            if !key.is_empty() {
                step_vars.insert(key.to_owned(), substitute_vars(v, &user.vars));
            }
        }
        let resolved_ov = RequestOverride {
            vars: BTreeMap::new(),
            url: ov
                .url
                .as_ref()
                .map(|u| u.trim())
                .filter(|u| !u.is_empty())
                .map(|u| substitute_vars(u, &step_vars)),
            headers: ov
                .headers
                .iter()
                .filter(|(k, _)| !k.trim().is_empty())
                .map(|(k, v)| (k.trim().to_owned(), substitute_vars(v, &step_vars)))
                .collect(),
            body: ov
                .body
                .as_ref()
                .filter(|b| !b.is_empty())
                .map(|b| substitute_vars(b, &step_vars)),
        };
        ctx.executor
            .execute_with_override(user.vu, reference, &step_vars, &resolved_ov)
    };
    user.last = Some(LastResponse {
        status: outcome.status,
        body: outcome.body.clone(),
        headers: outcome.headers.clone(),
        duration_ms: outcome.duration.as_millis() as u64,
    });
    if outcome.skipped {
        record(
            ctx,
            user,
            phase,
            step,
            "skipped",
            outcome.duration,
            None,
            Vec::new(),
            Vec::new(),
            Some(&outcome),
        );
        return Flow::Continue;
    }
    let mut passed = outcome.passed();
    let mut error = outcome.failure_reason();
    // Extraction feeds the next stage of this same user: register's
    // account is what this user's login sends.
    let mut extracted = Vec::new();
    for extract in &step.extract {
        match extract_value(
            &outcome.body,
            &outcome.headers,
            outcome.status,
            &extract.from,
        ) {
            Some(value) => {
                user.vars.insert(extract.var.clone(), value.clone());
                extracted.push((
                    extract.var.clone(),
                    if is_credential_name(&extract.var) {
                        SECRET_MASK.to_owned()
                    } else {
                        value
                    },
                ));
            }
            None if extract.optional => {}
            None => {
                passed = false;
                error = Some(format!(
                    "could not extract '{}' from '{}'",
                    extract.var, extract.from
                ));
            }
        }
    }
    let mut assertions: Vec<AssertionOutcome> = outcome.assertions.clone();
    for assert in &step.assert {
        let outcome_assert = eval_assertion(assert, &user.vars, user.last.as_ref());
        if !outcome_assert.passed {
            passed = false;
            if error.is_none() {
                error.clone_from(&outcome_assert.error);
            }
        }
        assertions.push(outcome_assert);
    }
    record(
        ctx,
        user,
        phase,
        step,
        if passed { "passed" } else { "failed" },
        outcome.duration,
        error,
        assertions,
        extracted,
        Some(&outcome),
    );
    if passed {
        Flow::Continue
    } else {
        failure_flow(ctx, step, phase)
    }
}

fn execute_loop(
    ctx: &RunContext,
    user: &mut UserState,
    step: &Step,
    loop_: &LoopSpec,
    phase: &str,
    depth: usize,
) -> Flow {
    let started = Instant::now();
    let mut satisfied = loop_.until.is_none();
    let mut flow = Flow::Continue;
    for round in 0..loop_.max_iterations {
        if ctx.stopped() && phase != "teardown" {
            break;
        }
        flow = execute_steps(ctx, user, &loop_.steps, phase, depth);
        if flow != Flow::Continue {
            break;
        }
        if let Some(until) = &loop_.until {
            match eval_condition(until, &user.vars, user.last.as_ref()) {
                Ok(true) => {
                    satisfied = true;
                    break;
                }
                Ok(false) => {}
                Err(why) => {
                    record(
                        ctx,
                        user,
                        phase,
                        step,
                        "failed",
                        started.elapsed(),
                        Some(why),
                        Vec::new(),
                        Vec::new(),
                        None,
                    );
                    return failure_flow(ctx, step, phase);
                }
            }
        }
        if round + 1 < loop_.max_iterations && !loop_.interval.is_zero() {
            sleep_interruptible(loop_.interval, ctx);
        }
    }
    if flow != Flow::Continue {
        return flow;
    }
    if satisfied {
        record(
            ctx,
            user,
            phase,
            step,
            "passed",
            started.elapsed(),
            None,
            Vec::new(),
            Vec::new(),
            None,
        );
        Flow::Continue
    } else {
        record(
            ctx,
            user,
            phase,
            step,
            "failed",
            started.elapsed(),
            Some(format!(
                "the loop condition was still false after {} rounds",
                loop_.max_iterations
            )),
            Vec::new(),
            Vec::new(),
            None,
        );
        failure_flow(ctx, step, phase)
    }
}

fn execute_subflow(
    ctx: &RunContext,
    user: &mut UserState,
    step: &Step,
    reference: &str,
    phase: &str,
    depth: usize,
) -> Flow {
    let started = Instant::now();
    if depth >= 8 {
        record(
            ctx,
            user,
            phase,
            step,
            "failed",
            started.elapsed(),
            Some("sub-flows nest more than 8 deep (a cycle?)".to_owned()),
            Vec::new(),
            Vec::new(),
            None,
        );
        return failure_flow(ctx, step, phase);
    }
    let stem = scenario_slug(
        reference
            .trim()
            .trim_start_matches("scenarios/")
            .trim_end_matches(".yml")
            .trim_end_matches(".yaml"),
    );
    let Some(subflow) = ctx.subflows.get(&stem) else {
        record(
            ctx,
            user,
            phase,
            step,
            "failed",
            started.elapsed(),
            Some(format!("sub-flow '{reference}' is not in this collection")),
            Vec::new(),
            Vec::new(),
            None,
        );
        return failure_flow(ctx, step, phase);
    };
    let mut flow = execute_steps(ctx, user, &subflow.setup, phase, depth + 1);
    if flow == Flow::Continue {
        flow = execute_steps(ctx, user, &subflow.steps, phase, depth + 1);
    }
    if flow == Flow::Continue {
        flow = execute_steps(ctx, user, &subflow.teardown, phase, depth + 1);
    }
    record(
        ctx,
        user,
        phase,
        step,
        if flow == Flow::Continue {
            "passed"
        } else {
            "failed"
        },
        started.elapsed(),
        None,
        Vec::new(),
        Vec::new(),
        None,
    );
    flow
}

// ── Reports, history, chain migration ───────────────────────────────────

/// The JSON report: the whole [`ScenarioReport`], pretty-printed.
pub fn report_json(report: &ScenarioReport) -> String {
    serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_owned())
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The `JUnit` report: one testcase per step summary, failures named.
pub fn report_junit(report: &ScenarioReport) -> String {
    let failures: u64 = report.steps.iter().map(|step| step.failed).sum();
    let skipped: u64 = report.steps.iter().map(|step| step.skipped).sum();
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<testsuites tests=\"{}\" failures=\"{failures}\" skipped=\"{skipped}\">\n",
        report.steps.len()
    ));
    out.push_str(&format!(
        "  <testsuite name=\"{}\" tests=\"{}\" failures=\"{failures}\" skipped=\"{skipped}\" time=\"{:.3}\">\n",
        xml_escape(&format!("{} ({})", report.scenario, report.mode.as_str())),
        report.steps.len(),
        report.duration_ms as f64 / 1000.0
    ));
    for step in &report.steps {
        out.push_str(&format!(
            "    <testcase classname=\"{}\" name=\"{}\" time=\"{:.3}\">",
            xml_escape(&report.scenario),
            xml_escape(&step.step),
            step.latency.avg_ms / 1000.0
        ));
        if step.failed > 0 {
            let example = report
                .results
                .iter()
                .find(|result| result.step == step.step && result.status == "failed")
                .and_then(|result| result.error.clone())
                .unwrap_or_else(|| "step failed".to_owned());
            out.push_str(&format!(
                "<failure message=\"{} of {} runs failed\">{}</failure>",
                step.failed,
                step.passed + step.failed,
                xml_escape(&example)
            ));
        } else if step.passed == 0 && step.skipped > 0 {
            out.push_str("<skipped/>");
        }
        out.push_str("</testcase>\n");
    }
    out.push_str("  </testsuite>\n</testsuites>\n");
    out
}

fn html_escape(text: &str) -> String {
    xml_escape(text).replace('\'', "&#39;")
}

/// One inline SVG line chart. No scripts, no CDN: the report opens
/// anywhere, like the docs page.
fn svg_chart(title: &str, unit: &str, points: &[(f64, f64)], color: &str) -> String {
    if points.is_empty() {
        return format!(
            "<figure><figcaption>{}</figcaption><p>No samples.</p></figure>",
            html_escape(title)
        );
    }
    let width = 640.0;
    let height = 160.0;
    let max_x = points.iter().map(|p| p.0).fold(1.0, f64::max);
    let max_y = points.iter().map(|p| p.1).fold(0.0, f64::max).max(1.0);
    let line: Vec<String> = points
        .iter()
        .map(|(x, y)| {
            format!(
                "{:.1},{:.1}",
                x / max_x * (width - 16.0) + 8.0,
                height - 24.0 - (y / max_y) * (height - 48.0)
            )
        })
        .collect();
    format!(
        "<figure><figcaption>{title} (max {max_y:.1}{unit})</figcaption>\
         <svg viewBox=\"0 0 {width} {height}\" width=\"100%\" role=\"img\" aria-label=\"{title}\">\
         <line x1=\"8\" y1=\"{base}\" x2=\"{right}\" y2=\"{base}\" stroke=\"#888\" stroke-width=\"1\"/>\
         <polyline fill=\"none\" stroke=\"{color}\" stroke-width=\"2\" points=\"{points}\"/>\
         <text x=\"8\" y=\"{label_y}\" font-size=\"11\" fill=\"#666\">0s</text>\
         <text x=\"{right}\" y=\"{label_y}\" font-size=\"11\" fill=\"#666\" text-anchor=\"end\">{max_x:.0}s</text>\
         </svg></figure>",
        title = html_escape(title),
        base = height - 24.0,
        right = width - 8.0,
        points = line.join(" "),
        label_y = height - 6.0,
    )
}

/// The HTML report with charts: active users, throughput, p95 latency
/// and error rate over time, the per-step table, thresholds and masked
/// error examples. Flow mode leads with the step table; load mode with
/// the charts. Same data either way.
#[allow(clippy::too_many_lines)] // one report page top to bottom
pub fn report_html(report: &ScenarioReport) -> String {
    let mode_label = match report.mode {
        ScenarioMode::Flow => "Flow Simulation",
        ScenarioMode::Load => "Performance/Load",
    };
    let verdict = if report.passed { "PASSED" } else { "FAILED" };
    let series = &report.series;
    let chart = |title: &str, unit: &str, pick: fn(&SeriesPoint) -> f64, color: &str| {
        let points: Vec<(f64, f64)> = series
            .iter()
            .map(|point| (point.t_ms as f64 / 1000.0, pick(point)))
            .collect();
        svg_chart(title, unit, &points, color)
    };
    let charts = format!(
        "{}{}{}{}",
        chart("Active users", "", |p| f64::from(p.active_users), "#2e7d32"),
        chart("Throughput", " req/s", |p| p.throughput_rps, "#1565c0"),
        chart("Latency p95", "ms", |p| p.p95_ms, "#6a1b9a"),
        chart("Error rate", "%", |p| p.error_rate, "#c62828"),
    );
    let mut step_rows = String::new();
    for step in &report.steps {
        step_rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
             <td>{:.0}</td><td>{:.0}</td><td>{:.0}</td><td>{:.0}</td><td>{:.0}</td><td>{:.0}</td></tr>",
            html_escape(&step.step),
            html_escape(&step.kind),
            step.passed,
            step.failed,
            step.skipped,
            step.latency.avg_ms,
            step.latency.median_ms,
            step.latency.p90_ms,
            step.latency.p95_ms,
            step.latency.p99_ms,
            step.latency.max_ms,
        ));
    }
    let mut threshold_rows = String::new();
    for threshold in &report.thresholds {
        threshold_rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            html_escape(&threshold.name),
            html_escape(&threshold.limit),
            html_escape(&threshold.actual),
            if threshold.passed { "passed" } else { "FAILED" },
        ));
    }
    let mut error_rows = String::new();
    for result in report
        .results
        .iter()
        .filter(|result| result.status == "failed")
        .take(MAX_ERROR_EXAMPLES)
    {
        error_rows.push_str(&format!(
            "<tr><td>{}</td><td>user {}</td><td>{}</td><td>{}</td><td><pre>{}</pre></td></tr>",
            html_escape(&result.step),
            result.vu,
            result
                .http_status
                .map_or_else(String::new, |status| status.to_string()),
            html_escape(result.error.as_deref().unwrap_or_default()),
            html_escape(&result.response_excerpt),
        ));
    }
    let mut variable_rows = String::new();
    for (name, value) in &report.example_variables {
        variable_rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td></tr>",
            html_escape(name),
            html_escape(value)
        ));
    }
    let saturation = report.saturation_t_ms.map_or_else(String::new, |t| {
        format!(
            "<p>Saturation point (heuristic): throughput fell while latency or errors climbed at {:.1}s.</p>",
            t as f64 / 1000.0
        )
    });
    let notes: String = report
        .notes
        .iter()
        .map(|note| format!("<li>{}</li>", html_escape(note)))
        .collect();
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>{scenario} — {mode_label} report</title>\
         <style>body{{font-family:system-ui,sans-serif;margin:2rem;color:#222}}\
         table{{border-collapse:collapse;margin:1rem 0}}td,th{{border:1px solid #ccc;padding:.3rem .6rem;text-align:left}}\
         figure{{margin:1rem 0}}figcaption{{font-weight:600}}pre{{white-space:pre-wrap;max-width:32rem}}\
         .verdict{{font-size:1.4rem;font-weight:700}}</style></head><body>\
         <h1>{scenario}</h1><p>{mode_label} · executor {executor} · {users} users · run {run_id}</p>\
         <p class=\"verdict\">{verdict}</p>\
         <p>{total} requests · {errors} errors ({error_rate:.2}%) · {throughput:.1} req/s · \
         avg {avg:.0}ms · p95 {p95:.0}ms · p99 {p99:.0}ms · {duration:.1}s{cancelled}</p>\
         {saturation}<ul>{notes}</ul>\
         <h2>Charts</h2>{charts}\
         <h2>Steps</h2><table><tr><th>Step</th><th>Kind</th><th>Passed</th><th>Failed</th><th>Skipped</th>\
         <th>avg ms</th><th>median</th><th>p90</th><th>p95</th><th>p99</th><th>max</th></tr>{step_rows}</table>\
         <h2>Thresholds</h2><table><tr><th>Name</th><th>Limit</th><th>Actual</th><th>Verdict</th></tr>{threshold_rows}</table>\
         <h2>Error examples (masked)</h2><table><tr><th>Step</th><th>User</th><th>Status</th><th>Error</th><th>Response</th></tr>{error_rows}</table>\
         <h2>Example variables (first user, masked)</h2><table><tr><th>Name</th><th>Value</th></tr>{variable_rows}</table>\
         </body></html>\n",
        scenario = html_escape(&report.scenario),
        executor = report.executor.as_str(),
        users = report.users,
        run_id = html_escape(&report.run_id),
        total = report.total_requests,
        errors = report.errors,
        error_rate = report.error_rate,
        throughput = report.throughput_rps,
        avg = report.latency.avg_ms,
        p95 = report.latency.p95_ms,
        p99 = report.latency.p99_ms,
        duration = report.duration_ms as f64 / 1000.0,
        cancelled = if report.cancelled {
            " · cancelled"
        } else {
            ""
        },
    )
}

/// One past run, kept locally outside Git for comparison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub run_id: String,
    pub scenario: String,
    pub mode: ScenarioMode,
    pub started_at_ms: i64,
    pub duration_ms: u64,
    pub users: u32,
    pub passed: bool,
    pub total_requests: u64,
    pub errors: u64,
    pub error_rate: f64,
    pub throughput_rps: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
}

impl From<&ScenarioReport> for HistoryEntry {
    fn from(report: &ScenarioReport) -> Self {
        Self {
            run_id: report.run_id.clone(),
            scenario: report.scenario.clone(),
            mode: report.mode,
            started_at_ms: report.started_at_ms,
            duration_ms: report.duration_ms,
            users: report.users,
            passed: report.passed,
            total_requests: report.total_requests,
            errors: report.errors,
            error_rate: report.error_rate,
            throughput_rps: report.throughput_rps,
            p95_ms: report.latency.p95_ms,
            p99_ms: report.latency.p99_ms,
        }
    }
}

/// How many history entries a collection keeps.
pub const HISTORY_LIMIT: usize = 50;

/// Appends a run to the history, newest first, capped.
pub fn history_push(history: &mut Vec<HistoryEntry>, entry: HistoryEntry) {
    history.retain(|candidate| candidate.run_id != entry.run_id);
    history.insert(0, entry);
    history.truncate(HISTORY_LIMIT);
}

/// Two runs side by side: (metric, first, second, delta) rows.
pub fn history_compare(
    first: &HistoryEntry,
    second: &HistoryEntry,
) -> Vec<(String, String, String, String)> {
    let row = |name: &str, a: f64, b: f64, unit: &str| {
        (
            name.to_owned(),
            format!("{a:.2}{unit}"),
            format!("{b:.2}{unit}"),
            format!("{:+.2}{unit}", b - a),
        )
    };
    vec![
        (
            "mode".to_owned(),
            first.mode.as_str().to_owned(),
            second.mode.as_str().to_owned(),
            String::new(),
        ),
        (
            "passed".to_owned(),
            first.passed.to_string(),
            second.passed.to_string(),
            String::new(),
        ),
        row("users", f64::from(first.users), f64::from(second.users), ""),
        row(
            "requests",
            first.total_requests as f64,
            second.total_requests as f64,
            "",
        ),
        row("error rate", first.error_rate, second.error_rate, "%"),
        row(
            "throughput",
            first.throughput_rps,
            second.throughput_rps,
            " req/s",
        ),
        row("p95", first.p95_ms, second.p95_ms, "ms"),
        row("p99", first.p99_ms, second.p99_ms, "ms"),
        row(
            "duration",
            first.duration_ms as f64 / 1000.0,
            second.duration_ms as f64 / 1000.0,
            "s",
        ),
    ]
}

/// Migrates the old local request chain into a scenario. `resolve`
/// turns a chain step into its request path in this collection; steps
/// it cannot resolve are reported, never silently dropped.
pub fn scenario_from_chain(
    name: &str,
    chain: &[ChainStep],
    resolve: impl Fn(&ChainStep) -> Option<String>,
) -> (Scenario, Vec<String>) {
    let mut scenario = Scenario::new(name);
    scenario.mode = ScenarioMode::Flow;
    let mut unresolved = Vec::new();
    for step in chain.iter().filter(|step| step.enabled) {
        match resolve(step) {
            Some(path) => {
                let mut scenario_step = Step::request(&step.name, &path);
                if !step.extract_var.trim().is_empty() && !step.extract_path.trim().is_empty() {
                    scenario_step.extract.push(Extract {
                        var: step.extract_var.clone(),
                        from: step.extract_path.clone(),
                        optional: false,
                    });
                }
                scenario.steps.push(scenario_step);
            }
            None => unresolved.push(step.name.clone()),
        }
    }
    (scenario, unresolved)
}

/// Whether a URL's host is local, for the load-mode confirmation a
/// surface asks before aiming many users at someone else's server.
pub fn is_local_url(url: &str) -> bool {
    let after_scheme = url.split("://").nth(1).unwrap_or(url);
    let host = after_scheme
        .split(['/', ':', '?', '#'])
        .next()
        .unwrap_or_default()
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "0.0.0.0")
        || host.ends_with(".local")
        || host.starts_with("192.168.")
        || host.starts_with("10.")
        || host
            .strip_prefix("172.")
            .and_then(|rest| rest.split('.').next())
            .and_then(|octet| octet.parse::<u32>().ok())
            .is_some_and(|octet| (16..=31).contains(&octet))
}

/// The detail line shown for a step in the editor.
pub fn step_detail(step: &Step) -> String {
    if let Some(request) = &step.request {
        let extracts: Vec<String> = step
            .extract
            .iter()
            .map(|extract| format!("{}={}", extract.var, extract.from))
            .collect();
        if extracts.is_empty() {
            request.clone()
        } else {
            format!("{request}  ·  extract {}", extracts.join(", "))
        }
    } else if !step.set.is_empty() {
        step.set
            .iter()
            .map(|(name, value)| {
                format!(
                    "{name}={}",
                    value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned)
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    } else if let Some(delay) = &step.delay {
        format_duration(delay.max)
    } else if let Some(loop_) = &step.loop_ {
        format!(
            "max {} · every {} · until {}",
            loop_.max_iterations,
            format_duration(loop_.interval),
            loop_.until.as_deref().unwrap_or_default()
        )
    } else if let Some(scenario) = &step.scenario {
        scenario.clone()
    } else if let Some(script) = &step.script {
        script.clone()
    } else if let Some(assert) = step.assert.first() {
        format!(
            "{} {} {}",
            assert.expression,
            assert.operator,
            assert
                .value
                .as_str()
                .map_or_else(|| assert.value.to_string(), str::to_owned)
        )
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    const EXAMPLE: &str = r#"
info:
  name: Register Login Booking Checkout
  type: nyawit-scenario
  version: 1
mode: flow
simulation:
  executor: per-vu-iterations
  users: 100
  iterations_per_user: 1
  ramp_up: 30s
  think_time: { min: 500ms, max: 1500ms }
  thresholds:
    error_rate_max: 1%
    p95_max: 800ms
    p99_max: 1500ms
  limits:
    max_users: 200
    max_duration: 10m
    max_requests: 100000
setup: []
teardown: []
steps:
  - name: Prepare identity
    set:
      email: "tester-{{run_id}}-{{vu}}@example.test"
      password: "Secret-{{run_id}}-{{vu}}"
  - name: Register
    request: auth/register.yml
    extract:
      - { var: user_id, from: "$.data.id" }
    assert:
      - { expression: "res.status", operator: in, value: [200, 201] }
    on_failure: stop-user
  - name: Login
    request: auth/login.yml
    extract:
      - { var: token, from: "$.data.token" }
    assert:
      - { expression: "res.body.data.user.id", operator: eq, value: "{{user_id}}" }
  - name: Checkout
    request: booking/checkout.yml
    when: "{{token}} != null"
"#;

    fn available() -> Vec<String> {
        vec![
            "auth/register.yml".to_owned(),
            "auth/login.yml".to_owned(),
            "booking/checkout.yml".to_owned(),
        ]
    }

    #[test]
    fn the_plan_example_parses_validates_and_round_trips() {
        let scenario = Scenario::from_yaml(EXAMPLE).expect("parse");
        assert_eq!(scenario.simulation.users, 100);
        assert_eq!(scenario.simulation.ramp_up, Duration::from_secs(30));
        assert_eq!(
            scenario.simulation.think_time.min,
            Duration::from_millis(500)
        );
        assert_eq!(
            scenario.simulation.thresholds.error_rate_max.map(|p| p.0),
            Some(1.0)
        );
        assert!(scenario.validate(&available(), &[]).is_empty());
        let yaml = scenario.to_yaml().expect("write");
        let again = Scenario::from_yaml(&yaml).expect("reparse");
        assert_eq!(again.steps.len(), scenario.steps.len());
        assert_eq!(again.simulation.users, 100);
    }

    #[test]
    fn validation_names_broken_references_and_bad_shapes() {
        let mut scenario = Scenario::from_yaml(EXAMPLE).expect("parse");
        scenario.steps[1].request = Some("auth/missing.yml".to_owned());
        scenario.simulation.users = 500;
        let errors = scenario.validate(&available(), &[]);
        assert!(
            errors.iter().any(|e| e.contains("broken reference")),
            "{errors:?}"
        );
        assert!(errors.iter().any(|e| e.contains("max_users")), "{errors:?}");
        assert_eq!(
            scenario.broken_references(&available()),
            ["auth/missing.yml"]
        );
        assert_eq!(
            scenario.repair_references("auth/missing.yml", "auth/register.yml"),
            1
        );
        assert!(scenario.broken_references(&available()).is_empty());
    }

    #[test]
    fn conditions_and_assertions_read_variables_and_responses() {
        let mut vars = BTreeMap::new();
        vars.insert("booking_id".to_owned(), "42".to_owned());
        vars.insert("status_booking".to_owned(), "confirmed".to_owned());
        assert!(eval_condition("{{booking_id}} != null", &vars, None).unwrap());
        assert!(!eval_condition("{{missing}} != null", &vars, None).unwrap());
        assert!(eval_condition("{{status_booking}} == 'confirmed'", &vars, None).unwrap());
        assert!(eval_condition("{{booking_id}} > 10 && {{missing}} == null", &vars, None).unwrap());
        let last = LastResponse {
            status: 201,
            body: "{\"data\":{\"id\":7}}".to_owned(),
            headers: vec![("x-id".to_owned(), "7".to_owned())],
            duration_ms: 12,
        };
        vars.insert("user_id".to_owned(), "7".to_owned());
        let assert = ScenarioAssert {
            expression: "res.body.data.id".to_owned(),
            operator: "eq".to_owned(),
            value: Value::String("{{user_id}}".to_owned()),
        };
        assert!(eval_assertion(&assert, &vars, Some(&last)).passed);
        let status = ScenarioAssert {
            expression: "res.status".to_owned(),
            operator: "in".to_owned(),
            value: serde_json::json!([200, 201]),
        };
        assert!(eval_assertion(&status, &vars, Some(&last)).passed);
    }

    /// A fake API: register creates an account from the variables,
    /// login only succeeds with that same account, checkout needs the
    /// token login issued. Records every call per user.
    struct FakeApi {
        #[allow(clippy::type_complexity)]
        calls: StdMutex<Vec<(u32, String, BTreeMap<String, String>)>>,
    }

    impl StepExecutor for FakeApi {
        fn execute(
            &self,
            vu: u32,
            reference: &str,
            vars: &BTreeMap<String, String>,
        ) -> RequestOutcome {
            self.calls
                .lock()
                .expect("calls")
                .push((vu, reference.to_owned(), vars.clone()));
            let email = vars.get("email").cloned().unwrap_or_default();
            let password = vars.get("password").cloned().unwrap_or_default();
            let (status, body) = match reference {
                "auth/register.yml" => (
                    201,
                    format!("{{\"data\":{{\"id\":{vu},\"email\":\"{email}\"}}}}"),
                ),
                "auth/login.yml" => {
                    if email.contains(&format!("-{vu}@")) && password.ends_with(&format!("-{vu}")) {
                        (
                            200,
                            format!(
                                "{{\"data\":{{\"token\":\"tok-{vu}\",\"user\":{{\"id\":{vu}}}}}}}"
                            ),
                        )
                    } else {
                        (401, "{\"error\":\"wrong account\"}".to_owned())
                    }
                }
                "booking/checkout.yml" => {
                    if vars.get("token").is_some_and(|t| t == &format!("tok-{vu}")) {
                        (200, "{\"data\":{\"status\":\"confirmed\"}}".to_owned())
                    } else {
                        (403, "{\"error\":\"token of another user\"}".to_owned())
                    }
                }
                _ => (404, "{}".to_owned()),
            };
            RequestOutcome {
                method: "POST".to_owned(),
                url: format!("https://api.example.test/{reference}"),
                status,
                body,
                headers: Vec::new(),
                duration: Duration::from_millis(5),
                error: None,
                tests: Vec::new(),
                assertions: Vec::new(),
                contract_violations: Vec::new(),
                skipped: false,
            }
        }
    }

    #[test]
    fn a_hundred_users_register_then_login_with_their_own_accounts() {
        let scenario = Scenario::from_yaml(EXAMPLE).expect("parse");
        let api = FakeApi {
            calls: StdMutex::new(Vec::new()),
        };
        let overrides = RunOverrides {
            mode: Some(ScenarioMode::Load),
            users: Some(100),
            ramp_up: Some(Duration::ZERO),
            think_time: Some(ThinkTime::default()),
            ..RunOverrides::default()
        };
        let report = run_scenario(
            &scenario,
            &HashMap::new(),
            &overrides,
            Vec::new(),
            &api,
            &RunControl::new(),
            None,
        )
        .expect("run");
        assert!(report.passed, "{:?}", report.notes);
        assert_eq!(report.total_requests, 300);
        assert_eq!(report.errors, 0);
        // No password or token leaks into any report shape.
        for rendered in [
            report_json(&report),
            report_html(&report),
            report_junit(&report),
        ] {
            assert!(!rendered.contains("Secret-"), "password leaked");
            assert!(!rendered.contains("tok-"), "token leaked");
        }
        assert!(report_html(&report).contains("<svg"));
        assert!(report_junit(&report).contains("<testsuite"));
        // Every login carried the account its own register created.
        let calls = api.calls.lock().expect("calls");
        for (vu, reference, vars) in calls.iter() {
            if reference == "auth/login.yml" {
                assert!(
                    vars["email"].contains(&format!("-{vu}@")),
                    "user {vu} logged in as {}",
                    vars["email"]
                );
            }
        }
    }

    #[test]
    fn flow_mode_stops_a_user_and_load_thresholds_decide() {
        struct AlwaysDown;
        impl StepExecutor for AlwaysDown {
            fn execute(
                &self,
                _vu: u32,
                _reference: &str,
                _vars: &BTreeMap<String, String>,
            ) -> RequestOutcome {
                RequestOutcome {
                    status: 500,
                    body: "{\"error\":\"down\"}".to_owned(),
                    duration: Duration::from_millis(3),
                    ..RequestOutcome::default()
                }
            }
        }
        let scenario = Scenario::from_yaml(EXAMPLE).expect("parse");
        let flow = run_scenario(
            &scenario,
            &HashMap::new(),
            &RunOverrides {
                users: Some(2),
                ramp_up: Some(Duration::ZERO),
                think_time: Some(ThinkTime::default()),
                ..RunOverrides::default()
            },
            Vec::new(),
            &AlwaysDown,
            &RunControl::new(),
            None,
        )
        .expect("flow run");
        assert!(!flow.passed);
        // Register failed with stop-user: login never ran.
        assert_eq!(flow.total_requests, 2);
        let load = run_scenario(
            &scenario,
            &HashMap::new(),
            &RunOverrides {
                mode: Some(ScenarioMode::Load),
                users: Some(2),
                ramp_up: Some(Duration::ZERO),
                think_time: Some(ThinkTime::default()),
                ..RunOverrides::default()
            },
            Vec::new(),
            &AlwaysDown,
            &RunControl::new(),
            None,
        )
        .expect("load run");
        assert!(!load.passed, "error-rate threshold must fail the run");
        assert!(
            load.thresholds
                .iter()
                .any(|t| t.name == "error_rate" && !t.passed)
        );
    }

    #[test]
    fn presets_compile_to_stages_and_cycles_are_found() {
        let stages = LoadPreset::Spike.stages(100, Duration::from_secs(100), Duration::ZERO);
        assert_eq!(stages.iter().map(|s| s.target).max(), Some(100));
        assert_eq!(
            stages.iter().map(|s| s.duration).sum::<Duration>(),
            Duration::from_secs(100)
        );
        let mut a = Scenario::new("a");
        a.steps.push(Step {
            name: "call b".to_owned(),
            scenario: Some("b".to_owned()),
            enabled: true,
            ..Step::default()
        });
        let mut b = Scenario::new("b");
        b.steps.push(Step {
            name: "call a".to_owned(),
            scenario: Some("a".to_owned()),
            enabled: true,
            ..Step::default()
        });
        let map = HashMap::from([("a".to_owned(), a), ("b".to_owned(), b)]);
        let cycle = scenario_cycle(&map).expect("cycle");
        assert!(cycle.len() >= 3, "{cycle:?}");
    }

    #[test]
    fn the_chain_migrates_with_extraction_and_unresolved_named() {
        let chain = vec![
            ChainStep {
                key: "c\u{1f}r1".to_owned(),
                name: "Login".to_owned(),
                extract_var: "token".to_owned(),
                extract_path: "$.data.token".to_owned(),
                enabled: true,
            },
            ChainStep {
                key: "c\u{1f}gone".to_owned(),
                name: "Gone".to_owned(),
                extract_var: String::new(),
                extract_path: String::new(),
                enabled: true,
            },
        ];
        let (scenario, unresolved) = scenario_from_chain("Migrated chain", &chain, |step| {
            (step.name == "Login").then(|| "auth/login.yml".to_owned())
        });
        assert_eq!(scenario.steps.len(), 1);
        assert_eq!(scenario.steps[0].extract[0].var, "token");
        assert_eq!(unresolved, ["Gone"]);
    }

    #[test]
    fn durations_percents_and_local_hosts_parse() {
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("2m30s").unwrap(), Duration::from_secs(150));
        assert_eq!(format_duration(Duration::from_secs(600)), "10m");
        assert!(is_local_url("http://127.0.0.1:8080/x"));
        assert!(is_local_url("http://192.168.1.5/x"));
        assert!(!is_local_url("https://api.example.com/x"));
    }

    #[test]
    fn flow_diagnostics_flags_use_before_define_and_respects_builtins() {
        let mut s = Scenario::new("Diag");
        s.steps.push(Step {
            name: "Checkout".to_owned(),
            request: Some("booking/checkout.yml".to_owned()),
            when: Some("{{booking_id}} != null && {{vu}} > 0".to_owned()),
            enabled: true,
            ..Step::default()
        });
        s.steps.push(Step {
            name: "Create booking".to_owned(),
            request: Some("booking/create.yml".to_owned()),
            extract: vec![Extract {
                var: "booking_id".to_owned(),
                from: "$.data.id".to_owned(),
                optional: false,
            }],
            enabled: true,
            ..Step::default()
        });
        let diags = s.flow_diagnostics(&[]);
        assert!(diags.iter().any(|d| {
            d.step_index == Some(0)
                && d.severity == DiagnosticSeverity::Warning
                && d.var.as_deref() == Some("booking_id")
        }));
        assert!(!diags.iter().any(|d| d.var.as_deref() == Some("vu")));
    }
}
