//! Multiple workspaces over one base data directory.
//!
//! The registry (`workspaces.yml` in the base directory) lists every
//! workspace and which one is active. Each workspace is a Bruno folder
//! (`workspace.yml` + collection folders); its local state (session,
//! history) never mixes with another workspace's. The default workspace
//! is the base directory
//! itself: data saved before workspaces existed becomes the `Default`
//! workspace in place, with nothing moved or copied.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::data_dir::{create_private_dir, lock_dir, restrict};
const DB_FILE: &str = "nyawit.db";

/// The registry file, in the base data directory.
pub const REGISTRY_FILE: &str = "workspaces.yml";
/// The registry's former JSON spelling; still read when no `.yml` exists
/// (JSON is flow-style YAML), and replaced by the `.yml` on the next save.
const LEGACY_REGISTRY_FILE: &str = "workspaces.json";
/// The name of the workspace an existing data directory migrates into.
pub const DEFAULT_WORKSPACE_NAME: &str = "Default";
/// Subdirectory of the base directory holding every non-default workspace.
const WORKSPACES_DIR: &str = "workspaces";
/// The lock file inside a workspace directory (see `data_dir`).
const LOCK_FILE: &str = "nyawit.lock";

/// One workspace: a name and the directory (relative to the base data
/// directory) holding its files. The default workspace's directory is
/// `.` â€” the base directory itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
    /// When the workspace was last opened, in milliseconds since the epoch;
    /// `0` for one created but never opened. Orders the recent list.
    pub last_opened: u64,
    /// Pinned to the top of the workspace list (Bruno's pin-to-favorites).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}

impl WorkspaceInfo {
    /// Whether this workspace lives in the base directory itself.
    pub fn is_default(&self) -> bool {
        self.dir
            .components()
            .all(|c| matches!(c, Component::CurDir))
    }
}

/// Why a workspace operation was refused. Its text is for a status line.
#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("A workspace needs a name.")]
    EmptyName,
    #[error("A workspace named '{0}' already exists.")]
    DuplicateName(String),
    #[error("That workspace no longer exists.")]
    NotFound,
    #[error("The active workspace can't be deleted; switch to another one first.")]
    ActiveWorkspace,
    #[error("The last workspace can't be deleted.")]
    LastWorkspace,
    #[error("The default workspace can't be closed.")]
    DefaultWorkspace,
    #[error("'{0}' lives outside the app's data folder; close it instead of deleting it.")]
    ExternalWorkspace(String),
    #[error("That workspace is open in another Nyawit API window.")]
    InUse,
    #[error("The workspace registry couldn't be read: {0}")]
    Corrupt(String),
    #[error("Couldn't {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
}

impl WorkspaceError {
    fn io(action: &'static str, path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            action,
            path: path.display().to_string(),
            source,
        }
    }
}

/// Every workspace under one base data directory, and which is active.
/// Mutations are persisted to [`REGISTRY_FILE`] before they return; a
/// failed save rolls the in-memory registry back, so the two never drift.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRegistry {
    active_id: String,
    workspaces: Vec<WorkspaceInfo>,
    /// Where the registry lives; not part of the file.
    #[serde(skip)]
    base_dir: PathBuf,
}

impl WorkspaceRegistry {
    /// Loads the registry from `base_dir`, creating it on first run: the
    /// data already there (if any) becomes the active `Default` workspace
    /// in place. A registry file that can't be read or doesn't validate is
    /// an error and is left untouched, so nothing is silently orphaned.
    pub fn load_or_create(base_dir: &Path) -> Result<Self, WorkspaceError> {
        create_private_dir(base_dir).map_err(|e| WorkspaceError::io("create", base_dir, e))?;
        let path = base_dir.join(REGISTRY_FILE);
        let legacy_path = base_dir.join(LEGACY_REGISTRY_FILE);
        if !path.exists() && !legacy_path.exists() {
            let default = WorkspaceInfo {
                id: "default".to_owned(),
                name: DEFAULT_WORKSPACE_NAME.to_owned(),
                dir: PathBuf::from("."),
                last_opened: now_millis(),
                pinned: false,
            };
            let registry = Self {
                active_id: default.id.clone(),
                workspaces: vec![default],
                base_dir: base_dir.to_path_buf(),
            };
            registry.save()?;
            return Ok(registry);
        }
        let path = if path.exists() { &path } else { &legacy_path };
        let text = fs::read_to_string(path).map_err(|e| WorkspaceError::io("read", path, e))?;
        let mut registry: Self = crate::yaml_from_str(&text).map_err(WorkspaceError::Corrupt)?;
        registry.base_dir = base_dir.to_path_buf();
        registry.validate()?;
        Ok(registry)
    }

