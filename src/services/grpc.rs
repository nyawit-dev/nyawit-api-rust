//! gRPC calls for the app, over the `nyawit_http::grpc` engine.
//!
//! Deliberately thin: it re-exports the engine's discovered-schema types,
//! translates the tab's `grpc://`/`grpcs://` URL scheme to the
//! host[:port] + TLS pair the engine takes, builds the engine options from the tab's
//! local-schema path and the app's TLS settings (custom CA and mTLS
//! identity are shared with HTTP), and forwards discover/call/stream.

use std::path::PathBuf;
use std::sync::Arc;

pub use nyawit_http::grpc::{
    GrpcMethod, GrpcOptions, GrpcSchema, GrpcService, GrpcStreamEvent, GrpcStreamHandle,
    GrpcUnaryResponse,
};

/// Classify a raw gRPC error string into a clear category so users can tell
/// connection, proxy, TLS, reflection, and timeout failures apart at a glance.
pub fn classify_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let trimmed = raw.trim();
    if lower.starts_with("proxy error:")
        || lower.starts_with("tls error:")
        || lower.starts_with("timeout:")
        || lower.starts_with("reflection error:")
        || lower.starts_with("connection failed:")
    {
        return trimmed.to_owned();
    }
    let category = if lower.contains("proxy") || lower.contains("407") || lower.contains("tunnel") {
        Some("Proxy error")
    } else if lower.contains("tls")
        || lower.contains("ssl")
        || lower.contains("certificate")
        || lower.contains("handshake")
        || lower.contains("webpki")
        || lower.contains("unknown issuer")
        || lower.contains("self-signed")
        || lower.contains("x509")
        || lower.contains("bad signature")
    {
        Some("TLS error")
    } else if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("deadline exceeded")
        || lower.contains("deadline_exceeded")
    {
        Some("Timeout")
    } else if lower.contains("reflection")
        || lower.contains("unimplemented")
        || lower.contains("unknown service")
    {
        Some("Reflection error")
    } else if lower.contains("connection refused")
        || lower.contains("failed to lookup")
        || lower.contains("dns")
        || lower.contains("network unreachable")
        || lower.contains("host unreachable")
        || lower.contains("broken pipe")
        || lower.contains("reset by peer")
        || lower.contains("connect error")
        || lower.contains("transport error")
        || lower.contains("not ready")
    {
        Some("Connection failed")
    } else {
        None
    };
    match category {
        Some(cat) => format!("{cat}: {trimmed}"),
        None => trimmed.to_owned(),
    }
}

/// Extract a short gRPC status code label from an error message when present.
pub fn extract_status(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    for (needle, label) in [
        ("deadline_exceeded", "4 DEADLINE_EXCEEDED"),
        ("deadline exceeded", "4 DEADLINE_EXCEEDED"),
        ("unauthenticated", "16 UNAUTHENTICATED"),
        ("permission_denied", "7 PERMISSION_DENIED"),
        ("permission denied", "7 PERMISSION_DENIED"),
        ("invalid_argument", "3 INVALID_ARGUMENT"),
        ("invalid argument", "3 INVALID_ARGUMENT"),
        ("not_found", "5 NOT_FOUND"),
        ("not found", "5 NOT_FOUND"),
        ("already_exists", "6 ALREADY_EXISTS"),
        ("already exists", "6 ALREADY_EXISTS"),
        ("resource_exhausted", "8 RESOURCE_EXHAUSTED"),
        ("unimplemented", "12 UNIMPLEMENTED"),
        ("unavailable", "14 UNAVAILABLE"),
        ("cancelled", "1 CANCELLED"),
        ("canceled", "1 CANCELLED"),
        ("internal", "13 INTERNAL"),
    ] {
        if lower.contains(needle) {
            return Some(label.to_owned());
        }
    }
    None
}

/// Live JSON validation for the gRPC request editor. Returns a concise error
/// message while the user is typing invalid JSON; `None` when valid.
pub fn validate_request_json(text: &str, streaming: bool) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if streaming {
        return request_messages(trimmed).err();
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(serde_json::Value::Object(_)) => None,
        Ok(_) => Some("Request JSON must be an object ({ ... })".to_owned()),
        Err(err) => Some(format!(
            "Invalid JSON at line {}, column {}: {}",
            err.line(),
            err.column(),
            err
        )),
    }
}

/// The endpoint and TLS flag for `url`: `grpcs://` strips to its host[:port]
/// with TLS on, `grpc://` with TLS off (case-insensitively, leading spaces
/// ignored, mirroring `RequestTabState::is_grpc`). Anything else — a bare
/// `host:port` or an `http://`/`https://` address — passes through trimmed
/// with TLS off; the engine accepts those forms too.
pub fn endpoint_and_tls(url: &str) -> (String, bool) {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    // Slice the original (not the lowercased copy) so the host keeps its
    // case; the prefixes are ASCII, so the offsets are char boundaries.
    if lower.starts_with("grpcs://") {
        (trimmed["grpcs://".len()..].to_owned(), true)
    } else if lower.starts_with("grpc://") {
        (trimmed["grpc://".len()..].to_owned(), false)
    } else {
        (trimmed.to_owned(), false)
    }
}

