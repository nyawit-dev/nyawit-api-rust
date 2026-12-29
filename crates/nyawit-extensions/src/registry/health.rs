//! Payload health: is what is on disk still the extension the
//! installed record says it is?
//!
//! A record can outlive its payload — a download that never
//! landed, a half-deleted folder, a hand-edited `theme.json`, a
//! swapped manifest. The loaders already refuse such payloads
//! surface by surface (theme falls back, snippets come up empty,
//! auth fails closed), but nothing named the state, so the only
//! way out was uninstall + install again. [`check_installed_payload`]
//! names it: healthy, or corrupt with the reason, so the panel can
//! offer a one-click repair ([`crate::InstalledRegistry::prepare_repair`])
//! that re-downloads exactly the recorded version.
//!
//! The check is read-only and cheap: the manifest must parse and
//! agree with the record (id, kind, version, and no permission or
//! capability the user has not granted), and the payload the kind is consumed
//! through must load — `theme.json` / `icons.json` /
//! `snippets.json` through their real parsers, a code kind's entry
//! file present, non-empty, and really a WASM module when it
//! claims to be one. It does not re-verify the archive checksum:
//! the archive is gone after unpacking, and pretending otherwise
//! would be a false claim. Repair re-downloads and checksum-
//! verifies a fresh archive, which is the actual fix.

use std::io::Read as _;
use std::path::Path;

use crate::installed::InstalledExtension;
use crate::manifest::{ExtensionKind, Manifest};

/// Whether an installed extension's payload on disk is usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionHealth {
    /// Manifest and payload agree with the record and load.
    Healthy,
    /// Something on disk is missing, unreadable or disagrees with
    /// the record; the reason is fit to show the user.
    Corrupt {
        /// Why the payload cannot be used as installed.
        reason: String,
    },
}

impl ExtensionHealth {
    /// Whether the payload is usable as installed.
    pub fn is_healthy(&self) -> bool {
        matches!(self, ExtensionHealth::Healthy)
    }

    /// The corruption reason, when corrupt.
    pub fn corrupt_reason(&self) -> Option<&str> {
        match self {
            ExtensionHealth::Healthy => None,
            ExtensionHealth::Corrupt { reason } => Some(reason),
        }
    }
}

fn corrupt(reason: String) -> ExtensionHealth {
    ExtensionHealth::Corrupt { reason }
}

