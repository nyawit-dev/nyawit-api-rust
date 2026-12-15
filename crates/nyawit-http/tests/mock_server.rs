//! End-to-end checks for the mock server: a real HTTP client talks to it
//! over a loopback socket bound to port `0`.

use nyawit_http::mock::{MockHandle, MockResponse, MockRule, MockServer};
use nyawit_http::{TlsOptions, build_client_with};
use reqwest::Client;

fn client() -> Client {
    build_client_with(&TlsOptions::default()).unwrap()
}

/// Starts a mock server with `rules` on a free port. The returned handle
/// owns the serving task: dropping it (or awaiting its shutdown) stops
/// the server.
async fn start(rules: Vec<MockRule>) -> (MockHandle, String) {
    let (server, addr) = MockServer::bind("127.0.0.1:0").await.unwrap();
    let handle = server.with_rules(rules).spawn();
    assert_eq!(handle.addr(), addr);
    (handle, format!("http://{addr}"))
}

#[tokio::test]
async fn an_exact_path_rule_answers_with_its_response() {
    let rule = MockRule::get(
        "/users/1",
        MockResponse::json(200, r#"{"id":1}"#).header("X-Tag", "matched"),
    );
    let (handle, base) = start(vec![rule]).await;

    let response = client()
        .get(format!("{base}/users/1"))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), 200);
    assert_eq!(
        response
            .headers()
            .get("x-tag")
            .and_then(|value| value.to_str().ok()),
        Some("matched")
    );
    assert_eq!(response.text().await.unwrap(), r#"{"id":1}"#);
    handle.shutdown().await;
}

#[tokio::test]
async fn a_query_requirement_falls_through_to_a_prefix_rule() {
    // The second rule is a prefix (trailing `*`); the first matches it too
    // but additionally requires `q=hello`, so it wins only when the query
    // pair is present.
    let rules = vec![
        MockRule::get("/api/*", MockResponse::text(200, "with-query")).query("q", "hello"),
        MockRule::get("/api/*", MockResponse::text(200, "prefix-only")),
    ];
    let (handle, base) = start(rules).await;
    let client = client();

    let response = client
        .get(format!("{base}/api/v1/items"))
        .query(&[("q", "hello"), ("page", "2")])
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "with-query");

    let response = client
        .get(format!("{base}/api/v1/items"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "prefix-only");

    handle.shutdown().await;
}

#[tokio::test]
async fn a_header_requirement_matches_the_name_case_insensitively() {
    let rule = MockRule::get("/secure", MockResponse::text(200, "open"))
        .header("x-custom-token", "s3cret");
    let (handle, base) = start(vec![rule]).await;
    let client = client();

    // Sent under a different case than the rule declares.
    let response = client
        .get(format!("{base}/secure"))
        .header("X-Custom-Token", "s3cret")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "open");

    // The value must match exactly.
    let response = client
        .get(format!("{base}/secure"))
        .header("X-Custom-Token", "wrong")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
    assert_eq!(
        response
            .headers()
            .get("x-mock")
            .and_then(|value| value.to_str().ok()),
        Some("no-rule-matched")
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn no_matching_rule_answers_404_no_rule_matched() {
    let rule = MockRule::get("/exists", MockResponse::text(200, "here"));
    let (handle, base) = start(vec![rule]).await;

    let response = client()
        .get(format!("{base}/missing?x=1"))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), 404);
    assert_eq!(
        response
            .headers()
            .get("x-mock")
            .and_then(|value| value.to_str().ok()),
        Some("no-rule-matched")
    );
    let body = response.text().await.unwrap();
    assert!(body.contains("no rule matched GET /missing?x=1"), "{body}");
    handle.shutdown().await;
}

#[tokio::test]
async fn a_method_mismatch_falls_through_but_any_method_matches_all() {
    let rules = vec![
        MockRule::post("/submit", MockResponse::text(201, "created")),
        MockRule::new("/submit", MockResponse::text(200, "any-method")),
    ];
    let (handle, base) = start(rules).await;
    let client = client();

    // GET skips the POST-only rule and lands on the any-method one.
    let response = client.get(format!("{base}/submit")).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "any-method");

    // POST (with a body, drained by the server) matches the first rule.
    let response = client
        .post(format!("{base}/submit"))
        .body("payload")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    assert_eq!(response.text().await.unwrap(), "created");

    // DELETE reaches the any-method rule as well.
    let response = client
        .delete(format!("{base}/submit"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "any-method");

    handle.shutdown().await;
}

#[tokio::test]
async fn a_method_mismatch_with_no_other_rule_answers_404() {
    let rule = MockRule::post("/submit", MockResponse::text(201, "created"));
    let (handle, base) = start(vec![rule]).await;

    let response = client().get(format!("{base}/submit")).send().await.unwrap();

    assert_eq!(response.status(), 404);
    assert_eq!(
        response
            .headers()
            .get("x-mock")
            .and_then(|value| value.to_str().ok()),
        Some("no-rule-matched")
    );
    handle.shutdown().await;
}

#[tokio::test]
async fn an_empty_connection_does_not_stop_the_server() {
    let rule = MockRule::get("/ping", MockResponse::text(200, "pong"));
    let (handle, base) = start(vec![rule]).await;

    // A peer that connects and hangs up without sending anything gets the
    // server's silent path; the next real request is still answered.
    drop(std::net::TcpStream::connect(handle.addr()).unwrap());

    let response = client().get(format!("{base}/ping")).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "pong");
    handle.shutdown().await;
}
