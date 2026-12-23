//! HAR (HTTP Archive) 1.2 files, in and out: the capture format browsers
//! and proxies write, one collection per file.
//!
//! Import reads `log.entries[].request` only. An entry's `response` is
//! dropped: a saved request has nowhere to keep one. `log.pages`, timings,
//! sizes and custom (`_`-prefixed) fields are likewise ignored, as are
//! `httpVersion`, header/query/cookie `comment`s and cookie attributes
//! (`path`, `domain`, `expires`, `httpOnly`, `secure`), which a request's
//! header, params and cookie rows cannot hold. Pseudo-headers (names
//! starting with `:`) are dropped because they are HTTP/2 framing, not
//! fields a client sends; every other browser-derived header (such as a
//! generic `accept-encoding`) is kept exactly as captured, so the user
//! sees what the capture held and can trim it. A WebSocket entry imports
//! as the plain GET it was, upgrade headers included.
//!
//! Export writes each request as a HAR entry with a dummy start time and
//! a generic empty 200 response. HAR cannot say that a row is disabled,
//! so every header, query and cookie row is written and re-imports
//! enabled; cookie attributes and GraphQL variables likewise have no HAR
//! home and are left out.

use std::str::FromStr;

use serde_json::{Value, json};

use nyawit_core::domain::{
    collection::{Collection, SavedRequest},
    group::ImportedCollection,
    request::{
        BinaryBody, BodyType, FormField, FormFieldType, HttpMethod, KeyValue, RawBodyType,
        reconcile_url_params, sync_params_from_url,
    },
};
use nyawit_core::text::is_json_document;
use nyawit_core::url::percent_encode;

use super::{Confidence, ExportOptions, ImportOutcome};

/// How sure this module is that `head` is a HAR file, for the registry:
/// a `log` holding `entries`, or a HAR `version` of 1.2 beside it.
pub fn sniff(head: &str) -> Confidence {
    let has_log = head.contains("\"log\"");
    let has_entries = head.contains("\"entries\"");
    let has_version_1_2 = head.contains("\"version\"") && head.contains("\"1.2\"");
    if has_log && (has_entries || has_version_1_2) {
        Confidence::Certain
    } else if has_entries && has_version_1_2 {
        Confidence::Possible
    } else {
        Confidence::No
    }
}

/// A HAR 1.2 file as one "Imported HAR" collection, one request per entry.
pub fn import(json: &str) -> Result<ImportOutcome, String> {
    let json = json.strip_prefix('\u{feff}').unwrap_or(json);
    let file: Value = serde_json::from_str(json).map_err(|e| format!("Not a HAR file: {e}"))?;
    let log = file
        .get("log")
        .filter(|log| log.is_object())
        .ok_or("Not a HAR file (missing \"log\")")?;
    let entries = log
        .get("entries")
        .and_then(Value::as_array)
        .ok_or("Not a HAR file (missing \"log.entries\")")?;

    let mut warnings = Vec::new();
    if let Some(version) = text_field(log, "version")
        && version != "1.2"
    {
        warnings.push(format!(
            "HAR version {version} was imported as HAR 1.2; only the 1.2 entry shape is read"
        ));
    }

    let collection = Collection::new("Imported HAR".to_owned());
    let mut requests = Vec::new();
    let mut skipped = 0_usize;
    let mut unknown_methods = 0_usize;
    for entry in entries {
        let Some(request) = entry.get("request").filter(|r| r.is_object()) else {
            skipped += 1;
            continue;
        };
        requests.push(convert(request, &collection.id, &mut unknown_methods));
    }
    if skipped > 0 {
        warnings.push(format!(
            "{skipped} HAR entries had no request object and were skipped"
        ));
    }
    if unknown_methods > 0 {
        warnings.push(format!(
            "{unknown_methods} HAR entries used a method Nyawit API can't send and were imported as GET"
        ));
    }
    if requests.is_empty() {
        return Err("HAR file contains no requests".to_owned());
    }

    Ok(ImportOutcome {
        collections: vec![ImportedCollection {
            collection,
            requests,
            groups: Vec::new(),
        }],
        warnings,
        ..ImportOutcome::default()
    })
}

