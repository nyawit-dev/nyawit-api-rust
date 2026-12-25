//! The app's test fixtures: everything in `nyawit_testkit`, plus golden-file
//! helpers and builders for the app's own types (tabs, the session, the git
//! repo registry).

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::domain::request::{ApiKeyLocation, AuthType, BodyType, HttpMethod, RawBodyType};
use crate::message::{RequestTab, ResponseTab};
use crate::services::repos::GitRepo;
use crate::state::session::AppSession;
use crate::state::tabs::TabSnapshot;

pub use nyawit_testkit::*;

// â”€â”€ Golden files â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// Golden files pin today's on-disk and export formats, so a refactor can't
/// change what users have saved without a test failing.
///
/// When a format change is intentional:
///
/// 1. Copy each golden it changes to `legacy/<name>_<yyyy_mm>.json`, so the
///    files users already have keep being tested for loading.
/// 2. Rewrite the goldens with `NYAWIT_BLESS=1 cargo test` (refused in CI).
/// 3. Run `cargo test` once more without it (tests that read a golden may
///    have seen the old file during the blessing run), and review the diff
///    under `tests/fixtures/golden/` before committing it.
///
/// Files under `legacy/` are hand-written copies of what older versions
/// wrote: they are only ever read, never compared against or blessed.
pub fn golden_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/golden")
        .join(name)
}

fn blessing() -> bool {
    let bless = std::env::var_os("NYAWIT_BLESS").is_some_and(|v| v == "1");
    assert!(
        !(bless && std::env::var_os("CI").is_some()),
        "NYAWIT_BLESS is refused in CI: bless locally and commit the reviewed diff"
    );
    bless
}

/// The text of a golden or legacy fixture.
pub fn read_golden(name: &str) -> String {
    let path = golden_path(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "golden file {} is unreadable ({e}). Generate it with NYAWIT_BLESS=1 cargo test",
            path.display()
        )
    })
}

/// A golden or legacy fixture, parsed. Fixtures are JSON, but a `.yml`
/// golden (the git working tree's global scripts) parses as YAML —
/// JSON is valid YAML, so one parser serves both spellings.
pub fn golden_json(name: &str) -> Value {
    let text = read_golden(name);
    if let Ok(value) = serde_json::from_str(&text) {
        return value;
    }
    let yaml: serde_yaml_bw::Value = serde_yaml_bw::from_str(&text)
        .unwrap_or_else(|e| panic!("golden file {name} is not valid JSON or YAML: {e}"));
    serde_json::to_value(yaml).expect("a YAML value converts to JSON")
}

/// Assert that `actual` matches the golden file `name`, compared as JSON
/// values (key order and whitespace don't matter). With `NYAWIT_BLESS=1`
/// the file is rewritten instead, but only when its content changed, so
/// re-blessing doesn't churn `HashMap` key order. The write goes through a
/// rename so a test reading the same golden never sees half a file.
pub fn assert_golden(name: &str, actual: &Value) {
    assert!(
        !name.starts_with("legacy/"),
        "{name}: legacy fixtures are only read, never compared or blessed"
    );
    let path = golden_path(name);
    if blessing() {
        let current = path.exists().then(|| golden_json(name));
        if current.as_ref() != Some(actual) {
            let mut text = serde_json::to_string_pretty(actual).expect("serializes");
            text.push('\n');
            std::fs::create_dir_all(path.parent().expect("golden dir")).expect("create dir");
            let tmp = path.with_extension("json.blessing");
            std::fs::write(&tmp, text).expect("write golden file");
            std::fs::rename(&tmp, &path).expect("move golden file into place");
        }
        return;
    }
    if let Some((at, want, got)) = first_difference(&golden_json(name), actual) {
        panic!(
            "{name} no longer matches its golden file.\n  at {at}:\n    golden:  {want}\n    current: {got}\n\
             If the format change is intentional, follow the steps on `golden_path`."
        );
    }
}

// â”€â”€ Benches â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// The profile a bench runs on a copy of: `NYAWIT_BENCH_DATA`. Without it the
/// bench says it was skipped, straight to stderr so the line shows even
/// when the test harness captures output.
pub fn bench_data() -> Option<PathBuf> {
    let data = std::env::var_os("NYAWIT_BENCH_DATA").map(PathBuf::from);
    if data.is_none() {
        use std::io::Write as _;
        let _ = writeln!(
            std::io::stderr(),
            "skipped: set NYAWIT_BENCH_DATA to a directory holding workspace files"
        );
    }
    data
}

