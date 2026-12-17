//! The registry of collection folders the user has opened, kept in
//! `collection_folders.json` in the base data directory.
//!
//! This is the Bruno-model replacement for the workspace container: a
//! collection lives in its own folder anywhere on disk (see
//! [`crate::collection_folder`]), so the registry holds absolute folder
//! paths — never relative ones, and unlike the workspace registry it
//! imposes no boundary. It remembers which folders were opened, when,
//! and which one is active; nothing else. App-local state (session,
//! history, secrets) stays in the base data directory and is never
//! written into a collection folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::data_dir::restrict;

/// The registry file, in the base data directory.
pub const COLLECTION_FOLDERS_FILE: &str = "collection_folders.json";

/// One collection folder the user opened: where it lives, what it is
/// called (cached from its marker at registration/open time), and when
/// it was last opened, in milliseconds since the epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionFolderInfo {
    pub path: PathBuf,
    pub name: String,
    pub last_opened: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum CollectionRegistryError {
    #[error("A collection folder needs an absolute path.")]
    RelativePath,
    #[error(
        "{0} isn't a collection folder: it has no bruno.json or opencollection.yml at its root"
    )]
    NotCollectionFolder(PathBuf),
    #[error("That collection folder isn't registered.")]
    NotFound,
    #[error("The collection folder registry couldn't be read: {0}")]
    Corrupt(String),
    #[error("Couldn't {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        source: std::io::Error,
    },
}

impl CollectionRegistryError {
    fn io(action: &'static str, path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            action,
            path: path.display().to_string(),
            source,
        }
    }
}

/// Every collection folder opened from one base data directory, and
/// which one is active. Mutations persist before they return; a failed
/// save rolls the in-memory registry back, so the two never drift.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CollectionFolderRegistry {
    active: Option<PathBuf>,
    folders: Vec<CollectionFolderInfo>,
    /// Where the registry lives; not part of the file.
    #[serde(skip)]
    base_dir: PathBuf,
}

impl CollectionFolderRegistry {
    /// Loads the registry from `base_dir`, an empty one on first run.
    /// A file that can't be read or doesn't validate is an error and is
    /// left untouched, so nothing is silently forgotten.
    pub fn load_or_create(base_dir: &Path) -> Result<Self, CollectionRegistryError> {
        crate::data_dir::create_private_dir(base_dir)
            .map_err(|e| CollectionRegistryError::io("create", base_dir, e))?;
        Ok(Self::load_if_exists(base_dir)?.unwrap_or_else(|| Self {
            base_dir: base_dir.to_path_buf(),
            ..Self::default()
        }))
    }

    /// Loads the registry from `base_dir` if [`COLLECTION_FOLDERS_FILE`]
    /// already exists there, without creating directories or files.
    pub fn load_if_exists(base_dir: &Path) -> Result<Option<Self>, CollectionRegistryError> {
        let path = base_dir.join(COLLECTION_FOLDERS_FILE);
        if !path.is_file() {
            return Ok(None);
        }
        let text =
            fs::read_to_string(&path).map_err(|e| CollectionRegistryError::io("read", &path, e))?;
        let mut registry: Self = serde_json::from_str(&text)
            .map_err(|e| CollectionRegistryError::Corrupt(e.to_string()))?;
        registry.base_dir = base_dir.to_path_buf();
        registry.validate()?;
        Ok(Some(registry))
    }

    /// Points future [`Self::save`] calls at `base_dir`.
    pub fn rebind(&mut self, base_dir: &Path) {
        self.base_dir = base_dir.to_path_buf();
    }

    /// An empty registry bound to `base_dir`, for when the real one
    /// couldn't be loaded: the app opens no folders from it, but later
    /// registrations still persist to the right place.
    pub fn fallback(base_dir: &Path) -> Self {
        Self {
            base_dir: base_dir.to_path_buf(),
            ..Self::default()
        }
    }

    fn validate(&self) -> Result<(), CollectionRegistryError> {
        let corrupt = |why: &str| CollectionRegistryError::Corrupt(why.to_owned());
        for folder in &self.folders {
            if !folder.path.is_absolute() {
                return Err(corrupt("a collection folder path is relative"));
            }
        }
        if let Some(active) = &self.active
            && !self.folders.iter().any(|folder| &folder.path == active)
        {
            return Err(corrupt("the active collection folder is not listed"));
        }
        Ok(())
    }

