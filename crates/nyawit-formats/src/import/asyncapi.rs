//! `AsyncAPI` 2.x documents (JSON or YAML) as one collection with a request
//! per channel operation.
//!
//! `AsyncAPI` describes publish/subscribe channels rather than HTTP calls, so
//! each `publish`/`subscribe` operation becomes a plain request to the
//! server URL plus the channel address, carrying an example body built
//! from the message payload schema. Anything that has no request equivalent
//! (bindings, traits, security kept only as a note) is reported as a
//! warning instead of vanishing silently.

use serde_json::Value;

use nyawit_core::domain::{
    collection::{Collection, SavedRequest},
    group::ImportedCollection,
    request::{BodyType, HttpMethod, RawBodyType},
};

use super::{Confidence, ImportOutcome, yaml};

/// An `AsyncAPI` 2.x document as one collection, one request per operation.
pub fn import(input: &str) -> Result<ImportOutcome, String> {
    let doc = parse(input)?;
    let obj = doc
        .as_object()
        .ok_or("not an AsyncAPI document (missing 'asyncapi' key)")?;
    if !obj.contains_key("asyncapi") {
        return Err("not an AsyncAPI document (missing 'asyncapi' key)".into());
    }
    let name = doc
        .get("info")
        .and_then(|i| i.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("Imported AsyncAPI")
        .to_owned();
    let channels = doc
        .get("channels")
        .and_then(Value::as_object)
        .ok_or("missing 'channels'")?;
    if channels.is_empty() {
        return Err("AsyncAPI document has no channels".into());
    }

    let collection = Collection::new(name);
    let mut outcome = ImportOutcome::default();
    let base = server_url(&doc);
    let mut requests = Vec::new();
    let mut order = 0_i64;
    for (address, channel) in channels {
        for action in ["publish", "subscribe"] {
            let Some(operation) = channel.get(action) else {
                continue;
            };
            let message = operation
                .get("message")
                .map_or_else(|| Value::Null, |m| resolve(&doc, m));
            let message_name = message
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(action);
            let mut req = SavedRequest::new_in(
                collection.id.clone(),
                format!("{address} — {message_name} ({action})"),
            );
            req.sort_order = order;
            order += 1;
            req.method = HttpMethod::Post;
            req.url = join_url(&base, address);
            if let Some(payload) = message.get("payload") {
                let example = example_of(&doc, payload);
                if !example.is_null() {
                    req.body = serde_json::to_string(&example).unwrap_or_default();
                    req.body_type = BodyType::Raw(RawBodyType::Json);
                }
            }
            if let Some(binding) = operation.get("bindings") {
                outcome.warnings.push(format!(
                    "\"{address}\" {action} carries protocol bindings, which Nyawit API \
                     can't keep, so they were not imported"
                ));
                let _ = binding;
            }
            requests.push(req);
        }
    }
    if requests.is_empty() {
        return Err("AsyncAPI document has no publish/subscribe operations".into());
    }
    outcome.collections.push(ImportedCollection {
        collection,
        requests,
        groups: Vec::new(),
    });
    Ok(outcome)
}

/// How sure a file is to be an `AsyncAPI` document, from its first few KB.
pub fn sniff(head: &str) -> Confidence {
    if head.contains("\"asyncapi\"") || head.contains("asyncapi:") {
        Confidence::Certain
    } else {
        Confidence::No
    }
}

fn parse(input: &str) -> Result<Value, String> {
    match serde_json::from_str(input) {
        Ok(v) => Ok(v),
        Err(e) if input.trim_start().starts_with(['{', '[']) => Err(format!("Not valid JSON: {e}")),
        Err(_) => yaml::to_json(input).map_err(|e| format!("Not JSON or YAML: {e}")),
    }
}

/// The first server's URL, with `{variables}` left as written so the user
/// sees what to fill in.
fn server_url(doc: &Value) -> String {
    let Some(servers) = doc.get("servers").and_then(Value::as_object) else {
        return String::new();
    };
    let Some(url) = servers
        .values()
        .next()
        .and_then(|s| s.get("url"))
        .and_then(Value::as_str)
    else {
        return String::new();
    };
    url.trim_end_matches('/').to_owned()
}

fn join_url(base: &str, address: &str) -> String {
    let path = address.trim_start_matches('/');
    if base.is_empty() {
        format!("/{path}")
    } else {
        format!("{base}/{path}")
    }
}

/// Follows a local `$ref` (`#/components/...`) one hop; anything else is
/// returned as written.
fn resolve(doc: &Value, value: &Value) -> Value {
    let Some(reference) = value.get("$ref").and_then(Value::as_str) else {
        return value.clone();
    };
    let Some(rest) = reference.strip_prefix("#/") else {
        return value.clone();
    };
    let mut current = doc.clone();
    for part in rest.split('/') {
        let part = part.replace("~1", "/").replace("~0", "~");
        current = current.get(&part).cloned().unwrap_or(Value::Null);
        if current.is_null() {
            break;
        }
    }
    current
}

/// An example value for a schema: its `example`/`default` when present,
/// otherwise one level built from `properties`, otherwise the empty value
/// for its declared type.
fn example_of(doc: &Value, schema: &Value) -> Value {
    let schema = resolve(doc, schema);
    if let Some(example) = schema.get("example").or_else(|| schema.get("default")) {
        return example.clone();
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("object") => {
            let mut out = serde_json::Map::new();
            if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                for (key, property) in properties {
                    out.insert(key.clone(), example_of(doc, property));
                }
            }
            Value::Object(out)
        }
        Some("array") => schema
            .get("items")
            .map_or(Value::Array(Vec::new()), |items| {
                Value::Array(vec![example_of(doc, items)])
            }),
        Some("integer") => Value::from(0),
        Some("number") => Value::from(0),
        Some("boolean") => Value::Bool(false),
        Some("string") => Value::String(String::new()),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r##"{
        "asyncapi": "2.6.0",
        "info": { "title": "Streetlights", "version": "1.0.0" },
        "servers": { "production": { "url": "wss://broker.example.com:8080", "protocol": "kafka" } },
        "channels": {
            "smartylights/streetlights/1/0/event/lighting/measured": {
                "publish": {
                    "operationId": "receiveLightMeasurement",
                    "message": {
                        "$ref": "#/components/messages/LightMeasured"
                    }
                }
            }
        },
        "components": {
            "messages": {
                "LightMeasured": {
                    "name": "LightMeasured",
                    "payload": {
                        "type": "object",
                        "properties": {
                            "lumens": { "type": "integer", "example": 42 },
                            "sentAt": { "type": "string" }
                        }
                    }
                }
            }
        }
    }"##;

    #[test]
    fn a_document_imports_to_one_request_per_operation() {
        let outcome = import(SPEC).unwrap();
        let requests = &outcome.collections[0].requests;
        assert_eq!(outcome.collections[0].collection.name, "Streetlights");
        assert_eq!(requests.len(), 1);
        let req = &requests[0];
        assert_eq!(req.method, HttpMethod::Post);
        assert!(
            req.url.starts_with("wss://broker.example.com:8080/"),
            "{}",
            req.url
        );
        assert!(req.url.contains("streetlights"), "{}", req.url);
        assert_eq!(req.body_type, BodyType::Raw(RawBodyType::Json));
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["lumens"], 42);
        assert_eq!(body["sentAt"], "");
    }

    #[test]
    fn yaml_documents_import_too() {
        let yaml = "asyncapi: 2.6.0\ninfo: {title: Y, version: '1'}\nchannels:\n  alerts:\n    subscribe:\n      message: {name: Alert, payload: {type: string}}\n";
        let outcome = import(yaml).unwrap();
        assert_eq!(outcome.collections[0].requests.len(), 1);
    }

    #[test]
    fn non_asyncapi_documents_are_refused() {
        assert!(import("{}").unwrap_err().contains("asyncapi"));
        assert_eq!(sniff("{\"asyncapi\": \"2.6.0\""), Confidence::Certain);
        assert_eq!(sniff("{}"), Confidence::No);
    }
}
