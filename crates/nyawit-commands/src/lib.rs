//! AI-friendly command registry for Nyawit API.
//!
//! One registry of commands, bounded hard to the collections the user
//! checks in the MCP menu. The MCP server is the only door an AI agent
//! has: every tool call is re-checked against the user's choices in
//! `mcp.json` (app data, never the project folder), so unchecking a
//! collection or pressing Disconnect cuts access on the very next call.
//! There are no workspace commands, no collection-creation commands and
//! no mutating Git commands in the registry at all — what does not
//! exist cannot be violated. Secrets never leave: environment secret
//! values and request credentials are masked in every result, and an
//! agent may only write credentials as `{{variable}}` references.

mod extra;
mod gui_server;
mod ops;
mod protocol;
mod registry;
mod send;

pub use gui_server::{GuiServer, server_may_run, start_gui_server, start_gui_server_on};
pub use protocol::{
    Activity, ActivityHandler, UiHandler, UiReply, UiRequest, handle_message, is_ui_tool,
};
pub use registry::{ToolDef, tools};

use std::fs;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The config file, in app data beside the workspace registry.
pub const CONFIG_FILE: &str = "mcp.json";
/// The audit log, one JSON object per line, in app data.
pub const AUDIT_FILE: &str = "mcp-audit.jsonl";
/// Environment variable the MCP configuration passes the token in.
pub const TOKEN_ENV: &str = "NYAWIT_MCP_TOKEN";
/// The connection file the open GUI publishes in app data, like
/// `PhotoCraft`'s `agent-connection.json`: where its MCP/control
/// server listens and the token for it. Owner-only on Unix. The
/// stdio bridge re-reads it before every tool call, so the agent's
/// configuration holds no port or token and keeps working across
/// app restarts.
pub const CONNECTION_FILE: &str = "agent-connection.json";
/// Default loopback port of the GUI's MCP/control server. When it is
/// taken the app falls back to any free port and publishes that.
pub const DEFAULT_PORT: u16 = 47821;
/// Environment variable overriding the app-data directory (tests, and a
/// human pointing an agent at a second install). The token and the
/// collection choices still have to exist there, made by a human.
pub const STATE_DIR_ENV: &str = "NYAWIT_MCP_STATE_DIR";

/// Per-collection permissions, set by the human in the MCP menu.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Permissions {
    /// Read the collection: info, tree, requests, environments, git.
    pub read: bool,
    /// Write inside the collection: folders, requests, examples, docs,
    /// non-secret environment variables.
    pub write: bool,
    /// Delete items, examples and environments.
    pub delete: bool,
    /// Send requests / run the runner (still host-checked).
    pub send: bool,
    /// Live-window tools (`ui.inspect`, `ui.screenshot`) against
    /// this collection while the app is open.
    pub ui: bool,
    /// Refuses every mutating command whatever the groups say.
    pub read_only: bool,
    /// Hosts the human allows sending to for this collection, besides
    /// localhost which is always allowed when `send` is on.
    pub allowed_hosts: Vec<String>,
}

impl Default for Permissions {
    fn default() -> Self {
        Self {
            read: true,
            write: true,
            delete: false,
            send: false,
            ui: false,
            read_only: false,
            allowed_hosts: Vec::new(),
        }
    }
}

/// One collection the human checked in the MCP menu.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllowedCollection {
    /// The handle the agent uses; never a disk path.
    pub handle: String,
    /// Display name at check time (the folder may rename later).
    pub name: String,
    /// The collection folder on disk. Human-side only: never returned
    /// to the agent.
    pub path: PathBuf,
    #[serde(default)]
    pub permissions: Permissions,
}

/// The human's MCP choices, stored in app data.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    /// Local token the agent presents; empty means no agent may connect.
    pub token: String,
    /// Master switch from the MCP menu. Off by default: no agent
    /// may connect until the human turns it on and checks a
    /// collection.
    pub enabled: bool,
    /// Whether the human has ever set the master switch in the MCP
    /// menu. Configs written before the default became off carry
    /// `enabled: true` without the human choosing it, so a config
    /// without this marker is treated as off (see [`load_config`]);
    /// the checked collections and token are kept, the human only
    /// flips the switch once.
    #[serde(default)]
    pub enabled_chosen: bool,
    pub collections: Vec<AllowedCollection>,
    /// Bumped by Disconnect: sessions started before it are refused.
    pub generation: u64,
    /// Loopback port the open GUI serves MCP/control on; 0 means any
    /// free port (the menu shows the address actually bound).
    #[serde(default = "default_port")]
    pub control_port: u16,
    /// What `nyawit-cli mcp` does while the app is closed:
    /// "headless" (serve without a window), "launch" (start the app
    /// and bridge to it) or "error" (tell the agent to ask the user
    /// to open it). The human picks in the MCP menu.
    #[serde(default = "default_when_closed")]
    pub when_closed: String,
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

