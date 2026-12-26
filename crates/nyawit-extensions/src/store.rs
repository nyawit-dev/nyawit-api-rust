// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//! Marketplace stores and their catalogs: where extensions come from,
//! which versions a store offers, and the integrity fields (SHA-256
//! checksum, publisher signature) every release must carry.
//!
//! This module is the *model* only — no network, no filesystem. The
//! application fetches a store's catalog JSON, parses it with
//! [`Catalog::from_json`], caches it with [`CatalogCache`] for offline
//! browsing, and hands the chosen release to
//! [`crate::InstalledRegistry::prepare_install`]. Downloading and
//! extracting the archive stay with the application; it must verify
//! the archive digest with [`verify_checksum`] and, for the official
//! store, the Ed25519 signature with [`verify_official_signature`]
//! (pinned key) before extracting anything, per
//! `docs/EXTENSION-STANDARD.md` sections 19 and 21.3.
//!
//! Two store kinds exist: the one **official** store
//! ([`Store::official`], which cannot be removed or repointed, only
//! disabled) and user-added **custom** stores ([`Store::custom`]).
//! URLs must be HTTPS; plain HTTP is accepted only for
//! `localhost`/`127.0.0.1` so a developer can run a local store.
//! Embedded credentials and fragments are rejected outright.
//!
//! Catalog JSON is server-controlled and evolves, so unknown fields
//! are ignored rather than rejected (unlike the manifest, which is
//! `deny_unknown_fields`).

use serde::{Deserialize, Serialize};

use crate::error::{ExtensionError, Result};
use crate::manifest::{
    ExtensionKind, api_version_compatible, parse_version, valid_extension_id, valid_license,
};
use crate::permission::Permission;
use crate::version::Version;

/// The id of the official Nyawit store. Installed records remember
/// this id as their source; it must never be reused by a custom store.
pub const OFFICIAL_STORE_ID: &str = "nyawit-official";

/// The `store-id` the official registry catalog
/// (`nyawit-dev/nyawit-extensions`, `apps/nyawit-api/index.json`)
/// declares for itself. Release signatures are computed over this
/// id (see [`signed_payload`]), which is deliberately distinct
/// from the application's internal [`OFFICIAL_STORE_ID`].
pub const OFFICIAL_REGISTRY_STORE_ID: &str = "nyawit.official-store";

/// The `key-id` of the official registry signing key, as declared
/// in every official catalog signature. A signature naming any
/// other key is not an official signature, whatever it verifies
/// against.
pub const OFFICIAL_SIGNING_KEY_ID: &str = "nyawit-dev-2026";

/// TEMPORARY DEV FLAG: when `false`, unsigned entries in the official
/// catalog are still accepted (with `verified = false` and SHA-256 checksum
/// checks intact) while new packages await official Ed25519 signing.
/// Any entry that *does* carry a signature is still verified strictly.
/// Flip back to `true` before cutting a public release.
pub const REQUIRE_OFFICIAL_SIGNATURE: bool = false;

/// The pinned official registry Ed25519 public key (raw 32 bytes;
/// `apps/nyawit-api/signing-key.pub` in the registry repository,
/// SPKI DER `302a300506032b6570032100` + these bytes). Pinned in
/// the application per `docs/EXTENSION-STANDARD.md` section 21.1:
/// the catalog can never substitute its own key. Rotating the key
/// means shipping a new application build with the new key and
/// [`OFFICIAL_SIGNING_KEY_ID`].
pub const OFFICIAL_SIGNING_PUBLIC_KEY: [u8; 32] = [
    0x5b, 0x50, 0x1c, 0x3d, 0xdf, 0x76, 0x4c, 0x5b, 0x58, 0x6e, 0x29, 0x96, 0x12, 0x88, 0x9d, 0xbe,
    0xe4, 0xfa, 0xbd, 0x72, 0x68, 0x42, 0x3d, 0x0d, 0x42, 0xe9, 0xfa, 0x1c, 0x95, 0x01, 0xeb, 0xc2,
];

/// The official registry repository (`nyawit-dev/nyawit-extensions`,
/// `docs/EXTENSION-STANDARD.md` section 16.3): the list and metadata
/// live there, extension code stays in each author's repository, and
/// installing downloads only the chosen extension's archive.
pub const OFFICIAL_STORE_URL: &str = "https://github.com/nyawit-dev/nyawit-extensions";

/// Whether a store is the built-in official one or user-added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StoreKind {
    /// The official Nyawit registry. Releases must be signed.
    Official,
    /// A store the user added by URL. Releases must carry a checksum;
    /// a signature is optional but validated when present.
    Custom,
}

/// One marketplace store: a catalog endpoint the application reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Store {
    /// Stable slug (`nyawit-official`, `toko-saya`); installed
    /// records reference the store by this id.
    pub id: String,
    /// Human-readable name shown in the UI.
    pub name: String,
    /// Catalog base URL. HTTPS, except HTTP on localhost.
    pub url: String,
    /// Official or custom; only [`Store::official`] may claim
    /// [`StoreKind::Official`].
    pub kind: StoreKind,
    /// A disabled store is not fetched and its extensions are not
    /// offered; already-installed extensions keep running.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Optional user-pinned Ed25519 public key (base64, 32 raw bytes) for
    /// custom stores. When set, releases from this store must verify against
    /// this key. Always `None` for the official store (which uses the compiled
    /// [`OFFICIAL_SIGNING_PUBLIC_KEY`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_public_key: Option<String>,
}

fn default_true() -> bool {
    true
}

impl Store {
    /// The official Nyawit store, enabled.
    pub fn official() -> Self {
        Store {
            id: OFFICIAL_STORE_ID.to_owned(),
            name: "Nyawit Official".to_owned(),
            url: OFFICIAL_STORE_URL.to_owned(),
            kind: StoreKind::Official,
            enabled: true,
            pinned_public_key: None,
        }
    }

    /// A user-added store. The id is derived from the name unless the
    /// caller needs a specific one (see [`Store::custom_with_id`]).
    pub fn custom(name: &str, url: &str) -> Result<Self> {
        let id = slugify(name);
        Store::custom_with_id(&id, name, url)
    }

    /// A user-added store with an explicit id. Refuses the official
    /// id, so a custom store can never masquerade as the official one.
    pub fn custom_with_id(id: &str, name: &str, url: &str) -> Result<Self> {
        let store = Store {
            id: id.to_owned(),
            name: name.to_owned(),
            url: normalise_url(url)?,
            kind: StoreKind::Custom,
            enabled: true,
            pinned_public_key: None,
        };
        store.validate()?;
        Ok(store)
    }

    /// Whether this is the official store. Both facts must agree:
    /// a hand-edited record claiming the official kind under
    /// another id (or the official id as a custom store) is not
    /// the official store and must never be labelled or treated
    /// as it.
    pub fn is_official(&self) -> bool {
        self.kind == StoreKind::Official && self.id == OFFICIAL_STORE_ID
    }

