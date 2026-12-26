use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

/// Per-variable metadata, as Bruno environment files carry it alongside
/// each value. A variable without an entry is enabled, not secret, and
/// has no description or declared type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVarMeta {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub var_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn default_enabled() -> bool {
    true
}

impl Default for EnvVarMeta {
    fn default() -> Self {
        Self {
            enabled: true,
            secret: false,
            var_type: None,
            description: None,
        }
    }
}

/// A named set of `{{variable}}` values.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppEnvironment {
    pub id: String,
    pub name: String,
    pub variables: HashMap<String, String>,
    pub is_active: bool,
    /// Metadata per variable name (Bruno's `enabled`/`secret`/`type`/
    /// `description`); absent entries are the defaults.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub var_meta: BTreeMap<String, EnvVarMeta>,
    /// The parent environment (by name, same scope) this one inherits
    /// from, Bruno's `extends`: the child's own variables win.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
}

impl AppEnvironment {
    /// Whether the named variable is enabled here (default: yes).
    pub fn var_enabled(&self, name: &str) -> bool {
        self.var_meta.get(name).is_none_or(|meta| meta.enabled)
    }

    /// Whether the named variable is marked secret here.
    pub fn var_secret(&self, name: &str) -> bool {
        self.var_meta.get(name).is_some_and(|meta| meta.secret)
    }
}

/// How one variable stands between two environments being compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvDiffKind {
    /// Same value (and enabled state) on both sides.
    Same,
    /// Present on both sides, value or enabled state differs.
    Different,
    /// Only in the first environment.
    OnlyFirst,
    /// Only in the second environment.
    OnlySecond,
}

/// One row of [`compare_environments`]. Values are the stored ones;
/// `secret` says the UI must mask them rather than show them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvDiff {
    pub key: String,
    pub kind: EnvDiffKind,
    pub first: Option<String>,
    pub second: Option<String>,
    pub secret: bool,
}

/// Compares two environments variable by variable, sorted by key:
/// what only one side has, what differs, and what already matches.
/// Disabled variables still compare (a disabled variable is a choice
/// worth seeing), and a difference in enabled state counts as
/// different even when the values match.
pub fn compare_environments(first: &AppEnvironment, second: &AppEnvironment) -> Vec<EnvDiff> {
    let keys: std::collections::BTreeSet<&String> = first
        .variables
        .keys()
        .chain(second.variables.keys())
        .collect();
    keys.into_iter()
        .map(|key| {
            let a = first.variables.get(key);
            let b = second.variables.get(key);
            let kind = match (a, b) {
                (Some(_), None) => EnvDiffKind::OnlyFirst,
                (None, Some(_)) => EnvDiffKind::OnlySecond,
                (Some(x), Some(y))
                    if x == y && first.var_enabled(key) == second.var_enabled(key) =>
                {
                    EnvDiffKind::Same
                }
                _ => EnvDiffKind::Different,
            };
            EnvDiff {
                key: key.clone(),
                kind,
                first: a.cloned(),
                second: b.cloned(),
                secret: first.var_secret(key) || second.var_secret(key),
            }
        })
        .collect()
}

/// The name a duplicate of `base` gets among `existing`: `base copy`,
/// then `base copy 2`, `base copy 3`, … — the first that is free
/// (compared case-insensitively, as environment files share a folder).
pub fn duplicate_environment_name<'a>(
    base: &str,
    existing: impl IntoIterator<Item = &'a str>,
) -> String {
    let taken: Vec<String> = existing.into_iter().map(str::to_lowercase).collect();
    let mut candidate = format!("{base} copy");
    let mut n = 2;
    while taken.contains(&candidate.to_lowercase()) {
        candidate = format!("{base} copy {n}");
        n += 1;
    }
    candidate
}

/// The id of the global-scope environment: an ordinary
/// [`AppEnvironment`] whose id is this fixed value is the global scope,
/// the lowest-precedence layer of variable resolution (see
/// [`merged_variables`]). It is a convention over the existing store —
/// there is no separate global store — and it is never the id the app
/// mints for a new environment (those are UUIDs), so such an environment
/// only appears when one is imported or seeded with this id. Its display
/// name is [`GLOBAL_ENVIRONMENT_NAME`].
pub const GLOBAL_ENVIRONMENT_ID: &str = "global";

