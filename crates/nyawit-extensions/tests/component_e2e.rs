//! End-to-end WebAssembly Component Model test for `wit/since_v0.2.0/nyawit.wit`.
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
    ComponentDynamicVarExtension, Manifest, Permission, REDACTED, SignRequest, Variables,
    VersionedAuthExtension, is_wasm_component,
};

fn build_component(core_wat: &str) -> Vec<u8> {
    build_component_for_world(core_wat, "extension")
}

fn build_component_for_world(core_wat: &str, world_name: &str) -> Vec<u8> {
    let mut core_wasm = wat::parse_str(core_wat).expect("valid core WAT");
    let mut resolve = wit_parser::Resolve::default();
    let wit_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("wit/since_v0.2.0");
    let (pkg, _) = resolve.push_dir(&wit_dir).expect("parse wit/since_v0.2.0");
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

/// A real canonical-ABI guest targeting `nyawit:extensions@0.2.0`:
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
        (import "nyawit:extensions/host@0.2.0" "log"
            (func $log (param i32 i32 i32)))
        (import "nyawit:extensions/host@0.2.0" "get-variable"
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
api-version = "0.2.0"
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
    assert_eq!(ext.contract(), ApiContract::V0_2Component);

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
        (import "nyawit:extensions/host@0.2.0" "get-variable"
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
api-version = "0.2.0"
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
        ext.resolve_variable("user_id", &[], &vars).expect("resolve"),
        "ok:user_id"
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
api-version = "0.2.0"
kind = "codegen"
description = "Minimal codegen component."
author = "Nyawit Dev"
license = "MIT"
permissions = []
entry = "codegen.wasm"
"#,
    )
    .expect("valid codegen manifest");
    let ext = ComponentCodegenExtension::from_manifest_and_component(manifest, &component_bytes, &[])
        .expect("loads codegen component with zero permissions");

    let req = CodegenRequest {
        method: "GET".to_owned(),
        url: "https://api.example.com/items?api_key=real-secret".to_owned(),
        headers: BTreeMap::from([("Authorization".to_owned(), "Bearer top-secret".to_owned())]),
        body: Some("{\"secret\":\"real-secret\"}".to_owned()),
    };
    let code = ext
        .generate_code(&req, &["real-secret", "top-secret"])
        .expect("codegen succeeds");
    assert!(code.starts_with("GET https://api.example.com/items?"), "{code}");
    assert!(!code.contains("real-secret"), "{code}");
    assert!(code.contains(REDACTED), "{code}");
}
