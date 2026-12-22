//! `nyawit-cli mcp`: the stdio MCP server an AI agent connects to,
//! with the `PhotoCraft` logic built our way. It re-reads
//! `agent-connection.json` before every tool call: while the Nyawit
//! API window is open and the human allows agents in the MCP menu,
//! tool calls bridge to the app's own MCP server and work in the
//! live window — changes appear on the human's screen at once, and
//! the UI tools answer. Otherwise it serves headless from the same
//! command registry, with the same bounds: only collections the
//! human checked, permissions per collection re-checked per call,
//! secrets never out, workspace and Git the human's. The agent's
//! configuration holds no port or token, so it keeps working when
//! the app restarts or moves ports.
//!
//! `--headless` always serves without a window. `--when-closed
//! launch|headless|error` decides a closed app (the menu's choice
//! otherwise). `--bridge 127.0.0.1:PORT` points at a running app
//! explicitly. The CLI's other commands stay human-only; there is
//! no CLI path for an agent to call the registry.

use std::io::{self, BufRead, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use nyawit_commands::{
    AgentConnection, Executor, TOKEN_ENV, handle_message, load_config, load_connection, state_dir,
    token_valid,
};
use serde_json::{Value, json};

use crate::args::McpOptions;

pub(crate) fn run(options: &McpOptions) -> Result<(), String> {
    let dir = state_dir();
    serve(&dir, options)
}

/// The token this bridge presents: the environment's when the
/// copied configuration carries one (validated strictly), else the
/// menu's own from app data — the consent is the human's switch and
/// checked collections, exactly as `PhotoCraft`'s connection file.
fn presented_token(dir: &Path) -> Option<String> {
    if let Ok(token) = std::env::var(TOKEN_ENV)
        && !token.trim().is_empty()
    {
        return Some(token);
    }
    load_config(dir).ok().map(|config| config.token)
}

fn serve(dir: &Path, options: &McpOptions) -> Result<(), String> {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    // A session that went headless stays headless until the client
    // restarts it, so documents don't move under the agent.
    let mut headless = options.headless;
    // The config generation this session connected under, bound on
    // its first authorized call: Disconnect (or a token rotation)
    // bumps the generation and this session dies, exactly like an
    // HTTP session against the open window.
    let mut session_generation: Option<u64> = None;
    let mut launched = false;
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
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let is_call = method == "tools/call";
        // Bridge decision, re-read before every tool call (and at
        // initialize, so the window shows the agent connecting).
        if !headless && (is_call || method == "initialize") {
            if let Some(reply) = bridge(dir, options, &message) {
                if let Some(reply) = reply {
                    respond(&mut stdout, &reply)?;
                }
                continue;
            }
            // No live window answered.
            if is_call {
                match when_closed(dir, options).as_str() {
                    "error" => {
                        if let Some(id) = message.get("id") {
                            respond(
                                &mut stdout,
                                &json!({
                                    "jsonrpc": "2.0", "id": id,
                                    "result": tool_error("Nyawit API is closed and the user chose to be asked: ask them to open the app, then retry."),
                                }),
                            )?;
                        }
                        continue;
                    }
                    "launch" if !launched => {
                        launched = true;
                        if launch_app() {
                            // Wait briefly for the window to publish
                            // its connection, then bridge this call.
                            for _ in 0..50 {
                                std::thread::sleep(Duration::from_millis(200));
                                if let Some(reply) = bridge(dir, options, &message) {
                                    if let Some(reply) = reply {
                                        respond(&mut stdout, &reply)?;
                                    }
                                    break;
                                }
                            }
                            if load_connection(dir).is_some() {
                                continue;
                            }
                        }
                        headless = true;
                    }
                    _ => headless = true,
                }
            }
        }
        // Headless: the same registry, no UI tools.
        let config = load_config(dir).unwrap_or_default();
        let token = presented_token(dir);
        let executor = if token_valid(&config, token.as_deref()) {
            let generation = *session_generation.get_or_insert(config.generation);
            Some(Executor::with_generation(dir.to_path_buf(), generation))
        } else {
            None
        };
        if let Some(reply) = handle_message(executor.as_ref(), &message, None, None) {
            respond(&mut stdout, &reply)?;
        }
    }
    Ok(())
}

fn when_closed(dir: &Path, options: &McpOptions) -> String {
    options
        .when_closed
        .clone()
        .or_else(|| load_config(dir).ok().map(|config| config.when_closed))
        .unwrap_or_else(|| "headless".to_owned())
}

/// Starts the GUI beside this CLI, detached, as a double-click
/// would. Only ever on a tool call, never at client start.
fn launch_app() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    let app = dir.join(if cfg!(windows) {
        "nyawit.exe"
    } else {
        "nyawit"
    });
    if !app.exists() {
        return false;
    }
    std::process::Command::new(app)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

/// Forwards one message to the open window's MCP server.
/// `None` = no live window (serve headless); `Some(None)` = a
/// notification the window accepted; `Some(Some(reply))` = its reply.
/// Once connected and sent, a failure is reported, never retried
/// headless — the tool may already have run in the window.
fn bridge(dir: &Path, options: &McpOptions, message: &Value) -> Option<Option<Value>> {
    let (host_port, token) = if let Some(bridge) = &options.bridge {
        (bridge.clone(), presented_token(dir)?)
    } else {
        let connection: AgentConnection = load_connection(dir)?;
        // The menu's current token wins over the published one, so
        // rotating the token never strands the bridge.
        let token = presented_token(dir).unwrap_or(connection.token);
        (connection.control, token)
    };
    if !host_port.starts_with("127.0.0.1:") && !host_port.starts_with("localhost:") {
        return None;
    }
    let addr: std::net::SocketAddr = host_port.replace("localhost", "127.0.0.1").parse().ok()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(400)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let body = message.to_string();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {host_port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return Some(message.get("id").map(|id| {
            error(
                id,
                -32000,
                "the open Nyawit API window did not answer; check it is still running",
            )
        }));
    }
    let mut raw = String::new();
    if stream.read_to_string(&mut raw).is_err() {
        return Some(message.get("id").map(|id| {
            error(id, -32000, "the open Nyawit API window did not answer; the tool may have run — inspect before retrying")
        }));
    }
    let Some((head, body)) = raw.split_once("\r\n\r\n") else {
        return Some(
            message
                .get("id")
                .map(|id| error(id, -32000, "bad reply from the open window")),
        );
    };
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    if status == 202 {
        return Some(None);
    }
    match serde_json::from_str::<Value>(body) {
        Ok(reply) => Some(Some(reply)),
        Err(_) => Some(
            message
                .get("id")
                .map(|id| error(id, -32000, "bad reply from the open window")),
        ),
    }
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

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": message}],
        "isError": true,
    })
}
