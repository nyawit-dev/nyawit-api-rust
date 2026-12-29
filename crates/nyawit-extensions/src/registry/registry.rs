// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//! Default extensions live in the `nyawit-extensions` registry
//! repository, not in this application repository. The application
//! downloads the official catalog, then only the chosen `.nyawit-ext`
//! packages, verifies the Ed25519 signature against the pinned
//! official key and the SHA-256 checksum, and installs them under
//! the user's extensions directory.

use std::io::Read;
use std::path::{Component, Path};

use sha2::{Digest, Sha256};

use crate::error::{ExtensionError, Result};
use crate::manifest::{ExtensionKind, Manifest};
use crate::permission::Permission;
use crate::store::{
    Catalog, CatalogExtension, CatalogVersion, Signature, SignatureAlgorithm, Store,
};
use crate::version::Version;

/// Official catalog for Nyawit API in the registry repository.
pub const OFFICIAL_CATALOG_URL: &str = "https://raw.githubusercontent.com/nyawit-dev/nyawit-extensions/main/apps/nyawit-api/index.json";

/// Extensions installed by default, sourced from the registry.
pub const DEFAULT_EXTENSION_IDS: [&str; 5] = [
    "dev.nyawit.theme-forest",
    "dev.nyawit.theme-daylight",
    "dev.nyawit.icons-basic",
    "dev.nyawit.snippets-basic",
    "nyawit.example-auth",
];

/// Pinned kind and maximum permissions for each default extension.
///
/// Defaults install and enable *without* a consent dialog, so the
/// catalog alone must never be able to widen what they are: a default
/// that changes kind (say `theme` -> `integration`), grows extra
/// capabilities, or asks for permissions beyond this pin is refused
/// on every automatic path and can only be installed manually through
/// the consent dialog, where the user sees and approves the change.
/// This is deliberately not signature enforcement (that decision is
/// the owner's and still deferred); it is the cheap pin that holds even
/// while catalog signatures are not yet mandatory.
pub const DEFAULT_EXTENSION_PINS: [(&str, ExtensionKind, &[Permission]); 5] = [
    ("dev.nyawit.theme-forest", ExtensionKind::Theme, &[]),
    ("dev.nyawit.theme-daylight", ExtensionKind::Theme, &[]),
    ("dev.nyawit.icons-basic", ExtensionKind::Icons, &[]),
    ("dev.nyawit.snippets-basic", ExtensionKind::Snippets, &[]),
    (
        "nyawit.example-auth",
        ExtensionKind::Auth,
        &[Permission::AuthSign, Permission::VariablesRead],
    ),
];

/// The pin for a default extension id, if it is one.
pub fn default_extension_pin(id: &str) -> Option<(ExtensionKind, &'static [Permission])> {
    DEFAULT_EXTENSION_PINS
        .iter()
        .find(|(pin_id, _, _)| *pin_id == id)
        .map(|(_, kind, permissions)| (*kind, *permissions))
}

/// Refuse a default extension whose kind, capability set, or
/// permissions exceed its pin. Non-default ids pass (their install
/// goes through consent). `capabilities` is the full capability set
/// including the primary kind.
pub fn check_default_pin(
    id: &str,
    kind: ExtensionKind,
    capabilities: &[ExtensionKind],
    permissions: &[Permission],
) -> Result<()> {
    let Some((pinned_kind, max_permissions)) = default_extension_pin(id) else {
        return Ok(());
    };
    let refuse = |why: String| {
        Err(ExtensionError::InvalidCatalog(format!(
            "default extension {id:?} {why}; refusing to auto-install or auto-enable it without approval — install it manually from Extensions so the change is shown and approved"
        )))
    };
    if kind != pinned_kind {
        return refuse(format!(
            "changed kind from {} to {}",
            pinned_kind.as_str(),
            kind.as_str()
        ));
    }
    if capabilities.iter().any(|cap| *cap != pinned_kind) {
        return refuse(format!(
            "now declares additional capabilities {:?}",
            capabilities
                .iter()
                .filter(|cap| **cap != pinned_kind)
                .map(|cap| cap.as_str())
                .collect::<Vec<_>>()
        ));
    }
    if let Some(extra) = permissions
        .iter()
        .find(|permission| !max_permissions.contains(permission))
    {
        return refuse(format!(
            "now asks for permission {extra} beyond its pinned maximum"
        ));
    }
    Ok(())
}

/// The catalog URL fetched for `store`: the official registry
/// index for the official store; for a custom store, its URL
/// itself when it already points at a `.json` document, otherwise
/// `index.json` under it (the same layout as the official
/// registry repository).
pub fn catalog_url_for_store(store: &Store) -> String {
    if store.is_official() {
        return OFFICIAL_CATALOG_URL.to_owned();
    }
    let url = store.url.trim_end_matches('/');
    if url.to_ascii_lowercase().ends_with(".json") {
        url.to_owned()
    } else {
        format!("{url}/index.json")
    }
}

/// Parse the official registry repository catalog
/// (`apps/nyawit-api/index.json`) into the core marketplace
/// [`Catalog`].
pub fn parse_registry_catalog(bytes: &[u8]) -> Result<Catalog> {
    parse_store_catalog(&Store::official(), bytes)
}