/// The display name of the global-scope environment.
pub const GLOBAL_ENVIRONMENT_NAME: &str = "Global";

/// Whether `env` is the global scope, by the fixed id convention.
pub fn is_global_environment(env: &AppEnvironment) -> bool {
    env.id == GLOBAL_ENVIRONMENT_ID
}

/// The global-scope environment among `environments`, if one is stored.
pub fn global_environment(environments: &[AppEnvironment]) -> Option<&AppEnvironment> {
    environments.iter().find(|env| is_global_environment(env))
}

/// The environment a request of a collection is resolved with: the
/// global scope's variables, overridden by `collection_variables`,
/// overridden by the active environment's — the last layer that names a
/// variable wins. Dynamic tokens (`{{$guid}}` and friends) still win over
/// every layer; that is [`crate::template::substitute`]'s rule, unchanged.
///
/// The result carries the active environment's id, name and active flag
/// (so callers that persist script changes by id keep writing to it), or
/// the global environment's when there is no active one, or a synthetic
/// empty identity when only collection variables apply. `None` comes back
/// only when no layer defines anything, so callers can pass the result
/// straight to `resolve`-style APIs that take an optional environment.
///
/// Extends `variables`/`var_meta` with one environment layer, value
/// and metadata together: the metadata that survives a merge always
/// describes the value that won it. A variable this layer disables
/// does not enter, so a lower layer's value shows through *with the
/// lower layer's metadata* — a disabled non-secret entry above a
/// secret value must not unmark the secret that still resolves, and
/// a disabled entry above a plain value must not leave the merged
/// view claiming a resolvable variable is disabled. A metadata-only
/// entry (a secret slot whose value lives in local app data) is
/// kept while no value has won the name, and a secret slot above a
/// plain value marks that value secret: when in doubt, the merged
/// view over-marks, never under-marks.
fn extend_env(
    variables: &mut HashMap<String, String>,
    var_meta: &mut BTreeMap<String, EnvVarMeta>,
    env: &AppEnvironment,
) {
    for (name, value) in &env.variables {
        if !env.var_enabled(name) {
            continue;
        }
        variables.insert(name.clone(), value.clone());
        match env.var_meta.get(name) {
            Some(meta) => {
                var_meta.insert(name.clone(), meta.clone());
            }
            None => {
                var_meta.remove(name);
            }
        }
    }
    for (name, meta) in &env.var_meta {
        if env.variables.contains_key(name) {
            continue;
        }
        match var_meta.get_mut(name) {
            // A secret slot over a winning value (or an earlier slot)
            // only ever adds the secret mark.
            Some(existing) => existing.secret |= meta.secret,
            None => {
                var_meta.insert(name.clone(), meta.clone());
            }
        }
    }
}

/// The environment viewed through its `extends` chain: parents first
/// (each looked up by name among `candidates`, cycle-safe), the child
/// last so its own values win. The result is a plain environment with
/// no parent — merging is computed at runtime and never written back,
/// exactly as Bruno treats inheritance. A missing parent ends the
/// chain; disabled variables of every layer stay out.
pub fn flattened(env: &AppEnvironment, candidates: &[AppEnvironment]) -> AppEnvironment {
    let mut chain: Vec<&AppEnvironment> = Vec::new();
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut current = env;
    loop {
        chain.push(current);
        let Some(parent_name) = current.extends.as_ref() else {
            break;
        };
        if !seen.insert(parent_name.clone()) {
            break;
        }
        match candidates.iter().find(|c| &c.name == parent_name) {
            Some(parent) => current = parent,
            None => break,
        }
    }
    chain.reverse();
    let mut out = env.clone();
    out.variables = HashMap::new();
    out.var_meta = BTreeMap::new();
    // The link stays: runtime sees the flattened variables, but a
    // later save must still know this environment extends its
    // parent, or the inherited variables get baked into its file.
    out.extends.clone_from(&env.extends);
    for layer in chain {
        extend_env(&mut out.variables, &mut out.var_meta, layer);
    }
    out
}

