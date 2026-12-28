//! End-to-end WebAssembly Component Model test for `wit/since_v0.4.0/nyawit.wit`.
//!
//! Builds a **real** binary WebAssembly Component (`\0asm\x0d\x00\x01\0`) with
//! zero WASI imports using `wat` + `wit-parser` + `wit-component`, then runs
//! it through `ComponentAuthExtension` and `VersionedAuthExtension` to verify
//! the full canonical ABI round-trip:
//!
//! - `host.log(level, message)` import callable from the component;
//! - `host.get-variable("key_id")` returns non-secret value when granted,
//!   returns `none` for secret variables, and returns `none` when
//!   `variables.read` is not declared;
//! - request URL & credential headers arrive redacted (`{{redacted}}`);
//! - returned `result<sign-result, string>` headers pass host validation and
//!   drop any header echoing `{{redacted}}`.

use std::collections::BTreeMap;
use std::path::Path;

use nyawit_extensions::{
    ApiContract, CodegenRequest, ComponentAuthExtension, ComponentCodegenExtension,
    ComponentCustomExtension, ComponentDynamicVarExtension, ComponentExporterExtension,
    ComponentImporterExtension, ComponentIntegrationExtension, ComponentProtocolExtension,
    ComponentTransformExtension, ComponentUiExtension, HttpResponse, Manifest, Permission,
    ProtocolRequest, REDACTED, RunSummary, SignRequest, UiDirection, UiEvent, UiNode, UiTree,
    Variables, VersionedAuthExtension, is_wasm_component, validate_ui_tree,
};

fn build_component(core_wat: &str) -> Vec<u8> {
    build_component_for_world(core_wat, "extension")
}

fn build_component_for_world(core_wat: &str, world_name: &str) -> Vec<u8> {
    let mut core_wasm = wat::parse_str(core_wat).expect("valid core WAT");
    let mut resolve = wit_parser::Resolve::default();
    let wit_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("wit/since_v0.4.0");
    let (pkg, _) = resolve.push_dir(&wit_dir).expect("parse wit/since_v0.4.0");
    let world = resolve
        .select_world(&[pkg], Some(world_name))
        .expect("select world");
    wit_component::embed_component_metadata(
        &mut core_wasm,
        &resolve,
        world,
        wit_component::StringEncoding::UTF8,
        true,
    )
    .expect("embed component metadata");
    let component = wit_component::ComponentEncoder::default()
        .module(&core_wasm)
        .expect("load core module")
        .validate(true)
        .encode()
        .expect("encode component");
    assert!(is_wasm_component(&component));
    component
}

/// A real canonical-ABI guest targeting `nyawit:extensions@0.4.0`:
/// - Calls `host.log(info, "signing")`
/// - Calls `host.get-variable("key_id")`
/// - Returns headers:
///   - `X-Comp-Method`: the exact HTTP method received
///   - `X-Comp-Url`: the exact URL received (contains `{{redacted}}`, so host
///     must drop it!)
///   - `X-Comp-Echo`: `Bearer {{redacted}}` (must be dropped by host!)
///   - `X-Comp-Key`: the `key_id` value when `get-variable` returned `some`
fn auth_component_wat() -> &'static str {
    r#"(module
        (import "nyawit:extensions/host@0.4.0" "log"
            (func $log (param i32 i32 i32)))
        (import "nyawit:extensions/host@0.4.0" "get-variable"
            (func $get_var (param i32 i32 i32)))

        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))

        ;; Static strings in data section (offsets < 4096)
        (data (i32.const 16) "signing")
        (data (i32.const 32) "key_id")
        (data (i32.const 48) "X-Comp-Url")
        (data (i32.const 64) "X-Comp-Key")
        (data (i32.const 80) "X-Comp-Echo")
        (data (i32.const 96) "Bearer {{redacted}}")
        (data (i32.const 128) "X-Comp-Method")

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            ;; Align bump pointer up to $align (power of 2)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        (func (export "sign-request")
            (param $m_ptr i32) (param $m_len i32)
            (param $u_ptr i32) (param $u_len i32)
            (param $h_ptr i32) (param $h_len i32)
            (result i32)
            (local $var_ret i32)
            (local $has_key i32)
            (local $key_ptr i32)
            (local $key_len i32)
            (local $list_ptr i32)
            (local $count i32)
            (local $ret i32)

            ;; log(info=2, "signing", 7)
            (call $log (i32.const 2) (i32.const 16) (i32.const 7))

            ;; get-variable("key_id", 6, retptr=1024)
            (local.set $var_ret (i32.const 1024))
            (call $get_var (i32.const 32) (i32.const 6) (local.get $var_ret))
            (local.set $has_key (i32.load8_u (local.get $var_ret)))
            (local.set $key_ptr (i32.load (i32.add (local.get $var_ret) (i32.const 4))))
            (local.set $key_len (i32.load (i32.add (local.get $var_ret) (i32.const 8))))

            ;; Write header list at 2048 (each header = 16 bytes: name_ptr, name_len, val_ptr, val_len)
            (local.set $list_ptr (i32.const 2048))

            ;; Header 0: X-Comp-Url -> redacted url (dropped by host because it contains {{redacted}}!)
            (i32.store (i32.add (local.get $list_ptr) (i32.const 0)) (i32.const 48))
            (i32.store (i32.add (local.get $list_ptr) (i32.const 4)) (i32.const 10))
            (i32.store (i32.add (local.get $list_ptr) (i32.const 8)) (local.get $u_ptr))
            (i32.store (i32.add (local.get $list_ptr) (i32.const 12)) (local.get $u_len))

            ;; Header 1: X-Comp-Echo -> "Bearer {{redacted}}" (must be dropped by host)
            (i32.store (i32.add (local.get $list_ptr) (i32.const 16)) (i32.const 80))
            (i32.store (i32.add (local.get $list_ptr) (i32.const 20)) (i32.const 11))
            (i32.store (i32.add (local.get $list_ptr) (i32.const 24)) (i32.const 96))
            (i32.store (i32.add (local.get $list_ptr) (i32.const 28)) (i32.const 19))

            ;; Header 2: X-Comp-Method -> HTTP method received
            (i32.store (i32.add (local.get $list_ptr) (i32.const 32)) (i32.const 128))
            (i32.store (i32.add (local.get $list_ptr) (i32.const 36)) (i32.const 13))
            (i32.store (i32.add (local.get $list_ptr) (i32.const 40)) (local.get $m_ptr))
            (i32.store (i32.add (local.get $list_ptr) (i32.const 44)) (local.get $m_len))
            (local.set $count (i32.const 3))

            ;; Optional Header 3: X-Comp-Key -> key_id value
            (if (local.get $has_key)
                (then
                    (i32.store (i32.add (local.get $list_ptr) (i32.const 48)) (i32.const 64))
                    (i32.store (i32.add (local.get $list_ptr) (i32.const 52)) (i32.const 10))
                    (i32.store (i32.add (local.get $list_ptr) (i32.const 56)) (local.get $key_ptr))
                    (i32.store (i32.add (local.get $list_ptr) (i32.const 60)) (local.get $key_len))
                    (local.set $count (i32.const 4))))

            ;; Write result<sign-result, string> at 3072:
            ;; disc = 0 (ok), list_ptr, count
            (local.set $ret (i32.const 3072))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (local.get $list_ptr))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (local.get $count))
            (local.get $ret))
    )"#
}

