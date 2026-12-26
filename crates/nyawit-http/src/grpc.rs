//! A dynamic gRPC client: unary and streaming calls without code
//! generation, against a schema from server reflection or a local file.
//!
//! Nyawit has no `.proto` files of its own, so the schema is fetched from
//! the server (Server Reflection `v1`, falling back to `v1alpha` for
//! older servers) or loaded locally — a `.proto` file (imports resolved
//! beside it) or a compiled descriptor set — for servers that keep
//! reflection off. Every message is a [`prost_reflect::DynamicMessage`]
//! decoded against that schema; request and response bodies cross this
//! module as JSON.
//!
//! Streaming methods (server-, client- and bidirectional) run through
//! [`start_stream`]: requests go in over a bounded channel (that bound
//! is the backpressure), response messages come out over another, and
//! the handle cancels the call. Metadata values are ASCII text, except
//! `-bin` keys whose values are base64 for binary metadata. TLS
//! verifies against the system roots plus an optional custom CA (and
//! client identity for mTLS) from [`GrpcOptions`].
//!
//! # Limitations (follow-ups)
//!
//! - Response JSON omits fields the server left at their default value.
//! - No per-request certificate pinning: tonic's TLS config takes roots
//!   and identities, not a pinned leaf, so pinning needs a custom
//!   connector this module does not build yet.
//! - A local `.proto` that imports well-known types resolves them from
//!   the descriptor pool's globals; imports of other local files must
//!   sit beside (or below) one of the named files.

use std::path::PathBuf;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose};
use futures_util::StreamExt;
use prost::Message;
use prost_reflect::{DescriptorPool, DynamicMessage, MethodDescriptor, ServiceDescriptor};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::metadata::{
    AsciiMetadataKey, AsciiMetadataValue, BinaryMetadataKey, BinaryMetadataValue, MetadataMap,
};
use tonic::transport::{Certificate, Channel, ClientTlsConfig, Endpoint, Identity};
use tonic::{Code, Request, Status};

/// A method on a [`GrpcService`], as reported by the schema.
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

/// A service the schema exposes, with its methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcService {
    /// Fully qualified service name, such as `greet.v1.Greeter`.
    pub name: String,
    /// The methods declared by the service.
    pub methods: Vec<GrpcMethod>,
}

/// Where the schema for a call comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum GrpcSchema {
    /// Server reflection (`v1`, then `v1alpha` when `v1` is not served).
    #[default]
    Reflection,
    /// A compiled descriptor set (`protoc --descriptor_set_out`), or a
    /// single encoded `FileDescriptorProto`.
    DescriptorSet(Vec<u8>),
    /// Local `.proto` files, compiled on the spot; imports resolve
    /// relative to each file's folder.
    ProtoFiles(Vec<PathBuf>),
}

/// Connection and schema options beyond endpoint and TLS on/off.
#[derive(Debug, Clone)]
pub struct GrpcOptions {
    pub schema: GrpcSchema,
    /// PEM of an extra root CA to trust on top of the system roots,
    /// for internal PKIs. Only used on TLS connections.
    pub ca_cert_pem: Option<Vec<u8>>,
    /// PEM client certificate for mTLS; needs `client_key_pem` too.
    pub client_cert_pem: Option<Vec<u8>>,
    /// PEM private key matching `client_cert_pem`.
    pub client_key_pem: Option<Vec<u8>>,
    /// How long dialling may take.
    pub connect_timeout: Duration,
    /// Whole-call deadline for discovery and unary calls. Streaming
    /// calls are not cut by it (a stream may legitimately run long);
    /// see `idle_timeout`.
    pub call_timeout: Option<Duration>,
    /// Silence waiting for a response message (server/bidirectional
    /// streaming) or for the first request after which the call is
    /// cancelled as dead. `None` waits forever.
    pub idle_timeout: Option<Duration>,
    /// Largest message accepted/sent, bytes. `None` keeps tonic's
    /// defaults (4 MiB decode, unbounded encode) — a big response
    /// then fails with a size error the user cannot raise.
    pub max_message_bytes: Option<usize>,
    /// Send requests gzip-compressed and accept gzip responses.
    pub gzip: bool,
}

impl Default for GrpcOptions {
    fn default() -> Self {
        Self {
            schema: GrpcSchema::Reflection,
            ca_cert_pem: None,
            client_cert_pem: None,
            client_key_pem: None,
            connect_timeout: Duration::from_secs(10),
            call_timeout: Some(Duration::from_secs(30)),
            idle_timeout: None,
            max_message_bytes: None,
            gzip: false,
        }
    }
}

/// Applies the message-size cap and compression choice to a client.
fn configure<T>(mut grpc: tonic::client::Grpc<T>, options: &GrpcOptions) -> tonic::client::Grpc<T> {
    if let Some(max) = options.max_message_bytes {
        grpc = grpc
            .max_decoding_message_size(max)
            .max_encoding_message_size(max);
    }
    if options.gzip {
        grpc = grpc
            .send_compressed(tonic::codec::CompressionEncoding::Gzip)
            .accept_compressed(tonic::codec::CompressionEncoding::Gzip);
    }
    grpc
}

/// Lists the services and methods available on the server at `endpoint`.
///
/// `endpoint` may be `host:port` or a full `http://`/`https://` address;
/// `tls` picks HTTPS when no scheme is given. This uses server
/// reflection, so the server must have it enabled; see
/// [`discover_services_with`] for a local schema.
pub async fn discover_services(endpoint: String, tls: bool) -> Result<Vec<GrpcService>, String> {
    discover_services_with(endpoint, tls, &GrpcOptions::default()).await
}

/// [`discover_services`] with schema/TLS options. With a local schema
/// the services come from the file and no connection is made at all,
/// so discovery works against a server that is not even up yet.
pub async fn discover_services_with(
    endpoint: String,
    tls: bool,
    options: &GrpcOptions,
) -> Result<Vec<GrpcService>, String> {
    if let Some(pool) = local_pool(&options.schema).await? {
        return Ok(services_from_pool(&pool));
    }
    let channel = connect_channel(&endpoint, tls, options, false).await?;
    let mut reflection = Reflection::connect(channel).await?;
    let names = reflection.list_services().await?;
    let mut services = Vec::with_capacity(names.len());
    for name in &names {
        let pool = reflection.fetch_pool(name).await?;
        let service = find_service(&pool, name)?;
        services.push(service_info(&service));
    }
    Ok(services)
}

