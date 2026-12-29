//! HTTP endpoints: every common method, echo helpers, status/delay, canned
//! response bodies, headers/cookies, redirects, auth checks and multipart.

use std::{io::Write, time::Duration};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Version, header},
    response::{IntoResponse, Json, Response},
    routing::{any, get, post},
};
use flate2::{Compression, write::GzEncoder};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::data::{ResponseSpec, Shared, apply_headers};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/echo", any(echo))
        .route("/echo/headers", get(echo_headers))
        .route("/echo/body", post(echo_body))
        .route(
            "/methods",
            get(method_ok)
                .post(method_ok)
                .put(method_ok)
                .patch(method_ok)
                .delete(method_ok)
                .head(method_ok)
                .options(method_ok)
                .trace(method_ok),
        )
        .route("/status", get(status_default))
        .route("/status/{code}", any(status))
        .route("/delay", get(delay_query))
        .route("/delay/{ms}", get(delay))
        .route("/delay/{ms}/status/{code}", get(delay_status))
        .route("/response/{kind}", get(response_kind))
        .route("/response/large/{bytes}", get(response_large))
        .route("/large", get(large_query))
        .route("/gzip", get(gzip_response))
        .route("/headers", get(custom_headers))
        .route("/cookies", get(cookies))
        .route("/redirect", get(redirect_query))
        .route("/redirect/{code}", get(redirect))
        .route("/auth/{scheme}", any(auth))
        .route("/upload", post(upload))
        .route("/multipart", post(upload))
        .route("/error/invalid-json", get(invalid_json))
        .route("/error/panic", get(panic_handler))
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
}

fn headers_to_json(headers: &HeaderMap) -> Value {
    let mut map = Map::new();
    for (name, value) in headers.iter() {
        let entry = map
            .entry(name.as_str())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(values) = entry.as_array_mut() {
            values.push(Value::String(
                value.to_str().unwrap_or("<binary>").to_owned(),
            ));
        }
    }
    Value::Object(map)
}

fn version_str(version: Version) -> &'static str {
    match version {
        Version::HTTP_09 => "HTTP/0.9",
        Version::HTTP_10 => "HTTP/1.0",
        Version::HTTP_11 => "HTTP/1.1",
        Version::HTTP_2 => "HTTP/2.0",
        Version::HTTP_3 => "HTTP/3.0",
        _ => "unknown",
    }
}

async fn echo(State(data): State<Shared>, req: Request) -> impl IntoResponse {
    let method = req.method().to_string();
    let version = version_str(req.version());
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or_default().to_owned();
    let uri = req.uri().to_string();
    let headers = headers_to_json(req.headers());

    let (_, body) = req.into_parts();
    let bytes = to_bytes(body, data.limits.max_body_bytes)
        .await
        .unwrap_or_default();
    let body_text = String::from_utf8_lossy(&bytes).into_owned();

    Json(json!({
        "method": method,
        "path": path,
        "query": query,
        "uri": uri,
        "version": version,
        "headers": headers,
        "body": body_text,
        "body_size": bytes.len(),
    }))
}

async fn echo_headers(headers: HeaderMap) -> impl IntoResponse {
    Json(headers_to_json(&headers))
}

async fn echo_body(State(data): State<Shared>, req: Request) -> Response {
    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_owned();

    let (_, body) = req.into_parts();
    let bytes = to_bytes(body, data.limits.max_body_bytes)
        .await
        .unwrap_or_default();

    let mut response = Response::new(Body::from(bytes));
    let header_value = HeaderValue::from_str(&content_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, header_value);
    response
}

async fn method_ok(State(_data): State<Shared>, method: Method) -> impl IntoResponse {
    Json(json!({"ok": true, "method": method.as_str()}))
}

async fn status_default(State(data): State<Shared>, req: Request) -> Response {
    status_response(&data, data.status.default_code, req).await
}

async fn status(State(data): State<Shared>, Path(code): Path<u16>, req: Request) -> Response {
    status_response(&data, code, req).await
}

