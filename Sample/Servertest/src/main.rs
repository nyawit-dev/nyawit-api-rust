//! Servertest — a configurable mock API server used to exercise the nyawit
//! client. All canned response data comes from `data/responses.json`.

mod api;
mod data;
mod http;
mod realtime;

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    extract::State,
    http::{Method, StatusCode, Uri},
    response::{IntoResponse, Json},
    routing::get,
};
use serde_json::json;

use crate::data::{AppState, Data, Shared};

#[tokio::main]
async fn main() {
    let addr = parse_addr();
    let config = Data::load();
    let runtime = data::runtime_from(&config);
    let data = Arc::new(AppState {
        config,
        runtime: Mutex::new(runtime),
    });

    let app = Router::<Shared>::new()
        .route("/", get(index))
        .route("/health", get(health))
        .merge(http::routes())
        .merge(api::routes())
        .merge(realtime::routes())
        .fallback(fallback)
        .with_state(data);

    println!("Servertest listening on http://{addr}");
    println!("Endpoint index: http://{addr}/");

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("could not bind listener");
    axum::serve(listener, app).await.expect("server failed");
}

fn parse_addr() -> SocketAddr {
    let raw = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("SERVERTEST_ADDR").ok())
        .unwrap_or_else(|| "127.0.0.1:3000".to_owned());

    raw.parse::<SocketAddr>()
        .or_else(|_| format!("127.0.0.1:{raw}").parse::<SocketAddr>())
        .expect("address must be PORT or HOST:PORT, e.g. 3000 or 0.0.0.0:3000")
}

async fn index(State(data): State<Shared>) -> impl IntoResponse {
    Json(json!({
        "info": data.info,
        "endpoints": {
            "http": [
                "ANY /echo — echo method, path, query, headers and body",
                "GET /echo/headers — request headers as JSON",
                "POST /echo/body — echo raw body with its content type",
                "ANY /methods — responds to GET/POST/PUT/PATCH/DELETE/HEAD/OPTIONS/TRACE",
                "GET /status, ANY /status/{code} — choose a status code",
                "GET /delay/{ms} — delay before 200",
                "GET /delay/{ms}/status/{code} — delay then choose a status code",
                "GET /response/{json|text|html|xml|unicode|binary|empty} — canned bodies",
                "GET /response/large/{bytes} — large binary payload",
                "GET /headers — custom headers and multiple Set-Cookie",
                "GET /cookies — multiple Set-Cookie only",
                "GET /redirect/{code} — 301/302/303/307/308 redirect",
                "ANY /auth/{bearer|basic|apikey} — check an auth header",
                "POST /upload — multipart form fields and files",
                "GET /error/invalid-json — malformed JSON with a JSON content type",
                "GET /error/panic — simulated 500",
                "GET /delay?ms=100, GET /large?bytes=1000, GET /gzip, GET /redirect?to=&code=",
                "POST /multipart — multipart alias of /upload"
            ],
            "api": [
                "GET /api/hello?name= — greeting from JSON template",
                "ANY /api/echo — old-style echo with url/query/headers as maps",
                "GET /api/protected — static bearer, OAuth2 token or 401",
                "GET /api/me — requires an OAuth2 access token",
                "GET /api/basic — Basic tester:testpass",
                "GET /api/apikey — ?api_key=secret-key or X-Api-Key",
                "GET/POST /api/items, GET/PUT/PATCH/DELETE /api/items/{id} — CRUD",
                "GET /oauth/authorize — PKCE S256 authorization code + redirect",
                "POST /oauth/token — authorization_code / refresh_token grants"
            ],
            "realtime": [
                "WS /ws — legacy welcome + {echo: ...} / pong behaviour",
                "GET /events — legacy SSE: ready event then ticks",
                "WS /ws/echo — echo text and binary frames, answer pings",
                "WS /ws/greeting — send a greeting then echo",
                "WS /ws/count/{n} — send n messages then close",
                "WS /ws/close/{code} — send a message then close with a code",
                "WS /ws/ping — server sends pings, logs pongs",
                "GET /sse — finite Server-Sent Events stream",
                "GET /sse/infinite — endless SSE stream",
                "GET /stream/{chunks}/{delay_ms} — chunked text response"
            ]
        }
    }))
}

async fn health() -> impl IntoResponse {
    Json(json!({"status": "ok", "service": "servertest"}))
}

async fn fallback(uri: Uri, method: Method) -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        Json(json!({
            "error": "not found",
            "method": method.as_str(),
            "path": uri.path(),
        })),
    )
}
