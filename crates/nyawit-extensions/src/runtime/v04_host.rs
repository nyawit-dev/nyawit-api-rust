// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//! WebAssembly Component Model host runtime for `api-version = "0.4.x"`
//! extensions (`wit/since_v0.4.0/nyawit.wit`).
//!
//! Adds structured [`V04SurfaceContext`] (safe non-secret host snapshot) and
//! bounded, validated [`UiAction`] lists returned from `run-action`,
//! `render-surface`, and `handle-ui-event`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

use crate::audit::record_audit;
use crate::component_host::{
    UiDirection, UiEvent, UiNode, UiTree, is_wasm_component, read_extension_wasm, validate_ui_tree,
};
use crate::error::{ExtensionError, Result};
use crate::host::{DEFAULT_FUEL, MAX_MODULE_BYTES, Variables, redact_collection_json};
use crate::host_budget::{DeadlineWatchdog, HostCallBudget, HostCallKind, RUN_ACTION_DEADLINE};
use crate::http_allowlist::{
    HttpAllowlist, MAX_HTTP_REQUEST_BODY_BYTES, MAX_HTTP_RESPONSE_BODY_BYTES,
    sanitize_outbound_headers, validate_http_method,
};
use crate::manifest::{ApiContract, SUPPORTED_API_VERSIONS_LABEL, ViewPlacement};
use crate::permission::Permission;
use crate::storage::ExtensionStorage;

/// Maximum `run-action` action name length in bytes.
pub const MAX_V04_ACTION_BYTES: usize = 1024;
/// Maximum `run-action` payload / result / collection JSON length in bytes.
pub const MAX_V04_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;

/// Optional callback invoked after [`HttpAllowlist::validate_url`] approves an
/// outbound HTTPS request from a v0.4 guest.
pub type OutboundHttpHandler = Arc<
    dyn Fn(
            &str,
            &str,
            &[(String, String)],
            Option<&str>,
        ) -> std::result::Result<(u16, Vec<(String, String)>, String), String>
        + Send
        + Sync,
>;

const MAX_V04_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const MAX_V04_LOG_BYTES: usize = 4 * 1024;
/// Maximum declarative actions a single v0.4 guest call may emit.
pub const MAX_UI_ACTIONS: usize = 32;
/// Maximum byte length of a single action text payload (notify/copy/url/setting).
pub const MAX_UI_ACTION_TEXT_BYTES: usize = 8 * 1024;

mod v04_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.4.0",
        world: "v04-extension",
    });
}

/// Safe, non-secret snapshot of the host surface handed to v0.4 guest calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V04SurfaceContext {
    pub surface: String,
    pub active_workspace: Option<String>,
    pub active_request_id: Option<String>,
    pub safe_mode: bool,
}

impl Default for V04SurfaceContext {
    fn default() -> Self {
        Self {
            surface: "command".to_owned(),
            active_workspace: None,
            active_request_id: None,
            safe_mode: false,
        }
    }
}

/// Validated declarative action requested by a v0.4 guest and executed by the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    Notify(String),
    OpenView { view_id: String, location: String },
    CloseView(String),
    RefreshView(String),
    SetSetting { key: String, value: String },
    OpenUrl(String),
    CopyText(String),
}

