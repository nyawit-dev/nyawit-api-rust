//! Developer CLI for Nyawit API extensions:
//!
//! - `nyawit-ext-cli new <DIR> --id <ID> --name <NAME> --kind <KIND>`
//! - `nyawit-ext-cli build <DIR>`
//! - `nyawit-ext-cli validate <DIR>`
//! - `nyawit-ext-cli package <DIR> [-o <FILE.nyawit-ext>]`
//! - `nyawit-ext-cli inspect <FILE.nyawit-ext>`
//! - `nyawit-ext-cli keygen <OUT_DIR>`
//! - `nyawit-ext-cli sign <FILE> --key <PRIVATE_KEY_BASE64>`

use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use nyawit_extensions::{ExtensionKind, Manifest};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use sha2::{Digest, Sha256};

const USAGE: &str = "\
Usage:
  nyawit-ext-cli new <DIR> --id <ID> --name <NAME> [--kind <KIND>] [--author <AUTHOR>] [--license <SPDX>]
  nyawit-ext-cli build <DIR>
  nyawit-ext-cli validate <DIR>
  nyawit-ext-cli package <DIR> [-o <OUTPUT.nyawit-ext>]
  nyawit-ext-cli inspect <ARCHIVE.nyawit-ext>
  nyawit-ext-cli keygen <OUT_DIR>
  nyawit-ext-cli sign <FILE> --key <PRIVATE_KEY_FILE>
  nyawit-ext-cli --help
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(err) = run(&args) {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let Some(cmd) = args.first().map(String::as_str) else {
        print!("{USAGE}");
        return Ok(());
    };
    match cmd {
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(())
        }
        "new" => cmd_new(&args[1..]),
        "build" => {
            let dir = args
                .get(1)
                .ok_or_else(|| "missing <DIR> argument".to_owned())?;
            let wasm = build_extension(Path::new(dir))?;
            println!("Built: {}", wasm.display());
            Ok(())
        }
        "keygen" => {
            let dir = args
                .get(1)
                .ok_or_else(|| "missing <OUT_DIR> argument".to_owned())?;
            let (priv_path, pub_path, pub_b64) = keygen(Path::new(dir))?;
            println!("Private key (keep secret): {}", priv_path.display());
            println!("Public key:                {}", pub_path.display());
            println!("Public key (base64):       {pub_b64}");
            Ok(())
        }
        "sign" => {
            let file = args
                .get(1)
                .ok_or_else(|| "missing <FILE> argument".to_owned())?;
            let mut key_path: Option<PathBuf> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--key" => {
                        key_path = args.get(i + 1).map(PathBuf::from);
                        i += 2;
                    }
                    other => return Err(format!("unknown option {other:?}")),
                }
            }
            let key_path = key_path.ok_or_else(|| "missing required --key".to_owned())?;
            let sig_b64 = sign_file(Path::new(file), &key_path)?;
            println!("{sig_b64}");
            Ok(())
        }
        "validate" => {
            let dir = args
                .get(1)
                .ok_or_else(|| "missing <DIR> argument".to_owned())?;
            let manifest = validate_dir(Path::new(dir))?;
            println!(
                "OK: {} v{} (kind={}, api-version={}, capabilities={:?})",
                manifest.id,
                manifest.version,
                manifest.kind,
                manifest.api_version,
                manifest
                    .all_capabilities()
                    .iter()
                    .map(|k| k.as_str())
                    .collect::<Vec<_>>()
            );
            Ok(())
        }
        "package" => cmd_package(&args[1..]),
        "inspect" => {
            let archive = args
                .get(1)
                .ok_or_else(|| "missing <ARCHIVE.nyawit-ext> argument".to_owned())?;
            let (manifest, sha, size) = inspect_archive(Path::new(archive))?;
            println!("id:          {}", manifest.id);
            println!("name:        {}", manifest.name);
            println!("version:     {}", manifest.version);
            println!("api-version: {}", manifest.api_version);
            println!("kind:        {}", manifest.kind);
            println!("license:     {}", manifest.license);
            println!("size:        {size} bytes");
            println!("sha256:      {sha}");
            Ok(())
        }
        other => Err(format!("unknown command {other:?}\n\n{USAGE}")),
    }
}

