//! What actually goes over the wire. Each test sends to a one-shot server on
//! a free local port that records the raw request.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose};
use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::request::{
    ApiKeyLocation, AuthType, BodyType, FormField, FormFieldType, HttpMethod, KeyValue, RawBodyType,
};
use nyawit_core::domain::response::{HttpResponse, Redirect};
use nyawit_core::run::{Runner, SendOptions};
use nyawit_http::{
    ReqwestTransport, SharedCookieJar, TlsOptions, build_client_with, build_client_with_jar,
};

struct Captured {
    head: String,
    body: Vec<u8>,
}

impl Captured {
    fn header(&self, name: &str) -> Vec<&str> {
        self.head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .filter(|(k, _)| k.trim().eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
            .collect()
    }

    fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The request line's target, e.g. `/a?q=1`.
    fn target(&self) -> &str {
        self.head.split(' ').nth(1).unwrap_or_default()
    }
}

/// How long the test server waits for the client before giving up, so a
/// broken client fails the test instead of hanging the suite.
const SERVER_PATIENCE: Duration = Duration::from_secs(10);

/// Serves one request with `response`, returning the URL to send to and a
/// handle that yields what the client sent.
fn serve_once(response: Vec<u8>) -> (String, JoinHandle<Captured>) {
    let (url, handle) = serve(vec![response]);
    (url, thread::spawn(move || handle.join().unwrap().remove(0)))
}

/// Serves one request per response, in order, on one address.
fn serve(responses: Vec<Vec<u8>>) -> (String, JoinHandle<Vec<Captured>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        responses
            .into_iter()
            .map(|response| answer(&listener, &response))
            .collect()
    });
    (url, handle)
}

fn answer(listener: &TcpListener, response: &[u8]) -> Captured {
    let mut stream = accept_within(listener, SERVER_PATIENCE);
    stream.set_read_timeout(Some(SERVER_PATIENCE)).unwrap();
    let mut raw = Vec::new();
    let mut buf = [0; 8192];
    let head_end = loop {
        let n = stream.read(&mut buf).unwrap();
        assert!(n > 0, "the client closed before sending a request head");
        raw.extend_from_slice(&buf[..n]);
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let length = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|v| v.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    while raw.len() < head_end + length {
        let n = stream.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
    }
    stream.write_all(response).unwrap();
    let end = raw.len().min(head_end + length);
    Captured {
        head,
        body: raw[head_end..end].to_vec(),
    }
}

fn accept_within(listener: &TcpListener, patience: Duration) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + patience;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("no request arrived: {e}"),
        }
    }
}

fn ok() -> Vec<u8> {
    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec()
}

fn post(url: String, body_type: BodyType) -> SavedRequest {
    let mut req = SavedRequest::new_in(String::new(), "test".to_owned());
    req.method = HttpMethod::Post;
    req.url = url;
    req.body_type = body_type;
    req
}

fn field(key: &str, value: &str) -> FormField {
    FormField {
        id: key.to_owned(),
        key: key.to_owned(),
        value: value.to_owned(),
        field_type: FormFieldType::Text,
        enabled: true,
        file_name: None,
        file_data: None,
        file_path: None,
        file_size: None,
        mime_type: None,
    }
}

fn file(key: &str, name: &str, bytes: &[u8], mime: &str) -> FormField {
    FormField {
        field_type: FormFieldType::File,
        file_name: Some(name.to_owned()),
        file_data: Some(general_purpose::STANDARD.encode(bytes)),
        file_path: None,
        file_size: None,
        mime_type: Some(mime.to_owned()),
        ..field(key, "")
    }
}

async fn send(req: &SavedRequest) -> HttpResponse {
    let transport = ReqwestTransport::new(build_client_with(&TlsOptions::default()).unwrap());
    let options = SendOptions {
        timeout: Duration::from_secs(5),
        ..SendOptions::default()
    };
    HttpResponse::from(
        Runner::new(transport, options)
            .execute(req.resolve(None))
            .await,
    )
}

