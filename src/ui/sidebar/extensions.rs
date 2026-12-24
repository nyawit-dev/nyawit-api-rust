//! The Extensions panel (its own rail menu, VS Code style): the
//! catalog list with search, a detail page in the main area, and
//! the on/off switches. It used to live in Settings; Tuan moved it
//! out so extensions have a home of their own.
//!
//! The catalog has exactly one source: `nyawit_extensions::
//! catalog_extensions()` — the crate's built-in data extensions
//! (themes, icons, snippets) plus the example auth extension with its
//! real manifest id and standard permissions. This page keeps no
//! second, hand-written copy of ids, names, or permission labels; the
//! chips are the manifest permission spellings themselves.
//!
//! Honesty rule: a switch is only alive when flipping it does
//! something. Today that is the example auth extension — switched on,
//! its WASM guest really signs requests sent from a request tab, and
//! only those (see `app::request_ops`); the runner, CLI, MCP and the
//! other protocols are not signed, and the page says so. The data
//! extensions are listed with their manifests, but no application
//! surface consumes their payloads yet, so their switches render
//! disabled and the card says so instead of pretending. The choice
//! is the human's, recorded per extension id in the session
//! (`AppState::extension_enabled` holds only overrides of the
//! defaults, so a default can still change in a later release for
//! everyone who never touched the switch).
//!
//! Switching an extension on first asks, in its detail, with the
//! exact permissions shown (newly granted and no longer granted);
//! only confirming that approval is the grant, recorded as that
//! exact set (`AppState::extension_grants`) — the switch click
//! alone grants nothing. If a later build's manifest
//! declares a different set, the recorded grant no longer matches
//! and the switch reads off until the user switches it on again,
//! approving the new set — permissions never widen silently under
//! an old approval, and a session saved before grants were recorded
//! reads off for the same reason.
//!
//! The panel is VS Code shaped: Installed / Marketplace / Stores
//! tabs, a version choice before install, permissions approved
//! before anything installs, updates or rolls back, pin / update /
//! rollback, uninstall for marketplace extensions (built-ins only
//! disable), verified and source labels, and a Markdown README
//! preview in the detail. Its state is the `nyawit-extensions`
//! core model itself (`StoreRegistry` / `CatalogCache` /
//! `InstalledRegistry`, prepare → approve → apply), persisted in
//! the session. Default extensions download from the registry
//! and start enabled; every installed extension's switch is
//! live and persisted in its record.

use std::collections::{BTreeMap, BTreeSet};

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length, Padding};
use nyawit_extensions::{
    Catalog, CatalogCache, CatalogExtension, CatalogVersion, ExtensionKind, InstallAction,
    InstallPlan, InstallSource, InstalledExtension, InstalledRegistry, LocalInstallPlan, Manifest,
    Permission, Store, StoreKind, StoreRegistry, Version,
};

use crate::app::AppState;
use crate::message::{Message, SidebarMsg};
use crate::ui::components::button as btn;
use crate::ui::components::{field, hairline, scroll, tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, LINE_LG, LINE_MD, LINE_SM, RADIUS_SM, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_XL,
    SPACE_XS, TAB_STRIP_HEIGHT, TEXT_LG, TEXT_MD, TEXT_SM, TEXT_XL, Tokens, UI_FONT,
    UI_FONT_MEDIUM, line,
};

/// One catalog entry: the crate manifest plus how this build treats
/// it. Derived from the crate catalog on every call — cheap (a few
/// embedded JSON files) and impossible to drift from the host.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CatalogEntry {
    pub manifest: Manifest,
    /// On unless the user switches it off (or the reverse, for the
    /// sample: examples are opt-in, and switching one on is also the
    /// grant of its declared permissions).
    pub default_enabled: bool,
    /// Whether flipping the switch changes anything in this build.
    /// Only the wired-up auth sample is actionable; data extensions
    /// render a disabled switch until a surface consumes them.
    pub actionable: bool,
}

impl CatalogEntry {
    pub fn id(&self) -> &str {
        &self.manifest.id
    }
}

/// The catalog: the crate's built-ins plus the example auth extension.
/// Built once from the crate and cached, so the view can borrow it.
pub(crate) fn catalog() -> &'static [CatalogEntry] {
    static CATALOG: std::sync::LazyLock<Vec<CatalogEntry>> = std::sync::LazyLock::new(|| {
        // No built-in catalog data ships with the app: themes,
        // icons, snippets and the rest are downloaded from the
        // nyawit-extensions registry. Only the example auth guest
        // (a default extension from that registry) keeps a local
        // switch entry so its grant can be approved here.
        vec![CatalogEntry {
            manifest: nyawit_extensions::example_auth_manifest(),
            default_enabled: false,
            actionable: true,
        }]
    });
    &CATALOG
}

/// The catalog entry for `id`, if this build lists it.
pub(crate) fn builtin(id: &str) -> Option<&'static CatalogEntry> {
    catalog().iter().find(|ext| ext.id() == id)
}

/// Ids the pre-catalog page used, mapped to the manifest ids that
/// replaced them, so a session saved by that build keeps the user's
/// choice (the auth sample above all) instead of silently resetting.
const LEGACY_IDS: [(&str, &str); 4] = [
    ("hutan-malam-theme", "dev.nyawit.theme-hutan"),
    ("nyawit-icons", "dev.nyawit.icons-dasar"),
    ("request-snippets", "dev.nyawit.snippets-dasar"),
    ("example-auth", nyawit_extensions::EXAMPLE_AUTH_ID),
];

/// The current catalog id for `id` — itself when listed, the mapped
/// id for a legacy one, `None` for anything this build does not list.
pub(crate) fn canonical_id(id: &str) -> Option<String> {
    if builtin(id).is_some() || nyawit_extensions::DEFAULT_EXTENSION_IDS.contains(&id) {
        return Some(id.to_owned());
    }
    LEGACY_IDS
        .iter()
        .find(|(legacy, _)| *legacy == id)
        .map(|(_, current)| (*current).to_owned())
}

/// The permission spellings `ext`'s manifest declares, sorted: the
/// set a grant is bound to.
pub(crate) fn declared_permissions(ext: &CatalogEntry) -> Vec<String> {
    let mut declared: Vec<String> = ext
        .manifest
        .permissions
        .iter()
        .map(|permission| permission.as_str().to_owned())
        .collect();
    declared.sort();
    declared
}

/// Whether the recorded grant for `ext` is exactly the permission
/// set its manifest declares now. Order does not matter; any added,
/// removed, renamed or unrecorded permission is a mismatch.
pub(crate) fn grant_matches(grants: &BTreeMap<String, Vec<String>>, ext: &CatalogEntry) -> bool {
    let Some(recorded) = grants.get(ext.id()) else {
        return false;
    };
    let mut recorded = recorded.clone();
    recorded.sort();
    recorded.dedup();
    recorded == declared_permissions(ext)
}

/// The recorded grant for `ext` as permissions, when it still
/// matches the manifest — the grant the host is loaded under, never
/// a fresh copy of whatever the manifest declares today.
pub(crate) fn granted_permissions(
    grants: &BTreeMap<String, Vec<String>>,
    ext: &CatalogEntry,
) -> Option<Vec<nyawit_extensions::Permission>> {
    if !grant_matches(grants, ext) {
        return None;
    }
    grants
        .get(ext.id())?
        .iter()
        .map(|spelling| spelling.parse().ok())
        .collect()
}

/// Whether `ext` is on: the user's recorded choice when there is one,
/// the catalog default otherwise — and, for an actionable entry,
/// only while the recorded grant still matches the manifest's
/// permission set. A changed set (or a pre-grant session) reads off
/// until the user approves again. For a non-actionable entry this
/// is only the recorded intent; nothing consumes it yet.
pub(crate) fn is_enabled(
    overrides: &BTreeMap<String, bool>,
    grants: &BTreeMap<String, Vec<String>>,
    ext: &CatalogEntry,
) -> bool {
    let chosen = overrides
        .get(ext.id())
        .copied()
        .unwrap_or(ext.default_enabled);
    chosen && (!ext.actionable || grant_matches(grants, ext))
}

/// Whether `ext` was switched on under a permission set its
/// manifest no longer declares (or before grants were recorded):
/// the switch is off and the card asks for a fresh approval.
pub(crate) fn needs_reapproval(
    overrides: &BTreeMap<String, bool>,
    grants: &BTreeMap<String, Vec<String>>,
    ext: &CatalogEntry,
) -> bool {
    ext.actionable
        && overrides
            .get(ext.id())
            .copied()
            .unwrap_or(ext.default_enabled)
        && !grant_matches(grants, ext)
}

/// Whether the example auth extension is switched on — the one switch
/// with a live effect, checked on the send path. Switching it on is
/// also the user's grant of the permissions its manifest declares,
/// bound to that set (see [`grant_matches`]).
pub(crate) fn example_auth_enabled(
    overrides: &BTreeMap<String, bool>,
    grants: &BTreeMap<String, Vec<String>>,
) -> bool {
    builtin(nyawit_extensions::EXAMPLE_AUTH_ID)
        .is_some_and(|ext| is_enabled(overrides, grants, ext))
}

/// Make the installed record the single source of truth for the
/// example auth switch once the default package is installed:
/// enabled with exactly the declared grant signs, anything else
/// (disabled, or a grant that no longer matches the manifest)
/// reads off and revokes. With no record yet, the built-in
/// opt-in flow above is left untouched. Safe mode and corrupt
/// payloads always force signing off and revoke the grant map
/// without mutating the record's stored `enabled` flag.
pub(crate) fn sync_example_auth_maps(
    overrides: &mut BTreeMap<String, bool>,
    grants: &mut BTreeMap<String, Vec<String>>,
    record: Option<&InstalledExtension>,
    safe_mode: bool,
    healthy: bool,
) {
    let Some(record) = record else {
        return;
    };
    let id = nyawit_extensions::EXAMPLE_AUTH_ID;
    let declared = builtin(id).map_or_default(declared_permissions);
    let mut granted: Vec<String> = record
        .granted_permissions
        .iter()
        .map(|permission| permission.as_str().to_owned())
        .collect();
    granted.sort();
    if !safe_mode && healthy && record.enabled && granted == declared {
        overrides.insert(id.to_owned(), true);
        grants.insert(id.to_owned(), declared);
    } else {
        overrides.insert(id.to_owned(), false);
        grants.remove(id);
    }
}

/// JavaScript snippets from every enabled, healthy snippet pack
/// (including multi-capability extensions declaring `snippets`),
/// cached by pack state so the view never re-reads disk per frame.
type SnippetCacheEntry = (
    String,
    Option<std::time::SystemTime>,
    Option<std::time::SystemTime>,
    Version,
    Vec<nyawit_extensions::Permission>,
);
type SnippetCache = Option<(Vec<SnippetCacheEntry>, Vec<nyawit_extensions::Snippet>)>;

pub(crate) fn enabled_script_snippets(state: &AppState) -> Vec<nyawit_extensions::Snippet> {
    static CACHE: std::sync::Mutex<SnippetCache> = std::sync::Mutex::new(None);
    let dir = state.data_dir.join("extensions");
    let mut records: Vec<&InstalledExtension> = state
        .extension_ui
        .installed
        .extensions()
        .iter()
        .filter(|record| state.extension_ui.installed.effective_enabled(&record.id))
        .filter(|record| {
            record.kind == ExtensionKind::Snippets
                || nyawit_extensions::Manifest::from_path(
                    &dir.join(&record.id).join("extension.toml"),
                )
                .is_ok_and(|manifest| manifest.has_capability(ExtensionKind::Snippets))
        })
        .collect();
    records.sort_by_key(|record| {
        (
            usize::from(record.id != nyawit_extensions::SNIPPETS_DASAR_ID),
            record.id.as_str(),
        )
    });
    if records.is_empty() {
        return Vec::new();
    }
    let key: Vec<SnippetCacheEntry> = records
        .iter()
        .map(|record| {
            let ext_dir = dir.join(&record.id);
            let manifest_path = ext_dir.join("extension.toml");
            let snippets_file = nyawit_extensions::Manifest::from_path(&manifest_path)
                .ok()
                .and_then(|manifest| manifest.snippets_path().map(str::to_owned))
                .unwrap_or_else(|| "snippets.json".to_owned());
            let modified = std::fs::metadata(ext_dir.join(snippets_file))
                .and_then(|meta| meta.modified())
                .ok();
            let manifest_modified = std::fs::metadata(&manifest_path)
                .and_then(|meta| meta.modified())
                .ok();
            (
                record.id.clone(),
                modified,
                manifest_modified,
                record.version,
                record.granted_permissions.clone(),
            )
        })
        .collect();
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((cached_key, snippets)) = cache.as_ref()
        && *cached_key == key
    {
        return snippets.clone();
    }
    let mut snippets: Vec<nyawit_extensions::Snippet> = Vec::new();
    for record in records {
        if nyawit_extensions::check_installed_payload(&dir, record).is_healthy()
            && let Ok(pack) = nyawit_extensions::load_snippets(&dir, &record.id)
        {
            snippets.extend(
                pack.into_iter()
                    .filter(|snippet| snippet.language.eq_ignore_ascii_case("javascript")),
            );
        }
    }
    *cache = Some((key, snippets.clone()));
    snippets
}

/// Whether `ext` matches the panel search text (name, id, author,
/// kind, description; case-insensitive, empty matches all).
pub(crate) fn matches_query(ext: &CatalogEntry, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || [
            ext.manifest.name.as_str(),
            ext.manifest.id.as_str(),
            ext.manifest.author.as_str(),
            ext.manifest.kind.as_str(),
            ext.manifest.description.as_str(),
        ]
        .iter()
        .any(|field| field.to_lowercase().contains(&query))
}

/// Which section of the Extensions panel is showing (VS Code's
/// Installed / Marketplace split, plus the stores that feed the
/// marketplace).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ExtTab {
    #[default]
    Installed,
    Marketplace,
    Stores,
}

impl ExtTab {
    pub fn label(self) -> &'static str {
        match self {
            ExtTab::Installed => "Installed",
            ExtTab::Marketplace => "Marketplace",
            ExtTab::Stores => "Stores",
        }
    }
}

/// A destructive or permission-granting action waiting for the
/// user's explicit confirmation in the detail page (or, for a
/// store, in the Stores tab). Nothing installs, updates, rolls
/// back, uninstalls or disappears until this is confirmed.
///
/// Install/update/rollback carry the whole core [`InstallPlan`]
/// that was shown: the exact version, the exact permission set and
/// the added permissions being approved. Confirming re-prepares
/// the plan from the current catalog and refuses to apply if it no
/// longer matches what was shown (see the update handler), so a
/// catalog that changed under the dialog can never widen the grant
/// silently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExtConfirm {
    /// Install, update or roll back exactly as this plan says;
    /// `rollback` only picks the wording (the plan's action is a
    /// version change either way). `shown_record` is the installed
    /// record as it stood when the plan was shown (`None` for a
    /// fresh install): confirming re-checks both, so a pin, grant,
    /// source or rollback target that moved under the dialog is
    /// asked about again, not silently carried along.
    Plan {
        plan: Box<InstallPlan>,
        rollback: bool,
        shown_record: Option<Box<InstalledExtension>>,
    },
    /// Uninstall exactly this record (marketplace extensions
    /// only; built-ins can only be disabled). The whole record is
    /// the snapshot: version, source, grant, pin and rollback
    /// target alike — any change under the dialog re-asks.
    Uninstall { record: Box<InstalledExtension> },
    /// Remove exactly this custom store (the official store is
    /// built in and cannot be removed), with the number of
    /// extensions installed from it as shown.
    RemoveStore {
        store: Box<Store>,
        installed_from: usize,
    },
    /// Install a dev/local extension from `source_dir`, exactly
    /// as this plan says. Confirming re-inspects the folder and
    /// re-prepares the plan, so a manifest that changed under
    /// the dialog is asked about again; the files are copied
    /// only after that re-check passes.
    Local {
        plan: Box<LocalInstallPlan>,
        source_dir: std::path::PathBuf,
        shown_record: Option<Box<InstalledExtension>>,
    },
    /// Switch a built-in on, granting exactly these permissions.
    /// The switch click only asks; this confirmation is the grant,
    /// so no permission is ever granted by the same click that
    /// first reveals it. Name and version are part of the facts
    /// shown and re-checked on confirm.
    BuiltinGrant {
        id: String,
        name: String,
        version: String,
        permissions: Vec<String>,
        /// The grant recorded when this was asked (empty when
        /// none), so the diff and the re-check have both sides.
        shown_grant: Vec<String>,
    },
}

impl ExtConfirm {
    /// The extension this confirmation is about, if any.
    pub fn extension_id(&self) -> Option<&str> {
        match self {
            ExtConfirm::Plan { plan, .. } => Some(&plan.id),
            ExtConfirm::Uninstall { record } => Some(&record.id),
            ExtConfirm::RemoveStore { .. } => None,
            ExtConfirm::Local { plan, .. } => Some(&plan.manifest.id),
            ExtConfirm::BuiltinGrant { id, .. } => Some(id),
        }
    }
}

/// The permission change a plan makes against the current grant:
/// `(newly granted, no longer granted)`. A fresh install grants
/// everything it declares and revokes nothing; an update or
/// rollback can do both at once, and the approval shows both
/// sides — a permission the new version drops stops being
/// granted, which is a fact the user approves too.
pub(crate) fn permission_diff(
    record: Option<&InstalledExtension>,
    plan: &InstallPlan,
) -> (Vec<Permission>, Vec<Permission>) {
    let removed = record.map_or_else(Vec::new, |record| {
        record
            .granted_permissions
            .iter()
            .copied()
            .filter(|permission| !plan.permissions.contains(permission))
            .collect()
    });
    (plan.added_permissions.clone(), removed)
}

// ── Stores, marketplace catalog and installed state (core model) ─
//
// The panel state *is* the `nyawit-extensions` core model, not a
// local copy of it: [`StoreRegistry`] (official + custom stores),
// [`CatalogCache`] (the last catalog per store) and
// [`InstalledRegistry`] (installed records, pins, grants, rollback
// targets). Installs run the core flow —
// `prepare_install`/`prepare_rollback` → the user approves the
// plan's added permissions → `approve` → `apply_install` — so the
// permission matrix, yanked/API checks, pin semantics and
// rollback bookkeeping cannot drift from the core.
//
// The installed switch is live: it flips the record's persisted
// `enabled` flag (defaults start enabled), and consumers — the
// example-auth signer, the snippet insert row — read that flag.

/// The panel's persisted state: the core registries, verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtUiState {
    pub stores: StoreRegistry,
    pub catalogs: CatalogCache,
    pub installed: InstalledRegistry,
    /// Registry catalog fetch state (never persisted).
    pub catalog_status: CatalogStatus,
    /// Corrupt payloads by extension id, reason fit to show.
    /// Recomputed from disk (boot, panel open, after downloads);
    /// never persisted — the disk is the truth, not the session.
    pub corrupt: BTreeMap<String, String>,
    /// Unix seconds of the last automatic update check that
    /// reached the catalog. Persisted, so the periodic check
    /// keeps its interval across restarts.
    pub auto_update_last_check_unix: Option<u64>,
    /// `(id, latest version)` updates already notified outside
    /// the panel, so a pinned/approval-needed update is announced
    /// once per version, not every check. Persisted.
    pub notified_updates: BTreeSet<(String, Version)>,
    /// A repair waiting for the catalog to load (the one click
    /// happened before any catalog fetch). Never persisted.
    pub pending_repair: Option<String>,
    /// Extensions whose repair/auto-update archive is downloading
    /// right now; a second click/check for one is refused.
    /// Never persisted.
    pub maintenance_in_flight: BTreeSet<String>,
    /// An automatic update catalog fetch is running.
    /// Never persisted.
    pub auto_check_in_flight: bool,
    /// Repair/auto-update plans whose archive is downloading,
    /// applied to the record only after the verified download
    /// lands — a failed download never moves the record.
    /// Never persisted.
    pub maintenance_plans: BTreeMap<String, InstallPlan>,
    /// Extensions whose confirmed manual install/update/
    /// rollback archive is downloading right now. Together with
    /// `maintenance_in_flight` this is the per-extension busy
    /// set: while either holds an id, no second install,
    /// repair, local override or uninstall for that id may
    /// start — they would race the same staging folder and
    /// record. Never persisted.
    pub downloads_in_flight: BTreeSet<String>,
    /// User-configured values for extension-contributed `[[settings]]`,
    /// keyed by `extension_id -> setting_key -> value`. Persisted in session.
    pub settings_values: BTreeMap<String, BTreeMap<String, String>>,
    /// Active theme variant chosen in Settings -> Appearance:
    /// `(extension_id, relative_theme_path)`. `None` means the built-in theme
    /// (`AppState::theme_idx`) is active. Persisted in session.
    pub active_theme: Option<(String, String)>,
    /// Active icon pack variant chosen in Settings -> Appearance:
    /// `(extension_id, relative_icons_path)`. `None` means built-in icons.
    /// Persisted in session.
    pub active_icons: Option<(String, String)>,
    /// Active component style pack chosen in Settings -> Appearance:
    /// `(extension_id, relative_components_path)`. `None` means built-in metrics.
    /// Persisted in session.
    pub active_component_style: Option<(String, String)>,
    /// Per-request `auth` extension selector, keyed by saved `request_id`
    /// (or `tab.id` for unsaved tabs). `None`/absent = apply all active
    /// `auth` extensions; `"none"` = skip extension signing; otherwise the
    /// exact extension id to apply. Persisted in session.
    pub request_auth_override: BTreeMap<String, String>,
    /// User-approved HTTPS domain allowlist per `network` extension (`v0.3.0`).
    /// Persisted in session.
    pub http_allowlist: BTreeMap<String, Vec<String>>,
    /// User-approved scoped collection ids per `collections.read/write`
    /// extension (`v0.3.0`). Persisted in session.
    pub allowed_collections: BTreeMap<String, Vec<String>>,
    /// All theme variants contributed by enabled, healthy `theme` extensions
    /// (populated by `apply_data_extensions`, never persisted):
    /// `(extension_id, rel_path, display_name, payload)`.
    pub available_themes: Vec<(String, String, String, nyawit_extensions::ThemePayload)>,
    /// All icon pack variants contributed by enabled, healthy `icons`
    /// extensions (populated by `apply_data_extensions`, never persisted):
    /// `(extension_id, rel_path, display_name, pack)`.
    pub available_icons: Vec<(String, String, String, nyawit_extensions::IconPack)>,
    /// All component style variants contributed by enabled, healthy `component`
    /// extensions (populated by `apply_data_extensions`, never persisted):
    /// `(extension_id, rel_path, display_name, payload)`.
    pub available_component_styles:
        Vec<(String, String, String, nyawit_extensions::ComponentStylePayload)>,
}

