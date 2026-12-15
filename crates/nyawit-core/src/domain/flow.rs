//! A saved flow: a named, ordered chain of requests from one collection,
//! with extract-and-bind between steps.
//!
//! Each step sends its request, then evaluates its [`ExtractRule`]s
//! against that step's response; extracted values are set into the
//! environment the next step sends with (on top of whatever the scripts'
//! `set_env` already changed). A rule that can't be evaluated is a
//! warning, never a reason to stop the flow.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

impl Serialize for ExtractSource {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let text = match self {
            Self::BodyJsonPointer(path) => format!("body:{path}"),
            Self::Header(name) => format!("header:{name}"),
            Self::Status => "status".to_owned(),
        };
        serializer.serialize_str(&text)
    }
}

impl<'de> Deserialize<'de> for ExtractSource {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SourceVisitor;
        impl<'de> de::Visitor<'de> for SourceVisitor {
            type Value = ExtractSource;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("`body:<path>`, `header:<name>` or `status`")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if value == "status" {
                    return Ok(ExtractSource::Status);
                }
                if let Some(path) = value.strip_prefix("body:") {
                    return Ok(ExtractSource::BodyJsonPointer(path.to_owned()));
                }
                if let Some(name) = value.strip_prefix("header:") {
                    return Ok(ExtractSource::Header(name.to_owned()));
                }
                Err(E::custom(format!("unknown extract source {value:?}")))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                // The pre-string stored form: {"BodyJsonPointer": "a.b"} etc.
                let Some(key) = map.next_key::<String>()? else {
                    return Err(de::Error::custom("empty extract source"));
                };
                match key.as_str() {
                    "BodyJsonPointer" => Ok(ExtractSource::BodyJsonPointer(map.next_value()?)),
                    "Header" => Ok(ExtractSource::Header(map.next_value()?)),
                    "Status" => {
                        let _ = map.next_value::<de::IgnoredAny>()?;
                        Ok(ExtractSource::Status)
                    }
                    other => Err(de::Error::custom(format!("unknown extract source {other:?}"))),
                }
            }
        }
        deserializer.deserialize_any(SourceVisitor)
    }
}

use super::response::HttpResponse;

/// A named ordered chain of requests, all from `collection_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flow {
    pub id: String,
    pub name: String,
    pub collection_id: String,
    #[serde(default)]
    pub steps: Vec<FlowStep>,
    /// Milliseconds since the Unix epoch.
    #[serde(default)]
    pub created_at: i64,
}

/// One request in a flow, plus what to pull out of its response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowStep {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extract: Vec<ExtractRule>,
}

/// Pull one value out of a step's response into an environment variable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractRule {
    pub source: ExtractSource,
    pub var_name: String,
}

/// Where an [`ExtractRule`] reads from.
///
/// Serialized as one string (`body:<path>`, `header:<name>`, `status`):
/// `serde_yaml` cannot deserialize the derived externally-tagged form when
/// the surrounding struct is flattened into a workspace file, and the
/// string form is what a hand-edited flow file should read like anyway.
/// Deserialization also accepts the derived map form
/// (`{BodyJsonPointer: ...}` etc.) so flows stored before this change
/// (in the database's JSON column) still load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractSource {
    /// A dot path into the JSON body, e.g. `data.token` or `items.0.id`.
    ///
    /// This is a deliberately small subset of JSON Pointer: segments are
    /// separated by `.`, a numeric segment indexes an array, any other
    /// segment names an object key. There is no escaping, so keys that
    /// contain a `.` cannot be addressed, and `~0`/`~1` escapes are not
    /// processed.
    BodyJsonPointer(String),
    /// A response header value; the name matches case-insensitively.
    Header(String),
    /// The numeric HTTP status (`"200"`).
    Status,
}

impl Flow {
    /// An empty flow with a fresh id, created now.
    pub fn new(name: String, collection_id: String) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            collection_id,
            steps: Vec::new(),
            created_at: crate::time::now_millis(),
        }
    }

    /// Appends a step sending `request_id`, with no extracts.
    pub fn push_step(&mut self, request_id: String) {
        self.steps.push(FlowStep {
            request_id,
            extract: Vec::new(),
        });
    }
}

impl ExtractRule {
    /// The value this rule pulls out of `response`, or why it couldn't.
    ///
    /// A blank `var_name` is an error: there would be nothing to bind.
    pub fn evaluate(&self, response: &HttpResponse) -> Result<String, String> {
        if self.var_name.trim().is_empty() {
            return Err("extract has no variable name".to_owned());
        }
        match &self.source {
            ExtractSource::BodyJsonPointer(path) => json_pointer(&response.body, path),
            ExtractSource::Header(name) => response
                .headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
                .ok_or_else(|| format!("no {name} header in the response")),
            ExtractSource::Status => {
                if response.status == 0 {
                    Err("no response to take a status from".to_owned())
                } else {
                    Ok(response.status.to_string())
                }
            }
        }
    }

    /// A short rendering of the source, for dialog rows and warnings.
    pub fn describe(&self) -> String {
        match &self.source {
            ExtractSource::BodyJsonPointer(path) => format!("body {path}"),
            ExtractSource::Header(name) => format!("header {name}"),
            ExtractSource::Status => "status".to_owned(),
        }
    }
}

