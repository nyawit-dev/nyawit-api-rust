//! Golden fixtures for every format Nyawit API writes to disk or exports:
//! the session, native collection exports, the git working tree, the
//! Postman export and the git repo registry.
//!
//! Each fixture has two tests:
//! - **reads back**: the golden file deserializes through the real entry point,
//!   the key fields have the expected values, and re-saving it loses nothing;
//! - **matches**: today's serializer, fed the builder in `test_support`,
//!   produces exactly the golden file (compared as JSON values).
//!
//! The `legacy/` fixtures are hand-written copies of files that Aug 2026
//! builds wrote (before groups, manual ordering and GraphQL variables), so
//! the refactor keeps loading what real users have saved.
//!
//! To accept an intentional format change: `NYAWIT_BLESS=1 cargo test`,
//! then `cargo test`, then review the diff (see `test_support::golden_path`).

use std::collections::BTreeMap;

use serde_json::Value;

use crate::domain::collection::SavedRequest;
use crate::domain::group::ImportedCollection;
use crate::domain::model::Request;
use crate::domain::request::{
    ApiKeyLocation, AuthType, BodyType, FormFieldType, HttpMethod, RawBodyType,
};
use crate::message::{RequestTab, ResponseTab};
use crate::services::{import, repos, storage, vcs};
use crate::state::session::AppSession;
use crate::test_support::*;

// â”€â”€ Helpers â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

fn read_json(name: &str) -> Value {
    golden_json(name)
}

/// An exporter output that is YAML (the native formats migrated), as a
/// JSON value for comparison against the JSON fixtures.
fn yaml_json(text: &str) -> Value {
    let yaml: serde_yaml_bw::Value =
        serde_yaml_bw::from_str(text).unwrap_or_else(|e| panic!("not valid YAML ({e}): {text}"));
    serde_json::to_value(yaml).expect("a YAML value converts to JSON")
}

fn decode<T: serde::de::DeserializeOwned>(name: &str) -> T {
    serde_json::from_str(&read_golden(name))
        .unwrap_or_else(|e| panic!("{name} no longer deserializes: {e}"))
}

/// Re-saving a decoded golden must reproduce it: nothing read is dropped.
fn assert_resaves_unchanged<T: serde::Serialize>(name: &str, decoded: &T) {
    assert_json_eq(
        &format!("{name} re-saved"),
        &read_json(name),
        &as_written(decoded),
    );
}

fn by_id(requests: &[&SavedRequest]) -> BTreeMap<String, Value> {
    requests
        .iter()
        .map(|r| (r.id.clone(), as_written(*r)))
        .collect()
}

/// Check an imported copy of `sample_collection()` kept its whole tree.
fn assert_is_sample_collection(ic: &ImportedCollection) {
    assert_matches_sample(ic, &sample_collection());
}

/// `sample_collection()` as git holds it, by the one rule for what's secret.
fn sample_collection_as_committed() -> ImportedCollection {
    let mut committed = sample_collection();
    nyawit_core::secrets::strip_collection_secrets(&mut committed);
    committed
}

fn assert_matches_sample(ic: &ImportedCollection, expected: &ImportedCollection) {
    assert_eq!(ic.collection.id, COLLECTION_ID);
    assert_eq!(ic.collection.name, "Storefront API");
    assert_eq!(ic.collection.created_at, 1_785_000_000_000);

    let root: Vec<&str> = ic.requests.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(root, ["req-get", "req-put"]);
    let top: Vec<&str> = ic.groups.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(top, ["Catalog", "Empty folder"]);
    let catalog = &ic.groups[0];
    assert!(catalog.parent_is_collection);
    assert_eq!(catalog.parent_id, COLLECTION_ID);
    assert_eq!(catalog.requests[0].group_id.as_deref(), Some("grp-catalog"));
    let products = &catalog.groups[0];
    assert_eq!(products.name, "Products");
    assert_eq!(products.parent_id, "grp-catalog");
    assert!(!products.parent_is_collection);
    assert_eq!(products.requests[0].id, "req-full");
    assert_eq!(
        products.requests[0].group_id.as_deref(),
        Some("grp-products")
    );

    assert_eq!(by_id(&ic.all_requests()), by_id(&expected.all_requests()));
}