fn service_info(service: &ServiceDescriptor) -> GrpcService {
    GrpcService {
        name: service.full_name().to_owned(),
        methods: service
            .methods()
            .map(|method| GrpcMethod {
                name: method.name().to_owned(),
                input_type: method.input().full_name().to_owned(),
                output_type: method.output().full_name().to_owned(),
                client_streaming: method.is_client_streaming(),
                server_streaming: method.is_server_streaming(),
            })
            .collect(),
    }
}

fn services_from_pool(pool: &DescriptorPool) -> Vec<GrpcService> {
    let mut services: Vec<GrpcService> = pool.services().map(|s| service_info(&s)).collect();
    services.sort_by(|a, b| a.name.cmp(&b.name));
    services
}

/// Calls one unary method on the server at `endpoint`.
///
/// The schema for `service`/`method` comes from reflection (or the
/// local schema in [`GrpcOptions`]), `request_json` is encoded against
/// it, and the response is returned as a JSON string. An empty
/// `request_json` is sent as an empty object (`{}`). `metadata` entries
/// become gRPC call metadata; a `-bin` key takes a base64 value.
/// Streaming methods are refused here; see [`start_stream`].
pub async fn call_unary(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
) -> Result<String, String> {
    call_unary_with(
        endpoint,
        tls,
        service,
        method,
        request_json,
        metadata,
        &GrpcOptions::default(),
    )
    .await
}

/// Full unary call outcome including gRPC status label and response metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrpcUnaryResponse {
    pub json: String,
    pub status: String,
    pub metadata: Vec<(String, String)>,
}

/// [`call_unary`] with schema/TLS options.
pub async fn call_unary_with(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
    options: &GrpcOptions,
) -> Result<String, String> {
    call_unary_with_meta(
        endpoint,
        tls,
        service,
        method,
        request_json,
        metadata,
        options,
    )
    .await
    .map(|res| res.json)
}

/// [`call_unary_with`] returning the response JSON plus status and metadata.
pub async fn call_unary_with_meta(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
    options: &GrpcOptions,
) -> Result<GrpcUnaryResponse, String> {
    let prepared = prepare(endpoint, tls, service, method, &metadata, options, false).await?;
    if prepared.method.is_client_streaming() || prepared.method.is_server_streaming() {
        return Err(format!(
            "'{}' is a streaming method — use the streaming call for it",
            prepared.method.full_name()
        ));
    }
    let message = json_to_dynamic(&prepared.method.input(), request_json)?;
    let mut request = Request::new(message);
    *request.metadata_mut() = prepared.metadata;
    let mut grpc = configure(tonic::client::Grpc::new(prepared.channel), options);
    grpc.ready()
        .await
        .map_err(|err| format!("The gRPC connection is not ready: {err}"))?;
    let codec = DynamicCodec {
        output: prepared.method.output(),
    };
    let response = grpc
        .unary(request, prepared.path, codec)
        .await
        .map_err(|e| status_error(&e))?;
    let meta = metadata_pairs(response.metadata());
    let json = dynamic_to_json(response.get_ref())?;
    Ok(GrpcUnaryResponse {
        json,
        status: "0 OK".to_owned(),
        metadata: meta,
    })
}

/// Something that happened on a streaming call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrpcStreamEvent {
    /// Response headers (initial metadata), as name/value pairs; binary
    /// (`-bin`) values are base64.
    Headers(Vec<(String, String)>),
    /// One response message, as JSON.
    Message(String),
    /// The call is over. `error` says why when it failed; `cancelled`
    /// marks a local cancel (not a server failure); `trailers` are the
    /// final metadata pairs.
    Ended {
        error: Option<String>,
        cancelled: bool,
        trailers: Vec<(String, String)>,
    },
}

/// The sending half of a streaming call. Dropping it half-closes the
/// request stream; [`GrpcStreamHandle::cancel`] aborts the call.
pub struct GrpcStreamHandle {
    requests: std::sync::Mutex<Option<mpsc::Sender<String>>>,
    cancel: CancellationToken,
    input: prost_reflect::MessageDescriptor,
}

impl GrpcStreamHandle {
    /// Queues one request message (JSON), waiting while the bounded
    /// queue is full — that wait is the backpressure. The JSON is
    /// checked against the method's input schema first, so a malformed
    /// message fails here instead of poisoning the stream. Returns
    /// `false` when the call is already over.
    pub async fn send_request(&self, request_json: String) -> Result<bool, String> {
        json_to_dynamic(&self.input, &request_json)?;
        let requests = {
            let guard = self
                .requests
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match &*guard {
                Some(requests) => requests.clone(),
                None => return Ok(false),
            }
        };
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Ok(false),
            sent = requests.send(request_json) => Ok(sent.is_ok()),
        }
    }

    /// Half-closes the request stream: no more requests, responses
    /// keep coming until the server ends the call. For client- and
    /// bidirectional streaming this is what lets the server answer.
    pub fn half_close(&self) {
        *self
            .requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// Aborts the call now; the event stream ends with
    /// `Ended { cancelled: true, .. }`.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

impl std::fmt::Debug for GrpcStreamHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrpcStreamHandle")
            .field("cancelled", &self.cancel.is_cancelled())
            .finish_non_exhaustive()
    }
}

/// Starts a streaming call (server-, client- or bidirectional; a unary
/// method also works and yields its one response as a message).
///
/// Connecting, schema loading and metadata validation happen before
/// this returns, so those failures are the `Err`. After that the call
/// runs in its own task: requests are fed through
/// [`GrpcStreamHandle::send_request`] (bounded by `request_buffer`),
/// response messages arrive on the receiver (bounded by
/// `event_buffer`; while it is full the server is back-pressured).
/// For a server-streaming method the first request sent is the call's
/// request and the queue then closes. Dropping the receiver cancels
/// the call.
#[allow(clippy::too_many_arguments)]
pub async fn start_stream(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    metadata: Vec<(String, String)>,
    options: &GrpcOptions,
    request_buffer: usize,
    event_buffer: usize,
) -> Result<(GrpcStreamHandle, mpsc::Receiver<GrpcStreamEvent>), String> {
    let prepared = prepare(endpoint, tls, service, method, &metadata, options, true).await?;
    let (request_tx, request_rx) = mpsc::channel::<String>(request_buffer.max(1));
    let (event_tx, event_rx) = mpsc::channel::<GrpcStreamEvent>(event_buffer.max(1));
    let cancel = CancellationToken::new();
    let handle = GrpcStreamHandle {
        requests: std::sync::Mutex::new(Some(request_tx)),
        cancel: cancel.clone(),
        input: prepared.method.input(),
    };
    tokio::spawn(run_stream(
        prepared,
        request_rx,
        event_tx,
        cancel,
        options.idle_timeout,
    ));
    Ok((handle, event_rx))
}