/// Check the payload of `record` under `extensions_dir/<id>/`.
/// Built-ins ship with the application and have no payload folder
/// to corrupt, so they always read healthy.
#[allow(clippy::too_many_lines)]
pub fn check_installed_payload(
    extensions_dir: &Path,
    record: &InstalledExtension,
) -> ExtensionHealth {
    if record.is_builtin() {
        return ExtensionHealth::Healthy;
    }
    let dir = extensions_dir.join(&record.id);
    // A symlinked install folder, manifest or payload is not
    // the payload that was installed: it reads whatever the
    // link points at today. Package/local installs never create
    // links, so one appearing afterwards is corruption (or
    // tampering), never a healthy extension.
    for (path, what) in [
        (dir.clone(), "its folder"),
        (dir.join("extension.toml"), "its manifest"),
    ] {
        if std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return corrupt(format!("{what} is a symlink, not the installed files"));
        }
    }
    let manifest = match Manifest::from_path(&dir.join("extension.toml")) {
        Ok(manifest) => manifest,
        Err(error) => {
            return corrupt(format!("its files are missing or unreadable ({error})"));
        }
    };
    if manifest.id != record.id {
        return corrupt(format!(
            "its folder holds a different extension ({})",
            manifest.id
        ));
    }
    if manifest.kind != record.kind {
        return corrupt(format!(
            "its folder holds a {} extension, not the {} that was installed",
            manifest.kind, record.kind
        ));
    }
    match crate::version::Version::parse(&manifest.version) {
        Ok(version) if version == record.version => {}
        Ok(version) => {
            return corrupt(format!(
                "its files are v{version}, but v{} is the installed version",
                record.version
            ));
        }
        Err(error) => return corrupt(format!("its manifest version is unreadable ({error})")),
    }
    // A payload asking for more than the user granted must never
    // run under the old grant; that is corruption (or tampering),
    // and repair re-asks before granting anything new.
    let ungranted: Vec<&str> = manifest
        .permissions
        .iter()
        .filter(|permission| !record.granted_permissions.contains(permission))
        .map(|permission| permission.as_str())
        .collect();
    if !ungranted.is_empty() {
        return corrupt(format!(
            "its files ask for permissions that were never granted ({})",
            ungranted.join(", ")
        ));
    }
    let granted_capabilities = record.granted_capability_set();
    let ungranted_caps: Vec<&str> = manifest
        .all_capabilities()
        .iter()
        .filter(|cap| !granted_capabilities.contains(cap))
        .map(|cap| cap.as_str())
        .collect();
    if !ungranted_caps.is_empty() {
        return corrupt(format!(
            "its files declare capabilities that were never granted ({})",
            ungranted_caps.join(", ")
        ));
    }
    let mut payload_files: Vec<String> = manifest
        .theme_paths()
        .into_iter()
        .chain(manifest.icon_theme_paths())
        .chain(manifest.snippets_paths())
        .chain(manifest.component_style_paths())
        .map(str::to_owned)
        .collect();
    if payload_files.is_empty()
        && let Some(file) = match record.kind {
            ExtensionKind::Theme => Some("theme.json"),
            ExtensionKind::Icons => Some("icons.json"),
            ExtensionKind::Snippets => Some("snippets.json"),
            _ => None,
        }
    {
        payload_files.push(file.to_owned());
    }
    for file in &payload_files {
        let mut walked = dir.clone();
        for component in Path::new(file).components() {
            walked.push(component);
            if std::fs::symlink_metadata(&walked)
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
            {
                return corrupt(format!(
                    "its payload {file} is a symlink, not the installed file"
                ));
            }
        }
    }
    if manifest.has_capability(ExtensionKind::Theme)
        && let Err(error) = crate::data::load_all_themes(extensions_dir, &record.id)
    {
        return corrupt(format!("its theme payload cannot be loaded ({error})"));
    }
    if manifest.has_capability(ExtensionKind::Icons)
        && let Err(error) = crate::data::load_all_icon_packs(extensions_dir, &record.id)
    {
        return corrupt(format!("its icon payload cannot be loaded ({error})"));
    }
    if manifest.has_capability(ExtensionKind::Component)
        && let Err(error) = crate::data::load_all_component_styles(extensions_dir, &record.id)
    {
        return corrupt(format!(
            "its component style payload cannot be loaded ({error})"
        ));
    }
    if manifest.has_capability(ExtensionKind::Snippets) {
        match crate::snippets::load_snippets(extensions_dir, &record.id) {
            Ok(snippets) if !snippets.is_empty() => {}
            Ok(_) => return corrupt("its snippet pack is empty".to_owned()),
            Err(error) => {
                return corrupt(format!("its snippet payload cannot be loaded ({error})"));
            }
        }
    }
    if manifest.entry.is_some() {
        return check_entry(&dir, &manifest);
    }
    ExtensionHealth::Healthy
}

