// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//! WebAssembly Component Model host for `api-version = "0.2.x"` and
//! `"0.3.x"` extensions, plus the versioned dispatcher
//! ([`VersionedAuthExtension`]) that selects the matching host/linker per
//! manifest `api-version` — the same pattern Zed uses across
//! `wit/since_v0.1.0`, `wit/since_v0.2.0`, and `wit/since_v0.3.0`.
//!
//! v0.3 (`wit/since_v0.3.0`) is a strict superset of v0.2: the same kind
//! worlds with the same exports, on a host interface that adds isolated
//! storage, allowlisted HTTP and scoped collections. Kind hooks here get
//! variables, logging and (when loaded from disk) storage; HTTP and
//! collection access fail closed in kind hooks because no user
//! allowlist/scope is supplied for those calls — they are live on the
//! `run-action` world in `crate::v03_host`, where the application passes
//! the user's allowlist and scoped collections explicitly.
//!
//! Security parity with the legacy core-WASM host (`crate::host`):
//! - binary WASM components only (`\0asm\x0d\x00\x01\x00` header verified);
//! - no WASI, no filesystem, no network access;
//! - only the two WIT host functions declared in `wit/since_v0.2.0/nyawit.wit`:
//!   `get-variable` (non-secret variables only, gated by `variables.read`) and
//!   `log` (diagnostic logging, capped per message);
//! - fuel budget ([`DEFAULT_FUEL`]), linear memory cap, and `MAX_MODULE_BYTES`;
//! - requests are redacted via [`redact_sign_request`] before entering the
//!   guest, and returned headers drop `{{redacted}}` and pass
//!   [`validate_sign_response`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

use crate::error::{ExtensionError, Result};
use crate::host::{
    AuthExtension, DEFAULT_FUEL, MAX_MODULE_BYTES, REDACTED, SignRequest, SignResponse, Variables,
    redact_body, redact_collection_json, redact_sign_request, validate_sign_response,
};
use crate::host_budget::{DeadlineWatchdog, HostCallBudget, HostCallKind, KIND_HOOK_DEADLINE};
use crate::manifest::{ApiContract, ExtensionKind, Manifest, SUPPORTED_API_VERSIONS_LABEL};
use crate::permission::Permission;
use crate::storage::ExtensionStorage;

/// Guest linear-memory cap for Component Model instances.
const MAX_COMPONENT_MEMORY_BYTES: usize = 64 * 1024 * 1024;
/// Maximum diagnostic log message length emitted by a guest.
const MAX_LOG_MESSAGE_BYTES: usize = 4 * 1024;
/// Maximum output returned by a `dynamic-variable` extension.
pub const MAX_DYNAMIC_VAR_BYTES: usize = 16 * 1024;
/// Maximum generated snippet returned by a `codegen` extension.
pub const MAX_CODEGEN_BYTES: usize = 1024 * 1024;
/// Maximum input/output size for `importer` / `exporter` extensions.
pub const MAX_IMPORT_EXPORT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum assertions returned by a `transform.validate` call.
pub const MAX_ASSERTIONS: usize = 256;
/// Maximum nodes allowed in a declarative UI tree.
pub const MAX_UI_NODES: usize = 256;
/// Maximum nesting depth allowed in a declarative UI tree.
pub const MAX_UI_DEPTH: usize = 16;
/// Maximum children one UI node may list.
pub const MAX_UI_CHILDREN: usize = 64;
/// Maximum text bytes on one UI node.
pub const MAX_UI_TEXT_BYTES: usize = 4 * 1024;
/// Maximum total text bytes across a whole UI tree.
pub const MAX_UI_TOTAL_TEXT_BYTES: usize = 64 * 1024;
/// Maximum action-id bytes on one UI node.
pub const MAX_UI_ACTION_BYTES: usize = 256;
/// WASM component binary preamble (`\0asm` + layer/version `0d 00 01 00`).
const COMPONENT_MAGIC: [u8; 8] = [0x00, b'a', b's', b'm', 0x0d, 0x00, 0x01, 0x00];
/// Core WASM module binary preamble (`\0asm` + version `01 00 00 00`).
const CORE_MODULE_MAGIC: [u8; 8] = [0x00, b'a', b's', b'm', 0x01, 0x00, 0x00, 0x00];

/// Whether `bytes` begins with the WebAssembly Component Model header.
pub fn is_wasm_component(bytes: &[u8]) -> bool {
    bytes.starts_with(&COMPONENT_MAGIC)
}

/// Whether `bytes` begins with the core WebAssembly module header.
pub fn is_core_wasm_module(bytes: &[u8]) -> bool {
    bytes.starts_with(&CORE_MODULE_MAGIC)
}

mod bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.2.0",
        world: "extension",
    });
}

mod dynvar_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.2.0",
        world: "dynamic-variable-extension",
    });
}

mod codegen_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.2.0",
        world: "codegen-extension",
    });
}

mod transform_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.2.0",
        world: "transform-extension",
    });
}

mod importer_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.2.0",
        world: "importer-extension",
    });
}

mod exporter_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.2.0",
        world: "exporter-extension",
    });
}

mod integration_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.2.0",
        world: "integration-extension",
    });
}

mod ui_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.2.0",
        world: "ui-extension",
    });
}

mod protocol_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.2.0",
        world: "protocol-extension",
    });
}

mod component_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.2.0",
        world: "component-extension",
    });
}

// The same kind worlds on the v0.3 contract (`wit/since_v0.3.0`):
// identical exports, superset host interface. The dispatcher macro
// below picks the module matching the manifest `api-version`.
mod v03_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "extension",
    });
}

mod v03_dynvar_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "dynamic-variable-extension",
    });
}

mod v03_codegen_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "codegen-extension",
    });
}

mod v03_transform_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "transform-extension",
    });
}

mod v03_importer_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "importer-extension",
    });
}

mod v03_exporter_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "exporter-extension",
    });
}

mod v03_integration_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "integration-extension",
    });
}

mod v03_ui_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "ui-extension",
    });
}

mod v03_protocol_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "protocol-extension",
    });
}

mod v03_component_bindings {
    wasmtime::component::bindgen!({
        path: "wit/since_v0.3.0",
        world: "component-extension",
    });
}

macro_rules! impl_wit_host {
    ($mod_name:ident) => {
        impl $mod_name::nyawit::extensions::host::Host for ComponentHostState {
            fn get_variable(&mut self, name: String) -> Option<String> {
                if self
                    .budget
                    .charge(HostCallKind::Variable, name.len())
                    .is_err()
                    || !self.variables_allowed
                    || name.is_empty()
                    || name.len() > 1024
                {
                    return None;
                }
                self.variables.get_non_secret(&name).map(str::to_owned)
            }

            fn log(
                &mut self,
                level: $mod_name::nyawit::extensions::host::LogLevel,
                message: String,
            ) {
                use $mod_name::nyawit::extensions::host::LogLevel;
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
                let truncated = push_extension_log(&self.extension_id, label, &message);
                if self.logs.len() < 64 {
                    self.logs
                        .push((format!("{}:{label}", self.extension_id), truncated));
                }
            }
        }
    };
}

impl_wit_host!(transform_bindings);
impl_wit_host!(importer_bindings);
impl_wit_host!(exporter_bindings);
impl_wit_host!(integration_bindings);
impl_wit_host!(ui_bindings);
impl_wit_host!(protocol_bindings);
impl_wit_host!(component_bindings);

