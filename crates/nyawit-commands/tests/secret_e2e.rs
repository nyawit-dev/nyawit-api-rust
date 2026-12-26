//! End-to-end secret handling: one collection carrying a distinct
//! literal secret in every place a secret can hide — environment,
//! auth fields, header, cookie, query param, URL userinfo, body,
//! form field, example — swept across every surface that could
//! leak it: MCP tools, every export format, generated docs, the
//! Git diff an agent sees, the audit log, and the local secret
//! store. No surface may contain any of the values; `{{variable}}`
//! references and ordinary values must survive.

// Fixture builders assign literal secrets field by field, and the
// on-disk fixture is one long setup by construction.
#![allow(clippy::assigning_clones)]
#![allow(clippy::too_many_lines)]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use nyawit_commands::{
    AllowedCollection, Executor, McpConfig, Permissions, handle_for, save_config,
};
use nyawit_core::domain::collection::{
    Collection, ExampleRequest, ExampleResponse, RequestExample, SavedRequest,
};
use nyawit_core::domain::environment::{AppEnvironment, EnvVarMeta};
use nyawit_core::domain::group::ImportedCollection;
use nyawit_core::domain::request::{
    BodyType, FormField, FormFieldType, HttpMethod, KeyValue, RawBodyType,
};
use nyawit_formats::import::ExportOptions;
use serde_json::{Value, json};

/// Every literal secret planted in the fixture, one per hiding
/// place, so a leak names its surface by which value escaped.
const SECRETS: &[&str] = &[
    "env-secret-value",      // environment, marked secret
    "env-apikey-value",      // environment, credential-named
    "collection-var-secret", // collection variable
    "bearer-field-secret",
    "basic-pass-secret",
    "api-key-field-secret",
    "jwt-secret-value",
    "oauth-client-secret",
    "oauth-access-secret",
    "oauth-refresh-secret",
    "header-token-secret",   // Authorization header row
    "header-apikey-secret",  // X-Api-Key header row
    "cookie-header-secret",  // Cookie header row
    "cookie-row-secret",     // cookie row
    "cookie-string-secret",  // cookie auth string
    "query-param-secret",    // params table
    "url-query-secret",      // query string typed into the URL
    "url-password-secret",   // user:password@ in the URL
    "body-password-secret",  // JSON body
    "form-password-secret",  // form field
    "example-cookie-secret", // example response Set-Cookie
    "example-body-secret",   // example response body
];

fn row(key: &str, value: &str) -> KeyValue {
    KeyValue {
        id: key.to_owned(),
        key: key.to_owned(),
        value: value.to_owned(),
        enabled: true,
    }
}

fn secret_request(collection_id: &str) -> SavedRequest {
    let mut request = SavedRequest::new_in(collection_id.to_owned(), "Login".to_owned());
    request.method = HttpMethod::Post;
    request.url =
        "https://admin:url-password-secret@api.example.com/login?api_key=url-query-secret&page=2"
            .to_owned();
    request.headers = vec![
        row("Authorization", "Bearer header-token-secret"),
        row("X-Api-Key", "header-apikey-secret"),
        row("Cookie", "sid=cookie-header-secret; theme=dark"),
        row("Content-Type", "application/json"),
    ];
    request.params = vec![row("api_key", "query-param-secret"), row("page", "2")];
    request.cookies = vec![row("session", "cookie-row-secret")];
    request.cookie_string = "sid=cookie-string-secret".to_owned();
    request.bearer_token = "bearer-field-secret".to_owned();
    request.basic_user = "admin".to_owned();
    request.basic_pass = "basic-pass-secret".to_owned();
    request.api_key_name = "X-Api-Key".to_owned();
    request.api_key_value = "api-key-field-secret".to_owned();
    request.jwt_secret = "jwt-secret-value".to_owned();
    request.oauth_client_secret = "oauth-client-secret".to_owned();
    request.oauth_access_token = "oauth-access-secret".to_owned();
    request.oauth_refresh_token = "oauth-refresh-secret".to_owned();
    request.body_type = BodyType::Raw(RawBodyType::Json);
    request.body = "{\"email\": \"a@b.c\", \"password\": \"body-password-secret\"}".to_owned();
    request.form_data_fields = vec![FormField {
        id: "password".to_owned(),
        key: "password".to_owned(),
        value: "form-password-secret".to_owned(),
        field_type: FormFieldType::Text,
        enabled: true,
        file_name: None,
        file_data: None,
        mime_type: None,
        file_path: None,
        file_size: None,
    }];
    request.examples = vec![RequestExample {
        name: "Success".to_owned(),
        description: String::new(),
        request: ExampleRequest {
            method: HttpMethod::Post,
            url: "https://api.example.com/login?api_key=url-query-secret".to_owned(),
            headers: vec![row("Authorization", "Bearer header-token-secret")],
            params: Vec::new(),
            body_type: BodyType::Raw(RawBodyType::Json),
            body: "{\"password\": \"body-password-secret\"}".to_owned(),
        },
        response: ExampleResponse {
            status: 200,
            status_text: "OK".to_owned(),
            headers: vec![row("Set-Cookie", "sid=example-cookie-secret; HttpOnly")],
            body_type: "json".to_owned(),
            body: "{\"access_token\": \"example-body-secret\"}".to_owned(),
        },
    }];
    request
}

