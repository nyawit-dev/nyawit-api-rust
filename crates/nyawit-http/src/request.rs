use base64::{Engine as _, engine::general_purpose};
use nyawit_core::domain::headers::Headers;
use nyawit_core::domain::model::Auth;
use nyawit_core::domain::request::{HttpMethod, graphql_body};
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
    /// A streamed file body: exempt from the whole-exchange timeout
    /// and impossible to resend after a redirect or challenge.
    pub(crate) large: bool,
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
    let large = matches!(&body, ResolvedBody::Binary { path, .. } if !path.trim().is_empty())
        || matches!(&body, ResolvedBody::FormData(fields) if fields.iter().any(|f| matches!(&f.value, FieldValue::File { path: Some(_), .. })));
    let builder = client.request(reqwest_method(&method), url);
    let request = with_body(builder.headers(header_map(headers, &auth)?), body, options)
        .await?
        .build()
        .map_err(SendError::Transport)?;
    Ok(Built {
        request,
        auth,
        has_payload,
        large,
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
            builder.body(graphql_body(&query, &variables).map_err(SendError::GraphQl)?)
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
