//! WebAssembly Component Model host for `api-version = "0.2.x"` extensions,
//! plus the versioned dispatcher ([`VersionedAuthExtension`]) that selects the
//! matching host/linker per manifest `api-version` — the same pattern Zed uses
//! across `wit/since_v0.1.0`, `wit/since_v0.2.0`, and newer contracts.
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
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

use crate::error::{ExtensionError, Result};
use crate::host::{
    AuthExtension, DEFAULT_FUEL, MAX_MODULE_BYTES, REDACTED, SignRequest, SignResponse, Variables,
    redact_body, redact_sign_request, validate_sign_response,
};
use crate::manifest::{ApiContract, ExtensionKind, HOST_API_VERSION, Manifest};
use crate::permission::Permission;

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

macro_rules! impl_wit_host {
    ($mod_name:ident) => {
        impl $mod_name::nyawit::extensions::host::Host for ComponentHostState {
            fn get_variable(&mut self, name: String) -> Option<String> {
                if !self.variables_allowed || name.is_empty() || name.len() > 1024 {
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

struct ComponentHostState {
    extension_id: String,
    variables: Variables,
    variables_allowed: bool,
    limits: StoreLimits,
    logs: Vec<(String, String)>,
}

const MAX_LOG_ENTRIES_PER_EXT: usize = 100;

static EXT_LOGS: LazyLock<Mutex<BTreeMap<String, Vec<(String, String)>>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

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
        if !self.variables_allowed || name.is_empty() || name.len() > 1024 {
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
        if !self.variables_allowed || name.is_empty() || name.len() > 1024 {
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
        if self.logs.len() < 64 {
            let truncated = message.chars().take(MAX_LOG_MESSAGE_BYTES).collect();
            self.logs.push((format!("{}:{label}", self.extension_id), truncated));
        }
    }
}

impl codegen_bindings::nyawit::extensions::host::Host for ComponentHostState {
    fn get_variable(&mut self, name: String) -> Option<String> {
        if !self.variables_allowed || name.is_empty() || name.len() > 1024 {
            return None;
        }
        self.variables.get_non_secret(&name).map(str::to_owned)
    }

    fn log(&mut self, level: codegen_bindings::nyawit::extensions::host::LogLevel, message: String) {
        use codegen_bindings::nyawit::extensions::host::LogLevel;
        let label = match level {
            LogLevel::Trace => "trace",
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
        };
        if self.logs.len() < 64 {
            let truncated = message.chars().take(MAX_LOG_MESSAGE_BYTES).collect();
            self.logs.push((format!("{}:{label}", self.extension_id), truncated));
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

/// A compiled WebAssembly Component Model `dynamic-variable` extension (`0.2.x`).
pub struct ComponentDynamicVarExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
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
        let state = new_host_state(
            &self.manifest,
            variables.clone(),
            self.manifest.has_permission(Permission::VariablesRead),
        );
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&self.engine);
        dynvar_bindings::DynamicVariableExtension::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state| state,
        )
        .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance =
            dynvar_bindings::DynamicVariableExtension::instantiate(&mut store, &self.component, &linker)
                .map_err(|e| ExtensionError::Guest(e.to_string()))?;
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
}

/// A compiled WebAssembly Component Model `codegen` extension (`0.2.x`).
pub struct ComponentCodegenExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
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
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn generate_code(&self, request: &CodegenRequest, secret_values: &[&str]) -> Result<String> {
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
        let state = new_host_state(&self.manifest, Variables::new(), false);
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&self.engine);
        codegen_bindings::CodegenExtension::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)
            .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance =
            codegen_bindings::CodegenExtension::instantiate(&mut store, &self.component, &linker)
                .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let wit_req = codegen_bindings::nyawit::extensions::host::CodegenRequest {
            method: redacted.method,
            url: redacted.url,
            headers: redacted
                .headers
                .into_iter()
                .map(|(name, value)| codegen_bindings::nyawit::extensions::host::Header { name, value })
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
    if manifest.api_contract() != Some(ApiContract::V0_2Component) {
        return Err(ExtensionError::UnsupportedApiVersion {
            found: manifest.api_version.clone(),
            supported: HOST_API_VERSION,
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
            .build(),
        logs: Vec::new(),
    }
}

/// A compiled WebAssembly Component Model extension targeting `api-version = "0.2.x"`.
pub struct ComponentAuthExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
}

impl ComponentAuthExtension {
    /// Load and validate a `0.2.x` Component Model extension from its manifest,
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
        if manifest.api_contract() != Some(ApiContract::V0_2Component) {
            return Err(ExtensionError::UnsupportedApiVersion {
                found: manifest.api_version.clone(),
                supported: HOST_API_VERSION,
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
        let engine =
            Engine::new(&config).map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let component = Component::from_binary(&engine, wasm)
            .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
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
        let state = ComponentHostState {
            extension_id: self.manifest.id.clone(),
            variables: variables.clone(),
            variables_allowed: self.manifest.has_permission(Permission::VariablesRead),
            limits: StoreLimitsBuilder::new()
                .memory_size(MAX_COMPONENT_MEMORY_BYTES)
                // A Component Model binary instantiates shim/fixup core
                // instances alongside the guest module itself.
                .instances(8)
                .memories(2)
                .build(),
            logs: Vec::new(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;

        let mut linker = Linker::new(&self.engine);
        bindings::Extension::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)
            .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance = bindings::Extension::instantiate(&mut store, &self.component, &linker)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;

        let wit_request = bindings::nyawit::extensions::host::SignRequest {
            method: redacted.method,
            url: redacted.url,
            headers: redacted
                .headers
                .into_iter()
                .map(|(name, value)| bindings::nyawit::extensions::host::Header { name, value })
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
}

/// Versioned auth host dispatcher — Zed-style linker selection per manifest
/// `api-version`.
pub enum VersionedAuthExtension {
    /// Legacy `0.1.x` core-WASM module (`wit/since_v0.1.0`).
    V0_1Core(AuthExtension),
    /// Modern `0.2.x` WebAssembly Component (`wit/since_v0.2.0`).
    V0_2Component(ComponentAuthExtension),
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
            None => Err(ExtensionError::UnsupportedApiVersion {
                found: manifest.api_version.clone(),
                supported: HOST_API_VERSION,
            }),
        }
    }

    /// Which contract version this loaded extension uses.
    pub fn contract(&self) -> ApiContract {
        match self {
            Self::V0_1Core(_) => ApiContract::V0_1Core,
            Self::V0_2Component(_) => ApiContract::V0_2Component,
        }
    }

    /// The validated manifest this extension was loaded with.
    pub fn manifest(&self) -> &Manifest {
        match self {
            Self::V0_1Core(ext) => ext.manifest(),
            Self::V0_2Component(ext) => ext.manifest(),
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
            Self::V0_2Component(ext) => ext.sign_request(request, variables, secret_values),
        }
    }
}

/// Load and compile an installed `auth`-capable extension from
/// `extensions_dir/<id>/`, dispatching automatically to the `0.1.x` core-WASM
/// host or the `0.2.x` Component Model host based on `manifest.api-version`.
/// Refuses symlinks at the folder, manifest, or any component of `entry`, and
/// caches compiled artifacts by `(dir, manifest mtime, wasm mtime, granted)`.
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
        .and_then(|file| file.take((MAX_MODULE_BYTES as u64) + 1).read_to_end(&mut wasm))
        .map_err(|source| ExtensionError::Io {
            path: walked.clone(),
            source,
        })?;
    let extension = Arc::new(VersionedAuthExtension::from_manifest_and_wasm(
        manifest, &wasm, granted,
    )?);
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

/// A compiled WebAssembly Component Model `transform` extension (`0.2.x`).
pub struct ComponentTransformExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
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
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn instantiate(
        &self,
        variables: &Variables,
    ) -> Result<(Store<ComponentHostState>, transform_bindings::TransformExtension)> {
        let state = new_host_state(
            &self.manifest,
            variables.clone(),
            self.manifest.has_permission(Permission::VariablesRead),
        );
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&self.engine);
        transform_bindings::TransformExtension::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state| state,
        )
        .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance = transform_bindings::TransformExtension::instantiate(
            &mut store,
            &self.component,
            &linker,
        )
        .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        Ok((store, instance))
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
        let (mut store, instance) = self.instantiate(variables)?;
        let wit_req = transform_bindings::nyawit::extensions::host::CodegenRequest {
            method: redacted.method,
            url: redacted.url,
            headers: redacted
                .headers
                .into_iter()
                .map(|(name, value)| transform_bindings::nyawit::extensions::host::Header {
                    name,
                    value,
                })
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

    pub fn transform_response(
        &self,
        response: &HttpResponse,
        variables: &Variables,
        secret_values: &[&str],
    ) -> Result<HttpResponse> {
        let redacted = redact_response(response, secret_values);
        let (mut store, instance) = self.instantiate(variables)?;
        let wit_res = transform_bindings::nyawit::extensions::host::HttpResponse {
            status: redacted.status,
            headers: redacted
                .headers
                .iter()
                .map(|(name, value)| transform_bindings::nyawit::extensions::host::Header {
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

    pub fn validate(
        &self,
        response: &HttpResponse,
        variables: &Variables,
        secret_values: &[&str],
    ) -> Result<Vec<AssertionResult>> {
        let redacted = redact_response(response, secret_values);
        let (mut store, instance) = self.instantiate(variables)?;
        let wit_res = transform_bindings::nyawit::extensions::host::HttpResponse {
            status: redacted.status,
            headers: redacted
                .headers
                .iter()
                .map(|(name, value)| transform_bindings::nyawit::extensions::host::Header {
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
}

/// A compiled WebAssembly Component Model `importer` extension (`0.2.x`).
pub struct ComponentImporterExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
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
        let state = new_host_state(&self.manifest, Variables::new(), false);
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&self.engine);
        importer_bindings::ImporterExtension::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state| state,
        )
        .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance = importer_bindings::ImporterExtension::instantiate(
            &mut store,
            &self.component,
            &linker,
        )
        .map_err(|e| ExtensionError::Guest(e.to_string()))?;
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
}

/// A compiled WebAssembly Component Model `exporter` extension (`0.2.x`).
pub struct ComponentExporterExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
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
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn export_collection(&self, collection_json: &str) -> Result<Vec<u8>> {
        if collection_json.len() > MAX_IMPORT_EXPORT_BYTES {
            return Err(ExtensionError::Guest(format!(
                "export input is {} bytes, over the {MAX_IMPORT_EXPORT_BYTES} byte limit",
                collection_json.len()
            )));
        }
        let state = new_host_state(&self.manifest, Variables::new(), false);
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&self.engine);
        exporter_bindings::ExporterExtension::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state| state,
        )
        .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance = exporter_bindings::ExporterExtension::instantiate(
            &mut store,
            &self.component,
            &linker,
        )
        .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let bytes = instance
            .call_export_collection(&mut store, collection_json)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?
            .map_err(ExtensionError::Guest)?;
        if bytes.len() > MAX_IMPORT_EXPORT_BYTES {
            return Err(ExtensionError::Guest(format!(
                "export output is {} bytes, over the {MAX_IMPORT_EXPORT_BYTES} byte limit",
                bytes.len()
            )));
        }
        Ok(bytes)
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

/// Validate a declarative UI tree: bounds-check `root` and every child index,
/// cap node count (`MAX_UI_NODES`) and depth (`MAX_UI_DEPTH`), reject cycles,
/// and accept only known widget kinds.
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
    }
    fn walk(tree: &UiTree, idx: u32, depth: usize, stack: &mut Vec<u32>) -> Result<()> {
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
        if stack.contains(&idx) {
            return Err(ExtensionError::Guest("ui tree contains a cycle".to_owned()));
        }
        stack.push(idx);
        for &child in &node.children {
            walk(tree, child, depth + 1, stack)?;
        }
        stack.pop();
        Ok(())
    }
    let mut stack = Vec::new();
    walk(tree, tree.root, 0, &mut stack)
}

/// User interaction dispatched back to a `ui` extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiEvent {
    pub view_id: String,
    pub action_id: String,
    pub payload: Option<String>,
}

/// A compiled WebAssembly Component Model `integration` extension (`0.2.x`).
pub struct ComponentIntegrationExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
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
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn on_run_finished(&self, summary: &RunSummary, variables: &Variables) -> Result<()> {
        let state = new_host_state(
            &self.manifest,
            variables.clone(),
            self.manifest.has_permission(Permission::VariablesRead),
        );
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&self.engine);
        integration_bindings::IntegrationExtension::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state| state,
        )
        .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance = integration_bindings::IntegrationExtension::instantiate(
            &mut store,
            &self.component,
            &linker,
        )
        .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let wit_summary = integration_bindings::nyawit::extensions::host::RunSummary {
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
}

/// A compiled WebAssembly Component Model `ui` extension (`0.2.x`).
pub struct ComponentUiExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
}

impl ComponentUiExtension {
    pub fn from_manifest_and_component(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        let (engine, component) =
            compile_component(&manifest, wasm, granted, ExtensionKind::Ui)?;
        Ok(Self {
            engine,
            component,
            manifest,
            fuel: DEFAULT_FUEL,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn instantiate(
        &self,
        variables: &Variables,
    ) -> Result<(Store<ComponentHostState>, ui_bindings::UiExtension)> {
        let state = new_host_state(
            &self.manifest,
            variables.clone(),
            self.manifest.has_permission(Permission::VariablesRead),
        );
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&self.engine);
        ui_bindings::UiExtension::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)
            .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance = ui_bindings::UiExtension::instantiate(&mut store, &self.component, &linker)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        Ok((store, instance))
    }

    pub fn render_view(&self, view_id: &str, variables: &Variables) -> Result<UiTree> {
        let (mut store, instance) = self.instantiate(variables)?;
        let wit_tree = instance
            .call_render_view(&mut store, view_id)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?
            .map_err(ExtensionError::Guest)?;
        let tree = convert_wit_tree(wit_tree);
        validate_ui_tree(&tree)?;
        Ok(tree)
    }

    pub fn on_ui_event(&self, event: &UiEvent, variables: &Variables) -> Result<Option<UiTree>> {
        let (mut store, instance) = self.instantiate(variables)?;
        let wit_event = ui_bindings::nyawit::extensions::host::UiEvent {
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
                let tree = convert_wit_tree(raw);
                validate_ui_tree(&tree)?;
                Ok(Some(tree))
            }
            None => Ok(None),
        }
    }
}

fn convert_wit_tree(wit_tree: ui_bindings::nyawit::extensions::host::UiTree) -> UiTree {
    use ui_bindings::nyawit::extensions::host::UiDirection as WitDir;
    UiTree {
        root: wit_tree.root,
        nodes: wit_tree
            .nodes
            .into_iter()
            .map(|n| UiNode {
                kind: n.kind,
                text: n.text,
                action_id: n.action_id,
                direction: match n.direction {
                    WitDir::Row => UiDirection::Row,
                    WitDir::Column => UiDirection::Column,
                },
                children: n.children,
            })
            .collect(),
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

/// A compiled WebAssembly Component Model `protocol` extension (`0.2.x`).
pub struct ComponentProtocolExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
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
        let state = new_host_state(
            &self.manifest,
            variables.clone(),
            self.manifest.has_permission(Permission::VariablesRead),
        );
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&self.engine);
        protocol_bindings::ProtocolExtension::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state| state,
        )
        .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance = protocol_bindings::ProtocolExtension::instantiate(
            &mut store,
            &self.component,
            &linker,
        )
        .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let wit_req = protocol_bindings::nyawit::extensions::host::ProtocolRequest {
            scheme: redacted.method,
            url: redacted.url,
            headers: redacted
                .headers
                .into_iter()
                .map(|(name, value)| protocol_bindings::nyawit::extensions::host::Header {
                    name,
                    value,
                })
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
}

/// A compiled WebAssembly Component Model `component` extension (`0.2.x`).
pub struct ComponentCustomExtension {
    engine: Engine,
    component: Component,
    manifest: Manifest,
    fuel: u64,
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
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn instantiate(
        &self,
    ) -> Result<(Store<ComponentHostState>, component_bindings::ComponentExtension)> {
        let state = new_host_state(&self.manifest, Variables::new(), false);
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let mut linker = Linker::new(&self.engine);
        component_bindings::ComponentExtension::add_to_linker::<_, HasSelf<_>>(
            &mut linker,
            |state| state,
        )
        .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance = component_bindings::ComponentExtension::instantiate(
            &mut store,
            &self.component,
            &linker,
        )
        .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        Ok((store, instance))
    }

    pub fn render_component(&self, component_id: &str, props_json: &str) -> Result<UiTree> {
        let (mut store, instance) = self.instantiate()?;
        let raw = instance
            .call_render_component(&mut store, component_id, props_json)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?
            .map_err(ExtensionError::Guest)?;
        let tree = convert_component_tree(raw);
        validate_ui_tree(&tree)?;
        Ok(tree)
    }

    pub fn on_component_event(&self, event: &UiEvent) -> Result<Option<UiTree>> {
        let (mut store, instance) = self.instantiate()?;
        let wit_event = component_bindings::nyawit::extensions::host::UiEvent {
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
                let converted = convert_component_tree(tree);
                validate_ui_tree(&converted)?;
                Ok(Some(converted))
            }
            None => Ok(None),
        }
    }
}

fn convert_component_tree(raw: component_bindings::nyawit::extensions::host::UiTree) -> UiTree {
    use component_bindings::nyawit::extensions::host::UiDirection as WitDir;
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
                    WitDir::Row => UiDirection::Row,
                    WitDir::Column => UiDirection::Column,
                },
                children: n.children,
            })
            .collect(),
    }
}

/// Load a validated `0.2.x` `protocol` component from disk.
pub fn load_protocol_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentProtocolExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Protocol)?;
    Ok(Arc::new(
        ComponentProtocolExtension::from_manifest_and_component(manifest, &wasm, granted)?,
    ))
}