fn convert(request: &Value, collection_id: &str, unknown_methods: &mut usize) -> SavedRequest {
    let method_text = text_field(request, "method").unwrap_or_default();
    let method = if method_text.is_empty() {
        HttpMethod::Get
    } else {
        match HttpMethod::from_str(&method_text) {
            Ok(method) => method,
            Err(_) => {
                *unknown_methods += 1;
                HttpMethod::Get
            }
        }
    };
    let url = text_field(request, "url").unwrap_or_default();

    // The rows the query rows are authoritative when present: a query
    // already in the URL moves into them instead of being sent twice.
    let query = rows(request, "queryString");
    let (url, params) = if query.is_empty() {
        reconcile_url_params(&url, &[])
    } else {
        let (before_fragment, fragment) = match url.split_once('#') {
            Some((before, fragment)) => (before, format!("#{fragment}")),
            None => (url.as_str(), String::new()),
        };
        let base = before_fragment.split('?').next().unwrap_or_default();
        reconcile_url_params(&format!("{base}{fragment}"), &query)
    };

    let (body_type, body, form_data_fields, binary_body) = body_of(request.get("postData"));

    let mut req = SavedRequest::new_in(collection_id.to_owned(), request_name(&method, &url));
    req.method = method;
    req.url = url;
    req.params = params;
    req.headers = rows(request, "headers")
        .into_iter()
        .filter(|h| !h.key.starts_with(':'))
        .collect();
    req.cookies = rows(request, "cookies")
        .into_iter()
        .filter(|c| !c.key.is_empty())
        .collect();
    req.body_type = body_type;
    req.body = body;
    req.form_data_fields = form_data_fields;
    req.binary_body = binary_body;
    req
}

/// `POST /users`: the method and the URL's path, which is all a HAR entry
/// says about what the request was for.
fn request_name(method: &HttpMethod, url: &str) -> String {
    let before_query = url.split(['?', '#']).next().unwrap_or(url);
    let path = match before_query.split_once("://") {
        Some((_, rest)) => match rest.split_once('/') {
            Some((_, path)) => format!("/{path}"),
            None => "/".to_owned(),
        },
        None => before_query.to_owned(),
    };
    format!(
        "{} {}",
        method.as_str(),
        if path.is_empty() { "/" } else { &path }
    )
}

/// `(body type, body text, form fields)` for a HAR `postData`.
fn body_of(post_data: Option<&Value>) -> (BodyType, String, Vec<FormField>, BinaryBody) {
    let Some(post_data) = post_data.filter(|p| p.is_object()) else {
        return (
            BodyType::None,
            String::new(),
            Vec::new(),
            BinaryBody::default(),
        );
    };
    let mime = text_field(post_data, "mimeType")
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let text = text_field(post_data, "text").unwrap_or_default();
    let params = post_data.get("params").and_then(Value::as_array);

    if mime.contains("graphql") {
        (BodyType::GraphQL, text, Vec::new(), BinaryBody::default())
    } else if mime.contains("x-www-form-urlencoded") {
        // Like a Postman `urlencoded` body, Nyawit API sends a form with
        // no file fields in this encoding, so the fields are kept as such.
        let fields = match params {
            Some(list) if !list.is_empty() => list
                .iter()
                .map(|p| {
                    form_field(
                        &text_field(p, "name").unwrap_or_default(),
                        &text_field(p, "value").unwrap_or_default(),
                        text_field(p, "fileName"),
                        text_field(p, "contentType"),
                    )
                })
                .collect(),
            _ if !text.is_empty() => sync_params_from_url(&format!("?{text}"), &[])
                .into_iter()
                .map(|p| form_field(&p.key, &p.value, None, None))
                .collect(),
            _ => Vec::new(),
        };
        let kind = if fields.is_empty() {
            BodyType::None
        } else {
            BodyType::FormData
        };
        (kind, String::new(), fields, BinaryBody::default())
    } else if mime.contains("multipart/form-data") {
        // Without its params a raw multipart payload sends nothing useful
        // as text, so it imports as no body rather than a wrong one.
        let fields: Vec<FormField> = params
            .into_iter()
            .flatten()
            .map(|p| {
                form_field(
                    &text_field(p, "name").unwrap_or_default(),
                    &text_field(p, "value").unwrap_or_default(),
                    text_field(p, "fileName").filter(|name| !name.is_empty()),
                    text_field(p, "contentType").filter(|mime| !mime.is_empty()),
                )
            })
            .collect();
        let kind = if fields.is_empty() {
            BodyType::None
        } else {
            BodyType::FormData
        };
        (kind, String::new(), fields, BinaryBody::default())
    } else if text_field(post_data, "encoding").as_deref() == Some("base64") && !text.is_empty() {
        (
            BodyType::Binary,
            String::new(),
            Vec::new(),
            BinaryBody {
                file_name: None,
                data: Some(text),
                mime_type: (!mime.is_empty()).then_some(mime),
            },
        )
    } else if text.is_empty() {
        (
            BodyType::None,
            String::new(),
            Vec::new(),
            BinaryBody::default(),
        )
    } else if mime.contains("json") || (mime.is_empty() && is_json_document(&text)) {
        (
            BodyType::Raw(RawBodyType::Json),
            text,
            Vec::new(),
            BinaryBody::default(),
        )
    } else {
        (
            BodyType::Raw(RawBodyType::Text),
            text,
            Vec::new(),
            BinaryBody::default(),
        )
    }
}

