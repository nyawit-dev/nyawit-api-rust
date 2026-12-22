//! Boundary tests: the agent sees only checked collections, cannot
//! leave the folder, never receives secrets, and loses access the
//! moment the human unchecks or disconnects.

use std::fs;
use std::path::{Path, PathBuf};

use nyawit_commands::{
    AllowedCollection, Executor, McpConfig, Permissions, handle_for, load_config, save_config,
};
use serde_json::{Value, json};

struct Fixture {
    base: PathBuf,
    state: PathBuf,
    allowed_root: PathBuf,
    secret_root: PathBuf,
    handle: String,
}

fn make_collection(root: &Path, name: &str) {
    fs::create_dir_all(root.join("environments")).unwrap();
    fs::write(
        root.join("opencollection.yml"),
        format!("info:\n  name: {name}\n"),
    )
    .unwrap();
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
}

fn fixture(test: &str) -> Fixture {
    let base = std::env::temp_dir().join(format!("nyawit-mcp-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let state = base.join("state");
    let allowed_root = base.join("workspace/collections/api-docs");
    let secret_root = base.join("workspace/collections/private");
    make_collection(&allowed_root, "API Docs");
    make_collection(&secret_root, "Private");
    fs::create_dir_all(&state).unwrap();
    let handle = handle_for(&allowed_root);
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
            path: allowed_root.clone(),
            permissions: Permissions::default(),
        }],
    };
    save_config(&state, &config).unwrap();
    Fixture {
        base,
        state,
        allowed_root,
        secret_root,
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

#[test]
fn only_checked_collections_are_visible() {
    let f = fixture("visible");
    let executor = Executor::new(f.state.clone()).unwrap();
    let listed = call(&executor, "collection.list_allowed", json!({})).unwrap();
    let text = listed.to_string();
    assert!(text.contains(&f.handle));
    assert!(
        !text.contains("Private"),
        "unchecked collection leaked: {text}"
    );
    assert!(
        !text.contains(&f.secret_root.to_string_lossy().to_string()),
        "disk path leaked: {text}"
    );
    // Naming the unchecked collection by its would-be handle fails.
    let other = handle_for(&f.secret_root);
    let denied = call(&executor, "collection.tree", json!({"collection": other}));
    assert!(denied.is_err());
}

#[test]
fn agent_builds_docs_inside_the_collection() {
    let f = fixture("build");
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;
    call(
        &executor,
        "folder.create",
        json!({"collection": c, "parent": "", "name": "auth", "docs": "# Auth"}),
    )
    .unwrap();
    let created = call(
        &executor,
        "request.create",
        json!({
            "collection": c, "folder": "auth", "name": "Login",
            "method": "POST", "url": "{{baseUrl}}/auth/login",
            "body_type": "json", "body": "{\"email\": \"a@b.c\"}",
            "docs": "Logs in.",
            "assertions": [{"expression": "res.status", "operator": "eq", "value": "200"}],
        }),
    )
    .unwrap();
    assert_eq!(created["path"], "auth/Login");
    call(
        &executor,
        "example.create",
        json!({
            "collection": c, "path": "auth/Login", "name": "Success",
            "status": 200, "body_type": "json", "body": "{\"token\": \"...\"}",
        }),
    )
    .unwrap();
    call(
        &executor,
        "environment.set_variable",
        json!({"collection": c, "environment": "local", "name": "region", "value": "id"}),
    )
    .unwrap();
    // Files landed inside the collection and re-read cleanly.
    let tree = call(&executor, "collection.tree", json!({"collection": c})).unwrap();
    assert!(tree.to_string().contains("auth/Login"));
    assert!(f.allowed_root.join("auth").is_dir());
    let yaml = fs::read_to_string(f.allowed_root.join("auth/login.yml"))
        .or_else(|_| {
            // Slug may differ; find the file that mentions Login.
            for entry in fs::read_dir(f.allowed_root.join("auth")).unwrap().flatten() {
                let text = fs::read_to_string(entry.path()).unwrap_or_default();
                if text.contains("Login") {
                    return Ok::<String, std::io::Error>(text);
                }
            }
            Err(std::io::Error::new(std::io::ErrorKind::NotFound, "login"))
        })
        .unwrap();
    assert!(yaml.contains("examples"), "example not in YAML: {yaml}");
}

#[test]
fn paths_cannot_leave_the_collection() {
    let f = fixture("paths");
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;
    for evil in [
        "../private/Ping",
        "..\\private",
        "/etc/passwd",
        "auth/../../private",
    ] {
        let result = call(
            &executor,
            "request.get",
            json!({"collection": c, "path": evil}),
        );
        assert!(result.is_err(), "path {evil} was not refused");
    }
    let docs = call(
        &executor,
        "docs.generate",
        json!({"collection": c, "output": "../escape.html"}),
    );
    assert!(docs.is_err());
    assert!(!f.base.join("workspace/collections/escape.html").exists());
}

#[test]
fn secrets_never_leave_and_literals_are_refused() {
    let f = fixture("secrets");
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;
    let env = call(
        &executor,
        "environment.get",
        json!({"collection": c, "name": "local"}),
    )
    .unwrap();
    let token_var = env["variables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "token")
        .unwrap()
        .clone();
    assert_eq!(token_var["secret"], true);
    assert!(token_var.get("value").is_none(), "secret value leaked");
    // Literal credential write refused; {{variable}} accepted.
    let literal = call(
        &executor,
        "request.create",
        json!({
            "collection": c, "folder": "", "name": "Bad", "method": "GET",
            "url": "{{baseUrl}}/x", "auth_type": "bearer", "bearer_token": "sk-live-123",
        }),
    );
    assert!(literal.is_err());
    let variable = call(
        &executor,
        "request.create",
        json!({
            "collection": c, "folder": "", "name": "Good", "method": "GET",
            "url": "{{baseUrl}}/x", "auth_type": "bearer", "bearer_token": "{{token}}",
        }),
    );
    assert!(variable.is_ok(), "{variable:?}");
    // Setting a secret-marked variable refused.
    let set_secret = call(
        &executor,
        "environment.set_variable",
        json!({"collection": c, "environment": "local", "name": "token", "value": "abc"}),
    );
    assert!(set_secret.is_err());
}

#[test]
fn unchecking_and_disconnect_cut_access_mid_session() {
    let f = fixture("revoke");
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = f.handle.clone();
    assert!(call(&executor, "collection.tree", json!({"collection": c})).is_ok());
    // Human unchecks: next call refused, list empty.
    let mut config = load_config(&f.state).unwrap();
    config.collections.clear();
    save_config(&f.state, &config).unwrap();
    assert!(call(&executor, "collection.tree", json!({"collection": c})).is_err());
    let listed = call(&executor, "collection.list_allowed", json!({})).unwrap();
    assert_eq!(listed["collections"].as_array().unwrap().len(), 0);
    // Human re-checks, then disconnects: generation bump kills session.
    config.collections.push(AllowedCollection {
        handle: c.clone(),
        name: "API Docs".to_owned(),
        path: f.allowed_root.clone(),
        permissions: Permissions::default(),
    });
    save_config(&f.state, &config).unwrap();
    assert!(call(&executor, "collection.tree", json!({"collection": c})).is_ok());
    config.generation += 1;
    save_config(&f.state, &config).unwrap();
    assert!(call(&executor, "collection.tree", json!({"collection": c})).is_err());
}

#[test]
fn permissions_are_per_collection() {
    let f = fixture("perms");
    // Read-only: writes and deletes refused, reads fine.
    let mut config = load_config(&f.state).unwrap();
    config.collections[0].permissions.read_only = true;
    save_config(&f.state, &config).unwrap();
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;
    assert!(call(&executor, "collection.tree", json!({"collection": c})).is_ok());
    assert!(
        call(
            &executor,
            "folder.create",
            json!({"collection": c, "name": "nope"}),
        )
        .is_err()
    );
    // Delete needs its own permission even when write is on.
    config.collections[0].permissions.read_only = false;
    save_config(&f.state, &config).unwrap();
    assert!(
        call(
            &executor,
            "item.delete",
            json!({"collection": c, "path": "Ping"}),
        )
        .is_err()
    );
    config.collections[0].permissions.delete = true;
    save_config(&f.state, &config).unwrap();
    assert!(
        call(
            &executor,
            "item.delete",
            json!({"collection": c, "path": "Ping"}),
        )
        .is_ok()
    );
}

#[test]
fn forbidden_tools_do_not_exist() {
    let f = fixture("forbidden");
    let executor = Executor::new(f.state.clone()).unwrap();
    for tool in [
        "workspace.create",
        "collection.create",
        "collection.delete",
        "git.commit",
        "git.push",
        "shell.run",
        "mcp.allow_collection",
    ] {
        assert!(
            call(&executor, tool, json!({"collection": f.handle})).is_err(),
            "{tool} must not exist"
        );
    }
}

#[test]
fn audit_log_records_calls_masked() {
    let f = fixture("audit");
    let executor = Executor::new(f.state.clone()).unwrap();
    let _ = call(
        &executor,
        "request.create",
        json!({
            "collection": f.handle, "folder": "", "name": "Bad", "method": "GET",
            "url": "{{baseUrl}}/x", "auth_type": "bearer", "bearer_token": "sk-live-123",
        }),
    );
    let log = fs::read_to_string(f.state.join("mcp-audit.jsonl")).unwrap();
    assert!(log.contains("request.create"));
    assert!(!log.contains("sk-live-123"), "secret in audit log");
}

#[test]
fn mcp_is_off_by_default_and_legacy_configs_load_off() {
    // Fresh install: no config file at all.
    let base = std::env::temp_dir().join(format!("nyawit-mcp-default-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let config = load_config(&base).unwrap();
    assert!(!config.enabled, "master switch must default off");
    assert!(config.collections.is_empty(), "nothing checked by default");
    assert!(config.token.is_empty(), "no token issued by default");
    assert!(!nyawit_commands::token_valid(&config, Some("anything")));
    assert!(!nyawit_commands::server_may_run(&base));

    // A config written before the default became off: enabled was
    // the old default, never the human's choice, so it loads off
    // while the checked collections and token are kept.
    fs::write(
        base.join("mcp.json"),
        r#"{"token":"kept","enabled":true,"collections":[],"generation":0}"#,
    )
    .unwrap();
    let config = load_config(&base).unwrap();
    assert!(!config.enabled, "legacy config must load off");
    assert_eq!(config.token, "kept");
    assert!(!nyawit_commands::token_valid(&config, Some("kept")));
    assert!(!nyawit_commands::server_may_run(&base));

    // Only the human flipping the switch (enabled_chosen) turns
    // it on, and that choice sticks.
    fs::write(
        base.join("mcp.json"),
        r#"{"token":"kept","enabled":true,"enabled_chosen":true,"collections":[],"generation":0}"#,
    )
    .unwrap();
    let config = load_config(&base).unwrap();
    assert!(config.enabled);
    assert!(nyawit_commands::token_valid(&config, Some("kept")));
    assert!(nyawit_commands::server_may_run(&base));
    let _ = fs::remove_dir_all(&base);
}