/// Services declared in collection `.proto` files, without contacting
/// the server (for servers without reflection).
pub fn services_from_proto(
    files: &[String],
    import_dirs: &[String],
    base_dir: Option<&std::path::Path>,
) -> Result<Vec<GrpcService>, String> {
    let pool = crate::proto::pool_from_proto_files(files, import_dirs, base_dir)?;
    Ok(pool
        .services()
        .map(|service| GrpcService {
            name: service.full_name().to_owned(),
            methods: service
                .methods()
                .map(|method| GrpcMethod {
                    name: method.name().to_owned(),
                    input_type: method.input().full_name().to_owned(),
                    output_type: method.output().full_name().to_owned(),
                    client_streaming: method.is_client_streaming(),
                    server_streaming: method.is_server_streaming(),
                })
                .collect(),
        })
        .collect())
}

/// [`call_unary`] with the schema from collection `.proto` files.
#[allow(clippy::too_many_arguments)]
pub async fn call_unary_with_proto(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
    files: &[String],
    import_dirs: &[String],
    base_dir: Option<std::path::PathBuf>,
) -> Result<String, String> {
    call_unary_with_proto_meta(
        endpoint,
        tls,
        service,
        method,
        request_json,
        metadata,
        files,
        import_dirs,
        base_dir,
    )
    .await
    .map(|res| res.json)
}

/// [`call_unary_with_proto`] returning the response JSON plus status and metadata.
#[allow(clippy::too_many_arguments)]
pub async fn call_unary_with_proto_meta(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
    files: &[String],
    import_dirs: &[String],
    base_dir: Option<std::path::PathBuf>,
) -> Result<GrpcUnaryResponse, String> {
    let pool = crate::proto::pool_from_proto_files(files, import_dirs, base_dir.as_deref())?;
    let channel = connect_channel(&endpoint, tls, &GrpcOptions::default(), false).await?;
    let service_name = service.trim().trim_start_matches('.');
    let method_desc = find_method(&pool, service_name, method)?;
    if method_desc.is_client_streaming() || method_desc.is_server_streaming() {
        return Err(format!(
            "'{}' is a streaming method — streaming calls are not supported yet",
            method_desc.full_name()
        ));
    }
    let message = json_to_dynamic(&method_desc.input(), request_json)?;
    let mut request = Request::new(message);
    *request.metadata_mut() = build_metadata(&metadata)?;
    let path = format!("/{service_name}/{}", method_desc.name())
        .parse()
        .map_err(|_| "That service and method do not form a valid gRPC path".to_owned())?;
    let mut grpc = configure(tonic::client::Grpc::new(channel), &GrpcOptions::default());
    let codec = DynamicCodec {
        output: method_desc.output(),
    };
    let response = grpc
        .unary(request, path, codec)
        .await
        .map_err(|e| status_error(&e))?;
    let meta = metadata_pairs(response.metadata());
    let json = dynamic_to_json(response.get_ref())?;
    Ok(GrpcUnaryResponse {
        json,
        status: "0 OK".to_owned(),
        metadata: meta,
    })
}

/// Runs a streaming call to completion collecting its response
/// messages, for callers that do not need them live. At most
/// `max_messages` are kept; one more ends the call with an error
/// rather than buffering without bound.
#[allow(clippy::too_many_arguments)]
pub async fn call_streaming_collect(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_jsons: Vec<String>,
    metadata: Vec<(String, String)>,
    options: &GrpcOptions,
    max_messages: usize,
) -> Result<Vec<String>, String> {
    let (handle, mut events) =
        start_stream(endpoint, tls, service, method, metadata, options, 16, 64).await?;
    let feeder = tokio::spawn(async move {
        for json in request_jsons {
            match handle.send_request(json).await {
                Ok(true) => {}
                Ok(false) => break,
                Err(err) => return Err(err),
            }
        }
        handle.half_close();
        // Keep the handle (and its cancel token) alive until the call
        // ends; dropping it would half-close only, but the token must
        // not fire.
        std::future::pending::<()>().await;
        Ok(())
    });
    let mut messages = Vec::new();
    let mut outcome = Ok(());
    while let Some(event) = events.recv().await {
        match event {
            GrpcStreamEvent::Headers(_) => {}
            GrpcStreamEvent::Message(json) => {
                if messages.len() >= max_messages {
                    outcome = Err(format!(
                        "the stream produced more than {max_messages} messages"
                    ));
                    break;
                }
                messages.push(json);
            }
            GrpcStreamEvent::Ended { error, .. } => {
                if let Some(error) = error {
                    outcome = Err(error);
                }
                break;
            }
        }
    }
    feeder.abort();
    outcome.map(|()| messages)
}

/// The request messages an editor text carries: a JSON array is one
/// message per element, otherwise each non-blank line is one message
/// (NDJSON), and an empty text is one empty object. A pretty-printed
/// single object spanning lines is recognised as one message.
pub fn parse_request_messages(text: &str) -> Result<Vec<String>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(vec!["{}".to_owned()]);
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return Ok(match value {
            serde_json::Value::Array(items) => {
                if items.is_empty() {
                    vec!["{}".to_owned()]
                } else {
                    items.iter().map(serde_json::Value::to_string).collect()
                }
            }
            other => vec![other.to_string()],
        });
    }
    let mut messages = Vec::new();
    for (index, line) in trimmed.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        serde_json::from_str::<serde_json::Value>(line)
            .map_err(|err| format!("request message {} is not valid JSON: {err}", index + 1))?;
        messages.push(line.to_owned());
    }
    if messages.is_empty() {
        return Ok(vec!["{}".to_owned()]);
    }
    Ok(messages)
}

