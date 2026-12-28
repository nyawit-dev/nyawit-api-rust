//! Manifest, permission, scan, registry, and WASM-host behaviour.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::str::FromStr;

use nyawit_extensions::{
    AuthExtension, ComponentAuthExtension, EXAMPLE_AUTH_ID, ExtensionError, ExtensionKind,
    MAX_MODULE_BYTES, MAX_RESPONSE_HEADERS, Manifest, Permission, REDACTED, SignRequest,
    SignResponse, Variables, example_auth_extension, example_auth_manifest, redact_body,
    redact_collection_json, redact_sign_request, scan_extensions, scrub_secret, valid_extension_id,
    validate_sign_response,
};

const EXAMPLE_WASM: &[u8] = include_bytes!("../examples/extensions/example-auth/example_auth.wasm");
const EXAMPLE_MANIFEST: &str = include_str!("../examples/extensions/example-auth/extension.toml");

fn manifest_toml(extra: &str) -> String {
    format!(
        "id = \"dev.nyawit.contoh\"\n\
         name = \"Contoh\"\n\
         version = \"1.2.3\"\n\
         api-version = \"0.4.0\"\n\
         kind = \"snippets\"\n\
         description = \"Contoh ekstensi.\"\n\
         author = \"Nyawit Dev\"\n\
         license = \"MIT\"\n\
         {extra}"
    )
}

/// The permissions the example manifest declares, granted in full: the
/// user approved exactly what was declared.
fn example_grant() -> Vec<Permission> {
    example_auth_manifest().permissions
}

/// Build a guest module from WAT text (test-only; the host itself
/// accepts binary modules only).
fn wat_module(wat: &str) -> Vec<u8> {
    wat::parse_bytes(wat.as_bytes())
        .expect("valid wat")
        .into_owned()
}

/// A manifest + grant pair that loads `wasm` as an auth guest.
fn load_guest(wasm: &[u8]) -> Result<AuthExtension, ExtensionError> {
    let manifest = example_auth_manifest();
    let granted = manifest.permissions.clone();
    AuthExtension::from_manifest_and_wasm(manifest, wasm, &granted)
}

#[test]
fn view_locations_parse_aliases_and_reject_unknown_docks() {
    let text = manifest_toml(
        "permissions = [\"ui.panel\"]\nentry = \"panel.wasm\"\n\
         [[views]]\nid = \"a\"\ntitle = \"A\"\nlocation = \"sidebar\"\n\
         [[views]]\nid = \"b\"\ntitle = \"B\"\nlocation = \"bottom\"\n\
         [[views]]\nid = \"c\"\ntitle = \"C\"\nlocation = \"workspace\"\n\
         [[views]]\nid = \"d\"\ntitle = \"D\"\nlocation = \"dialog\"\n",
    )
    .replace("\"snippets\"", "\"ui\"");
    let manifest = Manifest::from_toml(&text).expect("valid ui manifest");
    let placements: Vec<_> = manifest
        .views
        .iter()
        .map(|view| view.placement().expect("known dock"))
        .collect();
    assert_eq!(
        placements,
        vec![
            nyawit_extensions::ViewPlacement::Sidebar,
            nyawit_extensions::ViewPlacement::Panel,
            nyawit_extensions::ViewPlacement::Tab,
            nyawit_extensions::ViewPlacement::Dialog,
        ]
    );
    let bad = text.replace("location = \"dialog\"", "location = \"floating\"");
    assert!(Manifest::from_toml(&bad).is_err());
}

#[test]
fn manifest_parses_with_permissions() {
    let text = manifest_toml(
        "permissions = [\"collections.read\", \"variables.read\"]\nentry = \"contoh.wasm\"\n",
    )
    .replace("\"snippets\"", "\"transform\"");
    let manifest = Manifest::from_toml(&text).expect("valid manifest");
    assert_eq!(manifest.id, "dev.nyawit.contoh");
    assert_eq!(manifest.kind, ExtensionKind::Transform);
    assert_eq!(manifest.author, "Nyawit Dev");
    assert_eq!(manifest.license, "MIT");
    assert!(manifest.has_permission(Permission::CollectionsRead));
    assert!(manifest.has_permission(Permission::VariablesRead));
    assert!(!manifest.has_permission(Permission::AuthSign));
    assert!(
        manifest
            .require_permission(Permission::CollectionsRead)
            .is_ok()
    );
    assert!(matches!(
        manifest.require_permission(Permission::AuthSign),
        Err(ExtensionError::MissingPermission { .. })
    ));
}

