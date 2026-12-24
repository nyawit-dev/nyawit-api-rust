//! Default extensions live in the `nyawit-extensions` registry
//! repository, not in this application repository. The application
//! downloads the official catalog, then only the chosen `.nyawit-ext`
//! packages, verifies SHA-256, and installs them under the user's
//! extensions directory.

use std::io::Read;
use std::path::{Component, Path};

use sha2::{Digest, Sha256};

use crate::error::{ExtensionError, Result};
use crate::manifest::{ExtensionKind, Manifest};
use crate::permission::Permission;
use crate::store::{Catalog, CatalogExtension, CatalogVersion, Signature, SignatureAlgorithm, Store};
use crate::version::Version;

/// Official catalog for Nyawit API in the registry repository.
pub const OFFICIAL_CATALOG_URL: &str = "https://raw.githubusercontent.com/nyawit-dev/nyawit-extensions/main/apps/nyawit-api/index.json";

/// Extensions installed by default, sourced from the registry.
pub const DEFAULT_EXTENSION_IDS: [&str; 5] = [
    "dev.nyawit.theme-hutan",
    "dev.nyawit.theme-siang",
    "dev.nyawit.icons-dasar",
    "dev.nyawit.snippets-dasar",
    "nyawit.example-auth",
];


/// Parse the registry repository catalog (`apps/nyawit-api/index.json`)
/// into the core marketplace [`Catalog`]. This is the only catalog
/// source: the application ships no built-in/sample catalog data.
pub fn parse_registry_catalog(bytes: &[u8]) -> Result<Catalog> {
    let root: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    let entries = root["extensions"].as_array()
        .ok_or_else(|| ExtensionError::InvalidCatalog("catalog has no extensions".into()))?;
    let mut extensions = Vec::new();
    for entry in entries {
        let kind: ExtensionKind = serde_json::from_value(entry["kind"].clone())
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        let mut versions = Vec::new();
        for v in entry["versions"].as_array().cloned().unwrap_or_default() {
            let permissions: Vec<Permission> = v["permissions"].as_array()
                .map(|ps| ps.iter().filter_map(|p| p.as_str().and_then(|s| s.parse().ok())).collect())
                .unwrap_or_default();
            let signature = v["download"]["signature"].as_object().map(|sig| Signature {
                algorithm: SignatureAlgorithm::Ed25519,
                key_id: sig["key-id"].as_str().unwrap_or_default().to_owned(),
                value: sig["value"].as_str().unwrap_or_default().to_owned(),
            });
            versions.push(CatalogVersion {
                version: Version::parse(v["version"].as_str().unwrap_or_default())
                    .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?,
                api_version: v["api-version"].as_str().unwrap_or_default().to_owned(),
                download_url: v["download"]["url"].as_str().unwrap_or_default().to_owned(),
                checksum_sha256: v["download"]["sha256"].as_str().unwrap_or_default().to_owned(),
                signature,
                size_bytes: v["download"]["size"].as_u64(),
                permissions,
                released_at: v["released-at"].as_str().map(str::to_owned),
                yanked: v["yanked"].as_bool().unwrap_or(false),
            });
        }
        extensions.push(CatalogExtension {
            id: entry["id"].as_str().unwrap_or_default().to_owned(),
            name: entry["name"].as_str().unwrap_or_default().to_owned(),
            publisher: entry["publisher"]["name"].as_str().unwrap_or_default().to_owned(),
            description: entry["description"].as_str().unwrap_or_default().to_owned(),
            kind,
            license: entry["license"].as_str().unwrap_or_default().to_owned(),
            verified: entry["publisher"]["verified"].as_bool().unwrap_or(false),
            install_count: entry["installs"].as_u64(),
            versions,
        });
    }
    let catalog = Catalog {
        store_id: crate::store::OFFICIAL_STORE_ID.to_owned(),
        fetched_at_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs()),
        extensions,
    };
    catalog.validate(&Store::official())?;
    Ok(catalog)
}

/// Fetch and parse the official registry catalog.
pub fn fetch_official_catalog() -> Result<Catalog> {
    parse_registry_catalog(&fetch(OFFICIAL_CATALOG_URL)?)
}

/// Download, checksum-verify and install one catalog release.
pub fn install_catalog_release(
    extensions_dir: &Path,
    extension: &CatalogExtension,
    release: &CatalogVersion,
) -> Result<Manifest> {
    install_package_bytes(extensions_dir, &extension.id, &release.checksum_sha256, &fetch(&release.download_url)?)
}

