//! Guest SDK for Nyawit API extensions (`api-version = "0.2.0"`,
//! WebAssembly Component Model / `wasm32-wasip2`).
//!
//! Mirrors the ergonomics of `zed_extension_api`:
//!
//! ```no_run
//! use nyawit_extension_api::{self as nyawit, Extension, Header, SignRequest, SignResult};
//!
//! struct MyAuthExtension;
//!
//! impl Extension for MyAuthExtension {
//!     fn new() -> Self {
//!         Self
//!     }
//!
//!     fn sign_request(&self, _request: SignRequest) -> Result<SignResult, String> {
//!         Ok(SignResult {
//!             headers: vec![Header {
//!                 name: "X-Custom-Auth".to_owned(),
//!                 value: "signed".to_owned(),
//!             }],
//!         })
//!     }
//! }
//!
//! nyawit::register_extension!(MyAuthExtension);
//! ```
//!
//! The canonical WIT contract ships in `wit/since_v0.2.0/nyawit.wit`.

/// The extension API contract version implemented by this SDK.
pub const API_VERSION: &str = "0.2.0";

/// Severity level for diagnostic messages forwarded to the host logger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

/// One HTTP header pair crossing the host/guest boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub value: String,
}

impl Header {
    /// Construct a header pair.
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }
}

/// The redacted request handed to a signing extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<Header>,
}

/// Headers returned by a signing extension.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignResult {
    pub headers: Vec<Header>,
}

/// Redacted request passed to a `codegen` extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodegenRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<Header>,
    pub body: Option<String>,
}

/// HTTP response passed to `transform` / validator extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<Header>,
    pub body: String,
}

/// One custom assertion outcome returned by `Extension::validate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssertionResult {
    pub name: String,
    pub passed: bool,
    pub message: Option<String>,
}

/// Summary of a finished collection run passed to `integration` extensions.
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

/// One node in a flat, arena-indexed declarative UI tree rendered by Iced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiNode {
    pub kind: String,
    pub text: Option<String>,
    pub action_id: Option<String>,
    pub direction: UiDirection,
    pub children: Vec<u32>,
}

/// A declarative UI tree rooted at `nodes[root]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiTree {
    pub root: u32,
    pub nodes: Vec<UiNode>,
}

/// User interaction dispatched back to a `ui` extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiEvent {
    pub view_id: String,
    pub action_id: String,
    pub payload: Option<String>,
}

/// Request handed to a custom `protocol` extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolRequest {
    pub scheme: String,
    pub url: String,
    pub headers: Vec<Header>,
    pub body: Option<String>,
}

/// Trait implemented by Nyawit API extensions. Every hook has a default
/// implementation so an extension only overrides the capabilities it provides.
pub trait Extension: Send + Sync {
    /// Construct a new extension instance.
    fn new() -> Self
    where
        Self: Sized;

    /// Sign one outgoing (redacted) request.
    fn sign_request(&self, _request: SignRequest) -> Result<SignResult, String> {
        Err("this extension does not implement sign_request".to_owned())
    }

    /// Resolve a custom `{{name}}` dynamic variable with optional arguments.
    fn resolve_variable(&self, _name: &str, _args: &[String]) -> Result<String, String> {
        Err("this extension does not implement resolve_variable".to_owned())
    }

    /// Generate a code snippet for a redacted HTTP request.
    fn generate_code(&self, _request: CodegenRequest) -> Result<String, String> {
        Err("this extension does not implement generate_code".to_owned())
    }

    /// Transform an outgoing request before sending.
    fn transform_request(&self, _request: CodegenRequest) -> Result<CodegenRequest, String> {
        Err("this extension does not implement transform_request".to_owned())
    }

    /// Transform a received HTTP response before display.
    fn transform_response(&self, _response: HttpResponse) -> Result<HttpResponse, String> {
        Err("this extension does not implement transform_response".to_owned())
    }

    /// Run custom contract/assertion validations against a response.
    fn validate(&self, _response: HttpResponse) -> Result<Vec<AssertionResult>, String> {
        Err("this extension does not implement validate".to_owned())
    }

    /// Convert raw imported file bytes into Nyawit collection JSON.
    fn import_collection(&self, _bytes: &[u8], _filename: &str) -> Result<String, String> {
        Err("this extension does not implement import_collection".to_owned())
    }

    /// Convert Nyawit collection JSON into exported file bytes.
    fn export_collection(&self, _collection_json: &str) -> Result<Vec<u8>, String> {
        Err("this extension does not implement export_collection".to_owned())
    }

    /// React to a finished collection run.
    fn on_run_finished(&self, _summary: RunSummary) -> Result<(), String> {
        Err("this extension does not implement on_run_finished".to_owned())
    }

    /// Render a declarative UI tree for `view_id`.
    fn render_view(&self, _view_id: &str) -> Result<UiTree, String> {
        Err("this extension does not implement render_view".to_owned())
    }

    /// Handle a user interaction event inside a declarative UI view.
    fn on_ui_event(&self, _event: UiEvent) -> Result<Option<UiTree>, String> {
        Err("this extension does not implement on_ui_event".to_owned())
    }

    /// Execute a request over a custom protocol.
    fn send_protocol(&self, _request: ProtocolRequest) -> Result<HttpResponse, String> {
        Err("this extension does not implement send_protocol".to_owned())
    }

    /// Render a custom UI component variant for `component_id` and `props_json`.
    fn render_component(
        &self,
        _component_id: &str,
        _props_json: &str,
    ) -> Result<UiTree, String> {
        Err("this extension does not implement render_component".to_owned())
    }

    /// Handle a user interaction event inside a custom UI component variant.
    fn on_component_event(&self, _event: UiEvent) -> Result<Option<UiTree>, String> {
        Err("this extension does not implement on_component_event".to_owned())
    }
}

/// Look up a non-secret environment variable from the host.
///
/// Always returns `None` when the variable does not exist, is marked secret,
/// or the extension was not granted `variables.read`. Secret values are never
/// exposed to guests.
pub fn get_variable(_name: &str) -> Option<String> {
    None
}

/// Emit a diagnostic log message to the host logger.
pub fn log(_level: LogLevel, _message: &str) {}

/// Register an [`Extension`] implementation as the crate's exported extension
/// entrypoint (counterpart to `zed_extension_api::register_extension!`).
///
/// On `wasm32-wasip2`, pair this with `wit-bindgen` targeting
/// `wit/since_v0.2.0/nyawit.wit` world `extension` to expose the Component
/// Model export.
#[macro_export]
macro_rules! register_extension {
    ($extension_type:ty) => {
        #[doc(hidden)]
        #[allow(unreachable_pub)]
        pub fn __nyawit_register_extension() -> Box<dyn $crate::Extension> {
            Box::new(<$extension_type as $crate::Extension>::new())
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SampleExt;

    impl Extension for SampleExt {
        fn new() -> Self {
            Self
        }

        fn sign_request(&self, request: SignRequest) -> Result<SignResult, String> {
            Ok(SignResult {
                headers: vec![Header::new("X-Method", request.method)],
            })
        }
    }

    register_extension!(SampleExt);

    #[test]
    fn registered_extension_implements_default_trait_contract() {
        let ext = __nyawit_register_extension();
        let res = ext
            .sign_request(SignRequest {
                method: "GET".to_owned(),
                url: "https://example.com".to_owned(),
                headers: Vec::new(),
            })
            .expect("sign_request succeeds");
        assert_eq!(res.headers, vec![Header::new("X-Method", "GET")]);
        assert!(get_variable("ANY").is_none());
        log(LogLevel::Info, "sdk smoke test");
    }
}
