//! WebSocket, Server-Sent Events and chunked streaming endpoints.

use std::{convert::Infallible, time::Duration};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{
        Path, State,
        ws::{CloseCode, CloseFrame, Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, HeaderValue, header},
    response::{IntoResponse, Response, Sse, sse::Event},
    routing::get,
};
use futures_util::{Stream, StreamExt, stream};
use serde_json::{Map, Value, json};

use crate::data::{Shared, fill_template, text_value};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/ws", get(ws_legacy))
        .route("/events", get(events))
        .route("/ws/echo", get(ws_echo))
        .route("/ws/greeting", get(ws_greeting))
        .route("/ws/count/{n}", get(ws_count))
        .route("/ws/close/{code}", get(ws_close))
        .route("/ws/ping", get(ws_ping))
        .route("/sse", get(sse))
        .route("/sse/infinite", get(sse_infinite))
        .route("/stream/{chunks}/{delay_ms}", get(stream_chunks))
}

async fn ws_legacy(State(data): State<Shared>, ws: WebSocketUpgrade) -> Response {
    let welcome = data.compat.ws_welcome.clone();
    let echo_key = data.compat.ws_echo_key.clone();
    let ping_reply = data.compat.ws_ping_reply.clone();
    ws.on_upgrade(move |socket| legacy_loop(socket, welcome, echo_key, ping_reply))
}

async fn legacy_loop(mut socket: WebSocket, welcome: Value, echo_key: String, ping_reply: String) {
    if socket
        .send(Message::Text(text_value(&welcome).into()))
        .await
        .is_err()
    {
        return;
    }

    while let Some(result) = socket.recv().await {
        let Ok(message) = result else { break };
        let reply = match message {
            Message::Text(text) if text.as_str() == "ping" => ping_reply.clone(),
            Message::Text(text) => {
                let mut map = Map::new();
                map.insert(echo_key.clone(), Value::String(text.as_str().to_owned()));
                Value::Object(map).to_string()
            }
            Message::Binary(bytes) => {
                let mut map = Map::new();
                map.insert(
                    echo_key.clone(),
                    Value::String(String::from_utf8_lossy(&bytes).into_owned()),
                );
                Value::Object(map).to_string()
            }
            Message::Close(_) => break,
            _ => continue,
        };
        if socket.send(Message::Text(reply.into())).await.is_err() {
            break;
        }
    }
}

async fn events(State(data): State<Shared>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let ready = data.compat.events_ready.clone();
    let template = data.compat.events_tick_template.clone();
    let interval_ms = data.compat.events_interval_ms.max(100);

    let stream = stream::unfold(0usize, move |index| {
        let template = template.clone();
        let ready = ready.clone();
        async move {
            let (event, next, wait) = if index == 0 {
                (
                    Event::default().event("ready").data(text_value(&ready)),
                    1,
                    0,
                )
            } else {
                let payload = template
                    .replace("{n}", &index.to_string())
                    .replace("{at}", &chrono::Utc::now().to_rfc3339());
                (
                    Event::default().event("tick").data(payload),
                    index + 1,
                    interval_ms,
                )
            };
            tokio::time::sleep(Duration::from_millis(wait)).await;
            Some((Ok(event), next))
        }
    });

    Sse::new(stream)
}

async fn ws_echo(_state: State<Shared>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(echo_loop)
}

async fn echo_loop(mut socket: WebSocket) {
    while let Some(result) = socket.recv().await {
        match result {
            Ok(Message::Text(text)) => {
                if socket.send(Message::Text(text)).await.is_err() {
                    break;
                }
            }
            Ok(Message::Binary(bytes)) => {
                if socket.send(Message::Binary(bytes)).await.is_err() {
                    break;
                }
            }
            Ok(Message::Ping(payload)) => {
                let reply = json!({"type": "ping", "size": payload.len()}).to_string();
                if socket.send(Message::Text(reply.into())).await.is_err() {
                    break;
                }
            }
            Ok(Message::Pong(_)) | Ok(Message::Close(_)) | Err(_) => break,
        }
    }
}

async fn ws_greeting(State(data): State<Shared>, ws: WebSocketUpgrade) -> Response {
    let greeting = data.websocket.greeting.clone();
    ws.on_upgrade(move |socket| greeting_loop(socket, greeting))
}

