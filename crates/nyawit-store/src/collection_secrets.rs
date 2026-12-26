//! Collection/folder secret variable values, kept on this machine only.
//!
//! The Settings → Secrets tab declares secret variables; the collection
//! folder carries only their names (`secret: true`, no value), exactly
//! like environment secrets. Values live here, in app data outside the
//! workspace, keyed by owning collection folder (or collection id) +
//! scope (folder id, empty for the collection) + variable name.
//! At rest the values are encrypted with AES-256-GCM under a random
//! local key (`collection-secrets.key`, owner-only), the same scheme
//! and honest limit as `env_secrets`: a leaked store file alone
//! reveals nothing; anyone reading both files as the same OS user
//! can decrypt. Version-1 plain files still load; the next save
//! rewrites them encrypted, and a store that cannot be decrypted is
//! an error, never silently overwritten.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

const LOCAL_DIR: &str = ".nyawit";
const SECRETS_FILE: &str = "collection-secrets.json";
const KEY_FILE: &str = "collection-secrets.key";
const AAD: &[u8] = b"nyawit collection-secrets v2";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretsEnvelope {
    version: u32,
    cipher: String,
    nonce: String,
    ciphertext: String,
}

fn key_path(state_root: &Path) -> PathBuf {
    state_root.join(LOCAL_DIR).join(KEY_FILE)
}

fn parse_key(text: &str) -> Option<Key<Aes256Gcm>> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .ok()?;
    let bytes: [u8; 32] = bytes.try_into().ok()?;
    Some(*Key::<Aes256Gcm>::from_slice(&bytes))
}

fn load_key(state_root: &Path) -> Result<Key<Aes256Gcm>, String> {
    let path = key_path(state_root);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "cannot read the collection secrets key {}: {e}; the encrypted store cannot be opened without it",
            path.display()
        )
    })?;
    parse_key(&text).ok_or_else(|| {
        format!(
            "the collection secrets key {} is damaged; refusing to overwrite the store",
            path.display()
        )
    })
}

fn load_or_create_key(state_root: &Path) -> Result<Key<Aes256Gcm>, String> {
    use std::io::Write as _;

    if key_path(state_root).exists() {
        return load_key(state_root);
    }
    let key = Aes256Gcm::generate_key(OsRng);
    let text = base64::engine::general_purpose::STANDARD.encode(key.as_slice());
    let path = key_path(state_root);
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(&path).and_then(|mut file| {
        file.write_all(format!("{text}\n").as_bytes())?;
        file.sync_all()
    }) {
        Ok(()) => Ok(key),
        Err(_) if path.exists() => load_key(state_root),
        Err(e) => Err(format!("cannot write {}: {e}", path.display())),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionSecret {
    pub owner: String,
    pub scope: String,
    pub variable: String,
    pub value: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    #[serde(default = "version_one")]
    version: u32,
    #[serde(default)]
    secrets: Vec<CollectionSecret>,
}

fn version_one() -> u32 {
    1
}

fn secrets_path(state_root: &Path) -> PathBuf {
    state_root.join(LOCAL_DIR).join(SECRETS_FILE)
}

pub fn load(state_root: &Path) -> Result<Vec<CollectionSecret>, String> {
    let path = secrets_path(state_root);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let probe: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
    let version = probe.get("version").and_then(serde_json::Value::as_u64);
    match version {
        Some(2) => {
            let envelope: SecretsEnvelope = serde_json::from_value(probe)
                .map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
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
            let nonce: [u8; 12] = decode("nonce", &envelope.nonce)?
                .try_into()
                .map_err(|_| "secrets nonce has the wrong length".to_owned())?;
            let ciphertext = decode("ciphertext", &envelope.ciphertext)?;
            let plaintext = Aes256Gcm::new(&key)
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &ciphertext,
                        aad: AAD,
                    },
                )
                .map_err(|_| {
                    "cannot decrypt the collection secrets store (wrong key or tampered file); refusing to overwrite it"
                        .to_owned()
                })?;
            let file: SecretsFile = serde_json::from_slice(&plaintext)
                .map_err(|e| format!("cannot parse decrypted secrets: {e}"))?;
            Ok(file.secrets)
        }
        // Version 1 (or pre-version) plain files still load; the
        // next save rewrites them encrypted.
        Some(1) | None if probe.get("secrets").is_some() => {
            let file: SecretsFile = serde_json::from_value(probe)
                .map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
            Ok(file.secrets)
        }
        _ => Err(format!(
            "{} has an unsupported secrets version; refusing to touch it",
            path.display()
        )),
    }
}

