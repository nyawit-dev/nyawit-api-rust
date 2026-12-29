// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//! Dev/local extensions: install an extension straight from a
//! folder on disk (the Zed "dev extension" case), including
//! overriding an already-installed extension with the same id.
//!
//! A local install is never presented as verified or official:
//! the record's source is [`crate::InstallSource::Local`], and
//! the caller must run the same permission consent as a store
//! install first (see
//! [`crate::InstalledRegistry::prepare_local_install`]).
//!
//! Safety, mirroring package unpack in [`crate::registry`]: the
//! manifest is validated before anything is copied, symlinks and
//! special files are refused (a link inside the folder must never
//! pull files from outside it into the install), entry/file/total
//! size limits match the package limits, the copy lands in
//! staging, and the previous install is only swapped out once the
//! staged copy validates — restored if the swap fails. The
//! source folder itself is never modified or deleted, and a
//! source inside (or containing) the extensions directory is
//! refused so an install can never copy or replace itself.

use std::path::{Path, PathBuf};

use crate::error::{ExtensionError, Result};
use crate::manifest::Manifest;
use crate::registry::{
    MAX_PACKAGE_ENTRIES, MAX_PACKAGE_FILE_BYTES, MAX_PACKAGE_UNPACKED_BYTES, check_payload_present,
    remove_path_all, staging_path, swap_staging_into_place,
};

fn invalid(reason: String) -> ExtensionError {
    ExtensionError::InvalidCatalog(reason)
}

/// Read and validate the manifest of a local extension folder
/// without installing anything. The folder must contain a plain
/// (non-symlink) `extension.toml`, and a declared `entry` file
/// must exist as a plain file inside it.
pub fn inspect_local_extension(source_dir: &Path) -> Result<Manifest> {
    let source = canonical_source(source_dir)?;
    let manifest_path = source.join("extension.toml");
    let metadata = std::fs::symlink_metadata(&manifest_path).map_err(|e| {
        invalid(format!(
            "local extension folder {} has no readable extension.toml: {e}",
            source.display()
        ))
    })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(invalid(format!(
            "extension.toml in {} must be a plain file, not a link",
            source.display()
        )));
    }
    let manifest = Manifest::from_path(&manifest_path)?;
    if let Some(entry) = &manifest.entry {
        let entry_path = source.join(entry);
        let metadata = std::fs::symlink_metadata(&entry_path).map_err(|e| {
            invalid(format!(
                "local extension {:?} declares entry {entry:?} but it cannot be read: {e}",
                manifest.id
            ))
        })?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(invalid(format!(
                "entry {entry:?} of local extension {:?} must be a plain file, not a link",
                manifest.id
            )));
        }
    }
    Ok(manifest)
}

/// Install the local extension folder at `source_dir` into
/// `extensions_dir/<id>/`, replacing any previous install with
/// the same id (store-installed or local) only after the staged
/// copy validates. Returns the installed manifest. Consent is
/// the caller's job and must happen before this is called; this
/// function only moves files, it records nothing.
pub fn install_local_extension(extensions_dir: &Path, source_dir: &Path) -> Result<Manifest> {
    let manifest = inspect_local_extension(source_dir)?;
    install_local_extension_checked(extensions_dir, source_dir, &manifest)
}

