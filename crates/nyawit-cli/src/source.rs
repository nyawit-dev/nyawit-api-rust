use std::path::{Path, PathBuf};

use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::ImportedCollection;
use nyawit_core::domain::model::Scripts;
use nyawit_core::store::{SessionStore, Workspace, WorkspaceStore};
use nyawit_formats::import::{ImportOutcome, import_collection};
use nyawit_store::FileStore;
use serde::Deserialize;

use crate::args::RunOptions;

/// The collections to run and the environment to run them with.
pub(crate) struct Loaded {
    pub(crate) collections: Vec<ImportedCollection>,
    /// The app's global scripts, for a collection saved in the app.
    pub(crate) global: Scripts,
    /// The `--env` environment, or an empty one, with the `--var`s set and
    /// a file's own variables, like a Postman collection's, under both. It
    /// lives for the whole run, so what one request's scripts set, the next
    /// one reads.
    pub(crate) env: AppEnvironment,
}

pub(crate) fn load(options: &RunOptions) -> Result<Loaded, String> {
    let file = Path::new(&options.source);
    if file.is_dir() {
        return load_folder(file, options);
    }
    let from_file = file.is_file();
    let saved = if from_file && options.env.is_none() {
        None
    } else {
        Some(saved_data(&data_dir(options))?)
    };
    let workspace = saved.as_ref().map(|(ws, _)| ws);
    let (outcome, global) = match &saved {
        Some((ws, global)) if !from_file => (
            vec![saved_collection(ws, &options.source)?].into(),
            global.clone(),
        ),
        _ => (imported(file)?, Scripts::default()),
    };
    let mut env = match (&options.env, workspace) {
        (Some(name), Some(ws)) => {
            let found = saved_env(ws, name)?;
            nyawit_core::domain::environment::flattened(&found, &ws.environments)
        }
        _ => AppEnvironment {
            id: "nyawit-cli".to_owned(),
            name: "nyawit-cli".to_owned(),
            variables: Default::default(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        },
    };
    let outcome_envs = outcome.environments;
    let all_envs: Vec<AppEnvironment> = outcome_envs
        .iter()
        .map(|e| nyawit_core::domain::environment::flattened(e, &outcome_envs))
        .collect();
    for (key, value) in all_envs.iter().flat_map(|e| e.variables.iter()) {
        env.variables
            .entry(key.clone())
            .or_insert_with(|| value.clone());
    }
    env.variables.extend(options.vars.iter().cloned());
    let process = dotenv_in(&data_dir(options));
    Ok(Loaded {
        collections: outcome.collections,
        global,
        env: nyawit_core::domain::environment::with_process_env(&env, &process),
    })
}

/// A Bruno workspace or collection folder as the source, like
/// `bru run` in a collection directory: the manifest's collections (or
/// the folder's own collection) run in order, `--env` picks a folder or
/// global environment by name, and `process.env.*` comes from the
/// folder's `.env`.
fn load_folder(dir: &Path, options: &RunOptions) -> Result<Loaded, String> {
    let mut outcome = ImportOutcome::default();
    if nyawit_store::bruno_workspace::is_workspace(dir) {
        let manifest =
            nyawit_store::bruno_workspace::read_manifest(dir).map_err(|e| e.to_string())?;
        for reference in &manifest.collections {
            let read = nyawit_store::collection_folder::read(&reference.path)
                .map_err(|e| e.to_string())?;
            outcome.collections.extend(read.collections);
            outcome.environments.extend(read.environments);
            outcome.warnings.extend(read.warnings);
        }
        outcome
            .environments
            .extend(nyawit_store::bruno_workspace::global_environments(dir));
    } else if nyawit_store::collection_folder::is_collection_folder(dir) {
        outcome = nyawit_store::collection_folder::read(dir).map_err(|e| e.to_string())?;
    } else {
        return Err(format!(
            "{} is not a Bruno workspace or collection folder",
            dir.display()
        ));
    }
    for warning in &outcome.warnings {
        eprintln!("nyawit-cli: {}: {warning}", dir.display());
    }
    let all_envs = outcome.environments.clone();
    let flattened_all: Vec<AppEnvironment> = all_envs
        .iter()
        .map(|e| nyawit_core::domain::environment::flattened(e, &all_envs))
        .collect();
    let mut env = match &options.env {
        Some(name) => {
            let found = unique(&flattened_all, name, |e| (&e.id, &e.name), "environment")?;
            found.clone()
        }
        None => AppEnvironment {
            id: "nyawit-cli".to_owned(),
            name: "nyawit-cli".to_owned(),
            variables: Default::default(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        },
    };
    for (key, value) in flattened_all.iter().flat_map(|e| e.variables.iter()) {
        env.variables
            .entry(key.clone())
            .or_insert_with(|| value.clone());
    }
    env.variables.extend(options.vars.iter().cloned());
    let process = dotenv_in(dir);
    Ok(Loaded {
        collections: outcome.collections,
        global: Scripts::default(),
        env: nyawit_core::domain::environment::with_process_env(&env, &process),
    })
}

fn dotenv_in(dir: &Path) -> std::collections::HashMap<String, String> {
    std::fs::read_to_string(dir.join(".env")).map_or_else(
        |_| std::collections::HashMap::new(),
        |text| nyawit_core::domain::environment::parse_dotenv(&text),
    )
}

fn data_dir(options: &RunOptions) -> PathBuf {
    options.data_dir.clone().unwrap_or_else(|| {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("nyawit")
    })
}

/// The app's saved workspace and global scripts. A directory without the
/// app's database is an error rather than a new, empty one.
fn saved_data(data_dir: &Path) -> Result<(Workspace, Scripts), String> {
    /// The session fields that hold the global scripts.
    #[derive(Deserialize)]
    struct Session {
        #[serde(default)]
        global_pre_request_script: String,
        #[serde(default)]
        global_test_script: String,
    }
    if !nyawit_store::file_workspace::FileWorkspace::is_workspace(data_dir)
        && !data_dir.join(".nyawit/session.json").is_file()
    {
        return Err(format!(
            "no saved Nyawit API data in {}; pass --data-dir, or a collection file",
            data_dir.display()
        ));
    }
    let store = FileStore::open(data_dir).map_err(|e| e.to_string())?;
    let workspace = store.load_workspace().map_err(|e| e.to_string())?;
    let global = match store.load_session::<Session>() {
        Ok(Some(session)) => Scripts {
            pre_request: session.global_pre_request_script,
            test: session.global_test_script,
        },
        Ok(None) => Scripts::default(),
        Err(e) => {
            eprintln!("nyawit-cli: running without the app's global scripts: {e}");
            Scripts::default()
        }
    };
    Ok((workspace, global))
}

fn saved_collection(ws: &Workspace, name: &str) -> Result<ImportedCollection, String> {
    let collection = unique(&ws.collections, name, |c| (&c.id, &c.name), "collection")?;
    let requests: Vec<_> = ws
        .requests
        .iter()
        .filter(|r| r.collection_id == collection.id)
        .cloned()
        .collect();
    Ok(ImportedCollection::from_parts(
        collection.clone(),
        &ws.groups,
        &requests,
    ))
}

fn saved_env(ws: &Workspace, name: &str) -> Result<AppEnvironment, String> {
    unique(&ws.environments, name, |e| (&e.id, &e.name), "environment").cloned()
}

/// The one item whose id or name is `wanted`.
fn unique<'a, T>(
    items: &'a [T],
    wanted: &str,
    id_and_name: impl Fn(&T) -> (&String, &String),
    what: &str,
) -> Result<&'a T, String> {
    let mut matches = items.iter().filter(|item| {
        let (id, name) = id_and_name(item);
        id == wanted || name == wanted
    });
    match (matches.next(), matches.next()) {
        (Some(item), None) => Ok(item),
        (None, _) => Err(format!("no saved {what} is called '{wanted}'")),
        (Some(_), Some(_)) => Err(format!(
            "more than one saved {what} is called '{wanted}'; use its id"
        )),
    }
}

fn imported(file: &Path) -> Result<ImportOutcome, String> {
    let text = std::fs::read_to_string(file)
        .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let outcome = import_collection(&text)?;
    for warning in &outcome.warnings {
        eprintln!("nyawit-cli: {}: {warning}", file.display());
    }
    Ok(outcome)
}