fn secret_environment() -> AppEnvironment {
    AppEnvironment {
        id: "env-local".to_owned(),
        name: "local".to_owned(),
        variables: [
            ("baseUrl".to_owned(), "https://api.example.com".to_owned()),
            ("token".to_owned(), "env-secret-value".to_owned()),
            ("apiKey".to_owned(), "env-apikey-value".to_owned()),
            ("region".to_owned(), "id".to_owned()),
        ]
        .into_iter()
        .collect(),
        is_active: true,
        var_meta: [(
            "token".to_owned(),
            EnvVarMeta {
                secret: true,
                ..EnvVarMeta::default()
            },
        )]
        .into_iter()
        .collect(),
        extends: None,
    }
}

fn secret_collection() -> (ImportedCollection, AppEnvironment) {
    let mut collection = Collection::new("Secret API".to_owned());
    collection.variables = [
        ("base_url".to_owned(), "https://api.example.com".to_owned()),
        ("api_token".to_owned(), "collection-var-secret".to_owned()),
    ]
    .into_iter()
    .collect();
    let request = secret_request(&collection.id);
    (
        ImportedCollection {
            collection,
            requests: vec![request],
            groups: Vec::new(),
        },
        secret_environment(),
    )
}

fn assert_no_secrets(surface: &str, text: &str) {
    for secret in SECRETS {
        assert!(
            !text.contains(secret),
            "{secret} leaked through {surface}:\n{text}"
        );
    }
}

#[test]
fn every_export_and_docs_surface_is_secret_free_by_default() {
    let (collection, env) = secret_collection();
    let options = ExportOptions::default();
    assert!(
        !options.include_secrets,
        "exports must default to no secrets"
    );

    let surfaces: Vec<(&str, String)> = vec![
        (
            "native export",
            nyawit_formats::import::native_export(&collection, options),
        ),
        (
            "native export (all)",
            nyawit_formats::import::native_export_all(std::slice::from_ref(&collection), options),
        ),
        (
            "bruno yaml export",
            nyawit_formats::import::export_yaml_with_environments(
                &collection,
                std::slice::from_ref(&env),
                options,
            ),
        ),
        (
            "postman export",
            nyawit_formats::import::postman::export_with_environments(
                &collection,
                std::slice::from_ref(&env),
                options,
            ),
        ),
        (
            "postman environment export",
            nyawit_formats::import::postman::export_environment(&env, options),
        ),
        (
            "har export",
            nyawit_formats::import::har_export(&collection, options),
        ),
        (
            "openapi json export",
            nyawit_formats::import::openapi_export(&collection, options),
        ),
        (
            "openapi yaml export",
            nyawit_formats::import::openapi_export_yaml(&collection, options),
        ),
        (
            "opencollection tree export",
            nyawit_formats::import::export_opencollection_tree(
                &collection,
                std::slice::from_ref(&env),
                options,
            )
            .into_iter()
            .map(|(path, text)| format!("{path}\n{text}"))
            .collect::<Vec<_>>()
            .join("\n"),
        ),
        (
            "generated docs",
            nyawit_formats::docs::generate(
                std::slice::from_ref(&collection),
                std::slice::from_ref(&env),
            ),
        ),
    ];
    for (surface, text) in &surfaces {
        assert_no_secrets(surface, text);
    }
    // Ordinary values survive the sweep.
    let native = &surfaces[0].1;
    assert!(native.contains("api.example.com"), "{native}");
    assert!(
        native.contains("a@b.c"),
        "ordinary body value kept: {native}"
    );

    // The explicit switch is the only way secrets go in, and it
    // really does carry them (the switch is not a no-op).
    let with = nyawit_formats::import::native_export(
        &collection,
        ExportOptions {
            include_secrets: true,
        },
    );
    assert!(with.contains("bearer-field-secret"), "{with}");
}

