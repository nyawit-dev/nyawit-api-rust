//! A basic gRPC client built on server reflection.
//!
//! Nyawit has no `.proto` files of its own, so the schema is fetched from the
//! server: [`discover_services`] lists the services and methods the server
//! exposes, and [`call_unary`] uses the returned descriptors to turn a JSON
//! request into a protobuf message, send it, and turn the reply back into
//! JSON. Nothing is code-generated; every message is a
//! [`prost_reflect::DynamicMessage`] decoded against the reflected schema.
//!
//! # Limitations (follow-ups)
//!
//! - Streaming calls are collected whole, up to
//!   [`MAX_STREAM_MESSAGES`] messages: a server stream that outlives the
//!   cap fails with an explanation instead of growing without bound. A
//!   bidirectional call half-closes after the request messages are sent,
//!   so interactive send-while-receiving sessions are not supported.
//! - Discovery speaks the Server Reflection `v1` API only. Servers that
//!   expose reflection solely under the older `v1alpha` name are not reached
//!   yet.
//! - Schemas come from the server via reflection. Loading a `.proto` file
//!   (or a descriptor set) by hand for servers without reflection is not
//!   supported yet.
//! - Metadata values must be plain ASCII text; binary `-bin` metadata is
//!   not supported yet.
//! - Response JSON omits fields the server left at their default value.
//! - TLS verifies the server against the operating system's trusted roots;
//!   there is no per-request certificate pinning or custom CA yet.

use std::time::Duration;

use futures_util::StreamExt;
use prost::Message;
use prost_reflect::{DescriptorPool, DynamicMessage, MethodDescriptor, ServiceDescriptor};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::metadata::{AsciiMetadataKey, AsciiMetadataValue, MetadataMap};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use tonic::{Code, Request, Status};
use tonic_reflection::pb::v1::ServerReflectionRequest;
use tonic_reflection::pb::v1::server_reflection_client::ServerReflectionClient;
use tonic_reflection::pb::v1::server_reflection_request::MessageRequest;
use tonic_reflection::pb::v1::server_reflection_response::MessageResponse;

/// A method on a [`GrpcService`], as reported by server reflection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcMethod {
    /// The method name, such as `SayHello`.
    pub name: String,
    /// Fully qualified input message type, such as `greet.v1.HelloRequest`.
    pub input_type: String,
    /// Fully qualified output message type, such as `greet.v1.HelloReply`.
    pub output_type: String,
    /// Whether the caller streams requests to this method.
    pub client_streaming: bool,
    /// Whether the server streams responses from this method.
    pub server_streaming: bool,
}

/// A service the server exposes, with its methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcService {
    /// Fully qualified service name, such as `greet.v1.Greeter`.
    pub name: String,
    /// The methods declared by the service.
    pub methods: Vec<GrpcMethod>,
}

/// Lists the services and methods available on the server at `endpoint`.
///
/// `endpoint` may be `host:port` or a full `http://`/`https://` address;
/// `tls` picks HTTPS when no scheme is given. This uses the Server
/// Reflection `v1` API, so the server must have reflection enabled.
pub async fn discover_services(endpoint: String, tls: bool) -> Result<Vec<GrpcService>, String> {
    let channel = connect_channel(&endpoint, tls).await?;
    let mut reflection = ServerReflectionClient::new(channel);
    let listed =
        reflection_once(&mut reflection, MessageRequest::ListServices(String::new())).await?;
    let MessageResponse::ListServicesResponse(list) = listed else {
        return Err("The server's reflection service answered with something unexpected".into());
    };

    let mut services = Vec::with_capacity(list.service.len());
    for entry in &list.service {
        let name = entry.name.trim().trim_start_matches('.');
        if name.is_empty() {
            continue;
        }
        let pool = fetch_pool(&mut reflection, name).await?;
        let service = find_service(&pool, name)?;
        let methods = service
            .methods()
            .map(|method| GrpcMethod {
                name: method.name().to_owned(),
                input_type: method.input().full_name().to_owned(),
                output_type: method.output().full_name().to_owned(),
                client_streaming: method.is_client_streaming(),
                server_streaming: method.is_server_streaming(),
            })
            .collect();
        services.push(GrpcService {
            name: service.full_name().to_owned(),
            methods,
        });
    }
    Ok(services)
}

