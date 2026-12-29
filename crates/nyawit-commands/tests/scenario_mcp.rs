//! MCP scenario tools: list/run/report only inside a checked
//! collection, send permission required, GET-only honoured, and the
//! 20-virtual-user cap enforced whatever the scenario file says.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use nyawit_commands::{
    AllowedCollection, Executor, McpConfig, Permissions, handle_for, save_config,
};
use serde_json::{Value, json};

/// A tiny register/login API: each register mints a user, login only
/// accepts that user's own password.
fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let users = std::sync::Mutex::new(std::collections::HashMap::new());
        let seq = AtomicUsize::new(0);
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 8192];
            let read = stream.read(&mut buf).unwrap_or(0);
            let text = String::from_utf8_lossy(&buf[..read]).into_owned();
            let body = text.split("\r\n\r\n").nth(1).unwrap_or_default();
            let data: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            let email = data["email"].as_str().unwrap_or_default().to_owned();
            let password = data["password"].as_str().unwrap_or_default().to_owned();
            let (status, payload) = if text.starts_with("POST /auth/register") {
                let id = seq.fetch_add(1, Ordering::SeqCst) + 1;
                users.lock().unwrap().insert(email, (id, password));
                (201, json!({"data": {"id": id}}))
            } else if text.starts_with("POST /auth/login") {
                match users.lock().unwrap().get(&email) {
                    Some((id, stored)) if *stored == password => (
                        200,
                        json!({"data": {"token": format!("tok-{id}"), "user": {"id": id}}}),
                    ),
                    _ => (401, json!({"error": "bad credentials"})),
                }
            } else {
                (404, json!({"error": "not found"}))
            };
            let payload = payload.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
        }
    });
    port
}

struct Fixture {
    base: PathBuf,
    state: PathBuf,
    handle: String,
}

fn fixture(test: &str, permissions: Permissions) -> Fixture {
    let port = serve();
    let base =
        std::env::temp_dir().join(format!("nyawit-scenario-mcp-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let state = base.join("state");
    let root = base.join("workspace/collections/api");
    fs::create_dir_all(root.join("auth")).unwrap();
    fs::create_dir_all(root.join("environments")).unwrap();
    fs::create_dir_all(root.join("scenarios")).unwrap();
    fs::create_dir_all(&state).unwrap();
    fs::write(root.join("opencollection.yml"), "info:\n  name: API\n").unwrap();
    fs::write(
        root.join("auth/folder.yml"),
        "info:\n  name: auth\n  type: folder\n  seq: 1\n",
    )
    .unwrap();
    for (file, name, path) in [
        ("register.yml", "Register", "/auth/register"),
        ("login.yml", "Login", "/auth/login"),
    ] {
        fs::write(
            root.join("auth").join(file),
            format!(
                "info:\n  name: {name}\n  type: http\n  seq: 1\nhttp:\n  method: POST\n  url: \"{{{{baseUrl}}}}{path}\"\n  headers:\n    - name: Content-Type\n      value: application/json\n  body:\n    type: json\n    data: '{{\"email\":\"{{{{email}}}}\",\"password\":\"{{{{password}}}}\"}}'\n"
            ),
        )
        .unwrap();
    }
    fs::write(
        root.join("environments/local.yml"),
        format!("name: local\nvariables:\n  - name: baseUrl\n    value: http://127.0.0.1:{port}\n"),
    )
    .unwrap();
    fs::write(
        root.join("scenarios/register-login.yml"),
        "info:\n  name: Register Login\n  type: nyawit-scenario\n  version: 1\nmode: flow\nsimulation:\n  users: 100\nsteps:\n  - name: Identity\n    set:\n      email: \"mcp-{{run_id}}-{{vu}}@example.test\"\n      password: \"Secret-{{run_id}}-{{vu}}\"\n  - name: Register\n    request: auth/register.yml\n    extract:\n      - { var: user_id, from: \"$.data.id\" }\n  - name: Login\n    request: auth/login.yml\n    assert:\n      - { expression: \"res.body.data.user.id\", operator: eq, value: \"{{user_id}}\" }\n",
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
                name: "API".to_owned(),
                path: root,
                permissions,
            }],
        },
    )
    .unwrap();
    Fixture {
        base,
        state,
        handle,
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn scenario_tools_run_inside_the_checked_collection_with_the_user_cap() {
    let f = fixture(
        "run",
        Permissions {
            send: true,
            ..Permissions::default()
        },
    );
    let executor = Executor::new(f.state.clone()).unwrap();
    let listed = executor
        .execute("scenario.list", &json!({"collection": f.handle}))
        .unwrap();
    assert!(listed.to_string().contains("register-login"), "{listed}");

    // The file asks for 100 users; MCP refuses past its 20-user cap
    // and names the cap, it does not silently clamp.
    let refused = executor.execute(
        "scenario.run",
        &json!({"collection": f.handle, "scenario": "register-login", "environment": "local"}),
    );
    assert!(
        refused.expect_err("100 users over MCP").contains("20"),
        "cap named"
    );
    let ran = executor
        .execute(
            "scenario.run",
            &json!({"collection": f.handle, "scenario": "register-login", "environment": "local", "users": 20}),
        )
        .unwrap();
    assert_eq!(ran["passed"], json!(true), "{ran}");
    assert_eq!(ran["users"], json!(20), "{ran}");
    assert_eq!(ran["errors"], json!(0), "{ran}");
    assert!(!ran.to_string().contains("Secret-"), "secret leaked: {ran}");

    let report = executor
        .execute(
            "scenario.report",
            &json!({
                "collection": f.handle,
                "scenario": "register-login",
                "environment": "local",
                "users": 3,
                "format": "html",
                "return_content": true,
            }),
        )
        .unwrap();
    let content = report["content"].as_str().unwrap_or_default();
    assert!(content.contains("Active users"), "no chart in report");
    assert!(!content.contains("Secret-"), "secret leaked into report");
}

#[test]
fn scenario_run_needs_send_permission_and_respects_get_only() {
    let f = fixture("denied", Permissions::default());
    let executor = Executor::new(f.state.clone()).unwrap();
    let denied = executor.execute(
        "scenario.run",
        &json!({"collection": f.handle, "scenario": "register-login"}),
    );
    assert!(denied.is_err(), "run without send permission: {denied:?}");

    let f = fixture(
        "getonly",
        Permissions {
            send: true,
            send_get_only: true,
            ..Permissions::default()
        },
    );
    let executor = Executor::new(f.state.clone()).unwrap();
    let denied = executor.execute(
        "scenario.run",
        &json!({"collection": f.handle, "scenario": "register-login", "environment": "local"}),
    );
    let why = denied.expect_err("POST steps under GET-only must refuse");
    assert!(why.contains("GET-only"), "{why}");
}