async fn greeting_loop(mut socket: WebSocket, greeting: Value) {
    let welcome = text_value(&greeting);
    if socket.send(Message::Text(welcome.into())).await.is_err() {
        return;
    }
    echo_loop(socket).await;
}

async fn ws_count(
    State(data): State<Shared>,
    Path(n): Path<usize>,
    ws: WebSocketUpgrade,
) -> Response {
    let n = n.min(data.limits.max_chunks);
    let messages = data.websocket.messages.clone();
    let delay_ms = data.websocket.message_delay_ms;
    let code = CloseCode::from(data.websocket.close_code);
    let reason = data.websocket.close_reason.clone();

    ws.on_upgrade(move |socket| count_loop(socket, n, messages, delay_ms, code, reason))
}

async fn count_loop(
    mut socket: WebSocket,
    n: usize,
    messages: Vec<Value>,
    delay_ms: u64,
    code: CloseCode,
    reason: String,
) {
    for index in 1..=n {
        let payload = if messages.is_empty() {
            json!({"index": index, "total": n, "message": format!("message {index}")})
        } else {
            messages[(index - 1) % messages.len()].clone()
        };

        if socket
            .send(Message::Text(text_value(&payload).into()))
            .await
            .is_err()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    }

    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

async fn ws_close(
    State(data): State<Shared>,
    Path(code): Path<u16>,
    ws: WebSocketUpgrade,
) -> Response {
    let close_code = CloseCode::from(code);
    let reason = data.websocket.close_reason.clone();
    ws.on_upgrade(move |socket| close_loop(socket, close_code, reason))
}

async fn close_loop(mut socket: WebSocket, code: CloseCode, reason: String) {
    let _ = socket
        .send(Message::Text("server is closing this socket".into()))
        .await;
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

async fn ws_ping(State(data): State<Shared>, ws: WebSocketUpgrade) -> Response {
    let interval_ms = data.websocket.ping_interval_ms.max(50);
    let payload = data.websocket.ping_payload.clone();
    ws.on_upgrade(move |socket| ping_loop(socket, interval_ms, payload))
}

async fn ping_loop(mut socket: WebSocket, interval_ms: u64, payload: String) {
    let mut ticker = tokio::time::interval(Duration::from_millis(interval_ms));
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if socket
                    .send(Message::Ping(Bytes::from(payload.clone())))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            received = socket.recv() => {
                match received {
                    Some(Ok(Message::Text(text))) => {
                        let reply = format!("server received: {text}");
                        if socket.send(Message::Text(reply.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                }
            }
        }
    }
}

async fn sse(State(data): State<Shared>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let events = data.sse.events.clone();
    let interval_ms = data.sse.interval_ms;

    let stream = stream::iter(events).then(move |event| async move {
        tokio::time::sleep(Duration::from_millis(interval_ms)).await;
        let mut builder = Event::default().data(text_value(&event.data));
        if let Some(id) = event.id {
            builder = builder.id(id);
        }
        if let Some(name) = event.event {
            builder = builder.event(name);
        }
        Ok(builder)
    });

    Sse::new(stream)
}

async fn sse_infinite(
    State(data): State<Shared>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let interval_ms = data.sse.infinite_interval_ms.max(50);
    let template = data.sse.infinite_template.clone();

    let stream = stream::unfold(0usize, move |index| {
        let template = template.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(interval_ms)).await;
            let text = fill_template(&template, index, 0);
            let event = Event::default()
                .id(index.to_string())
                .event("tick")
                .data(text);
            Some((Ok(event), index + 1))
        }
    });

    Sse::new(stream)
}

async fn stream_chunks(
    State(data): State<Shared>,
    Path((chunks, delay_ms)): Path<(usize, u64)>,
) -> Response {
    let chunks = chunks.min(data.limits.max_chunks);
    let delay_ms = delay_ms.min(data.stream.max_delay_ms);
    let template = data.stream.chunk_template.clone();

    let stream = stream::iter(0..chunks).then(move |index| {
        let template = template.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            let text = fill_template(&template, index, chunks);
            Ok::<_, Infallible>(Bytes::from(text))
        }
    });

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    (headers, Body::from_stream(stream)).into_response()
}
