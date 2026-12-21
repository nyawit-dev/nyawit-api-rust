//! `nyawit-cli mcp`: the MCP server an AI agent connects to. This is
//! the only door an agent has into Nyawit API — the human checks
//! collections in the app's MCP menu, copies the configuration, and
//! the agent works inside those collections through tools. The CLI's
//! other commands stay human-only; there is no CLI path for an agent
//! to call the registry.
//!
//! Transport is stdio, one JSON-RPC 2.0 message per line. Both MCP
//! eras are served in one process, decided per request: legacy
//! (`initialize`, protocol ≤ 2025-11-25) and modern (2026-07-28,
//! `server/discover`, per-request `_meta`). Stdout carries only MCP
//! messages; anything human-readable goes to stderr.

use std::io::{self, BufRead, Write};

use nyawit_commands::{Executor, Group, TOKEN_ENV, load_config, state_dir, token_valid, tools};
use serde_json::{Value, json};

const LEGACY_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MODERN_VERSION: &str = "2026-07-28";
const INSTRUCTIONS: &str = "You are connected to Nyawit API. You may only work inside the collections the user checked in the app's MCP menu; call collection.list_allowed first. Build API docs as folders, requests (credentials only as {{variables}}), examples, docs and tests inside an allowed collection. The workspace, other collections, secrets and Git belong to the user and have no tools.";

pub(crate) fn run() -> Result<(), String> {
    let dir = state_dir();
    let config = load_config(&dir)?;
    let presented = std::env::var(TOKEN_ENV).ok();
    if !token_valid(&config, presented.as_deref()) {
        // Still speak MCP so the agent gets a clear, actionable error
        // instead of a dead process, but every tool is refused.
        eprintln!(
            "nyawit-cli mcp: token missing or invalid; copy a fresh configuration from the Nyawit API MCP menu"
        );
        return serve(None);
    }
    let executor = Executor::new(dir)?;
    serve(Some(&executor))
}

fn serve(executor: Option<&Executor>) -> Result<(), String> {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| format!("cannot read stdin: {e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        if line.len() > 16 * 1024 * 1024 {
            respond(
                &mut stdout,
                &error(&Value::Null, -32600, "message too large"),
            )?;
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(_) => {
                respond(&mut stdout, &error(&Value::Null, -32700, "parse error"))?;
                continue;
            }
        };
        if message.is_array() {
            respond(
                &mut stdout,
                &error(&Value::Null, -32600, "batching is not supported"),
            )?;
            continue;
        }
        let id = message.get("id").cloned();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            if let Some(id) = id {
                respond(&mut stdout, &error(&id, -32600, "missing method"))?;
            }
            continue;
        };
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let modern = params
            .get("_meta")
            .and_then(|meta| meta.get("io.modelcontextprotocol/protocolVersion"))
            .is_some();
        // Notifications are never answered.
        let Some(id) = id else {
            continue;
        };
        let reply = handle(executor, method, &params, modern);
        let reply = match reply {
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
            Err((code, message)) => error(&id, code, &message),
        };
        respond(&mut stdout, &reply)?;
    }
    Ok(())
}

fn respond(stdout: &mut impl Write, message: &Value) -> Result<(), String> {
    writeln!(stdout, "{message}").map_err(|e| format!("cannot write stdout: {e}"))?;
    stdout
        .flush()
        .map_err(|e| format!("cannot write stdout: {e}"))
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message},
    })
}

fn server_info() -> Value {
    json!({
        "name": "nyawit-api",
        "title": "Nyawit API",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

fn handle(
    executor: Option<&Executor>,
    method: &str,
    params: &Value,
    modern: bool,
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
                "tools": tools().into_iter().map(|tool| json!({
                    "name": tool.name,
                    "title": tool.title,
                    "description": tool.description,
                    "inputSchema": tool.input_schema,
                    "annotations": {
                        "readOnlyHint": tool.group == Group::Read,
                        "destructiveHint": tool.group == Group::Delete,
                        "idempotentHint": tool.group == Group::Read,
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
            if !tools().iter().any(|tool| tool.name == name) {
                return Err((-32602, format!("unknown tool '{name}'")));
            }
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let Some(executor) = executor else {
                return Ok(tool_error(
                    "not connected: the MCP token is missing or invalid. Ask the user to open the Nyawit API MCP menu, check a collection, and copy a fresh MCP configuration.",
                ));
            };
            match executor.execute(name, &arguments) {
                Ok(data) => Ok(json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string_pretty(&data).unwrap_or_default(),
                    }],
                    "structuredContent": data,
                    "isError": false,
                })),
                Err(message) => Ok(tool_error(&message)),
            }
        }
        other => Err((-32601, format!("method not found: {other}"))),
    }
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": message}],
        "isError": true,
    })
}
