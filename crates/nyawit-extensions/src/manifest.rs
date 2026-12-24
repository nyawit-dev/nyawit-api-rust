//! The `extension.toml` manifest: what an extension is, which host API it
//! targets, and which permissions it asks for. The field set follows
//! `docs/EXTENSION-STANDARD.md` section 4.
//!
//! ```toml
//! id = "nyawit.example-auth"
//! name = "Example Auth"
//! version = "0.1.0"
//! api-version = "0.1.0"
//! kind = "auth"
//! description = "Tanda tangan request contoh."
//! author = "Nyawit Dev"
//! license = "MIT"
//! permissions = ["auth.sign", "variables.read"]
//! entry = "example_auth.wasm"
//! ```
//!
//! `api_version` is accepted as an alias of `api-version` (the spelling
//! early manifests used); serialisation always writes `api-version`.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ExtensionError, Result};
use crate::permission::Permission;

/// The extension API version this host implements. Manifests declare the
/// version they were written against in `api-version`; see
/// [`api_version_compatible`] for the acceptance rule.
pub const HOST_API_VERSION: &str = "0.1.0";

/// What sort of extension this is: exactly the `kind` vocabulary of
/// `docs/EXTENSION-STANDARD.md` section 2. The kind decides which payload
/// the host expects (data for themes/icons/snippets, a WASM guest for the
/// code kinds) and which permissions may be declared at all (see
/// [`ExtensionKind::allowed_permissions`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtensionKind {
    /// A colour theme (data only, no permissions).
    Theme,
    /// An icon pack (data only, no permissions).
    Icons,
    /// A snippet/template pack (data only, no permissions). The singular
    /// `snippet` spelling of early manifests is accepted as an alias.
    #[serde(alias = "snippet")]
    Snippets,
    /// A `{{name}}` dynamic-variable function (WASM guest).
    DynamicVariable,
    /// A request-signing guest module (`sign_request` WASM export).
    Auth,
    /// Request/response transformation and validation (WASM guest).
    Transform,
    /// Imports a foreign file format into a collection (WASM guest).
    Importer,
    /// Exports a collection to a foreign file format (WASM guest).
    Exporter,
    /// Generates code for a request (WASM guest, no permissions).
    Codegen,
    /// Talks to an outside service (WASM guest).
    Integration,
    /// Contributes a panel/tab/dialog/menu (WASM guest). The early
    /// `panel` spelling is accepted as an alias.
    #[serde(alias = "panel")]
    Ui,
    /// A new send protocol or mock handler (WASM guest).
    Protocol,
    /// Custom UI component styles/variants (WASM guest or data).
    Component,
}

impl ExtensionKind {
    /// Every kind, in the standard's table order.
    pub const ALL: [ExtensionKind; 13] = [
        ExtensionKind::Theme,
        ExtensionKind::Icons,
        ExtensionKind::Snippets,
        ExtensionKind::DynamicVariable,
        ExtensionKind::Auth,
        ExtensionKind::Transform,
        ExtensionKind::Importer,
        ExtensionKind::Exporter,
        ExtensionKind::Codegen,
        ExtensionKind::Integration,
        ExtensionKind::Ui,
        ExtensionKind::Protocol,
        ExtensionKind::Component,
    ];

