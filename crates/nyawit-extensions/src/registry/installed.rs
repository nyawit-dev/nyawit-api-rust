// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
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
//!    [`crate::verify_checksum`] and the signature
//!    ([`crate::verify_official_signature`] for the official
//!    store), extracts, then calls
//!    [`InstalledRegistry::apply_install`]. There is no way to
//!    apply an unapproved plan: [`ApprovedInstall`] can only be built
//!    by approving. When the record is applied before the
//!    download finishes (so the panel shows the approved choice),
//!    a failed download/install must roll it back with
//!    [`InstalledRegistry::rollback_record`] to the snapshot taken
//!    before applying — a record without its payload must not
//!    survive a failed install.
//!
//! Updates remember the replaced version in
//! [`InstalledExtension::previous_version`] so the detail page can
//! offer rollback ([`InstalledRegistry::prepare_rollback`]) until the
//! user is happy. A pinned extension is never auto-updated
//! ([`InstalledRegistry::auto_update_plan`]); the user may still
//! install another version by hand, which moves the pin with it.
//! Built-ins can be disabled but never uninstalled. Safe mode
//! disables every extension at once without touching
//! their stored enabled flags, so leaving safe mode restores exactly
//! the previous state.

use serde::{Deserialize, Serialize};

use crate::error::{ExtensionError, Result};
use crate::manifest::{ExtensionKind, Manifest};
use crate::permission::Permission;
use crate::store::{Catalog, CatalogExtension, Signature, StoreKind};
use crate::version::Version;

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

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
    /// Installed by hand from a local file/folder; labelled as local in the UI
    /// and never presented as verified or official.
    Local,
}

impl InstallSource {
    /// Whether this source is the application itself.
    pub fn is_builtin(&self) -> bool {
        matches!(self, InstallSource::Builtin)
    }

    /// Whether this source is the official store. Both facts must
    /// agree (official id *and* official kind), as in
    /// [`crate::Store::is_official`]: a source that disagrees with
    /// itself never gets the official store's trust — including
    /// pinned-key signature verification at download time.
    pub fn is_official_store(&self) -> bool {
        matches!(
            self,
            InstallSource::Store {
                store_id,
                store_kind: StoreKind::Official,
            } if store_id == crate::store::OFFICIAL_STORE_ID
        )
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
    /// Re-downloading exactly the installed version from the same
    /// store to replace a missing/corrupt payload. Never changes
    /// the version, the pin, the enabled choice or the rollback
    /// target; only the payload (and the recorded checksum) is
    /// refreshed.
    Repair,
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
    /// every extension without rewriting it; see
    /// [`InstalledRegistry::effective_enabled`].
    pub enabled: bool,
    /// Permissions the user has granted. Always a superset of what
    /// the installed version declares (enforced at install time).
    #[serde(default)]
    pub granted_permissions: Vec<Permission>,
    /// Capabilities the user has granted: the primary `kind` plus
    /// every additional capability approved at install time. A
    /// manifest on disk declaring a capability outside this set
    /// never activates. Empty in records written before this
    /// field existed, which reads as the primary kind only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub granted_capabilities: Vec<ExtensionKind>,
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
            granted_capabilities: manifest.all_capabilities(),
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

    /// The granted capability set: `granted_capabilities`, or the
    /// primary kind alone for records written before the field
    /// existed. The primary kind is always part of the set.
    pub fn granted_capability_set(&self) -> Vec<ExtensionKind> {
        let mut caps = vec![self.kind];
        for cap in &self.granted_capabilities {
            if !caps.contains(cap) {
                caps.push(*cap);
            }
        }
        caps
    }

    /// Whether `manifest` (as read from disk) stays inside what
    /// the user approved for this record: same primary kind,
    /// every declared capability granted, and the permission set
    /// exactly the granted one. Anything wider — a capability or
    /// permission added after approval, by a tampered folder or
    /// an understated catalog — must not activate.
    pub fn manifest_within_grant(&self, manifest: &Manifest) -> bool {
        if manifest.id != self.id || manifest.kind != self.kind {
            return false;
        }
        let granted = self.granted_capability_set();
        if !manifest
            .all_capabilities()
            .iter()
            .all(|cap| granted.contains(cap))
        {
            return false;
        }
        let mut declared = manifest.permissions.clone();
        let mut approved = self.granted_permissions.clone();
        declared.sort();
        approved.sort();
        declared == approved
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
    /// Target apps from the catalog entry, verbatim: part of the
    /// signed payload the downloader verifies (see
    /// [`crate::store::signed_payload`]).
    pub target_apps: Vec<String>,
    /// Archive size when the store declares it.
    pub size_bytes: Option<u64>,
    /// Every permission the new version declares.
    pub permissions: Vec<Permission>,
    /// Permissions the new version declares that the user has not
    /// already granted — exactly what the consent dialog must get
    /// approved. Empty for a permission-neutral update.
    pub added_permissions: Vec<Permission>,
    /// Every capability the new version declares: the primary
    /// `kind` plus the catalog release's `capabilities`. The
    /// package manifest must declare exactly this set.
    pub capabilities: Vec<ExtensionKind>,
    /// Whether the catalog stated `capabilities` for this
    /// release (see `CatalogVersion::capabilities_declared`).
    /// Carried into the download check so a legacy entry whose
    /// package declares more is refused with the registry fix
    /// named, not a bare mismatch.
    pub capabilities_declared: bool,
    /// Capabilities the new version declares that the user has
    /// not already granted — shown in the consent dialog beside
    /// `added_permissions`. Empty for a capability-neutral update.
    pub added_capabilities: Vec<ExtensionKind>,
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
            && self.added_capabilities.is_empty()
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

/// How often the application should look for extension updates on
/// its own (boot, then periodically while running). Six hours: a
/// registry is not a news feed, and every check is a catalog fetch.
pub const AUTO_UPDATE_INTERVAL_SECS: u64 = 6 * 60 * 60;

/// Whether an automatic update check is due: never checked, the
/// interval has elapsed, or the recorded check is in the future
/// (clock moved backwards — checking again is the honest reset).
pub fn auto_update_due(last_check_unix: Option<u64>, now_unix: u64) -> bool {
    last_check_unix
        .is_none_or(|last| now_unix < last || now_unix - last >= AUTO_UPDATE_INTERVAL_SECS)
}

/// Why an available update was not applied automatically. Each one
/// is something the user must decide, so the application surfaces
/// it as a notification outside the panel instead of applying or
/// silently dropping it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoUpdateSkip {
    /// Pinned to the installed version; a manual update the user
    /// approves still works and moves the pin.
    Pinned,
    /// The new version declares permissions the user has not
    /// granted; fresh approval is required, never automatic.
    NeedsApproval {
        /// The added permissions awaiting approval.
        added_permissions: Vec<Permission>,
        /// The added capabilities awaiting approval.
        added_capabilities: Vec<ExtensionKind>,
    },
    /// The release is unsigned, so it never installs unattended.
    Unsigned,
    /// Safe mode is on: third-party extensions are off and nothing
    /// about them changes until the user leaves safe mode.
    SafeMode,
    /// The new release is a different kind of extension than the
    /// one installed; that is a different extension wearing the
    /// same id, never an unattended update.
    KindChanged,
}

/// One update an automatic sweep found but did not apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedUpdate {
    /// The extension id.
    pub id: String,
    /// Display name from the installed record.
    pub name: String,
    /// The installed version.
    pub current_version: Version,
    /// The newer version the store offers.
    pub latest_version: Version,
    /// Why it was not applied automatically.
    pub reason: AutoUpdateSkip,
}

/// The result of one automatic update sweep over a catalog: the
/// plans that may be downloaded and applied unattended (signed,
/// permission-neutral, unpinned, not in safe mode) and the updates
/// that were found but need a user decision.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoUpdateSweep {
    /// Plans safe to apply without asking. Approve with no added
    /// permissions; each plan's `added_permissions` is empty.
    pub plans: Vec<InstallPlan>,
    /// Updates found but not applied, with the reason each.
    pub skipped: Vec<SkippedUpdate>,
}