/// Whether store catalogs have been fetched this session.
/// `Cached` means the marketplace is showing the persisted
/// catalog cache from a previous session (offline browsing);
/// opening the panel refreshes it, and a failed refresh keeps
/// the cached catalogs instead of emptying the marketplace.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum CatalogStatus {
    #[default]
    NotLoaded,
    Cached,
    Loading,
    Loaded,
    Failed(String),
}

impl Default for ExtUiState {
    fn default() -> Self {
        Self {
            stores: StoreRegistry::new(),
            catalogs: CatalogCache::new(),
            installed: InstalledRegistry::new(),
            catalog_status: CatalogStatus::NotLoaded,
            corrupt: BTreeMap::new(),
            auto_update_last_check_unix: None,
            notified_updates: BTreeSet::new(),
            pending_repair: None,
            maintenance_in_flight: BTreeSet::new(),
            auto_check_in_flight: false,
            maintenance_plans: BTreeMap::new(),
            downloads_in_flight: BTreeSet::new(),
            settings_values: BTreeMap::new(),
            active_theme: None,
            active_icons: None,
            active_component_style: None,
            request_auth_override: BTreeMap::new(),
            http_allowlist: BTreeMap::new(),
            allowed_collections: BTreeMap::new(),
            available_themes: Vec::new(),
            available_icons: Vec::new(),
            available_component_styles: Vec::new(),
        }
    }
}

impl ExtUiState {
    /// Whether nothing differs from a fresh install (the session
    /// then saves nothing for the panel).
    pub fn is_default(&self) -> bool {
        let default = Self::default();
        self.stores == default.stores
            && self.installed == default.installed
            && self.catalogs.catalogs().is_empty()
            && self.auto_update_last_check_unix.is_none()
            && self.notified_updates.is_empty()
            && self.settings_values.is_empty()
            && self.active_theme.is_none()
            && self.active_icons.is_none()
            && self.active_component_style.is_none()
            && self.request_auth_override.is_empty()
            && self.http_allowlist.is_empty()
            && self.allowed_collections.is_empty()
    }

    pub fn store(&self, id: &str) -> Option<&Store> {
        self.stores.get(id)
    }

    /// Source label for an installed record, from its recorded
    /// source (the store may be gone; its kind at install time is
    /// kept in the record). The recorded kind is honoured, not
    /// just the id: a store now registered under that id with a
    /// different kind is a different store than the one this was
    /// installed from, and a record whose id and kind disagree
    /// never borrows the official store's name.
    pub fn record_source_label(&self, record: &InstalledExtension) -> String {
        self.install_source_label(&record.source)
    }

    /// Source label for any recorded/planned source, with its
    /// kind spelled out so official and custom can never be
    /// confused for one another.
    pub fn install_source_label(&self, source: &InstallSource) -> String {
        match source {
            InstallSource::Builtin => "Built-in".to_owned(),
            InstallSource::Local => "Local".to_owned(),
            InstallSource::Store {
                store_id,
                store_kind,
            } => {
                let official_id = store_id == nyawit_extensions::OFFICIAL_STORE_ID;
                if official_id != (*store_kind == StoreKind::Official) {
                    return "Unknown store (recorded source disagrees with itself)".to_owned();
                }
                match self.store(store_id) {
                    Some(store) if store.kind == *store_kind => match store_kind {
                        StoreKind::Official => format!("{} (official store)", store.name),
                        StoreKind::Custom => {
                            format!("{} (custom store, unverified)", store.name)
                        }
                    },
                    _ => match store_kind {
                        StoreKind::Official => "Nyawit Official (official store)".to_owned(),
                        StoreKind::Custom => "Removed store (custom, unverified)".to_owned(),
                    },
                }
            }
        }
    }

    pub fn installed(&self, id: &str) -> Option<&InstalledExtension> {
        self.installed.get(id)
    }

    /// Flip an installed extension's switch. The record persists
    /// in the session, so the choice survives restarts; fresh
    /// installs and downloaded defaults start enabled.
    pub fn set_installed_enabled(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        self.installed
            .set_enabled(id, enabled)
            .map_err(|error| error.to_string())
    }

    /// The official store's catalog, while that store is
    /// enabled. Kept for callers that specifically mean the
    /// official catalog (the automatic-update sweep); the
    /// marketplace itself offers every enabled store's catalog
    /// (see [`Self::offered_catalogs`]).
    pub fn catalog(&self) -> Option<&Catalog> {
        let official = self.stores.get(nyawit_extensions::OFFICIAL_STORE_ID)?;
        if !official.enabled {
            return None;
        }
        self.catalogs.get(nyawit_extensions::OFFICIAL_STORE_ID)
    }

    /// Every enabled store with a catalog (fetched this session
    /// or restored from the persisted cache), official first.
    /// A disabled store offers nothing; its cached catalog is
    /// kept for when it is re-enabled, and its installed
    /// extensions stay installed either way.
    pub fn offered_catalogs(&self) -> Vec<(&Store, &Catalog)> {
        self.stores
            .enabled_stores()
            .filter_map(|store| self.catalogs.get(&store.id).map(|catalog| (store, catalog)))
            .collect()
    }

    /// The catalog of one store, offered only while the store
    /// exists and is enabled.
    pub fn offered_catalog(&self, store_id: &str) -> Option<(&Store, &Catalog)> {
        let store = self.stores.get(store_id)?;
        if !store.enabled {
            return None;
        }
        self.catalogs.get(store_id).map(|catalog| (store, catalog))
    }

    /// The marketplace listing for `id` and the store offering
    /// it. When several stores list the same id, the copy that
    /// wins is the installed record's own store first, then the
    /// official store, then custom stores in registration
    /// order — a custom store can never shadow the official
    /// listing of an id, and an installed copy keeps updating
    /// through its own store.
    pub fn market_listing(&self, id: &str) -> Option<(&Store, &Catalog, &CatalogExtension)> {
        let record_store = self
            .installed(id)
            .and_then(|record| record.source.store_id().map(str::to_owned));
        let mut candidates: Vec<(&Store, &Catalog, &CatalogExtension)> = self
            .offered_catalogs()
            .into_iter()
            .filter_map(|(store, catalog)| catalog.get(id).map(|entry| (store, catalog, entry)))
            .collect();
        candidates.sort_by_key(|(store, _, _)| {
            if record_store.as_deref() == Some(store.id.as_str()) {
                0
            } else if store.is_official() {
                1
            } else {
                2
            }
        });
        candidates.into_iter().next()
    }

    /// One marketplace listing by id, from the offered catalogs.
    pub fn market_entry(&self, id: &str) -> Option<&CatalogExtension> {
        self.market_listing(id).map(|(_, _, entry)| entry)
    }

    /// Every marketplace listing, one per extension id (see
    /// [`Self::market_listing`] for which store wins a
    /// duplicate id), in store order.
    pub fn market_listings(&self) -> Vec<(&Store, &CatalogExtension)> {
        let mut seen: Vec<String> = Vec::new();
        let mut listings = Vec::new();
        for (store, catalog) in self.offered_catalogs() {
            for entry in &catalog.extensions {
                if seen.contains(&entry.id) {
                    continue;
                }
                if self
                    .market_listing(&entry.id)
                    .is_some_and(|(winner, _, _)| winner.id == store.id)
                {
                    seen.push(entry.id.clone());
                    listings.push((store, entry));
                }
            }
        }
        listings
    }

    /// The store kind a plan for the official catalog is
    /// prepared under.
    pub fn catalog_store_kind(&self) -> StoreKind {
        self.stores
            .get(nyawit_extensions::OFFICIAL_STORE_ID)
            .map_or(StoreKind::Official, |store| store.kind)
    }

    /// The catalog an install/update/rollback/repair of `id`
    /// must be prepared from: the installed copy's own store
    /// (never another store's, which would rewrite its recorded
    /// source), or the winning listing's store for a fresh
    /// install. A local/built-in copy has no store catalog:
    /// switching to a store copy is uninstall + install, said
    /// out loud.
    fn catalog_for(&self, id: &str) -> Result<(&Store, &Catalog), String> {
        if let Some(record) = self.installed(id) {
            return match record.source.store_id() {
                Some(store_id) => self.offered_catalog(store_id).ok_or_else(|| {
                    format!(
                        "The catalog of {} is not available (the store is disabled, removed, or its catalog could not be loaded), so {} cannot change version here.",
                        self.record_source_label(record),
                        record.name
                    )
                }),
                None => Err(format!(
                    "{} was installed from {}, not from a store, so it cannot update, roll back or be repaired from a store catalog. Uninstall it first if you want to install it from a store instead.",
                    record.name,
                    self.record_source_label(record)
                )),
            };
        }
        self.market_listing(id)
            .map(|(store, catalog, _)| (store, catalog))
            .ok_or_else(|| "The marketplace catalog is not available.".to_owned())
    }

    /// Repair a restored state without losing installed records:
    /// the official store is restored unmodified if a hand-edited
    /// session repointed or dropped it, invalid/duplicate custom
    /// stores are dropped, catalogs for removed stores are
    /// dropped, and every installed record that is itself valid
    /// survives — including records whose extension or version
    /// the current catalog no longer lists (a catalog change must
    /// never uninstall anything). Only duplicate ids, records
    /// claiming to be built-in (built-ins are managed from the
    /// crate catalog) and records failing core validation drop.
    pub fn sanitized(self) -> Self {
        let mut stores = StoreRegistry::new();
        // The official store always exists. Only an intact
        // official record (right id, kind, name and URL) that the
        // user explicitly disabled stays disabled; a missing or
        // tampered record is restored enabled and unmodified —
        // "absent" must never be read as "the user turned it
        // off", or the official store silently disappears from
        // the marketplace.
        let official = Store::official();
        let explicitly_disabled = self
            .stores
            .get(nyawit_extensions::OFFICIAL_STORE_ID)
            .is_some_and(|store| {
                store.is_official()
                    && store.name == official.name
                    && store.url == official.url
                    && !store.enabled
            });
        if explicitly_disabled {
            let _ = stores.set_enabled(nyawit_extensions::OFFICIAL_STORE_ID, false);
        }
        for store in self.stores.stores() {
            if store.kind == StoreKind::Custom && store.id != nyawit_extensions::OFFICIAL_STORE_ID {
                let _ = stores.add_custom(store.clone());
            }
        }
        // The persisted catalog cache is restored for offline
        // browsing, but only after re-validation against the
        // repaired stores: a catalog for a removed store, or a
        // hand-edited one that no longer validates at its
        // store's integrity bar, is dropped. A custom store's
        // catalog can never restore a verified label. Opening
        // the panel refreshes the cache; it is never frozen.
        let mut catalogs = CatalogCache::new();
        for catalog in self.catalogs.catalogs() {
            let Some(store) = stores.get(&catalog.store_id) else {
                continue;
            };
            let mut catalog = catalog.clone();
            if !store.is_official() {
                for extension in &mut catalog.extensions {
                    extension.verified = false;
                }
            }
            // A fetch timestamp in the future (clock skew, or a
            // hand-edited session) would make every freshly
            // fetched catalog read as "older than the cache"
            // and freeze this copy in place. Drop the stamp:
            // the catalog stays browsable offline, and the next
            // successful fetch replaces it.
            let now_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs());
            if catalog
                .fetched_at_unix
                .is_some_and(|fetched| fetched > now_unix)
            {
                catalog.fetched_at_unix = None;
            }
            if catalog.validate(store).is_ok() {
                catalogs.put(catalog);
            }
        }
        let catalog_status = if catalogs.catalogs().is_empty() {
            CatalogStatus::NotLoaded
        } else {
            CatalogStatus::Cached
        };
        let mut installed = InstalledRegistry::new();
        for record in self.installed.extensions() {
            // The example-auth default is a real installed record
            // (downloaded from the registry) even though it also
            // has a built-in switch entry; dropping it here made
            // its switch vanish on every restart.
            if record.is_builtin() {
                continue;
            }
            let _ = installed.register(record.clone());
        }
        if self.installed.safe_mode() {
            installed.enter_safe_mode();
        }
        Self {
            stores,
            catalogs,
            installed,
            catalog_status,
            corrupt: BTreeMap::new(),
            auto_update_last_check_unix: self.auto_update_last_check_unix,
            notified_updates: self.notified_updates,
            pending_repair: None,
            maintenance_in_flight: BTreeSet::new(),
            auto_check_in_flight: false,
            maintenance_plans: BTreeMap::new(),
            downloads_in_flight: BTreeSet::new(),
            settings_values: self.settings_values,
            active_theme: self.active_theme,
            active_icons: self.active_icons,
            active_component_style: self.active_component_style,
            request_auth_override: self.request_auth_override,
            http_allowlist: self.http_allowlist,
            allowed_collections: self.allowed_collections,
            available_themes: Vec::new(),
            available_icons: Vec::new(),
            available_component_styles: Vec::new(),
        }
    }

    /// Add a custom store through the core registry. Stricter
    /// than the core on purpose: the form only accepts HTTPS
    /// URLs (the core's HTTP-on-localhost allowance is for
    /// developer tooling, not this form), with no embedded
    /// credentials and no fragment. A custom store stays
    /// unverified — its catalog is fetched (from its URL, or
    /// `index.json` under it) and cached like the official
    /// one, but nothing it publishes is ever labelled
    /// verified, and the Stores tab labels it so.
    #[cfg(test)]
    pub fn add_store(&mut self, name: &str, url: &str) -> Result<String, String> {
        self.add_store_with_key(name, url, None)
    }

    /// Add a custom store with an optional user-pinned Ed25519 public key
    /// (base64, 32 raw bytes). When supplied, invalid keys are refused before
    /// the store is added.
    pub fn add_store_with_key(
        &mut self,
        name: &str,
        url: &str,
        pinned_public_key: Option<&str>,
    ) -> Result<String, String> {
        let (name, url) = validate_store_form(name, url)?;
        let mut store = Store::custom(&name, &url).map_err(|error| error.to_string())?;
        if let Some(key) = pinned_public_key.map(str::trim).filter(|k| !k.is_empty()) {
            use base64::Engine as _;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(key)
                .map_err(|e| format!("Invalid pinned Ed25519 public key base64: {e}"))?;
            if decoded.len() != 32 {
                return Err("Pinned Ed25519 public key must decode to 32 bytes.".to_owned());
            }
            store.pinned_public_key = Some(key.to_owned());
        }
        let id = store.id.clone();
        self.stores
            .add_custom(store)
            .map_err(|error| error.to_string())?;
        Ok(id)
    }

    /// Remove a custom store through the core registry (the
    /// official store refuses there). Extensions installed from
    /// the store stay installed; their source reads
    /// "Removed store" until uninstalled.
    pub fn remove_store(&mut self, id: &str) -> Result<Store, String> {
        let removed = self.stores.remove(id).map_err(|error| error.to_string())?;
        self.catalogs.remove(id);
        Ok(removed)
    }

    /// Enable or disable a store (the official one included):
    /// a disabled store offers nothing in the marketplace.
    pub fn set_store_enabled(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        self.stores
            .set_enabled(id, enabled)
            .map_err(|error| error.to_string())
    }

    /// Prepare installing `id` at `version` (or the latest
    /// installable release) from the offered catalog — core
    /// `prepare_install`, read-only until approved and applied.
    pub fn prepare_install(
        &self,
        id: &str,
        version: Option<Version>,
    ) -> Result<InstallPlan, String> {
        let (store, catalog) = self.catalog_for(id)?;
        self.installed
            .prepare_install(catalog, store.kind, id, version)
            .map_err(|error| error.to_string())
    }

    /// Prepare rolling `id` back to its recorded previous
    /// version — core `prepare_rollback`, so the rollback goes
    /// through the same approval as any version change.
    pub fn prepare_rollback(&self, id: &str) -> Result<InstallPlan, String> {
        let (store, catalog) = self.catalog_for(id)?;
        self.installed
            .prepare_rollback(catalog, store.kind, id)
            .map_err(|error| error.to_string())
    }

    /// Prepare repairing `id` (re-download exactly the installed
    /// version from its own store) — core `prepare_repair`, so
    /// the version, pin, switch and rollback target cannot move
    /// and a widened permission set rides in `added_permissions`
    /// for the approval instead of being granted by the click.
    pub fn prepare_repair(&self, id: &str) -> Result<InstallPlan, String> {
        let (store, catalog) = self.catalog_for(id)?;
        self.installed
            .prepare_repair(catalog, store.kind, id)
            .map_err(|error| error.to_string())
    }

    /// One automatic update sweep over the offered catalog, per
    /// the core: signed, permission-neutral, unpinned plans to
    /// apply unattended, plus every other available update with
    /// the reason it needs the user (pin, added permissions,
    /// unsigned, safe mode, kind change).
    pub fn auto_update_sweep(&self) -> Option<nyawit_extensions::AutoUpdateSweep> {
        Some(
            self.installed
                .auto_update_sweep(self.catalog()?, self.catalog_store_kind()),
        )
    }

    /// Why `id`'s payload on disk is corrupt, when the last
    /// health check found it so.
    pub fn corrupt_reason(&self, id: &str) -> Option<&str> {
        self.corrupt.get(id).map(String::as_str)
    }

    /// Whether an archive for `id` is downloading right now
    /// (manual confirm, repair or automatic update). A second
    /// mutating action for the same id must wait: concurrent
    /// installs race the staging folder, the swap and the
    /// record, and an uninstall mid-download would leave the
    /// landed payload orphaned without a record.
    pub fn extension_busy(&self, id: &str) -> bool {
        self.maintenance_in_flight.contains(id) || self.downloads_in_flight.contains(id)
    }

    /// Approve and apply a confirmed plan, after re-preparing it
    /// from the current catalog and checking it still matches
    /// what the user was shown — the whole plan, every fact:
    /// name, kind, action, version, current version, source,
    /// verified label, download URL, checksum, signature, size
    /// and both permission sets. The installed record must also
    /// still be the one that was shown (`shown_record`), so a
    /// pin, grant, source, enabled flag or rollback target that
    /// moved under the dialog re-asks instead of being carried
    /// along. A mismatch applies nothing and returns the fresh
    /// plan so the dialog can ask again with the new facts.
    /// Applying records the approved choice; the caller then
    /// downloads the archive, verifies its checksum, and
    /// reports the outcome in the panel notice.
    /// Re-prepare a shown plan from the current catalog and
    /// check it still matches what the user was shown, without
    /// applying anything. Repair uses this and applies only
    /// after its verified download lands.
    pub fn recheck_plan(
        &self,
        shown: &InstallPlan,
        rollback: bool,
        shown_record: Option<&InstalledExtension>,
    ) -> Result<InstallPlan, ApplyRefused> {
        let fresh = if rollback {
            self.prepare_rollback(&shown.id)
        } else if shown.action == InstallAction::Repair {
            self.prepare_repair(&shown.id)
        } else {
            self.prepare_install(&shown.id, Some(shown.version))
        };
        let fresh = match fresh {
            Ok(fresh) => fresh,
            Err(error) => return Err(ApplyRefused::Error(error)),
        };
        if fresh != *shown || self.installed(&shown.id) != shown_record {
            return Err(ApplyRefused::Changed(Box::new(fresh)));
        }
        Ok(fresh)
    }

    pub fn apply_confirmed(
        &mut self,
        shown: &InstallPlan,
        rollback: bool,
        shown_record: Option<&InstalledExtension>,
    ) -> Result<Version, ApplyRefused> {
        let fresh = self.recheck_plan(shown, rollback, shown_record)?;
        let approved = fresh
            .approve(&shown.added_permissions)
            .map_err(|error| ApplyRefused::Error(error.to_string()))?;
        let version = approved.plan().version;
        self.installed
            .apply_install(approved, None)
            .map_err(|error| ApplyRefused::Error(error.to_string()))?;
        Ok(version)
    }

    /// The newer release an installed copy could update to, per
    /// the core: same store only, latest installable. The pin
    /// does not hide it — a pin blocks automatic updates, and a
    /// manual update the user approves moves the pin with it.
    pub fn update_available(&self, id: &str) -> Option<&CatalogVersion> {
        let record = self.installed(id)?;
        let (_, catalog) = self.offered_catalog(record.source.store_id()?)?;
        self.installed.update_available(catalog, id)
    }

    /// Prepare a dev/local install from a validated manifest —
    /// core `prepare_local_install`, read-only until approved.
    pub fn prepare_local(&self, manifest: &Manifest) -> Result<LocalInstallPlan, String> {
        self.installed
            .prepare_local_install(manifest)
            .map_err(|error| error.to_string())
    }

    /// Record an approved local install whose files are already
    /// in place. The caller copies first and records only on
    /// success, so a failed copy leaves the previous record
    /// (and payload) exactly as it was.
    pub fn apply_local(&mut self, plan: LocalInstallPlan) -> Result<Version, String> {
        let added = plan.added_permissions.clone();
        let approved = plan.approve(&added).map_err(|error| error.to_string())?;
        let version = nyawit_extensions::Version::parse(&approved.plan().manifest.version)
            .map_err(|error| error.to_string())?;
        self.installed
            .apply_local_install(approved, None)
            .map_err(|error| error.to_string())?;
        Ok(version)
    }

    /// Pin to the installed version, or release the pin — core
    /// `set_pin` semantics: pinning never changes the installed
    /// version and only blocks automatic updates.
    pub fn toggle_pin(&mut self, id: &str) -> Result<Option<Version>, String> {
        let record = self
            .installed
            .get(id)
            .ok_or_else(|| format!("Extension {id:?} is not installed."))?;
        let pinned = if record.is_pinned() {
            None
        } else {
            Some(record.version)
        };
        self.installed
            .set_pin(id, pinned)
            .map_err(|error| error.to_string())?;
        Ok(pinned)
    }

    /// Uninstall through the core registry (built-ins refuse
    /// there; they are never in this registry anyway).
    pub fn uninstall(&mut self, id: &str) -> Result<InstalledExtension, String> {
        self.installed
            .uninstall(id)
            .map_err(|error| error.to_string())
    }

    /// Undo the record a confirmed plan applied, after its
    /// download/install failed: restore the snapshot from before
    /// the plan (`previous`, `None` for a fresh install, whose
    /// record is removed). Only when the current record is still
    /// exactly `applied` — if the user toggled, pinned or
    /// uninstalled while the download ran, their newer choice
    /// stands and nothing is rolled back. Returns whether the
    /// rollback happened.
    pub fn rollback_failed_download(
        &mut self,
        id: &str,
        applied: &InstalledExtension,
        previous: Option<InstalledExtension>,
    ) -> bool {
        if self.installed(id) != Some(applied) {
            return false;
        }
        self.installed
            .rollback_record(id, previous)
            .unwrap_or(false)
    }
}

