//! Protocol behaviour against real local servers: HTTP retry, `OAuth2`
//! refresh/revoke, SSE and WebSocket reconnect, and gRPC streaming /
//! local schema / reflection fallback / binary metadata / custom CA.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use nyawit_core::domain::collection::SavedRequest;
use nyawit_core::domain::request::HttpMethod;
use nyawit_core::retry::RetryPolicy;
use nyawit_core::run::{HttpTransport, SendOptions};
use nyawit_http::{ReqwestTransport, TlsOptions, build_client_with};

// ── One-shot HTTP server harness ────────────────────────────────────────

/// Serves `responses` one per connection, capturing each request head+body.
fn serve(responses: Vec<Vec<u8>>) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        responses
            .into_iter()
            .map(|response| {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                let head_end = loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0, "client closed early");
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
                stream.write_all(&response).unwrap();
                String::from_utf8_lossy(&raw).into_owned()
            })
            .collect()
    });
    (url, handle)
}

fn http_response(status: &str, headers: &[(&str, &str)], body: &str) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(body);
    out.into_bytes()
}

fn fast_policy() -> RetryPolicy {
    RetryPolicy {
        initial_backoff: Duration::from_millis(1),
        max_backoff: Duration::from_millis(5),
        jitter: false,
        ..RetryPolicy::default()
    }
}

async fn send(method: HttpMethod, url: &str) -> nyawit_core::run::Response {
    let mut req = SavedRequest::new_in(String::new(), "test".into());
    req.method = method;
    req.url = url.to_owned();
    let transport = ReqwestTransport::new(build_client_with(&TlsOptions::default()).unwrap());
    let options = SendOptions {
        timeout: Duration::from_secs(10),
        retry: fast_policy(),
        ..SendOptions::default()
    };
    transport.send(req.resolve(None), &options).await.unwrap()
}

// ── HTTP retry ──────────────────────────────────────────────────────────

#[tokio::test]
async fn a_get_retries_transient_statuses_and_counts_attempts() {
    let (url, server) = serve(vec![
        http_response("503 Service Unavailable", &[("Retry-After", "0")], "busy"),
        http_response("503 Service Unavailable", &[], "busy"),
        http_response("200 OK", &[], "ok"),
    ]);
    let response = send(HttpMethod::Get, &url).await;
    assert_eq!(response.status, 200);
    assert_eq!(response.attempts, 3);
    assert_eq!(server.join().unwrap().len(), 3);
}

#[tokio::test]
async fn a_post_is_not_retried_and_a_500_is_not_either() {
    let (url, server) = serve(vec![http_response("503 Service Unavailable", &[], "busy")]);
    let response = send(HttpMethod::Post, &url).await;
    assert_eq!(response.status, 503);
    assert_eq!(
        response.attempts, 1,
        "non-idempotent methods are not resent"
    );
    assert_eq!(server.join().unwrap().len(), 1);

    let (url, server) = serve(vec![http_response("500 Internal Server Error", &[], "bug")]);
    let response = send(HttpMethod::Get, &url).await;
    assert_eq!(response.status, 500);
    assert_eq!(response.attempts, 1);
    assert_eq!(server.join().unwrap().len(), 1);
}

// ── OAuth2 refresh / revoke ─────────────────────────────────────────────

#[tokio::test]
async fn refresh_retries_a_transient_failure_then_succeeds() {
    let (url, server) = serve(vec![
        http_response("500 Internal Server Error", &[], "{}"),
        http_response(
            "200 OK",
            &[("Content-Type", "application/json")],
            r#"{"access_token":"new","refresh_token":"rotated","expires_in":3600}"#,
        ),
    ]);
    let client = build_client_with(&TlsOptions::default()).unwrap();
    let (result, attempts) = nyawit_http::oauth::refresh_with_retry(
        &client,
        &url,
        "old-refresh",
        "cid",
        None,
        &fast_policy(),
    )
    .await;
    let token = result.unwrap();
    assert_eq!(token.access_token, "new");
    assert_eq!(token.refresh_token.as_deref(), Some("rotated"));
    assert_eq!(attempts, 2);
    assert_eq!(server.join().unwrap().len(), 2);
}