/// An on-disk allowed collection plus MCP state, with the secret
/// environment value in the encrypted local store the way the GUI
/// leaves it.
struct Fixture {
    base: PathBuf,
    state: PathBuf,
    root: PathBuf,
    handle: String,
}

fn fixture(test: &str) -> Fixture {
    let base =
        std::env::temp_dir().join(format!("nyawit-secret-e2e-{test}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let state = base.join("state");
    let root = base.join("workspace/collections/secret-api");
    fs::create_dir_all(root.join("environments")).unwrap();
    fs::create_dir_all(&state).unwrap();
    // The human's own files: a request whose auth is a reference,
    // plus literal credentials in header/cookie/query/body/example
    // positions an agent must never read back.
    fs::write(
        root.join("opencollection.yml"),
        "info:\n  name: Secret API\n",
    )
    .unwrap();
    fs::write(
        root.join("login.yml"),
        "\
info:
  name: Login
  type: http
  seq: 1
http:
  method: POST
  url: \"{{baseUrl}}/login?api_key=url-query-secret&page=2\"
  headers:
    - name: Authorization
      value: Bearer header-token-secret
    - name: Cookie
      value: sid=cookie-header-secret
    - name: Content-Type
      value: application/json
  params:
    - name: api_key
      value: query-param-secret
      type: query
  auth:
    type: bearer
    token: \"{{token}}\"
  body:
    type: json
    data: '{\"password\": \"body-password-secret\"}'
examples:
  - name: Success
    request:
      method: POST
      url: \"{{baseUrl}}/login\"
    response:
      status: 200
      headers:
        - name: Set-Cookie
          value: sid=example-cookie-secret
      body:
        type: json
        data: '{\"access_token\": \"example-body-secret\"}'
",
    )
    .unwrap();
    fs::write(
        root.join("environments/local.yml"),
        "\
name: local
variables:
  - name: baseUrl
    value: http://127.0.0.1:9
  - name: token
    secret: true
  - name: region
    value: id
",
    )
    .unwrap();
    // The secret value lives only in the encrypted local store,
    // keyed to this collection folder, as the GUI syncs it. The
    // state root the MCP send path reads is `<state>/bruno-state`
    // (see nyawit-commands send::restore_secrets).
    let env = AppEnvironment {
        variables: [
            ("baseUrl".to_owned(), "http://127.0.0.1:9".to_owned()),
            ("token".to_owned(), "env-secret-value".to_owned()),
        ]
        .into_iter()
        .collect(),
        ..secret_environment()
    };
    let workspace = base.join("workspace");
    let owners = HashMap::from([("env-local".to_owned(), root.clone())]);
    nyawit_store::env_secrets::sync(
        &state.join("bruno-state"),
        &workspace,
        &[env],
        &owners,
        &workspace,
    )
    .unwrap();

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
            name: "Secret API".to_owned(),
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
                send_localhost_any_port: false,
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

#[allow(clippy::needless_pass_by_value)]
fn call(executor: &Executor, tool: &str, args: Value) -> Result<Value, String> {
    executor.execute(tool, &args)
}

#[test]
fn mcp_tools_never_return_a_secret() {
    let f = fixture("mcp");
    let executor = Executor::new(f.state.clone()).unwrap();
    let c = &f.handle;

    let mut surfaces: Vec<(&str, String)> = Vec::new();
    for (tool, args) in [
        ("collection.list_allowed", json!({})),
        ("collection.info", json!({"collection": c})),
        ("collection.tree", json!({"collection": c})),
        ("collection.variables", json!({"collection": c})),
        ("request.list", json!({"collection": c})),
        ("request.get", json!({"collection": c, "path": "Login"})),
        ("request.to_curl", json!({"collection": c, "path": "Login"})),
        ("environment.list", json!({"collection": c})),
        ("environment.get", json!({"collection": c, "name": "local"})),
        ("example.list", json!({"collection": c, "path": "Login"})),
        (
            "example.get",
            json!({"collection": c, "path": "Login", "name": "Success"}),
        ),
        ("git.status", json!({"collection": c})),
        ("git.diff", json!({"collection": c})),
    ] {
        let result = call(&executor, tool, args).unwrap_or_else(|e| panic!("{tool} failed: {e}"));
        surfaces.push((tool, result.to_string()));
    }
    // Docs generated inside the collection are a file surface too.
    call(
        &executor,
        "docs.generate",
        json!({"collection": c, "output": "docs.html", "environment": "local"}),
    )
    .unwrap();
    surfaces.push((
        "docs.generate file",
        fs::read_to_string(f.root.join("docs.html")).unwrap(),
    ));
    for (surface, text) in &surfaces {
        assert_no_secrets(surface, text);
    }
    // The reference the human wrote stays visible to the agent.
    let request_get = &surfaces
        .iter()
        .find(|(name, _)| *name == "request.get")
        .unwrap()
        .1;
    assert!(request_get.contains("{{token}}"), "{request_get}");

    // A refused literal-credential write is audit-logged masked,
    // in every argument shape: field, header row, body, URL.
    let _ = call(
        &executor,
        "request.create",
        json!({
            "collection": c, "folder": "", "name": "Bad", "method": "POST",
            "url": "https://x.io/a?api_key=url-query-secret",
            "headers": [{"key": "Authorization", "value": "Bearer header-token-secret"}],
            "body": "{\"password\": \"body-password-secret\"}",
            "auth_type": "bearer", "bearer_token": "bearer-field-secret",
        }),
    );
    let audit = fs::read_to_string(f.state.join("mcp-audit.jsonl")).unwrap();
    assert_no_secrets("audit log", &audit);
}

#[test]
fn git_diff_through_mcp_masks_committed_literals() {
    // Even when a literal credential is already in a tracked file
    // (committed before stripping, or by hand), the diff an agent
    // sees must not carry it — and a diff path outside the
    // collection is refused.
    let f = fixture("git-diff");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&f.base)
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
    // The human edits the request file, literals and all.
    let mut text = fs::read_to_string(f.root.join("login.yml")).unwrap();
    text.push_str("# token: header-token-secret\n");
    fs::write(f.root.join("login.yml"), text).unwrap();
    // A file outside the collection changes too.
    fs::write(f.base.join("outside.txt"), "token: header-token-secret\n").unwrap();

    let executor = Executor::new(f.state.clone()).unwrap();
    let diff = call(&executor, "git.diff", json!({"collection": f.handle})).unwrap();
    assert_no_secrets("git.diff (whole)", &diff.to_string());
    let diff = call(
        &executor,
        "git.diff",
        json!({"collection": f.handle, "file": "login.yml"}),
    )
    .unwrap();
    assert_no_secrets("git.diff (file)", &diff.to_string());
    assert!(
        diff.to_string().contains("login.yml"),
        "the diff itself still shows: {diff}"
    );
    for evil in ["../outside.txt", "../../outside.txt", "/etc/passwd"] {
        assert!(
            call(
                &executor,
                "git.diff",
                json!({"collection": f.handle, "file": evil}),
            )
            .is_err(),
            "git.diff {evil} was not refused"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_out_of_the_collection_refuses_mcp_access() {
    // A cloned collection can carry a link out of the folder; an
    // agent edit through it would write outside the checked
    // collection, so access is refused until the human removes it.
    let f = fixture("symlink");
    let outside = f.base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.yml"), "info:\n  name: Outside\n").unwrap();
    std::os::unix::fs::symlink(&outside, f.root.join("linked")).unwrap();

    let executor = Executor::new(f.state.clone()).unwrap();
    let denied = call(
        &executor,
        "collection.tree",
        json!({"collection": f.handle}),
    );
    assert!(denied.is_err(), "escaping symlink was not refused");
    assert!(
        denied.unwrap_err().contains("outside"),
        "the refusal explains itself"
    );

    // A dangling link out is refused too: a write through it
    // would create the outside file.
    fs::remove_file(f.root.join("linked")).unwrap();
    std::os::unix::fs::symlink(f.base.join("not-there.yml"), f.root.join("dangling.yml")).unwrap();
    assert!(
        call(
            &executor,
            "collection.tree",
            json!({"collection": f.handle})
        )
        .is_err(),
        "dangling escaping symlink was not refused"
    );

    // Removing the link restores access; a link that stays inside
    // the collection is fine.
    fs::remove_file(f.root.join("dangling.yml")).unwrap();
    std::os::unix::fs::symlink(f.root.join("login.yml"), f.root.join("login-link.yml")).unwrap();
    assert!(
        call(
            &executor,
            "collection.tree",
            json!({"collection": f.handle})
        )
        .is_ok(),
        "an inside-collection link must not block access"
    );
}

#[test]
fn output_paths_cannot_leave_the_collection() {
    let f = fixture("output-paths");
    let executor = Executor::new(f.state.clone()).unwrap();
    for evil in [
        "../escape.html",
        "sub/../../escape.html",
        "/tmp/escape.html",
    ] {
        assert!(
            call(
                &executor,
                "docs.generate",
                json!({"collection": f.handle, "output": evil}),
            )
            .is_err(),
            "docs.generate {evil} was not refused"
        );
    }
    assert!(!f.base.join("workspace/collections/escape.html").exists());
    assert!(!Path::new("/tmp/escape.html").exists());
}
