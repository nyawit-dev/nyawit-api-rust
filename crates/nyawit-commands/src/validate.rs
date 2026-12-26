//! Server-side argument validation against each tool's own JSON
//! Schema (MCP review item 10). Before this, a mistyped field name or
//! a malformed row was silently dropped and the agent believed the
//! call had done what it asked. Now every call is checked against
//! the registry schema first and *all* violations come back at once,
//! with the closest known field suggested for a typo.
//!
//! The validator covers the schema subset the registry actually
//! uses: `type`, `required`, `properties`, `additionalProperties`
//! (false or a schema), `items`, `enum`, `minimum`/`maximum`,
//! `minItems`/`maxItems`, `minLength`/`maxLength`. It is not a
//! general JSON Schema engine and does not pretend to be.

use serde_json::Value;

/// Validates `args` against `schema`; `Ok(())` or one message
/// listing every violation found.
pub(crate) fn validate_args(tool: &str, schema: &Value, args: &Value) -> Result<(), String> {
    let mut errors = Vec::new();
    check(schema, args, "", &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "invalid arguments for {tool}: {}",
            errors.join("; ")
        ))
    }
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                "integer"
            } else {
                "number"
            }
        }
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn at(path: &str) -> String {
    if path.is_empty() {
        "arguments".to_owned()
    } else {
        format!("'{path}'")
    }
}

#[allow(clippy::too_many_lines)] // JSON-schema subset, one recursive pass
fn check(schema: &Value, value: &Value, path: &str, errors: &mut Vec<String>) {
    if let Some(variants) = schema.get("enum").and_then(Value::as_array)
        && !variants.contains(value)
    {
        let allowed: Vec<String> = variants
            .iter()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
            .collect();
        errors.push(format!(
            "{} must be one of {}, not {}",
            at(path),
            allowed.join(", "),
            value
        ));
        return;
    }
    let Some(kind) = schema.get("type").and_then(Value::as_str) else {
        return;
    };
    let ok = match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "number" => value.is_number(),
        "null" => value.is_null(),
        _ => true,
    };
    if !ok {
        errors.push(format!(
            "{} must be a {kind}, not a {}",
            at(path),
            type_name(value)
        ));
        return;
    }
    match kind {
        "object" => {
            let object = value.as_object().expect("checked object");
            let properties = schema.get("properties").and_then(Value::as_object);
            if let Some(required) = schema.get("required").and_then(Value::as_array) {
                for name in required.iter().filter_map(Value::as_str) {
                    if !object.contains_key(name) {
                        errors.push(format!("missing required argument '{name}'"));
                    }
                }
            }
            for (key, item) in object {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                match properties.and_then(|props| props.get(key)) {
                    Some(sub) => check(sub, item, &child, errors),
                    None => match schema.get("additionalProperties") {
                        Some(Value::Bool(false)) => {
                            let mut message = format!("unknown argument '{child}'");
                            if let Some(props) = properties
                                && let Some(close) = closest(key, props.keys())
                            {
                                message.push_str(&format!(" (did you mean '{close}'?)"));
                            }
                            errors.push(message);
                        }
                        Some(sub @ Value::Object(_)) => check(sub, item, &child, errors),
                        _ => {}
                    },
                }
            }
        }
        "array" => {
            let items = value.as_array().expect("checked array");
            if let Some(max) = schema.get("maxItems").and_then(Value::as_u64)
                && items.len() as u64 > max
            {
                errors.push(format!(
                    "{} holds {} items; at most {max} are allowed",
                    at(path),
                    items.len()
                ));
            }
            if let Some(min) = schema.get("minItems").and_then(Value::as_u64)
                && (items.len() as u64) < min
            {
                errors.push(format!(
                    "{} holds {} items; at least {min} are required",
                    at(path),
                    items.len()
                ));
            }
            if let Some(sub) = schema.get("items") {
                for (index, item) in items.iter().enumerate() {
                    check(sub, item, &format!("{path}[{index}]"), errors);
                }
            }
        }
        "string" => {
            let text = value.as_str().expect("checked string");
            if let Some(max) = schema.get("maxLength").and_then(Value::as_u64)
                && text.chars().count() as u64 > max
            {
                errors.push(format!("{} is longer than {max} characters", at(path)));
            }
            if let Some(min) = schema.get("minLength").and_then(Value::as_u64)
                && (text.chars().count() as u64) < min
            {
                errors.push(format!("{} needs at least {min} characters", at(path)));
            }
        }
        "integer" | "number" => {
            if let Some(number) = value.as_f64() {
                if let Some(min) = schema.get("minimum").and_then(Value::as_f64)
                    && number < min
                {
                    errors.push(format!("{} must be at least {min}", at(path)));
                }
                if let Some(max) = schema.get("maximum").and_then(Value::as_f64)
                    && number > max
                {
                    errors.push(format!("{} must be at most {max}", at(path)));
                }
            }
        }
        _ => {}
    }
}