#[tokio::test]
async fn refresh_invalid_grant_is_classified_and_not_retried() {
    let (url, server) = serve(vec![http_response(
        "400 Bad Request",
        &[("Content-Type", "application/json")],
        r#"{"error":"invalid_grant","error_description":"token expired"}"#,
    )]);
    let client = build_client_with(&TlsOptions::default()).unwrap();
    let (result, attempts) = nyawit_http::oauth::refresh_with_retry(
        &client,
        &url,
        "dead-refresh",
        "cid",
        None,
        &fast_policy(),
    )
    .await;
    let error = result.unwrap_err();
    assert_eq!(error.kind, nyawit_http::oauth::OAuthErrorKind::InvalidGrant);
    assert!(error.refresh_token_dead());
    assert!(error.message.contains("token expired"), "{}", error.message);
    assert_eq!(attempts, 1);
    assert_eq!(server.join().unwrap().len(), 1);
}

#[tokio::test]
async fn revoke_posts_the_rfc7009_form() {
    let (url, server) = serve(vec![http_response("200 OK", &[], "")]);
    let client = build_client_with(&TlsOptions::default()).unwrap();
    nyawit_http::oauth::revoke(
        &client,
        &url,
        "refresh-123",
        Some("refresh_token"),
        "cid",
        Some("secret"),
    )
    .await
    .unwrap();
    let captured = server.join().unwrap().remove(0);
    assert!(
        captured.contains(
            "token=refresh-123&client_id=cid&token_type_hint=refresh_token&client_secret=secret"
        ),
        "{captured}"
    );
    assert_eq!(
        nyawit_http::oauth::derive_revocation_url("https://idp.example/oauth/token").as_deref(),
        Some("https://idp.example/oauth/revoke")
    );
    assert_eq!(
        nyawit_http::oauth::derive_revocation_url("https://idp.example/auth"),
        None
    );
}

// ── SSE reconnect ───────────────────────────────────────────────────────

#[tokio::test]
async fn sse_reconnects_with_last_event_id() {
    let (url, server) = serve(vec![
        http_response(
            "200 OK",
            &[("Content-Type", "text/event-stream")],
            "retry: 10\nid: 7\ndata: first\n\n",
        ),
        http_response(
            "200 OK",
            &[("Content-Type", "text/event-stream")],
            "id: 8\ndata: second\n\n",
        ),
    ]);
    let client = build_client_with(&TlsOptions::default()).unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let options = nyawit_http::sse::SseOptions {
        reconnect: RetryPolicy {
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(5),
            jitter: false,
            ..RetryPolicy::reconnect()
        },
        ..nyawit_http::sse::SseOptions::default()
    };
    let mut events =
        nyawit_http::sse::connect_reconnecting(client, url, Vec::new(), options, cancel.clone());
    let mut data = Vec::new();
    let mut reconnects = 0;
    while data.len() < 2 {
        match tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .expect("sse timed out")
            .expect("sse channel closed")
        {
            nyawit_http::sse::SseStreamEvent::Event(event) => data.push(event.data),
            nyawit_http::sse::SseStreamEvent::Reconnecting { .. } => reconnects += 1,
            nyawit_http::sse::SseStreamEvent::Ended { error } => {
                panic!("stream ended early: {error:?}")
            }
            nyawit_http::sse::SseStreamEvent::Connected { .. } => {}
            nyawit_http::sse::SseStreamEvent::Notice(_) => {}
        }
    }
    cancel.cancel();
    assert_eq!(data, ["first", "second"]);
    assert_eq!(reconnects, 1);
    let captured = server.join().unwrap();
    assert_eq!(captured.len(), 2);
    assert!(
        captured[1]
            .to_ascii_lowercase()
            .contains("last-event-id: 7"),
        "reconnect carries the last id: {}",
        captured[1]
    );
}

