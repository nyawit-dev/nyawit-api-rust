//! `nyawit-cli` end to end: the built binary against a local server.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use nyawit_core::domain::collection::{Assertion, Collection, SavedRequest};
use nyawit_core::domain::environment::AppEnvironment;
use nyawit_core::domain::group::ImportedCollection;
use nyawit_core::domain::request::{HttpMethod, KeyValue};
use nyawit_core::store::SessionStore;
use nyawit_formats::import::{ExportOptions, native_export};
use nyawit_store::FileStore;
use nyawit_testkit::TempDir;

/// A local server: `/fail` answers 500 and anything else 200. Each request
/// head is passed on before the reply goes out, so once the CLI has exited,
/// [`heads`] holds everything it sent.
fn serve() -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (sent, heads) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            answer(stream.unwrap(), &sent);
        }
    });
    (base, heads)
}

fn heads(heads: &Receiver<String>) -> Vec<String> {
    heads.try_iter().collect()
}

fn answer(mut stream: TcpStream, heads: &Sender<String>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut raw = Vec::new();
    let mut buf = [0; 4096];
    let head = loop {
        let n = stream.read(&mut buf).unwrap();
        assert!(n > 0, "the client closed before sending a request head");
        raw.extend_from_slice(&buf[..n]);
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break String::from_utf8_lossy(&raw[..end]).into_owned();
        }
    };
    let status = if head.contains("/fail") {
        "500 Internal Server Error"
    } else {
        "200 OK"
    };
    heads.send(head).unwrap();
    let reply = format!("HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
    stream.write_all(reply.as_bytes()).unwrap();
}

fn request(collection: &Collection, name: &str, path: &str, order: i64) -> SavedRequest {
    let mut request = SavedRequest::new_in(collection.id.clone(), name.into());
    request.method = HttpMethod::Get;
    request.url = format!("{{{{base}}}}{path}");
    request.sort_order = order;
    request.headers = vec![KeyValue {
        id: "h".into(),
        key: "X-Token".into(),
        value: "{{token}}".into(),
        enabled: true,
    }];
    request
}

fn collection() -> (Collection, Vec<SavedRequest>) {
    let collection = Collection {
        id: "col-cli".into(),
        name: "Shop".into(),
        created_at: 0,
        source: None,
        variables: std::collections::BTreeMap::new(),
        variable_descriptions: std::collections::BTreeMap::new(),
        docs: String::new(),
        description: String::new(),
        tags: Vec::new(),
        defaults: Default::default(),
    };
    let requests = vec![
        request(&collection, "Healthy", "/ok", 0),
        request(&collection, "Broken", "/fail", 1),
    ];
    (collection, requests)
}

fn collection_file(dir: &TempDir) -> String {
    let (collection, requests) = collection();
    let path = dir.path().join("shop.json");
    let file = ImportedCollection {
        collection,
        requests,
        groups: Vec::new(),
    };
    std::fs::write(&path, native_export(&file, ExportOptions::default())).unwrap();
    path.to_string_lossy().into_owned()
}

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nyawit-cli"))
        .args(args)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_collection_file_runs_in_order_and_a_failure_sets_the_exit_status() {
    let dir = TempDir::new("cli-file");
    let file = collection_file(&dir);
    let (base, server) = serve();

    let output = cli(&[
        "run",
        &file,
        "--var",
        &format!("base={base}"),
        "--var",
        "token=t1",
    ]);

    let heads = heads(&server);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let printed = stdout(&output);
    let lines: Vec<&str> = printed.lines().collect();
    assert!(
        lines[0].starts_with("200 ") && lines[0].ends_with("GET Healthy"),
        "{printed}"
    );
    assert!(
        lines[1].starts_with("500 ") && lines[1].ends_with("GET Broken"),
        "{printed}"
    );
    assert!(printed.ends_with("2 requests, 1 failed\n"), "{printed}");
    assert!(heads[0].starts_with("GET /ok ") && heads[1].starts_with("GET /fail "));
    assert!(
        heads
            .iter()
            .all(|h| h.to_ascii_lowercase().contains("x-token: t1"))
    );
}