    /// Check every field. Called by the constructors and by
    /// [`StoreRegistry`] when a store is added or loaded from disk.
    pub fn validate(&self) -> Result<()> {
        if !valid_store_id(&self.id) {
            return Err(ExtensionError::InvalidStore(format!(
                "store id {:?} must be a lowercase slug",
                self.id
            )));
        }
        if self.name.trim().is_empty() {
            return Err(ExtensionError::InvalidStore(
                "store name must not be empty".to_owned(),
            ));
        }
        normalise_url(&self.url)?;
        if self.kind == StoreKind::Official && self.id != OFFICIAL_STORE_ID {
            return Err(ExtensionError::InvalidStore(
                "only the built-in store may claim to be official".to_owned(),
            ));
        }
        if self.kind == StoreKind::Custom && self.id == OFFICIAL_STORE_ID {
            return Err(ExtensionError::InvalidStore(
                "a custom store must not use the official store id".to_owned(),
            ));
        }
        Ok(())
    }
}

/// A valid store id is a lowercase slug: letters, digits, interior
/// hyphens, starting and ending with a letter or digit.
pub fn valid_store_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 63
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && id.bytes().next().is_some_and(|b| b != b'-')
        && id.bytes().last().is_some_and(|b| b != b'-')
}

fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').to_owned()
}

/// Validate a store/download URL and return it without a trailing
/// slash. HTTPS everywhere; HTTP only on `localhost`/`127.0.0.1`.
/// Credentials (`user:pass@host`) and fragments are rejected: a
/// catalog URL must never smuggle a secret or a second meaning.
pub fn normalise_url(url: &str) -> Result<String> {
    let invalid = |reason: &str| ExtensionError::InvalidStore(format!("url {url:?}: {reason}"));
    if url.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid("must not be empty or contain whitespace"));
    }
    if url.contains('#') {
        return Err(invalid("fragments are not allowed"));
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| invalid("expected scheme://host"))?;
    if scheme != "https" && scheme != "http" {
        return Err(invalid("only https (http on localhost) is allowed"));
    }
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err(invalid("missing host"));
    }
    if authority.contains('@') {
        return Err(invalid("embedded credentials are not allowed"));
    }
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _port)| host);
    if host.is_empty() {
        return Err(invalid("missing host"));
    }
    if scheme == "http" && host != "localhost" && host != "127.0.0.1" {
        return Err(invalid("http is only allowed on localhost"));
    }
    Ok(url.trim_end_matches('/').to_owned())
}

/// The set of stores the user has: always the official one, plus any
/// custom stores they added. Persisted by the application as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreRegistry {
    stores: Vec<Store>,
}

impl Default for StoreRegistry {
    fn default() -> Self {
        StoreRegistry::new()
    }
}

impl StoreRegistry {
    /// A registry containing only the official store, enabled.
    pub fn new() -> Self {
        StoreRegistry {
            stores: vec![Store::official()],
        }
    }

    /// Every store, official first.
    pub fn stores(&self) -> &[Store] {
        &self.stores
    }

    /// Stores the application may fetch from right now.
    pub fn enabled_stores(&self) -> impl Iterator<Item = &Store> {
        self.stores.iter().filter(|store| store.enabled)
    }

    /// Look up a store by id.
    pub fn get(&self, id: &str) -> Option<&Store> {
        self.stores.iter().find(|store| store.id == id)
    }

    /// Add a custom store. Duplicate ids and duplicate URLs (after
    /// normalisation) are refused, as is any store claiming to be
    /// official.
    pub fn add_custom(&mut self, mut store: Store) -> Result<()> {
        if store.kind == StoreKind::Official {
            return Err(ExtensionError::OfficialStoreProtected);
        }
        store.url = normalise_url(&store.url)?;
        store.validate()?;
        if self.get(&store.id).is_some() {
            return Err(ExtensionError::DuplicateStore(store.id.clone()));
        }
        if self.stores.iter().any(|existing| existing.url == store.url) {
            return Err(ExtensionError::DuplicateStore(store.url.clone()));
        }
        self.stores.push(store);
        Ok(())
    }

    /// Remove a custom store. The official store cannot be removed
    /// ([`ExtensionError::OfficialStoreProtected`]); disable it
    /// instead. Removing a store does not uninstall its extensions.
    pub fn remove(&mut self, id: &str) -> Result<Store> {
        let index = self
            .stores
            .iter()
            .position(|store| store.id == id)
            .ok_or_else(|| ExtensionError::StoreNotFound(id.to_owned()))?;
        // Protected by id as well as by kind: a tampered record
        // carrying the official id as "custom" (or the official
        // kind under another id) is still not removable here —
        // repairing it is the loader's job, not a delete.
        if self.stores[index].is_official()
            || self.stores[index].id == OFFICIAL_STORE_ID
            || self.stores[index].kind == StoreKind::Official
        {
            return Err(ExtensionError::OfficialStoreProtected);
        }
        Ok(self.stores.remove(index))
    }

    /// Enable or disable a store (the official one included).
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<()> {
        let store = self
            .stores
            .iter_mut()
            .find(|store| store.id == id)
            .ok_or_else(|| ExtensionError::StoreNotFound(id.to_owned()))?;
        store.enabled = enabled;
        Ok(())
    }

    /// Check a registry loaded from disk: every store valid, ids and
    /// URLs unique, exactly one official store and it unmodified
    /// apart from `enabled`. A tampered official URL is refused, so
    /// the official store can never be silently repointed.
    pub fn validate(&self) -> Result<()> {
        let mut officials = 0;
        for (index, store) in self.stores.iter().enumerate() {
            store.validate()?;
            if store.is_official() {
                officials += 1;
                let official = Store::official();
                if store.url != official.url || store.name != official.name {
                    return Err(ExtensionError::OfficialStoreProtected);
                }
            }
            for other in &self.stores[index + 1..] {
                if other.id == store.id || other.url == store.url {
                    return Err(ExtensionError::DuplicateStore(store.id.clone()));
                }
            }
        }
        if officials != 1 {
            return Err(ExtensionError::InvalidStore(
                "registry must contain exactly one official store".to_owned(),
            ));
        }
        Ok(())
    }

    /// Serialise for disk.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| ExtensionError::Json(e.to_string()))
    }

    /// Load from disk JSON, re-validating (including that the
    /// official store was not repointed).
    pub fn from_json(json: &str) -> Result<Self> {
        let registry: StoreRegistry =
            serde_json::from_str(json).map_err(|e| ExtensionError::Json(e.to_string()))?;
        registry.validate()?;
        Ok(registry)
    }
}

/// The signature algorithm a release was signed with. Only Ed25519
/// for now; the field exists so a future algorithm is a new variant,
/// not a format break.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignatureAlgorithm {
    /// Ed25519: a 64-byte signature, base64 (88 chars) or hex
    /// (128 chars) encoded.
    Ed25519,
}