/// Validate a batch of guest-emitted [`UiAction`]s: bounds count/text lengths,
/// ensures view placements are known, and restricts `OpenUrl` to `https://`.
pub fn validate_ui_actions(actions: &[UiAction]) -> Result<()> {
    if actions.len() > MAX_UI_ACTIONS {
        return Err(ExtensionError::InvalidCatalog(format!(
            "v0.4 extension returned more than {MAX_UI_ACTIONS} actions"
        )));
    }
    let check_len = |s: &str, field: &str| -> Result<()> {
        if s.len() > MAX_UI_ACTION_TEXT_BYTES {
            return Err(ExtensionError::InvalidCatalog(format!(
                "v0.4 action {field} exceeds {MAX_UI_ACTION_TEXT_BYTES} bytes"
            )));
        }
        Ok(())
    };
    for action in actions {
        match action {
            UiAction::Notify(msg) => check_len(msg, "notify")?,
            UiAction::OpenView { view_id, location } => {
                check_len(view_id, "open-view.view_id")?;
                if view_id.trim().is_empty() {
                    return Err(ExtensionError::InvalidCatalog(
                        "v0.4 open-view requires a non-empty view_id".to_owned(),
                    ));
                }
                if ViewPlacement::parse(location).is_none() {
                    return Err(ExtensionError::InvalidCatalog(format!(
                        "v0.4 open-view uses unknown location {location:?}"
                    )));
                }
            }
            UiAction::CloseView(view_id) | UiAction::RefreshView(view_id) => {
                check_len(view_id, "view_id")?;
                if view_id.trim().is_empty() {
                    return Err(ExtensionError::InvalidCatalog(
                        "v0.4 view action requires a non-empty view_id".to_owned(),
                    ));
                }
            }
            UiAction::SetSetting { key, value } => {
                check_len(key, "set-setting.key")?;
                check_len(value, "set-setting.value")?;
                if key.trim().is_empty() {
                    return Err(ExtensionError::InvalidCatalog(
                        "v0.4 set-setting requires a non-empty key".to_owned(),
                    ));
                }
            }
            UiAction::OpenUrl(url) => {
                check_len(url, "open-url")?;
                if !url.starts_with("https://") {
                    return Err(ExtensionError::InvalidCatalog(format!(
                        "v0.4 open-url only allows https:// URLs (got {url:?})"
                    )));
                }
            }
            UiAction::CopyText(text) => check_len(text, "copy-text")?,
        }
    }
    Ok(())
}

/// Runtime policy & isolated backing stores supplied to a v0.4 extension call.
#[derive(Clone)]
pub struct V04HostContext {
    pub extension_id: String,
    pub granted_permissions: Vec<Permission>,
    pub variables: Variables,
    pub storage_root: Option<std::path::PathBuf>,
    pub http_allowlist: HttpAllowlist,
    pub http_handler: Option<OutboundHttpHandler>,
    pub collections: Arc<Mutex<BTreeMap<String, String>>>,
    pub allowed_collections: Vec<String>,
    pub surface_context: V04SurfaceContext,
}

impl V04HostContext {
    pub fn new(extension_id: impl Into<String>, granted_permissions: Vec<Permission>) -> Self {
        Self {
            extension_id: extension_id.into(),
            granted_permissions,
            variables: Variables::new(),
            storage_root: None,
            http_allowlist: HttpAllowlist::default(),
            http_handler: None,
            collections: Arc::new(Mutex::new(BTreeMap::new())),
            allowed_collections: Vec::new(),
            surface_context: V04SurfaceContext::default(),
        }
    }

    fn has(&self, permission: Permission) -> bool {
        self.granted_permissions.contains(&permission)
    }
}

struct V04State {
    limits: StoreLimits,
    ctx: V04HostContext,
    storage: Option<ExtensionStorage>,
    logs: Vec<(String, String)>,
    budget: HostCallBudget,
}

impl v04_bindings::nyawit::extensions::host::Host for V04State {
    fn get_variable(&mut self, name: String) -> Option<String> {
        if self
            .budget
            .charge(HostCallKind::Variable, name.len())
            .is_err()
            || !self.ctx.has(Permission::VariablesRead)
            || name.is_empty()
            || name.len() > 1024
        {
            return None;
        }
        self.ctx.variables.get_non_secret(&name).map(str::to_owned)
    }

    fn log(
        &mut self,
        level: v04_bindings::nyawit::extensions::host::LogLevel,
        message: String,
    ) {
        use v04_bindings::nyawit::extensions::host::LogLevel;
        if self
            .budget
            .charge(HostCallKind::Log, message.len())
            .is_err()
        {
            return;
        }
        let label = match level {
            LogLevel::Trace => "trace",
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
        };
        let clipped: String = message.chars().take(MAX_V04_LOG_BYTES).collect();
        if self.logs.len() < 64 {
            self.logs
                .push((format!("{}:{label}", self.ctx.extension_id), clipped));
        }
    }

    fn storage_get(&mut self, key: String) -> Option<String> {
        if self
            .budget
            .charge(HostCallKind::Storage, key.len())
            .is_err()
        {
            return None;
        }
        self.storage.as_ref()?.get(&key).map(str::to_owned)
    }