#[tokio::test]
async fn sse_a_4xx_refusal_is_final() {
    let (url, server) = serve(vec![http_response("403 Forbidden", &[], "no")]);
    let client = build_client_with(&TlsOptions::default()).unwrap();
    let mut events = nyawit_http::sse::connect_reconnecting(
        client,
        url,
        Vec::new(),
        nyawit_http::sse::SseOptions::default(),
        tokio_util::sync::CancellationToken::new(),
    );
    match events.recv().await.unwrap() {
        nyawit_http::sse::SseStreamEvent::Ended { error } => {
            assert!(error.unwrap().contains("403"));
        }
        other => panic!("expected Ended, got {other:?}"),
    }
    assert_eq!(server.join().unwrap().len(), 1, "no redial on a 403");
}

// ── WebSocket reconnect ─────────────────────────────────────────────────

#[tokio::test]
async fn websocket_reconnects_and_keeps_sending() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        // First socket: greet, then drop.
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                "hello".into(),
            ))
            .await
            .unwrap();
        drop(socket);
        // Second socket: echo one message.
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        while let Some(frame) = socket.next().await {
            if let Ok(tokio_tungstenite::tungstenite::Message::Text(text)) = frame {
                socket
                    .send(tokio_tungstenite::tungstenite::Message::Text(text))
                    .await
                    .unwrap();
                break;
            }
        }
        // Keep the socket open until the client goes away.
        while socket.next().await.is_some() {}
    });
    let options = nyawit_http::websocket::WsOptions {
        reconnect: RetryPolicy {
            initial_backoff: Duration::from_millis(1),
            max_backoff: Duration::from_millis(5),
            jitter: false,
            ..RetryPolicy::reconnect()
        },
        ping_interval: None,
        idle_timeout: None,
        ..nyawit_http::websocket::WsOptions::default()
    };
    let (handle, mut events) =
        nyawit_http::websocket::connect_with_options(format!("ws://{addr}"), options)
            .await
            .unwrap();
    let mut texts = Vec::new();
    let mut reconnects = 0;
    let mut connected_attempts = Vec::new();
    while texts.len() < 2 {
        match tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .expect("ws timed out")
            .expect("ws channel closed")
        {
            nyawit_http::websocket::WsEvent::Connected { attempt, .. } => {
                connected_attempts.push(attempt);
                if attempt > 1 {
                    assert!(handle.send_text("ping-again".into()).await);
                }
            }
            nyawit_http::websocket::WsEvent::Text(text) => texts.push(text),
            nyawit_http::websocket::WsEvent::Reconnecting { .. } => reconnects += 1,
            nyawit_http::websocket::WsEvent::Disconnected { error, .. } => {
                panic!("disconnected early: {error:?}")
            }
            nyawit_http::websocket::WsEvent::Binary(_) => {}
        }
    }
    assert_eq!(texts, ["hello", "ping-again"]);
    assert_eq!(reconnects, 1);
    assert_eq!(connected_attempts, [1, 2]);
    handle.cancel();
    server.abort();
}

#[tokio::test]
async fn websocket_outgoing_queue_reports_full() {
    // Nothing listens: the queue fills while reconnecting, and
    // try_send says so instead of buffering without bound.
    let options = nyawit_http::websocket::WsOptions {
        reconnect: RetryPolicy {
            max_attempts: 10,
            initial_backoff: Duration::from_secs(60),
            max_backoff: Duration::from_secs(60),
            jitter: false,
            ..RetryPolicy::reconnect()
        },
        outgoing_buffer: 2,
        ..nyawit_http::websocket::WsOptions::default()
    };
    let (handle, _events) =
        nyawit_http::websocket::connect_with_options("ws://127.0.0.1:1".into(), options)
            .await
            .unwrap();
    assert!(handle.try_send_text("a".into()).is_ok());
    assert!(handle.try_send_text("b".into()).is_ok());
    assert_eq!(
        handle.try_send_text("c".into()),
        Err(nyawit_http::websocket::TrySendError::Full)
    );
    handle.cancel();
    assert_eq!(
        handle.try_send_text("d".into()),
        Err(nyawit_http::websocket::TrySendError::Closed)
    );
}

