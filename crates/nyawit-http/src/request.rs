use base64::{Engine as _, engine::general_purpose};
use nyawit_core::domain::headers::Headers;
use nyawit_core::domain::model::Auth;
use nyawit_core::domain::request::HttpMethod;
use nyawit_core::domain::resolved::{FieldValue, ResolvedBody, ResolvedField, ResolvedRequest};
use nyawit_core::run::SendOptions;
use reqwest::header::CONTENT_LENGTH;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use reqwest::multipart::{Form, Part};
use reqwest::{Client, Method, RequestBuilder};

use crate::large;

use crate::auth::auth_header;
use crate::error::SendError;
use crate::response::ACCEPTED_ENCODINGS;

/// A request ready to send.
pub(crate) struct Built {
    pub(crate) request: reqwest::Request,
    /// The resolved auth, for signing and challenge schemes the header
    /// alone does not settle.
    pub(crate) auth: Auth<String>,
    /// Whether it carries anything beyond its URL (headers, auth or a body)
    /// that a redirect to plain HTTP would expose.
    pub(crate) has_payload: bool,
}

pub(crate) async fn build(
    client: &Client,
    request: ResolvedRequest<'_>,
    options: &SendOptions,
) -> Result<Built, SendError> {
    let url = request.full_url();
    let ResolvedRequest {
        method,
        mut headers,
        auth,
        body,
        ..
    } = request;
    let has_payload =
        !headers.is_empty() || !matches!(auth, Auth::None) || !matches!(body, ResolvedBody::None);
    if matches!(&body, ResolvedBody::FormData(_)) {
        headers.retain(|name, value| !is_multipart_type(name, value));
    }
    let builder = client.request(reqwest_method(&method), url);
    let request = with_body(builder.headers(header_map(headers, &auth)?), body, options)
        .await?
        .build()
        .map_err(SendError::Transport)?;
    Ok(Built {
        request,
        auth,
        has_payload,
    })
}

/// A `Content-Type: multipart/…` row, which can't carry the boundary the
/// form is sent with.
fn is_multipart_type(name: &str, value: &str) -> bool {
    name.eq_ignore_ascii_case(CONTENT_TYPE.as_str())
        && value
            .trim_start()
            .get(..10)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("multipart/"))
}

fn reqwest_method(method: &HttpMethod) -> Method {
    match method {
        HttpMethod::Get => Method::GET,
        HttpMethod::Post => Method::POST,
        HttpMethod::Put => Method::PUT,
        HttpMethod::Patch => Method::PATCH,
        HttpMethod::Delete => Method::DELETE,
        HttpMethod::Head => Method::HEAD,
        HttpMethod::Options => Method::OPTIONS,
        // Validated as a token when parsed/typed, so this cannot fail;
        // GET is the unreachable fallback rather than a panic.
        HttpMethod::Custom(name) => Method::from_bytes(name.as_bytes()).unwrap_or(Method::GET),
    }
}

/// The header rows, then the auth header, which replaces any row with its
/// name, then the encodings Nyawit API decodes unless the rows name their own.
pub(crate) fn header_map(headers: Headers, auth: &Auth<String>) -> Result<HeaderMap, SendError> {
    let mut map = HeaderMap::with_capacity(headers.len() + 2);
    for (name, value) in headers {
        let name =
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| SendError::HeaderName(name))?;
        let value = HeaderValue::try_from(value)
            .map_err(|_| SendError::HeaderValue(name.as_str().to_owned()))?;
        // Two rows with one name are two headers on the wire, as in curl.
        map.append(name, value);
    }
    if let Some((name, value)) = auth_header(auth)? {
        map.insert(name, value);
    }
    if !map.contains_key(ACCEPT_ENCODING) {
        map.insert(
            ACCEPT_ENCODING,
            HeaderValue::from_static(ACCEPTED_ENCODINGS),
        );
    }
    Ok(map)
}