/// Sends `req` and asserts it went through, before anyone joins the server.
async fn send_to_test_server(req: &SavedRequest) -> HttpResponse {
    let response = send(req).await;
    assert_eq!(response.error, None);
    response
}

fn redirect(status: &str, location: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .into_bytes()
}

/// A GET carrying a bearer token and an API key row.
fn credentialed(url: String) -> SavedRequest {
    let mut req = post(url, BodyType::None);
    req.method = HttpMethod::Get;
    req.auth_type = AuthType::Bearer;
    "secret".clone_into(&mut req.bearer_token);
    req.headers = vec![KeyValue {
        id: "1".to_owned(),
        key: "X-Api-Key".to_owned(),
        value: "k".to_owned(),
        enabled: true,
    }];
    req
}

#[tokio::test]
async fn a_redirect_to_another_host_carries_none_of_the_request_s_headers() {
    let (landing, landed) = serve_once(ok());
    let (start, first) = serve_once(redirect("302 Found", &format!("{landing}/landing")));

    let response = send_to_test_server(&credentialed(start)).await;

    let first = first.join().unwrap();
    assert_eq!(first.header("x-api-key"), ["k"]);
    assert_eq!(first.header("authorization"), ["Bearer secret"]);
    let landed = landed.join().unwrap();
    assert!(landed.head.starts_with("GET /landing "), "{}", landed.head);
    assert!(landed.header("x-api-key").is_empty(), "{}", landed.head);
    assert!(landed.header("authorization").is_empty(), "{}", landed.head);
    assert_eq!(response.status, 200);
    assert_eq!(
        response.redirects,
        [Redirect {
            status: 302,
            to: format!("{landing}/landing")
        }]
    );
}

#[tokio::test]
async fn a_redirect_loop_stops_after_five_hops_keeping_same_origin_headers() {
    // Bruno's default maxRedirects is 5.
    let (url, server) = serve(vec![redirect("301 Moved Permanently", "/again"); 6]);

    let response = send(&credentialed(url)).await;

    assert_eq!(
        response.error.as_deref(),
        Some("Too many redirects (more than 5)")
    );
    let hops = server.join().unwrap();
    assert_eq!(
        hops[5].header("x-api-key"),
        ["k"],
        "the same origin keeps its headers"
    );
}

#[tokio::test]
async fn multipart_carries_text_and_file_parts() {
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/upload"), BodyType::FormData);
    req.form_data_fields = vec![
        field("name", "nyawit"),
        file("avatar", "avatar.png", b"fake png bytes", "image/png"),
    ];

    send_to_test_server(&req).await;
    let wire = server.join().unwrap();
    assert!(wire.header("content-type")[0].starts_with("multipart/form-data; boundary="));
    let body = wire.body_text();
    assert!(body.contains("name=\"name\"\r\n\r\nnyawit\r\n"), "{body}");
    assert!(body.contains("filename=\"avatar.png\""), "{body}");
    assert!(
        body.contains("Content-Type: image/png\r\n\r\nfake png bytes"),
        "{body}"
    );
}

#[tokio::test]
async fn a_multipart_content_type_row_gives_way_to_the_form_s_own() {
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/upload"), BodyType::FormData);
    req.headers = vec![
        param("content-type", "Multipart/Form-Data"),
        param("X-Tag", "kept"),
    ];
    req.form_data_fields = vec![file("avatar", "avatar.png", b"png", "image/png")];

    send_to_test_server(&req).await;
    let wire = server.join().unwrap();
    let types = wire.header("content-type");
    assert_eq!(types.len(), 1, "{}", wire.head);
    assert!(types[0].starts_with("multipart/form-data; boundary="));
    assert_eq!(wire.header("x-tag"), ["kept"]);
}

#[tokio::test]
async fn file_parts_keep_their_mime_type() {
    const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/upload"), BodyType::FormData);
    req.form_data_fields = vec![file("report", "report.xlsx", b"fake xlsx bytes", XLSX)];

    send_to_test_server(&req).await;
    let body = server.join().unwrap().body_text();
    assert!(body.contains(&format!("Content-Type: {XLSX}")), "{body}");
}

