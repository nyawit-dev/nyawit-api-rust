//! Endpoints from the original `test-server`: auth demos, an OAuth2/PKCE
//! provider, in-memory item CRUD and their legacy aliases.

use axum::{
    Router,
    body::to_bytes,
    extract::{Form, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Json, Response},
    routing::{any, get, post},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::data::{
    AccessToken, Data, Item, OAuthCode, RefreshToken, RuntimeState, Shared, lock, now_millis, token,
};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/hello", get(hello))
        .route("/api/echo", any(api_echo))
        .route("/api/protected", get(protected))
        .route("/api/me", get(me))
        .route("/api/basic", get(basic_auth))
        .route("/api/apikey", get(apikey_auth))
        .route("/api/items", get(list_items).post(create_item))
        .route(
            "/api/items/{id}",
            get(get_item)
                .put(update_item)
                .patch(update_item)
                .delete(delete_item),
        )
        .route("/oauth/authorize", get(oauth_authorize))
        .route("/oauth/token", post(oauth_token))
}

fn problem(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({"error": error}))).into_response()
}

fn problem_with(status: StatusCode, error: &str, details: Value) -> Response {
    (status, Json(json!({"error": error, "details": details}))).into_response()
}

fn bearer_of(headers: &HeaderMap) -> Option<&str> {
    let value = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())?;
    if value.to_ascii_lowercase().starts_with("bearer ") {
        Some(value[7..].trim())
    } else {
        None
    }
}

#[derive(Deserialize)]
struct HelloQuery {
    name: Option<String>,
}

async fn hello(State(data): State<Shared>, Query(query): Query<HelloQuery>) -> impl IntoResponse {
    let name = query
        .name
        .unwrap_or_else(|| data.compat.default_name.clone());
    let message = data.compat.hello_template.replace("{name}", &name);
    Json(json!({"message": message}))
}

async fn api_echo(State(data): State<Shared>, req: Request) -> impl IntoResponse {
    let method = req.method().to_string();
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("localhost")
        .to_owned();
    let url = format!("http://{host}{}", req.uri());
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or_default().to_owned();

    let mut query_map = Map::new();
    for (key, value) in form_urlencoded::parse(query.as_bytes()) {
        query_map.insert(key.into_owned(), Value::String(value.into_owned()));
    }

    let mut header_map = Map::new();
    for (name, value) in req.headers() {
        header_map.insert(
            name.as_str().to_owned(),
            json!(value.to_str().unwrap_or("<binary>")),
        );
    }

    let (_, body) = req.into_parts();
    let bytes = to_bytes(body, data.limits.max_body_bytes)
        .await
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let body_value = if text.is_empty() && data.compat.echo_null_empty_body {
        Value::Null
    } else {
        Value::String(text)
    };

    Json(json!({
        "method": method,
        "url": url,
        "path": path,
        "query": Value::Object(query_map),
        "headers": Value::Object(header_map),
        "body": body_value,
    }))
}

async fn protected(State(data): State<Shared>, headers: HeaderMap) -> Response {
    if let Some(token) = bearer_of(&headers) {
        if token == data.auth_demo.static_bearer {
            return Json(json!({"user": "tester", "via": "static bearer"})).into_response();
        }
        let state = lock(&data);
        if let Some(issued) = state.access_tokens.get(token) {
            if issued.expires_at >= now_millis() {
                return Json(json!({
                    "user": "tester",
                    "via": "oauth2",
                    "client_id": issued.client_id,
                    "scope": issued.scope,
                }))
                .into_response();
            }
        }
    }
    problem_with(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        json!(data.auth_demo.unauthorized_bearer),
    )
}

async fn me(State(data): State<Shared>, headers: HeaderMap) -> Response {
    let Some(token) = bearer_of(&headers) else {
        return problem_with(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            json!(data.auth_demo.unauthorized_me),
        );
    };
    let state = lock(&data);
    match state.access_tokens.get(token) {
        Some(issued) if issued.expires_at >= now_millis() => Json(json!({
            "sub": "tester",
            "client_id": issued.client_id,
            "scope": issued.scope,
        }))
        .into_response(),
        _ => problem_with(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            json!(data.auth_demo.unauthorized_me),
        ),
    }
}

async fn basic_auth(State(data): State<Shared>, headers: HeaderMap) -> Response {
    let header = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let decoded = if header.to_ascii_lowercase().starts_with("basic ") {
        STANDARD
            .decode(&header[6..])
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
    } else {
        None
    };

    if let Some((user, pass)) = decoded.as_deref().and_then(|value| value.split_once(':')) {
        if user == data.auth_demo.basic_user && pass == data.auth_demo.basic_pass {
            return Json(json!({"user": user, "via": "basic"})).into_response();
        }
    }
    problem_with(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        json!(data.auth_demo.unauthorized_basic),
    )
}

