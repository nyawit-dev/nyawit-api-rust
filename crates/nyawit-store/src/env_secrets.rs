//! Environment secret values, kept on this machine only.
//!
//! Bruno writes a secret environment variable into the environment file
//! as a name with `secret: true` and no value; the value lives in its
//! local application-data store and comes back on the next launch. This
//! is that store: one JSON file under the workspace's state root (app
//! data, outside the workspace and collection folders, so it can never
//! be committed or exported with the project), keyed by workspace +
//! owning folder (the collection folder, or the workspace root for
//! global environments) + environment name + variable name — the same
//! path-and-name identity the environment files themselves use.
//!
//! Honest limit: the values are plain JSON, protected by file
//! permissions (0600, directory 0700 on Unix), not encryption. Bruno
//! encrypts with OS-level encryption when available and falls back to
//! AES-256; a key stored beside the file would only be obfuscation, so
//! this store does not pretend otherwise.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::secrets::{is_credential_name, is_secret_value};
use serde::{Deserialize, Serialize};

const LOCAL_DIR: &str = ".nyawit";
const SECRETS_FILE: &str = "env-secrets.json";

/// One stored secret value and the identity it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvSecret {
    /// The workspace folder the environment was opened in.
    pub workspace: String,
    /// The folder owning the environment: a collection folder, or the
    /// workspace root for workspace-global environments.
    pub owner: String,
    pub environment: String,
    pub variable: String,
    pub value: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    #[serde(default = "version_one")]
    version: u32,
    #[serde(default)]
    secrets: Vec<EnvSecret>,
}

fn version_one() -> u32 {
    1
}

/// Whether `name` in `env` is a secret whose value must stay out of the
/// project files: marked `secret` in its metadata, or credential-named
/// with a literal value (the rule the environment writers already use).
pub fn is_secret_variable(env: &AppEnvironment, name: &str, value: &str) -> bool {
    env.var_meta.get(name).is_some_and(|meta| meta.secret)
        || (is_credential_name(name) && is_secret_value(value))
}

fn normalize(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned()
}

fn secrets_path(state_root: &Path) -> PathBuf {
    state_root.join(LOCAL_DIR).join(SECRETS_FILE)
}

/// Every stored secret. A missing file is an empty store; a file that
/// cannot be parsed is an error, so a sync never silently overwrites
/// values it could not read.
pub fn load(state_root: &Path) -> Result<Vec<EnvSecret>, String> {
    let path = secrets_path(state_root);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let file: SecretsFile =
        serde_json::from_str(&text).map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
    Ok(file.secrets)
}

