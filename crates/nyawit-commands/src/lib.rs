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

#![recursion_limit = "256"]
mod extra;
mod fe;
mod gui_server;
mod ops;
mod protocol;
mod registry;
pub mod scenario_runtime;
mod send;
mod validate;

pub use gui_server::{GuiServer, server_may_run, start_gui_server, start_gui_server_on};
pub use protocol::{
    Activity, ActivityHandler, UiHandler, UiReply, UiRequest, handle_message, is_ui_tool,
};
pub use registry::{ToolDef, tools, tools_markdown};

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
    /// localhost. An entry may be a bare host (`api.example.com`, any
    /// scheme/port — the legacy spelling), `host:port`, or a full
    /// `scheme://host:port` origin, which is the strict spelling:
    /// only that scheme and port may be sent to.
    pub allowed_hosts: Vec<String>,
    /// Only GET/HEAD may be sent (a read-only probe of a live API).
    #[serde(default)]
    pub send_get_only: bool,
    /// Localhost on any port is allowed while `send` is on (the
    /// historical behaviour). Turned off, localhost is treated like
    /// any other host: only the `allowed_hosts` entries naming it
    /// (with their scheme/port) may be sent to.
    #[serde(default = "yes")]
    pub send_localhost_any_port: bool,
    /// An allowed host name may resolve to a private/loopback
    /// address (an intranet API). Off by default, so an allowed
    /// public name whose DNS answer is rebound to an internal
    /// address is refused; link-local/metadata addresses are
    /// refused either way unless listed literally.
    #[serde(default)]
    pub allow_private_hosts: bool,
}

fn yes() -> bool {
    true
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
            send_get_only: false,
            send_localhost_any_port: true,
            allow_private_hosts: false,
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
/// audit log and for results that echo arguments. Three shapes:
/// a credential-named field (`"bearer_token": "…"`), a key/value
/// row whose key names a credential (`{"key": "Authorization",
/// "value": "…"}` — the shape headers and params travel in), and
/// credential shapes inside free-text strings (a Git diff, a curl
/// command, a JSON body) via
/// [`nyawit_core::secrets::mask_secret_text`]. `{{variable}}`
/// references stay visible: they name where a secret is kept.
pub fn mask_secrets(value: &Value) -> Value {
    use nyawit_core::secrets::{SECRET_MASK, is_credential_name, mask_secret_text};
    match value {
        Value::Object(map) => {
            let row_is_credential = ["key", "name"].iter().any(|field| {
                map.get(*field)
                    .and_then(Value::as_str)
                    .is_some_and(is_credential_name)
            });
            Value::Object(
                map.iter()
                    .map(|(key, item)| {
                        let sensitive = sensitive_key(key)
                            || (row_is_credential && key.eq_ignore_ascii_case("value"));
                        let item = if sensitive && item.is_string() {
                            let text = item.as_str().unwrap_or_default();
                            if text.is_empty() || is_reference(text) {
                                item.clone()
                            } else {
                                Value::String(SECRET_MASK.to_owned())
                            }
                        } else {
                            mask_secrets(item)
                        };
                        (key.clone(), item)
                    })
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(mask_secrets).collect()),
        Value::String(text) => Value::String(mask_secret_text(text)),
        other => other.clone(),
    }
}

/// Whether a JSON field name holds a credential by name. Wider
/// than [`nyawit_core::secrets::is_credential_name`] (which judges
/// header/param names by their last word): field names like
/// `bearer_token`, `oauth_client_secret` and `private_key` count.
fn sensitive_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    [
        "token",
        "password",
        "passwd",
        "secret",
        "authorization",
        "api_key",
        "apikey",
        "cookie",
        "credential",
        "private_key",
        "access_key",
    ]
    .iter()
    .any(|word| lowered.contains(word))
        || lowered == "auth"
        || lowered.ends_with("_auth")
        || lowered.ends_with("-auth")
}

/// A `{{variable}}` reference, optionally behind an auth scheme:
/// it names where a secret is kept, so it is not masked.
fn is_reference(text: &str) -> bool {
    let text = text.trim();
    let text = ["Bearer ", "Basic ", "bearer ", "basic "]
        .iter()
        .find_map(|scheme| text.strip_prefix(scheme))
        .unwrap_or(text)
        .trim_start();
    text.starts_with("{{") && text.ends_with("}}")
}

/// Largest the audit log grows before it rotates: the current
/// file plus one rotated generation bound retention at about
/// twice this, however long the app runs.
pub const AUDIT_MAX_BYTES: u64 = 1024 * 1024;
const AUDIT_ROTATED_FILE: &str = "mcp-audit.jsonl.1";
const AUDIT_LOCK_FILE: &str = "mcp-audit.jsonl.lock";

/// Appends one audit line, masked. Best-effort: a failed audit
/// write never blocks the human's own work, but the agent's call
/// still ran only after its permission checks.
///
/// Appends are serialized with an inter-process file lock (the
/// GUI's server and a headless stdio session share this file, and
/// interleaved half-lines would corrupt the JSONL), the file is
/// owner-only on Unix, and at [`AUDIT_MAX_BYTES`] it rotates to
/// `mcp-audit.jsonl.1`, replacing the previous generation.
pub fn audit(dir: &Path, entry: &Value) {
    audit_capped(dir, entry, AUDIT_MAX_BYTES);
}

fn audit_capped(dir: &Path, entry: &Value, max_bytes: u64) {
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    // The lock file is separate from the log so rotation (a
    // rename) never swaps the file other processes are locking.
    let _lock = open_private_append(&dir.join(AUDIT_LOCK_FILE)).inspect(|file| {
        let _ = file.lock();
    });
    let path = dir.join(AUDIT_FILE);
    if max_bytes > 0 && fs::metadata(&path).is_ok_and(|meta| meta.len() >= max_bytes) {
        let _ = fs::rename(&path, dir.join(AUDIT_ROTATED_FILE));
    }
    if let Some(mut file) = open_private_append(&path) {
        let line = format!("{}\n", mask_secrets(entry));
        let _ = file.write_all(line.as_bytes());
    }
}

/// Opens `path` for appending, owner-only on Unix from creation.
fn open_private_append(path: &Path) -> Option<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path).ok()
}

