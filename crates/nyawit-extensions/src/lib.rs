//! Extensions for Nyawit API: manifests, permissions, discovery, built-in
//! data extensions, and the sandboxed WASM host for `auth` extensions.
//!
//! An extension is a folder with an `extension.toml` ([`Manifest`]) declaring
//! its id, version, target `api-version`, [`ExtensionKind`], author,
//! license, and the
//! [`Permission`]s it asks for. [`scan_extensions`] discovers them on disk;
//! [`builtin_extensions`] returns the themes/icons/snippets embedded in this
//! crate. `auth` extensions additionally ship a core-WASM guest module that
//! [`AuthExtension`] runs under Wasmtime with no WASI, no file or network
//! access, a fuel budget, and exactly one host import
//! (`env.get_variable`, non-secret variables only).
//!
//! The guest contract is documented in [`host`] and in WIT form at
//! `wit/since_v0.1.0/nyawit.wit`. A complete guest lives in
//! `examples/extensions/example-auth`.

pub mod builtin;
pub mod error;
pub mod host;
pub mod manifest;
pub mod permission;
pub mod scan;

pub use builtin::{
    BuiltinExtension, EXAMPLE_AUTH_ID, builtin_extension, builtin_extensions,
    builtin_extensions_of_kind, catalog_extension, catalog_extensions, example_auth_extension,
    example_auth_manifest, example_auth_wasm,
};
pub use error::{ExtensionError, Result};
pub use host::{
    AuthExtension, DEFAULT_FUEL, MAX_MODULE_BYTES, MAX_RESPONSE_HEADERS, REDACTED, SignRequest,
    SignResponse, Variables, redact_sign_request, scrub_secret, validate_sign_response,
};
pub use manifest::{
    ExtensionKind, HOST_API_VERSION, Manifest, api_version_compatible, parse_version,
    valid_extension_id, valid_license,
};
pub use permission::{Permission, UnknownPermission};
pub use scan::{DiscoveredExtension, MANIFEST_FILE_NAME, ScanError, ScanReport, scan_extensions};
