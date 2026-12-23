//! gRPC calls for the app, over the `nyawit_http::grpc` engine.
//!
//! Deliberately thin: it re-exports the engine's discovered-schema types,
//! translates the tab's `grpc://`/`grpcs://` URL scheme to the host[:port]
//! + TLS pair the engine takes, and forwards discover/call. The engine
//!
//!   builds its own tonic channel from that pair (no reqwest client), and
//!   discovers the schema by server reflection on every operation.

pub use nyawit_http::grpc::{GrpcMethod, GrpcService};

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

/// Whether a method streams in either direction (listed by discovery, but
/// not callable yet — the engine refuses those too).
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

/// Lists the services/methods the server at `endpoint` exposes (reflection).
pub async fn discover(endpoint: String, tls: bool) -> Result<Vec<GrpcService>, String> {
    nyawit_http::grpc::discover_services(endpoint, tls).await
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
/// response as JSON. `metadata` becomes gRPC call metadata.
pub async fn call(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_json: &str,
    metadata: Vec<(String, String)>,
) -> Result<String, String> {
    nyawit_http::grpc::call_unary(endpoint, tls, service, method, request_json, metadata).await
}

/// [`call`] with the schema from collection `.proto` files.
#[allow(clippy::too_many_arguments)]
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
        endpoint, tls, service, method, request_json, metadata,
        &files, &import_dirs, base_dir,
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
}