#[tokio::test]
async fn text_only_form_data_is_still_multipart() {
    // Postman's form-data is multipart even with no file rows; the
    // urlencoded encoding is its own body type.
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/login"), BodyType::FormData);
    req.form_data_fields = vec![field("conta", "sync_dep_1"), field("modulo", "SYNC")];

    send_to_test_server(&req).await;
    let wire = server.join().unwrap();
    assert!(wire.header("content-type")[0].starts_with("multipart/form-data; boundary="));
    let body = wire.body_text();
    assert!(
        body.contains("name=\"conta\"\r\n\r\nsync_dep_1\r\n"),
        "{body}"
    );
    assert!(body.contains("name=\"modulo\"\r\n\r\nSYNC\r\n"), "{body}");
}

#[tokio::test]
async fn multipart_mixes_text_and_several_files_and_skips_unchecked() {
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/booking"), BodyType::FormData);
    let mut off = field("promo", "SAWIT10");
    off.enabled = false;
    req.form_data_fields = vec![
        field("name", "Ringga"),
        off,
        file("photo", "sawit.jpg", b"jpeg-bytes", "image/jpeg"),
        file("receipt", "receipt.pdf", b"pdf-bytes", "application/pdf"),
    ];

    send_to_test_server(&req).await;
    let wire = server.join().unwrap();
    assert!(wire.header("content-type")[0].starts_with("multipart/form-data; boundary="));
    let body = wire.body_text();
    assert!(body.contains("name=\"name\"\r\n\r\nRingga\r\n"), "{body}");
    assert!(
        body.contains("filename=\"sawit.jpg\"") && body.contains("jpeg-bytes"),
        "{body}"
    );
    assert!(
        body.contains("filename=\"receipt.pdf\"") && body.contains("pdf-bytes"),
        "{body}"
    );
    assert!(!body.contains("SAWIT10"), "unchecked row not sent: {body}");
}

#[tokio::test]
async fn urlencoded_bodies_are_urlencoded_and_skip_unchecked() {
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/login"), BodyType::UrlEncoded);
    let mut off = field("promo", "SAWIT10");
    off.enabled = false;
    req.form_data_fields = vec![field("conta", "sync_dep_1"), off, field("modulo", "SYNC")];

    send_to_test_server(&req).await;
    let wire = server.join().unwrap();
    assert_eq!(
        wire.header("content-type"),
        ["application/x-www-form-urlencoded"]
    );
    assert_eq!(wire.body_text(), "conta=sync_dep_1&modulo=SYNC");
}

#[tokio::test]
async fn raw_json_comments_are_stripped_before_sending() {
    let (url, server) = serve_once(ok());
    let mut req = post(url, BodyType::Raw(RawBodyType::Json));
    req.body =
        "{\n  // the promo\n  \"code\": \"SAWIT//10\", /* note */ \"url\": \"https://x/y\"\n}"
            .to_owned();

    send_to_test_server(&req).await;
    let wire = server.join().unwrap();
    assert_eq!(wire.header("content-type"), ["application/json"]);
    let body = wire.body_text();
    assert!(!body.contains("the promo"), "{body}");
    assert!(!body.contains("note"), "{body}");
    assert!(body.contains("\"SAWIT//10\""), "string kept whole: {body}");
    assert!(
        body.contains("\"https://x/y\""),
        "string kept whole: {body}"
    );
    let parsed: serde_json::Value = serde_json::from_str(&body).expect("valid JSON on the wire");
    assert_eq!(parsed["code"], "SAWIT//10");
}