    fn storage_set(&mut self, key: String, value: String) -> std::result::Result<(), String> {
        self.budget
            .charge(HostCallKind::Storage, key.len().saturating_add(value.len()))?;
        let storage = self
            .storage
            .as_mut()
            .ok_or_else(|| "extension storage is not configured".to_owned())?;
        storage.set(key, value).map_err(|e| e.to_string())
    }

    fn storage_delete(&mut self, key: String) -> std::result::Result<bool, String> {
        self.budget.charge(HostCallKind::Storage, key.len())?;
        let storage = self
            .storage
            .as_mut()
            .ok_or_else(|| "extension storage is not configured".to_owned())?;
        storage.delete(&key).map_err(|e| e.to_string())
    }

    fn http_request(
        &mut self,
        req: v04_bindings::nyawit::extensions::host::OutboundRequest,
    ) -> std::result::Result<v04_bindings::nyawit::extensions::host::OutboundResponse, String> {
        let req_bytes = req
            .url
            .len()
            .saturating_add(req.body.as_ref().map_or(0, String::len))
            .saturating_add(
                req.headers
                    .iter()
                    .map(|(k, v)| k.len() + v.len())
                    .sum::<usize>(),
            );
        self.budget.charge(HostCallKind::Http, req_bytes)?;
        if !self.ctx.has(Permission::Network) {
            return Err("missing `network` permission".to_owned());
        }
        let method = validate_http_method(&req.method).map_err(|e| e.to_string())?;
        if req
            .body
            .as_ref()
            .is_some_and(|b| b.len() > MAX_HTTP_REQUEST_BODY_BYTES)
        {
            return Err("request body exceeds host limit".to_owned());
        }
        self.ctx
            .http_allowlist
            .validate_url(&req.url)
            .map_err(|e| e.to_string())?;
        let headers = sanitize_outbound_headers(&req.headers, false).map_err(|e| e.to_string())?;
        let handler = self
            .ctx
            .http_handler
            .as_ref()
            .ok_or_else(|| "outbound HTTP handler is not configured".to_owned())?;
        let (status, resp_headers, body) =
            handler(&method, &req.url, &headers, req.body.as_deref())?;
        if body.len() > MAX_HTTP_RESPONSE_BODY_BYTES {
            return Err("response body exceeds host limit".to_owned());
        }
        Ok(v04_bindings::nyawit::extensions::host::OutboundResponse {
            status,
            headers: resp_headers,
            body,
        })
    }

    fn collection_get_json(&mut self, collection_id: String) -> std::result::Result<String, String> {
        self.budget
            .charge(HostCallKind::Collection, collection_id.len())?;
        if !self.ctx.has(Permission::CollectionsRead) {
            return Err("missing `collections.read` permission".to_owned());
        }
        if !self
            .ctx
            .allowed_collections
            .iter()
            .any(|id| id == &collection_id)
        {
            return Err(format!(
                "collection {collection_id:?} is not in extension scope"
            ));
        }
        let raw = self
            .ctx
            .collections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&collection_id)
            .cloned()
            .ok_or_else(|| format!("collection {collection_id:?} not found"))?;
        if raw.len() > MAX_V04_PAYLOAD_BYTES {
            return Err("collection JSON exceeds host limit".to_owned());
        }
        let redacted = redact_collection_json(&raw, &[])
            .map_err(|e| format!("collection redaction failed: {e}"))?;
        record_audit(&self.ctx.extension_id, "collection.read", &collection_id);
        Ok(redacted)
    }

    fn collection_put_json(
        &mut self,
        collection_id: String,
        json: String,
    ) -> std::result::Result<(), String> {
        self.budget.charge(
            HostCallKind::Collection,
            collection_id.len().saturating_add(json.len()),
        )?;
        if !self.ctx.has(Permission::CollectionsWrite) {
            return Err("missing `collections.write` permission".to_owned());
        }
        if !self
            .ctx
            .allowed_collections
            .iter()
            .any(|id| id == &collection_id)
        {
            return Err(format!(
                "collection {collection_id:?} is not in extension scope"
            ));
        }
        if json.len() > MAX_V04_PAYLOAD_BYTES {
            return Err("collection JSON exceeds host limit".to_owned());
        }
        serde_json::from_str::<serde_json::Value>(&json)
            .map_err(|e| format!("invalid collection JSON: {e}"))?;
        self.ctx
            .collections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(collection_id.clone(), json);
        record_audit(&self.ctx.extension_id, "collection.write", &collection_id);
        Ok(())
    }
}