/// How many messages a streaming call collects at most before failing
/// with an explanation instead of reading forever.
pub const MAX_STREAM_MESSAGES: usize = 1000;

/// Which of the four gRPC call shapes a method descriptor declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Unary,
    ClientStreaming,
    ServerStreaming,
    Bidirectional,
}

fn stream_kind(method: &MethodDescriptor) -> StreamKind {
    match (method.is_client_streaming(), method.is_server_streaming()) {
        (false, false) => StreamKind::Unary,
        (true, false) => StreamKind::ClientStreaming,
        (false, true) => StreamKind::ServerStreaming,
        (true, true) => StreamKind::Bidirectional,
    }
}

/// Calls one unary method on the server at `endpoint`.
///
/// The schema for `service`/`method` is fetched through server reflection,
/// `request_json` is encoded against it, and the response is returned as a
/// JSON string. An empty `request_json` is sent as an empty object (`{}`).
/// `metadata` entries become gRPC call metadata headers. Streaming methods
/// are refused here; use [`call_streaming`] for them.
pub async fn call_unary(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
) -> Result<String, String> {
    let (mut grpc, method_desc, path) = prepare_call(&endpoint, tls, service, method).await?;
    if stream_kind(&method_desc) != StreamKind::Unary {
        return Err(format!(
            "'{}' is a streaming method — use a streaming call for it",
            method_desc.full_name()
        ));
    }

    let message = json_to_dynamic(&method_desc.input(), request_json)?;
    let mut request = Request::new(message);
    *request.metadata_mut() = build_metadata(&metadata)?;

    let codec = DynamicCodec {
        output: method_desc.output(),
    };
    let response = grpc
        .unary(request, path, codec)
        .await
        .map_err(|e| status_error(&e))?;
    dynamic_to_json(response.get_ref())
}

/// Calls a streaming method and collects its messages as JSON strings.
///
/// `request_jsons` holds one JSON object per request message: exactly one
/// for a server-streaming method, any number (including none) for
/// client-streaming and bidirectional ones. A bidirectional call
/// half-closes once the requests are sent, then collects the replies.
/// Collection stops with an error past `max_messages` messages.
pub async fn call_streaming(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_jsons: &[String],
    metadata: Vec<(String, String)>,
    max_messages: usize,
) -> Result<Vec<String>, String> {
    let (mut grpc, method_desc, path) = prepare_call(&endpoint, tls, service, method).await?;
    let mut encode = |index: usize, json: &str| {
        json_to_dynamic(&method_desc.input(), json)
            .map_err(|e| format!("request message {}: {e}", index + 1))
    };
    let codec = DynamicCodec {
        output: method_desc.output(),
    };
    let metadata_map = build_metadata(&metadata)?;
    match stream_kind(&method_desc) {
        StreamKind::Unary => Err(format!(
            "'{}' is a unary method — use a unary call for it",
            method_desc.full_name()
        )),
        StreamKind::ClientStreaming => {
            let messages = request_jsons
                .iter()
                .enumerate()
                .map(|(i, json)| encode(i, json))
                .collect::<Result<Vec<_>, _>>()?;
            let mut request = Request::new(tokio_stream::iter(messages));
            *request.metadata_mut() = metadata_map;
            let response = grpc
                .client_streaming(request, path, codec)
                .await
                .map_err(|e| status_error(&e))?;
            Ok(vec![dynamic_to_json(response.get_ref())?])
        }
        StreamKind::ServerStreaming => {
            let [json] = request_jsons else {
                return Err(format!(
                    "'{}' is server-streaming and takes exactly one request message, got {}",
                    method_desc.full_name(),
                    request_jsons.len()
                ));
            };
            let mut request = Request::new(encode(0, json)?);
            *request.metadata_mut() = metadata_map;
            let stream = grpc
                .server_streaming(request, path, codec)
                .await
                .map_err(|e| status_error(&e))?
                .into_inner();
            collect_messages(stream, max_messages).await
        }
        StreamKind::Bidirectional => {
            let messages = request_jsons
                .iter()
                .enumerate()
                .map(|(i, json)| encode(i, json))
                .collect::<Result<Vec<_>, _>>()?;
            let mut request = Request::new(tokio_stream::iter(messages));
            *request.metadata_mut() = metadata_map;
            let stream = grpc
                .streaming(request, path, codec)
                .await
                .map_err(|e| status_error(&e))?
                .into_inner();
            collect_messages(stream, max_messages).await
        }
    }
}