/// Host implementation for a v0.3 kind world: variables and logging
/// exactly as v0.2, plus isolated storage when a storage root was
/// supplied. `http-request` and the collection functions fail
/// closed in kind hooks — no user allowlist or collection scope is
/// supplied for a kind-hook call, and inventing one would widen
/// what the user approved. They are live on the `run-action`
/// world (`crate::v03_host`), where the application passes both
/// explicitly.
macro_rules! impl_v03_wit_host {
    ($mod_name:ident) => {
        impl $mod_name::nyawit::extensions::host::Host for ComponentHostState {
            fn get_variable(&mut self, name: String) -> Option<String> {
                if self
                    .budget
                    .charge(HostCallKind::Variable, name.len())
                    .is_err()
                    || !self.variables_allowed
                    || name.is_empty()
                    || name.len() > 1024
                {
                    return None;
                }
                self.variables.get_non_secret(&name).map(str::to_owned)
            }

            fn log(
                &mut self,
                level: $mod_name::nyawit::extensions::host::LogLevel,
                message: String,
            ) {
                use $mod_name::nyawit::extensions::host::LogLevel;
                let label = match level {
                    LogLevel::Trace => "trace",
                    LogLevel::Debug => "debug",
                    LogLevel::Info => "info",
                    LogLevel::Warn => "warn",
                    LogLevel::Error => "error",
                };
                if self.budget.charge(HostCallKind::Log, message.len()).is_err() {
                    return;
                }
                let truncated = push_extension_log(&self.extension_id, label, &message);
                if self.logs.len() < 64 {
                    self.logs
                        .push((format!("{}:{label}", self.extension_id), truncated));
                }
            }

            fn storage_get(&mut self, key: String) -> Option<String> {
                if self.budget.charge(HostCallKind::Storage, key.len()).is_err() {
                    return None;
                }
                let root = self.storage_root.as_ref()?;
                ExtensionStorage::open(root, &self.extension_id)
                    .ok()?
                    .get(&key)
                    .map(str::to_owned)
            }

            fn storage_set(
                &mut self,
                key: String,
                value: String,
            ) -> std::result::Result<(), String> {
                self.budget
                    .charge(HostCallKind::Storage, key.len() + value.len())?;
                let root = self.storage_root.as_ref().ok_or_else(|| {
                    "extension storage is not configured for this call".to_owned()
                })?;
                let mut storage = ExtensionStorage::open(root, &self.extension_id)
                    .map_err(|e| e.to_string())?;
                storage.set(key, value).map_err(|e| e.to_string())
            }

            fn storage_delete(&mut self, key: String) -> std::result::Result<bool, String> {
                self.budget.charge(HostCallKind::Storage, key.len())?;
                let root = self.storage_root.as_ref().ok_or_else(|| {
                    "extension storage is not configured for this call".to_owned()
                })?;
                let mut storage = ExtensionStorage::open(root, &self.extension_id)
                    .map_err(|e| e.to_string())?;
                storage.delete(&key).map_err(|e| e.to_string())
            }

            fn http_request(
                &mut self,
                _req: $mod_name::nyawit::extensions::host::OutboundRequest,
            ) -> std::result::Result<
                $mod_name::nyawit::extensions::host::OutboundResponse,
                String,
            > {
                self.budget.charge(HostCallKind::Http, _req.url.len())?;
                if !self.granted_permissions.contains(&Permission::Network) {
                    return Err("network permission is not granted".to_owned());
                }
                Err(
                    "outbound HTTP is not configured for kind hooks; it is available                      on the v0.3 run-action world with a user-approved domain allowlist"
                        .to_owned(),
                )
            }

            fn collection_get_json(
                &mut self,
                _collection_id: String,
            ) -> std::result::Result<String, String> {
                self.budget
                    .charge(HostCallKind::Collection, _collection_id.len())?;
                if !self
                    .granted_permissions
                    .contains(&Permission::CollectionsRead)
                {
                    return Err("collections.read permission is not granted".to_owned());
                }
                Err(
                    "scoped collection access is not configured for kind hooks; it is                      available on the v0.3 run-action world with user-scoped collections"
                        .to_owned(),
                )
            }

            fn collection_put_json(
                &mut self,
                _collection_id: String,
                _json: String,
            ) -> std::result::Result<(), String> {
                self.budget.charge(HostCallKind::Collection, _json.len())?;
                if !self
                    .granted_permissions
                    .contains(&Permission::CollectionsWrite)
                {
                    return Err("collections.write permission is not granted".to_owned());
                }
                Err(
                    "scoped collection access is not configured for kind hooks; it is                      available on the v0.3 run-action world with user-scoped collections"
                        .to_owned(),
                )
            }
        }
    };
}

impl_v03_wit_host!(v03_bindings);
impl_v03_wit_host!(v03_dynvar_bindings);
impl_v03_wit_host!(v03_codegen_bindings);
impl_v03_wit_host!(v03_transform_bindings);
impl_v03_wit_host!(v03_importer_bindings);
impl_v03_wit_host!(v03_exporter_bindings);
impl_v03_wit_host!(v03_integration_bindings);
impl_v03_wit_host!(v03_ui_bindings);
impl_v03_wit_host!(v03_protocol_bindings);
impl_v03_wit_host!(v03_component_bindings);

/// Instantiate a kind world on the contract the manifest declares
/// (`0.2.x` or `0.3.x`) and run `$body` with the typed instance.
/// The body refers to the chosen bindings module as `$b`, so one
/// body serves both contracts: their exports and record shapes are
/// identical by design (v0.3 is a superset host, not a new shape).
macro_rules! dispatch_component_world {
    (
        $self:ident,
        $state:expr,
        $m02:ident::$w02:ident,
        $m03:ident::$w03:ident,
        |$store:ident, $instance:ident, $b:ident| $body:block
    ) => {{
        let mut state = $state;
        state.granted_permissions = $self.manifest.permissions.clone();
        state.storage_root = $self.storage_root.clone();
        match $self.manifest.api_contract() {
            Some(ApiContract::V0_3Component) => {
                use $m03 as $b;
                let mut $store = Store::new(&$self.engine, state);
                $store.limiter(|state| &mut state.limits);
                $store.set_epoch_deadline(1);
                let _watchdog = DeadlineWatchdog::start($self.engine.clone(), KIND_HOOK_DEADLINE);
                $store
                    .set_fuel($self.fuel)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?;
                let mut linker = Linker::new(&$self.engine);
                $b::$w03::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)
                    .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
                let $instance = $b::$w03::instantiate(&mut $store, &$self.component, &linker)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?;
                $body
            }
            _ => {
                use $m02 as $b;
                let mut $store = Store::new(&$self.engine, state);
                $store.limiter(|state| &mut state.limits);
                $store.set_epoch_deadline(1);
                let _watchdog = DeadlineWatchdog::start($self.engine.clone(), KIND_HOOK_DEADLINE);
                $store
                    .set_fuel($self.fuel)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?;
                let mut linker = Linker::new(&$self.engine);
                $b::$w02::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)
                    .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
                let $instance = $b::$w02::instantiate(&mut $store, &$self.component, &linker)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?;
                $body
            }
        }
    }};
}

struct ComponentHostState {
    extension_id: String,
    variables: Variables,
    variables_allowed: bool,
    limits: StoreLimits,
    logs: Vec<(String, String)>,
    /// Permissions the manifest declares and the user granted
    /// (loading already verified the grant covers the manifest);
    /// gates the v0.3 host functions.
    granted_permissions: Vec<Permission>,
    /// Isolated per-extension storage root for the v0.3
    /// `storage-*` host functions, when loaded from disk.
    storage_root: Option<PathBuf>,
    /// Per-invocation host-call budget (calls, bytes, deadline).
    budget: HostCallBudget,
}

const MAX_LOG_ENTRIES_PER_EXT: usize = 100;

type ExtLogs = BTreeMap<String, Vec<(String, String)>>;

static EXT_LOGS: LazyLock<Mutex<ExtLogs>> = LazyLock::new(|| Mutex::new(BTreeMap::new()));

fn push_extension_log(extension_id: &str, level: &str, message: &str) -> String {
    let truncated = if message.len() > MAX_LOG_MESSAGE_BYTES {
        let mut end = MAX_LOG_MESSAGE_BYTES;
        while end > 0 && !message.is_char_boundary(end) {
            end -= 1;
        }
        message[..end].to_owned()
    } else {
        message.to_owned()
    };
    let mut map = EXT_LOGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let entries = map.entry(extension_id.to_owned()).or_default();
    if entries.len() >= MAX_LOG_ENTRIES_PER_EXT {
        let drop = entries.len() - MAX_LOG_ENTRIES_PER_EXT + 1;
        entries.drain(0..drop);
    }
    entries.push((level.to_owned(), truncated.clone()));
    truncated
}

/// Recent diagnostic log entries emitted via `host.log` by `extension_id`.
pub fn recent_extension_logs(extension_id: &str) -> Vec<(String, String)> {
    EXT_LOGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(extension_id)
        .cloned()
        .unwrap_or_default()
}

/// Clear stored diagnostic log entries for `extension_id`.
pub fn clear_extension_logs(extension_id: &str) {
    EXT_LOGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(extension_id);
}

impl bindings::nyawit::extensions::host::Host for ComponentHostState {
    fn get_variable(&mut self, name: String) -> Option<String> {
        if self
            .budget
            .charge(HostCallKind::Variable, name.len())
            .is_err()
            || !self.variables_allowed
            || name.is_empty()
            || name.len() > 1024
        {
            return None;
        }
        self.variables.get_non_secret(&name).map(str::to_owned)
    }

    fn log(&mut self, level: bindings::nyawit::extensions::host::LogLevel, message: String) {
        use bindings::nyawit::extensions::host::LogLevel;
        let label = match level {
            LogLevel::Trace => "trace",
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
        };
        let truncated = push_extension_log(&self.extension_id, label, &message);
        if self.logs.len() < 64 {
            self.logs
                .push((format!("{}:{label}", self.extension_id), truncated));
        }
    }
}