/// Load a validated `0.2.x` `component` extension from disk.
pub fn load_component_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentCustomExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Component)?;
    Ok(Arc::new(
        ComponentCustomExtension::from_manifest_and_component(manifest, &wasm, granted)?,
    ))
}

/// Load a validated `0.2.x` `integration` component from disk.
pub fn load_integration_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentIntegrationExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Integration)?;
    Ok(Arc::new(
        ComponentIntegrationExtension::from_manifest_and_component(manifest, &wasm, granted)?,
    ))
}

/// Load a validated `0.2.x` `ui` component from disk.
pub fn load_ui_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentUiExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Ui)?;
    Ok(Arc::new(
        ComponentUiExtension::from_manifest_and_component(manifest, &wasm, granted)?,
    ))
}

/// Load a validated `0.2.x` `transform` component from disk.
pub fn load_transform_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentTransformExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Transform)?;
    Ok(Arc::new(
        ComponentTransformExtension::from_manifest_and_component(manifest, &wasm, granted)?,
    ))
}

/// Load a validated `0.2.x` `importer` component from disk.
pub fn load_importer_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentImporterExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Importer)?;
    Ok(Arc::new(
        ComponentImporterExtension::from_manifest_and_component(manifest, &wasm, granted)?,
    ))
}

