//! The MCP wire protocol, shared by every door an agent has: the
//! GUI app's own MCP server (streamable HTTP on loopback), its
//! control channel, and the stdio bridge (`nyawit-cli mcp`) that
//! forwards to the open window or serves headless. All three run the
//! same command registry through the same [`Executor`], so the
//! bounds — only collections the human checked in the MCP menu,
//! permissions re-checked per call, secrets never out — hold on
//! every route. This mirrors the `PhotoCraft` logic: one registry,
//! the open window when the person allows agents, headless
//! otherwise, UI tools only against the live window.

use serde_json::{Value, json};

use crate::{Executor, Group, tools};

const LEGACY_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MODERN_VERSION: &str = "2026-07-28";
pub(crate) const INSTRUCTIONS: &str = "You are connected to Nyawit API. You may only work inside the collections the user checked in the app's MCP menu; call collection.list_allowed first. Build API docs as folders, requests (credentials only as {{variables}}), examples, docs and tests inside an allowed collection. When the app window is open your changes appear there immediately; ui.inspect and ui.screenshot show the live window when the user enabled the UI permission for the collection. The workspace, other collections, secrets and Git belong to the user and have no tools.";

/// What the GUI is told about agent activity, so the human sees it
/// live: who connected, what ran, whether it changed anything.
#[derive(Debug, Clone)]
pub struct Activity {
    pub tool: String,
    pub ok: bool,
    pub mutating: bool,
    pub agent: Option<String>,
    /// Handle of the collection the call targeted, when it named one.
    pub collection: Option<String>,
}

/// A request only the live window can answer (`ui.inspect`,
/// `ui.screenshot`). The server thread blocks on the reply; the GUI
/// answers from its update loop with the real window state.
#[derive(Debug, Clone)]
pub struct UiRequest {
    pub method: String,
    pub collection: String,
}

/// One-shot reply channel that can ride in a GUI message.
#[derive(Clone)]
pub struct UiReply(std::sync::Arc<UiReplySlot>);

type UiReplySlot = std::sync::Mutex<Option<std::sync::mpsc::SyncSender<Result<Value, String>>>>;

impl std::fmt::Debug for UiReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UiReply")
    }
}

impl UiReply {
    pub fn new() -> (Self, std::sync::mpsc::Receiver<Result<Value, String>>) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        (
            Self(std::sync::Arc::new(std::sync::Mutex::new(Some(tx)))),
            rx,
        )
    }

    pub fn send(&self, result: Result<Value, String>) {
        if let Ok(mut slot) = self.0.lock()
            && let Some(tx) = slot.take()
        {
            let _ = tx.send(result);
        }
    }
}

/// How a transport reaches the live window, when there is one.
pub type UiHandler = std::sync::Arc<dyn Fn(UiRequest) -> Result<Value, String> + Send + Sync>;
pub type ActivityHandler = std::sync::Arc<dyn Fn(Activity) + Send + Sync>;

pub(crate) fn server_info() -> Value {
    json!({
        "name": "nyawit-api",
        "title": "Nyawit API",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

pub(crate) fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message},
    })
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": message}],
        "isError": true,
    })
}

/// Whether a tool needs the live window.
pub fn is_ui_tool(name: &str) -> bool {
    matches!(name, "ui.inspect" | "ui.screenshot")
}

/// Handles one JSON-RPC message. `None` means notification: no reply.
/// `executor` is `None` when the token was refused — the protocol is
/// still spoken so the agent gets a clear, actionable error, but
/// every tool is refused. `ui` is `Some` only when the open window
/// is serving; headless sessions hide the UI tools entirely.
pub fn handle_message(
    executor: Option<&Executor>,
    message: &Value,
    ui: Option<&UiHandler>,
    on_activity: Option<&ActivityHandler>,
) -> Option<Value> {
    let id = message.get("id").cloned();
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        return id.map(|id| rpc_error(&id, -32600, "missing method"));
    };
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    let modern = params
        .get("_meta")
        .and_then(|meta| meta.get("io.modelcontextprotocol/protocolVersion"))
        .is_some();
    let id = id?;
    let reply = handle(executor, method, &params, modern, ui, on_activity);
    Some(match reply {
        Ok(result) => {
            let mut result = result;
            if modern && result.is_object() {
                result["resultType"] = json!("complete");
                result["_meta"] = json!({
                    "io.modelcontextprotocol/serverInfo": server_info(),
                });
            }
            json!({"jsonrpc": "2.0", "id": id, "result": result})
        }
        Err((code, message)) => rpc_error(&id, code, &message),
    })
}