/// A call ready to run: channel dialled, method resolved, metadata built.
struct Prepared {
    channel: Channel,
    method: MethodDescriptor,
    path: tonic::codegen::http::uri::PathAndQuery,
    metadata: MetadataMap,
    max_message_bytes: Option<usize>,
    gzip: bool,
}

async fn prepare(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    metadata: &[(String, String)],
    options: &GrpcOptions,
    streaming: bool,
) -> Result<Prepared, String> {
    let channel = connect_channel(&endpoint, tls, options, streaming).await?;
    let service_name = service.trim().trim_start_matches('.');
    let pool = match local_pool(&options.schema).await? {
        Some(pool) => pool,
        None => {
            let mut reflection = Reflection::connect(channel.clone()).await?;
            reflection.fetch_pool(service_name).await?
        }
    };
    let method_desc = find_method(&pool, service_name, method)?;
    let path = format!("/{service_name}/{}", method_desc.name())
        .parse()
        .map_err(|_| "That service and method do not form a valid gRPC path".to_owned())?;
    Ok(Prepared {
        channel,
        method: method_desc,
        path,
        metadata: build_metadata(metadata)?,
        max_message_bytes: options.max_message_bytes,
        gzip: options.gzip,
    })
}

/// The owning task of a streaming call.
#[allow(clippy::too_many_lines)] // one streaming call's whole life, in wire order
async fn run_stream(
    prepared: Prepared,
    mut request_rx: mpsc::Receiver<String>,
    events: mpsc::Sender<GrpcStreamEvent>,
    cancel: CancellationToken,
    idle_timeout: Option<Duration>,
) {
    let Prepared {
        channel,
        method,
        path,
        metadata,
        max_message_bytes,
        gzip,
    } = prepared;
    let codec = DynamicCodec {
        output: method.output(),
    };
    let mut grpc = configure(
        tonic::client::Grpc::new(channel),
        &GrpcOptions {
            max_message_bytes,
            gzip,
            ..GrpcOptions::default()
        },
    );
    if let Err(err) = grpc.ready().await {
        let _ = events
            .send(GrpcStreamEvent::Ended {
                error: Some(format!("The gRPC connection is not ready: {err}")),
                cancelled: false,
                trailers: Vec::new(),
            })
            .await;
        return;
    }
    let input = method.input();

    // The request stream the codec encodes: JSON in, dynamic messages
    // out. Each was validated by the handle, so a parse failure here
    // can only be a race with cancellation; it becomes an empty
    // message rather than a panic.
    let request_stream = |rx: mpsc::Receiver<String>| {
        ReceiverStream::new(rx).map(move |json| {
            json_to_dynamic(&input, &json).unwrap_or_else(|_| DynamicMessage::new(input.clone()))
        })
    };

    let ended = |error: Option<String>, cancelled: bool, trailers: Vec<(String, String)>| {
        GrpcStreamEvent::Ended {
            error,
            cancelled,
            trailers,
        }
    };

    if !method.is_client_streaming() && !method.is_server_streaming() {
        // Unary through the streaming shape: one request, one message.
        let Some(json) = next_request(&mut request_rx, &cancel, idle_timeout).await else {
            let _ = events.send(ended(None, true, Vec::new())).await;
            return;
        };
        drop(request_rx);
        let message = match json_to_dynamic(&method.input(), &json) {
            Ok(message) => message,
            Err(err) => {
                let _ = events.send(ended(Some(err), false, Vec::new())).await;
                return;
            }
        };
        let mut request = Request::new(message);
        *request.metadata_mut() = metadata;
        let call = grpc.unary(request, path, codec);
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = events.send(ended(None, true, Vec::new())).await;
            }
            () = events.closed() => {}
            response = call => match response {
                Ok(response) => {
                    let headers = metadata_pairs(response.metadata());
                    let _ = events.send(GrpcStreamEvent::Headers(headers)).await;
                    match dynamic_to_json(response.get_ref()) {
                        Ok(json) => {
                            let _ = events.send(GrpcStreamEvent::Message(json)).await;
                            let _ = events.send(ended(None, false, Vec::new())).await;
                        }
                        Err(err) => {
                            let _ = events.send(ended(Some(err), false, Vec::new())).await;
                        }
                    }
                }
                Err(status) => {
                    let _ = events
                        .send(ended(Some(status_error(&status)), false, Vec::new()))
                        .await;
                }
            },
        }
        return;
    }

    if method.is_client_streaming() && !method.is_server_streaming() {
        let mut request = Request::new(request_stream(request_rx));
        *request.metadata_mut() = metadata;
        let call = grpc.client_streaming(request, path, codec);
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = events.send(ended(None, true, Vec::new())).await;
            }
            () = events.closed() => {}
            response = call => match response {
                Ok(response) => {
                    let headers = metadata_pairs(response.metadata());
                    let _ = events.send(GrpcStreamEvent::Headers(headers)).await;
                    match dynamic_to_json(response.get_ref()) {
                        Ok(json) => {
                            let _ = events.send(GrpcStreamEvent::Message(json)).await;
                            let _ = events.send(ended(None, false, Vec::new())).await;
                        }
                        Err(err) => {
                            let _ = events.send(ended(Some(err), false, Vec::new())).await;
                        }
                    }
                }
                Err(status) => {
                    let _ = events
                        .send(ended(Some(status_error(&status)), false, Vec::new()))
                        .await;
                }
            },
        }
        return;
    }

    // Server-streaming or bidirectional: a response stream to drain.
    let response = if method.is_client_streaming() {
        let mut request = Request::new(request_stream(request_rx));
        *request.metadata_mut() = metadata;
        let call = grpc.streaming(request, path, codec);
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = events.send(ended(None, true, Vec::new())).await;
                return;
            }
            () = events.closed() => return,
            response = call => response,
        }
    } else {
        let Some(json) = next_request(&mut request_rx, &cancel, idle_timeout).await else {
            let _ = events.send(ended(None, true, Vec::new())).await;
            return;
        };
        // One request is the whole input; closing the queue makes any
        // further send report the call as not accepting requests.
        drop(request_rx);
        let message = match json_to_dynamic(&method.input(), &json) {
            Ok(message) => message,
            Err(err) => {
                let _ = events.send(ended(Some(err), false, Vec::new())).await;
                return;
            }
        };
        let mut request = Request::new(message);
        *request.metadata_mut() = metadata;
        let call = grpc.server_streaming(request, path, codec);
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = events.send(ended(None, true, Vec::new())).await;
                return;
            }
            () = events.closed() => return,
            response = call => response,
        }
    };
    let mut streaming = match response {
        Ok(response) => {
            let headers = metadata_pairs(response.metadata());
            if events
                .send(GrpcStreamEvent::Headers(headers))
                .await
                .is_err()
            {
                return;
            }
            response.into_inner()
        }
        Err(status) => {
            let _ = events
                .send(ended(Some(status_error(&status)), false, Vec::new()))
                .await;
            return;
        }
    };
    loop {
        let next = async {
            match idle_timeout {
                Some(idle) => tokio::time::timeout(idle, streaming.next()).await,
                None => Ok(streaming.next().await),
            }
        };
        let item = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = events.send(ended(None, true, Vec::new())).await;
                return;
            }
            () = events.closed() => return,
            item = next => item,
        };
        match item {
            Err(_) => {
                let _ = events
                    .send(ended(
                        Some(format!(
                            "no response message for {}s; treating the stream as dead",
                            idle_timeout.map_or(0, |d| d.as_secs())
                        )),
                        false,
                        Vec::new(),
                    ))
                    .await;
                return;
            }
            Ok(Some(Ok(message))) => match dynamic_to_json(&message) {
                Ok(json) => {
                    // Awaiting here back-pressures the server while
                    // the listener is behind.
                    let sent = tokio::select! {
                        biased;
                        () = cancel.cancelled() => {
                            let _ = events.send(ended(None, true, Vec::new())).await;
                            return;
                        }
                        sent = events.send(GrpcStreamEvent::Message(json)) => sent,
                    };
                    if sent.is_err() {
                        return;
                    }
                }
                Err(err) => {
                    let _ = events.send(ended(Some(err), false, Vec::new())).await;
                    return;
                }
            },
            Ok(Some(Err(status))) => {
                let _ = events
                    .send(ended(Some(status_error(&status)), false, Vec::new()))
                    .await;
                return;
            }
            Ok(None) => {
                let trailers = streaming
                    .trailers()
                    .await
                    .ok()
                    .flatten()
                    .map_or_else(Vec::new, |map| metadata_pairs(&map));
                let _ = events.send(ended(None, false, trailers)).await;
                return;
            }
        }
    }
}