/// Whether a method streams in either direction.
pub fn is_streaming(method: &GrpcMethod) -> bool {
    method.client_streaming || method.server_streaming
}

/// The picker label for `method`: its name, marked when it streams so a
/// streaming method is visible as such in the list.
pub fn method_label(method: &GrpcMethod) -> String {
    if is_streaming(method) {
        format!("{} (streaming)", method.name)
    } else {
        method.name.clone()
    }
}

/// Engine options from the tab's schema path and the app's TLS settings.
///
/// An empty schema path means server reflection. A `.proto` path (or
/// several, separated by `;`) is compiled locally; anything else is
/// read as a descriptor set. The custom CA / client identity configured
/// for HTTP in Settings apply to gRPC too, so an internal-CA server is
/// reachable without disabling verification anywhere.
pub fn options(
    schema_path: &str,
    tls: &crate::services::http::TlsOptions,
    max_message_mb: &str,
    gzip: bool,
) -> Result<GrpcOptions, String> {
    let max_message_bytes = if max_message_mb.trim().is_empty() {
        None
    } else {
        let mb: f64 = max_message_mb
            .trim()
            .parse()
            .map_err(|_| "Max message size must be a number of MiB".to_owned())?;
        if mb.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            return Err("Max message size must be above 0 MiB".to_owned());
        }
        Some((mb * 1024.0 * 1024.0) as usize)
    };
    let schema = schema_from_path(schema_path)?;
    let read = |path: &Option<PathBuf>, what: &str| -> Result<Option<Vec<u8>>, String> {
        match path {
            None => Ok(None),
            Some(path) => std::fs::read(path)
                .map(Some)
                .map_err(|err| format!("cannot read {what} '{}': {err}", path.display())),
        }
    };
    Ok(GrpcOptions {
        schema,
        ca_cert_pem: read(&tls.ca_cert_path, "CA certificate")?,
        client_cert_pem: read(&tls.client_cert_path, "client certificate")?,
        client_key_pem: read(&tls.client_key_path, "client key")?,
        max_message_bytes,
        gzip,
        ..GrpcOptions::default()
    })
}

fn schema_from_path(schema_path: &str) -> Result<GrpcSchema, String> {
    let trimmed = schema_path.trim();
    if trimmed.is_empty() {
        return Ok(GrpcSchema::Reflection);
    }
    let paths: Vec<PathBuf> = trimmed
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(PathBuf::from)
        .collect();
    if paths.iter().all(|path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("proto"))
    }) {
        return Ok(GrpcSchema::ProtoFiles(paths));
    }
    if paths.len() > 1 {
        return Err("Give one descriptor set file, or .proto files separated by ';'".into());
    }
    let path = &paths[0];
    let bytes = std::fs::read(path)
        .map_err(|err| format!("cannot read the descriptor set '{}': {err}", path.display()))?;
    Ok(GrpcSchema::DescriptorSet(bytes))
}

/// Lists the services/methods the server at `endpoint` exposes, or the
/// local schema describes when `options` carries one.
pub async fn discover(
    endpoint: String,
    tls: bool,
    options: &GrpcOptions,
) -> Result<Vec<GrpcService>, String> {
    nyawit_http::grpc::discover_services_with(endpoint, tls, options).await
}

/// Services from collection `.proto` files (no server contact).
pub fn discover_proto(
    files: &[String],
    import_dirs: &[String],
    base_dir: Option<&std::path::Path>,
) -> Result<Vec<GrpcService>, String> {
    nyawit_http::grpc::services_from_proto(files, import_dirs, base_dir)
}

/// Calls the unary `service`/`method` with `request_json`, returning the
/// response JSON plus gRPC status and metadata.
pub async fn call_meta(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
    options: &GrpcOptions,
) -> Result<GrpcUnaryResponse, String> {
    nyawit_http::grpc::call_unary_with_meta(
        endpoint,
        tls,
        service,
        method,
        request_json,
        metadata,
        options,
    )
    .await
    .map_err(|e| classify_error(&e))
}

/// [`call_meta`] with the schema from collection `.proto` files.
#[allow(clippy::too_many_arguments)]
pub async fn call_proto_meta(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
    files: Vec<String>,
    import_dirs: Vec<String>,
    base_dir: Option<std::path::PathBuf>,
) -> Result<GrpcUnaryResponse, String> {
    nyawit_http::grpc::call_unary_with_proto_meta(
        endpoint,
        tls,
        service,
        method,
        request_json,
        metadata,
        &files,
        &import_dirs,
        base_dir,
    )
    .await
    .map_err(|e| classify_error(&e))
}