// â”€â”€ SavedRequest â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[test]
fn saved_request_full_golden_reads_back() {
    let name = "saved_request_full.json";
    let r: SavedRequest = decode(name);
    assert_eq!(r.id, "req-full");
    assert_eq!(r.group_id.as_deref(), Some("grp-products"));
    assert_eq!(r.sort_order, 7);
    assert_eq!(r.method, HttpMethod::Patch);
    assert_eq!(r.url, "{{base_url}}/products/42?expand=variants&trace=on");
    assert_eq!(r.headers.len(), 2);
    assert!(!r.headers[1].enabled);
    assert_eq!(r.params.len(), 3);
    assert_eq!(r.body_type, BodyType::GraphQL);
    assert!(r.body.starts_with("query Product"));
    assert_eq!(r.graphql_variables, "{\n  \"id\": \"42\"\n}");
    assert_eq!(r.auth_type, AuthType::JwtUser);
    assert_eq!(r.bearer_token, "bearer-token-123");
    assert_eq!(
        (r.basic_user.as_str(), r.basic_pass.as_str()),
        ("alice", "s3cret: with spaces")
    );
    assert_eq!(r.api_key_location, ApiKeyLocation::Query);
    assert_eq!(r.form_data_fields[0].field_type, FormFieldType::Text);
    let file = &r.form_data_fields[1];
    assert_eq!(file.field_type, FormFieldType::File);
    assert!(!file.enabled);
    assert_eq!(file.file_name.as_deref(), Some("front.png"));
    assert_eq!(file.file_data.as_deref(), Some("aGVsbG8gd29ybGQ="));
    assert_eq!(file.mime_type.as_deref(), Some("image/png"));
    assert_eq!(r.cookie_string, "session=abc; theme=dark");
    assert_eq!(r.cookies.len(), 2);
    assert_eq!(
        (r.jwt_secret.as_str(), r.jwt_subject.as_str()),
        ("jwt-signing-secret", "user-42")
    );
    assert_eq!(r.jwt_algo, "HS256");
    assert!(r.pre_request_script.contains("env.set"));
    assert!(r.test_script.contains("status == 200"));
    assert_resaves_unchanged(name, &r);
}

#[test]
fn saved_request_full_golden_matches_serializer() {
    assert_golden(
        "saved_request_full.json",
        &as_written(&full_saved_request()),
    );
}

#[test]
fn saved_request_variants_golden_reads_back() {
    let name = "saved_request_variants.json";
    let reqs: Vec<SavedRequest> = decode(name);
    let methods: Vec<&HttpMethod> = reqs.iter().map(|r| &r.method).collect();
    for method in HttpMethod::all() {
        assert!(methods.contains(&method), "{method:?} missing");
    }
    for auth in every_auth_type() {
        assert!(reqs.iter().any(|r| r.auth_type == auth), "{auth:?} missing");
    }
    for body in every_body_type() {
        assert!(reqs.iter().any(|r| r.body_type == body), "{body:?} missing");
    }
    for loc in [ApiKeyLocation::Header, ApiKeyLocation::Query] {
        assert!(
            reqs.iter()
                .any(|r| r.auth_type == AuthType::ApiKey && r.api_key_location == loc),
            "API key in {loc:?} missing"
        );
    }
    let basic = reqs
        .iter()
        .find(|r| r.auth_type == AuthType::Basic)
        .unwrap();
    assert_eq!(
        (basic.basic_user.as_str(), basic.basic_pass.as_str()),
        ("admin", "hunter2")
    );
    let bearer = reqs
        .iter()
        .find(|r| r.auth_type == AuthType::Bearer)
        .unwrap();
    assert_eq!(bearer.bearer_token, "{{token}}");
    assert_eq!(bearer.body_type, BodyType::Raw(RawBodyType::Text));
    let cookie = reqs
        .iter()
        .find(|r| r.auth_type == AuthType::Cookie)
        .unwrap();
    assert_eq!(cookie.cookie_string, "sid=xyz");
    let jwt = reqs
        .iter()
        .find(|r| r.auth_type == AuthType::JwtUser)
        .unwrap();
    assert_eq!(jwt.graphql_variables, "{\"dryRun\": true}");
    assert_resaves_unchanged(name, &reqs);
}