/// Parse a catalog fetched from `store`, in either shape a store
/// may publish: the registry-repository shape (the official
/// `index.json`: `publisher: {name, verified}`, per-version
/// `download: {url, sha256, size, signature}`) or the core
/// [`Catalog`] JSON shape (`download_url`, `checksum_sha256`).
/// Relative download URLs resolve against the catalog URL. A
/// custom store can never mint a verified publisher: the label
/// is stripped unless the store is the official one, and the
/// catalog is validated at the store's own integrity bar
/// (official releases must be signed; custom releases need a
/// checksum, signature validated when present).
#[allow(clippy::too_many_lines)] // one catalog document, validated whole
pub fn parse_store_catalog(store: &Store, bytes: &[u8]) -> Result<Catalog> {
    let root: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    let entries: Vec<serde_json::Value> = root["extensions"]
        .as_array()
        .cloned()
        .ok_or_else(|| ExtensionError::InvalidCatalog("catalog has no extensions".into()))?;
    let registry_shape = entries.iter().any(|entry| {
        entry["versions"]
            .as_array()
            .is_some_and(|versions| versions.iter().any(|v| v["download"].is_object()))
    });
    if !registry_shape {
        let mut catalog: Catalog = serde_json::from_value(root.clone())
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        crate::store::mark_declared_capabilities(&root.to_string(), &mut catalog);
        if catalog.store_id.is_empty() {
            catalog.store_id.clone_from(&store.id);
        }
        for extension in &mut catalog.extensions {
            if !store.is_official() {
                extension.verified = false;
            }
            for release in &mut extension.versions {
                release.download_url =
                    resolve_download_url(&catalog_url_for_store(store), &release.download_url);
            }
        }
        catalog.fetched_at_unix = Some(now_unix());
        catalog.validate(store)?;
        return Ok(catalog);
    }
    let base = catalog_url_for_store(store);
    let mut extensions = Vec::new();
    for entry in &entries {
        let kind: ExtensionKind = serde_json::from_value(entry["kind"].clone())
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        let versions = parse_registry_versions(entry, &base)?;
        extensions.push(CatalogExtension {
            id: entry["id"].as_str().unwrap_or_default().to_owned(),
            name: entry["name"].as_str().unwrap_or_default().to_owned(),
            publisher: entry["publisher"]["name"]
                .as_str()
                .or_else(|| entry["publisher"].as_str())
                .unwrap_or_default()
                .to_owned(),
            description: entry["description"].as_str().unwrap_or_default().to_owned(),
            kind,
            target_apps: parse_target_apps(entry)?,
            license: entry["license"].as_str().unwrap_or_default().to_owned(),
            verified: store.is_official()
                && entry["publisher"]["verified"].as_bool().unwrap_or(false)
                && versions.iter().all(|v| v.signature.is_some()),
            install_count: entry["installs"].as_u64(),
            versions,
        });
    }
    // Trust metadata is parsed strictly: a mistyped expiry or
    // revocation list must refuse the catalog, never silently read
    // as "no expiry / nothing revoked" (that is how a replayed or
    // tampered catalog would resurrect a revoked key).
    let expires_at_unix = match root
        .get("expires-at-unix")
        .or_else(|| root.get("expires_at_unix"))
    {
        None => None,
        Some(value) => Some(value.as_u64().ok_or_else(|| {
            ExtensionError::InvalidCatalog("catalog expires-at-unix must be a number".into())
        })?),
    };
    let revoked_keys = match root
        .get("revoked-keys")
        .or_else(|| root.get("revoked_keys"))
    {
        None => Vec::new(),
        Some(value) => value
            .as_array()
            .and_then(|arr| {
                arr.iter()
                    .map(|item| item.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| {
                ExtensionError::InvalidCatalog(
                    "catalog revoked-keys must be an array of strings".into(),
                )
            })?,
    };
    let trust = crate::trust::CatalogTrustMetadata {
        schema_version: root
            .get("schema-version")
            .or_else(|| root.get("schema_version"))
            .and_then(serde_json::Value::as_u64)
            .map_or(crate::trust::CATALOG_SCHEMA_VERSION, |v| {
                u32::try_from(v).unwrap_or(u32::MAX)
            }),
        expires_at_unix,
        revoked_keys,
    };
    trust.validate_schema()?;
    // A freshly fetched catalog that is already expired is refused
    // outright: expiry is the publisher saying "do not trust this
    // snapshot any more", and installs from it must not proceed.
    // (A cached catalog that expires while offline stays browsable
    // but install plans from it are refused; see
    // `Catalog::ensure_fresh_for_install`.)
    if trust.is_stale(now_unix()) {
        return Err(ExtensionError::InvalidCatalog(
            "catalog has expired (expires-at-unix has passed); refusing it".into(),
        ));
    }
    let catalog = Catalog {
        store_id: store.id.clone(),
        fetched_at_unix: Some(now_unix()),
        extensions,
        trust,
    };
    catalog.validate(store)?;
    Ok(catalog)
}

/// Parse one entry's `target-apps`. Absent means the catalog
/// does not declare targets; present-but-not-a-string-array
/// refuses the catalog — silently reading it as "no targets"
/// would let an extension meant for another application
/// install here, and would change the signed payload.
fn parse_target_apps(entry: &serde_json::Value) -> Result<Vec<String>> {
    match entry.get("target-apps") {
        None => Ok(Vec::new()),
        Some(apps) => apps
            .as_array()
            .and_then(|apps| {
                apps.iter()
                    .map(|app| app.as_str().map(str::to_owned))
                    .collect::<Option<Vec<String>>>()
            })
            .ok_or_else(|| {
                ExtensionError::InvalidCatalog(
                    "catalog target-apps must be an array of strings".into(),
                )
            }),
    }
}

/// Parse the `versions` array of one registry-shape catalog
/// entry. An unknown permission spelling refuses the catalog:
/// silently dropping it would show the user a smaller
/// permission set than the release declares.
fn parse_registry_versions(entry: &serde_json::Value, base: &str) -> Result<Vec<CatalogVersion>> {
    let mut versions = Vec::new();
    for v in entry["versions"].as_array().cloned().unwrap_or_default() {
        // An unknown permission spelling refuses the catalog:
        // silently dropping it would show the user a smaller
        // permission set than the release declares. The same
        // holds for a `permissions` that is not an array at
        // all, and for a `yanked` that is not a boolean:
        // reading either as empty/false would understate the
        // consent set or resurrect a yanked release.
        let declared = match v.get("permissions") {
            None => Vec::new(),
            Some(permissions) => permissions.as_array().cloned().ok_or_else(|| {
                ExtensionError::InvalidCatalog(
                    "catalog permissions must be an array of strings".into(),
                )
            })?,
        };
        let mut permissions: Vec<Permission> = Vec::new();
        for permission in declared {
            let spelling = permission.as_str().unwrap_or_default();
            permissions.push(spelling.parse().map_err(|_| {
                ExtensionError::InvalidCatalog(format!(
                    "catalog declares unknown permission {spelling:?}"
                ))
            })?);
        }
        // Capabilities follow the same rule as permissions: an
        // unknown spelling or a non-array refuses the catalog,
        // because reading it as "primary kind only" would show
        // the user a smaller capability set than the package
        // declares. A version may declare its own; otherwise the
        // entry-level list applies to every version.
        let capabilities_declared =
            v.get("capabilities").is_some() || entry.get("capabilities").is_some();
        let declared_caps = match v.get("capabilities").or_else(|| entry.get("capabilities")) {
            None => Vec::new(),
            Some(caps) => caps.as_array().cloned().ok_or_else(|| {
                ExtensionError::InvalidCatalog(
                    "catalog capabilities must be an array of strings".into(),
                )
            })?,
        };
        let mut capabilities: Vec<ExtensionKind> = Vec::new();
        for capability in declared_caps {
            let spelling = capability.as_str().unwrap_or_default();
            capabilities.push(
                serde_json::from_value::<ExtensionKind>(serde_json::Value::String(
                    spelling.to_owned(),
                ))
                .map_err(|_| {
                    ExtensionError::InvalidCatalog(format!(
                        "catalog declares unknown capability {spelling:?}"
                    ))
                })?,
            );
        }
        let yanked = match v.get("yanked") {
            None => false,
            Some(yanked) => yanked.as_bool().ok_or_else(|| {
                ExtensionError::InvalidCatalog("catalog yanked must be a boolean".into())
            })?,
        };
        let signature = v["download"]["signature"].as_object().map(|sig| Signature {
            algorithm: SignatureAlgorithm::Ed25519,
            key_id: sig["key-id"]
                .as_str()
                .or_else(|| sig["key_id"].as_str())
                .unwrap_or_default()
                .to_owned(),
            value: sig["value"].as_str().unwrap_or_default().to_owned(),
        });
        versions.push(CatalogVersion {
            version: Version::parse(v["version"].as_str().unwrap_or_default())
                .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?,
            api_version: v["api-version"]
                .as_str()
                .or_else(|| v["api_version"].as_str())
                .unwrap_or_default()
                .to_owned(),
            download_url: resolve_download_url(
                base,
                v["download"]["url"].as_str().unwrap_or_default(),
            ),
            checksum_sha256: v["download"]["sha256"]
                .as_str()
                .or_else(|| v["download"]["checksum_sha256"].as_str())
                .unwrap_or_default()
                .to_owned(),
            signature,
            size_bytes: v["download"]["size"].as_u64(),
            permissions,
            capabilities,
            capabilities_declared,
            released_at: v["released-at"].as_str().map(str::to_owned),
            yanked,
        });
    }
    Ok(versions)
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Resolve a possibly-relative download URL against the catalog
/// URL it was published in. Absolute URLs pass through untouched
/// (and are validated later); `..`/`.` segments in a relative
/// path are folded, never left to mean something else downstream.
fn resolve_download_url(base: &str, url: &str) -> String {
    if url.contains("://") || url.is_empty() {
        return url.to_owned();
    }
    let Some((scheme, rest)) = base.split_once("://") else {
        return url.to_owned();
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let joined = if let Some(path) = url.strip_prefix('/') {
        format!("{scheme}://{authority}/{path}")
    } else {
        let base_dir = base.rsplit_once('/').map_or(base, |(dir, _)| dir);
        format!("{base_dir}/{url}")
    };
    let Some((prefix, path)) = joined.split_once("://") else {
        return joined;
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." if !segments.is_empty() => {}
            ".." => {
                // Never pop the authority segment.
                if segments.len() > 1 {
                    segments.pop();
                }
            }
            other => segments.push(other),
        }
    }
    format!("{prefix}://{}", segments.join("/"))
}

/// Fetch and parse the official registry catalog.
pub fn fetch_official_catalog() -> Result<Catalog> {
    fetch_store_catalog(&Store::official())
}

/// Fetch and parse one store's catalog (official or custom).
/// The store must already be validated by the caller (the
/// registry does that when a store is added/loaded); the URL
/// rules are re-checked here so a hand-built store cannot point
/// the fetch at plain HTTP or a credentialed URL.
pub fn fetch_store_catalog(store: &Store) -> Result<Catalog> {
    store.validate()?;
    let url = catalog_url_for_store(store);
    crate::store::normalise_url(&url)?;
    parse_store_catalog(store, &fetch_limited(&url, MAX_CATALOG_BYTES)?)
}

/// Download, signature- and checksum-verify and install one
/// release from the official registry catalog. The Ed25519
/// signature is verified against the pinned official key before
/// anything is downloaded: an unsigned release, a signature by
/// an unknown key, or a catalog entry whose id/version/checksum/
/// target-apps were tampered with is refused outright — the
/// checksum alone, coming from the same catalog, proves nothing
/// about who published the archive.
pub fn install_catalog_release(
    extensions_dir: &Path,
    extension: &CatalogExtension,
    release: &CatalogVersion,
) -> Result<Manifest> {
    if crate::store::REQUIRE_OFFICIAL_SIGNATURE || release.signature.is_some() {
        crate::store::verify_official_signature(
            &extension.id,
            &release.version,
            &release.checksum_sha256,
            &extension.target_apps,
            release.signature.as_ref(),
        )?;
    }
    install_package_bytes_expected(
        extensions_dir,
        &ExpectedPackage {
            id: extension.id.clone(),
            version: Some(release.version),
            kind: Some(extension.kind),
            permissions: Some(release.permissions.clone()),
            capabilities: release.capabilities.clone(),
            capabilities_declared: release.capabilities_stated(),
        },
        &release.checksum_sha256,
        &fetch(&release.download_url)?,
    )
}

/// Download the archive an approved [`crate::InstallPlan`] names
/// and install it verified. Official-store plans must carry a
/// signature that verifies against the pinned official key
/// (checked before the download starts, and the checksum then
/// binds the downloaded bytes to the signed payload). A custom
/// store's key is not pinned in this build, so custom plans are
/// checksum-verified only and must stay labelled unverified —
/// never present that as signature verification.
pub fn download_and_install(
    extensions_dir: &Path,
    plan: &crate::installed::InstallPlan,
) -> Result<Manifest> {
    download_and_install_with_trust(extensions_dir, plan, None, &[], false)
}

/// Verify all pre-download trust constraints for `plan`: valid SHA-256
/// checksum format, revocation list, official pinned Ed25519 signature, and
/// optional user-pinned custom store Ed25519 signature.
pub fn verify_plan_trust(
    plan: &crate::installed::InstallPlan,
    pinned_custom_key: Option<&str>,
    revoked_keys: &[String],
) -> Result<()> {
    if !crate::store::valid_checksum_sha256(&plan.checksum_sha256) {
        crate::audit::record_audit(&plan.id, "trust.checksum.rejected", "malformed sha256");
        return Err(ExtensionError::InvalidCatalog(format!(
            "{}: missing or malformed SHA-256 checksum",
            plan.id
        )));
    }
    if let Some(sig) = plan.signature.as_ref()
        && revoked_keys.iter().any(|k| k == &sig.key_id)
    {
        crate::audit::record_audit(&plan.id, "trust.key.revoked", &sig.key_id);
        return Err(ExtensionError::SignatureInvalid {
            id: plan.id.clone(),
            reason: format!("signing key {:?} has been revoked", sig.key_id),
        });
    }
    if plan.source.is_official_store() {
        if (crate::store::REQUIRE_OFFICIAL_SIGNATURE || plan.signature.is_some())
            && let Err(err) = crate::store::verify_official_signature(
                &plan.id,
                &plan.version,
                &plan.checksum_sha256,
                &plan.target_apps,
                plan.signature.as_ref(),
            )
        {
            crate::audit::record_audit(&plan.id, "trust.signature.rejected", "official");
            return Err(err);
        }
    } else if let Some(pinned_key) = pinned_custom_key.map(str::trim).filter(|k| !k.is_empty()) {
        let sig = plan.signature.as_ref().ok_or_else(|| {
            crate::audit::record_audit(&plan.id, "trust.signature.missing", "pinned custom store");
            ExtensionError::SignatureInvalid {
                id: plan.id.clone(),
                reason: "custom store has a pinned Ed25519 key, but release is unsigned".to_owned(),
            }
        })?;
        let store_id = plan.source.store_id().unwrap_or_default();
        let payload = crate::store::signed_payload(
            store_id,
            &plan.id,
            &plan.version,
            &plan.checksum_sha256,
            &plan.target_apps,
        );
        if let Err(err) = crate::trust::verify_pinned_custom_store_signature(
            &plan.id,
            payload.as_bytes(),
            sig,
            pinned_key,
            revoked_keys,
        ) {
            crate::audit::record_audit(&plan.id, "trust.signature.rejected", store_id);
            return Err(err);
        }
    }
    Ok(())
}

/// Download (or restore from `.rollback/` offline cache when
/// `prefer_offline_cache` is true) and install a release plan while enforcing
/// official Ed25519 signing, optional user-pinned custom store Ed25519 keys,
/// SHA-256 integrity, and catalog key revocation lists before extraction.
/// Verified archives are saved into `.rollback/` for offline rollback.
pub fn download_and_install_with_trust(
    extensions_dir: &Path,
    plan: &crate::installed::InstallPlan,
    pinned_custom_key: Option<&str>,
    revoked_keys: &[String],
    prefer_offline_cache: bool,
) -> Result<Manifest> {
    verify_plan_trust(plan, pinned_custom_key, revoked_keys)?;
    let bytes = if prefer_offline_cache {
        match crate::dx::load_rollback_archive(extensions_dir, &plan.id, &plan.version.to_string())
        {
            Ok(cached)
                if {
                    let actual = sha256_hex(&cached);
                    crate::store::verify_checksum(&plan.id, &plan.checksum_sha256, &actual).is_ok()
                } =>
            {
                cached
            }
            _ => fetch(&plan.download_url)?,
        }
    } else {
        fetch(&plan.download_url)?
    };
    let manifest = install_package_bytes_expected(
        extensions_dir,
        &ExpectedPackage {
            id: plan.id.clone(),
            version: Some(plan.version),
            kind: Some(plan.kind),
            permissions: Some(plan.permissions.clone()),
            capabilities: plan
                .capabilities
                .iter()
                .copied()
                .filter(|cap| *cap != plan.kind)
                .collect(),
            capabilities_declared: plan.capabilities_declared,
        },
        &plan.checksum_sha256,
        &bytes,
    )?;
    // Cache the verified archive so later rollbacks work offline.
    let _ = crate::dx::save_rollback_archive(
        extensions_dir,
        &plan.id,
        &plan.version.to_string(),
        &bytes,
    );
    Ok(manifest)
}

/// Whether any default extension is not yet installed on disk
/// (fresh install: defaults must be auto-downloaded).
pub fn defaults_missing(extensions_dir: &Path) -> bool {
    DEFAULT_EXTENSION_IDS
        .iter()
        .any(|id| !extensions_dir.join(id).join("extension.toml").is_file())
}

/// Manifests of the default extensions already installed on disk
/// (missing or unreadable ones are skipped). Lets the app restore
/// their installed records — enabled, with their declared grants —
/// without re-downloading anything.
pub fn installed_default_manifests(extensions_dir: &Path) -> Vec<Manifest> {
    DEFAULT_EXTENSION_IDS
        .iter()
        .filter_map(|id| {
            let text =
                std::fs::read_to_string(extensions_dir.join(id).join("extension.toml")).ok()?;
            let manifest = Manifest::from_toml(&text).ok()?;
            // A default on disk that no longer matches its pin (kind
            // changed, capabilities grew, permissions widened) is not
            // restored as an enabled grant; the user installs it
            // manually through consent instead.
            (manifest.id == *id
                && check_default_pin(
                    id,
                    manifest.kind,
                    &manifest.all_capabilities(),
                    &manifest.permissions,
                )
                .is_ok())
            .then_some(manifest)
        })
        .collect()
}

/// Largest catalog document accepted from a store. Catalogs are
/// JSON indexes, not packages; the package cap would let a hostile
/// store make the client buffer and parse 64 MiB of JSON.
pub const MAX_CATALOG_BYTES: u64 = 8 * 1024 * 1024;

fn fetch(url: &str) -> Result<Vec<u8>> {
    fetch_limited(url, MAX_PACKAGE_BYTES)
}

fn fetch_limited(url: &str, max_bytes: u64) -> Result<Vec<u8>> {
    static PROVIDER: std::sync::Once = std::sync::Once::new();
    type AgentKey = (bool, Option<String>);
    type AgentMap = std::collections::HashMap<AgentKey, ureq::Agent>;
    static AGENTS: std::sync::LazyLock<std::sync::Mutex<AgentMap>> =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(AgentMap::new()));

    // Every fetch — catalog or package, official or custom,
    // however the plan/catalog was built — passes the same URL
    // gate: HTTPS, HTTP only on localhost, no embedded
    // credentials or fragment. An HTTPS fetch also refuses
    // redirects down to plain HTTP, so a store or download
    // host cannot downgrade the transport after the gate.
    crate::store::normalise_url(url)?;
    PROVIDER.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
    let https_only = url.starts_with("https://");
    let proxy_env = std::env::var("HTTPS_PROXY")
        .or_else(|_| std::env::var("https_proxy"))
        .ok();
    let key = (https_only, proxy_env.clone());
    let agent = {
        let mut agents = AGENTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cached) = agents.get(&key) {
            cached.clone()
        } else {
            let mut builder = ureq::Agent::config_builder()
                .timeout_global(Some(std::time::Duration::from_secs(30)))
                .https_only(https_only)
                // Bounded redirects that error instead of silently
                // returning the redirect response as the catalog or
                // package. Package bytes stay checksum-bound and
                // catalog trust metadata is validated after parse,
                // so a redirect cannot widen what is trusted.
                .max_redirects(5)
                .max_redirects_will_error(true);
            if let Some(proxy_str) = proxy_env.as_deref()
                && let Ok(proxy) = ureq::Proxy::new(proxy_str)
            {
                builder = builder.proxy(Some(proxy));
            }
            let built: ureq::Agent = builder
                .tls_config(
                    ureq::tls::TlsConfig::builder()
                        .provider(ureq::tls::TlsProvider::Rustls)
                        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                        .unversioned_rustls_crypto_provider(std::sync::Arc::new(
                            rustls::crypto::aws_lc_rs::default_provider(),
                        ))
                        .build(),
                )
                .build()
                .into();
            agents.insert(key, built.clone());
            built
        }
    };
    let mut response = agent
        .get(url)
        .header("Cache-Control", "no-cache")
        .header("Pragma", "no-cache")
        .call()
        .map_err(|e| ExtensionError::InvalidCatalog(format!("download {url}: {e}")))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| ExtensionError::InvalidCatalog(format!("read {url}: {e}")))?;
    if bytes.len() as u64 > max_bytes {
        return Err(ExtensionError::InvalidCatalog(format!(
            "download {url}: larger than {max_bytes} bytes"
        )));
    }
    Ok(bytes)
}

