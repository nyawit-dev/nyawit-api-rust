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
use crate::store::{
    Catalog, CatalogExtension, CatalogVersion, Signature, SignatureAlgorithm, Store,
};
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
    let root: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    let entries = root["extensions"]
        .as_array()
        .ok_or_else(|| ExtensionError::InvalidCatalog("catalog has no extensions".into()))?;
    let mut extensions = Vec::new();
    for entry in entries {
        let kind: ExtensionKind = serde_json::from_value(entry["kind"].clone())
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        let mut versions = Vec::new();
        for v in entry["versions"].as_array().cloned().unwrap_or_default() {
            let permissions: Vec<Permission> = v["permissions"]
                .as_array()
                .map(|ps| {
                    ps.iter()
                        .filter_map(|p| p.as_str().and_then(|s| s.parse().ok()))
                        .collect()
                })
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
                checksum_sha256: v["download"]["sha256"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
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
            publisher: entry["publisher"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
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
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs()),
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
    install_package_bytes(
        extensions_dir,
        &extension.id,
        &release.checksum_sha256,
        &fetch(&release.download_url)?,
    )
}

/// Download one package archive and install it verified.
pub fn download_and_install(
    extensions_dir: &Path,
    id: &str,
    url: &str,
    sha256: &str,
) -> Result<Manifest> {
    install_package_bytes(extensions_dir, id, sha256, &fetch(url)?)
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
            (manifest.id == *id).then_some(manifest)
        })
        .collect()
}