/// Load a validated `0.2.x` `exporter` component from disk.
pub fn load_exporter_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentExporterExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Exporter)?;
    Ok(Arc::new(
        ComponentExporterExtension::from_manifest_and_component(manifest, &wasm, granted)?,
    ))
}

/// Load a validated `0.2.x` `dynamic-variable` component from disk.
pub fn load_dynamic_var_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentDynamicVarExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::DynamicVariable)?;
    Ok(Arc::new(
        ComponentDynamicVarExtension::from_manifest_and_component(manifest, &wasm, granted)?,
    ))
}

/// Load a validated `0.2.x` `codegen` component from disk.
pub fn load_codegen_from_dir(
    extensions_dir: &Path,
    id: &str,
    granted: &[Permission],
) -> Result<Arc<ComponentCodegenExtension>> {
    let (manifest, wasm) = read_capability_wasm(extensions_dir, id, ExtensionKind::Codegen)?;
    Ok(Arc::new(
        ComponentCodegenExtension::from_manifest_and_component(manifest, &wasm, granted)?,
    ))
}

fn read_capability_wasm(
    extensions_dir: &Path,
    id: &str,
    required_capability: ExtensionKind,
) -> Result<(Manifest, Vec<u8>)> {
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
    if !manifest.has_capability(required_capability) {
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
        .and_then(|file| file.take((MAX_MODULE_BYTES as u64) + 1).read_to_end(&mut wasm))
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
            children: (1..=kinds.len() as u32).collect(),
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
