//! Hover popover for `{{variables}}`: showing the resolved value and
//! editing it back into the exact layer it came from.

use std::collections::HashMap;

use iced::Task;
use nyawit_core::store::Change;

use crate::app::AppState;
use crate::domain::environment::{AppEnvironment, GLOBAL_ENVIRONMENT_ID, GLOBAL_ENVIRONMENT_NAME};
use crate::message::{
    Message, VariableEnvironmentKind, VariableHover, VariableHoverHit, VariableMsg, VariableSource,
};

use super::sidebar::save_environment;

/// How long the popover survives after the pointer leaves its span,
/// so the pointer can travel into the card to click Edit.
const CLOSE_GRACE_MS: u64 = 450;

pub(super) fn handle(state: &mut AppState, msg: VariableMsg) -> Task<Message> {
    match msg {
        VariableMsg::Hovered { hit, left } => hovered(state, hit, left),
        VariableMsg::CardEntered => {
            if let Some(hover) = &mut state.chrome.variable_hover {
                hover.pinned = true;
                hover.seq += 1;
            }
            Task::none()
        }
        VariableMsg::CardLeft => {
            let Some(hover) = &mut state.chrome.variable_hover else {
                return Task::none();
            };
            hover.pinned = false;
            if hover.editing {
                return Task::none();
            }
            hover.seq += 1;
            close_later(hover.seq)
        }
        VariableMsg::EditOpened => {
            let Some(hover) = &state.chrome.variable_hover else {
                return Task::none();
            };
            let settings = state.variable_settings(hover.collection_id.as_deref());
            let resolved = settings.resolve(&hover.name);
            if matches!(resolved.source, VariableSource::Dynamic) {
                return Task::none();
            }
            let hover = state.chrome.variable_hover.as_mut().expect("checked above");
            hover.draft = resolved.value.clone().unwrap_or_default();
            hover.resolved = resolved;
            hover.editing = true;
            hover.pinned = true;
            hover.seq += 1;
            iced::widget::operation::focus(crate::ui::request::variable_popover::EDIT_INPUT_ID)
        }
        VariableMsg::DraftChanged(value) => {
            if let Some(hover) = &mut state.chrome.variable_hover
                && hover.editing
            {
                hover.draft = value;
            }
            Task::none()
        }
        VariableMsg::Save => save(state),
        VariableMsg::Cancel => {
            if let Some(hover) = &state.chrome.variable_hover {
                let settings = state.variable_settings(hover.collection_id.as_deref());
                let resolved = settings.resolve(&hover.name);
                let hover = state.chrome.variable_hover.as_mut().expect("checked above");
                hover.draft = resolved.value.clone().unwrap_or_default();
                hover.resolved = resolved;
                hover.editing = false;
            }
            Task::none()
        }
        VariableMsg::Copy => copy(state),
        VariableMsg::Close => {
            state.chrome.variable_hover = None;
            Task::none()
        }
        VariableMsg::CloseIfStale(seq) => {
            if state
                .chrome
                .variable_hover
                .as_ref()
                .is_some_and(|hover| hover.seq == seq && !hover.editing && !hover.pinned)
            {
                state.chrome.variable_hover = None;
            }
            Task::none()
        }
    }
}

fn close_later(seq: u64) -> Task<Message> {
    Task::perform(
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(CLOSE_GRACE_MS)).await;
            seq
        },
        |seq| Message::Variable(VariableMsg::CloseIfStale(seq)),
    )
}

fn active_collection_id(state: &AppState) -> Option<String> {
    let tab = state.tabs.active_tab();
    if let Some(example) = &tab.example {
        return Some(example.collection_id.clone());
    }
    tab.saved_as
        .as_ref()
        .map(|(collection_id, _)| collection_id.clone())
}