/// Drains a response stream into JSON strings, refusing past the cap.
async fn collect_messages(
    mut stream: tonic::Streaming<DynamicMessage>,
    max_messages: usize,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    while let Some(item) = stream.next().await {
        let message = item.map_err(|e| status_error(&e))?;
        out.push(dynamic_to_json(&message)?);
        if out.len() > max_messages {
            return Err(format!(
                "The stream produced more than {max_messages} messages; stopped collecting"
            ));
        }
    }
    Ok(out)
}

/// Connects, fetches the method's schema by reflection, and resolves the
/// call path — the shared preamble of [`call_unary`] and
/// [`call_streaming`].
async fn prepare_call(
    endpoint: &str,
    tls: bool,
    service: &str,
    method: &str,
) -> Result<
    (
        tonic::client::Grpc<Channel>,
        MethodDescriptor,
        tonic::codegen::http::uri::PathAndQuery,
    ),
    String,
> {
    let channel = connect_channel(endpoint, tls).await?;
    let service_name = service.trim().trim_start_matches('.');
    let mut reflection = ServerReflectionClient::new(channel.clone());
    let pool = fetch_pool(&mut reflection, service_name).await?;
    let method_desc = find_method(&pool, service_name, method)?;
    let path = format!("/{service_name}/{}", method_desc.name())
        .parse()
        .map_err(|_| "That service and method do not form a valid gRPC path".to_owned())?;
    Ok((tonic::client::Grpc::new(channel), method_desc, path))
}

/// Connects to `endpoint`, choosing the scheme from the address or `tls`.
async fn connect_channel(endpoint: &str, tls: bool) -> Result<Channel, String> {
    let uri = normalize_endpoint(endpoint, tls)?;
    let mut builder = Endpoint::from_shared(uri.clone())
        .map_err(|e| format!("That gRPC endpoint is not valid: {e}"))?;
    if uri.starts_with("https://") {
        ensure_crypto_provider();
        builder = builder
            .tls_config(ClientTlsConfig::new().with_native_roots())
            .map_err(|e| format!("Could not set up TLS for the gRPC connection: {e}"))?;
    }
    builder
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .connect()
        .await
        .map_err(|e| {
            format!(
                "Could not reach the gRPC server — check the address and that it speaks gRPC: {e}"
            )
        })
}

/// Normalizes a user-typed endpoint to a URI tonic accepts.
fn normalize_endpoint(endpoint: &str, tls: bool) -> Result<String, String> {
    let raw = endpoint.trim();
    if raw.is_empty() {
        return Err("Enter a gRPC endpoint, such as localhost:50051".into());
    }
    if raw.chars().any(char::is_whitespace) {
        return Err(
            "That gRPC endpoint is not valid — remove spaces, such as localhost:50051".into(),
        );
    }
    let with_scheme = match raw.split_once("://") {
        Some((scheme, rest)) if matches!(scheme, "http" | "https" | "dns") && !rest.is_empty() => {
            raw.to_owned()
        }
        Some(_) => {
            return Err(
                "That gRPC endpoint is not valid — use host:port, such as localhost:50051".into(),
            );
        }
        None => format!("{}://{raw}", if tls { "https" } else { "http" }),
    };
    Ok(with_scheme.trim_end_matches('/').to_owned())
}

/// Sends one reflection request and returns the server's answer.
///
/// The request stream stays open until the answer arrives, then is dropped
/// so the server sees the end of the (single-request) stream.
async fn reflection_once(
    client: &mut ServerReflectionClient<Channel>,
    request: MessageRequest,
) -> Result<MessageResponse, String> {
    let (tx, rx) = mpsc::channel::<ServerReflectionRequest>(1);
    let sent = ServerReflectionRequest {
        host: String::new(),
        message_request: Some(request),
    };
    if tx.send(sent).await.is_err() {
        return Err("Could not send the reflection request".into());
    }
    let mut responses = client
        .server_reflection_info(Request::new(ReceiverStream::new(rx)))
        .await
        .map_err(|e| status_error(&e))?
        .into_inner();
    let first = responses.next().await;
    drop(tx);
    match first {
        Some(Ok(response)) => match response.message_response {
            Some(MessageResponse::ErrorResponse(error)) => Err(format!(
                "The server answered the reflection request with an error ({}): {}",
                error.error_code, error.error_message
            )),
            Some(other) => Ok(other),
            None => Err("The server answered the reflection request without a result".into()),
        },
        Some(Err(status)) => Err(status_error(&status)),
        None => Err("The server closed the reflection stream without answering".into()),
    }
}

