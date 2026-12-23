//! Export a resolved request as ready-to-run code in another language —
//! the companion to the cURL exporter (`crate::curl`). Pure functions over
//! `ResolvedRequest`: variables are already expanded, auth is already the
//! header it sends, and a form's file fields carry their content base64
//! inline, so the generated snippet decodes them in place.

use nyawit_core::domain::request::graphql_body;
use nyawit_core::domain::resolved::{
    FieldValue, ResolvedBody, ResolvedField, ResolvedRequest, is_multipart_form,
};

/// A code-generation target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeLang {
    Python,
    JavaScript,
    Go,
}

impl CodeLang {
    pub fn all() -> [Self; 3] {
        [Self::Python, Self::JavaScript, Self::Go]
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::JavaScript => "javascript",
            Self::Go => "go",
        }
    }
}

/// The request as a snippet in `lang`. Fails only on GraphQL variables
/// that aren't a JSON object, like the cURL exporter.
pub fn generate(req: &ResolvedRequest<'_>, lang: CodeLang) -> Result<String, String> {
    match lang {
        CodeLang::Python => python(req),
        CodeLang::JavaScript => javascript(req),
        CodeLang::Go => go(req),
    }
}

/// One entry of Bruno's Generate Code picker: a language and, where
/// Bruno offers more than one client for it, the variant pill. The
/// languages are the main ones Bruno lists (Shell, Go, Java,
/// JavaScript, PHP, Python, Ruby); Bruno's long tail (C, Clojure,
/// Crystal, C#, HTTP, Kotlin, Node.js, Objective-C, OCaml,
/// Powershell, R, Rust, Swift) is not generated here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeTarget {
    ShellCurl,
    ShellHttpie,
    ShellWget,
    Go,
    JavaNetHttp,
    JavaScriptXhr,
    JavaScriptAxios,
    JavaScriptFetch,
    PhpCurl,
    PythonHttpClient,
    PythonRequests,
    RubyNative,
}

impl CodeTarget {
    /// The picker rows in Bruno's order: Shell first (its default),
    /// then the rest alphabetically, variants in Bruno's pill order.
    pub fn languages() -> [(&'static str, &'static [Self]); 7] {
        [
            (
                "Shell",
                &[Self::ShellCurl, Self::ShellHttpie, Self::ShellWget],
            ),
            ("Go", &[Self::Go]),
            ("Java", &[Self::JavaNetHttp]),
            (
                "JavaScript",
                &[
                    Self::JavaScriptXhr,
                    Self::JavaScriptAxios,
                    Self::JavaScriptFetch,
                ],
            ),
            ("PHP", &[Self::PhpCurl]),
            ("Python", &[Self::PythonHttpClient, Self::PythonRequests]),
            ("Ruby", &[Self::RubyNative]),
        ]
    }

    pub fn language(self) -> &'static str {
        Self::languages()
            .into_iter()
            .find(|(_, targets)| targets.contains(&self))
            .map(|(name, _)| name)
            .expect("every target sits under a language")
    }

    /// The variant pill's label, as Bruno spells it.
    pub fn variant(self) -> &'static str {
        match self {
            Self::ShellCurl | Self::PhpCurl => "curl",
            Self::ShellHttpie => "httpie",
            Self::ShellWget => "wget",
            Self::Go => "go",
            Self::JavaNetHttp => "nethttp",
            Self::JavaScriptXhr => "xhr",
            Self::JavaScriptAxios => "axios",
            Self::JavaScriptFetch => "fetch",
            Self::PythonHttpClient => "python3",
            Self::PythonRequests => "requests",
            Self::RubyNative => "native",
        }
    }

    /// The first variant Bruno selects when `language` is picked.
    pub fn first_of(language: &str) -> Option<Self> {
        Self::languages()
            .into_iter()
            .find(|(name, _)| *name == language)
            .and_then(|(_, targets)| targets.first().copied())
    }
}

/// The request as a snippet for Bruno's Generate Code `target`.
pub fn generate_target(req: &ResolvedRequest<'_>, target: CodeTarget) -> Result<String, String> {
    match target {
        CodeTarget::ShellCurl => crate::curl::export(req),
        CodeTarget::ShellHttpie => httpie(req),
        CodeTarget::ShellWget => wget(req),
        CodeTarget::Go => go(req),
        CodeTarget::JavaNetHttp => java(req),
        CodeTarget::JavaScriptXhr => javascript_xhr(req),
        CodeTarget::JavaScriptAxios => javascript_axios(req),
        CodeTarget::JavaScriptFetch => javascript(req),
        CodeTarget::PhpCurl => php(req),
        CodeTarget::PythonHttpClient => python_http_client(req),
        CodeTarget::PythonRequests => python(req),
        CodeTarget::RubyNative => ruby(req),
    }
}