#[test]
fn json_output_reports_every_request() {
    let dir = TempDir::new("cli-json");
    let file = collection_file(&dir);
    let (base, server) = serve();

    let output = cli(&["run", &file, "--json", "--var", &format!("base={base}")]);

    heads(&server);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        (report["total"].as_u64(), report["failed"].as_u64()),
        (Some(2), Some(1))
    );
    let requests = report["requests"].as_array().unwrap();
    assert_eq!(requests[0]["status"], 200);
    assert_eq!(requests[0]["url"], format!("{base}/ok"));
    assert_eq!(requests[0]["size"], 2);
    assert_eq!(requests[1]["passed"], false);
}

#[test]
fn html_and_junit_reports_are_written() {
    let dir = TempDir::new("cli-reports");
    let file = collection_file(&dir);
    let (base, server) = serve();
    let html = dir.path().join("report.html");
    let junit = dir.path().join("report.xml");
    let html_arg = html.to_string_lossy().into_owned();
    let junit_arg = junit.to_string_lossy().into_owned();

    let output = cli(&[
        "run",
        &file,
        "--var",
        &format!("base={base}"),
        "--html",
        &html_arg,
        "--junit",
        &junit_arg,
    ]);

    heads(&server);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));

    let html_text = std::fs::read_to_string(&html).unwrap();
    assert!(html_text.contains("<table"), "{html_text}");
    assert!(
        html_text.contains("Healthy") && html_text.contains("Broken"),
        "{html_text}"
    );

    let xml = std::fs::read_to_string(&junit).unwrap();
    assert!(
        xml.contains("<testsuites") && xml.contains("<testsuite"),
        "{xml}"
    );
    assert!(
        xml.contains("<testcase") && xml.contains("<failure"),
        "{xml}"
    );
    assert!(
        xml.contains("tests=\"2\"") && xml.contains("failures=\"1\""),
        "{xml}"
    );
}

#[test]
fn one_request_can_be_picked_by_name() {
    let dir = TempDir::new("cli-pick");
    let file = collection_file(&dir);
    let (base, server) = serve();

    let output = cli(&[
        "run",
        &file,
        "--request",
        "Healthy",
        "--var",
        &format!("base={base}"),
    ]);

    assert_eq!(heads(&server).len(), 1);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).ends_with("1 request, 0 failed\n"));
}

fn saved_workspace(data_dir: &Path, base: &str) {
    // The app's saved data is a Bruno workspace folder: workspace.yml,
    // the collection under collections/, the environment as a file.
    let (collection, requests) = collection();
    let env = AppEnvironment {
        id: "env-staging".into(),
        name: "Staging".into(),
        variables: [
            ("base".to_owned(), base.to_owned()),
            ("token".to_owned(), "from-env".to_owned()),
        ]
        .into(),
        is_active: false,
        var_meta: Default::default(),
        extends: None,
    };
    nyawit_store::bruno_workspace::create(data_dir, "Default").unwrap();
    let root = data_dir.join("collections/shop");
    nyawit_store::collection_folder::create(&root, &collection.name).unwrap();
    nyawit_store::collection_folder::write(
        &root,
        &collection,
        &[],
        &requests,
        None,
        ExportOptions {
            include_secrets: true,
        },
    )
    .unwrap();
    let mut manifest = nyawit_store::bruno_workspace::read_manifest(data_dir).unwrap();
    manifest
        .collections
        .push(nyawit_store::WorkspaceCollectionRef {
            name: collection.name.clone(),
            path: root,
            remote: None,
        });
    nyawit_store::bruno_workspace::write_manifest(data_dir, &manifest).unwrap();
    nyawit_store::bruno_workspace::write_global_environments(data_dir, &[env]).unwrap();
    // A credential-named variable is written secret without its value,
    // as Bruno does; the fixture stands for a file the user filled in.
    std::fs::write(
        data_dir.join("environments/staging.yml"),
        format!(
            "name: Staging\nvariables:\n  - name: base\n    value: {base}\n  - name: token\n    value: from-env\n"
        ),
    )
    .unwrap();
}

#[test]
fn a_saved_collection_runs_with_a_saved_environment() {
    let dir = TempDir::new("cli-store");
    let (base, server) = serve();
    saved_workspace(dir.path(), &base);
    let data_dir = dir.path().to_string_lossy().into_owned();

    let output = cli(&[
        "run",
        "Shop",
        "--data-dir",
        &data_dir,
        "--env",
        "Staging",
        "--request",
        "Healthy",
    ]);

    let heads = heads(&server);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        heads[0].to_ascii_lowercase().contains("x-token: from-env"),
        "{heads:?}"
    );
}