fn hovered(
    state: &mut AppState,
    hit: Option<VariableHoverHit>,
    left: Option<VariableHoverHit>,
) -> Task<Message> {
    let Some(hit) = hit else {
        // Leaving a span only closes the popover that span opened.
        // Every field sees the same cursor move: moving from field A
        // to field B publishes B's hit and A's leave in tree order,
        // and A's leave must not kill B's popover when it lands last.
        let Some(left) = left else {
            return Task::none();
        };
        let Some(hover) = &mut state.chrome.variable_hover else {
            return Task::none();
        };
        if hover.name != left.name || hover.span != left.span {
            return Task::none();
        }
        if hover.editing || hover.pinned {
            return Task::none();
        }
        hover.seq += 1;
        return close_later(hover.seq);
    };
    if state
        .chrome
        .variable_hover
        .as_ref()
        .is_some_and(|hover| hover.editing || hover.pinned)
    {
        return Task::none();
    }
    let collection_id = active_collection_id(state);
    if let Some(hover) = &mut state.chrome.variable_hover
        && hover.name == hit.name
        && hover.span == hit.span
        && hover.collection_id == collection_id
    {
        hover.seq += 1;
        return Task::none();
    }
    let seq = state
        .chrome
        .variable_hover
        .as_ref()
        .map_or(1, |hover| hover.seq + 1);
    let settings = state.variable_settings(collection_id.as_deref());
    let resolved = settings.resolve(&hit.name);
    state.chrome.variable_hover = Some(VariableHover {
        name: hit.name,
        span: hit.span,
        collection_id,
        draft: resolved.value.clone().unwrap_or_default(),
        resolved,
        editing: false,
        pinned: false,
        seq,
    });
    Task::none()
}

fn copy(state: &mut AppState) -> Task<Message> {
    let Some(hover) = &state.chrome.variable_hover else {
        return Task::none();
    };
    let settings = state.variable_settings(hover.collection_id.as_deref());
    let resolved = settings.resolve(&hover.name);
    if matches!(
        resolved.source,
        VariableSource::Dynamic | VariableSource::Unknown
    ) {
        return Task::none();
    }
    let Some(value) = settings
        .expanded(&hover.name)
        .map(|(value, _)| value)
        .or(resolved.value)
        .filter(|value| !value.is_empty())
    else {
        return Task::none();
    };
    let name = hover.name.clone();
    state.status_message = Some(crate::i18n::tr_format(
        "Variable {{{name}}} copied",
        &[("name", name)],
    ));
    iced::clipboard::write::<Message>(value)
}

fn save(state: &mut AppState) -> Task<Message> {
    let Some(hover) = state.chrome.variable_hover.clone() else {
        return Task::none();
    };
    if !hover.editing || hover.name.trim().is_empty() {
        return Task::none();
    }
    let settings = state.variable_settings(hover.collection_id.as_deref());
    let resolved = settings.resolve(&hover.name);
    let result = match &resolved.source {
        VariableSource::Dynamic => {
            Err(crate::i18n::tr("Dynamic variables can't be edited").to_owned())
        }
        VariableSource::Environment { id, name, kind } => {
            save_to_environment(state, id, &hover.name, &hover.draft)
                .map(|()| source_status(*kind, name))
        }
        VariableSource::Collection { id, name } => {
            save_to_collection(state, id, &hover.name, &hover.draft)
                .map(|()| crate::i18n::tr_format("Collection · {name}", &[("name", name.clone())]))
        }
        VariableSource::ProcessEnv => save_to_process_env(state, &hover.name, &hover.draft)
            .map(|()| crate::i18n::tr("process.env · workspace .env").to_owned()),
        VariableSource::Unknown => {
            let target = create_target(state);
            let label = state
                .environments
                .iter()
                .find(|env| env.id == target)
                .map_or_else(
                    || GLOBAL_ENVIRONMENT_NAME.to_owned(),
                    |env| env.name.clone(),
                );
            save_to_environment(state, &target, &hover.name, &hover.draft)
                .map(|()| crate::i18n::tr_format("Environment · {name}", &[("name", label)]))
        }
    };
    match result {
        Ok(source) => {
            let settings = state.variable_settings(hover.collection_id.as_deref());
            let resolved = settings.resolve(&hover.name);
            if let Some(current) = &mut state.chrome.variable_hover {
                current.draft = resolved.value.clone().unwrap_or_default();
                current.resolved = resolved;
                current.editing = false;
                current.pinned = true;
                current.seq += 1;
            }
            state.status_message = Some(crate::i18n::tr_format(
                "Variable {{{name}}} saved to {source}",
                &[("name", hover.name.clone()), ("source", source)],
            ));
        }
        Err(error) => {
            state.status_message = Some(error);
        }
    }
    Task::none()
}