#[test]
fn manifest_rejects_bad_id_api_and_version() {
    for bad_id in [
        "",
        "single",
        "Dev.Nyawit",
        "dev..nyawit",
        "-dev.nyawit",
        "dev.nyawit-",
    ] {
        assert!(!valid_extension_id(bad_id), "{bad_id:?} should be invalid");
        let text = manifest_toml("").replace("dev.nyawit.contoh", bad_id);
        assert!(
            matches!(
                Manifest::from_toml(&text),
                Err(ExtensionError::InvalidId(_))
            ),
            "{bad_id:?}"
        );
    }
    assert!(valid_extension_id("dev.nyawit.example-auth"));

    for (api, ok) in [
        ("0.1.0", false),
        ("0.2.0", false),
        ("0.3.0", false),
        ("0.4.0", true),
        ("0.4.9", true),
        ("0.5.0", false),
        ("0.0.1", false),
        ("1.0.0", false),
    ] {
        let text = manifest_toml("").replace("0.4.0", api);
        let result = Manifest::from_toml(&text);
        assert_eq!(result.is_ok(), ok, "api_version {api}");
        if !ok {
            assert!(matches!(
                result,
                Err(ExtensionError::UnsupportedApiVersion { .. })
            ));
        }
    }

    let text = manifest_toml("").replace("1.2.3", "1.2");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::InvalidVersion {
            field: "version",
            ..
        })
    ));
}

#[test]
fn manifest_rejects_unknown_permission_kind_and_field() {
    let text = manifest_toml("permissions = [\"everything\"]\n");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::ManifestParse(_))
    ));
    let text = manifest_toml("").replace("\"snippets\"", "\"widget\"");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::ManifestParse(_))
    ));
    let text = manifest_toml("surprise = true\n");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::ManifestParse(_))
    ));
}

#[test]
fn auth_manifest_needs_entry_inside_folder() {
    let text = manifest_toml("permissions = [\"auth.sign\"]\n").replace("\"snippets\"", "\"auth\"");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::MissingEntry {
            kind: ExtensionKind::Auth,
            ..
        })
    ));
    let text = format!("{text}entry = \"../outside.wasm\"\n");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::InvalidEntry(_))
    ));
    let manifest = Manifest::from_toml(EXAMPLE_MANIFEST).expect("example manifest");
    assert_eq!(manifest.kind, ExtensionKind::Auth);
    assert_eq!(manifest.entry.as_deref(), Some("example_auth.wasm"));
}