    /// An in-memory registry holding only the default workspace, for when
    /// the real one couldn't be loaded: the app can still open the data
    /// that was always there. Saving it would replace the unread registry,
    /// so callers must not mutate it until the file is fixed.
    pub fn fallback(base_dir: &Path) -> Self {
        Self {
            active_id: "default".to_owned(),
            workspaces: vec![WorkspaceInfo {
                id: "default".to_owned(),
                name: DEFAULT_WORKSPACE_NAME.to_owned(),
                dir: PathBuf::from("."),
                last_opened: 0,
                pinned: false,
            }],
            base_dir: base_dir.to_path_buf(),
        }
    }

    fn validate(&self) -> Result<(), WorkspaceError> {
        let corrupt = |why: &str| WorkspaceError::Corrupt(why.to_owned());
        if self.workspaces.is_empty() {
            return Err(corrupt("it lists no workspaces"));
        }
        let mut ids = std::collections::HashSet::new();
        for workspace in &self.workspaces {
            if workspace.id.is_empty() || !ids.insert(&workspace.id) {
                return Err(corrupt("workspace ids are empty or repeated"));
            }
            if workspace.name.trim().is_empty() {
                return Err(corrupt("a workspace has no name"));
            }
            // A hand-edited registry must not point a workspace outside
            // the base directory by relative escape: deleting it would
            // delete whatever is there. An absolute path is a workspace
            // the user opened by folder (Bruno custom workspace) — it
            // may be listed and switched to, but never deleted (see
            // `delete`), only closed.
            let escapes = !workspace.dir.is_absolute()
                && workspace.dir.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                });
            if escapes {
                return Err(corrupt("a workspace directory escapes the data directory"));
            }
        }
        if self.get(&self.active_id).is_none() {
            return Err(corrupt("the active workspace is not listed"));
        }
        Ok(())
    }

    /// Writes the registry to [`REGISTRY_FILE`], via a temporary file so a
    /// crash mid-write can't leave a half-written registry.
    pub fn save(&self) -> Result<(), WorkspaceError> {
        let path = self.base_dir.join(REGISTRY_FILE);
        let text =
            serde_yaml_bw::to_string(self).map_err(|e| WorkspaceError::Corrupt(e.to_string()))?;
        let tmp = self
            .base_dir
            .join(format!("{REGISTRY_FILE}.tmp-{}", std::process::id()));
        fs::write(&tmp, text).map_err(|e| WorkspaceError::io("write", &tmp, e))?;
        restrict(&tmp, 0o600).map_err(|e| WorkspaceError::io("protect", &tmp, e))?;
        fs::rename(&tmp, &path).map_err(|e| WorkspaceError::io("replace", &path, e))
    }

    /// The base data directory the registry lives in.
    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    /// Every workspace, in creation order.
    pub fn workspaces(&self) -> &[WorkspaceInfo] {
        &self.workspaces
    }

    /// Every workspace, pinned first (Bruno's favorites), then most
    /// recently opened first. One never opened sorts last; ties break
    /// by name, so the order is stable.
    pub fn recent(&self) -> Vec<&WorkspaceInfo> {
        let mut recent: Vec<&WorkspaceInfo> = self.workspaces.iter().collect();
        recent.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.last_opened.cmp(&a.last_opened))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        recent
    }

    pub fn get(&self, id: &str) -> Option<&WorkspaceInfo> {
        self.workspaces.iter().find(|w| w.id == id)
    }

    pub fn active_id(&self) -> &str {
        &self.active_id
    }

    pub fn active(&self) -> &WorkspaceInfo {
        // `validate` and every mutation keep the active id listed.
        self.get(&self.active_id).unwrap_or(&self.workspaces[0])
    }

    /// The directory holding `workspace`'s files.
    pub fn dir_of(&self, workspace: &WorkspaceInfo) -> PathBuf {
        if workspace.is_default() {
            self.base_dir.clone()
        } else {
            self.base_dir.join(&workspace.dir)
        }
    }

    /// The active workspace's directory.
    pub fn active_dir(&self) -> PathBuf {
        self.dir_of(self.active())
    }

    /// Creates a workspace with its own empty directory. It is not opened;
    /// [`Self::open`] switches to it.
    pub fn create(&mut self, name: &str) -> Result<WorkspaceInfo, WorkspaceError> {
        let name = self.checked_name(name, None)?;
        let id = self.fresh_id();
        let info = WorkspaceInfo {
            dir: PathBuf::from(WORKSPACES_DIR).join(&id),
            id,
            name,
            last_opened: 0,
            pinned: false,
        };
        let dir = self.dir_of(&info);
        create_private_dir(&dir).map_err(|e| WorkspaceError::io("create", &dir, e))?;
        self.workspaces.push(info.clone());
        if let Err(e) = self.save() {
            self.workspaces.retain(|w| w.id != info.id);
            let _ = fs::remove_dir_all(&dir);
            return Err(e);
        }
        Ok(info)
    }

    /// Makes `id` the active workspace and records it as most recently
    /// opened. The caller loads its folders; this only persists the choice.
    pub fn open(&mut self, id: &str) -> Result<WorkspaceInfo, WorkspaceError> {
        if self.get(id).is_none() {
            return Err(WorkspaceError::NotFound);
        }
        let before = (self.active_id.clone(), self.workspaces.clone());
        id.clone_into(&mut self.active_id);
        self.touch(id);
        if let Err(e) = self.save() {
            (self.active_id, self.workspaces) = before;
            return Err(e);
        }
        Ok(self.active().clone())
    }

    /// Switching is opening: see [`Self::open`].
    pub fn switch_to(&mut self, id: &str) -> Result<WorkspaceInfo, WorkspaceError> {
        self.open(id)
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<WorkspaceInfo, WorkspaceError> {
        if self.get(id).is_none() {
            return Err(WorkspaceError::NotFound);
        }
        let name = self.checked_name(name, Some(id))?;
        let before = self.workspaces.clone();
        let workspace = self
            .workspaces
            .iter_mut()
            .find(|w| w.id == id)
            .expect("checked above");
        workspace.name = name;
        let renamed = workspace.clone();
        if let Err(e) = self.save() {
            self.workspaces = before;
            return Err(e);
        }
        Ok(renamed)
    }

    /// Adopts `name` from the workspace's own `workspace.yml`: the
    /// file is the truth, so a manifest renamed outside the app (or
    /// a registry still saying `Default`) shows its real name.
    /// Unlike [`Self::rename`] a duplicate is allowed — two folders
    /// may honestly carry the same name, and hiding one would lie.
    /// Returns whether the registry changed.
    pub fn sync_name(&mut self, id: &str, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let Some(current) = self.workspaces.iter().find(|w| w.id == id) else {
            return false;
        };
        if current.name == name {
            return false;
        }
        let before = self.workspaces.clone();
        if let Some(workspace) = self.workspaces.iter_mut().find(|w| w.id == id) {
            name.clone_into(&mut workspace.name);
        }
        if self.save().is_err() {
            self.workspaces = before;
            return false;
        }
        true
    }

    /// Deletes a workspace and its folder. The active and the last
    /// workspace are refused, as is one another window holds open. Deleting
    /// the default workspace removes only its local state files from the base
    /// directory; the registry, git repositories and log stay.
    pub fn delete(&mut self, id: &str) -> Result<WorkspaceInfo, WorkspaceError> {
        let Some(info) = self.get(id).cloned() else {
            return Err(WorkspaceError::NotFound);
        };
        if self.workspaces.len() == 1 {
            return Err(WorkspaceError::LastWorkspace);
        }
        if id == self.active_id {
            return Err(WorkspaceError::ActiveWorkspace);
        }
        if info.dir.is_absolute() {
            return Err(WorkspaceError::ExternalWorkspace(info.name.clone()));
        }
        let dir = self.dir_of(&info);
        // Another window holding this workspace would keep writing to a
        // database being deleted under it.
        let _lock = match lock_dir(&dir) {
            Ok(Some(lock)) => lock,
            Ok(None) => return Err(WorkspaceError::InUse),
            Err(e) => return Err(WorkspaceError::io("lock", &dir, e)),
        };
        let before = self.workspaces.clone();
        self.workspaces.retain(|w| w.id != id);
        if let Err(e) = self.save() {
            self.workspaces = before;
            return Err(e);
        }
        // The registry no longer lists it, so a failure here only orphans
        // the directory; it is reported, not hidden.
        if info.is_default() {
            for file in [
                DB_FILE,
                &format!("{DB_FILE}-wal"),
                &format!("{DB_FILE}-shm"),
                LOCK_FILE,
            ] {
                let path = dir.join(file);
                if path.exists() {
                    fs::remove_file(&path).map_err(|e| WorkspaceError::io("delete", &path, e))?;
                }
            }
        } else if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| WorkspaceError::io("delete", &dir, e))?;
        }
        Ok(info)
    }

    /// Registers an existing workspace folder at an absolute path (a
    /// Bruno workspace the user opened by folder, or created at a
    /// chosen location) and returns its entry. Registering the same
    /// folder again returns the existing entry. Such a workspace can be
    /// switched to and closed, never deleted (see [`Self::delete`]).
    pub fn register_external(
        &mut self,
        name: &str,
        dir: &Path,
    ) -> Result<WorkspaceInfo, WorkspaceError> {
        if let Some(existing) = self.workspaces.iter().find(|w| w.dir == dir) {
            return Ok(existing.clone());
        }
        let name = self.checked_name(name, None)?;
        let info = WorkspaceInfo {
            id: self.fresh_id(),
            name,
            dir: dir.to_path_buf(),
            last_opened: 0,
            pinned: false,
        };
        self.workspaces.push(info.clone());
        if let Err(e) = self.save() {
            self.workspaces.retain(|w| w.id != info.id);
            return Err(e);
        }
        Ok(info)
    }

    /// Pins or unpins a workspace (Bruno's pin-to-favorites).
    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> Result<(), WorkspaceError> {
        let before = self.workspaces.clone();
        let Some(workspace) = self.workspaces.iter_mut().find(|w| w.id == id) else {
            return Err(WorkspaceError::NotFound);
        };
        workspace.pinned = pinned;
        if let Err(e) = self.save() {
            self.workspaces = before;
            return Err(e);
        }
        Ok(())
    }

    /// Closes a workspace: removes it from the registry and nothing
    /// else — the folder and its files stay exactly where they are
    /// (Bruno's Close). The active, last and default workspaces refuse.
    pub fn unregister(&mut self, id: &str) -> Result<WorkspaceInfo, WorkspaceError> {
        let Some(info) = self.get(id).cloned() else {
            return Err(WorkspaceError::NotFound);
        };
        if info.is_default() {
            return Err(WorkspaceError::DefaultWorkspace);
        }
        if self.workspaces.len() == 1 {
            return Err(WorkspaceError::LastWorkspace);
        }
        if id == self.active_id {
            return Err(WorkspaceError::ActiveWorkspace);
        }
        let before = self.workspaces.clone();
        self.workspaces.retain(|w| w.id != id);
        if let Err(e) = self.save() {
            self.workspaces = before;
            return Err(e);
        }
        Ok(info)
    }

    /// `name` trimmed, refused when empty or already taken (ignoring case)
    /// by a workspace other than `except`.
    fn checked_name(&self, name: &str, except: Option<&str>) -> Result<String, WorkspaceError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(WorkspaceError::EmptyName);
        }
        let taken = self
            .workspaces
            .iter()
            .any(|w| Some(w.id.as_str()) != except && w.name.eq_ignore_ascii_case(name));
        if taken {
            return Err(WorkspaceError::DuplicateName(name.to_owned()));
        }
        Ok(name.to_owned())
    }

    /// Records `id` as opened now, strictly after every other workspace, so
    /// rapid switches within one millisecond still order correctly.
    fn touch(&mut self, id: &str) {
        let newest_other = self
            .workspaces
            .iter()
            .filter(|w| w.id != id)
            .map(|w| w.last_opened)
            .max()
            .unwrap_or(0);
        let opened = now_millis().max(newest_other.saturating_add(1));
        if let Some(workspace) = self.workspaces.iter_mut().find(|w| w.id == id) {
            workspace.last_opened = opened;
        }
    }

    /// An id no workspace (or leftover directory) uses. Time, process and a
    /// counter are enough: ids only have to be unique within one registry.
    fn fresh_id(&self) -> String {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        loop {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let id = format!("ws-{:x}-{:x}-{:x}", now_millis(), std::process::id(), n);
            let dir = self.base_dir.join(WORKSPACES_DIR).join(&id);
            if self.get(&id).is_none() && !dir.exists() {
                return id;
            }
        }
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_testkit::TempDir;

    use crate::{load_session, open_app_data, save_session};

    #[test]
    fn existing_data_becomes_the_default_workspace_in_place() {
        let dir = TempDir::new("workspaces-migration");
        let data = open_app_data(dir.path()).unwrap();
        save_session(&data.store, &"kept").unwrap();
        drop(data);

        let registry = WorkspaceRegistry::load_or_create(dir.path()).unwrap();

        assert_eq!(registry.active().name, DEFAULT_WORKSPACE_NAME);
        assert!(registry.active().is_default());
        assert_eq!(registry.active_dir(), dir.path());
        assert!(dir.path().join(REGISTRY_FILE).exists());
        let data = open_app_data(&registry.active_dir()).unwrap();
        let session: Option<String> = load_session(&data.store).unwrap();
        assert_eq!(session.as_deref(), Some("kept"), "nothing moved or lost");
    }

    #[test]
    fn the_manifest_name_replaces_the_registry_name() {
        let dir = TempDir::new("workspaces-sync-name");
        let mut registry = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        assert_eq!(registry.active().name, DEFAULT_WORKSPACE_NAME);
        let id = registry.active_id().to_owned();
        assert!(registry.sync_name(&id, "Batamfast APIs"));
        assert_eq!(registry.active().name, "Batamfast APIs");
        assert!(
            !registry.sync_name(&id, "Batamfast APIs"),
            "no change, no save"
        );
        assert!(!registry.sync_name(&id, "  "), "empty never wins");
        let reloaded = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        assert_eq!(reloaded.active().name, "Batamfast APIs");
    }

    #[test]
    fn a_registry_the_strict_yaml_parser_rejects_still_loads() {
        // Anchors/aliases: serde_yaml_bw refuses, older builds accepted.
        // Falling back to the empty Default workspace here is what made
        // collections, environments and the saved theme "disappear".
        let dir = TempDir::new("workspaces-duplicate-keys");
        std::fs::write(
            dir.path().join(REGISTRY_FILE),
            "active_id: &a work\nworkspaces:\n- id: *a\n  name: Work\n  dir: workspaces/work\n  last_opened: 1\n",
        )
        .unwrap();
        let registry = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        assert_eq!(registry.active().name, "Work");
    }

    #[test]
    fn crud_and_recent_order_persist_across_a_reload() {
        let dir = TempDir::new("workspaces-crud");
        let mut registry = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        let work = registry.create("  Work  ").unwrap();
        assert_eq!(work.name, "Work", "names are trimmed");
        assert_eq!(work.last_opened, 0, "created is not opened");
        let personal = registry.create("Personal").unwrap();

        registry.open(&work.id).unwrap();
        registry.open(&personal.id).unwrap();
        registry.rename(&work.id, "Client work").unwrap();
        let recent: Vec<&str> = registry.recent().iter().map(|w| w.name.as_str()).collect();
        assert_eq!(recent, ["Personal", "Client work", "Default"]);

        let reloaded = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        assert_eq!(reloaded.active().name, "Personal");
        assert_eq!(reloaded.workspaces().len(), 3);
        let recent: Vec<&str> = reloaded.recent().iter().map(|w| w.name.as_str()).collect();
        assert_eq!(
            recent,
            ["Personal", "Client work", "Default"],
            "recent order survives"
        );
    }

    #[test]
    fn invalid_names_and_unknown_ids_are_refused() {
        let dir = TempDir::new("workspaces-invalid");
        let mut registry = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        assert!(matches!(
            registry.create("   "),
            Err(WorkspaceError::EmptyName)
        ));
        assert!(matches!(
            registry.create("default"),
            Err(WorkspaceError::DuplicateName(_))
        ));
        let work = registry.create("Work").unwrap();
        assert!(matches!(
            registry.rename(&work.id, "DEFAULT"),
            Err(WorkspaceError::DuplicateName(_))
        ));
        assert_eq!(
            registry.rename(&work.id, "work").unwrap().name,
            "work",
            "its own name, recased"
        );
        assert!(matches!(
            registry.open("nope"),
            Err(WorkspaceError::NotFound)
        ));
        assert!(matches!(
            registry.rename("nope", "X"),
            Err(WorkspaceError::NotFound)
        ));
        assert!(matches!(
            registry.delete("nope"),
            Err(WorkspaceError::NotFound)
        ));
    }

    #[test]
    fn each_workspace_has_its_own_local_state() {
        let dir = TempDir::new("workspaces-isolation");
        let mut registry = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        let work = registry.create("Work").unwrap();

        let default_data = open_app_data(&registry.active_dir()).unwrap();
        save_session(&default_data.store, &"home session").unwrap();
        drop(default_data);

        let work_dir = registry.dir_of(&work);
        assert!(work_dir.starts_with(dir.path().join("workspaces")));
        let work_data = open_app_data(&work_dir).unwrap();
        let session: Option<String> = load_session(&work_data.store).unwrap();
        assert!(session.is_none(), "no leak from Default");
        save_session(&work_data.store, &"work session").unwrap();
        drop(work_data);

        let default_data = open_app_data(dir.path()).unwrap();
        let session: Option<String> = load_session(&default_data.store).unwrap();
        assert_eq!(session.as_deref(), Some("home session"));
        drop(default_data);
        let work_data = open_app_data(&work_dir).unwrap();
        let session: Option<String> = load_session(&work_data.store).unwrap();
        assert_eq!(session.as_deref(), Some("work session"));
    }

    #[test]
    fn delete_refuses_the_active_and_last_and_removes_the_rest() {
        let dir = TempDir::new("workspaces-delete");
        let mut registry = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        let default_id = registry.active_id().to_owned();
        assert!(matches!(
            registry.delete(&default_id),
            Err(WorkspaceError::LastWorkspace)
        ));

        let work = registry.create("Work").unwrap();
        let work_dir = registry.dir_of(&work);
        let data = open_app_data(&work_dir).unwrap();
        save_session(&data.store, &"job").unwrap();
        drop(data);
        registry.open(&work.id).unwrap();
        assert!(matches!(
            registry.delete(&work.id),
            Err(WorkspaceError::ActiveWorkspace)
        ));

        registry.delete(&default_id).unwrap();
        assert_eq!(registry.workspaces().len(), 1);
        assert!(
            dir.path().join(REGISTRY_FILE).exists(),
            "the registry stays in the base directory"
        );
        let reloaded = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        assert_eq!(reloaded.active().name, "Work");

        let other = registry.create("Other").unwrap();
        let other_dir = registry.dir_of(&other);
        registry.delete(&other.id).unwrap();
        assert!(!other_dir.exists(), "its directory goes with it");
    }

    #[test]
    fn deleting_the_default_workspace_keeps_the_rest_of_the_base_directory() {
        let dir = TempDir::new("workspaces-delete-default");
        let mut registry = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        let data = open_app_data(dir.path()).unwrap();
        save_session(&data.store, &"home").unwrap();
        drop(data);
        fs::write(dir.path().join("nyawit.log"), "log").unwrap();
        let work = registry.create("Work").unwrap();
        registry.open(&work.id).unwrap();

        registry.delete("default").unwrap();

        assert!(!dir.path().join(DB_FILE).exists(), "its database is gone");
        assert!(
            dir.path().join("nyawit.log").exists(),
            "the log is not the workspace's"
        );
        assert!(dir.path().join(REGISTRY_FILE).exists());
    }

    #[test]
    fn a_workspace_open_elsewhere_cant_be_deleted() {
        let dir = TempDir::new("workspaces-delete-in-use");
        let mut registry = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        let work = registry.create("Work").unwrap();
        let held = open_app_data(&registry.dir_of(&work)).unwrap();

        assert!(matches!(
            registry.delete(&work.id),
            Err(WorkspaceError::InUse)
        ));
        assert!(registry.get(&work.id).is_some(), "still listed");
        drop(held);
        registry.delete(&work.id).unwrap();
    }

    #[test]
    fn a_corrupt_registry_is_an_error_and_left_untouched() {
        let dir = TempDir::new("workspaces-corrupt");
        fs::create_dir_all(dir.path()).unwrap();
        fs::write(dir.path().join(REGISTRY_FILE), "{not json").unwrap();
        assert!(matches!(
            WorkspaceRegistry::load_or_create(dir.path()),
            Err(WorkspaceError::Corrupt(_))
        ));
        assert_eq!(
            fs::read_to_string(dir.path().join(REGISTRY_FILE)).unwrap(),
            "{not json"
        );

        let escaping = serde_json::json!({
            "active_id": "x",
            "workspaces": [{"id": "x", "name": "X", "dir": "../outside", "last_opened": 1}]
        });
        fs::write(dir.path().join(REGISTRY_FILE), escaping.to_string()).unwrap();
        assert!(matches!(
            WorkspaceRegistry::load_or_create(dir.path()),
            Err(WorkspaceError::Corrupt(_))
        ));
    }

    #[test]
    fn external_workspaces_register_pin_and_close_without_touching_files() {
        let dir = TempDir::new("workspaces-external");
        let mut registry = WorkspaceRegistry::load_or_create(dir.path()).unwrap();
        let external = dir.path().join("elsewhere/ws");
        fs::create_dir_all(&external).unwrap();
        fs::write(external.join("workspace.yml"), "opencollection: 1.0.0\n").unwrap();

        let info = registry.register_external("Elsewhere", &external).unwrap();
        let again = registry.register_external("Elsewhere", &external).unwrap();
        assert_eq!(
            again.id, info.id,
            "re-registering returns the existing entry"
        );
        assert_eq!(registry.dir_of(&info), external);

        // Pinning puts it first in the recent list regardless of recency.
        let other = registry.create("Other").unwrap();
        registry.open(&other.id).unwrap();
        registry.set_pinned(&info.id, true).unwrap();
        assert_eq!(registry.recent()[0].id, info.id);

        // Deleting an external workspace is refused; closing is not.
        assert!(matches!(
            registry.delete(&info.id),
            Err(WorkspaceError::ExternalWorkspace(_))
        ));
        let closed = registry.unregister(&info.id).unwrap();
        assert_eq!(closed.id, info.id);
        assert!(
            external.join("workspace.yml").is_file(),
            "close never touches files"
        );
        assert!(registry.get(&info.id).is_none());

        // The default workspace cannot be closed.
        assert!(matches!(
            registry.unregister("default"),
            Err(WorkspaceError::DefaultWorkspace)
        ));
    }
}