/// Why a confirmed plan was not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApplyRefused {
    /// The catalog (or installed state) changed since the plan
    /// was shown; this fresh plan is what must be approved now.
    Changed(Box<InstallPlan>),
    /// The plan can no longer be prepared or applied at all.
    Error(String),
}

/// The Add Store form's own gate, before the core registry sees
/// the store: a name, and an HTTPS URL with a real host, no
/// embedded credentials, no fragment, no whitespace. Scheme and
/// host case are normalised; the path keeps its case.
fn validate_store_form(name: &str, url: &str) -> Result<(String, String), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the store a name.".to_owned());
    }
    let url = url.trim();
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("The store URL must not contain spaces.".to_owned());
    }
    if url.contains('#') {
        return Err("The store URL must not contain a # fragment.".to_owned());
    }
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| "The store URL must start with https://.".to_owned())?;
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(
            "The store URL must start with https:// — plain HTTP stores are not accepted."
                .to_owned(),
        );
    }
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err("The store URL must not embed credentials (user:pass@host).".to_owned());
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if host.is_empty()
        || !(host.contains('.') || host.eq_ignore_ascii_case("localhost"))
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        || host.starts_with(['-', '.'])
        || host.ends_with(['-', '.'])
    {
        return Err(
            "That does not look like a store URL (expected a host like example.com).".to_owned(),
        );
    }
    if let Some(port) = port
        && (port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("That does not look like a store URL (bad port).".to_owned());
    }
    let normalised = format!(
        "https://{}{}",
        authority.to_ascii_lowercase(),
        &rest[authority.len()..]
    );
    // The core gate as well, so the form can never accept what
    // the registry would refuse (and vice versa).
    let normalised =
        nyawit_extensions::normalise_url(&normalised).map_err(|error| error.to_string())?;
    Ok((name.to_owned(), normalised))
}

// Session persistence: the core registries serialise as
// themselves, including the catalog cache — the last catalog
// fetched from each store, with its fetch timestamp, so the
// marketplace stays browsable offline. The cache is only a
// cache: opening the panel re-fetches every enabled store and
// replaces it, a failed fetch keeps the cached copy (labelled
// with when it was fetched), and on load every cached catalog
// is re-validated against its store before it is offered, so
// a hand-edited session cannot freeze a forged catalog in
// place. Sessions saved by the previous local model
// (`stores: [{id,name,url,builtin}]`,
// `installed: [{id,version,pinned,enabled,store_id,permissions}]`)
// are migrated on load so an installed record is never lost to
// the model change either.
//
// Loading is lenient section by section and record by record,
// like the session's tabs: one corrupt store, installed record
// or whole section drops only itself, never the rest of the
// panel state (and never, via the session, every other setting).
// The result is sanitized, so the official store always exists
// unmodified and no record claims to be built-in.
impl serde::Serialize for ExtUiState {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("ExtUiState", 11)?;
        state.serialize_field("stores", &self.stores)?;
        state.serialize_field("catalogs", &self.catalogs)?;
        state.serialize_field("installed", &self.installed)?;
        state.serialize_field(
            "auto_update_last_check_unix",
            &self.auto_update_last_check_unix,
        )?;
        let notified: Vec<(&String, String)> = self
            .notified_updates
            .iter()
            .map(|(id, version)| (id, version.to_string()))
            .collect();
        state.serialize_field("notified_updates", &notified)?;
        state.serialize_field("settings_values", &self.settings_values)?;
        state.serialize_field("active_theme", &self.active_theme)?;
        state.serialize_field("active_icons", &self.active_icons)?;
        state.serialize_field("active_component_style", &self.active_component_style)?;
        state.serialize_field("request_auth_override", &self.request_auth_override)?;
        state.serialize_field("http_allowlist", &self.http_allowlist)?;
        state.serialize_field("allowed_collections", &self.allowed_collections)?;
        state.end()
    }
}

impl<'de> serde::Deserialize<'de> for ExtUiState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(ExtUiState::from_session_value(&value))
    }
}

impl ExtUiState {
    /// Restore from a saved session value, salvaging every
    /// section and record that still parses. A value that is not
    /// an object at all restores the default panel.
    fn from_session_value(value: &serde_json::Value) -> Self {
        let Some(object) = value.as_object() else {
            return Self::default();
        };
        let mut state = Self {
            stores: stores_from_session_value(object.get("stores")),
            ..Self::default()
        };
        // The persisted catalog cache, salvaged catalog by
        // catalog; `sanitized` re-validates each one against
        // its store before it is offered (see above).
        if let Some(catalogs) = object
            .get("catalogs")
            .and_then(|value| value.get("catalogs"))
            .and_then(serde_json::Value::as_array)
        {
            for catalog in catalogs {
                if let Ok(catalog) = serde_json::from_value::<Catalog>(catalog.clone()) {
                    state.catalogs.put(catalog);
                }
            }
        }
        match object.get("installed") {
            Some(serde_json::Value::Object(installed)) => {
                let mut registry = InstalledRegistry::new();
                if let Some(records) = installed
                    .get("extensions")
                    .and_then(serde_json::Value::as_array)
                {
                    for record in records {
                        if let Ok(record) =
                            serde_json::from_value::<InstalledExtension>(record.clone())
                        {
                            let _ = registry.register(record);
                        }
                    }
                }
                if installed
                    .get("safe_mode")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
                {
                    registry.enter_safe_mode();
                }
                state.installed = registry;
            }
            Some(serde_json::Value::Array(records)) => {
                for record in records {
                    if let Ok(legacy) = serde_json::from_value::<LegacyInstalled>(record.clone()) {
                        legacy.register_into(&mut state);
                    }
                }
            }
            _ => {}
        }
        state.auto_update_last_check_unix = object
            .get("auto_update_last_check_unix")
            .and_then(serde_json::Value::as_u64);
        if let Some(notified) = object
            .get("notified_updates")
            .and_then(serde_json::Value::as_array)
        {
            for entry in notified {
                let Some(pair) = entry.as_array() else {
                    continue;
                };
                let (Some(id), Some(version)) = (
                    pair.first().and_then(serde_json::Value::as_str),
                    pair.get(1).and_then(serde_json::Value::as_str),
                ) else {
                    continue;
                };
                if let Ok(version) = Version::parse(version) {
                    state.notified_updates.insert((id.to_owned(), version));
                }
            }
        }
        if let Some(settings) = object
            .get("settings_values")
            .and_then(serde_json::Value::as_object)
        {
            for (ext_id, map_val) in settings {
                let Some(entries) = map_val.as_object() else {
                    continue;
                };
                let mut inner = BTreeMap::new();
                for (k, v) in entries {
                    if let Some(s) = v.as_str() {
                        inner.insert(k.clone(), s.to_owned());
                    }
                }
                if !inner.is_empty() {
                    state.settings_values.insert(ext_id.clone(), inner);
                }
            }
        }
        state.active_theme = object
            .get("active_theme")
            .and_then(|v| serde_json::from_value::<Option<(String, String)>>(v.clone()).ok())
            .flatten();
        state.active_icons = object
            .get("active_icons")
            .and_then(|v| serde_json::from_value::<Option<(String, String)>>(v.clone()).ok())
            .flatten();
        state.active_component_style = object
            .get("active_component_style")
            .and_then(|v| serde_json::from_value::<Option<(String, String)>>(v.clone()).ok())
            .flatten();
        if let Some(overrides) = object
            .get("request_auth_override")
            .and_then(serde_json::Value::as_object)
        {
            for (k, v) in overrides {
                if let Some(s) = v.as_str() {
                    state.request_auth_override.insert(k.clone(), s.to_owned());
                }
            }
        }
        for (field, dest) in [
            ("http_allowlist", &mut state.http_allowlist),
            ("allowed_collections", &mut state.allowed_collections),
        ] {
            if let Some(map) = object.get(field).and_then(serde_json::Value::as_object) {
                for (k, v) in map {
                    if let Some(arr) = v.as_array() {
                        let vals: Vec<String> = arr
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(str::to_owned)
                            .collect();
                        if !vals.is_empty() {
                            dest.insert(k.clone(), vals);
                        }
                    }
                }
            }
        }
        state.sanitized()
    }
}

/// The store registry from a saved `stores` section, current
/// shape (`{stores: [...]}`) or legacy (`[...]`). Records that
/// no longer parse drop individually; the official store is
/// rebuilt unmodified, keeping only an explicit disable from an
/// intact official record.
fn stores_from_session_value(value: Option<&serde_json::Value>) -> StoreRegistry {
    let mut stores = StoreRegistry::new();
    let official = Store::official();
    match value {
        Some(serde_json::Value::Object(object)) => {
            if let Some(records) = object.get("stores").and_then(serde_json::Value::as_array) {
                for record in records {
                    let Ok(store) = serde_json::from_value::<Store>(record.clone()) else {
                        continue;
                    };
                    if store.id == nyawit_extensions::OFFICIAL_STORE_ID {
                        if store.is_official()
                            && store.name == official.name
                            && store.url == official.url
                            && !store.enabled
                        {
                            let _ = stores.set_enabled(nyawit_extensions::OFFICIAL_STORE_ID, false);
                        }
                    } else if store.kind == StoreKind::Custom {
                        let _ = stores.add_custom(store);
                    }
                }
            }
        }
        Some(serde_json::Value::Array(records)) => {
            for record in records {
                let Ok(legacy) = serde_json::from_value::<LegacyStore>(record.clone()) else {
                    continue;
                };
                if legacy.builtin || legacy.id == nyawit_extensions::OFFICIAL_STORE_ID {
                    if !legacy.enabled {
                        let _ = stores.set_enabled(nyawit_extensions::OFFICIAL_STORE_ID, false);
                    }
                    continue;
                }
                if let Ok(mut store) = Store::custom_with_id(&legacy.id, &legacy.name, &legacy.url)
                {
                    store.enabled = legacy.enabled;
                    let _ = stores.add_custom(store);
                }
            }
        }
        _ => {}
    }
    stores
}

#[derive(serde::Deserialize)]
struct LegacyStore {
    id: String,
    name: String,
    url: String,
    #[serde(default)]
    builtin: bool,
    #[serde(default = "default_true")]
    enabled: bool,
}

#[derive(serde::Deserialize)]
struct LegacyInstalled {
    id: String,
    version: String,
    #[serde(default)]
    previous_version: Option<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(default = "default_true")]
    enabled: bool,
    store_id: String,
    #[serde(default)]
    permissions: Vec<String>,
}

fn default_true() -> bool {
    true
}

impl LegacyInstalled {
    fn register_into(self, state: &mut ExtUiState) {
        let Ok(version) = Version::parse(&self.version) else {
            return;
        };
        // Name/kind come from the sample catalog when it still
        // lists the extension; a record it no longer lists is
        // kept anyway, named by its id.
        let listed = state.market_entry(&self.id).cloned();
        let record = InstalledExtension {
            name: listed
                .as_ref()
                .map_or_else(|| self.id.clone(), |entry| entry.name.clone()),
            kind: listed.map_or(ExtensionKind::Component, |entry| entry.kind),
            id: self.id,
            version,
            source: InstallSource::Store {
                store_kind: if self.store_id == nyawit_extensions::OFFICIAL_STORE_ID {
                    StoreKind::Official
                } else {
                    StoreKind::Custom
                },
                store_id: self.store_id,
            },
            enabled: self.enabled,
            granted_permissions: self
                .permissions
                .iter()
                .filter_map(|spelling| spelling.parse::<Permission>().ok())
                .collect(),
            pinned_version: self.pinned.then_some(version),
            previous_version: self
                .previous_version
                .as_deref()
                .and_then(|version| Version::parse(version).ok())
                .filter(|previous| *previous != version),
            checksum_sha256: None,
            installed_at_unix: None,
        };
        let _ = state.installed.register(record);
    }
}

/// The sample catalog standing in for the official store's
/// fetched catalog until registry fetch is connected. It is a
/// real core [`Catalog`] — validated against the official store
/// in tests — so every listing, version and permission set obeys
/// the kind-permission matrix; only the download URL, checksum
/// and signature are placeholders, and the panel labels the
/// catalog a sample wherever it shows. READMEs are presentation
/// only and live beside it ([`market_readme`]).
#[cfg(test)]
pub(crate) fn fixture_catalog() -> Catalog {
    fn release(
        id: &str,
        version: Version,
        permissions: &[Permission],
        released_at: &str,
    ) -> CatalogVersion {
        CatalogVersion {
            version,
            api_version: nyawit_extensions::HOST_API_VERSION.to_owned(),
            download_url: format!(
                "https://github.com/nyawit-dev/nyawit-extensions/releases/download/{id}-v{version}/{id}-{version}.zip"
            ),
            // Placeholder digest/signature for the sample: field
            // validation passes, nothing is ever downloaded or
            // verified against them while fetch is unconnected.
            checksum_sha256: "0".repeat(64),
            signature: Some(nyawit_extensions::Signature {
                algorithm: nyawit_extensions::SignatureAlgorithm::Ed25519,
                key_id: "sample-placeholder".to_owned(),
                value: "0".repeat(128),
            }),
            size_bytes: None,
            permissions: permissions.to_vec(),
            released_at: Some(released_at.to_owned()),
            yanked: false,
        }
    }
    Catalog {
        store_id: nyawit_extensions::OFFICIAL_STORE_ID.to_owned(),
        fetched_at_unix: None,
        trust: nyawit_extensions::CatalogTrustMetadata::default(),
        extensions: vec![
            CatalogExtension {
                id: "dev.nyawit.theme-sawit-senja".to_owned(),
                name: "Sawit Senja Theme".to_owned(),
                publisher: "Nyawit Dev".to_owned(),
                description:
                    "Tema senja di atas lahan sawit: oranye tanah, hijau tua, teks hangat."
                        .to_owned(),
                kind: ExtensionKind::Theme,
                target_apps: vec!["nyawit-api".to_owned()],
                license: "GPL-3.0-or-later".to_owned(),
                verified: true,
                install_count: None,
                versions: vec![
                    release(
                        "dev.nyawit.theme-sawit-senja",
                        Version::new(2, 0, 0),
                        &[],
                        "2026-12-20",
                    ),
                    release(
                        "dev.nyawit.theme-sawit-senja",
                        Version::new(1, 0, 0),
                        &[],
                        "2026-11-02",
                    ),
                ],
            },
            CatalogExtension {
                id: "dev.nyawit.snippets-graphql".to_owned(),
                name: "GraphQL Snippets".to_owned(),
                publisher: "Nyawit Dev".to_owned(),
                description: "Snippet query, mutation, dan fragment GraphQL siap pakai.".to_owned(),
                kind: ExtensionKind::Snippets,
                target_apps: vec!["nyawit-api".to_owned()],
                license: "GPL-3.0-or-later".to_owned(),
                verified: true,
                install_count: None,
                versions: vec![
                    release(
                        "dev.nyawit.snippets-graphql",
                        Version::new(2, 0, 0),
                        &[],
                        "2026-12-18",
                    ),
                    release(
                        "dev.nyawit.snippets-graphql",
                        Version::new(1, 0, 0),
                        &[],
                        "2026-10-11",
                    ),
                ],
            },
            CatalogExtension {
                id: "acme.importer-postman-plus".to_owned(),
                name: "Postman Importer Plus".to_owned(),
                publisher: "Acme Tools".to_owned(),
                description: "Impor collection Postman beserta environment dan skripnya."
                    .to_owned(),
                kind: ExtensionKind::Importer,
                target_apps: vec!["nyawit-api".to_owned()],
                license: "MIT".to_owned(),
                verified: false,
                install_count: None,
                versions: vec![
                    // An importer may hold collections.write and
                    // variables.read (the kind-permission matrix);
                    // v2 adds variables.read, so updating asks for
                    // that permission afresh.
                    release(
                        "acme.importer-postman-plus",
                        Version::new(2, 1, 0),
                        &[Permission::CollectionsWrite, Permission::VariablesRead],
                        "2026-12-15",
                    ),
                    release(
                        "acme.importer-postman-plus",
                        Version::new(1, 4, 0),
                        &[Permission::CollectionsWrite],
                        "2026-09-01",
                    ),
                ],
            },
            CatalogExtension {
                id: "komunitas.auth-jwt-helper".to_owned(),
                name: "JWT Auth Helper".to_owned(),
                publisher: "Komunitas Nyawit".to_owned(),
                description: "Menandatangani request dengan JWT RS256 dari variabel environment."
                    .to_owned(),
                kind: ExtensionKind::Auth,
                target_apps: vec!["nyawit-api".to_owned()],
                license: "MIT".to_owned(),
                verified: false,
                install_count: None,
                versions: vec![
                    release(
                        "komunitas.auth-jwt-helper",
                        Version::new(1, 2, 0),
                        &[Permission::AuthSign, Permission::VariablesRead],
                        "2026-12-10",
                    ),
                    release(
                        "komunitas.auth-jwt-helper",
                        Version::new(1, 0, 0),
                        &[Permission::AuthSign],
                        "2026-08-19",
                    ),
                ],
            },
        ],
    }
}

/// Whether a marketplace listing matches the panel search text.
pub(crate) fn market_matches(entry: &CatalogExtension, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || [
            entry.name.as_str(),
            entry.id.as_str(),
            entry.publisher.as_str(),
            entry.kind.as_str(),
            entry.description.as_str(),
        ]
        .iter()
        .any(|field| field.to_lowercase().contains(&query))
}

/// One block of the simple Markdown preview: headings, bullets,
/// quotes, fenced code and paragraphs. Images and links render as
/// their text only — the preview never loads anything external
/// (docs/EXTENSION-STANDARD.md §17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MdBlock {
    Heading(u8, String),
    Paragraph(String),
    Bullet(String),
    Quote(String),
    Code(String),
}

/// Parse Markdown into preview blocks. Deliberately small: ATX
/// headings, `-`/`*` bullets, `>` quotes, fenced code, and
/// paragraphs; inline `**bold**`, `` `code` `` and `[text](url)`
/// flatten to their text.
pub(crate) fn markdown_blocks(source: &str) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let mut code: Option<Vec<String>> = None;
    for line in source.lines().take(400) {
        let trimmed = line.trim_end();
        if trimmed.trim_start().starts_with("```") {
            match code.take() {
                Some(lines) => blocks.push(MdBlock::Code(lines.join("\n"))),
                None => code = Some(Vec::new()),
            }
            continue;
        }
        if let Some(lines) = &mut code {
            lines.push(trimmed.to_owned());
            continue;
        }
        let text = trimmed.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(rest) = text.strip_prefix("### ") {
            blocks.push(MdBlock::Heading(3, inline(rest)));
        } else if let Some(rest) = text.strip_prefix("## ") {
            blocks.push(MdBlock::Heading(2, inline(rest)));
        } else if let Some(rest) = text.strip_prefix("# ") {
            blocks.push(MdBlock::Heading(1, inline(rest)));
        } else if is_standalone_image(text) {
            // Standalone images (e.g. `![Preview](preview.svg)`) never fetch
            // externally, so skip them instead of rendering a stray alt word.
            continue;
        } else if let Some(rest) = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")) {
            blocks.push(MdBlock::Bullet(inline(rest)));
        } else if let Some(rest) = text.strip_prefix("> ") {
            blocks.push(MdBlock::Quote(inline(rest)));
        } else {
            blocks.push(MdBlock::Paragraph(inline(text)));
        }
    }
    if let Some(lines) = code {
        blocks.push(MdBlock::Code(lines.join("\n")));
    }
    blocks
}

