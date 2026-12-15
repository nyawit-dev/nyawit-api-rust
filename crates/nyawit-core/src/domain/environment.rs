use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

/// A named set of `{{variable}}` values.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppEnvironment {
    pub id: String,
    pub name: String,
    pub variables: HashMap<String, String>,
    pub is_active: bool,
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
fn extend_variables(variables: &mut HashMap<String, String>, layer: &HashMap<String, String>) {
    variables.extend(
        layer
            .iter()
            .map(|(name, value)| (name.clone(), value.clone())),
    );
}

/// When the active environment *is* the global scope it is applied once,
/// as the global layer: collection variables still override it, rather
/// than the same map winning again as the top layer.
pub fn merged_variables(
    collection_variables: &BTreeMap<String, String>,
    global: Option<&AppEnvironment>,
    active: Option<&AppEnvironment>,
) -> Option<AppEnvironment> {
    if global.is_none() && active.is_none() && collection_variables.is_empty() {
        return None;
    }
    let active_is_global = active.is_some_and(is_global_environment);
    let mut variables: HashMap<String, String> = HashMap::new();
    match global {
        Some(global) => extend_variables(&mut variables, &global.variables),
        // The active environment is the global scope and no global was
        // handed over separately: it still forms the bottom layer.
        None if active_is_global => {
            extend_variables(&mut variables, &active.expect("checked above").variables);
        }
        None => {}
    }
    variables.extend(
        collection_variables
            .iter()
            .map(|(name, value)| (name.clone(), value.clone())),
    );
    if let Some(active) = active.filter(|active| !is_global_environment(active)) {
        extend_variables(&mut variables, &active.variables);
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
    })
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
        }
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
}