impl dynvar_bindings::nyawit::extensions::host::Host for ComponentHostState {
    fn get_variable(&mut self, name: String) -> Option<String> {
        if self
            .budget
            .charge(HostCallKind::Variable, name.len())
            .is_err()
            || !self.variables_allowed
            || name.is_empty()
            || name.len() > 1024
        {
            return None;
        }
        self.variables.get_non_secret(&name).map(str::to_owned)
    }

    fn log(&mut self, level: dynvar_bindings::nyawit::extensions::host::LogLevel, message: String) {
        use dynvar_bindings::nyawit::extensions::host::LogLevel;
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
        if self.logs.len() < 64 {
            let truncated = message.chars().take(MAX_LOG_MESSAGE_BYTES).collect();
            self.logs
                .push((format!("{}:{label}", self.extension_id), truncated));
        }
    }
}

impl codegen_bindings::nyawit::extensions::host::Host for ComponentHostState {
    fn get_variable(&mut self, name: String) -> Option<String> {
        if self
            .budget
            .charge(HostCallKind::Variable, name.len())
            .is_err()
            || !self.variables_allowed
            || name.is_empty()
            || name.len() > 1024
        {
            return None;
        }
        self.variables.get_non_secret(&name).map(str::to_owned)
    }

    fn log(
        &mut self,
        level: codegen_bindings::nyawit::extensions::host::LogLevel,
        message: String,
    ) {
        use codegen_bindings::nyawit::extensions::host::LogLevel;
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
        if self.logs.len() < 64 {
            let truncated = message.chars().take(MAX_LOG_MESSAGE_BYTES).collect();
            self.logs
                .push((format!("{}:{label}", self.extension_id), truncated));
        }
    }
}

/// Request handed to a `codegen` extension (redacted before entering the guest).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodegenRequest {
    pub method: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
    /// Header/query parameter names the caller knows carry a
    /// credential under a custom name (the configured API-key
    /// header above all); redacted whatever they are called.
    /// Host-only: never handed to the guest.
    pub credential_names: Vec<String>,
}

/// A compiled WebAssembly Component Model `dynamic-variable` extension (`0.2.x`/`0.3.x`).
pub struct ComponentDynamicVarExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
    storage_root: Option<PathBuf>,
}

impl ComponentDynamicVarExtension {
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        let (engine, component) =
            compile_component(&manifest, wasm, granted, ExtensionKind::DynamicVariable)?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
            storage_root: None,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn resolve_variable(
        &self,
        name: &str,
        args: &[String],
        variables: &Variables,
    ) -> Result<String> {
        dispatch_component_world!(
            self,
            new_host_state(
                &self.manifest,
                variables.clone(),
                self.manifest.has_permission(Permission::VariablesRead),
            ),
            dynvar_bindings::DynamicVariableExtension,
            v03_dynvar_bindings::DynamicVariableExtension,
            |store, instance, b| {
                let value = instance
                    .call_resolve_variable(&mut store, name, args)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                if value.len() > MAX_DYNAMIC_VAR_BYTES {
                    return Err(ExtensionError::Guest(format!(
                        "dynamic variable output is {} bytes, over the {MAX_DYNAMIC_VAR_BYTES} byte limit",
                        value.len()
                    )));
                }
                // A guest returning a `{{variable}}` placeholder would
                // have the host substitute a value it was never allowed
                // to read (a secret above all) into the request wherever
                // the token sat. Fail closed instead.
                if value.contains("{{") {
                    return Err(ExtensionError::Guest(
                        "dynamic variable output contains a {{variable}} placeholder".to_owned(),
                    ));
                }
                Ok(value)
            }
        )
    }
}

/// A compiled WebAssembly Component Model `codegen` extension (`0.2.x`/`0.3.x`).
pub struct ComponentCodegenExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
    storage_root: Option<PathBuf>,
}

impl ComponentCodegenExtension {
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        let (engine, component) =
            compile_component(&manifest, wasm, granted, ExtensionKind::Codegen)?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
            storage_root: None,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn generate_code(
        &self,
        request: &CodegenRequest,
        secret_values: &[&str],
    ) -> Result<String> {
        let redacted = redact_sign_request(
            &SignRequest {
                method: request.method.clone(),
                url: request.url.clone(),
                headers: request.headers.clone(),
                credential_names: request.credential_names.clone(),
            },
            secret_values,
        );
        let body = request
            .body
            .as_deref()
            .map(|text| redact_body(text, secret_values));
        dispatch_component_world!(
            self,
            new_host_state(&self.manifest, Variables::new(), false),
            codegen_bindings::CodegenExtension,
            v03_codegen_bindings::CodegenExtension,
            |store, instance, b| {
                let wit_req = b::nyawit::extensions::host::CodegenRequest {
                    method: redacted.method,
                    url: redacted.url,
                    headers: redacted
                        .headers
                        .into_iter()
                        .map(|(name, value)| b::nyawit::extensions::host::Header { name, value })
                        .collect(),
                    body,
                };
                let code = instance
                    .call_generate_code(&mut store, &wit_req)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                let mut code = code;
                for secret in secret_values {
                    code = crate::host::scrub_secret(&code, secret);
                }
                if code.len() > MAX_CODEGEN_BYTES {
                    return Err(ExtensionError::Guest(format!(
                        "codegen output is {} bytes, over the {MAX_CODEGEN_BYTES} byte limit",
                        code.len()
                    )));
                }
                Ok(code)
            }
        )
    }
}

fn compile_component(
    manifest: &Manifest,
    wasm: &[u8],
    granted: &[Permission],
    required_capability: ExtensionKind,
) -> Result<(Engine, Component)> {
    manifest.validate()?;
    if !manifest.has_capability(required_capability) {
        return Err(ExtensionError::WrongKind {
            id: manifest.id.clone(),
            kind: manifest.kind,
        });
    }
    if !matches!(
        manifest.api_contract(),
        Some(ApiContract::V0_2Component | ApiContract::V0_3Component)
    ) {
        return Err(ExtensionError::UnsupportedApiVersion {
            found: manifest.api_version.clone(),
            supported: SUPPORTED_API_VERSIONS_LABEL,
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
    if wasm.len() > MAX_MODULE_BYTES {
        return Err(ExtensionError::ModuleTooLarge {
            size: wasm.len(),
            limit: MAX_MODULE_BYTES,
        });
    }
    if !is_wasm_component(wasm) {
        return Err(ExtensionError::InvalidModule(
            "module is not a binary WebAssembly Component (expected \\0asm component header)"
                .to_owned(),
        ));
    }
    let mut config = Config::new();
    config.wasm_component_model(true);
    config.consume_fuel(true);
    config.epoch_interruption(true);
    let engine = Engine::new(&config).map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
    let component = Component::from_binary(&engine, wasm)
        .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
    Ok((engine, component))
}

fn new_host_state(
    manifest: &Manifest,
    variables: Variables,
    variables_allowed: bool,
) -> ComponentHostState {
    ComponentHostState {
        extension_id: manifest.id.clone(),
        variables,
        variables_allowed,
        limits: StoreLimitsBuilder::new()
            .memory_size(MAX_COMPONENT_MEMORY_BYTES)
            // A Component Model binary instantiates shim/fixup core
            // instances alongside the guest module itself.
            .instances(8)
            .memories(2)
            .tables(8)
            .table_elements(10_000)
            .build(),
        logs: Vec::new(),
        granted_permissions: Vec::new(),
        storage_root: None,
        budget: HostCallBudget::new(KIND_HOOK_DEADLINE),
    }
}

/// A compiled WebAssembly Component Model extension targeting
/// `api-version = "0.2.x"` or `"0.3.x"`.
pub struct ComponentAuthExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
    storage_root: Option<PathBuf>,
}

impl ComponentAuthExtension {
    /// Load and validate a `0.2.x`/`0.3.x` Component Model extension from its manifest,
    /// binary component bytes, and user-granted permissions.
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        manifest.validate()?;
        if !manifest.has_capability(ExtensionKind::Auth) {
            return Err(ExtensionError::WrongKind {
                id: manifest.id.clone(),
                kind: manifest.kind,
            });
        }
        if !matches!(
            manifest.api_contract(),
            Some(ApiContract::V0_2Component | ApiContract::V0_3Component)
        ) {
            return Err(ExtensionError::UnsupportedApiVersion {
                found: manifest.api_version.clone(),
                supported: SUPPORTED_API_VERSIONS_LABEL,
            });
        }
        manifest.require_permission(Permission::AuthSign)?;
        for permission in &manifest.permissions {
            if !granted.contains(permission) {
                return Err(ExtensionError::MissingGrant {
                    id: manifest.id.clone(),
                    permission: *permission,
                });
            }
        }
        if wasm.len() > MAX_MODULE_BYTES {
            return Err(ExtensionError::ModuleTooLarge {
                size: wasm.len(),
                limit: MAX_MODULE_BYTES,
            });
        }
        if !is_wasm_component(wasm) {
            return Err(ExtensionError::InvalidModule(
                "module is not a binary WebAssembly Component (expected \\0asm component header)"
                    .to_owned(),
            ));
        }
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        config.epoch_interruption(true);
        let engine =
            Engine::new(&config).map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let component = Component::from_binary(&engine, wasm)
            .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
            storage_root: None,
        })
    }

    /// Override the per-call fuel budget.
    pub fn with_fuel(mut self, fuel: u64) -> Self {
        self.fuel = fuel;
        self
    }

    /// The validated manifest this component was loaded with.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Execute the component's `sign-request` export inside a fresh sandboxed
    /// store with redacted request inputs and strict output validation.
    pub fn sign_request(
        &self,
        request: &SignRequest,
        variables: &Variables,
        secret_values: &[&str],
    ) -> Result<SignResponse> {
        let redacted = redact_sign_request(request, secret_values);
        dispatch_component_world!(
            self,
            ComponentHostState {
                extension_id: self.manifest.id.clone(),
                variables: variables.clone(),
                variables_allowed: self.manifest.has_permission(Permission::VariablesRead),
                limits: StoreLimitsBuilder::new()
                    .memory_size(MAX_COMPONENT_MEMORY_BYTES)
                    // A Component Model binary instantiates shim/fixup core
                    // instances alongside the guest module itself.
                    .instances(8)
                    .memories(2)
                    .tables(8)
                    .table_elements(10_000)
                    .build(),
                logs: Vec::new(),
                granted_permissions: Vec::new(),
                storage_root: None,
                budget: HostCallBudget::new(KIND_HOOK_DEADLINE),
            },
            bindings::Extension,
            v03_bindings::Extension,
            |store, instance, b| {
                let wit_request = b::nyawit::extensions::host::SignRequest {
                    method: redacted.method,
                    url: redacted.url,
                    headers: redacted
                        .headers
                        .into_iter()
                        .map(|(name, value)| b::nyawit::extensions::host::Header { name, value })
                        .collect(),
                };
                let wit_result = instance
                    .call_sign_request(&mut store, &wit_request)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;

                let mut headers = BTreeMap::new();
                for header in wit_result.headers {
                    if header.value.contains(REDACTED) {
                        continue;
                    }
                    if headers.contains_key(&header.name) {
                        return Err(ExtensionError::InvalidHeader(format!(
                            "duplicate header {:?}",
                            header.name
                        )));
                    }
                    headers.insert(header.name, header.value);
                }
                let response = SignResponse { headers };
                validate_sign_response(&response)?;
                Ok(response)
            }
        )
    }
}