/// A prepared dev/local install: the validated manifest from
/// the local folder, what it replaces, and the permissions to
/// approve. Same consent shape as [`InstallPlan`] — preparing
/// changes nothing, and only an approved plan can be applied.
/// A local install may override an installed extension with the
/// same id (store-installed included, the Zed dev-extension
/// case); the record's source becomes [`InstallSource::Local`],
/// so it is never again presented as coming from that store,
/// and store update/rollback stop being offered for it until it
/// is uninstalled and installed from the store again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalInstallPlan {
    /// The local folder's validated manifest.
    pub manifest: Manifest,
    /// Install (new id), update (newer version), or change
    /// version (same/older version — the usual dev override).
    pub action: InstallAction,
    /// The currently installed version, when there is one.
    pub current_version: Option<Version>,
    /// Where the currently installed copy came from, when there
    /// is one — shown so overriding a store install is explicit.
    pub current_source: Option<InstallSource>,
    /// Every permission the local manifest declares.
    pub permissions: Vec<Permission>,
    /// Declared permissions not already granted — exactly what
    /// the consent dialog must get approved.
    pub added_permissions: Vec<Permission>,
    /// Capabilities the local manifest declares that the user
    /// has not already granted — shown in the consent dialog.
    pub added_capabilities: Vec<ExtensionKind>,
}

impl LocalInstallPlan {
    /// Approve with the permissions the user granted; refuses
    /// unless every added permission was approved.
    pub fn approve(self, approved: &[Permission]) -> Result<ApprovedLocalInstall> {
        let missing: Vec<Permission> = self
            .added_permissions
            .iter()
            .copied()
            .filter(|permission| !approved.contains(permission))
            .collect();
        if !missing.is_empty() {
            return Err(ExtensionError::PermissionNotApproved {
                id: self.manifest.id.clone(),
                permissions: missing
                    .iter()
                    .map(|permission| permission.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            });
        }
        Ok(ApprovedLocalInstall {
            granted_permissions: self.permissions.clone(),
            plan: self,
        })
    }
}

/// A [`LocalInstallPlan`] whose permissions the user approved;
/// the only way to build one is [`LocalInstallPlan::approve`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedLocalInstall {
    plan: LocalInstallPlan,
    granted_permissions: Vec<Permission>,
}

