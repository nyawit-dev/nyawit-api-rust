//! A GraphQL schema as fetched by introspection: the type names, fields
//! and arguments an editor can complete and validate against. Pure data
//! parsed from the introspection JSON — fetching it is the caller's job
//! (a normal GraphQL request whose body is [`INTROSPECTION_QUERY`]).

use serde_json::Value;

/// The standard introspection query, naming only what this module keeps:
/// types with fields/args, enum values and the root operation types.
pub const INTROSPECTION_QUERY: &str = "\
query IntrospectionQuery {\
  __schema {\
    queryType { name }\
    mutationType { name }\
    subscriptionType { name }\
    types {\
      name kind description\
      fields(includeDeprecated: true) {\
        name description\
        args { name description type { kind name ofType { kind name ofType { kind name ofType { kind name } } } } }\
      }\
      inputFields { name description type { kind name ofType { kind name ofType { kind name } } } }\
      enumValues(includeDeprecated: true) { name description }\
    }\
  }\
}";

/// One field argument, with its rendered type (`[ID!]!`, `String`, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GqlArg {
    pub name: String,
    pub type_name: String,
    pub description: Option<String>,
}

/// One field of an object/interface type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GqlField {
    pub name: String,
    pub type_name: String,
    pub description: Option<String>,
    pub args: Vec<GqlArg>,
}

/// One named type in the schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GqlType {
    pub name: String,
    /// `OBJECT`, `INTERFACE`, `INPUT_OBJECT`, `SCALAR`, `ENUM`, `UNION`.
    pub kind: String,
    pub description: Option<String>,
    pub fields: Vec<GqlField>,
    pub enum_values: Vec<String>,
    /// Input-object fields, shaped like [`GqlField`] without a result type.
    pub input_fields: Vec<GqlArg>,
}

/// The schema, with its root operation type names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GqlSchema {
    pub query_type: Option<String>,
    pub mutation_type: Option<String>,
    pub subscription_type: Option<String>,
    pub types: Vec<GqlType>,
}

impl GqlSchema {
    /// Every type worth completing: the introspection types (`__…`)
    /// are left out.
    pub fn type_names(&self) -> Vec<&str> {
        self.types
            .iter()
            .map(|t| t.name.as_str())
            .filter(|name| !name.starts_with("__"))
            .collect()
    }

    pub fn type_named(&self, name: &str) -> Option<&GqlType> {
        self.types.iter().find(|t| t.name == name)
    }

    /// The fields of `type_name` (object/interface) or its input fields
    /// (input objects): what completion offers after `type_name.` or
    /// inside its argument list.
    pub fn field_names(&self, type_name: &str) -> Vec<&str> {
        let Some(found) = self.type_named(type_name) else {
            return Vec::new();
        };
        if found.kind == "INPUT_OBJECT" {
            found.input_fields.iter().map(|f| f.name.as_str()).collect()
        } else {
            found.fields.iter().map(|f| f.name.as_str()).collect()
        }
    }

    /// Whether `type_name` has a field called `field` — the check behind
    /// "this selection does not exist on type X" validation hints.
    pub fn has_field(&self, type_name: &str, field: &str) -> bool {
        self.field_names(type_name).contains(&field)
    }

    /// Types matching `query` (case-insensitive substring of the name or
    /// a field name), root operation types first, introspection types
    /// left out. An empty query lists everything in that order — the
    /// schema explorer's list.
    pub fn search_types(&self, query: &str) -> Vec<&GqlType> {
        let needle = query.trim().to_lowercase();
        let roots = [
            self.query_type.as_deref(),
            self.mutation_type.as_deref(),
            self.subscription_type.as_deref(),
        ];
        let mut found: Vec<&GqlType> = self
            .types
            .iter()
            .filter(|t| !t.name.starts_with("__"))
            .filter(|t| {
                needle.is_empty()
                    || t.name.to_lowercase().contains(&needle)
                    || t.fields
                        .iter()
                        .any(|f| f.name.to_lowercase().contains(&needle))
            })
            .collect();
        found.sort_by_key(|t| {
            let root_rank = roots
                .iter()
                .position(|r| *r == Some(t.name.as_str()))
                .unwrap_or(usize::MAX);
            (root_rank, t.name.clone())
        });
        found
    }