#[tokio::test]
async fn raw_kinds_carry_their_content_type() {
    for (kind, content_type, body) in [
        (RawBodyType::Xml, "application/xml", "<booking/>"),
        (RawBodyType::Html, "text/html", "<p>hi</p>"),
        (
            RawBodyType::JavaScript,
            "application/javascript",
            "console.log(1)",
        ),
    ] {
        let (url, server) = serve_once(ok());
        let mut req = post(url, BodyType::Raw(kind));
        req.body = body.to_owned();
        send_to_test_server(&req).await;
        let wire = server.join().unwrap();
        assert_eq!(wire.header("content-type"), [content_type]);
        assert_eq!(wire.body_text(), body);
    }
}

#[tokio::test]
async fn text_bodies_are_sent_as_plain_text() {
    let (url, server) = serve_once(ok());
    let mut req = post(url, BodyType::Raw(RawBodyType::Text));
    req.body = "hello".to_owned();

    send_to_test_server(&req).await;
    let wire = server.join().unwrap();
    assert_eq!(wire.header("content-type"), ["text/plain"]);
    assert_eq!(wire.body_text(), "hello");
}

fn param(key: &str, value: &str) -> KeyValue {
    KeyValue {
        id: key.to_owned(),
        key: key.to_owned(),
        value: value.to_owned(),
        enabled: true,
    }
}

#[tokio::test]
async fn a_bare_flag_is_sent_without_an_equals_sign() {
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/a?stale=1#top"), BodyType::None);
    req.method = HttpMethod::Get;
    req.params = vec![param("debug", ""), param("", "v"), param("q", "a b")];
    req.auth_type = AuthType::ApiKey;
    "key".clone_into(&mut req.api_key_name);
    "k 1".clone_into(&mut req.api_key_value);
    req.api_key_location = ApiKeyLocation::Query;

    send_to_test_server(&req).await;
    assert_eq!(
        server.join().unwrap().target(),
        "/a?debug&=v&q=a%20b&key=k%201"
    );
}

#[tokio::test]
async fn params_are_sent_as_the_url_bar_writes_them() {
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/search"), BodyType::None);
    req.method = HttpMethod::Get;
    req.params = vec![
        param("q", "a b+c"),
        param("tag", "x&y=z#1"),
        param("note", "tab\there\n"),
    ];
    let shown = req.resolve(None).full_url();

    send_to_test_server(&req).await;
    let target = server.join().unwrap().target().to_owned();
    assert_eq!(
        target,
        "/search?q=a%20b%2Bc&tag=x%26y%3Dz%231&note=tab%09here%0A"
    );
    assert!(shown.ends_with(&target), "{shown} vs {target}");
}

#[tokio::test]
async fn a_url_without_params_gets_no_trailing_question_mark() {
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/plain"), BodyType::None);
    req.method = HttpMethod::Get;

    send_to_test_server(&req).await;
    assert_eq!(server.join().unwrap().target(), "/plain");
}

#[tokio::test]
async fn the_url_s_own_query_is_sent_as_written() {
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/a?x=1&flag#top"), BodyType::None);
    req.method = HttpMethod::Get;

    send_to_test_server(&req).await;
    assert_eq!(server.join().unwrap().target(), "/a?x=1&flag");
}

#[tokio::test]
async fn repeated_header_rows_are_all_sent() {
    let (url, server) = serve_once(ok());
    let mut req = post(url, BodyType::None);
    req.headers = ["a", "b"]
        .iter()
        .map(|v| KeyValue {
            id: (*v).to_owned(),
            key: "X-Tag".to_owned(),
            value: (*v).to_owned(),
            enabled: true,
        })
        .collect();

    send_to_test_server(&req).await;
    assert_eq!(server.join().unwrap().header("x-tag"), ["a", "b"]);
}