#[test]
fn nothing_to_run_is_a_usage_error() {
    let dir = TempDir::new("cli-errors");
    let data_dir = dir.path().to_string_lossy().into_owned();

    let output = cli(&["run", "Shop", "--data-dir", &data_dir]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("no saved Nyawit API data in"),
        "{}",
        stderr(&output)
    );
    assert!(
        !dir.path().join("nyawit.db").exists(),
        "no database is created"
    );

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let output = Command::new(env!("CARGO_BIN_EXE_nyawit-cli"))
            .args(["run".as_ref(), std::ffi::OsStr::from_bytes(b"caf\xe9.json")])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(
            stderr(&output).contains("argument 'caf\u{fffd}.json' is not valid UTF-8"),
            "{}",
            stderr(&output)
        );
    }

    let output = cli(&["fly"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("unknown command 'fly'"));
    assert!(stderr(&output).contains("Usage: nyawit-cli run"));

    let file = collection_file(&dir);
    let output = cli(&["run", &file, "--request", "Nope"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("no request is called 'Nope'"));
}

#[test]
fn a_postman_collection_s_variables_are_used_under_the_given_ones() {
    let dir = TempDir::new("cli-postman-vars");
    let file = dir.path().join("postman.json");
    let (base, server) = serve();
    let collection = serde_json::json!({
        "info": {
            "name": "PM",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": [{
            "name": "Ping",
            "request": {
                "method": "GET",
                "url": "{{base}}/ok",
                "header": [{ "key": "X-Token", "value": "{{token}}" }]
            }
        }],
        "variable": [
            { "key": "base", "value": base },
            { "key": "token", "value": "from-collection" }
        ]
    });
    std::fs::write(&file, collection.to_string()).unwrap();
    let file = file.to_string_lossy().into_owned();

    let output = cli(&["run", &file]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let output = cli(&["run", &file, "--var", "token=typed"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));

    let heads: Vec<String> = heads(&server)
        .iter()
        .map(|h| h.to_ascii_lowercase())
        .collect();
    assert!(heads[0].contains("x-token: from-collection"), "{heads:?}");
    assert!(heads[1].contains("x-token: typed"), "{heads:?}");
}

#[test]
fn a_postman_collection_runs_too() {
    let dir = TempDir::new("cli-postman");
    let file = dir.path().join("postman.json");
    std::fs::write(
        &file,
        r#"{
            "info": {
                "name": "PM",
                "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
            },
            "item": [{ "name": "Ping", "request": { "method": "GET", "url": "{{base}}/ok" } }]
        }"#,
    )
    .unwrap();
    let (base, server) = serve();

    let output = cli(&[
        "run",
        &file.to_string_lossy(),
        "--var",
        &format!("base={base}"),
    ]);

    assert!(heads(&server)[0].starts_with("GET /ok "));
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("GET Ping"));
}

/// A file with `Login`, whose test script stores a token, then `Profile`,
/// which sends it, and whose own test fails.
fn scripted_file(dir: &TempDir) -> String {
    let (collection, _) = collection();
    let mut login = request(&collection, "Login", "/login", 0);
    login.headers.clear();
    login.test_script =
        "set_env(\"token\", \"from-login\")\ntest(\"logged in\", response.status == 200)".into();
    let mut profile = request(&collection, "Profile", "/profile", 1);
    profile.test_script = "test(\"is created\", response.status == 201)".into();
    let path = dir.path().join("scripted.json");
    let file = ImportedCollection {
        collection,
        requests: vec![login, profile],
        groups: Vec::new(),
    };
    std::fs::write(&path, native_export(&file, ExportOptions::default())).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn a_script_sets_a_variable_the_next_request_sends_and_a_failed_test_fails_the_run() {
    let dir = TempDir::new("cli-scripts");
    let file = scripted_file(&dir);
    let (base, server) = serve();

    let output = cli(&["run", &file, "--var", &format!("base={base}")]);

    let heads = heads(&server);
    assert!(
        heads[1]
            .to_ascii_lowercase()
            .contains("x-token: from-login"),
        "{heads:?}"
    );
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let printed = stdout(&output);
    assert!(printed.contains("failed: is created"), "{printed}");
    assert!(!printed.contains("failed: logged in"), "{printed}");
    assert!(printed.ends_with("2 requests, 1 failed\n"), "{printed}");
}

#[test]
fn the_report_shows_the_url_as_sent_with_its_credentials_masked() {
    let dir = TempDir::new("cli-report-url");
    let (collection, _) = collection();
    let mut keyed = request(&collection, "Keyed", "/ok", 0);
    let param = |key: &str, value: &str| KeyValue {
        id: key.into(),
        key: key.into(),
        value: value.into(),
        enabled: true,
    };
    keyed.params = vec![param("api_key", "{{key}}"), param("step", "{{step}}")];
    keyed.test_script = "set_env(\"step\", \"after\")".into();
    let path = dir.path().join("keyed.json");
    let file = ImportedCollection {
        collection,
        requests: vec![keyed],
        groups: Vec::new(),
    };
    std::fs::write(&path, native_export(&file, ExportOptions::default())).unwrap();
    let (base, server) = serve();

    let output = cli(&[
        "run",
        &path.to_string_lossy(),
        "--json",
        "--var",
        &format!("base={base}"),
        "--var",
        "key=s3cret",
        "--var",
        "step=before",
    ]);

    let heads = heads(&server);
    assert!(
        heads[0].starts_with("GET /ok?api_key=s3cret&step=before "),
        "{heads:?}"
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["requests"][0]["url"],
        format!("{base}/ok?api_key=***&step=before")
    );
}

#[test]
fn json_output_lists_each_test() {
    let dir = TempDir::new("cli-scripts-json");
    let file = scripted_file(&dir);
    let (base, server) = serve();

    let output = cli(&["run", &file, "--json", "--var", &format!("base={base}")]);

    heads(&server);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["requests"][1]["tests"],
        serde_json::json!([{ "name": "is created", "passed": false }])
    );
    assert_eq!(report["requests"][0]["passed"], true);
}

