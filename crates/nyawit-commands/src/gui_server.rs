//! The open GUI's own MCP server, the `PhotoCraft` logic built our
//! way: while the human has AI access switched on in the MCP menu
//! (it is off by default, and then nothing listens at all), it
//! serves agents itself on loopback —
//! streamable-HTTP MCP at `/mcp` for agent tools that connect to a
//! server, and a newline-JSON control channel on the same port for
//! UI state and screenshots. It publishes where it listens in
//! `agent-connection.json` in app data, so `nyawit-cli mcp` finds
//! the window before every tool call and bridges to it; when the
//! app is closed that same command serves headless.
//!
//! The bounds do not move: the bearer token comes from the MCP
//! menu, every call re-reads the human's choices, only checked
//! collections exist, permissions are per collection, Disconnect
//! kills sessions, and everything is audit-logged by the executor.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::protocol::{ActivityHandler, UiHandler, handle_message, is_ui_tool, rpc_error};
use crate::{
    AgentConnection, DEFAULT_PORT, Executor, load_config, remove_connection, save_connection,
    token_valid, tools,
};

const MAX_BODY: usize = 16 * 1024 * 1024;
/// Bounds so a runaway or hostile local client cannot spawn threads
/// or sessions without limit: excess connections are dropped and
/// excess `initialize` calls are refused with 429.
const MAX_CONNECTIONS: usize = 32;
const MAX_SESSIONS: usize = 64;
/// Longest request/header/chunk-size/trailer line accepted.
const MAX_LINE: usize = 8 * 1024;

/// The running server's address, for the MCP menu, plus the stop
/// handle the GUI uses when the human switches AI access off:
/// the listener closes and the published connection is withdrawn,
/// so a switched-off MCP really is off, not merely refusing.
#[derive(Debug, Clone)]
pub struct GuiServer {
    pub url: String,
    pub port: u16,
    dir: PathBuf,
    shutdown: Arc<AtomicBool>,
}

impl GuiServer {
    /// Stops listening and withdraws `agent-connection.json`.
    /// Calls already in flight finish; new connections are refused
    /// because nothing listens any more.
    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Wake the accept loop so it notices the flag at once.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        remove_connection(&self.dir, self.port);
    }
}

struct Shared {
    dir: PathBuf,
    ui: UiHandler,
    on_activity: ActivityHandler,
    /// HTTP MCP sessions: id -> config generation at initialize.
    /// Disconnect bumps the generation and every session dies.
    sessions: Mutex<HashMap<String, u64>>,
    active: AtomicUsize,
    shutdown: Arc<AtomicBool>,
}

/// Whether AI access is switched on with a token issued, i.e.
/// whether the GUI server may listen at all. Off is the default.
pub fn server_may_run(dir: &std::path::Path) -> bool {
    load_config(dir).is_ok_and(|config| config.enabled && !config.token.is_empty())
}

/// Starts the server on the configured port (falling back to any
/// free port) and publishes `agent-connection.json`. Refuses
/// while AI access is switched off (the default): nothing
/// listens and nothing is published until the human turns it on.
pub fn start_gui_server(
    dir: PathBuf,
    ui: UiHandler,
    on_activity: ActivityHandler,
) -> std::io::Result<GuiServer> {
    let configured = load_config(&dir).map_or(DEFAULT_PORT, |config| config.control_port);
    match start_gui_server_on(dir.clone(), configured, ui.clone(), on_activity.clone()) {
        Ok(server) => Ok(server),
        Err(e) if configured != 0 && e.kind() != std::io::ErrorKind::PermissionDenied => {
            start_gui_server_on(dir, 0, ui, on_activity)
        }
        Err(e) => Err(e),
    }
}