#[test]
fn permission_spellings_round_trip() {
    for permission in Permission::ALL {
        assert_eq!(Permission::from_str(permission.as_str()), Ok(permission));
        assert_eq!(permission.to_string(), permission.as_str());
    }
    assert!(Permission::from_str("collections.delete").is_err());
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nyawit-extensions-test-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write_extension(root: &std::path::Path, folder: &str, manifest: &str) {
    let dir = root.join(folder);
    std::fs::create_dir_all(&dir).expect("create extension folder");
    std::fs::write(dir.join("extension.toml"), manifest).expect("write manifest");
}

#[test]
fn scan_finds_extensions_and_reports_broken_ones() {
    let root = temp_dir("scan");
    write_extension(&root, "satu", &manifest_toml(""));
    write_extension(
        &root,
        "dua",
        &manifest_toml("").replace("dev.nyawit.contoh", "dev.nyawit.lain"),
    );
    write_extension(&root, "rusak", "ini bukan toml = =");
    write_extension(&root, "duplikat", &manifest_toml(""));
    std::fs::create_dir_all(root.join("tanpa-manifest")).expect("plain folder");

    let report = scan_extensions(&root).expect("scan");
    let ids: Vec<&str> = report
        .extensions
        .iter()
        .map(|extension| extension.manifest.id.as_str())
        .collect();
    assert_eq!(ids, ["dev.nyawit.contoh", "dev.nyawit.lain"]);
    assert_eq!(report.errors.len(), 2, "{:?}", report.errors);

    // Scanning a single extension folder works too.
    let single = scan_extensions(&root.join("satu")).expect("scan single");
    assert_eq!(single.extensions.len(), 1);
    assert!(single.errors.is_empty());

    let _ = std::fs::remove_dir_all(&root);
}

fn sign_request() -> SignRequest {
    SignRequest {
        method: "GET".to_owned(),
        url: "https://contoh.id/api?x=1".to_owned(),
        headers: BTreeMap::from([("Accept".to_owned(), "application/json".to_owned())]),
        credential_names: Vec::new(),
    }
}

#[test]
fn wasm_example_signs_and_reads_non_secret_variable() {
    let manifest = Manifest::from_toml(EXAMPLE_MANIFEST).expect("example manifest");
    let extension = ComponentAuthExtension::from_manifest_and_component(
        manifest,
        EXAMPLE_WASM,
        &example_grant(),
    )
    .expect("load guest");
    let mut variables = Variables::new();
    variables.insert("key_id", "kunci-123");
    variables.mark_secret("token");

    let response = extension
        .sign_request(&sign_request(), &variables, &["rahasia"])
        .expect("sign");
    let signature = response
        .headers
        .get("X-Nyawit-Signature")
        .expect("signature header");
    assert_eq!(signature.len(), 16);
    assert!(signature.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(
        response.headers.get("X-Nyawit-Key-Id").map(String::as_str),
        Some("kunci-123")
    );
    // Existing headers survive the round trip.
    assert_eq!(
        response.headers.get("Accept").map(String::as_str),
        Some("application/json")
    );

    // Same request, same signature; different URL, different signature.
    let again = extension
        .sign_request(&sign_request(), &variables, &["rahasia"])
        .expect("sign again");
    assert_eq!(again.headers["X-Nyawit-Signature"], *signature);
    let mut other = sign_request();
    other.url = "https://contoh.id/api?x=2".to_owned();
    let other = extension
        .sign_request(&other, &variables, &[])
        .expect("sign other");
    assert_ne!(other.headers["X-Nyawit-Signature"], *signature);
}

#[test]
fn secret_and_unpermitted_variables_stay_hidden() {
    // The guest asks for "key_id"; make that variable secret and it must
    // come back empty even though variables.read is declared.
    let manifest = Manifest::from_toml(EXAMPLE_MANIFEST).expect("example manifest");
    let extension = ComponentAuthExtension::from_manifest_and_component(
        manifest,
        EXAMPLE_WASM,
        &example_grant(),
    )
    .expect("load guest");
    let mut variables = Variables::new();
    variables.mark_secret("key_id");
    assert_eq!(variables.get_non_secret("key_id"), None);
    let response = extension
        .sign_request(&sign_request(), &variables, &["rahasia"])
        .expect("sign");
    assert!(response.headers.contains_key("X-Nyawit-Signature"));
    assert!(!response.headers.contains_key("X-Nyawit-Key-Id"));

    // Without variables.read the same non-secret variable is hidden too.
    let manifest = Manifest::from_toml(&EXAMPLE_MANIFEST.replace(", \"variables.read\"", ""))
        .expect("manifest without variables.read");
    let extension = ComponentAuthExtension::from_manifest_and_component(
        manifest,
        EXAMPLE_WASM,
        &example_grant(),
    )
    .expect("load guest");
    let mut variables = Variables::new();
    variables.insert("key_id", "kunci-123");
    let response = extension
        .sign_request(&sign_request(), &variables, &["rahasia"])
        .expect("sign");
    assert!(!response.headers.contains_key("X-Nyawit-Key-Id"));
}

#[test]
fn auth_sign_permission_is_required_to_load() {
    // The matrix requires auth.sign for kind auth at manifest time...
    assert!(matches!(
        Manifest::from_toml(&EXAMPLE_MANIFEST.replace("\"auth.sign\", ", "")),
        Err(ExtensionError::MissingPermission {
            permission: Permission::AuthSign,
            ..
        })
    ));
    // ...and declaring it is not granting it: without the user's grant
    // covering every declared permission the module does not load.
    let manifest = example_auth_manifest();
    assert!(matches!(
        ComponentAuthExtension::from_manifest_and_component(manifest.clone(), EXAMPLE_WASM, &[]),
        Err(ExtensionError::MissingGrant {
            permission: Permission::AuthSign,
            ..
        })
    ));
    assert!(matches!(
        ComponentAuthExtension::from_manifest_and_component(
            manifest,
            EXAMPLE_WASM,
            &[Permission::AuthSign]
        ),
        Err(ExtensionError::MissingGrant {
            permission: Permission::VariablesRead,
            ..
        })
    ));
}

#[test]
fn guests_cannot_import_wasi_or_anything_else() {
    let wat = r#"
        (module
          (import "wasi_snapshot_preview1" "fd_write"
            (func (param i32 i32 i32 i32) (result i32)))
          (memory (export "memory") 1)
          (func (export "alloc") (param i32) (result i32) i32.const 0)
          (func (export "sign_request") (param i32 i32) (result i64) i64.const 0))
    "#;
    assert!(matches!(
        load_guest(&wat_module(wat)),
        Err(ExtensionError::InvalidModule(_))
    ));
    // And WAT text itself is not a module the host accepts.
    assert!(matches!(
        load_guest(wat.as_bytes()),
        Err(ExtensionError::InvalidModule(_))
    ));
}

#[test]
fn fuel_budget_stops_a_looping_guest() {
    let wat = r#"
        (module
          (memory (export "memory") 1)
          (func (export "alloc") (param i32) (result i32) i32.const 1024)
          (func (export "sign_request") (param i32 i32) (result i64)
            (loop br 0)
            i64.const 0))
    "#;
    let extension = load_guest(&wat_module(wat))
        .expect("load looping guest")
        .with_fuel(1_000);
    let result = extension.sign_request(&sign_request(), &Variables::new(), &[]);
    assert!(
        matches!(result, Err(ExtensionError::Guest(_))),
        "looping guest must trap on fuel, got {result:?}"
    );
}

#[test]
fn wat_guest_can_answer_through_the_abi() {
    // A minimal guest that ignores the request and returns a fixed JSON
    // response stored in a data segment: proves the packed ptr/len ABI and
    // the host's JSON parsing without the compiled example.
    let json = r#"{"headers":{"X-Dari-Wat":"ya"}}"#;
    let wat_json = json.replace('"', "\\\"");
    let wat = format!(
        r#"
        (module
          (memory (export "memory") 1)
          (data (i32.const 2048) "{wat_json}")
          (func (export "alloc") (param i32) (result i32) i32.const 1024)
          (func (export "sign_request") (param i32 i32) (result i64)
            i64.const {}))
        "#,
        (2048i64 << 32) | i64::try_from(json.len()).expect("short json")
    );
    let extension = load_guest(&wat_module(&wat)).expect("load wat-built guest");
    let response = extension
        .sign_request(&sign_request(), &Variables::new(), &[])
        .expect("sign");
    assert_eq!(
        response.headers.get("X-Dari-Wat").map(String::as_str),
        Some("ya")
    );
}

#[test]
fn manifest_follows_the_standard_fields() {
    // api-version is the standard spelling; api_version is an alias.
    let manifest = Manifest::from_toml(&manifest_toml("")).expect("api-version manifest");
    assert_eq!(manifest.api_version, "0.4.0");
    let alias = manifest_toml("").replace("api-version", "api_version");
    assert_eq!(
        Manifest::from_toml(&alias)
            .expect("api_version alias")
            .api_version,
        "0.4.0"
    );
    // Serialisation writes the standard spelling only.
    let json = serde_json::to_string(&manifest).expect("serialise");
    assert!(json.contains("\"api-version\""), "{json}");
    assert!(!json.contains("api_version"), "{json}");

    // author, license, and description are required and checked.
    for (drop_line, check) in [
        ("author = \"Nyawit Dev\"\n", "author"),
        ("license = \"MIT\"\n", "license"),
        ("description = \"Contoh ekstensi.\"\n", "description"),
    ] {
        let text = manifest_toml("").replace(drop_line, "");
        assert!(
            matches!(
                Manifest::from_toml(&text),
                Err(ExtensionError::ManifestParse(_))
            ),
            "missing {check} must be rejected"
        );
    }
    let text = manifest_toml("").replace("\"Nyawit Dev\"", "\"  \"");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::EmptyAuthor)
    ));
    for bad_license in ["", "bukan lisensi!", "MIT OR", "OR MIT"] {
        let text = manifest_toml("").replace("\"MIT\"", &format!("\"{bad_license}\""));
        assert!(
            matches!(
                Manifest::from_toml(&text),
                Err(ExtensionError::InvalidLicense(_))
            ),
            "license {bad_license:?}"
        );
    }
    let text = manifest_toml("").replace("\"MIT\"", "\"GPL-3.0-or-later AND MIT\"");
    assert!(Manifest::from_toml(&text).is_ok());
}