#[test]
fn saved_request_variants_golden_matches_serializer() {
    assert_golden(
        "saved_request_variants.json",
        &as_written(&request_variants()),
    );
}

// â”€â”€ Legacy SavedRequest (Aug 2026) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[test]
fn legacy_saved_request_reads_with_defaults() {
    let r: SavedRequest = decode("legacy/saved_request_2026_08.json");
    assert_eq!(r.id, "5b1f3c2e-0d4a-4f7e-9a51-2c8e7d6b9a10");
    assert_eq!(r.collection_id, "9e8d7c6b-5a4f-4e3d-8c2b-1a0f9e8d7c6b");
    assert_eq!(r.method, HttpMethod::Get);
    assert_eq!(r.body_type, BodyType::Raw(RawBodyType::Json));
    assert_eq!(r.auth_type, AuthType::None);
    assert_eq!(r.form_data_fields[0].field_type, FormFieldType::File);
    assert_eq!(r.form_data_fields[0].file_name, None);
    assert_eq!(r.test_script, "test(\"ok\", status == 200)");
    // Fields added after Aug 2026 take their defaults.
    assert_eq!(r.group_id, None);
    assert_eq!(r.sort_order, 0);
    assert_eq!(r.graphql_variables, "");
}

#[test]
fn pre_enterprise_auth_saved_request_reads_with_empty_auth_fields() {
    // The full request as Dec 2026 wrote it, before Digest/NTLM/AWS
    // SigV4/OAuth1 and the OAuth2 grant fields existed.
    let r: SavedRequest = decode("legacy/saved_request_full_2026_12.json");
    assert_eq!(r.digest_user, "");
    assert_eq!(r.ntlm_domain, "");
    assert_eq!(r.aws_access_key_id, "");
    assert_eq!(r.oauth1_consumer_key, "");
    assert_eq!(r.oauth_grant, "");
    assert!(!r.oauth1_include_body_hash);
}

#[test]
fn legacy_saved_request_resaves_to_golden() {
    let r: SavedRequest = decode("legacy/saved_request_2026_08.json");
    assert_golden("legacy_saved_request_2026_08.resaved.json", &as_written(&r));
}

// â”€â”€ Request model â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// Every request the goldens hold: the builders, and what the legacy files
/// decode to.
fn every_saved_request() -> Vec<SavedRequest> {
    let mut all = vec![
        full_saved_request(),
        blank_request("req-blank", "Blank"),
        history_entry().request,
    ];
    all.extend(request_variants());
    all.extend(sample_collection().all_requests().into_iter().cloned());
    all.extend(second_collection().all_requests().into_iter().cloned());
    all.push(decode("legacy/saved_request_2026_08.json"));
    let legacy =
        import::native_import(&read_golden("legacy/collection_file_2026_08.json")).unwrap();
    all.extend(legacy[0].requests.iter().cloned());
    all
}

#[test]
fn the_request_model_converts_losslessly() {
    for saved in every_saved_request() {
        let model = Request::from(saved.clone());
        assert_json_eq(&saved.id, &as_written(&saved), &as_written(&model));
        assert_json_eq(
            &saved.id,
            &as_written(&saved),
            &as_written(&SavedRequest::from(model)),
        );
    }
}

#[test]
fn the_request_model_reads_and_writes_the_golden_requests() {
    let full: Request = decode("saved_request_full.json");
    assert_resaves_unchanged("saved_request_full.json", &full);
    let variants: Vec<Request> = decode("saved_request_variants.json");
    assert_resaves_unchanged("saved_request_variants.json", &variants);
    let legacy: Request = decode("legacy/saved_request_2026_08.json");
    assert_json_eq(
        "legacy request re-saved",
        &read_json("legacy_saved_request_2026_08.resaved.json"),
        &as_written(&legacy),
    );
}

// â”€â”€ Legacy collection file (Aug 2026 native export and git file) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

