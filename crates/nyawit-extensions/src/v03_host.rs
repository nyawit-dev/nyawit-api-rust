// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//! WebAssembly Component Model host runtime for `api-version = "0.3.x"`
//! extensions (`wit/since_v0.3.0/nyawit.wit`).
//!
//! Strictly additive alongside `0.1.x` (`crate::host`) and `0.2.x`
//! (`crate::component_host`). Binds:
//! - `host.get-variable` (non-secret variables only, gated by `variables.read`)
//! - `host.log` (routed into the global diagnostic ring buffer)
//! - `host.storage-get/set/delete` (isolated per-extension [`ExtensionStorage`])
//! - `host.http-request` (HTTPS-only allowlist via [`HttpAllowlist`], gated by
//!   `Permission::Network`, optional pluggable HTTP executor callback)
//! - `host.collection-get-json` / `host.collection-put-json` (gated by
//!   `Permission::CollectionsRead` / `Permission::CollectionsWrite`, recorded
//!   in [`crate::audit`]; the JSON handed to the guest is secret-redacted
//!   first, exactly like an `exporter` guest's input)
//!
//! The kind worlds of the same contract (auth, transform, exporter, …)
//! are dispatched by `crate::component_host`; this module is the
//! generic `run-action` world the application drives from extension
//! commands, with the user's domain allowlist and scoped collections
//! supplied explicitly per call.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

use crate::audit::record_audit;
use crate::component_host::{is_wasm_component, read_extension_wasm};
use crate::error::{ExtensionError, Result};
use crate::host::{DEFAULT_FUEL, MAX_MODULE_BYTES, Variables, redact_collection_json};
use crate::host_budget::{DeadlineWatchdog, HostCallBudget, HostCallKind, RUN_ACTION_DEADLINE};
use crate::http_allowlist::{
    HttpAllowlist, MAX_HTTP_REQUEST_BODY_BYTES, MAX_HTTP_RESPONSE_BODY_BYTES,
    sanitize_outbound_headers, validate_http_method,
};
use crate::manifest::{ApiContract, Manifest, SUPPORTED_API_VERSIONS_LABEL};
use crate::permission::Permission;
use crate::storage::ExtensionStorage;

const MAX_V03_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const MAX_V03_LOG_BYTES: usize = 4 * 1024;
/// Largest `run-action` action name accepted.
pub const MAX_V03_ACTION_BYTES: usize = 1024;
/// Largest `run-action` payload / result and scoped-collection JSON.
pub const MAX_V03_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;

mod v03_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "v03-extension",
    });
}

/// Optional callback invoked after [`HttpAllowlist::validate_url`] approves an
/// outbound HTTPS request from a v0.3 guest.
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

/// Runtime policy & isolated backing stores supplied to a v0.3 extension call.
#[derive(Clone)]
pub struct V03HostContext {
    pub extension_id: String,
    pub granted_permissions: Vec<Permission>,
    pub variables: Variables,
    pub storage_root: Option<PathBuf>,
    pub http_allowlist: HttpAllowlist,
    pub http_handler: Option<OutboundHttpHandler>,
    pub collections: Arc<Mutex<BTreeMap<String, String>>>,
    pub allowed_collections: Vec<String>,
}

impl V03HostContext {
    /// Minimal safe context with no network, no collections, and in-memory
    /// empty variables (storage disabled unless `storage_root` is set).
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
        }
    }

    fn has(&self, permission: Permission) -> bool {
        self.granted_permissions.contains(&permission)
    }
}

struct V03State {
    limits: StoreLimits,
    ctx: V03HostContext,
    storage: Option<ExtensionStorage>,
    logs: Vec<(String, String)>,
    budget: HostCallBudget,
}

impl v03_bindings::nyawit::extensions::host::Host for V03State {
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