fn cmd_new(args: &[String]) -> Result<(), String> {
    let dir = args
        .first()
        .ok_or_else(|| "missing <DIR> argument".to_owned())?;
    let mut id: Option<String> = None;
    let mut name: Option<String> = None;
    let mut kind_str = "theme".to_owned();
    let mut author = "Extension Author".to_owned();
    let mut license = "MIT".to_owned();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--id" => {
                id = args.get(i + 1).cloned();
                i += 2;
            }
            "--name" => {
                name = args.get(i + 1).cloned();
                i += 2;
            }
            "--kind" => {
                kind_str = args
                    .get(i + 1)
                    .cloned()
                    .ok_or_else(|| "missing value for --kind".to_owned())?;
                i += 2;
            }
            "--author" => {
                author = args
                    .get(i + 1)
                    .cloned()
                    .ok_or_else(|| "missing value for --author".to_owned())?;
                i += 2;
            }
            "--license" => {
                license = args
                    .get(i + 1)
                    .cloned()
                    .ok_or_else(|| "missing value for --license".to_owned())?;
                i += 2;
            }
            other => return Err(format!("unknown option {other:?}")),
        }
    }
    let id = id.ok_or_else(|| "missing required --id".to_owned())?;
    let name = name.ok_or_else(|| "missing required --name".to_owned())?;
    let kind = ExtensionKind::ALL
        .into_iter()
        .find(|k| k.as_str() == kind_str)
        .ok_or_else(|| format!("unknown extension kind {kind_str:?}"))?;
    scaffold_extension(Path::new(dir), &id, &name, kind, &author, &license)?;
    println!("Created {kind} extension {id} at {dir}");
    Ok(())
}