fn component_manifest(perms: &str) -> Manifest {
    Manifest::from_toml(&format!(
        r#"
id = "dev.nyawit.comp-auth"
name = "Component Auth"
version = "0.2.0"
api-version = "0.4.0"
kind = "auth"
description = "Real Component Model signing guest."
author = "Nyawit Dev"
license = "MIT"
permissions = [{perms}]
entry = "auth.wasm"
"#
    ))
    .expect("valid v0.2.0 manifest")
}

#[test]
fn component_model_v0_2_end_to_end_signs_redacts_and_gates_variables() {
    let component_bytes = build_component(auth_component_wat());
    let manifest = component_manifest(r#""auth.sign", "variables.read""#);
    let granted = [Permission::AuthSign, Permission::VariablesRead];

    let ext = VersionedAuthExtension::from_manifest_and_wasm(manifest, &component_bytes, &granted)
        .expect("loads real component through versioned dispatcher");
    assert_eq!(ext.contract(), ApiContract::V0_4Component);

    let mut vars = Variables::new();
    vars.insert("key_id", "pub-key-42");
    vars.mark_secret("api_secret");

    let req = SignRequest {
        method: "POST".to_owned(),
        url: "https://user:pass@api.example.com/v1?token=supersecret&ok=1".to_owned(),
        headers: BTreeMap::from([("Authorization".to_owned(), "Bearer top-secret".to_owned())]),
        credential_names: Vec::new(),
    };
    let resp = ext
        .sign_request(&req, &vars, &["supersecret", "top-secret"])
        .expect("component sign_request succeeds");

    // Method passed across canonical ABI cleanly.
    assert_eq!(
        resp.headers.get("X-Comp-Method").map(String::as_str),
        Some("POST")
    );
    // Non-secret variable passed across canonical ABI.
    assert_eq!(
        resp.headers.get("X-Comp-Key").map(String::as_str),
        Some("pub-key-42")
    );
    // Because the host redacted the URL (containing `{{redacted}}`), echoing
    // it back in X-Comp-Url proves BOTH redaction AND placeholder drop!
    assert!(!resp.headers.contains_key("X-Comp-Url"));
    let _ = REDACTED;
    // Echoed placeholder header dropped by host.
    assert!(!resp.headers.contains_key("X-Comp-Echo"));

    // Secret variable under `key_id` must return `none` (no X-Comp-Key).
    let mut secret_vars = Variables::new();
    secret_vars.mark_secret("key_id");
    let resp_secret = ext
        .sign_request(&req, &secret_vars, &["supersecret", "top-secret"])
        .expect("succeeds without secret");
    assert!(!resp_secret.headers.contains_key("X-Comp-Key"));

    // Without `variables.read`, `get-variable` must return `none`.
    let no_var_manifest = component_manifest(r#""auth.sign""#);
    let no_var_ext = ComponentAuthExtension::from_manifest_and_component(
        no_var_manifest,
        &component_bytes,
        &[Permission::AuthSign],
    )
    .expect("loads without variables.read");
    let resp_no_var = no_var_ext
        .sign_request(&req, &vars, &["supersecret", "top-secret"])
        .expect("succeeds without variable permission");
    assert!(!resp_no_var.headers.contains_key("X-Comp-Key"));
}

/// Real `dynamic-variable-extension` component: reads non-secret variable
/// `prefix`, falls back to `"dyn:"` when missing/secret/unpermitted, and
/// appends the requested variable name.
fn dynvar_component_wat() -> &'static str {
    r#"(module
        (import "nyawit:extensions/host@0.4.0" "get-variable"
            (func $get_var (param i32 i32 i32)))
        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))
        (data (i32.const 16) "prefix")
        (data (i32.const 32) "dyn:")

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        (func (export "resolve-variable")
            (param $n_ptr i32) (param $n_len i32)
            (param $a_ptr i32) (param $a_len i32)
            (result i32)
            (local $var_ret i32)
            (local $has i32)
            (local $p_ptr i32)
            (local $p_len i32)
            (local $out i32)
            (local $total i32)
            (local $ret i32)

            (local.set $var_ret (i32.const 1024))
            (call $get_var (i32.const 16) (i32.const 6) (local.get $var_ret))
            (local.set $has (i32.load8_u (local.get $var_ret)))
            (if (local.get $has)
                (then
                    (local.set $p_ptr (i32.load (i32.add (local.get $var_ret) (i32.const 4))))
                    (local.set $p_len (i32.load (i32.add (local.get $var_ret) (i32.const 8)))))
                (else
                    (local.set $p_ptr (i32.const 32))
                    (local.set $p_len (i32.const 4))))

            (local.set $out (i32.const 2048))
            (memory.copy (local.get $out) (local.get $p_ptr) (local.get $p_len))
            (memory.copy
                (i32.add (local.get $out) (local.get $p_len))
                (local.get $n_ptr)
                (local.get $n_len))
            (local.set $total (i32.add (local.get $p_len) (local.get $n_len)))

            (local.set $ret (i32.const 3072))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (local.get $out))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (local.get $total))
            (local.get $ret))
    )"#
}

#[test]
fn dynamic_variable_component_v0_2_end_to_end() {
    let component_bytes =
        build_component_for_world(dynvar_component_wat(), "dynamic-variable-extension");
    let manifest = Manifest::from_toml(
        r#"
id = "dev.nyawit.dynvar"
name = "DynVar"
version = "0.2.0"
api-version = "0.4.0"
kind = "dynamic-variable"
description = "Dynamic variable component."
author = "Nyawit Dev"
license = "MIT"
permissions = ["variables.read"]
entry = "dynvar.wasm"
"#,
    )
    .expect("valid dynvar manifest");
    let ext = ComponentDynamicVarExtension::from_manifest_and_component(
        manifest,
        &component_bytes,
        &[Permission::VariablesRead],
    )
    .expect("loads dynvar component");

    let mut vars = Variables::new();
    vars.insert("prefix", "ok:");
    assert_eq!(
        ext.resolve_variable("user_id", &[], &vars)
            .expect("resolve"),
        "ok:user_id"
    );

    // A guest echoing a {{variable}} placeholder back would have
    // the host substitute a value it may not read: refused.
    assert!(
        ext.resolve_variable("{{secret}}", &[], &vars).is_err(),
        "placeholder output must fail closed"
    );

    // Secret variable under `prefix` falls back to default prefix.
    let mut secret_vars = Variables::new();
    secret_vars.mark_secret("prefix");
    assert_eq!(
        ext.resolve_variable("user_id", &[], &secret_vars)
            .expect("resolve without secret"),
        "dyn:user_id"
    );
}