/// Versioned auth host dispatcher — Zed-style linker selection per manifest
/// `api-version`.
pub enum VersionedAuthExtension {
    /// Legacy `0.1.x` core-WASM module (`wit/since_v0.1.0`).
    V0_1Core(AuthExtension),
    /// Modern `0.2.x` WebAssembly Component (`wit/since_v0.2.0`).
    V0_2Component(ComponentAuthExtension),
    /// `0.3.x` WebAssembly Component (`wit/since_v0.3.0`): the same
    /// `sign-request` world on the superset host interface.
    V0_3Component(ComponentAuthExtension),
}

impl VersionedAuthExtension {
    /// Compile and load an `auth`-capable extension using the host contract
    /// matching its manifest `api-version`.
    pub fn from_manifest_and_wasm(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        match manifest.api_contract() {
            Some(ApiContract::V0_1Core) => Ok(Self::V0_1Core(
                AuthExtension::from_manifest_and_wasm(manifest, wasm, granted)?,
            )),
            Some(ApiContract::V0_2Component) => Ok(Self::V0_2Component(
                ComponentAuthExtension::from_manifest_and_component(manifest, wasm, granted)?,
            )),
            Some(ApiContract::V0_3Component) => Ok(Self::V0_3Component(
                ComponentAuthExtension::from_manifest_and_component(manifest, wasm, granted)?,
            )),
            None => Err(ExtensionError::UnsupportedApiVersion {
                found: manifest.api_version.clone(),
                supported: SUPPORTED_API_VERSIONS_LABEL,
            }),
        }
    }

    /// Which contract version this loaded extension uses.
    pub fn contract(&self) -> ApiContract {
        match self {
            Self::V0_1Core(_) => ApiContract::V0_1Core,
            Self::V0_2Component(_) => ApiContract::V0_2Component,
            Self::V0_3Component(_) => ApiContract::V0_3Component,
        }
    }

    /// The validated manifest this extension was loaded with.
    pub fn manifest(&self) -> &Manifest {
        match self {
            Self::V0_1Core(ext) => ext.manifest(),
            Self::V0_2Component(ext) | Self::V0_3Component(ext) => ext.manifest(),
        }
    }

    /// Point the v0.3 storage host functions at `root` (no-op for
    /// the legacy core host, which has no storage surface).
    pub fn set_storage_root(&mut self, root: Option<PathBuf>) {
        match self {
            Self::V0_1Core(_) => {}
            Self::V0_2Component(ext) | Self::V0_3Component(ext) => ext.storage_root = root,
        }
    }

    /// Execute `sign_request` through the matching host runtime.
    pub fn sign_request(
        &self,
        request: &SignRequest,
        variables: &Variables,
        secret_values: &[&str],
    ) -> Result<SignResponse> {
        match self {
            Self::V0_1Core(ext) => ext.sign_request(request, variables, secret_values),
            Self::V0_2Component(ext) | Self::V0_3Component(ext) => {
                ext.sign_request(request, variables, secret_values)
            }
        }
    }
}

/// Load and compile an installed `auth`-capable extension from
/// `extensions_dir/<id>/`, dispatching automatically to the `0.1.x` core-WASM
/// host or the `0.2.x`/`0.3.x` Component Model host based on `manifest.api-version`.
/// Refuses symlinks at the folder, manifest, or any component of `entry`, and
/// caches compiled artifacts by `(dir, manifest mtime, wasm mtime, granted)`.
#[allow(clippy::items_after_statements)] // cache types sit with the cache they describe
pub fn load_versioned_auth_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<VersionedAuthExtension>> {
    use std::io::Read as _;

    if !crate::manifest::valid_extension_id(id) {
        return Err(ExtensionError::InvalidId(id.to_owned()));
    }
    let dir = extensions_dir.join(id);
    if std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(ExtensionError::InvalidModule(format!(
            "extension folder {id:?} is a symlink"
        )));
    }
    let manifest_path = dir.join("extension.toml");
    if std::fs::symlink_metadata(&manifest_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(ExtensionError::InvalidModule(format!(
            "extension manifest for {id:?} is a symlink"
        )));
    }
    let manifest = Manifest::from_path(&manifest_path)?;
    if manifest.id != id {
        return Err(ExtensionError::InvalidModule(format!(
            "extension folder {id:?} holds manifest id {:?}",
            manifest.id
        )));
    }
    if !manifest.has_capability(ExtensionKind::Auth) {
        return Err(ExtensionError::WrongKind {
            id: manifest.id,
            kind: manifest.kind,
        });
    }
    let entry = manifest
        .entry
        .clone()
        .ok_or_else(|| ExtensionError::MissingEntry {
            id: manifest.id.clone(),
            kind: manifest.kind,
        })?;
    let mut walked = dir.clone();
    for component in Path::new(&entry).components() {
        walked.push(component);
        if std::fs::symlink_metadata(&walked).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(ExtensionError::InvalidModule(format!(
                "extension entry {entry:?} is reached through a symlink"
            )));
        }
    }
    let manifest_mtime = std::fs::metadata(&manifest_path)
        .and_then(|meta| meta.modified())
        .ok();
    let wasm_mtime = std::fs::metadata(&walked)
        .and_then(|meta| meta.modified())
        .ok();

    type CacheKey = (
        std::path::PathBuf,
        Option<SystemTime>,
        Option<SystemTime>,
        Vec<Permission>,
    );
    type CacheMap = BTreeMap<String, (CacheKey, Arc<VersionedAuthExtension>)>;
    static CACHE: LazyLock<Mutex<CacheMap>> = LazyLock::new(|| Mutex::new(BTreeMap::new()));

    let key: CacheKey = (dir, manifest_mtime, wasm_mtime, granted.to_vec());
    {
        let cache = CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((cached_key, ext)) = cache.get(id)
            && *cached_key == key
        {
            return Ok(Arc::clone(ext));
        }
    }

    let mut wasm = Vec::new();
    std::fs::File::open(&walked)
        .and_then(|file| {
            file.take((MAX_MODULE_BYTES as u64) + 1)
                .read_to_end(&mut wasm)
        })
        .map_err(|source| ExtensionError::Io {
            path: walked.clone(),
            source,
        })?;
    let mut extension = VersionedAuthExtension::from_manifest_and_wasm(manifest, &wasm, granted)?;
    extension.set_storage_root(storage_root_for(extensions_dir));
    let extension = Arc::new(extension);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.insert(id.to_owned(), (key, Arc::clone(&extension)));
    Ok(extension)
}