fn source_status(kind: VariableEnvironmentKind, name: &str) -> String {
    match kind {
        VariableEnvironmentKind::Active => {
            crate::i18n::tr_format("Active environment · {name}", &[("name", name.to_owned())])
        }
        VariableEnvironmentKind::Folder => crate::i18n::tr_format(
            "Collection environment · {name}",
            &[("name", name.to_owned())],
        ),
        VariableEnvironmentKind::Global => {
            crate::i18n::tr_format("Global · {name}", &[("name", name.to_owned())])
        }
    }
}

/// Where an unknown variable is created: the active environment when
/// one is selected, else the global scope (created on the spot when
/// the workspace has none yet).
fn create_target(state: &mut AppState) -> String {
    if let Some(active) = state.environments.iter().find(|env| env.is_active) {
        return active.id.clone();
    }
    if state
        .environments
        .iter()
        .any(|env| env.id == GLOBAL_ENVIRONMENT_ID)
    {
        return GLOBAL_ENVIRONMENT_ID.to_owned();
    }
    let global = AppEnvironment {
        id: GLOBAL_ENVIRONMENT_ID.to_owned(),
        name: GLOBAL_ENVIRONMENT_NAME.to_owned(),
        variables: HashMap::new(),
        is_active: false,
        var_meta: Default::default(),
        extends: None,
    };
    state
        .folder_environments
        .insert(global.id.clone(), state.workspace_dir.clone());
    state.environments.push(global);
    GLOBAL_ENVIRONMENT_ID.to_owned()
}

fn save_to_environment(
    state: &mut AppState,
    env_id: &str,
    name: &str,
    value: &str,
) -> Result<(), String> {
    let Some(env) = state.environments.iter_mut().find(|env| env.id == env_id) else {
        return Err(crate::i18n::tr("The variable's source environment was not found").to_owned());
    };
    env.variables.insert(name.to_owned(), value.to_owned());
    env.var_meta.entry(name.to_owned()).or_default().enabled = true;
    let env = env.clone();
    state.sidebar.sync_env_rows(&state.environments);
    save_environment(state, &env);
    Ok(())
}

fn save_to_collection(
    state: &mut AppState,
    collection_id: &str,
    name: &str,
    value: &str,
) -> Result<(), String> {
    let Some(collection) = state
        .collections
        .iter_mut()
        .find(|collection| collection.id == collection_id)
    else {
        return Err(crate::i18n::tr("The variable's source collection was not found").to_owned());
    };
    collection
        .variables
        .insert(name.to_owned(), value.to_owned());
    let collection = collection.clone();
    state.sidebar.sync_coll_rows(&state.collections);
    state.write(vec![Change::PutCollection(collection)]);
    if let Some(root) = state.folder_collections.get(collection_id).cloned() {
        if crate::services::vcs::has_conflicts(&root) {
            state.status_message = Some(
                crate::i18n::tr(
                    "Collection variable saved, but the folder file was not written because of a merge conflict",
                )
                .to_owned(),
            );
        } else if let Err(error) = crate::app::boot::write_folder_collection(state, collection_id) {
            return Err(crate::i18n::tr_format(
                "Couldn't save the collection file: {error}",
                &[("error", error.to_string())],
            ));
        }
    }
    Ok(())
}

fn save_to_process_env(state: &mut AppState, name: &str, value: &str) -> Result<(), String> {
    let key = name
        .strip_prefix("process.env.")
        .filter(|key| !key.is_empty() && !key.contains(['=', '\n', '\r']))
        .ok_or_else(|| crate::i18n::tr("Invalid process.env name").to_owned())?;
    let path = state.workspace_dir.join(".env");
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(crate::i18n::tr_format(
                "Couldn't read .env: {error}",
                &[("error", error.to_string())],
            ));
        }
    };
    let updated = rewrite_dotenv(&existing, key, value)?;
    std::fs::write(&path, updated).map_err(|error| {
        crate::i18n::tr_format(
            "Couldn't save .env: {error}",
            &[("error", error.to_string())],
        )
    })?;
    state.process_env.insert(key.to_owned(), value.to_owned());
    state
        .watch_generation
        .set(state.watch_generation.get().wrapping_add(1));
    Ok(())
}

