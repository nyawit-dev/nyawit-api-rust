//! Installed-extension records and the install/update/rollback
//! lifecycle, as pure model state the application persists.
//!
//! The flow the UI drives:
//!
//! 1. [`InstalledRegistry::prepare_install`] picks a catalog release
//!    (latest installable, or a specific version the user chose —
//!    `1.x` while `2.x` exists, say) and returns an [`InstallPlan`]
//!    naming the permissions to approve, the download URL, and the
//!    checksum/signature to verify. Preparing changes nothing.
//! 2. The user approves the permissions; [`InstallPlan::approve`]
//!    refuses unless every declared permission was approved
//!    (for an update, at least the *added* ones — see
//!    [`InstallPlan::added_permissions`]).
//! 3. The application downloads only that archive, verifies
//!    [`crate::verify_checksum`] and the signature, extracts, then
//!    calls [`InstalledRegistry::apply_install`]. There is no way to
//!    apply an unapproved plan: [`ApprovedInstall`] can only be built
//!    by approving.
//!
//! Updates remember the replaced version in
//! [`InstalledExtension::previous_version`] so the detail page can
//! offer rollback ([`InstalledRegistry::prepare_rollback`]) until the
//! user is happy. A pinned extension is never auto-updated
//! ([`InstalledRegistry::auto_update_plan`]); the user may still
//! install another version by hand, which moves the pin with it.
//! Built-ins can be disabled but never uninstalled. Safe mode
//! disables every third-party extension at once without touching
//! their stored enabled flags, so leaving safe mode restores exactly
//! the previous state.

use serde::{Deserialize, Serialize};

use crate::error::{ExtensionError, Result};
use crate::manifest::{ExtensionKind, Manifest};
use crate::permission::Permission;
use crate::store::{Catalog, CatalogExtension, Signature, StoreKind};
use crate::version::Version;

/// Where an installed extension came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "kebab-case")]
pub enum InstallSource {
    /// Ships with the application; cannot be uninstalled.
    Builtin,
    /// Installed from a marketplace store (official or custom).
    Store {
        /// The store's id (see [`crate::Store::id`]).
        store_id: String,
        /// The store's kind at install time, so the UI can keep
        /// labelling official vs custom even if the store is later
        /// removed.
        store_kind: StoreKind,
    },
    /// Installed by hand from a local file/folder; labelled "lokal"
    /// and never presented as verified or official.
    Local,
}

impl InstallSource {
    /// Whether this source is the application itself.
    pub fn is_builtin(&self) -> bool {
        matches!(self, InstallSource::Builtin)
    }

    /// The store id, when installed from a store.
    pub fn store_id(&self) -> Option<&str> {
        match self {
            InstallSource::Store { store_id, .. } => Some(store_id),
            InstallSource::Builtin | InstallSource::Local => None,
        }
    }
}

/// What kind of change an [`InstallPlan`] describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallAction {
    /// The extension is not installed yet.
    Install,
    /// Replacing the installed version with a newer one.
    Update,
    /// Replacing the installed version with an older/different one
    /// the user picked by hand (including rollback).
    ChangeVersion,
}

/// One installed extension: the record the application persists.
/// The manifest/payload live on disk next to it; this is the state
/// (source, version, enabled, pin, grants, rollback target).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledExtension {
    /// Unique id, same grammar as the manifest id.
    pub id: String,
    /// Human-readable name (copied from the manifest/catalog so the
    /// list renders without reading every folder).
    pub name: String,
    /// What sort of extension this is.
    pub kind: ExtensionKind,
    /// The installed version.
    pub version: Version,
    /// Where it came from.
    pub source: InstallSource,
    /// The user's on/off choice. Safe mode overrides this for
    /// third-party extensions without rewriting it; see
    /// [`InstalledRegistry::effective_enabled`].
    pub enabled: bool,
    /// Permissions the user has granted. Always a superset of what
    /// the installed version declares (enforced at install time).
    #[serde(default)]
    pub granted_permissions: Vec<Permission>,
    /// When set, the user pinned the extension to this version:
    /// no automatic updates until the pin is released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_version: Option<Version>,
    /// The version replaced by the last update/change, kept as the
    /// rollback target until the next change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<Version>,
    /// SHA-256 hex digest of the installed archive, when it came
    /// from a store (absent for built-ins and local installs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum_sha256: Option<String>,
    /// Unix seconds when this version was installed, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_at_unix: Option<u64>,
}