/// Starts the server on a specific loopback port (0 = any free).
pub fn start_gui_server_on(
    dir: PathBuf,
    port: u16,
    ui: UiHandler,
    on_activity: ActivityHandler,
) -> std::io::Result<GuiServer> {
    if !server_may_run(&dir) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "AI access (MCP) is switched off in the MCP menu",
        ));
    }
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let port = listener.local_addr()?.port();
    let url = format!("http://127.0.0.1:{port}/mcp");
    // Publish where agents find the window. The token is re-read
    // from the config on every call, so a token the human rotates
    // in the menu applies at once; the file carries the current one
    // for the stdio bridge, owner-only.
    if let Ok(config) = load_config(&dir) {
        let _ = save_connection(
            &dir,
            &AgentConnection {
                mcp_url: url.clone(),
                control: format!("127.0.0.1:{port}"),
                port,
                pid: std::process::id(),
                token: config.token,
            },
        );
    }
    let shutdown = Arc::new(AtomicBool::new(false));
    let shared = Arc::new(Shared {
        dir: dir.clone(),
        ui,
        on_activity,
        sessions: Mutex::new(HashMap::new()),
        active: AtomicUsize::new(0),
        shutdown: Arc::clone(&shutdown),
    });
    std::thread::Builder::new()
        .name("nyawit-mcp-server".to_owned())
        .spawn(move || {
            for stream in listener.incoming() {
                if shared.shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                if shared.active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                    shared.active.fetch_sub(1, Ordering::SeqCst);
                    drop(stream);
                    continue;
                }
                let shared = Arc::clone(&shared);
                std::thread::spawn(move || {
                    handle_connection(&shared, stream);
                    shared.active.fetch_sub(1, Ordering::SeqCst);
                });
            }
        })?;
    Ok(GuiServer {
        url,
        port,
        dir,
        shutdown,
    })
}

/// One connection: HTTP (streamable MCP) or control channel,
/// decided by the first bytes, like one door with two protocols.
fn handle_connection(shared: &Shared, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let _ = stream.set_nodelay(true);
    let mut peek = [0u8; 1];
    match stream.peek(&mut peek) {
        Ok(1) if peek[0] == b'{' => control_channel(shared, stream),
        Ok(_) => http(shared, stream),
        Err(_) => {}
    }
}

fn authorized(shared: &Shared, presented: Option<&str>) -> Option<Executor> {
    let config = load_config(&shared.dir).ok()?;
    if token_valid(&config, presented) {
        Some(Executor::with_generation(
            shared.dir.clone(),
            config.generation,
        ))
    } else {
        None
    }
}

// ---------------------------------------------------------------------
// Streamable-HTTP MCP
// ---------------------------------------------------------------------

#[allow(clippy::too_many_lines)]
fn http(shared: &Shared, stream: TcpStream) {
    let mut reader = BufReader::new(stream);
    let Some(request) = read_http_request(&mut reader) else {
        return;
    };
    let mut stream = reader.into_inner();
    // DNS-rebinding guard: only loopback hosts, and a browser Origin
    // must be loopback too.
    let host_ok = request.header("host").is_some_and(is_loopback_host);
    let origin_ok = request.header("origin").is_none_or(is_loopback_origin);
    if !host_ok || !origin_ok {
        respond_http(&mut stream, 403, &json!({"error": "loopback only"}), None);
        return;
    }
    if request.path == "/health" && request.method == "GET" {
        respond_http(
            &mut stream,
            200,
            &json!({"name": "Nyawit API", "version": env!("CARGO_PKG_VERSION"), "mcp": "/mcp"}),
            None,
        );
        return;
    }
    if request.path != "/mcp" {
        respond_http(&mut stream, 404, &json!({"error": "not found"}), None);
        return;
    }
    let presented = request
        .header("authorization")
        .and_then(|value| value.strip_prefix("Bearer ").map(str::trim))
        .map(str::to_owned);
    // Authenticate before anything stateful: an unauthenticated
    // DELETE must not be able to kill someone else's session.
    let Some(executor) = authorized(shared, presented.as_deref()) else {
        respond_http(
            &mut stream,
            401,
            &rpc_error(
                &Value::Null,
                -32001,
                "unauthorized: copy the MCP configuration from the Nyawit API MCP menu",
            ),
            None,
        );
        return;
    };
    if request.method == "DELETE" {
        if let Some(session) = request.header("mcp-session-id")
            && let Ok(mut sessions) = shared.sessions.lock()
        {
            sessions.remove(session);
        }
        respond_http(&mut stream, 204, &Value::Null, None);
        return;
    }
    if request.method != "POST" {
        // No server-initiated SSE stream: tools answer on the POST.
        respond_http(
            &mut stream,
            405,
            &rpc_error(
                &Value::Null,
                -32000,
                "method not allowed; POST JSON-RPC to /mcp",
            ),
            None,
        );
        return;
    }
    let message: Value = match serde_json::from_str(&request.body) {
        Ok(message) => message,
        Err(_) => {
            respond_http(
                &mut stream,
                400,
                &rpc_error(&Value::Null, -32700, "parse error"),
                None,
            );
            return;
        }
    };
    // Session bookkeeping: initialize opens one bound to the config
    // generation; a session from before a Disconnect is dead.
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    let mut new_session = None;
    if method == "initialize" {
        let session = uuid::Uuid::new_v4().simple().to_string();
        let admitted = shared.sessions.lock().is_ok_and(|mut sessions| {
            // Sessions from a dead generation never count again.
            sessions.retain(|_, generation| *generation == executor.generation());
            if sessions.len() >= MAX_SESSIONS {
                false
            } else {
                sessions.insert(session.clone(), executor.generation());
                true
            }
        });
        if !admitted {
            respond_http(
                &mut stream,
                429,
                &rpc_error(
                    &message.get("id").cloned().unwrap_or(Value::Null),
                    -32000,
                    "too many MCP sessions; close one (DELETE /mcp) and initialize again",
                ),
                None,
            );
            return;
        }
        new_session = Some(session);
    } else if let Some(session) = request.header("mcp-session-id") {
        let alive = shared
            .sessions
            .lock()
            .is_ok_and(|sessions| sessions.get(session) == Some(&executor.generation()));
        if !alive {
            respond_http(
                &mut stream,
                404,
                &rpc_error(
                    &message.get("id").cloned().unwrap_or(Value::Null),
                    -32001,
                    "session terminated; initialize again",
                ),
                None,
            );
            return;
        }
    }
    match handle_message(
        Some(&executor),
        &message,
        Some(&shared.ui),
        Some(&shared.on_activity),
    ) {
        Some(reply) => respond_http(&mut stream, 200, &reply, new_session.as_deref()),
        None => respond_http(&mut stream, 202, &Value::Null, new_session.as_deref()),
    }
}

