use std::collections::HashMap;

use nyawit_core::store::Change;

use crate::app::AppState;
use crate::domain::environment::AppEnvironment;
use crate::domain::environment::EnvVarMeta;
use crate::message::{SidebarMsg, SidebarPanel};
use crate::state::sidebar::{VarRow, variable_rows};

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) {
    match msg {
        SidebarMsg::EnvironmentCreated => {
            // The first free number, not count+1: after deleting
            // "Environment 1" of two, count+1 mints a second
            // "Environment 2" — same name, same derived id.
            let name = (1..)
                .map(|n| format!("Environment {n}"))
                .find(|candidate| {
                    !state.environments.iter().any(|e| {
                        e.name.eq_ignore_ascii_case(candidate)
                            || e.id
                                == nyawit_store::collection_folder::environment_id(
                                    &state.workspace_dir,
                                    candidate,
                                )
                    })
                })
                .expect("an unbounded range always yields a free name");
            let env = AppEnvironment {
                // A workspace environment is a file in `environments/`;
                // its id is the one that file reads back with.
                id: nyawit_store::collection_folder::environment_id(&state.workspace_dir, &name),
                // The seeded global environment is not user-created, so it
                // doesn't take a number — and being present (inactive) must
                // not stop the first real environment becoming active.
                name,
                variables: HashMap::new(),
                is_active: !state.environments.iter().any(|e| e.is_active),
                var_meta: Default::default(),
                extends: None,
            };
            let id = env.id.clone();
            state
                .folder_environments
                .insert(id.clone(), state.workspace_dir.clone());
            state.environments.push(env);
            let created = state.environments.last().expect("just pushed").clone();
            save(state, &created);
            // Creating lands in the new environment's editor, wherever
            // the create came from (the list's New, the main area's
            // prompt, or the command palette).
            state.sidebar.panel = SidebarPanel::Environments;
            state.sidebar.collapsed = false;
            open_environment(state, id);
        }
        SidebarMsg::EnvironmentSelected(id) => {
            for env in &mut state.environments {
                env.is_active = env.id == id;
            }
            state.write(vec![Change::ActivateEnvironment {
                id: Some(id.clone()),
            }]);
        }
        SidebarMsg::EnvironmentOpened(id) => open_environment(state, id),
        SidebarMsg::EnvironmentDuplicated(id) => duplicate_environment(state, &id),
        SidebarMsg::EnvironmentComparePickerOpened(id) => {
            state.sidebar.context_menu = None;
            let has_other = state.environments.iter().any(|e| e.id != id);
            if has_other && state.environments.iter().any(|e| e.id == id) {
                state.sidebar.env_compare_picker = Some((id, String::new()));
            }
        }
        SidebarMsg::EnvironmentComparePickerQueryChanged(query) => {
            if let Some((_, current)) = &mut state.sidebar.env_compare_picker {
                *current = query;
            }
        }
        SidebarMsg::EnvironmentComparePickerClosed => {
            state.sidebar.env_compare_picker = None;
        }
        SidebarMsg::EnvironmentCompareOpened(id, other) => {
            if id != other
                && state.environments.iter().any(|e| e.id == id)
                && state.environments.iter().any(|e| e.id == other)
            {
                state.sidebar.env_compare_picker = None;
                open_environment(state, id);
                state.sidebar.env_compare = Some(other);
                state.sidebar.panel = SidebarPanel::Environments;
                state.sidebar.collapsed = false;
            }
        }
        SidebarMsg::EnvironmentCompareClosed => {
            state.sidebar.env_compare = None;
            state.sidebar.env_compare_filter = crate::state::sidebar::EnvCompareFilter::All;
        }
        SidebarMsg::EnvironmentCompareFilterChanged(filter) => {
            state.sidebar.env_compare_filter = filter;
            state.sidebar.env_compare_scroll = 0.0;
        }
        SidebarMsg::EnvironmentCompareCopy {
            from_id,
            to_id,
            key,
        } => {
            if from_id == to_id {
                return;
            }
            let Some((value, meta)) = state
                .environments
                .iter()
                .find(|e| e.id == from_id)
                .and_then(|e| {
                    e.variables
                        .get(&key)
                        .map(|v| (v.clone(), e.var_meta.get(&key).cloned()))
                })
            else {
                return;
            };
            let Some(target) = state.environments.iter_mut().find(|e| e.id == to_id) else {
                return;
            };
            let target_name = target.name.clone();
            target.variables.insert(key.clone(), value.clone());
            if let Some(meta) = meta {
                target.var_meta.insert(key.clone(), meta);
            }
            if state.sidebar.env_editing.as_deref() == Some(to_id.as_str()) {
                if let Some(row) = state
                    .sidebar
                    .env_edit_rows
                    .iter_mut()
                    .find(|r| r.key == key)
                {
                    row.value = value;
                } else {
                    let mut row = VarRow::new_empty();
                    row.key.clone_from(&key);
                    row.value = value;
                    state.sidebar.env_edit_rows.push(row);
                }
            }
            save_by_id(state, &to_id);
            state.status_message = Some(format!("Copied {key} to {target_name}"));
        }
        SidebarMsg::EnvironmentVarAdded(env_id)
            if state.sidebar.env_editing.as_deref() == Some(&env_id) =>
        {
            state.sidebar.env_edit_rows.push(VarRow::new_empty());
        }
        SidebarMsg::EnvironmentVarKeyChanged(env_id, row, key) => {
            edit_row(state, &env_id, &row, |r| r.key = key);
        }
        SidebarMsg::EnvironmentVarValueChanged(env_id, row, value) => {
            edit_row(state, &env_id, &row, |r| r.value = value);
        }
        SidebarMsg::EnvironmentVarDescriptionChanged(env_id, row, description) => {
            edit_row(state, &env_id, &row, |r| r.description = description);
        }
        SidebarMsg::EnvironmentVarRemoved(env_id, row) => remove_row(state, &env_id, &row),
        SidebarMsg::CollectionVariablesOpened(id) => open_collection_variables(state, id),
        SidebarMsg::CollectionVarAdded(collection_id)
            if state.sidebar.coll_editing.as_deref() == Some(&collection_id) =>
        {
            state.sidebar.coll_edit_rows.push(VarRow::new_empty());
        }
        SidebarMsg::CollectionVarKeyChanged(collection_id, row, key) => {
            edit_coll_row(state, &collection_id, &row, |r| r.key = key);
        }
        SidebarMsg::CollectionVarValueChanged(collection_id, row, value) => {
            edit_coll_row(state, &collection_id, &row, |r| r.value = value);
        }
        SidebarMsg::CollectionVarDescriptionChanged(collection_id, row, description) => {
            edit_coll_row(state, &collection_id, &row, |r| r.description = description);
        }
        SidebarMsg::CollectionVarRemoved(collection_id, row) => {
            remove_coll_row(state, &collection_id, &row);
        }
        _ => {}
    }
}

