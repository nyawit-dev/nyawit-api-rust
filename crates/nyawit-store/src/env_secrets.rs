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
//! At rest the values are encrypted with AES-256-GCM under a random
//! 256-bit key kept in a separate owner-only file
//! (`env-secrets.key`, beside the store, directory 0700 / files 0600
//! on Unix). A leaked or accidentally committed `env-secrets.json`
//! alone therefore reveals nothing, and a tampered file fails to
//! decrypt instead of being silently trusted or overwritten.
//!
//! Honest limit: this is not OS-keyring encryption (Bruno uses the
//! OS store when available). Anyone who can read both files as the
//! same OS user can decrypt; the encryption protects the secrets
//! file on its own — in a backup, a sync folder, or a stray commit
//! — not against a compromised account. The key source is isolated
//! in [`load_or_create_key`]/[`load_key`] so it can move to a
//! keyring later without changing the file format.
//!
//! Files written before encryption (version 1, plain JSON) still
//! load; the next save rewrites them encrypted. A version-2 file
//! whose key is missing or wrong is an error, and no save ever
//! overwrites a store it could not read.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine as _;
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::secrets::{is_credential_name, is_secret_value};
use serde::{Deserialize, Serialize};

const LOCAL_DIR: &str = ".nyawit";
const SECRETS_FILE: &str = "env-secrets.json";
const KEY_FILE: &str = "env-secrets.key";
const LOCK_FILE: &str = "env-secrets.lock";
/// Binds the ciphertext to this store, so an envelope copied from
/// somewhere else never decrypts here.
const AAD: &[u8] = b"nyawit env-secrets v2";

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

/// The plain payload, version 1 on disk and the plaintext inside
/// the version-2 envelope.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretsFile {
    #[serde(default = "version_one")]
    version: u32,
    #[serde(default)]
    secrets: Vec<EnvSecret>,
}

fn version_one() -> u32 {
    1
}

/// The encrypted store as written since version 2: the payload
/// above, AES-256-GCM under the local key, base64 for JSON.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretsEnvelope {
    version: u32,
    cipher: String,
    nonce: String,
    ciphertext: String,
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

fn key_path(state_root: &Path) -> PathBuf {
    state_root.join(LOCAL_DIR).join(KEY_FILE)
}

/// Every stored secret. A missing file is an empty store; a file
/// that cannot be parsed or decrypted (tampered, or its key gone)
/// is an error, so a sync never silently overwrites values it
/// could not read. Version-1 plain files still load; the next
/// save rewrites them encrypted.
pub fn load(state_root: &Path) -> Result<Vec<EnvSecret>, String> {
    let path = secrets_path(state_root);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let probe: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
    // The version decides how the rest is read, so it must be an
    // integer this build understands. A non-integer version (`"2"`,
    // `2.0`, `null`, …) used to fall through to the plain version-1
    // reader, which saw no `secrets` in an envelope-shaped file and
    // reported an empty store — and the next sync then overwrote
    // the real secrets with that emptiness.
    enum Version {
        Two,
        One,
        Other(u64),
        NonInteger,
        /// Files from before the version field existed are plain
        /// version-1 payloads. An envelope without a version is not
        /// one of those, however empty it looks.
        LegacyPlain,
        Missing,
        NotAnObject,
    }
    let version = match probe.as_object() {
        None => Version::NotAnObject,
        Some(object) => {
            let envelope_shaped = ["cipher", "nonce", "ciphertext"]
                .iter()
                .any(|key| object.contains_key(*key));
            match object.get("version") {
                Some(version) => match version.as_u64() {
                    Some(2) => Version::Two,
                    Some(1) if !envelope_shaped => Version::One,
                    Some(other) => Version::Other(other),
                    None => Version::NonInteger,
                },
                None if !envelope_shaped && object.contains_key("secrets") => {
                    Version::LegacyPlain
                }
                None => Version::Missing,
            }
        }
    };
    match version {
        Version::Two => {
            let envelope: SecretsEnvelope = serde_json::from_value(probe)
                .map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
            decrypt(state_root, &envelope)
        }
        Version::One | Version::LegacyPlain => {
            let file: SecretsFile = serde_json::from_value(probe)
                .map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
            Ok(file.secrets)
        }
        Version::Other(other) => Err(format!(
            "{} has unsupported secrets version {other}; refusing to touch it",
            path.display()
        )),
        Version::NonInteger => Err(format!(
            "{} has a non-integer secrets version; refusing to touch it",
            path.display()
        )),
        Version::Missing => Err(format!(
            "{} has no secrets version; refusing to touch it",
            path.display()
        )),
        Version::NotAnObject => Err(format!(
            "{} is not a secrets store object; refusing to touch it",
            path.display()
        )),
    }
}

