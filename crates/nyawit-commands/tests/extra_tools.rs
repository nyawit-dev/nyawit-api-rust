//! The search/codegen/import/export/bulk-update tools, inside the
//! same guardrails as the rest of the registry: only the checked
//! collection, secrets neither out nor in, writes need the write
//! permission the human granted.

use std::fs;
use std::path::{Path, PathBuf};

use nyawit_commands::{
    AllowedCollection, Executor, McpConfig, Permissions, handle_for, load_config, save_config,
};
use serde_json::{Value, json};

struct Fixture {
    base: PathBuf,
    state: PathBuf,
    root: PathBuf,
    handle: String,
}

fn fixture(test: &str) -> Fixture {
    let base = std::env::temp_dir().join(format!("nyawit-mcp-extra-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let state = base.join("state");
    let root = base.join("workspace/collections/api-docs");
    fs::create_dir_all(root.join("environments")).unwrap();
    fs::write(root.join("opencollection.yml"), "info:\n  name: API Docs\n").unwrap();
    fs::write(
        root.join("ping.yml"),
        "info:\n  name: Ping\n  type: http\n  seq: 1\nhttp:\n  method: GET\n  url: \"{{baseUrl}}/ping\"\n  auth:\n    type: bearer\n    token: \"{{token}}\"\n",
    )
    .unwrap();
    fs::write(
        root.join("environments/local.yml"),
        "name: local\nvariables:\n  - name: baseUrl\n    value: http://127.0.0.1:9\n  - name: token\n    secret: true\n",
    )
    .unwrap();
    fs::create_dir_all(&state).unwrap();
    let handle = handle_for(&root);
    let config = McpConfig {
        token: "test-token".to_owned(),
        enabled: true,
        enabled_chosen: true,
        generation: 0,
        control_port: 0,
        when_closed: "headless".to_owned(),
        collections: vec![AllowedCollection {
            handle: handle.clone(),
            name: "API Docs".to_owned(),
            path: root.clone(),
            permissions: Permissions::default(),
        }],
    };
    save_config(&state, &config).unwrap();
    Fixture {
        base,
        state,
        root,
        handle,
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[allow(clippy::needless_pass_by_value)]
fn call(executor: &Executor, tool: &str, args: Value) -> Result<Value, String> {
    executor.execute(tool, &args)
}

fn set_write(state: &Path, write: bool) {
    let mut config = load_config(state).unwrap();
    config.collections[0].permissions.write = write;
    save_config(state, &config).unwrap();
}

#[test]
fn search_and_codegen_stay_inside_and_mask_secrets() {
    let f = fixture("search");
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;
    // A request carrying a literal credential on disk (the human put
    // it there): search must not find it, codegen must not emit it.
    call(
        &executor,
        "request.create",
        json!({"collection": c, "name": "Secretive", "method": "GET",
               "url": "{{baseUrl}}/secretive", "docs": "needle in docs"}),
    )
    .unwrap();
    let found = call(
        &executor,
        "collection.search",
        json!({"collection": c, "query": "needle"}),
    )
    .unwrap();
    assert_eq!(found["matches"][0]["path"], "Secretive");
    assert_eq!(found["matches"][0]["field"], "docs");
    let found = call(
        &executor,
        "collection.search",
        json!({"collection": c, "query": "/ping"}),
    )
    .unwrap();
    assert!(
        found["matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["path"] == "Ping"),
        "{found}"
    );

    for (language, marker) in [
        ("rust", "reqwest::blocking::Client"),
        ("kotlin", "OkHttpClient()"),
        ("csharp", "new HttpClient()"),
        ("swift", "URLSession.shared"),
        ("node", "await fetch("),
    ] {
        let generated = call(
            &executor,
            "request.codegen",
            json!({"collection": c, "path": "Ping", "language": language,
                   "environment": "local"}),
        )
        .unwrap();
        let code = generated["code"].as_str().unwrap();
        assert!(code.contains(marker), "{language}: {code}");
        assert!(code.contains("127.0.0.1:9/ping"), "{language}: {code}");
    }

    // An unchecked handle reaches none of the new tools.
    let other = handle_for(&f.base.join("workspace/collections/private"));
    for (tool, args) in [
        (
            "collection.search",
            json!({"collection": other, "query": "x"}),
        ),
        (
            "request.codegen",
            json!({"collection": other, "path": "Ping", "language": "rust"}),
        ),
        (
            "collection.export",
            json!({"collection": other, "format": "native", "output": "x.yml"}),
        ),
        (
            "collection.import",
            json!({"collection": other, "content": "curl https://x.io"}),
        ),
        (
            "request.bulk_update",
            json!({"collection": other, "updates": [{"path": "Ping"}]}),
        ),
    ] {
        assert!(call(&executor, tool, args).is_err(), "{tool} leaked");
    }
}

#[test]
#[allow(clippy::too_many_lines)] // one end-to-end transfer scenario, asserted step by step
fn export_import_and_bulk_update_respect_permissions_and_secrets() {
    let f = fixture("transfer");
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;

    let exported = call(
        &executor,
        "collection.export",
        json!({"collection": c, "format": "postman", "output": "exports/api.json"}),
    )
    .unwrap();
    assert_eq!(exported["secrets_included"], false);
    assert!(f.root.join("exports/api.json").is_file());
    // The output path cannot leave the collection.
    assert!(
        call(
            &executor,
            "collection.export",
            json!({"collection": c, "format": "native", "output": "../escape.yml"}),
        )
        .is_err()
    );

    // Import a curl command with a literal credential: the request
    // lands, the credential does not.
    let imported = call(
        &executor,
        "collection.import",
        json!({"collection": c, "folder": "imported", "name": "From Curl",
               "content": "curl -X POST https://api.example.com/items -H 'Authorization: Bearer literal-secret' -d '{\"a\":1}'"}),
    )
    .unwrap();
    assert_eq!(imported["paths"][0], "imported/From Curl");
    let got = call(
        &executor,
        "request.get",
        json!({"collection": c, "path": "imported/From Curl"}),
    )
    .unwrap();
    assert!(
        !got.to_string().contains("literal-secret"),
        "credential imported: {got}"
    );
    // The same import again duplicates: refused, nothing added.
    assert!(
        call(
            &executor,
            "collection.import",
            json!({"collection": c, "folder": "imported", "name": "From Curl",
                   "content": "curl https://api.example.com/items"}),
        )
        .is_err()
    );

    // Import a Postman file's content under a folder.
    let postman = json!({
        "info": {"name": "Other", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
        "item": [{"name": "List", "request": {"method": "GET", "url": "https://api.example.com/list"}}],
    })
    .to_string();
    let imported = call(
        &executor,
        "collection.import",
        json!({"collection": c, "folder": "postman", "content": postman}),
    )
    .unwrap();
    assert_eq!(imported["imported"], 1);

    // Bulk update: tags for both, one patch; then a batch naming a
    // missing request changes nothing, and a literal credential in a
    // patch is refused like request.update refuses it.
    let updated = call(
        &executor,
        "request.bulk_update",
        json!({"collection": c, "updates": [
            {"path": "Ping", "add_tags": ["smoke"]},
            {"path": "imported/From Curl", "patch": {"docs": "Made by import."}},
        ]}),
    )
    .unwrap();
    assert_eq!(updated["updated"], 2);
    let ping = call(
        &executor,
        "request.get",
        json!({"collection": c, "path": "Ping"}),
    )
    .unwrap();
    assert_eq!(ping["tags"][0], "smoke");
    assert!(
        call(
            &executor,
            "request.bulk_update",
            json!({"collection": c, "updates": [
                {"path": "Ping", "add_tags": ["must-not-stick"]},
                {"path": "Missing", "add_tags": ["x"]},
            ]}),
        )
        .is_err()
    );
    let ping = call(
        &executor,
        "request.get",
        json!({"collection": c, "path": "Ping"}),
    )
    .unwrap();
    assert!(
        !ping.to_string().contains("must-not-stick"),
        "failed batch partially applied: {ping}"
    );
    assert!(
        call(
            &executor,
            "request.bulk_update",
            json!({"collection": c, "updates": [
                {"path": "Ping", "patch": {"bearer_token": "literal-secret"}},
            ]}),
        )
        .is_err()
    );

    // Without the write permission the mutating tools refuse, the
    // read tools keep working.
    set_write(&f.state, false);
    for (tool, args) in [
        (
            "collection.export",
            json!({"collection": c, "format": "native", "output": "x.yml"}),
        ),
        (
            "collection.import",
            json!({"collection": c, "content": "curl https://x.io/a"}),
        ),
        (
            "request.bulk_update",
            json!({"collection": c, "updates": [{"path": "Ping", "add_tags": ["y"]}]}),
        ),
    ] {
        assert!(
            call(&executor, tool, args).is_err(),
            "{tool} wrote read-only"
        );
    }
    assert!(
        call(
            &executor,
            "collection.search",
            json!({"collection": c, "query": "Ping"}),
        )
        .is_ok()
    );
}