/// Real `codegen-extension` component (zero permissions): returns
/// `"{method} {url}"` using the host-redacted request.
fn codegen_component_wat() -> &'static str {
    r#"(module
        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        (func (export "generate-code")
            (param $m_ptr i32) (param $m_len i32)
            (param $u_ptr i32) (param $u_len i32)
            (param $h_ptr i32) (param $h_len i32)
            (param $b_has i32) (param $b_ptr i32) (param $b_len i32)
            (result i32)
            (local $out i32)
            (local $pos i32)
            (local $ret i32)

            (local.set $out (i32.const 2048))
            (memory.copy (local.get $out) (local.get $m_ptr) (local.get $m_len))
            (local.set $pos (local.get $m_len))
            (i32.store8 (i32.add (local.get $out) (local.get $pos)) (i32.const 32))
            (local.set $pos (i32.add (local.get $pos) (i32.const 1)))
            (memory.copy
                (i32.add (local.get $out) (local.get $pos))
                (local.get $u_ptr)
                (local.get $u_len))
            (local.set $pos (i32.add (local.get $pos) (local.get $u_len)))

            (local.set $ret (i32.const 3072))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (local.get $out))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (local.get $pos))
            (local.get $ret))
    )"#
}

#[test]
fn codegen_component_v0_2_end_to_end_redacts_secrets() {
    let component_bytes = build_component_for_world(codegen_component_wat(), "codegen-extension");
    let manifest = Manifest::from_toml(
        r#"
id = "dev.nyawit.codegen-mini"
name = "Mini Codegen"
version = "0.2.0"
api-version = "0.4.0"
kind = "codegen"
description = "Minimal codegen component."
author = "Nyawit Dev"
license = "MIT"
permissions = []
entry = "codegen.wasm"
"#,
    )
    .expect("valid codegen manifest");
    let ext =
        ComponentCodegenExtension::from_manifest_and_component(manifest, &component_bytes, &[])
            .expect("loads codegen component with zero permissions");

    let req = CodegenRequest {
        method: "GET".to_owned(),
        url: "https://api.example.com/items?api_key=real-secret".to_owned(),
        headers: BTreeMap::from([("Authorization".to_owned(), "Bearer top-secret".to_owned())]),
        body: Some("{\"secret\":\"real-secret\"}".to_owned()),
        credential_names: Vec::new(),
    };
    let code = ext
        .generate_code(&req, &["real-secret", "top-secret"])
        .expect("codegen succeeds");
    assert!(
        code.starts_with("GET https://api.example.com/items?"),
        "{code}"
    );
    assert!(!code.contains("real-secret"), "{code}");
    assert!(code.contains(REDACTED), "{code}");
}

/// Real `transform-extension` component:
/// - `transform-request`: echoes back the redacted request unchanged
/// - `transform-response`: echoes back the response unchanged
/// - `validate`: returns one passing assertion `status_200` when status == 200
fn transform_component_wat() -> &'static str {
    r#"(module
        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))
        (data (i32.const 16) "status_200")

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        (func (export "transform-request")
            (param $m_ptr i32) (param $m_len i32)
            (param $u_ptr i32) (param $u_len i32)
            (param $h_ptr i32) (param $h_len i32)
            (param $b_has i32) (param $b_ptr i32) (param $b_len i32)
            (result i32)
            (local $ret i32)
            ;; result<codegen-request, string> layout:
            ;; 0: disc (u8)
            ;; 4: method ptr, 8: method len
            ;; 12: url ptr, 16: url len
            ;; 20: headers ptr, 24: headers len
            ;; 28: body option disc (u8), 32: body ptr, 36: body len
            (local.set $ret (i32.const 2048))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (local.get $m_ptr))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (local.get $m_len))
            (i32.store (i32.add (local.get $ret) (i32.const 12)) (local.get $u_ptr))
            (i32.store (i32.add (local.get $ret) (i32.const 16)) (local.get $u_len))
            (i32.store (i32.add (local.get $ret) (i32.const 20)) (local.get $h_ptr))
            (i32.store (i32.add (local.get $ret) (i32.const 24)) (local.get $h_len))
            (i32.store8 (i32.add (local.get $ret) (i32.const 28)) (local.get $b_has))
            (i32.store (i32.add (local.get $ret) (i32.const 32)) (local.get $b_ptr))
            (i32.store (i32.add (local.get $ret) (i32.const 36)) (local.get $b_len))
            (local.get $ret))

        (func (export "transform-response")
            (param $status i32)
            (param $h_ptr i32) (param $h_len i32)
            (param $b_ptr i32) (param $b_len i32)
            (result i32)
            (local $ret i32)
            ;; result<http-response, string>:
            ;; 0: disc (u8), 4: status (u16), 8: headers ptr, 12: headers len, 16: body ptr, 20: body len
            (local.set $ret (i32.const 2560))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store16 (i32.add (local.get $ret) (i32.const 4)) (local.get $status))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (local.get $h_ptr))
            (i32.store (i32.add (local.get $ret) (i32.const 12)) (local.get $h_len))
            (i32.store (i32.add (local.get $ret) (i32.const 16)) (local.get $b_ptr))
            (i32.store (i32.add (local.get $ret) (i32.const 20)) (local.get $b_len))
            (local.get $ret))

        (func (export "validate")
            (param $status i32)
            (param $h_ptr i32) (param $h_len i32)
            (param $b_ptr i32) (param $b_len i32)
            (result i32)
            (local $item i32)
            (local $ret i32)
            ;; assertion-result layout (24 bytes):
            ;; 0: name ptr, 4: name len, 8: passed (u8), 12: msg disc (u8), 16: msg ptr, 20: msg len
            (local.set $item (i32.const 3072))
            (i32.store (local.get $item) (i32.const 16))
            (i32.store (i32.add (local.get $item) (i32.const 4)) (i32.const 10))
            (i32.store8
                (i32.add (local.get $item) (i32.const 8))
                (i32.eq (local.get $status) (i32.const 200)))
            (i32.store8 (i32.add (local.get $item) (i32.const 12)) (i32.const 0))

            (local.set $ret (i32.const 3200))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (local.get $item))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (i32.const 1))
            (local.get $ret))
    )"#
}