/// Rewrites one `KEY=VALUE` line in a `.env` text, preserving every
/// other line (comments included) byte for byte; appends the key
/// when it is not there yet. The quoting matches what
/// `parse_dotenv` reads back.
fn rewrite_dotenv(text: &str, key: &str, value: &str) -> Result<String, String> {
    let rendered = render_dotenv_value(value)?;
    let mut out: Vec<String> = Vec::new();
    let mut replaced = false;
    for line in text.lines() {
        let trimmed = line.trim();
        let exported = trimmed.starts_with("export ");
        let body = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        let is_key = !trimmed.starts_with('#')
            && body
                .split_once('=')
                .is_some_and(|(candidate, _)| candidate.trim() == key);
        if is_key {
            if !replaced {
                out.push(format!(
                    "{}{key}={rendered}",
                    if exported { "export " } else { "" }
                ));
                replaced = true;
            }
            // Later duplicates are dropped: the parser's last-wins
            // would otherwise resurrect the old value on reload.
        } else {
            out.push(line.to_owned());
        }
    }
    if !replaced {
        out.push(format!("{key}={rendered}"));
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    Ok(joined)
}

fn render_dotenv_value(value: &str) -> Result<String, String> {
    if value.contains(['\n', '\r']) {
        return Err(crate::i18n::tr("A process.env value must not contain a newline").to_owned());
    }
    if value.is_empty() {
        return Ok(String::new());
    }
    let plain = value
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || "_./:@%+-".contains(ch));
    if plain {
        return Ok(value.to_owned());
    }
    if !value.contains('\'') {
        return Ok(format!("'{value}'"));
    }
    if !value.contains('"') {
        return Ok(format!("\"{value}\""));
    }
    Err(crate::i18n::tr("A process.env value contains both single and double quotes").to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::collection::Collection;

    fn env(id: &str, name: &str, vars: &[(&str, &str)], active: bool) -> AppEnvironment {
        AppEnvironment {
            id: id.to_owned(),
            name: name.to_owned(),
            variables: vars
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
            is_active: active,
            var_meta: Default::default(),
            extends: None,
        }
    }

    fn state_with(dir: &std::path::Path) -> AppState {
        crate::app::boot::load(dir.to_path_buf())
    }

    fn hover(state: &mut AppState, name: &str, collection_id: Option<&str>) {
        let settings = state.variable_settings(collection_id);
        let resolved = settings.resolve(name);
        state.chrome.variable_hover = Some(VariableHover {
            name: name.to_owned(),
            span: iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            collection_id: collection_id.map(str::to_owned),
            draft: resolved.value.clone().unwrap_or_default(),
            resolved,
            editing: false,
            pinned: true,
            seq: 1,
        });
    }

    fn edit_and_save(state: &mut AppState, value: &str) {
        let _ = handle(state, VariableMsg::EditOpened);
        let _ = handle(state, VariableMsg::DraftChanged(value.to_owned()));
        let _ = handle(state, VariableMsg::Save);
    }

    #[test]
    fn save_writes_to_the_winning_layer() {
        let dir = crate::test_support::TempDir::new("var-hover-layers");
        let mut state = state_with(dir.path());
        state.environments = vec![
            env(
                "global",
                "Global",
                &[("shared", "global"), ("g", "1")],
                false,
            ),
            env("env-1", "dev", &[("shared", "active")], true),
        ];
        let mut collection = Collection::new("Shop".to_owned());
        collection.id = "c1".to_owned();
        collection
            .variables
            .insert("shared".to_owned(), "collection".to_owned());
        collection.variables.insert("c".to_owned(), "2".to_owned());
        state.collections = vec![collection];

        hover(&mut state, "shared", Some("c1"));
        edit_and_save(&mut state, "edited");
        assert_eq!(state.environments[1].variables["shared"], "edited");
        assert_eq!(state.environments[0].variables["shared"], "global");
        assert_eq!(state.collections[0].variables["shared"], "collection");

        hover(&mut state, "c", Some("c1"));
        edit_and_save(&mut state, "3");
        assert_eq!(state.collections[0].variables["c"], "3");

        hover(&mut state, "g", Some("c1"));
        edit_and_save(&mut state, "9");
        assert_eq!(state.environments[0].variables["g"], "9");
    }

    #[test]
    fn unknown_is_created_in_active_then_global() {
        let dir = crate::test_support::TempDir::new("var-hover-unknown");
        let mut state = state_with(dir.path());
        state.environments = vec![
            env("global", "Global", &[], false),
            env("env-1", "dev", &[], true),
        ];
        hover(&mut state, "fresh", None);
        edit_and_save(&mut state, "v1");
        assert_eq!(state.environments[1].variables["fresh"], "v1");
        assert!(!state.environments[0].variables.contains_key("fresh"));

        state.environments[1].is_active = false;
        hover(&mut state, "other", None);
        edit_and_save(&mut state, "v2");
        assert_eq!(state.environments[0].variables["other"], "v2");

        // No global at all: one is created.
        state.environments.retain(|env| env.id != "global");
        hover(&mut state, "third", None);
        edit_and_save(&mut state, "v3");
        let global = state
            .environments
            .iter()
            .find(|env| env.id == "global")
            .expect("global created");
        assert_eq!(global.variables["third"], "v3");
    }

    #[test]
    fn process_env_save_rewrites_the_dotenv_file() {
        let dir = crate::test_support::TempDir::new("var-hover-dotenv");
        let mut state = state_with(dir.path());
        std::fs::write(
            state.workspace_dir.join(".env"),
            "# keep me\nexport API_KEY=old\nOTHER=1\nAPI_KEY=duplicate\n",
        )
        .unwrap();
        state
            .process_env
            .insert("API_KEY".to_owned(), "old".to_owned());
        hover(&mut state, "process.env.API_KEY", None);
        edit_and_save(&mut state, "new value");
        let text = std::fs::read_to_string(state.workspace_dir.join(".env")).unwrap();
        assert!(text.contains("# keep me"), "{text}");
        assert!(text.contains("OTHER=1"), "{text}");
        assert!(text.contains("export API_KEY='new value'"), "{text}");
        assert!(!text.contains("duplicate"), "{text}");
        assert_eq!(state.process_env["API_KEY"], "new value");
        let parsed = crate::domain::environment::parse_dotenv(&text);
        assert_eq!(parsed["API_KEY"], "new value");
    }

    #[test]
    fn dynamic_tokens_cannot_be_edited() {
        let dir = crate::test_support::TempDir::new("var-hover-dynamic");
        let mut state = state_with(dir.path());
        hover(&mut state, "$guid", None);
        let _ = handle(&mut state, VariableMsg::EditOpened);
        assert!(!state.chrome.variable_hover.as_ref().unwrap().editing);
    }

    #[test]
    fn stale_close_and_pinned_card_keep_the_popover() {
        let dir = crate::test_support::TempDir::new("var-hover-stale");
        let mut state = state_with(dir.path());
        state.environments = vec![env("env-1", "dev", &[("base", "x")], true)];
        hover(&mut state, "base", None);
        state.chrome.variable_hover.as_mut().unwrap().pinned = false;
        let left = VariableHoverHit {
            name: "base".into(),
            span: iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        };
        let _ = handle(
            &mut state,
            VariableMsg::Hovered {
                hit: None,
                left: Some(left),
            },
        );
        let seq = state.chrome.variable_hover.as_ref().unwrap().seq;
        let _ = handle(&mut state, VariableMsg::CardEntered);
        let _ = handle(&mut state, VariableMsg::CloseIfStale(seq));
        assert!(state.chrome.variable_hover.is_some(), "pinned survives");
        let _ = handle(&mut state, VariableMsg::CardLeft);
        let seq = state.chrome.variable_hover.as_ref().unwrap().seq;
        let _ = handle(&mut state, VariableMsg::CloseIfStale(seq));
        assert!(state.chrome.variable_hover.is_none(), "stale close lands");
    }

    #[test]
    fn leaving_one_field_never_kills_another_fields_popover() {
        let dir = crate::test_support::TempDir::new("var-hover-race");
        let mut state = state_with(dir.path());
        state.environments = vec![env("env-1", "dev", &[("a", "1"), ("b", "2")], true)];
        // Field B's hit lands first, then field A's leave: B stays.
        hover(&mut state, "b", None);
        state.chrome.variable_hover.as_mut().unwrap().pinned = false;
        let seq = state.chrome.variable_hover.as_ref().unwrap().seq;
        let left_a = VariableHoverHit {
            name: "a".into(),
            span: iced::Rectangle {
                x: 100.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        };
        let _ = handle(
            &mut state,
            VariableMsg::Hovered {
                hit: None,
                left: Some(left_a),
            },
        );
        let hover = state.chrome.variable_hover.as_ref().expect("B survives");
        assert_eq!(hover.name, "b");
        assert_eq!(hover.seq, seq, "no close was scheduled");
    }
}
