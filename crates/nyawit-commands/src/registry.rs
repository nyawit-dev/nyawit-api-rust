//! The tool registry: every command an agent may call, with its JSON
//! Schema. Names are English (the MCP standard agents expect);
//! descriptions say plainly what each tool does and where its boundary
//! is. There is deliberately no workspace, collection-creation or
//! mutating-Git tool here.

use serde_json::{Value, json};

use crate::Group;

/// One registered command.
pub struct ToolDef {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub group: Group,
    pub input_schema: Value,
}

#[allow(clippy::needless_pass_by_value)]
fn schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn collection_prop() -> Value {
    json!({"type": "string", "description": "Handle of an allowed collection, from collection.list_allowed. Collections the user did not check in the MCP menu do not exist for you."})
}

fn path_prop(what: &str) -> Value {
    json!({"type": "string", "description": format!("{what} path inside the collection, folder names joined with '/', e.g. 'auth/Login'. Empty string is the collection root where a folder is expected.")})
}

fn kv_array(description: &str) -> Value {
    json!({
        "type": "array",
        "description": description,
        "items": {
            "type": "object",
            "properties": {
                "key": {"type": "string"},
                "value": {"type": "string"},
                "enabled": {"type": "boolean", "default": true},
            },
            "required": ["key", "value"],
            "additionalProperties": false,
        },
    })
}

/// Fields a request create/update may carry. Credentials only ever as
/// `{{variable}}` references; the app refuses literal secrets.
fn request_fields() -> Value {
    json!({
        "name": {"type": "string"},
        "method": {"type": "string", "description": "GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS, or a custom method token such as PROPFIND or PURGE"},
        "url": {"type": "string", "description": "May use {{variables}}, e.g. {{baseUrl}}/users"},
        "params": kv_array("Query parameters"),
        "headers": kv_array("Headers. Credential headers only as {{variable}} references."),
        "body_type": {"type": "string", "enum": ["none", "json", "text", "form", "graphql", "binary"]},
        "binary_file_name": {"type": "string", "description": "For body_type binary: the file name; the file itself is picked by the user in the app"},
        "binary_mime_type": {"type": "string", "description": "For body_type binary: the Content-Type to send"},
        "body": {"type": "string", "description": "Body text; for graphql this is the query"},
        "graphql_variables": {"type": "string"},
        "form_fields": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "key": {"type": "string"},
                    "value": {"type": "string"},
                    "enabled": {"type": "boolean", "default": true},
                },
                "required": ["key", "value"],
                "additionalProperties": false,
            },
        },
        "auth_type": {"type": "string", "enum": ["none", "basic", "bearer", "api_key", "cookie"]},
        "bearer_token": {"type": "string", "description": "Only a {{variable}} reference, never a literal token"},
        "basic_user": {"type": "string"},
        "basic_pass": {"type": "string", "description": "Only a {{variable}} reference"},
        "api_key_name": {"type": "string"},
        "api_key_value": {"type": "string", "description": "Only a {{variable}} reference"},
        "api_key_location": {"type": "string", "enum": ["header", "query"]},
        "pre_request_script": {"type": "string"},
        "test_script": {"type": "string", "description": "Bruno-style tests: test('name', () => { expect(res.status).to.equal(200) })"},
        "assertions": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "expression": {"type": "string", "examples": ["res.status"]},
                    "operator": {"type": "string", "examples": ["eq", "neq", "gt", "isTruthy"]},
                    "value": {"type": "string"},
                    "enabled": {"type": "boolean", "default": true},
                },
                "required": ["expression", "operator"],
                "additionalProperties": false,
            },
        },
        "tags": {"type": "array", "items": {"type": "string"}},
        "docs": {"type": "string", "description": "Markdown documentation for this request"},
        "description": {"type": "string"},
    })
}

#[allow(clippy::needless_pass_by_value)]
fn merge_props(base: Value, extra: Value) -> Value {
    let mut map = base.as_object().cloned().unwrap_or_default();
    if let Some(extra) = extra.as_object() {
        for (key, value) in extra {
            map.insert(key.clone(), value.clone());
        }
    }
    Value::Object(map)
}

