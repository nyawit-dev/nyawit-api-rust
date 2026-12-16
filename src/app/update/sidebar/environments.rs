use std::collections::HashMap;

use nyawit_core::store::Change;

use crate::app::AppState;
use crate::domain::environment::{AppEnvironment, is_global_environment};
use crate::domain::request::KeyValue;
use crate::message::SidebarMsg;
use crate::state::sidebar::variable_rows;

pub(super) fn handle(state: &mut AppState, msg: SidebarMsg) {
    match msg {
        SidebarMsg::EnvironmentCreated => {
            let env = AppEnvironment {
                id: uuid::Uuid::new_v4().to_string(),
                // The seeded global environment is not user-created, so it
                // doesn't take a number — and being present (inactive) must
                // not stop the first real environment becoming active.
                name: format!(
                    "Environment {}",
                    state
                        .environments
                        .iter()
                        .filter(|e| !is_global_environment(e))
                        .count()
                        + 1
                ),
                variables: HashMap::new(),
                is_active: !state.environments.iter().any(|e| e.is_active),
                var_meta: Default::default(),
                extends: None,
            };
            save(state, &env);
            state.environments.push(env);
        }
        SidebarMsg::EnvironmentSelected(id) => {
            for env in &mut state.environments {
                env.is_active = env.id == id;
            }
            state.write(vec![Change::ActivateEnvironment {
                id: Some(id.clone()),
            }]);
        }
        SidebarMsg::EnvironmentToggleEdit(id) => toggle_edit(state, id),
        SidebarMsg::EnvironmentVarAdded(env_id)
            if state.sidebar.env_editing.as_deref() == Some(&env_id) =>
        {
            state.sidebar.env_edit_rows.push(KeyValue::new_empty());
        }
        SidebarMsg::EnvironmentVarKeyChanged(env_id, row, key) => {
            edit_row(state, &env_id, &row, |r| r.key = key);
        }
        SidebarMsg::EnvironmentVarValueChanged(env_id, row, value) => {
            edit_row(state, &env_id, &row, |r| r.value = value);
        }
        SidebarMsg::EnvironmentVarRemoved(env_id, row) => remove_row(state, &env_id, &row),
        SidebarMsg::CollectionVarToggleEdit(id) => toggle_coll_edit(state, id),
        SidebarMsg::CollectionVarAdded(collection_id)
            if state.sidebar.coll_editing.as_deref() == Some(&collection_id) =>
        {
            state.sidebar.coll_edit_rows.push(KeyValue::new_empty());
        }
        SidebarMsg::CollectionVarKeyChanged(collection_id, row, key) => {
            edit_coll_row(state, &collection_id, &row, |r| r.key = key);
        }
        SidebarMsg::CollectionVarValueChanged(collection_id, row, value) => {
            edit_coll_row(state, &collection_id, &row, |r| r.value = value);
        }
        SidebarMsg::CollectionVarRemoved(collection_id, row) => {
            remove_coll_row(state, &collection_id, &row);
        }
        _ => {}
    }
}

fn toggle_edit(state: &mut AppState, id: String) {
    if state.sidebar.env_editing.as_deref() == Some(&id) {
        state.sidebar.env_editing = None;
        state.sidebar.env_edit_rows.clear();
        return;
    }
    let rows = state
        .environments
        .iter()
        .find(|e| e.id == id)
        .map_or_else(Default::default, |e| variable_rows(e.variables.iter()));
    state.sidebar.env_editing = Some(id);
    state.sidebar.env_edit_rows = rows;
}

/// Applies one row's edit to the variables it touches: the key it had and
/// the key it has. Every other variable stays as stored, so a value a
/// script changed meanwhile survives typing in another row.
fn edit_row(state: &mut AppState, env_id: &str, row: &str, edit: impl FnOnce(&mut KeyValue)) {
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
            Some(row) => env.variables.insert(key.to_owned(), row.value.clone()),
            None => env.variables.remove(key),
        };
    }
    save_by_id(state, env_id);
}

fn save_by_id(state: &mut AppState, id: &str) {
    if let Some(env) = state.environments.iter().find(|e| e.id == id).cloned() {
        save(state, &env);
    }
}

fn save(state: &mut AppState, env: &AppEnvironment) {
    state.write(vec![Change::PutEnvironment(env.clone())]);
    // A folder environment's file lives in its collection folder: write
    // it now, as Bruno writes the environment file when it is edited —
    // not at the next session save.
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
// The collection editor in the Environments panel, mirroring the env editor
// above: draft rows (`coll_edit_rows`) write through per keystroke rekey —
// trimmed keys, blank keys never stored, the first row with a key wins —
// and each write upserts the whole collection, the store path a refreshed
// collection takes. The YAML file follows on the usual autosave.

fn toggle_coll_edit(state: &mut AppState, id: String) {
    if state.sidebar.coll_editing.as_deref() == Some(&id) {
        state.sidebar.coll_editing = None;
        state.sidebar.coll_edit_rows.clear();
        return;
    }
    let rows = state
        .collections
        .iter()
        .find(|c| c.id == id)
        .map_or_else(Default::default, |c| variable_rows(c.variables.iter()));
    state.sidebar.coll_editing = Some(id);
    state.sidebar.coll_edit_rows = rows;
}

fn edit_coll_row(
    state: &mut AppState,
    collection_id: &str,
    row: &str,
    edit: impl FnOnce(&mut KeyValue),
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
            Some(row) => collection
                .variables
                .insert(key.to_owned(), row.value.clone()),
            None => collection.variables.remove(key),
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
        send(&mut state, SidebarMsg::EnvironmentToggleEdit(id.clone()));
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
        send(&mut state, SidebarMsg::EnvironmentToggleEdit(id.clone()));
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
        assert_eq!(env_vars(&stored, &id)["token"], "fresh");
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
        send(&mut state, SidebarMsg::EnvironmentToggleEdit(first.clone()));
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
    fn the_curl_dialog_resolves_variables_unless_asked_to_keep_them() {
        let dir = crate::test_support::TempDir::new("curl-vars");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        send(&mut state, SidebarMsg::EnvironmentCreated);
        let id = created_id(&state);
        send(&mut state, SidebarMsg::EnvironmentToggleEdit(id.clone()));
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
        assert!(
            state
                .curl_modal_command
                .contains("https://api.example/users"),
            "{}",
            state.curl_modal_command
        );
        request(
            &mut state,
            crate::message::RequestMsg::CurlKeepVariablesToggled,
        );
        assert!(
            state.curl_modal_command.contains("{{base}}/users"),
            "{}",
            state.curl_modal_command
        );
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
            SidebarMsg::CollectionVarToggleEdit(collection_id.clone()),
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
        crate::app::boot::persist_file_workspace(&state);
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
}
