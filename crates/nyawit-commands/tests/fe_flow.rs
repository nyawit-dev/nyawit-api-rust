//! The frontend workflow end to end: an agent orients from the
//! prompts/resources, reads the schema and OpenAPI back, generates
//! a typed TypeScript client, probes a local backend without
//! saving anything, and lands many endpoints in one transaction.
//! Plus the guardrails that make that safe: argument validation,
//! GET-only, pinned origins.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};

use nyawit_commands::{
    AllowedCollection, Executor, McpConfig, Permissions, frontend_preset, handle_for,
    handle_message, save_config,
};
use serde_json::{Value, json};

struct Fixture {
    base: PathBuf,
    state: PathBuf,
    root: PathBuf,
    handle: String,
}

fn fixture(test: &str, permissions: Permissions) -> Fixture {
    let base = std::env::temp_dir().join(format!("nyawit-fe-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let state = base.join("state");
    let root = base.join("workspace/collections/shop");
    fs::create_dir_all(root.join("environments")).unwrap();
    fs::create_dir_all(&state).unwrap();
    fs::write(root.join("opencollection.yml"), "info:\n  name: Shop\n").unwrap();
    fs::write(
        root.join("list-users.yml"),
        "info:\n  name: List Users\n  type: http\n  seq: 1\n\
         http:\n  method: GET\n  url: \"{{baseUrl}}/users\"\n\
         examples:\n  - name: ok\n    response:\n      status: 200\n      body:\n        type: json\n        data: '[{\"id\": 1, \"email\": \"a@example.com\"}]'\n",
    )
    .unwrap();
    fs::write(
        root.join("environments/local.yml"),
        "name: local\nvariables:\n  - name: baseUrl\n    value: http://127.0.0.1:9\n",
    )
    .unwrap();
    let handle = handle_for(&root);
    save_config(
        &state,
        &McpConfig {
            token: "test-token".to_owned(),
            enabled: true,
            enabled_chosen: true,
            generation: 0,
            control_port: 0,
            when_closed: "headless".to_owned(),
            collections: vec![AllowedCollection {
                handle: handle.clone(),
                name: "Shop".to_owned(),
                path: root.clone(),
                permissions,
            }],
        },
    )
    .unwrap();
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

fn call(executor: &Executor, tool: &str, args: Value) -> Result<Value, String> {
    executor.execute(tool, &args)
}

/// A one-shot HTTP server answering `body` as JSON.
fn serve_once(body: &'static str) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = String::new();
        let mut buffer = [0u8; 4096];
        loop {
            let read = stream.read(&mut buffer).unwrap_or(0);
            if read == 0 {
                break;
            }
            request.push_str(&String::from_utf8_lossy(&buffer[..read]));
            if request.contains("\r\n\r\n") {
                break;
            }
        }
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
        request
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn agent_orients_reads_schema_and_generates_a_client() {
    let f = fixture("orient", frontend_preset());
    let executor = Executor::new(f.state.clone()).unwrap();

    // Prompts and resources are part of the protocol surface.
    let prompts = handle_message(
        Some(&executor),
        &json!({"jsonrpc": "2.0", "id": 1, "method": "prompts/list"}),
        None,
        None,
    )
    .unwrap();
    assert!(
        prompts
            .to_string()
            .contains("build-frontend-from-collection"),
        "{prompts}"
    );
    let resources = handle_message(
        Some(&executor),
        &json!({"jsonrpc": "2.0", "id": 2, "method": "resources/list"}),
        None,
        None,
    )
    .unwrap();
    assert!(resources.to_string().contains("client.ts"), "{resources}");

    let schema = call(
        &executor,
        "collection.schema",
        json!({"collection": f.handle}),
    )
    .unwrap();
    let endpoints = schema["endpoints"].as_array().unwrap();
    assert_eq!(endpoints.len(), 1);
    assert_eq!(endpoints[0]["typed"], true);
    let response_schema = &endpoints[0]["responses"][0]["schema"];
    assert_eq!(response_schema["type"], "array");
    assert_eq!(
        response_schema["items"]["properties"]["email"]["type"],
        "string"
    );

    let client = call(
        &executor,
        "collection.codegen_typescript",
        json!({"collection": f.handle}),
    )
    .unwrap();
    let code = client["code"].as_str().unwrap();
    assert!(
        code.contains("export type ListUsersResponse"),
        "{code}"
    );
    assert!(code.contains("export function listUsers"), "{code}");
    assert!(code.contains("email: string"), "{code}");

    // Export is readable back, with responses and no file written.
    let exported = call(
        &executor,
        "collection.export",
        json!({"collection": f.handle, "format": "openapi", "return_content": true}),
    )
    .unwrap();
    let document: Value = serde_json::from_str(exported["content"].as_str().unwrap()).unwrap();
    let operation = &document["paths"]["/users"]["get"];
    assert_eq!(
        operation["responses"]["200"]["content"]["application/json"]["schema"]["type"],
        "array"
    );
    assert!(exported.get("written").is_none(), "{exported}");
}

#[test]
fn probe_explores_without_saving_and_body_modes_shape() {
    let f = fixture("probe", frontend_preset());
    let executor = Executor::new(f.state.clone()).unwrap();
    let (origin, server) = serve_once(r#"[{"id": 2, "email": "b@example.com"}]"#);
    let before: Vec<_> = fs::read_dir(&f.root).unwrap().collect();

    let probed = call(
        &executor,
        "request.probe",
        json!({
            "collection": f.handle,
            "method": "GET",
            "url": format!("{origin}/users"),
            "body_mode": "schema",
        }),
    )
    .unwrap();
    assert_eq!(probed["status"], 200);
    assert_eq!(probed["body_schema"]["type"], "array");
    assert_eq!(probed["body"], "", "schema mode hides the body: {probed}");
    let request = server.join().unwrap();
    assert!(request.starts_with("GET /users"), "{request}");
    let after: Vec<_> = fs::read_dir(&f.root).unwrap().collect();
    assert_eq!(before.len(), after.len(), "probe saved something");
}

#[test]
fn bulk_apply_is_atomic_and_validated() {
    let f = fixture("bulk", frontend_preset());
    let executor = Executor::new(f.state.clone()).unwrap();
    let applied = call(
        &executor,
        "collection.bulk_apply",
        json!({
            "collection": f.handle,
            "operations": [
                {"op": "create_folder", "name": "orders"},
                {"op": "create_request", "folder": "orders",
                 "request": {"name": "List Orders", "method": "GET", "url": "{{baseUrl}}/orders"}},
                {"op": "create_example", "path": "orders/List Orders",
                 "example": {"name": "ok", "status": 200, "body": "[{\"id\": 1, \"total\": 9.5}]"}},
                {"op": "set_variable", "name": "pageSize", "value": "20"},
            ],
        }),
    )
    .unwrap();
    assert_eq!(applied["applied"], 4);
    let tree = call(
        &executor,
        "collection.tree",
        json!({"collection": f.handle}),
    )
    .unwrap();
    assert!(tree.to_string().contains("List Orders"), "{tree}");

    // One bad operation: nothing changes.
    let failed = call(
        &executor,
        "collection.bulk_apply",
        json!({
            "collection": f.handle,
            "operations": [
                {"op": "create_request", "folder": "orders",
                 "request": {"name": "Ghost", "method": "GET", "url": "{{baseUrl}}/ghost"}},
                {"op": "create_request", "folder": "orders",
                 "request": {"name": "Bad", "method": "GET", "url": "{{baseUrl}}/bad",
                             "auth_type": "bearer", "bearer_token": "literal-secret"}},
            ],
        }),
    );
    assert!(failed.is_err(), "{failed:?}");
    let tree = call(
        &executor,
        "collection.tree",
        json!({"collection": f.handle}),
    )
    .unwrap();
    assert!(
        !tree.to_string().contains("Ghost"),
        "partial apply leaked: {tree}"
    );
}

#[test]
fn typo_arguments_and_strict_send_permissions_are_refused() {
    let mut permissions = frontend_preset();
    permissions.send_get_only = true;
    permissions.send_localhost_any_port = false;
    permissions.allowed_hosts = vec!["http://127.0.0.1:3000".to_owned()];
    let f = fixture("strict", permissions);
    let executor = Executor::new(f.state.clone()).unwrap();

    let typo = call(
        &executor,
        "collection.schema",
        json!({"collection": f.handle, "foldr": "orders"}),
    );
    let error = typo.unwrap_err();
    assert!(error.contains("foldr"), "{error}");

    // GET-only refuses a POST probe before anything is sent.
    let post = call(
        &executor,
        "request.probe",
        json!({
            "collection": f.handle,
            "method": "POST",
            "url": "http://127.0.0.1:3000/users",
        }),
    );
    assert!(post.unwrap_err().contains("GET-only"));

    // Localhost pinned: another port is not the allowed origin.
    let wrong_port = call(
        &executor,
        "request.probe",
        json!({
            "collection": f.handle,
            "method": "GET",
            "url": "http://127.0.0.1:4000/users",
        }),
    );
    assert!(wrong_port.is_err());
}

#[test]
fn defaults_round_trip_and_validate_reports_untyped() {
    let f = fixture("defaults", frontend_preset());
    let executor = Executor::new(f.state.clone()).unwrap();
    call(
        &executor,
        "defaults.set",
        json!({
            "collection": f.handle,
            "headers": [{"key": "X-App", "value": "shop"}],
            "auth": {"auth_type": "bearer", "bearer_token": "{{token}}"},
        }),
    )
    .unwrap();
    let got = call(&executor, "defaults.get", json!({"collection": f.handle})).unwrap();
    assert_eq!(got["headers"][0]["key"], "X-App");
    assert_eq!(got["auth_type"], "bearer");

    let literal = call(
        &executor,
        "defaults.set",
        json!({"collection": f.handle, "auth": {"auth_type": "bearer", "bearer_token": "sekrit"}}),
    );
    assert!(
        literal.is_err(),
        "literal credential in defaults: {literal:?}"
    );

    let validated = call(
        &executor,
        "collection.validate",
        json!({"collection": f.handle}),
    )
    .unwrap();
    assert_eq!(validated["valid"], true, "{validated}");
    assert!(validated["issues"].is_array(), "{validated}");
    let _ = Path::new(&f.root);
}