// ── gRPC server (hand-written service, no codegen) ─────────────────────

#[derive(Clone, PartialEq, prost::Message)]
struct Ping {
    #[prost(string, tag = "1")]
    text: String,
}

type SeenMetadata = Arc<Mutex<Vec<(String, String)>>>;

#[derive(Clone, Default)]
struct Echo {
    seen: SeenMetadata,
}

impl Echo {
    fn record(&self, metadata: &tonic::metadata::MetadataMap) {
        let mut seen = self.seen.lock().unwrap();
        for entry in metadata.iter() {
            match entry {
                tonic::metadata::KeyAndValueRef::Ascii(key, value) => {
                    seen.push((key.as_str().into(), value.to_str().unwrap_or("").into()));
                }
                tonic::metadata::KeyAndValueRef::Binary(key, value) => {
                    seen.push((
                        key.as_str().into(),
                        String::from_utf8_lossy(value.as_encoded_bytes()).into_owned(),
                    ));
                }
            }
        }
    }
}

struct SaySvc(Echo);
impl tonic::server::UnaryService<Ping> for SaySvc {
    type Response = Ping;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<tonic::Response<Ping>, tonic::Status>> + Send>,
    >;
    #[allow(clippy::result_large_err)] // tonic::Status is the stream's error type
    fn call(&mut self, request: tonic::Request<Ping>) -> Self::Future {
        self.0.record(request.metadata());
        let text = request.into_inner().text;
        Box::pin(async move {
            Ok(tonic::Response::new(Ping {
                text: format!("echo:{text}"),
            }))
        })
    }
}

struct WatchSvc;
impl tonic::server::ServerStreamingService<Ping> for WatchSvc {
    type Response = Ping;
    type ResponseStream = std::pin::Pin<
        Box<dyn futures_util::Stream<Item = Result<Ping, tonic::Status>> + Send + 'static>,
    >;
    type Future = std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<tonic::Response<Self::ResponseStream>, tonic::Status>,
                > + Send,
        >,
    >;
    #[allow(clippy::result_large_err)] // tonic::Status is the stream's error type
    fn call(&mut self, request: tonic::Request<Ping>) -> Self::Future {
        let text = request.into_inner().text;
        Box::pin(async move {
            let stream = futures_util::stream::iter((0..3).map(move |i| {
                Ok(Ping {
                    text: format!("{text}-{i}"),
                })
            }));
            Ok(tonic::Response::new(
                Box::pin(stream) as Self::ResponseStream
            ))
        })
    }
}

struct UploadSvc;
impl tonic::server::ClientStreamingService<Ping> for UploadSvc {
    type Response = Ping;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<tonic::Response<Ping>, tonic::Status>> + Send>,
    >;
    fn call(&mut self, request: tonic::Request<tonic::Streaming<Ping>>) -> Self::Future {
        Box::pin(async move {
            let mut stream = request.into_inner();
            let mut parts = Vec::new();
            while let Some(ping) = stream.message().await? {
                parts.push(ping.text);
            }
            Ok(tonic::Response::new(Ping {
                text: parts.join("+"),
            }))
        })
    }
}

struct ChatSvc;
impl tonic::server::StreamingService<Ping> for ChatSvc {
    type Response = Ping;
    type ResponseStream = std::pin::Pin<
        Box<dyn futures_util::Stream<Item = Result<Ping, tonic::Status>> + Send + 'static>,
    >;
    type Future = std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<tonic::Response<Self::ResponseStream>, tonic::Status>,
                > + Send,
        >,
    >;
    #[allow(clippy::result_large_err)] // tonic::Status is the stream's error type
    fn call(&mut self, request: tonic::Request<tonic::Streaming<Ping>>) -> Self::Future {
        Box::pin(async move {
            let stream = request.into_inner().map(|ping| {
                ping.map(|ping| Ping {
                    text: format!("re:{}", ping.text),
                })
            });
            Ok(tonic::Response::new(
                Box::pin(stream) as Self::ResponseStream
            ))
        })
    }
}

