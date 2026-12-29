//! Extensions for Nyawit API: manifests, permissions, discovery, the registry
//! catalog, and the sandboxed WASM host for `auth` extensions.
//!
//! An extension is a folder with an `extension.toml` ([`Manifest`]) declaring
//! its id, version, target `api-version`, [`ExtensionKind`], author,
//! license, and the
//! [`Permission`]s it asks for. [`scan_extensions`] discovers them on disk;
//! defaults are downloaded from the registry repository. `auth` extensions additionally ship a core-WASM guest module that
//! [`AuthExtension`] runs under Wasmtime with no WASI, no file or network
//! access, a fuel budget, and exactly one host import
//! (`env.get_variable`, non-secret variables only).
//!
//! The guest contract is documented in [`host`] and in WIT form at
//! `wit/since_v0.4.0/nyawit.wit`. A complete guest lives in
//! `examples/extensions/example-auth`.
//!
//! The marketplace core lives in [`store`] (official/custom stores,
//! catalogs with every offered version, checksum/signature fields,
//! the offline catalog cache) and [`installed`] (installed records,
//! permission consent before install, pin/update/rollback, safe
//! mode, one-click repair of a corrupt payload, and the periodic
//! auto-update sweep that honours pin/safe mode/permissions). Both are pure models — no network, no filesystem — so the
//! application owns fetching, downloading, and persistence.

// Core manifest, permission, version, error, and embedded reference auth.
#[path = "core/builtin.rs"]
pub mod builtin;
#[path = "core/error.rs"]
pub mod error;
#[path = "core/manifest.rs"]
pub mod manifest;
#[path = "core/permission.rs"]
pub mod permission;
#[path = "core/version.rs"]
pub mod version;

// Sandboxed WASM runtime hosts (canonical WIT v0.4.0), budgets, and storage.
#[path = "runtime/component_host.rs"]
pub mod component_host;
#[path = "runtime/host.rs"]
pub mod host;
#[path = "runtime/host_budget.rs"]
pub mod host_budget;
#[path = "runtime/storage.rs"]
pub mod storage;
#[path = "runtime/v04_host.rs"]
pub mod v04_host;

// Marketplace stores, registry packaging, local installs, discovery, and health.
#[path = "registry/health.rs"]
pub mod health;
#[path = "registry/installed.rs"]
pub mod installed;
#[path = "registry/local.rs"]
pub mod local;
#[path = "registry/registry.rs"]
pub mod registry;
#[path = "registry/scan.rs"]
pub mod scan;
#[path = "registry/store.rs"]
pub mod store;

// Trust verification, audit logging, and outbound HTTP domain allowlist.
#[path = "security/audit.rs"]
pub mod audit;
#[path = "security/http_allowlist.rs"]
pub mod http_allowlist;
#[path = "security/trust.rs"]
pub mod trust;

// Data extension packs (themes, icons, component styles, snippets).
#[path = "assets/data.rs"]
pub mod data;
#[path = "assets/snippets.rs"]
pub mod snippets;

// Developer tools (hot-reload watcher, crash guard, quarantine, bug report URL).
#[path = "devtools/dx.rs"]
pub mod dx;

