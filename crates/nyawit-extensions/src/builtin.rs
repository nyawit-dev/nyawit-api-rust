//! Extensions that ship inside the application: themes, an icon pack, and a
//! snippet pack, embedded as JSON data files in this crate (`data/`), plus
//! the sample `auth` guest (`examples/extensions/example-auth/`).
//!
//! [`catalog_extensions`] is the one list the application's Extensions
//! page renders: the data built-ins and the example auth extension, each
//! with the manifest the standard requires. The UI keeps no second,
//! hand-written copy of ids, names, or permissions.
//!
//! Built-ins go through the same manifest validation as on-disk extensions,
//! so a malformed data file fails loudly in tests instead of at runtime in
//! front of a user.

use serde::Deserialize;

use crate::error::Result;
use crate::host::AuthExtension;
use crate::manifest::{ExtensionKind, Manifest};
use crate::permission::Permission;

const THEMES_JSON: &str = include_str!("../data/themes.json");
const ICONS_JSON: &str = include_str!("../data/icons.json");
const SNIPPETS_JSON: &str = include_str!("../data/snippets.json");

/// The example auth extension's id, as declared in its manifest.
pub const EXAMPLE_AUTH_ID: &str = "nyawit.example-auth";

const EXAMPLE_AUTH_MANIFEST: &str =
    include_str!("../examples/extensions/example-auth/extension.toml");
const EXAMPLE_AUTH_WASM: &[u8] =
    include_bytes!("../examples/extensions/example-auth/example_auth.wasm");

/// One built-in extension: its manifest plus the kind-specific payload
/// (theme colours, icon paths, snippet bodies, …) as JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct BuiltinExtension {
    /// The validated manifest, same shape as an on-disk `extension.toml`.
    pub manifest: Manifest,
    /// Kind-specific data, interpreted by the surface that consumes it.
    pub payload: serde_json::Value,
}

#[derive(Deserialize)]
struct BuiltinFile {
    manifest: Manifest,
    payload: serde_json::Value,
}

fn parse_builtins(json: &str, source: &str) -> Vec<BuiltinExtension> {
    let entries: Vec<BuiltinFile> = serde_json::from_str(json)
        .unwrap_or_else(|e| panic!("embedded {source} is invalid JSON: {e}"));
    entries
        .into_iter()
        .map(|entry| {
            entry
                .manifest
                .validate()
                .unwrap_or_else(|e| panic!("embedded {source} manifest is invalid: {e}"));
            BuiltinExtension {
                manifest: entry.manifest,
                payload: entry.payload,
            }
        })
        .collect()
}

/// Every built-in extension: themes first, then icons, then snippets.
pub fn builtin_extensions() -> Vec<BuiltinExtension> {
    let mut all = parse_builtins(THEMES_JSON, "data/themes.json");
    all.extend(parse_builtins(ICONS_JSON, "data/icons.json"));
    all.extend(parse_builtins(SNIPPETS_JSON, "data/snippets.json"));
    all
}

/// The built-in extensions of one kind.
pub fn builtin_extensions_of_kind(kind: ExtensionKind) -> Vec<BuiltinExtension> {
    builtin_extensions()
        .into_iter()
        .filter(|extension| extension.manifest.kind == kind)
        .collect()
}

/// Look up one built-in extension by id.
pub fn builtin_extension(id: &str) -> Option<BuiltinExtension> {
    builtin_extensions()
        .into_iter()
        .find(|extension| extension.manifest.id == id)
}

/// The example auth extension's manifest, parsed and validated from the
/// same `extension.toml` a third-party author would ship.
pub fn example_auth_manifest() -> Manifest {
    let manifest = Manifest::from_toml(EXAMPLE_AUTH_MANIFEST)
        .unwrap_or_else(|e| panic!("embedded example-auth manifest is invalid: {e}"));
    debug_assert_eq!(manifest.id, EXAMPLE_AUTH_ID);
    manifest
}

/// The example auth guest module, ready for
/// [`crate::AuthExtension::from_manifest_and_wasm`] once the user has
/// granted the manifest's permissions.
pub fn example_auth_wasm() -> &'static [u8] {
    EXAMPLE_AUTH_WASM
}

/// The compiled example auth guest, cached across sends: compiling
/// the module (and building its Wasmtime engine) once per request
/// was pure overhead on the send path. The cache is keyed by the
/// granted permission set it was loaded under — a call whose grant
/// differs reloads through
/// [`AuthExtension::from_manifest_and_wasm`], so a grant that no
/// longer covers the manifest fails exactly as an uncached load
/// would, and a failed load never poisons the cache. Each call
/// still runs the guest in a fresh store/instance (see
/// [`AuthExtension::sign_request`]); only compilation is shared.
pub fn example_auth_extension(granted: &[Permission]) -> Result<std::sync::Arc<AuthExtension>> {
    static CACHE: std::sync::Mutex<Option<(Vec<Permission>, std::sync::Arc<AuthExtension>)>> =
        std::sync::Mutex::new(None);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((cached_grant, extension)) = cache.as_ref()
        && cached_grant.as_slice() == granted
    {
        return Ok(std::sync::Arc::clone(extension));
    }
    let extension = std::sync::Arc::new(AuthExtension::from_manifest_and_wasm(
        example_auth_manifest(),
        EXAMPLE_AUTH_WASM,
        granted,
    )?);
    *cache = Some((granted.to_vec(), std::sync::Arc::clone(&extension)));
    Ok(extension)
}

/// Every extension the application offers out of the box: the data
/// built-ins ([`builtin_extensions`]) followed by the example auth
/// extension. This is the single source for the Extensions catalog UI.
pub fn catalog_extensions() -> Vec<BuiltinExtension> {
    let mut all = builtin_extensions();
    all.push(BuiltinExtension {
        manifest: example_auth_manifest(),
        payload: serde_json::json!({
            "sample": true,
            "entry": "example_auth.wasm",
        }),
    });
    all
}

/// Look up one catalog extension (data built-in or example auth) by id.
pub fn catalog_extension(id: &str) -> Option<BuiltinExtension> {
    catalog_extensions()
        .into_iter()
        .find(|extension| extension.manifest.id == id)
}