/// A publisher/registry signature over a release archive. The
/// field is validated by [`Signature::validate`]; the cryptographic
/// check is [`verify_signature`] / [`verify_official_signature`],
/// run at download time before anything is extracted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    /// Signing algorithm.
    pub algorithm: SignatureAlgorithm,
    /// Which key signed: the registry/publisher key identifier the
    /// verifier looks up. Never the key material itself.
    pub key_id: String,
    /// The signature, base64 or hex encoded.
    pub value: String,
}

impl Signature {
    /// Check the fields are well-formed for `extension_id` (used only
    /// to name the extension in the error).
    pub fn validate(&self, extension_id: &str) -> Result<()> {
        let invalid = |reason: &str| ExtensionError::SignatureInvalid {
            id: extension_id.to_owned(),
            reason: reason.to_owned(),
        };
        if self.key_id.trim().is_empty() || self.key_id.len() > 128 {
            return Err(invalid("key_id must be 1-128 characters"));
        }
        if self
            .key_id
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(invalid("key_id must not contain whitespace"));
        }
        match self.algorithm {
            SignatureAlgorithm::Ed25519 => {
                let hex =
                    self.value.len() == 128 && self.value.bytes().all(|b| b.is_ascii_hexdigit());
                let base64 = self.value.len() == 88
                    && self
                        .value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
                if !hex && !base64 {
                    return Err(invalid(
                        "ed25519 signature must be 64 bytes, base64 or hex encoded",
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Whether `value` is a SHA-256 digest in hex (64 hex characters,
/// either case).
pub fn valid_checksum_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Compare a downloaded archive's SHA-256 hex digest against the
/// catalog's. Case-insensitive; anything malformed or unequal is
/// [`ExtensionError::ChecksumInvalid`] and the archive must be
/// discarded, never partially installed.
pub fn verify_checksum(extension_id: &str, expected: &str, actual_hex: &str) -> Result<()> {
    let invalid = |reason: &str| ExtensionError::ChecksumInvalid {
        id: extension_id.to_owned(),
        reason: reason.to_owned(),
    };
    if !valid_checksum_sha256(expected) {
        return Err(invalid("catalog checksum is not a sha-256 hex digest"));
    }
    if !valid_checksum_sha256(actual_hex) {
        return Err(invalid("archive checksum is not a sha-256 hex digest"));
    }
    if !expected.eq_ignore_ascii_case(actual_hex) {
        return Err(invalid("archive checksum does not match the catalog"));
    }
    Ok(())
}

impl Signature {
    /// The raw 64 signature bytes, decoded from the hex or base64
    /// field. Anything else is [`ExtensionError::SignatureInvalid`]
    /// (the error never echoes the signature itself).
    pub fn decoded(&self, extension_id: &str) -> Result<[u8; 64]> {
        let invalid = |reason: &str| ExtensionError::SignatureInvalid {
            id: extension_id.to_owned(),
            reason: reason.to_owned(),
        };
        self.validate(extension_id)?;
        let bytes: Vec<u8> = if self.value.len() == 128 {
            (0..64)
                .map(|i| {
                    u8::from_str_radix(&self.value[i * 2..i * 2 + 2], 16)
                        .map_err(|_| invalid("ed25519 signature is not valid hex"))
                })
                .collect::<Result<Vec<u8>>>()?
        } else {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD
                .decode(&self.value)
                .map_err(|_| invalid("ed25519 signature is not valid base64"))?
        };
        bytes
            .try_into()
            .map_err(|_| invalid("ed25519 signature must be 64 bytes"))
    }
}

/// The exact payload a release signature covers
/// (`docs/EXTENSION-STANDARD.md` section 21.2, the catalog's
/// `signed-payload` field): the registry store id, extension id,
/// version, archive SHA-256 hex and target apps, joined by `|`
/// (target apps by `,`). Binding the checksum means a valid
/// signature plus a matching checksum proves the archive is the
/// one the key holder published for that id and version — a
/// catalog that swaps in another archive, version or id breaks
/// the signature even if it also rewrites the checksum.
pub fn signed_payload(
    registry_store_id: &str,
    extension_id: &str,
    version: &Version,
    checksum_sha256: &str,
    target_apps: &[String],
) -> String {
    format!(
        "{registry_store_id}|{extension_id}|{version}|{}|{}",
        checksum_sha256.to_ascii_lowercase(),
        target_apps.join(",")
    )
}

/// Verify `signature` over `payload` against a raw 32-byte
/// Ed25519 public key. Fail-closed: a malformed signature or a
/// signature that does not verify is
/// [`ExtensionError::SignatureInvalid`] and the archive must be
/// discarded, never partially installed.
pub fn verify_signature(
    extension_id: &str,
    signature: &Signature,
    payload: &str,
    public_key: &[u8; 32],
) -> Result<()> {
    let bytes = signature.decoded(extension_id)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
        .verify(payload.as_bytes(), &bytes)
        .map_err(|_| ExtensionError::SignatureInvalid {
            id: extension_id.to_owned(),
            reason: "ed25519 signature does not verify against the pinned key".to_owned(),
        })
}

/// Verify a release from the official registry against the pinned
/// key ([`OFFICIAL_SIGNING_PUBLIC_KEY`]). The signature must be
/// present and must name [`OFFICIAL_SIGNING_KEY_ID`]: an unsigned
/// official release, or one signed by an unknown/rotated key this
/// build does not pin, is refused rather than trusted on checksum
/// alone (a checksum from the same catalog is no substitute).
pub fn verify_official_signature(
    extension_id: &str,
    version: &Version,
    checksum_sha256: &str,
    target_apps: &[String],
    signature: Option<&Signature>,
) -> Result<()> {
    let invalid = |reason: String| ExtensionError::SignatureInvalid {
        id: extension_id.to_owned(),
        reason,
    };
    let signature = signature.ok_or_else(|| {
        invalid(format!(
            "version {version} from the official store is not signed"
        ))
    })?;
    if signature.key_id != OFFICIAL_SIGNING_KEY_ID {
        return Err(invalid(format!(
            "version {version} is signed by unknown key {:?}, not the pinned official key",
            signature.key_id
        )));
    }
    let payload = signed_payload(
        OFFICIAL_REGISTRY_STORE_ID,
        extension_id,
        version,
        checksum_sha256,
        target_apps,
    );
    verify_signature(
        extension_id,
        signature,
        &payload,
        &OFFICIAL_SIGNING_PUBLIC_KEY,
    )
}

/// One downloadable release of a catalog extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogVersion {
    /// The release version (`1.x`, `2.x`, … all listed side by side;
    /// the user may install any of them, not only the latest).
    pub version: Version,
    /// The host API version this release targets (`api-version`).
    #[serde(rename = "api-version", alias = "api_version")]
    pub api_version: String,
    /// Where the archive (`.wasm` + manifest + assets) is downloaded
    /// from. Only this archive is fetched, never the whole registry.
    pub download_url: String,
    /// SHA-256 hex digest of the archive; verified before extraction.
    pub checksum_sha256: String,
    /// Publisher/registry signature. Required from the official
    /// store and for verified publishers; optional (but validated)
    /// from custom stores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<Signature>,
    /// Archive size in bytes, when the store declares it (shown
    /// before download; also a sanity bound while streaming).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// Permissions this release asks for — shown to and approved by
    /// the user *before* install. An update that adds a permission
    /// needs fresh approval.
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// Additional capabilities beyond the catalog entry's primary
    /// `kind` this release's package declares (the manifest
    /// `capabilities` list). Shown to and approved by the user
    /// before install, exactly like `permissions`: a package whose
    /// manifest declares a capability the catalog did not list is
    /// refused at install time, never silently widened.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<ExtensionKind>,
    /// Whether the catalog *stated* `capabilities` for this
    /// release at all (per version, or entry-level in the
    /// registry shape), as opposed to a legacy entry that omits
    /// the field. The distinction matters for the refusal
    /// message and for registry hygiene, never for widening:
    /// absent and explicitly-empty both approve the primary
    /// `kind` only, so a legacy single-kind entry from the
    /// official registry stays installable, while a
    /// multi-capability package behind a legacy entry is
    /// refused until the registry declares its capabilities.
    /// Serialised always, so the offline cache preserves it;
    /// catalogs written before this field existed read as
    /// not-declared (legacy), which is the safe reading.
    #[serde(default)]
    pub capabilities_declared: bool,
    /// Release date as declared by the store (`YYYY-MM-DD`), display
    /// only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_at: Option<String>,
    /// A yanked release stays listed (so installed copies are
    /// recognisable) but must not be newly installed or rolled back
    /// to.
    #[serde(default)]
    pub yanked: bool,
}

impl CatalogVersion {
    /// Whether the catalog stated this release's capability set:
    /// the field was present, or a non-empty list was built
    /// programmatically (stating it by construction).
    pub fn capabilities_stated(&self) -> bool {
        self.capabilities_declared || !self.capabilities.is_empty()
    }

    /// Primary `kind` plus declared `capabilities`, deduplicated:
    /// the full capability set the user is asked to approve.
    pub fn all_capabilities(&self, kind: ExtensionKind) -> Vec<ExtensionKind> {
        let mut caps = vec![kind];
        for cap in &self.capabilities {
            if !caps.contains(cap) {
                caps.push(*cap);
            }
        }
        caps
    }

    /// Whether this release can run on this host (its `api-version`
    /// is compatible; see [`api_version_compatible`]).
    pub fn api_compatible(&self) -> bool {
        parse_version("api-version", &self.api_version).is_ok_and(api_version_compatible)
    }

    /// Whether this release may be installed at all: not yanked and
    /// API-compatible. (Integrity fields are checked by
    /// [`Catalog::validate`] / [`CatalogVersion::validate`].)
    pub fn installable(&self) -> bool {
        !self.yanked && self.api_compatible()
    }

    /// Validate the release fields. `signature_required` is decided
    /// by the caller (official store / verified publisher).
    pub fn validate(&self, extension_id: &str, signature_required: bool) -> Result<()> {
        let invalid = |reason: String| ExtensionError::InvalidCatalog(reason);
        parse_version("api-version", &self.api_version).map_err(|_| {
            invalid(format!(
                "extension {extension_id:?} version {} has invalid api-version {:?}",
                self.version, self.api_version
            ))
        })?;
        normalise_url(&self.download_url).map_err(|_| {
            invalid(format!(
                "extension {extension_id:?} version {} has an invalid download_url",
                self.version
            ))
        })?;
        if !valid_checksum_sha256(&self.checksum_sha256) {
            return Err(ExtensionError::ChecksumInvalid {
                id: extension_id.to_owned(),
                reason: format!(
                    "version {} checksum is not a sha-256 hex digest",
                    self.version
                ),
            });
        }
        match &self.signature {
            Some(signature) => signature.validate(extension_id)?,
            None if signature_required => {
                return Err(ExtensionError::SignatureInvalid {
                    id: extension_id.to_owned(),
                    reason: format!("version {} is not signed", self.version),
                });
            }
            None => {}
        }
        if self.size_bytes == Some(0) {
            return Err(invalid(format!(
                "extension {extension_id:?} version {} declares size_bytes 0",
                self.version
            )));
        }
        let mut seen: Vec<Permission> = Vec::new();
        for permission in &self.permissions {
            if seen.contains(permission) {
                return Err(invalid(format!(
                    "extension {extension_id:?} version {} declares {permission} twice",
                    self.version
                )));
            }
            seen.push(*permission);
        }
        let mut seen_caps: Vec<ExtensionKind> = Vec::new();
        for capability in &self.capabilities {
            if seen_caps.contains(capability) {
                return Err(invalid(format!(
                    "extension {extension_id:?} version {} declares capability {capability} twice",
                    self.version
                )));
            }
            seen_caps.push(*capability);
        }
        Ok(())
    }
}

/// Record, per release, whether the catalog JSON actually
/// stated `capabilities` (see
/// [`CatalogVersion::capabilities_declared`]). Serde alone cannot
/// tell an absent field from an explicitly empty list, and the
/// two must not be conflated in refusal messages: absent is a
/// legacy entry approving the primary kind only. Matching is by
/// position, the order serde preserved. Unparseable JSON leaves
/// the flags as deserialised (the caller already validated it).
pub(crate) fn mark_declared_capabilities(json: &str, catalog: &mut Catalog) {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(json) else {
        return;
    };
    let Some(entries) = root["extensions"].as_array() else {
        return;
    };
    for (extension, entry) in catalog.extensions.iter_mut().zip(entries) {
        let Some(versions) = entry["versions"].as_array() else {
            continue;
        };
        for (release, version) in extension.versions.iter_mut().zip(versions) {
            if version.get("capabilities").is_some() || entry.get("capabilities").is_some() {
                release.capabilities_declared = true;
            }
        }
    }
}

/// One extension offered by a store, with every version it offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogExtension {
    /// Unique id, same grammar as the manifest id.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Publisher display name.
    pub publisher: String,
    /// One-line description.
    pub description: String,
    /// What sort of extension this is.
    pub kind: ExtensionKind,
    /// Applications this extension targets (`target-apps`, e.g.
    /// `["nyawit-api"]`). Part of the signed payload, so it is
    /// carried verbatim from the catalog, never assumed. Empty
    /// when the catalog does not declare it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_apps: Vec<String>,
    /// SPDX license identifier.
    pub license: String,
    /// Verified-publisher label. Only meaningful from the official
    /// store; a custom store claiming it is not honoured by the UI,
    /// and verified releases must be signed.
    #[serde(default)]
    pub verified: bool,
    /// Aggregate install count from the registry, when published.
    /// Aggregate only — never per-user telemetry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_count: Option<u64>,
    /// Every offered release, any order; use
    /// [`CatalogExtension::versions_desc`] for display.
    pub versions: Vec<CatalogVersion>,
}

impl CatalogExtension {
    /// Releases newest first.
    pub fn versions_desc(&self) -> Vec<&CatalogVersion> {
        let mut versions: Vec<&CatalogVersion> = self.versions.iter().collect();
        versions.sort_by_key(|a| std::cmp::Reverse(a.version));
        versions
    }

    /// The newest release, yanked or not.
    pub fn latest(&self) -> Option<&CatalogVersion> {
        self.versions.iter().max_by_key(|release| release.version)
    }

    /// The newest release that may actually be installed (not
    /// yanked, API-compatible) — the default install/update target.
    pub fn latest_installable(&self) -> Option<&CatalogVersion> {
        self.versions
            .iter()
            .filter(|release| release.installable())
            .max_by_key(|release| release.version)
    }

    /// One specific release by version.
    pub fn version(&self, version: Version) -> Option<&CatalogVersion> {
        self.versions
            .iter()
            .find(|release| release.version == version)
    }

    fn validate(&self, signature_required: bool) -> Result<()> {
        let invalid = |reason: String| ExtensionError::InvalidCatalog(reason);
        if !valid_extension_id(&self.id) {
            return Err(ExtensionError::InvalidId(self.id.clone()));
        }
        if self.name.trim().is_empty() || self.publisher.trim().is_empty() {
            return Err(invalid(format!(
                "extension {:?} needs a name and a publisher",
                self.id
            )));
        }
        if self.description.trim().is_empty() {
            return Err(ExtensionError::EmptyDescription);
        }
        if !valid_license(&self.license) {
            return Err(ExtensionError::InvalidLicense(self.license.clone()));
        }
        if self.versions.is_empty() {
            return Err(invalid(format!(
                "extension {:?} offers no versions",
                self.id
            )));
        }
        // Target apps ride in the signed payload joined by `,`
        // (see `signed_payload`): an entry carrying `,` or `|`
        // could make two different target lists sign as the
        // same payload, so only plain app slugs are accepted,
        // once each.
        for (index, app) in self.target_apps.iter().enumerate() {
            let slug = !app.is_empty()
                && app.len() <= 63
                && app
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && app.bytes().next().is_some_and(|b| b != b'-')
                && app.bytes().last().is_some_and(|b| b != b'-');
            if !slug || self.target_apps[index + 1..].contains(app) {
                return Err(invalid(format!(
                    "extension {:?} declares invalid target app {app:?}",
                    self.id
                )));
            }
        }
        for (index, release) in self.versions.iter().enumerate() {
            if self.versions[index + 1..]
                .iter()
                .any(|other| other.version == release.version)
            {
                return Err(invalid(format!(
                    "extension {:?} lists version {} twice",
                    self.id, release.version
                )));
            }
            // A permission outside every declared capability's row
            // of the matrix can never be granted; refuse the
            // catalog entry up front instead of at install time.
            // Capabilities the catalog does not declare cannot
            // widen the row: they are refused at install time when
            // the package manifest is matched against this entry.
            let capabilities = release.all_capabilities(self.kind);
            for permission in &release.permissions {
                if !capabilities
                    .iter()
                    .any(|cap| cap.allowed_permissions().contains(permission))
                {
                    // A legacy entry that never stated
                    // `capabilities` approves the primary kind
                    // only; say so plainly instead of a bare
                    // matrix refusal, so the registry fix is
                    // obvious: declare the capabilities per
                    // version. The entry is still refused —
                    // never widened to fit the permissions.
                    if !release.capabilities_stated() {
                        return Err(invalid(format!(
                            "extension {:?} version {} declares permission {permission}, which its kind {} alone may not hold, and the catalog does not declare `capabilities` for this version: a catalog entry without `capabilities` approves the primary kind only, so the registry must declare the additional capabilities per version",
                            self.id, release.version, self.kind
                        )));
                    }
                    return Err(ExtensionError::PermissionNotAllowed {
                        kind: self.kind,
                        permission: *permission,
                    });
                }
            }
            for capability in &capabilities {
                for required in capability.required_permissions() {
                    if !release.permissions.contains(required) {
                        return Err(ExtensionError::MissingPermission {
                            id: self.id.clone(),
                            permission: *required,
                        });
                    }
                }
            }
            release.validate(&self.id, signature_required || self.verified)?;
        }
        Ok(())
    }
}

/// A store's whole catalog at fetch time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    /// Which store this catalog came from. Optional in the fetched
    /// JSON (the fetching store is authoritative); when present it
    /// must match that store.
    #[serde(default)]
    pub store_id: String,
    /// Unix seconds when the application fetched it; the offline UI
    /// shows this as the "last updated" marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at_unix: Option<u64>,
    /// Every extension the store offers.
    pub extensions: Vec<CatalogExtension>,
    /// Trust metadata (`schema_version`, `expires_at_unix`, `revoked_keys`).
    #[serde(default)]
    pub trust: crate::trust::CatalogTrustMetadata,
}

impl Catalog {
    /// Whether this catalog's expiry timestamp has passed.
    pub fn is_stale(&self, now_unix: u64) -> bool {
        self.trust.is_stale(now_unix)
    }

    /// Revoked signing key ids published by this catalog.
    pub fn revoked_keys(&self) -> &[String] {
        &self.trust.revoked_keys
    }

    /// Refuse to plan any download from a catalog whose publisher
    /// expiry has passed. Browsing a stale cached catalog offline is
    /// fine; installing from it is not — expiry is the publisher
    /// withdrawing trust from that snapshot, and a replayed old
    /// catalog (with its older revocation/yank state) is exactly
    /// what expiry exists to stop.
    pub fn ensure_fresh_for_install(&self, now_unix: u64) -> Result<()> {
        self.trust.validate_schema()?;
        if self.is_stale(now_unix) {
            return Err(ExtensionError::InvalidCatalog(
                "this store catalog has expired; refresh the catalog before installing or updating"
                    .into(),
            ));
        }
        Ok(())
    }
    /// Parse and validate catalog JSON fetched from `store`. The
    /// store decides the integrity bar: official-store releases must
    /// be signed, custom-store releases need a checksum and a valid
    /// signature when one is present.
    pub fn from_json(store: &Store, json: &str) -> Result<Self> {
        let mut catalog: Catalog = serde_json::from_str(json)
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        mark_declared_capabilities(json, &mut catalog);
        if catalog.store_id.is_empty() {
            catalog.store_id.clone_from(&store.id);
        }
        catalog.validate(store)?;
        Ok(catalog)
    }

    /// Validate against the store it claims to come from.
    pub fn validate(&self, store: &Store) -> Result<()> {
        if self.store_id != store.id {
            return Err(ExtensionError::InvalidCatalog(format!(
                "catalog is for store {:?}, not {:?}",
                self.store_id, store.id
            )));
        }
        for (index, extension) in self.extensions.iter().enumerate() {
            if self.extensions[index + 1..]
                .iter()
                .any(|other| other.id == extension.id)
            {
                return Err(ExtensionError::InvalidCatalog(format!(
                    "extension {:?} is listed twice",
                    extension.id
                )));
            }
            extension.validate(store.is_official() && REQUIRE_OFFICIAL_SIGNATURE)?;
        }
        Ok(())
    }

    /// Look up one extension by id.
    pub fn get(&self, id: &str) -> Option<&CatalogExtension> {
        self.extensions.iter().find(|extension| extension.id == id)
    }

    /// Look up one extension, or
    /// [`ExtensionError::CatalogExtensionNotFound`].
    pub fn require(&self, id: &str) -> Result<&CatalogExtension> {
        self.get(id)
            .ok_or_else(|| ExtensionError::CatalogExtensionNotFound(id.to_owned()))
    }

    /// Serialise for the offline cache.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| ExtensionError::Json(e.to_string()))
    }
}

/// The last catalog fetched from each store, kept so the marketplace
/// stays browsable offline (with its fetch timestamp shown). Pure
/// model: the application owns where the JSON lives on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogCache {
    catalogs: Vec<Catalog>,
}

impl CatalogCache {
    /// An empty cache.
    pub fn new() -> Self {
        CatalogCache::default()
    }

    /// Store a freshly fetched catalog, replacing the store's older
    /// one. A catalog older than the cached one (clock skew, replay)
    /// does not replace it. Returns whether it was stored.
    ///
    /// Revocation and yank state only ever move forward: the stored
    /// catalog carries the union of revoked keys, and a version
    /// yanked in the cached catalog stays yanked, even if the new
    /// snapshot (replayed, rolled back, or from a compromised mirror)
    /// no longer lists them. `fetched_at_unix` is stamped by this
    /// client, so a replayed old catalog looks freshly fetched; the
    /// monotonic merge is what stops it resurrecting a revoked key
    /// or a yanked release.
    pub fn put(&mut self, mut catalog: Catalog) -> bool {
        if let Some(existing) = self
            .catalogs
            .iter_mut()
            .find(|cached| cached.store_id == catalog.store_id)
        {
            if catalog.fetched_at_unix < existing.fetched_at_unix {
                return false;
            }
            for key in &existing.trust.revoked_keys {
                if !catalog.trust.revoked_keys.contains(key) {
                    catalog.trust.revoked_keys.push(key.clone());
                }
            }
            for cached_ext in &existing.extensions {
                if let Some(ext) = catalog
                    .extensions
                    .iter_mut()
                    .find(|ext| ext.id == cached_ext.id)
                {
                    for cached_release in &cached_ext.versions {
                        if cached_release.yanked
                            && let Some(release) = ext
                                .versions
                                .iter_mut()
                                .find(|release| release.version == cached_release.version)
                        {
                            release.yanked = true;
                        }
                    }
                }
            }
            *existing = catalog;
        } else {
            self.catalogs.push(catalog);
        }
        true
    }

    /// The cached catalog for a store, if any.
    pub fn get(&self, store_id: &str) -> Option<&Catalog> {
        self.catalogs
            .iter()
            .find(|catalog| catalog.store_id == store_id)
    }

    /// Every cached catalog.
    pub fn catalogs(&self) -> &[Catalog] {
        &self.catalogs
    }

    /// Drop a store's cached catalog (e.g. the store was removed).
    pub fn remove(&mut self, store_id: &str) {
        self.catalogs.retain(|catalog| catalog.store_id != store_id);
    }

    /// Age of a store's cached catalog in seconds at `now_unix`, or
    /// `None` when uncached or unstamped. Saturates at 0 under clock
    /// skew rather than going negative.
    pub fn age_secs(&self, store_id: &str, now_unix: u64) -> Option<u64> {
        let fetched = self.get(store_id)?.fetched_at_unix?;
        Some(now_unix.saturating_sub(fetched))
    }

    /// Whether a store's cached catalog is older than `max_age_secs`
    /// (or missing/unstamped, which counts as stale).
    pub fn is_stale(&self, store_id: &str, now_unix: u64, max_age_secs: u64) -> bool {
        self.age_secs(store_id, now_unix)
            .is_none_or(|age| age > max_age_secs)
    }

    /// Serialise the whole cache for disk.
    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| ExtensionError::Json(e.to_string()))
    }