fn assert_is_legacy_collection(collections: &[ImportedCollection]) {
    assert_eq!(collections.len(), 1);
    let ic = &collections[0];
    assert_eq!(ic.collection.name, "Users API");
    assert_eq!(ic.collection.created_at, 1_754_000_000_000);
    assert!(ic.groups.is_empty(), "files without `groups` import flat");
    let names: Vec<&str> = ic.requests.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Get profile", "Upload avatar"]);
    let upload = &ic.requests[1];
    assert_eq!(upload.auth_type, AuthType::Bearer);
    assert_eq!(upload.body_type, BodyType::FormData);
    assert_eq!(
        upload.form_data_fields[0].file_data.as_deref(),
        Some("iVBORw0KGgo=")
    );
    assert!(!upload.params[0].enabled);
    assert!(
        ic.requests
            .iter()
            .all(|r| r.group_id.is_none() && r.sort_order == 0)
    );
}

#[test]
fn legacy_collection_file_imports_natively() {
    let text = read_golden("legacy/collection_file_2026_08.json");
    assert_is_legacy_collection(&import::native_import(&text).unwrap());
    // The import picker reaches the same importer.
    assert_is_legacy_collection(&import::import_collection_file(&text).unwrap());
}

#[test]
fn legacy_collection_file_loads_from_git() {
    let repo = TempDir::new("git-legacy");
    let text = read_golden("legacy/collection_file_2026_08.json");
    std::fs::write(
        repo.path()
            .join("9e8d7c6b-5a4f-4e3d-8c2b-1a0f9e8d7c6b.json"),
        text,
    )
    .unwrap();
    assert_is_legacy_collection(&vcs::load_collections_from(repo.path()).unwrap().collections);
}

#[test]
fn legacy_collection_file_resaves_to_golden() {
    let imported = import::native_import(&read_golden("legacy/collection_file_2026_08.json"))
        .unwrap()
        .remove(0);
    let exported = import::native_export(&imported, WITH_SECRETS);
    assert_golden(
        "legacy_collection_file_2026_08.resaved.json",
        &yaml_json(&exported),
    );
}

// â”€â”€ Session â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[test]
fn session_full_golden_reads_back() {
    let name = "session_full.json";
    let s: AppSession = decode(name);
    assert_eq!(s.tabs.len(), 2);
    assert_eq!(s.active_tab, 1);
    assert_eq!(s.active_env_id.as_deref(), Some("env-prod"));
    assert_eq!(s.sidebar_panel, "History");
    assert_eq!(s.sidebar_width, 312.5);
    assert!(s.sidebar_collapsed);
    assert_eq!(s.theme_idx, 3);
    assert!(s.horizontal_layout);
    assert_eq!(s.panel_split, 35);
    assert_eq!(s.ui_scale, 1.25);
    assert_eq!(s.default_timeout_ms, 45_000);
    assert_eq!(s.global_pre_request_script, GLOBAL_PRE_REQUEST_SCRIPT);
    assert_eq!(s.global_test_script, GLOBAL_TEST_SCRIPT);
    assert_eq!(s.git_user_name.as_deref(), Some("Ada Lovelace"));
    assert_eq!(s.git_user_email.as_deref(), Some("ada@example.invalid"));
    assert!(s.tls_accept_invalid_certs && s.tls_http1_only);
    assert!(s.tls_force_tls12 && s.tls_force_tls13);
    assert!(s.auto_check_updates);

    let tab = &s.tabs[0];
    assert_eq!(tab.title, "Update product*");
    assert_eq!(tab.method, HttpMethod::Patch);
    assert_eq!(tab.body_type, BodyType::GraphQL);
    assert_eq!(tab.graphql_variables, "{\n  \"id\": \"42\"\n}");
    assert_eq!(tab.auth_type, AuthType::JwtUser);
    assert_eq!(tab.digest_user, "digest-user");
    assert_eq!(tab.aws_access_key_id, "AKIDEXAMPLE");
    assert_eq!(tab.aws_region, "eu-west-1");
    assert_eq!(tab.oauth1_consumer_key, "ck");
    assert_eq!(tab.oauth_grant, "client_credentials");
    assert!(tab.oauth1_include_body_hash);
    assert_eq!(tab.form_fields[1].file_name.as_deref(), Some("front.png"));
    assert_eq!(
        tab.saved_as,
        Some((COLLECTION_ID.into(), "req-full".into()))
    );
    assert_eq!(tab.active_request_tab, RequestTab::Scripts);
    assert_eq!(tab.active_response_tab, ResponseTab::Tests);
    assert_eq!(s.tabs[1].saved_as, None);
    assert_resaves_unchanged(name, &s);
}