#[derive(Deserialize)]
struct ApiKeyQuery {
    api_key: Option<String>,
}

async fn apikey_auth(
    State(data): State<Shared>,
    Query(query): Query<ApiKeyQuery>,
    headers: HeaderMap,
) -> Response {
    let key = query.api_key.or_else(|| {
        headers
            .get("x-api-key")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    });

    if key.as_deref() == Some(data.auth_demo.valid_api_key.as_str()) {
        Json(json!({"ok": true, "via": "api key"})).into_response()
    } else {
        problem_with(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            json!(data.auth_demo.unauthorized_apikey),
        )
    }
}

#[derive(Deserialize)]
struct ItemsQuery {
    offset: Option<i64>,
    limit: Option<usize>,
}

async fn list_items(
    State(data): State<Shared>,
    Query(query): Query<ItemsQuery>,
) -> impl IntoResponse {
    let state = lock(&data);
    let all: Vec<&Item> = state.items.values().collect();
    let total = all.len();
    let offset = query.offset.unwrap_or(0).max(0) as usize;
    let default_limit = if data.items.default_limit == 0 {
        50
    } else {
        data.items.default_limit
    };
    let max_limit = if data.items.max_limit == 0 {
        1000
    } else {
        data.items.max_limit
    };
    let limit = query.limit.unwrap_or(default_limit).clamp(1, max_limit);
    let page: Vec<&Item> = all.into_iter().skip(offset).take(limit).collect();

    Json(json!({
        "total": total,
        "offset": offset,
        "limit": limit,
        "items": page,
    }))
}

async fn json_body(req: Request, limit: usize) -> Result<Value, Response> {
    let (_, body) = req.into_parts();
    let bytes = to_bytes(body, limit).await.unwrap_or_default();
    serde_json::from_slice::<Value>(&bytes)
        .map_err(|_| problem(StatusCode::BAD_REQUEST, "invalid_json"))
}

async fn create_item(State(data): State<Shared>, req: Request) -> Response {
    let value = match json_body(req, data.limits.max_body_bytes).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    let Some(name) = value.get("name").and_then(Value::as_str).map(str::trim) else {
        return problem_with(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_failed",
            json!({"name": "required, non-empty string"}),
        );
    };
    if name.is_empty() {
        return problem_with(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_failed",
            json!({"name": "required, non-empty string"}),
        );
    }
    let price = value.get("price").and_then(Value::as_f64).unwrap_or(0.0);

    let mut state = lock(&data);
    let id = state.next_item_id;
    state.next_item_id += 1;
    let item = Item {
        id,
        name: name.to_owned(),
        price,
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    state.items.insert(id, item.clone());

    let location = HeaderValue::from_str(&format!("/api/items/{id}"))
        .unwrap_or_else(|_| HeaderValue::from_static("/api/items"));
    (
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(item),
    )
        .into_response()
}

async fn get_item(State(data): State<Shared>, Path(id): Path<u64>) -> Response {
    let state = lock(&data);
    match state.items.get(&id) {
        Some(item) => Json(item.clone()).into_response(),
        None => problem_with(StatusCode::NOT_FOUND, "not_found", json!({"id": id})),
    }
}

async fn update_item(State(data): State<Shared>, Path(id): Path<u64>, req: Request) -> Response {
    let value = match json_body(req, data.limits.max_body_bytes).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    let mut state = lock(&data);
    let Some(item) = state.items.get_mut(&id) else {
        return problem_with(StatusCode::NOT_FOUND, "not_found", json!({"id": id}));
    };

    if let Some(name) = value.get("name") {
        match name.as_str().map(str::trim) {
            Some(name) if !name.is_empty() => item.name = name.to_owned(),
            _ => {
                return problem_with(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "validation_failed",
                    json!({"name": "required, non-empty string"}),
                );
            }
        }
    }
    if let Some(price) = value.get("price").and_then(Value::as_f64) {
        item.price = price;
    }
    Json(item.clone()).into_response()
}

async fn delete_item(State(data): State<Shared>, Path(id): Path<u64>) -> Response {
    let mut state = lock(&data);
    if state.items.remove(&id).is_some() {
        StatusCode::NO_CONTENT.into_response()
    } else {
        problem_with(StatusCode::NOT_FOUND, "not_found", json!({"id": id}))
    }
}

#[derive(Deserialize)]
struct AuthorizeQuery {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    state: Option<String>,
    scope: Option<String>,
}

async fn oauth_authorize(
    State(data): State<Shared>,
    Query(query): Query<AuthorizeQuery>,
) -> Response {
    if query.response_type.as_deref() != Some("code") {
        return problem(StatusCode::BAD_REQUEST, "unsupported_response_type");
    }
    let Some(client_id) = query.client_id.clone() else {
        return problem_with(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            json!("client_id is required"),
        );
    };
    let Some(redirect_uri) = query.redirect_uri.clone() else {
        return problem_with(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            json!("redirect_uri is required"),
        );
    };
    if data.oauth.require_pkce
        && (query.code_challenge.is_none()
            || query.code_challenge_method.as_deref() != Some("S256"))
    {
        return problem_with(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            json!("PKCE S256 code_challenge is required"),
        );
    }

    let code = token(&data.oauth.code_prefix);
    let stored = OAuthCode {
        client_id: client_id.clone(),
        redirect_uri: redirect_uri.clone(),
        scope: query.scope.clone().unwrap_or_default(),
        challenge: query.code_challenge.clone().unwrap_or_default(),
        expires_at: now_millis() + u128::from(data.oauth.code_ttl_ms),
    };
    lock(&data).codes.insert(code.clone(), stored);

    let mut serializer = form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("code", &code);
    if let Some(state) = &query.state {
        serializer.append_pair("state", state);
    }
    let separator = if redirect_uri.contains('?') { '&' } else { '?' };
    let location = format!("{redirect_uri}{separator}{}", serializer.finish());

    match HeaderValue::from_str(&location) {
        Ok(value) => (
            StatusCode::FOUND,
            [(header::LOCATION, value)],
            "redirecting with authorization code",
        )
            .into_response(),
        Err(_) => problem_with(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            json!("redirect_uri is not a valid header value"),
        ),
    }
}

#[derive(Deserialize)]
struct TokenForm {
    grant_type: Option<String>,
    code: Option<String>,
    code_verifier: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    refresh_token: Option<String>,
}

fn sha256_base64url(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(text.as_bytes()))
}