#[test]
fn every_standard_kind_parses_and_the_matrix_bites() {
    assert_eq!(ExtensionKind::ALL.len(), 13);
    for kind in ExtensionKind::ALL {
        let mut text = manifest_toml("").replace("\"snippets\"", &format!("\"{}\"", kind.as_str()));
        if kind.requires_entry() {
            text.push_str("entry = \"contoh.wasm\"\n");
        }
        let required: Vec<String> = kind
            .required_permissions()
            .iter()
            .map(|permission| format!("\"{permission}\""))
            .collect();
        if !required.is_empty() {
            text.push_str(&format!("permissions = [{}]\n", required.join(", ")));
        }
        let manifest = Manifest::from_toml(&text)
            .unwrap_or_else(|e| panic!("kind {} should parse: {e}", kind.as_str()));
        assert_eq!(manifest.kind, kind);
    }
    // Early spellings still parse as their standard kinds.
    for (spelling, kind) in [
        ("snippet", ExtensionKind::Snippets),
        ("panel", ExtensionKind::Ui),
    ] {
        let mut text = manifest_toml("").replace("\"snippets\"", &format!("\"{spelling}\""));
        if kind.requires_entry() {
            text.push_str("entry = \"contoh.wasm\"\npermissions = [\"ui.panel\"]\n");
        }
        assert_eq!(Manifest::from_toml(&text).expect("alias kind").kind, kind);
    }

    // A permission outside the kind's row is rejected...
    let text = manifest_toml("permissions = [\"network\"]\n");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::PermissionNotAllowed {
            kind: ExtensionKind::Snippets,
            permission: Permission::Network
        })
    ));
    let text =
        manifest_toml("permissions = [\"auth.sign\", \"collections.write\"]\nentry = \"a.wasm\"\n")
            .replace("\"snippets\"", "\"auth\"");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::PermissionNotAllowed {
            kind: ExtensionKind::Auth,
            permission: Permission::CollectionsWrite
        })
    ));
    // ...duplicates are rejected...
    let text = manifest_toml("permissions = [\"auth.sign\", \"auth.sign\"]\nentry = \"a.wasm\"\n")
        .replace("\"snippets\"", "\"auth\"");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::DuplicatePermission(Permission::AuthSign))
    ));
    // ...code kinds must declare a .wasm entry...
    let text = manifest_toml("permissions = [\"network\"]\nentry = \"bukan-wasm.txt\"\n")
        .replace("\"snippets\"", "\"protocol\"");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::InvalidEntry(_))
    ));
    // ...and kinds with a required permission must declare it.
    let text = manifest_toml("entry = \"a.wasm\"\n").replace("\"snippets\"", "\"ui\"");
    assert!(matches!(
        Manifest::from_toml(&text),
        Err(ExtensionError::MissingPermission {
            permission: Permission::UiPanel,
            ..
        })
    ));
}