    /// Writes [`COLLECTION_FOLDERS_FILE`], via a temporary file so a
    /// crash mid-write can't leave a half-written registry.
    pub fn save(&self) -> Result<(), CollectionRegistryError> {
        crate::data_dir::create_private_dir(&self.base_dir)
            .map_err(|e| CollectionRegistryError::io("create", &self.base_dir, e))?;
        let path = self.base_dir.join(COLLECTION_FOLDERS_FILE);
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| CollectionRegistryError::Corrupt(e.to_string()))?;
        let tmp = self.base_dir.join(format!(
            "{COLLECTION_FOLDERS_FILE}.tmp-{}",
            std::process::id()
        ));
        fs::write(&tmp, text).map_err(|e| CollectionRegistryError::io("write", &tmp, e))?;
        restrict(&tmp, 0o600).map_err(|e| CollectionRegistryError::io("protect", &tmp, e))?;
        fs::rename(&tmp, &path).map_err(|e| CollectionRegistryError::io("replace", &path, e))
    }

    /// Every registered folder, most recently opened first; ties break
    /// by name, so the order is stable.
    pub fn recent(&self) -> Vec<&CollectionFolderInfo> {
        let mut recent: Vec<&CollectionFolderInfo> = self.folders.iter().collect();
        recent.sort_by(|a, b| {
            b.last_opened
                .cmp(&a.last_opened)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        recent
    }

    /// The active folder, if one was opened.
    pub fn active(&self) -> Option<&CollectionFolderInfo> {
        self.active
            .as_ref()
            .and_then(|path| self.folders.iter().find(|folder| &folder.path == path))
    }

    /// Registers `path` if needed and makes it the active folder,
    /// recording it as most recently opened. The folder must already be
    /// a collection folder (see [`crate::collection_folder::create`]
    /// for making a new one); `name` is the display name cached from
    /// its marker — pass the marker's name, or the folder name.
    pub fn open(
        &mut self,
        path: &Path,
        name: &str,
    ) -> Result<CollectionFolderInfo, CollectionRegistryError> {
        if !path.is_absolute() {
            return Err(CollectionRegistryError::RelativePath);
        }
        if !crate::collection_folder::is_collection_folder(path) {
            return Err(CollectionRegistryError::NotCollectionFolder(
                path.to_path_buf(),
            ));
        }
        let before = (self.active.clone(), self.folders.clone());
        // Strictly after every other folder, so rapid opens within one
        // millisecond still order most-recent-first (as the workspace
        // registry's `touch` does).
        let newest_other = self
            .folders
            .iter()
            .filter(|folder| folder.path != path)
            .map(|folder| folder.last_opened)
            .max()
            .unwrap_or(0);
        let now = now_millis().max(newest_other.saturating_add(1));
        let info = match self.folders.iter_mut().find(|folder| folder.path == path) {
            Some(existing) => {
                existing.name.clone_from(&name.to_owned());
                existing.last_opened = now;
                existing.clone()
            }
            None => {
                let info = CollectionFolderInfo {
                    path: path.to_path_buf(),
                    name: name.to_owned(),
                    last_opened: now,
                };
                self.folders.push(info.clone());
                info
            }
        };
        self.active = Some(path.to_path_buf());
        if let Err(e) = self.save() {
            (self.active, self.folders) = before;
            return Err(e);
        }
        Ok(info)
    }

    /// Forgets `path`. If it was active, the most recently opened other
    /// folder becomes active (or none). The folder itself — its files
    /// and its git history — is never touched.
    pub fn remove(&mut self, path: &Path) -> Result<(), CollectionRegistryError> {
        if !self.folders.iter().any(|folder| folder.path == path) {
            return Err(CollectionRegistryError::NotFound);
        }
        let before = (self.active.clone(), self.folders.clone());
        self.folders.retain(|folder| folder.path != path);
        if self.active.as_deref() == Some(path) {
            self.active = self.recent().first().map(|folder| folder.path.clone());
        }
        if let Err(e) = self.save() {
            (self.active, self.folders) = before;
            return Err(e);
        }
        Ok(())
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_testkit::TempDir;

    fn registry_with_two_folders() -> (TempDir, CollectionFolderRegistry, PathBuf, PathBuf) {
        let dir = TempDir::new("collection-registry");
        let base = dir.path().join("data");
        let one = dir.path().join("one");
        let two = dir.path().join("two");
        crate::collection_folder::create(&one, "One").unwrap();
        crate::collection_folder::create(&two, "Two").unwrap();
        let mut registry = CollectionFolderRegistry::load_or_create(&base).unwrap();
        registry.open(&one, "One").unwrap();
        registry.open(&two, "Two").unwrap();
        (dir, registry, base, one)
    }

    #[test]
    fn opening_registers_absolute_folders_anywhere_and_marks_the_active_one() {
        let (_dir, mut registry, base, one) = registry_with_two_folders();
        assert_eq!(registry.folders.len(), 2);
        let active = registry.active().unwrap();
        assert_eq!(active.name, "Two");
        let recent = registry.recent();
        assert_eq!(recent[0].name, "Two");
        assert_eq!(recent[1].name, "One");

        // The registry survives a reload, outside any workspace boundary.
        let reloaded = CollectionFolderRegistry::load_or_create(&base).unwrap();
        assert_eq!(reloaded.folders.len(), 2);
        assert_eq!(reloaded.active().unwrap().name, "Two");

        // Re-opening updates recency instead of duplicating.
        registry.open(&one, "One").unwrap();
        assert_eq!(registry.folders.len(), 2);
        assert_eq!(registry.active().unwrap().name, "One");
        assert_eq!(registry.recent()[0].name, "One");
    }

    #[test]
    fn refuses_relative_paths_and_folders_without_a_marker() {
        let dir = TempDir::new("collection-registry-refuse");
        let base = dir.path().join("data");
        let mut registry = CollectionFolderRegistry::load_or_create(&base).unwrap();
        assert!(matches!(
            registry.open(Path::new("relative/path"), "Rel"),
            Err(CollectionRegistryError::RelativePath)
        ));
        let plain = dir.path().join("plain");
        fs::create_dir_all(&plain).unwrap();
        assert!(matches!(
            registry.open(&plain, "Plain"),
            Err(CollectionRegistryError::NotCollectionFolder(_))
        ));
        assert!(registry.folders.is_empty());
        assert!(registry.active().is_none());
    }

    #[test]
    fn removing_the_active_folder_activates_the_next_recent_one() {
        let (_dir, mut registry, _base, one) = registry_with_two_folders();
        // "Two" is active; removing it falls back to "One".
        let two = registry.active().unwrap().path.clone();
        registry.remove(&two).unwrap();
        assert_eq!(registry.active().unwrap().path, one);
        assert!(matches!(
            registry.remove(&two),
            Err(CollectionRegistryError::NotFound)
        ));
        // The folder on disk is untouched by forgetting it.
        assert!(crate::collection_folder::is_collection_folder(&two));
    }
}