/// HTTP response passed to `transform` / validator extensions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// One custom validation/assertion outcome from `transform.validate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssertionResult {
    pub name: String,
    pub passed: bool,
    pub message: Option<String>,
}

/// A response as a guest may see it: credential headers
/// (`Set-Cookie` above all) and credential body fields or known
/// secret values redacted, exactly like a request.
fn redact_response(response: &HttpResponse, secret_values: &[&str]) -> HttpResponse {
    let redacted = redact_sign_request(
        &SignRequest {
            method: String::new(),
            url: String::new(),
            headers: response.headers.clone(),
            credential_names: Vec::new(),
        },
        secret_values,
    );
    HttpResponse {
        status: response.status,
        headers: redacted.headers,
        body: redact_body(&response.body, secret_values),
    }
}

/// A compiled WebAssembly Component Model `transform` extension (`0.2.x`/`0.3.x`).
pub struct ComponentTransformExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
    storage_root: Option<PathBuf>,
}

impl ComponentTransformExtension {
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        let (engine, component) =
            compile_component(&manifest, wasm, granted, ExtensionKind::Transform)?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
            storage_root: None,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn transform_request(
        &self,
        request: &CodegenRequest,
        variables: &Variables,
        secret_values: &[&str],
    ) -> Result<CodegenRequest> {
        let redacted = redact_sign_request(
            &SignRequest {
                method: request.method.clone(),
                url: request.url.clone(),
                headers: request.headers.clone(),
                credential_names: request.credential_names.clone(),
            },
            secret_values,
        );
        let body = request
            .body
            .as_deref()
            .map(|text| redact_body(text, secret_values));
        dispatch_component_world!(
            self,
            new_host_state(
                &self.manifest,
                variables.clone(),
                self.manifest.has_permission(Permission::VariablesRead),
            ),
            transform_bindings::TransformExtension,
            v03_transform_bindings::TransformExtension,
            |store, instance, b| {
                let wit_req = b::nyawit::extensions::host::CodegenRequest {
                    method: redacted.method,
                    url: redacted.url,
                    headers: redacted
                        .headers
                        .into_iter()
                        .map(|(name, value)| b::nyawit::extensions::host::Header { name, value })
                        .collect(),
                    body,
                };
                let out = instance
                    .call_transform_request(&mut store, &wit_req)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                let mut headers = BTreeMap::new();
                for header in out.headers {
                    if !header.value.contains(REDACTED) {
                        headers.insert(header.name, header.value);
                    }
                }
                validate_sign_response(&SignResponse {
                    headers: headers.clone(),
                })?;
                Ok(CodegenRequest {
                    method: out.method,
                    url: out.url,
                    headers,
                    body: out.body,
                    credential_names: Vec::new(),
                })
            }
        )
    }

    pub fn transform_response(
        &self,
        response: &HttpResponse,
        variables: &Variables,
        secret_values: &[&str],
    ) -> Result<HttpResponse> {
        let redacted = redact_response(response, secret_values);
        dispatch_component_world!(
            self,
            new_host_state(
                &self.manifest,
                variables.clone(),
                self.manifest.has_permission(Permission::VariablesRead),
            ),
            transform_bindings::TransformExtension,
            v03_transform_bindings::TransformExtension,
            |store, instance, b| {
                let wit_res = b::nyawit::extensions::host::HttpResponse {
                    status: redacted.status,
                    headers: redacted
                        .headers
                        .iter()
                        .map(|(name, value)| b::nyawit::extensions::host::Header {
                            name: name.clone(),
                            value: value.clone(),
                        })
                        .collect(),
                    body: redacted.body.clone(),
                };
                let out = instance
                    .call_transform_response(&mut store, &wit_res)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                let mut headers = BTreeMap::new();
                for header in out.headers {
                    headers.insert(header.name, header.value);
                }
                Ok(HttpResponse {
                    status: out.status,
                    headers,
                    body: out.body,
                })
            }
        )
    }

    pub fn validate(
        &self,
        response: &HttpResponse,
        variables: &Variables,
        secret_values: &[&str],
    ) -> Result<Vec<AssertionResult>> {
        let redacted = redact_response(response, secret_values);
        dispatch_component_world!(
            self,
            new_host_state(
                &self.manifest,
                variables.clone(),
                self.manifest.has_permission(Permission::VariablesRead),
            ),
            transform_bindings::TransformExtension,
            v03_transform_bindings::TransformExtension,
            |store, instance, b| {
                let wit_res = b::nyawit::extensions::host::HttpResponse {
                    status: redacted.status,
                    headers: redacted
                        .headers
                        .iter()
                        .map(|(name, value)| b::nyawit::extensions::host::Header {
                            name: name.clone(),
                            value: value.clone(),
                        })
                        .collect(),
                    body: redacted.body.clone(),
                };
                let out = instance
                    .call_validate(&mut store, &wit_res)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                if out.len() > MAX_ASSERTIONS {
                    return Err(ExtensionError::Guest(format!(
                        "validator returned {} assertions, over the {MAX_ASSERTIONS} limit",
                        out.len()
                    )));
                }
                Ok(out
                    .into_iter()
                    .map(|a| AssertionResult {
                        name: a.name,
                        passed: a.passed,
                        message: a.message,
                    })
                    .collect())
            }
        )
    }
}

/// A compiled WebAssembly Component Model `importer` extension (`0.2.x`/`0.3.x`).
pub struct ComponentImporterExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
    storage_root: Option<PathBuf>,
}

impl ComponentImporterExtension {
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        let (engine, component) =
            compile_component(&manifest, wasm, granted, ExtensionKind::Importer)?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
            storage_root: None,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn import_collection(&self, bytes: &[u8], filename: &str) -> Result<String> {
        if bytes.len() > MAX_IMPORT_EXPORT_BYTES {
            return Err(ExtensionError::Guest(format!(
                "import input is {} bytes, over the {MAX_IMPORT_EXPORT_BYTES} byte limit",
                bytes.len()
            )));
        }
        dispatch_component_world!(
            self,
            new_host_state(&self.manifest, Variables::new(), false),
            importer_bindings::ImporterExtension,
            v03_importer_bindings::ImporterExtension,
            |store, instance, b| {
                let json = instance
                    .call_import_collection(&mut store, bytes, filename)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                if json.len() > MAX_IMPORT_EXPORT_BYTES {
                    return Err(ExtensionError::Guest(format!(
                        "import output is {} bytes, over the {MAX_IMPORT_EXPORT_BYTES} byte limit",
                        json.len()
                    )));
                }
                Ok(json)
            }
        )
    }
}

/// A compiled WebAssembly Component Model `exporter` extension (`0.2.x`/`0.3.x`).
pub struct ComponentExporterExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
    storage_root: Option<PathBuf>,
}

impl ComponentExporterExtension {
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        let (engine, component) =
            compile_component(&manifest, wasm, granted, ExtensionKind::Exporter)?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
            storage_root: None,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Export `collection_json` through the guest. The JSON is
    /// secret-redacted by the host first ([`redact_collection_json`],
    /// the same rule `transform`/`codegen` guests get): credential
    /// fields, secret-marked variables and every occurrence of a
    /// value in `secret_values` reach the guest only as
    /// `{{redacted}}`, and input that is not valid collection JSON
    /// is refused rather than handed over raw. There is no
    /// include-secrets switch on this path.
    pub fn export_collection(
        &self,
        collection_json: &str,
        secret_values: &[&str],
    ) -> Result<Vec<u8>> {
        if collection_json.len() > MAX_IMPORT_EXPORT_BYTES {
            return Err(ExtensionError::Guest(format!(
                "export input is {} bytes, over the {MAX_IMPORT_EXPORT_BYTES} byte limit",
                collection_json.len()
            )));
        }
        let redacted = redact_collection_json(collection_json, secret_values)?;
        dispatch_component_world!(
            self,
            new_host_state(&self.manifest, Variables::new(), false),
            exporter_bindings::ExporterExtension,
            v03_exporter_bindings::ExporterExtension,
            |store, instance, b| {
                let bytes = instance
                    .call_export_collection(&mut store, &redacted)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                if bytes.len() > MAX_IMPORT_EXPORT_BYTES {
                    return Err(ExtensionError::Guest(format!(
                        "export output is {} bytes, over the {MAX_IMPORT_EXPORT_BYTES} byte limit",
                        bytes.len()
                    )));
                }
                // The guest only ever saw the redacted form, so a known
                // secret in its output means it reconstructed one; refuse
                // the export rather than write it to disk.
                for secret in secret_values.iter().filter(|secret| !secret.is_empty()) {
                    if bytes
                        .windows(secret.len())
                        .any(|window| window == secret.as_bytes())
                    {
                        return Err(ExtensionError::Guest(
                            "exporter output contains a secret value; refusing the export"
                                .to_owned(),
                        ));
                    }
                }
                Ok(bytes)
            }
        )
    }
}