/// One `params` row: a file field when the row names a file, exactly as
/// the capture carried it.
fn form_field(
    name: &str,
    value: &str,
    file_name: Option<String>,
    mime_type: Option<String>,
) -> FormField {
    let file = file_name.is_some();
    FormField {
        id: uuid::Uuid::new_v4().to_string(),
        key: name.to_owned(),
        value: if file {
            String::new()
        } else {
            value.to_owned()
        },
        field_type: if file {
            FormFieldType::File
        } else {
            FormFieldType::Text
        },
        enabled: true,
        file_name,
        file_data: None,
        file_path: None,
        file_size: None,
        mime_type,
    }
}

/// The `name`/`value` rows of `object[key]`, every one enabled: HAR has
/// no disabled row.
fn rows(object: &Value, key: &str) -> Vec<KeyValue> {
    object
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row.is_object())
        .map(|row| KeyValue {
            id: uuid::Uuid::new_v4().to_string(),
            key: text_field(row, "name").unwrap_or_default(),
            value: text_field(row, "value").unwrap_or_default(),
            enabled: true,
        })
        .filter(|row| !row.key.is_empty() || !row.value.is_empty())
        .collect()
}

/// A field as text: strings as they are, numbers and booleans in their
/// JSON spelling, anything else (a missing or structured value) as none.
fn text_field(object: &Value, key: &str) -> Option<String> {
    match object.get(key) {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Number(number)) => Some(number.to_string()),
        Some(Value::Bool(value)) => Some(value.to_string()),
        _ => None,
    }
}