    /// A starter selection for `field` of `type_name`: the field with
    /// placeholder arguments and, for object results, its scalar fields
    /// one level deep — what the explorer inserts into the query.
    pub fn field_snippet(&self, type_name: &str, field_name: &str) -> Option<String> {
        let field = self
            .type_named(type_name)?
            .fields
            .iter()
            .find(|f| f.name == field_name)?;
        let mut snippet = field.name.clone();
        if !field.args.is_empty() {
            let args: Vec<String> = field
                .args
                .iter()
                .map(|a| format!("{}: {}", a.name, placeholder(&a.type_name)))
                .collect();
            snippet.push_str(&format!("({})", args.join(", ")));
        }
        if let Some(result) = self.type_named(named_type(&field.type_name))
            && matches!(result.kind.as_str(), "OBJECT" | "INTERFACE")
        {
            let scalars: Vec<&str> = result
                .fields
                .iter()
                .filter(|f| {
                    self.type_named(named_type(&f.type_name))
                        .is_none_or(|t| matches!(t.kind.as_str(), "SCALAR" | "ENUM"))
                })
                .take(8)
                .map(|f| f.name.as_str())
                .collect();
            if scalars.is_empty() {
                snippet.push_str(" {\n  \n}");
            } else {
                snippet.push_str(&format!(" {{\n  {}\n}}", scalars.join("\n  ")));
            }
        }
        Some(snippet)
    }
}

fn placeholder(type_name: &str) -> &'static str {
    match named_type(type_name) {
        "Int" | "Float" => "0",
        "Boolean" => "true",
        _ => "\"\"",
    }
}

/// The byte range of the partial word ending at `cursor` (the text a
/// completion would replace), and the word itself.
pub fn word_range_before_cursor(query: &str, cursor: usize) -> (usize, usize, &str) {
    let cursor = cursor.min(query.len());
    let mut start = cursor;
    for (index, ch) in query[..cursor].char_indices().rev() {
        if ch.is_alphanumeric() || ch == '_' {
            start = index;
        } else {
            break;
        }
    }
    (start, cursor, &query[start..cursor])
}

fn named_type(rendered: &str) -> &str {
    rendered.trim_matches(|c| c == '[' || c == ']' || c == '!')
}