/// Whether a trimmed markdown line consists solely of an image (`![alt](url)`).
fn is_standalone_image(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("![") else {
        return false;
    };
    let Some((_, after_bracket)) = rest.split_once("](") else {
        return false;
    };
    after_bracket.ends_with(')') && !after_bracket.contains(' ')
}

/// Flatten inline Markdown to plain text for the preview.
fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '*' | '`' => {}
            '[' => {
                // [label](url) keeps the label, drops the target:
                // the preview loads and opens nothing external.
                let label: String = chars.by_ref().take_while(|c| *c != ']').collect();
                if chars.peek() == Some(&'(') {
                    chars.by_ref().take_while(|c| *c != ')').for_each(drop);
                }
                out.push_str(&label);
            }
            '!' if chars.peek() == Some(&'[') => {}
            _ => out.push(ch),
        }
    }
    out.trim().to_owned()
}

fn switch_for<'a>(
    state: &AppState,
    t: &'static Tokens,
    ext: &CatalogEntry,
) -> Element<'a, Message> {
    let enabled = is_enabled(&state.extension_enabled, &state.extension_grants, ext);
    crate::ui::settings::switch_maybe(
        t,
        enabled && ext.actionable,
        ext.actionable
            .then(|| Message::Sidebar(SidebarMsg::ExtensionToggled(ext.id().to_owned()))),
    )
}

/// Subtle tint colour representing an extension's kind (reuses theme palette
/// so every built-in and custom theme stays harmonious and legible).
fn kind_color(t: &'static Tokens, kind: ExtensionKind) -> iced::Color {
    match kind {
        ExtensionKind::Theme => t.accent_text,
        ExtensionKind::Icons => t.methods.put,
        ExtensionKind::Snippets => t.methods.post,
        ExtensionKind::Auth => t.status.warning,
        ExtensionKind::Component => t.methods.patch,
        ExtensionKind::Ui => t.methods.get,
        ExtensionKind::Integration | ExtensionKind::Protocol => t.methods.put,
        ExtensionKind::Importer | ExtensionKind::Exporter | ExtensionKind::Transform => {
            t.methods.post
        }
        ExtensionKind::Codegen | ExtensionKind::DynamicVariable => t.accent_text,
    }
}

fn kind_bg(color: iced::Color, dark: bool) -> iced::Color {
    iced::Color {
        a: if dark { 0.16 } else { 0.12 },
        ..color
    }
}

fn kind_icon<'a>(kind: ExtensionKind, size: f32, color: iced::Color) -> Element<'a, Message> {
    match kind {
        ExtensionKind::Theme => icons::palette().size(size).color(color).into(),
        ExtensionKind::Icons => icons::sparkles_element(size, color),
        ExtensionKind::Snippets | ExtensionKind::Codegen => {
            icons::code().size(size).color(color).into()
        }
        ExtensionKind::Auth => icons::lock().size(size).color(color).into(),
        ExtensionKind::Ui => icons::layout_element(size, color),
        ExtensionKind::Component => icons::puzzle_element(size, color),
        ExtensionKind::Integration | ExtensionKind::Protocol => {
            icons::globe().size(size).color(color).into()
        }
        ExtensionKind::DynamicVariable => icons::braces().size(size).color(color).into(),
        ExtensionKind::Importer | ExtensionKind::Exporter | ExtensionKind::Transform => {
            icons::environments().size(size).color(color).into()
        }
    }
}

fn kind_avatar<'a>(
    t: &'static Tokens,
    kind: ExtensionKind,
    box_size: f32,
    icon_size: f32,
    radius: f32,
) -> Element<'a, Message> {
    let fg = kind_color(t, kind);
    let bg = kind_bg(fg, t.dark);
    let border_col = iced::Color {
        a: if t.dark { 0.28 } else { 0.22 },
        ..fg
    };
    container(kind_icon(kind, icon_size, fg))
        .width(box_size)
        .height(box_size)
        .center_x(box_size)
        .center_y(box_size)
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border_col,
                width: HAIRLINE,
                radius: radius.into(),
            },
            ..Default::default()
        })
        .into()
}

fn kind_pill<'a>(t: &'static Tokens, kind: ExtensionKind) -> Element<'a, Message> {
    let fg = kind_color(t, kind);
    let bg = kind_bg(fg, t.dark);
    container(
        text(kind.as_str())
            .size(11.0)
            .font(UI_FONT_MEDIUM)
            .wrapping(iced_core::text::Wrapping::None)
            .color(fg),
    )
    .width(Length::Shrink)
    .padding([1.0, 6.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            radius: 4.0.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

fn pill_tinted<'a>(
    label: String,
    bg: iced::Color,
    fg: iced::Color,
    border_col: Option<iced::Color>,
) -> Element<'a, Message> {
    container(
        text(crate::i18n::tr_owned(&label))
            .size(11.0)
            .font(UI_FONT_MEDIUM)
            .wrapping(iced_core::text::Wrapping::None)
            .color(fg),
    )
    .width(Length::Shrink)
    .padding([2.0, 7.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border_col.unwrap_or(iced::Color::TRANSPARENT),
            width: if border_col.is_some() { HAIRLINE } else { 0.0 },
            radius: 4.0.into(),
        },
        ..Default::default()
    })
    .into()
}

fn detail_card<'a>(
    t: &'static Tokens,
    content: impl Into<Element<'a, Message>>,
    pad: f32,
) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .padding(pad)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: crate::ui::theme::RADIUS_LG.into(),
            },
            ..Default::default()
        })
        .into()
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// The Extensions sidebar panel, VS Code / Zed style: a title,
/// segmented Installed / Marketplace / Stores tabs, a search box,
/// and compact extension cards. Picking a row opens its detail
/// in the main area ([`detail_view`]).
pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let tab = state.sidebar.extension_tab;
    let installed_count = state.extension_ui.installed.extensions().len();
    let header = container(
        row![
            icons::puzzle_element(TEXT_MD, t.accent_text),
            text(crate::i18n::t!("sidebar.extensions").to_string())
                .size(TEXT_LG)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            pill_tinted(
                format!("{installed_count} installed"),
                t.accent_soft,
                t.accent_text,
                None,
            ),
        ]
        .spacing(SPACE_MD - 2.0)
        .align_y(Alignment::Center),
    )
    .height(TAB_STRIP_HEIGHT - HAIRLINE)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_LG,
        ..Padding::ZERO
    });
    // Segmented control track: tight enough that all three labels
    // fit whole at the minimum sidebar width (224px).
    let tabs = container(
        container(
            row![
                tab_button(t, tab, ExtTab::Installed),
                tab_button(t, tab, ExtTab::Marketplace),
                tab_button(t, tab, ExtTab::Stores),
            ]
            .spacing(2.0),
        )
        .width(Length::Fill)
        .padding(3.0)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        }),
    )
    .padding(Padding {
        top: SPACE_MD,
        right: SPACE_MD,
        bottom: if tab == ExtTab::Stores {
            SPACE_MD
        } else {
            SPACE_XS + 2.0
        },
        left: SPACE_MD,
    });
    let mut parts: Vec<Element<'_, Message>> = vec![header.into(), hairline(t), tabs.into()];
    if tab != ExtTab::Stores {
        let query = &state.sidebar.extension_query;
        let has_query = !query.is_empty();
        let search_input = text_input("Search extensions…", query)
            .on_input(|value| Message::Sidebar(SidebarMsg::ExtensionQueryChanged(value)))
            .size(TEXT_SM)
            .padding([SPACE_XS + 2.0, SPACE_XS])
            .style(move |_, status| field::cell(t, status));
        let mut search_row = row![
            icons::search().size(13.0).color(t.text_subtle),
            search_input,
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
        if has_query {
            search_row = search_row.push(
                button(icons::close().size(12.0).color(t.text_muted))
                    .on_press(Message::Sidebar(SidebarMsg::ExtensionQueryChanged(
                        String::new(),
                    )))
                    .padding([2.0, 4.0])
                    .style(move |_, status| btn::style(t, btn::Variant::Ghost, status)),
            );
        }
        parts.push(
            container(
                container(search_row)
                    .width(Length::Fill)
                    .padding([0.0, SPACE_MD])
                    .style(move |_| container::Style {
                        background: Some(Background::Color(t.surface)),
                        border: Border {
                            color: t.border,
                            width: HAIRLINE,
                            radius: RADIUS_SM.into(),
                        },
                        ..Default::default()
                    }),
            )
            .padding(Padding {
                top: 0.0,
                right: SPACE_MD,
                bottom: SPACE_MD,
                left: SPACE_MD,
            })
            .into(),
        );
    }
    parts.push(hairline(t));
    parts.push(match tab {
        ExtTab::Installed => installed_list(state, t),
        ExtTab::Marketplace => marketplace_list(state, t),
        ExtTab::Stores => stores_list(state, t),
    });
    column(parts).height(Length::Fill).into()
}

fn tab_button<'a>(t: &'static Tokens, current: ExtTab, tab: ExtTab) -> Element<'a, Message> {
    let selected = current == tab;
    let portion = match tab {
        ExtTab::Installed => 3,
        ExtTab::Marketplace => 4,
        ExtTab::Stores => 2,
    };
    button(
        container(
            text(crate::i18n::tr(tab.label()))
                .size(11.5)
                .wrapping(iced_core::text::Wrapping::None)
                .font(if selected { UI_FONT_MEDIUM } else { UI_FONT })
                .color(if selected { t.text } else { t.text_muted }),
        )
        .width(Length::Fill)
        .center_x(Length::Fill),
    )
    .on_press(Message::Sidebar(SidebarMsg::ExtensionTabChanged(tab)))
    .width(Length::FillPortion(portion))
    .padding([SPACE_XS, 1.0])
    .style(move |_, status| {
        use iced::widget::button::Status;
        let hovered = matches!(status, Status::Hovered | Status::Pressed);
        iced::widget::button::Style {
            background: if selected {
                Some(Background::Color(t.raised))
            } else {
                hovered.then_some(Background::Color(t.hover))
            },
            text_color: t.text,
            border: Border {
                color: if selected {
                    t.border_strong
                } else {
                    iced::Color::TRANSPARENT
                },
                width: if selected { HAIRLINE } else { 0.0 },
                radius: 4.0.into(),
            },
            ..Default::default()
        }
    })
    .into()
}

fn section_label<'a>(t: &'static Tokens, label: String) -> Element<'a, Message> {
    container(
        text(crate::i18n::tr_owned(&label))
            .size(11.0)
            .font(UI_FONT_MEDIUM)
            .color(t.text_subtle),
    )
    .padding(Padding {
        top: SPACE_XS,
        right: 0.0,
        bottom: 2.0,
        left: 2.0,
    })
    .into()
}

/// Installed: marketplace install records first (each survives
/// even when the catalog no longer lists it), then the built-ins,
/// which can be disabled but never uninstalled.
fn installed_list<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let query = &state.sidebar.extension_query;
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    let records: Vec<&InstalledExtension> = state
        .extension_ui
        .installed
        .extensions()
        .iter()
        .filter(|record| {
            state
                .extension_ui
                .market_entry(&record.id)
                .is_some_and(|entry| market_matches(entry, query))
                || record
                    .name
                    .to_lowercase()
                    .contains(&query.trim().to_lowercase())
                || record.id.contains(&query.trim().to_lowercase())
        })
        .collect();
    let safe_mode = state.extension_ui.installed.safe_mode();
    if safe_mode {
        rows.push(
            container(
                row![
                    icons::shield_alert().size(13.0).color(t.status.warning),
                    hint(t, "Safe mode (--safe-mode) — extensions paused for this launch.")
                        .color(t.text)
                        .width(Length::Fill),
                ]
                .spacing(SPACE_MD - 2.0)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([SPACE_XS + 2.0, SPACE_MD])
            .style(move |_| container::Style {
                background: Some(Background::Color(iced::Color {
                    a: if t.dark { 0.14 } else { 0.10 },
                    ..t.status.warning
                })),
                border: Border {
                    color: iced::Color {
                        a: 0.35,
                        ..t.status.warning
                    },
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            })
            .into(),
        );
    }
    rows.push(
        row![
            section_label(t, "INSTALLED".to_owned()),
            Space::new().width(Length::Fill),
            text(format!("{}", state.extension_ui.installed.extensions().len()))
                .size(11.0)
                .font(UI_FONT_MEDIUM)
                .color(t.text_subtle),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    if records.is_empty() {
        rows.push(
            container(hint(
                t,
                if state.extension_ui.installed.extensions().is_empty() {
                    "Nothing installed yet. Browse the Marketplace tab."
                } else {
                    "No installed extension matches the search."
                },
            ))
            .padding([SPACE_MD, SPACE_XS])
            .into(),
        );
    } else {
        rows.extend(records.iter().map(|record| installed_row(state, t, record)));
    }
    // A default that is already installed shows once, as its
    // installed record with the live switch — never twice.
    let builtins: Vec<&CatalogEntry> = catalog()
        .iter()
        .filter(|ext| matches_query(ext, query) && state.extension_ui.installed(ext.id()).is_none())
        .collect();
    if !builtins.is_empty() {
        rows.push(section_label(t, "DEFAULT".to_owned()));
        rows.extend(builtins.iter().map(|ext| list_row(state, t, ext)));
    }
    // Dev/local install card: a folder with extension.toml, installed
    // through the same permission approval as the marketplace
    // and labelled Local (unverified).
    rows.push(Space::new().height(SPACE_XS).into());
    let local_card = container(
        column![
            row![
                icons::folder().size(13.0).color(t.text_muted),
                text(crate::i18n::tr("Dev / local extension"))
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text),
            ]
            .spacing(SPACE_XS + 2.0)
            .align_y(Alignment::Center),
            text_input(
                "Folder containing extension.toml",
                &state.sidebar.extension_local_path,
            )
            .on_input(|value| Message::Sidebar(SidebarMsg::ExtensionLocalPathChanged(value)))
            .on_submit(Message::Sidebar(SidebarMsg::ExtensionLocalInstallAsked))
            .size(TEXT_SM)
            .padding([SPACE_XS + 2.0, SPACE_MD])
            .style(move |_, status| field::field(t, status)),
            row![
                btn::button(t, "Browse…", btn::Variant::Secondary, btn::Size::Compact)
                    .width(Length::FillPortion(1))
                    .on_press(Message::Sidebar(SidebarMsg::ExtensionLocalPickAsked)),
                btn::button(t, "Install", btn::Variant::Primary, btn::Size::Compact)
                    .width(Length::FillPortion(1))
                    .on_press(Message::Sidebar(SidebarMsg::ExtensionLocalInstallAsked)),
            ]
            .spacing(SPACE_XS + 2.0),
            hint(
                t,
                "Unverified and labelled Local. Permissions are approved first; a matching id overrides the installed copy.",
            )
            .size(11.0),
        ]
        .spacing(SPACE_MD),
    )
    .width(Length::Fill)
    .padding(SPACE_MD + 2.0)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.surface)),
        border: Border {
            color: t.border,
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    });
    rows.push(local_card.into());
    scroll::visible(t, column(rows).spacing(SPACE_XS + 2.0).padding(SPACE_MD))
        .height(Length::Fill)
        .into()
}

/// When a catalog was fetched, for the offline-cache label.
fn fetched_label(catalog: &Catalog) -> String {
    match catalog.fetched_at_unix {
        Some(unix) => chrono::DateTime::from_timestamp(unix as i64, 0).map_or_else(
            || "fetch time unknown".to_owned(),
            |at| format!("fetched {}", at.format("%Y-%m-%d %H:%M UTC")),
        ),
        None => "fetch time unknown".to_owned(),
    }
}

/// Marketplace: every enabled store's catalog (official and
/// custom), fetched this session or restored from the
/// persisted cache for offline browsing — labelled with when
/// it was fetched either way. One listing per extension id:
/// a custom store never shadows the official listing.
fn marketplace_list<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let query = &state.sidebar.extension_query;
    let offered = state.extension_ui.offered_catalogs();
    let loading = state.extension_ui.catalog_status == CatalogStatus::Loading;
    if offered.is_empty() {
        let (title, body) = match &state.extension_ui.catalog_status {
            CatalogStatus::Loading => (
                "Loading catalogs…",
                "Fetching extensions from enabled stores…".to_owned(),
            ),
            CatalogStatus::Failed(error) => (
                "Could not load catalogs",
                format!(
                    "{error}\n\nNo cached catalog is saved yet. Check your connection and try refreshing."
                ),
            ),
            _ => (
                "No store catalog loaded",
                "Enable a store under the Stores tab or refresh to browse extensions.".to_owned(),
            ),
        };
        return scroll::visible(
            t,
            column![
                container(
                    column![
                        icons::store_element(24.0, t.text_subtle),
                        text(title)
                            .size(TEXT_MD)
                            .font(UI_FONT_MEDIUM)
                            .color(t.text),
                        hint(t, body),
                        btn::button_with_icon(
                            t,
                            icons::refresh(),
                            if loading { "Loading…" } else { "Refresh" },
                            btn::Variant::Secondary,
                            btn::Size::Compact,
                        )
                        .on_press_maybe((!loading).then_some(Message::Sidebar(
                            SidebarMsg::ExtensionCatalogRefreshAsked,
                        ))),
                    ]
                    .spacing(SPACE_MD)
                    .align_x(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(SPACE_XL)
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.surface)),
                    border: Border {
                        color: t.border,
                        width: HAIRLINE,
                        radius: RADIUS_SM.into(),
                    },
                    ..Default::default()
                }),
            ]
            .padding(SPACE_MD),
        )
        .height(Length::Fill)
        .into();
    }
    let cached = matches!(
        state.extension_ui.catalog_status,
        CatalogStatus::Cached | CatalogStatus::Failed(_)
    );
    let listings = state.extension_ui.market_listings();
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    rows.push(
        row![
            text(if loading {
                "Refreshing catalogs…"
            } else {
                "CATALOGS"
            })
            .size(11.0)
            .font(UI_FONT_MEDIUM)
            .color(t.text_subtle),
            Space::new().width(Length::Fill),
            btn::button_with_icon(
                t,
                icons::refresh(),
                if loading { "Loading…" } else { "Refresh" },
                btn::Variant::Ghost,
                btn::Size::Compact,
            )
            .on_press_maybe((!loading).then_some(Message::Sidebar(
                SidebarMsg::ExtensionCatalogRefreshAsked,
            ))),
        ]
        .align_y(Alignment::Center)
        .into(),
    );
    if cached {
        rows.push(
            container(
                row![
                    icons::wifi_off().size(13.0).color(t.status.warning),
                    hint(
                        t,
                        "Offline: showing cached catalogs. Installing needs a connection.",
                    )
                    .size(11.0)
                    .color(t.text),
                ]
                .spacing(SPACE_XS + 2.0)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([SPACE_XS + 2.0, SPACE_MD])
            .style(move |_| container::Style {
                background: Some(Background::Color(iced::Color {
                    a: if t.dark { 0.14 } else { 0.10 },
                    ..t.status.warning
                })),
                border: Border {
                    color: iced::Color {
                        a: 0.35,
                        ..t.status.warning
                    },
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            })
            .into(),
        );
    }
    let mut shown_any = false;
    for (store, catalog) in &offered {
        let shown: Vec<&CatalogExtension> = listings
            .iter()
            .filter(|(listing_store, entry)| {
                listing_store.id == store.id && market_matches(entry, query)
            })
            .map(|(_, entry)| *entry)
            .collect();
        rows.push(
            container(
                column![
                    row![
                        row_name(t, &store.name, 22),
                        verified_chip(t, store.is_official()),
                        pill_tinted(
                            format!("{}", catalog.extensions.len()),
                            t.hover,
                            t.text_muted,
                            None,
                        ),
                    ]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center),
                    meta_line(
                        t,
                        format!(
                            "{} · {}",
                            if store.is_official() {
                                "Official store"
                            } else {
                                "Custom · unverified"
                            },
                            fetched_label(catalog),
                        ),
                    ),
                ]
                .spacing(2.0),
            )
            .width(Length::Fill)
            .padding([SPACE_XS, 2.0])
            .into(),
        );
        if shown.is_empty() {
            rows.push(
                container(hint(t, "No extension in this store matches the search."))
                    .padding([SPACE_XS, SPACE_XS])
                    .into(),
            );
        } else {
            shown_any = true;
            rows.extend(shown.iter().map(|entry| marketplace_row(state, t, entry)));
        }
    }
    if !shown_any && !query.trim().is_empty() {
        rows.push(
            container(hint(t, "No extension matches the search."))
                .padding(SPACE_LG)
                .into(),
        );
    }
    scroll::visible(t, column(rows).spacing(SPACE_XS + 2.0).padding(SPACE_MD))
        .height(Length::Fill)
        .into()
}