#[test]
fn session_full_golden_matches_serializer() {
    assert_golden("session_full.json", &as_written(&full_session()));
}

#[test]
fn legacy_session_reads_with_defaults() {
    let s: AppSession = decode("legacy/session_2026_08.json");
    assert_eq!(s.tabs.len(), 2, "no tab is dropped");
    assert_eq!(s.active_tab, 1);
    assert_eq!(s.active_env_id.as_deref(), Some("env-0001"));
    assert_eq!(s.sidebar_panel, "Environments");
    assert_eq!(s.theme_idx, 2);
    assert_eq!(s.default_timeout_ms, 10_000);
    assert_eq!(s.global_pre_request_script, "env.set(\"run\", \"1\")");
    assert!(s.tls_accept_invalid_certs);
    // Settings added after Aug 2026 take their defaults.
    assert_eq!(s.sidebar_width, 200.0);
    assert!(!s.sidebar_collapsed);
    assert!(!s.horizontal_layout);
    assert_eq!(s.panel_split, 50);
    assert_eq!(s.ui_scale, 1.0);
    assert_eq!(s.git_user_name, None);
    assert_eq!(s.git_user_email, None);
    assert!(!s.auto_check_updates);

    let upload = &s.tabs[0];
    assert_eq!(upload.body_type, BodyType::FormData);
    assert_eq!(upload.form_fields[0].file_name.as_deref(), Some("me.png"));
    assert_eq!(upload.graphql_variables, "");
    assert_eq!(upload.active_request_tab, RequestTab::Body);
    assert_eq!(upload.active_response_tab, ResponseTab::Headers);
    assert_eq!(
        upload.saved_as.as_ref().map(|(_, r)| r.as_str()),
        Some("7a6b5c4d-3e2f-4a1b-9c8d-7e6f5a4b3c2d")
    );

    // The oldest tab shape: no cookies, JWT fields or sub-tab memory.
    let scratch = &s.tabs[1];
    assert_eq!(scratch.auth_type, AuthType::Basic);
    assert_eq!(scratch.api_key_location, ApiKeyLocation::Query);
    assert!(scratch.cookies.is_empty());
    assert_eq!(scratch.jwt_algo, "HS256");
    assert_eq!(scratch.active_request_tab, RequestTab::default());
    assert_eq!(scratch.saved_as, None);
}

#[test]
fn legacy_session_resaves_to_golden() {
    let s: AppSession = decode("legacy/session_2026_08.json");
    assert_golden("legacy_session_2026_08.resaved.json", &as_written(&s));
}

// â”€â”€ Native collection export â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

/// The export goldens pin every field, credentials included; the default,
/// which leaves them out, is pinned by nyawit-formats' tests.
const WITH_SECRETS: import::ExportOptions = import::ExportOptions {
    include_secrets: true,
};

#[test]
fn native_export_golden_imports() {
    let name = "native_export.json";
    let imported = import::native_import(&read_golden(name)).unwrap();
    assert_eq!(imported.len(), 1);
    assert_is_sample_collection(&imported[0]);
    let ic = &imported[0];
    let again = import::native_export(ic, WITH_SECRETS);
    assert_json_eq(
        "native export re-exported",
        &read_json(name),
        &yaml_json(&again),
    );
}

#[test]
fn native_export_golden_matches_exporter() {
    let ic = sample_collection();
    let exported = import::native_export(&ic, WITH_SECRETS);
    assert_golden("native_export.json", &yaml_json(&exported));
}

#[test]
fn native_export_all_golden_imports() {
    let name = "native_export_all.json";
    let imported = import::native_import(&read_golden(name)).unwrap();
    assert_eq!(imported.len(), 2);
    assert_is_sample_collection(&imported[0]);
    assert_eq!(imported[1].collection.name, "Auth service");
    assert_eq!(imported[1].requests[0].auth_type, AuthType::Cookie);
    assert_eq!(imported[1].requests[0].collection_id, "col-auth");
    let again = import::native_export_all(&imported, WITH_SECRETS);
    assert_json_eq(
        "export-all re-exported",
        &read_json(name),
        &yaml_json(&again),
    );
}