fn default_when_closed() -> String {
    "headless".to_owned()
}

/// Where the open GUI is serving agents, published in
/// [`CONNECTION_FILE`] while it runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConnection {
    /// Streamable-HTTP MCP endpoint, e.g. `http://127.0.0.1:47821/mcp`.
    pub mcp_url: String,
    /// Loopback `host:port` of the same server (control channel).
    pub control: String,
    pub port: u16,
    pub pid: u32,
    /// Bearer token for the server. The file is owner-only; the
    /// token alone opens no collection — the checked list does.
    pub token: String,
}

/// Publishes the connection file atomically, owner-only on Unix.
pub fn save_connection(dir: &Path, connection: &AgentConnection) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(CONNECTION_FILE);
    let tmp = dir.join(format!("{CONNECTION_FILE}.tmp-{}", std::process::id()));
    let text = serde_json::to_string_pretty(connection).map_err(|e| e.to_string())?;
    {
        let mut options = fs::OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options
            .open(&tmp)
            .map_err(|e| format!("cannot write connection file: {e}"))?;
        file.write_all(text.as_bytes())
            .map_err(|e| format!("cannot write connection file: {e}"))?;
    }
    fs::rename(&tmp, &path).map_err(|e| format!("cannot write connection file: {e}"))
}

/// The published connection, if the GUI wrote one. It may be stale
/// (the app closed); callers prove liveness by connecting.
pub fn load_connection(dir: &Path) -> Option<AgentConnection> {
    let text = fs::read_to_string(dir.join(CONNECTION_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Withdraws the published connection when the GUI's MCP server
/// stops (the human switched AI access off), so the stdio bridge
/// stops finding a window that no longer serves agents. Only the
/// file this process published for `port` is removed.
pub fn remove_connection(dir: &Path, port: u16) {
    if let Some(connection) = load_connection(dir)
        && connection.port == port
        && connection.pid == std::process::id()
    {
        let _ = fs::remove_file(dir.join(CONNECTION_FILE));
    }
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            token: String::new(),
            enabled: false,
            enabled_chosen: false,
            collections: Vec::new(),
            generation: 0,
            control_port: DEFAULT_PORT,
            when_closed: default_when_closed(),
        }
    }
}

/// Where app data lives: `$NYAWIT_MCP_STATE_DIR`, else the platform data
/// dir under `nyawit`, exactly where the CLI looks for saved data.
pub fn state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var(STATE_DIR_ENV)
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("nyawit")
}

/// A stable handle for a collection folder: its folder name plus a short
/// hash of the canonical path, so two collections with the same name in
/// different workspaces never collide and the handle reveals no path.
pub fn handle_for(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = canonical.file_name().map_or_else(
        || "collection".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "collection" } else { slug };
    // FNV-1a over the canonical path; stable across runs and machines
    // for the same folder, which is all a handle needs.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in canonical.to_string_lossy().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!(
        "{slug}-{:08x}",
        u32::try_from(hash & 0xffff_ffff).unwrap_or_default()
    )
}

/// Loads the config; a missing file is an empty config (MCP off,
/// no agent may connect, no collection is allowed), a broken one
/// is an error. A config written before the default became off
/// has no `enabled_chosen` marker: its `enabled: true` was the old
/// default, not the human's choice, so it loads as off until the
/// human flips the switch in the menu once.
pub fn load_config(dir: &Path) -> Result<McpConfig, String> {
    let path = dir.join(CONFIG_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(McpConfig::default()),
        Err(e) => return Err(format!("cannot read MCP config: {e}")),
    };
    let mut config: McpConfig =
        serde_json::from_str(&text).map_err(|e| format!("cannot parse MCP config: {e}"))?;
    if !config.enabled_chosen {
        config.enabled = false;
    }
    Ok(config)
}

/// Saves the config atomically with owner-only permissions on Unix: it
/// holds the token.
pub fn save_config(dir: &Path, config: &McpConfig) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(CONFIG_FILE);
    let tmp = dir.join(format!("{CONFIG_FILE}.tmp-{}", std::process::id()));
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    {
        let mut options = fs::OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options
            .open(&tmp)
            .map_err(|e| format!("cannot write MCP config: {e}"))?;
        file.write_all(text.as_bytes())
            .map_err(|e| format!("cannot write MCP config: {e}"))?;
    }
    fs::rename(&tmp, &path).map_err(|e| format!("cannot write MCP config: {e}"))
}