/// Summary of a completed collection run passed to `integration` extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSummary {
    pub collection_name: String,
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
    pub duration_ms: u64,
}

/// Layout direction for a declarative UI container node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiDirection {
    Row,
    Column,
}

/// One node inside a flat, arena-indexed declarative UI tree rendered by Iced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiNode {
    pub kind: String,
    pub text: Option<String>,
    pub action_id: Option<String>,
    pub direction: UiDirection,
    pub children: Vec<u32>,
}

/// A validated declarative UI tree rooted at `nodes[root]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiTree {
    pub root: u32,
    pub nodes: Vec<UiNode>,
}

/// Validate a declarative UI tree before it reaches the UI thread:
/// bounds-check `root` and every child index, cap node count
/// (`MAX_UI_NODES`), depth (`MAX_UI_DEPTH`), children per node, and
/// text/action sizes, accept only known widget kinds, and reject
/// cycles *and shared children*. The shared-child rule is what stops
/// the DAG blow-up: with each node reachable by exactly one path, a
/// renderer walking the tree does work linear in the node cap, never
/// exponential in depth. Action ids in the host's reserved namespaces
/// are refused so a plugin panel cannot impersonate a system dialog
/// action, and control characters in text are refused so a panel
/// cannot smuggle terminal/log escapes into host surfaces.
#[allow(clippy::too_many_lines)] // every ui-tree rule in one pass
pub fn validate_ui_tree(tree: &UiTree) -> Result<()> {
    if tree.nodes.is_empty() {
        return Err(ExtensionError::Guest("ui tree has no nodes".to_owned()));
    }
    if tree.nodes.len() > MAX_UI_NODES {
        return Err(ExtensionError::Guest(format!(
            "ui tree has {} nodes, over the {MAX_UI_NODES} limit",
            tree.nodes.len()
        )));
    }
    let mut total_text = 0usize;
    let mut total_edges = 0usize;
    for node in &tree.nodes {
        if !matches!(
            node.kind.as_str(),
            "container"
                | "text"
                | "heading"
                | "button"
                | "badge"
                | "divider"
                | "spacer"
                | "card"
                | "input"
                | "switch"
                | "checkbox"
                | "select"
                | "table"
                | "progress"
                | "tooltip"
                | "canvas"
        ) {
            return Err(ExtensionError::Guest(format!(
                "unknown ui node kind {:?}",
                node.kind
            )));
        }
        if node.children.len() > MAX_UI_CHILDREN {
            return Err(ExtensionError::Guest(format!(
                "ui node has {} children, over the {MAX_UI_CHILDREN} limit",
                node.children.len()
            )));
        }
        total_edges += node.children.len();
        if total_edges > MAX_UI_NODES {
            return Err(ExtensionError::Guest(format!(
                "ui tree has over {MAX_UI_NODES} edges"
            )));
        }
        if let Some(text) = &node.text {
            if text.len() > MAX_UI_TEXT_BYTES {
                return Err(ExtensionError::Guest(format!(
                    "ui node text is {} bytes, over the {MAX_UI_TEXT_BYTES} limit",
                    text.len()
                )));
            }
            if text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
            {
                return Err(ExtensionError::Guest(
                    "ui node text contains control characters".to_owned(),
                ));
            }
            total_text += text.len();
            if total_text > MAX_UI_TOTAL_TEXT_BYTES {
                return Err(ExtensionError::Guest(format!(
                    "ui tree text is over the {MAX_UI_TOTAL_TEXT_BYTES} byte limit"
                )));
            }
        }
        if let Some(action) = &node.action_id {
            let lower = action.to_ascii_lowercase();
            if action.is_empty()
                || action.len() > MAX_UI_ACTION_BYTES
                || action.chars().any(char::is_control)
                || lower.starts_with("nyawit:")
                || lower.starts_with("system:")
                || lower.starts_with("host:")
            {
                return Err(ExtensionError::Guest(format!(
                    "ui action id {action:?} is empty, oversized, or in a reserved namespace"
                )));
            }
        }
    }
    // Iterative walk with a visited set: every node may be reached
    // exactly once. A second reach is a cycle or a shared child
    // (DAG), both refused; the walk is linear and cannot recurse
    // past the depth cap on the UI thread.
    let mut visited = vec![false; tree.nodes.len()];
    let mut stack: Vec<(u32, usize)> = vec![(tree.root, 0)];
    while let Some((idx, depth)) = stack.pop() {
        if depth > MAX_UI_DEPTH {
            return Err(ExtensionError::Guest(format!(
                "ui tree exceeds maximum depth {MAX_UI_DEPTH}"
            )));
        }
        let Some(node) = tree.nodes.get(idx as usize) else {
            return Err(ExtensionError::Guest(format!(
                "ui node index {idx} out of bounds"
            )));
        };
        if visited[idx as usize] {
            return Err(ExtensionError::Guest(
                "ui tree contains a cycle or shared child".to_owned(),
            ));
        }
        visited[idx as usize] = true;
        for &child in &node.children {
            stack.push((child, depth + 1));
        }
    }
    Ok(())
}

/// User interaction dispatched back to a `ui` extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiEvent {
    pub view_id: String,
    pub action_id: String,
    pub payload: Option<String>,
}

/// A compiled WebAssembly Component Model `integration` extension (`0.2.x`/`0.3.x`).
pub struct ComponentIntegrationExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
    storage_root: Option<PathBuf>,
}

impl ComponentIntegrationExtension {
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        let (engine, component) =
            compile_component(&manifest, wasm, granted, ExtensionKind::Integration)?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
            storage_root: None,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn on_run_finished(&self, summary: &RunSummary, variables: &Variables) -> Result<()> {
        dispatch_component_world!(
            self,
            new_host_state(
                &self.manifest,
                variables.clone(),
                self.manifest.has_permission(Permission::VariablesRead),
            ),
            integration_bindings::IntegrationExtension,
            v03_integration_bindings::IntegrationExtension,
            |store, instance, b| {
                let wit_summary = b::nyawit::extensions::host::RunSummary {
                    collection_name: summary.collection_name.clone(),
                    total: summary.total,
                    passed: summary.passed,
                    failed: summary.failed,
                    skipped: summary.skipped,
                    duration_ms: summary.duration_ms,
                };
                instance
                    .call_on_run_finished(&mut store, &wit_summary)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)
            }
        )
    }
}

/// Convert a guest UI tree (either contract's bindings type; the
/// record shapes are identical) into the host [`UiTree`].
macro_rules! convert_tree {
    ($raw:expr, $b:ident) => {{
        let raw = $raw;
        UiTree {
            root: raw.root,
            nodes: raw
                .nodes
                .into_iter()
                .map(|n| UiNode {
                    kind: n.kind,
                    text: n.text,
                    action_id: n.action_id,
                    direction: match n.direction {
                        $b::nyawit::extensions::host::UiDirection::Row => UiDirection::Row,
                        $b::nyawit::extensions::host::UiDirection::Column => UiDirection::Column,
                    },
                    children: n.children,
                })
                .collect(),
        }
    }};
}

/// A compiled WebAssembly Component Model `ui` extension (`0.2.x`/`0.3.x`).
pub struct ComponentUiExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
    storage_root: Option<PathBuf>,
}

impl ComponentUiExtension {
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        let (engine, component) = compile_component(&manifest, wasm, granted, ExtensionKind::Ui)?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
            storage_root: None,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn render_view(&self, view_id: &str, variables: &Variables) -> Result<UiTree> {
        dispatch_component_world!(
            self,
            new_host_state(
                &self.manifest,
                variables.clone(),
                self.manifest.has_permission(Permission::VariablesRead),
            ),
            ui_bindings::UiExtension,
            v03_ui_bindings::UiExtension,
            |store, instance, b| {
                let wit_tree = instance
                    .call_render_view(&mut store, view_id)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                let tree = convert_tree!(wit_tree, b);
                validate_ui_tree(&tree)?;
                Ok(tree)
            }
        )
    }