    /// The manifest spelling of this kind.
    pub fn as_str(self) -> &'static str {
        match self {
            ExtensionKind::Theme => "theme",
            ExtensionKind::Icons => "icons",
            ExtensionKind::Snippets => "snippets",
            ExtensionKind::DynamicVariable => "dynamic-variable",
            ExtensionKind::Auth => "auth",
            ExtensionKind::Transform => "transform",
            ExtensionKind::Importer => "importer",
            ExtensionKind::Exporter => "exporter",
            ExtensionKind::Codegen => "codegen",
            ExtensionKind::Integration => "integration",
            ExtensionKind::Ui => "ui",
            ExtensionKind::Protocol => "protocol",
            ExtensionKind::Component => "component",
        }
    }

    /// Whether this kind ships code and must therefore declare an
    /// `entry` `.wasm` file. Data kinds (theme/icons/snippets) and
    /// `component` (code or data) may omit it.
    pub fn requires_entry(self) -> bool {
        !matches!(
            self,
            ExtensionKind::Theme
                | ExtensionKind::Icons
                | ExtensionKind::Snippets
                | ExtensionKind::Component
        )
    }

    /// The kind-permission matrix of the standard (section 2 "izin khas",
    /// plus `variables.read` where a guest plausibly reads non-secret
    /// variables): a manifest declaring a permission outside its kind's
    /// row is rejected, so a theme can never ask for `network` and an
    /// auth guest can never ask for `collections.write`.
    pub fn allowed_permissions(self) -> &'static [Permission] {
        match self {
            ExtensionKind::Theme
            | ExtensionKind::Icons
            | ExtensionKind::Snippets
            | ExtensionKind::Codegen => &[],
            ExtensionKind::DynamicVariable => &[Permission::VariablesRead],
            ExtensionKind::Auth => &[Permission::AuthSign, Permission::VariablesRead],
            ExtensionKind::Transform | ExtensionKind::Exporter => {
                &[Permission::CollectionsRead, Permission::VariablesRead]
            }
            ExtensionKind::Importer => &[Permission::CollectionsWrite, Permission::VariablesRead],
            ExtensionKind::Integration => &[
                Permission::Network,
                Permission::CollectionsRead,
                Permission::VariablesRead,
            ],
            ExtensionKind::Ui => &[Permission::UiPanel, Permission::VariablesRead],
            ExtensionKind::Protocol => &[Permission::Network, Permission::VariablesRead],
            ExtensionKind::Component => &[Permission::UiComponent],
        }
    }

    /// Permissions a manifest of this kind must declare: without them the
    /// extension cannot do the one thing its kind exists for.
    pub fn required_permissions(self) -> &'static [Permission] {
        match self {
            ExtensionKind::Auth => &[Permission::AuthSign],
            ExtensionKind::Ui => &[Permission::UiPanel],
            ExtensionKind::Component => &[Permission::UiComponent],
            ExtensionKind::Integration | ExtensionKind::Protocol => &[Permission::Network],
            _ => &[],
        }
    }
}

