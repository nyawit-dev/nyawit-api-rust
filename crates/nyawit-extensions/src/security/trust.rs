//! Store & Trust v1 policy helpers (`docs/extensions/EXTENSION-STANDARD.md` §21):
//!
//! - Catalog `schema_version`, `expires_at` staleness detection, and
//!   `revoked_keys` enforcement.
//! - Release channel selection (`stable` vs `beta`; `beta` is never default).
//! - Optional Ed25519 key pinning for custom stores.
//! - Auto-update eligibility helper for custom stores matching store + publisher
//!   + non-widening permissions.

use base64::Engine as _;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

use crate::error::{ExtensionError, Result};
use crate::permission::Permission;
use crate::store::{CatalogExtension, CatalogVersion, Signature, SignatureAlgorithm};

/// Current catalog index schema version.
pub const CATALOG_SCHEMA_VERSION: u32 = 1;

/// Release channel preference for version selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReleaseChannel {
    #[default]
    Stable,
    Beta,
}

/// Trust metadata carried at the root of a Store v1 catalog index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogTrustMetadata {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revoked_keys: Vec<String>,
}

fn default_schema_version() -> u32 {
    CATALOG_SCHEMA_VERSION
}

impl Default for CatalogTrustMetadata {
    fn default() -> Self {
        Self {
            schema_version: CATALOG_SCHEMA_VERSION,
            expires_at_unix: None,
            revoked_keys: Vec::new(),
        }
    }
}