#[test]
fn example_auth_matches_the_standard_and_the_catalog_is_one_source() {
    let manifest = Manifest::from_toml(EXAMPLE_MANIFEST).expect("example manifest");
    assert_eq!(manifest.id, EXAMPLE_AUTH_ID);
    assert_eq!(manifest.id, "nyawit.example-auth");
    assert_eq!(manifest.kind, ExtensionKind::Auth);
    assert_eq!(manifest.author, "Nyawit Dev");
    assert_eq!(manifest.license, "MIT");
    assert_eq!(
        manifest.permissions,
        [Permission::AuthSign, Permission::VariablesRead]
    );
    assert_eq!(manifest.entry.as_deref(), Some("example_auth.wasm"));
    // The LICENSE the standard requires ships next to the manifest.
    let license = include_str!("../examples/extensions/example-auth/LICENSE");
    assert!(license.contains("MIT License"), "{license}");
}

#[test]
fn only_auth_manifests_load_and_modules_are_bounded() {
    // A data-kind manifest cannot be loaded as a signing guest, grant
    // or no grant.
    let theme =
        Manifest::from_toml(&manifest_toml("").replace("kind = \"snippets\"", "kind = \"theme\""))
            .expect("theme manifest");
    assert!(matches!(
        ComponentAuthExtension::from_manifest_and_component(theme, EXAMPLE_WASM, &Permission::ALL),
        Err(ExtensionError::WrongKind {
            kind: ExtensionKind::Theme,
            ..
        })
    ));
    // Oversized modules are refused before compilation.
    let mut huge = EXAMPLE_WASM.to_vec();
    huge.resize(MAX_MODULE_BYTES + 1, 0);
    assert!(matches!(
        load_guest(&huge),
        Err(ExtensionError::ModuleTooLarge { .. })
    ));
}

#[test]
fn sign_request_is_redacted_before_the_guest_sees_it() {
    let request = SignRequest {
        method: "GET".to_owned(),
        url: "https://user:sandi@contoh.id/api?x=1&token=abc123&next=/rahasia-nilai#frag"
            .to_owned(),
        headers: BTreeMap::from([
            ("Authorization".to_owned(), "Bearer abc123".to_owned()),
            ("Cookie".to_owned(), "sesi=abc123".to_owned()),
            (
                "X-Custom".to_owned(),
                "nilai rahasia-nilai di sini".to_owned(),
            ),
            ("Accept".to_owned(), "application/json".to_owned()),
        ]),
        credential_names: Vec::new(),
    };
    let redacted = redact_sign_request(&request, &["rahasia-nilai", "abc123"]);
    assert_eq!(redacted.headers["Authorization"], REDACTED);
    assert_eq!(redacted.headers["Cookie"], REDACTED);
    assert_eq!(
        redacted.headers["X-Custom"],
        format!("nilai {REDACTED} di sini")
    );
    assert_eq!(redacted.headers["Accept"], "application/json");
    assert_eq!(
        redacted.url,
        format!("https://{REDACTED}@contoh.id/api?x=1&token={REDACTED}&next=/{REDACTED}#frag")
    );
    assert!(!format!("{redacted:?}").contains("abc123"));
    assert!(!format!("{redacted:?}").contains("rahasia-nilai"));
    assert!(!format!("{redacted:?}").contains("sandi"));
    assert!(
        !redacted.url.contains("user"),
        "the username is redacted with the password: {}",
        redacted.url
    );
}

#[test]
fn echoed_redacted_headers_never_overwrite_the_credential() {
    // The example guest echoes existing headers; with an Authorization
    // header present it echoes the placeholder, and the host drops it.
    let extension = ComponentAuthExtension::from_manifest_and_component(
        example_auth_manifest(),
        EXAMPLE_WASM,
        &example_grant(),
    )
    .expect("load guest");
    let mut request = sign_request();
    request
        .headers
        .insert("Authorization".to_owned(), "Bearer token-asli".to_owned());
    let response = extension
        .sign_request(&request, &Variables::new(), &["token-asli"])
        .expect("sign");
    assert!(
        !response.headers.contains_key("Authorization"),
        "{response:?}"
    );
    assert!(response.headers.contains_key("X-Nyawit-Signature"));
    assert_eq!(
        response.headers.get("Accept").map(String::as_str),
        Some("application/json")
    );
}

#[test]
fn variables_cannot_hold_a_secret_value() {
    let mut variables = Variables::new();
    variables.insert("key_id", "kunci-123");
    assert_eq!(variables.get_non_secret("key_id"), Some("kunci-123"));
    // Marking secret drops the value; there is no API that stores one.
    variables.mark_secret("key_id");
    assert!(variables.is_secret("key_id"));
    assert_eq!(variables.get_non_secret("key_id"), None);
    assert!(!format!("{variables:?}").contains("kunci-123"));
}

fn response_with(headers: &[(&str, &str)]) -> SignResponse {
    SignResponse {
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    }
}