/// The collection as a HAR 1.2 document: one entry per request, secrets
/// stripped unless `options` includes them, as every other export.
pub fn export(collection: &ImportedCollection, options: ExportOptions) -> String {
    let collection = options.apply(collection);
    let entries: Vec<Value> = collection
        .all_requests()
        .into_iter()
        .map(export_entry)
        .collect();
    let document = json!({
        "log": {
            "version": "1.2",
            "creator": {
                "name": "Nyawit API",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "entries": entries,
        },
    });
    serde_json::to_string_pretty(&document).expect("a JSON value always serializes")
}

fn export_entry(req: &SavedRequest) -> Value {
    let (url, params) = reconcile_url_params(&req.url, &req.params);
    let mut request = json!({
        "method": req.method.as_str(),
        "url": url,
        "httpVersion": "HTTP/1.1",
        "cookies": export_cookies(req)
            .iter()
            .map(|c| json!({ "name": c.key, "value": c.value }))
            .collect::<Vec<_>>(),
        "headers": req.headers
            .iter()
            .filter(|h| !h.key.is_empty() || !h.value.is_empty())
            .map(|h| json!({ "name": h.key, "value": h.value }))
            .collect::<Vec<_>>(),
        "queryString": params
            .iter()
            .filter(|p| !p.is_blank())
            .map(|p| json!({ "name": p.key, "value": p.value }))
            .collect::<Vec<_>>(),
        "headersSize": -1,
        "bodySize": -1,
    });
    if let Some(post_data) = export_post_data(req) {
        request["postData"] = post_data;
    }
    json!({
        "startedDateTime": "1970-01-01T00:00:00.000Z",
        "time": 0,
        "request": request,
        "response": {
            "status": 200,
            "statusText": "OK",
            "httpVersion": "HTTP/1.1",
            "cookies": [],
            "headers": [],
            "content": { "size": 0, "mimeType": "" },
            "redirectURL": "",
            "headersSize": -1,
            "bodySize": 0,
        },
        "cache": {},
        "timings": { "send": 0, "wait": 0, "receive": 0 },
    })
}

/// The cookie rows a request sends: its rows, or its raw cookie string
/// split into rows when it has none.
fn export_cookies(req: &SavedRequest) -> Vec<KeyValue> {
    if !req.cookies.is_empty() {
        return req
            .cookies
            .iter()
            .filter(|c| !c.key.is_empty())
            .cloned()
            .collect();
    }
    req.cookie_string
        .split(';')
        .filter_map(|pair| {
            let (name, value) = pair.trim().split_once('=').unwrap_or((pair.trim(), ""));
            (!name.is_empty()).then(|| KeyValue {
                id: uuid::Uuid::new_v4().to_string(),
                key: name.to_owned(),
                value: value.to_owned(),
                enabled: true,
            })
        })
        .collect()
}

/// A request's body as HAR `postData`, or none when it sends no body.
fn export_post_data(req: &SavedRequest) -> Option<Value> {
    match req.body_type {
        BodyType::None => None,
        BodyType::Raw(kind) if !req.body.is_empty() => {
            Some(json!({ "mimeType": kind.content_type(), "text": req.body }))
        }
        BodyType::GraphQL if !req.body.is_empty() => {
            Some(json!({ "mimeType": "application/graphql", "text": req.body }))
        }
        BodyType::Binary if !req.body_file_path.is_empty() => Some(json!({
            "mimeType": if req.body_file_mime.is_empty() { "application/octet-stream" } else { &req.body_file_mime },
            "text": req.body_file_path,
        })),
        BodyType::Binary => req.binary_body.data.as_ref().map(|data| {
            json!({
                "mimeType": req.binary_body.mime_type.as_deref().unwrap_or("application/octet-stream"),
                "text": data,
                "encoding": "base64",
            })
        }),
        BodyType::FormData => export_form(req, true),
        BodyType::UrlEncoded => export_form(req, false),
        BodyType::Raw(_) | BodyType::GraphQL => None,
    }
}

fn export_form(req: &SavedRequest, multipart: bool) -> Option<Value> {
    let fields: Vec<&FormField> = req
        .form_data_fields
        .iter()
        .filter(|f| !(f.key.is_empty() && f.value.is_empty() && f.file_name.is_none()))
        .collect();
    if fields.is_empty() {
        return None;
    }
    if multipart {
        let params: Vec<Value> = fields
            .iter()
            .map(|f| {
                let mut param = json!({ "name": f.key, "value": f.value });
                if let Some(name) = &f.file_name {
                    param["fileName"] = json!(name);
                }
                if let Some(mime) = &f.mime_type {
                    param["contentType"] = json!(mime);
                }
                param
            })
            .collect();
        return Some(json!({ "mimeType": "multipart/form-data", "params": params }));
    }
    let text = fields
        .iter()
        .filter(|f| f.enabled && !(f.key.is_empty() && f.value.is_empty()))
        .map(|f| format!("{}={}", percent_encode(&f.key), percent_encode(&f.value)))
        .collect::<Vec<_>>()
        .join("&");
    let params: Vec<Value> = fields
        .iter()
        .map(|f| json!({ "name": f.key, "value": f.value }))
        .collect();
    Some(json!({
        "mimeType": "application/x-www-form-urlencoded",
        "text": text,
        "params": params,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> String {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/har-sample.har");
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn kv(key: &str, value: &str) -> (String, String) {
        (key.to_owned(), value.to_owned())
    }

    fn pairs(rows: &[KeyValue]) -> Vec<(String, String)> {
        rows.iter().map(|r| kv(&r.key, &r.value)).collect()
    }

    #[test]
    fn a_har_file_imports_its_requests() {
        let outcome = import(&fixture()).expect("the HAR fixture imports");
        assert_eq!(outcome.collections.len(), 1);
        let collection = &outcome.collections[0];
        assert_eq!(collection.collection.name, "Imported HAR");
        assert_eq!(collection.requests.len(), 2);

        let list = &collection.requests[0];
        assert_eq!(list.method, HttpMethod::Get);
        assert_eq!(list.name, "GET /users");
        assert!(
            list.url.starts_with("https://api.example.com/users?"),
            "{}",
            list.url
        );
        assert_eq!(pairs(&list.params), [kv("page", "2"), kv("active", "true")]);
        // The pseudo-header is framing, not a field; the rest stays as
        // captured, generic browser headers included.
        assert_eq!(
            pairs(&list.headers),
            [
                kv("Accept", "application/json"),
                kv("Accept-Encoding", "gzip, deflate"),
                kv("X-Request-Id", "req-1"),
            ]
        );
        assert_eq!(pairs(&list.cookies), [kv("session", "xyz")]);
        assert_eq!(list.body_type, BodyType::None);
        assert!(list.body.is_empty());

        let create = &collection.requests[1];
        assert_eq!(create.method, HttpMethod::Post);
        assert_eq!(create.name, "POST /users");
        assert_eq!(create.body_type, BodyType::FormData);
        assert!(create.body.is_empty());
        let fields: Vec<(&str, &str)> = create
            .form_data_fields
            .iter()
            .map(|f| (f.key.as_str(), f.value.as_str()))
            .collect();
        assert_eq!(fields, [("name", "Ada Lovelace"), ("role", "admin")]);
        assert!(create.form_data_fields.iter().all(|f| f.enabled));
    }

    #[test]
    fn a_json_body_imports_as_json_and_unknown_methods_as_get() {
        let text = r#"{
            "log": {
                "version": "1.2",
                "creator": {"name": "test", "version": "1"},
                "entries": [{
                    "request": {
                        "method": "PROPFIND",
                        "url": "https://x.io/prop",
                        "postData": {
                            "mimeType": "application/json; charset=utf-8",
                            "text": "{\"a\": 1}"
                        }
                    }
                }]
            }
        }"#;
        let outcome = import(text).expect("a minimal HAR imports");
        let req = &outcome.collections[0].requests[0];
        assert_eq!(req.method, HttpMethod::Custom("PROPFIND".into()));
        assert_eq!(req.body_type, BodyType::Raw(RawBodyType::Json));
        assert_eq!(req.body, "{\"a\": 1}");
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    }

    #[test]
    fn anything_but_a_har_file_is_an_error() {
        for text in [
            "",
            "not json",
            "{}",
            r#"{"log": {"version": "1.2"}}"#,
            r#"{"log": {"version": "1.2", "entries": []}}"#,
            r#"{"log": {"entries": [{"response": {"status": 200}}]}}"#,
        ] {
            let err = import(text).unwrap_err();
            assert!(!err.trim().is_empty(), "{text:?}");
        }
        assert!(import("{}").unwrap_err().contains("HAR"));
    }

    #[test]
    fn sniffing_recognises_har_and_not_a_postman_collection() {
        assert_eq!(sniff(&fixture()), Confidence::Certain);
        assert_eq!(
            sniff(r#"{"log": {"version": "1.2", "creator": {}}}"#),
            Confidence::Certain
        );
        assert_eq!(
            sniff(r#"{"info": {"_postman_id": "x"}, "item": []}"#),
            Confidence::No
        );
        assert_eq!(sniff("hello"), Confidence::No);
        assert_eq!(sniff("{}"), Confidence::No);
    }

    fn sample_request() -> SavedRequest {
        let mut req = SavedRequest::new_in("c1".to_owned(), "Create user".to_owned());
        req.method = HttpMethod::Post;
        req.url = "https://api.example.com/users?draft=true".to_owned();
        req.headers = vec![
            KeyValue {
                id: "h1".into(),
                key: "Accept".into(),
                value: "application/json".into(),
                enabled: true,
            },
            KeyValue {
                id: "h2".into(),
                key: "Authorization".into(),
                value: "Bearer s3cr3t-marker".into(),
                enabled: true,
            },
        ];
        req.params = vec![KeyValue {
            id: "p1".into(),
            key: "page".into(),
            value: "2".into(),
            enabled: true,
        }];
        req.cookies = vec![KeyValue {
            id: "k1".into(),
            key: "session".into(),
            value: "xyz".into(),
            enabled: true,
        }];
        req.body_type = BodyType::Raw(RawBodyType::Json);
        req.body = "{\"name\": \"Ada\"}".to_owned();
        req
    }

    fn collection_of(req: SavedRequest) -> ImportedCollection {
        ImportedCollection {
            collection: Collection::new("Exported".to_owned()),
            requests: vec![req],
            groups: Vec::new(),
        }
    }

    #[test]
    fn an_export_is_a_har_document_and_strips_secrets() {
        let collection = collection_of(sample_request());
        let shared = export(&collection, ExportOptions::default());
        let document: Value = serde_json::from_str(&shared).expect("an export is JSON");
        assert_eq!(document["log"]["version"], "1.2");
        assert_eq!(document["log"]["creator"]["name"], "Nyawit API");
        let entry = &document["log"]["entries"][0];
        assert_eq!(entry["request"]["method"], "POST");
        assert_eq!(entry["request"]["httpVersion"], "HTTP/1.1");
        assert_eq!(entry["response"]["status"], 200);
        assert!(!shared.contains("s3cr3t-marker"), "{shared}");
        assert!(shared.contains("Authorization"), "{shared}");

        let with_secrets = export(
            &collection,
            ExportOptions {
                include_secrets: true,
            },
        );
        assert!(with_secrets.contains("s3cr3t-marker"), "{with_secrets}");
    }

    #[test]
    fn an_export_imports_back_as_the_same_request() {
        let collection = collection_of(sample_request());
        let text = export(
            &collection,
            ExportOptions {
                include_secrets: true,
            },
        );
        let outcome = import(&text).expect("a HAR export imports");
        let back = &outcome.collections[0].requests[0];
        assert_eq!(back.method, HttpMethod::Post);
        assert_eq!(back.url, "https://api.example.com/users?draft=true&page=2");
        assert_eq!(pairs(&back.params), [kv("draft", "true"), kv("page", "2")]);
        assert_eq!(
            pairs(&back.headers),
            [
                kv("Accept", "application/json"),
                kv("Authorization", "Bearer s3cr3t-marker"),
            ]
        );
        assert_eq!(pairs(&back.cookies), [kv("session", "xyz")]);
        assert_eq!(back.body_type, BodyType::Raw(RawBodyType::Json));
        assert_eq!(back.body, "{\"name\": \"Ada\"}");
    }

    #[test]
    fn a_form_export_imports_back_as_form_fields() {
        let mut req = SavedRequest::new_in("c1".to_owned(), "Login".to_owned());
        req.method = HttpMethod::Post;
        req.url = "https://x.io/login".to_owned();
        req.body_type = BodyType::FormData;
        req.form_data_fields = vec![form_field("user", "ada lovelace", None, None)];
        let text = export(
            &collection_of(req),
            ExportOptions {
                include_secrets: true,
            },
        );
        let outcome = import(&text).expect("a HAR form export imports");
        let back = &outcome.collections[0].requests[0];
        assert_eq!(back.body_type, BodyType::FormData);
        let fields: Vec<(&str, &str)> = back
            .form_data_fields
            .iter()
            .map(|f| (f.key.as_str(), f.value.as_str()))
            .collect();
        assert_eq!(fields, [("user", "ada lovelace")]);
    }
}