#[derive(Clone, Default)]
struct EchoServer {
    echo: Echo,
}

impl tonic::server::NamedService for EchoServer {
    const NAME: &'static str = "demo.v1.Echo";
}

impl<B> tonic::codegen::Service<http::Request<B>> for EchoServer
where
    B: tonic::codegen::Body + Send + 'static,
    B::Error: Into<tonic::codegen::StdError> + Send + 'static,
{
    type Response = http::Response<tonic::body::Body>;
    type Error = std::convert::Infallible;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn poll_ready(
        &mut self,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: http::Request<B>) -> Self::Future {
        let echo = self.echo.clone();
        Box::pin(async move {
            let codec = tonic::codec::ProstCodec::<Ping, Ping>::default();
            let mut grpc = tonic::server::Grpc::new(codec);
            let response = match req.uri().path() {
                "/demo.v1.Echo/Say" => grpc.unary(SaySvc(echo), req).await,
                "/demo.v1.Echo/Watch" => grpc.server_streaming(WatchSvc, req).await,
                "/demo.v1.Echo/Upload" => grpc.client_streaming(UploadSvc, req).await,
                "/demo.v1.Echo/Chat" => grpc.streaming(ChatSvc, req).await,
                _ => {
                    let mut response = http::Response::new(tonic::body::Body::default());
                    response.headers_mut().insert(
                        tonic::Status::GRPC_STATUS,
                        (tonic::Code::Unimplemented as i32).into(),
                    );
                    response.headers_mut().insert(
                        http::header::CONTENT_TYPE,
                        tonic::metadata::GRPC_CONTENT_TYPE,
                    );
                    response
                }
            };
            Ok(response)
        })
    }
}