/// Compiled `api-version = "0.4.x"` Component Model extension.
pub struct V04Extension {
    engine: Engine,
    pre: v04_bindings::V04ExtensionPre<V04State>,
}

impl V04Extension {
    pub fn from_component_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_MODULE_BYTES {
            return Err(ExtensionError::ModuleTooLarge {
                size: bytes.len(),
                limit: MAX_MODULE_BYTES,
            });
        }
        if !is_wasm_component(bytes) {
            return Err(ExtensionError::Guest(
                "expected WebAssembly Component binary for api-version 0.4.x".to_owned(),
            ));
        }
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config).map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let component = Component::from_binary(&engine, bytes)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&engine);
        v04_bindings::nyawit::extensions::host::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state: &mut V04State| state,
        )
        .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        // Validate that the component actually exports `v04-extension` at load
        // time so callers cleanly fall back to `ui-extension` otherwise.
        let instance_pre = linker
            .instantiate_pre(&component)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let pre = v04_bindings::V04ExtensionPre::new(instance_pre)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        Ok(Self { engine, pre })
    }

    fn make_store(&self, ctx: V04HostContext) -> Result<(Store<V04State>, DeadlineWatchdog)> {
        let storage = match &ctx.storage_root {
            Some(root) => Some(ExtensionStorage::open(root, &ctx.extension_id)?),
            None => None,
        };
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_V04_MEMORY_BYTES)
            .instances(8)
            .memories(2)
            .tables(8)
            .table_elements(10_000)
            .build();
        let mut store = Store::new(
            &self.engine,
            V04State {
                limits,
                ctx,
                storage,
                logs: Vec::new(),
                budget: HostCallBudget::new(RUN_ACTION_DEADLINE),
            },
        );
        store.limiter(|s| &mut s.limits);
        store.set_epoch_deadline(1);
        let watchdog = DeadlineWatchdog::start(self.engine.clone(), RUN_ACTION_DEADLINE);
        store
            .set_fuel(DEFAULT_FUEL)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        Ok((store, watchdog))
    }

    pub fn run_action(
        &self,
        action: &str,
        payload: &str,
        ctx: V04HostContext,
    ) -> Result<Vec<UiAction>> {
        if action.len() > MAX_V04_ACTION_BYTES || payload.len() > MAX_V04_PAYLOAD_BYTES {
            return Err(ExtensionError::InvalidCatalog(
                "v0.4 run-action input exceeds host limit".to_owned(),
            ));
        }
        let wit_ctx = to_wit_context(&ctx.surface_context);
        let (mut store, _watchdog) = self.make_store(ctx)?;
        let instance = self
            .pre
            .instantiate(&mut store)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let raw = instance
            .call_run_action(&mut store, action, payload, &wit_ctx)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?
            .map_err(ExtensionError::Guest)?;
        let actions: Vec<UiAction> = raw.into_iter().map(from_wit_action).collect();
        validate_ui_actions(&actions)?;
        Ok(actions)
    }

    pub fn render_surface(&self, view_id: &str, ctx: V04HostContext) -> Result<UiTree> {
        let wit_ctx = to_wit_context(&ctx.surface_context);
        let (mut store, _watchdog) = self.make_store(ctx)?;
        let instance = self
            .pre
            .instantiate(&mut store)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let wit_tree = instance
            .call_render_surface(&mut store, view_id, &wit_ctx)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?
            .map_err(ExtensionError::Guest)?;
        let tree = from_wit_tree(wit_tree);
        validate_ui_tree(&tree)?;
        Ok(tree)
    }

    pub fn handle_ui_event(
        &self,
        event: &UiEvent,
        ctx: V04HostContext,
    ) -> Result<Vec<UiAction>> {
        let wit_ctx = to_wit_context(&ctx.surface_context);
        let wit_event = v04_bindings::nyawit::extensions::host::UiEvent {
            view_id: event.view_id.clone(),
            action_id: event.action_id.clone(),
            payload: event.payload.clone(),
        };
        let (mut store, _watchdog) = self.make_store(ctx)?;
        let instance = self
            .pre
            .instantiate(&mut store)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let raw = instance
            .call_handle_ui_event(&mut store, &wit_event, &wit_ctx)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?
            .map_err(ExtensionError::Guest)?;
        let actions: Vec<UiAction> = raw.into_iter().map(from_wit_action).collect();
        validate_ui_actions(&actions)?;
        Ok(actions)
    }
}

