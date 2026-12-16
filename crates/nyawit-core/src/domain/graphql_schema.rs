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
    fn a_bare_schema_object_and_garbage_are_handled() {
        let bare = json!({ "types": [], "queryType": { "name": "Q" } });
        let schema = parse_introspection(&bare).unwrap();
        assert_eq!(schema.query_type.as_deref(), Some("Q"));
        assert!(parse_introspection(&json!({ "errors": [] })).is_err());
    }
}