#[tokio::test]
async fn gzip_responses_are_decoded() {
    // gzip of `{"hello":"world"}`.
    const GZIPPED: [u8; 37] = [
        31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 171, 86, 202, 72, 205, 201, 201, 87, 178, 82, 42, 207,
        47, 202, 73, 81, 170, 5, 0, 209, 65, 9, 216, 17, 0, 0, 0,
    ];
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        GZIPPED.len()
    )
    .into_bytes();
    response.extend_from_slice(&GZIPPED);
    let (url, server) = serve_once(response);
    let mut req = post(url, BodyType::None);
    req.method = HttpMethod::Get;
    req.headers = vec![KeyValue {
        id: "1".to_owned(),
        key: "Accept-Encoding".to_owned(),
        value: "gzip, deflate, br, zstd".to_owned(),
        enabled: true,
    }];

    let response = send_to_test_server(&req).await;
    let wire = server.join().unwrap();
    assert_eq!(wire.header("accept-encoding"), ["gzip, deflate, br, zstd"]);
    assert_eq!(response.body, r#"{"hello":"world"}"#);
    assert_eq!(response.body_size, 17);
    assert_eq!(response.headers["content-encoding"], "gzip");
    assert_eq!(response.headers["content-length"], "37");
}

#[tokio::test]
async fn every_decoded_encoding_is_asked_for_by_default() {
    let (url, server) = serve_once(ok());
    let mut req = post(url, BodyType::None);
    req.method = HttpMethod::Get;

    send_to_test_server(&req).await;
    assert_eq!(
        server.join().unwrap().header("accept-encoding"),
        ["zstd,gzip,deflate,br"]
    );
}

#[tokio::test]
async fn binary_bodies_are_kept_as_bytes() {
    let mut response =
        b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 4\r\nConnection: close\r\n\r\n"
            .to_vec();
    response.extend_from_slice(&[0x89, b'P', 0xff, 0x00]);
    let (url, server) = serve_once(response);
    let mut req = post(url, BodyType::None);
    req.method = HttpMethod::Get;

    let response = send_to_test_server(&req).await;
    server.join().unwrap();
    assert!(response.is_binary);
    assert!(response.body.is_empty());
    assert_eq!(response.body_size, 4);
    assert_eq!(
        response.binary_data.as_deref(),
        Some(&[0x89, b'P', 0xff, 0x00][..])
    );
    assert_eq!(response.headers["content-type"], "image/png");
}