#[test]
fn transform_and_validate_component_v0_2_end_to_end() {
    let component_bytes =
        build_component_for_world(transform_component_wat(), "transform-extension");
    let manifest = Manifest::from_toml(
        r#"
id = "dev.nyawit.transform-mini"
name = "Mini Transform"
version = "0.2.0"
api-version = "0.4.0"
kind = "transform"
description = "Transform and validate component."
author = "Nyawit Dev"
license = "MIT"
permissions = ["collections.read"]
entry = "transform.wasm"
"#,
    )
    .expect("valid transform manifest");
    let ext = ComponentTransformExtension::from_manifest_and_component(
        manifest,
        &component_bytes,
        &[Permission::CollectionsRead],
    )
    .expect("loads transform component");

    let req = CodegenRequest {
        method: "POST".to_owned(),
        url: "https://api.example.com/v1?token=secret-1".to_owned(),
        headers: BTreeMap::from([("Authorization".to_owned(), "Bearer top-secret".to_owned())]),
        body: Some("{\"k\":\"secret-1\"}".to_owned()),
        credential_names: Vec::new(),
    };
    let transformed = ext
        .transform_request(&req, &Variables::new(), &["secret-1", "top-secret"])
        .expect("transform_request succeeds");
    assert_eq!(transformed.method, "POST");
    assert!(!transformed.url.contains("secret-1"));
    assert!(
        transformed
            .body
            .as_deref()
            .is_some_and(|b| !b.contains("secret-1"))
    );

    let res = HttpResponse {
        status: 200,
        headers: BTreeMap::new(),
        body: "{\"ok\":true}".to_owned(),
    };
    let out_res = ext
        .transform_response(&res, &Variables::new(), &[])
        .expect("transform_response succeeds");
    assert_eq!(out_res.status, 200);
    assert_eq!(out_res.body, "{\"ok\":true}");

    let assertions = ext
        .validate(&res, &Variables::new(), &[])
        .expect("validate succeeds");
    assert_eq!(assertions.len(), 1);
    assert_eq!(assertions[0].name, "status_200");
    assert!(assertions[0].passed);

    let bad = HttpResponse { status: 500, ..res };
    let bad_assertions = ext
        .validate(&bad, &Variables::new(), &[])
        .expect("validate 500 succeeds");
    assert!(!bad_assertions[0].passed);
}

fn importer_component_wat() -> &'static str {
    r#"(module
        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))
        (data (i32.const 16) "{\"name\":\"imported\"}")

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        (func (export "import-collection")
            (param $b_ptr i32) (param $b_len i32)
            (param $f_ptr i32) (param $f_len i32)
            (result i32)
            (local $ret i32)
            (local.set $ret (i32.const 2048))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (i32.const 16))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (i32.const 19))
            (local.get $ret))
    )"#
}

fn exporter_component_wat() -> &'static str {
    r#"(module
        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        (func (export "export-collection")
            (param $j_ptr i32) (param $j_len i32)
            (result i32)
            (local $ret i32)
            (local.set $ret (i32.const 2048))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (local.get $j_ptr))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (local.get $j_len))
            (local.get $ret))
    )"#
}

#[test]
fn importer_and_exporter_component_v0_2_end_to_end() {
    let imp_bytes = build_component_for_world(importer_component_wat(), "importer-extension");
    let imp_manifest = Manifest::from_toml(
        r#"
id = "dev.nyawit.importer-mini"
name = "Mini Importer"
version = "0.2.0"
api-version = "0.4.0"
kind = "importer"
description = "Minimal importer component."
author = "Nyawit Dev"
license = "MIT"
permissions = ["collections.write"]
entry = "importer.wasm"
"#,
    )
    .expect("valid importer manifest");
    let importer = ComponentImporterExtension::from_manifest_and_component(
        imp_manifest,
        &imp_bytes,
        &[Permission::CollectionsWrite],
    )
    .expect("loads importer");
    assert_eq!(
        importer
            .import_collection(b"raw-file", "demo.custom")
            .expect("import succeeds"),
        "{\"name\":\"imported\"}"
    );

    let exp_bytes = build_component_for_world(exporter_component_wat(), "exporter-extension");
    let exp_manifest = Manifest::from_toml(
        r#"
id = "dev.nyawit.exporter-mini"
name = "Mini Exporter"
version = "0.2.0"
api-version = "0.4.0"
kind = "exporter"
description = "Minimal exporter component."
author = "Nyawit Dev"
license = "MIT"
permissions = ["collections.read"]
entry = "exporter.wasm"
"#,
    )
    .expect("valid exporter manifest");
    let exporter = ComponentExporterExtension::from_manifest_and_component(
        exp_manifest,
        &exp_bytes,
        &[Permission::CollectionsRead],
    )
    .expect("loads exporter");
    assert_eq!(
        exporter
            .export_collection("{\"name\":\"exported\"}", &[])
            .expect("export succeeds"),
        b"{\"name\":\"exported\"}"
    );
}

fn integration_component_wat() -> &'static str {
    r#"(module
        (import "nyawit:extensions/host@0.4.0" "log"
            (func $log (param i32 i32 i32)))
        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))
        (data (i32.const 16) "run-finished")

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        (func (export "on-run-finished")
            (param $name_ptr i32) (param $name_len i32)
            (param $total i32) (param $passed i32) (param $failed i32) (param $skipped i32)
            (param $dur i64)
            (result i32)
            (local $ret i32)
            (call $log (i32.const 2) (i32.const 16) (i32.const 12))
            ;; result<_, string> disc = 0 (ok)
            (local.set $ret (i32.const 2048))
            (i32.store8 (local.get $ret) (i32.const 0))
            (local.get $ret))
    )"#
}