async fn status_response(data: &Shared, code: u16, req: Request) -> Response {
    let status = StatusCode::from_u16(code).unwrap_or(StatusCode::OK);
    let reason = status.canonical_reason().unwrap_or("Unknown");
    let message = data
        .status
        .message_template
        .replace("{code}", &code.to_string())
        .replace("{reason}", reason);

    let mut body = json!({
        "code": status.as_u16(),
        "reason": reason,
        "message": message,
    });

    if data.status.echo_body {
        let (_, incoming) = req.into_parts();
        let bytes = to_bytes(incoming, data.limits.max_body_bytes)
            .await
            .unwrap_or_default();
        body["request_body"] = json!(String::from_utf8_lossy(&bytes));
    }

    (status, Json(body)).into_response()
}

async fn delay(State(data): State<Shared>, Path(ms): Path<u64>) -> impl IntoResponse {
    let ms = ms.min(data.limits.max_delay_ms);
    tokio::time::sleep(Duration::from_millis(ms)).await;
    Json(json!({"delayed_ms": ms, "message": "done"}))
}

async fn delay_status(
    State(data): State<Shared>,
    Path((ms, code)): Path<(u64, u16)>,
) -> impl IntoResponse {
    let ms = ms.min(data.limits.max_delay_ms);
    tokio::time::sleep(Duration::from_millis(ms)).await;
    let status = StatusCode::from_u16(code).unwrap_or(StatusCode::OK);
    (
        status,
        Json(json!({"delayed_ms": ms, "code": status.as_u16()})),
    )
}

#[derive(Deserialize)]
struct DelayQuery {
    ms: Option<u64>,
}

async fn delay_query(
    State(data): State<Shared>,
    Query(query): Query<DelayQuery>,
) -> impl IntoResponse {
    let requested = query.ms.unwrap_or(data.compat.delay_default_ms);
    let ms = requested.min(data.compat.delay_max_ms);
    tokio::time::sleep(Duration::from_millis(ms)).await;
    Json(json!({"delayed_ms": ms}))
}

#[derive(Deserialize)]
struct RedirectQuery {
    to: Option<String>,
    code: Option<u16>,
}

async fn redirect_query(
    State(data): State<Shared>,
    Query(query): Query<RedirectQuery>,
) -> impl IntoResponse {
    let code = query.code.unwrap_or(data.compat.redirect_default_code);
    let code = if matches!(code, 301 | 302 | 303 | 307 | 308) {
        code
    } else {
        data.compat.redirect_default_code
    };
    let status = StatusCode::from_u16(code).unwrap_or(StatusCode::FOUND);
    let target = query
        .to
        .unwrap_or_else(|| data.compat.redirect_default_to.clone());
    let location =
        HeaderValue::from_str(&target).unwrap_or_else(|_| HeaderValue::from_static("/api/hello"));
    (status, [(header::LOCATION, location)])
}

#[derive(Deserialize)]
struct LargeQuery {
    bytes: Option<usize>,
}

async fn large_query(
    State(data): State<Shared>,
    Query(query): Query<LargeQuery>,
) -> impl IntoResponse {
    let bytes = query
        .bytes
        .unwrap_or(data.compat.large_default_bytes)
        .min(data.compat.large_max_bytes);
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        Body::from("x".repeat(bytes)),
    )
}

async fn gzip_response(State(data): State<Shared>) -> impl IntoResponse {
    let raw = serde_json::to_vec(&data.compat.gzip_body).unwrap_or_default();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    let _ = encoder.write_all(&raw);
    let compressed = encoder.finish().unwrap_or_default();

    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (header::CONTENT_ENCODING, HeaderValue::from_static("gzip")),
        ],
        Body::from(compressed),
    )
}

async fn response_kind(State(data): State<Shared>, Path(kind): Path<String>) -> Response {
    let spec: &ResponseSpec = match kind.as_str() {
        "json" => &data.responses.json,
        "text" => &data.responses.text,
        "html" => &data.responses.html,
        "xml" => &data.responses.xml,
        "unicode" => &data.responses.unicode,
        "binary" => &data.responses.binary,
        "empty" => &data.responses.empty,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"error": "unknown response kind", "kind": kind})),
            )
                .into_response();
        }
    };
    spec_response(spec)
}