fn scaffold_extension(
    dir: &Path,
    id: &str,
    name: &str,
    kind: ExtensionKind,
    author: &str,
    license: &str,
) -> Result<(), String> {
    if !nyawit_extensions::valid_extension_id(id) {
        return Err(format!("invalid extension id {id:?}"));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let permissions: Vec<&str> = kind
        .required_permissions()
        .iter()
        .map(|p| p.as_str())
        .collect();
    let perms_toml = if kind == ExtensionKind::Ui {
        "\"ui.panel\", \"ui.settings\"".to_owned()
    } else {
        permissions
            .iter()
            .map(|p| format!("\"{p}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let entry_line = if kind.requires_entry() {
        "entry = \"extension.wasm\"\n"
    } else {
        ""
    };
    let extra_contributions = if kind == ExtensionKind::Ui {
        format!(
            "\n[[commands]]\nid = \"{id}.open\"\ntitle = \"Open {name}\"\nwhen = \"safe_mode_off\"\n\n\
             [[views]]\nid = \"main\"\ntitle = \"{name}\"\nlocation = \"main_tab\"\ncommand = \"{id}.open\"\n\n\
             [[views]]\nid = \"settings\"\ntitle = \"{name} Settings\"\nlocation = \"settings\"\n\n\
             [[menus]]\nlocation = \"request.context\"\ncommand = \"{id}.open\"\ntitle = \"{name}\"\n\n\
             [[settings]]\nkey = \"enabled\"\ntitle = \"Enable {name}\"\ntype = \"bool\"\ndefault = \"true\"\n\n\
             [[settings_pages]]\nid = \"config\"\ntitle = \"{name}\"\nview = \"settings\"\n\n\
             [activation]\nevents = [\"onCommand:{id}.open\", \"onView:{id}.main\"]\n"
        )
    } else {
        String::new()
    };
    let manifest_toml = format!(
        "id = \"{id}\"\nname = \"{name}\"\nversion = \"0.1.0\"\napi-version = \"{}\"\nkind = \"{}\"\ndescription = \"{name} extension for Nyawit API.\"\nauthor = \"{author}\"\nlicense = \"{license}\"\npermissions = [{perms_toml}]\n{entry_line}{extra_contributions}",
        nyawit_extensions::HOST_API_VERSION,
        kind.as_str(),
    );
    // Validate the generated manifest immediately.
    Manifest::from_toml(&manifest_toml).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("extension.toml"), manifest_toml)
        .map_err(|e| format!("write extension.toml: {e}"))?;
    std::fs::write(
        dir.join("README.md"),
        format!(
            "# {name}\n\n{name} extension (`{id}`) for Nyawit API.\n\n\
             There is no Nyawit SDK: the contract is the open WIT in\n\
             `crates/nyawit-extensions/wit/` of the nyawit-api-rust repo\n\
             (see `docs/extensions/EXTENSION-STANDARD.md`). Generate bindings with\n\
             your language's own WIT tooling (for Rust: `wit-bindgen`),\n\
             build a WASM component for the `api-version` in\n\
             `extension.toml`, then run `nyawit-ext-cli validate .` and\n\
             `nyawit-ext-cli package .`.\n"
        ),
    )
    .map_err(|e| format!("write README.md: {e}"))?;
    std::fs::write(dir.join("LICENSE"), format!("License: {license}\n"))
        .map_err(|e| format!("write LICENSE: {e}"))?;
    match kind {
        ExtensionKind::Theme => {
            std::fs::write(
                dir.join("theme.json"),
                r##"{"dark":true,"colors":{"background":"#101a12","surface":"#18241a","primary":"#7fb069","text":"#e6f0e4"}}"##,
            )
            .map_err(|e| format!("write theme.json: {e}"))?;
        }
        ExtensionKind::Icons => {
            std::fs::write(
                dir.join("icons.json"),
                r#"{"view_box":"0 0 24 24","icons":[{"name":"folder","path":"M3 5h6l2 2h10v12H3z"}]}"#,
            )
            .map_err(|e| format!("write icons.json: {e}"))?;
        }
        ExtensionKind::Snippets => {
            std::fs::write(
                dir.join("snippets.json"),
                r#"{"snippets":[{"name":"Assert 200","prefix":"assert-200","language":"javascript","body":"test('status 200', () => expect(res.getStatus()).to.equal(200));"}]}"#,
            )
            .map_err(|e| format!("write snippets.json: {e}"))?;
        }
        _ => {
            let src = dir.join("src");
            std::fs::create_dir_all(&src).map_err(|e| format!("create src: {e}"))?;
            std::fs::write(
                src.join("lib.rs"),
                format!(
                    "//! Starter source for `{id}` ({kind}).\n//!\n//! No Nyawit SDK: implement the open WIT contract for this kind\n//! (crates/nyawit-extensions/wit/ in nyawit-api-rust) with your\n//! language's own WIT bindings generator, and build a WASM\n//! component. See docs/extensions/EXTENSION-STANDARD.md.\n"
                ),
            )
            .map_err(|e| format!("write src/lib.rs: {e}"))?;
        }
    }
    Ok(())
}

fn validate_dir(dir: &Path) -> Result<Manifest, String> {
    let manifest_path = dir.join("extension.toml");
    let manifest =
        Manifest::from_path(&manifest_path).map_err(|e| format!("extension.toml: {e}"))?;
    for theme in manifest.theme_paths() {
        let bytes = std::fs::read(dir.join(theme)).map_err(|e| format!("{theme}: {e}"))?;
        nyawit_extensions::parse_themes(&bytes).map_err(|e| format!("{theme}: {e}"))?;
    }
    for icons in manifest.icon_theme_paths() {
        let bytes = std::fs::read(dir.join(icons)).map_err(|e| format!("{icons}: {e}"))?;
        nyawit_extensions::parse_icon_packs(&bytes).map_err(|e| format!("{icons}: {e}"))?;
    }
    let explicit_components = !manifest.components.is_empty();
    for style in manifest.component_style_paths() {
        let full = dir.join(style);
        if !explicit_components && !full.exists() {
            continue;
        }
        let bytes = std::fs::read(&full).map_err(|e| format!("{style}: {e}"))?;
        nyawit_extensions::parse_component_styles(&bytes).map_err(|e| format!("{style}: {e}"))?;
    }
    let snippet_paths = manifest.snippets_paths();
    if !snippet_paths.is_empty() {
        let mut total = 0usize;
        for snippets in snippet_paths {
            let bytes =
                std::fs::read(dir.join(snippets)).map_err(|e| format!("{snippets}: {e}"))?;
            total += nyawit_extensions::parse_snippets(&bytes)
                .map_err(|e| format!("{snippets}: {e}"))?
                .len();
        }
        if total == 0 {
            return Err("snippet pack is empty".to_owned());
        }
    }
    if let Some(entry) = &manifest.entry {
        let bytes = std::fs::read(dir.join(entry)).map_err(|e| format!("{entry}: {e}"))?;
        if bytes.is_empty() {
            return Err(format!("{entry}: entry file is empty"));
        }
        if entry.ends_with(".wasm") && !bytes.starts_with(b"\0asm") {
            return Err(format!("{entry}: not a binary WASM module/component"));
        }
    }
    Ok(manifest)
}

fn cmd_package(args: &[String]) -> Result<(), String> {
    let dir = args
        .first()
        .ok_or_else(|| "missing <DIR> argument".to_owned())?;
    let mut output: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                output = args.get(i + 1).map(PathBuf::from);
                i += 2;
            }
            other => return Err(format!("unknown option {other:?}")),
        }
    }
    let dir_path = Path::new(dir);
    let manifest = validate_dir(dir_path)?;
    let out_path = output.unwrap_or_else(|| {
        PathBuf::from(format!("{}-{}.nyawit-ext", manifest.id, manifest.version))
    });
    let (sha, size) = package_dir(dir_path, &out_path)?;
    println!("Packaged: {}", out_path.display());
    println!("Size:     {size} bytes");
    println!("SHA-256:  {sha}");
    Ok(())
}