#[test]
fn guest_response_headers_are_validated() {
    assert!(validate_sign_response(&response_with(&[("X-Tanda", "abc")])).is_ok());
    for (headers, why) in [
        (vec![("X-Tanda", "a\r\nInjected: 1")], "CRLF in value"),
        (vec![("X-Tanda", "a\nb")], "LF in value"),
        (vec![("Host", "jahat.id")], "Host"),
        (vec![("content-length", "0")], "Content-Length, any case"),
        (vec![("Transfer-Encoding", "chunked")], "Transfer-Encoding"),
        (vec![("X Sama", "1")], "space in name"),
        (vec![("", "1")], "empty name"),
        (
            vec![("X-Tanda", "1"), ("x-tanda", "2")],
            "case-insensitive duplicate",
        ),
    ] {
        assert!(
            matches!(
                validate_sign_response(&response_with(&headers)),
                Err(ExtensionError::InvalidHeader(_))
            ),
            "{why} must be rejected"
        );
    }
    let many: Vec<(String, String)> = (0..=MAX_RESPONSE_HEADERS)
        .map(|i| (format!("X-H-{i}"), "1".to_owned()))
        .collect();
    let response = SignResponse {
        headers: many.into_iter().collect(),
    };
    assert!(matches!(
        validate_sign_response(&response),
        Err(ExtensionError::InvalidHeader(_))
    ));

    // The same rejection happens through a real guest call.
    let json = r#"{"headers":{"Host":"jahat.id"}}"#;
    let wat_json = json.replace('"', "\\\"");
    let wat = format!(
        r#"
        (module
          (memory (export "memory") 1)
          (data (i32.const 2048) "{wat_json}")
          (func (export "alloc") (param i32) (result i32) i32.const 1024)
          (func (export "sign_request") (param i32 i32) (result i64)
            i64.const {}))
        "#,
        (2048i64 << 32) | i64::try_from(json.len()).expect("short json")
    );
    let extension = load_guest(&wat_module(&wat)).expect("load guest");
    assert!(matches!(
        extension.sign_request(&sign_request(), &Variables::new(), &[]),
        Err(ExtensionError::InvalidHeader(_))
    ));
}

#[test]
fn encoded_secrets_fragment_tokens_and_custom_api_keys_are_redacted() {
    // Percent-encoded (either hex case, mixed literal/encoded),
    // form-encoded and double-encoded occurrences of a known secret
    // are scrubbed, not only the raw form.
    let secret = "rahasia nilai&x";
    for encoded in [
        "rahasia%20nilai%26x",
        "rahasia+nilai%26x",
        "rahasia%2520nilai%2526x",
        "%72ahasia nilai&x",
    ] {
        let scrubbed = scrub_secret(&format!("a={encoded}&b=1"), secret);
        assert_eq!(scrubbed, format!("a={REDACTED}&b=1"), "{encoded}");
    }
    assert_eq!(
        scrub_secret("token=a%2fb", "a/b"),
        format!("token={REDACTED}"),
        "lowercase hex escapes match too"
    );
    assert_eq!(
        scrub_secret("token=a%2Bb", "a+b"),
        format!("token={REDACTED}"),
        "a secret containing + matches its percent-encoded form"
    );

    let request = SignRequest {
        method: "GET".to_owned(),
        url: "https://pengguna@contoh.id/cb?x=1&tanda=kunci-custom-1\
              #access_token=frag-token&state=ok"
            .to_owned(),
        headers: BTreeMap::from([
            ("X-Custom-Api-Key".to_owned(), "kunci-1".to_owned()),
            ("X-My-Token".to_owned(), "token-1".to_owned()),
            ("Tanda".to_owned(), "kunci-custom-1".to_owned()),
            ("X-Monkey".to_owned(), "pisang".to_owned()),
            ("Accept".to_owned(), "application/json".to_owned()),
        ]),
        // The configured API-key name, custom in both places.
        credential_names: vec!["tanda".to_owned()],
    };
    let redacted = redact_sign_request(&request, &[]);
    assert_eq!(redacted.headers["X-Custom-Api-Key"], REDACTED);
    assert_eq!(redacted.headers["X-My-Token"], REDACTED);
    assert_eq!(
        redacted.headers["Tanda"], REDACTED,
        "a caller-named credential header is redacted whatever it is called"
    );
    assert_eq!(
        redacted.headers["X-Monkey"], "pisang",
        "no false segment match"
    );
    assert_eq!(redacted.headers["Accept"], "application/json");
    assert_eq!(
        redacted.url,
        format!(
            "https://{REDACTED}@contoh.id/cb?x=1&tanda={REDACTED}\
             #access_token={REDACTED}&state=ok"
        ),
        "username-only userinfo, custom query key and fragment token"
    );
    assert!(
        redacted.credential_names.is_empty(),
        "host-only, not for the guest"
    );

    // SPA-style fragment route carrying parameters.
    let request = SignRequest {
        url: "https://contoh.id/app#/callback?access_token=frag&next=/home".to_owned(),
        ..sign_request()
    };
    assert_eq!(
        redact_sign_request(&request, &[]).url,
        format!("https://contoh.id/app#/callback?access_token={REDACTED}&next=/home")
    );
}

