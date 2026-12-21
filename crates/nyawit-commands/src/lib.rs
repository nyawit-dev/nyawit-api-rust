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

mod ops;
mod registry;
mod send;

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
    /// GUI tools (stage 4); no tool needs it yet.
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
    /// Master switch from the MCP menu.
    pub enabled: bool,
    pub collections: Vec<AllowedCollection>,
    /// Bumped by Disconnect: sessions started before it are refused.
    pub generation: u64,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            token: String::new(),
            enabled: true,
            collections: Vec::new(),
            generation: 0,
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

/// Loads the config; a missing file is an empty config (no agent may
/// connect, no collection is allowed), a broken one is an error.
pub fn load_config(dir: &Path) -> Result<McpConfig, String> {
    let path = dir.join(CONFIG_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(McpConfig::default()),
        Err(e) => return Err(format!("cannot read MCP config: {e}")),
    };
    serde_json::from_str(&text).map_err(|e| format!("cannot parse MCP config: {e}"))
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

    pub fn state_dir(&self) -> &Path {
        &self.dir
    }

    /// Runs one tool. Errors are agent-actionable messages; the MCP
    /// layer returns them as tool errors, not protocol errors.
    pub fn execute(&self, tool: &str, args: &Value) -> Result<Value, String> {
        let started = nyawit_core::time::now_millis();
        let result = self.execute_inner(tool, args);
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
        result
    }

    fn execute_inner(&self, tool: &str, args: &Value) -> Result<Value, String> {
        let def = tools()
            .into_iter()
            .find(|def| def.name == tool)
            .ok_or_else(|| format!("unknown tool '{tool}'"))?;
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
}

fn check_permission(group: Group, permissions: &Permissions, tool: &str) -> Result<(), String> {
    let allowed = match group {
        Group::Read => permissions.read,
        Group::Write => permissions.write && !permissions.read_only,
        Group::Delete => permissions.delete && !permissions.read_only,
        Group::Send => permissions.send,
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