fn decrypt(state_root: &Path, envelope: &SecretsEnvelope) -> Result<Vec<EnvSecret>, String> {
    if envelope.cipher != "aes-256-gcm" {
        return Err(format!(
            "unsupported secrets cipher '{}'; refusing to touch the store",
            envelope.cipher
        ));
    }
    let key = load_key(state_root)?;
    let decode = |what: &str, text: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .map_err(|e| format!("secrets {what} is not valid base64: {e}"))
    };
    let nonce_bytes = decode("nonce", &envelope.nonce)?;
    let nonce: [u8; 12] = nonce_bytes
        .try_into()
        .map_err(|_| "secrets nonce has the wrong length".to_owned())?;
    let ciphertext = decode("ciphertext", &envelope.ciphertext)?;
    let cipher = Aes256Gcm::new(&key);
    let plaintext = cipher
        .decrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &ciphertext,
                aad: AAD,
            },
        )
        .map_err(|_| {
            "cannot decrypt the environment secrets store (wrong key or tampered file); refusing to overwrite it"
                .to_owned()
        })?;
    let file: SecretsFile = serde_json::from_slice(&plaintext)
        .map_err(|e| format!("cannot parse decrypted secrets: {e}"))?;
    if file.version != 1 {
        return Err(format!(
            "decrypted secrets payload has unsupported version {}; refusing to touch the store",
            file.version
        ));
    }
    Ok(file.secrets)
}

/// The local key, read only: a version-2 store without its key is
/// an error, never a reason to mint a new key over it.
fn load_key(state_root: &Path) -> Result<Key<Aes256Gcm>, String> {
    let path = key_path(state_root);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "cannot read the environment secrets key {}: {e}; the encrypted store cannot be opened without it",
            path.display()
        )
    })?;
    parse_key(&text).ok_or_else(|| {
        format!(
            "the environment secrets key {} is damaged; refusing to overwrite the store",
            path.display()
        )
    })
}

fn parse_key(text: &str) -> Option<Key<Aes256Gcm>> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .ok()?;
    let bytes: [u8; 32] = bytes.try_into().ok()?;
    Some(*Key::<Aes256Gcm>::from_slice(&bytes))
}

/// The local key, created on first save. Creation is
/// create-new-only: two processes racing their first save keep the
/// winner's key and both encrypt under it.
fn load_or_create_key(state_root: &Path) -> Result<Key<Aes256Gcm>, String> {
    if key_path(state_root).exists() {
        return load_key(state_root);
    }
    let key = Aes256Gcm::generate_key(OsRng);
    let text = base64::engine::general_purpose::STANDARD.encode(key.as_slice());
    match write_private_new(&key_path(state_root), &format!("{text}\n")) {
        Ok(()) => Ok(key),
        // Lost the race (or the file appeared): use the key on disk.
        Err(_) if key_path(state_root).exists() => load_key(state_root),
        Err(e) => Err(e),
    }
}