pub use audit::{
    AuditEntry, MAX_AUDIT_ENTRIES, clear_audit_entries, recent_audit_entries, record_audit,
};
pub use builtin::{
    EXAMPLE_AUTH_ID, example_auth_extension, example_auth_manifest, example_auth_wasm,
};
pub use component_host::{
    AssertionResult, CodegenRequest, ComponentAuthExtension, ComponentCodegenExtension,
    ComponentCustomExtension, ComponentDynamicVarExtension, ComponentExporterExtension,
    ComponentImporterExtension, ComponentIntegrationExtension, ComponentProtocolExtension,
    ComponentTransformExtension, ComponentUiExtension, HttpResponse, MAX_ASSERTIONS,
    MAX_CODEGEN_BYTES, MAX_DYNAMIC_VAR_BYTES, MAX_IMPORT_EXPORT_BYTES, MAX_UI_ACTION_BYTES,
    MAX_UI_CHILDREN, MAX_UI_DEPTH, MAX_UI_NODES, MAX_UI_TEXT_BYTES, MAX_UI_TOTAL_TEXT_BYTES,
    ProtocolRequest, RunSummary, UiDirection, UiEvent, UiNode, UiTree, VersionedAuthExtension,
    clear_extension_logs, is_core_wasm_module, is_wasm_component, load_codegen_from_dir,
    load_component_from_dir, load_dynamic_var_from_dir, load_exporter_from_dir,
    load_importer_from_dir, load_integration_from_dir, load_protocol_from_dir,
    load_transform_from_dir, load_ui_from_dir, load_versioned_auth_from_dir, recent_extension_logs,
    validate_ui_tree,
};
pub use data::{
    ComponentStylePayload, ICONS_BASIC_ID, IconPack, PackIcon, THEME_FOREST_ID, THEME_DAYLIGHT_ID,
    ThemePayload, load_all_component_styles, load_all_icon_packs, load_all_themes, load_icons,
    load_theme, parse_component_style, parse_component_styles, parse_hex_color, parse_icon_packs,
    parse_icons, parse_theme, parse_themes,
};
pub use dx::{
    CRASH_LOOP_THRESHOLD, CrashGuard, DevWatcher, EXTENSION_FAILURE_THRESHOLD,
    build_bug_report_url, extension_quarantine_reason, is_extension_quarantined,
    load_rollback_archive, record_extension_failure, record_extension_success,
    save_rollback_archive,
};
pub use error::{ExtensionError, Result};
pub use health::{ExtensionHealth, check_installed_payload};
pub use host::{
    AuthExtension, DEFAULT_FUEL, MAX_MODULE_BYTES, MAX_RESPONSE_HEADERS, REDACTED, SignRequest,
    SignResponse, Variables, load_auth_extension_from_dir, redact_body, redact_collection_json,
    redact_sign_request, redact_token_patterns, scrub_secret, validate_sign_response,
};
pub use host_budget::{
    DeadlineWatchdog, HostCallBudget, HostCallKind, KIND_HOOK_DEADLINE,
    MAX_COLLECTION_CALLS_PER_INVOCATION, MAX_HOST_BYTES_PER_INVOCATION,
    MAX_HOST_CALLS_PER_INVOCATION, MAX_HTTP_CALLS_PER_INVOCATION, MAX_LOG_CALLS_PER_INVOCATION,
    MAX_STORAGE_CALLS_PER_INVOCATION, RUN_ACTION_DEADLINE, SIGN_DEADLINE,
};
pub use http_allowlist::{
    HttpAllowlist, MAX_HTTP_HEADER_BYTES, MAX_HTTP_HEADERS, MAX_HTTP_REDIRECTS,
    MAX_HTTP_REQUEST_BODY_BYTES, MAX_HTTP_RESPONSE_BODY_BYTES, credential_header,
    sanitize_outbound_headers, validate_http_method,
};
pub use installed::{
    AUTO_UPDATE_INTERVAL_SECS, ApprovedInstall, ApprovedLocalInstall, AutoUpdateSkip,
    AutoUpdateSweep, InstallAction, InstallPlan, InstallSource, InstalledExtension,
    InstalledRegistry, LocalInstallPlan, SkippedUpdate, auto_update_due,
};
pub use local::{
    inspect_local_extension, install_local_extension, install_local_extension_checked,
};
pub use manifest::{
    Activation, ApiContract, ContributedCommand, ContributedMenu, ContributedSetting,
    ContributedSettingsPage, ContributedView, ExtensionKind, HOST_API_VERSION,
    HOST_API_VERSION_V0_4, Manifest, SUPPORTED_API_VERSIONS, SUPPORTED_API_VERSIONS_LABEL,
    ViewPlacement, api_version_compatible, parse_version, valid_extension_id, valid_license,
};
pub use permission::{Permission, UnknownPermission};
pub use registry::{
    DEFAULT_EXTENSION_IDS, DEFAULT_EXTENSION_PINS, OFFICIAL_CATALOG_URL, catalog_url_for_store,
    check_default_pin, cleanup_orphaned_staging, default_extension_pin, defaults_missing,
    download_and_install, download_and_install_with_trust, fetch_official_catalog,
    fetch_store_catalog, install_catalog_release, install_default_extensions,
    install_missing_default_extensions, install_package_bytes, installed_default_manifests,
    parse_registry_catalog, parse_store_catalog, verify_plan_trust,
};
pub use scan::{DiscoveredExtension, MANIFEST_FILE_NAME, ScanError, ScanReport, scan_extensions};
pub use snippets::{SNIPPETS_BASIC_ID, Snippet, load_snippets, parse_snippets};
pub use storage::{
    ExtensionStorage, MAX_STORAGE_KEY_BYTES, MAX_STORAGE_KEYS, MAX_STORAGE_VALUE_BYTES,
};
pub use store::{
    Catalog, CatalogCache, CatalogExtension, CatalogVersion, OFFICIAL_REGISTRY_STORE_ID,
    OFFICIAL_SIGNING_KEY_ID, OFFICIAL_SIGNING_PUBLIC_KEY, OFFICIAL_STORE_ID, OFFICIAL_STORE_URL,
    Signature, SignatureAlgorithm, Store, StoreKind, StoreRegistry, normalise_url, signed_payload,
    valid_checksum_sha256, valid_store_id, verify_checksum, verify_official_signature,
    verify_signature,
};
pub use trust::{
    CATALOG_SCHEMA_VERSION, CatalogTrustMetadata, ReleaseChannel, custom_store_auto_update_allowed,
    select_latest_for_channel, verify_pinned_custom_store_signature,
};
pub use v04_host::{
    MAX_UI_ACTION_TEXT_BYTES, MAX_UI_ACTIONS, MAX_V04_ACTION_BYTES, MAX_V04_PAYLOAD_BYTES,
    OutboundHttpHandler, UiAction, V04Extension, V04HostContext, V04SurfaceContext,
    load_v04_from_dir, validate_ui_actions,
};
pub use version::Version;
