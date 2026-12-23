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
}

/// Convenience alias for results from this crate.
pub type Result<T> = std::result::Result<T, ExtensionError>;