    fn log(&mut self, level: v03_bindings::nyawit::extensions::host::LogLevel, message: String) {
        use v03_bindings::nyawit::extensions::host::LogLevel;
        let label = match level {
            LogLevel::Trace => "trace",
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
        };
        if self
            .budget
            .charge(HostCallKind::Log, message.len())
            .is_err()
        {
            return;
        }
        let truncated: String = message.chars().take(MAX_V03_LOG_BYTES).collect();
        if self.logs.len() < 64 {
            self.logs
                .push((format!("{}:{label}", self.ctx.extension_id), truncated));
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
            .charge(HostCallKind::Storage, key.len() + value.len())?;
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
        req: v03_bindings::nyawit::extensions::host::OutboundRequest,
    ) -> std::result::Result<v03_bindings::nyawit::extensions::host::OutboundResponse, String> {
        if !self.ctx.has(Permission::Network) {
            return Err("network permission is not granted".to_owned());
        }
        let method = validate_http_method(&req.method).map_err(|e| e.to_string())?;
        let body_len = req.body.as_deref().map_or(0, str::len);
        if body_len > MAX_HTTP_REQUEST_BODY_BYTES {
            return Err(format!(
                "request body is {body_len} bytes, over the {MAX_HTTP_REQUEST_BODY_BYTES} byte limit"
            ));
        }
        // Guest headers are filtered here, at the trust boundary, so
        // no handler implementation can forward framing/hop-by-hop
        // headers or an unbounded header block by accident. The
        // handler re-sanitises per redirect hop (stripping
        // credentials cross-host) and caps the streamed response.
        let headers = sanitize_outbound_headers(&req.headers, false).map_err(|e| e.to_string())?;
        self.budget
            .charge(HostCallKind::Http, req.url.len() + body_len)?;
        let host = self
            .ctx
            .http_allowlist
            .validate_url(&req.url)
            .map_err(|e| e.to_string())?;
        record_audit(
            &self.ctx.extension_id,
            "http.request",
            &format!("{method} {host}"),
        );
        let Some(handler) = &self.ctx.http_handler else {
            return Err("outbound HTTP handler is not configured".to_owned());
        };
        let (status, headers, body) = handler(&method, &req.url, &headers, req.body.as_deref())?;
        if body.len() > MAX_HTTP_RESPONSE_BODY_BYTES {
            return Err(format!(
                "response body is {} bytes, over the {MAX_HTTP_RESPONSE_BODY_BYTES} byte limit",
                body.len()
            ));
        }
        let headers = sanitize_outbound_headers(&headers, true).map_err(|e| e.to_string())?;
        Ok(v03_bindings::nyawit::extensions::host::OutboundResponse {
            status,
            headers,
            body,
        })
    }

    fn collection_get_json(
        &mut self,
        collection_id: String,
    ) -> std::result::Result<String, String> {
        self.budget
            .charge(HostCallKind::Collection, collection_id.len())?;
        if !self.ctx.has(Permission::CollectionsRead) {
            return Err("collections.read permission is not granted".to_owned());
        }
        if !self
            .ctx
            .allowed_collections
            .iter()
            .any(|id| id == &collection_id)
        {
            return Err(format!("collection {collection_id:?} is not in scope"));
        }
        let json = {
            let map = self
                .ctx
                .collections
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.get(&collection_id)
                .cloned()
                .ok_or_else(|| format!("collection {collection_id:?} not found"))?
        };
        // Scoped access is not secret access: the guest receives
        // the same redacted document an exporter guest gets, and
        // a stored document that is not valid collection JSON is
        // refused rather than handed over raw.
        redact_collection_json(&json, &[]).map_err(|e| e.to_string())
    }

    fn collection_put_json(
        &mut self,
        collection_id: String,
        json: String,
    ) -> std::result::Result<(), String> {
        self.budget.charge(HostCallKind::Collection, json.len())?;
        if !self.ctx.has(Permission::CollectionsWrite) {
            return Err("collections.write permission is not granted".to_owned());
        }
        if !self
            .ctx
            .allowed_collections
            .iter()
            .any(|id| id == &collection_id)
        {
            return Err(format!("collection {collection_id:?} is not in scope"));
        }
        if json.len() > MAX_V03_PAYLOAD_BYTES {
            return Err(format!(
                "collection JSON is {} bytes, over the {MAX_V03_PAYLOAD_BYTES} byte limit",
                json.len()
            ));
        }
        serde_json::from_str::<serde_json::Value>(&json)
            .map_err(|e| format!("collection JSON is not valid JSON: {e}"))?;
        let mut map = self
            .ctx
            .collections
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.insert(collection_id.clone(), json);
        record_audit(&self.ctx.extension_id, "collections.write", &collection_id);
        Ok(())
    }
}

/// A compiled WebAssembly Component Model `v0.3.x` extension
/// instance (the generic `run-action` world).
pub struct V03Extension {
    engine: Engine,
    component: Component,
    manifest: Option<Manifest>,
}

impl V03Extension {
    /// Compile a binary `v0.3.x` WebAssembly component
    /// (`\0asm\x0d\x00\x01\0`) without a manifest. Prefer
    /// [`V03Extension::from_manifest_and_component`] /
    /// [`load_v03_from_dir`], which also verify the manifest
    /// targets `0.3.x` and the user granted its permissions.
    pub fn from_component_bytes(wasm: &[u8]) -> Result<Self> {
        if wasm.len() > MAX_MODULE_BYTES {
            return Err(ExtensionError::Guest(format!(
                "component exceeds {MAX_MODULE_BYTES} byte limit"
            )));
        }
        if !is_wasm_component(wasm) {
            return Err(ExtensionError::Guest(
                "expected binary WebAssembly Component (0x00 'a' 's' 'm' 0x0d 0x00 0x01 0x00)"
                    .to_owned(),
            ));
        }
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config).map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let component =
            Component::new(&engine, wasm).map_err(|e| ExtensionError::Guest(e.to_string()))?;
        Ok(Self {
            engine,
            component,
            manifest: None,
        })
    }