    pub fn on_ui_event(&self, event: &UiEvent, variables: &Variables) -> Result<Option<UiTree>> {
        dispatch_component_world!(
            self,
            new_host_state(
                &self.manifest,
                variables.clone(),
                self.manifest.has_permission(Permission::VariablesRead),
            ),
            ui_bindings::UiExtension,
            v03_ui_bindings::UiExtension,
            |store, instance, b| {
                let wit_event = b::nyawit::extensions::host::UiEvent {
                    view_id: event.view_id.clone(),
                    action_id: event.action_id.clone(),
                    payload: event.payload.clone(),
                };
                let wit_tree = instance
                    .call_on_ui_event(&mut store, &wit_event)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                match wit_tree {
                    Some(raw) => {
                        let tree = convert_tree!(raw, b);
                        validate_ui_tree(&tree)?;
                        Ok(Some(tree))
                    }
                    None => Ok(None),
                }
            }
        )
    }
}

/// Request handed to a custom `protocol` extension.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProtocolRequest {
    pub scheme: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
    /// Custom credential header/query names to redact, as on
    /// [`CodegenRequest::credential_names`]. Host-only.
    pub credential_names: Vec<String>,
}

/// A compiled WebAssembly Component Model `protocol` extension (`0.2.x`/`0.3.x`).
pub struct ComponentProtocolExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
    storage_root: Option<PathBuf>,
}

impl ComponentProtocolExtension {
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        let (engine, component) =
            compile_component(&manifest, wasm, granted, ExtensionKind::Protocol)?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
            storage_root: None,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn send_protocol(
        &self,
        request: &ProtocolRequest,
        variables: &Variables,
        secret_values: &[&str],
    ) -> Result<HttpResponse> {
        let redacted = redact_sign_request(
            &SignRequest {
                method: request.scheme.clone(),
                url: request.url.clone(),
                headers: request.headers.clone(),
                credential_names: request.credential_names.clone(),
            },
            secret_values,
        );
        let body = request
            .body
            .as_deref()
            .map(|text| redact_body(text, secret_values));
        dispatch_component_world!(
            self,
            new_host_state(
                &self.manifest,
                variables.clone(),
                self.manifest.has_permission(Permission::VariablesRead),
            ),
            protocol_bindings::ProtocolExtension,
            v03_protocol_bindings::ProtocolExtension,
            |store, instance, b| {
                let wit_req = b::nyawit::extensions::host::ProtocolRequest {
                    scheme: redacted.method,
                    url: redacted.url,
                    headers: redacted
                        .headers
                        .into_iter()
                        .map(|(name, value)| b::nyawit::extensions::host::Header { name, value })
                        .collect(),
                    body,
                };
                let out = instance
                    .call_send_protocol(&mut store, &wit_req)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                let mut headers = BTreeMap::new();
                for header in out.headers {
                    headers.insert(header.name, header.value);
                }
                Ok(HttpResponse {
                    status: out.status,
                    headers,
                    body: out.body,
                })
            }
        )
    }
}

/// A compiled WebAssembly Component Model `component` extension (`0.2.x`/`0.3.x`).
pub struct ComponentCustomExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
    storage_root: Option<PathBuf>,
}

impl ComponentCustomExtension {
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        let (engine, component) =
            compile_component(&manifest, wasm, granted, ExtensionKind::Component)?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
            storage_root: None,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn render_component(&self, component_id: &str, props_json: &str) -> Result<UiTree> {
        dispatch_component_world!(
            self,
            new_host_state(&self.manifest, Variables::new(), false),
            component_bindings::ComponentExtension,
            v03_component_bindings::ComponentExtension,
            |store, instance, b| {
                let raw = instance
                    .call_render_component(&mut store, component_id, props_json)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                let tree = convert_tree!(raw, b);
                validate_ui_tree(&tree)?;
                Ok(tree)
            }
        )
    }

    pub fn on_component_event(&self, event: &UiEvent) -> Result<Option<UiTree>> {
        dispatch_component_world!(
            self,
            new_host_state(&self.manifest, Variables::new(), false),
            component_bindings::ComponentExtension,
            v03_component_bindings::ComponentExtension,
            |store, instance, b| {
                let wit_event = b::nyawit::extensions::host::UiEvent {
                    view_id: event.view_id.clone(),
                    action_id: event.action_id.clone(),
                    payload: event.payload.clone(),
                };
                let raw = instance
                    .call_on_component_event(&mut store, &wit_event)
                    .map_err(|e| ExtensionError::Guest(e.to_string()))?
                    .map_err(ExtensionError::Guest)?;
                match raw {
                    Some(tree) => {
                        let converted = convert_tree!(tree, b);
                        validate_ui_tree(&converted)?;
                        Ok(Some(converted))
                    }
                    None => Ok(None),
                }
            }
        )
    }
}

/// Isolated per-extension storage root for a component loaded
/// from `extensions_dir`: the sibling `extension-storage` folder
/// (the same layout the application uses for the v0.3
/// `run-action` world), so a guest's storage is the same store
/// whichever surface it is reached through.
pub(crate) fn storage_root_for(extensions_dir: &Path) -> Option<PathBuf> {
    extensions_dir
        .parent()
        .map(|parent| parent.join("extension-storage"))
}

/// Load a validated `0.2.x`/`0.3.x` `protocol` component from disk.
pub fn load_protocol_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentProtocolExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Protocol)?;
    let mut extension =
        ComponentProtocolExtension::from_manifest_and_component(manifest, &wasm, granted)?;
    extension.storage_root = storage_root_for(extensions_dir);
    Ok(Arc::new(extension))
}

/// Load a validated `0.2.x`/`0.3.x` `component` extension from disk.
pub fn load_component_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentCustomExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Component)?;
    let mut extension =
        ComponentCustomExtension::from_manifest_and_component(manifest, &wasm, granted)?;
    extension.storage_root = storage_root_for(extensions_dir);
    Ok(Arc::new(extension))
}

/// Load a validated `0.2.x`/`0.3.x` `integration` component from disk.
pub fn load_integration_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentIntegrationExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Integration)?;
    let mut extension =
        ComponentIntegrationExtension::from_manifest_and_component(manifest, &wasm, granted)?;
    extension.storage_root = storage_root_for(extensions_dir);
    Ok(Arc::new(extension))
}

/// Load a validated `0.2.x`/`0.3.x` `ui` component from disk.
pub fn load_ui_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentUiExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Ui)?;
    let mut extension =
        ComponentUiExtension::from_manifest_and_component(manifest, &wasm, granted)?;
    extension.storage_root = storage_root_for(extensions_dir);
    Ok(Arc::new(extension))
}

/// Load a validated `0.2.x`/`0.3.x` `transform` component from disk.
pub fn load_transform_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentTransformExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Transform)?;
    let mut extension =
        ComponentTransformExtension::from_manifest_and_component(manifest, &wasm, granted)?;
    extension.storage_root = storage_root_for(extensions_dir);
    Ok(Arc::new(extension))
}

/// Load a validated `0.2.x`/`0.3.x` `importer` component from disk.
pub fn load_importer_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentImporterExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Importer)?;
    let mut extension =
        ComponentImporterExtension::from_manifest_and_component(manifest, &wasm, granted)?;
    extension.storage_root = storage_root_for(extensions_dir);
    Ok(Arc::new(extension))
}

/// Load a validated `0.2.x`/`0.3.x` `exporter` component from disk.
pub fn load_exporter_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentExporterExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Exporter)?;
    let mut extension =
        ComponentExporterExtension::from_manifest_and_component(manifest, &wasm, granted)?;
    extension.storage_root = storage_root_for(extensions_dir);
    Ok(Arc::new(extension))
}

/// Load a validated `0.2.x`/`0.3.x` `dynamic-variable` component from disk.
pub fn load_dynamic_var_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentDynamicVarExtension>> {
    let (manifest, wasm) =
        read_capability_wasm(extensions_dir, id, ExtensionKind::DynamicVariable)?;
    let mut extension =
        ComponentDynamicVarExtension::from_manifest_and_component(manifest, &wasm, granted)?;
    extension.storage_root = storage_root_for(extensions_dir);
    Ok(Arc::new(extension))
}

/// Load a validated `0.2.x`/`0.3.x` `codegen` component from disk.
pub fn load_codegen_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentCodegenExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Codegen)?;
    let mut extension =
        ComponentCodegenExtension::from_manifest_and_component(manifest, &wasm, granted)?;
    extension.storage_root = storage_root_for(extensions_dir);
    Ok(Arc::new(extension))
}

