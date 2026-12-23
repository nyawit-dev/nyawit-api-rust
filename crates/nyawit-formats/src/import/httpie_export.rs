use std::str::FromStr;

use serde::Deserialize;

use nyawit_core::domain::{
    collection::{Collection, SavedRequest},
    group::ImportedCollection,
    request::{BodyType, HttpMethod, KeyValue, RawBodyType},
};

#[derive(Deserialize)]
struct HttpieExport {
    name: Option<String>,
    requests: Vec<HttpieRequest>,
}

#[derive(Deserialize)]
struct HttpieRequest {
    name: Option<String>,
    method: Option<String>,
    url: Option<String>,
    headers: Option<std::collections::HashMap<String, String>>,
    body: Option<String>,
    #[serde(rename = "body_type")]
    body_type: Option<String>,
}

pub fn import(json: &str) -> Result<Vec<ImportedCollection>, String> {
    let export: HttpieExport =
        serde_json::from_str(json).map_err(|e| format!("Not a valid HTTPie export: {e}"))?;

    let col_name = export
        .name
        .unwrap_or_else(|| "Imported from HTTPie".to_owned());

    let mut requests = Vec::new();

    for req in export.requests {
        let name = req.name.unwrap_or_else(|| "Untitled".to_owned());
        let method = req
            .method
            .and_then(|m| HttpMethod::from_str(&m).ok())
            .unwrap_or(HttpMethod::Get);
        let url = req.url.unwrap_or_default();

        let mut headers = Vec::new();
        if let Some(h) = req.headers {
            for (key, value) in h {
                let disabled = key.starts_with('!');
                let clean_key = key.trim_start_matches('!');
                headers.push(KeyValue {
                    id: uuid::Uuid::new_v4().to_string(),
                    key: clean_key.to_owned(),
                    value,
                    enabled: !disabled,
                });
            }
        }

        let body = req.body.unwrap_or_default();

        let body_type = match req.body_type.as_deref() {
            Some("json") => BodyType::Raw(RawBodyType::Json),
            Some("graphql") => BodyType::GraphQL,
            Some("text" | "plain") => BodyType::Raw(RawBodyType::Text),
            Some("form" | "form-data") => BodyType::FormData,
            _ => {
                let trimmed = body.trim();
                if trimmed.starts_with('{') || trimmed.starts_with('[') {
                    BodyType::Raw(RawBodyType::Json)
                } else if !body.is_empty() {
                    BodyType::Raw(RawBodyType::Text)
                } else {
                    BodyType::None
                }
            }
        };

        let mut saved = SavedRequest::new_in(String::new(), name);
        saved.method = method;
        saved.url = url;
        saved.headers = headers;
        saved.body = body;
        saved.body_type = body_type;
        requests.push(saved);
    }

    if requests.is_empty() {
        return Err("No requests found in HTTPie export".to_owned());
    }

    let collection = Collection::new(col_name);
    for req in &mut requests {
        req.collection_id.clone_from(&collection.id);
    }

    Ok(vec![ImportedCollection {
        collection,
        requests,
        groups: Vec::new(),
    }])
}