// â”€â”€ App builders â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// A tab with every field set to a non-default value.
pub fn full_tab() -> TabSnapshot {
    let r = full_saved_request();
    TabSnapshot {
        id: "tab-full".into(),
        title: "Update product*".into(),
        method: r.method,
        url: r.url,
        headers: r.headers,
        params: r.params,
        body_type: r.body_type,
        body: r.body,
        graphql_variables: r.graphql_variables,
        form_fields: r.form_data_fields,
        auth_type: r.auth_type,
        bearer_token: r.bearer_token,
        basic_user: r.basic_user,
        basic_pass: r.basic_pass,
        api_key_name: r.api_key_name,
        api_key_value: r.api_key_value,
        api_key_location: r.api_key_location,
        cookie_string: r.cookie_string,
        cookies: r.cookies,
        jwt_secret: r.jwt_secret,
        jwt_subject: r.jwt_subject,
        jwt_algo: r.jwt_algo,
        oauth_token_url: r.oauth_token_url,
        oauth_auth_url: r.oauth_auth_url,
        oauth_device_url: r.oauth_device_url,
        oauth_revoke_url: r.oauth_revoke_url,
        oauth_client_id: r.oauth_client_id,
        oauth_client_secret: r.oauth_client_secret,
        oauth_scopes: r.oauth_scopes,
        oauth_access_token: r.oauth_access_token,
        oauth_refresh_token: r.oauth_refresh_token,
        oauth_expires_at: r.oauth_expires_at,
        digest_user: r.digest_user,
        digest_pass: r.digest_pass,
        ntlm_user: r.ntlm_user,
        ntlm_pass: r.ntlm_pass,
        ntlm_domain: r.ntlm_domain,
        aws_access_key_id: r.aws_access_key_id,
        aws_secret_access_key: r.aws_secret_access_key,
        aws_session_token: r.aws_session_token,
        aws_service: r.aws_service,
        aws_region: r.aws_region,
        aws_profile_name: r.aws_profile_name,
        oauth1_consumer_key: r.oauth1_consumer_key,
        oauth1_consumer_secret: r.oauth1_consumer_secret,
        oauth1_access_token: r.oauth1_access_token,
        oauth1_access_token_secret: r.oauth1_access_token_secret,
        oauth1_callback_url: r.oauth1_callback_url,
        oauth1_verifier: r.oauth1_verifier,
        oauth1_signature_method: r.oauth1_signature_method,
        oauth1_private_key: r.oauth1_private_key,
        oauth1_private_key_type: r.oauth1_private_key_type,
        oauth1_timestamp: r.oauth1_timestamp,
        oauth1_nonce: r.oauth1_nonce,
        oauth1_version: r.oauth1_version,
        oauth1_realm: r.oauth1_realm,
        oauth1_placement: r.oauth1_placement,
        oauth_grant: r.oauth_grant,
        oauth_credentials_placement: r.oauth_credentials_placement,
        oauth_username: r.oauth_username,
        oauth_password: r.oauth_password,
        oauth1_include_body_hash: r.oauth1_include_body_hash,
        examples: r.examples.clone(),
        assertions: r.assertions.clone(),
        docs: r.docs.clone(),
        description: r.description.clone(),
        tags: r.tags.clone(),
        example: None,
        git_diff_path: None,
        pre_request_script: r.pre_request_script,
        test_script: r.test_script,
        saved_as: Some((COLLECTION_ID.into(), r.id)),
        active_request_tab: RequestTab::Scripts,
        active_response_tab: ResponseTab::Tests,
        modified: false,
        timeout_ms: None,
        binary_body: Default::default(),
        body_file_mime: Default::default(),
        body_file_name: Default::default(),
        body_file_path: Default::default(),
        body_file_size: Default::default(),
        body_file_tus: Default::default(),
        network: Default::default(),
        pinned: Default::default(),
        ws_draft: Default::default(),
        ws_active_tab: Default::default(),
        sse_active_tab: Default::default(),
        grpc_request_json: Default::default(),
        grpc_schema_path: Default::default(),
        grpc_selected_service: Default::default(),
        grpc_selected_method: Default::default(),
    }
}