/// Stores: add a custom store (name + HTTPS URL), enable/disable
/// or remove one, and see the official store that ships with the
/// app. Custom stores are labelled unverified: their catalog is
/// fetched and cached like the official one, but nothing they
/// publish is ever labelled verified.
fn stores_list<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let sidebar = &state.sidebar;
    let mut form = column![
        row![
            icons::store_element(13.0, t.accent_text),
            text(crate::i18n::tr("Add Store"))
                .size(TEXT_SM)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
        ]
        .spacing(SPACE_XS + 2.0)
        .align_y(Alignment::Center),
        text_input("Store name", &sidebar.extension_store_name)
            .on_input(|value| Message::Sidebar(SidebarMsg::ExtensionStoreNameChanged(value)))
            .size(TEXT_SM)
            .padding([SPACE_XS + 2.0, SPACE_MD])
            .style(move |_, status| field::field(t, status)),
        text_input(
            "https://example.com/extensions",
            &sidebar.extension_store_url
        )
        .on_input(|value| Message::Sidebar(SidebarMsg::ExtensionStoreUrlChanged(value)))
        .on_submit(Message::Sidebar(SidebarMsg::ExtensionStoreAdded))
        .size(TEXT_SM)
        .padding([SPACE_XS + 2.0, SPACE_MD])
        .style(move |_, status| field::field(t, status)),
        text_input(
            "Pinned Ed25519 key (optional, base64)",
            &sidebar.extension_store_pinned_key
        )
        .on_input(|value| Message::Sidebar(SidebarMsg::ExtensionStorePinnedKeyChanged(value)))
        .on_submit(Message::Sidebar(SidebarMsg::ExtensionStoreAdded))
        .size(TEXT_SM)
        .padding([SPACE_XS + 2.0, SPACE_MD])
        .style(move |_, status| field::field(t, status)),
        btn::button_with_icon(
            t,
            icons::plus(),
            "Add Store",
            btn::Variant::Primary,
            btn::Size::Compact,
        )
        .width(Length::Fill)
        .on_press(Message::Sidebar(SidebarMsg::ExtensionStoreAdded)),
        hint(
            t,
            "HTTPS only. Catalogs are fetched from this URL (or index.json) and cached offline. Custom stores stay unverified.",
        )
        .size(11.0),
    ]
    .spacing(SPACE_MD);
    if let Some(error) = &sidebar.extension_store_error {
        form = form.push(
            container(
                text(crate::i18n::tr_owned(error))
                    .size(TEXT_SM)
                    .line_height(line(LINE_SM))
                    .color(t.error_fill),
            )
            .width(Length::Fill)
            .padding([SPACE_XS + 2.0, SPACE_MD])
            .style(move |_| container::Style {
                background: Some(Background::Color(t.error_soft)),
                border: Border {
                    color: iced::Color {
                        a: 0.4,
                        ..t.error_fill
                    },
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            }),
        );
    }
    let mut rows: Vec<Element<'a, Message>> = vec![
        container(form)
            .width(Length::Fill)
            .padding(SPACE_MD + 2.0)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.surface)),
                border: Border {
                    color: t.border,
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            })
            .into(),
        row![
            section_label(t, "CONFIGURED STORES".to_owned()),
            Space::new().width(Length::Fill),
            text(format!("{}", state.extension_ui.stores.stores().len()))
                .size(11.0)
                .font(UI_FONT_MEDIUM)
                .color(t.text_subtle),
        ]
        .align_y(Alignment::Center)
        .into(),
    ];
    rows.extend(
        state
            .extension_ui
            .stores
            .stores()
            .iter()
            .map(|store| store_row(state, t, store)),
    );
    rows.push(
        container(
            hint(
                t,
                "Disabling a store pauses its listings. Removing a custom store keeps installed extensions. The official store can be disabled, never removed.",
            )
            .size(11.0),
        )
        .padding([SPACE_XS, 2.0])
        .into(),
    );
    scroll::visible(t, column(rows).spacing(SPACE_XS + 2.0).padding(SPACE_MD))
        .height(Length::Fill)
        .into()
}

fn store_row<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    store: &'a Store,
) -> Element<'a, Message> {
    let confirming = matches!(
        &state.sidebar.extension_confirm,
        Some(ExtConfirm::RemoveStore { store: shown, .. }) if shown.id == store.id
    );
    let installed_from = state
        .extension_ui
        .installed
        .extensions()
        .iter()
        .filter(|record| record.source.store_id() == Some(store.id.as_str()))
        .count();
    let mut lines = column![
        row![
            icons::store_element(
                14.0,
                if store.is_official() {
                    t.accent_text
                } else {
                    t.text_muted
                }
            ),
            row_name(t, &store.name, 22),
            verified_chip(t, store.is_official()),
        ]
        .spacing(SPACE_XS + 2.0)
        .align_y(Alignment::Center),
        meta_line(
            t,
            format!(
                "{} · {installed_from} installed{}",
                if store.is_official() {
                    "Official"
                } else {
                    "Custom · unverified"
                },
                if store.enabled { "" } else { " · Off" },
            ),
        ),
        meta_line(t, ellipsis(&store.url, 32)),
    ]
    .spacing(SPACE_XS)
    .width(Length::Fill);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if state
        .extension_ui
        .catalogs
        .get(&store.id)
        .is_some_and(|c| c.is_stale(now))
    {
        lines = lines.push(pill_tinted(
            "Catalog stale".to_owned(),
            iced::Color {
                a: if t.dark { 0.16 } else { 0.12 },
                ..t.status.warning
            },
            t.status.warning,
            None,
        ));
    }
    if confirming {
        lines = lines.push(
            pill_tinted(
                "Confirming removal…".to_owned(),
                t.error_soft,
                t.error_fill,
                None,
            ),
        );
    }
    let mut actions: Vec<Element<'a, Message>> = vec![Space::new().width(Length::Fill).into()];
    actions.push(
        btn::button(
            t,
            if store.enabled { "Disable" } else { "Enable" },
            btn::Variant::Secondary,
            btn::Size::Compact,
        )
        .on_press(Message::Sidebar(SidebarMsg::ExtensionStoreToggled(
            store.id.clone(),
        )))
        .into(),
    );
    if !store.is_official() && !confirming {
        actions.push(
            btn::button(t, "Remove", btn::Variant::Ghost, btn::Size::Compact)
                .on_press(Message::Sidebar(SidebarMsg::ExtensionStoreRemoveAsked(
                    store.id.clone(),
                )))
                .into(),
        );
    }
    container(
        column![
            lines,
            row(actions).spacing(SPACE_XS + 2.0).align_y(Alignment::Center),
        ]
        .spacing(SPACE_MD),
    )
    .width(Length::Fill)
    .padding(SPACE_MD)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.surface)),
        border: Border {
            color: t.border,
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    })
    .into()
}

/// The clickable card shell of a list row; action controls sit
/// beside it inside the same card border so the whole item reads
/// as one cohesive row.
fn list_card<'a>(
    t: &'static Tokens,
    selected: bool,
    content: Element<'a, Message>,
) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(if selected {
                t.accent_soft
            } else {
                t.surface
            })),
            border: Border {
                color: if selected {
                    iced::Color {
                        a: if t.dark { 0.55 } else { 0.45 },
                        ..t.accent
                    }
                } else {
                    t.border
                },
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        })
        .into()
}

/// The clickable text area of a list row; action buttons sit beside
/// it, never nested inside it.
fn select_area<'a>(
    t: &'static Tokens,
    selected: bool,
    id: &str,
    lines: Element<'a, Message>,
) -> Element<'a, Message> {
    button(container(lines).width(Length::Fill).clip(true))
        .on_press(Message::Sidebar(SidebarMsg::ExtensionSelected(
            id.to_owned(),
        )))
        .width(Length::Fill)
        .padding([SPACE_MD, SPACE_MD])
        .style(move |_, status| {
            use iced::widget::button::Status;
            let hovered = matches!(status, Status::Hovered | Status::Pressed);
            iced::widget::button::Style {
                background: if selected {
                    None
                } else {
                    hovered.then_some(Background::Color(t.hover))
                },
                text_color: t.text,
                border: Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .into()
}

/// Verification is an icon only (Tuan's call): a check in an accent
/// disc when verified, a muted alert when not. The word lives in
/// the tooltip, so the row stays compact without losing meaning.
fn verified_chip<'a>(t: &'static Tokens, verified: bool) -> Element<'a, Message> {
    let (glyph, label, bg, fg) = if verified {
        (icons::check(), "Verified", t.accent_soft, t.accent_text)
    } else {
        (
            icons::alert(),
            "Unverified",
            t.on_raised.hover,
            t.on_raised.text_muted,
        )
    };
    let disc = container(glyph.size(TEXT_SM).color(fg))
        .width(18)
        .height(18)
        .center_x(18)
        .center_y(18)
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                radius: 9.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });
    tooltip(t, disc, label, None)
}

/// One-line text cut with an ellipsis, so a narrow sidebar row
/// never wraps a long name, meta line or description. Budgets are
/// sized for the sidebar as it ships (255 wide, 224 minimum):
/// the old 44–52 character budgets were wider than the row, and
/// one-line text in iced paints past its bounds, so descriptions
/// ran underneath the row's action button. The clip on every
/// line is the backstop at the minimum width.
fn ellipsis(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value.to_owned()
    } else {
        let cut: String = value.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    }
}

/// A one-line row text, clipped to the row: iced draws one-line
/// text at its full width, so without the clip it paints over
/// whatever sits beside the row.
fn clipped_line<'a>(line: Element<'a, Message>) -> Element<'a, Message> {
    container(line).width(Length::Fill).clip(true).into()
}

/// The row name: one line, clipped to the available width so a
/// long name never paints over adjacent badges or controls,
/// while short names hug their verified badge cleanly.
fn row_name<'a>(t: &'static Tokens, name: &str, max_chars: usize) -> Element<'a, Message> {
    container(
        text(ellipsis(name, max_chars))
            .size(TEXT_SM)
            .line_height(line(LINE_SM))
            .font(UI_FONT_MEDIUM)
            .color(t.text)
            .wrapping(iced_core::text::Wrapping::None),
    )
    .width(Length::Shrink)
    .clip(true)
    .into()
}

/// A muted one-line meta/description line, clipped to the row.
fn meta_line<'a>(t: &'static Tokens, line: String) -> Element<'a, Message> {
    clipped_line(
        hint(t, line)
            .wrapping(iced_core::text::Wrapping::None)
            .width(Length::Fill)
            .into(),
    )
}

/// Short source for a list meta line: `v1.0.0 · Official`.
fn short_source(source: &InstallSource) -> &'static str {
    match source {
        InstallSource::Builtin => "Built-in",
        InstallSource::Local => "Local",
        InstallSource::Store { store_kind, .. } => match store_kind {
            StoreKind::Official => "Official",
            StoreKind::Custom => "Custom",
        },
    }
}

/// Icon-only pin mark for a pinned row (crisp SVG; the word is the tooltip).
fn pin_mark<'a>(t: &'static Tokens) -> Element<'a, Message> {
    tooltip(
        t,
        icons::pin_element(12.0, t.accent_text),
        "Pinned",
        None,
    )
}

fn marketplace_row<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    entry: &'a CatalogExtension,
) -> Element<'a, Message> {
    let installed = state.extension_ui.installed(&entry.id);
    let busy = state.extension_ui.extension_busy(&entry.id);
    let confirming_this = state
        .sidebar
        .extension_confirm
        .as_ref()
        .is_some_and(|c| c.extension_id() == Some(entry.id.as_str()));
    let selected = state.sidebar.extension_selected.as_deref() == Some(entry.id.as_str());
    let latest = nyawit_extensions::select_latest_for_channel(entry, state.sidebar.extension_channel)
        .or_else(|| entry.latest_installable())
        .or_else(|| entry.latest());
    let lines = column![
        row![
            kind_avatar(t, entry.kind, 30.0, 15.0, 6.0),
            column![
                row![
                    row_name(t, &entry.name, 24),
                    verified_chip(t, entry.verified),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
                meta_line(
                    t,
                    format!(
                        "{}{}",
                        latest.map_or_else(String::new, |release| format!("v{} · ", release.version)),
                        entry.publisher,
                    ),
                ),
            ]
            .spacing(1.0)
            .width(Length::Fill),
        ]
        .spacing(SPACE_MD - 2.0)
        .align_y(Alignment::Center),
        text(entry.description.clone())
            .size(11.5)
            .line_height(line(16.0))
            .color(t.text_muted)
            .width(Length::Fill),
    ]
    .spacing(SPACE_XS + 2.0)
    .width(Length::Fill);
    let action: Element<'a, Message> = if busy {
        pill_tinted(
            "Installing…".to_owned(),
            t.accent_soft,
            t.accent_text,
            None,
        )
    } else if confirming_this {
        pill_tinted(
            "Confirm →".to_owned(),
            t.accent_soft,
            t.accent_text,
            Some(iced::Color {
                a: 0.45,
                ..t.accent
            }),
        )
    } else {
        match installed {
            Some(record) => match state.extension_ui.update_available(&entry.id) {
                Some(release) => btn::button(
                    t,
                    format!("Update v{}", release.version),
                    btn::Variant::Secondary,
                    btn::Size::Compact,
                )
                .on_press(Message::Sidebar(SidebarMsg::ExtensionUpdateAsked(
                    entry.id.clone(),
                )))
                .into(),
                None => pill_tinted(
                    format!("Installed v{}", record.version),
                    t.accent_soft,
                    t.accent_text,
                    None,
                ),
            },
            None => btn::button(t, "Install", btn::Variant::Primary, btn::Size::Compact)
                .on_press(Message::Sidebar(SidebarMsg::ExtensionInstallAsked(
                    entry.id.clone(),
                )))
                .into(),
        }
    };
    let footer = container(
        row![
            kind_pill(t, entry.kind),
            Space::new().width(Length::Fill),
            action,
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: SPACE_MD,
        bottom: SPACE_MD - 1.0,
        left: SPACE_MD,
    });
    let card_inner = column![
        select_area(t, selected, &entry.id, lines.into()),
        footer,
    ]
    .spacing(0.0);
    list_card(t, selected, card_inner.into())
}

fn installed_row<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    record: &'a InstalledExtension,
) -> Element<'a, Message> {
    let entry = state.extension_ui.market_entry(&record.id);
    let selected = state.sidebar.extension_selected.as_deref() == Some(record.id.as_str());
    let mut name_row: Vec<Element<'a, Message>> = vec![row_name(t, &record.name, 22)];
    if let Some(entry) = entry {
        let verified = entry.verified && record.source.store_id().is_some();
        name_row.push(verified_chip(t, verified));
    }
    if record.pinned_version.is_some() {
        name_row.push(pin_mark(t));
    }
    let safe_mode = state.extension_ui.installed.safe_mode();
    let mut lines = column![
        row![
            kind_avatar(t, record.kind, 28.0, 14.0, 6.0),
            column![
                row(name_row).spacing(SPACE_XS).align_y(Alignment::Center),
                meta_line(
                    t,
                    format!(
                        "v{} · {}{}",
                        record.version,
                        short_source(&record.source),
                        if !record.enabled {
                            " · Off"
                        } else if safe_mode && !record.is_builtin() {
                            " · Safe mode"
                        } else {
                            ""
                        },
                    ),
                ),
            ]
            .spacing(1.0)
            .width(Length::Fill),
        ]
        .spacing(SPACE_MD - 2.0)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_XS)
    .width(Length::Fill);
    let mut chips: Vec<Element<'a, Message>> = Vec::new();
    if let Some(release) = state.extension_ui.update_available(&record.id) {
        chips.push(pill_tinted(
            format!("Update v{}", release.version),
            t.accent_soft,
            t.accent_text,
            None,
        ));
    }
    if state.extension_ui.corrupt_reason(&record.id).is_some() {
        chips.push(pill_tinted(
            "Corrupt".to_owned(),
            t.error_soft,
            t.error_fill,
            None,
        ));
    }
    if nyawit_extensions::is_extension_quarantined(&record.id) {
        chips.push(pill_tinted(
            "Paused".to_owned(),
            iced::Color {
                a: if t.dark { 0.16 } else { 0.12 },
                ..t.status.warning
            },
            t.status.warning,
            None,
        ));
    }
    if !chips.is_empty() {
        lines = lines.push(row(chips).spacing(SPACE_XS).align_y(Alignment::Center));
    }
    let switch = crate::ui::settings::switch_maybe(
        t,
        record.enabled,
        Some(Message::Sidebar(SidebarMsg::ExtensionToggled(
            record.id.clone(),
        ))),
    );
    let card_inner = row![
        select_area(t, selected, &record.id, lines.into()),
        container(switch).padding(Padding {
            top: SPACE_MD + 2.0,
            right: SPACE_MD,
            bottom: 0.0,
            left: 0.0,
        }),
    ]
    .spacing(0.0)
    .align_y(Alignment::Start);
    list_card(t, selected, card_inner.into())
}

fn list_row<'a>(
    state: &AppState,
    t: &'static Tokens,
    ext: &'a CatalogEntry,
) -> Element<'a, Message> {
    let manifest = &ext.manifest;
    let selected = state.sidebar.extension_selected.as_deref() == Some(ext.id());
    let lines = row![
        kind_avatar(t, manifest.kind, 28.0, 14.0, 6.0),
        column![
            row![row_name(t, &manifest.name, 22), verified_chip(t, true)]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            meta_line(
                t,
                format!(
                    "v{} · Official{}",
                    manifest.version,
                    if needs_reapproval(&state.extension_enabled, &state.extension_grants, ext) {
                        " · approval needed"
                    } else if is_enabled(&state.extension_enabled, &state.extension_grants, ext) {
                        ""
                    } else {
                        " · Off"
                    },
                ),
            ),
        ]
        .spacing(1.0)
        .width(Length::Fill),
    ]
    .spacing(SPACE_MD - 2.0)
    .align_y(Alignment::Center);
    let card_inner = row![
        select_area(t, selected, ext.id(), lines.into()),
        container(switch_for(state, t, ext)).padding(Padding {
            top: SPACE_MD + 2.0,
            right: SPACE_MD,
            bottom: 0.0,
            left: 0.0,
        }),
    ]
    .spacing(0.0)
    .align_y(Alignment::Start);
    list_card(t, selected, card_inner.into())
}

/// The selected extension's detail, filling the main area like a
/// VS Code / Zed extension page. In the Stores tab it shows a
/// clean overview instead of a stale extension detail.
pub fn detail_view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    if state.sidebar.extension_tab == ExtTab::Stores {
        return container(
            container(
                column![
                    container(icons::store_element(28.0, t.accent_text))
                        .width(56.0)
                        .height(56.0)
                        .center_x(56.0)
                        .center_y(56.0)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(t.accent_soft)),
                            border: Border {
                                color: iced::Color {
                                    a: 0.3,
                                    ..t.accent
                                },
                                width: HAIRLINE,
                                radius: crate::ui::theme::RADIUS_LG.into(),
                            },
                            ..Default::default()
                        }),
                    text(crate::i18n::tr("Extension Stores"))
                        .size(TEXT_XL)
                        .font(UI_FONT_MEDIUM)
                        .color(t.text),
                    hint(
                        t,
                        "Stores feed the Marketplace tab. Official packages are signed and verified; custom store catalogs are cached for offline browsing and stay unverified unless you pin an Ed25519 key.",
                    ),
                    btn::button(t, "Close detail", btn::Variant::Secondary, btn::Size::Compact)
                        .on_press(Message::Sidebar(SidebarMsg::ExtensionDetailClosed)),
                ]
                .spacing(SPACE_LG)
                .align_x(Alignment::Center)
                .max_width(440.0),
            )
            .center(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(SPACE_2XL)
        .into();
    }
    let Some(id) = state.sidebar.extension_selected.as_deref() else {
        return container(
            container(
                column![
                    container(icons::puzzle_element(28.0, t.accent_text))
                        .width(56.0)
                        .height(56.0)
                        .center_x(56.0)
                        .center_y(56.0)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(t.accent_soft)),
                            border: Border {
                                color: iced::Color {
                                    a: 0.3,
                                    ..t.accent
                                },
                                width: HAIRLINE,
                                radius: crate::ui::theme::RADIUS_LG.into(),
                            },
                            ..Default::default()
                        }),
                    text(crate::i18n::tr("Select an extension"))
                        .size(TEXT_XL)
                        .font(UI_FONT_MEDIUM)
                        .color(t.text),
                    hint(
                        t,
                        "Pick an extension from the list to inspect its details, manage permissions, toggle versions, or read its documentation.",
                    ),
                ]
                .spacing(SPACE_MD)
                .align_x(Alignment::Center)
                .max_width(420.0),
            )
            .center(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(SPACE_2XL)
        .into();
    };
    // An installed record wins over the built-in switch entry
    // (the example-auth default has both): its switch is the
    // persisted one.
    if state.extension_ui.installed(id).is_some()
        && let Some(entry) = state.extension_ui.market_entry(id)
    {
        return market_detail(state, t, entry);
    }
    if let Some(record) = state.extension_ui.installed(id) {
        return record_detail(state, t, record);
    }
    if let Some(ext) = builtin(id) {
        return builtin_detail(state, t, ext);
    }
    if let Some(entry) = state.extension_ui.market_entry(id) {
        return market_detail(state, t, entry);
    }
    // A dev/local install being approved for an id nothing else
    // lists yet: its detail is the approval itself.
    if let Some(ExtConfirm::Local { plan, .. }) = &state.sidebar.extension_confirm
        && plan.manifest.id == id
    {
        return local_detail(state, t, plan);
    }
    container(
        container(
            column![
                hint(t, "That extension is no longer listed or installed."),
                btn::button(
                    t,
                    "Close detail",
                    btn::Variant::Secondary,
                    btn::Size::Compact
                )
                .on_press(Message::Sidebar(SidebarMsg::ExtensionDetailClosed)),
            ]
            .spacing(SPACE_MD)
            .align_x(Alignment::Center),
        )
        .center(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(SPACE_2XL)
    .into()
}

/// Standalone workspace view rendered in the main area when a user opens a
/// contributed `[[views]]` panel from an active `ui` extension.
pub(crate) fn workspace_ui_view<'a>(
    state: &'a AppState,
    t: &'static Tokens,
) -> Element<'a, Message> {
    let Some((ext_id, view_id, title)) = &state.sidebar.extension_workspace_view else {
        return Space::new().into();
    };
    let ext_label = state
        .extension_ui
        .installed(ext_id)
        .map_or_else(|| ext_id.as_str(), |r| r.name.as_str());
    let header = row![
        column![
            text(title.clone())
                .size(TEXT_LG)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            text(format!("{ext_label} · view: {view_id}"))
                .size(TEXT_SM)
                .color(t.text_muted),
        ]
        .spacing(2.0),
        Space::new().width(Length::Fill),
        btn::button(t, "Refresh", btn::Variant::Secondary, btn::Size::Compact).on_press(
            Message::Sidebar(SidebarMsg::ExtensionUiOpen {
                extension_id: ext_id.clone(),
                view_id: view_id.clone(),
            }),
        ),
        btn::button(t, "Close", btn::Variant::Ghost, btn::Size::Compact)
            .on_press(Message::Sidebar(SidebarMsg::ExtensionWorkspaceViewClosed)),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);

    let content: Element<'a, Message> = match &state.sidebar.extension_ui_panel {
        Some((panel_ext, panel_view, tree))
            if panel_ext == ext_id && panel_view == view_id =>
        {
            let on_action = move |action_id: String| {
                Message::Sidebar(SidebarMsg::ExtensionUiEvent {
                    extension_id: panel_ext.clone(),
                    view_id: panel_view.clone(),
                    action_id,
                })
            };
            crate::ui::sidebar::ext_ui_renderer::render_ui_tree(t, tree, &on_action)
        }
        _ => {
            let notice = state
                .sidebar
                .extension_notice
                .as_deref()
                .unwrap_or("Loading extension view…");
            body_text(t, notice.to_owned()).into()
        }
    };

    scroll::visible(
        t,
        column![header, hairline(t), content]
            .spacing(SPACE_XL)
            .padding(SPACE_2XL)
            .width(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}

/// Modal dialog for the Extensions panel, mounted in the root modal
/// stack (`src/ui/layout/mod.rs`) just like Git's dialogs:
/// - Any pending confirmation (`Install`, `Update`, `Rollback`,
///   `Repair`, `Local`, `BuiltinGrant`, `Uninstall`, `RemoveStore`)
///   opens as a centered modal card over a dimmed scrim.
/// - Any response/notice (`extension_notice`) opens as a centered
///   feedback dialog with a status icon, title, message, and `OK`.
pub fn dialog<'a>(state: &'a AppState, t: &'static Tokens) -> Option<Element<'a, Message>> {
    if let Some(confirm) = &state.sidebar.extension_confirm {
        let name = confirm
            .extension_id()
            .and_then(|id| {
                state
                    .extension_ui
                    .installed(id)
                    .map(|r| r.name.as_str())
                    .or_else(|| state.extension_ui.market_entry(id).map(|e| e.name.as_str()))
            })
            .unwrap_or("Extension");
        let record = confirm
            .extension_id()
            .and_then(|id| state.extension_ui.installed(id));
        let card = match confirm {
            ExtConfirm::RemoveStore {
                store,
                installed_from,
            } => remove_store_modal_card(t, store, *installed_from),
            _ => confirm_panel(t, &state.extension_ui, name, record, confirm),
        };
        let content: Element<'a, Message> = if let Some(notice) = &state.sidebar.extension_notice {
            column![notice_strip(t, notice), card]
                .spacing(SPACE_MD)
                .width(520.0)
                .into()
        } else {
            container(card).width(520.0).into()
        };
        return Some(modal_backdrop(
            t,
            content,
            Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled),
        ));
    }
    let notice = state.sidebar.extension_notice.as_deref()?;
    Some(notice_dialog(t, notice))
}

