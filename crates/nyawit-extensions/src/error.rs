//! Errors returned by this crate.

use std::path::PathBuf;

use crate::manifest::ExtensionKind;
use crate::permission::Permission;

/// Anything that can go wrong parsing, scanning, or running an extension.
#[derive(Debug, thiserror::Error)]
pub enum ExtensionError {
    /// The manifest text is not valid TOML, or names an unknown field,
    /// kind, or permission.
    #[error("invalid extension manifest: {0}")]
    ManifestParse(String),

    /// The manifest `id` is not a reverse-DNS style identifier.
    #[error(
        "invalid extension id {0:?}: expected dot-separated lowercase segments, \
         e.g. \"nyawit.example-auth\""
    )]
    InvalidId(String),

    /// The manifest `name` is empty.
    #[error("extension name must not be empty")]
    EmptyName,

    /// The manifest `description` is empty.
    #[error("extension description must not be empty")]
    EmptyDescription,

    /// The manifest `author` is empty.
    #[error("extension author must not be empty")]
    EmptyAuthor,

    /// The manifest `license` is not an SPDX identifier/expression.
    #[error("invalid extension license {0:?}: expected an SPDX identifier such as \"MIT\"")]
    InvalidLicense(String),

    /// The manifest declares the same permission twice.
    #[error("extension manifest declares the {0} permission twice")]
    DuplicatePermission(Permission),

    /// The manifest declares a permission its kind may never hold
    /// (the kind-permission matrix of the standard).
    #[error("{kind} extensions may not declare the {permission} permission")]
    PermissionNotAllowed {
        /// The manifest's kind.
        kind: ExtensionKind,
        /// The permission outside that kind's row of the matrix.
        permission: Permission,
    },

    /// A `version` / `api-version` field is not `major.minor.patch`.
    #[error("invalid {field} {value:?}: expected \"major.minor.patch\"")]
    InvalidVersion {
        /// Which field failed: `version` or `api-version`.
        field: &'static str,
        /// The offending value.
        value: String,
    },

    /// The extension targets an API version this host does not speak.
    #[error("extension targets api-version {found}, this host speaks {supported}")]
    UnsupportedApiVersion {
        /// The `api-version` the manifest declared.
        found: String,
        /// The API version this host implements.
        supported: &'static str,
    },

    /// A code extension did not declare where its WASM module lives.
    #[error("{kind} extension {id:?} must declare an `entry` WASM file")]
    MissingEntry {
        /// The extension without an entry.
        id: String,
        /// Its kind, which requires one.
        kind: ExtensionKind,
    },

    /// The extension is not the kind this host surface runs (the signing
    /// host only loads `auth` extensions).
    #[error("extension {id:?} is kind {kind}, not auth")]
    WrongKind {
        /// The extension that was offered.
        id: String,
        /// The kind it actually declares.
        kind: ExtensionKind,
    },

    /// The user has not granted a permission the manifest declares.
    /// Declaring is not granting: loading needs both.
    #[error("the user has not granted extension {id:?} the {permission} permission")]
    MissingGrant {
        /// The extension that was not granted.
        id: String,
        /// The declared permission the user did not grant.
        permission: Permission,
    },

    /// The guest module is larger than the host accepts.
    #[error("extension module is {size} bytes, over the {limit} byte limit")]
    ModuleTooLarge {
        /// The module's size in bytes.
        size: usize,
        /// The host's limit in bytes.
        limit: usize,
    },

    /// A header a guest returned is not acceptable on the wire (bad
    /// name/value, a hop-by-hop or framing header, a case-insensitive
    /// duplicate, or too many headers).
    #[error("extension returned an unacceptable header: {0}")]
    InvalidHeader(String),

    /// The `entry` path escapes the extension folder.
    #[error("extension entry {0:?} must be a relative path inside the extension folder")]
    InvalidEntry(String),

    /// The extension tried to use a capability it did not declare.
    #[error("extension {id:?} does not declare the {permission} permission")]
    MissingPermission {
        /// The extension that lacked the permission.
        id: String,
        /// The permission that was required.
        permission: Permission,
    },

    /// Reading a manifest or module from disk failed.
    #[error("cannot read {path}: {source}")]
    Io {
        /// The path that could not be read.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// The guest module is not valid WASM, imports something other than
    /// `env.get_variable`, or does not export the required ABI.
    #[error("invalid extension module: {0}")]
    InvalidModule(String),

    /// The guest trapped (including running out of fuel), or returned data
    /// the host could not accept.
    #[error("extension guest failed: {0}")]
    Guest(String),

    /// JSON crossing the host/guest boundary did not match the contract.
    #[error("invalid extension JSON: {0}")]
    Json(String),

    /// A marketplace store definition is malformed (bad id, name, or
    /// URL; a non-HTTPS URL outside localhost; embedded credentials).
    #[error("invalid extension store: {0}")]
    InvalidStore(String),

    /// A store with this id (or the same URL) is already registered.
    #[error("extension store {0:?} is already registered")]
    DuplicateStore(String),

    /// No store with this id is registered.
    #[error("extension store {0:?} is not registered")]
    StoreNotFound(String),

    /// The official store cannot be removed, renamed, or repointed;
    /// it can only be disabled.
    #[error("the official extension store cannot be removed or modified")]
    OfficialStoreProtected,

    /// A marketplace catalog failed validation (duplicate ids or
    /// versions, empty version list, bad fields).
    #[error("invalid extension catalog: {0}")]
    InvalidCatalog(String),

    /// The catalog has no extension with this id.
    #[error("extension {0:?} is not in the catalog")]
    CatalogExtensionNotFound(String),

    /// The catalog entry has no release with this version.
    #[error("extension {id:?} has no version {version} in the catalog")]
    VersionNotFound {
        /// The extension that was looked up.
        id: String,
        /// The version that was asked for, in display form.
        version: String,
    },

    /// The requested release was yanked by the store and must not be
    /// installed (a yanked release already installed keeps running).
    #[error("extension {id:?} version {version} was yanked and cannot be installed")]
    VersionYanked {
        /// The extension that was looked up.
        id: String,
        /// The yanked version, in display form.
        version: String,
    },

    /// A checksum field is not a SHA-256 hex digest, or a downloaded
    /// archive's digest does not match the catalog.
    #[error("invalid or mismatched checksum for extension {id:?}: {reason}")]
    ChecksumInvalid {
        /// The extension whose checksum failed.
        id: String,
        /// Why it failed, without echoing the digest itself.
        reason: String,
    },

    /// A signature field is malformed, or a release that requires a
    /// signature (official store, verified publisher, automatic
    /// update) does not carry one.
    #[error("invalid or missing signature for extension {id:?}: {reason}")]
    SignatureInvalid {
        /// The extension whose signature failed.
        id: String,
        /// Why it failed, without echoing the signature itself.
        reason: String,
    },

    /// Installing (or updating) needs the user to approve permissions
    /// first; these were not approved. Declaring is not granting.
    #[error("installing extension {id:?} needs approval for: {permissions}")]
    PermissionNotApproved {
        /// The extension awaiting approval.
        id: String,
        /// The unapproved permissions, comma-separated.
        permissions: String,
    },

    /// An extension with this id is already installed.
    #[error("extension {0:?} is already installed")]
    AlreadyInstalled(String),

    /// No installed extension with this id.
    #[error("extension {0:?} is not installed")]
    NotInstalled(String),

    /// Built-in extensions ship with the application: they can be
    /// disabled, never uninstalled.
    #[error("built-in extension {0:?} cannot be uninstalled")]
    BuiltinCannotUninstall(String),

    /// Rollback was asked for but no previous version is recorded
    /// (or it is no longer offered by the store).
    #[error("extension {0:?} has no previous version to roll back to")]
    NoRollbackVersion(String),

    /// An automatic update was refused because the user pinned the
    /// extension to a version.
    #[error("extension {id:?} is pinned to version {version}")]
    PinnedVersion {
        /// The pinned extension.
        id: String,
        /// The pinned version, in display form.
        version: String,
    },
}

/// Convenience alias for results from this crate.
pub type Result<T> = std::result::Result<T, ExtensionError>;
