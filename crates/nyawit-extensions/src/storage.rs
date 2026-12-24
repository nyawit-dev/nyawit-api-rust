//! Isolated per-extension key-value storage (`v0.3` host API foundation).
//!
//! Each extension gets its own JSON file under `<root>/<extension-id>.json`,
//! with strict key/value size limits, maximum total key count, path traversal
//! checks, and atomic temp-file replacement.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::{ExtensionError, Result};
use crate::manifest::valid_extension_id;

/// Maximum length of a single storage key in bytes.
pub const MAX_STORAGE_KEY_BYTES: usize = 128;
/// Maximum size of a single stored value in bytes.
pub const MAX_STORAGE_VALUE_BYTES: usize = 64 * 1024;
/// Maximum number of keys an extension may hold.
pub const MAX_STORAGE_KEYS: usize = 512;

/// Isolated persistent key-value store scoped to a single extension id.
#[derive(Debug, Clone)]
pub struct ExtensionStorage {
    extension_id: String,
    path: PathBuf,
    entries: BTreeMap<String, String>,
}

impl ExtensionStorage {
    /// Open (or initialize empty) storage for `extension_id` inside `root`.
    pub fn open(root: &Path, extension_id: &str) -> Result<Self> {
        if !valid_extension_id(extension_id) {
            return Err(ExtensionError::InvalidId(extension_id.to_owned()));
        }
        let path = root.join(format!("{extension_id}.json"));
        let entries = if path.is_file() {
            let text = std::fs::read_to_string(&path).map_err(|e| ExtensionError::Io {
                path: path.clone(),
                source: e,
            })?;
            serde_json::from_str(&text).map_err(|e| ExtensionError::Json(e.to_string()))?
        } else {
            BTreeMap::new()
        };
        Ok(Self {
            extension_id: extension_id.to_owned(),
            path,
            entries,
        })
    }

    /// The extension id owning this store.
    pub fn extension_id(&self) -> &str {
        &self.extension_id
    }

    /// Get a stored value by key.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    /// Insert or update a key/value pair and persist atomically.
    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) -> Result<()> {
        let key = key.into();
        let value = value.into();
        if key.is_empty() || key.len() > MAX_STORAGE_KEY_BYTES {
            return Err(ExtensionError::Guest(format!(
                "storage key length {} outside 1..={MAX_STORAGE_KEY_BYTES}",
                key.len()
            )));
        }
        if value.len() > MAX_STORAGE_VALUE_BYTES {
            return Err(ExtensionError::Guest(format!(
                "storage value length {} exceeds {MAX_STORAGE_VALUE_BYTES}",
                value.len()
            )));
        }
        if !self.entries.contains_key(&key) && self.entries.len() >= MAX_STORAGE_KEYS {
            return Err(ExtensionError::Guest(format!(
                "storage key limit ({MAX_STORAGE_KEYS}) reached for {}",
                self.extension_id
            )));
        }
        self.entries.insert(key.clone(), value);
        self.save()?;
        crate::audit::record_audit(&self.extension_id, "storage.set", &key);
        Ok(())
    }

    /// Remove a key and persist atomically.
    pub fn delete(&mut self, key: &str) -> Result<bool> {
        let removed = self.entries.remove(key).is_some();
        if removed {
            self.save()?;
            crate::audit::record_audit(&self.extension_id, "storage.delete", key);
        }
        Ok(removed)
    }

    /// List all stored keys in sorted order.
    pub fn keys(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }

    /// Wipe all persisted data for `extension_id` (used on uninstall).
    pub fn wipe_extension(root: &Path, extension_id: &str) -> Result<()> {
        if !valid_extension_id(extension_id) {
            return Err(ExtensionError::InvalidId(extension_id.to_owned()));
        }
        let path = root.join(format!("{extension_id}.json"));
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| ExtensionError::Io { path, source: e })?;
            crate::audit::record_audit(extension_id, "storage.wipe", extension_id);
        }
        Ok(())
    }

    fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ExtensionError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        let json = serde_json::to_string_pretty(&self.entries)
            .map_err(|e| ExtensionError::Json(e.to_string()))?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, json.as_bytes()).map_err(|e| ExtensionError::Io {
            path: tmp.clone(),
            source: e,
        })?;
        std::fs::rename(&tmp, &self.path).map_err(|e| ExtensionError::Io {
            path: self.path.clone(),
            source: e,
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_round_trips_isolates_and_wipes() {
        let root = std::env::temp_dir().join(format!("nyawit-ext-storage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut a = ExtensionStorage::open(&root, "dev.test.alpha").expect("open a");
        let b = ExtensionStorage::open(&root, "dev.test.beta").expect("open b");
        a.set("token_label", "prod").expect("set");
        assert_eq!(a.get("token_label"), Some("prod"));
        assert_eq!(b.get("token_label"), None);

        let reopened = ExtensionStorage::open(&root, "dev.test.alpha").expect("reopen a");
        assert_eq!(reopened.get("token_label"), Some("prod"));
        assert!(ExtensionStorage::open(&root, "../evil").is_err());

        ExtensionStorage::wipe_extension(&root, "dev.test.alpha").expect("wipe");
        let after = ExtensionStorage::open(&root, "dev.test.alpha").expect("reopen after wipe");
        assert!(after.keys().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