fn read_capability_wasm(
    extensions_dir: &Path,
    id: &str,
    required_capability: ExtensionKind,
) -> Result<(Manifest, Vec<u8>)> {
    let (manifest, wasm) = read_extension_wasm(extensions_dir, id)?;
    if !manifest.has_capability(required_capability) {
        return Err(ExtensionError::WrongKind {
            id: manifest.id,
            kind: manifest.kind,
        });
    }
    Ok((manifest, wasm))
}

/// Read an installed extension's manifest and entry WASM from
/// `extensions_dir/<id>/`, refusing symlinks at the folder,
/// manifest, or any component of `entry`. Shared by the kind
/// loaders above and the v0.3 `run-action` loader
/// (`crate::v03_host::load_v03_from_dir`).
pub(crate) fn read_extension_wasm(extensions_dir: &Path, id: &str) -> Result<(Manifest, Vec<u8>)> {
    use std::io::Read as _;

    if !crate::manifest::valid_extension_id(id) {
        return Err(ExtensionError::InvalidId(id.to_owned()));
    }
    let dir = extensions_dir.join(id);
    if std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(ExtensionError::InvalidModule(format!(
            "extension folder {id:?} is a symlink"
        )));
    }
    let manifest_path = dir.join("extension.toml");
    if std::fs::symlink_metadata(&manifest_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(ExtensionError::InvalidModule(format!(
            "extension manifest for {id:?} is a symlink"
        )));
    }
    let manifest = Manifest::from_path(&manifest_path)?;
    if manifest.id != id {
        return Err(ExtensionError::InvalidModule(format!(
            "extension folder {id:?} holds manifest id {:?}",
            manifest.id
        )));
    }
    let entry = manifest
        .entry
        .clone()
        .ok_or_else(|| ExtensionError::MissingEntry {
            id: manifest.id.clone(),
            kind: manifest.kind,
        })?;
    let mut walked = dir;
    for component in Path::new(&entry).components() {
        walked.push(component);
        if std::fs::symlink_metadata(&walked).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(ExtensionError::InvalidModule(format!(
                "extension entry {entry:?} is reached through a symlink"
            )));
        }
    }
    let mut wasm = Vec::new();
    std::fs::File::open(&walked)
        .and_then(|file| {
            file.take((MAX_MODULE_BYTES as u64) + 1)
                .read_to_end(&mut wasm)
        })
        .map_err(|source| ExtensionError::Io {
            path: walked,
            source,
        })?;
    Ok((manifest, wasm))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_header_detection_distinguishes_core_and_component() {
        assert!(is_core_wasm_module(&CORE_MODULE_MAGIC));
        assert!(!is_wasm_component(&CORE_MODULE_MAGIC));
        assert!(is_wasm_component(&COMPONENT_MAGIC));
        assert!(!is_core_wasm_module(&COMPONENT_MAGIC));
        assert!(!is_wasm_component(b"(component)"));
    }

    #[test]
    fn component_host_rejects_core_module_and_missing_grant() {
        let manifest = Manifest::from_toml(
            r#"
id = "dev.contoh.comp-auth"
name = "Comp Auth"
version = "0.1.0"
api-version = "0.2.0"
kind = "auth"
description = "Component auth test."
author = "Nyawit Dev"
license = "MIT"
permissions = ["auth.sign", "variables.read"]
entry = "auth.wasm"
"#,
        )
        .expect("v0.2.0 manifest is valid");
        assert_eq!(manifest.api_contract(), Some(ApiContract::V0_2Component));

        // Core module rejected by the 0.2.x Component Model host.
        assert!(matches!(
            VersionedAuthExtension::from_manifest_and_wasm(
                manifest.clone(),
                crate::builtin::example_auth_wasm(),
                &[Permission::AuthSign, Permission::VariablesRead],
            ),
            Err(ExtensionError::InvalidModule(_))
        ));

        // Missing grant rejected before compiling.
        assert!(matches!(
            ComponentAuthExtension::from_manifest_and_component(
                manifest,
                &COMPONENT_MAGIC,
                &[Permission::AuthSign],
            ),
            Err(ExtensionError::MissingGrant { .. })
        ));
    }

    #[test]
    fn multi_capability_manifest_accepts_union_of_permissions_and_paths() {
        let manifest = Manifest::from_toml(
            r#"
id = "dev.contoh.bundle"
name = "Bundle"
version = "1.0.0"
api-version = "0.2.0"
kind = "theme"
capabilities = ["icons", "snippets", "auth"]
description = "Zed-style multi-capability extension."
author = "Nyawit Dev"
license = "MIT"
permissions = ["auth.sign", "variables.read"]
entry = "bundle.wasm"
themes = ["themes/dark.json"]
icon-themes = ["icons/pack.json"]
snippets = "snippets/api.json"
"#,
        )
        .expect("multi-capability manifest parses");
        assert!(manifest.has_capability(ExtensionKind::Theme));
        assert!(manifest.has_capability(ExtensionKind::Icons));
        assert!(manifest.has_capability(ExtensionKind::Snippets));
        assert!(manifest.has_capability(ExtensionKind::Auth));
        assert!(manifest.requires_entry());
        assert_eq!(manifest.theme_paths(), vec!["themes/dark.json"]);
        assert_eq!(manifest.icon_theme_paths(), vec!["icons/pack.json"]);
        assert_eq!(manifest.snippets_path(), Some("snippets/api.json"));
    }

    #[test]
    fn dispatcher_loads_v0_1_core_example_auth() {
        let manifest = crate::builtin::example_auth_manifest();
        assert_eq!(manifest.api_contract(), Some(ApiContract::V0_1Core));
        let ext = VersionedAuthExtension::from_manifest_and_wasm(
            manifest,
            crate::builtin::example_auth_wasm(),
            &[Permission::AuthSign, Permission::VariablesRead],
        )
        .expect("v0.1 core loads through dispatcher");
        assert_eq!(ext.contract(), ApiContract::V0_1Core);
    }

    #[test]
    fn validate_ui_tree_accepts_expanded_widgets_and_rejects_unknown() {
        let kinds = [
            "container",
            "card",
            "heading",
            "text",
            "badge",
            "button",
            "divider",
            "spacer",
            "input",
            "switch",
            "checkbox",
            "select",
            "table",
            "progress",
            "tooltip",
            "canvas",
        ];
        let mut nodes = vec![UiNode {
            kind: "container".to_owned(),
            text: None,
            action_id: None,
            direction: UiDirection::Column,
            children: (1..=u32::try_from(kinds.len()).unwrap_or(u32::MAX)).collect(),
        }];
        for kind in kinds {
            nodes.push(UiNode {
                kind: kind.to_owned(),
                text: Some("sample".to_owned()),
                action_id: None,
                direction: UiDirection::Row,
                children: vec![],
            });
        }
        assert!(validate_ui_tree(&UiTree { root: 0, nodes }).is_ok());

        let bad = UiTree {
            root: 0,
            nodes: vec![UiNode {
                kind: "webview".to_owned(),
                text: None,
                action_id: None,
                direction: UiDirection::Row,
                children: vec![],
            }],
        };
        assert!(validate_ui_tree(&bad).is_err());
        // Shared child (DAG): node 1 listed twice would make a naive
        // renderer walk it exponentially with depth; refused.
        let node = |kind: &str, children: Vec<u32>| UiNode {
            kind: kind.to_owned(),
            text: None,
            action_id: None,
            direction: UiDirection::Column,
            children,
        };
        let dag = UiTree {
            root: 0,
            nodes: vec![node("container", vec![1, 1]), node("text", vec![])],
        };
        assert!(validate_ui_tree(&dag).is_err());
        // Oversized text and reserved action ids are refused.
        let mut big = node("text", vec![]);
        big.text = Some("x".repeat(MAX_UI_TEXT_BYTES + 1));
        assert!(
            validate_ui_tree(&UiTree {
                root: 0,
                nodes: vec![big]
            })
            .is_err()
        );
        let mut spoof = node("button", vec![]);
        spoof.action_id = Some("system:confirm-delete".to_owned());
        assert!(
            validate_ui_tree(&UiTree {
                root: 0,
                nodes: vec![spoof]
            })
            .is_err()
        );
    }

    #[test]
    fn component_manifest_declares_optional_style_paths() {
        let manifest = Manifest::from_toml(
            r#"
id = "dev.contoh.styles"
name = "Styles"
version = "0.1.0"
api-version = "0.2.0"
kind = "component"
description = "Component style overrides."
author = "Nyawit Dev"
license = "MIT"
permissions = ["ui.component"]
entry = "component.wasm"
components = ["styles/pill.json", "styles/compact.json"]
"#,
        )
        .expect("component manifest parses");
        assert_eq!(
            manifest.component_style_paths(),
            vec!["styles/pill.json", "styles/compact.json"]
        );
    }
}