async fn with_body(
    builder: RequestBuilder,
    body: ResolvedBody<'_>,
    options: &SendOptions,
) -> Result<RequestBuilder, SendError> {
    Ok(match body {
        ResolvedBody::None => builder,
        ResolvedBody::Raw { text, .. } if text.is_empty() => builder,
        ResolvedBody::Raw { text, .. } => builder.body(text),
        ResolvedBody::GraphQl { query, variables }
            if query.trim().is_empty() && variables.trim().is_empty() =>
        {
            builder
        }
        ResolvedBody::GraphQl { query, variables } => {
            with_graphql(builder, &query, &variables).await?
        }
        ResolvedBody::FormData(fields) => with_form(builder, fields, options).await?,
        ResolvedBody::UrlEncoded(fields) => {
            let pairs: Vec<(&str, &str)> = fields
                .iter()
                .filter_map(|f| match &f.value {
                    FieldValue::Text(text) => Some((f.name.as_str(), text.as_str())),
                    FieldValue::File { .. } => None,
                })
                .collect();
            builder.form(&pairs)
        }
        // The one binary body: streamed from its path when one is set,
        // else the inline bytes it carries.
        ResolvedBody::Binary { path, .. } if !path.trim().is_empty() => {
            let (body, size, _state) = large::file_body(
                std::path::Path::new(&path),
                options.on_progress.clone(),
                options.cancel.clone(),
            )
            .await
            .map_err(|e| SendError::Transfer(e.to_string()))?;
            builder.header(CONTENT_LENGTH, size).body(body)
        }
        ResolvedBody::Binary {
            file_name, data, ..
        } => {
            let data = data.ok_or_else(|| {
                SendError::MissingFile(file_name.unwrap_or("binary body").to_owned())
            })?;
            builder.body(general_purpose::STANDARD.decode(data)?)
        }
    })
}

/// A form-data body: always `multipart/form-data`, text and file fields
/// mixed, even when every field is text (Postman's form-data).
async fn with_form(
    builder: RequestBuilder,
    fields: Vec<ResolvedField<'_>>,
    options: &SendOptions,
) -> Result<RequestBuilder, SendError> {
    let mut form = Form::new();
    for ResolvedField { name, value } in fields {
        form = match value {
            FieldValue::Text(text) => form.text(name, text),
            FieldValue::File {
                file_name,
                data,
                path,
                mime_type,
            } => {
                // A path streams from disk; inline base64 is the legacy
                // shape old requests carry.
                let part = if let Some(path) = path.filter(|p| !p.trim().is_empty()) {
                    let (body, size, _state) = large::file_body(
                        std::path::Path::new(path),
                        options.on_progress.clone(),
                        options.cancel.clone(),
                    )
                    .await
                    .map_err(|e| SendError::Transfer(e.to_string()))?;
                    let part = Part::stream_with_length(body, size)
                        .file_name(file_name.unwrap_or("file").to_owned());
                    match mime_type {
                        Some(mime) => part.mime_str(mime).map_err(SendError::Mime)?,
                        None => part,
                    }
                } else {
                    let data = data.ok_or_else(|| SendError::MissingFile(name.clone()))?;
                    file_part(data, file_name, mime_type)?
                };
                form.part(name, part)
            }
        };
    }
    Ok(builder.multipart(form))
}

fn file_part(
    data: &str,
    file_name: Option<&str>,
    mime_type: Option<&str>,
) -> Result<Part, SendError> {
    let part = Part::bytes(general_purpose::STANDARD.decode(data)?)
        .file_name(file_name.unwrap_or("file").to_owned());
    match mime_type {
        Some(mime) => part.mime_str(mime).map_err(SendError::Mime),
        None => Ok(part),
    }
}

/// One file variable in a GraphQL upload (see [`graphql_envelope`]).
struct GraphQlUpload {
    /// Dotted path inside `variables`, e.g. `input.file`.
    var_path: String,
    path: String,
    file_name: String,
    mime_type: Option<String>,
}