/// Like [`install_local_extension`], but the folder must still
/// declare exactly `expected` — the manifest the user approved.
/// Consent was given for that id, version, kind and permission
/// set; a folder edited between approval and copying (wider
/// permissions, another version) is refused with the previous
/// install untouched, never landed under the old approval and
/// recorded as the approved manifest.
pub fn install_local_extension_checked(
    extensions_dir: &Path,
    source_dir: &Path,
    expected: &Manifest,
) -> Result<Manifest> {
    let manifest = inspect_local_extension(source_dir)?;
    if manifest != *expected {
        return Err(invalid(format!(
            "local extension changed since it was approved (approved {:?} v{} with {:?}, folder now declares {:?} v{} with {:?}); nothing was installed",
            expected.id,
            expected.version,
            expected
                .permissions
                .iter()
                .map(|permission| permission.as_str())
                .collect::<Vec<_>>(),
            manifest.id,
            manifest.version,
            manifest
                .permissions
                .iter()
                .map(|permission| permission.as_str())
                .collect::<Vec<_>>()
        )));
    }
    let source = canonical_source(source_dir)?;
    std::fs::create_dir_all(extensions_dir).map_err(|e| invalid(e.to_string()))?;
    let extensions_root = extensions_dir
        .canonicalize()
        .map_err(|e| invalid(e.to_string()))?;
    if source == extensions_root
        || source.starts_with(&extensions_root)
        || extensions_root.starts_with(&source)
    {
        return Err(invalid(format!(
            "local extension folder {} overlaps the extensions directory {}; install from a folder outside it",
            source.display(),
            extensions_root.display()
        )));
    }
    let staging = staging_path(extensions_dir, &manifest.id);
    let result = stage_local_copy(&source, &staging, &manifest)
        .and_then(|()| swap_staging_into_place(extensions_dir, &manifest.id, &staging));
    if result.is_err() {
        let _ = remove_path_all(&staging);
    }
    result.map(|()| manifest)
}

fn canonical_source(source_dir: &Path) -> Result<PathBuf> {
    let source = source_dir.canonicalize().map_err(|e| {
        invalid(format!(
            "local extension folder {} cannot be opened: {e}",
            source_dir.display()
        ))
    })?;
    if !source.is_dir() {
        return Err(invalid(format!(
            "local extension path {} is not a folder",
            source.display()
        )));
    }
    Ok(source)
}