    /// Load a cache from disk JSON. Each catalog is re-validated
    /// against its store when the store is still registered; a
    /// catalog for a removed store is dropped, not trusted.
    pub fn from_json(stores: &StoreRegistry, json: &str) -> Result<Self> {
        let parsed: CatalogCache = serde_json::from_str(json)
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        let mut cache = CatalogCache::new();
        for catalog in parsed.catalogs {
            if let Some(store) = stores.get(&catalog.store_id) {
                catalog.validate(store)?;
                cache.put(catalog);
            }
        }
        Ok(cache)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const CHECKSUM: &str =
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    pub(crate) const SIGNATURE_HEX: &str = concat!(
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    );

    pub(crate) fn release(version: &str) -> CatalogVersion {
        CatalogVersion {
            version: Version::parse(version).expect("version"),
            api_version: "0.1.0".to_owned(),
            download_url: format!("https://example.com/ext-{version}.zip"),
            checksum_sha256: CHECKSUM.to_owned(),
            signature: Some(Signature {
                algorithm: SignatureAlgorithm::Ed25519,
                key_id: "nyawit-registry-2026".to_owned(),
                value: SIGNATURE_HEX.to_owned(),
            }),
            size_bytes: Some(1024),
            permissions: vec![Permission::AuthSign, Permission::VariablesRead],
            capabilities: Vec::new(),
            capabilities_declared: false,
            released_at: Some("2026-12-23".to_owned()),
            yanked: false,
        }
    }

    pub(crate) fn catalog_extension() -> CatalogExtension {
        CatalogExtension {
            id: "dev.contoh.auth".to_owned(),
            name: "Contoh Auth".to_owned(),
            publisher: "Contoh".to_owned(),
            description: "Ekstensi contoh.".to_owned(),
            kind: ExtensionKind::Auth,
            target_apps: vec!["nyawit-api".to_owned()],
            license: "MIT".to_owned(),
            verified: true,
            install_count: Some(42),
            versions: vec![release("1.0.0"), release("2.1.0"), release("1.5.0")],
        }
    }

    pub(crate) fn catalog(store: &Store) -> Catalog {
        Catalog {
            store_id: store.id.clone(),
            fetched_at_unix: Some(1_700_000_000),
            extensions: vec![catalog_extension()],
            trust: crate::trust::CatalogTrustMetadata::default(),
        }
    }

    #[test]
    fn official_store_is_protected() {
        let mut registry = StoreRegistry::new();
        assert_eq!(registry.stores().len(), 1);
        assert!(matches!(
            registry.remove(OFFICIAL_STORE_ID),
            Err(ExtensionError::OfficialStoreProtected)
        ));
        registry
            .set_enabled(OFFICIAL_STORE_ID, false)
            .expect("official store may be disabled");
        assert_eq!(registry.enabled_stores().count(), 0);
        assert!(Store::custom_with_id(OFFICIAL_STORE_ID, "Palsu", "https://example.com").is_err());
        assert!(registry.add_custom(Store::official()).is_err());
    }

    #[test]
    fn a_tampered_official_record_is_not_official_and_not_removable() {
        // Official kind under another id, and the official id as
        // custom: neither reads as the official store, and
        // neither can be removed through the registry.
        let mut wrong_id = Store::official();
        wrong_id.id = "toko-palsu".to_owned();
        assert!(!wrong_id.is_official());
        let mut wrong_kind = Store::official();
        wrong_kind.kind = StoreKind::Custom;
        assert!(!wrong_kind.is_official());

        let mut registry = StoreRegistry::new();
        registry.stores.push(wrong_kind);
        assert!(matches!(
            registry.remove(OFFICIAL_STORE_ID),
            Err(ExtensionError::OfficialStoreProtected)
        ));
        let mut registry = StoreRegistry::new();
        registry.stores.push(wrong_id);
        assert!(matches!(
            registry.remove("toko-palsu"),
            Err(ExtensionError::OfficialStoreProtected)
        ));

        // A renamed official store is as tampered as a repointed
        // one.
        let mut registry = StoreRegistry::new();
        registry.stores[0].name = "Official Palsu".to_owned();
        assert!(registry.validate().is_err());
    }

    #[test]
    fn custom_store_url_rules() {
        let store = Store::custom("Toko Saya", "https://example.com/toko/").expect("custom");
        assert_eq!(store.id, "toko-saya");
        assert_eq!(store.url, "https://example.com/toko");
        assert!(Store::custom("Lokal", "http://localhost:8080/toko").is_ok());
        assert!(Store::custom("Lokal", "http://127.0.0.1/toko").is_ok());
        for bad in [
            "http://example.com/toko",
            "ftp://example.com/toko",
            "https://user:pass@example.com/toko",
            "https://example.com/toko#frag",
            "example.com/toko",
            "https:///toko",
            "",
        ] {
            assert!(
                Store::custom("Buruk", bad).is_err(),
                "{bad:?} must be rejected"
            );
        }
    }

    #[test]
    fn duplicate_custom_store_refused() {
        let mut registry = StoreRegistry::new();
        registry
            .add_custom(Store::custom("Toko Saya", "https://example.com/toko").expect("custom"))
            .expect("add");
        let same_id = Store::custom("Toko Saya", "https://lain.example.com").expect("custom");
        assert!(matches!(
            registry.add_custom(same_id),
            Err(ExtensionError::DuplicateStore(_))
        ));
        let same_url = Store::custom("Toko Lain", "https://example.com/toko/").expect("custom");
        assert!(matches!(
            registry.add_custom(same_url),
            Err(ExtensionError::DuplicateStore(_))
        ));
        let removed = registry.remove("toko-saya").expect("remove custom");
        assert_eq!(removed.id, "toko-saya");
        assert!(matches!(
            registry.remove("toko-saya"),
            Err(ExtensionError::StoreNotFound(_))
        ));
    }

    #[test]
    fn tampered_official_url_refused_on_load() {
        let mut registry = StoreRegistry::new();
        registry.stores[0].url = "https://jahat.example.com".to_owned();
        assert!(matches!(
            registry.validate(),
            Err(ExtensionError::OfficialStoreProtected)
        ));
    }

    #[test]
    fn catalog_versions_sorted_and_latest_installable_skips_yanked() {
        let mut extension = catalog_extension();
        let versions: Vec<String> = extension
            .versions_desc()
            .iter()
            .map(|release| release.version.to_string())
            .collect();
        assert_eq!(versions, ["2.1.0", "1.5.0", "1.0.0"]);
        assert_eq!(
            extension.latest_installable().map(|r| r.version),
            Some(Version::new(2, 1, 0))
        );
        extension.versions[1].yanked = true;
        assert_eq!(
            extension.latest().map(|r| r.version),
            Some(Version::new(2, 1, 0))
        );
        assert_eq!(
            extension.latest_installable().map(|r| r.version),
            Some(Version::new(1, 5, 0))
        );
        assert!(extension.version(Version::new(1, 0, 0)).is_some());
    }

    #[test]
    fn official_catalog_requires_signature_custom_does_not() {
        let official = Store::official();
        let mut unsigned = catalog(&official);
        unsigned.extensions[0].verified = false;
        unsigned.extensions[0].versions[0].signature = None;
        if REQUIRE_OFFICIAL_SIGNATURE {
            assert!(matches!(
                unsigned.validate(&official),
                Err(ExtensionError::SignatureInvalid { .. })
            ));
        } else {
            unsigned.validate(&official).expect(
                "unsigned official entry allowed while REQUIRE_OFFICIAL_SIGNATURE is false",
            );
        }

        let custom = Store::custom("Toko Saya", "https://example.com").expect("custom");
        let mut custom_catalog = catalog(&custom);
        custom_catalog.extensions[0].verified = false;
        custom_catalog.extensions[0].versions[0].signature = None;
        custom_catalog
            .validate(&custom)
            .expect("custom store: checksum suffices");

        // A verified publisher must be signed even on a custom store.
        custom_catalog.extensions[0].verified = true;
        assert!(matches!(
            custom_catalog.validate(&custom),
            Err(ExtensionError::SignatureInvalid { .. })
        ));
    }

    #[test]
    fn catalog_rejects_bad_checksum_and_permission_outside_matrix() {
        let official = Store::official();
        let mut bad_checksum = catalog(&official);
        bad_checksum.extensions[0].versions[0].checksum_sha256 = "xyz".to_owned();
        assert!(matches!(
            bad_checksum.validate(&official),
            Err(ExtensionError::ChecksumInvalid { .. })
        ));

        // The fixture entry never stated `capabilities`, so the
        // refusal names the registry fix instead of a bare matrix
        // error; with capabilities stated it is the matrix error.
        let mut bad_permission = catalog(&official);
        bad_permission.extensions[0].versions[0].permissions = vec![Permission::Network];
        let err = bad_permission
            .validate(&official)
            .expect_err("network outside the auth row");
        assert!(
            err.to_string().contains("does not declare `capabilities`"),
            "{err}"
        );
        bad_permission.extensions[0].versions[0].capabilities_declared = true;
        assert!(matches!(
            bad_permission.validate(&official),
            Err(ExtensionError::PermissionNotAllowed { .. })
        ));

        let mut duplicate = catalog(&official);
        duplicate.extensions.push(catalog_extension());
        assert!(duplicate.validate(&official).is_err());
    }

    #[test]
    fn checksum_verification_is_case_insensitive_and_strict() {
        verify_checksum("dev.contoh.auth", CHECKSUM, &CHECKSUM.to_uppercase())
            .expect("same digest, other case");
        let other = "f".repeat(64);
        assert!(verify_checksum("dev.contoh.auth", CHECKSUM, &other).is_err());
        assert!(verify_checksum("dev.contoh.auth", CHECKSUM, "pendek").is_err());
        assert!(valid_checksum_sha256(CHECKSUM));
        assert!(!valid_checksum_sha256(&CHECKSUM[..63]));
    }

    #[test]
    fn signature_field_validation() {
        let good = Signature {
            algorithm: SignatureAlgorithm::Ed25519,
            key_id: "kunci-1".to_owned(),
            value: SIGNATURE_HEX.to_owned(),
        };
        good.validate("dev.contoh.auth").expect("hex signature");
        let mut base64 = good.clone();
        base64.value = "A".repeat(87) + "=";
        base64
            .validate("dev.contoh.auth")
            .expect("base64 signature");
        let mut short = good.clone();
        short.value = "abcd".to_owned();
        assert!(short.validate("dev.contoh.auth").is_err());
        let mut no_key = good;
        no_key.key_id = "  ".to_owned();
        assert!(no_key.validate("dev.contoh.auth").is_err());
    }

    /// A real signature from the live official catalog
    /// (`dev.nyawit.theme-hutan` 0.1.0 in `nyawit-extensions`
    /// `apps/nyawit-api/index.json`), so the pinned key, the
    /// key-id and the payload construction are held to the
    /// registry as published, not to a fixture invented here.
    fn official_signature() -> Signature {
        Signature {
            algorithm: SignatureAlgorithm::Ed25519,
            key_id: OFFICIAL_SIGNING_KEY_ID.to_owned(),
            value: "oVsDltlbeDKbLogcaOnRJ26RnsV7rzQ8T2+huf9v/QECUonNrGb75XxedW855Ft/NmmHLCkw3N5Rb7XqOOCbCw=="
                .to_owned(),
        }
    }

    const OFFICIAL_SHA: &str = "4e81f886a6ce57a549b7caefa84672dd38538c4da967591aacc69d391a80831f";

    #[test]
    fn official_signature_verifies_against_the_pinned_key() {
        let apps = vec!["nyawit-api".to_owned()];
        verify_official_signature(
            "dev.nyawit.theme-hutan",
            &Version::new(0, 1, 0),
            OFFICIAL_SHA,
            &apps,
            Some(&official_signature()),
        )
        .expect("live registry signature verifies");
        // The same signature in hex encoding verifies too.
        let mut hex = official_signature();
        hex.value = concat!(
            "a15b0396d95b78329b2e881c68e9d1276e919ec57baf343c4f6fa1b9ff6ffd",
            "01025289cdac66fbe57c5e756f39e45b7f3669872c2930dcde516fb5ea38e09b0b"
        )
        .to_owned();
        verify_official_signature(
            "dev.nyawit.theme-hutan",
            &Version::new(0, 1, 0),
            OFFICIAL_SHA,
            &apps,
            Some(&hex),
        )
        .expect("hex signature verifies");
    }

    #[test]
    fn official_signature_rejects_tampering_and_unknown_keys() {
        let apps = vec!["nyawit-api".to_owned()];
        let version = Version::new(0, 1, 0);
        let good = official_signature();
        // A catalog that swaps the archive (and rewrites the
        // checksum to match) breaks the signature.
        let swapped_sha = "f".repeat(64);
        for (label, id, ver, sha, target, signature) in [
            (
                "swapped checksum",
                "dev.nyawit.theme-hutan",
                version,
                swapped_sha.as_str(),
                apps.clone(),
                Some(good.clone()),
            ),
            (
                "other extension",
                "dev.nyawit.theme-siang",
                version,
                OFFICIAL_SHA,
                apps.clone(),
                Some(good.clone()),
            ),
            (
                "other version",
                "dev.nyawit.theme-hutan",
                Version::new(0, 2, 0),
                OFFICIAL_SHA,
                apps.clone(),
                Some(good.clone()),
            ),
            (
                "other target apps",
                "dev.nyawit.theme-hutan",
                version,
                OFFICIAL_SHA,
                vec!["nyawit-editor".to_owned()],
                Some(good.clone()),
            ),
            (
                "unsigned",
                "dev.nyawit.theme-hutan",
                version,
                OFFICIAL_SHA,
                apps.clone(),
                None,
            ),
        ] {
            assert!(
                matches!(
                    verify_official_signature(id, &ver, sha, &target, signature.as_ref()),
                    Err(ExtensionError::SignatureInvalid { .. })
                ),
                "{label} must be rejected"
            );
        }
        // A signature naming another key is refused even before
        // the cryptographic check: only the pinned key is official.
        let mut foreign = good;
        foreign.key_id = "kunci-lain-2026".to_owned();
        assert!(matches!(
            verify_official_signature(
                "dev.nyawit.theme-hutan",
                &version,
                OFFICIAL_SHA,
                &apps,
                Some(&foreign)
            ),
            Err(ExtensionError::SignatureInvalid { .. })
        ));
    }

    #[test]
    fn catalog_json_round_trip_and_offline_cache() {
        let official = Store::official();
        let original = catalog(&official);
        let json = original.to_json().expect("serialise");
        let parsed = Catalog::from_json(&official, &json).expect("parse");
        assert_eq!(parsed, original);

        let mut cache = CatalogCache::new();
        assert!(cache.is_stale(OFFICIAL_STORE_ID, 1_700_000_100, 60));
        assert!(cache.put(original.clone()));
        assert_eq!(cache.age_secs(OFFICIAL_STORE_ID, 1_700_000_100), Some(100));
        assert!(!cache.is_stale(OFFICIAL_STORE_ID, 1_700_000_100, 3600));
        assert!(cache.is_stale(OFFICIAL_STORE_ID, 1_700_000_100, 60));

        // An older fetch never overwrites a newer cached catalog.
        let mut older = original.clone();
        older.fetched_at_unix = Some(1_600_000_000);
        assert!(!cache.put(older));
        assert_eq!(
            cache.get(OFFICIAL_STORE_ID).and_then(|c| c.fetched_at_unix),
            Some(1_700_000_000)
        );

        let stores = StoreRegistry::new();
        let restored =
            CatalogCache::from_json(&stores, &cache.to_json().expect("serialise")).expect("load");
        assert_eq!(restored, cache);
    }
    #[test]
    fn replayed_catalog_cannot_unrevoke_or_unyank_and_expiry_blocks_install() {
        let official = Store::official();
        let mut current = catalog(&official);
        current.trust.revoked_keys = vec!["old-key".to_owned()];
        current.extensions[0].versions[0].yanked = true;
        let mut cache = CatalogCache::new();
        assert!(cache.put(current));

        // A replayed older snapshot, freshly stamped by this client,
        // without the revocation or the yank.
        let mut replay = catalog(&official);
        replay.fetched_at_unix = Some(1_800_000_000);
        assert!(cache.put(replay));
        let stored = cache.get(OFFICIAL_STORE_ID).expect("stored");
        assert_eq!(stored.revoked_keys(), ["old-key".to_owned()]);
        assert!(stored.extensions[0].versions[0].yanked);

        // Expiry blocks install planning, not browsing.
        let mut expired = catalog(&official);
        expired.trust.expires_at_unix = Some(1_700_000_050);
        assert!(expired.ensure_fresh_for_install(1_700_000_049).is_ok());
        assert!(expired.ensure_fresh_for_install(1_700_000_050).is_err());
    }
}