/// Calls the unary `service`/`method` with `request_json`, returning the
/// response as JSON. `metadata` becomes gRPC call metadata.
#[allow(dead_code)]
pub async fn call(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
    options: &GrpcOptions,
) -> Result<String, String> {
    nyawit_http::grpc::call_unary_with(
        endpoint,
        tls,
        service,
        method,
        request_json,
        metadata,
        options,
    )
    .await
}

/// Starts a streaming call; see `nyawit_http::grpc::start_stream`.
pub async fn start_stream(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    metadata: Vec<(String, String)>,
    options: &GrpcOptions,
) -> Result<
    (
        Arc<GrpcStreamHandle>,
        tokio::sync::mpsc::Receiver<GrpcStreamEvent>,
    ),
    String,
> {
    let (handle, events) =
        nyawit_http::grpc::start_stream(endpoint, tls, service, method, metadata, options, 16, 64)
            .await?;
    Ok((Arc::new(handle), events))
}

/// The request messages an editor text carries (array, NDJSON, or one
/// object), as the streaming call feeds them.
pub fn request_messages(text: &str) -> Result<Vec<String>, String> {
    nyawit_http::grpc::parse_request_messages(text)
}

/// [`call`] with the schema from collection `.proto` files.
#[allow(clippy::too_many_arguments, dead_code)]
pub async fn call_proto(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
    files: Vec<String>,
    import_dirs: Vec<String>,
    base_dir: Option<std::path::PathBuf>,
) -> Result<String, String> {
    nyawit_http::grpc::call_unary_with_proto(
        endpoint,
        tls,
        service,
        method,
        request_json,
        metadata,
        &files,
        &import_dirs,
        base_dir,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method(name: &str, client_streaming: bool, server_streaming: bool) -> GrpcMethod {
        GrpcMethod {
            name: name.to_owned(),
            input_type: "pkg.In".to_owned(),
            output_type: "pkg.Out".to_owned(),
            client_streaming,
            server_streaming,
        }
    }

    #[test]
    fn grpc_schemes_map_to_host_and_tls() {
        assert_eq!(
            endpoint_and_tls("grpc://localhost:50051"),
            ("localhost:50051".to_owned(), false)
        );
        assert_eq!(
            endpoint_and_tls("grpcs://example.com:443"),
            ("example.com:443".to_owned(), true)
        );
        assert_eq!(
            endpoint_and_tls(" GRPCS://EXAMPLE.com "),
            ("EXAMPLE.com".to_owned(), true)
        );
        assert_eq!(
            endpoint_and_tls("localhost:50051"),
            ("localhost:50051".to_owned(), false)
        );
        assert_eq!(
            endpoint_and_tls("https://example.com"),
            ("https://example.com".to_owned(), false)
        );
    }

    #[test]
    fn streaming_methods_are_marked_in_their_label() {
        assert_eq!(method_label(&method("SayHello", false, false)), "SayHello");
        assert_eq!(
            method_label(&method("Chat", true, true)),
            "Chat (streaming)"
        );
        assert_eq!(
            method_label(&method("Watch", false, true)),
            "Watch (streaming)"
        );
        assert!(is_streaming(&method("Chat", true, false)));
        assert!(!is_streaming(&method("SayHello", false, false)));
    }

    #[test]
    fn schema_paths_pick_reflection_proto_or_descriptor() {
        assert_eq!(schema_from_path("").unwrap(), GrpcSchema::Reflection);
        assert_eq!(schema_from_path("  ").unwrap(), GrpcSchema::Reflection);
        assert_eq!(
            schema_from_path("api/echo.proto; api/types.proto").unwrap(),
            GrpcSchema::ProtoFiles(vec![
                PathBuf::from("api/echo.proto"),
                PathBuf::from("api/types.proto"),
            ])
        );
        assert!(schema_from_path("missing.desc").is_err());
        assert!(schema_from_path("a.desc;b.desc").is_err());
    }

    #[test]
    fn classifies_grpc_errors_clearly() {
        assert!(classify_error("proxy returned 407").starts_with("Proxy error:"));
        assert!(classify_error("invalid peer certificate").starts_with("TLS error:"));
        assert!(classify_error("deadline exceeded").starts_with("Timeout:"));
        assert!(classify_error("reflection is Unimplemented").starts_with("Reflection error:"));
        assert!(
            classify_error("Connection refused (os error 111)").starts_with("Connection failed:")
        );
        assert_eq!(classify_error("custom app error"), "custom app error");
    }

    #[test]
    fn extracts_status_and_validates_request_json() {
        assert_eq!(
            extract_status("status UNAVAILABLE: down").as_deref(),
            Some("14 UNAVAILABLE")
        );
        assert!(validate_request_json("{}", false).is_none());
        assert!(validate_request_json("{\"a\":1}", false).is_none());
        assert!(validate_request_json("[1,2]", false).is_some());
        assert!(validate_request_json("{bad", false).is_some());
        assert!(validate_request_json("{\"a\":1}\n{\"a\":2}", true).is_none());
    }
}
