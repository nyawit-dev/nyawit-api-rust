//! GraphQL subscription sessions against a local WebSocket server
//! speaking each dialect.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use nyawit_http::graphql_ws::{GqlEvent, GqlProtocol, GqlSubscriptionSpec, run};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, frame::coding::CloseCode};
use tokio_util::sync::CancellationToken;

const PATIENCE: Duration = Duration::from_secs(15);

fn spec(url: String, protocol: GqlProtocol) -> GqlSubscriptionSpec {
    GqlSubscriptionSpec {
        url,
        headers: vec![("Authorization".into(), "Bearer secret".into())],
        protocol,
        query: "subscription OnTick($room: ID!) { tick(room: $room) }".into(),
        variables: Some(json!({ "room": "42" })),
        operation_name: Some("OnTick".into()),
        network: Default::default(),
    }
}

async fn listener() -> (String, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/graphql", listener.local_addr().unwrap());
    (url, listener)
}

/// Accepts one socket, echoing the offered subprotocol back like a real
/// GraphQL server, and returns it with the subprotocol it saw.
#[allow(clippy::result_large_err)] // tungstenite's handshake callback error type
async fn accept(
    listener: &TcpListener,
) -> (
    tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    Option<String>,
) {
    let (stream, _) = listener.accept().await.unwrap();
    let seen = Arc::new(std::sync::Mutex::new(None));
    let seen_in_callback = seen.clone();
    let socket = accept_hdr_async(stream, move |request: &Request, mut response: Response| {
        let offered = request
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        offered.clone_into(&mut *seen_in_callback.lock().unwrap());
        if let Some(protocol) = offered {
            response
                .headers_mut()
                .insert("sec-websocket-protocol", protocol.parse().unwrap());
        }
        // The Authorization header row must ride the handshake too.
        assert_eq!(
            request
                .headers()
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer secret")
        );
        Ok(response)
    })
    .await
    .unwrap();
    let offered = seen.lock().unwrap().clone();
    (socket, offered)
}

async fn next_json(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
) -> Value {
    loop {
        match timeout(PATIENCE, socket.next()).await.unwrap().unwrap() {
            Ok(Message::Text(text)) => return serde_json::from_str(&text).unwrap(),
            Ok(Message::Close(_)) => panic!("socket closed early"),
            Ok(_) => {}
            Err(error) => panic!("socket error: {error}"),
        }
    }
}

async fn send_json(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    value: Value,
) {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .unwrap();
}

/// Handshake + subscribe, asserting the client's side of the dialect.
async fn handshake(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    protocol: GqlProtocol,
) {
    let init = next_json(socket).await;
    assert_eq!(init["type"], "connection_init");
    assert_eq!(init["payload"]["Authorization"], "Bearer secret");
    send_json(socket, json!({ "type": "connection_ack" })).await;
    let subscribe = next_json(socket).await;
    let expected = match protocol {
        GqlProtocol::GraphqlWs => "subscribe",
        GqlProtocol::Legacy => "start",
    };
    assert_eq!(subscribe["type"], expected);
    assert_eq!(subscribe["id"], "1");
    assert_eq!(subscribe["payload"]["operationName"], "OnTick");
    assert_eq!(subscribe["payload"]["variables"]["room"], "42");
    assert!(
        subscribe["payload"]["query"]
            .as_str()
            .unwrap()
            .starts_with("subscription OnTick")
    );
}

async fn collect_until_closed(events: &mut mpsc::Receiver<GqlEvent>) -> Vec<GqlEvent> {
    let mut collected = Vec::new();
    loop {
        let event = timeout(PATIENCE, events.recv())
            .await
            .expect("event stream hung")
            .expect("event stream ended without Closed");
        let closed = matches!(event, GqlEvent::Closed { .. });
        collected.push(event);
        if closed {
            return collected;
        }
    }
}

#[tokio::test]
async fn graphql_ws_streams_next_until_complete() {
    let (url, listener) = listener().await;
    let server = tokio::spawn(async move {
        let (mut socket, offered) = accept(&listener).await;
        assert_eq!(offered.as_deref(), Some("graphql-transport-ws"));
        handshake(&mut socket, GqlProtocol::GraphqlWs).await;
        // Ping must be answered with a pong echoing the payload.
        send_json(
            &mut socket,
            json!({ "type": "ping", "payload": { "n": 1 } }),
        )
        .await;
        let pong = next_json(&mut socket).await;
        assert_eq!(pong["type"], "pong");
        assert_eq!(pong["payload"]["n"], 1);
        for tick in 1..=3 {
            send_json(
                &mut socket,
                json!({ "id": "1", "type": "next", "payload": { "data": { "tick": tick } } }),
            )
            .await;
        }
        send_json(&mut socket, json!({ "id": "1", "type": "complete" })).await;
        socket
    });

    let (events_tx, mut events) = mpsc::channel(64);
    run(
        spec(url, GqlProtocol::GraphqlWs),
        CancellationToken::new(),
        events_tx,
    )
    .await;
    let collected = collect_until_closed(&mut events).await;
    assert!(matches!(collected[0], GqlEvent::Connected));
    let ticks: Vec<i64> = collected
        .iter()
        .filter_map(|event| match event {
            GqlEvent::Next(payload) => payload["data"]["tick"].as_i64(),
            _ => None,
        })
        .collect();
    assert_eq!(ticks, [1, 2, 3]);
    assert!(matches!(collected[4], GqlEvent::Complete), "{collected:?}");
    assert!(matches!(collected[5], GqlEvent::Closed { reason: None }));
    drop(server.await.unwrap());
}