fn fetch(url: &str) -> Result<Vec<u8>> {
    static PROVIDER: std::sync::Once = std::sync::Once::new();
    PROVIDER.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
    let mut builder =
        ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(30)));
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
        .take(MAX_PACKAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| ExtensionError::InvalidCatalog(format!("read {url}: {e}")))?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(ExtensionError::InvalidCatalog(format!(
            "download {url}: package larger than {MAX_PACKAGE_BYTES} bytes"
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

/// Install one verified `.nyawit-ext` (tar.gz) package into
/// `extensions_dir/<id>/`. The WASM sandbox does not cover archive
/// extraction (the Zed unpack case), so extraction itself rejects
/// absolute/traversing paths, symlink/hardlink/device entries, and
/// oversized archives/files/totals. Unpacking happens in staging;
/// the previous install is only swapped out once the new manifest
/// validates, and is restored if the swap fails — a failed or
/// partial install never destroys the working copy.
pub fn install_package_bytes(
    extensions_dir: &Path,
    expected_id: &str,
    expected_sha256: &str,
    bytes: &[u8],
) -> Result<Manifest> {
    install_package_bytes_limited(
        extensions_dir,
        expected_id,
        expected_sha256,
        bytes,
        MAX_PACKAGE_FILE_BYTES,
        MAX_PACKAGE_UNPACKED_BYTES,
    )
}

fn install_package_bytes_limited(
    extensions_dir: &Path,
    expected_id: &str,
    expected_sha256: &str,
    bytes: &[u8],
    max_file_bytes: u64,
    max_unpacked_bytes: u64,
) -> Result<Manifest> {
    let result = install_package_bytes_inner(
        extensions_dir,
        expected_id,
        expected_sha256,
        bytes,
        max_file_bytes,
        max_unpacked_bytes,
    );
    if result.is_err() {
        // No partial install is left behind, whatever failed.
        let _ = std::fs::remove_dir_all(extensions_dir.join(format!(".{expected_id}.tmp")));
    }
    result
}

fn install_package_bytes_inner(
    extensions_dir: &Path,
    expected_id: &str,
    expected_sha256: &str,
    bytes: &[u8],
    max_file_bytes: u64,
    max_unpacked_bytes: u64,
) -> Result<Manifest> {
    if !crate::manifest::valid_extension_id(expected_id) {
        return Err(ExtensionError::InvalidId(expected_id.to_owned()));
    }
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(ExtensionError::InvalidCatalog(format!(
            "package larger than {MAX_PACKAGE_BYTES} bytes"
        )));
    }
    let actual = format!("{:x}", Sha256::digest(bytes));
    crate::store::verify_checksum(expected_id, expected_sha256, &actual)?;
    let target = extensions_dir.join(expected_id);
    let staging = extensions_dir.join(format!(".{expected_id}.tmp"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    let decoder = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    let mut entry_count = 0usize;
    let mut unpacked_bytes = 0u64;
    for entry in entries {
        let mut entry = entry.map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
        entry_count += 1;
        let reject = |staging: &Path, why: String| {
            let _ = std::fs::remove_dir_all(staging);
            ExtensionError::InvalidCatalog(why)
        };
        if entry_count > MAX_PACKAGE_ENTRIES {
            return Err(reject(&staging, "package has too many entries".into()));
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
                &staging,
                format!("unsafe package entry type {entry_type:?}"),
            ));
        }
        let declared_size = entry.header().size().unwrap_or(0);
        if declared_size > max_file_bytes {
            return Err(reject(
                &staging,
                format!("package file larger than {max_file_bytes} bytes"),
            ));
        }
        unpacked_bytes = unpacked_bytes.saturating_add(declared_size);
        if unpacked_bytes > max_unpacked_bytes {
            return Err(reject(
                &staging,
                format!("package unpacks to more than {max_unpacked_bytes} bytes"),
            ));
        }
        let path = entry
            .path()
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?
            .into_owned();
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            let _ = std::fs::remove_dir_all(&staging);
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
                &staging,
                format!("package file larger than {max_file_bytes} bytes"),
            ));
        }
    }
    let manifest_text = std::fs::read_to_string(staging.join("extension.toml")).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        ExtensionError::InvalidCatalog(format!("extension.toml: {e}"))
    })?;
    let manifest = Manifest::from_toml(&manifest_text).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&staging);
    })?;
    if manifest.id != expected_id {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(ExtensionError::InvalidCatalog(format!(
            "package id {:?} != catalog id {expected_id:?}",
            manifest.id
        )));
    }
    // Swap with a backup: if moving the new copy in fails, the
    // previous install goes back instead of vanishing.
    let backup = extensions_dir.join(format!(".{expected_id}.bak"));
    let _ = std::fs::remove_dir_all(&backup);
    let had_target = target.exists();
    if had_target {
        std::fs::rename(&target, &backup)
            .map_err(|e| ExtensionError::InvalidCatalog(e.to_string()))?;
    }
    match std::fs::rename(&staging, &target) {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(&backup);
            Ok(manifest)
        }
        Err(error) => {
            if had_target {
                let _ = std::fs::rename(&backup, &target);
            }
            let _ = std::fs::remove_dir_all(&staging);
            Err(ExtensionError::InvalidCatalog(error.to_string()))
        }
    }
}