fn ui_component_wat() -> &'static str {
    r#"(module
        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))
        (data (i32.const 16) "container")
        (data (i32.const 32) "button")
        (data (i32.const 48) "Hello UI")
        (data (i32.const 64) "clicked")

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        ;; Build a 2-node arena tree: node[0] = container(column, [1]), node[1] = button("Hello UI", action="clicked")
        (func $write_tree (result i32)
            (local $children i32)
            (local $nodes i32)
            ;; children array [1u32] at 1024
            (local.set $children (i32.const 1024))
            (i32.store (local.get $children) (i32.const 1))

            ;; ui-node layout (44 bytes, aligned to 4):
            ;; 0: kind_ptr, 4: kind_len
            ;; 8: text_disc (u8), 12: text_ptr, 16: text_len
            ;; 20: action_disc (u8), 24: action_ptr, 28: action_len
            ;; 32: direction (u8: row=0, column=1)
            ;; 36: children_ptr, 40: children_len
            (local.set $nodes (i32.const 1536))

            ;; node[0]: container
            (i32.store (i32.add (local.get $nodes) (i32.const 0)) (i32.const 16))
            (i32.store (i32.add (local.get $nodes) (i32.const 4)) (i32.const 9))
            (i32.store8 (i32.add (local.get $nodes) (i32.const 8)) (i32.const 0))
            (i32.store8 (i32.add (local.get $nodes) (i32.const 20)) (i32.const 0))
            (i32.store8 (i32.add (local.get $nodes) (i32.const 32)) (i32.const 1))
            (i32.store (i32.add (local.get $nodes) (i32.const 36)) (local.get $children))
            (i32.store (i32.add (local.get $nodes) (i32.const 40)) (i32.const 1))

            ;; node[1]: button
            (i32.store (i32.add (local.get $nodes) (i32.const 44)) (i32.const 32))
            (i32.store (i32.add (local.get $nodes) (i32.const 48)) (i32.const 6))
            (i32.store8 (i32.add (local.get $nodes) (i32.const 52)) (i32.const 1))
            (i32.store (i32.add (local.get $nodes) (i32.const 56)) (i32.const 48))
            (i32.store (i32.add (local.get $nodes) (i32.const 60)) (i32.const 8))
            (i32.store8 (i32.add (local.get $nodes) (i32.const 64)) (i32.const 1))
            (i32.store (i32.add (local.get $nodes) (i32.const 68)) (i32.const 64))
            (i32.store (i32.add (local.get $nodes) (i32.const 72)) (i32.const 7))
            (i32.store8 (i32.add (local.get $nodes) (i32.const 76)) (i32.const 0))
            (i32.store (i32.add (local.get $nodes) (i32.const 80)) (i32.const 0))
            (i32.store (i32.add (local.get $nodes) (i32.const 84)) (i32.const 0))

            (local.get $nodes))

        (func (export "render-view")
            (param $v_ptr i32) (param $v_len i32)
            (result i32)
            (local $nodes i32)
            (local $ret i32)
            (local.set $nodes (call $write_tree))
            ;; result<ui-tree, string>: 0: disc, 4: root, 8: nodes_ptr, 12: nodes_len
            (local.set $ret (i32.const 2048))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (local.get $nodes))
            (i32.store (i32.add (local.get $ret) (i32.const 12)) (i32.const 2))
            (local.get $ret))

        (func (export "on-ui-event")
            (param $v_ptr i32) (param $v_len i32)
            (param $a_ptr i32) (param $a_len i32)
            (param $p_has i32) (param $p_ptr i32) (param $p_len i32)
            (result i32)
            (local $ret i32)
            ;; result<option<ui-tree>, string>: ok(none)
            (local.set $ret (i32.const 2560))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store8 (i32.add (local.get $ret) (i32.const 4)) (i32.const 0))
            (local.get $ret))
    )"#
}

#[test]
fn integration_and_ui_component_v0_2_end_to_end() {
    let int_bytes = build_component_for_world(integration_component_wat(), "integration-extension");
    let int_manifest = Manifest::from_toml(
        r#"
id = "dev.nyawit.integration-mini"
name = "Mini Integration"
version = "0.2.0"
api-version = "0.4.0"
kind = "integration"
description = "Minimal integration component."
author = "Nyawit Dev"
license = "MIT"
permissions = ["network"]
entry = "integration.wasm"
"#,
    )
    .expect("valid integration manifest");
    let integration = ComponentIntegrationExtension::from_manifest_and_component(
        int_manifest,
        &int_bytes,
        &[Permission::Network],
    )
    .expect("loads integration component");
    integration
        .on_run_finished(
            &RunSummary {
                collection_name: "Demo".to_owned(),
                total: 3,
                passed: 2,
                failed: 1,
                skipped: 0,
                duration_ms: 42,
            },
            &Variables::new(),
        )
        .expect("on_run_finished succeeds");

    let ui_bytes = build_component_for_world(ui_component_wat(), "ui-extension");
    let ui_manifest = Manifest::from_toml(
        r#"
id = "dev.nyawit.ui-mini"
name = "Mini UI"
version = "0.2.0"
api-version = "0.4.0"
kind = "ui"
description = "Minimal declarative UI component."
author = "Nyawit Dev"
license = "MIT"
permissions = ["ui.panel"]
entry = "ui.wasm"
"#,
    )
    .expect("valid ui manifest");
    let ui = ComponentUiExtension::from_manifest_and_component(
        ui_manifest,
        &ui_bytes,
        &[Permission::UiPanel],
    )
    .expect("loads ui component");
    let tree = ui
        .render_view("demo.panel", &Variables::new())
        .expect("render_view returns validated tree");
    assert_eq!(tree.root, 0);
    assert_eq!(tree.nodes.len(), 2);
    assert_eq!(tree.nodes[0].direction, UiDirection::Column);
    assert_eq!(tree.nodes[1].text.as_deref(), Some("Hello UI"));
    assert_eq!(tree.nodes[1].action_id.as_deref(), Some("clicked"));
    assert!(
        ui.on_ui_event(
            &UiEvent {
                view_id: "demo.panel".to_owned(),
                action_id: "clicked".to_owned(),
                payload: None,
            },
            &Variables::new(),
        )
        .expect("on_ui_event succeeds")
        .is_none()
    );

    // Cycle and unknown-kind checks must reject bad trees.
    let cyclic = UiTree {
        root: 0,
        nodes: vec![UiNode {
            kind: "container".to_owned(),
            text: None,
            action_id: None,
            direction: UiDirection::Column,
            children: vec![0],
        }],
    };
    assert!(validate_ui_tree(&cyclic).is_err());
    let unknown = UiTree {
        root: 0,
        nodes: vec![UiNode {
            kind: "webview".to_owned(),
            text: None,
            action_id: None,
            direction: UiDirection::Column,
            children: vec![],
        }],
    };
    assert!(validate_ui_tree(&unknown).is_err());
}

fn protocol_component_wat() -> &'static str {
    r#"(module
        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))
        (data (i32.const 16) "proto-ok")

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        (func (export "send-protocol")
            (param $s_ptr i32) (param $s_len i32)
            (param $u_ptr i32) (param $u_len i32)
            (param $h_ptr i32) (param $h_len i32)
            (param $b_has i32) (param $b_ptr i32) (param $b_len i32)
            (result i32)
            (local $ret i32)
            ;; result<http-response, string>:
            ;; 0: disc, 4: status(u16), 8: headers_ptr, 12: headers_len, 16: body_ptr, 20: body_len
            (local.set $ret (i32.const 2048))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store16 (i32.add (local.get $ret) (i32.const 4)) (i32.const 201))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 12)) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 16)) (i32.const 16))
            (i32.store (i32.add (local.get $ret) (i32.const 20)) (i32.const 8))
            (local.get $ret))
    )"#
}

