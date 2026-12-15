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

/// Lists the services/methods the server at `endpoint` exposes (reflection).
pub async fn discover(endpoint: String, tls: bool) -> Result<Vec<GrpcService>, String> {
    nyawit_http::grpc::discover_services(endpoint, tls).await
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

/// Splits the request editor text into request messages for a streaming
/// call. A server-streaming method takes the whole editor as its single
/// message. A client-streaming (or bidirectional) one takes either a JSON
/// array of message objects or one JSON object per line; blank lines are
/// skipped. Each returned string is validated JSON.
pub fn split_stream_requests(text: &str, client_streaming: bool) -> Result<Vec<String>, String> {
    if !client_streaming {
        return Ok(vec![text.to_owned()]);
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(trimmed)
        && !items.is_empty()
    {
        return Ok(items.into_iter().map(|item| item.to_string()).collect());
    }
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        serde_json::from_str::<serde_json::Value>(line)
            .map_err(|e| format!("request line {} is not valid JSON: {e}", index + 1))?;
        out.push(line.to_owned());
    }
    Ok(out)
}

/// Calls the streaming `service`/`method` with one JSON object per
/// request message and collects the response messages as JSON strings.
pub async fn call_streaming(
    endpoint: String,
    tls: bool,
    service: &str,
    method: &str,
    request_jsons: Vec<String>,
    metadata: Vec<(String, String)>,
) -> Result<Vec<String>, String> {
    nyawit_http::grpc::call_streaming(
        endpoint,
        tls,
        service,
        method,
        &request_jsons,
        metadata,
        nyawit_http::grpc::MAX_STREAM_MESSAGES,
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
    fn stream_requests_split_lines_or_a_json_array() {
        // Server-streaming: the whole editor is the one message.
        assert_eq!(
            split_stream_requests("{\"a\":1}", false).unwrap(),
            ["{\"a\":1}"]
        );
        // Client-streaming: one object per line, blanks skipped.
        assert_eq!(
            split_stream_requests("{\"a\":1}\n\n{\"b\":2}\n", true).unwrap(),
            ["{\"a\":1}", "{\"b\":2}"]
        );
        // …or one JSON array of objects.
        assert_eq!(
            split_stream_requests("[{\"a\":1}, {\"b\":2}]", true).unwrap(),
            ["{\"a\":1}", "{\"b\":2}"]
        );
        assert!(split_stream_requests("  ", true).unwrap().is_empty());
        let error = split_stream_requests("{\"a\":1}\nnot json", true).unwrap_err();
        assert!(error.contains("line 2"), "{error}");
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