/// Copy `source` into a fresh `staging` folder under the package
/// limits, then re-validate the staged manifest (the folder
/// could have changed between inspection and copying).
fn stage_local_copy(source: &Path, staging: &Path, expected: &Manifest) -> Result<()> {
    let _ = remove_path_all(staging);
    std::fs::create_dir_all(staging).map_err(|e| invalid(e.to_string()))?;
    let mut entry_count = 0usize;
    let mut total_bytes = 0u64;
    // (directory to walk, its path relative to the source root)
    let mut stack: Vec<(PathBuf, PathBuf)> = vec![(source.to_path_buf(), PathBuf::new())];
    while let Some((dir, relative)) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| invalid(e.to_string()))?;
        for entry in entries {
            let entry = entry.map_err(|e| invalid(e.to_string()))?;
            let name = entry.file_name();
            // Version-control internals are not part of the
            // extension and may contain links/hooks; never copy.
            if relative.as_os_str().is_empty() && name == ".git" {
                continue;
            }
            // Same name rules as package unpack: a folder that only
            // installs safely on Linux (Windows reserved names, ADS
            // colons, trailing dots) must not become a different
            // tree on Windows.
            if !name
                .to_str()
                .is_some_and(crate::registry::safe_package_component)
            {
                return Err(invalid(format!(
                    "local extension contains an unsafe file name ({name:?}); Windows reserved names, ':' and trailing dots/spaces are refused"
                )));
            }
            entry_count += 1;
            if entry_count > MAX_PACKAGE_ENTRIES {
                return Err(invalid("local extension folder has too many files".into()));
            }
            let file_type = entry.file_type().map_err(|e| invalid(e.to_string()))?;
            let child_relative = relative.join(&name);
            if file_type.is_symlink() {
                return Err(invalid(format!(
                    "local extension contains a symlink ({}); links are refused so nothing outside the folder can be pulled in",
                    child_relative.display()
                )));
            }
            if file_type.is_dir() {
                std::fs::create_dir_all(staging.join(&child_relative))
                    .map_err(|e| invalid(e.to_string()))?;
                stack.push((entry.path(), child_relative));
            } else if file_type.is_file() {
                let size = entry.metadata().map_err(|e| invalid(e.to_string()))?.len();
                if size > MAX_PACKAGE_FILE_BYTES {
                    return Err(invalid(format!(
                        "local extension file {} is larger than {MAX_PACKAGE_FILE_BYTES} bytes",
                        child_relative.display()
                    )));
                }
                total_bytes = total_bytes.saturating_add(size);
                if total_bytes > MAX_PACKAGE_UNPACKED_BYTES {
                    return Err(invalid(format!(
                        "local extension folder is larger than {MAX_PACKAGE_UNPACKED_BYTES} bytes in total"
                    )));
                }
                let copied = std::fs::copy(entry.path(), staging.join(&child_relative))
                    .map_err(|e| invalid(e.to_string()))?;
                if copied != size {
                    return Err(invalid(format!(
                        "local extension file {} changed while copying",
                        child_relative.display()
                    )));
                }
            } else {
                return Err(invalid(format!(
                    "local extension contains a special file ({}); only plain files and folders are installed",
                    child_relative.display()
                )));
            }
        }
    }
    let staged = Manifest::from_path(&staging.join("extension.toml"))?;
    // The whole manifest, not just id and version: consent was
    // given for exactly these permissions, kind and entry, so a
    // folder edited between approval and copying must not land
    // a wider grant under the old approval.
    if staged != *expected {
        return Err(invalid(format!(
            "local extension changed while copying (was {:?} v{}, staged {:?} v{}); nothing was installed",
            expected.id, expected.version, staged.id, staged.version
        )));
    }
    if let Some(entry) = &staged.entry
        && !staging.join(entry).is_file()
    {
        return Err(invalid(format!(
            "local extension {:?} declares entry {entry:?} but it is missing from the folder",
            staged.id
        )));
    }
    // The payload the kind is consumed through must load, so
    // a local install never lands a record that is already
    // corrupt (a theme folder without theme.json, an empty
    // snippet pack, a non-WASM guest).
    check_payload_present(staging, &staged)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nyawit-ext-local-{label}-{}-{}",
            std::process::id(),
            label.len()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_extension(dir: &Path, id: &str, version: &str, payload: &str) {
        std::fs::create_dir_all(dir).expect("extension dir");
        std::fs::write(
            dir.join("extension.toml"),
            format!(
                "id = \"{id}\"\nname = \"Local Test\"\nversion = \"{version}\"\napi-version = \"0.4.0\"\nkind = \"theme\"\ndescription = \"Local theme.\"\nauthor = \"Developer\"\nlicense = \"MIT\"\npermissions = []\n"
            ),
        )
        .expect("manifest");
        std::fs::write(dir.join("theme.json"), payload).expect("payload");
    }

    #[test]
    fn local_install_overrides_same_id_and_keeps_source() {
        let root = temp_dir("override");
        let extensions = root.join("extensions");
        let first = root.join("dev-a");
        let second = root.join("dev-b");
        write_extension(
            &first,
            "dev.example.theme",
            "1.0.0",
            "{\"colors\":{\"background\":\"#101a12\",\"surface\":\"#18241a\",\"primary\":\"#7fb069\",\"text\":\"#e6f0e4\"}}",
        );
        write_extension(
            &second,
            "dev.example.theme",
            "2.0.0",
            "{\"colors\":{\"background\":\"#f6f8f3\",\"surface\":\"#ffffff\",\"primary\":\"#3d7a34\",\"text\":\"#1b261a\"}}",
        );

        let manifest = install_local_extension(&extensions, &first).expect("first install");
        assert_eq!(manifest.version, "1.0.0");
        // Same id again (the dev override): payload replaced.
        let manifest = install_local_extension(&extensions, &second).expect("override install");
        assert_eq!(manifest.version, "2.0.0");
        let installed = extensions.join("dev.example.theme");
        assert_eq!(
            std::fs::read_to_string(installed.join("theme.json")).expect("payload"),
            "{\"colors\":{\"background\":\"#f6f8f3\",\"surface\":\"#ffffff\",\"primary\":\"#3d7a34\",\"text\":\"#1b261a\"}}"
        );
        let leftovers: Vec<String> = std::fs::read_dir(&extensions)
            .expect("extensions dir")
            .filter_map(std::result::Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "no staging leftovers: {leftovers:?}");
        // The source folders are untouched.
        assert!(first.join("theme.json").is_file());
        assert!(second.join("theme.json").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_install_refuses_symlinks_overlap_and_bad_manifests() {
        let root = temp_dir("refuse");
        let extensions = root.join("extensions");
        let source = root.join("dev");
        write_extension(
            &source,
            "dev.example.theme",
            "1.0.0",
            "{\"colors\":{\"background\":\"#101a12\",\"surface\":\"#18241a\",\"primary\":\"#7fb069\",\"text\":\"#e6f0e4\"}}",
        );
        install_local_extension(&extensions, &source).expect("good install");

        // A symlink inside the folder refuses the whole install
        // and the previous copy stays.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", source.join("link")).expect("symlink");
            assert!(install_local_extension(&extensions, &source).is_err());
            assert!(
                extensions
                    .join("dev.example.theme")
                    .join("theme.json")
                    .is_file(),
                "previous install survives a refused override"
            );
            std::fs::remove_file(source.join("link")).expect("remove symlink");
        }

        // Installing from inside the extensions directory (or a
        // folder containing it) is refused.
        let inside = extensions.join("dev.example.theme");
        assert!(install_local_extension(&extensions, &inside).is_err());
        assert!(install_local_extension(&extensions, &root).is_err());

        // Missing/invalid manifest and missing entry refuse
        // before anything is copied.
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).expect("empty dir");
        assert!(inspect_local_extension(&empty).is_err());
        let no_entry = root.join("no-entry");
        std::fs::create_dir_all(&no_entry).expect("dir");
        std::fs::write(
            no_entry.join("extension.toml"),
            "id = \"dev.example.auth\"\nname = \"Auth\"\nversion = \"0.1.0\"\napi-version = \"0.4.0\"\nkind = \"auth\"\ndescription = \"Auth.\"\nauthor = \"Developer\"\nlicense = \"MIT\"\npermissions = [\"auth.sign\"]\nentry = \"auth.wasm\"\n",
        )
        .expect("manifest");
        assert!(inspect_local_extension(&no_entry).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn checked_local_install_refuses_a_manifest_changed_since_approval() {
        let root = temp_dir("checked");
        let extensions = root.join("extensions");
        let source = root.join("dev");
        write_extension(
            &source,
            "dev.example.theme",
            "1.0.0",
            "{\"colors\":{\"background\":\"#101a12\",\"surface\":\"#18241a\",\"primary\":\"#7fb069\",\"text\":\"#e6f0e4\"}}",
        );
        let approved = inspect_local_extension(&source).expect("inspect approved");
        install_local_extension_checked(&extensions, &source, &approved)
            .expect("approved manifest installs");

        // The folder is edited after approval (new version and
        // payload): the checked install refuses and the copy
        // that was approved stays exactly as it was.
        write_extension(
            &source,
            "dev.example.theme",
            "2.0.0",
            "{\"colors\":{\"background\":\"#f6f8f3\",\"surface\":\"#ffffff\",\"primary\":\"#3d7a34\",\"text\":\"#1b261a\"}}",
        );
        assert!(
            install_local_extension_checked(&extensions, &source, &approved).is_err(),
            "a changed manifest must not land under the old approval"
        );
        assert_eq!(
            std::fs::read_to_string(extensions.join("dev.example.theme").join("theme.json"))
                .expect("previous payload"),
            "{\"colors\":{\"background\":\"#101a12\",\"surface\":\"#18241a\",\"primary\":\"#7fb069\",\"text\":\"#e6f0e4\"}}"
        );
        // A folder whose payload does not load (theme without
        // theme.json) is refused too: no already-corrupt
        // record lands.
        std::fs::remove_file(source.join("theme.json")).expect("remove payload");
        let approved = inspect_local_extension(&source).expect("inspect payload-less");
        assert!(
            install_local_extension_checked(&extensions, &source, &approved).is_err(),
            "a theme folder without theme.json must not install"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_install_skips_git_internals() {
        let root = temp_dir("git");
        let extensions = root.join("extensions");
        let source = root.join("dev");
        write_extension(
            &source,
            "dev.example.theme",
            "1.0.0",
            "{\"colors\":{\"background\":\"#101a12\",\"surface\":\"#18241a\",\"primary\":\"#7fb069\",\"text\":\"#e6f0e4\"}}",
        );
        std::fs::create_dir_all(source.join(".git")).expect("git dir");
        std::fs::write(source.join(".git").join("config"), "secret-ish").expect("git config");
        install_local_extension(&extensions, &source).expect("install");
        assert!(
            !extensions.join("dev.example.theme").join(".git").exists(),
            ".git is never copied into an install"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