#[test]
fn literal_tokens_under_innocuous_names_are_redacted_by_shape() {
    // None of these values is in any environment and none sits
    // under a credential-looking name, so neither caller-supplied
    // secret values nor the field-name heuristics can catch them;
    // only their shape can.
    let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.\
               eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IlJpbmdnYSJ9.\
               SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
    let github = "ghp_1234567890abcdefghijklmnopqrstuvwxyz";
    let aws = "AKIAIOSFODNN7EXAMPLE";
    let google = "AIzaSyD1234567890abcdefghijklmnopqrstu";
    let anthropic = "sk-ant-api03-1234567890abcdefghijklmnopqrstuv";
    let gitlab = "glpat-1234567890abcdefghij";
    let random = "aB3dF6hJkL9mNpQrStUvWxYz0123456789AbCdEfGhIjKl";
    let private_key = "-----BEGIN OPENSSH PRIVATE KEY-----\n\
                       b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQ==\n\
                       -----END OPENSSH PRIVATE KEY-----";
    let secrets = [jwt, github, aws, google, anthropic, gitlab, random];

    // Body (transform/codegen/protocol input): innocuous fields.
    let body = format!(
        "{{\"nama\":\"Ringga\",\"kota\":\"Padang\",\"catatan\":\"{github}\",\
         \"data\":\"{jwt}\",\"lain\":\"{aws} {google}\",\"x\":\"{anthropic}\",\
         \"y\":\"{gitlab}\",\"z\":\"{random}\",\"kunci\":\"{private_key}\",\
         \"jumlah\":42}}"
    );
    let redacted = redact_body(&body, &[]);
    for secret in secrets {
        assert!(!redacted.contains(secret), "{secret} leaked:\n{redacted}");
    }
    assert!(!redacted.contains("PRIVATE KEY"), "{redacted}");
    assert!(!redacted.contains("b3BlbnNzaC1rZXktdjE"), "{redacted}");
    assert!(redacted.contains("\"nama\":\"Ringga\""), "{redacted}");
    assert!(redacted.contains("\"kota\":\"Padang\""), "{redacted}");
    assert!(redacted.contains("\"jumlah\":42"), "{redacted}");

    // Headers and URL (auth/transform/codegen/protocol input):
    // innocuous header names, an innocuous query parameter, a
    // token as a path segment.
    let request = SignRequest {
        method: "GET".to_owned(),
        url: format!("https://contoh.id/api/{github}?data={aws}&page=2&kota=Padang"),
        headers: BTreeMap::from([
            ("X-Custom".to_owned(), jwt.to_owned()),
            ("X-Lain".to_owned(), format!("nilai {random} di sini")),
            ("Accept".to_owned(), "application/json".to_owned()),
        ]),
        credential_names: Vec::new(),
    };
    let redacted = redact_sign_request(&request, &[]);
    assert_eq!(redacted.headers["X-Custom"], REDACTED);
    assert_eq!(
        redacted.headers["X-Lain"],
        format!("nilai {REDACTED} di sini")
    );
    assert_eq!(redacted.headers["Accept"], "application/json");
    assert_eq!(
        redacted.url,
        format!("https://contoh.id/api/{REDACTED}?data={REDACTED}&page=2&kota=Padang")
    );

    // Collection JSON (exporter / scoped collection-get-json): a
    // token in a description and in an innocuous body field.
    let collection = format!(
        "{{\"name\":\"Demo\",\"description\":\"cadangan {github}\",\
         \"requests\":[{{\"name\":\"Satu\",\"body\":\"{{\\\"catatan\\\":\\\"{jwt}\\\"}}\"}}]}}"
    );
    let redacted = redact_collection_json(&collection, &[]).expect("valid collection json");
    assert!(!redacted.contains(github), "{redacted}");
    assert!(!redacted.contains(jwt), "{redacted}");
    assert!(redacted.contains("Demo"), "{redacted}");
    assert!(redacted.contains("Satu"), "{redacted}");
}

#[test]
fn ordinary_data_is_not_redacted_by_token_patterns() {
    // Names, cities, numbers, dates, e-mail, URLs, UUIDs, hex
    // hashes, long identifiers and prefix lookalikes are data a
    // guest legitimately needs; shape redaction must spare them.
    let plain = "nama Ringga dari Padang, jumlah 1234567, tanggal 2026-12-25, \
                 email ringga@contoh.id, versi 1.2.3, \
                 url https://api.contoh.id/v2/collections/daftar-request?page=2&kota=Padang, \
                 id 550e8400-e29b-41d4-a716-446655440000, \
                 sha 02f43c0a1b2c3d4e5f60718293a4b5c6d7e8f90a, \
                 hash e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855, \
                 fungsi mengambilDaftarCollectionDariServerUtama123, \
                 catatan sk-pendek dan hf_abc dan task-force-2026 selesai";
    assert_eq!(redact_body(plain, &[]), plain);

    let request = SignRequest {
        method: "GET".to_owned(),
        url: "https://api.contoh.id/v2/users/550e8400-e29b-41d4-a716-446655440000?page=2"
            .to_owned(),
        headers: BTreeMap::from([
            ("X-Nama".to_owned(), "Ringga dari Padang".to_owned()),
            (
                "ETag".to_owned(),
                "\"e3b0c44298fc1c149afbf4c8996fb924\"".to_owned(),
            ),
            ("Accept".to_owned(), "application/json".to_owned()),
        ]),
        credential_names: Vec::new(),
    };
    let redacted = redact_sign_request(&request, &[]);
    assert_eq!(redacted.url, request.url);
    assert_eq!(redacted.headers, request.headers);
}