/// Fetches the file descriptors defining `symbol` (plus their dependencies,
/// which reflection returns alongside) and builds a descriptor pool from them.
async fn fetch_pool(
    client: &mut ServerReflectionClient<Channel>,
    symbol: &str,
) -> Result<DescriptorPool, String> {
    let response = reflection_once(
        client,
        MessageRequest::FileContainingSymbol(symbol.to_owned()),
    )
    .await
    .map_err(|e| format!("Could not fetch the schema for '{symbol}' from the server: {e}"))?;
    let MessageResponse::FileDescriptorResponse(files) = response else {
        return Err(format!("The server did not return a schema for '{symbol}'"));
    };
    pool_from_file_bytes(&files.file_descriptor_proto)
}

/// Builds a pool from encoded `FileDescriptorProto`s, retrying files whose
/// dependencies arrive later in the list.
fn pool_from_file_bytes(chunks: &[Vec<u8>]) -> Result<DescriptorPool, String> {
    // Start from the global pool so files importing the well-known types
    // (timestamp, duration, …) resolve even when the server omits them.
    let mut pool = DescriptorPool::global();
    let mut pending: Vec<&Vec<u8>> = chunks.iter().collect();
    while !pending.is_empty() {
        let mut progressed = false;
        let mut remaining = Vec::new();
        for chunk in pending {
            match pool.decode_file_descriptor_proto(chunk.as_slice()) {
                Ok(()) => progressed = true,
                Err(_) => remaining.push(chunk),
            }
        }
        if !progressed {
            return Err(
                "The server returned an incomplete or unreadable schema (some files \
                 it referenced were missing)"
                    .into(),
            );
        }
        pending = remaining;
    }
    Ok(pool)
}

fn find_service(pool: &DescriptorPool, service: &str) -> Result<ServiceDescriptor, String> {
    let name = service.trim().trim_start_matches('.');
    pool.get_service_by_name(name)
        .ok_or_else(|| format!("Service '{name}' was not found on the server"))
}

fn find_method(
    pool: &DescriptorPool,
    service: &str,
    method: &str,
) -> Result<MethodDescriptor, String> {
    let descriptor = find_service(pool, service)?;
    let wanted = method.trim().trim_start_matches('/');
    descriptor
        .methods()
        .find(|candidate| candidate.name() == wanted)
        .ok_or_else(|| format!("Method '{wanted}' was not found on service '{service}'"))
}

fn build_metadata(entries: &[(String, String)]) -> Result<MetadataMap, String> {
    let mut map = MetadataMap::new();
    for (name, value) in entries {
        let key: AsciiMetadataKey = name
            .parse()
            .map_err(|_| format!("Invalid metadata name '{name}'"))?;
        let parsed: AsciiMetadataValue = value.parse().map_err(|_| {
            format!("Invalid value for metadata '{name}' — only plain ASCII text is supported")
        })?;
        let _replaced = map.insert(key, parsed);
    }
    Ok(map)
}

/// Parses `json` into a dynamic message of the given type.
fn json_to_dynamic(
    descriptor: &prost_reflect::MessageDescriptor,
    json: &str,
) -> Result<DynamicMessage, String> {
    let text = json.trim();
    let text = if text.is_empty() { "{}" } else { text };
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let message = DynamicMessage::deserialize(descriptor.clone(), &mut deserializer)
        .map_err(|e| format!("The request JSON does not match the message schema: {e}"))?;
    deserializer
        .end()
        .map_err(|e| format!("The request JSON does not match the message schema: {e}"))?;
    Ok(message)
}

