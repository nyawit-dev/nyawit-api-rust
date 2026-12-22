//! The open window's own MCP server: streamable HTTP and the
//! control channel on one loopback port, same bounds as headless.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use nyawit_commands::{
    Activity, AllowedCollection, McpConfig, Permissions, UiRequest, handle_for, load_connection,
    save_config, start_gui_server_on,
};
use serde_json::{Value, json};

struct Fixture {
    base: PathBuf,
    state: PathBuf,
    handle: String,
    port: u16,
    activity: Arc<Mutex<Vec<Activity>>>,
}

fn make_collection(root: &Path, name: &str) {
    fs::create_dir_all(root.join("environments")).unwrap();
    fs::write(
        root.join("opencollection.yml"),
        format!("info:\n  name: {name}\n"),
    )
    .unwrap();
    fs::write(
        root.join("environments/local.yml"),
        "name: local\nvariables:\n  - name: token\n    secret: true\n",
    )
    .unwrap();
}

fn fixture(test: &str) -> Fixture {
    let base = std::env::temp_dir().join(format!("nyawit-mcp-gui-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let state = base.join("state");
    let allowed = base.join("workspace/collections/api-docs");
    let private = base.join("workspace/collections/private");
    make_collection(&allowed, "API Docs");
    make_collection(&private, "Private");
    fs::create_dir_all(&state).unwrap();
    let handle = handle_for(&allowed);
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
                name: "API Docs".to_owned(),
                path: allowed,
                permissions: Permissions {
                    ui: true,
                    ..Permissions::default()
                },
            }],
        },
    )
    .unwrap();
    let activity = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&activity);
    let server = start_gui_server_on(
        state.clone(),
        0,
        Arc::new(|request: UiRequest| {
            Ok(json!({
                "window_open": true,
                "method": request.method,
                "collection": request.collection,
                "png_base64": if request.method == "ui.screenshot" { "iVBORw0KGgo=" } else { "" },
            }))
        }),
        Arc::new(move |entry| seen.lock().unwrap().push(entry)),
    )
    .unwrap();
    Fixture {
        base,
        state,
        handle,
        port: server.port,
        activity,
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn http(
    port: u16,
    token: Option<&str>,
    session: Option<&str>,
    body: &Value,
) -> (u16, String, Value) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let auth = token.map_or_else(String::new, |token| {
        format!("Authorization: Bearer {token}\r\n")
    });
    let session_header = session.map_or_else(String::new, |session| {
        format!("Mcp-Session-Id: {session}\r\n")
    });
    let body = body.to_string();
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}{session_header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let session = head
        .lines()
        .find_map(|line| line.strip_prefix("Mcp-Session-Id: "))
        .unwrap_or_default()
        .to_owned();
    let value = serde_json::from_str(body).unwrap_or(Value::Null);
    (status, session, value)
}

#[test]
fn http_mcp_serves_only_checked_collections_and_ui_tools() {
    let f = fixture("http");
    // No token, no door.
    let (status, _, _) = http(
        f.port,
        None,
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    );
    assert_eq!(status, 401);
    // Initialize opens a session and reports the agent.
    let (status, session, reply) = http(
        f.port,
        Some("test-token"),
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18",
                           "clientInfo": {"name": "test-agent"}}}),
    );
    assert_eq!(status, 200);
    assert!(!session.is_empty());
    assert_eq!(reply["result"]["serverInfo"]["name"], "nyawit-api");
    // Tools include the live-window ones.
    let (status, _, reply) = http(
        f.port,
        Some("test-token"),
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    assert_eq!(status, 200);
    let names: Vec<&str> = reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(names.contains(&"ui.inspect") && names.contains(&"ui.screenshot"));
    assert_eq!(names.len(), 39);
    // Only the checked collection exists.
    let (_, _, reply) = http(
        f.port,
        Some("test-token"),
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "collection.list_allowed", "arguments": {}}}),
    );
    let text = reply.to_string();
    assert!(text.contains(&f.handle));
    assert!(!text.contains("Private"), "unchecked leaked: {text}");
    // A mutating call runs and the GUI is told, so it can reload.
    let (_, _, reply) = http(
        f.port,
        Some("test-token"),
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "folder.create",
                           "arguments": {"collection": f.handle, "parent": "", "name": "auth"}}}),
    );
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert!(f.base.join("workspace/collections/api-docs/auth").exists());
    // UI screenshot rides as image content.
    let (_, _, reply) = http(
        f.port,
        Some("test-token"),
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": {"name": "ui.screenshot", "arguments": {"collection": f.handle}}}),
    );
    assert_eq!(reply["result"]["content"][0]["type"], "image");
    let activity = f.activity.lock().unwrap();
    assert!(
        activity
            .iter()
            .any(|a| a.tool == "initialize" && a.agent.as_deref() == Some("test-agent"))
    );
    assert!(
        activity
            .iter()
            .any(|a| a.tool == "folder.create" && a.ok && a.mutating)
    );
    // Discovery file published for the stdio bridge.
    let connection = load_connection(&f.state).unwrap();
    assert_eq!(connection.port, f.port);
    assert_eq!(
        connection.mcp_url,
        format!("http://127.0.0.1:{}/mcp", f.port)
    );
}