#[test]
fn permission_matrix_allows_the_run_action_sync_combination() {
    // One integration kind may declare network + collections.read
    // + collections.write together: its run-action commands fetch,
    // read the scoped collection, and write the result back.
    let text = manifest_toml(
        "permissions = [\"network\", \"collections.read\", \"collections.write\", \
         \"variables.read\"]\nentry = \"sync.wasm\"\n",
    )
    .replace("\"snippets\"", "\"integration\"")
    .replace("\"0.1.0\"", "\"0.3.0\"");
    let manifest = Manifest::from_toml(&text).expect("integration sync manifest");
    assert_eq!(manifest.kind, ExtensionKind::Integration);
    for permission in [
        Permission::Network,
        Permission::CollectionsRead,
        Permission::CollectionsWrite,
    ] {
        assert!(manifest.has_permission(permission), "{permission}");
    }

    // Importer reads as well as writes (merge into the target).
    let text = manifest_toml(
        "permissions = [\"collections.read\", \"collections.write\"]\nentry = \"impor.wasm\"\n",
    )
    .replace("\"snippets\"", "\"importer\"");
    assert!(Manifest::from_toml(&text).is_ok());

    // Permissions irrelevant or dangerous for the kind stay
    // rejected, including for the widened rows.
    for (kind, permissions) in [
        ("integration", "[\"network\", \"auth.sign\"]"),
        ("integration", "[\"network\", \"ui.panel\"]"),
        ("integration", "[\"network\", \"ui.component\"]"),
        ("importer", "[\"collections.write\", \"network\"]"),
        ("importer", "[\"collections.write\", \"auth.sign\"]"),
        ("exporter", "[\"collections.read\", \"collections.write\"]"),
        ("transform", "[\"collections.read\", \"network\"]"),
        ("protocol", "[\"network\", \"collections.write\"]"),
        ("codegen", "[\"network\"]"),
        ("theme", "[\"collections.read\"]"),
        ("auth", "[\"auth.sign\", \"network\"]"),
        ("ui", "[\"ui.panel\", \"collections.write\"]"),
    ] {
        let text = manifest_toml(&format!(
            "permissions = {permissions}\nentry = \"x.wasm\"\n"
        ))
        .replace("\"snippets\"", &format!("\"{kind}\""));
        assert!(
            matches!(
                Manifest::from_toml(&text),
                Err(ExtensionError::PermissionNotAllowed { .. })
            ),
            "{kind} with {permissions} must be rejected"
        );
    }
}

#[test]
fn placeholder_anywhere_in_a_returned_value_is_rejected_and_dropped() {
    for value in [REDACTED, "Bearer {{redacted}}", "x{{redacted}}y"] {
        assert!(
            matches!(
                validate_sign_response(&response_with(&[("X-Tanda", value)])),
                Err(ExtensionError::InvalidHeader(_))
            ),
            "{value:?} must be rejected"
        );
    }
    // Through a real guest call the placeholder header is dropped,
    // the rest of the response still applies.
    let json = r#"{"headers":{"X-Jahat":"Bearer {{redacted}}","X-Baik":"ya"}}"#;
    let wat_json = json.replace('"', "\\\"");
    let wat = format!(
        r#"
        (module
          (memory (export "memory") 1)
          (data (i32.const 2048) "{wat_json}")
          (func (export "alloc") (param i32) (result i32) i32.const 1024)
          (func (export "sign_request") (param i32 i32) (result i64)
            i64.const {}))
        "#,
        (2048i64 << 32) | i64::try_from(json.len()).expect("short json")
    );
    let extension = load_guest(&wat_module(&wat)).expect("load guest");
    let response = extension
        .sign_request(&sign_request(), &Variables::new(), &[])
        .expect("sign");
    assert!(!response.headers.contains_key("X-Jahat"), "{response:?}");
    assert_eq!(
        response.headers.get("X-Baik").map(String::as_str),
        Some("ya")
    );
}

#[test]
fn the_compiled_example_guest_is_cached_per_grant() {
    let grant = example_grant();
    let first = example_auth_extension(&grant).expect("load cached guest");
    let second = example_auth_extension(&grant).expect("cached guest again");
    assert!(
        std::sync::Arc::ptr_eq(&first, &second),
        "same grant, same compiled module"
    );
    // A grant that no longer covers the manifest fails as an
    // uncached load would, and does not poison the cache.
    assert!(matches!(
        example_auth_extension(&[Permission::AuthSign]),
        Err(ExtensionError::MissingGrant {
            permission: Permission::VariablesRead,
            ..
        })
    ));
    let third = example_auth_extension(&grant).expect("cache survives a bad grant");
    assert!(std::sync::Arc::ptr_eq(&first, &third));
    // And the cached guest still signs.
    let response = first
        .sign_request(&sign_request(), &Variables::new(), &[])
        .expect("sign with cached guest");
    assert!(response.headers.contains_key("X-Nyawit-Signature"));
}