/// Duplicates an environment as "<name> copy" in the same scope (the
/// same folder owner), variables, metadata and `extends` included,
/// never active. Secret values copy too: `save` writes them to local
/// app data under the copy's own id, never into its file. The copy
/// opens in the editor so it can be renamed or trimmed at once.
fn duplicate_environment(state: &mut AppState, id: &str) {
    let Some(source) = state.environments.iter().find(|e| e.id == id).cloned() else {
        return;
    };
    let name = crate::domain::environment::duplicate_environment_name(
        &source.name,
        state.environments.iter().map(|e| e.name.as_str()),
    );
    let root = state
        .folder_environments
        .get(id)
        .cloned()
        .unwrap_or_else(|| state.workspace_dir.clone());
    let mut copy = source;
    copy.id = nyawit_store::collection_folder::environment_id(&root, &name);
    copy.name = name;
    copy.is_active = false;
    let copy_id = copy.id.clone();
    state.folder_environments.insert(copy_id.clone(), root);
    state.environments.push(copy.clone());
    save(state, &copy);
    state.sidebar.panel = SidebarPanel::Environments;
    state.sidebar.collapsed = false;
    open_environment(state, copy_id);
}

/// Opens `id` in the main-area editor, closing the collection editor
/// there. Selecting the already-open environment keeps it open (the
/// sidebar is a list now, not an accordion) and only resyncs its rows
/// with what scripts may have stored meanwhile. A stale id opens
/// nothing and leaves the current editor alone.
pub(super) fn open_environment(state: &mut AppState, id: String) {
    if state.sidebar.env_editing.as_deref() == Some(&id) {
        state.sidebar.sync_env_rows(&state.environments);
        return;
    }
    let Some(env) = state.environments.iter().find(|e| e.id == id) else {
        return;
    };
    let rows = variable_rows(env.variables.iter(), |key| {
        env.var_meta
            .get(key)
            .and_then(|meta| meta.description.clone())
    });
    state.sidebar.coll_editing = None;
    state.sidebar.coll_edit_rows.clear();
    state.sidebar.env_compare = None;
    state.sidebar.env_editing = Some(id);
    state.sidebar.env_edit_rows = rows;
}

/// Entering the Environments panel: keep the editor that was open on
/// the way out, else open the active environment (else the first), so
/// the main area manages variables at once, as in Bruno. With no
/// environments the main area shows the create prompt instead.
pub(in crate::app) fn ensure_editor_open(state: &mut AppState) {
    if let Some(id) = &state.sidebar.env_editing
        && state.environments.iter().any(|e| &e.id == id)
    {
        state.sidebar.sync_env_rows(&state.environments);
        return;
    }
    if let Some(id) = &state.sidebar.coll_editing
        && state.collections.iter().any(|c| &c.id == id)
    {
        state.sidebar.sync_coll_rows(&state.collections);
        return;
    }
    state.sidebar.close_environment_editor();
    if let Some(env) = state
        .environments
        .iter()
        .find(|e| e.is_active)
        .or_else(|| state.environments.first())
    {
        let id = env.id.clone();
        open_environment(state, id);
    }
}

/// Applies one row's edit to the variables it touches: the key it had and
/// the key it has. Every other variable stays as stored, so a value a
/// script changed meanwhile survives typing in another row.
fn edit_row(state: &mut AppState, env_id: &str, row: &str, edit: impl FnOnce(&mut VarRow)) {
    if state.sidebar.env_editing.as_deref() != Some(env_id) {
        return;
    }
    state.sidebar.sync_env_rows(&state.environments);
    let Some(entry) = state.sidebar.env_edit_rows.iter_mut().find(|r| r.id == row) else {
        return;
    };
    let before = entry.key.trim().to_owned();
    edit(entry);
    let after = entry.key.trim().to_owned();
    // A rename carries the variable's metadata (secret, enabled, type,
    // description) to the new name instead of stranding it on the old.
    if before != after
        && !before.is_empty()
        && !after.is_empty()
        && let Some(env) = state.environments.iter_mut().find(|e| e.id == env_id)
        && let Some(meta) = env.var_meta.remove(&before)
    {
        env.var_meta.insert(after.clone(), meta);
    }
    rekey(state, env_id, &[&before, &after]);
}

fn remove_row(state: &mut AppState, env_id: &str, row: &str) {
    if state.sidebar.env_editing.as_deref() != Some(env_id) {
        return;
    }
    state.sidebar.sync_env_rows(&state.environments);
    let Some(i) = state.sidebar.env_edit_rows.iter().position(|r| r.id == row) else {
        return;
    };
    let removed = state.sidebar.env_edit_rows.remove(i);
    rekey(state, env_id, &[removed.key.trim()]);
}

