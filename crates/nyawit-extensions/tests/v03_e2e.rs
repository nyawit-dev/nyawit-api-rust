//! End-to-end WebAssembly Component Model test for `wit/since_v0.3.0/nyawit.wit`.

use std::path::Path;
use std::sync::Arc;

use nyawit_extensions::{
    ExtensionStorage, HttpAllowlist, Permission, V03Extension, V03HostContext,
    is_wasm_component, recent_audit_entries,
};

fn build_v03_component(core_wat: &str) -> Vec<u8> {
    let mut core_wasm = wat::parse_str(core_wat).expect("valid core WAT");
    let mut resolve = wit_parser::Resolve::default();
    let wit_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("wit/since_v0.3.0");
    let (pkg, _) = resolve.push_dir(&wit_dir).expect("parse wit/since_v0.3.0");
    let world = resolve
        .select_world(&[pkg], Some("v03-extension"))
        .expect("select v03-extension world");
    wit_component::embed_component_metadata(
        &mut core_wasm,
        &resolve,
        world,
        wit_component::StringEncoding::UTF8,
        true,
    )
    .expect("embed v03 metadata");
    let component = wit_component::ComponentEncoder::default()
        .module(&core_wasm)
        .expect("load core module")
        .validate(true)
        .encode()
        .expect("encode v03 component");
    assert!(is_wasm_component(&component));
    component
}

#[test]
fn v03_component_uses_isolated_storage_allowlisted_http_and_audited_collections() {
    let wat = r#"(module
        (import "nyawit:extensions/host@0.3.0" "storage-set"
            (func $storage_set (param i32 i32 i32 i32 i32)))
        (import "nyawit:extensions/host@0.3.0" "collection-put-json"
            (func $col_put (param i32 i32 i32 i32 i32)))
        (import "nyawit:extensions/host@0.3.0" "http-request"
            (func $http_req (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)))

        (memory (export "memory") 2)
        (global $bump (mut i32) (i32.const 4096))

        (data (i32.const 16) "last_run")
        (data (i32.const 32) "ok")
        (data (i32.const 48) "col-1")
        (data (i32.const 64) "{\"ok\":true}")
        (data (i32.const 96) "POST")
        (data (i32.const 112) "https://api.example.com/hook")
        (data (i32.const 160) "stored-and-synced")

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

        (func (export "run-action")
            (param $a_ptr i32) (param $a_len i32)
            (param $p_ptr i32) (param $p_len i32)
            (result i32)
            ;; storage-set("last_run", "ok") -> retptr=1024
            (call $storage_set
                (i32.const 16) (i32.const 8)
                (i32.const 32) (i32.const 2)
                (i32.const 1024))
            ;; collection-put-json("col-1", "{\"ok\":true}") -> retptr=1056
            (call $col_put
                (i32.const 48) (i32.const 5)
                (i32.const 64) (i32.const 11)
                (i32.const 1056))
            ;; http-request("POST", "https://api.example.com/hook", [], none) -> retptr=1088
            (call $http_req
                (i32.const 96) (i32.const 4)
                (i32.const 112) (i32.const 28)
                (i32.const 0) (i32.const 0)
                (i32.const 0) (i32.const 0) (i32.const 0)
                (i32.const 1088))
            ;; If http-request failed (discriminant == 1), return error
            (if (i32.load8_u (i32.const 1088))
                (then
                    (i32.store8 (i32.const 2048) (i32.const 1))
                    (i32.store (i32.const 2052) (i32.load (i32.const 1092)))
                    (i32.store (i32.const 2056) (i32.load (i32.const 1096)))
                    (return (i32.const 2048))))
            ;; Otherwise ok("stored-and-synced")
            (i32.store8 (i32.const 2048) (i32.const 0))
            (i32.store (i32.const 2052) (i32.const 160))
            (i32.store (i32.const 2056) (i32.const 17))
            (i32.const 2048))
    )"#;

    let bytes = build_v03_component(wat);
    let ext = V03Extension::from_component_bytes(&bytes).expect("compile v03 component");
    let root = std::env::temp_dir().join(format!("nyawit-v03-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    // 1. Approved host + permissions succeed and record audit + isolated storage.
    let mut ctx = V03HostContext::new(
        "dev.v03.test",
        vec![
            Permission::Network,
            Permission::CollectionsWrite,
        ],
    );
    ctx.storage_root = Some(root.clone());
    ctx.http_allowlist = HttpAllowlist::new(["api.example.com".to_owned()]);
    ctx.allowed_collections = vec!["col-1".to_owned()];
    ctx.http_handler = Some(Arc::new(|method, url, _, _| {
        assert_eq!(method, "POST");
        assert_eq!(url, "https://api.example.com/hook");
        Ok((200, vec![], "accepted".to_owned()))
    }));
    let cols = ctx.collections.clone();
    let out = ext.run_action("sync", "", ctx).expect("run-action ok");
    assert_eq!(out, "stored-and-synced");

    let store = ExtensionStorage::open(&root, "dev.v03.test").expect("open storage");
    assert_eq!(store.get("last_run"), Some("ok"));
    assert_eq!(
        cols.lock().unwrap().get("col-1").map(String::as_str),
        Some("{\"ok\":true}")
    );
    let audits = recent_audit_entries(Some("dev.v03.test"));
    assert!(audits.iter().any(|e| e.action == "storage.set"));
    assert!(audits.iter().any(|e| e.action == "collections.write"));
    assert!(audits.iter().any(|e| e.action == "http.request"));

    // 2. Without allowlisted host, http-request fails closed inside the host!
    let mut blocked = V03HostContext::new(
        "dev.v03.blocked",
        vec![Permission::Network, Permission::CollectionsWrite],
    );
    blocked.storage_root = Some(root.clone());
    blocked.allowed_collections = vec!["col-1".to_owned()];
    let err = ext
        .run_action("sync", "", blocked)
        .expect_err("must block unapproved host");
    assert!(err.to_string().contains("allowlist"));

    let _ = std::fs::remove_dir_all(&root);
}