/// The GraphQL request envelope: `query`, `variables`, and — when the
/// document names its operation — `operationName` (servers require it
/// once a document holds more than one operation; sending it always
/// for a named operation is what GraphiQL/Postman do).
///
/// Two conventions ride inside the variables object, since the tab
/// has no dedicated fields for them yet:
/// - `"__extensions": {…}` is hoisted to the envelope's `extensions`
///   and removed from `variables`; `"__operationName": "Foo"`
///   overrides the detected operation name the same way.
/// - A variable value of `{"__upload": {"path": "…", "filename": "…",
///   "mime": "…"}}` marks a file upload: the send becomes
///   `multipart/form-data` per the GraphQL multipart request spec
///   (`operations` + `map` + one part per file, the variable nulled
///   in `operations`).
fn graphql_envelope(
    query: &str,
    variables: &str,
) -> Result<(serde_json::Value, Vec<GraphQlUpload>), String> {
    let mut variables = if variables.trim().is_empty() {
        serde_json::Map::new()
    } else {
        match serde_json::from_str::<serde_json::Value>(variables) {
            Ok(serde_json::Value::Object(map)) => map,
            Ok(_) => {
                return Err("GraphQL variables must be a JSON object, e.g. {\"id\": 1}".to_owned());
            }
            Err(err) => {
                return Err(format!("GraphQL variables are not valid JSON: {err}"));
            }
        }
    };
    let extensions = variables.remove("__extensions");
    let operation_override = variables
        .remove("__operationName")
        .and_then(|value| value.as_str().map(str::to_owned));
    let mut uploads = Vec::new();
    let mut variables_value = serde_json::Value::Object(variables);
    collect_uploads(&mut variables_value, "variables", &mut uploads);
    let mut envelope = serde_json::Map::new();
    envelope.insert(
        "query".to_owned(),
        serde_json::Value::String(query.to_owned()),
    );
    if !variables_value
        .as_object()
        .is_some_and(serde_json::Map::is_empty)
    {
        envelope.insert("variables".to_owned(), variables_value);
    }
    if let Some(name) = operation_override.or_else(|| first_operation_name(query)) {
        envelope.insert("operationName".to_owned(), serde_json::Value::String(name));
    }
    if let Some(extensions) = extensions {
        envelope.insert("extensions".to_owned(), extensions);
    }
    Ok((serde_json::Value::Object(envelope), uploads))
}

/// Walks `variables`, replacing every `{"__upload": {…}}` marker with
/// `null` and recording where it sat.
fn collect_uploads(value: &mut serde_json::Value, path: &str, uploads: &mut Vec<GraphQlUpload>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(marker) = map.get("__upload").and_then(|v| v.as_object()) {
                if let Some(file_path) = marker.get("path").and_then(|v| v.as_str()) {
                    uploads.push(GraphQlUpload {
                        var_path: path.to_owned(),
                        path: file_path.to_owned(),
                        file_name: marker
                            .get("filename")
                            .and_then(|v| v.as_str())
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                std::path::Path::new(file_path)
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| "file".to_owned())
                            }),
                        mime_type: marker
                            .get("mime")
                            .and_then(|v| v.as_str())
                            .map(str::to_owned),
                    });
                    *value = serde_json::Value::Null;
                    return;
                }
            }
            for (key, child) in map.iter_mut() {
                collect_uploads(child, &format!("{path}.{key}"), uploads);
            }
        }
        serde_json::Value::Array(items) => {
            for (index, child) in items.iter_mut().enumerate() {
                collect_uploads(child, &format!("{path}.{index}"), uploads);
            }
        }
        _ => {}
    }
}