/// Every tool, in menu order.
#[allow(clippy::too_many_lines)]
pub fn tools() -> Vec<ToolDef> {
    let c = || ("collection", collection_prop());
    let with_collection = |extra: Value| {
        let mut map = serde_json::Map::new();
        map.insert(c().0.to_owned(), c().1);
        if let Some(extra) = extra.as_object() {
            for (key, value) in extra {
                map.insert(key.clone(), value.clone());
            }
        }
        Value::Object(map)
    };
    vec![
        ToolDef {
            name: "collection.list_allowed",
            title: "List allowed collections",
            description: "The collections the user checked in the Nyawit API MCP menu, with your permissions per collection. Start here. Collections not listed do not exist for you and cannot be reached by any tool.",
            group: Group::Read,
            input_schema: schema(json!({}), &[]),
        },
        ToolDef {
            name: "app.version",
            title: "App version",
            description: "Nyawit API name and version.",
            group: Group::Read,
            input_schema: schema(json!({}), &[]),
        },
        ToolDef {
            name: "ui.inspect",
            title: "Inspect the open window",
            description: "Live state of the open Nyawit API window: server status, the allowed collection you name, open tabs and the active tab. Only available while the app window is open and the user enabled the UI permission for this collection. No paths, no secrets.",
            group: Group::Ui,
            input_schema: schema(with_collection(json!({})), &["collection"]),
        },
        ToolDef {
            name: "ui.screenshot",
            title: "Screenshot the open window",
            description: "PNG screenshot of the open Nyawit API window, so you can see your changes as the user sees them. Only available while the app window is open and the user enabled the UI permission for this collection.",
            group: Group::Ui,
            input_schema: schema(with_collection(json!({})), &["collection"]),
        },
        ToolDef {
            name: "collection.info",
            title: "Collection info",
            description: "Name, docs, tags, folder/request counts and collection environments of one allowed collection.",
            group: Group::Read,
            input_schema: schema(with_collection(json!({})), &["collection"]),
        },
        ToolDef {
            name: "collection.tree",
            title: "Collection tree",
            description: "The folder and request tree of an allowed collection, with the path of every item. Use these paths in other tools.",
            group: Group::Read,
            input_schema: schema(with_collection(json!({})), &["collection"]),
        },
        ToolDef {
            name: "collection.update_docs",
            title: "Update collection docs",
            description: "Sets the collection-level Markdown docs (and optionally description/tags).",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "docs": {"type": "string"},
                    "description": {"type": "string"},
                    "tags": {"type": "array", "items": {"type": "string"}},
                })),
                &["collection", "docs"],
            ),
        },
        ToolDef {
            name: "collection.variables",
            title: "Collection variables",
            description: "Collection-scope {{variables}} (non-secret by construction; credential-named values are masked).",
            group: Group::Read,
            input_schema: schema(with_collection(json!({})), &["collection"]),
        },
        ToolDef {
            name: "collection.set_variable",
            title: "Set collection variable",
            description: "Sets one non-secret collection variable, with an optional description.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "name": {"type": "string"},
                    "value": {"type": "string"},
                    "description": {"type": "string"},
                })),
                &["collection", "name", "value"],
            ),
        },
        ToolDef {
            name: "collection.validate",
            title: "Validate collection",
            description: "Checks the collection parses, and lists {{variables}} requests use that no environment or collection variable defines.",
            group: Group::Read,
            input_schema: schema(with_collection(json!({})), &["collection"]),
        },
        ToolDef {
            name: "folder.create",
            title: "Create folder",
            description: "Creates a folder inside the collection. Parent '' is the root; nested parents are created as needed when the full path is given in name with '/'.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "parent": path_prop("Parent folder"),
                    "name": {"type": "string"},
                    "docs": {"type": "string"},
                })),
                &["collection", "name"],
            ),
        },
        ToolDef {
            name: "folder.update_docs",
            title: "Update folder docs",
            description: "Sets a folder's Markdown docs, description and tags.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Folder"),
                    "docs": {"type": "string"},
                    "description": {"type": "string"},
                    "tags": {"type": "array", "items": {"type": "string"}},
                })),
                &["collection", "path"],
            ),
        },
        ToolDef {
            name: "item.rename",
            title: "Rename item",
            description: "Renames a folder or request inside the collection.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Item"),
                    "new_name": {"type": "string"},
                })),
                &["collection", "path", "new_name"],
            ),
        },
        ToolDef {
            name: "item.move",
            title: "Move item",
            description: "Moves a folder or request to another folder in the same collection. Moving between collections is not possible.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Item"),
                    "folder": path_prop("Destination folder"),
                })),
                &["collection", "path", "folder"],
            ),
        },
        ToolDef {
            name: "item.clone",
            title: "Clone item",
            description: "Duplicates a request (or a whole folder) inside the collection.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({"path": path_prop("Item")})),
                &["collection", "path"],
            ),
        },
        ToolDef {
            name: "item.delete",
            title: "Delete item",
            description: "Deletes a folder (with its contents) or a request. Needs the delete permission the user grants per collection.",
            group: Group::Delete,
            input_schema: schema(
                with_collection(json!({"path": path_prop("Item")})),
                &["collection", "path"],
            ),
        },
        ToolDef {
            name: "request.list",
            title: "List requests",
            description: "Every request in the collection (or one folder), with path, method and URL.",
            group: Group::Read,
            input_schema: schema(
                with_collection(json!({"folder": path_prop("Folder")})),
                &["collection"],
            ),
        },
        ToolDef {
            name: "request.get",
            title: "Get request",
            description: "One request in full: method, URL, params, headers, body, auth shape, scripts, assertions, examples, docs. Credential values are masked; {{variable}} references stay visible.",
            group: Group::Read,
            input_schema: schema(
                with_collection(json!({"path": path_prop("Request")})),
                &["collection", "path"],
            ),
        },
        ToolDef {
            name: "request.create",
            title: "Create request",
            description: "Creates a request in a folder of the collection (folder '' is the root, created if needed). This is how API docs are built: one request per endpoint, credentials as {{variables}}.",
            group: Group::Write,
            input_schema: schema(
                with_collection(merge_props(
                    json!({"folder": path_prop("Folder")}),
                    request_fields(),
                )),
                &["collection", "name", "method", "url"],
            ),
        },
        ToolDef {
            name: "request.update",
            title: "Update request",
            description: "Updates only the fields given; everything else stays. The app writes the YAML, so the file stays valid Bruno/OpenCollection.",
            group: Group::Write,
            input_schema: schema(
                with_collection(merge_props(
                    json!({"path": path_prop("Request")}),
                    request_fields(),
                )),
                &["collection", "path"],
            ),
        },
        ToolDef {
            name: "request.send",
            title: "Send request",
            description: "Sends one request with a collection environment and returns status, headers, body, timing and test/assert results. Needs the send permission; localhost is allowed, other hosts only when the user listed them in the MCP menu. Secret values are used but never returned.",
            group: Group::Send,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Request"),
                    "environment": {"type": "string", "description": "Collection environment name"},
                    "variables": {"type": "object", "additionalProperties": {"type": "string"}, "description": "Temporary variables for this send only"},
                })),
                &["collection", "path"],
            ),
        },
        ToolDef {
            name: "request.to_curl",
            title: "Request as curl",
            description: "The request as a curl command with variables resolved from a collection environment; credentials masked.",
            group: Group::Read,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Request"),
                    "environment": {"type": "string"},
                })),
                &["collection", "path"],
            ),
        },
        ToolDef {
            name: "environment.list",
            title: "List collection environments",
            description: "Environments of this collection only. Workspace environments are the user's and are never shown.",
            group: Group::Read,
            input_schema: schema(with_collection(json!({})), &["collection"]),
        },
        ToolDef {
            name: "environment.get",
            title: "Get collection environment",
            description: "Variables of one collection environment. Secret values never leave: a secret variable shows its name and secret=true, with no value.",
            group: Group::Read,
            input_schema: schema(
                with_collection(json!({"name": {"type": "string"}})),
                &["collection", "name"],
            ),
        },
        ToolDef {
            name: "environment.create",
            title: "Create collection environment",
            description: "Creates an environment inside the collection, with optional non-secret starting variables such as baseUrl.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "name": {"type": "string"},
                    "variables": {"type": "object", "additionalProperties": {"type": "string"}},
                })),
                &["collection", "name"],
            ),
        },
        ToolDef {
            name: "environment.set_variable",
            title: "Set environment variable",
            description: "Sets one non-secret variable. Marking a variable secret and filling its value is the user's job in the GUI; reference it as {{name}} meanwhile.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "environment": {"type": "string"},
                    "name": {"type": "string"},
                    "value": {"type": "string"},
                    "description": {"type": "string"},
                })),
                &["collection", "environment", "name", "value"],
            ),
        },
        ToolDef {
            name: "environment.delete_variable",
            title: "Delete environment variable",
            description: "Removes one variable from a collection environment.",
            group: Group::Delete,
            input_schema: schema(
                with_collection(json!({
                    "environment": {"type": "string"},
                    "name": {"type": "string"},
                })),
                &["collection", "environment", "name"],
            ),
        },
        ToolDef {
            name: "environment.delete",
            title: "Delete collection environment",
            description: "Deletes a collection environment. Needs the delete permission.",
            group: Group::Delete,
            input_schema: schema(
                with_collection(json!({"name": {"type": "string"}})),
                &["collection", "name"],
            ),
        },
        ToolDef {
            name: "runner.run",
            title: "Run collection",
            description: "Runs requests (whole collection, one folder, or by tags) with a collection environment and returns a per-request report with pass/fail. Same host rules as request.send. Nothing is committed or pushed, ever.",
            group: Group::Send,
            input_schema: schema(
                with_collection(json!({
                    "folder": path_prop("Folder"),
                    "environment": {"type": "string"},
                    "tags": {"type": "array", "items": {"type": "string"}},
                    "exclude_tags": {"type": "array", "items": {"type": "string"}},
                    "bail": {"type": "boolean", "default": false},
                    "variables": {"type": "object", "additionalProperties": {"type": "string"}},
                })),
                &["collection"],
            ),
        },
        ToolDef {
            name: "runner.report",
            title: "Write runner report",
            description: "Runs like runner.run and writes the report (json, html or junit) to a path inside the collection.",
            group: Group::Send,
            input_schema: schema(
                with_collection(json!({
                    "folder": path_prop("Folder"),
                    "environment": {"type": "string"},
                    "tags": {"type": "array", "items": {"type": "string"}},
                    "format": {"type": "string", "enum": ["json", "html", "junit"]},
                    "output": {"type": "string", "description": "Relative path inside the collection, e.g. 'reports/run.json'"},
                })),
                &["collection", "format", "output"],
            ),
        },
        ToolDef {
            name: "git.status",
            title: "Git status (collection only)",
            description: "Changed files inside this collection only, so you can see what your edits touched. Git itself stays with the user: there is no stage/commit/push tool.",
            group: Group::Read,
            input_schema: schema(with_collection(json!({})), &["collection"]),
        },
        ToolDef {
            name: "git.diff",
            title: "Git diff (collection only)",
            description: "Uncommitted diff of files inside this collection only (optionally one relative file path).",
            group: Group::Read,
            input_schema: schema(
                with_collection(json!({
                    "file": {"type": "string", "description": "Relative file path inside the collection"},
                })),
                &["collection"],
            ),
        },
        ToolDef {
            name: "example.list",
            title: "List examples",
            description: "Saved response examples of a request.",
            group: Group::Read,
            input_schema: schema(
                with_collection(json!({"path": path_prop("Request")})),
                &["collection", "path"],
            ),
        },
        ToolDef {
            name: "example.get",
            title: "Get example",
            description: "One saved example in full.",
            group: Group::Read,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Request"),
                    "name": {"type": "string"},
                })),
                &["collection", "path", "name"],
            ),
        },
        ToolDef {
            name: "example.create",
            title: "Create example",
            description: "Saves a named example response on a request — the heart of API docs.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Request"),
                    "name": {"type": "string"},
                    "description": {"type": "string"},
                    "status": {"type": "integer"},
                    "status_text": {"type": "string"},
                    "headers": kv_array("Response headers"),
                    "body_type": {"type": "string", "examples": ["json", "text"]},
                    "body": {"type": "string"},
                })),
                &["collection", "path", "name", "status"],
            ),
        },
        ToolDef {
            name: "example.update",
            title: "Update example",
            description: "Updates fields of one example.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Request"),
                    "name": {"type": "string"},
                    "description": {"type": "string"},
                    "status": {"type": "integer"},
                    "status_text": {"type": "string"},
                    "headers": kv_array("Response headers"),
                    "body_type": {"type": "string"},
                    "body": {"type": "string"},
                })),
                &["collection", "path", "name"],
            ),
        },
        ToolDef {
            name: "example.delete",
            title: "Delete example",
            description: "Deletes one example. Needs the delete permission.",
            group: Group::Delete,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Request"),
                    "name": {"type": "string"},
                })),
                &["collection", "path", "name"],
            ),
        },
        ToolDef {
            name: "example.from_last_response",
            title: "Example from last response",
            description: "Saves the last response request.send received for this request as a named example.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Request"),
                    "name": {"type": "string"},
                })),
                &["collection", "path", "name"],
            ),
        },
        ToolDef {
            name: "docs.generate",
            title: "Generate HTML docs",
            description: "Writes standalone HTML documentation for this collection to a path inside it. Credentials are masked in the page.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "output": {"type": "string", "description": "Relative path inside the collection, e.g. 'docs/api.html'"},
                    "environment": {"type": "string", "description": "Include this collection environment (masked) in the docs"},
                })),
                &["collection", "output"],
            ),
        },
        ToolDef {
            name: "collection.search",
            title: "Search collection (full text)",
            description: "Full-text search inside this allowed collection only: request names, paths, URLs, headers, params, bodies, scripts, docs, tags and examples. Credential values are masked and never searchable. Returns path, field and a snippet per match.",
            group: Group::Read,
            input_schema: schema(
                with_collection(json!({
                    "query": {"type": "string"},
                    "folder": path_prop("Folder to limit the search to"),
                    "limit": {"type": "integer", "minimum": 1, "maximum": 200, "default": 50},
                })),
                &["collection", "query"],
            ),
        },
        ToolDef {
            name: "request.codegen",
            title: "Generate code for a request",
            description: "One request as ready-to-run code: rust, kotlin, csharp, swift, node, python, javascript, go or curl. Variables resolve from a collection environment; credential and secret values are masked in the generated code, never carried out.",
            group: Group::Read,
            input_schema: schema(
                with_collection(json!({
                    "path": path_prop("Request"),
                    "language": {"type": "string", "enum": ["rust", "kotlin", "csharp", "swift", "node", "python", "javascript", "go", "curl"]},
                    "environment": {"type": "string", "description": "Collection environment name"},
                })),
                &["collection", "path", "language"],
            ),
        },
        ToolDef {
            name: "collection.export",
            title: "Export collection to a file inside it",
            description: "Writes this collection as native, postman, openapi, openapi-yaml, bruno or har to a relative path inside the collection. Secrets are never included; there is no option to include them.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "format": {"type": "string", "enum": ["native", "postman", "openapi", "openapi-yaml", "bruno", "har"]},
                    "output": {"type": "string", "description": "Relative path inside the collection, e.g. 'exports/api.postman.json'. Managed collection files (manifest, environments/, .yml/.yaml/.bru) and .git are refused; use e.g. .json/.txt for YAML content"},
                })),
                &["collection", "format", "output"],
            ),
        },
        ToolDef {
            name: "collection.import",
            title: "Import into this collection",
            description: "Imports collection-file content (Postman, OpenAPI/Swagger, Insomnia, HAR, Bruno/OpenCollection, Nyawit native) or a curl/HTTPie command into this allowed collection, optionally under a folder. All-or-nothing: duplicates refuse the whole import. Literal credentials in the content are dropped; use {{variables}}. Content travels in the call — no disk paths are read.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "content": {"type": "string", "description": "The collection file's text, or a curl/HTTPie command"},
                    "folder": path_prop("Destination folder"),
                    "name": {"type": "string", "description": "Request name when importing a curl/HTTPie command"},
                })),
                &["collection", "content"],
            ),
        },
        ToolDef {
            name: "request.bulk_update",
            title: "Bulk-update requests",
            description: "Updates many requests in one all-or-nothing batch: each entry names a path and a patch (the request.update fields) and/or add_tags/remove_tags. If any path is missing, any patch is refused (literal credentials included), or a rename would collide, nothing changes.",
            group: Group::Write,
            input_schema: schema(
                with_collection(json!({
                    "updates": {
                        "type": "array",
                        "maxItems": 500,
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": path_prop("Request"),
                                "patch": {"type": "object", "description": "Fields as in request.update"},
                                "add_tags": {"type": "array", "items": {"type": "string"}},
                                "remove_tags": {"type": "array", "items": {"type": "string"}},
                            },
                            "required": ["path"],
                            "additionalProperties": false,
                        },
                    },
                })),
                &["collection", "updates"],
            ),
        },
    ]
}