/// Load a v0.4 component from `extensions_dir/<id>/` after verifying its
/// manifest, `api-version = "0.4.x"`, and granted permissions.
pub fn load_v04_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<V04Extension>> {
    let (manifest, bytes) = read_extension_wasm(extensions_dir, id)?;
    if manifest.api_contract() != Some(ApiContract::V0_4Component) {
        return Err(ExtensionError::UnsupportedApiVersion {
            found: manifest.api_version,
            supported: SUPPORTED_API_VERSIONS_LABEL,
        });
    }
    for permission in &manifest.permissions {
        if !granted.contains(permission) {
            return Err(ExtensionError::MissingGrant {
                id: id.to_owned(),
                permission: *permission,
            });
        }
    }
    Ok(Arc::new(V04Extension::from_component_bytes(&bytes)?))
}

fn to_wit_context(
    ctx: &V04SurfaceContext,
) -> v04_bindings::nyawit::extensions::host::HostContext {
    v04_bindings::nyawit::extensions::host::HostContext {
        surface: ctx.surface.clone(),
        active_workspace: ctx.active_workspace.clone(),
        active_request_id: ctx.active_request_id.clone(),
        safe_mode: ctx.safe_mode,
    }
}

fn from_wit_action(action: v04_bindings::nyawit::extensions::host::UiAction) -> UiAction {
    use v04_bindings::nyawit::extensions::host::UiAction as WitAction;
    match action {
        WitAction::Notify(msg) => UiAction::Notify(msg),
        WitAction::OpenView((view_id, location)) => UiAction::OpenView { view_id, location },
        WitAction::CloseView(view_id) => UiAction::CloseView(view_id),
        WitAction::RefreshView(view_id) => UiAction::RefreshView(view_id),
        WitAction::SetSetting((key, value)) => UiAction::SetSetting { key, value },
        WitAction::OpenUrl(url) => UiAction::OpenUrl(url),
        WitAction::CopyText(text) => UiAction::CopyText(text),
    }
}

fn from_wit_tree(tree: v04_bindings::nyawit::extensions::host::UiTree) -> UiTree {
    UiTree {
        root: tree.root,
        nodes: tree
            .nodes
            .into_iter()
            .map(|n| UiNode {
                kind: n.kind,
                text: n.text,
                action_id: n.action_id,
                direction: match n.direction {
                    v04_bindings::nyawit::extensions::host::UiDirection::Row => UiDirection::Row,
                    v04_bindings::nyawit::extensions::host::UiDirection::Column => {
                        UiDirection::Column
                    }
                },
                children: n.children,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ui_actions_and_blocks_unsafe_urls() {
        let ok = vec![
            UiAction::Notify("Ready".to_owned()),
            UiAction::OpenView {
                view_id: "main".to_owned(),
                location: "window".to_owned(),
            },
            UiAction::OpenUrl("https://example.com".to_owned()),
        ];
        validate_ui_actions(&ok).expect("valid actions pass");

        assert!(
            validate_ui_actions(&[UiAction::OpenUrl("http://evil.example".to_owned())]).is_err()
        );
        assert!(
            validate_ui_actions(&[UiAction::OpenUrl("file:///etc/passwd".to_owned())]).is_err()
        );
        assert!(
            validate_ui_actions(&[UiAction::OpenView {
                view_id: "x".to_owned(),
                location: "arbitrary-desktop".to_owned(),
            }])
            .is_err()
        );
        let too_many = vec![UiAction::Notify("x".to_owned()); MAX_UI_ACTIONS + 1];
        assert!(validate_ui_actions(&too_many).is_err());
    }
}