fn notice_strip<'a>(t: &'static Tokens, notice: &str) -> Element<'a, Message> {
    let (_, fg, bg, border_col) = notice_visuals(t, notice);
    container(
        row![
            hint(t, notice.to_owned()).color(t.text).width(Length::Fill),
            button(icons::close().size(12.0).color(fg))
                .on_press(Message::Sidebar(SidebarMsg::ExtensionNoticeDismissed))
                .padding([2.0, 4.0])
                .style(move |_, status| btn::style(t, btn::Variant::Ghost, status)),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([SPACE_XS + 2.0, SPACE_MD])
    .style(move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: border_col,
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    })
    .into()
}

fn notice_visuals(
    t: &'static Tokens,
    notice: &str,
) -> (&'static str, iced::Color, iced::Color, iced::Color) {
    let lower = notice.to_ascii_lowercase();
    let is_error = lower.contains("could not")
        || lower.contains("failed")
        || lower.contains("corrupt")
        || lower.contains("cannot ")
        || lower.contains("refused")
        || lower.contains("error");
    let is_warning = lower.contains("finish or cancel")
        || lower.contains("already being")
        || lower.contains("safe mode")
        || lower.contains("changed since")
        || lower.contains("not started")
        || lower.contains("review ")
        || lower.contains("needs your approval")
        || lower.contains("disabled or removed");
    if is_error {
        (
            "Extension Error",
            t.error_fill,
            t.error_soft,
            iced::Color {
                a: 0.45,
                ..t.error_fill
            },
        )
    } else if is_warning {
        (
            "Action Required",
            t.status.warning,
            iced::Color {
                a: if t.dark { 0.14 } else { 0.10 },
                ..t.status.warning
            },
            iced::Color {
                a: 0.45,
                ..t.status.warning
            },
        )
    } else {
        (
            "Extensions",
            t.accent_text,
            t.accent_soft,
            iced::Color {
                a: 0.45,
                ..t.accent
            },
        )
    }
}

/// Shared modern dialog shell: header zone with icon tile + close `×`,
/// hairline, structured body, hairline, and a subtly tinted footer band
/// with right-aligned actions. Bottom corners match the shell radius so
/// the footer never bleeds past the rounded border.
fn modal_shell<'a>(
    t: &'static Tokens,
    icon_tile: Element<'a, Message>,
    eyebrow: &'static str,
    eyebrow_color: iced::Color,
    title: String,
    subtitle: Option<String>,
    body: Element<'a, Message>,
    footer_note: &'static str,
    footer_actions: Element<'a, Message>,
    dismiss: Message,
    border_color: iced::Color,
) -> Element<'a, Message> {
    const MODAL_RADIUS: f32 = 12.0;
    let mut heading_col = column![
        text(eyebrow)
            .size(10.5)
            .font(UI_FONT_MEDIUM)
            .color(eyebrow_color),
        text(title)
            .size(TEXT_LG + 1.0)
            .line_height(line(LINE_LG))
            .font(UI_FONT_MEDIUM)
            .color(t.text),
    ]
    .spacing(2.0);
    if let Some(sub) = subtitle {
        heading_col = heading_col.push(
            text(sub)
                .size(TEXT_SM)
                .color(t.text_muted),
        );
    }
    let header = container(
        row![
            icon_tile,
            heading_col.width(Length::Fill),
            button(icons::close().size(14.0).color(t.text_muted))
                .on_press(dismiss)
                .padding(6.0)
                .style(move |_, status| btn::style(t, btn::Variant::Ghost, status)),
        ]
        .spacing(SPACE_MD + 2.0)
        .align_y(Alignment::Start),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: SPACE_XL,
        right: SPACE_XL,
        bottom: SPACE_LG,
        left: SPACE_2XL,
    });
    let body_wrap = container(body)
        .width(Length::Fill)
        .padding(Padding {
            top: SPACE_LG,
            right: SPACE_2XL,
            bottom: SPACE_XL,
            left: SPACE_2XL,
        });
    let footer = container(
        row![
            text(crate::i18n::tr(footer_note))
                .size(11.5)
                .color(t.text_subtle),
            Space::new().width(Length::Fill),
            footer_actions,
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: SPACE_MD + 4.0,
        right: SPACE_2XL,
        bottom: SPACE_MD + 4.0,
        left: SPACE_2XL,
    })
    .style(move |_| container::Style {
        background: Some(Background::Color(t.canvas)),
        border: Border {
            radius: iced::border::Radius {
                top_left: 0.0,
                top_right: 0.0,
                bottom_right: MODAL_RADIUS,
                bottom_left: MODAL_RADIUS,
            },
            ..Default::default()
        },
        ..Default::default()
    });
    container(column![header, hairline(t), body_wrap, hairline(t), footer])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.raised)),
            border: Border {
                color: border_color,
                width: HAIRLINE,
                radius: MODAL_RADIUS.into(),
            },
            shadow: iced::Shadow {
                color: t.shadow,
                offset: iced::Vector::new(0.0, 16.0),
                blur_radius: 40.0,
            },
            ..Default::default()
        })
        .into()
}

fn modal_icon_tile<'a>(
    icon: Element<'a, Message>,
    bg: iced::Color,
    border_col: iced::Color,
) -> Element<'a, Message> {
    container(icon)
        .width(42.0)
        .height(42.0)
        .center_x(42.0)
        .center_y(42.0)
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border_col,
                width: HAIRLINE,
                radius: crate::ui::theme::RADIUS_LG.into(),
            },
            ..Default::default()
        })
        .into()
}

fn kv_fact_row<'a>(
    t: &'static Tokens,
    label: &'static str,
    value: Element<'a, Message>,
) -> Element<'a, Message> {
    row![
        text(crate::i18n::tr(label))
            .size(TEXT_SM)
            .color(t.text_subtle)
            .width(Length::Fixed(92.0)),
        value,
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center)
    .into()
}

fn notice_dialog<'a>(t: &'static Tokens, notice: &str) -> Element<'a, Message> {
    let (title, fg, bg, border_col) = notice_visuals(t, notice);
    let (eyebrow, icon): (&'static str, Element<'a, Message>) = if fg == t.error_fill {
        (
            "SOMETHING WENT WRONG",
            icons::alert_triangle().size(19.0).color(fg).into(),
        )
    } else if fg == t.status.warning {
        (
            "ATTENTION",
            icons::alert().size(19.0).color(fg).into(),
        )
    } else {
        (
            "DONE",
            icons::check().size(19.0).color(fg).into(),
        )
    };
    let card = container(modal_shell(
        t,
        modal_icon_tile(icon, bg, border_col),
        eyebrow,
        fg,
        crate::i18n::tr(title).to_string(),
        None,
        text(crate::i18n::tr_owned(notice))
            .size(TEXT_MD)
            .line_height(line(LINE_MD))
            .color(t.text_muted)
            .into(),
        "Press Esc to close",
        btn::button(t, "OK", btn::Variant::Primary, btn::Size::Regular)
            .on_press(Message::Sidebar(SidebarMsg::ExtensionNoticeDismissed))
            .into(),
        Message::Sidebar(SidebarMsg::ExtensionNoticeDismissed),
        if fg == t.error_fill {
            border_col
        } else {
            t.on_raised.border
        },
    ))
    .width(440.0);
    modal_backdrop(
        t,
        card.into(),
        Message::Sidebar(SidebarMsg::ExtensionNoticeDismissed),
    )
}

fn remove_store_modal_card<'a>(
    t: &'static Tokens,
    store: &Store,
    installed_from: usize,
) -> Element<'a, Message> {
    let summary = if installed_from == 0 {
        format!("Remove store \"{}\"? You can add it again later.", store.name)
    } else {
        format!(
            "{installed_from} installed extension(s) will remain installed, and their source will read \"Removed store\"."
        )
    };
    let danger_border = iced::Color {
        a: 0.45,
        ..t.error_fill
    };
    let details = container(
        column![
            kv_fact_row(
                t,
                "Store",
                text(store.name.clone())
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text)
                    .into(),
            ),
            hairline(t),
            kv_fact_row(
                t,
                "URL",
                text(ellipsis(&store.url, 46))
                    .size(TEXT_SM)
                    .font(crate::ui::theme::MONO)
                    .color(t.text_muted)
                    .into(),
            ),
            hairline(t),
            kv_fact_row(
                t,
                "Installed",
                text(format!("{installed_from} extension(s)"))
                    .size(TEXT_SM)
                    .color(t.text)
                    .into(),
            ),
        ]
        .spacing(SPACE_MD - 2.0),
    )
    .width(Length::Fill)
    .padding(SPACE_MD + 2.0)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.canvas)),
        border: Border {
            color: t.border,
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    });
    modal_shell(
        t,
        modal_icon_tile(
            icons::trash().size(19.0).color(t.error_fill).into(),
            t.error_soft,
            danger_border,
        ),
        "CONFIRM REMOVAL",
        t.error_fill,
        format!("Remove \"{}\"?", store.name),
        Some("Custom store".to_owned()),
        column![hint(t, summary).color(t.text_muted), details]
            .spacing(SPACE_MD)
            .into(),
        "Cannot be undone",
        row![
            btn::button(t, "Cancel", btn::Variant::Secondary, btn::Size::Regular)
                .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled)),
            btn::button_with_icon(
                t,
                icons::trash(),
                "Confirm & Remove",
                btn::Variant::Danger,
                btn::Size::Regular,
            )
            .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmConfirmed)),
        ]
        .spacing(SPACE_MD)
        .into(),
        Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled),
        danger_border,
    )
}

fn modal_backdrop<'a>(
    t: &'static Tokens,
    card: Element<'a, Message>,
    dismiss: Message,
) -> Element<'a, Message> {
    crate::ui::widgets::overlay::modal_layer(card, dismiss, move |card| {
        container(column![
            Space::new().height(Length::FillPortion(11)),
            row![
                Space::new().width(Length::Fill),
                card,
                Space::new().width(Length::Fill),
            ],
            Space::new().height(Length::FillPortion(17)),
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.scrim)),
            ..Default::default()
        })
        .into()
    })
}

fn detail_shell<'a>(
    t: &'static Tokens,
    body: iced::widget::Column<'a, Message>,
) -> Element<'a, Message> {
    let close = row![
        Space::new().width(Length::Fill),
        btn::button_with_icon(
            t,
            icons::close(),
            "Close detail",
            btn::Variant::Ghost,
            btn::Size::Compact,
        )
        .on_press(Message::Sidebar(SidebarMsg::ExtensionDetailClosed)),
    ]
    .align_y(Alignment::Center);
    let inner = column![close, body.spacing(SPACE_LG)]
        .spacing(SPACE_MD)
        .padding(Padding {
            top: SPACE_LG,
            right: SPACE_2XL,
            bottom: SPACE_2XL,
            left: SPACE_2XL,
        })
        .width(Length::Fill)
        .max_width(960.0);
    scroll::visible(t, container(inner).width(Length::Fill).center_x(Length::Fill))
        .height(Length::Fill)
        .into()
}

fn push_ui_panel_and_logs<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    mut body: iced::widget::Column<'a, Message>,
    ext_id: &str,
) -> iced::widget::Column<'a, Message> {
    let is_ui_active = state
        .active_ui_extensions()
        .iter()
        .any(|(id, _)| id == ext_id);
    if is_ui_active {
        let mut actions = row![
            btn::button(
                t,
                "Open / Refresh UI Panel",
                btn::Variant::Secondary,
                btn::Size::Compact,
            )
            .on_press(Message::Sidebar(SidebarMsg::ExtensionUiOpen {
                extension_id: ext_id.to_owned(),
                view_id: "default".to_owned(),
            })),
        ]
        .spacing(SPACE_XS);
        if let Some(views) = state.sidebar.extension_views_schema.get(ext_id)
            && !views.is_empty()
        {
            for view in views {
                actions = actions.push(
                    btn::button(
                        t,
                        format!("Open '{}' in workspace", view.title),
                        btn::Variant::Ghost,
                        btn::Size::Compact,
                    )
                    .on_press(Message::Sidebar(
                        SidebarMsg::ExtensionWorkspaceViewOpen {
                            extension_id: ext_id.to_owned(),
                            view_id: view.id.clone(),
                            title: view.title.clone(),
                        },
                    )),
                );
            }
        } else {
            let ext_name = state
                .extension_ui
                .installed(ext_id)
                .map_or_else(|| ext_id.to_owned(), |r| r.name.clone());
            actions = actions.push(
                btn::button(
                    t,
                    "Open in workspace",
                    btn::Variant::Ghost,
                    btn::Size::Compact,
                )
                .on_press(Message::Sidebar(
                    SidebarMsg::ExtensionWorkspaceViewOpen {
                        extension_id: ext_id.to_owned(),
                        view_id: "default".to_owned(),
                        title: ext_name,
                    },
                )),
            );
        }
        body = body.push(actions.wrap());
    }
    if let Some((panel_ext, view_id, tree)) = &state.sidebar.extension_ui_panel
        && panel_ext == ext_id
    {
        let on_action = move |action_id: String| {
            Message::Sidebar(SidebarMsg::ExtensionUiEvent {
                extension_id: panel_ext.clone(),
                view_id: view_id.clone(),
                action_id,
            })
        };
        body = body.push(crate::ui::sidebar::ext_ui_renderer::render_ui_tree(
            t, tree, &on_action,
        ));
    }
    if let Some(schema) = state.sidebar.extension_settings_schema.get(ext_id)
        && !schema.is_empty()
    {
        let mut form = column![
            text("Extension Settings")
                .size(TEXT_SM)
                .font(UI_FONT_MEDIUM)
                .color(t.text)
        ]
        .spacing(SPACE_XS);
        let values = state.extension_ui.settings_values.get(ext_id);
        for setting in schema {
            let current = values
                .and_then(|m| m.get(&setting.key))
                .or(setting.default.as_ref())
                .cloned()
                .unwrap_or_default();
            let ext_owned = ext_id.to_owned();
            let key_owned = setting.key.clone();
            if setting.setting_type == "bool" {
                let checked = current.eq_ignore_ascii_case("true") || current == "1";
                form = form.push(
                    row![
                        body_text(t, setting.title.clone()).width(Length::Fill),
                        crate::ui::settings::switch_maybe(
                            t,
                            checked,
                            Some(Message::Sidebar(SidebarMsg::ExtensionSettingChanged {
                                extension_id: ext_owned,
                                key: key_owned,
                                value: (!checked).to_string(),
                            })),
                        ),
                    ]
                    .spacing(SPACE_MD)
                    .align_y(Alignment::Center),
                );
            } else {
                form = form.push(
                    column![
                        text(format!("{} ({})", setting.title, setting.key))
                            .size(TEXT_SM)
                            .color(t.text_muted),
                        text_input(
                            setting.default.as_deref().unwrap_or(""),
                            &current,
                        )
                        .on_input(move |value| {
                            Message::Sidebar(SidebarMsg::ExtensionSettingChanged {
                                extension_id: ext_owned.clone(),
                                key: key_owned.clone(),
                                value,
                            })
                        })
                        .size(TEXT_SM)
                        .padding([SPACE_XS + 2.0, SPACE_MD])
                        .style(move |_, status| field::field(t, status)),
                    ]
                    .spacing(2.0),
                );
            }
        }
        body = body.push(form);
    }
    if let Some(reason) = nyawit_extensions::extension_quarantine_reason(ext_id) {
        body = body.push(
            container(
                row![
                    icons::alert_triangle().size(14.0).color(t.status.warning),
                    hint(
                        t,
                        format!(
                            "Paused automatically after repeated runtime errors: {reason}. Other extensions keep running normally. Toggle this extension off and back on to retry."
                        ),
                    )
                    .color(t.text)
                    .width(Length::Fill),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(SPACE_LG)
            .style(move |_| container::Style {
                background: Some(Background::Color(iced::Color {
                    a: if t.dark { 0.14 } else { 0.10 },
                    ..t.status.warning
                })),
                border: Border {
                    color: iced::Color {
                        a: 0.4,
                        ..t.status.warning
                    },
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            }),
        );
    }
    if let Some(record) = state.extension_ui.installed(ext_id) {
        let needs_net = record
            .granted_permissions
            .contains(&Permission::Network);
        let needs_col = record
            .granted_permissions
            .iter()
            .any(|p| matches!(p, Permission::CollectionsRead | Permission::CollectionsWrite));
        if needs_net || needs_col {
            let mut policies = column![].spacing(SPACE_MD);
            if needs_net {
                let hosts_csv = state
                    .extension_ui
                    .http_allowlist
                    .get(ext_id)
                    .map(|v| v.join(", "))
                    .unwrap_or_default();
                let id_owned = ext_id.to_owned();
                policies = policies.push(
                    column![
                        text("Allowed HTTPS Domains (v0.3 network policy)")
                            .size(TEXT_SM)
                            .font(UI_FONT_MEDIUM)
                            .color(t.text),
                        text_input("api.example.com, *.hooks.test", &hosts_csv)
                            .on_input(move |raw_hosts| {
                                Message::Sidebar(SidebarMsg::ExtensionAllowlistChanged {
                                    extension_id: id_owned.clone(),
                                    raw_hosts,
                                })
                            })
                            .size(TEXT_SM)
                            .padding([SPACE_XS + 2.0, SPACE_MD])
                            .style(move |_, status| field::field(t, status)),
                    ]
                    .spacing(SPACE_XS),
                );
            }
            if needs_col {
                let cols_csv = state
                    .extension_ui
                    .allowed_collections
                    .get(ext_id)
                    .map(|v| v.join(", "))
                    .unwrap_or_default();
                let id_owned = ext_id.to_owned();
                policies = policies.push(
                    column![
                        text("Scoped Collection IDs (v0.3 collections policy)")
                            .size(TEXT_SM)
                            .font(UI_FONT_MEDIUM)
                            .color(t.text),
                        text_input("col-1, col-2", &cols_csv)
                            .on_input(move |raw_collections| {
                                Message::Sidebar(SidebarMsg::ExtensionAllowedCollectionsChanged {
                                    extension_id: id_owned.clone(),
                                    raw_collections,
                                })
                            })
                            .size(TEXT_SM)
                            .padding([SPACE_XS + 2.0, SPACE_MD])
                            .style(move |_, status| field::field(t, status)),
                    ]
                    .spacing(SPACE_XS),
                );
            }
            body = body.push(detail_card(t, policies, SPACE_LG));
        }
    }
    let logs = nyawit_extensions::recent_extension_logs(ext_id);
    if !logs.is_empty() {
        body = body.push(detail_card(
            t,
            crate::ui::sidebar::ext_ui_renderer::render_extension_extras(t, None, &logs),
            SPACE_LG,
        ));
    }
    let audits = nyawit_extensions::recent_audit_entries(Some(ext_id));
    if !audits.is_empty() {
        let mut audit_col = column![
            text("Audit Log")
                .size(TEXT_SM)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
        ]
        .spacing(SPACE_XS);
        for entry in audits.iter().rev().take(15).rev() {
            audit_col = audit_col.push(
                text(format!("{} -> {}", entry.action, entry.target))
                    .size(TEXT_SM)
                    .font(crate::ui::theme::MONO)
                    .color(t.text_muted),
            );
        }
        body = body.push(detail_card(t, audit_col, SPACE_LG));
    }
    let report_bug_btn: Element<'a, Message> = button(
        row![
            icons::bug_element(13.0, t.text_muted),
            text(crate::i18n::tr("Report bug"))
                .size(TEXT_SM)
                .color(t.text_muted),
        ]
        .spacing(SPACE_XS + 2.0)
        .align_y(Alignment::Center),
    )
    .on_press(Message::Sidebar(SidebarMsg::ExtensionReportBug(
        ext_id.to_owned(),
    )))
    .padding([SPACE_XS + 2.0, SPACE_MD])
    .style(move |_, status| btn::style(t, btn::Variant::Ghost, status))
    .into();
    if let Some(blocks) = state.sidebar.extension_readmes.get(ext_id)
        && !blocks.is_empty()
    {
        let mut md = column![
            row![
                icons::book_element(14.0, t.accent_text),
                text("README")
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text),
                Space::new().width(Length::Fill),
                report_bug_btn,
            ]
            .spacing(SPACE_MD - 2.0)
            .align_y(Alignment::Center),
            hairline(t),
        ]
        .spacing(SPACE_MD);
        for block in blocks {
            let elem: Element<'a, Message> = match block {
                MdBlock::Heading(level, s) => {
                    let sz = match level {
                        1 => TEXT_XL,
                        2 => TEXT_LG,
                        _ => TEXT_MD,
                    };
                    text(s.clone())
                        .size(sz)
                        .line_height(line(if *level == 1 { LINE_LG } else { LINE_MD }))
                        .font(UI_FONT_MEDIUM)
                        .color(t.text)
                        .into()
                }
                MdBlock::Paragraph(s) => body_text(t, s.clone()).color(t.text_muted).into(),
                MdBlock::Bullet(s) => row![
                    text("•").size(TEXT_MD).color(t.accent_text),
                    body_text(t, s.clone()).color(t.text_muted).width(Length::Fill),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Start)
                .into(),
                MdBlock::Quote(s) => container(
                    row![
                        container(Space::new().width(3.0).height(Length::Fill))
                            .style(move |_| container::Style {
                                background: Some(Background::Color(t.accent)),
                                border: Border {
                                    radius: 2.0.into(),
                                    ..Default::default()
                                },
                                ..Default::default()
                            }),
                        text(s.clone())
                            .size(TEXT_SM)
                            .line_height(line(LINE_SM))
                            .color(t.text_muted)
                            .width(Length::Fill),
                    ]
                    .spacing(SPACE_MD),
                )
                .width(Length::Fill)
                .padding([SPACE_XS + 2.0, SPACE_MD])
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.canvas)),
                    border: Border {
                        radius: RADIUS_SM.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .into(),
                MdBlock::Code(s) => container(
                    text(s.clone())
                        .size(TEXT_SM)
                        .font(crate::ui::theme::MONO)
                        .line_height(line(LINE_SM))
                        .color(t.text),
                )
                .padding(SPACE_MD)
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.canvas)),
                    border: Border {
                        color: t.border,
                        width: HAIRLINE,
                        radius: RADIUS_SM.into(),
                    },
                    ..Default::default()
                })
                .into(),
            };
            md = md.push(elem);
        }
        body = body.push(detail_card(t, md, SPACE_XL));
    } else {
        body = body.push(
            row![Space::new().width(Length::Fill), report_bug_btn].align_y(Alignment::Center),
        );
    }
    body
}