impl InstalledExtension {
    /// A record for a built-in extension (enabled, no grants needed
    /// beyond what its manifest declares — the caller passes the
    /// manifest so name/kind/version/grants cannot drift from it).
    pub fn builtin(manifest: &Manifest) -> Result<Self> {
        Ok(InstalledExtension {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            kind: manifest.kind,
            version: Version::parse(&manifest.version)?,
            source: InstallSource::Builtin,
            enabled: true,
            granted_permissions: manifest.permissions.clone(),
            pinned_version: None,
            previous_version: None,
            checksum_sha256: None,
            installed_at_unix: None,
        })
    }

    /// Whether this extension ships with the application.
    pub fn is_builtin(&self) -> bool {
        self.source.is_builtin()
    }

    /// Whether the user pinned this extension to a version.
    pub fn is_pinned(&self) -> bool {
        self.pinned_version.is_some()
    }

    fn validate(&self) -> Result<()> {
        if !crate::manifest::valid_extension_id(&self.id) {
            return Err(ExtensionError::InvalidId(self.id.clone()));
        }
        if self.name.trim().is_empty() {
            return Err(ExtensionError::EmptyName);
        }
        if let Some(checksum) = &self.checksum_sha256
            && !crate::store::valid_checksum_sha256(checksum)
        {
            return Err(ExtensionError::ChecksumInvalid {
                id: self.id.clone(),
                reason: "installed record checksum is not a sha-256 hex digest".to_owned(),
            });
        }
        if self.previous_version == Some(self.version) {
            return Err(ExtensionError::InvalidCatalog(format!(
                "extension {:?} records its own version as the rollback target",
                self.id
            )));
        }
        // The recorded source must agree with itself: the official
        // store id with a custom kind (or an official kind under a
        // custom id) would let a record borrow the official
        // store's trust label, or hide that it came from it.
        if let InstallSource::Store {
            store_id,
            store_kind,
        } = &self.source
        {
            let official_id = store_id == crate::store::OFFICIAL_STORE_ID;
            if !crate::store::valid_store_id(store_id)
                || official_id != (*store_kind == StoreKind::Official)
            {
                return Err(ExtensionError::InvalidCatalog(format!(
                    "extension {:?} records a source that disagrees with itself (store {store_id:?}, kind {store_kind:?})",
                    self.id
                )));
            }
        }
        Ok(())
    }
}

/// A prepared install/update/version-change: everything the consent
/// dialog shows and the downloader needs. Preparing is read-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPlan {
    /// The extension being installed.
    pub id: String,
    /// Display name from the catalog.
    pub name: String,
    /// What sort of extension this is.
    pub kind: ExtensionKind,
    /// Install, update, or manual version change.
    pub action: InstallAction,
    /// The version that will be installed.
    pub version: Version,
    /// The currently installed version, when there is one.
    pub current_version: Option<Version>,
    /// Where it will come from.
    pub source: InstallSource,
    /// Verified-publisher label from the catalog (honour it only for
    /// the official store; the source says which store this is).
    pub verified: bool,
    /// Archive URL to download (only this archive).
    pub download_url: String,
    /// SHA-256 hex digest the archive must match before extraction.
    pub checksum_sha256: String,
    /// Signature to verify, when the release carries one.
    pub signature: Option<Signature>,
    /// Archive size when the store declares it.
    pub size_bytes: Option<u64>,
    /// Every permission the new version declares.
    pub permissions: Vec<Permission>,
    /// Permissions the new version declares that the user has not
    /// already granted — exactly what the consent dialog must get
    /// approved. Empty for a permission-neutral update.
    pub added_permissions: Vec<Permission>,
}

impl InstallPlan {
    /// Whether this plan may run as an *automatic* update: an update
    /// (not a fresh install or manual change), no added permissions,
    /// and a signed release. The caller additionally checks the pin
    /// via [`InstalledRegistry::auto_update_plan`], which refuses
    /// pinned extensions before a plan is even built.
    pub fn auto_update_allowed(&self) -> bool {
        self.action == InstallAction::Update
            && self.added_permissions.is_empty()
            && self.signature.is_some()
    }

    /// Approve the plan with the permissions the user granted in the
    /// consent dialog. Every declared permission must be covered by
    /// `approved` plus what was already granted; otherwise
    /// [`ExtensionError::PermissionNotApproved`] names the missing
    /// ones and nothing is installed.
    pub fn approve(self, approved: &[Permission]) -> Result<ApprovedInstall> {
        let missing: Vec<Permission> = self
            .added_permissions
            .iter()
            .copied()
            .filter(|permission| !approved.contains(permission))
            .collect();
        if !missing.is_empty() {
            return Err(ExtensionError::PermissionNotApproved {
                id: self.id.clone(),
                permissions: missing
                    .iter()
                    .map(|permission| permission.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            });
        }
        // Grants are exactly what this version declares: an approval
        // for something undeclared is never banked for a future
        // version, and a permission a new version drops stops being
        // granted (rolling back to a version that needs it asks
        // again).
        Ok(ApprovedInstall {
            granted_permissions: self.permissions.clone(),
            plan: self,
        })
    }
}

/// An [`InstallPlan`] whose permissions the user approved. The only
/// way to build one is [`InstallPlan::approve`], so
/// [`InstalledRegistry::apply_install`] can never run unconsented.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedInstall {
    plan: InstallPlan,
    granted_permissions: Vec<Permission>,
}

