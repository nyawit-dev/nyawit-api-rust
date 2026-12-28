//! The example auth guest (`examples/extensions/example-auth/`),
//! kept as the reference WASM guest. Extension catalog data does
//! NOT live in this crate any more: themes, icons, snippets and
//! every other default extension are downloaded from the
//! `nyawit-extensions` registry repository (see [`crate::registry`]).

use crate::component_host::ComponentAuthExtension;
use crate::error::Result;
use crate::manifest::Manifest;
use crate::permission::Permission;

/// The example auth extension's id, as declared in its manifest.
pub const EXAMPLE_AUTH_ID: &str = "nyawit.example-auth";

const EXAMPLE_AUTH_MANIFEST: &str =
    include_str!("../../examples/extensions/example-auth/extension.toml");
const EXAMPLE_AUTH_WASM: &[u8] =
    include_bytes!("../../examples/extensions/example-auth/example_auth.wasm");

/// The example auth extension's manifest, parsed and validated from the
/// same `extension.toml` a third-party author would ship.
pub fn example_auth_manifest() -> Manifest {
    let manifest = Manifest::from_toml(EXAMPLE_AUTH_MANIFEST)
        .unwrap_or_else(|e| panic!("embedded example-auth manifest is invalid: {e}"));
    debug_assert_eq!(manifest.id, EXAMPLE_AUTH_ID);
    manifest
}

/// The example auth guest component (`api-version = "0.4.0"`), ready for
/// [`ComponentAuthExtension::from_manifest_and_component`] once the user has
/// granted the manifest's permissions.
pub fn example_auth_wasm() -> &'static [u8] {
    EXAMPLE_AUTH_WASM
}

/// The compiled example auth guest component (`0.4.x`), cached across sends:
/// compiling the component (and building its Wasmtime engine) once per request
/// was pure overhead on the send path. The cache is keyed by the granted
/// permission set it was loaded under — a call whose grant differs reloads
/// through [`ComponentAuthExtension::from_manifest_and_component`], so a grant
/// that no longer covers the manifest fails exactly as an uncached load would,
/// and a failed load never poisons the cache.
pub fn example_auth_extension(
    granted: &[Permission],
) -> Result<std::sync::Arc<ComponentAuthExtension>> {
    static CACHE: std::sync::Mutex<
        Option<(Vec<Permission>, std::sync::Arc<ComponentAuthExtension>)>,
    > = std::sync::Mutex::new(None);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((cached_grant, extension)) = cache.as_ref()
        && cached_grant.as_slice() == granted
    {
        return Ok(std::sync::Arc::clone(extension));
    }
    let extension = std::sync::Arc::new(ComponentAuthExtension::from_manifest_and_component(
        example_auth_manifest(),
        EXAMPLE_AUTH_WASM,
        granted,
    )?);
    *cache = Some((granted.to_vec(), std::sync::Arc::clone(&extension)));
    Ok(extension)
}