fn custom_component_wat() -> &'static str {
    r#"(module
        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))
        (data (i32.const 16) "badge")
        (data (i32.const 32) "Custom!")

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        (func (export "render-component")
            (param $id_ptr i32) (param $id_len i32)
            (param $p_ptr i32) (param $p_len i32)
            (result i32)
            (local $node i32)
            (local $ret i32)
            (local.set $node (i32.const 1536))
            (i32.store (i32.add (local.get $node) (i32.const 0)) (i32.const 16))
            (i32.store (i32.add (local.get $node) (i32.const 4)) (i32.const 5))
            (i32.store8 (i32.add (local.get $node) (i32.const 8)) (i32.const 1))
            (i32.store (i32.add (local.get $node) (i32.const 12)) (i32.const 32))
            (i32.store (i32.add (local.get $node) (i32.const 16)) (i32.const 7))
            (i32.store8 (i32.add (local.get $node) (i32.const 20)) (i32.const 0))
            (i32.store8 (i32.add (local.get $node) (i32.const 32)) (i32.const 0))
            (i32.store (i32.add (local.get $node) (i32.const 36)) (i32.const 0))
            (i32.store (i32.add (local.get $node) (i32.const 40)) (i32.const 0))

            (local.set $ret (i32.const 2048))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (local.get $node))
            (i32.store (i32.add (local.get $ret) (i32.const 12)) (i32.const 1))
            (local.get $ret))

        (func (export "on-component-event")
            (param $v_ptr i32) (param $v_len i32)
            (param $a_ptr i32) (param $a_len i32)
            (param $p_has i32) (param $p_ptr i32) (param $p_len i32)
            (result i32)
            (local $ret i32)
            (local.set $ret (i32.const 2560))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store8 (i32.add (local.get $ret) (i32.const 4)) (i32.const 0))
            (local.get $ret))
    )"#
}

#[test]
fn protocol_and_component_v0_2_end_to_end() {
    let proto_bytes = build_component_for_world(protocol_component_wat(), "protocol-extension");
    let proto_manifest = Manifest::from_toml(
        r#"
id = "dev.nyawit.proto-mini"
name = "Mini Protocol"
version = "0.2.0"
api-version = "0.4.0"
kind = "protocol"
description = "Minimal custom protocol component."
author = "Nyawit Dev"
license = "MIT"
permissions = ["network"]
entry = "proto.wasm"
"#,
    )
    .expect("valid protocol manifest");
    let proto = ComponentProtocolExtension::from_manifest_and_component(
        proto_manifest,
        &proto_bytes,
        &[Permission::Network],
    )
    .expect("loads protocol component");
    let resp = proto
        .send_protocol(
            &ProtocolRequest {
                scheme: "custom".to_owned(),
                url: "custom://host/item?token=secret-x".to_owned(),
                headers: BTreeMap::new(),
                body: None,
                credential_names: Vec::new(),
            },
            &Variables::new(),
            &["secret-x"],
        )
        .expect("send_protocol succeeds");
    assert_eq!(resp.status, 201);
    assert_eq!(resp.body, "proto-ok");

    let comp_bytes = build_component_for_world(custom_component_wat(), "component-extension");
    let comp_manifest = Manifest::from_toml(
        r#"
id = "dev.nyawit.comp-mini"
name = "Mini Component"
version = "0.2.0"
api-version = "0.4.0"
kind = "component"
description = "Minimal custom UI component variant."
author = "Nyawit Dev"
license = "MIT"
permissions = ["ui.component"]
entry = "comp.wasm"
"#,
    )
    .expect("valid component manifest");
    let comp = ComponentCustomExtension::from_manifest_and_component(
        comp_manifest,
        &comp_bytes,
        &[Permission::UiComponent],
    )
    .expect("loads custom component");
    let tree = comp
        .render_component("nyawit.badge", "{}")
        .expect("render_component succeeds");
    assert_eq!(tree.nodes.len(), 1);
    assert_eq!(tree.nodes[0].kind, "badge");
    assert_eq!(tree.nodes[0].text.as_deref(), Some("Custom!"));
    assert!(
        comp.on_component_event(&UiEvent {
            view_id: "nyawit.badge".to_owned(),
            action_id: "tap".to_owned(),
            payload: None,
        })
        .expect("on_component_event succeeds")
        .is_none()
    );
}

fn build_component_for_world_v03(core_wat: &str, world_name: &str) -> Vec<u8> {
    let mut core_wasm = wat::parse_str(core_wat).expect("valid core WAT");
    let mut resolve = wit_parser::Resolve::default();
    let wit_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("wit/since_v0.4.0");
    let (pkg, _) = resolve.push_dir(&wit_dir).expect("parse wit/since_v0.4.0");
    let world = resolve
        .select_world(&[pkg], Some(world_name))
        .expect("select v0.3 world");
    wit_component::embed_component_metadata(
        &mut core_wasm,
        &resolve,
        world,
        wit_component::StringEncoding::UTF8,
        true,
    )
    .expect("embed v0.3 component metadata");
    let component = wit_component::ComponentEncoder::default()
        .module(&core_wasm)
        .expect("load core module")
        .validate(true)
        .encode()
        .expect("encode v0.3 component");
    assert!(is_wasm_component(&component));
    component
}

