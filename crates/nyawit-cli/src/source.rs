use std::path::{Path, PathBuf};

use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::ImportedCollection;
use nyawit_core::domain::model::Scripts;
use nyawit_core::store::{SessionStore, Workspace};
use nyawit_formats::import::{ImportOutcome, import_collection};
use nyawit_store::FileStore;
use serde::Deserialize;

use crate::args::RunOptions;

/// The collections to run and the environment to run them with.
pub(crate) struct Loaded {
    pub(crate) collections: Vec<ImportedCollection>,
    /// Every environment the source carries, as defined — for `docs
    /// generate`, which documents them (masked) rather than resolving
    /// with them. Never carries `process.env.*` entries.
    pub(crate) environments: Vec<AppEnvironment>,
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
    let environments = match &saved {
        Some((ws, _)) if !from_file => ws.environments.clone(),
        _ => outcome.environments.clone(),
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
        environments,
        global,
        env: nyawit_core::domain::environment::with_process_env(&env, &process),
    })
}

/// A Bruno workspace or collection folder as the source, like
/// `bru run` in a collection directory: the manifest's collections (or
/// the folder's own collection) run in order, `--env` picks a folder or
/// global environment by name, and `process.env.*` comes from the
/// folder's `.env`.
/// Legacy `.bru` folders are never opened as-is, in the CLI exactly
/// as in the app and MCP: the user migrates them to YAML first.
fn refuse_legacy_bru(path: &Path) -> Result<(), String> {
    if nyawit_store::collection_folder::legacy_bru_info(path).is_some() {
        return Err(format!(
            "{} still uses the legacy .bru format; open it in Nyawit API and migrate it to YAML first",
            path.display()
        ));
    }
    Ok(())
}

fn load_folder(dir: &Path, options: &RunOptions) -> Result<Loaded, String> {
    // A legacy native workspace migrates to the Bruno layout first,
    // with its backup, exactly as opening it in the app does.
    if nyawit_store::legacy_workspace::is_legacy_workspace(dir) {
        nyawit_store::legacy_workspace::migrate(dir).map_err(|e| e.clone())?;
    }
    let mut outcome = ImportOutcome::default();
    if nyawit_store::bruno_workspace::is_workspace(dir) {
        let manifest =
            nyawit_store::bruno_workspace::read_manifest(dir).map_err(|e| e.to_string())?;
        for reference in &manifest.collections {
            let path = if reference.path.is_absolute() {
                reference.path.clone()
            } else {
                dir.join(&reference.path)
            };
            refuse_legacy_bru(&path)?;
            let read = nyawit_store::collection_folder::read(&path).map_err(|e| e.to_string())?;
            outcome.collections.extend(read.collections);
            outcome.environments.extend(read.environments);
            outcome.warnings.extend(read.warnings);
        }
        let bru_globals = nyawit_store::bruno_workspace::global_bru_environments(dir);
        if !bru_globals.is_empty() {
            return Err(format!(
                "global environments {} still use the legacy .bru format; open the workspace in Nyawit API and migrate them to YAML first",
                bru_globals
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        outcome
            .environments
            .extend(nyawit_store::bruno_workspace::global_environments(dir));
    } else if nyawit_store::collection_folder::is_collection_folder(dir) {
        refuse_legacy_bru(dir)?;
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
    let environments = outcome.environments.clone();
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
        environments,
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

/// The app's saved workspace and global scripts: the active workspace
/// from the registry in `data_dir`, read from its Bruno folders (a
/// legacy native workspace migrates first). A directory with no saved
/// data is an error rather than a new, empty one.
fn saved_data(data_dir: &Path) -> Result<(Workspace, Scripts), String> {
    /// The session fields that hold the global scripts.
    #[derive(Deserialize)]
    struct Session {
        #[serde(default)]
        global_pre_request_script: String,
        #[serde(default)]
        global_test_script: String,
    }
    let workspace_dir = if data_dir.join(nyawit_store::REGISTRY_FILE).is_file()
        || data_dir.join("workspaces.json").is_file()
    {
        nyawit_store::WorkspaceRegistry::load_or_create(data_dir)
            .map_err(|e| e.to_string())?
            .active_dir()
    } else if nyawit_store::bruno_workspace::is_workspace(data_dir)
        || nyawit_store::legacy_workspace::is_legacy_workspace(data_dir)
    {
        data_dir.to_path_buf()
    } else {
        return Err(format!(
            "no saved Nyawit API data in {}; pass --data-dir, or a collection file",
            data_dir.display()
        ));
    };
    if nyawit_store::legacy_workspace::is_legacy_workspace(&workspace_dir) {
        nyawit_store::legacy_workspace::migrate(&workspace_dir).map_err(|e| e.clone())?;
    }
    let mut workspace = Workspace {
        collections: Vec::new(),
        groups: Vec::new(),
        requests: Vec::new(),
        environments: Vec::new(),
    };
    if nyawit_store::bruno_workspace::is_workspace(&workspace_dir) {
        let manifest = nyawit_store::bruno_workspace::read_manifest(&workspace_dir)
            .map_err(|e| e.to_string())?;
        for reference in &manifest.collections {
            let path = if reference.path.is_absolute() {
                reference.path.clone()
            } else {
                workspace_dir.join(&reference.path)
            };
            refuse_legacy_bru(&path)?;
            let read = nyawit_store::collection_folder::read(&path).map_err(|e| e.to_string())?;
            for imported in read.collections {
                flatten(imported, &mut workspace);
            }
            workspace.environments.extend(read.environments);
        }
        workspace
            .environments
            .extend(nyawit_store::bruno_workspace::global_environments(
                &workspace_dir,
            ));
    }
    let state_root = nyawit_store::bruno_workspace::state_dir_for(data_dir, &workspace_dir);
    let global = FileStore::open_with_state(&workspace_dir, &state_root)
        .and_then(|store| store.load_session::<Session>())
        .ok()
        .flatten()
        .or_else(|| {
            std::fs::read_to_string(workspace_dir.join(".nyawit/session.json"))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
        })
        .map_or_else(Scripts::default, |session| Scripts {
            pre_request: session.global_pre_request_script,
            test: session.global_test_script,
        });
    Ok((workspace, global))
}

/// One imported collection into the flat workspace lists.
#[allow(clippy::items_after_statements)]
fn flatten(imported: ImportedCollection, workspace: &mut Workspace) {
    workspace.collections.push(imported.collection);
    workspace.requests.extend(imported.requests);
    fn walk(groups: Vec<nyawit_core::domain::group::ImportedGroup>, workspace: &mut Workspace) {
        for group in groups {
            workspace.groups.push(nyawit_core::domain::group::Group {
                id: group.id,
                parent_id: group.parent_id,
                parent_is_collection: group.parent_is_collection,
                name: group.name,
                display_name: group.display_name,
                sort_order: group.sort_order,
                docs: group.docs,
                description: group.description,
                tags: group.tags,
                defaults: group.defaults,
            });
            workspace.requests.extend(group.requests);
            walk(group.groups, workspace);
        }
    }
    walk(imported.groups, workspace);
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
