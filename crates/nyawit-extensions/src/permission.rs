//! The permission vocabulary an extension manifest can declare.
//!
//! Permissions are opt-in: anything not listed in `extension.toml` is denied.
//! The WASM host enforces the two permissions it mediates directly
//! ([`Permission::AuthSign`] gates loading an auth guest at all, and
//! [`Permission::VariablesRead`] gates the `env.get_variable` import); the
//! rest are enforced by the application surfaces that consume them.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// One capability an extension may ask for, spelled in the manifest exactly
/// as [`Permission::as_str`] returns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Permission {
    /// Read collections, folders, and requests.
    #[serde(rename = "collections.read")]
    CollectionsRead,
    /// Create or modify collections, folders, and requests.
    #[serde(rename = "collections.write")]
    CollectionsWrite,
    /// Make outbound network requests of its own.
    #[serde(rename = "network")]
    Network,
    /// Read non-secret environment variables. Secret variables are never
    /// exposed to extensions, with or without this permission.
    #[serde(rename = "variables.read")]
    VariablesRead,
    /// Contribute a panel/screen to the application UI.
    #[serde(rename = "ui.panel")]
    UiPanel,
    /// Contribute a reusable UI component.
    #[serde(rename = "ui.component")]
    UiComponent,
    /// Contribute a custom settings screen/section.
    #[serde(rename = "ui.settings")]
    UiSettings,
    /// Open a separate host-managed window.
    #[serde(rename = "ui.window")]
    UiWindow,
    /// Sign outgoing requests (the WASM `sign_request` guest export).
    #[serde(rename = "auth.sign")]
    AuthSign,
}

impl Permission {
    /// Every permission, in declaration order.
    pub const ALL: [Permission; 9] = [
        Permission::CollectionsRead,
        Permission::CollectionsWrite,
        Permission::Network,
        Permission::VariablesRead,
        Permission::UiPanel,
        Permission::UiComponent,
        Permission::UiSettings,
        Permission::UiWindow,
        Permission::AuthSign,
    ];

    /// The manifest spelling of this permission.
    pub fn as_str(self) -> &'static str {
        match self {
            Permission::CollectionsRead => "collections.read",
            Permission::CollectionsWrite => "collections.write",
            Permission::Network => "network",
            Permission::VariablesRead => "variables.read",
            Permission::UiPanel => "ui.panel",
            Permission::UiComponent => "ui.component",
            Permission::UiSettings => "ui.settings",
            Permission::UiWindow => "ui.window",
            Permission::AuthSign => "auth.sign",
        }
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Returned when a string is not a known permission spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownPermission(pub String);

impl fmt::Display for UnknownPermission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown permission {:?}", self.0)
    }
}

impl std::error::Error for UnknownPermission {}

impl FromStr for Permission {
    type Err = UnknownPermission;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Permission::ALL
            .into_iter()
            .find(|permission| permission.as_str() == s)
            .ok_or_else(|| UnknownPermission(s.to_owned()))
    }
}