#[tokio::test]
async fn legacy_streams_data_and_cancel_sends_stop() {
    let (url, listener) = listener().await;
    let server = tokio::spawn(async move {
        let (mut socket, offered) = accept(&listener).await;
        assert_eq!(offered.as_deref(), Some("graphql-ws"));
        handshake(&mut socket, GqlProtocol::Legacy).await;
        send_json(&mut socket, json!({ "type": "ka" })).await;
        send_json(
            &mut socket,
            json!({ "id": "1", "type": "data", "payload": { "data": { "tick": 7 } } }),
        )
        .await;
        // The client's cancel must arrive as a legacy `stop`.
        let stop = next_json(&mut socket).await;
        assert_eq!(stop["type"], "stop");
        assert_eq!(stop["id"], "1");
        socket
    });

    let cancel = CancellationToken::new();
    let (events_tx, mut events) = mpsc::channel(64);
    let run_task = tokio::spawn(run(
        spec(url, GqlProtocol::Legacy),
        cancel.clone(),
        events_tx,
    ));
    // Wait for the payload, then cancel.
    loop {
        match timeout(PATIENCE, events.recv()).await.unwrap().unwrap() {
            GqlEvent::Next(payload) => {
                assert_eq!(payload["data"]["tick"], 7);
                break;
            }
            GqlEvent::Connected => {}
            other => panic!("unexpected event: {other:?}"),
        }
    }
    cancel.cancel();
    let rest = collect_until_closed(&mut events).await;
    assert!(matches!(rest[0], GqlEvent::Closed { reason: None }));
    timeout(PATIENCE, run_task).await.unwrap().unwrap();
    drop(server.await.unwrap());
}

#[tokio::test]
async fn a_dropped_socket_reconnects_and_resumes() {
    let (url, listener) = listener().await;
    let connections = Arc::new(AtomicUsize::new(0));
    let server_connections = connections.clone();
    let server = tokio::spawn(async move {
        // First socket: one payload, then the server vanishes mid-feed.
        let (mut socket, _) = accept(&listener).await;
        server_connections.fetch_add(1, Ordering::SeqCst);
        handshake(&mut socket, GqlProtocol::GraphqlWs).await;
        send_json(
            &mut socket,
            json!({ "id": "1", "type": "next", "payload": { "data": { "tick": 1 } } }),
        )
        .await;
        drop(socket);
        // Second socket (the reconnect): resubscribe, one more, complete.
        let (mut socket, _) = accept(&listener).await;
        server_connections.fetch_add(1, Ordering::SeqCst);
        handshake(&mut socket, GqlProtocol::GraphqlWs).await;
        send_json(
            &mut socket,
            json!({ "id": "1", "type": "next", "payload": { "data": { "tick": 2 } } }),
        )
        .await;
        send_json(&mut socket, json!({ "id": "1", "type": "complete" })).await;
        socket
    });

    let (events_tx, mut events) = mpsc::channel(64);
    // The first reconnect waits out the 1 s backoff.
    timeout(
        Duration::from_secs(30),
        run(
            spec(url, GqlProtocol::GraphqlWs),
            CancellationToken::new(),
            events_tx,
        ),
    )
    .await
    .expect("run hung");
    let collected = collect_until_closed(&mut events).await;
    assert_eq!(connections.load(Ordering::SeqCst), 2);
    assert!(
        collected
            .iter()
            .any(|event| matches!(event, GqlEvent::Reconnecting { attempt: 1, .. })),
        "{collected:?}"
    );
    let ticks: Vec<i64> = collected
        .iter()
        .filter_map(|event| match event {
            GqlEvent::Next(payload) => payload["data"]["tick"].as_i64(),
            _ => None,
        })
        .collect();
    assert_eq!(ticks, [1, 2]);
    drop(server.await.unwrap());
}

#[tokio::test]
async fn operation_error_is_reported_and_ends_the_run() {
    let (url, listener) = listener().await;
    let server = tokio::spawn(async move {
        let (mut socket, _) = accept(&listener).await;
        handshake(&mut socket, GqlProtocol::GraphqlWs).await;
        send_json(
            &mut socket,
            json!({
                "id": "1",
                "type": "error",
                "payload": [{ "message": "room not found" }]
            }),
        )
        .await;
        socket
    });

    let (events_tx, mut events) = mpsc::channel(64);
    run(
        spec(url, GqlProtocol::GraphqlWs),
        CancellationToken::new(),
        events_tx,
    )
    .await;
    let collected = collect_until_closed(&mut events).await;
    assert!(matches!(
        &collected[1],
        GqlEvent::OperationError(payload) if payload[0]["message"] == "room not found"
    ));
    assert!(matches!(
        &collected[2],
        GqlEvent::Closed { reason: Some(_) }
    ));
    drop(server.await.unwrap());
}

#[tokio::test]
async fn unauthorized_close_is_fatal_without_reconnect() {
    let (url, listener) = listener().await;
    let connections = Arc::new(AtomicUsize::new(0));
    let server_connections = connections.clone();
    let server = tokio::spawn(async move {
        let (mut socket, _) = accept(&listener).await;
        server_connections.fetch_add(1, Ordering::SeqCst);
        let _init = next_json(&mut socket).await;
        socket
            .send(Message::Close(Some(CloseFrame {
                code: CloseCode::Library(4401),
                reason: "Unauthorized".into(),
            })))
            .await
            .unwrap();
        socket
    });

    let (events_tx, mut events) = mpsc::channel(64);
    run(
        spec(url, GqlProtocol::GraphqlWs),
        CancellationToken::new(),
        events_tx,
    )
    .await;
    let collected = collect_until_closed(&mut events).await;
    assert_eq!(connections.load(Ordering::SeqCst), 1, "no reconnect");
    assert!(matches!(
        &collected[0],
        GqlEvent::Closed { reason: Some(reason) } if reason.contains("4401")
    ));
    drop(server.await.unwrap());
}