/// Stores each of `keys` with the value of the first row holding it, or
/// drops it when no row does. Blank keys are never stored.
fn rekey(state: &mut AppState, env_id: &str, keys: &[&str]) {
    let Some(env) = state.environments.iter_mut().find(|e| e.id == env_id) else {
        return;
    };
    for &key in keys.iter().filter(|k| !k.is_empty()) {
        match state
            .sidebar
            .env_edit_rows
            .iter()
            .find(|r| r.key.trim() == key)
        {
            Some(row) => {
                env.variables.insert(key.to_owned(), row.value.clone());
                let description = row.description.trim();
                if description.is_empty() {
                    if let Some(meta) = env.var_meta.get_mut(key) {
                        meta.description = None;
                        if *meta == EnvVarMeta::default() {
                            env.var_meta.remove(key);
                        }
                    }
                } else {
                    env.var_meta.entry(key.to_owned()).or_default().description =
                        Some(description.to_owned());
                }
            }
            None => {
                env.variables.remove(key);
                if let Some(meta) = env.var_meta.get_mut(key) {
                    meta.description = None;
                    if *meta == EnvVarMeta::default() {
                        env.var_meta.remove(key);
                    }
                }
            }
        };
    }
    save_by_id(state, env_id);
}

fn save_by_id(state: &mut AppState, id: &str) {
    if let Some(env) = state.environments.iter().find(|e| e.id == id).cloned() {
        save(state, &env);
    }
}

pub(in crate::app) fn save(state: &mut AppState, env: &AppEnvironment) {
    // Secret values go to local app data now, with the edit — the
    // environment file written below carries only the name.
    crate::app::boot::sync_env_secrets(state);
    state.write(vec![Change::PutEnvironment(env.clone())]);
    // A folder environment's file lives in its collection folder: write
    // it now, as Bruno writes the environment file when it is edited —
    // not at the next session save.
    if state
        .folder_environments
        .get(&env.id)
        .is_some_and(|root| root == &state.workspace_dir)
    {
        // A workspace environment file, written now like Bruno's.
        crate::app::boot::persist_workspace_folders(state);
    }
    if let Some(root) = state.folder_environments.get(&env.id).cloned()
        && let Some(collection_id) = state
            .folder_collections
            .iter()
            .find(|(_, r)| *r == &root)
            .map(|(id, _)| id.clone())
        && !crate::services::vcs::has_conflicts(&root)
        && let Err(e) = crate::app::boot::write_folder_collection(state, &collection_id)
    {
        state.status_message = Some(format!("Couldn't save the environment file: {e}"));
    }
}

// ── Collection variables ──────────────────────────────────────────────────────
// The collection editor in the main area, mirroring the env editor
// above: draft rows (`coll_edit_rows`) write through per keystroke rekey —
// trimmed keys, blank keys never stored, the first row with a key wins —
// and each write upserts the whole collection, the store path a refreshed
// collection takes. The YAML file follows on the usual autosave.

/// [`open_environment`] for the collection variables: one main-area
/// editor at a time, re-selecting keeps it open, a stale id is ignored.
fn open_collection_variables(state: &mut AppState, id: String) {
    if state.sidebar.coll_editing.as_deref() == Some(&id) {
        state.sidebar.sync_coll_rows(&state.collections);
        return;
    }
    let Some(collection) = state.collections.iter().find(|c| c.id == id) else {
        return;
    };
    let rows = variable_rows(collection.variables.iter(), |key| {
        collection.variable_descriptions.get(key).cloned()
    });
    state.sidebar.env_editing = None;
    state.sidebar.env_edit_rows.clear();
    state.sidebar.coll_editing = Some(id);
    state.sidebar.coll_edit_rows = rows;
}

fn edit_coll_row(
    state: &mut AppState,
    collection_id: &str,
    row: &str,
    edit: impl FnOnce(&mut VarRow),
) {
    if state.sidebar.coll_editing.as_deref() != Some(collection_id) {
        return;
    }
    state.sidebar.sync_coll_rows(&state.collections);
    let Some(entry) = state
        .sidebar
        .coll_edit_rows
        .iter_mut()
        .find(|r| r.id == row)
    else {
        return;
    };
    let before = entry.key.trim().to_owned();
    edit(entry);
    let after = entry.key.trim().to_owned();
    rekey_coll(state, collection_id, &[&before, &after]);
}

fn remove_coll_row(state: &mut AppState, collection_id: &str, row: &str) {
    if state.sidebar.coll_editing.as_deref() != Some(collection_id) {
        return;
    }
    state.sidebar.sync_coll_rows(&state.collections);
    let Some(i) = state
        .sidebar
        .coll_edit_rows
        .iter()
        .position(|r| r.id == row)
    else {
        return;
    };
    let removed = state.sidebar.coll_edit_rows.remove(i);
    rekey_coll(state, collection_id, &[removed.key.trim()]);
}

/// Stores each of `keys` in the collection's variables with the value of
/// the first draft row holding it, or drops it when no row does, then
/// upserts the collection.
fn rekey_coll(state: &mut AppState, collection_id: &str, keys: &[&str]) {
    let Some(collection) = state.collections.iter_mut().find(|c| c.id == collection_id) else {
        return;
    };
    for &key in keys.iter().filter(|k| !k.is_empty()) {
        match state
            .sidebar
            .coll_edit_rows
            .iter()
            .find(|r| r.key.trim() == key)
        {
            Some(row) => {
                collection
                    .variables
                    .insert(key.to_owned(), row.value.clone());
                let description = row.description.trim();
                if description.is_empty() {
                    collection.variable_descriptions.remove(key);
                } else {
                    collection
                        .variable_descriptions
                        .insert(key.to_owned(), description.to_owned());
                }
            }
            None => {
                collection.variables.remove(key);
                collection.variable_descriptions.remove(key);
            }
        };
    }
    if let Some(collection) = state
        .collections
        .iter()
        .find(|c| c.id == collection_id)
        .cloned()
    {
        state.write(vec![Change::PutCollection(collection)]);
    }
}