/// The known field closest to a typo, when one is plausibly meant:
/// a prefix of it, it a prefix of the field, or edit distance ≤ 2.
fn closest<'a>(typo: &str, known: impl Iterator<Item = &'a String>) -> Option<&'a str> {
    let mut best: Option<(usize, &'a str)> = None;
    for candidate in known {
        let distance = edit_distance(&typo.to_ascii_lowercase(), &candidate.to_ascii_lowercase());
        let prefix = candidate.starts_with(typo) || typo.starts_with(candidate.as_str());
        if (distance <= 2 || prefix) && best.is_none_or(|(score, _)| distance < score) {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let next = (row[j + 1] + 1).min(row[j] + 1).min(previous + cost);
            previous = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "collection": {"type": "string"},
                "path": {"type": "string"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 200},
                "mode": {"type": "string", "enum": ["full", "none"]},
                "headers": {"type": "array", "items": {
                    "type": "object",
                    "properties": {"key": {"type": "string"}, "value": {"type": "string"}},
                    "required": ["key", "value"],
                    "additionalProperties": false,
                }},
                "variables": {"type": "object", "additionalProperties": {"type": "string"}},
            },
            "required": ["collection", "path"],
            "additionalProperties": false,
        })
    }

    #[test]
    fn a_typo_is_named_with_the_field_it_probably_meant() {
        let error = validate_args(
            "request.get",
            &schema(),
            &json!({"collection": "c", "pat": "a"}),
        )
        .unwrap_err();
        assert!(error.contains("unknown argument 'pat'"), "{error}");
        assert!(error.contains("did you mean 'path'"), "{error}");
        assert!(
            error.contains("missing required argument 'path'"),
            "{error}"
        );
    }

    #[test]
    fn wrong_types_enums_ranges_and_rows_are_all_reported() {
        let error = validate_args(
            "x",
            &schema(),
            &json!({
                "collection": "c", "path": 3, "limit": 0, "mode": "all",
                "headers": [{"key": "A"}, {"key": "B", "value": 1, "extra": true}],
                "variables": {"n": 5},
            }),
        )
        .unwrap_err();
        for needle in [
            "'path' must be a string",
            "'limit' must be at least 1",
            "'mode' must be one of full, none",
            "missing required argument 'value'",
            "'headers[1].value' must be a string",
            "unknown argument 'headers[1].extra'",
            "'variables.n' must be a string",
        ] {
            assert!(error.contains(needle), "{needle} missing from {error}");
        }
    }

    #[test]
    fn valid_arguments_pass() {
        validate_args(
            "x",
            &schema(),
            &json!({"collection": "c", "path": "a", "limit": 5, "mode": "full",
                    "headers": [{"key": "A", "value": "b"}], "variables": {"n": "5"}}),
        )
        .unwrap();
    }
}