#[test]
fn native_export_all_golden_matches_exporter() {
    let exported =
        import::native_export_all(&[sample_collection(), second_collection()], WITH_SECRETS);
    assert_golden("native_export_all.json", &yaml_json(&exported));
}

// â”€â”€ Postman export â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[test]
fn postman_export_golden_imports() {
    let imported = import::postman::import(&read_golden("postman_export.json"))
        .unwrap()
        .collections;
    assert_eq!(imported.len(), 1);
    let ic = &imported[0];
    assert_eq!(ic.collection.name, "Storefront API");
    let top: Vec<&str> = ic.groups.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(top, ["Catalog", "Empty folder"]);
    let products = &ic.groups[0].groups[0];
    assert_eq!(products.name, "Products");
    let full = &products.requests[0];
    assert_eq!(full.name, "Update product (every field)");
    assert_eq!(full.method, HttpMethod::Patch);
    assert_eq!(full.body_type, BodyType::GraphQL);
    assert_eq!(full.graphql_variables, "{\n  \"id\": \"42\"\n}");
    let upload = &products.requests[1];
    assert_eq!(upload.body_type, BodyType::FormData);
    let fields: Vec<(&str, &FormFieldType)> = upload
        .form_data_fields
        .iter()
        .map(|f| (f.key.as_str(), &f.field_type))
        .collect();
    assert_eq!(
        fields,
        [
            ("caption", &FormFieldType::Text),
            ("image", &FormFieldType::File)
        ]
    );
    let root: Vec<&str> = ic.requests.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(root, ["List products", "Replace description"]);
    assert_eq!(ic.all_requests().len(), 5);
}

#[test]
fn postman_export_golden_matches_exporter() {
    let exported = import::postman::export(&sample_collection(), WITH_SECRETS);
    assert_golden("postman_export.json", &json(&exported));
}

// â”€â”€ Git working tree â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

const GIT_COLLECTION_FILE: &str = "git_working_tree/col-storefront.json";
const GIT_GLOBAL_FILE: &str = "git_working_tree/global.yml";

#[test]
fn git_working_tree_golden_loads() {
    let repo = TempDir::new("git-golden-read");
    for name in [GIT_COLLECTION_FILE, GIT_GLOBAL_FILE] {
        let file = std::path::Path::new(name).file_name().unwrap();
        std::fs::write(repo.path().join(file), read_golden(name)).unwrap();
    }
    let loaded = vcs::load_collections_from(repo.path()).unwrap().collections;
    assert_eq!(loaded.len(), 1, "global.yml is not a collection");
    assert_matches_sample(&loaded[0], &sample_collection_as_committed());
    assert_eq!(
        vcs::read_global_script(repo.path()),
        Some((GLOBAL_PRE_REQUEST_SCRIPT.into(), GLOBAL_TEST_SCRIPT.into()))
    );
}

/// Commits made before secrets were stripped still carry them; reading one
/// back keeps every value, and an empty local store takes them all.
#[test]
fn legacy_git_collection_with_secrets_keeps_them() {
    let repo = TempDir::new("git-legacy-secrets");
    std::fs::write(
        repo.path().join(format!("{COLLECTION_ID}.json")),
        read_golden("legacy/git_collection_with_secrets.json"),
    )
    .unwrap();
    let mut loaded = vcs::load_collections_from(repo.path()).unwrap().collections;
    assert_eq!(loaded.len(), 1);
    vcs::keep_local_secrets(&mut loaded[0], &[]);
    // The legacy file predates the enterprise-auth fields (and the
    // binary-body path / network settings), so they load empty;
    // everything else, secrets included, is the sample.
    let mut expected = sample_collection();
    for req in expected.all_requests_mut() {
        req.digest_user.clear();
        req.digest_pass.clear();
        req.ntlm_user.clear();
        req.ntlm_pass.clear();
        req.ntlm_domain.clear();
        req.aws_access_key_id.clear();
        req.aws_secret_access_key.clear();
        req.aws_session_token.clear();
        req.aws_service.clear();
        req.aws_region.clear();
        req.aws_profile_name.clear();
        req.oauth1_consumer_key.clear();
        req.oauth1_consumer_secret.clear();
        req.oauth1_access_token.clear();
        req.oauth1_access_token_secret.clear();
        req.oauth1_callback_url.clear();
        req.oauth1_verifier.clear();
        req.oauth1_signature_method.clear();
        req.oauth1_private_key.clear();
        req.oauth1_private_key_type.clear();
        req.oauth1_timestamp.clear();
        req.oauth1_nonce.clear();
        req.oauth1_version.clear();
        req.oauth1_realm.clear();
        req.oauth1_placement.clear();
        req.oauth_grant.clear();
        req.oauth_credentials_placement.clear();
        req.oauth_username.clear();
        req.oauth_password.clear();
        req.oauth1_include_body_hash = false;
        // The binary-body path and per-request network settings are
        // newer than the legacy file too.
        req.body_file_path.clear();
        req.body_file_name.clear();
        req.body_file_mime.clear();
        req.body_file_tus = false;
        req.network = Default::default();
    }
    assert_matches_sample(&loaded[0], &expected);
}