/// The first request of a server-streaming/unary call, honouring cancel
/// and the idle timeout. `None` means the call was abandoned before it
/// started.
async fn next_request(
    request_rx: &mut mpsc::Receiver<String>,
    cancel: &CancellationToken,
    idle_timeout: Option<Duration>,
) -> Option<String> {
    let wait = async {
        match idle_timeout {
            Some(idle) => tokio::time::timeout(idle, request_rx.recv())
                .await
                .ok()
                .flatten(),
            None => request_rx.recv().await,
        }
    };
    tokio::select! {
        biased;
        () = cancel.cancelled() => None,
        json = wait => json,
    }
}

/// Metadata as display pairs; binary values are base64, as they were
/// entered.
fn metadata_pairs(map: &MetadataMap) -> Vec<(String, String)> {
    use tonic::metadata::KeyAndValueRef;
    map.iter()
        .map(|entry| match entry {
            KeyAndValueRef::Ascii(key, value) => (
                key.as_str().to_owned(),
                value.to_str().unwrap_or_default().to_owned(),
            ),
            KeyAndValueRef::Binary(key, value) => (
                key.as_str().to_owned(),
                String::from_utf8_lossy(value.as_encoded_bytes()).into_owned(),
            ),
        })
        .collect()
}

/// Connects to `endpoint`, choosing the scheme from the address or `tls`.
/// A streaming channel carries no whole-call timeout.
async fn connect_channel(
    endpoint: &str,
    tls: bool,
    options: &GrpcOptions,
    streaming: bool,
) -> Result<Channel, String> {
    let uri = normalize_endpoint(endpoint, tls)?;
    let mut builder = Endpoint::from_shared(uri.clone())
        .map_err(|e| format!("That gRPC endpoint is not valid: {e}"))?;
    if uri.starts_with("https://") {
        ensure_crypto_provider();
        let mut tls_config = ClientTlsConfig::new().with_native_roots();
        if let Some(ca) = &options.ca_cert_pem {
            tls_config = tls_config.ca_certificate(Certificate::from_pem(ca));
        }
        match (&options.client_cert_pem, &options.client_key_pem) {
            (Some(cert), Some(key)) => {
                tls_config = tls_config.identity(Identity::from_pem(cert, key));
            }
            (Some(_), None) => {
                return Err(
                    "A client certificate is set without its key: set both, or neither".into(),
                );
            }
            (None, Some(_)) => {
                return Err(
                    "A client key is set without its certificate: set both, or neither".into(),
                );
            }
            (None, None) => {}
        }
        builder = builder
            .tls_config(tls_config)
            .map_err(|e| format!("Could not set up TLS for the gRPC connection: {e}"))?;
    }
    builder = builder.connect_timeout(options.connect_timeout);
    if !streaming && let Some(timeout) = options.call_timeout {
        builder = builder.timeout(timeout);
    }
    builder.connect().await.map_err(|e| {
        format!("Could not reach the gRPC server — check the address and that it speaks gRPC: {e}")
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

// ── Schema sources ──────────────────────────────────────────────────────

/// The pool a local schema describes, or `None` for reflection.
async fn local_pool(schema: &GrpcSchema) -> Result<Option<DescriptorPool>, String> {
    match schema {
        GrpcSchema::Reflection => Ok(None),
        GrpcSchema::DescriptorSet(bytes) => pool_from_descriptor_set(bytes).map(Some),
        GrpcSchema::ProtoFiles(paths) => {
            let paths = paths.clone();
            tokio::task::spawn_blocking(move || pool_from_proto_files(&paths))
                .await
                .map_err(|err| format!("Compiling the .proto files failed: {err}"))?
                .map(Some)
        }
    }
}

/// Largest descriptor set accepted, so a wrong file cannot exhaust
/// memory before it is even parsed.
const MAX_DESCRIPTOR_BYTES: usize = 16 * 1024 * 1024;

/// A pool from descriptor-set bytes (or one encoded file descriptor).
pub fn pool_from_descriptor_set(bytes: &[u8]) -> Result<DescriptorPool, String> {
    if bytes.len() > MAX_DESCRIPTOR_BYTES {
        return Err(format!(
            "That descriptor set is {} bytes; the limit is {MAX_DESCRIPTOR_BYTES}",
            bytes.len()
        ));
    }
    if let Ok(set) = prost_types::FileDescriptorSet::decode(bytes)
        && !set.file.is_empty()
    {
        let chunks: Vec<Vec<u8>> = set.file.iter().map(Message::encode_to_vec).collect();
        return pool_from_file_bytes(&chunks);
    }
    if let Ok(file) = prost_types::FileDescriptorProto::decode(bytes)
        && file.name.is_some()
    {
        return pool_from_file_bytes(&[file.encode_to_vec()]);
    }
    Err(
        "That file is not a descriptor set (protoc --descriptor_set_out) \
         or an encoded file descriptor"
            .into(),
    )
}

/// A pool from local `.proto` files, compiled with imports resolved
/// relative to each file's folder (and the working directory).
pub fn pool_from_proto_files(paths: &[PathBuf]) -> Result<DescriptorPool, String> {
    if paths.is_empty() {
        return Err("No .proto file was given".into());
    }
    let mut includes: Vec<PathBuf> = Vec::new();
    for path in paths {
        if !path.is_file() {
            return Err(format!(
                "That .proto file does not exist: {}",
                path.display()
            ));
        }
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let parent = parent.to_path_buf();
            if !includes.contains(&parent) {
                includes.push(parent);
            }
        }
    }
    if includes.is_empty() {
        includes.push(PathBuf::from("."));
    }
    let set = protox::compile(paths, &includes)
        .map_err(|err| format!("Could not compile the .proto files: {err}"))?;
    let chunks: Vec<Vec<u8>> = set.file.iter().map(Message::encode_to_vec).collect();
    pool_from_file_bytes(&chunks)
}

/// Services a local schema describes, without any connection: the
/// discovery half of a `.proto`/descriptor workflow.
pub fn services_from_schema(schema: &GrpcSchema) -> Result<Vec<GrpcService>, String> {
    let pool = match schema {
        GrpcSchema::Reflection => {
            return Err("Reflection needs a server; there is no local schema".into());
        }
        GrpcSchema::DescriptorSet(bytes) => pool_from_descriptor_set(bytes)?,
        GrpcSchema::ProtoFiles(paths) => pool_from_proto_files(paths)?,
    };
    Ok(services_from_pool(&pool))
}

// ── Reflection (v1, with v1alpha fallback) ──────────────────────────────

/// A reflection failure, keeping the status code so the caller can tell
/// "this version is not served" (fall back) from a real failure.
struct ReflectionError {
    message: String,
    code: Option<Code>,
}

impl From<ReflectionError> for String {
    fn from(err: ReflectionError) -> String {
        err.message
    }
}

/// One reflection client, whichever version the server speaks. The two
/// protocol versions have identical message shapes under different
/// service names, so each operation is written once per version by the
/// macro below and dispatched here.
enum Reflection {
    /// The `v1` client and the service list its probe already fetched.
    V1(
        tonic_reflection::pb::v1::server_reflection_client::ServerReflectionClient<Channel>,
        Option<Vec<String>>,
    ),
    V1Alpha(
        tonic_reflection::pb::v1alpha::server_reflection_client::ServerReflectionClient<Channel>,
    ),
}

impl Reflection {
    /// Connects reflection, probing `v1` first and falling back to
    /// `v1alpha` only when the server says `v1` is not implemented —
    /// the answer older servers give. Any other `v1` failure stands.
    async fn connect(channel: Channel) -> Result<Self, String> {
        let mut v1 = Reflection::V1(
            tonic_reflection::pb::v1::server_reflection_client::ServerReflectionClient::new(
                channel.clone(),
            ),
            None,
        );
        match v1.list_services().await {
            Ok(names) => {
                if let Reflection::V1(_, probed) = &mut v1 {
                    *probed = Some(names);
                }
                Ok(v1)
            }
            Err(err) if err.code == Some(Code::Unimplemented) => Ok(Reflection::V1Alpha(
                tonic_reflection::pb::v1alpha::server_reflection_client::ServerReflectionClient::new(
                    channel,
                ),
            )),
            Err(err) => Err(err.message),
        }
    }

    async fn list_services(&mut self) -> Result<Vec<String>, ReflectionError> {
        if let Reflection::V1(_, probed) = self
            && let Some(names) = probed.take()
        {
            return Ok(names);
        }
        macro_rules! list {
            ($client:expr, $pb:ident, $marker:ident) => {{
                let response = reflection_once::<$marker>(
                    $client,
                    tonic_reflection::pb::$pb::server_reflection_request::MessageRequest::ListServices(
                        String::new(),
                    ),
                )
                .await?;
                match response {
                    tonic_reflection::pb::$pb::server_reflection_response::MessageResponse::ListServicesResponse(list) => {
                        Ok(list
                            .service
                            .iter()
                            .map(|entry| entry.name.trim().trim_start_matches('.').to_owned())
                            .filter(|name| !name.is_empty())
                            .collect())
                    }
                    _ => Err(ReflectionError {
                        message: "The server's reflection service answered with something unexpected"
                            .into(),
                        code: None,
                    }),
                }
            }};
        }
        match self {
            Reflection::V1(client, _) => list!(client, v1, V1),
            Reflection::V1Alpha(client) => list!(client, v1alpha, V1Alpha),
        }
    }

    /// Fetches the file descriptors defining `symbol` (plus their
    /// dependencies, which reflection returns alongside) and builds a
    /// descriptor pool from them.
    async fn fetch_pool(&mut self, symbol: &str) -> Result<DescriptorPool, String> {
        macro_rules! fetch {
            ($client:expr, $pb:ident, $marker:ident) => {{
                let response = reflection_once::<$marker>(
                    $client,
                    tonic_reflection::pb::$pb::server_reflection_request::MessageRequest::FileContainingSymbol(
                        symbol.to_owned(),
                    ),
                )
                .await
                .map_err(|err| {
                    format!(
                        "Could not fetch the schema for '{symbol}' from the server: {}",
                        err.message
                    )
                })?;
                match response {
                    tonic_reflection::pb::$pb::server_reflection_response::MessageResponse::FileDescriptorResponse(files) => {
                        pool_from_file_bytes(&files.file_descriptor_proto)
                    }
                    _ => Err(format!("The server did not return a schema for '{symbol}'")),
                }
            }};
        }
        match self {
            Reflection::V1(client, _) => fetch!(client, v1, V1),
            Reflection::V1Alpha(client) => fetch!(client, v1alpha, V1Alpha),
        }
    }
}

macro_rules! reflection_once_impl {
    ($name:ident, $pb:ident) => {
        async fn $name(
            client: &mut tonic_reflection::pb::$pb::server_reflection_client::ServerReflectionClient<
                Channel,
            >,
            request: tonic_reflection::pb::$pb::server_reflection_request::MessageRequest,
        ) -> Result<
            tonic_reflection::pb::$pb::server_reflection_response::MessageResponse,
            ReflectionError,
        > {
            let (tx, rx) = mpsc::channel(1);
            let sent = tonic_reflection::pb::$pb::ServerReflectionRequest {
                host: String::new(),
                message_request: Some(request),
            };
            if tx.send(sent).await.is_err() {
                return Err(ReflectionError {
                    message: "Could not send the reflection request".into(),
                    code: None,
                });
            }
            let mut responses = client
                .server_reflection_info(Request::new(ReceiverStream::new(rx)))
                .await
                .map_err(|status| ReflectionError {
                    message: status_error(&status),
                    code: Some(status.code()),
                })?
                .into_inner();
            let first = responses.next().await;
            drop(tx);
            match first {
                Some(Ok(response)) => match response.message_response {
                    Some(
                        tonic_reflection::pb::$pb::server_reflection_response::MessageResponse::ErrorResponse(
                            error,
                        ),
                    ) => Err(ReflectionError {
                        message: format!(
                            "The server answered the reflection request with an error ({}): {}",
                            error.error_code, error.error_message
                        ),
                        code: Some(Code::from_i32(error.error_code)),
                    }),
                    Some(other) => Ok(other),
                    None => Err(ReflectionError {
                        message: "The server answered the reflection request without a result"
                            .into(),
                        code: None,
                    }),
                },
                Some(Err(status)) => Err(ReflectionError {
                    message: status_error(&status),
                    code: Some(status.code()),
                }),
                None => Err(ReflectionError {
                    message: "The server closed the reflection stream without answering".into(),
                    code: None,
                }),
            }
        }
    };
}

reflection_once_impl!(reflection_once_v1, v1);
reflection_once_impl!(reflection_once_v1alpha, v1alpha);

/// Dispatch shim so the macros above can name one function per version
/// through a type parameter that is only ever `v1`/`v1alpha` markers.
/// (Kept tiny on purpose: the real work is in the generated functions.)
mod reflection_dispatch {
    pub(crate) struct V1;
    pub(crate) struct V1Alpha;
}

use reflection_dispatch::{V1, V1Alpha};

trait ReflectionOnce {
    type Client;
    type MessageRequest;
    type MessageResponse;
    fn once(
        client: &mut Self::Client,
        request: Self::MessageRequest,
    ) -> impl std::future::Future<Output = Result<Self::MessageResponse, ReflectionError>> + Send;
}

impl ReflectionOnce for V1 {
    type Client =
        tonic_reflection::pb::v1::server_reflection_client::ServerReflectionClient<Channel>;
    type MessageRequest = tonic_reflection::pb::v1::server_reflection_request::MessageRequest;
    type MessageResponse = tonic_reflection::pb::v1::server_reflection_response::MessageResponse;
    fn once(
        client: &mut Self::Client,
        request: Self::MessageRequest,
    ) -> impl std::future::Future<Output = Result<Self::MessageResponse, ReflectionError>> + Send
    {
        reflection_once_v1(client, request)
    }
}

impl ReflectionOnce for V1Alpha {
    type Client =
        tonic_reflection::pb::v1alpha::server_reflection_client::ServerReflectionClient<Channel>;
    type MessageRequest = tonic_reflection::pb::v1alpha::server_reflection_request::MessageRequest;
    type MessageResponse =
        tonic_reflection::pb::v1alpha::server_reflection_response::MessageResponse;
    fn once(
        client: &mut Self::Client,
        request: Self::MessageRequest,
    ) -> impl std::future::Future<Output = Result<Self::MessageResponse, ReflectionError>> + Send
    {
        reflection_once_v1alpha(client, request)
    }
}

async fn reflection_once<V: ReflectionOnce>(
    client: &mut V::Client,
    request: V::MessageRequest,
) -> Result<V::MessageResponse, ReflectionError> {
    V::once(client, request).await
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
            return Err("The schema is incomplete or unreadable (some files it \
                 referenced were missing)"
                .into());
        }
        pending = remaining;
    }
    Ok(pool)
}