impl CatalogTrustMetadata {
    /// Reject unknown future schema versions.
    pub fn validate_schema(&self) -> Result<()> {
        if self.schema_version == 0 || self.schema_version > CATALOG_SCHEMA_VERSION {
            return Err(ExtensionError::InvalidStore(format!(
                "unsupported catalog schema version {} (max {CATALOG_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        Ok(())
    }

    /// True when the catalog's expiry timestamp has passed.
    pub fn is_stale(&self, now_unix: u64) -> bool {
        self.expires_at_unix.is_some_and(|exp| now_unix >= exp)
    }

    /// True when `key_id` appears in the catalog's key revocation list.
    pub fn is_key_revoked(&self, key_id: &str) -> bool {
        self.revoked_keys.iter().any(|k| k == key_id)
    }
}

/// Choose the highest installable release for `channel` (never returns yanked
/// releases; `Stable` skips pre-releases containing `-beta`/`-alpha`/`-rc`).
pub fn select_latest_for_channel(
    extension: &CatalogExtension,
    channel: ReleaseChannel,
) -> Option<&CatalogVersion> {
    extension.versions_desc().into_iter().find(|release| {
        if !release.installable() {
            return false;
        }
        let ver = release.version.to_string();
        let is_prerelease = ver.contains('-') || release.yanked;
        match channel {
            ReleaseChannel::Stable => !is_prerelease,
            ReleaseChannel::Beta => true,
        }
    })
}

/// Verify a release `signature` against a custom store's user-pinned Ed25519
/// public key (32 raw bytes or base64-encoded 32 bytes).
pub fn verify_pinned_custom_store_signature(
    extension_id: &str,
    payload: &[u8],
    signature: &Signature,
    pinned_public_key_b64: &str,
    revoked_keys: &[String],
) -> Result<()> {
    signature.validate(extension_id)?;
    if revoked_keys.iter().any(|k| k == &signature.key_id) {
        return Err(ExtensionError::SignatureInvalid {
            id: extension_id.to_owned(),
            reason: format!("signing key {:?} has been revoked", signature.key_id),
        });
    }
    if signature.algorithm != SignatureAlgorithm::Ed25519 {
        return Err(ExtensionError::SignatureInvalid {
            id: extension_id.to_owned(),
            reason: "unsupported signature algorithm".to_owned(),
        });
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let pub_bytes =
        b64.decode(pinned_public_key_b64.trim())
            .map_err(|e| ExtensionError::SignatureInvalid {
                id: extension_id.to_owned(),
                reason: format!("invalid pinned public key base64: {e}"),
            })?;
    if pub_bytes.len() != 32 {
        return Err(ExtensionError::SignatureInvalid {
            id: extension_id.to_owned(),
            reason: "pinned Ed25519 public key must be 32 bytes".to_owned(),
        });
    }
    let sig_bytes = if signature.value.len() == 128 {
        (0..64)
            .map(|i| u8::from_str_radix(&signature.value[i * 2..i * 2 + 2], 16))
            .collect::<std::result::Result<Vec<u8>, _>>()
            .map_err(|e| ExtensionError::SignatureInvalid {
                id: extension_id.to_owned(),
                reason: format!("invalid hex signature: {e}"),
            })?
    } else {
        b64.decode(signature.value.trim())
            .map_err(|e| ExtensionError::SignatureInvalid {
                id: extension_id.to_owned(),
                reason: format!("invalid base64 signature: {e}"),
            })?
    };
    UnparsedPublicKey::new(&ED25519, &pub_bytes)
        .verify(payload, &sig_bytes)
        .map_err(|_| ExtensionError::SignatureInvalid {
            id: extension_id.to_owned(),
            reason: "Ed25519 signature verification failed against pinned key".to_owned(),
        })
}

/// Returns `true` when an update from a custom store may auto-install:
/// same store id, same publisher, not pinned, and no newly added permissions.
pub fn custom_store_auto_update_allowed(
    installed_store_id: &str,
    candidate_store_id: &str,
    installed_publisher: &str,
    candidate_publisher: &str,
    pinned: bool,
    granted: &[Permission],
    candidate_permissions: &[Permission],
) -> bool {
    !pinned
        && installed_store_id == candidate_store_id
        && installed_publisher == candidate_publisher
        && candidate_permissions.iter().all(|p| granted.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair as _};

    #[test]
    fn trust_metadata_expiry_schema_and_revocation() {
        let meta = CatalogTrustMetadata {
            schema_version: 1,
            expires_at_unix: Some(1_000),
            revoked_keys: vec!["old-key".to_owned()],
        };
        assert!(meta.validate_schema().is_ok());
        assert!(!meta.is_stale(999));
        assert!(meta.is_stale(1_000));
        assert!(meta.is_key_revoked("old-key"));
        assert!(!meta.is_key_revoked("active-key"));

        let bad = CatalogTrustMetadata {
            schema_version: 99,
            ..Default::default()
        };
        assert!(bad.validate_schema().is_err());
    }

    #[test]
    fn pinned_custom_store_signature_verifies_and_rejects_revoked() {
        let b64 = base64::engine::general_purpose::STANDARD;
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("keygen");
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("pair");
        let pub_b64 = b64.encode(pair.public_key().as_ref());
        let payload = b"catalog-release-payload";
        let sig_b64 = b64.encode(pair.sign(payload).as_ref());
        let sig = Signature {
            algorithm: SignatureAlgorithm::Ed25519,
            key_id: "custom-2026".to_owned(),
            value: sig_b64,
        };
        verify_pinned_custom_store_signature("dev.custom.ext", payload, &sig, &pub_b64, &[])
            .expect("valid pinned signature");
        assert!(
            verify_pinned_custom_store_signature(
                "dev.custom.ext",
                payload,
                &sig,
                &pub_b64,
                &["custom-2026".to_owned()]
            )
            .is_err()
        );
    }

    #[test]
    fn custom_store_auto_update_respects_pin_publisher_and_permissions() {
        let g = [Permission::VariablesRead];
        assert!(custom_store_auto_update_allowed(
            "my-store",
            "my-store",
            "acme",
            "acme",
            false,
            &g,
            &[Permission::VariablesRead]
        ));
        assert!(!custom_store_auto_update_allowed(
            "my-store",
            "my-store",
            "acme",
            "acme",
            true,
            &g,
            &[Permission::VariablesRead]
        ));
        assert!(!custom_store_auto_update_allowed(
            "my-store",
            "other-store",
            "acme",
            "acme",
            false,
            &g,
            &[Permission::VariablesRead]
        ));
        assert!(!custom_store_auto_update_allowed(
            "my-store",
            "my-store",
            "acme",
            "acme",
            false,
            &g,
            &[Permission::VariablesRead, Permission::Network]
        ));
    }
}