struct HttpRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl HttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// One line, at most [`MAX_LINE`] bytes; longer input is refused
/// instead of buffered without bound.
fn read_line_bounded(reader: &mut BufReader<TcpStream>, line: &mut String) -> Option<usize> {
    line.clear();
    let read = reader
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_line(line)
        .ok()?;
    if read > MAX_LINE {
        return None;
    }
    Some(read)
}

fn read_http_request(reader: &mut BufReader<TcpStream>) -> Option<HttpRequest> {
    let mut line = String::new();
    if read_line_bounded(reader, &mut line)? == 0 {
        return None;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.split('?').next().unwrap_or("/").to_owned();
    let mut headers = Vec::new();
    loop {
        if read_line_bounded(reader, &mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if headers.len() > 100 {
            return None;
        }
        if let Some((key, value)) = line.split_once(':') {
            headers.push((key.trim().to_owned(), value.trim().to_owned()));
        }
    }
    let request = HttpRequest {
        method,
        path,
        headers,
        body: String::new(),
    };
    if request
        .header("expect")
        .is_some_and(|value| value.eq_ignore_ascii_case("100-continue"))
    {
        let _ = reader.get_mut().write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = reader.get_mut().flush();
    }
    let body = if request
        .header("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"))
    {
        read_chunked(reader)?
    } else {
        let length: usize = request
            .header("content-length")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        if length > MAX_BODY {
            return None;
        }
        let mut buf = vec![0u8; length];
        reader.read_exact(&mut buf).ok()?;
        String::from_utf8_lossy(&buf).into_owned()
    };
    Some(HttpRequest { body, ..request })
}

fn read_chunked(reader: &mut BufReader<TcpStream>) -> Option<String> {
    let mut body = Vec::new();
    loop {
        let mut line = String::new();
        read_line_bounded(reader, &mut line)?;
        let size = usize::from_str_radix(line.trim().split(';').next()?, 16).ok()?;
        if size == 0 {
            // Trailer headers end with a blank line.
            let mut trailers = 0;
            loop {
                if read_line_bounded(reader, &mut line)? == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                trailers += 1;
                if trailers > 100 {
                    return None;
                }
            }
            break;
        }
        // Checked: a crafted chunk size must not wrap the cap check
        // or the resize below.
        let end = body.len().checked_add(size)?;
        if end > MAX_BODY {
            return None;
        }
        let start = body.len();
        body.resize(end, 0);
        reader.read_exact(&mut body[start..]).ok()?;
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).ok()?;
        if &crlf != b"\r\n" {
            return None;
        }
    }
    Some(String::from_utf8_lossy(&body).into_owned())
}