/// Download and install every default extension from the official
/// registry catalog. Already-installed defaults are refreshed to the
/// catalog's latest stable version.
pub fn install_default_extensions(extensions_dir: &Path) -> Result<Vec<Manifest>> {
    let catalog = fetch_official_catalog()?;
    let mut installed = Vec::new();
    for id in DEFAULT_EXTENSION_IDS {
        let entry = catalog.require(id)?;
        let release = entry.latest_installable().ok_or_else(|| {
            ExtensionError::InvalidCatalog(format!("{id}: no installable version"))
        })?;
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
        let json = format!(
            r#"{{"extensions":[{{"id":"dev.nyawit.theme-hutan","name":"Hutan","kind":"theme","description":"Tema.","publisher":{{"name":"Nyawit Dev","verified":true}},"license":"GPL-3.0-or-later","installs":0,"versions":[{{"version":"0.1.0","api-version":"0.1.0","released-at":"2026-12-24","yanked":false,"permissions":[],"download":{{"url":"https://example.com/a.nyawit-ext","sha256":"{}","size":10,"signature":{{"key-id":"k1","value":"{}"}}}}}}]}}]}}"#,
            "a".repeat(64),
            "b".repeat(128)
        );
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
    fn installed_default_manifests_reads_only_matching_defaults() {
        let dir = std::env::temp_dir().join(format!("nyawit-ext-manifests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pack = dir.join("dev.nyawit.snippets-dasar");
        std::fs::create_dir_all(&pack).expect("pack dir");
        std::fs::write(
            pack.join("extension.toml"),
            "id = \"dev.nyawit.snippets-dasar\"\nname = \"Snippet Dasar\"\nversion = \"0.1.0\"\napi-version = \"0.1.0\"\nkind = \"snippets\"\ndescription = \"Snippet.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n",
        )
        .expect("manifest");
        // A folder whose manifest claims another id is not trusted.
        let other = dir.join("dev.nyawit.theme-hutan");
        std::fs::create_dir_all(&other).expect("other dir");
        std::fs::write(
            other.join("extension.toml"),
            "id = \"dev.nyawit.theme-siang\"\nname = \"Siang\"\nversion = \"0.1.0\"\napi-version = \"0.1.0\"\nkind = \"theme\"\ndescription = \"Tema.\"\nauthor = \"Nyawit Dev\"\nlicense = \"GPL-3.0-or-later\"\npermissions = []\n",
        )
        .expect("other manifest");
        let manifests = installed_default_manifests(&dir);
        assert_eq!(manifests.len(), 1);
        assert_eq!(manifests[0].id, "dev.nyawit.snippets-dasar");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn manifest_toml(id: &str, api: &str, license: &str) -> String {
        format!(
            "id = \"{id}\"\nname = \"Uji\"\nversion = \"0.1.0\"\napi-version = \"{api}\"\nkind = \"theme\"\ndescription = \"Tema uji.\"\nauthor = \"Nyawit Dev\"\nlicense = \"{license}\"\npermissions = []\n"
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
        format!("{:x}", Sha256::digest(bytes))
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
        let id = "dev.nyawit.theme-hutan";
        let good = package(&[
            (
                "extension.toml",
                manifest_toml(id, "0.1.0", "MIT").as_bytes(),
                tar::EntryType::Regular,
                None,
            ),
            ("theme.json", b"{}", tar::EntryType::Regular, None),
        ]);
        install_package_bytes(&dir, id, &sha(&good), &good).expect("good install");
        assert!(dir.join(id).join("theme.json").is_file());

        // Path traversal out of the staging folder.
        let evil = package(&[
            (
                "extension.toml",
                manifest_toml(id, "0.1.0", "MIT").as_bytes(),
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
                manifest_toml(id, "0.1.0", "MIT").as_bytes(),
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
                manifest_toml(id, "0.1.0", "MIT").as_bytes(),
                tar::EntryType::Regular,
                None,
            ),
            ("big.bin", &[7u8; 64], tar::EntryType::Regular, None),
        ]);
        assert!(install_package_bytes_limited(&dir, id, &sha(&big), &big, 16, 1024).is_err());

        // Corrupt archive and checksum mismatch: old install intact.
        assert!(install_package_bytes(&dir, id, &sha(b"junk"), b"junk").is_err());
        assert!(install_package_bytes(&dir, id, &"0".repeat(64), &good).is_err());
        assert!(
            dir.join(id).join("theme.json").is_file(),
            "old install survives"
        );
        assert!(!dir.join(format!(".{id}.tmp")).exists(), "staging cleaned");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unpack_rejects_id_mismatch_newer_api_and_missing_license() {
        let dir = temp_ext_dir("manifest-gates");
        let id = "dev.nyawit.theme-hutan";
        for (label, toml) in [
            (
                "id mismatch",
                manifest_toml("dev.nyawit.theme-siang", "0.1.0", "MIT"),
            ),
            // API newer than the host's 0.1.0 WIT contract: refused
            // honestly, never a crash (Zed picks a linker per
            // version; this host has exactly one contract so far).
            ("newer api", manifest_toml(id, "0.2.0", "MIT")),
            ("no license", manifest_toml(id, "0.1.0", "")),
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
    fn checksum_mismatch_is_rejected() {
        let dir = std::env::temp_dir().join("nyawit-ext-test-mismatch");
        assert!(
            install_package_bytes(&dir, "dev.nyawit.theme-hutan", &"0".repeat(64), b"x").is_err()
        );
    }
}