fn issue_tokens(state: &mut RuntimeState, config: &Data, client_id: &str, scope: &str) -> Value {
    let access = token(&config.oauth.access_prefix);
    let refresh = token(&config.oauth.refresh_prefix);
    state.access_tokens.insert(
        access.clone(),
        AccessToken {
            client_id: client_id.to_owned(),
            scope: scope.to_owned(),
            expires_at: now_millis() + u128::from(config.oauth.access_ttl_ms),
        },
    );
    state.refresh_tokens.insert(
        refresh.clone(),
        RefreshToken {
            client_id: client_id.to_owned(),
            scope: scope.to_owned(),
        },
    );
    json!({
        "access_token": access,
        "refresh_token": refresh,
        "token_type": "Bearer",
        "expires_in": config.oauth.access_ttl_ms / 1000,
        "scope": scope,
    })
}

async fn oauth_token(State(data): State<Shared>, Form(form): Form<TokenForm>) -> Response {
    match form.grant_type.as_deref() {
        Some("authorization_code") => {
            let code = form.code.unwrap_or_default();
            let verifier = form.code_verifier.unwrap_or_default();
            let client_id = form.client_id.unwrap_or_default();
            let redirect_uri = form.redirect_uri.unwrap_or_default();

            let mut state = lock(&data);
            let Some(stored) = state.codes.remove(&code) else {
                return problem_with(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    json!("code expired or already used"),
                );
            };
            if stored.expires_at < now_millis() {
                return problem_with(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    json!("code expired or already used"),
                );
            }
            if stored.client_id != client_id {
                return problem_with(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    json!("client_id mismatch"),
                );
            }
            if !redirect_uri.is_empty() && stored.redirect_uri != redirect_uri {
                return problem_with(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    json!("redirect_uri mismatch"),
                );
            }
            if data.oauth.require_pkce && sha256_base64url(&verifier) != stored.challenge {
                return problem_with(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    json!("PKCE verifier does not match challenge"),
                );
            }
            Json(issue_tokens(
                &mut state,
                &data.config,
                &client_id,
                &stored.scope,
            ))
            .into_response()
        }
        Some("refresh_token") => {
            let refresh = form.refresh_token.unwrap_or_default();
            let client_id = form.client_id.unwrap_or_default();

            let mut state = lock(&data);
            let Some(stored) = state.refresh_tokens.remove(&refresh) else {
                return problem_with(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    json!("refresh token unknown or rotated away"),
                );
            };
            if stored.client_id != client_id {
                return problem_with(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    json!("client_id mismatch"),
                );
            }
            Json(issue_tokens(
                &mut state,
                &data.config,
                &client_id,
                &stored.scope,
            ))
            .into_response()
        }
        other => problem_with(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            json!(format!("grant_type={}", other.unwrap_or("(missing)"))),
        ),
    }
}