/// One-click repair: re-download exactly the installed version
/// from its own store. Primary when the payload is corrupt (it is
/// the fix being offered), quiet otherwise (a plain reinstall).
fn repair_button<'a>(t: &'static Tokens, id: &str, corrupt: bool) -> Element<'a, Message> {
    btn::button(
        t,
        if corrupt {
            "Repair / reinstall"
        } else {
            "Reinstall"
        },
        if corrupt {
            btn::Variant::Primary
        } else {
            btn::Variant::Secondary
        },
        btn::Size::Compact,
    )
    .on_press(Message::Sidebar(SidebarMsg::ExtensionRepairAsked(
        id.to_owned(),
    )))
    .into()
}

/// The corrupt-payload warning for a detail page: what is wrong,
/// and that repair restores exactly this version without moving
/// the pin, the switch or the rollback target.
fn corrupt_warning<'a>(
    t: &'static Tokens,
    record: &InstalledExtension,
    reason: &str,
) -> Element<'a, Message> {
    let repair = if record.source.store_id().is_some() {
        "Repair re-downloads exactly the installed version from its own store; the pin, switch and rollback target do not move, and any new permission is asked about first."
    } else {
        "Install it again from its folder (Dev / local extension in the Installed tab) to repair it; the switch and rollback target do not move, and any new permission is asked about first."
    };
    container(
        row![
            icons::alert_triangle().size(15.0).color(t.error_fill),
            column![
                text(crate::i18n::tr("Corrupt extension files"))
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.error_fill),
                hint(
                    t,
                    format!("{reason}. It stays off its surfaces until repaired. {repair}"),
                )
                .color(t.text),
            ]
            .spacing(SPACE_XS)
            .width(Length::Fill),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Start),
    )
    .width(Length::Fill)
    .padding(SPACE_LG)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.error_soft)),
        border: Border {
            color: iced::Color {
                a: 0.45,
                ..t.error_fill
            },
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    })
    .into()
}

/// The switch label in a detail action bar: the stored choice,
/// qualified when the extension is nevertheless off its
/// surfaces (corrupt payload or safe mode), so "Enabled" never
/// claims a corrupt extension is running.
fn enabled_label(state: &AppState, record: &InstalledExtension) -> String {
    if !record.enabled {
        "Disabled".to_owned()
    } else if state.extension_ui.corrupt_reason(&record.id).is_some() {
        "Enabled (off until repaired)".to_owned()
    } else if state.extension_ui.installed.safe_mode() {
        "Enabled (safe mode: off)".to_owned()
    } else {
        "Enabled".to_owned()
    }
}

/// Detail for a dev/local extension awaiting approval: the
/// manifest as read from the folder, then the approval panel.
fn local_detail<'a>(
    _state: &'a AppState,
    t: &'static Tokens,
    plan: &'a LocalInstallPlan,
) -> Element<'a, Message> {
    let manifest = &plan.manifest;
    let mut body = column![detail_card(
        t,
        column![
            detail_header(
                t,
                &manifest.name,
                manifest.kind,
                Some(false),
                format!(
                    "v{} · Local (unverified) · by {} · {}",
                    manifest.version, manifest.author, manifest.id,
                ),
            ),
            body_text(t, manifest.description.clone()).color(t.text_muted),
        ]
        .spacing(SPACE_MD),
        SPACE_XL,
    )];
    let permissions: Vec<String> = manifest
        .permissions
        .iter()
        .map(|permission| permission.as_str().to_owned())
        .collect();
    body = body.push(permissions_row(t, &permissions));
    detail_shell(t, body)
}

/// Detail for an installed record the current catalog no longer
/// lists: the record is kept, its grant is shown, and uninstall
/// still works — a catalog change never strands it.
fn record_detail<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    record: &'a InstalledExtension,
) -> Element<'a, Message> {
    let confirm = state
        .sidebar
        .extension_confirm
        .as_ref()
        .filter(|confirm| confirm.extension_id() == Some(record.id.as_str()));
    let permissions: Vec<String> = record
        .granted_permissions
        .iter()
        .map(|permission| permission.as_str().to_owned())
        .collect();
    let mut actions: Vec<Element<'a, Message>> = vec![
        crate::ui::settings::switch_maybe(
            t,
            record.enabled,
            Some(Message::Sidebar(SidebarMsg::ExtensionToggled(
                record.id.clone(),
            ))),
        ),
        body_text(t, enabled_label(state, record)).into(),
        Space::new().width(Length::Fill).into(),
    ];
    if record.source.store_id().is_some() {
        actions.push(repair_button(
            t,
            &record.id,
            state.extension_ui.corrupt_reason(&record.id).is_some(),
        ));
    }
    actions.push(
        btn::button(t, "Uninstall", btn::Variant::Danger, btn::Size::Compact)
            .on_press(Message::Sidebar(SidebarMsg::ExtensionUninstallAsked(
                record.id.clone(),
            )))
            .into(),
    );
    let hero = column![
        detail_header(
            t,
            &record.name,
            record.kind,
            None,
            format!(
                "v{} · {} · {}",
                record.version,
                short_source(&record.source),
                record.id,
            ),
        ),
        hint(
            t,
            if record.source.store_id().is_some() {
                "No longer in the current catalog, so it cannot update or roll back here. The record is kept; uninstalling removes it. Repair still tries its own store's catalog for exactly this version."
            } else {
                "Installed from a local folder, so it cannot update, roll back or be repaired from a store. Install the folder again to replace it, or uninstall it to install from a store instead."
            },
        ),
        hairline(t),
        if confirm.is_some() {
            awaiting_confirm_bar(t)
        } else {
            row(actions)
                .spacing(SPACE_MD)
                .align_y(Alignment::Center)
                .into()
        },
    ]
    .spacing(SPACE_LG);
    let mut body = column![detail_card(t, hero, SPACE_XL)];
    if let Some(reason) = state.extension_ui.corrupt_reason(&record.id) {
        body = body.push(corrupt_warning(t, record, reason));
    }
    body = body.push(permissions_row(t, &permissions));
    body = push_ui_panel_and_logs(state, t, body, &record.id);
    detail_shell(t, body)
}

fn builtin_detail<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    ext: &'static CatalogEntry,
) -> Element<'a, Message> {
    let manifest = &ext.manifest;
    let reapproval = needs_reapproval(&state.extension_enabled, &state.extension_grants, ext);
    let mut head = column![
        row![
            detail_header(
                t,
                &manifest.name,
                manifest.kind,
                Some(true),
                format!(
                    "v{} · Official · by {} · {}",
                    manifest.version, manifest.author, manifest.id,
                ),
            ),
            Space::new().width(Length::Fill),
            switch_for(state, t, ext),
        ]
        .spacing(SPACE_XL)
        .align_y(Alignment::Center),
        body_text(t, manifest.description.clone()).color(t.text_muted),
    ]
    .spacing(SPACE_MD);
    if reapproval {
        head = head.push(hint(
            t,
            "You approved a different permission set than this build declares, so the switch is off. Switch it on again to approve the permissions below.",
        ));
    }
    let permissions: Vec<String> = manifest
        .permissions
        .iter()
        .map(|permission| permission.as_str().to_owned())
        .collect();
    let mut body = column![detail_card(t, head, SPACE_XL)];
    body = body.push(permissions_row(t, &permissions));
    body = body.push(hint(
        t,
        "Switching on asks first: confirming grants exactly the permissions above. The sandboxed WASM guest signs requests sent from a request tab only; if it fails, the send is cancelled rather than going out unsigned. Credential headers and secret values reach the guest only as {{redacted}}.",
    ));
    detail_shell(t, body)
}

fn market_detail<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    entry: &'a CatalogExtension,
) -> Element<'a, Message> {
    let installed = state.extension_ui.installed(&entry.id);
    let busy = state.extension_ui.extension_busy(&entry.id);
    let latest = nyawit_extensions::select_latest_for_channel(entry, state.sidebar.extension_channel)
        .or_else(|| entry.latest_installable())
        .or_else(|| entry.latest());
    let chosen_version = state
        .sidebar
        .extension_version_choice
        .as_ref()
        .filter(|(id, _)| id == &entry.id)
        .map(|(_, version)| *version)
        .filter(|version| entry.version(*version).is_some())
        .unwrap_or_else(|| {
            installed.map_or_else(
                || latest.map_or(Version::new(0, 0, 0), |release| release.version),
                |record| record.version,
            )
        });
    let chosen = entry.version(chosen_version).or(latest);
    let confirm = state
        .sidebar
        .extension_confirm
        .as_ref()
        .filter(|confirm| confirm.extension_id() == Some(entry.id.as_str()));

    let local = installed.filter(|record| record.source.store_id().is_none());
    let mut hero = match local {
        Some(record) => column![
            detail_header(
                t,
                &record.name,
                record.kind,
                Some(false),
                format!(
                    "v{} · {} · {}",
                    record.version,
                    short_source(&record.source),
                    record.id,
                ),
            ),
            hint(
                t,
                format!(
                    "Installed from a local folder (unverified). The store listing with this id is \"{}\" by {}: {}",
                    entry.name, entry.publisher, entry.description
                ),
            ),
        ]
        .spacing(SPACE_MD),
        None => column![
            detail_header(
                t,
                &entry.name,
                entry.kind,
                Some(entry.verified),
                format!(
                    "{} · {} · by {} · {}",
                    installed.map_or_else(
                        || latest
                            .map_or_else(String::new, |release| format!("v{}", release.version)),
                        |record| format!("v{}", record.version),
                    ),
                    short_source(&installed.map_or_else(
                        || {
                            state.extension_ui.market_listing(&entry.id).map_or_else(
                                || InstallSource::Local,
                                |(store, _, _)| InstallSource::Store {
                                    store_id: store.id.clone(),
                                    store_kind: store.kind,
                                },
                            )
                        },
                        |record| record.source.clone(),
                    )),
                    entry.publisher,
                    entry.id,
                ),
            ),
            body_text(t, entry.description.clone()).color(t.text_muted),
        ]
        .spacing(SPACE_MD),
    };

    if local.is_none() && !entry.verified {
        let note = if installed.is_some() {
            "Unverified publisher — installed without an official signature."
        } else {
            "Unverified publisher — review the permissions before installing."
        };
        hero = hero.push(
            container(
                row![
                    icons::alert().size(13.0).color(t.status.warning),
                    hint(t, note).color(t.text),
                ]
                .spacing(SPACE_XS + 2.0)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([SPACE_XS + 2.0, SPACE_MD])
            .style(move |_| container::Style {
                background: Some(Background::Color(iced::Color {
                    a: if t.dark { 0.14 } else { 0.10 },
                    ..t.status.warning
                })),
                border: Border {
                    color: iced::Color {
                        a: 0.35,
                        ..t.status.warning
                    },
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            }),
        );
    }

    // Actions bar inside the hero card, separated by a crisp hairline.
    // While a confirmation panel is open for this extension, hide
    // duplicate Install / Update / Uninstall buttons so there is only
    // ONE primary action button on screen at a time.
    hero = hero.push(hairline(t));
    let mut same_store_notice: Option<String> = None;
    if confirm.is_some() {
        hero = hero.push(awaiting_confirm_bar(t));
    } else {
        match installed {
            None => {
                let channel = state.sidebar.extension_channel;
                let version_buttons: Vec<Element<'a, Message>> = entry
                    .versions_desc()
                    .iter()
                    .map(|release| {
                        let label = if Some(release.version) == latest.map(|r| r.version) {
                            format!("v{} (latest)", release.version)
                        } else {
                            format!("v{}", release.version)
                        };
                        let button = btn::button(
                            t,
                            label,
                            if release.version == chosen_version {
                                btn::Variant::Secondary
                            } else {
                                btn::Variant::Ghost
                            },
                            btn::Size::Compact,
                        );
                        if release.installable() {
                            button
                                .on_press(Message::Sidebar(SidebarMsg::ExtensionVersionChosen(
                                    entry.id.clone(),
                                    release.version,
                                )))
                                .into()
                        } else {
                            button.into()
                        }
                    })
                    .collect();
                let mut meta_pills: Vec<Element<'a, Message>> = Vec::new();
                if let Some(release) = chosen {
                    if let Some(size) = release.size_bytes {
                        meta_pills.push(chip(t, format_bytes(size)));
                    }
                    if release.signature.is_some() {
                        meta_pills.push(pill_tinted(
                            "Signed".to_owned(),
                            t.accent_soft,
                            t.accent_text,
                            None,
                        ));
                    } else {
                        meta_pills.push(pill_tinted(
                            "Unsigned".to_owned(),
                            iced::Color {
                                a: if t.dark { 0.14 } else { 0.10 },
                                ..t.status.warning
                            },
                            t.status.warning,
                            None,
                        ));
                    }
                    meta_pills.push(chip(t, format!("API {}", release.api_version)));
                }
                let install_btn = btn::button_with_icon(
                    t,
                    icons::import(),
                    if busy {
                        "Installing…".to_owned()
                    } else {
                        format!("Install v{chosen_version}")
                    },
                    btn::Variant::Primary,
                    btn::Size::Regular,
                )
                .on_press_maybe((!busy).then_some(Message::Sidebar(
                    SidebarMsg::ExtensionInstallAsked(entry.id.clone()),
                )));
                hero = hero.push(
                    column![
                        row![
                            install_btn,
                            Space::new().width(SPACE_MD),
                            container(
                                row![
                                    btn::button(
                                        t,
                                        "Stable",
                                        if channel == nyawit_extensions::ReleaseChannel::Stable {
                                            btn::Variant::Secondary
                                        } else {
                                            btn::Variant::Ghost
                                        },
                                        btn::Size::Compact,
                                    )
                                    .on_press(Message::Sidebar(SidebarMsg::ExtensionChannelChanged(
                                        nyawit_extensions::ReleaseChannel::Stable,
                                    ))),
                                    btn::button(
                                        t,
                                        "Beta",
                                        if channel == nyawit_extensions::ReleaseChannel::Beta {
                                            btn::Variant::Secondary
                                        } else {
                                            btn::Variant::Ghost
                                        },
                                        btn::Size::Compact,
                                    )
                                    .on_press(Message::Sidebar(SidebarMsg::ExtensionChannelChanged(
                                        nyawit_extensions::ReleaseChannel::Beta,
                                    ))),
                                ]
                                .spacing(2.0),
                            ),
                            Space::new().width(Length::Fill),
                            row(version_buttons).spacing(SPACE_XS),
                        ]
                        .spacing(SPACE_MD)
                        .align_y(Alignment::Center),
                        row(meta_pills).spacing(SPACE_XS).align_y(Alignment::Center),
                    ]
                    .spacing(SPACE_MD),
                );
            }
            Some(record) => {
                let dot_color = if !record.enabled {
                    t.text_subtle
                } else if state.extension_ui.corrupt_reason(&record.id).is_some() {
                    t.error_fill
                } else if state.extension_ui.installed.safe_mode() {
                    t.status.warning
                } else {
                    t.status.success
                };
                let mut actions: Vec<Element<'a, Message>> = vec![
                    crate::ui::settings::switch_maybe(
                        t,
                        record.enabled,
                        Some(Message::Sidebar(SidebarMsg::ExtensionToggled(
                            record.id.clone(),
                        ))),
                    ),
                    row![
                        icons::dot(dot_color),
                        body_text(t, enabled_label(state, record)),
                    ]
                    .spacing(SPACE_XS + 2.0)
                    .align_y(Alignment::Center)
                    .into(),
                    crate::ui::components::vsep(t, 18.0),
                ];
                if record.source.store_id().is_some() || record.is_pinned() {
                    actions.push(pin_button(t, &entry.id, record.is_pinned()));
                }
                if let Some(release) = state.extension_ui.update_available(&entry.id) {
                    let is_corrupt = state.extension_ui.corrupt_reason(&entry.id).is_some();
                    actions.push(
                        btn::button(
                            t,
                            format!("Update to v{}", release.version),
                            if is_corrupt {
                                btn::Variant::Secondary
                            } else {
                                btn::Variant::Primary
                            },
                            btn::Size::Compact,
                        )
                        .on_press_maybe((!busy).then_some(Message::Sidebar(
                            SidebarMsg::ExtensionUpdateAsked(entry.id.clone()),
                        )))
                        .into(),
                    );
                }
                let same_store = state
                    .extension_ui
                    .market_listing(&entry.id)
                    .is_some_and(|(store, _, _)| {
                        record.source.store_id() == Some(store.id.as_str())
                    });
                if let Some(previous) = record.previous_version.filter(|_| same_store) {
                    actions.push(
                        btn::button(
                            t,
                            format!("Rollback to v{previous}"),
                            btn::Variant::Secondary,
                            btn::Size::Compact,
                        )
                        .on_press_maybe((!busy).then_some(Message::Sidebar(
                            SidebarMsg::ExtensionRollback(entry.id.clone()),
                        )))
                        .into(),
                    );
                }
                if record.source.store_id().is_some() {
                    actions.push(repair_button(
                        t,
                        &entry.id,
                        state.extension_ui.corrupt_reason(&entry.id).is_some(),
                    ));
                }
                actions.push(Space::new().width(Length::Fill).into());
                actions.push(
                    btn::button(t, "Uninstall", btn::Variant::Danger, btn::Size::Compact)
                        .on_press_maybe((!busy).then_some(Message::Sidebar(
                            SidebarMsg::ExtensionUninstallAsked(entry.id.clone()),
                        )))
                        .into(),
                );
                hero = hero.push(row(actions).spacing(SPACE_MD).align_y(Alignment::Center));
                if !same_store {
                    same_store_notice = Some(if record.source.store_id().is_some() {
                        format!(
                            "Installed from {}, whose catalog is not available here (the store is disabled, removed, or no longer lists this extension), so update and rollback are not offered here. Re-enable the store under the Stores tab to manage it there.",
                            state.extension_ui.record_source_label(record)
                        )
                    } else {
                        format!(
                            "Installed from {}, so update and rollback are not offered here. Uninstall first to install it from this store.",
                            state.extension_ui.record_source_label(record)
                        )
                    });
                }
            }
        }
    }

    let mut body = column![detail_card(t, hero, SPACE_XL)];
    if let Some(note) = same_store_notice {
        body = body.push(hint(t, note));
    }
    if let Some(record) = installed
        && let Some(reason) = state.extension_ui.corrupt_reason(&record.id)
    {
        body = body.push(corrupt_warning(t, record, reason));
    }
    let shown_permissions: Vec<String> = installed.map_or_else(
        || {
            chosen.map_or_default(|release| {
                release
                    .permissions
                    .iter()
                    .map(|permission| permission.as_str().to_owned())
                    .collect()
            })
        },
        |record| {
            record
                .granted_permissions
                .iter()
                .map(|permission| permission.as_str().to_owned())
                .collect()
        },
    );
    body = body.push(permissions_row(t, &shown_permissions));
    if let Some(record) = installed {
        body = push_ui_panel_and_logs(state, t, body, &record.id);
    }
    detail_shell(t, body)
}