/// A POSIX shell single-quoted literal.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn httpie(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let headers = sent_headers(req);
    let mut parts = vec![format!(
        "http {} {}",
        req.method.as_str(),
        shell_quote(&req.full_url())
    )];
    for (name, value) in &headers {
        parts.push(shell_quote(&format!("{name}: {value}")));
    }
    let prefix = match body_shape(req)? {
        BodyShape::None => String::new(),
        BodyShape::File(path) => format!("< {} ", shell_quote(&path)),
        BodyShape::Raw(text) => format!("printf %s {} | ", shell_quote(&text)),
        BodyShape::UrlEncoded(fields) => {
            parts.insert(1, "--form".to_owned());
            for (key, value) in &fields {
                parts.push(shell_quote(&format!("{key}={value}")));
            }
            String::new()
        }
        BodyShape::Multipart(fields) => {
            parts.insert(1, "--multipart".to_owned());
            for field in &fields {
                match &field.value {
                    FieldValue::Text(value) => {
                        parts.push(shell_quote(&format!("{}={value}", field.name)));
                    }
                    FieldValue::File { file_name, .. } => {
                        parts.push(shell_quote(&format!(
                            "{}@{}",
                            field.name,
                            file_name.as_deref().unwrap_or("file")
                        )));
                    }
                }
            }
            String::new()
        }
    };
    Ok(format!("{prefix}{}\n", parts.join(" \\\n  ")))
}

fn wget(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let mut headers = sent_headers(req);
    let shape = body_shape(req)?;
    if matches!(shape, BodyShape::UrlEncoded(_)) && !has_header(&headers, "Content-Type") {
        headers.push((
            "Content-Type".to_owned(),
            "application/x-www-form-urlencoded".to_owned(),
        ));
    }
    let mut parts = vec![
        "wget".to_owned(),
        format!("--method={}", req.method.as_str()),
    ];
    for (name, value) in &headers {
        parts.push(format!(
            "--header={}",
            shell_quote(&format!("{name}: {value}"))
        ));
    }
    match &shape {
        BodyShape::None => {}
        BodyShape::File(path) => parts.push(format!("--body-file={}", shell_quote(&path))),
        BodyShape::Raw(text) => parts.push(format!("--body-data={}", shell_quote(text))),
        BodyShape::UrlEncoded(fields) => {
            parts.push(format!(
                "--body-data={}",
                shell_quote(&url_encode_fields(fields))
            ));
        }
        BodyShape::Multipart(fields) => {
            // wget has no multipart builder; the text fields go as a
            // url-encoded body and file fields are named in a comment.
            let text: Vec<(String, String)> = fields
                .iter()
                .filter_map(|field| match &field.value {
                    FieldValue::Text(value) => Some((field.name.clone(), value.clone())),
                    FieldValue::File { .. } => None,
                })
                .collect();
            if !text.is_empty() {
                parts.push(format!(
                    "--body-data={}",
                    shell_quote(&url_encode_fields(&text))
                ));
            }
            for field in fields {
                if let FieldValue::File { file_name, .. } = &field.value {
                    parts.push(format!(
                        "# file field {}: attach {} with a multipart client",
                        field.name,
                        file_name.as_deref().unwrap_or("file")
                    ));
                }
            }
        }
    }
    parts.push("-O-".to_owned());
    parts.push(shell_quote(&req.full_url()));
    Ok(format!("{}\n", parts.join(" \\\n  ")))
}