fn save(state_root: &Path, secrets: &[EnvSecret]) -> Result<(), String> {
    let path = secrets_path(state_root);
    let dir = path.parent().expect("secrets path has a parent");
    crate::data_dir::create_private_dir(dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // The directory may already exist (the file store made it with
    // default permissions): tighten it now that it holds secrets.
    let _ = crate::data_dir::restrict(dir, 0o700);
    let file = SecretsFile {
        version: 1,
        secrets: secrets.to_vec(),
    };
    let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    // Belt and braces for the default workspace, whose folder is the
    // app-data directory itself: a repository rooted above this
    // directory must never stage the secrets file.
    let _ = std::fs::write(dir.join(".gitignore"), "*\n");
    write_private(&path, &text)
}

/// Atomic write with owner-only permissions from the moment the temp
/// file exists, so the values are never briefly world-readable.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(&tmp)
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    drop(file);
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// The secret entries `environments` currently hold, keyed by their
/// owning folder (`owners`, environment id → folder; `default_owner`
/// for environments with no folder of their own).
fn entries_of(
    workspace: &Path,
    environments: &[AppEnvironment],
    owners: &HashMap<String, PathBuf>,
    default_owner: &Path,
) -> Vec<EnvSecret> {
    let mut out = Vec::new();
    for env in environments {
        let owner = owners.get(&env.id).map_or(default_owner, PathBuf::as_path);
        for (name, value) in &env.variables {
            if !value.is_empty() && is_secret_variable(env, name, value) {
                out.push(EnvSecret {
                    workspace: normalize(workspace),
                    owner: normalize(owner),
                    environment: env.name.clone(),
                    variable: name.clone(),
                    value: value.clone(),
                });
            }
        }
    }
    out
}

/// Replaces the stored secrets of exactly the environments in
/// `environments` with the values they hold now: a renamed or removed
/// variable, a cleared value and a variable un-marked as secret all
/// drop out, while environments not in the list (another workspace's,
/// a collection folder not opened right now) keep theirs.
pub fn sync(
    state_root: &Path,
    workspace: &Path,
    environments: &[AppEnvironment],
    owners: &HashMap<String, PathBuf>,
    default_owner: &Path,
) -> Result<(), String> {
    let workspace_key = normalize(workspace);
    let scopes: Vec<(String, String)> = environments
        .iter()
        .map(|env| {
            let owner = owners.get(&env.id).map_or(default_owner, PathBuf::as_path);
            (normalize(owner), env.name.clone())
        })
        .collect();
    let mut kept: Vec<EnvSecret> = load(state_root)?
        .into_iter()
        .filter(|secret| {
            secret.workspace != workspace_key
                || !scopes.contains(&(secret.owner.clone(), secret.environment.clone()))
        })
        .collect();
    kept.extend(entries_of(workspace, environments, owners, default_owner));
    kept.sort_by(|a, b| {
        (&a.workspace, &a.owner, &a.environment, &a.variable).cmp(&(
            &b.workspace,
            &b.owner,
            &b.environment,
            &b.variable,
        ))
    });
    kept.dedup_by(|a, b| {
        a.workspace == b.workspace
            && a.owner == b.owner
            && a.environment == b.environment
            && a.variable == b.variable
    });
    save(state_root, &kept)
}

/// Drops every stored secret of one environment (it was deleted).
/// Undo restores the environment in memory with its values, and the
/// next [`sync`] stores them again.
pub fn forget_environment(
    state_root: &Path,
    workspace: &Path,
    owner: &Path,
    environment: &str,
) -> Result<(), String> {
    let (workspace, owner) = (normalize(workspace), normalize(owner));
    let kept: Vec<EnvSecret> = load(state_root)?
        .into_iter()
        .filter(|secret| {
            !(secret.workspace == workspace
                && secret.owner == owner
                && secret.environment == environment)
        })
        .collect();
    save(state_root, &kept)
}

/// Moves one environment's stored secrets to its new name.
pub fn rename_environment(
    state_root: &Path,
    workspace: &Path,
    owner: &Path,
    old: &str,
    new: &str,
) -> Result<(), String> {
    let (workspace, owner) = (normalize(workspace), normalize(owner));
    let mut secrets = load(state_root)?;
    for secret in &mut secrets {
        if secret.workspace == workspace && secret.owner == owner && secret.environment == old {
            new.clone_into(&mut secret.environment);
        }
    }
    save(state_root, &secrets)
}

/// Fills the secret values of `environments` back in from the store:
/// the restart half. Only variables the environment marks secret (or
/// credential-named ones) are filled, and only when the file left them
/// empty — a literal value in the file wins over the stored one.
pub fn restore(
    state_root: &Path,
    workspace: &Path,
    environments: &mut [AppEnvironment],
    owners: &HashMap<String, PathBuf>,
    default_owner: &Path,
) -> Result<usize, String> {
    let workspace_key = normalize(workspace);
    let stored: BTreeMap<(String, String, String), String> = load(state_root)?
        .into_iter()
        .filter(|secret| secret.workspace == workspace_key)
        .map(|secret| {
            (
                (secret.owner, secret.environment, secret.variable),
                secret.value,
            )
        })
        .collect();
    let mut restored = 0;
    for env in environments.iter_mut() {
        let owner = owners.get(&env.id).map_or(default_owner, PathBuf::as_path);
        let owner_key = normalize(owner);
        // Names this environment declares secret, from metadata or the
        // credential-name rule, plus any stored name the file no
        // longer lists as a variable but still marks secret.
        let mut names: Vec<String> = env.variables.keys().cloned().collect();
        names.extend(
            env.var_meta
                .iter()
                .filter(|(_, meta)| meta.secret)
                .map(|(name, _)| name.clone()),
        );
        names.sort();
        names.dedup();
        for name in names {
            let current = env.variables.get(&name).cloned().unwrap_or_default();
            if !current.is_empty() || !is_secret_variable(env, &name, &current) {
                // A credential-named variable with an empty file value
                // is still a secret slot: is_secret_value("") is false,
                // so check the name rule directly for the empty case.
                if !(current.is_empty() && is_credential_name(&name)) {
                    continue;
                }
            }
            if let Some(value) = stored.get(&(owner_key.clone(), env.name.clone(), name.clone())) {
                env.variables.insert(name, value.clone());
                restored += 1;
            }
        }
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_core::domain::environment::EnvVarMeta;
    use nyawit_testkit::TempDir;

    fn env(name: &str, vars: &[(&str, &str)], secret: &[&str]) -> AppEnvironment {
        AppEnvironment {
            id: format!("id-{name}"),
            name: name.to_owned(),
            variables: vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            is_active: false,
            var_meta: secret
                .iter()
                .map(|name| {
                    (
                        (*name).to_owned(),
                        EnvVarMeta {
                            secret: true,
                            ..EnvVarMeta::default()
                        },
                    )
                })
                .collect(),
            extends: None,
        }
    }

    #[test]
    fn sync_then_restore_round_trips_only_secrets() {
        let dir = TempDir::new("env-secrets-round-trip");
        let state = dir.path().join("state");
        let workspace = dir.path().join("ws");
        let owner = workspace.join("collections/auth");
        let owners = HashMap::from([("id-dev".to_owned(), owner.clone())]);
        let dev = env(
            "dev",
            &[
                ("base", "https://x"),
                ("apiKey", "s3cret-value"),
                ("token", "cred-value"),
                ("plain", "visible"),
            ],
            &["apiKey"],
        );
        sync(&state, &workspace, &[dev], &owners, &workspace).unwrap();

        // What a restart reads: the file's blank secret slots.
        let mut reread = vec![env(
            "dev",
            &[("base", "https://x"), ("apiKey", ""), ("token", "")],
            &["apiKey", "token"],
        )];
        let restored = restore(&state, &workspace, &mut reread, &owners, &workspace).unwrap();
        assert_eq!(restored, 2);
        assert_eq!(reread[0].variables["apiKey"], "s3cret-value");
        assert_eq!(reread[0].variables["token"], "cred-value");
        assert_eq!(reread[0].variables["base"], "https://x");

        // The store lives outside the workspace folder.
        assert!(secrets_path(&state).starts_with(&state));
        assert!(!secrets_path(&state).starts_with(&workspace));
    }

    #[test]
    fn a_literal_file_value_wins_and_other_scopes_are_untouched() {
        let dir = TempDir::new("env-secrets-scopes");
        let state = dir.path().join("state");
        let workspace = dir.path().join("ws");
        let owners = HashMap::new();
        let dev = env("dev", &[("apiKey", "stored")], &["apiKey"]);
        let prod = env("prod", &[("apiKey", "prod-stored")], &["apiKey"]);
        sync(&state, &workspace, &[dev, prod], &owners, &workspace).unwrap();

        // Syncing dev alone (value cleared) drops dev's entry and
        // leaves prod's alone.
        let dev = env("dev", &[("apiKey", "")], &["apiKey"]);
        sync(&state, &workspace, &[dev], &owners, &workspace).unwrap();
        let stored = load(&state).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].environment, "prod");

        // A literal value in the file is never overwritten.
        let mut reread = vec![env("prod", &[("apiKey", "from-file")], &["apiKey"])];
        restore(&state, &workspace, &mut reread, &owners, &workspace).unwrap();
        assert_eq!(reread[0].variables["apiKey"], "from-file");
    }

    #[test]
    fn rename_and_forget_move_and_drop_entries() {
        let dir = TempDir::new("env-secrets-rename");
        let state = dir.path().join("state");
        let workspace = dir.path().join("ws");
        let owners = HashMap::new();
        let dev = env("dev", &[("apiKey", "v1")], &["apiKey"]);
        sync(&state, &workspace, &[dev], &owners, &workspace).unwrap();

        rename_environment(&state, &workspace, &workspace, "dev", "staging").unwrap();
        let mut reread = vec![env("staging", &[("apiKey", "")], &["apiKey"])];
        restore(&state, &workspace, &mut reread, &owners, &workspace).unwrap();
        assert_eq!(reread[0].variables["apiKey"], "v1");

        forget_environment(&state, &workspace, &workspace, "staging").unwrap();
        assert!(load(&state).unwrap().is_empty());
    }

    #[test]
    fn a_corrupt_store_is_never_overwritten_by_sync() {
        let dir = TempDir::new("env-secrets-corrupt");
        let state = dir.path().join("state");
        std::fs::create_dir_all(state.join(LOCAL_DIR)).unwrap();
        std::fs::write(secrets_path(&state), "not json").unwrap();
        let workspace = dir.path().join("ws");
        let dev = env("dev", &[("apiKey", "v1")], &["apiKey"]);
        assert!(sync(&state, &workspace, &[dev], &HashMap::new(), &workspace).is_err());
        assert_eq!(
            std::fs::read_to_string(secrets_path(&state)).unwrap(),
            "not json"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_store_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("env-secrets-perms");
        let state = dir.path().join("state");
        let workspace = dir.path().join("ws");
        let dev = env("dev", &[("apiKey", "v1")], &["apiKey"]);
        sync(&state, &workspace, &[dev], &HashMap::new(), &workspace).unwrap();
        let mode = std::fs::metadata(secrets_path(&state))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let dir_mode = std::fs::metadata(state.join(LOCAL_DIR))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700);
    }
}
