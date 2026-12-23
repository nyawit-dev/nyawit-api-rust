//! Collection/folder secret variable values, kept on this machine only.
//!
//! The Settings → Secrets tab declares secret variables; the collection
//! folder carries only their names (`secret: true`, no value), exactly
//! like environment secrets. Values live here, in app data outside the
//! workspace, keyed by owning collection folder (or collection id) +
//! scope (folder id, empty for the collection) + variable name.
//! Plain JSON with owner-only permissions, not encryption — the same
//! honest limit as `env_secrets`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const LOCAL_DIR: &str = ".nyawit";
const SECRETS_FILE: &str = "collection-secrets.json";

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
    let file: SecretsFile =
        serde_json::from_str(&text).map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
    Ok(file.secrets)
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
    let text = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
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
    std::fs::rename(&tmp, &path)
        .map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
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