fn package_dir(dir: &Path, out_path: &Path) -> Result<(String, usize), String> {
    let _ = validate_dir(dir)?;
    let mut tar_bytes = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_bytes);
        append_dir_recursive(&mut builder, dir, Path::new(""))?;
        builder.finish().map_err(|e| format!("finish tar: {e}"))?;
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut encoder, &tar_bytes).map_err(|e| format!("gzip: {e}"))?;
    let archive = encoder.finish().map_err(|e| format!("gzip finish: {e}"))?;
    let sha = sha256_hex(&archive);
    let size = archive.len();
    std::fs::write(out_path, &archive).map_err(|e| format!("write {}: {e}", out_path.display()))?;
    Ok((sha, size))
}

fn append_dir_recursive(
    builder: &mut tar::Builder<&mut Vec<u8>>,
    root: &Path,
    rel: &Path,
) -> Result<(), String> {
    let current = root.join(rel);
    let mut entries: Vec<_> = std::fs::read_dir(&current)
        .map_err(|e| format!("read {}: {e}", current.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("read entry: {e}"))?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        if rel.as_os_str().is_empty() && name == ".git" {
            continue;
        }
        let child_rel = rel.join(&name);
        let meta = std::fs::symlink_metadata(entry.path())
            .map_err(|e| format!("stat {}: {e}", child_rel.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!("refusing symlink {}", child_rel.display()));
        }
        let archive_path = child_rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => s.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if meta.is_dir() {
            append_dir_recursive(builder, root, &child_rel)?;
        } else if meta.is_file() {
            builder
                .append_path_with_name(entry.path(), &archive_path)
                .map_err(|e| format!("pack {archive_path}: {e}"))?;
        }
    }
    Ok(())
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

fn inspect_archive(archive_path: &Path) -> Result<(Manifest, String, usize), String> {
    let bytes =
        std::fs::read(archive_path).map_err(|e| format!("read {}: {e}", archive_path.display()))?;
    let sha = sha256_hex(&bytes);
    let manifest_bytes = {
        let decoder = flate2::read::GzDecoder::new(bytes.as_slice());
        let mut archive = tar::Archive::new(decoder);
        let mut found = None;
        for entry in archive.entries().map_err(|e| format!("tar: {e}"))? {
            let mut entry = entry.map_err(|e| format!("tar entry: {e}"))?;
            let path = entry.path().map_err(|e| format!("path: {e}"))?.into_owned();
            if path
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err(format!("unsafe archive path {path:?}"));
            }
            if path == Path::new("extension.toml") {
                let mut text = String::new();
                std::io::Read::read_to_string(&mut entry, &mut text)
                    .map_err(|e| format!("read extension.toml: {e}"))?;
                found = Some(text);
            }
        }
        found.ok_or_else(|| "archive missing extension.toml".to_owned())?
    };
    let manifest = Manifest::from_toml(&manifest_bytes).map_err(|e| e.to_string())?;
    Ok((manifest, sha, bytes.len()))
}

fn build_extension(dir: &Path) -> Result<PathBuf, String> {
    let manifest_path = dir.join("extension.toml");
    let manifest =
        Manifest::from_path(&manifest_path).map_err(|e| format!("extension.toml: {e}"))?;
    let entry = manifest
        .entry
        .as_deref()
        .ok_or_else(|| "data-only extension has no WASM entry to build".to_owned())?;
    let status = std::process::Command::new("cargo")
        .args(["build", "--target", "wasm32-wasip2", "--release"])
        .current_dir(dir)
        .status()
        .map_err(|e| format!("failed to run cargo: {e}"))?;
    if !status.success() {
        return Err(format!("cargo build failed with status {status}"));
    }
    let out_dir = dir.join("target").join("wasm32-wasip2").join("release");
    let expected = dir.join(entry);
    if expected.is_file() {
        return Ok(expected);
    }
    let entries =
        std::fs::read_dir(&out_dir).map_err(|e| format!("read {}: {e}", out_dir.display()))?;
    for item in entries.flatten() {
        let p = item.path();
        if p.extension().and_then(|s| s.to_str()) == Some("wasm") {
            std::fs::copy(&p, &expected)
                .map_err(|e| format!("copy {} -> {}: {e}", p.display(), expected.display()))?;
            return Ok(expected);
        }
    }
    Err(format!("no .wasm artifact found in {}", out_dir.display()))
}