/// The descriptor for `demo.v1.Echo`, built by hand like the unit tests.
fn echo_descriptor_set() -> Vec<u8> {
    use prost::Message as _;
    use prost_types::field_descriptor_proto::{Label, Type};
    use prost_types::{
        DescriptorProto, FieldDescriptorProto, FileDescriptorProto, FileDescriptorSet,
        MethodDescriptorProto, ServiceDescriptorProto,
    };
    let method = |name: &str, client: bool, server: bool| MethodDescriptorProto {
        name: Some(name.into()),
        input_type: Some(".demo.v1.Ping".into()),
        output_type: Some(".demo.v1.Ping".into()),
        client_streaming: Some(client),
        server_streaming: Some(server),
        ..Default::default()
    };
    let file = FileDescriptorProto {
        name: Some("echo.proto".into()),
        package: Some("demo.v1".into()),
        syntax: Some("proto3".into()),
        message_type: vec![DescriptorProto {
            name: Some("Ping".into()),
            field: vec![FieldDescriptorProto {
                name: Some("text".into()),
                number: Some(1),
                label: Some(Label::Optional as i32),
                r#type: Some(Type::String as i32),
                json_name: Some("text".into()),
                ..Default::default()
            }],
            ..Default::default()
        }],
        service: vec![ServiceDescriptorProto {
            name: Some("Echo".into()),
            method: vec![
                method("Say", false, false),
                method("Watch", false, true),
                method("Upload", true, false),
                method("Chat", true, true),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    FileDescriptorSet { file: vec![file] }.encode_to_vec()
}

enum ReflectionKind {
    None,
    V1,
    V1Alpha,
}

/// Starts the Echo server; returns its endpoint and the metadata it saw.
async fn start_grpc(
    reflection: ReflectionKind,
) -> (String, SeenMetadata, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let echo = Echo::default();
    let seen = echo.seen.clone();
    let mut builder = tonic::transport::Server::builder();
    let descriptor: &'static [u8] = Box::leak(echo_descriptor_set().into_boxed_slice());
    let router = match reflection {
        ReflectionKind::None => builder.add_service(EchoServer { echo }),
        ReflectionKind::V1 => builder.add_service(EchoServer { echo }).add_service(
            tonic_reflection::server::Builder::configure()
                .register_encoded_file_descriptor_set(descriptor)
                .build_v1()
                .unwrap(),
        ),
        ReflectionKind::V1Alpha => builder.add_service(EchoServer { echo }).add_service(
            tonic_reflection::server::Builder::configure()
                .register_encoded_file_descriptor_set(descriptor)
                .build_v1alpha()
                .unwrap(),
        ),
    };
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let handle = tokio::spawn(async move {
        let _ = router.serve_with_incoming(incoming).await;
    });
    (addr.to_string(), seen, handle)
}

fn local_options() -> nyawit_http::grpc::GrpcOptions {
    nyawit_http::grpc::GrpcOptions {
        schema: nyawit_http::grpc::GrpcSchema::DescriptorSet(echo_descriptor_set()),
        ..nyawit_http::grpc::GrpcOptions::default()
    }
}

#[tokio::test]
async fn grpc_unary_and_all_streaming_shapes_over_a_local_schema() {
    let (endpoint, seen, server) = start_grpc(ReflectionKind::None).await;
    let options = local_options();

    let services = nyawit_http::grpc::discover_services_with(endpoint.clone(), false, &options)
        .await
        .unwrap();
    assert_eq!(services.len(), 1);
    assert_eq!(services[0].methods.len(), 4);

    // Unary, with binary metadata.
    let reply = nyawit_http::grpc::call_unary_with(
        endpoint.clone(),
        false,
        "demo.v1.Echo",
        "Say",
        r#"{"text":"hi"}"#,
        vec![
            ("x-trace-bin".into(), "AAEC".into()),
            ("x-name".into(), "nyawit".into()),
        ],
        &options,
    )
    .await
    .unwrap();
    assert_eq!(reply, r#"{"text":"echo:hi"}"#);
    {
        let seen = seen.lock().unwrap();
        assert!(
            seen.contains(&("x-trace-bin".into(), "AAEC".into())),
            "binary metadata arrived base64-encoded: {seen:?}"
        );
        assert!(seen.contains(&("x-name".into(), "nyawit".into())));
    }

    // Server-streaming.
    let messages = nyawit_http::grpc::call_streaming_collect(
        endpoint.clone(),
        false,
        "demo.v1.Echo",
        "Watch",
        vec![r#"{"text":"tick"}"#.into()],
        Vec::new(),
        &options,
        100,
    )
    .await
    .unwrap();
    assert_eq!(
        messages,
        [
            r#"{"text":"tick-0"}"#,
            r#"{"text":"tick-1"}"#,
            r#"{"text":"tick-2"}"#
        ]
    );

    // Client-streaming.
    let messages = nyawit_http::grpc::call_streaming_collect(
        endpoint.clone(),
        false,
        "demo.v1.Echo",
        "Upload",
        vec![
            r#"{"text":"a"}"#.into(),
            r#"{"text":"b"}"#.into(),
            r#"{"text":"c"}"#.into(),
        ],
        Vec::new(),
        &options,
        100,
    )
    .await
    .unwrap();
    assert_eq!(messages, [r#"{"text":"a+b+c"}"#]);

    // Bidirectional.
    let messages = nyawit_http::grpc::call_streaming_collect(
        endpoint.clone(),
        false,
        "demo.v1.Echo",
        "Chat",
        vec![r#"{"text":"one"}"#.into(), r#"{"text":"two"}"#.into()],
        Vec::new(),
        &options,
        100,
    )
    .await
    .unwrap();
    assert_eq!(messages, [r#"{"text":"re:one"}"#, r#"{"text":"re:two"}"#]);

    server.abort();
}

#[tokio::test]
async fn grpc_reflection_v1_and_v1alpha_fallback() {
    for kind in [ReflectionKind::V1, ReflectionKind::V1Alpha] {
        let (endpoint, _seen, server) = start_grpc(kind).await;
        let services = nyawit_http::grpc::discover_services(endpoint.clone(), false)
            .await
            .unwrap();
        assert!(
            services.iter().any(|s| s.name == "demo.v1.Echo"),
            "{services:?}"
        );
        let reply = nyawit_http::grpc::call_unary(
            endpoint,
            false,
            "demo.v1.Echo",
            "Say",
            r#"{"text":"reflected"}"#,
            Vec::new(),
        )
        .await
        .unwrap();
        assert_eq!(reply, r#"{"text":"echo:reflected"}"#);
        server.abort();
    }
}

#[tokio::test]
async fn grpc_stream_cancel_ends_the_call() {
    let (endpoint, _seen, server) = start_grpc(ReflectionKind::None).await;
    let options = local_options();
    let (handle, mut events) = nyawit_http::grpc::start_stream(
        endpoint,
        false,
        "demo.v1.Echo",
        "Chat",
        Vec::new(),
        &options,
        4,
        4,
    )
    .await
    .unwrap();
    assert!(
        handle
            .send_request(r#"{"text":"hi"}"#.into())
            .await
            .unwrap()
    );
    // Headers, then the echo.
    let mut got_message = false;
    while !got_message {
        match events.recv().await.unwrap() {
            nyawit_http::grpc::GrpcStreamEvent::Message(json) => {
                assert_eq!(json, r#"{"text":"re:hi"}"#);
                got_message = true;
            }
            nyawit_http::grpc::GrpcStreamEvent::Headers(_) => {}
            ended @ nyawit_http::grpc::GrpcStreamEvent::Ended { .. } => {
                panic!("unexpected {ended:?}")
            }
        }
    }
    handle.cancel();
    match tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("cancel did not end the stream")
        .unwrap()
    {
        nyawit_http::grpc::GrpcStreamEvent::Ended { cancelled, .. } => {
            assert!(cancelled);
        }
        other => panic!("expected Ended, got {other:?}"),
    }
    server.abort();
}

#[tokio::test]
async fn grpc_custom_ca_verifies_an_internal_server() {
    // A self-signed cert for localhost; the client trusts it only via
    // the custom CA option.
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let cert_pem = cert.cert.pem();
    let key_pem = cert.signing_key.serialize_pem();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
    let server = tokio::spawn(async move {
        let identity = tonic::transport::Identity::from_pem(cert_pem.clone(), key_pem);
        let _ = tonic::transport::Server::builder()
            .tls_config(tonic::transport::ServerTlsConfig::new().identity(identity))
            .unwrap()
            .add_service(EchoServer::default())
            .serve_with_incoming(incoming)
            .await;
    });
    let endpoint = format!("localhost:{port}");
    let options = nyawit_http::grpc::GrpcOptions {
        schema: nyawit_http::grpc::GrpcSchema::DescriptorSet(echo_descriptor_set()),
        ca_cert_pem: Some(cert.cert.pem().into_bytes()),
        ..nyawit_http::grpc::GrpcOptions::default()
    };
    // rustls needs the provider the engine installs on TLS dials.
    let reply = nyawit_http::grpc::call_unary_with(
        endpoint.clone(),
        true,
        "demo.v1.Echo",
        "Say",
        r#"{"text":"tls"}"#,
        Vec::new(),
        &options,
    )
    .await
    .unwrap();
    assert_eq!(reply, r#"{"text":"echo:tls"}"#);

    // Without the custom CA the same server is refused.
    let untrusted = nyawit_http::grpc::GrpcOptions {
        schema: nyawit_http::grpc::GrpcSchema::DescriptorSet(echo_descriptor_set()),
        ..nyawit_http::grpc::GrpcOptions::default()
    };
    assert!(
        nyawit_http::grpc::call_unary_with(
            endpoint,
            true,
            "demo.v1.Echo",
            "Say",
            r#"{"text":"tls"}"#,
            Vec::new(),
            &untrusted,
        )
        .await
        .is_err(),
        "an untrusted CA must not verify"
    );
    server.abort();
}