/// The last `limit` audit entries, newest last, for the MCP menu.
/// Reads only the tail of the file (growing the window until it
/// holds `limit` entries), never the whole log.
pub fn audit_tail(dir: &Path, limit: usize) -> Vec<Value> {
    if limit == 0 {
        return Vec::new();
    }
    let current = audit_tail_file(&dir.join(AUDIT_FILE), limit);
    if current.len() >= limit {
        return current;
    }
    // Just after a rotation the current file holds only the newest
    // entry or two; the menu still shows the last `limit`, so the
    // rotated generation supplies the rest.
    let mut entries = audit_tail_file(&dir.join(AUDIT_ROTATED_FILE), limit - current.len());
    entries.extend(current);
    entries
}

fn audit_tail_file(path: &Path, limit: usize) -> Vec<Value> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    if limit == 0 {
        return Vec::new();
    }
    let Ok(mut file) = fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(len) = file.metadata().map(|meta| meta.len()) else {
        return Vec::new();
    };
    let mut window: u64 = 64 * 1024;
    loop {
        let start = len.saturating_sub(window);
        if file.seek(SeekFrom::Start(start)).is_err() {
            return Vec::new();
        }
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&bytes);
        // A window that starts mid-file starts mid-line: that
        // first partial line is not an entry.
        let body = if start > 0 {
            text.split_once('\n').map_or("", |(_, rest)| rest)
        } else {
            &text
        };
        let entries: Vec<Value> = body
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        if entries.len() >= limit || start == 0 {
            return entries[entries.len().saturating_sub(limit)..].to_vec();
        }
        window = window.saturating_mul(4);
    }
}