/// The name of the first named operation at document top level, if
/// any. Strings and comments are skipped so a field called `query`
/// or a string containing one cannot pose as an operation.
fn first_operation_name(document: &str) -> Option<String> {
    let bytes = document.as_bytes();
    let mut i = 0;
    let mut depth = 0i32;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                // Block string or plain string.
                if document[i..].starts_with("\"\"\"") {
                    i += 3;
                    while i < bytes.len() && !document[i..].starts_with("\"\"\"") {
                        i += 1;
                    }
                    i = (i + 3).min(bytes.len());
                } else {
                    i += 1;
                    while i < bytes.len() && bytes[i] != b'"' {
                        if bytes[i] == b'\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                    i = (i + 1).min(bytes.len());
                }
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
            }
            b if depth == 0 && (b.is_ascii_alphabetic() || b == b'_') => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &document[start..i];
                if matches!(word, "query" | "mutation" | "subscription") {
                    // The next name token, if the operation has one
                    // (a `(` or `{` next means anonymous).
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
                        let name_start = j;
                        while j < bytes.len()
                            && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_')
                        {
                            j += 1;
                        }
                        return Some(document[name_start..j].to_owned());
                    }
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// A GraphQL body on the wire: JSON envelope, or multipart when a
/// variable marks a file upload.
async fn with_graphql(
    builder: RequestBuilder,
    query: &str,
    variables: &str,
) -> Result<RequestBuilder, SendError> {
    let (envelope, uploads) = graphql_envelope(query, variables).map_err(SendError::GraphQl)?;
    if uploads.is_empty() {
        // Content-Type rides the header rows, as before.
        return Ok(builder.body(envelope.to_string()));
    }
    let mut map = serde_json::Map::new();
    for (index, upload) in uploads.iter().enumerate() {
        map.insert(index.to_string(), serde_json::json!([upload.var_path]));
    }
    let mut form = Form::new()
        .text("operations", envelope.to_string())
        .text("map", serde_json::Value::Object(map).to_string());
    for (index, upload) in uploads.into_iter().enumerate() {
        let bytes = tokio::fs::read(&upload.path)
            .await
            .map_err(|err| SendError::Transfer(format!("upload {}: {err}", upload.path)))?;
        let mut part = Part::bytes(bytes).file_name(upload.file_name);
        if let Some(mime) = &upload.mime_type {
            part = part.mime_str(mime).map_err(SendError::Mime)?;
        }
        form = form.part(index.to_string(), part);
    }
    Ok(builder.multipart(form))
}

#[cfg(test)]
mod graphql_envelope_tests {
    use super::*;

    #[test]
    fn named_operation_gets_operation_name() {
        let (envelope, uploads) = graphql_envelope(
            "query GetUser($id: ID!) { user(id: $id) { id } }",
            "{\"id\": 1}",
        )
        .unwrap();
        assert!(uploads.is_empty());
        assert_eq!(envelope["operationName"], "GetUser");
        assert_eq!(envelope["variables"]["id"], 1);
    }

    #[test]
    fn anonymous_operation_has_no_operation_name() {
        let (envelope, _) = graphql_envelope("{ me { id } }", "").unwrap();
        assert!(envelope.get("operationName").is_none());
        let (envelope, _) = graphql_envelope("query { me }", "").unwrap();
        assert!(envelope.get("operationName").is_none());
    }

    #[test]
    fn extensions_and_override_are_hoisted() {
        let (envelope, _) = graphql_envelope(
            "query A { a } query B { b }",
            "{\"__operationName\": \"B\", \"__extensions\": {\"persistedQuery\": {\"version\": 1}}, \"id\": 2}",
        )
        .unwrap();
        assert_eq!(envelope["operationName"], "B");
        assert_eq!(envelope["extensions"]["persistedQuery"]["version"], 1);
        assert!(envelope["variables"].get("__extensions").is_none());
        assert_eq!(envelope["variables"]["id"], 2);
    }

    #[test]
    fn upload_markers_are_collected_and_nulled() {
        let (envelope, uploads) = graphql_envelope(
            "mutation Up($file: Upload!) { upload(file: $file) }",
            "{\"file\": {\"__upload\": {\"path\": \"/tmp/a.png\"}}}",
        )
        .unwrap();
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0].var_path, "variables.file");
        assert_eq!(uploads[0].file_name, "a.png");
        assert!(envelope["variables"]["file"].is_null());
    }

    #[test]
    fn operation_name_ignores_strings_and_fields() {
        assert_eq!(
            first_operation_name("query { f(arg: \"query Fake\") }"),
            None
        );
        assert_eq!(
            first_operation_name("# query Fake\nmutation Real { x }"),
            Some("Real".to_owned())
        );
    }
}