/// `env` with `process.env.*` entries injected from a parsed `.env`
/// file, so `{{process.env.API_KEY}}` resolves like any variable —
/// Bruno's way of keeping secrets out of the committed files. Every
/// injected entry is marked secret here, at the source: a `.env`
/// file is where credentials live, so no consumer of the merged
/// view (the extension host above all) may treat `process.env.*`
/// as an ordinary readable variable.
pub fn with_process_env(env: &AppEnvironment, process: &HashMap<String, String>) -> AppEnvironment {
    let mut out = env.clone();
    for (key, value) in process {
        let name = format!("process.env.{key}");
        out.variables.insert(name.clone(), value.clone());
        out.var_meta.insert(
            name,
            EnvVarMeta {
                enabled: true,
                secret: true,
                var_type: None,
                description: None,
            },
        );
    }
    out
}

/// Parses a `.env` file: `KEY=VALUE` lines, `#` comments, optional
/// `export` prefix and single/double quotes around values.
pub fn parse_dotenv(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let value = value.trim();
        let value = if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        out.insert(key.to_owned(), value.to_owned());
    }
    out
}

/// [`merged_variables`] with one more layer between the collection
/// variables and the active environment: `scoped`, the environments
/// that belong to the request's own collection (a Bruno folder
/// collection's `environments/` files). They apply automatically to
/// that collection's requests — over the workspace's global scope and
/// the collection variables, under an explicitly chosen active
/// environment — and never leak into another collection's requests,
/// because the caller only hands over the owning collection's envs.
/// The global scope itself stays workspace-local: it is whichever
/// global-id environment the current workspace loaded, nothing shared
/// across workspaces.
pub fn merged_variables_scoped(
    collection_variables: &BTreeMap<String, String>,
    global: Option<&AppEnvironment>,
    scoped: &[&AppEnvironment],
    active: Option<&AppEnvironment>,
) -> Option<AppEnvironment> {
    merged_variables_scoped_with_secrets(
        collection_variables,
        &std::collections::BTreeSet::new(),
        global,
        scoped,
        active,
    )
}

/// [`merged_variables_scoped`] where the collection layer carries
/// secret variables (collection/folder `secret_variables`, already
/// folded into `collection_variables` by the caller): the names in
/// `collection_secret_names` are marked secret in the merged view
/// here, at the merge source, so the flag travels with the winning
/// value exactly like an environment's own secret mark. A plain
/// collection variable overriding a secret global one unmarks it
/// (the plain value is what resolves); a secret collection variable
/// overriding a plain global one marks it. Callers that fold secret
/// values into the collection layer must use this form — the plain
/// form would present those values as ordinary variables.
pub fn merged_variables_scoped_with_secrets(
    collection_variables: &BTreeMap<String, String>,
    collection_secret_names: &std::collections::BTreeSet<String>,
    global: Option<&AppEnvironment>,
    scoped: &[&AppEnvironment],
    active: Option<&AppEnvironment>,
) -> Option<AppEnvironment> {
    if global.is_none() && active.is_none() && collection_variables.is_empty() && scoped.is_empty()
    {
        return None;
    }
    let active_is_global = active.is_some_and(is_global_environment);
    let mut variables: HashMap<String, String> = HashMap::new();
    let mut var_meta: BTreeMap<String, EnvVarMeta> = BTreeMap::new();
    match global {
        Some(global) => extend_env(&mut variables, &mut var_meta, global),
        // The active environment is the global scope and no global was
        // handed over separately: it still forms the bottom layer.
        None if active_is_global => {
            let active = active.expect("checked above");
            extend_env(&mut variables, &mut var_meta, active);
        }
        None => {}
    }
    for (name, value) in collection_variables {
        variables.insert(name.clone(), value.clone());
        if collection_secret_names.contains(name) {
            var_meta.insert(
                name.clone(),
                EnvVarMeta {
                    enabled: true,
                    secret: true,
                    var_type: None,
                    description: None,
                },
            );
        } else {
            var_meta.remove(name);
        }
    }
    for env in scoped {
        if is_global_environment(env) {
            continue;
        }
        extend_env(&mut variables, &mut var_meta, env);
    }
    if let Some(active) = active.filter(|active| !is_global_environment(active)) {
        extend_env(&mut variables, &mut var_meta, active);
    }
    let (id, name, is_active) = match active {
        Some(active) => (active.id.clone(), active.name.clone(), active.is_active),
        None => match global {
            Some(global) => (global.id.clone(), global.name.clone(), global.is_active),
            None => (String::new(), "Merged".to_owned(), false),
        },
    };
    Some(AppEnvironment {
        id,
        name,
        variables,
        is_active,
        var_meta,
        extends: None,
    })
}