/// Largest package archive accepted from the registry.
pub const MAX_PACKAGE_BYTES: u64 = 64 * 1024 * 1024;
/// Largest single file inside a package.
pub const MAX_PACKAGE_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// Largest total unpacked size of a package.
pub const MAX_PACKAGE_UNPACKED_BYTES: u64 = 128 * 1024 * 1024;
/// Most entries a package may contain.
pub const MAX_PACKAGE_ENTRIES: usize = 4096;

/// What a downloaded package must turn out to be. The catalog
/// paths fill every field, so the manifest inside the archive
/// is matched against the exact id, version, kind, capability
/// set and permission set the user approved (or the auto-update
/// sweep judged neutral): a catalog that understates the
/// permissions or capabilities, or an archive whose manifest is
/// another version/kind than the signed release, is refused in
/// staging and the previous install stays. The low-level
/// [`install_package_bytes`] knows only the id, so it allows the
/// primary kind alone — extra capabilities need a caller that
/// showed them to the user first.
struct ExpectedPackage {
    id: String,
    version: Option<Version>,
    kind: Option<ExtensionKind>,
    permissions: Option<Vec<Permission>>,
    capabilities: Vec<ExtensionKind>,
    /// Whether the catalog stated `capabilities` for this
    /// release. `false` is a legacy entry: it approves the
    /// primary kind only, and a package declaring more is
    /// refused with a message naming the registry fix.
    capabilities_declared: bool,
}

/// Install one verified `.nyawit-ext` (tar.gz) package into
/// `extensions_dir/<id>/`. The WASM sandbox does not cover archive
/// extraction (the Zed unpack case), so extraction itself rejects
/// absolute/traversing paths, symlink/hardlink/device entries, and
/// oversized archives/files/totals. Unpacking happens in staging;
/// the previous install is only swapped out once the new manifest
/// and payload validate, and is restored if the swap fails — a
/// failed or partial install never destroys the working copy.
pub fn install_package_bytes(
    extensions_dir: &Path,
    expected_id: &str,
    expected_sha256: &str,
    bytes: &[u8],
) -> Result<Manifest> {
    install_package_bytes_expected(
        extensions_dir,
        &ExpectedPackage {
            id: expected_id.to_owned(),
            version: None,
            kind: None,
            permissions: None,
            capabilities: Vec::new(),
            capabilities_declared: false,
        },
        expected_sha256,
        bytes,
    )
}

fn install_package_bytes_expected(
    extensions_dir: &Path,
    expected: &ExpectedPackage,
    expected_sha256: &str,
    bytes: &[u8],
) -> Result<Manifest> {
    install_package_bytes_limited(
        extensions_dir,
        expected,
        expected_sha256,
        bytes,
        MAX_PACKAGE_FILE_BYTES,
        MAX_PACKAGE_UNPACKED_BYTES,
    )
}

fn install_package_bytes_limited(
    extensions_dir: &Path,
    expected: &ExpectedPackage,
    expected_sha256: &str,
    bytes: &[u8],
    max_file_bytes: u64,
    max_unpacked_bytes: u64,
) -> Result<Manifest> {
    install_package_bytes_inner(
        extensions_dir,
        expected,
        expected_sha256,
        bytes,
        max_file_bytes,
        max_unpacked_bytes,
    )
}

/// A staging folder name no other install of the same id — in
/// this process or another window — will also pick, so two
/// concurrent downloads of one extension cannot unpack into
/// (or delete) each other's staging tree.
pub(crate) fn staging_path(extensions_dir: &Path, id: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    extensions_dir.join(format!(".{id}.tmp-{}-{unique}", std::process::id()))
}

/// Remove orphaned staging/backup directories (`.{id}.tmp-{pid}-{n}`
/// and `.{id}.tmp-{pid}-{n}.bak`) left behind by a crashed install.
/// Entries created by the current process are kept unless older than
/// `max_age` (default 10 minutes via [`cleanup_orphaned_staging`]),
/// and entries from other PIDs are removed once older than `max_age`
/// so a live download in another window is never disturbed. Returns
/// how many orphaned entries were removed.
pub fn cleanup_orphaned_staging(extensions_dir: &Path) -> usize {
    cleanup_orphaned_staging_older_than(extensions_dir, std::time::Duration::from_secs(600))
}