#[test]
fn component_model_v0_3_auth_and_exporter_end_to_end() {
    // The v0.2 auth guest, rebuilt against the v0.3 contract: same
    // sign-request world, superset host interface.
    let wat = auth_component_wat().replace("@0.2.0", "@0.3.0");
    let component_bytes = build_component_for_world_v03(&wat, "extension");
    let manifest = Manifest::from_toml(
        r#"
id = "dev.nyawit.comp-auth-v03"
name = "Component Auth v0.3"
version = "0.3.0"
api-version = "0.4.0"
kind = "auth"
description = "Real Component Model v0.3 signing guest."
author = "Nyawit Dev"
license = "MIT"
permissions = ["auth.sign", "variables.read"]
entry = "auth.wasm"
"#,
    )
    .expect("v0.3.0 manifest is accepted");
    assert_eq!(manifest.api_contract(), Some(ApiContract::V0_4Component));
    let ext = VersionedAuthExtension::from_manifest_and_wasm(
        manifest,
        &component_bytes,
        &[Permission::AuthSign, Permission::VariablesRead],
    )
    .expect("loads v0.3 component through versioned dispatcher");
    assert_eq!(ext.contract(), ApiContract::V0_4Component);
    let mut vars = Variables::new();
    vars.insert("key_id", "pub-key-42");
    let req = SignRequest {
        method: "GET".to_owned(),
        url: "https://api.example.com/v1?token=top-secret&ok=1".to_owned(),
        headers: BTreeMap::from([("Authorization".to_owned(), "Bearer supersecret".to_owned())]),
        credential_names: Vec::new(),
    };
    let resp = ext
        .sign_request(&req, &vars, &["supersecret", "top-secret"])
        .expect("v0.3 sign_request succeeds");
    assert_eq!(
        resp.headers.get("X-Comp-Key").map(String::as_str),
        Some("pub-key-42")
    );
    assert!(
        !resp.headers.contains_key("X-Comp-Url"),
        "redacted URL echo dropped"
    );

    // Exporter on both contracts: the guest echoes its input, so
    // the output proves exactly what crossed to the guest.
    // Only WIT v0.4.0 is supported on this host.
    let api = "0.4.0";
    let bytes = build_component_for_world_v03(exporter_component_wat(), "exporter-extension");
    let manifest = Manifest::from_toml(&format!(
        r#"
id = "dev.nyawit.exporter-mini"
name = "Mini Exporter"
version = "0.2.0"
api-version = "{api}"
kind = "exporter"
description = "Minimal exporter component."
author = "Nyawit Dev"
license = "MIT"
permissions = ["collections.read"]
entry = "exporter.wasm"
"#
    ))
    .expect("valid exporter manifest");
    let exporter = ComponentExporterExtension::from_manifest_and_component(
        manifest,
        &bytes,
        &[Permission::CollectionsRead],
    )
    .expect("loads exporter");
    let collection = r#"{"name":"Demo","auth":{"type":"bearer","token":"supersecret"},"headers":[{"key":"Authorization","value":"Bearer supersecret"},{"key":"Accept","value":"application/json"}],"variables":[{"key":"api_token","value":"env-secret","secret":true},{"key":"base","value":"https://api.example.com"}],"description":"uses supersecret and env-secret here"}"#;
    let out = exporter
        .export_collection(collection, &["supersecret", "env-secret"])
        .expect("export succeeds");
    let out = String::from_utf8(out).expect("echoed JSON");
    assert!(!out.contains("supersecret"), "api {api}: {out}");
    assert!(!out.contains("env-secret"), "api {api}: {out}");
    assert!(out.contains(REDACTED), "api {api}: {out}");
    assert!(out.contains("application/json"), "api {api}: {out}");
    // Not collection JSON at all: refused, never handed raw.
    assert!(
        exporter
            .export_collection("not json supersecret", &["supersecret"])
            .is_err(),
        "api {api}: invalid JSON must fail closed"
    );
}

#[test]
fn legacy_wit_api_versions_are_rejected() {
    for rejected_api in ["0.1.0", "0.2.0", "0.3.0"] {
        let err = Manifest::from_toml(&format!(
            r#"
id = "dev.nyawit.exporter-mini"
name = "Mini Exporter"
version = "0.2.0"
api-version = "{rejected_api}"
kind = "exporter"
description = "Minimal exporter component."
author = "Nyawit Dev"
license = "MIT"
permissions = ["collections.read"]
entry = "exporter.wasm"
"#
        ))
        .expect_err("legacy api-version must be rejected");
        assert!(
            matches!(
                err,
                nyawit_extensions::ExtensionError::UnsupportedApiVersion { .. }
            ),
            "unexpected error for {rejected_api}: {err:?}"
        );
    }
}

