//! The example auth guest (`examples/extensions/example-auth/`),
//! kept as the reference WASM guest. Extension catalog data does
//! NOT live in this crate any more: themes, icons, snippets and
//! every other default extension are downloaded from the
//! `nyawit-extensions` registry repository (see [`crate::registry`]).

use crate::error::Result;
use crate::host::AuthExtension;
use crate::manifest::Manifest;
use crate::permission::Permission;

/// The example auth extension's id, as declared in its manifest.
pub const EXAMPLE_AUTH_ID: &str = "nyawit.example-auth";

const EXAMPLE_AUTH_MANIFEST: &str =
    include_str!("../examples/extensions/example-auth/extension.toml");
const EXAMPLE_AUTH_WASM: &[u8] =
    include_bytes!("../examples/extensions/example-auth/example_auth.wasm");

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