/// An unsaved scratch tab: no `saved_as`, default sub-tabs.
pub fn scratch_tab() -> TabSnapshot {
    TabSnapshot {
        id: "tab-scratch".into(),
        title: "New Request".into(),
        method: HttpMethod::Post,
        url: "https://httpbin.org/anything".into(),
        headers: Vec::new(),
        params: Vec::new(),
        body_type: BodyType::Raw(RawBodyType::Text),
        body: "draft".into(),
        graphql_variables: String::new(),
        form_fields: Vec::new(),
        auth_type: AuthType::None,
        bearer_token: String::new(),
        basic_user: String::new(),
        basic_pass: String::new(),
        api_key_name: String::new(),
        api_key_value: String::new(),
        api_key_location: ApiKeyLocation::Header,
        cookie_string: String::new(),
        cookies: Vec::new(),
        jwt_secret: String::new(),
        jwt_subject: String::new(),
        jwt_algo: "HS256".into(),
        oauth_token_url: String::new(),
        oauth_auth_url: String::new(),
        oauth_device_url: String::new(),
        oauth_revoke_url: String::new(),
        oauth_client_id: String::new(),
        oauth_client_secret: String::new(),
        oauth_scopes: String::new(),
        oauth_access_token: String::new(),
        oauth_refresh_token: String::new(),
        oauth_expires_at: None,
        digest_user: String::new(),
        digest_pass: String::new(),
        ntlm_user: String::new(),
        ntlm_pass: String::new(),
        ntlm_domain: String::new(),
        aws_access_key_id: String::new(),
        aws_secret_access_key: String::new(),
        aws_session_token: String::new(),
        aws_service: String::new(),
        aws_region: String::new(),
        aws_profile_name: String::new(),
        oauth1_consumer_key: String::new(),
        oauth1_consumer_secret: String::new(),
        oauth1_access_token: String::new(),
        oauth1_access_token_secret: String::new(),
        oauth1_callback_url: String::new(),
        oauth1_verifier: String::new(),
        oauth1_signature_method: String::new(),
        oauth1_private_key: String::new(),
        oauth1_private_key_type: String::new(),
        oauth1_timestamp: String::new(),
        oauth1_nonce: String::new(),
        oauth1_version: String::new(),
        oauth1_realm: String::new(),
        oauth1_placement: String::new(),
        oauth_grant: String::new(),
        oauth_credentials_placement: String::new(),
        oauth_username: String::new(),
        oauth_password: String::new(),
        oauth1_include_body_hash: false,
        pre_request_script: String::new(),
        test_script: String::new(),
        saved_as: None,
        active_request_tab: RequestTab::default(),
        active_response_tab: ResponseTab::default(),
        modified: false,
        timeout_ms: None,
        examples: Vec::new(),
        assertions: Vec::new(),
        docs: String::new(),
        description: String::new(),
        tags: Vec::new(),
        example: None,
        git_diff_path: None,
        binary_body: Default::default(),
        body_file_mime: Default::default(),
        body_file_name: Default::default(),
        body_file_path: Default::default(),
        body_file_size: Default::default(),
        body_file_tus: Default::default(),
        network: Default::default(),
        pinned: Default::default(),
        ws_draft: Default::default(),
        ws_active_tab: Default::default(),
        sse_active_tab: Default::default(),
        grpc_request_json: Default::default(),
        grpc_schema_path: Default::default(),
        grpc_selected_service: Default::default(),
        grpc_selected_method: Default::default(),
    }
}

/// A session with every field the golden pins set to a non-default value. The
/// values are exactly representable floats so they print and re-read
/// unchanged. Fields added later stay default (and unserialized) until the
/// golden is deliberately re-blessed to pin them.
pub fn full_session() -> AppSession {
    AppSession {
        tabs: vec![full_tab(), scratch_tab()],
        active_tab: 1,
        active_env_id: Some("env-prod".into()),
        sidebar_panel: "History".into(),
        sidebar_width: 312.5,
        sidebar_collapsed: true,
        theme_idx: 3,
        horizontal_layout: true,
        panel_split: 35,
        ui_scale: 1.25,
        default_timeout_ms: 45_000,
        global_pre_request_script: GLOBAL_PRE_REQUEST_SCRIPT.into(),
        global_test_script: GLOBAL_TEST_SCRIPT.into(),
        git_user_name: Some("Ada Lovelace".into()),
        git_user_email: Some("ada@example.invalid".into()),
        tls_accept_invalid_certs: true,
        tls_http1_only: true,
        tls_force_tls12: true,
        tls_force_tls13: true,
        auto_check_updates: true,
        ..AppSession::default()
    }
}

pub fn git_repos() -> Vec<GitRepo> {
    vec![
        GitRepo {
            id: crate::services::repos::LOCAL_ID.into(),
            name: "Local".into(),
            path: PathBuf::from("/data/nyawit/collections"),
            remote_url: None,
            collection_ids: vec![COLLECTION_ID.into()],
        },
        GitRepo {
            id: "team-api".into(),
            name: "team-api".into(),
            path: PathBuf::from("/data/nyawit/repos/team-api"),
            remote_url: Some("https://example.invalid/team/api.git".into()),
            collection_ids: vec!["col-auth".into(), "col-billing".into()],
        },
    ]
}