#[allow(clippy::too_many_lines)]
fn handle(
    executor: Option<&Executor>,
    method: &str,
    params: &Value,
    modern: bool,
    ui: Option<&UiHandler>,
    on_activity: Option<&ActivityHandler>,
) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(LEGACY_VERSIONS[0]);
            let version = if LEGACY_VERSIONS.contains(&requested) {
                requested
            } else {
                LEGACY_VERSIONS[0]
            };
            if let Some(on_activity) = on_activity {
                on_activity(Activity {
                    tool: "initialize".to_owned(),
                    ok: executor.is_some(),
                    mutating: false,
                    agent: params
                        .get("clientInfo")
                        .and_then(|info| info.get("name"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    collection: None,
                });
            }
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": server_info(),
                "instructions": INSTRUCTIONS,
            }))
        }
        "server/discover" => {
            let requested = params
                .get("_meta")
                .and_then(|meta| meta.get("io.modelcontextprotocol/protocolVersion"))
                .and_then(Value::as_str)
                .unwrap_or(MODERN_VERSION);
            if requested != MODERN_VERSION {
                return Err((
                    -32022,
                    format!("unsupported protocol version; supported: {MODERN_VERSION}"),
                ));
            }
            Ok(json!({
                "supportedVersions": [MODERN_VERSION],
                "capabilities": {"tools": {"listChanged": false}},
                "instructions": INSTRUCTIONS,
                "ttlMs": 300000,
                "cacheScope": "private",
            }))
        }
        "ping" => {
            if modern {
                Err((-32601, "ping was removed in 2026-07-28".to_owned()))
            } else {
                Ok(json!({}))
            }
        }
        "tools/list" => {
            let mut result = json!({
                "tools": tools().into_iter()
                    .filter(|tool| ui.is_some() || !is_ui_tool(tool.name))
                    .map(|tool| json!({
                        "name": tool.name,
                        "title": tool.title,
                        "description": tool.description,
                        "inputSchema": tool.input_schema,
                        "annotations": {
                            "readOnlyHint": matches!(tool.group, Group::Read | Group::Ui),
                            "destructiveHint": tool.group == Group::Delete,
                            "idempotentHint": matches!(tool.group, Group::Read | Group::Ui),
                            "openWorldHint": tool.group == Group::Send,
                        },
                    })).collect::<Vec<_>>(),
            });
            if modern {
                result["ttlMs"] = json!(300000);
                result["cacheScope"] = json!("private");
            }
            Ok(result)
        }
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .ok_or((-32602, "missing tool name".to_owned()))?;
            let Some(def) = tools().into_iter().find(|tool| tool.name == name) else {
                return Err((-32602, format!("unknown tool '{name}'")));
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let Some(executor) = executor else {
                return Ok(tool_error(
                    "not connected: AI access (MCP) is switched off (the default) or the MCP token is missing or invalid. Ask the user to open the Nyawit API MCP menu, turn AI access on, check a collection, and copy a fresh MCP configuration.",
                ));
            };
            let result = if is_ui_tool(name) {
                match ui {
                    Some(ui) => executor.execute_ui(name, &arguments, ui),
                    None => Err(
                        "this tool needs the open Nyawit API window; the app is not running or agents are not allowed in its MCP menu"
                            .to_owned(),
                    ),
                }
            } else {
                executor.execute(name, &arguments)
            };
            if let Some(on_activity) = on_activity {
                on_activity(Activity {
                    tool: name.to_owned(),
                    ok: result.is_ok(),
                    mutating: !matches!(def.group, Group::Read | Group::Ui),
                    agent: None,
                    collection: arguments
                        .get("collection")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                });
            }
            match result {
                Ok(data) => Ok(tool_result(data)),
                Err(message) => Ok(tool_error(&message)),
            }
        }
        other => Err((-32601, format!("method not found: {other}"))),
    }
}

/// A tool result as MCP content. A screenshot rides as image content
/// (the base64 stays out of the structured copy the agent re-reads).
fn tool_result(mut data: Value) -> Value {
    if let Some(png) = data
        .as_object_mut()
        .and_then(|map| map.remove("png_base64"))
        .and_then(|value| value.as_str().map(str::to_owned))
    {
        return json!({
            "content": [
                {"type": "image", "data": png, "mimeType": "image/png"},
                {"type": "text", "text": serde_json::to_string_pretty(&data).unwrap_or_default()},
            ],
            "structuredContent": data,
            "isError": false,
        });
    }
    json!({
        "content": [{
            "type": "text",
            "text": serde_json::to_string_pretty(&data).unwrap_or_default(),
        }],
        "structuredContent": data,
        "isError": false,
    })
}