/// A fresh local token.
pub fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Whether `presented` may connect at all. The token alone opens no
/// collection; the checked list does that, per call.
pub fn token_valid(config: &McpConfig, presented: Option<&str>) -> bool {
    if !config.enabled || config.token.is_empty() {
        return false;
    }
    let Some(presented) = presented else {
        return false;
    };
    let (a, b) = (config.token.as_bytes(), presented.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Masks credential-looking values anywhere in a JSON tree, for the
/// audit log and for results that echo arguments.
pub fn mask_secrets(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| {
                    let lowered = key.to_ascii_lowercase();
                    let sensitive = [
                        "token",
                        "password",
                        "passwd",
                        "secret",
                        "authorization",
                        "api_key",
                        "apikey",
                        "cookie",
                        "credential",
                    ]
                    .iter()
                    .any(|word| lowered.contains(word));
                    let item = if sensitive && item.is_string() {
                        let text = item.as_str().unwrap_or_default();
                        if (text.starts_with("{{") && text.ends_with("}}")) || text.is_empty() {
                            item.clone()
                        } else {
                            Value::String("••••••".to_owned())
                        }
                    } else {
                        mask_secrets(item)
                    };
                    (key.clone(), item)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(mask_secrets).collect()),
        other => other.clone(),
    }
}

/// Appends one audit line. Best-effort: a failed audit write never
/// blocks the human's own work, but the agent's call still ran only
/// after its permission checks.
pub fn audit(dir: &Path, entry: &Value) {
    let path = dir.join(AUDIT_FILE);
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{}", mask_secrets(entry));
    }
}