#[allow(clippy::too_many_lines)]
fn v04_component_wat() -> &'static str {
    r#"(module
        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))

        (data (i32.const 16) "hello-v04")
        (data (i32.const 32) "main-view")
        (data (i32.const 48) "tab")
        (data (i32.const 64) "theme")
        (data (i32.const 80) "compact")
        (data (i32.const 96) "copied-v04")
        (data (i32.const 112) "text")
        (data (i32.const 128) "V0.4 Live Surface")
        (data (i32.const 160) "event-handled")

        (func (export "cabi_realloc")
            (param $old i32) (param $old_sz i32) (param $align i32) (param $new_sz i32)
            (result i32)
            (local $aligned i32)
            (local $ptr i32)
            (local.set $aligned
                (i32.and
                    (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
                    (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
            (local.set $ptr (local.get $aligned))
            (global.set $bump (i32.add (local.get $aligned) (local.get $new_sz)))
            (local.get $ptr))

        ;; run-action(action, payload, host-context) -> result<list<ui-action>, string>
        ;; Returns 4 validated actions: notify, open-view, set-setting, copy-text.
        (func (export "run-action")
            (param $a_ptr i32) (param $a_len i32)
            (param $p_ptr i32) (param $p_len i32)
            (param $s_ptr i32) (param $s_len i32)
            (param $w_has i32) (param $w_ptr i32) (param $w_len i32)
            (param $r_has i32) (param $r_ptr i32) (param $r_len i32)
            (param $safe i32)
            (result i32)
            (local $list i32)
            (local $ret i32)
            (local.set $list (i32.const 2048))
            ;; [0] notify("hello-v04")
            (i32.store (i32.add (local.get $list) (i32.const 0)) (i32.const 0))
            (i32.store (i32.add (local.get $list) (i32.const 4)) (i32.const 16))
            (i32.store (i32.add (local.get $list) (i32.const 8)) (i32.const 9))
            ;; [1] open-view(("main-view", "tab"))
            (i32.store (i32.add (local.get $list) (i32.const 20)) (i32.const 1))
            (i32.store (i32.add (local.get $list) (i32.const 24)) (i32.const 32))
            (i32.store (i32.add (local.get $list) (i32.const 28)) (i32.const 9))
            (i32.store (i32.add (local.get $list) (i32.const 32)) (i32.const 48))
            (i32.store (i32.add (local.get $list) (i32.const 36)) (i32.const 3))
            ;; [2] set-setting(("theme", "compact"))
            (i32.store (i32.add (local.get $list) (i32.const 40)) (i32.const 4))
            (i32.store (i32.add (local.get $list) (i32.const 44)) (i32.const 64))
            (i32.store (i32.add (local.get $list) (i32.const 48)) (i32.const 5))
            (i32.store (i32.add (local.get $list) (i32.const 52)) (i32.const 80))
            (i32.store (i32.add (local.get $list) (i32.const 56)) (i32.const 7))
            ;; [3] copy-text("copied-v04")
            (i32.store (i32.add (local.get $list) (i32.const 60)) (i32.const 6))
            (i32.store (i32.add (local.get $list) (i32.const 64)) (i32.const 96))
            (i32.store (i32.add (local.get $list) (i32.const 68)) (i32.const 10))
            ;; result::ok(list)
            (local.set $ret (i32.const 2560))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (local.get $list))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (i32.const 4))
            (local.get $ret))

        ;; render-surface(view-id, host-context) -> result<ui-tree, string>
        (func (export "render-surface")
            (param $v_ptr i32) (param $v_len i32)
            (param $s_ptr i32) (param $s_len i32)
            (param $w_has i32) (param $w_ptr i32) (param $w_len i32)
            (param $r_has i32) (param $r_ptr i32) (param $r_len i32)
            (param $safe i32)
            (result i32)
            (local $node i32)
            (local $ret i32)
            (local.set $node (i32.const 2304))
            ;; kind = "text"
            (i32.store (i32.add (local.get $node) (i32.const 0)) (i32.const 112))
            (i32.store (i32.add (local.get $node) (i32.const 4)) (i32.const 4))
            ;; text = some("V0.4 Live Surface")
            (i32.store8 (i32.add (local.get $node) (i32.const 8)) (i32.const 1))
            (i32.store (i32.add (local.get $node) (i32.const 12)) (i32.const 128))
            (i32.store (i32.add (local.get $node) (i32.const 16)) (i32.const 17))
            ;; action-id = none
            (i32.store8 (i32.add (local.get $node) (i32.const 20)) (i32.const 0))
            ;; direction = row (0)
            (i32.store8 (i32.add (local.get $node) (i32.const 32)) (i32.const 0))
            ;; children = []
            (i32.store (i32.add (local.get $node) (i32.const 36)) (i32.const 0))
            (i32.store (i32.add (local.get $node) (i32.const 40)) (i32.const 0))
            ;; result::ok(ui-tree { root: 0, nodes: [node] })
            (local.set $ret (i32.const 2600))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (local.get $node))
            (i32.store (i32.add (local.get $ret) (i32.const 12)) (i32.const 1))
            (local.get $ret))

        ;; handle-ui-event(ui-event, host-context) -> result<list<ui-action>, string>
        (func (export "handle-ui-event")
            (param $ev_v_ptr i32) (param $ev_v_len i32)
            (param $ev_a_ptr i32) (param $ev_a_len i32)
            (param $ev_p_has i32) (param $ev_p_ptr i32) (param $ev_p_len i32)
            (param $s_ptr i32) (param $s_len i32)
            (param $w_has i32) (param $w_ptr i32) (param $w_len i32)
            (param $r_has i32) (param $r_ptr i32) (param $r_len i32)
            (param $safe i32)
            (result i32)
            (local $list i32)
            (local $ret i32)
            (local.set $list (i32.const 2400))
            (i32.store (i32.add (local.get $list) (i32.const 0)) (i32.const 0))
            (i32.store (i32.add (local.get $list) (i32.const 4)) (i32.const 160))
            (i32.store (i32.add (local.get $list) (i32.const 8)) (i32.const 13))
            (local.set $ret (i32.const 2640))
            (i32.store8 (local.get $ret) (i32.const 0))
            (i32.store (i32.add (local.get $ret) (i32.const 4)) (local.get $list))
            (i32.store (i32.add (local.get $ret) (i32.const 8)) (i32.const 1))
            (local.get $ret))
    )"#
}

#[test]
fn v04_extension_world_end_to_end() {
    let bytes = build_component_for_world(v04_component_wat(), "v04-extension");
    let ext =
        nyawit_extensions::V04Extension::from_component_bytes(&bytes).expect("loads v04 component");
    let make_ctx = || {
        let mut ctx =
            nyawit_extensions::V04HostContext::new("dev.nyawit.v04-mini".to_owned(), vec![]);
        ctx.surface_context = nyawit_extensions::V04SurfaceContext {
            surface: "command".to_owned(),
            active_workspace: Some("/ws".to_owned()),
            active_request_id: Some("req-1".to_owned()),
            safe_mode: false,
        };
        ctx
    };

    let actions = ext
        .run_action("demo.run", "{}", make_ctx())
        .expect("run_action succeeds");
    assert_eq!(
        actions,
        vec![
            nyawit_extensions::UiAction::Notify("hello-v04".to_owned()),
            nyawit_extensions::UiAction::OpenView {
                view_id: "main-view".to_owned(),
                location: "tab".to_owned(),
            },
            nyawit_extensions::UiAction::SetSetting {
                key: "theme".to_owned(),
                value: "compact".to_owned(),
            },
            nyawit_extensions::UiAction::CopyText("copied-v04".to_owned()),
        ]
    );

    let tree = ext
        .render_surface("main-view", make_ctx())
        .expect("render_surface succeeds");
    assert_eq!(tree.nodes.len(), 1);
    assert_eq!(tree.nodes[0].kind, "text");
    assert_eq!(tree.nodes[0].text.as_deref(), Some("V0.4 Live Surface"));

    let ev_actions = ext
        .handle_ui_event(
            &UiEvent {
                view_id: "main-view".to_owned(),
                action_id: "apply".to_owned(),
                payload: Some("value".to_owned()),
            },
            make_ctx(),
        )
        .expect("handle_ui_event succeeds");
    assert_eq!(
        ev_actions,
        vec![nyawit_extensions::UiAction::Notify(
            "event-handled".to_owned()
        )]
    );

    // A component exporting only `ui-extension` (not `v04-extension`) must be
    // rejected at load time so callers cleanly fall back to `load_ui_from_dir`.
    let ui_only = build_component_for_world(ui_component_wat(), "ui-extension");
    assert!(
        nyawit_extensions::V04Extension::from_component_bytes(&ui_only).is_err(),
        "ui-extension-only component must fail V04Extension load-time export check"
    );
}

#[test]
fn example_auth_wasm_matches_v04_component_source() {
    let wat_src = include_str!("../examples/extensions/example-auth/example_auth_v04.wat");
    let built = build_component(wat_src);
    let wasm_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples/extensions/example-auth/example_auth.wasm");
    if std::env::var_os("NYAWIT_REGEN_EXAMPLE_AUTH").is_some() {
        std::fs::write(&wasm_path, &built).expect("write example_auth.wasm");
    }
    let disk = std::fs::read(&wasm_path).expect("read example_auth.wasm");
    assert!(
        is_wasm_component(&disk),
        "example_auth.wasm must be a v0.4.0 component"
    );
    assert_eq!(
        disk, built,
        "example_auth.wasm is out of sync with example_auth_v04.wat; rerun with NYAWIT_REGEN_EXAMPLE_AUTH=1"
    );
}