/// Download one package archive and install it verified.
pub fn download_and_install(extensions_dir: &Path, id: &str, url: &str, sha256: &str) -> Result<Manifest> {
    install_package_bytes(extensions_dir, id, sha256, &fetch(url)?)
}

/// Whether any default extension is not yet installed on disk
/// (fresh install: defaults must be auto-downloaded).
pub fn defaults_missing(extensions_dir: &Path) -> bool {
    DEFAULT_EXTENSION_IDS.iter().any(|id| {
        !extensions_dir.join(id).join("extension.toml").is_file()
    })
}

fn fetch(url: &str) -> Result<Vec<u8>> {
    static PROVIDER: std::sync::Once = std::sync::Once::new();
    PROVIDER.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
    let mut builder = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(30)));
    if let Ok(proxy) = std::env::var("HTTPS_PROXY").or_else(|_| std::env::var("https_proxy"))
        && let Ok(proxy) = ureq::Proxy::new(&proxy)
    {
        builder = builder.proxy(Some(proxy));
    }
    let agent: ureq::Agent = builder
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
    let mut response = agent
        .get(url)
        .call()
        .map_err(|e| ExtensionError::InvalidCatalog(format!("download {url}: {e}")))?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .read_to_end(&mut bytes)
        .map_err(|e| ExtensionError::InvalidCatalog(format!("read {url}: {e}")))?;
    Ok(bytes)
}

/// Install one verified `.nyawit-ext` (tar.gz) package into
/// `extensions_dir/<id>/`, rejecting absolute or traversing paths.
pub fn install_package_bytes(
    extensions_dir: &Path,
    expected_id: &str,
    expected_sha256: &str,
    bytes: &[u8],
) -> Result<Manifest> {
    let actual = format!("{:x}", Sha256::digest(bytes));
    crate::store::verify_checksum(expected_id, expected_sha256, &actual)?;
    let target = extensions_dir.join(expected_id);
    let staging = extensions_dir.join(format!(".{expected_id}.tmp"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    let decoder = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        let path = entry
            .path()
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?
            .into_owned();
        if path.components().any(|c| !matches!(c, Component::Normal(_))) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(ExtensionError::InvalidCatalog(format!(
                "unsafe package path {path:?}"
            )));
        }
        let out = staging.join(&path);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        }
        let mut file = std::fs::File::create(&out)
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        std::io::copy(&mut entry, &mut file)
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    }
    let manifest_text = std::fs::read_to_string(staging.join("extension.toml"))
        .map_err(|e| ExtensionError::InvalidCatalog(format!("extension.toml: {e}")))?;
    let manifest = Manifest::from_toml(&manifest_text)?;
    if manifest.id != expected_id {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(ExtensionError::InvalidCatalog(format!(
            "package id {:?} != catalog id {expected_id:?}",
            manifest.id
        )));
    }
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&staging, &target)
        .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    Ok(manifest)
}

/// Download and install every default extension from the official
/// registry catalog. Already-installed defaults are refreshed to the
/// catalog's latest stable version.
pub fn install_default_extensions(extensions_dir: &Path) -> Result<Vec<Manifest>> {
    let catalog = fetch_official_catalog()?;
    let mut installed = Vec::new();
    for id in DEFAULT_EXTENSION_IDS {
        let entry = catalog.require(id)?;
        let release = entry.latest_installable()
            .ok_or_else(|| ExtensionError::InvalidCatalog(format!("{id}: no installable version")))?;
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
    fn registry_catalog_parses_into_core_catalog() {
        let json = format!(r#"{{"extensions":[{{"id":"dev.nyawit.theme-hutan","name":"Hutan","kind":"theme","description":"Tema.","publisher":{{"name":"Nyawit Dev","verified":true}},"license":"GPL-3.0-or-later","installs":0,"versions":[{{"version":"0.1.0","api-version":"0.1.0","released-at":"2026-12-24","yanked":false,"permissions":[],"download":{{"url":"https://example.com/a.nyawit-ext","sha256":"{}","size":10,"signature":{{"key-id":"k1","value":"{}"}}}}}}]}}]}}"#, "a".repeat(64), "b".repeat(128));
        let catalog = parse_registry_catalog(json.as_bytes()).unwrap();
        assert_eq!(catalog.extensions.len(), 1);
        assert!(catalog.extensions[0].verified);
        assert_eq!(catalog.extensions[0].versions[0].checksum_sha256.len(), 64);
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
    fn checksum_mismatch_is_rejected() {
        let dir = std::env::temp_dir().join("nyawit-ext-test-mismatch");
        assert!(install_package_bytes(&dir, "dev.nyawit.theme-hutan", &"0".repeat(64), b"x").is_err());
    }
}