/// Renders a dynamic message as JSON.
fn dynamic_to_json(message: &DynamicMessage) -> Result<String, String> {
    serde_json::to_string(message)
        .map_err(|e| format!("Could not turn the response into JSON: {e}"))
}

/// Turns a non-OK gRPC status into a user-readable sentence.
fn status_error(status: &Status) -> String {
    let code = status.code();
    if code == Code::Ok {
        return "The server returned an unexpected success status".into();
    }
    let message = status.message();
    if message.is_empty() {
        format!("The gRPC call failed ({code})")
    } else {
        format!("The gRPC call failed ({code}): {message}")
    }
}

/// rustls needs a process-wide crypto provider before the first handshake.
/// aws-lc is the only one linked in; installing fails only when one is
/// already in place, which is just as good. (Same rule as `websocket`.)
fn ensure_crypto_provider() {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

/// A tonic codec whose messages are [`DynamicMessage`]s. Decoding needs the
/// output descriptor, which the built-in prost codec cannot supply because
/// it constructs messages with `Default::default()`.
struct DynamicCodec {
    output: prost_reflect::MessageDescriptor,
}

impl Codec for DynamicCodec {
    type Encode = DynamicMessage;
    type Decode = DynamicMessage;
    type Encoder = DynamicEncoder;
    type Decoder = DynamicDecoder;

    fn encoder(&mut self) -> Self::Encoder {
        DynamicEncoder
    }

    fn decoder(&mut self) -> Self::Decoder {
        DynamicDecoder {
            output: self.output.clone(),
        }
    }
}

struct DynamicEncoder;

impl Encoder for DynamicEncoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn encode(&mut self, item: Self::Item, dst: &mut EncodeBuf<'_>) -> Result<(), Self::Error> {
        item.encode(dst)
            .map_err(|e| Status::internal(format!("Could not encode the request message: {e}")))
    }
}

struct DynamicDecoder {
    output: prost_reflect::MessageDescriptor,
}

impl Decoder for DynamicDecoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<Self::Item>, Self::Error> {
        let message = DynamicMessage::decode(self.output.clone(), src).map_err(|e| {
            Status::internal(format!("Could not read the server's response message: {e}"))
        })?;
        Ok(Some(message))
    }
}

#[cfg(test)]
mod tests {
    use prost_types::field_descriptor_proto::{Label, Type};
    use prost_types::{
        DescriptorProto, FieldDescriptorProto, FileDescriptorProto, MethodDescriptorProto,
        ServiceDescriptorProto,
    };
    use serde_json::json;

    use super::*;