/// `a=1&b=2` with each side percent-encoded.
fn url_encode_fields(fields: &[(String, String)]) -> String {
    fields
        .iter()
        .map(|(key, value)| format!("{}={}", percent_encode(key), percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn javascript_axios(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let mut headers = sent_headers(req);
    let shape = body_shape(req)?;
    let mut options = vec![
        format!("method: {}", lit(&req.method.as_str().to_lowercase())),
        format!("url: {}", lit(&req.full_url())),
    ];
    if matches!(shape, BodyShape::UrlEncoded(_)) && !has_header(&headers, "Content-Type") {
        headers.push((
            "Content-Type".to_owned(),
            "application/x-www-form-urlencoded".to_owned(),
        ));
    }
    if !headers.is_empty() {
        options.push(format!("headers: {}", dict_literal(&headers)));
    }
    let mut lines = Vec::new();
    match &shape {
        BodyShape::None => {}
        BodyShape::File(path) => options.push(format!(
            "data: require('fs').createReadStream({})",
            lit(&path)
        )),
        BodyShape::Raw(text) => options.push(format!("data: {}", lit(text))),
        BodyShape::UrlEncoded(fields) => {
            options.push(format!(
                "data: new URLSearchParams({})",
                dict_literal(fields)
            ));
        }
        BodyShape::Multipart(fields) => {
            lines.extend(form_data_lines(fields));
            options.push("data: form".to_owned());
        }
    }
    lines.push(format!(
        "const response = await axios({{\n  {}\n}});",
        options.join(",\n  ")
    ));
    Ok(lines.join("\n") + "\n")
}

fn javascript_xhr(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let mut headers = sent_headers(req);
    let shape = body_shape(req)?;
    if matches!(shape, BodyShape::UrlEncoded(_)) && !has_header(&headers, "Content-Type") {
        headers.push((
            "Content-Type".to_owned(),
            "application/x-www-form-urlencoded".to_owned(),
        ));
    }
    let mut lines = vec![
        "const xhr = new XMLHttpRequest();".to_owned(),
        format!(
            "xhr.open({}, {});",
            lit(req.method.as_str()),
            lit(&req.full_url())
        ),
    ];
    for (name, value) in &headers {
        lines.push(format!(
            "xhr.setRequestHeader({}, {});",
            lit(name),
            lit(value)
        ));
    }
    match &shape {
        BodyShape::None => lines.push("xhr.send();".to_owned()),
        BodyShape::File(path) => {
            lines.push(format!("// Stream the file bytes as the body: {}", path))
        }
        BodyShape::Raw(text) => lines.push(format!("xhr.send({});", lit(text))),
        BodyShape::UrlEncoded(fields) => {
            lines.push(format!(
                "xhr.send(new URLSearchParams({}));",
                dict_literal(fields)
            ));
        }
        BodyShape::Multipart(fields) => {
            lines.extend(form_data_lines(fields));
            lines.push("xhr.send(form);".to_owned());
        }
    }
    Ok(lines.join("\n") + "\n")
}

/// The `FormData` build the fetch/axios/xhr snippets share.
fn form_data_lines(fields: &[ResolvedField<'_>]) -> Vec<String> {
    let mut lines = vec!["const form = new FormData();".to_owned()];
    for field in fields {
        match &field.value {
            FieldValue::Text(value) => {
                lines.push(format!(
                    "form.append({}, {});",
                    lit(&field.name),
                    lit(value)
                ));
            }
            FieldValue::File {
                file_name,
                data,
                path,
                mime_type,
            } => {
                if data.is_none() {
                    lines.push(format!(
                        "// form.append({}, <stream {} from disk>, {});",
                        lit(&field.name),
                        path.as_deref().unwrap_or_default(),
                        lit(file_name.as_deref().unwrap_or_default())
                    ));
                    continue;
                }
                lines.push(format!(
                    "form.append({}, new Blob([Uint8Array.from(atob({}), (c) => c.charCodeAt(0))], {{ type: {} }}), {});",
                    lit(&field.name),
                    lit(data.as_deref().unwrap_or_default()),
                    lit(mime_type.as_deref().unwrap_or("application/octet-stream")),
                    lit(file_name.as_deref().unwrap_or_default()),
                ));
            }
        }
    }
    lines
}

fn python_http_client(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let mut headers = sent_headers(req);
    let shape = body_shape(req)?;
    let mut lines = vec![
        "import http.client".to_owned(),
        "from urllib.parse import urlsplit".to_owned(),
    ];
    let body = match &shape {
        BodyShape::None => "None".to_owned(),
        BodyShape::File(path) => format!("open({}, 'rb').read()", lit(path)),
        BodyShape::Raw(text) => lit(text),
        BodyShape::UrlEncoded(fields) => {
            lines.push("from urllib.parse import urlencode".to_owned());
            if !has_header(&headers, "Content-Type") {
                headers.push((
                    "Content-Type".to_owned(),
                    "application/x-www-form-urlencoded".to_owned(),
                ));
            }
            format!("urlencode({})", dict_literal(fields))
        }
        BodyShape::Multipart(fields) => {
            lines.push("import base64".to_owned());
            if !has_header(&headers, "Content-Type") {
                headers.push((
                    "Content-Type".to_owned(),
                    "multipart/form-data; boundary=----nyawit".to_owned(),
                ));
            }
            let mut parts = String::new();
            for field in fields {
                match &field.value {
                    FieldValue::Text(value) => {
                        parts.push_str(&format!(
                            "------nyawit\\r\\nContent-Disposition: form-data; name=\\\"{}\\\"\\r\\n\\r\\n{value}\\r\\n",
                            field.name
                        ));
                    }
                    FieldValue::File { file_name, .. } => {
                        parts.push_str(&format!(
                            "------nyawit\\r\\nContent-Disposition: form-data; name=\\\"{}\\\"; filename=\\\"{}\\\"\\r\\nContent-Type: application/octet-stream\\r\\n\\r\\n",
                            field.name,
                            file_name.as_deref().unwrap_or("file")
                        ));
                    }
                }
            }
            // File bytes ride base64 in the source and are spliced in
            // below; text-only forms are one literal.
            let files: Vec<&ResolvedField<'_>> = fields
                .iter()
                .filter(|f| matches!(f.value, FieldValue::File { .. }))
                .collect();
            if files.is_empty() {
                lit(&format!("{parts}------nyawit--\\r\\n"))
            } else {
                let mut expr = lit(&parts);
                for field in files {
                    if let FieldValue::File { data, .. } = &field.value {
                        expr.push_str(&format!(
                            " + base64.b64decode({}).decode('latin1') + {}",
                            lit(data.as_deref().unwrap_or_default()),
                            lit("\r\n")
                        ));
                    }
                }
                expr.push_str(&format!(" + {}", lit("------nyawit--\r\n")));
                expr
            }
        }
    };
    lines.push(String::new());
    lines.push(format!("url = urlsplit({})", lit(&req.full_url())));
    lines.push(
        "conn = (http.client.HTTPSConnection if url.scheme == 'https' else http.client.HTTPConnection)(url.netloc)"
            .to_owned(),
    );
    lines.push(format!(
        "conn.request({}, url.path + ('?' + url.query if url.query else ''), body={}, headers={})",
        lit(req.method.as_str()),
        body,
        dict_literal(&headers)
    ));
    lines.push("response = conn.getresponse()".to_owned());
    Ok(lines.join("\n") + "\n")
}

/// A Java double-quoted string literal (JSON escapes are valid Java).
fn java(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let mut headers = sent_headers(req);
    let shape = body_shape(req)?;
    if matches!(shape, BodyShape::UrlEncoded(_)) && !has_header(&headers, "Content-Type") {
        headers.push((
            "Content-Type".to_owned(),
            "application/x-www-form-urlencoded".to_owned(),
        ));
    }
    let publisher = match &shape {
        BodyShape::None => "HttpRequest.BodyPublishers.noBody()".to_owned(),
        BodyShape::File(path) => format!(
            "HttpRequest.BodyPublishers.ofFile(java.nio.file.Path.of({}))",
            lit(path)
        ),
        BodyShape::Raw(text) => {
            format!("HttpRequest.BodyPublishers.ofString({})", lit(text))
        }
        BodyShape::UrlEncoded(fields) => format!(
            "HttpRequest.BodyPublishers.ofString({})",
            lit(&url_encode_fields(fields))
        ),
        BodyShape::Multipart(fields) => {
            if !has_header(&headers, "Content-Type") {
                headers.push((
                    "Content-Type".to_owned(),
                    "multipart/form-data; boundary=----nyawit".to_owned(),
                ));
            }
            let mut body = String::new();
            for field in fields {
                match &field.value {
                    FieldValue::Text(value) => body.push_str(&format!(
                        "------nyawit\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{value}\r\n",
                        field.name
                    )),
                    FieldValue::File { file_name, .. } => body.push_str(&format!(
                        "// file field {}: attach {} bytes here\n",
                        field.name,
                        file_name.as_deref().unwrap_or("file")
                    )),
                }
            }
            body.push_str("------nyawit--\r\n");
            format!("HttpRequest.BodyPublishers.ofString({})", lit(&body))
        }
    };
    let mut lines = vec![
        "import java.net.URI;".to_owned(),
        "import java.net.http.HttpClient;".to_owned(),
        "import java.net.http.HttpRequest;".to_owned(),
        "import java.net.http.HttpResponse;".to_owned(),
        String::new(),
        "var client = HttpClient.newHttpClient();".to_owned(),
        "var request = HttpRequest.newBuilder()".to_owned(),
        format!("    .uri(URI.create({}))", lit(&req.full_url())),
    ];
    for (name, value) in &headers {
        lines.push(format!("    .header({}, {})", lit(name), lit(value)));
    }
    lines.push(format!(
        "    .method({}, {})",
        lit(req.method.as_str()),
        publisher
    ));
    lines.push("    .build();".to_owned());
    lines.push(
        "var response = client.send(request, HttpResponse.BodyHandlers.ofString());".to_owned(),
    );
    Ok(lines.join("\n") + "\n")
}

/// A PHP single-quoted string literal.
fn php_quote(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn php(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let headers = sent_headers(req);
    let shape = body_shape(req)?;
    let mut lines = vec![
        "<?php".to_owned(),
        format!("$ch = curl_init({});", php_quote(&req.full_url())),
        "curl_setopt($ch, CURLOPT_RETURNTRANSFER, true);".to_owned(),
        format!(
            "curl_setopt($ch, CURLOPT_CUSTOMREQUEST, {});",
            php_quote(req.method.as_str())
        ),
    ];
    if !headers.is_empty() {
        let list = headers
            .iter()
            .map(|(name, value)| php_quote(&format!("{name}: {value}")))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("curl_setopt($ch, CURLOPT_HTTPHEADER, [{list}]);"));
    }
    match &shape {
        BodyShape::None => {}
        BodyShape::File(path) => lines.push(format!(
            "curl_setopt($ch, CURLOPT_POSTFIELDS, file_get_contents({}));",
            php_quote(path)
        )),
        BodyShape::Raw(text) => {
            lines.push(format!(
                "curl_setopt($ch, CURLOPT_POSTFIELDS, {});",
                php_quote(text)
            ));
        }
        BodyShape::UrlEncoded(fields) => {
            let list = fields
                .iter()
                .map(|(key, value)| format!("{} => {}", php_quote(key), php_quote(value)))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!(
                "curl_setopt($ch, CURLOPT_POSTFIELDS, http_build_query([{list}]));"
            ));
        }
        BodyShape::Multipart(fields) => {
            let mut entries = Vec::new();
            for field in fields {
                match &field.value {
                    FieldValue::Text(value) => {
                        entries.push(format!(
                            "{} => {}",
                            php_quote(&field.name),
                            php_quote(value)
                        ));
                    }
                    FieldValue::File {
                        file_name, data, ..
                    } => {
                        let name = file_name.as_deref().unwrap_or("file");
                        lines.push(format!(
                            "$tmp = tempnam(sys_get_temp_dir(), 'nyawit'); file_put_contents($tmp, base64_decode({}));",
                            php_quote(data.as_deref().unwrap_or_default())
                        ));
                        entries.push(format!(
                            "{} => new CURLFile($tmp, 'application/octet-stream', {})",
                            php_quote(&field.name),
                            php_quote(name)
                        ));
                    }
                }
            }
            lines.push(format!(
                "curl_setopt($ch, CURLOPT_POSTFIELDS, [{}]);",
                entries.join(", ")
            ));
        }
    }
    lines.push("$response = curl_exec($ch);".to_owned());
    lines.push("curl_close($ch);".to_owned());
    Ok(lines.join("\n") + "\n")
}

/// A Ruby single-quoted string literal.
fn ruby_quote(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn ruby(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let headers = sent_headers(req);
    let shape = body_shape(req)?;
    let class = match req.method.as_str() {
        "GET" => "Get",
        "POST" => "Post",
        "PUT" => "Put",
        "PATCH" => "Patch",
        "DELETE" => "Delete",
        "HEAD" => "Head",
        "OPTIONS" => "Options",
        _ => "Generic",
    };
    let mut lines = vec![
        "require 'net/http'".to_owned(),
        "require 'uri'".to_owned(),
        String::new(),
        format!("uri = URI({})", ruby_quote(&req.full_url())),
    ];
    if class == "Generic" {
        lines.push(format!(
            "request = Net::HTTP::Generic.new({}, true, true, uri)",
            ruby_quote(req.method.as_str())
        ));
    } else {
        lines.push(format!("request = Net::HTTP::{class}.new(uri)"));
    }
    for (name, value) in &headers {
        lines.push(format!(
            "request[{}] = {}",
            ruby_quote(name),
            ruby_quote(value)
        ));
    }
    match &shape {
        BodyShape::None => {}
        BodyShape::File(path) => {
            lines.push(format!("request.body = File.binread({})", ruby_quote(path)))
        }
        BodyShape::Raw(text) => lines.push(format!("request.body = {}", ruby_quote(text))),
        BodyShape::UrlEncoded(fields) => {
            let list = fields
                .iter()
                .map(|(key, value)| format!("{} => {}", ruby_quote(key), ruby_quote(value)))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("request.set_form_data({{{list}}})"));
        }
        BodyShape::Multipart(fields) => {
            lines.push("require 'tempfile'".to_owned());
            let mut entries = Vec::new();
            for field in fields {
                match &field.value {
                    FieldValue::Text(value) => entries.push(format!(
                        "[{}, {}]",
                        ruby_quote(&field.name),
                        ruby_quote(value)
                    )),
                    FieldValue::File {
                        file_name, data, ..
                    } => {
                        lines.push(format!(
                            "file = Tempfile.new({}); file.binmode; file.write(['{}'].pack('m0')); file.rewind",
                            ruby_quote(file_name.as_deref().unwrap_or("file")),
                            data.as_deref().unwrap_or_default()
                        ));
                        entries.push(format!("[{}, file]", ruby_quote(&field.name)));
                    }
                }
            }
            lines.push(format!(
                "request.set_form([{}], 'multipart/form-data')",
                entries.join(", ")
            ));
        }
    }
    lines.push(
        "response = Net::HTTP.start(uri.hostname, uri.port, use_ssl: uri.scheme == 'https') { |http| http.request(request) }"
            .to_owned(),
    );
    Ok(lines.join("\n") + "\n")
}

/// The headers as sent: the auth header in place of any row with its
/// name (matching the transport), then the enabled rows.
fn sent_headers(req: &ResolvedRequest<'_>) -> Vec<(String, String)> {
    let auth = req.auth.header();
    let mut headers: Vec<(String, String)> = auth
        .as_ref()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .into_iter()
        .collect();
    headers.extend(
        req.headers
            .iter()
            .filter(|(name, _)| {
                !auth
                    .as_ref()
                    .is_some_and(|(auth_name, _)| auth_name.eq_ignore_ascii_case(name))
            })
            .map(|(name, value)| (name.to_owned(), value.to_owned())),
    );
    headers
}

/// A JSON string literal. JSON escapes are valid in Python, JavaScript
/// and (for the characters JSON escapes) Go source alike.
fn lit(text: &str) -> String {
    serde_json::to_string(text).expect("plain data always serializes")
}

fn dict_literal(pairs: &[(String, String)]) -> String {
    let inner: Vec<String> = pairs
        .iter()
        .map(|(key, value)| format!("{}: {}", lit(key), lit(value)))
        .collect();
    format!("{{{}}}", inner.join(", "))
}

enum BodyShape<'a> {
    None,
    Raw(String),
    UrlEncoded(Vec<(String, String)>),
    File(String),
    Multipart(Vec<ResolvedField<'a>>),
}

fn body_shape<'a>(req: &ResolvedRequest<'a>) -> Result<BodyShape<'a>, String> {
    Ok(match &req.body {
        ResolvedBody::None => BodyShape::None,
        ResolvedBody::Json(text) | ResolvedBody::Text(text) => {
            if text.trim().is_empty() {
                BodyShape::None
            } else {
                BodyShape::Raw(text.clone())
            }
        }
        ResolvedBody::GraphQl { query, variables } => {
            if query.trim().is_empty() && variables.trim().is_empty() {
                BodyShape::None
            } else {
                BodyShape::Raw(graphql_body(query, variables)?)
            }
        }
        ResolvedBody::File { path, .. } => BodyShape::File(path.clone()),
        ResolvedBody::Form(fields) => {
            if is_multipart_form(fields) {
                BodyShape::Multipart(fields.clone())
            } else {
                BodyShape::UrlEncoded(
                    fields
                        .iter()
                        .map(|field| match &field.value {
                            FieldValue::Text(value) => (field.name.clone(), value.clone()),
                            FieldValue::File { .. } => (field.name.clone(), String::new()),
                        })
                        .collect(),
                )
            }
        }
    })
}

fn has_header(headers: &[(String, String)], name: &str) -> bool {
    headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
}

fn python(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let headers = sent_headers(req);
    let mut imports = vec!["import requests".to_owned()];
    let mut args: Vec<String> = vec![lit(req.method.as_str()), lit(&req.full_url())];
    if !headers.is_empty() {
        args.push(format!("headers={}", dict_literal(&headers)));
    }
    match body_shape(req)? {
        BodyShape::None => {}
        BodyShape::File(path) => args.push(format!("data=open({}, 'rb')", lit(&path))),
        BodyShape::Raw(text) => args.push(format!("data={}", lit(&text))),
        BodyShape::UrlEncoded(fields) => args.push(format!("data={}", dict_literal(&fields))),
        BodyShape::Multipart(fields) => {
            imports.push("import base64".to_owned());
            let (data, files) = multipart_parts(&fields);
            if !data.is_empty() {
                args.push(format!("data={}", dict_literal(&data)));
            }
            args.push(format!("files={files}"));
        }
    }
    Ok(format!(
        "{}\n\nresponse = requests.request(\n    {}\n)\n",
        imports.join("\n"),
        args.join(",\n    ")
    ))
}

/// Text fields as a Python dict literal and file fields as the `files`
/// dict, each file decoded from its inline base64.
fn multipart_parts(fields: &[ResolvedField<'_>]) -> (Vec<(String, String)>, String) {
    let mut data = Vec::new();
    let mut files = Vec::new();
    for field in fields {
        match &field.value {
            FieldValue::Text(value) => data.push((field.name.clone(), value.clone())),
            FieldValue::File {
                file_name,
                data: content,
                path,
                mime_type,
            } => {
                if content.is_none()
                    && let Some(path) = path
                {
                    files.push(format!(
                        "{}: ({}, open({}, 'rb'), {})",
                        lit(&field.name),
                        lit(file_name.unwrap_or_default()),
                        lit(path),
                        lit(mime_type.unwrap_or("application/octet-stream")),
                    ));
                    continue;
                }
                files.push(format!(
                    "{}: ({}, base64.b64decode({}), {})",
                    lit(&field.name),
                    lit(file_name.unwrap_or_default()),
                    lit(content.unwrap_or_default()),
                    lit(mime_type.unwrap_or("application/octet-stream")),
                ));
            }
        }
    }
    (data, format!("{{{}}}", files.join(", ")))
}

fn javascript(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let mut headers = sent_headers(req);
    let shape = body_shape(req)?;
    let mut options: Vec<String> = vec![format!("method: {}", lit(req.method.as_str()))];
    if let BodyShape::UrlEncoded(_) = &shape
        && !has_header(&headers, "Content-Type")
    {
        headers.push((
            "Content-Type".to_owned(),
            "application/x-www-form-urlencoded".to_owned(),
        ));
    }
    if !headers.is_empty() {
        options.push(format!("headers: {}", dict_literal(&headers)));
    }
    match &shape {
        BodyShape::None => {}
        BodyShape::File(path) => options.push(format!(
            "body: require('fs').createReadStream({}), duplex: 'half'",
            lit(&path)
        )),
        BodyShape::Raw(text) => options.push(format!("body: {}", lit(text))),
        BodyShape::UrlEncoded(fields) => {
            options.push(format!(
                "body: new URLSearchParams({})",
                dict_literal(&fields[..])
            ));
        }
        BodyShape::Multipart(fields) => {
            let mut lines = vec!["const form = new FormData();".to_owned()];
            for field in fields {
                match &field.value {
                    FieldValue::Text(value) => {
                        lines.push(format!(
                            "form.append({}, {});",
                            lit(&field.name),
                            lit(value)
                        ));
                    }
                    FieldValue::File {
                        file_name,
                        data,
                        path,
                        mime_type,
                    } => {
                        if data.is_none() {
                            lines.push(format!(
                                "// form.append({}, <stream {} from disk>, {});",
                                lit(&field.name),
                                path.unwrap_or_default(),
                                lit(file_name.unwrap_or_default())
                            ));
                            continue;
                        }
                        lines.push(format!(
                            "form.append({}, new Blob([Uint8Array.from(atob({}), (c) => c.charCodeAt(0))], {{ type: {} }}), {});",
                            lit(&field.name),
                            lit(data.unwrap_or_default()),
                            lit(mime_type.unwrap_or("application/octet-stream")),
                            lit(file_name.unwrap_or_default()),
                        ));
                    }
                }
            }
            lines.push(format!(
                "const response = await fetch({}, {{\n  {}\n}});",
                lit(&req.full_url()),
                options.join(",\n  ")
            ));
            return Ok(lines.join("\n") + "\n");
        }
    }
    Ok(format!(
        "const response = await fetch({}, {{\n  {}\n}});\n",
        lit(&req.full_url()),
        options.join(",\n  ")
    ))
}

/// A Go double-quoted string literal.
fn go_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The `multipart.Writer` lines for a form's fields, files decoded from
/// their inline base64.
fn go_multipart_lines(fields: &[ResolvedField<'_>]) -> Vec<String> {
    let mut lines = Vec::new();
    for field in fields {
        match &field.value {
            FieldValue::Text(value) => {
                lines.push(format!(
                    "_ = writer.WriteField({}, {})",
                    go_quote(&field.name),
                    go_quote(value)
                ));
            }
            FieldValue::File {
                file_name,
                data,
                path,
                mime_type: _,
            } => {
                if data.is_none()
                    && let Some(path) = path
                {
                    lines.push(format!("content, _ := os.ReadFile({})", go_quote(path)));
                } else {
                    lines.push(format!(
                        "content, _ := base64.StdEncoding.DecodeString({})",
                        go_quote(data.unwrap_or_default())
                    ));
                }
                lines.push(format!(
                    "part, _ := writer.CreateFormFile({}, {})",
                    go_quote(&field.name),
                    go_quote(file_name.unwrap_or_default())
                ));
                lines.push("_, _ = io.Copy(part, bytes.NewReader(content))".to_owned());
            }
        }
    }
    lines
}

fn go(req: &ResolvedRequest<'_>) -> Result<String, String> {
    let mut headers = sent_headers(req);
    let shape = body_shape(req)?;
    let mut imports: Vec<&str> = vec!["fmt", "net/http"];
    let body_expr = match &shape {
        BodyShape::None => {
            imports.push("strings");
            "strings.NewReader(\"\")".to_owned()
        }
        BodyShape::File(path) => {
            imports.push("os");
            format!(
                "func() *os.File {{ f, _ := os.Open({}); return f }}()",
                go_quote(path)
            )
        }
        BodyShape::Raw(text) => {
            imports.push("strings");
            format!("strings.NewReader({})", go_quote(text))
        }
        BodyShape::UrlEncoded(fields) => {
            imports.push("net/url");
            imports.push("strings");
            if !has_header(&headers, "Content-Type") {
                headers.push((
                    "Content-Type".to_owned(),
                    "application/x-www-form-urlencoded".to_owned(),
                ));
            }
            let all: Vec<String> = fields
                .iter()
                .map(|(key, value)| format!("{}: {{{}}}", go_quote(key), go_quote(value)))
                .collect();
            format!(
                "strings.NewReader(url.Values{{{}}}.Encode())",
                all.join(", ")
            )
        }
        BodyShape::Multipart(_) => String::new(),
    };

    let mut lines: Vec<String> = Vec::new();
    if let BodyShape::Multipart(fields) = &shape {
        imports.extend(["bytes", "encoding/base64", "io", "mime/multipart"]);
        lines.push("var buf bytes.Buffer".to_owned());
        lines.push("writer := multipart.NewWriter(&buf)".to_owned());
        lines.extend(go_multipart_lines(fields));
    }
    if matches!(shape, BodyShape::Multipart(_)) {
        lines.push("_ = writer.Close()".to_owned());
        lines.push("body := &buf".to_owned());
    }

    imports.sort();
    imports.dedup();
    let import_block = imports
        .iter()
        .map(|name| format!("\t\"{name}\""))
        .collect::<Vec<_>>()
        .join("\n");
    let body_arg = if matches!(shape, BodyShape::Multipart(_)) {
        "body".to_owned()
    } else {
        body_expr
    };
    let mut main_lines = vec![
        format!(
            "\treq, err := http.NewRequest({}, {}, {})",
            go_quote(req.method.as_str()),
            go_quote(&req.full_url()),
            body_arg
        ),
        "\tif err != nil { panic(err) }".to_owned(),
    ];
    main_lines.extend(lines.iter().map(|line| format!("\t{line}")));
    if matches!(shape, BodyShape::Multipart(_)) {
        main_lines
            .push("\treq.Header.Set(\"Content-Type\", writer.FormDataContentType())".to_owned());
    }
    for (name, value) in &headers {
        main_lines.push(format!(
            "\treq.Header.Set({}, {})",
            go_quote(name),
            go_quote(value)
        ));
    }
    main_lines.push("\tresp, err := http.DefaultClient.Do(req)".to_owned());
    main_lines.push("\tif err != nil { panic(err) }".to_owned());
    main_lines.push("\tfmt.Println(resp.Status)".to_owned());

    Ok(format!(
        "package main\n\nimport (\n{import_block}\n)\n\nfunc main() {{\n{}\n}}\n",
        main_lines.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nyawit_core::domain::collection::SavedRequest;
    use nyawit_core::domain::request::{
        AuthType, BodyType, FormField, FormFieldType, HttpMethod, KeyValue,
    };

    fn key_value(key: &str, value: &str) -> KeyValue {
        KeyValue {
            id: uuid::Uuid::new_v4().to_string(),
            key: key.to_owned(),
            value: value.to_owned(),
            enabled: true,
        }
    }

    fn sample() -> SavedRequest {
        let mut req = SavedRequest::new_in("col".to_owned(), "Create".to_owned());
        req.method = HttpMethod::Post;
        req.url = "https://api.example.com/items".to_owned();
        req.params = vec![key_value("verbose", "true")];
        req.headers = vec![key_value("Accept", "application/json")];
        req.auth_type = AuthType::Bearer;
        req.bearer_token = "tok123".to_owned();
        req.body_type = BodyType::Json;
        req.body = "{\"name\": \"ada\"}".to_owned();
        req
    }

    #[test]
    fn python_js_and_go_carry_method_url_auth_and_body() {
        let request = sample();
        let resolved = request.resolve(None);

        let python = generate(&resolved, CodeLang::Python).unwrap();
        assert!(python.contains("import requests"), "{python}");
        assert!(python.contains("\"POST\""), "{python}");
        assert!(
            python.contains("https://api.example.com/items?verbose=true"),
            "{python}"
        );
        assert!(
            python.contains("\"Authorization\": \"Bearer tok123\""),
            "{python}"
        );
        assert!(
            python.contains("data=\"{\\\"name\\\": \\\"ada\\\"}\""),
            "{python}"
        );

        let js = generate(&resolved, CodeLang::JavaScript).unwrap();
        assert!(js.contains("await fetch("), "{js}");
        assert!(js.contains("method: \"POST\""), "{js}");
        assert!(js.contains("Bearer tok123"), "{js}");
        assert!(js.contains("body:"), "{js}");

        let go = generate(&resolved, CodeLang::Go).unwrap();
        assert!(go.contains("http.NewRequest(\"POST\""), "{go}");
        assert!(go.contains("Bearer tok123"), "{go}");
        assert!(go.contains("strings.NewReader"), "{go}");
        assert!(go.contains("\"net/http\""), "{go}");
    }

    #[test]
    fn a_multipart_file_is_decoded_from_the_inline_base64() {
        let mut req = sample();
        req.body_type = BodyType::FormData;
        req.body = String::new();
        req.form_data_fields = vec![
            FormField {
                id: "f1".to_owned(),
                key: "title".to_owned(),
                value: "Report".to_owned(),
                field_type: FormFieldType::Text,
                enabled: true,
                file_name: None,
                file_data: None,
                file_path: None,
                file_size: None,
                mime_type: None,
            },
            FormField {
                id: "f2".to_owned(),
                key: "doc".to_owned(),
                value: String::new(),
                field_type: FormFieldType::File,
                enabled: true,
                file_name: Some("a.txt".to_owned()),
                file_data: Some("aGVsbG8=".to_owned()),
                file_path: None,
                file_size: None,
                mime_type: Some("text/plain".to_owned()),
            },
        ];
        let resolved = req.resolve(None);

        let python = generate(&resolved, CodeLang::Python).unwrap();
        assert!(
            python.contains("base64.b64decode(\"aGVsbG8=\")"),
            "{python}"
        );
        assert!(python.contains("\"a.txt\""), "{python}");
        assert!(python.contains("files="), "{python}");

        let js = generate(&resolved, CodeLang::JavaScript).unwrap();
        assert!(js.contains("new FormData()"), "{js}");
        assert!(js.contains("atob(\"aGVsbG8=\")"), "{js}");

        let go = generate(&resolved, CodeLang::Go).unwrap();
        assert!(go.contains("multipart.NewWriter"), "{go}");
        assert!(
            go.contains("base64.StdEncoding.DecodeString(\"aGVsbG8=\")"),
            "{go}"
        );
    }

    #[test]
    fn graphql_variables_become_the_json_body() {
        let mut req = sample();
        req.body_type = BodyType::GraphQL;
        req.body = "query { me { id } }".to_owned();
        req.graphql_variables = "{\"v\": 1}".to_owned();
        let resolved = req.resolve(None);
        let python = generate(&resolved, CodeLang::Python).unwrap();
        assert!(python.contains("query { me { id } }"), "{python}");
        assert!(python.contains("\\\"v\\\":1"), "{python}");
        let _ = AuthType::None;
    }

    #[test]
    fn every_bruno_target_carries_method_url_auth_and_body() {
        let request = sample();
        let resolved = request.resolve(None);
        let cases = [
            (CodeTarget::ShellCurl, "curl"),
            (CodeTarget::ShellHttpie, "http POST"),
            (CodeTarget::ShellWget, "--method=POST"),
            (CodeTarget::Go, "http.NewRequest"),
            (CodeTarget::JavaNetHttp, "HttpRequest.newBuilder()"),
            (CodeTarget::JavaScriptXhr, "XMLHttpRequest"),
            (CodeTarget::JavaScriptAxios, "await axios("),
            (CodeTarget::JavaScriptFetch, "await fetch("),
            (CodeTarget::PhpCurl, "curl_init("),
            (CodeTarget::PythonHttpClient, "http.client"),
            (CodeTarget::PythonRequests, "import requests"),
            (CodeTarget::RubyNative, "Net::HTTP::Post"),
        ];
        for (target, marker) in cases {
            let code = generate_target(&resolved, target).unwrap();
            assert!(code.contains(marker), "{target:?}: {code}");
            assert!(
                code.contains("https://api.example.com/items?verbose=true"),
                "{target:?}: {code}"
            );
            assert!(code.contains("Bearer tok123"), "{target:?}: {code}");
            assert!(code.contains("ada"), "{target:?}: {code}");
        }
    }

    #[test]
    fn the_picker_lists_bruno_languages_and_variant_pills() {
        let languages: Vec<&str> = CodeTarget::languages()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(
            languages,
            ["Shell", "Go", "Java", "JavaScript", "PHP", "Python", "Ruby"]
        );
        assert_eq!(CodeTarget::ShellCurl.language(), "Shell");
        assert_eq!(CodeTarget::JavaScriptFetch.variant(), "fetch");
        assert_eq!(
            CodeTarget::first_of("JavaScript"),
            Some(CodeTarget::JavaScriptXhr),
            "Bruno selects xhr first"
        );
        assert_eq!(
            CodeTarget::first_of("Python"),
            Some(CodeTarget::PythonHttpClient)
        );
    }
}
