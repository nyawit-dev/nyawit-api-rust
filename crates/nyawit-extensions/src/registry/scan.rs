//! Discovering extensions on disk.
//!
//! A folder of extensions looks like:
//!
//! ```text
//! extensions/
//!   example-auth/extension.toml
//!   my-theme/extension.toml
//! ```
//!
//! [`scan_extensions`] reads every immediate subfolder that contains an
//! `extension.toml`. A broken manifest never hides the healthy ones: it is
//! reported in [`ScanReport::errors`] instead. Pointing the scan at a single
//! extension folder (one that itself contains `extension.toml`) works too.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::error::{ExtensionError, Result};
use crate::manifest::Manifest;

/// The manifest file name inside every extension folder.
pub const MANIFEST_FILE_NAME: &str = "extension.toml";

/// One extension found on disk, with its validated manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredExtension {
    /// The validated manifest.
    pub manifest: Manifest,
    /// The folder the extension lives in.
    pub directory: PathBuf,
    /// The manifest file that was read.
    pub manifest_path: PathBuf,
}

impl DiscoveredExtension {
    /// The entry file (e.g. the `.wasm` module) inside the extension folder,
    /// when the manifest declares one.
    pub fn entry_path(&self) -> Option<PathBuf> {
        self.manifest.entry_path(&self.directory)
    }
}

/// One manifest that could not be loaded during a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanError {
    /// The manifest file (or folder) that failed.
    pub path: PathBuf,
    /// Why it failed, in display form.
    pub message: String,
}

/// The outcome of a scan: what loaded, and what did not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    /// Successfully loaded extensions, sorted by id.
    pub extensions: Vec<DiscoveredExtension>,
    /// Manifests that failed to load, in folder order.
    pub errors: Vec<ScanError>,
}

/// Scan `root` for extensions. See the module docs for the layout.
///
/// Only a `root` that cannot be listed at all is an `Err`; individual broken
/// extensions land in [`ScanReport::errors`]. When two folders declare the
/// same id, the first (in folder-name order) wins and the rest are errors.
pub fn scan_extensions(root: &Path) -> Result<ScanReport> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if root.join(MANIFEST_FILE_NAME).is_file() {
        candidates.push(root.to_path_buf());
    } else {
        let entries = std::fs::read_dir(root).map_err(|source| ExtensionError::Io {
            path: root.to_path_buf(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| ExtensionError::Io {
                path: root.to_path_buf(),
                source,
            })?;
            let path = entry.path();
            if path.is_dir() && path.join(MANIFEST_FILE_NAME).is_file() {
                candidates.push(path);
            }
        }
        candidates.sort();
    }

    let mut report = ScanReport::default();
    let mut seen_ids: HashSet<String> = HashSet::new();
    for directory in candidates {
        let manifest_path = directory.join(MANIFEST_FILE_NAME);
        match Manifest::from_path(&manifest_path) {
            Ok(manifest) if seen_ids.insert(manifest.id.clone()) => {
                report.extensions.push(DiscoveredExtension {
                    manifest,
                    directory,
                    manifest_path,
                });
            }
            Ok(manifest) => report.errors.push(ScanError {
                path: manifest_path,
                message: format!("duplicate extension id {:?}", manifest.id),
            }),
            Err(error) => report.errors.push(ScanError {
                path: manifest_path,
                message: error.to_string(),
            }),
        }
    }
    report
        .extensions
        .sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    Ok(report)
}