    /// `test.v1.Greeter/SayHello`, assembled by hand — no `.proto` file and
    /// no code generation involved.
    fn test_file() -> FileDescriptorProto {
        FileDescriptorProto {
            name: Some("greeter.proto".into()),
            package: Some("test.v1".into()),
            syntax: Some("proto3".into()),
            message_type: vec![
                DescriptorProto {
                    name: Some("HelloRequest".into()),
                    field: vec![
                        FieldDescriptorProto {
                            name: Some("name".into()),
                            number: Some(1),
                            label: Some(Label::Optional as i32),
                            r#type: Some(Type::String as i32),
                            json_name: Some("name".into()),
                            ..Default::default()
                        },
                        FieldDescriptorProto {
                            name: Some("retries".into()),
                            number: Some(2),
                            label: Some(Label::Optional as i32),
                            r#type: Some(Type::Int32 as i32),
                            json_name: Some("retries".into()),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                DescriptorProto {
                    name: Some("HelloReply".into()),
                    field: vec![FieldDescriptorProto {
                        name: Some("message".into()),
                        number: Some(1),
                        label: Some(Label::Optional as i32),
                        r#type: Some(Type::String as i32),
                        json_name: Some("message".into()),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
            service: vec![ServiceDescriptorProto {
                name: Some("Greeter".into()),
                method: vec![
                    MethodDescriptorProto {
                        name: Some("SayHello".into()),
                        input_type: Some(".test.v1.HelloRequest".into()),
                        output_type: Some(".test.v1.HelloReply".into()),
                        client_streaming: Some(false),
                        server_streaming: Some(false),
                        ..Default::default()
                    },
                    MethodDescriptorProto {
                        name: Some("Watch".into()),
                        input_type: Some(".test.v1.HelloRequest".into()),
                        output_type: Some(".test.v1.HelloReply".into()),
                        client_streaming: Some(false),
                        server_streaming: Some(true),
                        ..Default::default()
                    },
                    MethodDescriptorProto {
                        name: Some("Sum".into()),
                        input_type: Some(".test.v1.HelloRequest".into()),
                        output_type: Some(".test.v1.HelloReply".into()),
                        client_streaming: Some(true),
                        server_streaming: Some(false),
                        ..Default::default()
                    },
                    MethodDescriptorProto {
                        name: Some("Chat".into()),
                        input_type: Some(".test.v1.HelloRequest".into()),
                        output_type: Some(".test.v1.HelloReply".into()),
                        client_streaming: Some(true),
                        server_streaming: Some(true),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn test_pool() -> DescriptorPool {
        pool_from_file_bytes(&[test_file().encode_to_vec()]).expect("test file is valid")
    }

    #[test]
    fn json_round_trips_through_wire_bytes() {
        let pool = test_pool();
        let descriptor = pool
            .get_message_by_name("test.v1.HelloRequest")
            .expect("test message exists");

        let message = json_to_dynamic(&descriptor, r#"{"name":"Nyawit","retries":3}"#)
            .expect("JSON matches the schema");
        let wire = message.encode_to_vec();
        let decoded = DynamicMessage::decode(descriptor, wire.as_slice())
            .expect("encoded message decodes again");
        let rendered: serde_json::Value =
            serde_json::from_str(&dynamic_to_json(&decoded).expect("renders as JSON"))
                .expect("rendered output is JSON");
        assert_eq!(rendered, json!({"name": "Nyawit", "retries": 3}));
    }

    #[test]
    fn unknown_json_field_is_a_schema_error() {
        let pool = test_pool();
        let descriptor = pool
            .get_message_by_name("test.v1.HelloRequest")
            .expect("test message exists");
        let error = json_to_dynamic(&descriptor, r#"{"name":"Nyawit","nope":true}"#)
            .expect_err("unknown field must be rejected");
        assert!(
            error.contains("does not match the message schema"),
            "{error}"
        );
    }

    #[test]
    fn methods_are_found_by_service_and_name() {
        let pool = test_pool();
        let method = find_method(&pool, "test.v1.Greeter", "SayHello").expect("SayHello exists");
        assert_eq!(method.input().full_name(), "test.v1.HelloRequest");
        assert_eq!(method.output().full_name(), "test.v1.HelloReply");
        assert!(!method.is_client_streaming());
        assert!(!method.is_server_streaming());

        let missing_service = find_method(&pool, "test.v1.Nope", "SayHello")
            .expect_err("unknown service must be reported");
        assert!(
            missing_service.contains("was not found"),
            "{missing_service}"
        );
        let missing_method = find_method(&pool, "test.v1.Greeter", "Wave")
            .expect_err("unknown method must be reported");
        assert!(missing_method.contains("was not found"), "{missing_method}");
    }

    #[test]
    fn stream_kinds_classify_by_both_flags() {
        let pool = test_pool();
        let kind = |name: &str| {
            stream_kind(&find_method(&pool, "test.v1.Greeter", name).expect("method exists"))
        };
        assert_eq!(kind("SayHello"), StreamKind::Unary);
        assert_eq!(kind("Watch"), StreamKind::ServerStreaming);
        assert_eq!(kind("Sum"), StreamKind::ClientStreaming);
        assert_eq!(kind("Chat"), StreamKind::Bidirectional);
    }

    #[test]
    fn endpoint_formats_are_normalized() {
        assert_eq!(
            normalize_endpoint("localhost:50051", false).unwrap(),
            "http://localhost:50051"
        );
        assert_eq!(
            normalize_endpoint("localhost:50051", true).unwrap(),
            "https://localhost:50051"
        );
        assert_eq!(
            normalize_endpoint("  https://example.com:443/  ", false).unwrap(),
            "https://example.com:443"
        );
        assert!(normalize_endpoint("", false).is_err());
        assert!(normalize_endpoint("   ", true).is_err());
        assert!(normalize_endpoint("local host:50051", false).is_err());
        assert!(normalize_endpoint("ftp://localhost:50051", false).is_err());
        assert!(normalize_endpoint("http://", false).is_err());
    }
}
