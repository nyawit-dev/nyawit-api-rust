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
                mime_type,
            } => {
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
                        mime_type,
                    } => {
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
                mime_type: _,
            } => {
                lines.push(format!(
                    "content, _ := base64.StdEncoding.DecodeString({})",
                    go_quote(data.unwrap_or_default())
                ));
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
}