fn ok_saying(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// With `HTTP_PROXY` set, requests go through the proxy, except to the
/// user's own machine: a proxy can't reach it, and browsers never send
/// loopback through one. The environment is set for a child run of this
/// test only, so no other test sees it.
#[tokio::test]
async fn loopback_skips_the_environment_s_proxy_and_other_hosts_use_it() {
    const CHILD: &str = "NYAWIT_TEST_PROXY_CHILD";
    let get = |url: String| {
        let mut req = post(url, BodyType::None);
        req.method = HttpMethod::Get;
        req
    };
    if std::env::var_os(CHILD).is_some() {
        let (direct, server) = serve_once(ok_saying("direct"));
        let response = send(&get(format!("{direct}/local"))).await;
        assert_eq!(response.body, "direct", "{:?}", response.error);
        server.join().unwrap();
        let response = send(&get("http://proxied.invalid/remote".to_owned())).await;
        assert_eq!(response.body, "via proxy", "{:?}", response.error);
        return;
    }
    let (proxy, proxied) = serve_once(ok_saying("via proxy"));
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    for name in [
        "NO_PROXY",
        "no_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "REQUEST_METHOD",
    ] {
        child.env_remove(name);
    }
    child
        .args([
            "loopback_skips_the_environment_s_proxy_and_other_hosts_use_it",
            "--exact",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("HTTP_PROXY", &proxy);
    let output = child.output().unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{report}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        report.contains("1 passed"),
        "the child ran no test: {report}"
    );
    assert_eq!(
        proxied.join().unwrap().target(),
        "http://proxied.invalid/remote"
    );
}

#[tokio::test]
async fn follow_redirects_off_returns_the_redirect_itself() {
    let (url, server) = serve_once(redirect("302 Found", "/elsewhere"));
    let mut req = credentialed(url);
    req.network.follow_redirects = false;
    let response = send_to_test_server(&req).await;
    assert_eq!(response.status, 302);
    assert!(response.redirects.is_empty());
    server.join().unwrap();
}

#[tokio::test]
async fn max_redirects_is_per_request() {
    let (url, server) = serve(vec![redirect("301 Moved Permanently", "/again"); 3]);
    let mut req = credentialed(url);
    req.network.max_redirects = 2;
    let response = send(&req).await;
    assert_eq!(
        response.error.as_deref(),
        Some("Too many redirects (more than 2)")
    );
    assert_eq!(server.join().unwrap().len(), 3);
}

#[tokio::test]
async fn encode_url_off_sends_the_query_as_typed() {
    let (url, server) = serve_once(ok());
    let mut req = post(format!("{url}/search"), BodyType::None);
    req.method = HttpMethod::Get;
    req.params = vec![KeyValue {
        id: "1".into(),
        key: "q".into(),
        value: "a+b%20c".into(),
        enabled: true,
    }];
    req.network.encode_url = false;
    send_to_test_server(&req).await;
    let wire = server.join().unwrap();
    assert_eq!(wire.target(), "/search?q=a+b%20c");
}

#[tokio::test]
async fn cookies_persist_in_the_shared_jar_across_clients() {
    let dir = std::env::temp_dir().join(format!("nyawit-jar-test-{}", std::process::id()));
    let path = dir.join("cookies.json");
    let _ = std::fs::remove_dir_all(&dir);
    let jar = SharedCookieJar::load(path.clone());
    let set = b"HTTP/1.1 200 OK\r\nSet-Cookie: session=abc; Path=/; HttpOnly\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".to_vec();
    let (url, server) = serve(vec![set, ok()]);
    let send_with = |jar: SharedCookieJar, url: String| async move {
        let client = build_client_with_jar(&TlsOptions::default(), jar.clone()).unwrap();
        let transport = ReqwestTransport::with_network(client, TlsOptions::default(), jar);
        let mut req = post(url, BodyType::None);
        req.method = HttpMethod::Get;
        Runner::new(transport, SendOptions::default())
            .execute(req.resolve(None))
            .await
    };
    send_with(jar, format!("{url}/login")).await;
    // A fresh jar loaded from disk (an app restart) still sends it.
    let reloaded = SharedCookieJar::load(path.clone());
    assert_eq!(reloaded.snapshot().cookies.len(), 1);
    assert_eq!(reloaded.snapshot().cookies[0].name, "session");
    send_with(reloaded, format!("{url}/me")).await;
    let hops = server.join().unwrap();
    assert!(hops[0].header("cookie").is_empty(), "{}", hops[0].head);
    assert_eq!(hops[1].header("cookie"), ["session=abc"]);
    let _ = std::fs::remove_dir_all(&dir);
}
#[tokio::test]
async fn a_custom_method_and_binary_body_go_over_the_wire_verbatim() {
    let (url, captured) = serve_once(ok());
    let mut req = post(url, BodyType::Binary);
    req.method = "PROPFIND".parse().unwrap();
    req.binary_body = nyawit_core::domain::request::BinaryBody {
        file_name: Some("blob.bin".into()),
        data: Some(general_purpose::STANDARD.encode([0u8, 159, 146, 150, 255])),
        mime_type: Some("application/x-blob".into()),
    };
    send_to_test_server(&req).await;
    let captured = captured.join().unwrap();
    assert!(
        captured.head.starts_with("PROPFIND / HTTP/1.1"),
        "{}",
        captured.head
    );
    assert_eq!(captured.header("content-type"), ["application/x-blob"]);
    assert_eq!(captured.body, [0u8, 159, 146, 150, 255]);
}

#[tokio::test]
async fn a_binary_body_without_a_picked_file_fails_before_sending() {
    let mut req = post("http://127.0.0.1:1/".into(), BodyType::Binary);
    req.binary_body.file_name = Some("catalog.pdf".into());
    let response = send(&req).await;
    let error = response.error.expect("no file picked is an error");
    assert!(error.contains("catalog.pdf"), "{error}");
    assert!(error.contains("pick a file"), "{error}");
}