/// Code kinds (and a component that declares an entry): the entry
/// file must exist inside the folder, be non-empty, and carry the
/// WASM magic when it is a `.wasm` module — a truncated or swapped
/// guest is corrupt here, not a surprise at first send.
fn check_entry(dir: &Path, manifest: &Manifest) -> ExtensionHealth {
    let Some(entry) = &manifest.entry else {
        // Only `component` may omit the entry (data-only styles);
        // manifest validation already refused the rest.
        return ExtensionHealth::Healthy;
    };
    let Some(path) = manifest.entry_path(dir) else {
        return corrupt("its entry file is not declared".to_owned());
    };
    // No component of the entry path may be a symlink: the
    // guest that runs must be the file inside this folder, not
    // whatever a link planted afterwards points at.
    let mut walked = dir.to_path_buf();
    for component in std::path::Path::new(entry).components() {
        walked.push(component);
        if std::fs::symlink_metadata(&walked)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return corrupt(format!(
                "its entry file {entry} is reached through a symlink"
            ));
        }
    }
    // Header only: the health check runs over every installed
    // extension when the panel opens, and a guest module can be
    // tens of megabytes — reading it whole to check four magic
    // bytes made opening the panel pay for every payload.
    let mut header = [0u8; 4];
    let read = std::fs::File::open(&path).and_then(|mut file| {
        let len = file.metadata()?.len();
        let taken = file.read(&mut header)?;
        Ok((len, taken))
    });
    let (len, taken) = match read {
        Ok(pair) => pair,
        Err(error) => {
            return corrupt(format!("its entry file {entry} cannot be read ({error})"));
        }
    };
    if len == 0 {
        return corrupt(format!("its entry file {entry} is empty"));
    }
    if entry.ends_with(".wasm") && (taken < 4 || &header != b"\0asm") {
        return corrupt(format!("its entry file {entry} is not a WASM module"));
    }
    ExtensionHealth::Healthy
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installed::InstallSource;
    use crate::permission::Permission;
    use crate::store::StoreKind;
    use crate::version::Version;

    fn record(kind: ExtensionKind, granted: Vec<Permission>) -> InstalledExtension {
        InstalledExtension {
            id: "dev.example.package".to_owned(),
            name: "Package".to_owned(),
            kind,
            version: Version::new(1, 0, 0),
            source: InstallSource::Store {
                store_id: crate::store::OFFICIAL_STORE_ID.to_owned(),
                store_kind: StoreKind::Official,
            },
            enabled: true,
            granted_permissions: granted,
            granted_capabilities: Vec::new(),
            pinned_version: None,
            previous_version: None,
            checksum_sha256: None,
            installed_at_unix: None,
        }
    }

    fn write_ext(dir: &Path, manifest: &str, files: &[(&str, &[u8])]) {
        let ext = dir.join("dev.example.package");
        std::fs::create_dir_all(&ext).expect("mkdir");
        std::fs::write(ext.join("extension.toml"), manifest).expect("manifest");
        for (name, bytes) in files {
            std::fs::write(ext.join(name), bytes).expect("payload");
        }
    }

    fn manifest(kind: &str, version: &str, permissions: &str, entry: Option<&str>) -> String {
        let entry = entry.map_or_else(String::new, |entry| format!("entry = \"{entry}\"\n"));
        format!(
            "id = \"dev.example.package\"\nname = \"Package\"\nversion = \"{version}\"\napi-version = \"0.4.0\"\nkind = \"{kind}\"\ndescription = \"Example package.\"\nauthor = \"Example\"\nlicense = \"MIT\"\npermissions = [{permissions}]\n{entry}"
        )
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nyawit-health-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn missing_folder_and_version_mismatch_are_corrupt() {
        let dir = temp_dir("missing");
        let theme = record(ExtensionKind::Theme, Vec::new());
        assert!(!check_installed_payload(&dir, &theme).is_healthy());

        // Payload from another version than the record (the
        // download-failed-after-record state): corrupt, named.
        write_ext(
            &dir,
            &manifest("theme", "0.9.0", "", None),
            &[(
                "theme.json",
                br##"{"colors":{"background":"#101a12","surface":"#18241a","primary":"#7fb069","text":"#e6f0e4"}}"##,
            )],
        );
        let health = check_installed_payload(&dir, &theme);
        assert!(
            health
                .corrupt_reason()
                .is_some_and(|reason| reason.contains("v0.9.0")),
            "{health:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn healthy_theme_and_broken_theme_payload() {
        let dir = temp_dir("theme");
        let theme = record(ExtensionKind::Theme, Vec::new());
        write_ext(
            &dir,
            &manifest("theme", "1.0.0", "", None),
            &[(
                "theme.json",
                br##"{"colors":{"background":"#101a12","surface":"#18241a","primary":"#7fb069","text":"#e6f0e4"}}"##,
            )],
        );
        assert!(check_installed_payload(&dir, &theme).is_healthy());

        std::fs::write(
            dir.join("dev.example.package").join("theme.json"),
            b"{not json",
        )
        .expect("break payload");
        assert!(!check_installed_payload(&dir, &theme).is_healthy());

        // A symlinked payload reads whatever it points at
        // today, not what was installed: corrupt even when the
        // target is a perfectly valid theme.
        #[cfg(unix)]
        {
            let outside = dir.join("outside-theme.json");
            std::fs::write(
                &outside,
                br##"{"colors":{"background":"#101a12","surface":"#18241a","primary":"#7fb069","text":"#e6f0e4"}}"##,
            )
            .expect("outside payload");
            let payload = dir.join("dev.example.package").join("theme.json");
            std::fs::remove_file(&payload).expect("remove payload");
            std::os::unix::fs::symlink(&outside, &payload).expect("symlink payload");
            let health = check_installed_payload(&dir, &theme);
            assert!(
                health
                    .corrupt_reason()
                    .is_some_and(|reason| reason.contains("symlink")),
                "{health:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ungranted_permission_and_bad_wasm_are_corrupt() {
        let dir = temp_dir("auth");
        // Manifest asks variables.read; the grant covers only
        // auth.sign. Never healthy under the old grant.
        write_ext(
            &dir,
            &manifest(
                "auth",
                "1.0.0",
                "\"auth.sign\", \"variables.read\"",
                Some("guest.wasm"),
            ),
            &[("guest.wasm", b"\0asm\x01\0\0\0")],
        );
        let auth = record(ExtensionKind::Auth, vec![Permission::AuthSign]);
        let health = check_installed_payload(&dir, &auth);
        assert!(
            health
                .corrupt_reason()
                .is_some_and(|reason| reason.contains("variables.read")),
            "{health:?}"
        );

        // Grant covers it, but the guest is not WASM at all.
        let auth = record(
            ExtensionKind::Auth,
            vec![Permission::AuthSign, Permission::VariablesRead],
        );
        std::fs::write(
            dir.join("dev.example.package").join("guest.wasm"),
            b"not wasm",
        )
        .expect("break guest");
        assert!(!check_installed_payload(&dir, &auth).is_healthy());

        std::fs::write(
            dir.join("dev.example.package").join("guest.wasm"),
            b"\0asm\x01\0\0\0",
        )
        .expect("fix guest");
        assert!(check_installed_payload(&dir, &auth).is_healthy());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn ungranted_capability_is_corrupt() {
        let dir = temp_dir("capability");
        write_ext(
            &dir,
            "id = \"dev.example.package\"\nname = \"Package\"\nversion = \"1.0.0\"\napi-version = \"0.4.0\"\nkind = \"theme\"\ndescription = \"Example package.\"\nauthor = \"Example\"\nlicense = \"MIT\"\npermissions = []\ncapabilities = [\"transform\"]\nentry = \"guest.wasm\"\n",
            &[
                (
                    "theme.json",
                    br##"{"colors":{"background":"#101a12","surface":"#18241a","primary":"#7fb069","text":"#e6f0e4"}}"##,
                ),
                ("guest.wasm", b"\0asm\x0d\0\x01\0"),
            ],
        );
        let theme = record(ExtensionKind::Theme, Vec::new());
        let health = check_installed_payload(&dir, &theme);
        assert!(
            health
                .corrupt_reason()
                .is_some_and(|reason| reason.contains("transform")),
            "{health:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