fn find_service(pool: &DescriptorPool, service: &str) -> Result<ServiceDescriptor, String> {
    let name = service.trim().trim_start_matches('.');
    pool.get_service_by_name(name)
        .ok_or_else(|| format!("Service '{name}' was not found in the schema"))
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

/// Metadata entries as a map. A `-bin` key's value is base64 (standard
/// or URL-safe, padded or not) decoded to binary metadata; other values
/// must be plain ASCII. Duplicate keys are appended, as gRPC allows.
fn build_metadata(entries: &[(String, String)]) -> Result<MetadataMap, String> {
    let mut map = MetadataMap::new();
    for (name, value) in entries {
        let key = name.trim().to_ascii_lowercase();
        if key.ends_with("-bin") {
            let parsed_key: BinaryMetadataKey = key
                .parse()
                .map_err(|_| format!("Invalid metadata name '{name}'"))?;
            let bytes = decode_base64(value).ok_or_else(|| {
                format!("Invalid value for binary metadata '{name}' — expected base64")
            })?;
            map.append_bin(parsed_key, BinaryMetadataValue::from_bytes(&bytes));
        } else {
            let parsed_key: AsciiMetadataKey = key
                .parse()
                .map_err(|_| format!("Invalid metadata name '{name}'"))?;
            // `AsciiMetadataValue` also accepts obs-text bytes; the
            // editor contract is plain ASCII, binary goes in `-bin`.
            if !value.is_ascii() {
                return Err(format!(
                    "Invalid value for metadata '{name}' — only plain ASCII text is \
                     supported (use a '-bin' key with a base64 value for binary data)"
                ));
            }
            let parsed: AsciiMetadataValue = value.parse().map_err(|_| {
                format!(
                    "Invalid value for metadata '{name}' — only plain ASCII text is \
                     supported (use a '-bin' key with a base64 value for binary data)"
                )
            })?;
            map.append(parsed_key, parsed);
        }
    }
    Ok(map)
}

/// Base64 in any of the spellings a user is likely to paste: standard
/// or URL-safe alphabet, with or without padding.
fn decode_base64(value: &str) -> Option<Vec<u8>> {
    let trimmed = value.trim();
    if let Ok(bytes) = general_purpose::STANDARD.decode(trimmed) {
        return Some(bytes);
    }
    let mut normalized: String = trimmed
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    while !normalized.len().is_multiple_of(4) {
        normalized.push('=');
    }
    general_purpose::STANDARD.decode(normalized).ok()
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
    let mut text = if message.is_empty() {
        format!("The gRPC call failed ({code})")
    } else {
        format!("The gRPC call failed ({code}): {message}")
    };
    // Trailer metadata and binary details are where servers put the
    // actionable part (quota, retry hints, google.rpc.Status);
    // dropping them left only a bare code. Sensitive names redact.
    let trailers: Vec<String> = metadata_pairs(status.metadata())
        .into_iter()
        .map(|(name, value)| {
            if is_sensitive_metadata(&name) {
                format!("{name}: <redacted>")
            } else {
                format!("{name}: {value}")
            }
        })
        .collect();
    if !trailers.is_empty() {
        text.push_str(&format!(" [{}]", trailers.join(", ")));
    }
    if !status.details().is_empty() {
        text.push_str(&format!(
            " ({} bytes of status details)",
            status.details().len()
        ));
    }
    text
}

fn is_sensitive_metadata(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "authorization",
        "cookie",
        "token",
        "secret",
        "password",
        "api-key",
        "apikey",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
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
    pub(super) fn test_file() -> FileDescriptorProto {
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
                method: vec![MethodDescriptorProto {
                    name: Some("SayHello".into()),
                    input_type: Some(".test.v1.HelloRequest".into()),
                    output_type: Some(".test.v1.HelloReply".into()),
                    client_streaming: Some(false),
                    server_streaming: Some(false),
                    ..Default::default()
                }],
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

#[cfg(test)]
mod protocol_tests {
    use super::*;

    #[test]
    fn binary_metadata_decodes_base64_spellings() {
        let map = build_metadata(&[
            ("x-trace-bin".into(), "AAEC".into()),
            ("x-other-bin".into(), "-_8".into()),
            ("x-name".into(), "nyawit".into()),
            ("x-name".into(), "second".into()),
        ])
        .unwrap();
        let pairs = metadata_pairs(&map);
        assert!(
            pairs.contains(&("x-trace-bin".into(), "AAEC".into())),
            "{pairs:?}"
        );
        // URL-safe unpadded input is re-encoded in the standard
        // alphabet (tonic's own spelling drops the padding).
        assert!(
            pairs.contains(&("x-other-bin".into(), "+/8".into())),
            "{pairs:?}"
        );
        assert_eq!(
            pairs.iter().filter(|(k, _)| k == "x-name").count(),
            2,
            "duplicate keys append"
        );
        let err = build_metadata(&[("x-trace-bin".into(), "not base64!!".into())]).unwrap_err();
        assert!(err.contains("base64"), "{err}");
        let err = build_metadata(&[("x-name".into(), "héllo".into())]).unwrap_err();
        assert!(err.contains("-bin"), "{err}");
    }

    #[test]
    fn request_messages_parse_array_ndjson_and_single_object() {
        assert_eq!(parse_request_messages("").unwrap(), ["{}"]);
        assert_eq!(
            parse_request_messages(r#"{"a":1}"#).unwrap(),
            [r#"{"a":1}"#]
        );
        assert_eq!(
            parse_request_messages("{\n  \"a\": 1\n}").unwrap(),
            [r#"{"a":1}"#],
            "a pretty object is one message"
        );
        assert_eq!(
            parse_request_messages(r#"[{"a":1},{"b":2}]"#).unwrap(),
            [r#"{"a":1}"#, r#"{"b":2}"#]
        );
        assert_eq!(
            parse_request_messages("{\"a\":1}\n\n{\"b\":2}\n").unwrap(),
            [r#"{"a":1}"#, r#"{"b":2}"#]
        );
        assert!(parse_request_messages("{\"a\":1}\nnope").is_err());
    }

    #[test]
    fn a_descriptor_set_describes_its_services() {
        let set = prost_types::FileDescriptorSet {
            file: vec![tests::test_file()],
        };
        let services =
            services_from_schema(&GrpcSchema::DescriptorSet(set.encode_to_vec())).unwrap();
        assert_eq!(services.len(), 1);
        assert_eq!(services[0].name, "test.v1.Greeter");
        assert_eq!(services[0].methods[0].name, "SayHello");
        assert!(services_from_schema(&GrpcSchema::DescriptorSet(vec![1, 2, 3])).is_err());
        assert!(services_from_schema(&GrpcSchema::Reflection).is_err());
    }

    #[test]
    fn a_local_proto_file_compiles_with_its_imports() {
        let dir =
            std::env::temp_dir().join(format!("nyawit-grpc-proto-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("types.proto"),
            "syntax = \"proto3\";\npackage demo.v1;\nmessage Ping { string text = 1; }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("echo.proto"),
            "syntax = \"proto3\";\npackage demo.v1;\nimport \"types.proto\";\n\
             service Echo {\n  rpc Say(Ping) returns (Ping);\n\
             \x20 rpc Watch(Ping) returns (stream Ping);\n\
             \x20 rpc Upload(stream Ping) returns (Ping);\n\
             \x20 rpc Chat(stream Ping) returns (stream Ping);\n}\n",
        )
        .unwrap();
        let services =
            services_from_schema(&GrpcSchema::ProtoFiles(vec![dir.join("echo.proto")])).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(services.len(), 1);
        let methods = &services[0].methods;
        assert_eq!(methods.len(), 4);
        assert!(
            methods
                .iter()
                .any(|m| m.name == "Watch" && m.server_streaming)
        );
        assert!(
            methods
                .iter()
                .any(|m| m.name == "Upload" && m.client_streaming)
        );
        assert!(
            methods
                .iter()
                .any(|m| m.name == "Chat" && m.client_streaming && m.server_streaming)
        );
    }
}