impl ApprovedInstall {
    /// The approved plan (download URL, checksum, signature, …).
    pub fn plan(&self) -> &InstallPlan {
        &self.plan
    }

    /// Permissions granted to the extension after this install.
    pub fn granted_permissions(&self) -> &[Permission] {
        &self.granted_permissions
    }
}

/// Every installed extension plus safe-mode state. Persisted by the
/// application as JSON ([`InstalledRegistry::to_json`] /
/// [`InstalledRegistry::from_json`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledRegistry {
    extensions: Vec<InstalledExtension>,
    #[serde(default)]
    safe_mode: bool,
}

impl InstalledRegistry {
    /// An empty registry, safe mode off.
    pub fn new() -> Self {
        InstalledRegistry::default()
    }

    /// Every installed record, in install order.
    pub fn extensions(&self) -> &[InstalledExtension] {
        &self.extensions
    }

    /// One record by id.
    pub fn get(&self, id: &str) -> Option<&InstalledExtension> {
        self.extensions.iter().find(|record| record.id == id)
    }

    /// Whether an extension with this id is installed.
    pub fn is_installed(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    fn get_mut(&mut self, id: &str) -> Result<&mut InstalledExtension> {
        self.extensions
            .iter_mut()
            .find(|record| record.id == id)
            .ok_or_else(|| ExtensionError::NotInstalled(id.to_owned()))
    }

    /// Register a record directly (built-ins at startup, local
    /// installs after their own consent flow). Store installs go
    /// through prepare → approve → apply instead. Duplicate ids are
    /// refused.
    pub fn register(&mut self, record: InstalledExtension) -> Result<()> {
        record.validate()?;
        if self.is_installed(&record.id) {
            return Err(ExtensionError::AlreadyInstalled(record.id.clone()));
        }
        self.extensions.push(record);
        Ok(())
    }

    /// Uninstall an extension and return its record (the application
    /// then deletes that extension's archive/assets/key-value data —
    /// never collection/workspace data). Built-ins refuse with
    /// [`ExtensionError::BuiltinCannotUninstall`]; disable them
    /// instead.
    pub fn uninstall(&mut self, id: &str) -> Result<InstalledExtension> {
        let index = self
            .extensions
            .iter()
            .position(|record| record.id == id)
            .ok_or_else(|| ExtensionError::NotInstalled(id.to_owned()))?;
        if self.extensions[index].is_builtin() {
            return Err(ExtensionError::BuiltinCannotUninstall(id.to_owned()));
        }
        Ok(self.extensions.remove(index))
    }

    /// The user's on/off choice for an extension. Built-ins may be
    /// disabled. During safe mode the choice is recorded but only
    /// takes effect when safe mode ends.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<()> {
        self.get_mut(id)?.enabled = enabled;
        Ok(())
    }

    /// Whether an extension actually runs right now: its stored
    /// choice, overridden off for third-party extensions in safe
    /// mode (built-ins keep running).
    pub fn effective_enabled(&self, id: &str) -> bool {
        self.get(id)
            .is_some_and(|record| record.enabled && (record.is_builtin() || !self.safe_mode))
    }

    /// Whether safe mode is on.
    pub fn safe_mode(&self) -> bool {
        self.safe_mode
    }

    /// Enter safe mode: every third-party extension stops running,
    /// built-ins keep running, stored choices are untouched.
    pub fn enter_safe_mode(&mut self) {
        self.safe_mode = true;
    }

    /// Leave safe mode, restoring exactly the enabled state from
    /// before it (the stored choices were never rewritten).
    pub fn exit_safe_mode(&mut self) {
        self.safe_mode = false;
    }

    /// Pin an extension to a version, or release the pin with
    /// `None`. A pinned extension is never auto-updated; pinning
    /// does not itself change the installed version.
    pub fn set_pin(&mut self, id: &str, pinned: Option<Version>) -> Result<()> {
        self.get_mut(id)?.pinned_version = pinned;
        Ok(())
    }