#[test]
fn git_working_tree_golden_matches_writer() {
    let repo = TempDir::new("git-golden-write");
    vcs::init(repo.path()).unwrap();
    vcs::write_working_tree(
        repo.path(),
        &[sample_collection()],
        GLOBAL_PRE_REQUEST_SCRIPT,
        GLOBAL_TEST_SCRIPT,
    )
    .unwrap();
    let mut files: Vec<String> = std::fs::read_dir(repo.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, [".git", "col-storefront.yml", "global.yml"]);
    // The writer's current spelling is `.yml`; the golden fixture keeps
    // the legacy `.json` name, and the contents compare as values.
    for (name, file) in [
        (GIT_COLLECTION_FILE, "col-storefront.yml"),
        (GIT_GLOBAL_FILE, "global.yml"),
    ] {
        let written = std::fs::read_to_string(repo.path().join(file)).unwrap();
        assert_golden(name, &yaml_json(&written));
    }
}

// â”€â”€ Git repo registry (git_repos.json) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

#[test]
fn environments_round_trip_through_files() {
    let dir = TempDir::new("env-file-roundtrip");
    storage::bruno_workspace::create(dir.path(), "WS").unwrap();
    storage::bruno_workspace::write_global_environments(dir.path(), &environments()).unwrap();
    let loaded = storage::bruno_workspace::global_environments(dir.path());
    assert_eq!(loaded.len(), 2);
    // Which environment is active is local state, not a file field;
    // the files carry names and variables only.
    let production = loaded.iter().find(|e| e.name == "Production").unwrap();
    assert_eq!(production.variables["token"], "{{vault_token}}");
    assert_eq!(production.variables["empty"], "");
    for want in environments() {
        let got = loaded.iter().find(|e| e.name == want.name).unwrap();
        for (name, value) in &want.variables {
            // Credential-named values are secrets in the file and do
            // not come back; placeholders and plain values do.
            let expected = if name == "token" && !value.starts_with("{{") {
                ""
            } else {
                value.as_str()
            };
            assert_eq!(got.variables[name], expected, "{name}");
        }
    }
}

#[test]
fn git_repos_golden_loads() {
    let dir = TempDir::new("repos-golden-read");
    std::fs::write(
        dir.path().join("git_repos.json"),
        read_golden("git_repos.json"),
    )
    .unwrap();
    let repos = repos::load(dir.path());
    let ids: Vec<&str> = repos.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        [repos::LOCAL_ID, "team-api"],
        "no second Local repo is added"
    );
    assert_eq!(
        repos[1].path,
        std::path::PathBuf::from("/data/nyawit/repos/team-api")
    );
    assert_eq!(
        repos[1].remote_url.as_deref(),
        Some("https://example.invalid/team/api.git")
    );
    assert_eq!(repos[1].collection_ids, ["col-auth", "col-billing"]);
    assert_eq!(repos[0].collection_ids, [COLLECTION_ID]);
}

#[test]
fn git_repos_golden_matches_writer() {
    let dir = TempDir::new("repos-golden-write");
    repos::save(dir.path(), &git_repos()).unwrap();
    // The registry is written as `git_repos.yml` now; the golden fixture
    // keeps the legacy name, and the contents compare as values. The
    // legacy spelling still loads (see `git_repos_golden_loads`).
    let written = std::fs::read_to_string(dir.path().join("git_repos.yml")).unwrap();
    assert_golden("git_repos.json", &yaml_json(&written));
}