#[test]
fn disconnect_kills_the_session_and_control_channel_authenticates_first() {
    let f = fixture("control");
    let (_, session, _) = http(
        f.port,
        Some("test-token"),
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
    );
    // Human disconnects: generation bumps, collections unchecked.
    let mut config = nyawit_commands::load_config(&f.state).unwrap();
    config.generation += 1;
    config.collections.clear();
    save_config(&f.state, &config).unwrap();
    let (status, _, _) = http(
        f.port,
        Some("test-token"),
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    assert_eq!(status, 404, "session must die on disconnect");

    // Control channel: nothing before auth, then engine + ui.
    let stream = TcpStream::connect(("127.0.0.1", f.port)).unwrap();
    let mut reader = BufReader::new(stream);
    let send = |reader: &mut BufReader<TcpStream>, value: &Value| -> Value {
        writeln!(reader.get_mut(), "{value}").unwrap();
        reader.get_mut().flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let reply = send(
        &mut reader,
        &json!({"id": 1, "method": "engine.execute",
                "params": {"tool": "collection.list_allowed", "args": {}}}),
    );
    assert!(
        reply["error"]
            .as_str()
            .unwrap()
            .contains("authenticate first")
    );
    let reply = send(
        &mut reader,
        &json!({"id": 2, "method": "auth", "params": {"token": "wrong"}}),
    );
    assert!(reply["error"].as_str().unwrap().contains("unauthorized"));
    let reply = send(
        &mut reader,
        &json!({"id": 3, "method": "auth", "params": {"token": "test-token"}}),
    );
    assert_eq!(reply["result"]["ok"], true);
    // After disconnect the checked list is empty on this door too.
    let reply = send(
        &mut reader,
        &json!({"id": 4, "method": "engine.execute",
                "params": {"tool": "collection.list_allowed", "args": {}}}),
    );
    assert!(
        reply["result"]["collections"]
            .as_array()
            .is_some_and(Vec::is_empty),
        "{reply}"
    );
}

#[test]
fn server_refuses_to_listen_while_off_and_stop_closes_the_port() {
    // Off by default: no config, the server must not start.
    let base = std::env::temp_dir().join(format!("nyawit-mcp-gui-off-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let state = base.join("state");
    fs::create_dir_all(&state).unwrap();
    let ui: nyawit_commands::UiHandler = Arc::new(|_| Ok(json!({})));
    let activity: nyawit_commands::ActivityHandler = Arc::new(|_| {});
    let refused = start_gui_server_on(state.clone(), 0, ui.clone(), activity.clone());
    assert!(refused.is_err(), "server must not listen while MCP is off");
    assert!(
        load_connection(&state).is_none(),
        "nothing published while off"
    );

    // Switched on by the human: it listens; stop() closes the
    // port and withdraws the published connection.
    save_config(
        &state,
        &McpConfig {
            token: "test-token".to_owned(),
            enabled: true,
            enabled_chosen: true,
            generation: 0,
            control_port: 0,
            when_closed: "headless".to_owned(),
            collections: Vec::new(),
        },
    )
    .unwrap();
    let server = start_gui_server_on(state.clone(), 0, ui, activity).unwrap();
    assert!(TcpStream::connect(("127.0.0.1", server.port)).is_ok());
    assert!(load_connection(&state).is_some());
    server.stop();
    // The accept loop wakes and exits; the port then refuses.
    let mut refused = false;
    for _ in 0..50 {
        if TcpStream::connect(("127.0.0.1", server.port)).is_err() {
            refused = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(refused, "port must close after stop()");
    assert!(load_connection(&state).is_none(), "connection withdrawn");
    let _ = fs::remove_dir_all(&base);
}

fn raw(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    raw
}

#[test]
fn unauthenticated_delete_cannot_kill_a_session() {
    let f = fixture("delete-auth");
    let (_, session, _) = http(
        f.port,
        Some("test-token"),
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
    );
    assert!(!session.is_empty());
    // No token and wrong token: refused, session untouched.
    for auth in ["", "Authorization: Bearer wrong\r\n"] {
        let reply = raw(
            f.port,
            &format!(
                "DELETE /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{auth}Mcp-Session-Id: {session}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                f.port
            ),
        );
        assert!(reply.contains("401"), "{reply}");
    }
    let (status, _, _) = http(
        f.port,
        Some("test-token"),
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    assert_eq!(status, 200, "session must survive unauthenticated DELETE");
    // The real token deletes it.
    let reply = raw(
        f.port,
        &format!(
            "DELETE /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer test-token\r\nMcp-Session-Id: {session}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            f.port
        ),
    );
    assert!(reply.contains("204"), "{reply}");
    let (status, _, _) = http(
        f.port,
        Some("test-token"),
        Some(&session),
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    );
    assert_eq!(status, 404, "authenticated DELETE ends the session");
}

#[test]
fn chunked_overflow_and_oversize_are_refused() {
    let f = fixture("chunked");
    for size in ["ffffffffffffffff", "1000001", "zz"] {
        let reply = raw(
            f.port,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer test-token\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{size}\r\n",
                f.port
            ),
        );
        assert!(
            !reply.contains("200"),
            "chunk size {size} must be refused: {reply}"
        );
    }
    // A well-formed chunked body still works.
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let reply = raw(
        f.port,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer test-token\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
            f.port,
            body.len()
        ),
    );
    assert!(reply.contains("200"), "{reply}");
}