/// The last `limit` audit entries, newest last, for the MCP menu.
pub fn audit_tail(dir: &Path, limit: usize) -> Vec<Value> {
    let Ok(text) = fs::read_to_string(dir.join(AUDIT_FILE)) else {
        return Vec::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(limit)..]
        .iter()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// Validates an agent-supplied relative path stays inside `root`:
/// no absolute paths, no `..`, and an existing target (or its nearest
/// existing ancestor) must canonicalize inside the canonical root, so
/// a symlink cannot smuggle the agent out of the collection.
pub fn confined(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if relative.trim().is_empty() || rel.is_absolute() {
        return Err(format!(
            "path '{relative}' is not a relative path inside the collection"
        ));
    }
    for component in rel.components() {
        match component {
            Component::Normal(_) => {}
            _ => {
                return Err(format!(
                    "path '{relative}' leaves the collection and is refused"
                ));
            }
        }
    }
    let canonical_root =
        fs::canonicalize(root).map_err(|e| format!("collection folder cannot be opened: {e}"))?;
    let joined = canonical_root.join(rel);
    let mut probe = joined.as_path();
    loop {
        if let Ok(canonical) = fs::canonicalize(probe) {
            if !canonical.starts_with(&canonical_root) {
                return Err(format!(
                    "path '{relative}' leaves the collection and is refused"
                ));
            }
            break;
        }
        probe = probe
            .parent()
            .ok_or_else(|| format!("path '{relative}' is refused"))?;
    }
    Ok(joined)
}

/// The executor: one per MCP session. The config is re-read on every
/// call, which is what makes unchecking a collection in the menu cut
/// access immediately, mid-session.
pub struct Executor {
    dir: PathBuf,
    generation: u64,
}

impl Executor {
    /// Binds to the app-data dir and the config generation at connect
    /// time; Disconnect bumps the generation and this session dies.
    pub fn new(dir: PathBuf) -> Result<Self, String> {
        let config = load_config(&dir)?;
        Ok(Self {
            dir,
            generation: config.generation,
        })
    }

    /// An executor bound to a known config generation (an HTTP MCP
    /// session): Disconnect bumps the generation and this session's
    /// calls are refused from then on.
    pub fn with_generation(dir: PathBuf, generation: u64) -> Self {
        Self { dir, generation }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn state_dir(&self) -> &Path {
        &self.dir
    }

    /// Runs a live-window tool (`ui.inspect`, `ui.screenshot`): the
    /// same config, collection and permission checks as every tool,
    /// then the window answers. The UI permission is per collection,
    /// like every other group.
    pub fn execute_ui(&self, tool: &str, args: &Value, ui: &UiHandler) -> Result<Value, String> {
        let started = nyawit_core::time::now_millis();
        let result = self.execute_ui_inner(tool, args, ui);
        self.audit_call(started, tool, args, &result);
        result
    }

    fn execute_ui_inner(&self, tool: &str, args: &Value, ui: &UiHandler) -> Result<Value, String> {
        let config = self.checked_config()?;
        let handle = args
            .get("collection")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                "missing required argument 'collection' (a handle from collection.list_allowed)"
                    .to_owned()
            })?;
        let allowed = config
            .collections
            .iter()
            .find(|c| c.handle == handle)
            .ok_or_else(|| {
                format!("collection '{handle}' is not allowed; call collection.list_allowed")
            })?;
        check_permission(Group::Ui, &allowed.permissions, tool)?;
        ui(UiRequest {
            method: tool.to_owned(),
            collection: handle.to_owned(),
        })
    }

    fn checked_config(&self) -> Result<McpConfig, String> {
        let config = load_config(&self.dir)?;
        if !config.enabled {
            return Err("MCP access is switched off in the Nyawit API MCP menu".to_owned());
        }
        if config.generation != self.generation {
            return Err(
                "the user disconnected this AI session in the MCP menu; reconnect with a fresh configuration"
                    .to_owned(),
            );
        }
        Ok(config)
    }

    fn audit_call(&self, started: i64, tool: &str, args: &Value, result: &Result<Value, String>) {
        let collection = args
            .get("collection")
            .and_then(Value::as_str)
            .unwrap_or_default();
        audit(
            &self.dir,
            &json!({
                "ts": started,
                "tool": tool,
                "collection": collection,
                "ok": result.is_ok(),
                "error": result.as_ref().err(),
                "args": args,
            }),
        );
    }

    /// Runs one tool. Errors are agent-actionable messages; the MCP
    /// layer returns them as tool errors, not protocol errors.
    pub fn execute(&self, tool: &str, args: &Value) -> Result<Value, String> {
        let started = nyawit_core::time::now_millis();
        let result = self.execute_inner(tool, args);
        self.audit_call(started, tool, args, &result);
        result
    }

    fn execute_inner(&self, tool: &str, args: &Value) -> Result<Value, String> {
        let def = tools()
            .into_iter()
            .find(|def| def.name == tool)
            .ok_or_else(|| format!("unknown tool '{tool}'"))?;
        let config = self.checked_config()?;
        if tool == "collection.list_allowed" {
            return Ok(json!({
                "collections": config.collections.iter().map(|c| json!({
                    "handle": c.handle,
                    "name": c.name,
                    "permissions": {
                        "read": c.permissions.read,
                        "write": c.permissions.write && !c.permissions.read_only,
                        "delete": c.permissions.delete && !c.permissions.read_only,
                        "send": c.permissions.send,
                        "ui": c.permissions.ui,
                        "read_only": c.permissions.read_only,
                        "allowed_hosts": c.permissions.allowed_hosts,
                    },
                })).collect::<Vec<_>>(),
            }));
        }
        if tool == "app.version" {
            return Ok(json!({
                "name": "Nyawit API",
                "version": env!("CARGO_PKG_VERSION"),
            }));
        }
        let handle = args
            .get("collection")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                "missing required argument 'collection' (a handle from collection.list_allowed)"
                    .to_owned()
            })?;
        let allowed = config
            .collections
            .iter()
            .find(|c| c.handle == handle)
            .ok_or_else(|| {
                format!("collection '{handle}' is not allowed; call collection.list_allowed")
            })?;
        check_permission(def.group, &allowed.permissions, tool)?;
        ops::run(self, allowed, tool, args)
    }
}

/// The permission group a tool needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Read,
    Write,
    Delete,
    Send,
    /// Live-window tools; needs the per-collection UI permission.
    Ui,
}

fn check_permission(group: Group, permissions: &Permissions, tool: &str) -> Result<(), String> {
    let allowed = match group {
        Group::Read => permissions.read,
        Group::Write => permissions.write && !permissions.read_only,
        Group::Delete => permissions.delete && !permissions.read_only,
        Group::Send => permissions.send,
        Group::Ui => permissions.ui && permissions.read,
    };
    if allowed {
        Ok(())
    } else {
        Err(format!(
            "the user has not granted the permission '{tool}' needs for this collection; ask them to enable it in the Nyawit API MCP menu"
        ))
    }
}

/// Whether sending to `host` is approved for this collection:
/// localhost always (when send is on), anything else only when the
/// human listed it in the MCP menu.
pub fn host_allowed(permissions: &Permissions, host: &str) -> bool {
    let host = host.trim().to_ascii_lowercase();
    if matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]") {
        return true;
    }
    permissions
        .allowed_hosts
        .iter()
        .any(|allowed| allowed.trim().eq_ignore_ascii_case(&host))
}