    /// The newest installable catalog release newer than the
    /// installed version, when the catalog is from the same store
    /// the extension came from. `None` when up to date, not
    /// installed, or installed from elsewhere (built-in/local/other
    /// store). The pin does not hide the update; it only blocks
    /// applying it automatically.
    pub fn update_available<'a>(
        &self,
        catalog: &'a Catalog,
        id: &str,
    ) -> Option<&'a crate::store::CatalogVersion> {
        let record = self.get(id)?;
        if record.source.store_id() != Some(catalog.store_id.as_str()) {
            return None;
        }
        let latest = catalog.get(id)?.latest_installable()?;
        (latest.version > record.version).then_some(latest)
    }

    /// Prepare installing `id` from `catalog`: the latest
    /// installable release, or `version` when the user picked a
    /// specific one (older `1.x` included). Works for a fresh
    /// install, an update, and a manual version change; the plan's
    /// [`InstallPlan::action`] says which. Yanked and
    /// API-incompatible releases are refused, as is reinstalling the
    /// version already installed from the same store.
    pub fn prepare_install(
        &self,
        catalog: &Catalog,
        store_kind: StoreKind,
        id: &str,
        version: Option<Version>,
    ) -> Result<InstallPlan> {
        let extension = catalog.require(id)?;
        let release = match version {
            Some(wanted) => {
                let release =
                    extension
                        .version(wanted)
                        .ok_or_else(|| ExtensionError::VersionNotFound {
                            id: id.to_owned(),
                            version: wanted.to_string(),
                        })?;
                if release.yanked {
                    return Err(ExtensionError::VersionYanked {
                        id: id.to_owned(),
                        version: wanted.to_string(),
                    });
                }
                release
            }
            None => extension.latest_installable().ok_or_else(|| {
                ExtensionError::InvalidCatalog(format!(
                    "extension {id:?} has no installable version for this host"
                ))
            })?,
        };
        if !release.api_compatible() {
            return Err(ExtensionError::UnsupportedApiVersion {
                found: release.api_version.clone(),
                supported: crate::manifest::HOST_API_VERSION,
            });
        }
        self.plan_for(catalog, store_kind, extension, release)
    }

    /// Prepare an automatic update: `Ok(None)` when there is nothing
    /// to do (up to date, not from this store, or the update needs
    /// fresh permission approval / is unsigned and so must go
    /// through the consent dialog instead). A pinned extension is
    /// refused with [`ExtensionError::PinnedVersion`] so the caller
    /// can say why it was skipped.
    pub fn auto_update_plan(
        &self,
        catalog: &Catalog,
        store_kind: StoreKind,
        id: &str,
    ) -> Result<Option<InstallPlan>> {
        let Some(record) = self.get(id) else {
            return Ok(None);
        };
        if self.update_available(catalog, id).is_none() {
            return Ok(None);
        }
        if let Some(pinned) = record.pinned_version {
            return Err(ExtensionError::PinnedVersion {
                id: id.to_owned(),
                version: pinned.to_string(),
            });
        }
        let plan = self.prepare_install(catalog, store_kind, id, None)?;
        Ok(plan.auto_update_allowed().then_some(plan))
    }

    /// Prepare rolling back to the recorded previous version. The
    /// store must still offer that version and it must not be
    /// yanked; otherwise [`ExtensionError::NoRollbackVersion`] /
    /// [`ExtensionError::VersionYanked`].
    pub fn prepare_rollback(
        &self,
        catalog: &Catalog,
        store_kind: StoreKind,
        id: &str,
    ) -> Result<InstallPlan> {
        let record = self
            .get(id)
            .ok_or_else(|| ExtensionError::NotInstalled(id.to_owned()))?;
        let previous = record
            .previous_version
            .ok_or_else(|| ExtensionError::NoRollbackVersion(id.to_owned()))?;
        // Rollback returns to a version of the same install, from
        // the same store. Rolling back through another store's
        // catalog would silently rewrite the record's source —
        // a custom-store install must never come back labelled
        // official (or the reverse).
        if record.source.store_id() != Some(catalog.store_id.as_str()) {
            return Err(ExtensionError::InvalidCatalog(format!(
                "extension {id:?} was not installed from store {:?}, so it cannot roll back through that store's catalog",
                catalog.store_id
            )));
        }
        if catalog
            .get(id)
            .and_then(|ext| ext.version(previous))
            .is_none()
        {
            return Err(ExtensionError::NoRollbackVersion(id.to_owned()));
        }
        self.prepare_install(catalog, store_kind, id, Some(previous))
    }

    fn plan_for(
        &self,
        catalog: &Catalog,
        store_kind: StoreKind,
        extension: &CatalogExtension,
        release: &crate::store::CatalogVersion,
    ) -> Result<InstallPlan> {
        // The kind the caller claims must agree with the catalog's
        // store: an official kind for a custom catalog (or a
        // custom kind for the official catalog) would write a
        // source record that borrows or sheds the official label.
        let official_catalog = catalog.store_id == crate::store::OFFICIAL_STORE_ID;
        if official_catalog != (store_kind == StoreKind::Official) {
            return Err(ExtensionError::InvalidCatalog(format!(
                "catalog is for store {:?} but the plan was prepared as {store_kind:?}",
                catalog.store_id
            )));
        }
        // Re-validate the release fields at the point of use: a
        // catalog built programmatically (not via from_json) must
        // not smuggle a bad checksum or an unsigned official
        // release into an install.
        release.validate(
            &extension.id,
            store_kind == StoreKind::Official || extension.verified,
        )?;
        let current = self.get(&extension.id);
        if let Some(record) = current
            && record.is_builtin()
        {
            return Err(ExtensionError::AlreadyInstalled(extension.id.clone()));
        }
        let action = match current {
            None => InstallAction::Install,
            Some(record) if release.version > record.version => InstallAction::Update,
            Some(record)
                if release.version == record.version
                    && record.source.store_id() == Some(catalog.store_id.as_str()) =>
            {
                return Err(ExtensionError::AlreadyInstalled(extension.id.clone()));
            }
            Some(_) => InstallAction::ChangeVersion,
        };
        let already_granted: &[Permission] =
            current.map_or_default(|record| record.granted_permissions.as_slice());
        let added_permissions: Vec<Permission> = release
            .permissions
            .iter()
            .copied()
            .filter(|permission| !already_granted.contains(permission))
            .collect();
        Ok(InstallPlan {
            id: extension.id.clone(),
            name: extension.name.clone(),
            kind: extension.kind,
            action,
            version: release.version,
            current_version: current.map(|record| record.version),
            source: InstallSource::Store {
                store_id: catalog.store_id.clone(),
                store_kind,
            },
            verified: extension.verified,
            download_url: release.download_url.clone(),
            checksum_sha256: release.checksum_sha256.clone(),
            signature: release.signature.clone(),
            size_bytes: release.size_bytes,
            permissions: release.permissions.clone(),
            added_permissions,
        })
    }

    /// Record an approved, downloaded, verified install. Call this
    /// only after the archive's checksum and signature checked out
    /// and extraction succeeded — a failed verification must leave
    /// the registry untouched (no partial installs).
    ///
    /// The replaced version becomes the rollback target, the
    /// enabled choice is preserved (fresh installs start enabled),
    /// and a pin moves with a manual version change so the
    /// extension stays pinned to what is actually installed.
    pub fn apply_install(
        &mut self,
        approved: ApprovedInstall,
        installed_at_unix: Option<u64>,
    ) -> Result<&InstalledExtension> {
        let plan = approved.plan;
        let index = self
            .extensions
            .iter()
            .position(|record| record.id == plan.id);
        match index {
            Some(index) => {
                let record = &mut self.extensions[index];
                if record.is_builtin() {
                    return Err(ExtensionError::AlreadyInstalled(plan.id.clone()));
                }
                if record.version != plan.version {
                    record.previous_version = Some(record.version);
                }
                record.version = plan.version;
                record.name = plan.name;
                record.kind = plan.kind;
                record.source = plan.source;
                record.granted_permissions = approved.granted_permissions;
                record.checksum_sha256 = Some(plan.checksum_sha256);
                record.installed_at_unix = installed_at_unix;
                if record.pinned_version.is_some() {
                    record.pinned_version = Some(plan.version);
                }
                Ok(&self.extensions[index])
            }
            None => {
                self.extensions.push(InstalledExtension {
                    id: plan.id,
                    name: plan.name,
                    kind: plan.kind,
                    version: plan.version,
                    source: plan.source,
                    enabled: true,
                    granted_permissions: approved.granted_permissions,
                    pinned_version: None,
                    previous_version: None,
                    checksum_sha256: Some(plan.checksum_sha256),
                    installed_at_unix,
                });
                Ok(self.extensions.last().expect("just pushed"))
            }
        }
    }

    /// Validate every record and id uniqueness (after loading).
    pub fn validate(&self) -> Result<()> {
        for (index, record) in self.extensions.iter().enumerate() {
            record.validate()?;
            if self.extensions[index + 1..]
                .iter()
                .any(|other| other.id == record.id)
            {
                return Err(ExtensionError::AlreadyInstalled(record.id.clone()));
            }
        }
        Ok(())
    }

    /// Serialise for disk.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| ExtensionError::Json(e.to_string()))
    }

    /// Load from disk JSON, re-validating every record.
    pub fn from_json(json: &str) -> Result<Self> {
        let registry: InstalledRegistry =
            serde_json::from_str(json).map_err(|e| ExtensionError::Json(e.to_string()))?;
        registry.validate()?;
        Ok(registry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use crate::store::tests::{catalog, catalog_extension, release};

    const ID: &str = "dev.contoh.auth";

    fn official_catalog() -> Catalog {
        catalog(&Store::official())
    }

    fn install_latest(registry: &mut InstalledRegistry, catalog: &Catalog) {
        let plan = registry
            .prepare_install(catalog, StoreKind::Official, ID, None)
            .expect("prepare");
        let approved = plan
            .approve(&[Permission::AuthSign, Permission::VariablesRead])
            .expect("approve");
        registry
            .apply_install(approved, Some(1_700_000_000))
            .expect("apply");
    }

    #[test]
    fn install_requires_permission_approval_first() {
        let catalog = official_catalog();
        let mut registry = InstalledRegistry::new();
        let plan = registry
            .prepare_install(&catalog, StoreKind::Official, ID, None)
            .expect("prepare latest");
        assert_eq!(plan.action, InstallAction::Install);
        assert_eq!(plan.version, Version::new(2, 1, 0));
        assert_eq!(
            plan.added_permissions,
            [Permission::AuthSign, Permission::VariablesRead]
        );
        // Approving only part of the declared permissions refuses.
        assert!(matches!(
            plan.clone().approve(&[Permission::AuthSign]),
            Err(ExtensionError::PermissionNotApproved { .. })
        ));
        assert!(!registry.is_installed(ID));

        let approved = plan
            .approve(&[Permission::AuthSign, Permission::VariablesRead])
            .expect("approve all");
        let record = registry
            .apply_install(approved, Some(1_700_000_000))
            .expect("apply");
        assert_eq!(record.version, Version::new(2, 1, 0));
        assert!(record.enabled);
        assert_eq!(
            record.source.store_id(),
            Some(crate::store::OFFICIAL_STORE_ID)
        );
        assert!(record.checksum_sha256.is_some());
        assert_eq!(record.previous_version, None);
    }

    #[test]
    fn user_can_install_older_major_version() {
        let catalog = official_catalog();
        let mut registry = InstalledRegistry::new();
        let plan = registry
            .prepare_install(
                &catalog,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 0, 0)),
            )
            .expect("prepare 1.x while 2.x exists");
        assert_eq!(plan.version, Version::new(1, 0, 0));
        let approved = plan
            .approve(&[Permission::AuthSign, Permission::VariablesRead])
            .expect("approve");
        registry.apply_install(approved, None).expect("apply");

        // The 2.x update is now visible, from the same store only.
        let update = registry
            .update_available(&catalog, ID)
            .expect("update available");
        assert_eq!(update.version, Version::new(2, 1, 0));
        let mut other_store = official_catalog();
        other_store.store_id = "toko-lain".to_owned();
        assert!(registry.update_available(&other_store, ID).is_none());
    }

    #[test]
    fn yanked_and_unknown_versions_refused() {
        let mut catalog = official_catalog();
        catalog.extensions[0].versions[0].yanked = true;
        let registry = InstalledRegistry::new();
        assert!(matches!(
            registry.prepare_install(
                &catalog,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 0, 0))
            ),
            Err(ExtensionError::VersionYanked { .. })
        ));
        assert!(matches!(
            registry.prepare_install(
                &catalog,
                StoreKind::Official,
                ID,
                Some(Version::new(9, 9, 9))
            ),
            Err(ExtensionError::VersionNotFound { .. })
        ));
        assert!(matches!(
            registry.prepare_install(&catalog, StoreKind::Official, "dev.tidak.ada", None),
            Err(ExtensionError::CatalogExtensionNotFound(_))
        ));
    }

    #[test]
    fn update_keeps_rollback_target_and_rollback_swaps() {
        let catalog = official_catalog();
        let mut registry = InstalledRegistry::new();
        let plan = registry
            .prepare_install(
                &catalog,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 5, 0)),
            )
            .expect("prepare 1.5.0");
        let approved = plan
            .approve(&[Permission::AuthSign, Permission::VariablesRead])
            .expect("approve");
        registry.apply_install(approved, None).expect("apply");
        registry.set_enabled(ID, false).expect("disable");

        // Permission-neutral update: nothing new to approve.
        let plan = registry
            .prepare_install(&catalog, StoreKind::Official, ID, None)
            .expect("prepare update");
        assert_eq!(plan.action, InstallAction::Update);
        assert!(plan.added_permissions.is_empty());
        assert!(plan.auto_update_allowed());
        let approved = plan.approve(&[]).expect("no new approval needed");
        let record = registry
            .apply_install(approved, None)
            .expect("apply update");
        assert_eq!(record.version, Version::new(2, 1, 0));
        assert_eq!(record.previous_version, Some(Version::new(1, 5, 0)));
        assert!(!record.enabled, "enabled choice survives an update");

        let rollback = registry
            .prepare_rollback(&catalog, StoreKind::Official, ID)
            .expect("prepare rollback");
        assert_eq!(rollback.version, Version::new(1, 5, 0));
        assert_eq!(rollback.action, InstallAction::ChangeVersion);
        let approved = rollback.approve(&[]).expect("approve rollback");
        let record = registry
            .apply_install(approved, None)
            .expect("apply rollback");
        assert_eq!(record.version, Version::new(1, 5, 0));
        assert_eq!(record.previous_version, Some(Version::new(2, 1, 0)));
    }

    #[test]
    fn update_adding_permission_needs_fresh_approval_and_no_auto_update() {
        let mut catalog = official_catalog();
        // 1.0.0 asks only auth.sign; 2.1.0 also asks variables.read.
        catalog.extensions[0].versions[0].permissions = vec![Permission::AuthSign];
        let mut registry = InstalledRegistry::new();
        let plan = registry
            .prepare_install(
                &catalog,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 0, 0)),
            )
            .expect("prepare 1.0.0");
        let approved = plan.approve(&[Permission::AuthSign]).expect("approve");
        registry.apply_install(approved, None).expect("apply");

        assert!(
            registry
                .auto_update_plan(&catalog, StoreKind::Official, ID)
                .expect("auto plan query")
                .is_none()
        );
        let plan = registry
            .prepare_install(&catalog, StoreKind::Official, ID, None)
            .expect("prepare update");
        assert_eq!(plan.added_permissions, [Permission::VariablesRead]);
        assert!(!plan.auto_update_allowed());
        assert!(plan.clone().approve(&[]).is_err());
        plan.approve(&[Permission::VariablesRead])
            .expect("fresh approval for the added permission");
    }

    #[test]
    fn pin_blocks_auto_update_and_moves_with_manual_change() {
        let catalog = official_catalog();
        let mut registry = InstalledRegistry::new();
        let plan = registry
            .prepare_install(
                &catalog,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 0, 0)),
            )
            .expect("prepare 1.0.0");
        let approved = plan
            .approve(&[Permission::AuthSign, Permission::VariablesRead])
            .expect("approve");
        registry.apply_install(approved, None).expect("apply");
        registry
            .set_pin(ID, Some(Version::new(1, 0, 0)))
            .expect("pin");
        assert!(matches!(
            registry.auto_update_plan(&catalog, StoreKind::Official, ID),
            Err(ExtensionError::PinnedVersion { .. })
        ));
        // The update is still visible; only automation is blocked.
        assert!(registry.update_available(&catalog, ID).is_some());

        let plan = registry
            .prepare_install(
                &catalog,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 5, 0)),
            )
            .expect("manual change while pinned");
        let approved = plan.approve(&[]).expect("approve");
        let record = registry.apply_install(approved, None).expect("apply");
        assert_eq!(record.pinned_version, Some(Version::new(1, 5, 0)));

        registry.set_pin(ID, None).expect("release pin");
        assert!(
            registry
                .auto_update_plan(&catalog, StoreKind::Official, ID)
                .expect("auto plan after unpin")
                .is_some()
        );
    }

    #[test]
    fn builtin_can_disable_but_not_uninstall() {
        let manifest = crate::example_auth_manifest();
        let mut registry = InstalledRegistry::new();
        registry
            .register(InstalledExtension::builtin(&manifest).expect("builtin record"))
            .expect("register builtin");
        assert!(matches!(
            registry.uninstall(crate::EXAMPLE_AUTH_ID),
            Err(ExtensionError::BuiltinCannotUninstall(_))
        ));
        registry
            .set_enabled(crate::EXAMPLE_AUTH_ID, false)
            .expect("builtin may be disabled");
        assert!(!registry.effective_enabled(crate::EXAMPLE_AUTH_ID));
    }

    #[test]
    fn uninstall_third_party_and_not_installed_errors() {
        let catalog = official_catalog();
        let mut registry = InstalledRegistry::new();
        install_latest(&mut registry, &catalog);
        let removed = registry.uninstall(ID).expect("uninstall");
        assert_eq!(removed.id, ID);
        assert!(!registry.is_installed(ID));
        assert!(matches!(
            registry.uninstall(ID),
            Err(ExtensionError::NotInstalled(_))
        ));
        assert!(matches!(
            registry.set_enabled(ID, true),
            Err(ExtensionError::NotInstalled(_))
        ));
        assert!(matches!(
            registry.prepare_rollback(&catalog, StoreKind::Official, ID),
            Err(ExtensionError::NotInstalled(_))
        ));
    }

    #[test]
    fn safe_mode_disables_third_party_and_restores() {
        let catalog = official_catalog();
        let mut registry = InstalledRegistry::new();
        install_latest(&mut registry, &catalog);
        let manifest = crate::example_auth_manifest();
        registry
            .register(InstalledExtension::builtin(&manifest).expect("builtin record"))
            .expect("register builtin");

        registry.enter_safe_mode();
        assert!(registry.safe_mode());
        assert!(
            !registry.effective_enabled(ID),
            "third-party off in safe mode"
        );
        assert!(
            registry.effective_enabled(crate::EXAMPLE_AUTH_ID),
            "built-in keeps running in safe mode"
        );
        // Stored choice is untouched, so exiting restores it exactly.
        assert!(registry.get(ID).expect("record").enabled);
        registry.exit_safe_mode();
        assert!(registry.effective_enabled(ID));
    }

    #[test]
    fn registry_json_round_trip() {
        let catalog = official_catalog();
        let mut registry = InstalledRegistry::new();
        install_latest(&mut registry, &catalog);
        registry
            .set_pin(ID, Some(Version::new(2, 1, 0)))
            .expect("pin");
        registry.enter_safe_mode();
        let restored =
            InstalledRegistry::from_json(&registry.to_json().expect("serialise")).expect("load");
        assert_eq!(restored, registry);
        assert!(InstalledRegistry::from_json("{bukan json").is_err());
    }

    #[test]
    fn rollback_never_rewrites_the_installed_source() {
        // Installed from a custom store, with a rollback target:
        // rolling back through the official catalog must refuse
        // instead of relabelling the record official.
        let custom = Store::custom("Toko Saya", "https://example.com/toko").expect("custom");
        let custom_catalog = catalog(&custom);
        let mut registry = InstalledRegistry::new();
        let plan = registry
            .prepare_install(
                &custom_catalog,
                StoreKind::Custom,
                ID,
                Some(Version::new(1, 0, 0)),
            )
            .expect("prepare custom install");
        let approved = plan
            .approve(&[Permission::AuthSign, Permission::VariablesRead])
            .expect("approve");
        registry.apply_install(approved, None).expect("apply");
        let plan = registry
            .prepare_install(&custom_catalog, StoreKind::Custom, ID, None)
            .expect("prepare custom update");
        let approved = plan.approve(&[]).expect("approve update");
        registry
            .apply_install(approved, None)
            .expect("apply update");
        assert_eq!(
            registry.get(ID).expect("record").previous_version,
            Some(Version::new(1, 0, 0))
        );

        assert!(
            registry
                .prepare_rollback(&official_catalog(), StoreKind::Official, ID)
                .is_err(),
            "rollback through another store's catalog refuses"
        );
        let record = registry.get(ID).expect("record untouched");
        assert_eq!(record.source.store_id(), Some("toko-saya"));
        // The same store rolls back fine and keeps its source.
        let rollback = registry
            .prepare_rollback(&custom_catalog, StoreKind::Custom, ID)
            .expect("rollback from its own store");
        assert_eq!(rollback.source.store_id(), Some("toko-saya"));
    }

    #[test]
    fn a_plan_cannot_borrow_or_shed_the_official_kind() {
        let registry = InstalledRegistry::new();
        // Custom catalog prepared as official, and the official
        // catalog prepared as custom: both refuse.
        let custom = Store::custom("Toko Saya", "https://example.com/toko").expect("custom");
        assert!(
            registry
                .prepare_install(&catalog(&custom), StoreKind::Official, ID, None)
                .is_err()
        );
        assert!(
            registry
                .prepare_install(&official_catalog(), StoreKind::Custom, ID, None)
                .is_err()
        );
    }

    #[test]
    fn a_record_whose_source_disagrees_with_itself_is_invalid() {
        for source in [
            InstallSource::Store {
                store_id: crate::store::OFFICIAL_STORE_ID.to_owned(),
                store_kind: StoreKind::Custom,
            },
            InstallSource::Store {
                store_id: "toko-saya".to_owned(),
                store_kind: StoreKind::Official,
            },
            InstallSource::Store {
                store_id: "Bukan Slug!".to_owned(),
                store_kind: StoreKind::Custom,
            },
        ] {
            let mut registry = InstalledRegistry::new();
            let record = InstalledExtension {
                id: ID.to_owned(),
                name: "Contoh".to_owned(),
                kind: ExtensionKind::Auth,
                version: Version::new(1, 0, 0),
                source,
                enabled: true,
                granted_permissions: Vec::new(),
                pinned_version: None,
                previous_version: None,
                checksum_sha256: None,
                installed_at_unix: None,
            };
            assert!(registry.register(record).is_err());
        }
    }

    #[test]
    fn catalog_fixture_is_valid() {
        // Guards the shared fixtures the other tests build on.
        let extension = catalog_extension();
        assert_eq!(extension.versions.len(), 3);
        assert_eq!(release("3.0.0").version, Version::new(3, 0, 0));
        official_catalog()
            .validate(&Store::official())
            .expect("fixture catalog validates");
    }
}