/// Evaluates every rule in `rules` against `response`: the bindings that
/// succeeded (in order) and one warning per rule that didn't.
pub fn eval_extracts(
    response: &HttpResponse,
    rules: &[ExtractRule],
) -> (Vec<(String, String)>, Vec<String>) {
    let mut bound = Vec::new();
    let mut warnings = Vec::new();
    for rule in rules {
        match rule.evaluate(response) {
            Ok(value) => bound.push((rule.var_name.clone(), value)),
            Err(error) => warnings.push(format!(
                "extract {} → {}: {error}",
                rule.describe(),
                rule.var_name
            )),
        }
    }
    (bound, warnings)
}

/// Subset of JSON Pointer over a JSON body: dot-separated segments, a
/// numeric segment indexes an array, any other names an object key.
/// Scalars stringify plainly (`42`, `true`); objects and arrays keep
/// their compact JSON text. `null` binds as `"null"`.
fn json_pointer(body: &str, path: &str) -> Result<String, String> {
    let path = path.trim().trim_start_matches('.');
    if path.is_empty() {
        return Err("empty body path".to_owned());
    }
    let mut value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("body is not JSON: {e}"))?;
    for segment in path.split('.') {
        if segment.is_empty() {
            return Err(format!("empty segment in body path '{path}'"));
        }
        value = match &value {
            serde_json::Value::Array(items) => {
                let index: usize = segment
                    .parse()
                    .map_err(|_| format!("'{segment}' is not an index into an array"))?;
                items
                    .get(index)
                    .cloned()
                    .ok_or_else(|| format!("array has no index {index}"))?
            }
            serde_json::Value::Object(map) => map
                .get(segment)
                .cloned()
                .ok_or_else(|| format!("body has no '{segment}'"))?,
            _ => return Err(format!("'{segment}' looks inside a scalar value")),
        };
    }
    Ok(match value {
        serde_json::Value::String(text) => text,
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn response(body: &str) -> HttpResponse {
        HttpResponse {
            status: 201,
            headers: HashMap::from([("X-Token".to_owned(), "abc".to_owned())]),
            body: body.to_owned(),
            ..Default::default()
        }
    }

    fn rule(source: ExtractSource, var: &str) -> ExtractRule {
        ExtractRule {
            source,
            var_name: var.to_owned(),
        }
    }

    #[test]
    fn body_pointer_walks_objects_and_arrays() {
        let resp = response(r#"{"data":{"token":"t1"},"items":[{"id":7},true],"n":42}"#);
        let cases = [
            ("data.token", "t1"),
            ("items.0.id", "7"),
            ("items.1", "true"),
            ("n", "42"),
        ];
        for (path, expected) in cases {
            let got = rule(ExtractSource::BodyJsonPointer(path.into()), "v")
                .evaluate(&resp)
                .unwrap();
            assert_eq!(got, expected, "{path}");
        }
    }

    #[test]
    fn body_pointer_failures_are_worded() {
        let resp = response(r#"{"a":{"b":1}}"#);
        for path in ["a.c", "a.b.c", "a..b", ""] {
            assert!(
                rule(ExtractSource::BodyJsonPointer(path.into()), "v")
                    .evaluate(&resp)
                    .is_err(),
                "{path}"
            );
        }
        let plain = response("not json");
        assert!(
            rule(ExtractSource::BodyJsonPointer("a".into()), "v")
                .evaluate(&plain)
                .is_err()
        );
        let missing_index = rule(ExtractSource::BodyJsonPointer("a.9".into()), "v");
        assert!(
            missing_index.evaluate(&resp).is_err(),
            "index into object by missing key"
        );
    }

    #[test]
    fn header_and_status_extracts() {
        let resp = response("{}");
        assert_eq!(
            rule(ExtractSource::Header("x-token".into()), "t")
                .evaluate(&resp)
                .unwrap(),
            "abc"
        );
        assert!(
            rule(ExtractSource::Header("missing".into()), "t")
                .evaluate(&resp)
                .is_err()
        );
        assert_eq!(
            rule(ExtractSource::Status, "s").evaluate(&resp).unwrap(),
            "201"
        );
        let none = HttpResponse::default();
        assert!(rule(ExtractSource::Status, "s").evaluate(&none).is_err());
    }

    #[test]
    fn a_blank_variable_name_never_binds() {
        let resp = response("{}");
        assert!(rule(ExtractSource::Status, "  ").evaluate(&resp).is_err());
    }

    #[test]
    fn eval_collects_bindings_and_warnings_without_stopping() {
        let resp = response(r#"{"ok":"yes"}"#);
        let rules = vec![
            rule(ExtractSource::BodyJsonPointer("ok".into()), "a"),
            rule(ExtractSource::BodyJsonPointer("nope".into()), "b"),
            rule(ExtractSource::Status, "c"),
        ];
        let (bound, warnings) = eval_extracts(&resp, &rules);
        assert_eq!(
            bound,
            vec![
                ("a".to_owned(), "yes".to_owned()),
                ("c".to_owned(), "201".to_owned())
            ]
        );
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("nope"), "{}", warnings[0]);
    }

    #[test]
    fn flows_round_trip_through_json() {
        let mut flow = Flow::new("Login then list".into(), "c1".into());
        flow.push_step("r1".into());
        flow.steps[0].extract.push(rule(
            ExtractSource::BodyJsonPointer("data.token".into()),
            "token",
        ));
        flow.steps.push(FlowStep {
            request_id: "r2".into(),
            extract: vec![rule(ExtractSource::Status, "code")],
        });
        let json = serde_json::to_string(&flow).unwrap();
        let back: Flow = serde_json::from_str(&json).unwrap();
        assert_eq!(back, flow);
    }
}