/// Serializes one load-modify-save against other processes (the
/// GUI and a headless MCP session can sync at the same moment).
/// Best-effort: a filesystem without locking still saves, as
/// before, rather than dropping the secret.
struct StoreLock(#[allow(dead_code)] Option<std::fs::File>);

fn lock_store(state_root: &Path) -> StoreLock {
    let dir = state_root.join(LOCAL_DIR);
    if crate::data_dir::create_private_dir(&dir).is_err() {
        return StoreLock(None);
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let Ok(file) = options.open(dir.join(LOCK_FILE)) else {
        return StoreLock(None);
    };
    // Blocking: the holder only does one small file rewrite.
    let _ = file.lock();
    StoreLock(Some(file))
}

fn save(state_root: &Path, secrets: &[EnvSecret]) -> Result<(), String> {
    let path = secrets_path(state_root);
    let Some(dir) = path.parent() else {
        return Err(format!("cannot write {}", path.display()));
    };
    crate::data_dir::create_private_dir(dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // The directory may already exist (the file store made it with
    // default permissions): tighten it now that it holds secrets.
    let _ = crate::data_dir::restrict(dir, 0o700);
    let payload = SecretsFile {
        version: 1,
        secrets: secrets.to_vec(),
    };
    let plaintext = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let key = load_or_create_key(state_root)?;
    let cipher = Aes256Gcm::new(&key);
    // A fresh nonce per save: nonce reuse under one key would
    // break GCM, so it is never derived from the content.
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: &plaintext,
                aad: AAD,
            },
        )
        .map_err(|_| "cannot encrypt the environment secrets store".to_owned())?;
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let envelope = SecretsEnvelope {
        version: 2,
        cipher: "aes-256-gcm".to_owned(),
        nonce: encode(&nonce),
        ciphertext: encode(&ciphertext),
    };
    let text = serde_json::to_string_pretty(&envelope).map_err(|e| e.to_string())?;
    // Belt and braces for the default workspace, whose folder is the
    // app-data directory itself: a repository rooted above this
    // directory must never stage the secrets file or its key.
    let _ = std::fs::write(dir.join(".gitignore"), "*\n");
    write_private(&path, &text)
}

/// Atomic write with owner-only permissions from the moment the temp
/// file exists, so the values are never briefly world-readable.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    // Unique per call, not just per process: two threads saving at
    // once must not share (and truncate) one temp file.
    static NEXT_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = path.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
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

/// Creates `path` owner-only, failing if it already exists: the
/// key file must never be overwritten by a racing first save.
fn write_private_new(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(path)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    file.sync_all()
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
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
    let _lock = lock_store(state_root);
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
    let _lock = lock_store(state_root);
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
    let _lock = lock_store(state_root);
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
        let key_mode = std::fs::metadata(key_path(&state))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(key_mode & 0o777, 0o600, "the key file is owner-only too");
        let dir_mode = std::fs::metadata(state.join(LOCAL_DIR))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700);
    }

    #[test]
    fn the_store_is_encrypted_at_rest_and_a_plain_v1_file_migrates() {
        let dir = TempDir::new("env-secrets-encrypted");
        let state = dir.path().join("state");
        let workspace = dir.path().join("ws");
        // A pre-encryption version-1 file, as older builds wrote it.
        std::fs::create_dir_all(state.join(LOCAL_DIR)).unwrap();
        let plain = serde_json::json!({
            "version": 1,
            "secrets": [{
                "workspace": normalize(&workspace),
                "owner": normalize(&workspace),
                "environment": "dev",
                "variable": "apiKey",
                "value": "s3cret-value",
            }],
        });
        std::fs::write(secrets_path(&state), plain.to_string()).unwrap();
        assert_eq!(load(&state).unwrap()[0].value, "s3cret-value");

        // The next save rewrites it encrypted: no value, no
        // variable name, nothing but the envelope on disk.
        let dev = env("dev", &[("apiKey", "s3cret-value")], &["apiKey"]);
        sync(&state, &workspace, &[dev], &HashMap::new(), &workspace).unwrap();
        let on_disk = std::fs::read_to_string(secrets_path(&state)).unwrap();
        assert!(on_disk.contains("\"version\": 2"), "{on_disk}");
        assert!(on_disk.contains("aes-256-gcm"), "{on_disk}");
        assert!(!on_disk.contains("s3cret-value"), "value in plain text");
        assert!(!on_disk.contains("apiKey"), "variable name in plain text");
        assert_eq!(load(&state).unwrap()[0].value, "s3cret-value");

        // Two saves of the same values differ (fresh nonce), and
        // the key is stable across saves.
        let key_before = std::fs::read_to_string(key_path(&state)).unwrap();
        let dev = env("dev", &[("apiKey", "s3cret-value")], &["apiKey"]);
        sync(&state, &workspace, &[dev], &HashMap::new(), &workspace).unwrap();
        assert_ne!(
            std::fs::read_to_string(secrets_path(&state)).unwrap(),
            on_disk
        );
        assert_eq!(
            std::fs::read_to_string(key_path(&state)).unwrap(),
            key_before
        );
    }

    #[test]
    fn a_tampered_store_or_a_missing_key_is_never_overwritten() {
        let dir = TempDir::new("env-secrets-tamper");
        let state = dir.path().join("state");
        let workspace = dir.path().join("ws");
        let dev = env("dev", &[("apiKey", "s3cret-value")], &["apiKey"]);
        sync(&state, &workspace, &[dev], &HashMap::new(), &workspace).unwrap();

        // Flip one ciphertext character: GCM must refuse it, and a
        // sync must leave the file exactly as it found it.
        let mut envelope: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(secrets_path(&state)).unwrap()).unwrap();
        let ciphertext = envelope["ciphertext"].as_str().unwrap().to_owned();
        let flipped = format!(
            "{}{}",
            if ciphertext.starts_with('A') {
                "B"
            } else {
                "A"
            },
            &ciphertext[1..]
        );
        envelope["ciphertext"] = serde_json::Value::String(flipped);
        let tampered = envelope.to_string();
        std::fs::write(secrets_path(&state), &tampered).unwrap();
        assert!(load(&state).is_err(), "tampered ciphertext decrypted");
        let dev = env("dev", &[("apiKey", "other")], &["apiKey"]);
        assert!(sync(&state, &workspace, &[dev], &HashMap::new(), &workspace).is_err());
        assert_eq!(
            std::fs::read_to_string(secrets_path(&state)).unwrap(),
            tampered
        );

        // A missing key is the same refusal, not a fresh key
        // minted over the store.
        let dir = TempDir::new("env-secrets-missing-key");
        let state = dir.path().join("state");
        let dev = env("dev", &[("apiKey", "s3cret-value")], &["apiKey"]);
        sync(&state, &workspace, &[dev], &HashMap::new(), &workspace).unwrap();
        let on_disk = std::fs::read_to_string(secrets_path(&state)).unwrap();
        std::fs::remove_file(key_path(&state)).unwrap();
        assert!(load(&state).is_err());
        let dev = env("dev", &[("apiKey", "other")], &["apiKey"]);
        assert!(sync(&state, &workspace, &[dev], &HashMap::new(), &workspace).is_err());
        assert_eq!(
            std::fs::read_to_string(secrets_path(&state)).unwrap(),
            on_disk
        );
        assert!(!key_path(&state).exists(), "no key minted over the store");
    }

    #[test]
    fn a_non_integer_or_missing_version_is_never_read_as_empty_plaintext() {
        // Each of these used to fall through to the plain reader,
        // come back as an empty store, and let the next sync
        // overwrite the real secrets.
        for text in [
            r#"{"version":"2","cipher":"aes-256-gcm","nonce":"AA==","ciphertext":"AA=="}"#,
            r#"{"version":2.0,"cipher":"aes-256-gcm","nonce":"AA==","ciphertext":"AA=="}"#,
            r#"{"version":null,"secrets":[]}"#,
            r#"{"version":-1,"secrets":[]}"#,
            r#"{"cipher":"aes-256-gcm","nonce":"AA==","ciphertext":"AA=="}"#,
            r#"{"version":1,"cipher":"aes-256-gcm","nonce":"AA==","ciphertext":"AA=="}"#,
            r#"{"version":3,"secrets":[]}"#,
            r#"[]"#,
            r#"{}"#,
        ] {
            let dir = TempDir::new("env-secrets-version");
            let state = dir.path().join("state");
            std::fs::create_dir_all(state.join(LOCAL_DIR)).unwrap();
            std::fs::write(secrets_path(&state), text).unwrap();
            assert!(load(&state).is_err(), "{text} must not load");
            let workspace = dir.path().join("ws");
            let dev = env("dev", &[("apiKey", "v1")], &["apiKey"]);
            assert!(
                sync(&state, &workspace, &[dev], &HashMap::new(), &workspace).is_err(),
                "{text} must not be overwritten"
            );
            assert_eq!(
                std::fs::read_to_string(secrets_path(&state)).unwrap(),
                text,
                "{text} was modified"
            );
        }
        // A genuinely old plain file without a version still loads.
        let dir = TempDir::new("env-secrets-legacy-no-version");
        let state = dir.path().join("state");
        std::fs::create_dir_all(state.join(LOCAL_DIR)).unwrap();
        std::fs::write(
            secrets_path(&state),
            r#"{"secrets":[{"workspace":"w","owner":"w","environment":"dev","variable":"apiKey","value":"v"}]}"#,
        )
        .unwrap();
        assert_eq!(load(&state).unwrap()[0].value, "v");
    }

    #[test]
    fn concurrent_syncs_of_different_environments_keep_every_secret() {
        // The GUI and a headless MCP session can sync at the same
        // moment; the store lock serializes load-modify-save so no
        // environment's secret is lost to a racing rewrite.
        let dir = TempDir::new("env-secrets-race");
        let state = dir.path().join("state");
        let workspace = dir.path().join("ws");
        std::thread::scope(|scope| {
            for index in 0..8 {
                let state = &state;
                let workspace = &workspace;
                scope.spawn(move || {
                    let name = format!("env{index}");
                    let value = format!("value-{index}");
                    let environment = env(&name, &[("apiKey", &value)], &["apiKey"]);
                    sync(state, workspace, &[environment], &HashMap::new(), workspace).unwrap();
                });
            }
        });
        let stored = load(&state).unwrap();
        assert_eq!(
            stored.len(),
            8,
            "a racing sync dropped a secret: {stored:?}"
        );
    }
}