impl std::fmt::Display for ExtensionKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A parsed, validated `extension.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Unique id, `publisher.nama-ekstensi` (further dot segments are
    /// allowed, e.g. `dev.nyawit.theme-hutan`).
    pub id: String,
    /// Human-readable name shown in the UI.
    pub name: String,
    /// The extension's own version, `major.minor.patch`.
    pub version: String,
    /// The host API version the extension was written against, spelled
    /// `api-version` in the manifest (`api_version` accepted as alias).
    #[serde(rename = "api-version", alias = "api_version")]
    pub api_version: String,
    /// What sort of extension this is.
    pub kind: ExtensionKind,
    /// One-line description for the UI, as in the standard's example
    /// manifest. An empty one is rejected.
    pub description: String,
    /// Who made it (publisher display name).
    pub author: String,
    /// SPDX license identifier, e.g. `MIT` or `GPL-3.0-or-later`
    /// (expressions joined with `AND`/`OR` are accepted).
    pub license: String,
    /// Capabilities the extension asks for. Anything not listed is
    /// denied; duplicates and permissions outside the kind's row of the
    /// matrix are rejected.
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// Entry file inside the extension folder (the `.wasm` module for
    /// code kinds). Required for code kinds, optional for data kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
}

impl Manifest {
    /// Parse and validate a manifest from TOML text.
    pub fn from_toml(text: &str) -> Result<Self> {
        let manifest: Manifest =
            toml::from_str(text).map_err(|e| ExtensionError::ManifestParse(e.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Read, parse, and validate the manifest at `path`. The read
    /// is bounded: a manifest is a small declaration, and health
    /// checks read one per installed extension, so a planted
    /// multi-gigabyte `extension.toml` must not be loaded whole
    /// just to be refused.
    pub fn from_path(path: &Path) -> Result<Self> {
        use std::io::Read as _;
        const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|source| ExtensionError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(ExtensionError::ManifestParse(format!(
                "extension.toml is larger than {MAX_MANIFEST_BYTES} bytes"
            )));
        }
        let text = String::from_utf8(bytes).map_err(|error| {
            ExtensionError::ManifestParse(format!("extension.toml is not UTF-8: {error}"))
        })?;
        Self::from_toml(&text)
    }

    /// Check every field against the manifest rules. Called by the parsers;
    /// public so programmatically built manifests (built-ins) go through the
    /// same gate.
    pub fn validate(&self) -> Result<()> {
        if !valid_extension_id(&self.id) {
            return Err(ExtensionError::InvalidId(self.id.clone()));
        }
        if self.name.trim().is_empty() {
            return Err(ExtensionError::EmptyName);
        }
        if self.description.trim().is_empty() {
            return Err(ExtensionError::EmptyDescription);
        }
        if self.author.trim().is_empty() {
            return Err(ExtensionError::EmptyAuthor);
        }
        if !valid_license(&self.license) {
            return Err(ExtensionError::InvalidLicense(self.license.clone()));
        }
        parse_version("version", &self.version)?;
        let api = parse_version("api-version", &self.api_version)?;
        if !api_version_compatible(api) {
            return Err(ExtensionError::UnsupportedApiVersion {
                found: self.api_version.clone(),
                supported: HOST_API_VERSION,
            });
        }
        let mut seen: Vec<Permission> = Vec::new();
        for permission in &self.permissions {
            if seen.contains(permission) {
                return Err(ExtensionError::DuplicatePermission(*permission));
            }
            seen.push(*permission);
            if !self.kind.allowed_permissions().contains(permission) {
                return Err(ExtensionError::PermissionNotAllowed {
                    kind: self.kind,
                    permission: *permission,
                });
            }
        }
        for required in self.kind.required_permissions() {
            self.require_permission(*required)?;
        }
        match (&self.entry, self.kind.requires_entry()) {
            (None, true) => {
                return Err(ExtensionError::MissingEntry {
                    id: self.id.clone(),
                    kind: self.kind,
                });
            }
            (Some(entry), _) if !valid_entry_path(entry) => {
                return Err(ExtensionError::InvalidEntry(entry.clone()));
            }
            (Some(entry), true) if !entry.ends_with(".wasm") => {
                return Err(ExtensionError::InvalidEntry(entry.clone()));
            }
            _ => {}
        }
        Ok(())
    }

    /// Whether the manifest declares `permission`.
    pub fn has_permission(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }

    /// `Ok` when the manifest declares `permission`, otherwise
    /// [`ExtensionError::MissingPermission`].
    pub fn require_permission(&self, permission: Permission) -> Result<()> {
        if self.has_permission(permission) {
            Ok(())
        } else {
            Err(ExtensionError::MissingPermission {
                id: self.id.clone(),
                permission,
            })
        }
    }

    /// The entry file resolved inside `directory`, when one is declared.
    pub fn entry_path(&self, directory: &Path) -> Option<PathBuf> {
        self.entry.as_ref().map(|entry| directory.join(entry))
    }
}

/// A valid extension id is at least two dot-separated segments; each segment
/// is lowercase ASCII letters/digits with interior hyphens, starting and
/// ending with a letter or digit (`nyawit.example-auth`).
pub fn valid_extension_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 128 {
        return false;
    }
    let segments: Vec<&str> = id.split('.').collect();
    segments.len() >= 2
        && segments.iter().all(|segment| {
            !segment.is_empty()
                && segment.len() <= 63
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && segment.bytes().next().is_some_and(|b| b != b'-')
                && segment.bytes().last().is_some_and(|b| b != b'-')
        })
}

/// An SPDX license identifier or `AND`/`OR` expression of them: tokens of
/// ASCII letters, digits, `.`, `-`, `+`, and `:` (the `LicenseRef-`
/// prefix), never empty and never a bare operator.
pub fn valid_license(license: &str) -> bool {
    let tokens: Vec<&str> = license.split_whitespace().collect();
    if tokens.is_empty() || tokens.len().is_multiple_of(2) {
        return false;
    }
    tokens.iter().enumerate().all(|(index, token)| {
        if index % 2 == 1 {
            matches!(*token, "AND" | "OR")
        } else {
            !matches!(*token, "AND" | "OR")
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b':'))
                && token
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphanumeric())
        }
    })
}

/// Parse `major.minor.patch` (digits only, no pre-release suffixes yet).
pub fn parse_version(field: &'static str, value: &str) -> Result<(u64, u64, u64)> {
    let invalid = || ExtensionError::InvalidVersion {
        field,
        value: value.to_owned(),
    };
    let mut parts = value.split('.');
    let mut next = || -> Result<u64> {
        let part = parts.next().ok_or_else(invalid)?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        part.parse().map_err(|_| invalid())
    };
    let version = (next()?, next()?, next()?);
    if parts.next().is_some() {
        return Err(invalid());
    }
    Ok(version)
}

/// Whether an extension written against `api` can run on this host.
///
/// While the API is `0.x`, the minor version is the breaking boundary, so an
/// extension must target exactly the host's `0.minor` (any patch). From
/// `1.0.0` on, same-major extensions at or below the host minor are accepted.
pub fn api_version_compatible(api: (u64, u64, u64)) -> bool {
    let host = parse_version("api-version", HOST_API_VERSION).expect("host API version is valid");
    if api.0 != host.0 {
        return false;
    }
    if host.0 == 0 {
        api.1 == host.1
    } else {
        api.1 <= host.1
    }
}

fn valid_entry_path(entry: &str) -> bool {
    let path = Path::new(entry);
    !entry.is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}