#[test]
fn no_scripts_runs_none() {
    let dir = TempDir::new("cli-no-scripts");
    let file = scripted_file(&dir);
    let (base, server) = serve();

    let output = cli(&[
        "run",
        &file,
        "--no-scripts",
        "--var",
        &format!("base={base}"),
        "--var",
        "token=typed",
    ]);

    let heads = heads(&server);
    assert!(
        heads[1].to_ascii_lowercase().contains("x-token: typed"),
        "{heads:?}"
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn a_saved_collection_runs_the_app_s_global_scripts() {
    let dir = TempDir::new("cli-global");
    let (base, server) = serve();
    saved_workspace(dir.path(), &base);
    let state_root = nyawit_store::bruno_workspace::state_dir_for(dir.path(), dir.path());
    let mut store = FileStore::open_with_state(dir.path(), &state_root).unwrap();
    store
        .save_session(&serde_json::json!({ "global_test_script": "test(\"global\", true)" }))
        .unwrap();
    drop(store);
    let data_dir = dir.path().to_string_lossy().into_owned();

    let output = cli(&[
        "run",
        "Shop",
        "--data-dir",
        &data_dir,
        "--request",
        "Healthy",
        "--json",
    ]);

    heads(&server);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report["requests"][0]["tests"],
        serde_json::json!([{ "name": "global", "passed": true }])
    );
}

#[test]
fn a_bruno_workspace_folder_runs_its_collections_with_folder_env_and_dotenv() {
    let dir = TempDir::new("cli-workspace");
    let (base, server) = serve();
    let ws = dir.path().join("ws");
    let auth = ws.join("collections/auth");
    std::fs::create_dir_all(auth.join("environments")).unwrap();
    std::fs::write(
        ws.join("workspace.yml"),
        "opencollection: 1.0.0\ninfo:\n  name: \"ws\"\n  type: workspace\n\ncollections:\n  - name: \"auth\"\n    path: \"collections/auth\"\n",
    )
    .unwrap();
    std::fs::write(
        auth.join("opencollection.yml"),
        "opencollection: 1.0.0\ninfo:\n  name: \"auth\"\n  type: collection\n",
    )
    .unwrap();
    std::fs::write(
        auth.join("ping.yml"),
        "info:\n  name: ping\n  type: http\n  seq: 1\nhttp:\n  method: GET\n  url: \"{{base_url}}/ok\"\n  headers:\n    - name: X-Token\n      value: \"{{token}}\"\n    - name: X-Proc\n      value: \"{{process.env.PROCESS_TOKEN}}\"\n",
    )
    .unwrap();
    std::fs::write(
        auth.join("environments/dev.yml"),
        format!("name: dev\nvariables:\n  - name: base_url\n    value: {base}\n  - name: token\n    value: folder-tok\n"),
    )
    .unwrap();
    std::fs::write(ws.join(".env"), "PROCESS_TOKEN=proc-tok\n").unwrap();

    let output = cli(&["run", &ws.to_string_lossy(), "--env", "dev"]);
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let heads = heads(&server);
    assert_eq!(heads.len(), 1, "{heads:?}");
    assert!(heads[0].starts_with("GET /ok "), "{}", heads[0]);
    assert!(
        heads[0].to_lowercase().contains("x-token: folder-tok"),
        "{}",
        heads[0]
    );
    assert!(
        heads[0].to_lowercase().contains("x-proc: proc-tok"),
        "{}",
        heads[0]
    );
}

/// Two requests that read the iteration's row both ways: `{{name}}` in the
/// URL and `bru.getVar` in the test script, plus a declarative assertion.
fn data_collection_file(dir: &TempDir) -> String {
    let (collection, _) = collection();
    let mut echo = request(&collection, "Echo", "/echo/{{name}}/{{n}}", 0);
    echo.test_script = "test('row vars', () => { \
        expect(bru.getVar('name')).to.be.a('string'); \
        expect(bru.getVar('name').length).to.be.above(0); });"
        .into();
    echo.assertions = vec![Assertion {
        expression: "res.status".into(),
        operator: "eq".into(),
        value: "200".into(),
        enabled: true,
    }];
    let mut second = request(&collection, "Second", "/second/{{name}}", 1);
    second.test_script = "test('second ok', () => expect(res.getStatus()).to.equal(200));".into();
    let path = dir.path().join("data-shop.json");
    let file = ImportedCollection {
        collection,
        requests: vec![echo, second],
        groups: Vec::new(),
    };
    std::fs::write(&path, native_export(&file, ExportOptions::default())).unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn csv_data_runs_every_request_once_per_row_and_reports_each_iteration() {
    let dir = TempDir::new("cli-csv");
    let file = data_collection_file(&dir);
    let (base, server) = serve();
    let csv = dir.path().join("data.csv");
    std::fs::write(&csv, "name,n\nalice,1\nfail,2\ncarol,3\n").unwrap();
    let junit = dir.path().join("report.xml");
    let html = dir.path().join("report.html");
    let json = dir.path().join("report.json");

    let output = cli(&[
        "run",
        &file,
        "--var",
        &format!("base={base}"),
        "--csv-file-path",
        &csv.to_string_lossy(),
        "--reporter-junit",
        &junit.to_string_lossy(),
        "--reporter-html",
        &html.to_string_lossy(),
        "--reporter-json",
        &json.to_string_lossy(),
    ]);

    let sent = heads(&server);
    assert_eq!(sent.len(), 6, "{sent:?}");
    assert!(sent[0].starts_with("GET /echo/alice/1 "), "{}", sent[0]);
    assert!(sent[1].starts_with("GET /second/alice "), "{}", sent[1]);
    assert!(sent[2].starts_with("GET /echo/fail/2 "), "{}", sent[2]);
    assert!(sent[5].starts_with("GET /second/carol "), "{}", sent[5]);
    // The middle row's requests answer 500: a failure, not a usage error.
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let printed = stdout(&output);
    assert!(printed.contains("Iteration: 2"), "{printed}");
    assert!(
        printed.ends_with("6 requests in 3 iterations, 2 failed\n"),
        "{printed}"
    );

    // JUnit: a suite per request per iteration, a case per test/assertion.
    // 3 iterations x (2 + 1) checks = 9; the failing row fails its assertion
    // and Second's test (Echo's row-vars test still passes).
    let xml = std::fs::read_to_string(&junit).unwrap();
    assert!(
        xml.contains("<testsuites tests=\"9\" failures=\"2\""),
        "{xml}"
    );
    assert_eq!(xml.matches("<testsuite ").count(), 6, "{xml}");
    assert!(xml.contains("name=\"Echo (iteration 2)\""), "{xml}");
    assert!(
        xml.contains("<testcase name=\"res.status eq 200\""),
        "{xml}"
    );
    assert!(xml.contains("<failure "), "{xml}");

    let html_text = std::fs::read_to_string(&html).unwrap();
    for needle in [
        "Iteration 1",
        "Iteration 3",
        "/echo/alice/1",
        "/second/fail",
        "assertion: res.status eq 200",
        "6 requests in 3 iterations, 2 failed",
    ] {
        assert!(html_text.contains(needle), "{needle} missing:\n{html_text}");
    }

    let report: serde_json::Value = serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
    let iterations = report.as_array().unwrap();
    assert_eq!(iterations.len(), 3);
    assert_eq!(iterations[1]["iterationIndex"], 1);
    assert_eq!(iterations[1]["summary"]["totalRequests"], 2);
    assert_eq!(iterations[1]["summary"]["failedRequests"], 2);
    assert_eq!(iterations[0]["summary"]["passedTests"], 2);
    assert_eq!(iterations[0]["results"][0]["status"], "pass");
    assert_eq!(iterations[1]["results"][0]["status"], "fail");
}

#[test]
fn json_data_keeps_types_for_get_var_and_output_format_writes_junit() {
    let dir = TempDir::new("cli-json-data");
    let file = data_collection_file(&dir);
    let (base, server) = serve();
    let data = dir.path().join("data.json");
    std::fs::write(&data, r#"[{"name":"dave","n":10},{"name":"erin","n":20}]"#).unwrap();
    let junit = dir.path().join("out.xml");

    let output = cli(&[
        "run",
        &file,
        "--env-var",
        &format!("base={base}"),
        "--json-file-path",
        &data.to_string_lossy(),
        "-o",
        &junit.to_string_lossy(),
        "-f",
        "junit",
    ]);

    let sent = heads(&server);
    assert_eq!(sent.len(), 4, "{sent:?}");
    assert!(sent[0].starts_with("GET /echo/dave/10 "), "{}", sent[0]);
    assert!(sent[2].starts_with("GET /echo/erin/20 "), "{}", sent[2]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let xml = std::fs::read_to_string(&junit).unwrap();
    assert!(
        xml.contains("<testsuites tests=\"6\" failures=\"0\""),
        "{xml}"
    );
}

#[test]
fn bail_stops_the_run_and_a_bad_data_file_runs_nothing() {
    let dir = TempDir::new("cli-bail");
    let file = data_collection_file(&dir);
    let (base, server) = serve();
    let csv = dir.path().join("data.csv");
    std::fs::write(&csv, "name,n\nfail,1\nalice,2\n").unwrap();

    let output = cli(&[
        "run",
        &file,
        "--var",
        &format!("base={base}"),
        "--csv-file-path",
        &csv.to_string_lossy(),
        "--bail",
    ]);
    assert_eq!(heads(&server).len(), 1);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stdout(&output).contains("Bailed"), "{}", stdout(&output));

    let missing = dir.path().join("nope.csv");
    let output = cli(&[
        "run",
        &file,
        "--var",
        &format!("base={base}"),
        "--csv-file-path",
        &missing.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("cannot read the data file"),
        "{}",
        stderr(&output)
    );

    let empty = dir.path().join("empty.json");
    std::fs::write(&empty, "[]").unwrap();
    let output = cli(&[
        "run",
        &file,
        "--var",
        &format!("base={base}"),
        "--json-file-path",
        &empty.to_string_lossy(),
    ]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("no iterations"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn iteration_count_repeats_the_collection() {
    let dir = TempDir::new("cli-iterations");
    let file = collection_file(&dir);
    let (base, server) = serve();

    let output = cli(&[
        "run",
        &file,
        "--var",
        &format!("base={base}"),
        "--request",
        "Healthy",
        "--iteration-count",
        "3",
        "--json",
    ]);

    assert_eq!(heads(&server).len(), 3);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["iterations"], 3);
    assert_eq!(report["total"], 3);
    assert_eq!(report["requests"][2]["iteration"], 2);
}

#[test]
#[allow(clippy::too_many_lines)]
fn git_actions_work_on_a_collection_folder() {
    let dir = TempDir::new("cli-git");
    let repo = dir.path().join("api");
    let repo_arg = repo.to_string_lossy().into_owned();

    // Status before init is a usage error naming the way out.
    std::fs::create_dir_all(&repo).unwrap();
    let output = cli(&["git", "status", &repo_arg]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("is not a git repository"),
        "{}",
        stderr(&output)
    );

    let output = cli(&["git", "init", &repo_arg]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("Initialized git repository"));

    std::fs::write(repo.join("ping.yml"), "name: ping\n").unwrap();
    let output = cli(&["git", "status", &repo_arg]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let printed = stdout(&output);
    assert!(printed.contains("Branch:"), "{printed}");
    assert!(
        printed.contains("ping.yml") && printed.contains("unstaged"),
        "{printed}"
    );

    let output = cli(&["git", "status", &repo_arg, "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["changes"][0]["path"], "ping.yml");
    assert_eq!(report["changes"][0]["unstaged"], true);
    assert_eq!(report["changes"][0]["staged"], false);

    // Committing with nothing staged says so instead of committing air.
    let output = cli(&["git", "commit", &repo_arg, "-m", "add ping"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("nothing is staged"),
        "{}",
        stderr(&output)
    );

    let output = cli(&["git", "stage", &repo_arg, "ping.yml"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));

    // Without a git identity the commit refuses and says how to set one.
    // An empty HOME (and no system config) keeps the machine's own
    // identity out of the test.
    let home = TempDir::new("cli-git-home");
    let output = Command::new(env!("CARGO_BIN_EXE_nyawit-cli"))
        .args(["git", "commit", &repo_arg, "-m", "add ping"])
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("no git identity"),
        "{}",
        stderr(&output)
    );

    // The folder's own identity, as `git config` would write it.
    let config = repo.join(".git/config");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("[user]\n\tname = Nyawit Test\n\temail = test@example.invalid\n");
    std::fs::write(&config, text).unwrap();

    let output = cli(&["git", "commit", &repo_arg, "-m", "add ping"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("Committed"), "{}", stdout(&output));
    assert!(stdout(&output).contains("add ping"), "{}", stdout(&output));

    let output = cli(&["git", "status", &repo_arg]);
    assert!(
        stdout(&output).contains("No changes."),
        "{}",
        stdout(&output)
    );

    let output = cli(&["git", "log", &repo_arg, "-n", "5"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let printed = stdout(&output);
    assert!(
        printed.contains("Nyawit Test") && printed.contains("add ping"),
        "{printed}"
    );
    let output = cli(&["git", "log", &repo_arg, "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report[0]["author"], "Nyawit Test");
    assert_eq!(report[0]["message"].as_str().unwrap().trim(), "add ping");

    // Branch, switch, diff and discard round out the local actions.
    let output = cli(&["git", "branch", &repo_arg, "feature"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let output = cli(&["git", "branch", &repo_arg]);
    let printed = stdout(&output);
    assert!(
        printed.contains("* ") && printed.contains("feature"),
        "{printed}"
    );
    let output = cli(&["git", "switch", &repo_arg, "feature"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));

    std::fs::write(repo.join("ping.yml"), "name: ping\nurl: /ping\n").unwrap();
    let output = cli(&["git", "diff", &repo_arg, "--", "ping.yml"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("+url: /ping"),
        "{}",
        stdout(&output)
    );

    // Discard without --yes changes nothing.
    let output = cli(&["git", "discard", &repo_arg, "ping.yml"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        std::fs::read_to_string(repo.join("ping.yml"))
            .unwrap()
            .contains("url")
    );
    let output = cli(&["git", "discard", &repo_arg, "ping.yml", "--yes"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        std::fs::read_to_string(repo.join("ping.yml"))
            .unwrap()
            .replace("\r\n", "\n"),
        "name: ping\n"
    );
}

#[test]
fn ad_hoc_request_sends_without_a_collection() {
    let (base, server) = serve();
    let output = cli(&[
        "request",
        "POST",
        &format!("{base}/ok"),
        "-H",
        "Accept: application/json",
        "--query",
        "verbose=true",
        "-d",
        "{\"name\":\"ada\"}",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], 200);
    assert_eq!(report["body"], "ok");
    let seen = heads(&server);
    assert!(seen[0].starts_with("POST /ok?verbose=true"), "{}", seen[0]);

    // A curl command sends as-is; --fail turns a 500 into exit 1.
    let output = cli(&[
        "request",
        "--curl",
        &format!("curl -X GET {base}/fail"),
        "--fail",
    ]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stdout(&output).contains("HTTP 500"), "{}", stdout(&output));
    heads(&server);
}

#[test]
fn export_codegen_validate_and_import_round_trip() {
    let dir = TempDir::new("cli-tools");
    let file = collection_file(&dir);

    let output = cli(&["export", &file, "--format", "postman"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("Shop"), "{}", stdout(&output));
    assert!(stdout(&output).contains("Healthy"), "{}", stdout(&output));

    for (lang, marker) in [
        ("rust", "reqwest::blocking::Client"),
        ("kotlin", "OkHttpClient()"),
        ("csharp", "new HttpClient()"),
        ("swift", "URLSession.shared"),
        ("node", "await fetch("),
    ] {
        let output = cli(&[
            "codegen",
            &file,
            "--request",
            "Healthy",
            "--lang",
            lang,
            "--var",
            "base=https://api.example.com",
        ]);
        assert_eq!(output.status.code(), Some(0), "{lang}: {}", stderr(&output));
        assert!(
            stdout(&output).contains(marker),
            "{lang}: {}",
            stdout(&output)
        );
        assert!(
            stdout(&output).contains("https://api.example.com/ok"),
            "{lang}: {}",
            stdout(&output)
        );
    }

    // base/token are unresolved here: warnings, not errors, until
    // --strict makes them fail.
    let output = cli(&["validate", &file, "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["errors"], 0);
    assert!(report["warnings"].as_u64().unwrap() >= 1, "{report}");
    let output = cli(&["validate", &file, "--strict"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));

    // Import writes an OpenCollection folder that validates back;
    // writing into it again needs --force.
    let target = dir.path().join("imported");
    let target_arg = target.to_string_lossy().into_owned();
    let output = cli(&["import", &file, "--to", &target_arg]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(target.join("opencollection.yml").is_file());
    let output = cli(&[
        "validate",
        &target_arg,
        "--var",
        "base=https://x.io",
        "--var",
        "token=t",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let output = cli(&["import", &file, "--to", &target_arg]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    let output = cli(&["import", &file, "--to", &target_arg, "--force"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn parallel_runner_reports_in_collection_order() {
    let (base, server) = serve();
    let dir = TempDir::new("cli-parallel");
    let file = collection_file(&dir);
    let output = cli(&[
        "run",
        &file,
        "--parallel",
        "2",
        "--var",
        &format!("base={base}"),
        "--var",
        "token=t",
    ]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(heads(&server).len(), 2);
    let printed = stdout(&output);
    let healthy = printed.find("Healthy").expect("Healthy reported");
    let broken = printed.find("Broken").expect("Broken reported");
    assert!(healthy < broken, "report order changed: {printed}");
}

#[test]
fn postman_scripts_steer_the_run_and_a_contract_checks_it() {
    let dir = TempDir::new("cli-flow-contract");
    let (base, server) = serve();
    let item = |name: &str, path: &str, event: serde_json::Value| {
        serde_json::json!({
            "name": name,
            "request": { "method": "GET", "url": format!("{{{{base}}}}{path}") },
            "event": event
        })
    };
    let collection = serde_json::json!({
        "info": {
            "name": "PM flow",
            "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
        },
        "item": [
            item("First", "/first", serde_json::json!([{
                "listen": "test",
                "script": { "exec": [
                    "pm.test('ok', function () { pm.response.to.have.status(200); });",
                    "pm.execution.setNextRequest('Third');"
                ] }
            }])),
            item("Second", "/second", serde_json::json!([])),
            item("Third", "/third", serde_json::json!([{
                "listen": "prerequest",
                "script": { "exec": [
                    "pm.execution.skipRequest();",
                    "pm.execution.setNextRequest(null);"
                ] }
            }])),
            item("Fourth", "/fourth", serde_json::json!([]))
        ],
        "variable": [{ "key": "base", "value": base }]
    });
    let file = dir.path().join("postman.json");
    std::fs::write(&file, collection.to_string()).unwrap();
    // The server answers "ok" as plain text; the contract demands a
    // JSON object, so First breaks it and the run fails on that alone.
    let contract = dir.path().join("openapi.yaml");
    std::fs::write(
        &contract,
        "openapi: 3.0.0\ninfo: {title: Flow, version: '1'}\npaths:\n  /first:\n    get:\n      responses:\n        '200':\n          description: ok\n          content:\n            application/json:\n              schema: {type: object, required: [id]}\n",
    )
    .unwrap();

    let output = cli(&[
        "run",
        &file.to_string_lossy(),
        "--contract",
        &contract.to_string_lossy(),
    ]);

    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let printed = stdout(&output);
    assert!(printed.contains("GET First"), "{printed}");
    assert!(printed.contains("contract:"), "{printed}");
    assert!(printed.contains("SKIP"), "{printed}");
    assert!(printed.contains("GET Third"), "{printed}");
    assert!(!printed.contains("Second"), "{printed}");
    assert!(!printed.contains("Fourth"), "{printed}");
    let heads = heads(&server);
    assert_eq!(heads.len(), 1, "{heads:?}");
    assert!(heads[0].starts_with("GET /first "), "{heads:?}");
}