/// Completion candidates for the cursor inside `query`: the field names
/// of the innermost enclosing selection (the operation root outside any
/// selection), filtered by the partial word at the cursor. The scan is
/// deliberately small — it tracks braces and field names, skipping
/// string literals — enough to know which type's fields are on offer,
/// including through a field's object-typed result.
// The scanner is one pass over the context; splitting it would scatter
// the stack/last-field state it tracks.
#[allow(clippy::too_many_lines)]
pub fn completion_candidates(schema: &GqlSchema, query: &str, cursor: usize) -> Vec<String> {
    let (word_start, _end, prefix) = word_range_before_cursor(query, cursor);
    let context = &query[..word_start];
    let root = if context.trim_start().starts_with("mutation") {
        schema.mutation_type.as_deref()
    } else if context.trim_start().starts_with("subscription") {
        schema.subscription_type.as_deref()
    } else {
        schema.query_type.as_deref()
    };
    // Scan the context after the optional operation keyword, tracking the
    // selection stack: field name -> its named result type on `{`.
    let bytes = context.as_bytes();
    let mut stack: Vec<String> = Vec::new();
    let mut last_field: Option<String> = None;
    let mut i = 0;
    let mut first_token = true;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'"' => {
                // Skip a string literal (\" escapes included).
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 1;
                    } else if bytes[i] == b'"' {
                        break;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'{' => {
                let parent = stack.last().map(String::as_str).or(root);
                let pushed = match (&last_field, parent) {
                    (Some(field_name), Some(parent_name)) => schema
                        .type_named(parent_name)
                        .and_then(|parent_type| {
                            parent_type.fields.iter().find(|f| &f.name == field_name)
                        })
                        .map_or_else(String::new, |f| named_type(&f.type_name).to_owned()),
                    _ => parent.unwrap_or_default().to_owned(),
                };
                stack.push(pushed);
                last_field = None;
                i += 1;
            }
            b'}' => {
                stack.pop();
                last_field = None;
                i += 1;
            }
            b'(' => {
                // Arguments: skip to the matching close paren (nested
                // parens and strings tolerated by depth counting).
                let mut depth = 0usize;
                while i < bytes.len() {
                    match bytes[i] {
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        b'"' => {
                            i += 1;
                            while i < bytes.len() && bytes[i] != b'"' {
                                if bytes[i] == b'\\' {
                                    i += 1;
                                }
                                i += 1;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                i += 1;
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &context[start..i];
                if first_token && matches!(word, "query" | "mutation" | "subscription") {
                    first_token = false;
                    continue;
                }
                first_token = false;
                if word != "on" {
                    last_field = Some(word.to_owned());
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    let enclosing = stack
        .last()
        .map(String::as_str)
        .or(root)
        .unwrap_or_default();
    if enclosing.is_empty() {
        return Vec::new();
    }
    schema
        .field_names(enclosing)
        .into_iter()
        .filter(|name| name.starts_with(prefix))
        .map(str::to_owned)
        .collect()
}

fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|map| map.get(key))
}

fn description_of(value: &Value) -> Option<String> {
    let text = text_of(field(value, "description"));
    (!text.is_empty()).then_some(text)
}

/// Renders an introspection type reference (`NON_NULL`/`LIST` wrappers
/// around a named type) the way GraphQL prints it: `String`, `[ID!]!`.
fn type_ref(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    match text_of(field(value, "kind")).as_str() {
        "NON_NULL" => format!("{}!", type_ref(field(value, "ofType"))),
        "LIST" => format!("[{}]", type_ref(field(value, "ofType"))),
        _ => text_of(field(value, "name")),
    }
}

fn args_of(value: &Value, key: &str) -> Vec<GqlArg> {
    let Some(Value::Array(args)) = field(value, key) else {
        return Vec::new();
    };
    args.iter()
        .map(|arg| GqlArg {
            name: text_of(field(arg, "name")),
            type_name: type_ref(field(arg, "type")),
            description: description_of(arg),
        })
        .collect()
}

/// Parses an introspection response (`{data: {__schema: …}}`, or the
/// `__schema` object itself) into a [`GqlSchema`].
pub fn parse_introspection(json: &Value) -> Result<GqlSchema, String> {
    let schema = field(json, "data")
        .and_then(|data| field(data, "__schema"))
        .or_else(|| field(json, "__schema"))
        .or_else(|| {
            // A bare schema object (tests, cached files) carries `types`.
            field(json, "types").map(|_| json)
        })
        .ok_or_else(|| "no __schema in the introspection response".to_owned())?;
    let root_name = |key: &str| {
        let name = text_of(field(schema, key).and_then(|root| field(root, "name")));
        (!name.is_empty()).then_some(name)
    };
    let mut types = Vec::new();
    if let Some(Value::Array(list)) = field(schema, "types") {
        for raw in list {
            let name = text_of(field(raw, "name"));
            if name.is_empty() {
                continue;
            }
            let fields = match field(raw, "fields") {
                Some(Value::Array(fields)) => fields
                    .iter()
                    .map(|item| GqlField {
                        name: text_of(field(item, "name")),
                        type_name: type_ref(field(item, "type")),
                        description: description_of(item),
                        args: args_of(item, "args"),
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let enum_values = match field(raw, "enumValues") {
                Some(Value::Array(values)) => {
                    values.iter().map(|v| text_of(field(v, "name"))).collect()
                }
                _ => Vec::new(),
            };
            types.push(GqlType {
                name,
                kind: text_of(field(raw, "kind")),
                description: description_of(raw),
                fields,
                enum_values,
                input_fields: args_of(raw, "inputFields"),
            });
        }
    }
    Ok(GqlSchema {
        query_type: root_name("queryType"),
        mutation_type: root_name("mutationType"),
        subscription_type: root_name("subscriptionType"),
        types,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "data": { "__schema": {
                "queryType": { "name": "Query" },
                "mutationType": { "name": "Mutation" },
                "subscriptionType": null,
                "types": [
                    { "name": "Query", "kind": "OBJECT", "description": "Root query",
                      "fields": [
                          { "name": "me", "description": null,
                            "type": { "kind": "OBJECT", "name": "User", "ofType": null },
                            "args": [] },
                          { "name": "search", "description": "Search users",
                            "type": { "kind": "LIST", "name": null,
                              "ofType": { "kind": "NON_NULL", "name": null,
                                "ofType": { "kind": "OBJECT", "name": "User", "ofType": null } } },
                            "args": [
                              { "name": "term", "description": null,
                                "type": { "kind": "NON_NULL", "name": null,
                                  "ofType": { "kind": "SCALAR", "name": "String", "ofType": null } } },
                              { "name": "ids", "description": null,
                                "type": { "kind": "LIST", "name": null,
                                  "ofType": { "kind": "NON_NULL", "name": null,
                                    "ofType": { "kind": "SCALAR", "name": "ID", "ofType": null } } } },
                            ] },
                      ],
                      "inputFields": null, "enumValues": null },
                    { "name": "User", "kind": "OBJECT", "description": null,
                      "fields": [
                          { "name": "id", "description": null,
                            "type": { "kind": "NON_NULL", "name": null,
                              "ofType": { "kind": "SCALAR", "name": "ID", "ofType": null } },
                            "args": [] },
                          { "name": "role", "description": null,
                            "type": { "kind": "ENUM", "name": "Role", "ofType": null },
                            "args": [] },
                      ],
                      "inputFields": null, "enumValues": null },
                    { "name": "Role", "kind": "ENUM", "description": null,
                      "fields": null, "inputFields": null,
                      "enumValues": [{ "name": "ADMIN" }, { "name": "VIEWER" }] },
                    { "name": "__Schema", "kind": "OBJECT", "description": null,
                      "fields": [], "inputFields": null, "enumValues": null },
                ]
            } }
        })
    }

    #[test]
    fn introspection_parses_types_fields_args_and_enums() {
        let schema = parse_introspection(&sample()).unwrap();
        assert_eq!(schema.query_type.as_deref(), Some("Query"));
        assert_eq!(schema.mutation_type.as_deref(), Some("Mutation"));
        assert_eq!(schema.subscription_type, None);

        let query = schema.type_named("Query").unwrap();
        assert_eq!(query.fields.len(), 2);
        let search = &query.fields[1];
        assert_eq!(search.type_name, "[User!]");
        assert_eq!(search.args[0].name, "term");
        assert_eq!(search.args[0].type_name, "String!");
        assert_eq!(search.args[1].type_name, "[ID!]");

        assert_eq!(schema.field_names("User"), ["id", "role"]);
        assert!(schema.has_field("User", "role"));
        assert!(!schema.has_field("User", "password"));
        assert_eq!(
            schema.type_named("Role").unwrap().enum_values,
            ["ADMIN", "VIEWER"]
        );
        assert!(!schema.type_names().contains(&"__Schema"));
    }

    #[test]
    fn completions_follow_the_selection_context() {
        let schema = parse_introspection(&sample()).unwrap();

        // At the document root: the query type's fields.
        let query = "{\n  ";
        let at_root = completion_candidates(&schema, query, query.len());
        assert_eq!(at_root, ["me", "search"]);

        // Inside `me { … }`: User's fields, prefix-filtered.
        let nested = "{\n  me {\n    ";
        let inside = completion_candidates(&schema, nested, nested.len());
        assert_eq!(inside, ["id", "role"]);

        // After a typed prefix inside the selection: filtered by it,
        // and the word range covers exactly that prefix.
        let typed = "{\n  me {\n    ro";
        let filtered = completion_candidates(&schema, typed, typed.len());
        assert_eq!(filtered, ["role"]);
        let (start, end, word) = word_range_before_cursor(typed, typed.len());
        assert_eq!(&typed[start..end], word);
        assert_eq!(word, "ro");

        // Inside a field's arguments the enclosing selection is still
        // the parent type's (arguments are skipped, not selections).
        let with_args = "{\n  search(term: \"x\", ";
        let in_args = completion_candidates(&schema, with_args, with_args.len());
        assert_eq!(in_args, ["me", "search"]);
    }

    #[test]
    fn explorer_search_and_snippets() {
        let schema = parse_introspection(&sample()).unwrap();
        let names: Vec<&str> = schema
            .search_types("")
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(names, ["Query", "Role", "User"]); // root first, no __Schema
        let by_field: Vec<&str> = schema
            .search_types("role")
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(by_field, ["Role", "User"]);
        assert_eq!(
            schema.field_snippet("Query", "me").unwrap(),
            "me {\n  id\n  role\n}"
        );
        assert_eq!(
            schema.field_snippet("Query", "search").unwrap(),
            "search(term: \"\", ids: \"\") {\n  id\n  role\n}"
        );
        assert!(schema.field_snippet("Query", "nope").is_none());
    }

    #[test]
    fn a_bare_schema_object_and_garbage_are_handled() {
        let bare = json!({ "types": [], "queryType": { "name": "Q" } });
        let schema = parse_introspection(&bare).unwrap();
        assert_eq!(schema.query_type.as_deref(), Some("Q"));
        assert!(parse_introspection(&json!({ "errors": [] })).is_err());
    }
}