impl ApprovedLocalInstall {
    /// The approved plan (manifest, action, …).
    pub fn plan(&self) -> &LocalInstallPlan {
        &self.plan
    }

    /// Permissions granted after this install.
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
    /// choice, overridden off for every extension in safe mode,
    /// built-ins included — safe mode is the escape hatch when
    /// an extension is the thing breaking the application, so
    /// nothing extension-shaped may keep running through it.
    pub fn effective_enabled(&self, id: &str) -> bool {
        !self.safe_mode && self.get(id).is_some_and(|record| record.enabled)
    }

    /// Whether safe mode is on.
    pub fn safe_mode(&self) -> bool {
        self.safe_mode
    }

    /// Enter safe mode: every extension stops running, built-ins
    /// included; stored choices are untouched.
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
        catalog.ensure_fresh_for_install(now_unix())?;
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
                supported: crate::manifest::SUPPORTED_API_VERSIONS_LABEL,
            });
        }
        self.plan_for(catalog, store_kind, extension, release, false)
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
        if self.safe_mode {
            return Ok(None);
        }
        let plan = self.prepare_install(catalog, store_kind, id, None)?;
        Ok(plan.auto_update_allowed().then_some(plan))
    }

    /// Prepare repairing `id`: re-download exactly the installed
    /// version from the store it came from, to replace a missing
    /// or corrupt payload in one click. The version never moves,
    /// so a pin is honoured by construction, the enabled choice
    /// and rollback target survive applying it, and safe mode does
    /// not block it (the extension stays effectively off there;
    /// only its files are restored). Permissions are the one
    /// thing repair never widens silently: if the catalog release
    /// now declares permissions the user has not granted, they
    /// ride in `added_permissions` and the caller must get them
    /// approved first. Built-in and local installs have no store
    /// archive to re-download and refuse, as does a catalog from
    /// another store (repair must never rewrite the source), a
    /// yanked/API-incompatible release, and a version the store
    /// no longer offers.
    pub fn prepare_repair(
        &self,
        catalog: &Catalog,
        store_kind: StoreKind,
        id: &str,
    ) -> Result<InstallPlan> {
        catalog.ensure_fresh_for_install(now_unix())?;
        let record = self
            .get(id)
            .ok_or_else(|| ExtensionError::NotInstalled(id.to_owned()))?;
        if record.is_builtin() {
            return Err(ExtensionError::AlreadyInstalled(id.to_owned()));
        }
        if record.source.store_id() != Some(catalog.store_id.as_str()) {
            return Err(ExtensionError::InvalidCatalog(format!(
                "extension {id:?} was not installed from store {:?}, so it cannot be repaired through that store's catalog",
                catalog.store_id
            )));
        }
        let extension = catalog.require(id)?;
        if extension.kind != record.kind {
            return Err(ExtensionError::InvalidCatalog(format!(
                "extension {id:?} is now a {} extension, not the {} that was installed, so it cannot be repaired in place",
                extension.kind, record.kind
            )));
        }
        let release =
            extension
                .version(record.version)
                .ok_or_else(|| ExtensionError::VersionNotFound {
                    id: id.to_owned(),
                    version: record.version.to_string(),
                })?;
        if release.yanked {
            return Err(ExtensionError::VersionYanked {
                id: id.to_owned(),
                version: record.version.to_string(),
            });
        }
        if !release.api_compatible() {
            return Err(ExtensionError::UnsupportedApiVersion {
                found: release.api_version.clone(),
                supported: crate::manifest::SUPPORTED_API_VERSIONS_LABEL,
            });
        }
        let mut plan = self.plan_for(catalog, store_kind, extension, release, true)?;
        plan.action = InstallAction::Repair;
        Ok(plan)
    }

    /// Sweep every installed extension against `catalog` for an
    /// automatic update check. Only extensions installed from this
    /// catalog's store are considered. A plan is produced only
    /// when applying it needs no user decision: signed release, no
    /// added permissions, not pinned, safe mode off. Everything
    /// else with a newer release is reported in `skipped` with
    /// its reason so the caller can notify outside the panel.
    /// Read-only: nothing is applied here.
    pub fn auto_update_sweep(&self, catalog: &Catalog, store_kind: StoreKind) -> AutoUpdateSweep {
        let mut sweep = AutoUpdateSweep::default();
        for record in &self.extensions {
            let Some(latest) = self.update_available(catalog, &record.id) else {
                continue;
            };
            let skipped = |reason: AutoUpdateSkip| SkippedUpdate {
                id: record.id.clone(),
                name: record.name.clone(),
                current_version: record.version,
                latest_version: latest.version,
                reason,
            };
            if self.safe_mode {
                sweep.skipped.push(skipped(AutoUpdateSkip::SafeMode));
                continue;
            }
            if record.is_pinned() {
                sweep.skipped.push(skipped(AutoUpdateSkip::Pinned));
                continue;
            }
            // Reasons are read off the catalog release itself,
            // before preparing: an unsigned or kind-changed
            // release may refuse to prepare at all, and it must
            // still be reported, not silently dropped.
            if catalog
                .get(&record.id)
                .is_some_and(|extension| extension.kind != record.kind)
            {
                sweep.skipped.push(skipped(AutoUpdateSkip::KindChanged));
                continue;
            }
            let added_permissions: Vec<Permission> = latest
                .permissions
                .iter()
                .copied()
                .filter(|permission| !record.granted_permissions.contains(permission))
                .collect();
            let granted_capabilities = record.granted_capability_set();
            let added_capabilities: Vec<ExtensionKind> = latest
                .all_capabilities(record.kind)
                .into_iter()
                .filter(|cap| !granted_capabilities.contains(cap))
                .collect();
            if !added_permissions.is_empty() || !added_capabilities.is_empty() {
                sweep.skipped.push(skipped(AutoUpdateSkip::NeedsApproval {
                    added_permissions,
                    added_capabilities,
                }));
                continue;
            }
            if latest.signature.is_none() {
                sweep.skipped.push(skipped(AutoUpdateSkip::Unsigned));
                continue;
            }
            match self.prepare_install(catalog, store_kind, &record.id, None) {
                Ok(plan) if plan.auto_update_allowed() => sweep.plans.push(plan),
                // A release that cannot even be prepared (catalog
                // changed under the sweep) is not notified as an
                // update the user could act on; the next check
                // re-reads the catalog.
                _ => {}
            }
        }
        sweep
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
        allow_same_version: bool,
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
            (store_kind == StoreKind::Official && crate::store::REQUIRE_OFFICIAL_SIGNATURE)
                || extension.verified,
        )?;
        // An extension that declares its target apps and does
        // not name this application is another application's
        // extension wearing a listing here: never install,
        // update, roll back or repair it in Nyawit API. An empty
        // list is a catalog that does not declare targets at
        // all (older/custom catalogs) and stays installable.
        if !extension.target_apps.is_empty()
            && !extension.target_apps.iter().any(|app| app == "nyawit-api")
        {
            return Err(ExtensionError::InvalidCatalog(format!(
                "extension {:?} targets {:?}, not nyawit-api",
                extension.id, extension.target_apps
            )));
        }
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
                    && record.source.store_id() == Some(catalog.store_id.as_str())
                    && !allow_same_version =>
            {
                return Err(ExtensionError::AlreadyInstalled(extension.id.clone()));
            }
            Some(record) if release.version == record.version => InstallAction::Repair,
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
        let capabilities = release.all_capabilities(extension.kind);
        let granted_capabilities =
            current.map_or_default(InstalledExtension::granted_capability_set);
        let added_capabilities: Vec<ExtensionKind> = capabilities
            .iter()
            .copied()
            .filter(|cap| !granted_capabilities.contains(cap))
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
            // Only the official store can mint a verified
            // publisher; a custom catalog claiming the label
            // (hand-built, or cached before stripping) never
            // reaches the consent dialog as verified.
            verified: extension.verified && store_kind == StoreKind::Official,
            download_url: release.download_url.clone(),
            checksum_sha256: release.checksum_sha256.clone(),
            signature: release.signature.clone(),
            target_apps: extension.target_apps.clone(),
            size_bytes: release.size_bytes,
            permissions: release.permissions.clone(),
            added_permissions,
            capabilities,
            capabilities_declared: release.capabilities_stated(),
            added_capabilities,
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
                record.granted_capabilities.clone_from(&plan.capabilities);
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
                    granted_capabilities: plan.capabilities.clone(),
                    pinned_version: None,
                    previous_version: None,
                    checksum_sha256: Some(plan.checksum_sha256),
                    installed_at_unix,
                });
                Ok(self.extensions.last().expect("just pushed"))
            }
        }
    }

    /// Roll the record for `id` back to `previous` — the snapshot
    /// taken before [`InstalledRegistry::apply_install`] — after
    /// the download/install that record was applied for failed.
    /// `previous: None` removes the record entirely (a fresh
    /// install that never landed must not leave a record without
    /// a payload). The restored record is re-validated and must
    /// be for `id`; a built-in record is never rolled back.
    /// Returns whether a record was restored/removed.
    ///
    /// The caller owns the guard that nothing else changed the
    /// record while the download ran: only roll back when the
    /// current record is still exactly the one that was applied,
    /// or a toggle/pin/uninstall made meanwhile would be undone.
    pub fn rollback_record(
        &mut self,
        id: &str,
        previous: Option<InstalledExtension>,
    ) -> Result<bool> {
        if let Some(previous) = &previous {
            if previous.id != id {
                return Err(ExtensionError::InvalidCatalog(format!(
                    "rollback record {:?} does not match extension {id:?}",
                    previous.id
                )));
            }
            previous.validate()?;
            if previous.is_builtin() {
                return Err(ExtensionError::InvalidCatalog(format!(
                    "rollback record {id:?} claims to be built-in"
                )));
            }
        }
        let Some(index) = self.extensions.iter().position(|record| record.id == id) else {
            return Ok(false);
        };
        if self.extensions[index].is_builtin() {
            return Ok(false);
        }
        match previous {
            Some(previous) => self.extensions[index] = previous,
            None => {
                self.extensions.remove(index);
            }
        }
        Ok(true)
    }

    /// Prepare installing a local folder's manifest. Read-only.
    /// Overriding a built-in record is refused (built-ins ship
    /// with the app); overriding any other installed copy with
    /// the same id is the point of a dev extension.
    pub fn prepare_local_install(&self, manifest: &Manifest) -> Result<LocalInstallPlan> {
        manifest.validate()?;
        let version = Version::parse(&manifest.version)?;
        let current = self.get(&manifest.id);
        if let Some(record) = current
            && record.is_builtin()
        {
            return Err(ExtensionError::AlreadyInstalled(manifest.id.clone()));
        }
        let action = match current {
            None => InstallAction::Install,
            Some(record) if version > record.version => InstallAction::Update,
            Some(_) => InstallAction::ChangeVersion,
        };
        let already_granted: &[Permission] =
            current.map_or_default(|record| record.granted_permissions.as_slice());
        let granted_capabilities =
            current.map_or_default(InstalledExtension::granted_capability_set);
        Ok(LocalInstallPlan {
            manifest: manifest.clone(),
            action,
            current_version: current.map(|record| record.version),
            current_source: current.map(|record| record.source.clone()),
            permissions: manifest.permissions.clone(),
            added_permissions: manifest
                .permissions
                .iter()
                .copied()
                .filter(|permission| !already_granted.contains(permission))
                .collect(),
            added_capabilities: manifest
                .all_capabilities()
                .into_iter()
                .filter(|cap| !granted_capabilities.contains(cap))
                .collect(),
        })
    }

    /// Record an approved local install. Call only after the
    /// folder's files are actually in place (see
    /// [`crate::install_local_extension`]) — or, when the file
    /// copy is the fallible step, apply the record only once it
    /// succeeded, so a failed copy never leaves a record
    /// pointing at the previous payload under a local label.
    /// The replaced version becomes the rollback target (kept
    /// as-is on a same-version reinstall), the enabled choice is
    /// preserved (fresh installs start enabled), and a pin moves
    /// with the installed version.
    pub fn apply_local_install(
        &mut self,
        approved: ApprovedLocalInstall,
        installed_at_unix: Option<u64>,
    ) -> Result<&InstalledExtension> {
        let plan = approved.plan;
        let granted_capabilities = plan.manifest.all_capabilities();
        let version = Version::parse(&plan.manifest.version)?;
        let index = self
            .extensions
            .iter()
            .position(|record| record.id == plan.manifest.id);
        match index {
            Some(index) => {
                let record = &mut self.extensions[index];
                if record.is_builtin() {
                    return Err(ExtensionError::AlreadyInstalled(plan.manifest.id.clone()));
                }
                if record.version != version {
                    record.previous_version = Some(record.version);
                }
                record.version = version;
                record.name = plan.manifest.name;
                record.kind = plan.manifest.kind;
                record.source = InstallSource::Local;
                record.granted_permissions = approved.granted_permissions;
                record.granted_capabilities = granted_capabilities;
                record.checksum_sha256 = None;
                record.installed_at_unix = installed_at_unix;
                if record.pinned_version.is_some() {
                    record.pinned_version = Some(version);
                }
                Ok(&self.extensions[index])
            }
            None => {
                self.extensions.push(InstalledExtension {
                    id: plan.manifest.id,
                    name: plan.manifest.name,
                    kind: plan.manifest.kind,
                    version,
                    source: InstallSource::Local,
                    enabled: true,
                    granted_permissions: approved.granted_permissions,
                    granted_capabilities,
                    pinned_version: None,
                    previous_version: None,
                    checksum_sha256: None,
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

    const ID: &str = "dev.example.auth";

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
    fn failed_download_rolls_the_record_back() {
        let catalog = official_catalog();
        let mut registry = InstalledRegistry::new();
        // Fresh install applied, then the download fails: the
        // record must not survive without its payload.
        let plan = registry
            .prepare_install(
                &catalog,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 5, 0)),
            )
            .expect("prepare");
        let approved = plan
            .approve(&[Permission::AuthSign, Permission::VariablesRead])
            .expect("approve");
        registry.apply_install(approved, None).expect("apply");
        assert!(registry.rollback_record(ID, None).expect("rollback"));
        assert!(!registry.is_installed(ID));

        // Update applied, then the download fails: the previous
        // record comes back exactly (version, grants, pin,
        // rollback target).
        install_latest(&mut registry, &catalog);
        registry
            .set_pin(ID, Some(Version::new(2, 1, 0)))
            .expect("pin");
        let previous = registry.get(ID).cloned().expect("pinned record");
        let plan = registry
            .prepare_install(
                &catalog,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 5, 0)),
            )
            .expect("prepare change");
        let approved = plan.approve(&[]).expect("approve");
        registry.apply_install(approved, None).expect("apply");
        assert_eq!(
            registry.get(ID).expect("record").version,
            Version::new(1, 5, 0)
        );
        assert!(
            registry
                .rollback_record(ID, Some(previous.clone()))
                .expect("rollback")
        );
        assert_eq!(registry.get(ID), Some(&previous));

        // A snapshot for another extension, or a rollback with
        // nothing installed, changes nothing.
        let mut foreign = previous;
        foreign.id = "dev.other.auth".to_owned();
        assert!(registry.rollback_record(ID, Some(foreign)).is_err());
        assert!(
            !registry
                .rollback_record("dev.not.found", None)
                .expect("nothing to roll back")
        );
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
        other_store.store_id = "other-shop".to_owned();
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
            registry.prepare_install(&catalog, StoreKind::Official, "dev.not.found", None),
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
    fn safe_mode_disables_every_extension_and_restores() {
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
            !registry.effective_enabled(crate::EXAMPLE_AUTH_ID),
            "built-in is off in safe mode too"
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
        assert!(InstalledRegistry::from_json("{not json").is_err());
    }

    #[test]
    fn rollback_never_rewrites_the_installed_source() {
        // Installed from a custom store, with a rollback target:
        // rolling back through the official catalog must refuse
        // instead of relabelling the record official.
        let custom = Store::custom("My Shop", "https://example.com/shop").expect("custom");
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
        assert_eq!(record.source.store_id(), Some("my-shop"));
        // The same store rolls back fine and keeps its source.
        let rollback = registry
            .prepare_rollback(&custom_catalog, StoreKind::Custom, ID)
            .expect("rollback from its own store");
        assert_eq!(rollback.source.store_id(), Some("my-shop"));
    }

    #[test]
    fn a_plan_cannot_borrow_or_shed_the_official_kind() {
        let registry = InstalledRegistry::new();
        // Custom catalog prepared as official, and the official
        // catalog prepared as custom: both refuse.
        let custom = Store::custom("My Shop", "https://example.com/shop").expect("custom");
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
                store_id: "my-shop".to_owned(),
                store_kind: StoreKind::Official,
            },
            InstallSource::Store {
                store_id: "Not A Slug!".to_owned(),
                store_kind: StoreKind::Custom,
            },
        ] {
            let mut registry = InstalledRegistry::new();
            let record = InstalledExtension {
                id: ID.to_owned(),
                name: "Example".to_owned(),
                kind: ExtensionKind::Auth,
                version: Version::new(1, 0, 0),
                source,
                enabled: true,
                granted_permissions: Vec::new(),
                granted_capabilities: Vec::new(),
                pinned_version: None,
                previous_version: None,
                checksum_sha256: None,
                installed_at_unix: None,
            };
            assert!(registry.register(record).is_err());
        }
    }

    #[test]
    fn repair_redownloads_exactly_the_installed_version() {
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
        registry.set_enabled(ID, false).expect("disable");

        // Repair while pinned and a newer version exists: same
        // version, no added permissions, pin/enabled untouched.
        let plan = registry
            .prepare_repair(&catalog, StoreKind::Official, ID)
            .expect("prepare repair");
        assert_eq!(plan.action, InstallAction::Repair);
        assert_eq!(plan.version, Version::new(1, 0, 0));
        assert!(plan.added_permissions.is_empty());
        let approved = plan.approve(&[]).expect("one click, nothing new to grant");
        let record = registry
            .apply_install(approved, None)
            .expect("apply repair");
        assert_eq!(record.version, Version::new(1, 0, 0));
        assert_eq!(record.pinned_version, Some(Version::new(1, 0, 0)));
        assert!(!record.enabled, "repair keeps the switch choice");
        assert_eq!(
            record.previous_version, None,
            "repair invents no rollback target"
        );

        // Another store's catalog, a yanked release and a version
        // the store dropped all refuse instead of substituting.
        let mut other_store = official_catalog();
        other_store.store_id = "other-shop".to_owned();
        assert!(
            registry
                .prepare_repair(&other_store, StoreKind::Custom, ID)
                .is_err()
        );
        let mut yanked = official_catalog();
        yanked.extensions[0].versions[0].yanked = true;
        assert!(matches!(
            registry.prepare_repair(&yanked, StoreKind::Official, ID),
            Err(ExtensionError::VersionYanked { .. })
        ));
        let mut dropped = official_catalog();
        dropped.extensions[0]
            .versions
            .retain(|release| release.version != Version::new(1, 0, 0));
        assert!(matches!(
            registry.prepare_repair(&dropped, StoreKind::Official, ID),
            Err(ExtensionError::VersionNotFound { .. })
        ));
        assert!(matches!(
            registry.prepare_repair(&catalog, StoreKind::Official, "dev.not.found"),
            Err(ExtensionError::NotInstalled(_))
        ));
    }

    #[test]
    fn repair_never_widens_the_grant_silently() {
        // Installed 1.0.0 granting only auth.sign; the catalog's
        // 1.0.0 now also declares variables.read. Repair carries
        // it as added, so approving nothing refuses.
        let mut catalog = official_catalog();
        let mut registry = InstalledRegistry::new();
        catalog.extensions[0].versions[0].permissions = vec![Permission::AuthSign];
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

        catalog.extensions[0].versions[0].permissions =
            vec![Permission::AuthSign, Permission::VariablesRead];
        let plan = registry
            .prepare_repair(&catalog, StoreKind::Official, ID)
            .expect("prepare repair");
        assert_eq!(plan.added_permissions, [Permission::VariablesRead]);
        assert!(plan.clone().approve(&[]).is_err());
        plan.approve(&[Permission::VariablesRead])
            .expect("fresh approval repairs");
    }

    #[test]
    fn auto_update_sweep_honours_pin_safe_mode_and_permissions() {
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

        // Signed, permission-neutral, unpinned: one plan, no skips.
        let sweep = registry.auto_update_sweep(&catalog, StoreKind::Official);
        assert_eq!(sweep.plans.len(), 1);
        assert_eq!(sweep.plans[0].version, Version::new(2, 1, 0));
        assert!(sweep.skipped.is_empty());

        // Pinned: no plan, one skip naming the pin.
        registry
            .set_pin(ID, Some(Version::new(1, 0, 0)))
            .expect("pin");
        let sweep = registry.auto_update_sweep(&catalog, StoreKind::Official);
        assert!(sweep.plans.is_empty());
        assert_eq!(sweep.skipped.len(), 1);
        assert_eq!(sweep.skipped[0].reason, AutoUpdateSkip::Pinned);
        assert_eq!(sweep.skipped[0].latest_version, Version::new(2, 1, 0));
        registry.set_pin(ID, None).expect("unpin");

        // Safe mode: nothing applies, the update is still reported.
        registry.enter_safe_mode();
        let sweep = registry.auto_update_sweep(&catalog, StoreKind::Official);
        assert!(sweep.plans.is_empty());
        assert_eq!(sweep.skipped[0].reason, AutoUpdateSkip::SafeMode);
        assert!(
            registry
                .auto_update_plan(&catalog, StoreKind::Official, ID)
                .expect("auto plan in safe mode")
                .is_none()
        );
        registry.exit_safe_mode();

        // Added permission in the new version: approval, not auto.
        let mut widened = official_catalog();
        widened.extensions[0].versions[0].permissions = vec![Permission::AuthSign];
        let mut registry = InstalledRegistry::new();
        let plan = registry
            .prepare_install(
                &widened,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 0, 0)),
            )
            .expect("prepare narrow 1.0.0");
        let approved = plan.approve(&[Permission::AuthSign]).expect("approve");
        registry.apply_install(approved, None).expect("apply");
        let sweep = registry.auto_update_sweep(&widened, StoreKind::Official);
        assert!(sweep.plans.is_empty());
        assert!(matches!(
            sweep.skipped[0].reason,
            AutoUpdateSkip::NeedsApproval { .. }
        ));

        // Unsigned new version: never unattended.
        let mut unsigned = official_catalog();
        for release in &mut unsigned.extensions[0].versions {
            if release.version == Version::new(2, 1, 0) {
                release.signature = None;
            }
        }
        let mut registry = InstalledRegistry::new();
        let plan = registry
            .prepare_install(
                &unsigned,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 0, 0)),
            )
            .expect("prepare 1.0.0");
        let approved = plan
            .approve(&[Permission::AuthSign, Permission::VariablesRead])
            .expect("approve");
        registry.apply_install(approved, None).expect("apply");
        let sweep = registry.auto_update_sweep(&unsigned, StoreKind::Official);
        assert!(sweep.plans.is_empty());
        assert_eq!(sweep.skipped[0].reason, AutoUpdateSkip::Unsigned);
    }

    #[test]
    fn added_capability_needs_approval_and_grant_bounds_the_manifest() {
        // v1: plain auth. v2.1.0 (latest): same permissions, but
        // the catalog now declares an extra transform capability.
        let mut catalog = official_catalog();
        for release in &mut catalog.extensions[0].versions {
            if release.version == Version::new(2, 1, 0) {
                release.capabilities = vec![ExtensionKind::Transform];
            }
        }
        catalog
            .validate(&Store::official())
            .expect("declared capability catalog validates");
        let mut registry = InstalledRegistry::new();
        let plan = registry
            .prepare_install(
                &catalog,
                StoreKind::Official,
                ID,
                Some(Version::new(1, 0, 0)),
            )
            .expect("prepare v1");
        assert_eq!(plan.capabilities, [ExtensionKind::Auth]);
        let approved = plan
            .approve(&[Permission::AuthSign, Permission::VariablesRead])
            .expect("approve v1");
        registry.apply_install(approved, None).expect("apply v1");

        // The capability-widening update is not automatic, even
        // though no permission was added and it is signed.
        let sweep = registry.auto_update_sweep(&catalog, StoreKind::Official);
        assert!(
            sweep.plans.is_empty(),
            "capability widening is never automatic"
        );
        assert!(matches!(
            &sweep.skipped[0].reason,
            AutoUpdateSkip::NeedsApproval {
                added_capabilities,
                ..
            } if added_capabilities == &[ExtensionKind::Transform]
        ));
        let plan = registry
            .prepare_install(&catalog, StoreKind::Official, ID, None)
            .expect("prepare update");
        assert_eq!(plan.added_capabilities, [ExtensionKind::Transform]);
        assert!(!plan.auto_update_allowed());
        let approved = plan
            .approve(&[])
            .expect("user confirms the shown capability");
        let record = registry
            .apply_install(approved, None)
            .expect("apply update");
        assert_eq!(
            record.granted_capability_set(),
            [ExtensionKind::Auth, ExtensionKind::Transform]
        );

        // A manifest on disk declaring a further capability the
        // user never approved is outside the grant.
        let manifest = Manifest::from_toml(
            "id = \"dev.example.auth\"\nname = \"Auth\"\nversion = \"2.1.0\"\napi-version = \"0.4.0\"\nkind = \"auth\"\ndescription = \"Auth.\"\nauthor = \"Example\"\nlicense = \"MIT\"\npermissions = [\"auth.sign\", \"variables.read\"]\ncapabilities = [\"transform\", \"dynamic-variable\"]\nentry = \"auth.wasm\"\n",
        )
        .expect("manifest parses");
        assert!(!record.manifest_within_grant(&manifest));
        let manifest = Manifest::from_toml(
            "id = \"dev.example.auth\"\nname = \"Auth\"\nversion = \"2.1.0\"\napi-version = \"0.4.0\"\nkind = \"auth\"\ndescription = \"Auth.\"\nauthor = \"Example\"\nlicense = \"MIT\"\npermissions = [\"auth.sign\", \"variables.read\"]\ncapabilities = [\"transform\"]\nentry = \"auth.wasm\"\n",
        )
        .expect("manifest parses");
        assert!(record.manifest_within_grant(&manifest));
    }

    #[test]
    fn auto_update_due_interval() {
        assert!(auto_update_due(None, 1_000));
        assert!(!auto_update_due(Some(1_000), 1_000));
        assert!(!auto_update_due(
            Some(1_000),
            1_000 + AUTO_UPDATE_INTERVAL_SECS - 1
        ));
        assert!(auto_update_due(
            Some(1_000),
            1_000 + AUTO_UPDATE_INTERVAL_SECS
        ));
        assert!(auto_update_due(Some(2_000), 1_000), "clock went backwards");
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

    #[test]
    fn a_plan_refuses_another_apps_extension_and_custom_verified() {
        // Declared targets that do not name this application:
        // not installable here, however valid the release is.
        let mut other_app = official_catalog();
        other_app.extensions[0].target_apps = vec!["nyawit-editor".to_owned()];
        let registry = InstalledRegistry::new();
        assert!(
            registry
                .prepare_install(&other_app, StoreKind::Official, ID, None)
                .is_err(),
            "an editor-only extension must not install in nyawit-api"
        );

        // A custom catalog claiming a verified publisher never
        // reaches the consent dialog with the label.
        let mut custom = official_catalog();
        custom.store_id = "my-shop".to_owned();
        assert!(custom.extensions[0].verified);
        let plan = registry
            .prepare_install(&custom, StoreKind::Custom, ID, None)
            .expect("custom plan prepares");
        assert!(!plan.verified, "custom stores cannot mint verified");
    }

    #[test]
    fn local_install_overrides_store_copy_and_needs_consent() {
        let catalog = official_catalog();
        let mut registry = InstalledRegistry::new();
        install_latest(&mut registry, &catalog);
        registry.set_enabled(ID, false).expect("disable");

        // A dev copy of the same id, same version, asking one
        // permission the store copy already has and dropping
        // the other: no new approval needed, source becomes
        // Local, enabled choice and rollback bookkeeping kept.
        let manifest = Manifest::from_toml(
            "id = \"dev.example.auth\"\nname = \"Example Auth Dev\"\nversion = \"2.1.0\"\napi-version = \"0.4.0\"\nkind = \"auth\"\ndescription = \"Dev.\"\nauthor = \"Developer\"\nlicense = \"MIT\"\npermissions = [\"auth.sign\"]\nentry = \"auth.wasm\"\n",
        )
        .expect("local manifest");
        let plan = registry
            .prepare_local_install(&manifest)
            .expect("prepare local override");
        assert_eq!(plan.action, InstallAction::ChangeVersion);
        assert_eq!(
            plan.current_source.as_ref().and_then(|s| s.store_id()),
            Some(crate::store::OFFICIAL_STORE_ID)
        );
        assert!(plan.added_permissions.is_empty());
        let approved = plan.approve(&[]).expect("approve");
        let record = registry
            .apply_local_install(approved, None)
            .expect("apply local");
        assert_eq!(record.source, InstallSource::Local);
        assert_eq!(record.granted_permissions, [Permission::AuthSign]);
        assert!(!record.enabled, "enabled choice survives the override");
        assert!(record.checksum_sha256.is_none());
        // No store update is offered for a local copy.
        assert!(registry.update_available(&catalog, ID).is_none());

        // A local manifest asking a permission not yet granted
        // needs that approval first.
        let mut greedier = manifest.clone();
        greedier.permissions = vec![Permission::AuthSign, Permission::VariablesRead];
        let plan = registry
            .prepare_local_install(&greedier)
            .expect("prepare greedier");
        assert_eq!(plan.added_permissions, [Permission::VariablesRead]);
        assert!(plan.approve(&[]).is_err());

        // A fresh local id installs enabled, labelled Local.
        let fresh = Manifest::from_toml(
            "id = \"dev.example.theme\"\nname = \"Theme\"\nversion = \"0.1.0\"\napi-version = \"0.4.0\"\nkind = \"theme\"\ndescription = \"Theme.\"\nauthor = \"Developer\"\nlicense = \"MIT\"\npermissions = []\n",
        )
        .expect("fresh manifest");
        let plan = registry
            .prepare_local_install(&fresh)
            .expect("prepare fresh");
        assert_eq!(plan.action, InstallAction::Install);
        let record = registry
            .apply_local_install(plan.approve(&[]).expect("approve fresh"), None)
            .expect("apply fresh");
        assert!(record.enabled);
        assert_eq!(record.source, InstallSource::Local);
    }
}