#[cfg(test)]
mod tests {
    use crate::message::{Message, SidebarMsg};

    fn send(state: &mut crate::app::AppState, msg: SidebarMsg) {
        let _ = crate::app::update::update(state, Message::Sidebar(msg));
    }

    fn row(state: &crate::app::AppState, index: usize) -> String {
        state.sidebar.env_edit_rows[index].id.clone()
    }

    /// The environment `EnvironmentCreated` just pushed (the seeded global
    /// environment is booted first, so index 0 is never it).
    fn created_id(state: &crate::app::AppState) -> String {
        state
            .environments
            .last()
            .expect("the created environment")
            .id
            .clone()
    }

    fn env_vars<'a>(
        state: &'a crate::app::AppState,
        id: &str,
    ) -> &'a std::collections::HashMap<String, String> {
        &state
            .environments
            .iter()
            .find(|e| e.id == id)
            .expect("the environment")
            .variables
    }

    #[test]
    fn variable_edits_save_trimmed_keys_and_skip_blank_ones() {
        let dir = crate::test_support::TempDir::new("env-edit");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let id = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentOpened(id.clone()));
        send(&mut state, SidebarMsg::EnvironmentVarAdded(id.clone()));
        send(&mut state, SidebarMsg::EnvironmentVarAdded(id.clone()));
        let first = row(&state, 0);
        send(
            &mut state,
            SidebarMsg::EnvironmentVarKeyChanged(id.clone(), first.clone(), " base_url ".into()),
        );
        send(
            &mut state,
            SidebarMsg::EnvironmentVarValueChanged(id.clone(), first.clone(), "https://x".into()),
        );
        let vars = env_vars(&state, &id);
        assert_eq!(vars.get("base_url").map(String::as_str), Some("https://x"));
        assert_eq!(vars.len(), 1, "the blank second row is not saved");

        send(
            &mut state,
            SidebarMsg::EnvironmentVarRemoved(id.clone(), first),
        );
        assert!(env_vars(&state, &id).is_empty());
    }

    fn editing(
        vars: &[(&str, &str)],
    ) -> (crate::app::AppState, crate::test_support::TempDir, String) {
        let dir = crate::test_support::TempDir::new("env-rows");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let id = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentOpened(id.clone()));
        for (index, (key, value)) in vars.iter().enumerate() {
            send(&mut state, SidebarMsg::EnvironmentVarAdded(id.clone()));
            let r = row(&state, index);
            send(
                &mut state,
                SidebarMsg::EnvironmentVarKeyChanged(id.clone(), r.clone(), (*key).into()),
            );
            send(
                &mut state,
                SidebarMsg::EnvironmentVarValueChanged(id.clone(), r, (*value).into()),
            );
        }
        (state, dir, id)
    }

    #[test]
    fn a_value_a_script_set_survives_typing_in_another_row() {
        let (mut state, dir, id) = editing(&[("base", "https://x"), ("token", "old")]);
        let env = state.environments.iter_mut().find(|e| e.id == id).unwrap();
        env.variables.insert("token".into(), "fresh".into());
        env.variables.insert("session".into(), "s1".into());
        let base = row(&state, 0);
        send(
            &mut state,
            SidebarMsg::EnvironmentVarValueChanged(id.clone(), base, "https://y".into()),
        );
        let vars = env_vars(&state, &id);
        assert_eq!(
            (
                vars["base"].as_str(),
                vars["token"].as_str(),
                vars["session"].as_str()
            ),
            ("https://y", "fresh", "s1")
        );
        let shown = state
            .sidebar
            .env_edit_rows
            .iter()
            .any(|r| (r.key.as_str(), r.value.as_str()) == ("token", "fresh"));
        assert!(shown, "the rows show the new value");
        drop(state);
        let stored = crate::app::boot::load(dir.path().to_path_buf());
        // A credential-named variable is a secret in the file (name
        // only), and its value comes back after a restart from local
        // app data, as in Bruno.
        assert_eq!(env_vars(&stored, &id)["token"], "fresh");
        assert_eq!(env_vars(&stored, &id)["base"], "https://y");
    }

    /// Stage: secret values survive a restart from local app data,
    /// while the environment file in the workspace carries only the
    /// name with `secret: true` — and the restored value resolves for
    /// sending, still masked.
    #[test]
    fn secret_values_survive_restart_without_entering_the_project() {
        let (mut state, dir, id) = editing(&[
            ("base", "https://x"),
            ("apiKey", "s3cret-value"),
            ("marked", "marked-value"),
        ]);
        // `marked` is secret by metadata (as a Bruno file declares
        // it); `apiKey` by the credential-name rule.
        state
            .environments
            .iter_mut()
            .find(|e| e.id == id)
            .unwrap()
            .var_meta
            .insert(
                "marked".into(),
                crate::domain::environment::EnvVarMeta {
                    secret: true,
                    ..Default::default()
                },
            );
        send(&mut state, SidebarMsg::EnvironmentSelected(id.clone()));
        crate::app::boot::persist_workspace_folders(&mut state);

        // The project file: names and `secret: true`, never values.
        let env_dir = state.workspace_dir.join("environments");
        let mut project_text = String::new();
        for entry in std::fs::read_dir(&env_dir).unwrap().flatten() {
            project_text.push_str(&std::fs::read_to_string(entry.path()).unwrap());
        }
        assert!(!project_text.contains("s3cret-value"), "{project_text}");
        assert!(!project_text.contains("marked-value"), "{project_text}");
        assert!(project_text.contains("secret: true"), "{project_text}");
        assert!(project_text.contains("https://x"), "{project_text}");

        // The values live in app data under the data directory's
        // state root, never in the workspace's project files
        // (environments/, collections/). For the default workspace the
        // workspace folder is the app-data directory itself, so the
        // state root sits beside the project folders there, guarded
        // by its own .gitignore.
        let state_root = crate::app::boot::bruno_state_root(&state.data_dir, &state.workspace_dir);
        assert!(state_root.starts_with(state.data_dir.join("state")));
        assert!(!state_root.starts_with(state.workspace_dir.join("environments")));
        assert!(!state_root.starts_with(state.workspace_dir.join("collections")));
        let stored = nyawit_store::env_secrets::load(&state_root).unwrap();
        assert_eq!(stored.len(), 2, "{stored:?}");

        // Restart: load everything from disk again.
        drop(state);
        let rebooted = crate::app::boot::load(dir.path().to_path_buf());
        let vars = env_vars(&rebooted, &id);
        assert_eq!(vars["apiKey"], "s3cret-value");
        assert_eq!(vars["marked"], "marked-value");
        assert_eq!(vars["base"], "https://x");
        // Restored secrets resolve for sending and stay masked.
        let resolved = rebooted.variable_settings(None).resolve("apiKey");
        assert_eq!(resolved.value.as_deref(), Some("s3cret-value"));
        assert!(resolved.secret, "still masked after restart");
    }

    /// Renaming a secret variable and deleting its environment drop
    /// the stored values; nothing orphaned resurrects later.
    #[test]
    fn renaming_or_deleting_drops_stored_secrets() {
        let (mut state, dir, id) = editing(&[("apiKey", "s3cret-value")]);
        let state_root = crate::app::boot::bruno_state_root(&state.data_dir, &state.workspace_dir);
        assert_eq!(
            nyawit_store::env_secrets::load(&state_root).unwrap().len(),
            1
        );

        // Rename away from the credential name: the stored secret goes.
        let first = row(&state, 0);
        send(
            &mut state,
            SidebarMsg::EnvironmentVarKeyChanged(id.clone(), first.clone(), "api_key".into()),
        );
        let stored = nyawit_store::env_secrets::load(&state_root).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].variable, "api_key", "the rename carries it");

        send(
            &mut state,
            SidebarMsg::EnvironmentVarRemoved(id.clone(), first),
        );
        assert!(
            nyawit_store::env_secrets::load(&state_root)
                .unwrap()
                .is_empty(),
            "removing the variable drops its secret"
        );

        // Set it again, then delete the whole environment.
        send(&mut state, SidebarMsg::EnvironmentVarAdded(id.clone()));
        let row_id = row(&state, 0);
        send(
            &mut state,
            SidebarMsg::EnvironmentVarKeyChanged(id.clone(), row_id.clone(), "token".into()),
        );
        send(
            &mut state,
            SidebarMsg::EnvironmentVarValueChanged(id.clone(), row_id, "tok-value".into()),
        );
        assert_eq!(
            nyawit_store::env_secrets::load(&state_root).unwrap().len(),
            1
        );
        send(&mut state, SidebarMsg::EnvironmentDeleted(id));
        assert!(
            nyawit_store::env_secrets::load(&state_root)
                .unwrap()
                .is_empty(),
            "deleting the environment drops its secrets"
        );
        drop(state);
        let rebooted = crate::app::boot::load(dir.path().to_path_buf());
        assert!(
            rebooted
                .environments
                .iter()
                .all(|e| !e.variables.values().any(|v| v == "tok-value")),
            "nothing resurrects after restart"
        );
    }

    #[test]
    fn a_repeated_key_is_flagged_and_takes_over_once_the_first_goes() {
        let (mut state, _dir, id) = editing(&[("a", "1"), ("a", "2")]);
        let rows = &state.sidebar.env_edit_rows;
        assert!(
            !crate::state::sidebar::shadowed(rows, 0) && crate::state::sidebar::shadowed(rows, 1)
        );
        assert_eq!(env_vars(&state, &id)["a"], "1", "the first row wins");
        let first = row(&state, 0);
        send(
            &mut state,
            SidebarMsg::EnvironmentVarRemoved(id.clone(), first),
        );
        assert_eq!(env_vars(&state, &id)["a"], "2");
    }

    #[test]
    fn a_message_for_a_removed_variable_row_never_lands_on_another() {
        let (mut state, _dir, id) = editing(&[("a", "1"), ("b", "2")]);
        let first = row(&state, 0);
        for _ in 0..2 {
            send(
                &mut state,
                SidebarMsg::EnvironmentVarRemoved(id.clone(), first.clone()),
            );
        }
        send(
            &mut state,
            SidebarMsg::EnvironmentVarValueChanged(id.clone(), first, "x".into()),
        );
        let vars = env_vars(&state, &id);
        assert_eq!(
            (vars.len(), vars["b"].as_str()),
            (1, "2"),
            "the double remove took one variable"
        );
    }

    #[test]
    fn selecting_an_environment_persists_only_the_active_flag() {
        let dir = crate::test_support::TempDir::new("env-select");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let first = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let second = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentOpened(first.clone()));
        send(&mut state, SidebarMsg::EnvironmentVarAdded(first.clone()));
        let token = row(&state, 0);
        send(
            &mut state,
            SidebarMsg::EnvironmentVarKeyChanged(first.clone(), token, "token".into()),
        );
        state
            .environments
            .iter_mut()
            .find(|e| e.id == first)
            .unwrap()
            .variables
            .clear();

        send(&mut state, SidebarMsg::EnvironmentSelected(second.clone()));
        drop(state);
        let reloaded = crate::app::boot::load(dir.path().to_path_buf());
        let active: Vec<&str> = reloaded
            .environments
            .iter()
            .filter(|e| e.is_active)
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(active, vec![second.as_str()]);
        let kept = reloaded
            .environments
            .iter()
            .find(|e| e.id == first)
            .unwrap();
        assert!(
            kept.variables.contains_key("token"),
            "selecting never rewrites other environments' variables"
        );
    }

    #[test]
    fn the_codegen_dialog_resolves_variables_unless_asked_to_keep_them() {
        let dir = crate::test_support::TempDir::new("curl-vars");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let id = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentOpened(id.clone()));
        send(&mut state, SidebarMsg::EnvironmentVarAdded(id.clone()));
        let base = row(&state, 0);
        send(
            &mut state,
            SidebarMsg::EnvironmentVarKeyChanged(id.clone(), base.clone(), "base".into()),
        );
        send(
            &mut state,
            SidebarMsg::EnvironmentVarValueChanged(id.clone(), base, "https://api.example".into()),
        );
        send(&mut state, SidebarMsg::EnvironmentSelected(id));
        let request = |state: &mut crate::app::AppState, msg| {
            let _ = crate::app::update::update(state, Message::Request(msg));
        };
        request(
            &mut state,
            crate::message::RequestMsg::UrlChanged("{{base}}/users".into()),
        );
        request(&mut state, crate::message::RequestMsg::ExportCurl);
        let command = &state.codegen_dialog.as_ref().unwrap().command;
        assert!(command.contains("https://api.example/users"), "{command}");
        request(
            &mut state,
            crate::message::RequestMsg::CurlKeepVariablesToggled,
        );
        let command = &state.codegen_dialog.as_ref().unwrap().command;
        assert!(command.contains("{{base}}/users"), "{command}");
    }

    fn coll_row(state: &crate::app::AppState, index: usize) -> String {
        state.sidebar.coll_edit_rows[index].id.clone()
    }

    fn coll_vars<'a>(
        state: &'a crate::app::AppState,
        id: &str,
    ) -> &'a std::collections::BTreeMap<String, String> {
        &state
            .collections
            .iter()
            .find(|c| c.id == id)
            .expect("the collection")
            .variables
    }

    #[test]
    fn collection_variable_edits_save_to_the_collection_and_reload() {
        let dir = crate::test_support::TempDir::new("coll-vars-edit");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::NewCollection);
        let collection_id = state
            .collections
            .last()
            .expect("the new collection")
            .id
            .clone();

        send(
            &mut state,
            SidebarMsg::CollectionVariablesOpened(collection_id.clone()),
        );
        send(
            &mut state,
            SidebarMsg::CollectionVarAdded(collection_id.clone()),
        );
        let first = coll_row(&state, 0);
        send(
            &mut state,
            SidebarMsg::CollectionVarKeyChanged(
                collection_id.clone(),
                first.clone(),
                " host ".into(),
            ),
        );
        send(
            &mut state,
            SidebarMsg::CollectionVarValueChanged(
                collection_id.clone(),
                first.clone(),
                "https://api.example".into(),
            ),
        );
        let vars = coll_vars(&state, &collection_id);
        assert_eq!(
            vars.get("host").map(String::as_str),
            Some("https://api.example"),
            "trimmed key stored"
        );
        assert_eq!(vars.len(), 1);

        // A repeated key takes the first row's value; removing that row
        // lets the second row's value through, as in the env editor.
        send(
            &mut state,
            SidebarMsg::CollectionVarAdded(collection_id.clone()),
        );
        let second = coll_row(&state, 1);
        send(
            &mut state,
            SidebarMsg::CollectionVarKeyChanged(
                collection_id.clone(),
                second.clone(),
                "host".into(),
            ),
        );
        send(
            &mut state,
            SidebarMsg::CollectionVarValueChanged(
                collection_id.clone(),
                second,
                "https://other".into(),
            ),
        );
        assert_eq!(
            coll_vars(&state, &collection_id)["host"],
            "https://api.example",
            "the first row wins"
        );
        send(
            &mut state,
            SidebarMsg::CollectionVarRemoved(collection_id.clone(), first),
        );
        assert_eq!(coll_vars(&state, &collection_id)["host"], "https://other");

        // Round-trip through the store + workspace files, like env edits.
        crate::app::boot::persist_workspace_folders(&mut state);
        drop(state);
        let stored = crate::app::boot::load(dir.path().to_path_buf());
        let vars = coll_vars(&stored, &collection_id);
        assert_eq!(vars.get("host").map(String::as_str), Some("https://other"));
        assert_eq!(vars.len(), 1, "only the surviving variable reloads");
    }

    #[test]
    fn a_collection_variable_message_for_a_closed_editor_never_lands() {
        let dir = crate::test_support::TempDir::new("coll-vars-closed");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::NewCollection);
        let collection_id = state
            .collections
            .last()
            .expect("the new collection")
            .id
            .clone();
        send(
            &mut state,
            SidebarMsg::CollectionVarAdded(collection_id.clone()),
        );
        assert!(
            state.sidebar.coll_edit_rows.is_empty(),
            "nothing was added while closed"
        );
        assert!(coll_vars(&state, &collection_id).is_empty());
    }

    fn shows_editor(state: &crate::app::AppState) -> bool {
        state
            .sidebar
            .shows_environment_editor(state.environments.is_empty())
    }

    /// Bruno's split, as state: the sidebar list selects, the main area
    /// manages. Re-selecting never toggles shut, the collection entry
    /// swaps the one main-area editor, another rail panel or a request
    /// tab returns the main area to the request view, and deleting the
    /// open environment falls back instead of dropping out mid-panel.
    #[test]
    fn selecting_in_the_list_opens_the_main_area_editor() {
        use crate::message::{RequestMsg, SidebarPanel};
        let dir = crate::test_support::TempDir::new("env-main-editor");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        assert!(!shows_editor(&state), "collections panel, request view");

        send(&mut state, SidebarMsg::EnvironmentCreated);
        let first = created_id(&state);
        assert_eq!(state.sidebar.panel, SidebarPanel::Environments);
        assert_eq!(state.sidebar.env_editing.as_deref(), Some(first.as_str()));
        assert!(shows_editor(&state), "creating lands in the editor");

        send(&mut state, SidebarMsg::EnvironmentCreated);
        let second = created_id(&state);
        assert_eq!(state.sidebar.env_editing.as_deref(), Some(second.as_str()));

        send(&mut state, SidebarMsg::EnvironmentOpened(first.clone()));
        send(&mut state, SidebarMsg::EnvironmentOpened(first.clone()));
        assert_eq!(
            state.sidebar.env_editing.as_deref(),
            Some(first.as_str()),
            "selecting the open row keeps it open, no accordion toggle"
        );

        send(
            &mut state,
            SidebarMsg::PanelSelected(SidebarPanel::Collections),
        );
        assert!(!shows_editor(&state), "another rail panel: request view");
        send(
            &mut state,
            SidebarMsg::PanelSelected(SidebarPanel::Environments),
        );
        assert!(shows_editor(&state));
        assert_eq!(
            state.sidebar.env_editing.as_deref(),
            Some(first.as_str()),
            "the selection survives the rail round-trip"
        );

        let _ = crate::app::update::update(&mut state, Message::Request(RequestMsg::SwitchTab(0)));
        assert!(!shows_editor(&state), "a request tab: request view");
        assert_eq!(state.sidebar.panel, SidebarPanel::Environments);
        assert!(state.sidebar.env_editing.is_none());

        send(&mut state, SidebarMsg::NewCollection);
        let collection_id = state.collections.last().expect("collection").id.clone();
        send(
            &mut state,
            SidebarMsg::CollectionVariablesOpened(collection_id.clone()),
        );
        assert!(shows_editor(&state));
        assert_eq!(
            state.sidebar.coll_editing.as_deref(),
            Some(collection_id.as_str())
        );
        send(&mut state, SidebarMsg::EnvironmentOpened(first.clone()));
        assert!(state.sidebar.coll_editing.is_none(), "one editor at a time");
        assert_eq!(state.sidebar.env_editing.as_deref(), Some(first.as_str()));

        send(&mut state, SidebarMsg::EnvironmentDeleted(first));
        assert!(shows_editor(&state), "deleting the open one falls back");
        let fallback = state.sidebar.env_editing.clone().expect("a fallback");
        assert!(state.environments.iter().any(|e| e.id == fallback));

        // Collapsing the panel returns the request view; reopening it
        // brings the editor back.
        send(
            &mut state,
            SidebarMsg::PanelSelected(SidebarPanel::Environments),
        );
        assert!(state.sidebar.collapsed && !shows_editor(&state));
        send(
            &mut state,
            SidebarMsg::PanelSelected(SidebarPanel::Environments),
        );
        assert!(!state.sidebar.collapsed && shows_editor(&state));
    }

    /// Entering the panel with nothing selected opens the active
    /// environment, so the main area manages variables at once.
    #[test]
    fn entering_the_panel_opens_the_active_environment() {
        use crate::message::{RequestMsg, SidebarPanel};
        let dir = crate::test_support::TempDir::new("env-panel-entry");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let second = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentSelected(second.clone()));
        let _ = crate::app::update::update(&mut state, Message::Request(RequestMsg::SwitchTab(0)));
        assert!(state.sidebar.env_editing.is_none());

        send(
            &mut state,
            SidebarMsg::PanelSelected(SidebarPanel::Collections),
        );
        send(
            &mut state,
            SidebarMsg::PanelSelected(SidebarPanel::Environments),
        );
        assert_eq!(state.sidebar.env_editing.as_deref(), Some(second.as_str()));
        assert!(shows_editor(&state));
    }

    /// The Description column writes through like the value: into the
    /// environment's variable metadata, following a rename, and clearing
    /// it drops the metadata again. Collection variables keep theirs in
    /// the collection's description map.
    #[test]
    fn descriptions_write_through_and_follow_renames() {
        let dir = crate::test_support::TempDir::new("env-description");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let id = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentVarAdded(id.clone()));
        let first = row(&state, 0);
        send(
            &mut state,
            SidebarMsg::EnvironmentVarKeyChanged(id.clone(), first.clone(), "base_url".into()),
        );
        send(
            &mut state,
            SidebarMsg::EnvironmentVarValueChanged(id.clone(), first.clone(), "https://x".into()),
        );
        send(
            &mut state,
            SidebarMsg::EnvironmentVarDescriptionChanged(
                id.clone(),
                first.clone(),
                "Where the API runs".into(),
            ),
        );
        let env = state.environments.iter().find(|e| e.id == id).unwrap();
        assert_eq!(
            env.var_meta["base_url"].description.as_deref(),
            Some("Where the API runs")
        );

        send(
            &mut state,
            SidebarMsg::EnvironmentVarKeyChanged(id.clone(), first.clone(), "api_url".into()),
        );
        let env = state.environments.iter().find(|e| e.id == id).unwrap();
        assert_eq!(
            env.var_meta["api_url"].description.as_deref(),
            Some("Where the API runs"),
            "a rename carries the description"
        );
        assert!(!env.var_meta.contains_key("base_url"));

        send(
            &mut state,
            SidebarMsg::EnvironmentVarDescriptionChanged(id.clone(), first, String::new()),
        );
        let env = state.environments.iter().find(|e| e.id == id).unwrap();
        assert!(
            !env.var_meta.contains_key("api_url"),
            "clearing the description drops the empty metadata"
        );
    }

    #[test]
    fn duplicating_copies_variables_in_the_same_scope_and_opens_the_copy() {
        let dir = crate::test_support::TempDir::new("env-duplicate");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let id = created_id(&state);
        let name = state
            .environments
            .iter()
            .find(|e| e.id == id)
            .unwrap()
            .name
            .clone();
        send(&mut state, SidebarMsg::EnvironmentVarAdded(id.clone()));
        let first = row(&state, 0);
        send(
            &mut state,
            SidebarMsg::EnvironmentVarKeyChanged(id.clone(), first.clone(), "base_url".into()),
        );
        send(
            &mut state,
            SidebarMsg::EnvironmentVarValueChanged(
                id.clone(),
                first,
                "https://staging.example".into(),
            ),
        );

        send(&mut state, SidebarMsg::EnvironmentDuplicated(id.clone()));
        let copy = state.environments.last().unwrap();
        assert_eq!(copy.name, format!("{name} copy"));
        assert_ne!(copy.id, id);
        assert!(!copy.is_active, "the copy never steals activation");
        assert_eq!(
            copy.variables.get("base_url").map(String::as_str),
            Some("https://staging.example")
        );
        assert_eq!(
            state.folder_environments.get(&copy.id),
            state.folder_environments.get(&id),
            "same folder scope as the source"
        );
        assert_eq!(state.sidebar.env_editing.as_deref(), Some(copy.id.as_str()));

        // Duplicating again steps the name instead of colliding.
        send(&mut state, SidebarMsg::EnvironmentDuplicated(id));
        assert_eq!(
            state.environments.last().unwrap().name,
            format!("{name} copy 2")
        );
    }

    #[test]
    fn comparing_opens_one_against_the_other_and_closes_cleanly() {
        let dir = crate::test_support::TempDir::new("env-compare");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let first = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let second = created_id(&state);

        send(
            &mut state,
            SidebarMsg::EnvironmentCompareOpened(first.clone(), second.clone()),
        );
        assert_eq!(state.sidebar.env_editing.as_deref(), Some(first.as_str()));
        assert_eq!(state.sidebar.env_compare.as_deref(), Some(second.as_str()));

        // Comparing an environment with itself, or a stale id, is a no-op.
        send(
            &mut state,
            SidebarMsg::EnvironmentCompareOpened(first.clone(), first.clone()),
        );
        assert_eq!(state.sidebar.env_compare.as_deref(), Some(second.as_str()));

        send(&mut state, SidebarMsg::EnvironmentCompareClosed);
        assert_eq!(state.sidebar.env_compare, None);
        assert_eq!(
            state.sidebar.env_editing.as_deref(),
            Some(first.as_str()),
            "closing the comparison keeps editing"
        );

        // Opening another environment leaves the comparison behind.
        send(
            &mut state,
            SidebarMsg::EnvironmentCompareOpened(first, second.clone()),
        );
        send(&mut state, SidebarMsg::EnvironmentOpened(second));
        assert_eq!(state.sidebar.env_compare, None);
    }

    #[test]
    fn creating_after_a_delete_never_mints_a_duplicate_name_or_id() {
        let dir = crate::test_support::TempDir::new("env-create-unique");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let first = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let second = created_id(&state);
        // Delete the first, then create again: count+1 would mint a
        // second copy of the second environment (same name, same id).
        state.environments.retain(|e| e.id != first);
        state.folder_environments.remove(&first);
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let names: Vec<&str> = state.environments.iter().map(|e| e.name.as_str()).collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(names.len(), unique.len(), "names stay unique: {names:?}");
        let ids: Vec<&str> = state.environments.iter().map(|e| e.id.as_str()).collect();
        let mut unique_ids = ids.clone();
        unique_ids.sort_unstable();
        unique_ids.dedup();
        assert_eq!(ids.len(), unique_ids.len(), "ids stay unique: {ids:?}");
        assert!(state.environments.iter().any(|e| e.id == second));
    }

    #[test]
    fn compare_picker_opens_filters_and_closes_when_target_picked() {
        let dir = crate::test_support::TempDir::new("env-compare-picker");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let first = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let second = created_id(&state);

        send(
            &mut state,
            SidebarMsg::EnvironmentComparePickerOpened(first.clone()),
        );
        assert_eq!(
            state.sidebar.env_compare_picker,
            Some((first.clone(), String::new()))
        );
        assert!(state.modal_open());

        send(
            &mut state,
            SidebarMsg::EnvironmentComparePickerQueryChanged("staging".to_owned()),
        );
        assert_eq!(
            state.sidebar.env_compare_picker,
            Some((first.clone(), "staging".to_owned()))
        );

        send(
            &mut state,
            SidebarMsg::EnvironmentCompareOpened(first.clone(), second.clone()),
        );
        assert_eq!(state.sidebar.env_compare_picker, None);
        assert_eq!(state.sidebar.env_editing.as_deref(), Some(first.as_str()));
        assert_eq!(state.sidebar.env_compare.as_deref(), Some(second.as_str()));

        send(
            &mut state,
            SidebarMsg::EnvironmentComparePickerOpened(first),
        );
        assert!(state.sidebar.env_compare_picker.is_some());
        send(&mut state, SidebarMsg::EnvironmentComparePickerClosed);
        assert_eq!(state.sidebar.env_compare_picker, None);
    }
}