    /// Load a `0.3.x` extension from its validated manifest,
    /// binary component bytes, and user-granted permissions: the
    /// manifest must target `api-version = "0.3.x"`, declare an
    /// `entry`, and every permission it declares must be granted.
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        manifest.validate()?;
        if manifest.api_contract() != Some(ApiContract::V0_3Component) {
            return Err(ExtensionError::UnsupportedApiVersion {
                found: manifest.api_version.clone(),
                supported: SUPPORTED_API_VERSIONS_LABEL,
            });
        }
        if manifest.entry.is_none() {
            return Err(ExtensionError::MissingEntry {
                id: manifest.id.clone(),
                kind: manifest.kind,
            });
        }
        for permission in &manifest.permissions {
            if !granted.contains(permission) {
                return Err(ExtensionError::MissingGrant {
                    id: manifest.id.clone(),
                    permission: *permission,
                });
            }
        }
        let mut extension = Self::from_component_bytes(wasm)?;
        extension.manifest = Some(manifest);
        Ok(extension)
    }

    /// The manifest this extension was loaded with, when loaded
    /// through [`V03Extension::from_manifest_and_component`].
    pub fn manifest(&self) -> Option<&Manifest> {
        self.manifest.as_ref()
    }

    /// Invoke the guest's `run-action(action, payload)` export under `ctx`.
    /// Action, payload and result are size-bounded; when this
    /// extension was loaded with a manifest, `ctx` must name the
    /// same extension and may not claim permissions beyond the
    /// manifest's declared (and granted) set.
    pub fn run_action(&self, action: &str, payload: &str, ctx: V03HostContext) -> Result<String> {
        if action.is_empty() || action.len() > MAX_V03_ACTION_BYTES {
            return Err(ExtensionError::Guest(format!(
                "run-action action is {} bytes, outside 1..={MAX_V03_ACTION_BYTES}",
                action.len()
            )));
        }
        if payload.len() > MAX_V03_PAYLOAD_BYTES {
            return Err(ExtensionError::Guest(format!(
                "run-action payload is {} bytes, over the {MAX_V03_PAYLOAD_BYTES} byte limit",
                payload.len()
            )));
        }
        if let Some(manifest) = &self.manifest {
            if ctx.extension_id != manifest.id {
                return Err(ExtensionError::Guest(format!(
                    "run-action context is for {:?}, not {:?}",
                    ctx.extension_id, manifest.id
                )));
            }
            for permission in &ctx.granted_permissions {
                if !manifest.permissions.contains(permission) {
                    return Err(ExtensionError::MissingGrant {
                        id: manifest.id.clone(),
                        permission: *permission,
                    });
                }
            }
        }
        let storage = match &ctx.storage_root {
            Some(root) => Some(ExtensionStorage::open(root, &ctx.extension_id)?),
            None => None,
        };
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_V03_MEMORY_BYTES)
            .instances(8)
            .memories(2)
            .tables(8)
            .table_elements(10_000)
            .build();
        let mut store = Store::new(
            &self.engine,
            V03State {
                limits,
                ctx,
                storage,
                logs: Vec::new(),
                budget: HostCallBudget::new(RUN_ACTION_DEADLINE),
            },
        );
        store.limiter(|s| &mut s.limits);
        store.set_epoch_deadline(1);
        let _watchdog = DeadlineWatchdog::start(self.engine.clone(), RUN_ACTION_DEADLINE);
        store
            .set_fuel(DEFAULT_FUEL)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&self.engine);
        v03_bindings::V03Extension::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let instance =
            v03_bindings::V03Extension::instantiate(&mut store, &self.component, &linker)
                .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let output = instance
            .call_run_action(&mut store, action, payload)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?
            .map_err(ExtensionError::Guest)?;
        if output.len() > MAX_V03_PAYLOAD_BYTES {
            return Err(ExtensionError::Guest(format!(
                "run-action result is {} bytes, over the {MAX_V03_PAYLOAD_BYTES} byte limit",
                output.len()
            )));
        }
        Ok(output)
    }
}

/// Load a validated `0.3.x` extension's `run-action` world from
/// `extensions_dir/<id>/` (symlink-refusing, like the kind
/// loaders), verifying the manifest targets `0.3.x` and the user
/// granted every permission it declares. The returned extension
/// carries its manifest; callers build a [`V03HostContext`] with
/// the user's allowlist/scoped collections and storage root
/// (`<extensions_dir>/../extension-storage`, the layout the kind
/// loaders use) per call.
pub fn load_v03_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<V03Extension>> {
    let (manifest, wasm) = read_extension_wasm(extensions_dir, id)?;
    let extension = V03Extension::from_manifest_and_component(manifest, &wasm, granted)?;
    Ok(Arc::new(extension))
}