/// Subtle indicator inside the hero card while the confirmation
/// panel below is waiting for the user's decision (replaces the
/// action buttons so no duplicate Install/Update button shows).
fn awaiting_confirm_bar<'a>(t: &'static Tokens) -> Element<'a, Message> {
    row![
        icons::shield_element(14.0, t.accent_text),
        text(crate::i18n::tr("Review and confirm the action below"))
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM)
            .color(t.accent_text),
    ]
    .spacing(SPACE_MD - 2.0)
    .align_y(Alignment::Center)
    .into()
}

/// The approval modal card: header with extension avatar tile + close `×`,
/// structured key-value summary table, deduplicated permissions card, and
/// a tinted footer band with Cancel and the single unmistakable Confirm button.
fn confirm_panel<'a>(
    t: &'static Tokens,
    ui: &ExtUiState,
    name: &str,
    record: Option<&InstalledExtension>,
    confirm: &ExtConfirm,
) -> Element<'a, Message> {
    let spellings = |permissions: &[Permission]| -> Vec<String> {
        permissions
            .iter()
            .map(|permission| permission.as_str().to_owned())
            .collect()
    };
    let mut fact_rows: Vec<(&'static str, Element<'a, Message>)> = Vec::new();
    let (eyebrow, title, subtitle, ext_kind, summary, permissions, added, removed, confirm_label, danger) =
        match confirm {
            ExtConfirm::Plan {
                plan,
                rollback,
                shown_record,
            } => {
                let (eyebrow, title, confirm_label) = if *rollback {
                    (
                        "CONFIRM ROLLBACK",
                        format!("Roll back {} to v{}?", plan.name, plan.version),
                        format!("Roll back to v{}", plan.version),
                    )
                } else {
                    match plan.action {
                        InstallAction::Install => (
                            "INSTALL EXTENSION",
                            format!("Install {}?", plan.name),
                            format!("Confirm & Install v{}", plan.version),
                        ),
                        InstallAction::Update => (
                            "UPDATE EXTENSION",
                            format!("Update {}?", plan.name),
                            format!("Confirm & Update v{}", plan.version),
                        ),
                        InstallAction::ChangeVersion => (
                            "CHANGE VERSION",
                            format!("Switch {} version?", plan.name),
                            format!("Confirm & Switch v{}", plan.version),
                        ),
                        InstallAction::Repair => (
                            "REPAIR EXTENSION",
                            format!("Repair {}?", plan.name),
                            format!("Confirm & Repair v{}", plan.version),
                        ),
                    }
                };
                let (added, removed) = permission_diff(shown_record.as_deref(), plan);
                let mut summary = match plan.action {
                    InstallAction::Repair => {
                        "Re-downloads this exact version to replace corrupt files. Your switch, pin, and rollback target stay unchanged."
                            .to_owned()
                    }
                    InstallAction::Install => {
                        "Review the details and permissions below before downloading and installing."
                            .to_owned()
                    }
                    _ => {
                        "The version you leave is kept so you can roll back later if needed."
                            .to_owned()
                    }
                };
                if plan.action != InstallAction::Repair
                    && let Some(record) = shown_record.as_deref()
                    && record.pinned_version.is_some()
                {
                    summary.push_str(" Confirming moves your pin to the new version.");
                }
                fact_rows.push((
                    "Source",
                    text(ui.install_source_label(&plan.source))
                        .size(TEXT_SM)
                        .color(t.text)
                        .into(),
                ));
                fact_rows.push((
                    "Publisher",
                    if plan.verified {
                        row![
                            verified_chip(t, true),
                            text("Verified publisher")
                                .size(TEXT_SM)
                                .color(t.accent_text),
                        ]
                        .spacing(SPACE_XS + 2.0)
                        .align_y(Alignment::Center)
                        .into()
                    } else {
                        row![
                            verified_chip(t, false),
                            text("Unverified publisher")
                                .size(TEXT_SM)
                                .color(t.status.warning),
                        ]
                        .spacing(SPACE_XS + 2.0)
                        .align_y(Alignment::Center)
                        .into()
                    },
                ));
                fact_rows.push((
                    "Security",
                    text(match &plan.signature {
                        Some(sig) => format!("Signed · {}", sig.key_id),
                        None => "Unsigned package".to_owned(),
                    })
                    .size(TEXT_SM)
                    .color(if plan.signature.is_some() {
                        t.text
                    } else {
                        t.status.warning
                    })
                    .into(),
                ));
                let ver_text = match plan.current_version {
                    Some(current) if current != plan.version => {
                        format!("v{current}  →  v{}", plan.version)
                    }
                    _ => format!("v{}", plan.version),
                };
                fact_rows.push((
                    "Version",
                    text(ver_text)
                        .size(TEXT_SM)
                        .font(crate::ui::theme::MONO)
                        .color(t.text)
                        .into(),
                ));
                if let Some(size) = plan.size_bytes {
                    fact_rows.push((
                        "Size",
                        text(format_bytes(size))
                            .size(TEXT_SM)
                            .color(t.text_muted)
                            .into(),
                    ));
                }
                (
                    eyebrow,
                    title,
                    Some(format!("{} · {}", plan.kind.as_str(), plan.id)),
                    plan.kind,
                    summary,
                    spellings(&plan.permissions),
                    spellings(&added),
                    spellings(&removed),
                    confirm_label,
                    false,
                )
            }
            ExtConfirm::Uninstall { record: shown } => {
                fact_rows.push((
                    "Source",
                    text(ui.record_source_label(shown))
                        .size(TEXT_SM)
                        .color(t.text)
                        .into(),
                ));
                fact_rows.push((
                    "Version",
                    text(format!("v{}", shown.version))
                        .size(TEXT_SM)
                        .font(crate::ui::theme::MONO)
                        .color(t.text)
                        .into(),
                ));
                (
                    "CONFIRM REMOVAL",
                    format!("Uninstall {}?", shown.name),
                    Some(format!("{} · {}", shown.kind.as_str(), shown.id)),
                    shown.kind,
                    "Its files, record, and granted permissions will be removed. Your collections and workspaces stay untouched."
                        .to_owned(),
                    Vec::new(),
                    Vec::new(),
                    spellings(&shown.granted_permissions),
                    "Confirm & Uninstall".to_owned(),
                    true,
                )
            }
            ExtConfirm::Local {
                plan,
                source_dir,
                shown_record,
            } => {
                let manifest = &plan.manifest;
                let title = match plan.action {
                    InstallAction::Install => format!("Install {}?", manifest.name),
                    InstallAction::Update => format!("Update {}?", manifest.name),
                    _ => format!("Replace {}?", manifest.name),
                };
                let added: Vec<String> = spellings(&plan.added_permissions);
                let removed: Vec<String> = shown_record.as_deref().map_or_else(Vec::new, |record| {
                    record
                        .granted_permissions
                        .iter()
                        .filter(|permission| !plan.permissions.contains(permission))
                        .map(|permission| permission.as_str().to_owned())
                        .collect()
                });
                let mut summary = "Copies the folder into your extensions directory without modifying the original files.".to_owned();
                if let (Some(current), Some(source)) =
                    (plan.current_version, plan.current_source.as_ref())
                {
                    summary.push_str(&format!(
                        " Overrides v{current} from {} and labels it Local.",
                        ui.install_source_label(source)
                    ));
                }
                fact_rows.push((
                    "Folder",
                    text(ellipsis(&source_dir.display().to_string(), 44))
                        .size(TEXT_SM)
                        .font(crate::ui::theme::MONO)
                        .color(t.text_muted)
                        .into(),
                ));
                fact_rows.push((
                    "Publisher",
                    row![
                        verified_chip(t, false),
                        text(format!("{} (Local · unverified)", manifest.author))
                            .size(TEXT_SM)
                            .color(t.status.warning),
                    ]
                    .spacing(SPACE_XS + 2.0)
                    .align_y(Alignment::Center)
                    .into(),
                ));
                fact_rows.push((
                    "Version",
                    text(match plan.current_version {
                        Some(current) if current.to_string() != manifest.version => {
                            format!("v{current}  →  v{}", manifest.version)
                        }
                        _ => format!("v{}", manifest.version),
                    })
                    .size(TEXT_SM)
                    .font(crate::ui::theme::MONO)
                    .color(t.text)
                    .into(),
                ));
                fact_rows.push((
                    "License",
                    text(manifest.license.clone())
                        .size(TEXT_SM)
                        .color(t.text_muted)
                        .into(),
                ));
                (
                    "LOCAL EXTENSION",
                    title,
                    Some(format!("{} · {}", manifest.kind.as_str(), manifest.id)),
                    manifest.kind,
                    summary,
                    spellings(&plan.permissions),
                    added,
                    removed,
                    "Confirm & Install".to_owned(),
                    false,
                )
            }
            ExtConfirm::BuiltinGrant {
                id,
                name: grant_name,
                version,
                permissions,
                shown_grant,
            } => {
                let already: Vec<String> = shown_grant.clone();
                let removed: Vec<String> = already
                    .iter()
                    .filter(|permission| !permissions.contains(permission))
                    .cloned()
                    .collect();
                let added: Vec<String> = permissions
                    .iter()
                    .filter(|permission| !already.contains(permission))
                    .cloned()
                    .collect();
                fact_rows.push((
                    "Source",
                    text("Built-in · Official")
                        .size(TEXT_SM)
                        .color(t.text)
                        .into(),
                ));
                fact_rows.push((
                    "Version",
                    text(format!("v{version}"))
                        .size(TEXT_SM)
                        .font(crate::ui::theme::MONO)
                        .color(t.text)
                        .into(),
                ));
                (
                    "PERMISSION APPROVAL",
                    format!("Enable {grant_name}?"),
                    Some(id.clone()),
                    ExtensionKind::Auth,
                    "Nothing is granted until you confirm. Switching it off later revokes these permissions."
                        .to_owned(),
                    permissions.clone(),
                    added,
                    removed,
                    "Confirm & Enable".to_owned(),
                    false,
                )
            }
            ExtConfirm::RemoveStore { .. } => return Space::new().into(),
        };
    let _ = name;
    let _ = record;

    // Structured key-value details table.
    let mut detail_rows: Vec<Element<'a, Message>> = Vec::new();
    for (idx, (label, val)) in fact_rows.into_iter().enumerate() {
        if idx > 0 {
            detail_rows.push(hairline(t));
        }
        detail_rows.push(kv_fact_row(t, label, val));
    }
    let facts_card = container(column(detail_rows).spacing(SPACE_MD - 2.0))
        .width(Length::Fill)
        .padding(SPACE_MD + 2.0)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.canvas)),
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        });

    let chips = |list: &[String], accent: bool, is_removed: bool| -> Vec<Element<'a, Message>> {
        if list.is_empty() {
            vec![pill_tinted(
                "no permissions".to_owned(),
                t.accent_soft,
                t.accent_text,
                None,
            )]
        } else {
            list.iter()
                .map(|permission| {
                    if is_removed {
                        pill_tinted(permission.clone(), t.error_soft, t.error_fill, None)
                    } else if accent {
                        pill_tinted(permission.clone(), t.accent_soft, t.accent_text, None)
                    } else {
                        chip(t, permission.clone())
                    }
                })
                .collect()
        }
    };

    // Deduplicated permissions card.
    let same_as_added = !added.is_empty() && added == permissions && removed.is_empty();
    let perm_count_label = if permissions.is_empty() && removed.is_empty() {
        "None".to_owned()
    } else if !permissions.is_empty() {
        format!("{}", permissions.len())
    } else {
        format!("-{}", removed.len())
    };
    let mut perms_inner = column![
        row![
            icons::shield_element(14.0, if danger { t.error_fill } else { t.accent_text }),
            text(crate::i18n::tr("Permissions"))
                .size(TEXT_SM)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            pill_tinted(
                perm_count_label,
                t.hover,
                t.text_muted,
                None,
            ),
        ]
        .spacing(SPACE_XS + 2.0)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD - 2.0);
    if same_as_added {
        perms_inner = perms_inner.push(
            row![
                text("Will grant")
                    .size(11.5)
                    .color(t.text_subtle)
                    .width(Length::Fixed(92.0)),
                row(chips(&permissions, true, false)).spacing(SPACE_XS).wrap(),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    } else if !permissions.is_empty() || (added.is_empty() && removed.is_empty()) {
        perms_inner = perms_inner.push(
            row![
                text("Declared")
                    .size(11.5)
                    .color(t.text_subtle)
                    .width(Length::Fixed(92.0)),
                row(chips(&permissions, false, false)).spacing(SPACE_XS).wrap(),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    }
    if !same_as_added && !added.is_empty() {
        perms_inner = perms_inner.push(
            row![
                text("New")
                    .size(11.5)
                    .color(t.accent_text)
                    .width(Length::Fixed(92.0)),
                row(chips(&added, true, false)).spacing(SPACE_XS).wrap(),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    }
    if !removed.is_empty() {
        perms_inner = perms_inner.push(
            row![
                text("Will revoke")
                    .size(11.5)
                    .color(t.error_fill)
                    .width(Length::Fixed(92.0)),
                row(chips(&removed, false, true)).spacing(SPACE_XS).wrap(),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    }
    let perms_card = container(perms_inner)
        .width(Length::Fill)
        .padding(SPACE_MD + 2.0)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.canvas)),
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        });

    let icon_tile: Element<'a, Message> = if danger {
        modal_icon_tile(
            icons::trash().size(19.0).color(t.error_fill).into(),
            t.error_soft,
            iced::Color {
                a: 0.45,
                ..t.error_fill
            },
        )
    } else {
        kind_avatar(t, ext_kind, 42.0, 20.0, crate::ui::theme::RADIUS_LG)
    };
    let border_col = if danger {
        iced::Color {
            a: 0.45,
            ..t.error_fill
        }
    } else {
        t.on_raised.border
    };
    modal_shell(
        t,
        icon_tile,
        eyebrow,
        if danger { t.error_fill } else { t.accent_text },
        title,
        subtitle,
        column![
            text(summary)
                .size(TEXT_SM)
                .line_height(line(LINE_SM))
                .color(t.text_muted),
            facts_card,
            perms_card,
        ]
        .spacing(SPACE_MD)
        .into(),
        "Nothing changes until you confirm",
        row![
            btn::button(t, "Cancel", btn::Variant::Secondary, btn::Size::Regular)
                .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled)),
            btn::button_with_icon(
                t,
                if danger {
                    icons::trash()
                } else {
                    icons::check()
                },
                confirm_label,
                if danger {
                    btn::Variant::Danger
                } else {
                    btn::Variant::Primary
                },
                btn::Size::Regular,
            )
            .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmConfirmed)),
        ]
        .spacing(SPACE_MD)
        .into(),
        Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled),
        border_col,
    )
}

/// One detail header for every detail page: kind avatar tile,
/// title with verified & kind badges, then one clean meta line.
fn detail_header<'a>(
    t: &'static Tokens,
    name: &str,
    kind: ExtensionKind,
    verified: Option<bool>,
    meta: String,
) -> Element<'a, Message> {
    let mut title: Vec<Element<'a, Message>> = vec![
        text(name.to_owned())
            .size(TEXT_XL + 2.0)
            .line_height(line(LINE_LG))
            .font(UI_FONT_MEDIUM)
            .color(t.text)
            .into(),
    ];
    if let Some(verified) = verified {
        title.push(verified_chip(t, verified));
    }
    title.push(kind_pill(t, kind));
    row![
        kind_avatar(t, kind, 48.0, 22.0, crate::ui::theme::RADIUS_LG),
        column![
            row(title).spacing(SPACE_MD - 2.0).align_y(Alignment::Center),
            hint(t, meta).color(t.text_muted),
        ]
        .spacing(SPACE_XS)
        .width(Length::Fill),
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center)
    .into()
}

/// Crisp vector pin/unpin action button styled as a sibling of `Reinstall`
/// (same height, border, radius, and padding as `btn::Variant::Secondary`
/// / `btn::Size::Compact`).
fn pin_button<'a>(t: &'static Tokens, id: &str, pinned: bool) -> Element<'a, Message> {
    let icon_color = if pinned { t.accent_text } else { t.text };
    let label = if pinned { "Pinned" } else { "Pin" };
    let button = button(
        container(
            row![
                icons::pin_element(12.0, icon_color),
                text(label)
                    .size(TEXT_SM)
                    .font(if pinned { UI_FONT_MEDIUM } else { UI_FONT })
                    .wrapping(iced_core::text::Wrapping::None)
                    .color(icon_color),
            ]
            .spacing(SPACE_XS + 2.0)
            .align_y(Alignment::Center),
        )
        .center_y(Length::Fill),
    )
    .on_press(Message::Sidebar(SidebarMsg::ExtensionPinToggled(
        id.to_owned(),
    )))
    .height(crate::ui::theme::CONTROL_SM)
    .padding([0.0, SPACE_MD + HAIRLINE])
    .style(move |_, status| {
        use iced::widget::button::Status;
        let pressed = status == Status::Pressed;
        let hovered = matches!(status, Status::Hovered | Status::Pressed);
        iced::widget::button::Style {
            background: Some(Background::Color(if pinned {
                t.accent_soft
            } else if pressed {
                t.hover
            } else {
                t.surface
            })),
            text_color: icon_color,
            border: Border {
                color: if pinned {
                    iced::Color {
                        a: 0.55,
                        ..t.accent
                    }
                } else if hovered {
                    t.text_muted
                } else {
                    t.border_strong
                },
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        }
    });
    tooltip(
        t,
        button,
        if pinned {
            "Unpin version (allow auto-updates)"
        } else {
            "Pin version (block auto-updates)"
        },
        None,
    )
}

fn permissions_row<'a>(t: &'static Tokens, permissions: &[String]) -> Element<'a, Message> {
    let chips: Vec<Element<'a, Message>> = if permissions.is_empty() {
        vec![pill_tinted(
            "no permissions".to_owned(),
            t.accent_soft,
            t.accent_text,
            None,
        )]
    } else {
        permissions
            .iter()
            .map(|permission| chip(t, permission.clone()))
            .collect()
    };
    detail_card(
        t,
        column![
            row![
                icons::shield_element(14.0, t.accent_text),
                text(crate::i18n::tr("Permissions"))
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text),
            ]
            .spacing(SPACE_MD - 2.0)
            .align_y(Alignment::Center),
            row(chips).spacing(SPACE_XS).wrap(),
            hint(t, "Extensions never receive secret values."),
        ]
        .spacing(SPACE_MD),
        SPACE_LG,
    )
}

fn body_text<'a>(t: &'static Tokens, s: impl Into<String>) -> iced::widget::Text<'a> {
    text(crate::i18n::tr_owned(&s.into()))
        .size(TEXT_MD)
        .line_height(line(LINE_MD))
        .color(t.text)
}

fn hint<'a>(t: &'static Tokens, s: impl Into<String>) -> iced::widget::Text<'a> {
    text(crate::i18n::tr_owned(&s.into()))
        .size(TEXT_SM)
        .line_height(line(LINE_SM))
        .color(t.on_raised.text_muted)
}

/// A declared permission or label chip: shrink-to-fit with no
/// wrapping, so its text is never clipped inside the chip; rows
/// give it its own line instead of squeezing it next to a name.
fn chip<'a>(t: &'static Tokens, label: String) -> Element<'a, Message> {
    container(
        text(label)
            .size(TEXT_SM)
            .line_height(line(LINE_SM))
            .wrapping(iced_core::text::Wrapping::None)
            .color(t.on_raised.text_muted),
    )
    .width(Length::Shrink)
    .padding([SPACE_XS, SPACE_MD])
    .style(move |_| container::Style {
        background: Some(Background::Color(t.on_raised.hover)),
        border: Border {
            radius: RADIUS_SM.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

#[cfg(test)]
#[path = "extensions_tests.rs"]
mod tests;