fn respond_http(stream: &mut TcpStream, status: u16, body: &Value, session: Option<&str>) {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let text = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let session_header = session.map_or_else(String::new, |session| {
        format!("Mcp-Session-Id: {session}\r\n")
    });
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{session_header}Connection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.flush();
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let name = host
        .rsplit_once(':')
        .map_or(host.as_str(), |(name, _)| name)
        .trim_matches(['[', ']']);
    matches!(name, "127.0.0.1" | "localhost" | "::1")
}

fn is_loopback_origin(origin: &str) -> bool {
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .unwrap_or(origin);
    is_loopback_host(rest.split('/').next().unwrap_or(rest))
}

// ---------------------------------------------------------------------
// Control channel: newline JSON, first request authenticates.
// ---------------------------------------------------------------------

fn control_channel(shared: &Shared, stream: TcpStream) {
    let mut reader = BufReader::new(stream);
    let mut executor: Option<Executor> = None;
    loop {
        let mut line = String::new();
        match reader
            .by_ref()
            .take(MAX_BODY as u64 + 1)
            .read_line(&mut line)
        {
            Ok(0) | Err(_) => return,
            Ok(_) if line.len() > MAX_BODY => return,
            Ok(_) => {}
        }
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(request) => request,
            Err(_) => {
                reply_line(&mut reader, &json!({"id": null, "error": "parse error"}));
                continue;
            }
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        if method == "auth" {
            let token = params.get("token").and_then(Value::as_str);
            executor = authorized(shared, token);
            let reply = if executor.is_some() {
                json!({"id": id, "result": {"ok": true, "server": crate::protocol::server_info()}})
            } else {
                json!({"id": id, "error": "unauthorized: copy the MCP configuration from the Nyawit API MCP menu"})
            };
            reply_line(&mut reader, &reply);
            continue;
        }
        let Some(executor) = &executor else {
            reply_line(
                &mut reader,
                &json!({"id": id, "error": "authenticate first: {\"method\":\"auth\",\"params\":{\"token\":\"…\"}}"}),
            );
            continue;
        };
        // Re-bind to the current generation only while the token
        // still validates; a Disconnect changes the generation and
        // the executor's own check refuses from then on. The token
        // was presented at auth, so re-check config liveness here.
        let result = match method {
            "engine.commands" => Ok(json!({
                "tools": tools().into_iter().map(|tool| json!({
                    "name": tool.name, "title": tool.title,
                    "description": tool.description, "inputSchema": tool.input_schema,
                })).collect::<Vec<_>>(),
            })),
            "engine.execute" => {
                let tool = params.get("tool").and_then(Value::as_str).unwrap_or("");
                let args = params.get("args").cloned().unwrap_or_else(|| json!({}));
                let result = if is_ui_tool(tool) {
                    executor.execute_ui(tool, &args, &shared.ui)
                } else {
                    executor.execute(tool, &args)
                };
                if let Some(def) = tools().into_iter().find(|def| def.name == tool) {
                    (shared.on_activity)(crate::Activity {
                        tool: tool.to_owned(),
                        ok: result.is_ok(),
                        mutating: !matches!(def.group, crate::Group::Read | crate::Group::Ui),
                        agent: None,
                        collection: args
                            .get("collection")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    });
                }
                result
            }
            "ui.inspect" | "ui.screenshot" => executor.execute_ui(method, &params, &shared.ui),
            other => Err(format!("unknown method '{other}'")),
        };
        let reply = match result {
            Ok(result) => json!({"id": id, "result": result}),
            Err(error) => json!({"id": id, "error": error}),
        };
        reply_line(&mut reader, &reply);
    }
}

fn reply_line(reader: &mut BufReader<TcpStream>, reply: &Value) {
    let stream = reader.get_mut();
    let _ = writeln!(stream, "{reply}");
    let _ = stream.flush();
}