fn spec_response(spec: &ResponseSpec) -> Response {
    let status = StatusCode::from_u16(spec.status.unwrap_or(200)).unwrap_or(StatusCode::OK);

    let mut headers = HeaderMap::new();
    apply_headers(&mut headers, &spec.headers);
    if !headers.contains_key(header::CONTENT_TYPE) {
        if let Some(content_type) = &spec.content_type {
            if let Ok(value) = HeaderValue::from_str(content_type) {
                headers.insert(header::CONTENT_TYPE, value);
            }
        }
    }

    let body = if let Some(text) = &spec.body_text {
        Body::from(text.clone())
    } else if let Some(bytes) = &spec.body_bytes {
        Body::from(bytes.clone())
    } else if let Some(value) = &spec.body {
        Body::from(serde_json::to_vec(value).unwrap_or_default())
    } else {
        Body::empty()
    };

    (status, headers, body).into_response()
}

async fn response_large(State(data): State<Shared>, Path(bytes): Path<usize>) -> impl IntoResponse {
    let bytes = bytes.min(data.limits.max_large_bytes);
    let pattern = b"nyawit-servertest-0123456789";
    let payload: Vec<u8> = (0..bytes).map(|i| pattern[i % pattern.len()]).collect();

    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        )],
        Body::from(payload),
    )
}

async fn custom_headers(State(data): State<Shared>) -> impl IntoResponse {
    let mut headers = HeaderMap::new();
    apply_headers(&mut headers, &data.headers.headers);
    for cookie in &data.headers.cookies {
        if let Ok(value) = HeaderValue::from_str(cookie) {
            headers.append(header::SET_COOKIE, value);
        }
    }
    let count = headers.len();
    (headers, Json(json!({"ok": true, "header_count": count})))
}

async fn cookies(State(data): State<Shared>) -> impl IntoResponse {
    let mut headers = HeaderMap::new();
    for cookie in &data.headers.cookies {
        if let Ok(value) = HeaderValue::from_str(cookie) {
            headers.append(header::SET_COOKIE, value);
        }
    }
    let count = headers.get_all(header::SET_COOKIE).iter().count();
    (headers, Json(json!({"ok": true, "cookie_count": count})))
}

async fn redirect(State(data): State<Shared>, Path(code): Path<u16>) -> impl IntoResponse {
    let code = if matches!(code, 301 | 302 | 303 | 307 | 308) {
        code
    } else {
        data.redirects.code
    };
    let status = StatusCode::from_u16(code).unwrap_or(StatusCode::FOUND);
    let location = HeaderValue::from_str(&data.redirects.location)
        .unwrap_or_else(|_| HeaderValue::from_static("/echo"));

    (
        status,
        [(header::LOCATION, location)],
        data.redirects.body.clone(),
    )
}

async fn auth(
    State(data): State<Shared>,
    Path(scheme): Path<String>,
    headers: HeaderMap,
) -> Response {
    let spec = match scheme.as_str() {
        "bearer" => &data.auth.bearer,
        "basic" => &data.auth.basic,
        "apikey" => &data.auth.apikey,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({"error": "unknown auth scheme", "scheme": scheme})),
            )
                .into_response();
        }
    };

    let header_name = spec.header.as_deref().unwrap_or("authorization");
    let prefix = spec.prefix.as_deref().unwrap_or("");
    let received = headers
        .get(header_name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let authenticated = received
        .as_deref()
        .is_some_and(|value| prefix.is_empty() || value.starts_with(prefix));

    Json(json!({
        "scheme": scheme,
        "expected": spec.description.clone().unwrap_or_default(),
        "header": header_name,
        "authenticated": authenticated,
        "received": received,
    }))
    .into_response()
}

async fn upload(State(data): State<Shared>, mut multipart: Multipart) -> impl IntoResponse {
    let mut fields = Vec::new();

    while let Some(field) = multipart.next_field().await.ok().flatten() {
        let name = field.name().map(str::to_owned);
        let filename = field.file_name().map(str::to_owned);
        let content_type = field.content_type().map(str::to_owned);
        let bytes = field.bytes().await.unwrap_or_default();
        let truncated = bytes.len() > data.limits.max_body_bytes;

        fields.push(json!({
            "name": name,
            "filename": filename,
            "content_type": content_type,
            "size": bytes.len(),
            "preview": String::from_utf8_lossy(&bytes[..bytes.len().min(512)]),
            "truncated": truncated,
        }));
    }

    Json(json!({"field_count": fields.len(), "fields": fields}))
}

async fn invalid_json(State(data): State<Shared>) -> Response {
    spec_response(&data.responses.invalid_json)
}

async fn panic_handler() -> Response {
    panic!("simulated server panic — use only for testing 500 handling")
}