/// When the active environment *is* the global scope it is applied once,
/// as the global layer: collection variables still override it, rather
/// than the same map winning again as the top layer.
pub fn merged_variables(
    collection_variables: &BTreeMap<String, String>,
    global: Option<&AppEnvironment>,
    active: Option<&AppEnvironment>,
) -> Option<AppEnvironment> {
    merged_variables_scoped(collection_variables, global, &[], active)
}

/// [`merged_variables`] with collection/folder secret names, as in
/// [`merged_variables_scoped_with_secrets`].
pub fn merged_variables_with_secrets(
    collection_variables: &BTreeMap<String, String>,
    collection_secret_names: &std::collections::BTreeSet<String>,
    global: Option<&AppEnvironment>,
    active: Option<&AppEnvironment>,
) -> Option<AppEnvironment> {
    merged_variables_scoped_with_secrets(
        collection_variables,
        collection_secret_names,
        global,
        &[],
        active,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template::{substitute, unresolved_tokens};

    fn env(id: &str, name: &str, vars: &[(&str, &str)], is_active: bool) -> AppEnvironment {
        AppEnvironment {
            id: id.to_owned(),
            name: name.to_owned(),
            variables: vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            is_active,
            var_meta: BTreeMap::new(),
            extends: None,
        }
    }

    #[test]
    fn comparing_names_every_kind_of_difference() {
        let mut a = env(
            "a",
            "Staging",
            &[("same", "1"), ("diff", "x"), ("only_a", "y"), ("tok", "s1")],
            false,
        );
        let mut b = env(
            "b",
            "Production",
            &[("same", "1"), ("diff", "z"), ("only_b", "w"), ("tok", "s2")],
            false,
        );
        a.var_meta.insert(
            "tok".into(),
            EnvVarMeta {
                secret: true,
                ..Default::default()
            },
        );
        b.var_meta.insert(
            "same".into(),
            EnvVarMeta {
                enabled: false,
                ..Default::default()
            },
        );
        let diffs = compare_environments(&a, &b);
        let kinds: Vec<(&str, EnvDiffKind)> =
            diffs.iter().map(|d| (d.key.as_str(), d.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("diff", EnvDiffKind::Different),
                ("only_a", EnvDiffKind::OnlyFirst),
                ("only_b", EnvDiffKind::OnlySecond),
                // Same value, but disabled on one side: still a difference.
                ("same", EnvDiffKind::Different),
                ("tok", EnvDiffKind::Different),
            ]
        );
        assert!(
            diffs.last().unwrap().secret,
            "secret is flagged for masking"
        );
        assert_eq!(diffs[1].second, None);
    }

    #[test]
    fn duplicate_names_step_until_free() {
        assert_eq!(
            duplicate_environment_name("Staging", ["Staging"]),
            "Staging copy"
        );
        assert_eq!(
            duplicate_environment_name("Staging", ["Staging", "staging COPY"]),
            "Staging copy 2"
        );
        assert_eq!(
            duplicate_environment_name("Staging", ["Staging copy", "Staging copy 2"]),
            "Staging copy 3"
        );
    }

    fn collection_vars(vars: &[(&str, &str)]) -> BTreeMap<String, String> {
        vars.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn merged_layers_resolve_global_then_collection_then_active() {
        let global = env(
            GLOBAL_ENVIRONMENT_ID,
            GLOBAL_ENVIRONMENT_NAME,
            &[("shared", "global"), ("g", "g"), ("c", "g")],
            false,
        );
        let collection = collection_vars(&[("shared", "collection"), ("c", "collection")]);
        let active = env("env-1", "Staging", &[("shared", "active")], true);

        let merged =
            merged_variables(&collection, Some(&global), Some(&active)).expect("layers apply");
        assert_eq!(merged.id, "env-1", "identity comes from the active env");
        assert_eq!(merged.name, "Staging");
        assert!(merged.is_active);
        assert_eq!(merged.variables["shared"], "active", "active wins last");
        assert_eq!(
            merged.variables["c"], "collection",
            "collection beats global"
        );
        assert_eq!(merged.variables["g"], "g", "global fills the rest");
        assert_eq!(
            substitute("{{shared}}/{{c}}/{{g}}", Some(&merged)),
            "active/collection/g"
        );
    }

    #[test]
    fn a_collection_environment_layers_over_collection_variables_under_active() {
        let global = env(
            GLOBAL_ENVIRONMENT_ID,
            GLOBAL_ENVIRONMENT_NAME,
            &[("shared", "global"), ("g", "g")],
            false,
        );
        let collection = collection_vars(&[("shared", "collection"), ("c", "collection")]);
        let scoped = env(
            "oc-servertest",
            "Servertest",
            &[("shared", "scoped"), ("s", "scoped")],
            false,
        );
        let active = env("env-1", "Staging", &[("shared", "active")], true);

        let merged = merged_variables_scoped(&collection, Some(&global), &[&scoped], Some(&active))
            .expect("layers apply");
        assert_eq!(
            merged.variables["shared"], "active",
            "explicit choice still wins"
        );
        assert_eq!(
            merged.variables["s"], "scoped",
            "the collection env applies"
        );
        assert_eq!(merged.variables["c"], "collection");

        // Without an active environment the collection env is the top
        // layer, and alone it still resolves (synthetic identity).
        let merged =
            merged_variables_scoped(&collection, None, &[&scoped], None).expect("scoped applies");
        assert_eq!(merged.variables["shared"], "scoped");
        assert_eq!(merged.id, "", "no active/global identity to borrow");

        assert!(merged_variables_scoped(&BTreeMap::new(), None, &[], None).is_none());
    }

    #[test]
    fn an_active_global_applies_once_as_the_bottom_layer() {
        let global = env(
            GLOBAL_ENVIRONMENT_ID,
            GLOBAL_ENVIRONMENT_NAME,
            &[("shared", "global")],
            true,
        );
        let collection = collection_vars(&[("shared", "collection")]);

        let merged =
            merged_variables(&collection, Some(&global), Some(&global)).expect("layers apply");
        assert_eq!(merged.variables["shared"], "collection");
        // Also when the global layer arrives only as the active env.
        let merged = merged_variables(&collection, None, Some(&global)).expect("layers apply");
        assert_eq!(merged.variables["shared"], "collection");
        assert_eq!(merged.id, GLOBAL_ENVIRONMENT_ID);
    }

    #[test]
    fn a_single_layer_is_enough_and_no_layer_is_none() {
        let only_collection = collection_vars(&[("host", "example.com")]);
        let merged = merged_variables(&only_collection, None, None).expect("collection applies");
        assert_eq!(merged.variables["host"], "example.com");
        assert_eq!(merged.id, "", "resolution-only identity, persisted nowhere");

        let global = env(
            GLOBAL_ENVIRONMENT_ID,
            GLOBAL_ENVIRONMENT_NAME,
            &[("g", "1")],
            false,
        );
        let merged = merged_variables(&BTreeMap::new(), Some(&global), None).expect("global");
        assert_eq!(merged.id, GLOBAL_ENVIRONMENT_ID);

        assert!(merged_variables(&BTreeMap::new(), None, None).is_none());
        let empty_active = env("env-1", "Empty", &[], true);
        assert!(
            merged_variables(&BTreeMap::new(), None, Some(&empty_active)).is_some(),
            "an active env still yields an (empty) environment"
        );
    }

    #[test]
    fn dynamic_tokens_win_over_every_merged_layer() {
        let global = env(
            GLOBAL_ENVIRONMENT_ID,
            GLOBAL_ENVIRONMENT_NAME,
            &[("$guid", "g")],
            false,
        );
        let collection = collection_vars(&[("$guid", "c")]);
        let active = env("env-1", "Staging", &[("$guid", "a")], true);
        let merged = merged_variables(&collection, Some(&global), Some(&active)).unwrap();

        let out = substitute("{{$guid}}", Some(&merged));
        assert_ne!(out, "a");
        assert!(uuid::Uuid::parse_str(&out).is_ok(), "{out}");
    }

    #[test]
    fn unresolved_tokens_see_the_merged_layers() {
        let global = env(
            GLOBAL_ENVIRONMENT_ID,
            GLOBAL_ENVIRONMENT_NAME,
            &[("g", "1")],
            false,
        );
        let collection = collection_vars(&[("c", "2")]);
        let active = env("env-1", "Staging", &[("a", "3")], true);
        let merged = merged_variables(&collection, Some(&global), Some(&active)).unwrap();

        assert_eq!(
            unresolved_tokens(&["{{g}} {{c}} {{a}} {{missing}} {{$guid}}"], Some(&merged)),
            ["missing"],
            "names from any layer — and dynamic tokens — are not unresolved"
        );
    }

    #[test]
    fn the_global_scope_is_found_by_its_fixed_id() {
        let global = env(GLOBAL_ENVIRONMENT_ID, "Anything", &[], false);
        let other = env("env-1", GLOBAL_ENVIRONMENT_NAME, &[], true);
        assert!(is_global_environment(&global));
        assert!(
            !is_global_environment(&other),
            "the name alone is not the convention"
        );
        let environments = vec![other.clone(), global.clone()];
        assert_eq!(
            global_environment(&environments).map(|e| e.id.as_str()),
            Some(GLOBAL_ENVIRONMENT_ID)
        );
        assert!(global_environment(std::slice::from_ref(&other)).is_none());
    }

    #[test]
    fn disabled_variables_do_not_resolve() {
        let mut active = env("env-1", "Staging", &[("on", "1"), ("off", "2")], true);
        active.var_meta.insert(
            "off".to_owned(),
            EnvVarMeta {
                enabled: false,
                ..EnvVarMeta::default()
            },
        );
        let merged = merged_variables(&BTreeMap::new(), None, Some(&active)).unwrap();
        assert_eq!(merged.variables.get("on").map(String::as_str), Some("1"));
        assert!(!merged.variables.contains_key("off"), "disabled stays out");
    }

    #[test]
    fn extends_chains_merge_parent_first_and_survive_cycles() {
        let base = env(
            "e-base",
            "base",
            &[("url", "https://base"), ("shared", "base")],
            false,
        );
        let mut mid = env(
            "e-mid",
            "mid",
            &[("shared", "mid"), ("mid_only", "m")],
            false,
        );
        mid.extends = Some("base".to_owned());
        let mut leaf = env("e-leaf", "leaf", &[("shared", "leaf")], true);
        leaf.extends = Some("mid".to_owned());
        let all = vec![base, mid.clone(), leaf.clone()];

        let flat = flattened(&leaf, &all);
        assert_eq!(flat.variables["shared"], "leaf", "the child wins");
        assert_eq!(
            flat.variables["url"], "https://base",
            "the grandparent fills in"
        );
        assert_eq!(flat.variables["mid_only"], "m");
        assert_eq!(
            flat.extends.as_deref(),
            Some("mid"),
            "the link survives flattening for save"
        );

        // A cycle (a extends b, b extends a) stops instead of looping.
        let mut a = env("e-a", "a", &[("x", "a")], false);
        a.extends = Some("b".to_owned());
        let mut b = env("e-b", "b", &[("y", "b")], false);
        b.extends = Some("a".to_owned());
        let both = vec![a.clone(), b];
        let flat = flattened(&a, &both);
        assert_eq!(flat.variables["x"], "a");
        assert_eq!(flat.variables["y"], "b");
    }

    #[test]
    fn collection_and_folder_secrets_stay_secret_through_the_merge() {
        // The collection layer folds plain and secret variables into
        // one map; the secret names must mark the merged view, or a
        // consumer (the extension host) reads them as ordinary
        // variables and never scrubs them.
        let mut global = env(
            GLOBAL_ENVIRONMENT_ID,
            GLOBAL_ENVIRONMENT_NAME,
            &[("shared", "global-secret"), ("plain", "global")],
            false,
        );
        global.var_meta.insert(
            "shared".into(),
            EnvVarMeta {
                secret: true,
                ..EnvVarMeta::default()
            },
        );
        let collection = collection_vars(&[
            ("shared", "collection-plain"),
            ("folder_token", "folder-secret"),
            ("host", "example.com"),
        ]);
        let secret_names: std::collections::BTreeSet<String> =
            ["folder_token".to_owned()].into_iter().collect();
        let merged = merged_variables_with_secrets(&collection, &secret_names, Some(&global), None)
            .expect("layers apply");
        assert!(merged.var_secret("folder_token"), "folder secret marked");
        assert_eq!(merged.variables["folder_token"], "folder-secret");
        assert!(
            !merged.var_secret("shared"),
            "the plain collection value that won is not the global secret"
        );
        assert!(!merged.var_secret("host"));
        assert!(!merged.var_secret("plain"));

        // An active environment overriding the folder secret with a
        // plain value unmarks it; overriding with a secret keeps it.
        let active = env("env-1", "Staging", &[("folder_token", "staging")], true);
        let merged =
            merged_variables_with_secrets(&collection, &secret_names, Some(&global), Some(&active))
                .unwrap();
        assert!(!merged.var_secret("folder_token"));
        let mut active = env("env-1", "Staging", &[("host", "staging-secret")], true);
        active.var_meta.insert(
            "host".into(),
            EnvVarMeta {
                secret: true,
                ..EnvVarMeta::default()
            },
        );
        let merged =
            merged_variables_with_secrets(&collection, &secret_names, Some(&global), Some(&active))
                .unwrap();
        assert!(merged.var_secret("host"), "active secret over plain");
        assert!(merged.var_secret("folder_token"));
    }

    #[test]
    fn a_disabled_entry_above_a_secret_does_not_unmark_it() {
        // The disabled active entry does not enter the merge, so the
        // global secret still resolves — with its secret mark, not
        // the disabled entry's plain metadata.
        let mut global = env(
            GLOBAL_ENVIRONMENT_ID,
            GLOBAL_ENVIRONMENT_NAME,
            &[("token", "global-secret")],
            false,
        );
        global.var_meta.insert(
            "token".into(),
            EnvVarMeta {
                secret: true,
                ..EnvVarMeta::default()
            },
        );
        let mut active = env("env-1", "Staging", &[("token", "staging")], true);
        active.var_meta.insert(
            "token".into(),
            EnvVarMeta {
                enabled: false,
                secret: false,
                ..EnvVarMeta::default()
            },
        );
        let merged = merged_variables(&BTreeMap::new(), Some(&global), Some(&active)).unwrap();
        assert_eq!(merged.variables["token"], "global-secret");
        assert!(merged.var_secret("token"), "still secret");
        assert!(merged.var_enabled("token"), "the winning value resolves");
    }

    #[test]
    fn process_env_entries_are_secret_at_the_source() {
        let base = env("env-1", "Staging", &[("host", "h")], true);
        let process: HashMap<String, String> = [
            ("API_KEY".to_owned(), "s3cret".to_owned()),
            ("PLAIN".to_owned(), "visible".to_owned()),
        ]
        .into_iter()
        .collect();
        let injected = with_process_env(&base, &process);
        assert!(injected.var_secret("process.env.API_KEY"));
        assert!(
            injected.var_secret("process.env.PLAIN"),
            "every .env entry is secret, credential-named or not"
        );
        assert!(!injected.var_secret("host"));
    }

    #[test]
    fn dotenv_parses_and_process_env_substitutes() {
        let parsed = parse_dotenv(
            "# comment\nexport API_KEY=\"s3cret\"\nPLAIN=hello\nQUOTED='a b'\nNO_EQUALS\nEMPTY=\n",
        );
        assert_eq!(parsed["API_KEY"], "s3cret");
        assert_eq!(parsed["PLAIN"], "hello");
        assert_eq!(parsed["QUOTED"], "a b");
        assert_eq!(parsed["EMPTY"], "");
        assert!(!parsed.contains_key("NO_EQUALS"));

        let env = env("env-1", "Staging", &[("host", "h")], true);
        let injected = with_process_env(&env, &parsed);
        assert_eq!(
            substitute("{{host}}/{{process.env.API_KEY}}", Some(&injected)),
            "h/s3cret"
        );
        assert!(injected.var_secret("process.env.API_KEY"));
    }
}