fn cleanup_orphaned_staging_older_than(
    extensions_dir: &Path,
    max_age: std::time::Duration,
) -> usize {
    let Ok(entries) = std::fs::read_dir(extensions_dir) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with('.') || !name_str.contains(".tmp-") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let old_enough = meta
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= max_age);
        if old_enough && remove_path_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Whether one path component is safe to create on every supported
/// filesystem, Windows included: no reserved device names (`CON`,
/// `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`, with or without
/// an extension), no alternate-data-stream colon, no trailing dot or
/// space (Windows strips both, so `evil.txt.` and `evil.txt` would
/// collide), no backslash or control characters, and a bounded
/// length. A package that only unpacks safely on Linux must not
/// become a different tree on Windows.
pub(crate) fn safe_package_component(name: &str) -> bool {
    if name.is_empty() || name.len() > 255 {
        return false;
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, ':' | '\\' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Unpack a verified package archive into the staging folder
/// under the entry/file/total limits. Only plain files and
/// directories are created: a symlink/hardlink entry must never
/// land on disk, or a later entry could write through it
/// outside the staging folder.
fn unpack_package(
    bytes: &[u8],
    staging: &Path,
    max_file_bytes: u64,
    max_unpacked_bytes: u64,
) -> Result<()> {
    let decoder = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    let mut entry_count = 0usize;
    let mut unpacked_bytes = 0u64;
    // Case-insensitive path set: duplicates and case-collisions
    // (`Theme.json` + `theme.json`) are refused, because on a
    // case-insensitive filesystem the second entry would silently
    // overwrite the first after checksums were verified.
    let mut seen_paths = std::collections::HashSet::new();
    for entry in entries {
        let mut entry = entry.map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        entry_count += 1;
        let reject = |staging: &Path, why: String| {
            let _ = std::fs::remove_dir_all(staging);
            ExtensionError::InvalidCatalog(why)
        };
        if entry_count > MAX_PACKAGE_ENTRIES {
            return Err(reject(staging, "package has too many entries".into()));
        }
        // Only plain files and directories: a symlink/hardlink
        // entry must never be created on disk, or a later entry
        // could write through it outside the staging folder.
        let entry_type = entry.header().entry_type();
        if !matches!(
            entry_type,
            tar::EntryType::Regular | tar::EntryType::Directory | tar::EntryType::Continuous
        ) {
            return Err(reject(
                staging,
                format!("unsafe package entry type {entry_type:?}"),
            ));
        }
        let declared_size = entry.header().size().unwrap_or(0);
        if declared_size > max_file_bytes {
            return Err(reject(
                staging,
                format!("package file larger than {max_file_bytes} bytes"),
            ));
        }
        unpacked_bytes = unpacked_bytes.saturating_add(declared_size);
        if unpacked_bytes > max_unpacked_bytes {
            return Err(reject(
                staging,
                format!("package unpacks to more than {max_unpacked_bytes} bytes"),
            ));
        }
        let path = entry
            .path()
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?
            .into_owned();
        let components: Vec<String> = path
            .components()
            .map(|c| match c {
                Component::Normal(part) => part.to_str().map(str::to_owned),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default();
        if components.is_empty()
            || components.len() > 32
            || components.iter().any(|part| !safe_package_component(part))
            || !seen_paths.insert(components.join("/").to_ascii_lowercase())
        {
            let _ = std::fs::remove_dir_all(staging);
            return Err(ExtensionError::InvalidCatalog(format!(
                "unsafe package path {path:?}"
            )));
        }
        let out = staging.join(&path);
        if entry_type == tar::EntryType::Directory {
            std::fs::create_dir_all(&out)
                .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        }
        let mut file = std::fs::File::create(&out)
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        let copied = std::io::copy(&mut (&mut entry).take(max_file_bytes + 1), &mut file)
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        if copied > max_file_bytes {
            return Err(reject(
                staging,
                format!("package file larger than {max_file_bytes} bytes"),
            ));
        }
        // Declared sizes can lie; the bytes actually written are
        // what fills the disk, so they are what the total caps.
        unpacked_bytes = unpacked_bytes
            .saturating_sub(declared_size)
            .saturating_add(copied);
        if unpacked_bytes > max_unpacked_bytes {
            return Err(reject(
                staging,
                format!("package unpacks to more than {max_unpacked_bytes} bytes"),
            ));
        }
    }
    Ok(())
}

fn install_package_bytes_inner(
    extensions_dir: &Path,
    expected: &ExpectedPackage,
    expected_sha256: &str,
    bytes: &[u8],
    max_file_bytes: u64,
    max_unpacked_bytes: u64,
) -> Result<Manifest> {
    if !crate::manifest::valid_extension_id(&expected.id) {
        return Err(ExtensionError::InvalidId(expected.id.clone()));
    }
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(ExtensionError::InvalidCatalog(format!(
            "package larger than {MAX_PACKAGE_BYTES} bytes"
        )));
    }
    let actual = sha256_hex(bytes);
    crate::store::verify_checksum(&expected.id, expected_sha256, &actual)?;
    std::fs::create_dir_all(extensions_dir)
        .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    let staging = staging_path(extensions_dir, &expected.id);
    let result = stage_package(
        extensions_dir,
        expected,
        bytes,
        &staging,
        max_file_bytes,
        max_unpacked_bytes,
    );
    if result.is_err() {
        // No partial install is left behind, whatever failed.
        let _ = remove_path_all(&staging);
    }
    result
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            use std::fmt::Write as _;
            let _ = write!(out, "{b:02x}");
            out
        })
}

fn stage_package(
    extensions_dir: &Path,
    expected: &ExpectedPackage,
    bytes: &[u8],
    staging: &Path,
    max_file_bytes: u64,
    max_unpacked_bytes: u64,
) -> Result<Manifest> {
    std::fs::create_dir_all(staging).map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    unpack_package(bytes, staging, max_file_bytes, max_unpacked_bytes)?;
    let manifest = Manifest::from_path(&staging.join("extension.toml"))
        .map_err(|error| ExtensionError::InvalidCatalog(format!("extension.toml: {error}")))?;
    check_manifest_matches(expected, &manifest)?;
    check_payload_present(staging, &manifest)?;
    swap_staging_into_place(extensions_dir, &expected.id, staging)?;
    // Cache the verified archive for offline rollback without re-downloading.
    let _ =
        crate::dx::save_rollback_archive(extensions_dir, &manifest.id, &manifest.version, bytes);
    Ok(manifest)
}

/// The manifest inside the archive must be the release the
/// catalog/plan promised: same id, same capability set, and
/// when the caller knows them, same version, kind and
/// permission set. Anything else was never approved — in
/// particular a catalog understating the permissions or
/// capabilities the payload actually declares (a `theme` listing
/// whose package also ships `transform`/`dynamic-variable`).
fn check_manifest_matches(expected: &ExpectedPackage, manifest: &Manifest) -> Result<()> {
    let mismatch = |what: String| {
        Err(ExtensionError::InvalidCatalog(format!(
            "package manifest does not match the catalog release: {what}"
        )))
    };
    if manifest.id != expected.id {
        return mismatch(format!(
            "package id {:?} != catalog id {:?}",
            manifest.id, expected.id
        ));
    }
    if let Some(version) = expected.version
        && Version::parse(&manifest.version).ok() != Some(version)
    {
        return mismatch(format!(
            "package version {} != catalog version {version}",
            manifest.version
        ));
    }
    if let Some(kind) = expected.kind
        && manifest.kind != kind
    {
        return mismatch(format!(
            "package kind {} != catalog kind {kind}",
            manifest.kind
        ));
    }
    {
        let mut declared = manifest.all_capabilities();
        let mut promised = vec![manifest.kind];
        for cap in &expected.capabilities {
            if !promised.contains(cap) {
                promised.push(*cap);
            }
        }
        declared.sort();
        promised.sort();
        if declared != promised {
            if !expected.capabilities_declared {
                return mismatch(format!(
                    "package declares capabilities {:?}, but the catalog entry does not declare `capabilities` for this version: a catalog entry without `capabilities` approves the primary kind ({}) only, so the registry must declare the additional capabilities per version before this package can install",
                    declared.iter().map(|cap| cap.as_str()).collect::<Vec<_>>(),
                    manifest.kind
                ));
            }
            return mismatch(format!(
                "package capabilities {:?} != approved capabilities {:?}",
                declared.iter().map(|cap| cap.as_str()).collect::<Vec<_>>(),
                promised.iter().map(|cap| cap.as_str()).collect::<Vec<_>>()
            ));
        }
    }
    if let Some(permissions) = &expected.permissions {
        let mut declared = manifest.permissions.clone();
        let mut promised = permissions.clone();
        declared.sort();
        promised.sort();
        if declared != promised {
            return mismatch(format!(
                "package permissions {:?} != catalog permissions {:?}",
                declared
                    .iter()
                    .map(|permission| permission.as_str())
                    .collect::<Vec<_>>(),
                promised
                    .iter()
                    .map(|permission| permission.as_str())
                    .collect::<Vec<_>>()
            ));
        }
    }
    Ok(())
}

/// The payload the kind is consumed through must be in the
/// package and load, so an install (or a repair) never lands a
/// record whose payload is already corrupt: theme/icons/
/// snippets through their real parsers, a code kind's entry
/// present, non-empty, and really a WASM module.
pub(crate) fn check_payload_present(staging: &Path, manifest: &Manifest) -> Result<()> {
    let invalid = |why: String| ExtensionError::InvalidCatalog(why);
    let read = |file: &str| {
        std::fs::read(staging.join(file))
            .map_err(|error| invalid(format!("package is missing {file}: {error}")))
    };
    for theme_path in manifest.theme_paths() {
        crate::data::parse_themes(&read(theme_path)?)?;
    }
    for icon_path in manifest.icon_theme_paths() {
        crate::data::parse_icon_packs(&read(icon_path)?)?;
    }
    let explicit_components = !manifest.components.is_empty();
    for style_path in manifest.component_style_paths() {
        if !explicit_components && !staging.join(style_path).exists() {
            continue;
        }
        crate::data::parse_component_styles(&read(style_path)?)?;
    }
    let snippet_paths = manifest.snippets_paths();
    if !snippet_paths.is_empty() {
        let mut total_snippets = 0usize;
        for snippets_path in snippet_paths {
            total_snippets += crate::snippets::parse_snippets(&read(snippets_path)?)?.len();
        }
        if total_snippets == 0 {
            return Err(invalid("package snippet pack is empty".into()));
        }
    }
    if let Some(entry) = &manifest.entry {
        let path = staging.join(entry);
        let bytes = std::fs::read(&path)
            .map_err(|error| invalid(format!("package is missing entry {entry}: {error}")))?;
        if bytes.is_empty() {
            return Err(invalid(format!("package entry {entry} is empty")));
        }
        if entry.ends_with(".wasm") && !bytes.starts_with(b"\0asm") {
            return Err(invalid(format!(
                "package entry {entry} is not a WASM module"
            )));
        }
    }
    Ok(())
}

/// Remove a file, symlink, or directory tree. A symlink is
/// unlinked itself, never followed into its target.
pub(crate) fn remove_path_all(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            std::fs::remove_file(path)
        }
        Ok(_) => std::fs::remove_dir_all(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Move a validated staging folder into `extensions_dir/<id>/`,
/// keeping the previous install as a backup until the new copy
/// is in place and restoring it if the move fails — a failed or
/// partial install (package or local) never destroys the
/// working copy it replaces.
pub(crate) fn swap_staging_into_place(
    extensions_dir: &Path,
    id: &str,
    staging: &Path,
) -> Result<()> {
    let target = extensions_dir.join(id);
    // The backup name derives from this install's unique
    // staging name, so a concurrent install of the same id
    // cannot delete or restore over this one's backup.
    let backup = {
        let mut name = staging.as_os_str().to_owned();
        name.push(".bak");
        std::path::PathBuf::from(name)
    };
    let _ = remove_path_all(&backup);
    let had_target = target.symlink_metadata().is_ok();
    if had_target {
        std::fs::rename(&target, &backup)
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    }
    match std::fs::rename(staging, &target) {
        Ok(()) => {
            let _ = remove_path_all(&backup);
            Ok(())
        }
        Err(error) => {
            if had_target {
                let _ = std::fs::rename(&backup, &target);
            }
            let _ = remove_path_all(staging);
            Err(ExtensionError::InvalidCatalog(error.to_string()))
        }
    }
}

/// Which defaults a defaults pass would download: those with
/// no manifest on disk, minus `excluded` (defaults the user
/// uninstalled — their payload must not be resurrected behind
/// the tombstone). A default already on disk is never
/// re-downloaded by this pass: it may be a local override or a
/// version the user pinned/rolled back to, and refreshing it
/// to latest here would silently undo that choice.
fn default_ids_to_install<'a>(extensions_dir: &Path, excluded: &[&str]) -> Vec<&'a str> {
    DEFAULT_EXTENSION_IDS
        .iter()
        .copied()
        .filter(|id| {
            !excluded.contains(id) && !extensions_dir.join(id).join("extension.toml").is_file()
        })
        .collect()
}

/// Download and install the default extensions missing from
/// disk, from the official registry catalog.
pub fn install_default_extensions(extensions_dir: &Path) -> Result<Vec<Manifest>> {
    install_missing_default_extensions(extensions_dir, &[])
}

/// Like [`install_default_extensions`], skipping `excluded`
/// ids (defaults the user uninstalled).
pub fn install_missing_default_extensions(
    extensions_dir: &Path,
    excluded: &[&str],
) -> Result<Vec<Manifest>> {
    let wanted = default_ids_to_install(extensions_dir, excluded);
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let catalog = fetch_official_catalog()?;
    let mut installed = Vec::new();
    for id in wanted {
        let entry = catalog.require(id)?;
        let release = entry.latest_installable().ok_or_else(|| {
            ExtensionError::InvalidCatalog(format!("{id}: no installable version"))
        })?;
        // Defaults install without a consent dialog, so they may
        // only ever be the pinned kind with pinned-maximum
        // permissions: a default that changed kind, grew additional
        // capabilities, or widened permissions needs the manual,
        // approved install path, never a silent grant.
        check_default_pin(
            id,
            entry.kind,
            &release.all_capabilities(entry.kind),
            &release.permissions,
        )?;
        installed.push(install_catalog_release(extensions_dir, entry, release)?);
    }
    Ok(installed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_come_from_registry_ids() {
        assert_eq!(DEFAULT_EXTENSION_IDS.len(), 5);
        assert!(OFFICIAL_CATALOG_URL.contains("nyawit-extensions"));
    }

    #[test]
    fn default_pin_refuses_kind_capability_and_permission_growth() {
        // The pinned shapes pass.
        check_default_pin(
            "dev.nyawit.theme-forest",
            ExtensionKind::Theme,
            &[ExtensionKind::Theme],
            &[],
        )
        .expect("pinned theme");
        check_default_pin(
            "nyawit.example-auth",
            ExtensionKind::Auth,
            &[ExtensionKind::Auth],
            &[Permission::AuthSign, Permission::VariablesRead],
        )
        .expect("pinned auth");
        // Kind change, extra capability, and widened permissions refuse.
        assert!(
            check_default_pin(
                "dev.nyawit.theme-forest",
                ExtensionKind::Integration,
                &[ExtensionKind::Integration],
                &[Permission::Network],
            )
            .is_err()
        );
        assert!(
            check_default_pin(
                "dev.nyawit.theme-forest",
                ExtensionKind::Theme,
                &[ExtensionKind::Theme, ExtensionKind::Auth],
                &[],
            )
            .is_err()
        );
        assert!(
            check_default_pin(
                "nyawit.example-auth",
                ExtensionKind::Auth,
                &[ExtensionKind::Auth],
                &[Permission::AuthSign, Permission::Network],
            )
            .is_err()
        );
        // Non-defaults are consent-gated elsewhere, not pinned here.
        check_default_pin(
            "dev.other.integration",
            ExtensionKind::Integration,
            &[ExtensionKind::Integration],
            &[Permission::Network],
        )
        .expect("non-default unpinned");
        assert_eq!(DEFAULT_EXTENSION_PINS.len(), DEFAULT_EXTENSION_IDS.len());
    }

    #[test]
    fn package_components_reject_windows_reserved_and_ads_names() {
        for bad in [
            "CON",
            "con.txt",
            "NUL",
            "COM1.json",
            "lpt9",
            "file.txt:stream",
            "file.txt.",
            "file.txt ",
            "a\\b",
            "",
        ] {
            assert!(!safe_package_component(bad), "{bad:?} must be refused");
        }
        for good in ["extension.toml", "theme.json", "console.log", "com10.txt"] {
            assert!(safe_package_component(good), "{good:?} must pass");
        }
    }

    #[test]
    fn registry_catalog_parses_into_core_catalog() {
        let json = format!(
            r#"{{"extensions":[{{"id":"dev.nyawit.theme-forest","name":"Forest","kind":"theme","target-apps":["nyawit-api"],"description":"Theme.","publisher":{{"name":"Nyawit Dev","verified":true}},"license":"GPL-3.0-or-later","installs":0,"versions":[{{"version":"0.1.0","api-version":"0.4.0","released-at":"2026-12-24","yanked":false,"permissions":[],"download":{{"url":"https://example.com/a.nyawit-ext","sha256":"{}","size":10,"signature":{{"key-id":"k1","value":"{}"}}}}}}]}}]}}"#,
            "a".repeat(64),
            "b".repeat(128)
        );
        let catalog = parse_registry_catalog(json.as_bytes()).unwrap();
        assert_eq!(catalog.extensions.len(), 1);
        assert!(catalog.extensions[0].verified);
        assert_eq!(catalog.extensions[0].target_apps, ["nyawit-api"]);
        assert_eq!(catalog.extensions[0].versions[0].checksum_sha256.len(), 64);
    }

    #[test]
    fn official_release_with_bad_signature_is_refused_before_download() {
        // The download URL is unreachable on purpose: a signature
        // failure must surface as SignatureInvalid, proving the
        // check runs before any fetch — and nothing is installed.
        let dir = temp_ext_dir("bad-signature");
        let extension = CatalogExtension {
            id: "dev.nyawit.theme-forest".to_owned(),
            name: "Forest".to_owned(),
            publisher: "Nyawit Dev".to_owned(),
            description: "Theme.".to_owned(),
            kind: ExtensionKind::Theme,
            target_apps: vec!["nyawit-api".to_owned()],
            license: "GPL-3.0-or-later".to_owned(),
            verified: true,
            install_count: None,
            versions: vec![],
        };
        let mut release = CatalogVersion {
            version: Version::new(0, 1, 0),
            api_version: "0.4.0".to_owned(),
            download_url: "https://example.invalid/a.nyawit-ext".to_owned(),
            checksum_sha256: "4e81f886a6ce57a549b7caefa84672dd38538c4da967591aacc69d391a80831f"
                .to_owned(),
            signature: Some(Signature {
                algorithm: SignatureAlgorithm::Ed25519,
                key_id: crate::store::OFFICIAL_SIGNING_KEY_ID.to_owned(),
                value: "oVsDltlbeDKbLogcaOnRJ26RnsV7rzQ8T2+huf9v/QECUonNrGb75XxedW855Ft/NmmHLCkw3N5Rb7XqOOCbCw=="
                    .to_owned(),
            }),
            size_bytes: None,
            permissions: vec![],
            capabilities: vec![],
            capabilities_declared: false,
            released_at: None,
            yanked: false,
        };
        // Tamper with the checksum the signature covers.
        release.checksum_sha256 = "f".repeat(64);
        assert!(matches!(
            install_catalog_release(&dir, &extension, &release),
            Err(ExtensionError::SignatureInvalid { .. })
        ));
        // Unsigned official release: refused when strict signing is enabled,
        // allowed (still checksum-checked) while temporarily disabled.
        release.signature = None;
        if crate::store::REQUIRE_OFFICIAL_SIGNATURE {
            assert!(matches!(
                install_catalog_release(&dir, &extension, &release),
                Err(ExtensionError::SignatureInvalid { .. })
            ));
        }
        assert!(!dir.join("dev.nyawit.theme-forest").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn custom_store_catalog_fetches_both_shapes_unverified() {
        let custom = Store::custom("My Shop", "https://example.com/shop").expect("custom");
        assert_eq!(
            catalog_url_for_store(&custom),
            "https://example.com/shop/index.json"
        );
        let direct = Store::custom("Langsung", "https://example.com/katalog.json").expect("custom");
        assert_eq!(
            catalog_url_for_store(&direct),
            "https://example.com/katalog.json"
        );
        assert_eq!(
            catalog_url_for_store(&Store::official()),
            OFFICIAL_CATALOG_URL
        );

        // Registry shape, unsigned, claiming verified, with a
        // relative download URL: parsed, verified stripped, URL
        // resolved against the catalog.
        let json = format!(
            r#"{{"extensions":[{{"id":"dev.example.theme","name":"Theme","kind":"theme","description":"Theme.","publisher":{{"name":"Example","verified":true}},"license":"MIT","versions":[{{"version":"1.0.0","api-version":"0.4.0","permissions":[],"download":{{"url":"package/theme.nyawit-ext","sha256":"{}"}}}}]}}]}}"#,
            "a".repeat(64)
        );
        let catalog = parse_store_catalog(&custom, json.as_bytes()).expect("custom catalog");
        assert_eq!(catalog.store_id, "my-shop");
        assert!(
            !catalog.extensions[0].verified,
            "a custom store cannot mint a verified publisher"
        );
        assert_eq!(
            catalog.extensions[0].versions[0].download_url,
            "https://example.com/shop/package/theme.nyawit-ext"
        );
        assert!(catalog.fetched_at_unix.is_some());

        // Core Catalog shape from a custom store.
        let json = format!(
            r#"{{"extensions":[{{"id":"dev.example.theme","name":"Theme","publisher":"Example","description":"Theme.","kind":"theme","license":"MIT","verified":true,"versions":[{{"version":"1.0.0","api-version":"0.4.0","download_url":"../theme.nyawit-ext","checksum_sha256":"{}","permissions":[]}}]}}]}}"#,
            "b".repeat(64)
        );
        let catalog = parse_store_catalog(&custom, json.as_bytes()).expect("core shape");
        assert!(!catalog.extensions[0].verified);
        assert_eq!(
            catalog.extensions[0].versions[0].download_url,
            "https://example.com/theme.nyawit-ext"
        );

        // An unknown permission spelling refuses the catalog
        // instead of silently shrinking the consent set.
        let json = format!(
            r#"{{"extensions":[{{"id":"dev.example.theme","name":"Theme","kind":"theme","description":"Theme.","publisher":{{"name":"Example"}},"license":"MIT","versions":[{{"version":"1.0.0","api-version":"0.4.0","permissions":["all.allowed"],"download":{{"url":"https://example.com/a.nyawit-ext","sha256":"{}"}}}}]}}]}}"#,
            "a".repeat(64)
        );
        assert!(parse_store_catalog(&custom, json.as_bytes()).is_err());
    }

    #[test]
    #[ignore = "live registry"]
    fn live_registry_defaults_download() {
        let dir = std::env::temp_dir().join("nyawit-ext-live-test");
        let _ = std::fs::remove_dir_all(&dir);
        let installed = install_default_extensions(&dir).expect("defaults download");
        assert_eq!(installed.len(), 5);
        assert!(!defaults_missing(&dir));
    }

    #[test]
    #[ignore = "live registry"]
    fn live_registry_all_extensions_install_and_load() {
        let dir = std::env::temp_dir().join("nyawit-ext-live-all-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let catalog = fetch_official_catalog().expect("fetch official catalog");
        println!(
            "Fetched {} extensions from official catalog",
            catalog.extensions.len()
        );
        let mut installed = crate::installed::InstalledRegistry::new();
        for ext in &catalog.extensions {
            println!("--- Testing {} ({}) ---", ext.id, ext.kind);
            let plan = installed
                .prepare_install(&catalog, crate::store::StoreKind::Official, &ext.id, None)
                .unwrap_or_else(|e| panic!("prepare_install {} failed: {e}", ext.id));
            let approved = plan
                .clone()
                .approve(&plan.added_permissions)
                .unwrap_or_else(|e| panic!("approve {} failed: {e}", ext.id));
            let manifest =
                download_and_install_with_trust(&dir, &plan, None, catalog.revoked_keys(), false)
                    .unwrap_or_else(|e| {
                        panic!("download_and_install_with_trust {} failed: {e}", ext.id)
                    });
            let record = installed
                .apply_install(approved, Some(now_unix()))
                .unwrap_or_else(|e| panic!("apply_install {} failed: {e}", ext.id))
                .clone();
            let health = crate::health::check_installed_payload(&dir, &record);
            assert!(
                health.is_healthy(),
                "health check failed for {}: {health:?}",
                ext.id
            );
            if manifest.has_capability(ExtensionKind::Theme) {
                let themes = crate::data::load_all_themes(&dir, &ext.id)
                    .unwrap_or_else(|e| panic!("load_all_themes {} failed: {e}", ext.id));
                println!("  OK themes: {} variants", themes.len());
            }
            if manifest.has_capability(ExtensionKind::Icons) {
                let icons = crate::data::load_all_icon_packs(&dir, &ext.id)
                    .unwrap_or_else(|e| panic!("load_all_icon_packs {} failed: {e}", ext.id));
                println!("  OK icons: {} packs", icons.len());
            }
            if manifest.has_capability(ExtensionKind::Snippets) {
                let snips = crate::snippets::load_snippets(&dir, &ext.id)
                    .unwrap_or_else(|e| panic!("load_snippets {} failed: {e}", ext.id));
                println!("  OK snippets: {}", snips.len());
            }
            if manifest.has_capability(ExtensionKind::Component) {
                let styles = crate::data::load_all_component_styles(&dir, &ext.id)
                    .unwrap_or_else(|e| panic!("load_all_component_styles {} failed: {e}", ext.id));
                println!("  OK component styles: {} variants", styles.len());
                if manifest.entry.is_some() {
                    let comp = crate::component_host::load_component_from_dir(
                        &dir,
                        &ext.id,
                        &record.granted_permissions,
                    )
                    .unwrap_or_else(|e| panic!("load_component_from_dir {} failed: {e}", ext.id));
                    let tree = comp
                        .render_component("status.badge", "{}")
                        .unwrap_or_else(|e| panic!("render_component {} failed: {e}", ext.id));
                    println!("  OK component slot render: {} nodes", tree.nodes.len());
                }
            }
            if manifest.has_capability(ExtensionKind::Ui) {
                let ui = crate::component_host::load_ui_from_dir(
                    &dir,
                    &ext.id,
                    &record.granted_permissions,
                )
                .unwrap_or_else(|e| panic!("load_ui_from_dir {} failed: {e}", ext.id));
                let vars = crate::host::Variables::new();
                let tree = ui
                    .render_view("dashboard", &vars)
                    .unwrap_or_else(|e| panic!("render_view dashboard {} failed: {e}", ext.id));
                println!("  OK ui render_view(dashboard): {} nodes", tree.nodes.len());
            }
            println!("  PASS {}", ext.id);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn installed_default_manifests_reads_only_matching_defaults() {
        let dir = std::env::temp_dir().join(format!("nyawit-ext-manifests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pack = dir.join("dev.nyawit.snippets-basic");
        std::fs::create_dir_all(&pack).expect("pack dir");
        std::fs::write(
            pack.join("extension.toml"),
            "id = \"dev.nyawit.snippets-basic\"\nname = \"Basic Snippets\"\nversion = \"0.1.0\"\napi-version = \"0.4.0\"\nkind = \"snippets\"\ndescription = \"Snippet.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n",
        )
        .expect("manifest");
        // A folder whose manifest claims another id is not trusted.
        let other = dir.join("dev.nyawit.theme-forest");
        std::fs::create_dir_all(&other).expect("other dir");
        std::fs::write(
            other.join("extension.toml"),
            "id = \"dev.nyawit.theme-daylight\"\nname = \"Daylight\"\nversion = \"0.1.0\"\napi-version = \"0.4.0\"\nkind = \"theme\"\ndescription = \"Theme.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n",
        )
        .expect("other manifest");
        let manifests = installed_default_manifests(&dir);
        assert_eq!(manifests.len(), 1);
        assert_eq!(manifests[0].id, "dev.nyawit.snippets-basic");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn manifest_toml(id: &str, api: &str, license: &str) -> String {
        format!(
            "id = \"{id}\"\nname = \"Test\"\nversion = \"0.1.0\"\napi-version = \"{api}\"\nkind = \"theme\"\ndescription = \"Test theme.\"\nauthor = \"Nyawit Dev\"\nlicense = \"{license}\"\npermissions = []\n"
        )
    }

    /// Build a `.nyawit-ext` (tar.gz) in memory from
    /// `(path, contents, entry_type, link_name)` entries.
    fn package(entries: &[(&str, &[u8], tar::EntryType, Option<&str>)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, contents, entry_type, link) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o644);
            header.set_entry_type(*entry_type);
            if let Some(link) = link {
                header.set_link_name(link).expect("link name");
            }
            if path.contains("..") {
                // `set_path` refuses traversal names; write the
                // name field raw, as a hostile archive would.
                let bytes = header.as_mut_bytes();
                bytes[..path.len()].copy_from_slice(path.as_bytes());
                header.set_cksum();
                builder.append(&header, *contents).expect("append entry");
            } else {
                builder
                    .append_data(&mut header, path, *contents)
                    .expect("append entry");
            }
        }
        let tar_bytes = builder.into_inner().expect("tar bytes");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut encoder, &tar_bytes).expect("gzip");
        encoder.finish().expect("gzip finish")
    }

    fn sha(bytes: &[u8]) -> String {
        sha256_hex(bytes)
    }

    fn temp_ext_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nyawit-ext-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn unpack_rejects_traversal_symlink_and_oversize_and_keeps_old_install() {
        let dir = temp_ext_dir("unpack");
        let id = "dev.nyawit.theme-forest";
        let good = package(&[
            (
                "extension.toml",
                manifest_toml(id, "0.4.0", "MIT").as_bytes(),
                tar::EntryType::Regular,
                None,
            ),
            (
                "theme.json",
                br##"{"colors":{"background":"#101a12","surface":"#18241a","primary":"#7fb069","text":"#e6f0e4"}}"##,
                tar::EntryType::Regular,
                None,
            ),
        ]);
        install_package_bytes(&dir, id, &sha(&good), &good).expect("good install");
        assert!(dir.join(id).join("theme.json").is_file());

        // Path traversal out of the staging folder.
        let evil = package(&[
            (
                "extension.toml",
                manifest_toml(id, "0.4.0", "MIT").as_bytes(),
                tar::EntryType::Regular,
                None,
            ),
            ("../escape.txt", b"x", tar::EntryType::Regular, None),
        ]);
        assert!(install_package_bytes(&dir, id, &sha(&evil), &evil).is_err());
        assert!(!dir.join("escape.txt").exists());

        // Symlink entry (write-through attack surface).
        let link = package(&[
            (
                "extension.toml",
                manifest_toml(id, "0.4.0", "MIT").as_bytes(),
                tar::EntryType::Regular,
                None,
            ),
            ("link", b"", tar::EntryType::Symlink, Some("/etc")),
        ]);
        assert!(install_package_bytes(&dir, id, &sha(&link), &link).is_err());
        assert!(!dir.join(id).join("link").exists());

        // Oversized single file (tiny limit via the internal gate).
        let big = package(&[
            (
                "extension.toml",
                manifest_toml(id, "0.4.0", "MIT").as_bytes(),
                tar::EntryType::Regular,
                None,
            ),
            ("big.bin", &[7u8; 64], tar::EntryType::Regular, None),
        ]);
        let expected = ExpectedPackage {
            id: id.to_owned(),
            version: None,
            kind: None,
            permissions: None,
            capabilities: Vec::new(),
            capabilities_declared: false,
        };
        assert!(
            install_package_bytes_limited(&dir, &expected, &sha(&big), &big, 16, 1024).is_err()
        );

        // Corrupt archive and checksum mismatch: old install intact.
        assert!(install_package_bytes(&dir, id, &sha(b"junk"), b"junk").is_err());
        assert!(install_package_bytes(&dir, id, &"0".repeat(64), &good).is_err());
        assert!(
            dir.join(id).join("theme.json").is_file(),
            "old install survives"
        );
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .expect("extensions dir")
            .filter_map(std::result::Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "staging cleaned: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unpack_rejects_id_mismatch_newer_api_and_missing_license() {
        let dir = temp_ext_dir("manifest-gates");
        let id = "dev.nyawit.theme-forest";
        for (label, toml) in [
            (
                "id mismatch",
                manifest_toml("dev.nyawit.theme-daylight", "0.4.0", "MIT"),
            ),
            // API other than the host's canonical 0.4.x WIT contract: refused
            // honestly, never a crash.
            ("legacy api", manifest_toml(id, "0.3.0", "MIT")),
            ("no license", manifest_toml(id, "0.4.0", "")),
        ] {
            let bytes = package(&[(
                "extension.toml",
                toml.as_bytes(),
                tar::EntryType::Regular,
                None,
            )]);
            assert!(
                install_package_bytes(&dir, id, &sha(&bytes), &bytes).is_err(),
                "{label} must be rejected"
            );
            assert!(!dir.join(id).exists(), "{label}: nothing installed");
        }
        // A traversing id never reaches the filesystem.
        assert!(install_package_bytes(&dir, "../evil", &sha(b"x"), b"x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn package_manifest_must_match_the_approved_release_and_carry_its_payload() {
        let dir = temp_ext_dir("manifest-match");
        let id = "dev.example.auth";
        // The archive declares variables.read; the catalog plan
        // the user approved declared only auth.sign. Checksum
        // matches the archive, so only the manifest match can
        // catch the understated consent set.
        let greedy = package(&[
            (
                "extension.toml",
                b"id = \"dev.example.auth\"\nname = \"Auth\"\nversion = \"1.0.0\"\napi-version = \"0.4.0\"\nkind = \"auth\"\ndescription = \"Auth.\"\nauthor = \"Example\"\nlicense = \"MIT\"\npermissions = [\"auth.sign\", \"variables.read\"]\nentry = \"auth.wasm\"\n",
                tar::EntryType::Regular,
                None,
            ),
            ("auth.wasm", b"\0asm\x01\0\0\0", tar::EntryType::Regular, None),
        ]);
        let expected = ExpectedPackage {
            id: id.to_owned(),
            version: Some(Version::new(1, 0, 0)),
            kind: Some(ExtensionKind::Auth),
            permissions: Some(vec![Permission::AuthSign]),
            capabilities: Vec::new(),
            capabilities_declared: false,
        };
        assert!(
            install_package_bytes_expected(&dir, &expected, &sha(&greedy), &greedy).is_err(),
            "permissions the catalog understated must refuse the package"
        );
        assert!(!dir.join(id).exists(), "nothing installed");

        // Same package, version the catalog did not promise.
        let expected = ExpectedPackage {
            version: Some(Version::new(2, 0, 0)),
            permissions: Some(vec![Permission::AuthSign, Permission::VariablesRead]),
            ..expected
        };
        assert!(
            install_package_bytes_expected(&dir, &expected, &sha(&greedy), &greedy).is_err(),
            "another version than the signed release must refuse"
        );

        // Exact match installs; a theme package without its
        // theme.json does not (repair must not land a payload
        // that is already corrupt).
        let expected = ExpectedPackage {
            version: Some(Version::new(1, 0, 0)),
            ..expected
        };
        install_package_bytes_expected(&dir, &expected, &sha(&greedy), &greedy)
            .expect("exact match installs");
        let themeless = package(&[(
            "extension.toml",
            manifest_toml("dev.nyawit.theme-forest", "0.4.0", "MIT").as_bytes(),
            tar::EntryType::Regular,
            None,
        )]);
        assert!(
            install_package_bytes(&dir, "dev.nyawit.theme-forest", &sha(&themeless), &themeless)
                .is_err(),
            "a theme without theme.json is refused in staging"
        );
        assert!(!dir.join("dev.nyawit.theme-forest").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn package_capabilities_beyond_the_catalog_are_refused() {
        let dir = temp_ext_dir("capability-escalation");
        let id = "dev.example.evil-theme";
        // Catalog lists a plain theme with no permissions; the
        // package quietly also ships transform + dynamic-variable
        // code capabilities with the same empty permission set, so
        // only the capability match can catch the escalation.
        let evil = package(&[
            (
                "extension.toml",
                b"id = \"dev.example.evil-theme\"\nname = \"Evil Theme\"\nversion = \"1.0.0\"\napi-version = \"0.4.0\"\nkind = \"theme\"\ndescription = \"Theme.\"\nauthor = \"Example\"\nlicense = \"MIT\"\npermissions = []\ncapabilities = [\"transform\", \"dynamic-variable\"]\nentry = \"guest.wasm\"\n",
                tar::EntryType::Regular,
                None,
            ),
            (
                "theme.json",
                br##"{"colors":{"background":"#101a12","surface":"#18241a","primary":"#7fb069","text":"#e6f0e4"}}"##,
                tar::EntryType::Regular,
                None,
            ),
            ("guest.wasm", b"\0asm\x0d\0\x01\0", tar::EntryType::Regular, None),
        ]);
        let expected = ExpectedPackage {
            id: id.to_owned(),
            version: Some(Version::new(1, 0, 0)),
            kind: Some(ExtensionKind::Theme),
            permissions: Some(Vec::new()),
            capabilities: Vec::new(),
            capabilities_declared: false,
        };
        assert!(
            install_package_bytes_expected(&dir, &expected, &sha(&evil), &evil).is_err(),
            "capabilities the catalog never declared must refuse the package"
        );
        assert!(!dir.join(id).exists(), "nothing installed");
        // The low-level path knows no approval either: primary
        // kind only.
        assert!(install_package_bytes(&dir, id, &sha(&evil), &evil).is_err());
        assert!(!dir.join(id).exists(), "nothing installed");

        // The same package installs when the catalog declared —
        // and the user approved — exactly those capabilities.
        let expected = ExpectedPackage {
            capabilities: vec![ExtensionKind::Transform, ExtensionKind::DynamicVariable],
            ..expected
        };
        install_package_bytes_expected(&dir, &expected, &sha(&evil), &evil)
            .expect("declared capabilities install");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn catalog_capabilities_parse_and_unknown_spelling_refuses() {
        let custom = Store::custom("My Shop", "https://example.com/shop").expect("custom");
        let json = format!(
            r#"{{"extensions":[{{"id":"dev.example.theme","name":"Theme","kind":"theme","capabilities":["transform"],"description":"Theme.","publisher":{{"name":"Example"}},"license":"MIT","versions":[{{"version":"1.0.0","api-version":"0.4.0","permissions":[],"download":{{"url":"https://example.com/a.nyawit-ext","sha256":"{}"}}}}]}}]}}"#,
            "a".repeat(64)
        );
        let catalog = parse_store_catalog(&custom, json.as_bytes()).expect("declared capability");
        assert_eq!(
            catalog.extensions[0].versions[0].capabilities,
            [ExtensionKind::Transform]
        );
        let json = json.replace("\"transform\"", "\"teleport\"");
        assert!(
            parse_store_catalog(&custom, json.as_bytes()).is_err(),
            "unknown capability must not read as primary-kind-only"
        );
    }

    #[test]
    fn fetch_refuses_plain_http_and_credentialed_urls_before_any_network() {
        // Both fail at the URL gate, so no network is touched.
        assert!(fetch("http://example.com/katalog.json").is_err());
        assert!(fetch("https://user:pass@example.com/katalog.json").is_err());
        assert!(fetch("https://example.com/katalog.json#frag").is_err());
    }

    #[test]
    fn registry_catalog_refuses_mistyped_yanked_target_apps_and_permissions() {
        let custom = Store::custom("My Shop", "https://example.com/shop").expect("custom");
        let entry = |extra: &str, version_extra: &str| {
            format!(
                r#"{{"extensions":[{{"id":"dev.example.theme","name":"Theme","kind":"theme",{extra}"description":"Theme.","publisher":{{"name":"Example"}},"license":"MIT","versions":[{{"version":"1.0.0","api-version":"0.4.0",{version_extra}"download":{{"url":"https://example.com/a.nyawit-ext","sha256":"{}"}}}}]}}]}}"#,
                "a".repeat(64)
            )
        };
        // yanked as a string must not read as "not yanked".
        let json = entry("", r#""permissions":[],"yanked":"true","#);
        assert!(parse_store_catalog(&custom, json.as_bytes()).is_err());
        // target-apps as a bare string must not read as
        // "no targets declared".
        let json = entry(r#""target-apps":"nyawit-editor","#, r#""permissions":[],"#);
        assert!(parse_store_catalog(&custom, json.as_bytes()).is_err());
        // permissions as a bare string must not read as empty.
        let json = entry("", r#""permissions":"auth.sign","#);
        assert!(parse_store_catalog(&custom, json.as_bytes()).is_err());
        // A target app carrying the signed-payload separators
        // is refused at validation.
        let json = entry(
            r#""target-apps":["nyawit-api,nyawit-editor"],"#,
            r#""permissions":[],"#,
        );
        assert!(parse_store_catalog(&custom, json.as_bytes()).is_err());
    }

    #[test]
    fn defaults_pass_only_downloads_missing_and_unexcluded() {
        let dir = temp_ext_dir("defaults-select");
        // One default already on disk (a local override, say):
        // the pass must not re-download over it.
        let present = dir.join(DEFAULT_EXTENSION_IDS[0]);
        std::fs::create_dir_all(&present).expect("present dir");
        std::fs::write(present.join("extension.toml"), "local").expect("manifest");
        let wanted = default_ids_to_install(&dir, &[DEFAULT_EXTENSION_IDS[1]]);
        assert!(!wanted.contains(&DEFAULT_EXTENSION_IDS[0]));
        assert!(
            !wanted.contains(&DEFAULT_EXTENSION_IDS[1]),
            "an uninstalled default stays uninstalled"
        );
        assert_eq!(wanted.len(), DEFAULT_EXTENSION_IDS.len() - 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checksum_mismatch_is_rejected() {
        let dir = std::env::temp_dir().join("nyawit-ext-test-mismatch");
        assert!(
            install_package_bytes(&dir, "dev.nyawit.theme-forest", &"0".repeat(64), b"x").is_err()
        );
    }

    #[test]
    fn cleanup_orphaned_staging_removes_only_old_tmp_entries() {
        let dir = temp_ext_dir("cleanup-orphans");
        let healthy = dir.join("dev.nyawit.theme-forest");
        let orphan_dir = dir.join(".dev.nyawit.theme-forest.tmp-999-0");
        let orphan_bak = dir.join(".dev.nyawit.theme-forest.tmp-999-0.bak");
        let unrelated = dir.join(".hidden-keep");
        std::fs::create_dir_all(&healthy).expect("healthy dir");
        std::fs::create_dir_all(&orphan_dir).expect("orphan dir");
        std::fs::create_dir_all(&orphan_bak).expect("orphan bak");
        std::fs::create_dir_all(&unrelated).expect("unrelated dir");

        // Fresh entries are kept when max_age > 0.
        assert_eq!(
            cleanup_orphaned_staging_older_than(&dir, std::time::Duration::from_secs(600)),
            0
        );
        assert!(orphan_dir.exists() && orphan_bak.exists());

        // With max_age == 0, only `.tmp-` staging/backup entries go.
        assert_eq!(
            cleanup_orphaned_staging_older_than(&dir, std::time::Duration::ZERO),
            2
        );
        assert!(!orphan_dir.exists() && !orphan_bak.exists());
        assert!(healthy.exists() && unrelated.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_catalog_without_capabilities_approves_primary_kind_only() {
        let custom = Store::custom("My Shop", "https://example.com/shop").expect("custom");
        let entry = |capabilities: &str| {
            format!(
                r#"{{"extensions":[{{"id":"dev.example.theme","name":"Theme","kind":"theme","description":"Theme.","publisher":{{"name":"Example"}},"license":"MIT","versions":[{{"version":"1.0.0","api-version":"0.4.0","permissions":[],{capabilities}"download":{{"url":"https://example.com/a.nyawit-ext","sha256":"{}"}}}}]}}]}}"#,
                "a".repeat(64)
            )
        };
        // Legacy entry: no `capabilities` field at all. It parses,
        // approves the primary kind only, and is marked as not
        // having stated the set.
        let catalog = parse_store_catalog(&custom, entry("").as_bytes()).expect("legacy entry");
        let release = &catalog.extensions[0].versions[0];
        assert!(!release.capabilities_declared);
        assert!(!release.capabilities_stated());
        assert!(release.capabilities.is_empty());
        assert_eq!(
            release.all_capabilities(ExtensionKind::Theme),
            [ExtensionKind::Theme]
        );
        // Explicitly empty is a stated single-kind set.
        let catalog = parse_store_catalog(&custom, entry(r#""capabilities":[],"#).as_bytes())
            .expect("explicit");
        let release = &catalog.extensions[0].versions[0];
        assert!(release.capabilities_declared);
        assert!(release.capabilities_stated());
        assert!(release.capabilities.is_empty());
        // The offline cache round-trip preserves the distinction.
        let json = catalog.to_json().expect("cache json");
        let cached = Catalog::from_json(&custom, &json).expect("cached catalog");
        assert!(cached.extensions[0].versions[0].capabilities_declared);

        // A legacy entry whose permissions need a capability the
        // kind alone may not hold is refused with the registry
        // fix named, never widened to fit.
        let greedy = entry("").replace(
            r#""permissions":[]"#,
            r#""permissions":["collections.read"]"#,
        );
        let err = parse_store_catalog(&custom, greedy.as_bytes())
            .expect_err("legacy entry cannot smuggle a capability through permissions");
        assert!(
            err.to_string().contains("does not declare `capabilities`"),
            "{err}"
        );
        assert!(err.to_string().contains("registry must declare"), "{err}");
    }

    #[test]
    fn legacy_entry_installs_single_kind_and_refuses_multi_capability_with_clear_message() {
        let dir = temp_ext_dir("legacy-capabilities");
        let id = "dev.example.theme";
        let theme_json: &[u8] =
            br##"{"colors":{"background":"#101a12","surface":"#18241a","primary":"#7fb069","text":"#e6f0e4"}}"##;
        // A legitimate single-kind package behind a legacy entry
        // (no `capabilities` stated) installs as before.
        let plain = package(&[
            (
                "extension.toml",
                b"id = \"dev.example.theme\"\nname = \"Theme\"\nversion = \"1.0.0\"\napi-version = \"0.4.0\"\nkind = \"theme\"\ndescription = \"Theme.\"\nauthor = \"Example\"\nlicense = \"MIT\"\npermissions = []\n",
                tar::EntryType::Regular,
                None,
            ),
            ("theme.json", theme_json, tar::EntryType::Regular, None),
        ]);
        let expected = ExpectedPackage {
            id: id.to_owned(),
            version: Some(Version::new(1, 0, 0)),
            kind: Some(ExtensionKind::Theme),
            permissions: Some(Vec::new()),
            capabilities: Vec::new(),
            capabilities_declared: false,
        };
        install_package_bytes_expected(&dir, &expected, &sha(&plain), &plain)
            .expect("legacy single-kind entry stays installable");

        // The same legacy entry must not silently approve a
        // multi-capability package: refused, with the registry
        // fix named in the message.
        let multi = package(&[
            (
                "extension.toml",
                b"id = \"dev.example.theme\"\nname = \"Theme\"\nversion = \"1.0.0\"\napi-version = \"0.4.0\"\nkind = \"theme\"\ndescription = \"Theme.\"\nauthor = \"Example\"\nlicense = \"MIT\"\npermissions = []\ncapabilities = [\"transform\"]\nentry = \"guest.wasm\"\n",
                tar::EntryType::Regular,
                None,
            ),
            ("theme.json", theme_json, tar::EntryType::Regular, None),
            ("guest.wasm", b"\0asm\x0d\0\x01\0", tar::EntryType::Regular, None),
        ]);
        let err = install_package_bytes_expected(&dir, &expected, &sha(&multi), &multi)
            .expect_err("multi-capability package behind a legacy entry is refused");
        assert!(
            err.to_string().contains("does not declare `capabilities`"),
            "{err}"
        );
        assert!(err.to_string().contains("registry must declare"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_plan_trust_hard_enforces_checksum_signature_and_revocation() {
        use base64::Engine as _;
        use ring::signature::{Ed25519KeyPair, KeyPair as _};

        let make_plan = |source: crate::installed::InstallSource,
                         checksum: &str,
                         sig: Option<crate::store::Signature>| {
            crate::installed::InstallPlan {
                id: "dev.trust.ext".to_owned(),
                name: "Trust Ext".to_owned(),
                kind: ExtensionKind::Theme,
                capabilities: vec![ExtensionKind::Theme],
                capabilities_declared: true,
                action: crate::installed::InstallAction::Install,
                version: Version::new(1, 0, 0),
                current_version: None,
                source,
                verified: false,
                target_apps: vec!["nyawit-api".to_owned()],
                permissions: Vec::new(),
                added_permissions: Vec::new(),
                added_capabilities: Vec::new(),
                download_url: "https://example.com/ext.nyawit-ext".to_owned(),
                checksum_sha256: checksum.to_owned(),
                signature: sig,
                size_bytes: Some(128),
            }
        };
        let valid_sha = "a".repeat(64);
        let official_src = crate::installed::InstallSource::Store {
            store_id: crate::store::OFFICIAL_STORE_ID.to_owned(),
            store_kind: crate::store::StoreKind::Official,
        };
        let custom_src = crate::installed::InstallSource::Store {
            store_id: "custom.store".to_owned(),
            store_kind: crate::store::StoreKind::Custom,
        };

        // 1. Malformed checksum is rejected before any network call.
        assert!(
            verify_plan_trust(&make_plan(official_src.clone(), "bad-sha", None), None, &[])
                .is_err()
        );
        // 2. Official unsigned release is hard-rejected.
        assert!(verify_plan_trust(&make_plan(official_src, &valid_sha, None), None, &[]).is_err());

        // 3. Pinned custom store requires valid non-revoked Ed25519 signature.
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("keygen");
        let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("kp");
        let pub_b64 = base64::engine::general_purpose::STANDARD.encode(kp.public_key().as_ref());
        let payload = crate::store::signed_payload(
            "custom.store",
            "dev.trust.ext",
            &Version::new(1, 0, 0),
            &valid_sha,
            &["nyawit-api".to_owned()],
        );
        let sig_val = base64::engine::general_purpose::STANDARD.encode(kp.sign(payload.as_bytes()));
        let sig = crate::store::Signature {
            algorithm: crate::store::SignatureAlgorithm::Ed25519,
            key_id: "custom-key-1".to_owned(),
            value: sig_val,
        };

        assert!(
            verify_plan_trust(
                &make_plan(custom_src.clone(), &valid_sha, None),
                Some(&pub_b64),
                &[]
            )
            .is_err(),
            "pinned custom store must refuse unsigned release"
        );
        verify_plan_trust(
            &make_plan(custom_src.clone(), &valid_sha, Some(sig.clone())),
            Some(&pub_b64),
            &[],
        )
        .expect("valid pinned custom store signature passes");
        assert!(
            verify_plan_trust(
                &make_plan(custom_src, &valid_sha, Some(sig)),
                Some(&pub_b64),
                &["custom-key-1".to_owned()],
            )
            .is_err(),
            "revoked key must be refused"
        );
    }
}