fn save(state_root: &Path, secrets: &[CollectionSecret]) -> Result<(), String> {
    use std::io::Write;
    let path = secrets_path(state_root);
    let dir = path.parent().expect("secrets path has a parent");
    crate::data_dir::create_private_dir(dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let _ = crate::data_dir::restrict(dir, 0o700);
    let file = SecretsFile {
        version: 1,
        secrets: secrets.to_vec(),
    };
    let plaintext = serde_json::to_vec(&file).map_err(|e| e.to_string())?;
    let key = load_or_create_key(state_root)?;
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ciphertext = Aes256Gcm::new(&key)
        .encrypt(
            &nonce,
            Payload {
                msg: &plaintext,
                aad: AAD,
            },
        )
        .map_err(|_| "cannot encrypt the collection secrets store".to_owned())?;
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let envelope = SecretsEnvelope {
        version: 2,
        cipher: "aes-256-gcm".to_owned(),
        nonce: encode(&nonce),
        ciphertext: encode(&ciphertext),
    };
    let text = serde_json::to_string_pretty(&envelope).map_err(|e| e.to_string())?;
    let _ = std::fs::write(dir.join(".gitignore"), "*\n");
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut handle = options
        .open(&tmp)
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    handle
        .write_all(text.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    drop(handle);
    std::fs::rename(&tmp, &path).map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Replaces the stored values for one owner+scope with `secrets`
/// (empty values are dropped, so clearing a field forgets it).
pub fn sync(
    state_root: &Path,
    owner: &str,
    scope: &str,
    secrets: &BTreeMap<String, String>,
) -> Result<(), String> {
    let mut all = load(state_root)?;
    all.retain(|s| !(s.owner == owner && s.scope == scope));
    for (variable, value) in secrets {
        if !value.is_empty() {
            all.push(CollectionSecret {
                owner: owner.to_owned(),
                scope: scope.to_owned(),
                variable: variable.clone(),
                value: value.clone(),
            });
        }
    }
    save(state_root, &all)
}

/// Fills blank secret values for one owner+scope from the store.
/// Declared names with no stored value stay blank.
pub fn restore_into(
    state_root: &Path,
    owner: &str,
    scope: &str,
    secrets: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    for entry in load(state_root)? {
        if entry.owner == owner && entry.scope == scope {
            let slot = secrets.entry(entry.variable).or_default();
            if slot.is_empty() {
                *slot = entry.value;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_then_restore_round_trips_and_clears() {
        let dir = std::env::temp_dir().join(format!("nyawit-coll-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let secrets = BTreeMap::from([
            ("token".to_owned(), "s3cret".to_owned()),
            ("blank".to_owned(), String::new()),
        ]);
        sync(&dir, "/collections/api", "", &secrets).unwrap();
        let on_disk = std::fs::read_to_string(dir.join(".nyawit/collection-secrets.json")).unwrap();
        assert!(
            !on_disk.contains("s3cret"),
            "store must be encrypted: {on_disk}"
        );
        let mut restored = BTreeMap::from([("token".to_owned(), String::new())]);
        restore_into(&dir, "/collections/api", "", &mut restored).unwrap();
        assert_eq!(restored["token"], "s3cret");
        assert!(!restored.contains_key("blank"));
        sync(&dir, "/collections/api", "", &BTreeMap::new()).unwrap();
        let mut again = BTreeMap::from([("token".to_owned(), String::new())]);
        restore_into(&dir, "/collections/api", "", &mut again).unwrap();
        assert_eq!(again["token"], "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