fn keygen(out_dir: &Path) -> Result<(PathBuf, PathBuf, String), String> {
    std::fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|_| "Ed25519 key generation failed".to_owned())?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|e| format!("parse generated key: {e}"))?;
    let b64 = base64::engine::general_purpose::STANDARD;
    let priv_b64 = b64.encode(pkcs8.as_ref());
    let pub_b64 = b64.encode(pair.public_key().as_ref());
    let priv_path = out_dir.join("extension-signing.pkcs8.b64");
    let pub_path = out_dir.join("extension-signing.pub.b64");
    std::fs::write(&priv_path, format!("{priv_b64}\n"))
        .map_err(|e| format!("write {}: {e}", priv_path.display()))?;
    std::fs::write(&pub_path, format!("{pub_b64}\n"))
        .map_err(|e| format!("write {}: {e}", pub_path.display()))?;
    Ok((priv_path, pub_path, pub_b64))
}

fn sign_file(file_path: &Path, key_path: &Path) -> Result<String, String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let key_text = std::fs::read_to_string(key_path)
        .map_err(|e| format!("read key {}: {e}", key_path.display()))?;
    let pkcs8 = b64
        .decode(key_text.trim())
        .map_err(|e| format!("decode key base64: {e}"))?;
    let pair = Ed25519KeyPair::from_pkcs8(&pkcs8)
        .map_err(|e| format!("invalid Ed25519 PKCS#8 key: {e}"))?;
    let payload =
        std::fs::read(file_path).map_err(|e| format!("read {}: {e}", file_path.display()))?;
    let sig = pair.sign(&payload);
    Ok(b64.encode(sig.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{ED25519, UnparsedPublicKey};

    #[test]
    fn ed25519_keygen_and_sign_verify_round_trip() {
        let root = std::env::temp_dir().join(format!("nyawit-ext-cli-sign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (priv_path, _pub_path, pub_b64) = keygen(&root).expect("keygen");
        let payload_path = root.join("artifact.nyawit-ext");
        std::fs::write(&payload_path, b"nyawit-package-bytes").expect("write payload");
        let sig_b64 = sign_file(&payload_path, &priv_path).expect("sign");

        let b64 = base64::engine::general_purpose::STANDARD;
        let pub_bytes = b64.decode(pub_b64.trim()).expect("decode pub");
        let sig_bytes = b64.decode(sig_b64.trim()).expect("decode sig");
        let verifier = UnparsedPublicKey::new(&ED25519, pub_bytes);
        verifier
            .verify(b"nyawit-package-bytes", &sig_bytes)
            .expect("signature verifies");
        assert!(verifier.verify(b"tampered", &sig_bytes).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scaffold_validate_package_and_inspect_round_trip() {
        let root = std::env::temp_dir().join(format!("nyawit-ext-cli-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ext_dir = root.join("my-theme");
        let archive = root.join("my-theme.nyawit-ext");

        scaffold_extension(
            &ext_dir,
            "dev.example.my-theme",
            "My Theme",
            ExtensionKind::Theme,
            "Example",
            "MIT",
        )
        .expect("scaffold");
        let valid = validate_dir(&ext_dir).expect("validate");
        assert_eq!(valid.id, "dev.example.my-theme");

        let (sha, size) = package_dir(&ext_dir, &archive).expect("package");
        assert!(size > 0);
        let (inspected, inspected_sha, inspected_size) =
            inspect_archive(&archive).expect("inspect");
        assert_eq!(inspected.id, valid.id);
        assert_eq!(inspected_sha, sha);
        assert_eq!(inspected_size, size);

        // Verify the generated archive installs straight through nyawit-extensions!
        let install_dir = root.join("installed");
        let raw = std::fs::read(&archive).expect("read archive");
        let installed =
            nyawit_extensions::install_package_bytes(&install_dir, &valid.id, &sha, &raw)
                .expect("installs via core verifier");
        assert_eq!(installed.id, valid.id);
        let _ = std::fs::remove_dir_all(&root);
    }
}
