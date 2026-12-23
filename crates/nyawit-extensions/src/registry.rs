//! Default extensions live in the `nyawit-extensions` registry
//! repository, not in this application repository. The application
//! downloads the official catalog, then only the chosen `.nyawit-ext`
//! packages, verifies SHA-256, and installs them under the user's
//! extensions directory.

use std::io::Read;
use std::path::{Component, Path};

use sha2::{Digest, Sha256};

use crate::error::{ExtensionError, Result};
use crate::manifest::Manifest;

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

fn fetch(url: &str) -> Result<Vec<u8>> {
    let mut response = ureq::get(url)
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
    let catalog: serde_json::Value = serde_json::from_slice(&fetch(OFFICIAL_CATALOG_URL)?)
        .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    let extensions = catalog["extensions"]
        .as_array()
        .ok_or_else(|| ExtensionError::InvalidCatalog("catalog has no extensions".into()))?;
    let mut installed = Vec::new();
    for id in DEFAULT_EXTENSION_IDS {
        let entry = extensions
            .iter()
            .find(|e| e["id"] == id)
            .ok_or_else(|| ExtensionError::CatalogExtensionNotFound(id.to_owned()))?;
        let latest = entry["latest-stable"].as_str().unwrap_or_default();
        let version = entry["versions"]
            .as_array()
            .and_then(|vs| vs.iter().find(|v| v["version"] == latest))
            .ok_or_else(|| ExtensionError::InvalidCatalog(format!("{id}: no latest stable")))?;
        let url = version["download"]["url"].as_str().unwrap_or_default();
        let sha = version["download"]["sha256"].as_str().unwrap_or_default();
        installed.push(install_package_bytes(
            extensions_dir,
            id,
            sha,
            &fetch(url)?,
        )?);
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
    fn checksum_mismatch_is_rejected() {
        let dir = std::env::temp_dir().join("nyawit-ext-test-mismatch");
        assert!(install_package_bytes(&dir, "dev.nyawit.theme-hutan", &"0".repeat(64), b"x").is_err());
    }
}