/// Whether one path component names a `.git` directory, in any
/// spelling a filesystem might fold onto it: case-insensitively
/// (macOS/Windows), with the trailing dots/spaces Windows strips,
/// or with an NTFS stream suffix (`.git:…`).
fn is_git_component(component: &std::ffi::OsStr) -> bool {
    let name = component.to_string_lossy().to_ascii_lowercase();
    let name = name.trim_end_matches(['.', ' ']);
    name == ".git" || name.starts_with(".git:")
}

/// Validates an agent-supplied relative path stays inside `root`:
/// no absolute paths, no `..`, no `.git` component (a write there
/// is a Git hook the human's next commit would run; a read there
/// is the remote URL and its token), and an existing target (or
/// its nearest existing ancestor) must canonicalize inside the
/// canonical root and outside any `.git` under it, so a symlink
/// cannot smuggle the agent out of the collection or into its
/// repository internals.
pub fn confined(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if relative.trim().is_empty() || rel.is_absolute() {
        return Err(format!(
            "path '{relative}' is not a relative path inside the collection"
        ));
    }
    for component in rel.components() {
        match component {
            Component::Normal(part) if !is_git_component(part) => {}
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
            let inside = canonical.strip_prefix(&canonical_root).is_ok_and(|inside| {
                !inside
                    .components()
                    .any(|c| matches!(c, Component::Normal(part) if is_git_component(part)))
            });
            if !inside {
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

/// Whether `relative` (already confined) names a file the
/// collection itself is made of: the manifest, an environment, a
/// folder/collection marker, or any YAML/BRU request file. Free
/// output (docs, a runner report, an export) must never overwrite
/// or mint one of those — that is the structured tools' job, with
/// their credential checks.
pub(crate) fn is_managed_output(relative: &Path) -> bool {
    let mut components = relative.components();
    let first = components.next();
    if matches!(first, Some(Component::Normal(part))
        if part.to_string_lossy().eq_ignore_ascii_case("environments"))
        && components.next().is_some()
    {
        return true;
    }
    let Some(name) = relative
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
    else {
        return true;
    };
    if matches!(
        name.as_str(),
        "opencollection.yml"
            | "opencollection.yaml"
            | "bruno.json"
            | "folder.yml"
            | "folder.yaml"
            | "folder.bru"
            | "collection.bru"
    ) {
        return true;
    }
    relative.extension().is_some_and(|ext| {
        ["yml", "yaml", "bru"]
            .iter()
            .any(|managed| ext.to_string_lossy().eq_ignore_ascii_case(managed))
    })
}

/// Writes `text` to `relative` inside `root` (docs, runner report
/// and export output), refusing any path that leaves the
/// collection, enters `.git`, or names a managed collection file
/// (manifest, environment, YAML/BRU request). The confinement is
/// checked again after the parent folders are created, and the
/// managed check runs on the path as it resolves through any
/// symlink parent too, so a link named innocently cannot redirect
/// the write onto `environments/…` or a request file. (A swap
/// between that last check and the write itself would need
/// another local actor racing the agent; the agent has no tool
/// that creates symlinks.)
pub(crate) fn write_confined(root: &Path, relative: &str, text: &str) -> Result<(), String> {
    let refuse_managed = |path: &Path| -> Result<(), String> {
        if is_managed_output(path) {
            Err(format!(
                "'{relative}' is part of the collection itself; write output to a new file instead"
            ))
        } else {
            Ok(())
        }
    };
    refuse_managed(Path::new(relative))?;
    let target = confined(root, relative)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("cannot create output folder: {e}"))?;
    }
    let target = confined(root, relative)?;
    // The path as it truly lands, symlink parents resolved.
    if let (Ok(canonical_root), Some(parent), Some(name)) = (
        fs::canonicalize(root),
        target.parent().and_then(|p| fs::canonicalize(p).ok()),
        target.file_name(),
    ) && let Ok(inside) = parent.strip_prefix(&canonical_root)
    {
        refuse_managed(&inside.join(name))?;
    }
    fs::write(&target, text).map_err(|e| format!("cannot write output: {e}"))
}

/// Refuses a collection tree containing a symlink that points
/// outside the collection. A cloned repository can carry such a
/// link; without this, an agent edit inside the linked folder
/// would read and write files the human never checked. Symlinks
/// that stay inside the collection are fine.
#[allow(clippy::items_after_statements)]
pub(crate) fn ensure_no_escaping_symlinks(root: &Path) -> Result<(), String> {
    let canonical_root =
        fs::canonicalize(root).map_err(|e| format!("collection folder cannot be opened: {e}"))?;
    fn walk(dir: &Path, canonical_root: &Path, depth: usize) -> Result<(), String> {
        // A symlink loop inside the collection must not hang the
        // check; real collection trees are nowhere near this deep.
        if depth > 32 {
            return Ok(());
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return Ok(());
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                // Resolve the link target lexically as well as by
                // canonicalizing: a dangling link to outside does
                // not canonicalize, but a write through it would
                // still create the outside file.
                let lexical = fs::read_link(&path).ok().map(|target| {
                    let joined = if target.is_absolute() {
                        target
                    } else {
                        path.parent()
                            .map_or(target.clone(), |parent| parent.join(&target))
                    };
                    let mut normalized = PathBuf::new();
                    for component in joined.components() {
                        match component {
                            Component::ParentDir => {
                                normalized.pop();
                            }
                            Component::CurDir => {}
                            other => normalized.push(other.as_os_str()),
                        }
                    }
                    normalized
                });
                let escapes = match fs::canonicalize(&path) {
                    Ok(target) => !target.starts_with(canonical_root),
                    Err(_) => lexical
                        .as_deref()
                        .is_some_and(|target| !target.starts_with(canonical_root)),
                };
                if escapes {
                    return Err(format!(
                        "the collection contains a link ({}) pointing outside it; \
                         AI access is refused until the user removes it",
                        path.file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                    ));
                }
            } else if kind.is_dir() {
                // The collection reader never enters these, and
                // `.git` can be huge; the agent cannot reach them
                // through a tool either.
                let name = entry.file_name();
                if !matches!(name.to_str(), Some(".git" | ".nyawit" | "node_modules")) {
                    walk(&path, canonical_root, depth + 1)?;
                }
            }
        }
        Ok(())
    }
    walk(&canonical_root, &canonical_root, 0)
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
        if let Some(def) = tools().into_iter().find(|def| def.name == tool) {
            validate::validate_args(tool, &def.input_schema, args)?;
        }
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
        // Every argument is checked against the tool's own schema
        // before anything runs: a typo'd field or malformed row is
        // refused by name instead of silently dropped.
        validate::validate_args(tool, &def.input_schema, args)?;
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
                        "send_get_only": c.permissions.send_get_only,
                        "send_localhost_any_port": c.permissions.send_localhost_any_port,
                        "allow_private_hosts": c.permissions.allow_private_hosts,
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
        // Mutations serialize across MCP sessions (the GUI server's
        // threads and a headless bridge share the folder): two
        // agents editing one collection cannot lose each other's
        // writes. The GUI itself does not take this lock — a human
        // saving in the window at the same instant can still race,
        // which the docs state plainly.
        let _lock = if matches!(def.group, Group::Write | Group::Delete) {
            Some(collection_lock(&self.dir, &allowed.handle)?)
        } else {
            None
        };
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

/// One `allowed_hosts` entry, parsed: a bare host, `host:port`, or
/// `scheme://host:port`. `None` scheme/port means "any".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowedHost {
    pub scheme: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

/// Parses one allowed-host entry; `None` when it names no host.
pub fn parse_allowed_host(entry: &str) -> Option<AllowedHost> {
    let entry = entry.trim();
    if entry.is_empty() {
        return None;
    }
    let (scheme, rest) = match entry.split_once("://") {
        Some((scheme, rest)) => (Some(scheme.trim().to_ascii_lowercase()), rest),
        None => (None, entry),
    };
    let rest = rest.split(['/', '?', '#']).next().unwrap_or("");
    let rest = rest.rsplit('@').next().unwrap_or("");
    let (host, port) = if let Some(bracketed) = rest.strip_prefix('[') {
        let (host, tail) = bracketed.split_once(']')?;
        let port = tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
        (format!("[{}]", host.to_ascii_lowercase()), port)
    } else if let Some((host, port)) = rest.rsplit_once(':')
        && let Ok(port) = port.parse::<u16>()
    {
        (host.to_ascii_lowercase(), Some(port))
    } else {
        (rest.to_ascii_lowercase(), None)
    };
    if host.is_empty() {
        return None;
    }
    // A scheme with no port means that scheme's default port, so
    // `https://api.example.com` does not also approve :8443.
    let port = port.or(match scheme.as_deref() {
        Some("http" | "ws") => Some(80),
        Some("https" | "wss") => Some(443),
        _ => None,
    });
    Some(AllowedHost { scheme, host, port })
}

fn is_localhost(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

/// Whether sending to `scheme://host:port` is approved for this
/// collection. Localhost on any port is allowed while
/// `send_localhost_any_port` is on (the historical default); with
/// it off, localhost needs an entry like every other host. A bare
/// host entry approves any scheme/port (legacy), `host:port` that
/// port, and `scheme://host:port` exactly that origin.
pub fn origin_allowed(permissions: &Permissions, scheme: &str, host: &str, port: u16) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let scheme = scheme.trim().to_ascii_lowercase();
    if is_localhost(&host) && permissions.send_localhost_any_port {
        return true;
    }
    permissions.allowed_hosts.iter().any(|entry| {
        parse_allowed_host(entry).is_some_and(|allowed| {
            allowed.host == host
                && allowed.scheme.as_deref().is_none_or(|s| s == scheme)
                && allowed.port.is_none_or(|p| p == port)
        })
    })
}

/// Whether sending to `host` (any scheme/port) is approved: kept
/// for callers that only know the host.
pub fn host_allowed(permissions: &Permissions, host: &str) -> bool {
    let host = host.trim().to_ascii_lowercase();
    if is_localhost(&host) && permissions.send_localhost_any_port {
        return true;
    }
    permissions
        .allowed_hosts
        .iter()
        .any(|entry| parse_allowed_host(entry).is_some_and(|allowed| allowed.host == host))
}

/// The "AI builds the frontend" preset (onboarding): read and write
/// the collection, send to localhost (the dev backend), no delete,
/// no UI. The human still ticks the collection and can tighten
/// every part afterwards.
pub fn frontend_preset() -> Permissions {
    Permissions {
        read: true,
        write: true,
        delete: false,
        send: true,
        ui: false,
        read_only: false,
        allowed_hosts: Vec::new(),
        send_get_only: false,
        send_localhost_any_port: true,
        allow_private_hosts: false,
    }
}

/// The MCP configuration text for one agent, ready to paste.
/// `agent` is `claude-code`, `claude-desktop`, `cursor`, `vscode`,
/// `opencode`, or anything else for the generic `mcpServers` shape.
/// With `stdio_exe` the configuration launches the `nyawit-cli mcp`
/// bridge (no token or port inside, so it survives app restarts);
/// without it, it points at the open app's HTTP server with the
/// bearer token.
pub fn agent_config(agent: &str, server_url: &str, token: &str, stdio_exe: Option<&str>) -> String {
    let server = match stdio_exe {
        Some(exe) => json!({"command": exe, "args": ["mcp"]}),
        None => json!({
            "type": "http",
            "url": server_url,
            "headers": {"Authorization": format!("Bearer {token}")},
        }),
    };
    let document = match agent {
        // VS Code names the map `servers`, OpenCode `mcp` with a
        // `type: "local"` command array for stdio.
        "vscode" => json!({"servers": {"nyawit-api": server}}),
        "opencode" => match stdio_exe {
            Some(exe) => json!({"mcp": {"nyawit-api": {
                "type": "local", "command": [exe, "mcp"], "enabled": true,
            }}}),
            None => json!({"mcp": {"nyawit-api": {
                "type": "remote", "url": server_url, "enabled": true,
                "headers": {"Authorization": format!("Bearer {token}")},
            }}}),
        },
        _ => json!({"mcpServers": {"nyawit-api": server}}),
    };
    serde_json::to_string_pretty(&document).unwrap_or_default()
}

/// The inter-process lock serializing MCP mutations of one
/// collection. The lock file lives in app data, never in the
/// collection folder, so it cannot be committed.
fn collection_lock(dir: &Path, handle: &str) -> Result<fs::File, String> {
    let locks = dir.join("mcp-locks");
    fs::create_dir_all(&locks).map_err(|e| format!("cannot create the MCP lock folder: {e}"))?;
    let safe: String = handle
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    // Read+write, not append: Windows LockFileEx refuses a handle
    // opened with only FILE_APPEND_DATA (access denied).
    let mut options = fs::OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options
        .open(locks.join(format!("{safe}.lock")))
        .map_err(|e| format!("cannot open the MCP collection lock: {e}"))?;
    file.lock()
        .map_err(|e| format!("cannot lock the collection for this edit: {e}"))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nyawit-commands-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn mask_secrets_covers_rows_fields_and_free_text() {
        let masked = mask_secrets(&json!({
            "bearer_token": "sk-live-123",
            "reference": "{{token}}",
            "headers": [
                {"key": "Authorization", "value": "Bearer abc12345"},
                {"key": "Cookie", "value": "sid=s3ssion"},
                {"key": "Content-Type", "value": "application/json"},
            ],
            "params": [{"key": "api_key", "value": "k1-live"}],
            "url": "https://me:hunter2@x.io/a?api_key=k1-live&page=2",
            "body": "{\"password\": \"hunter2\"}",
            "diff": "+      token: t0k-live\n+      name: Authorization\n+        value: Bearer abc12345",
        }));
        let text = masked.to_string();
        for secret in [
            "sk-live-123",
            "abc12345",
            "s3ssion",
            "k1-live",
            "hunter2",
            "t0k-live",
        ] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
        assert!(text.contains("{{token}}"), "reference kept: {text}");
        assert!(text.contains("application/json"), "{text}");
        assert!(text.contains("page=2"), "{text}");
    }

    #[test]
    fn confined_and_write_confined_refuse_git_and_managed_files() {
        let dir = temp_dir("confined");
        fs::create_dir_all(dir.join(".git/hooks")).unwrap();
        fs::create_dir_all(dir.join("environments")).unwrap();
        for evil in [
            ".git/hooks/pre-commit",
            ".GIT/config",
            "sub/.git/hooks/pre-commit",
            ".git",
        ] {
            assert!(confined(&dir, evil).is_err(), "confined allowed {evil}");
            assert!(
                write_confined(&dir, evil, "x").is_err(),
                "write_confined allowed {evil}"
            );
        }
        assert!(
            !dir.join(".git/hooks/pre-commit").exists(),
            "no hook was written"
        );
        for managed in [
            "opencollection.yml",
            "bruno.json",
            "environments/local.yml",
            "environments/local.json",
            "login.yml",
            "folder/login.yaml",
            "folder/folder.yml",
            "legacy.bru",
        ] {
            assert!(
                write_confined(&dir, managed, "x").is_err(),
                "write_confined allowed managed {managed}"
            );
        }
        // Ordinary output still lands.
        write_confined(&dir, "docs/index.html", "<p>hi</p>").unwrap();
        write_confined(&dir, "report.json", "{}").unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("docs/index.html")).unwrap(),
            "<p>hi</p>"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_parent_cannot_redirect_output_into_git_or_environments() {
        let dir = temp_dir("confined-link");
        fs::create_dir_all(dir.join(".git/hooks")).unwrap();
        fs::create_dir_all(dir.join("environments")).unwrap();
        std::os::unix::fs::symlink(dir.join(".git"), dir.join("innocent")).unwrap();
        std::os::unix::fs::symlink(dir.join("environments"), dir.join("also-innocent")).unwrap();
        assert!(write_confined(&dir, "innocent/hooks/pre-commit", "x").is_err());
        assert!(write_confined(&dir, "also-innocent/local.json", "x").is_err());
        assert!(!dir.join(".git/hooks/pre-commit").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn allowed_host_entries_can_pin_scheme_and_port() {
        let permissions = Permissions {
            allowed_hosts: vec![
                "https://api.example.com".to_owned(),
                "staging.example.com:8443".to_owned(),
                "legacy.example.com".to_owned(),
            ],
            ..Permissions::default()
        };
        assert!(origin_allowed(
            &permissions,
            "https",
            "api.example.com",
            443
        ));
        assert!(!origin_allowed(
            &permissions,
            "http",
            "api.example.com",
            443
        ));
        assert!(!origin_allowed(
            &permissions,
            "https",
            "api.example.com",
            8443
        ));
        assert!(origin_allowed(
            &permissions,
            "http",
            "staging.example.com",
            8443
        ));
        assert!(!origin_allowed(
            &permissions,
            "http",
            "staging.example.com",
            80
        ));
        assert!(origin_allowed(
            &permissions,
            "http",
            "legacy.example.com",
            1234
        ));
        // Localhost any port by default; strict when switched off.
        assert!(origin_allowed(&permissions, "http", "localhost", 3000));
        let strict = Permissions {
            send_localhost_any_port: false,
            allowed_hosts: vec!["http://localhost:3000".to_owned()],
            ..Permissions::default()
        };
        assert!(origin_allowed(&strict, "http", "localhost", 3000));
        assert!(!origin_allowed(&strict, "http", "localhost", 3001));
        assert!(!origin_allowed(&strict, "https", "localhost", 3000));
    }

    #[test]
    fn frontend_preset_and_agent_configs() {
        let preset = frontend_preset();
        assert!(preset.read && preset.write && preset.send);
        assert!(!preset.delete && !preset.ui && !preset.read_only);
        let vscode = agent_config("vscode", "http://127.0.0.1:1/mcp", "tok", None);
        assert!(vscode.contains("\"servers\""), "{vscode}");
        let opencode = agent_config("opencode", "", "", Some("/bin/nyawit-cli"));
        assert!(opencode.contains("\"command\""), "{opencode}");
        assert!(!opencode.contains("tok"), "{opencode}");
        let claude = agent_config("claude-code", "http://127.0.0.1:1/mcp", "tok", None);
        assert!(
            claude.contains("mcpServers") && claude.contains("Bearer tok"),
            "{claude}"
        );
    }

    #[test]
    fn concurrent_audit_appends_never_interleave() {
        // The GUI server and a headless session append to the same
        // file; every line must stay one whole JSON object.
        let dir = temp_dir("audit-race");
        std::thread::scope(|scope| {
            for worker in 0..8 {
                let dir = &dir;
                scope.spawn(move || {
                    for index in 0..50 {
                        audit(dir, &json!({"worker": worker, "index": index}));
                    }
                });
            }
        });
        let text = fs::read_to_string(dir.join(AUDIT_FILE)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 400, "audit lines lost or merged");
        for line in lines {
            let entry: Value = serde_json::from_str(line).unwrap();
            assert!(entry.get("worker").is_some(), "torn line: {line}");
        }
        assert_eq!(audit_tail(&dir, 5).len(), 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_log_rotates_and_tail_reads_the_newest() {
        let dir = temp_dir("audit-rotate");
        for index in 0..20 {
            audit_capped(&dir, &json!({"index": index, "pad": "x".repeat(64)}), 512);
        }
        let current = fs::metadata(dir.join(AUDIT_FILE)).unwrap().len();
        assert!(current < 1024, "current log unbounded: {current}");
        assert!(
            dir.join(AUDIT_ROTATED_FILE).exists(),
            "no rotated generation"
        );
        let tail = audit_tail(&dir, 3);
        assert_eq!(tail.len(), 3);
        assert_eq!(tail[2]["index"], 19, "newest entry last");
        let _ = fs::remove_dir_all(&dir);
    }
}
