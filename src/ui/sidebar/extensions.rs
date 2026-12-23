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
//! Switching an extension on is also the grant of the permissions
//! its manifest declares *at that moment*, recorded as that exact
//! set (`AppState::extension_grants`). If a later build's manifest
//! declares a different set, the recorded grant no longer matches
//! and the switch reads off until the user switches it on again,
//! approving the new set — permissions never widen silently under
//! an old approval, and a session saved before grants were recorded
//! reads off for the same reason.
//!
//! The panel is VS Code shaped: Installed / Marketplace / Stores
//! tabs, a version choice before install, permissions approved
//! before anything installs or updates, pin / update / rollback,
//! uninstall for marketplace extensions (built-ins only disable),
//! verified and source labels, and a Markdown README preview in
//! the detail. The registry core (catalog fetch, download,
//! signature verification) is not connected yet, so stores and
//! installs are a local UI model persisted in the session and the
//! catalog is labelled a sample wherever it shows; see the
//! INTEGRATION note on the model below.

use std::collections::BTreeMap;

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length, Padding};
use nyawit_extensions::{ExtensionKind, Manifest};

use crate::app::AppState;
use crate::message::{Message, SidebarMsg};
use crate::ui::components::button as btn;
use crate::ui::components::{field, hairline, scroll};
use crate::ui::theme::{
    HAIRLINE, LINE_LG, LINE_MD, LINE_SM, RADIUS_SM, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_XL,
    SPACE_XS, TAB_STRIP_HEIGHT, TEXT_LG, TEXT_MD, TEXT_SM, TEXT_XL, Tokens, UI_FONT,
    UI_FONT_ITALIC, UI_FONT_MEDIUM, line,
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
        nyawit_extensions::catalog_extensions()
            .into_iter()
            .map(|extension| {
                let manifest = extension.manifest;
                let actionable = manifest.kind == ExtensionKind::Auth;
                CatalogEntry {
                    default_enabled: !actionable,
                    actionable,
                    manifest,
                }
            })
            .collect()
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
    if builtin(id).is_some() {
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
        .is_some_and(|ext| is_enabled(overrides, grants, &ext))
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
/// store, in the Stores tab). Nothing installs, updates, uninstalls
/// or disappears until this is confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExtConfirm {
    /// Install `id` at exactly `version`; the permissions of that
    /// version are shown and granted by confirming.
    Install { id: String, version: String },
    /// Update `id` to `version`; shown when the new version's
    /// permission set must be approved before it becomes active.
    Update { id: String, version: String },
    /// Uninstall `id` (marketplace extensions only; built-ins can
    /// only be disabled).
    Uninstall { id: String },
    /// Remove the custom store `id` (the official store is built
    /// in and cannot be removed).
    RemoveStore { id: String },
}

impl ExtConfirm {
    /// The extension this confirmation is about, if any.
    pub fn extension_id(&self) -> Option<&str> {
        match self {
            ExtConfirm::Install { id, .. }
            | ExtConfirm::Update { id, .. }
            | ExtConfirm::Uninstall { id } => Some(id),
            ExtConfirm::RemoveStore { .. } => None,
        }
    }
}

// ── Stores, marketplace and installed state (local UI model) ─────
//
// INTEGRATION: the registry core is not wired up yet — there is no
// catalog fetch, download, signature/checksum verification or WASM
// install behind these types. They are the panel's local model:
// stores and install choices persist in the session so the whole
// VS Code flow (add a store, pick a version, approve permissions,
// install, pin, update, rollback, uninstall) is real UI state, and
// the panel labels the catalog as a sample until the fetch lands.
// When the core arrives it replaces `marketplace()` with the
// fetched catalog and the mutators below with verified installs;
// the shapes (store, versioned entry, installed record with the
// granted permission set) are the contract it should keep.

/// The official store: the `nyawit-extensions` registry repo named
/// in docs/EXTENSION-STANDARD.md §16.3. Built in; cannot be removed.
pub(crate) const OFFICIAL_STORE_ID: &str = "nyawit-official";
pub(crate) const OFFICIAL_STORE_NAME: &str = "Nyawit Official";
pub(crate) const OFFICIAL_STORE_URL: &str = "https://github.com/nyawit-dev/nyawit-extensions";

/// One extension store (registry) the marketplace can draw from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ExtStore {
    pub id: String,
    pub name: String,
    pub url: String,
    /// The official store ships with the app and cannot be removed;
    /// stores the user adds are custom and can.
    #[serde(default)]
    pub builtin: bool,
}

impl ExtStore {
    pub fn official() -> Self {
        Self {
            id: OFFICIAL_STORE_ID.to_owned(),
            name: OFFICIAL_STORE_NAME.to_owned(),
            url: OFFICIAL_STORE_URL.to_owned(),
            builtin: true,
        }
    }
}

/// One marketplace extension as installed: the version chosen, the
/// version kept for rollback, the pin, the on/off choice, where it
/// came from, and the exact permission set approved at install (or
/// last update) time.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct InstalledExt {
    pub id: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub store_id: String,
    #[serde(default)]
    pub permissions: Vec<String>,
}

fn default_true() -> bool {
    true
}

/// The panel's persisted local model: the stores and what is
/// installed from them. Built-ins are not in here — they come from
/// the crate catalog and can only be disabled, never uninstalled.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ExtUiState {
    #[serde(default)]
    pub stores: Vec<ExtStore>,
    #[serde(default)]
    pub installed: Vec<InstalledExt>,
}

impl Default for ExtUiState {
    fn default() -> Self {
        Self {
            stores: vec![ExtStore::official()],
            installed: Vec::new(),
        }
    }
}

impl ExtUiState {
    /// Whether nothing differs from a fresh install (the session
    /// then saves nothing for the panel).
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn store(&self, id: &str) -> Option<&ExtStore> {
        self.stores.iter().find(|store| store.id == id)
    }

    /// Display name of the store an extension came from, honest
    /// about a store that has since been removed.
    pub fn source_label(&self, store_id: &str) -> String {
        self.store(store_id)
            .map_or_else(|| "Removed store".to_owned(), |store| store.name.clone())
    }

    pub fn installed(&self, id: &str) -> Option<&InstalledExt> {
        self.installed.iter().find(|ext| ext.id == id)
    }

    fn installed_mut(&mut self, id: &str) -> Option<&mut InstalledExt> {
        self.installed.iter_mut().find(|ext| ext.id == id)
    }

    /// Repair a restored model: the official store is always
    /// present and first, store ids and installed ids are unique,
    /// and an installed record survives only for an extension the
    /// marketplace still lists at a version it still offers (a
    /// hand-edited or older session must not resurrect ghosts).
    pub fn sanitized(mut self) -> Self {
        let mut stores = vec![ExtStore::official()];
        for store in self.stores.drain(..) {
            if store.id != OFFICIAL_STORE_ID
                && !stores.iter().any(|kept| kept.id == store.id)
                && validate_store(&store.name, &store.url).is_ok()
            {
                stores.push(ExtStore {
                    builtin: false,
                    ..store
                });
            }
        }
        self.stores = stores;
        let mut seen = std::collections::BTreeSet::new();
        self.installed.retain(|ext| {
            seen.insert(ext.id.clone())
                && market_entry(&ext.id).is_some_and(|entry| entry.version(&ext.version).is_some())
        });
        self
    }

    /// Add a custom store. Returns its id, or why it was refused
    /// (blank name, non-http(s) URL, or a URL already listed).
    pub fn add_store(&mut self, name: &str, url: &str) -> Result<String, String> {
        let (name, url) = validate_store(name, url)?;
        if self
            .stores
            .iter()
            .any(|store| normalize_url(&store.url) == normalize_url(&url))
        {
            return Err("That store URL is already in the list.".to_owned());
        }
        let base = slug(&name);
        let mut id = base.clone();
        let mut n = 2;
        while self.store(&id).is_some() {
            id = format!("{base}-{n}");
            n += 1;
        }
        self.stores.push(ExtStore {
            id: id.clone(),
            name,
            url,
            builtin: false,
        });
        Ok(id)
    }

    /// Remove a custom store. The official store and unknown ids
    /// refuse. Extensions installed from the store stay installed;
    /// their source reads "Removed store" until uninstalled.
    pub fn remove_store(&mut self, id: &str) -> bool {
        let before = self.stores.len();
        self.stores.retain(|store| store.id != id || store.builtin);
        self.stores.len() != before
    }

    /// Record `entry` installed at exactly `version`, enabled, with
    /// that version's permission set as the approved grant.
    pub fn install(&mut self, entry: &MarketEntry, version: &str) -> Result<(), String> {
        let chosen = entry
            .version(version)
            .ok_or_else(|| format!("{} has no version {version}.", entry.name))?;
        if self.installed(entry.id).is_some() {
            return Err(format!("{} is already installed.", entry.name));
        }
        self.installed.push(InstalledExt {
            id: entry.id.to_owned(),
            version: chosen.version.to_owned(),
            previous_version: None,
            pinned: false,
            enabled: true,
            store_id: entry.store_id.to_owned(),
            permissions: chosen
                .permissions
                .iter()
                .map(|permission| (*permission).to_owned())
                .collect(),
        });
        Ok(())
    }

    /// Remove an installed marketplace extension and its grant.
    /// Built-ins are never in this list, so they cannot be
    /// uninstalled through here — only disabled.
    pub fn uninstall(&mut self, id: &str) -> bool {
        let before = self.installed.len();
        self.installed.retain(|ext| ext.id != id);
        self.installed.len() != before
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> bool {
        match self.installed_mut(id) {
            Some(ext) => {
                ext.enabled = enabled;
                true
            }
            None => false,
        }
    }

    /// Pin or unpin: a pinned extension is never offered an update
    /// until the pin is released.
    pub fn toggle_pin(&mut self, id: &str) -> Option<bool> {
        let ext = self.installed_mut(id)?;
        ext.pinned = !ext.pinned;
        Some(ext.pinned)
    }

    /// Move an installed extension to the marketplace's latest
    /// version, keeping the current one for rollback and recording
    /// the new version's permission set as approved (the confirm
    /// step showed it). Refused while pinned or already latest.
    pub fn update(&mut self, entry: &MarketEntry) -> Result<String, String> {
        let latest = entry.latest();
        let ext = self
            .installed_mut(entry.id)
            .ok_or_else(|| format!("{} is not installed.", entry.name))?;
        if ext.pinned {
            return Err(format!(
                "{} is pinned to v{}; unpin it to update.",
                entry.name, ext.version
            ));
        }
        if ext.version == latest.version {
            return Err(format!("{} is already at the latest version.", entry.name));
        }
        ext.previous_version = Some(std::mem::replace(
            &mut ext.version,
            latest.version.to_owned(),
        ));
        ext.permissions = latest
            .permissions
            .iter()
            .map(|permission| (*permission).to_owned())
            .collect();
        Ok(latest.version.to_owned())
    }

    /// Swap back to the kept previous version (the version rolled
    /// back from becomes the kept one, so this is reversible).
    /// The grant follows the version landed on.
    pub fn rollback(&mut self, id: &str) -> Result<String, String> {
        let entry = market_entry(id);
        let ext = self
            .installed_mut(id)
            .ok_or_else(|| "That extension is not installed.".to_owned())?;
        let previous = ext
            .previous_version
            .take()
            .ok_or_else(|| "No previous version is kept for rollback.".to_owned())?;
        ext.previous_version = Some(std::mem::replace(&mut ext.version, previous));
        if let Some(version) = entry.and_then(|entry| entry.version(&ext.version)) {
            ext.permissions = version
                .permissions
                .iter()
                .map(|permission| (*permission).to_owned())
                .collect();
        }
        Ok(ext.version.clone())
    }
}

/// Trim and validate a store name + URL pair for [`ExtUiState::
/// add_store`] and for sanitizing a restored session.
fn validate_store(name: &str, url: &str) -> Result<(String, String), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the store a name.".to_owned());
    }
    let url = url.trim();
    let host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| "The store URL must start with https:// or http://.".to_owned())?;
    let host = host.split(['/', '?', '#']).next().unwrap_or_default();
    let hostname = host.split(':').next().unwrap_or_default();
    if host.is_empty()
        || url.chars().any(char::is_whitespace)
        || !(hostname.contains('.') || hostname == "localhost")
    {
        return Err(
            "That does not look like a store URL (expected a host like example.com).".to_owned(),
        );
    }
    Ok((name.to_owned(), url.to_owned()))
}

fn normalize_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_lowercase()
}

/// A store id from its name: lowercase alphanumerics and dashes.
fn slug(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_owned();
    if slug.is_empty() {
        "store".to_owned()
    } else {
        slug
    }
}

/// One installable version of a marketplace extension, with the
/// permission set that version declares (shown before install and
/// before an update that changes it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MarketVersion {
    pub version: &'static str,
    pub permissions: &'static [&'static str],
}

/// One marketplace listing. `verified` is the registry's publisher
/// verification; unverified listings say so and never borrow the
/// official look. `readme` is the extension's Markdown
/// documentation, previewed in the detail page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MarketEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub publisher: &'static str,
    pub kind: &'static str,
    pub description: &'static str,
    pub verified: bool,
    pub store_id: &'static str,
    /// Newest first; the first entry is the latest version.
    pub versions: &'static [MarketVersion],
    pub readme: &'static str,
}

impl MarketEntry {
    pub fn latest(&self) -> &'static MarketVersion {
        &self.versions[0]
    }

    pub fn version(&self, version: &str) -> Option<&'static MarketVersion> {
        self.versions.iter().find(|v| v.version == version)
    }

    /// The newer version an installed copy could update to, if any.
    pub fn update_for(&self, installed: &InstalledExt) -> Option<&'static str> {
        (installed.version != self.latest().version).then_some(self.latest().version)
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || [
                self.name,
                self.id,
                self.publisher,
                self.kind,
                self.description,
            ]
            .iter()
            .any(|field| field.to_lowercase().contains(&query))
    }
}

/// The marketplace catalog. INTEGRATION: a local sample until the
/// registry fetch lands — the panel says so wherever these are
/// listed, and no download happens on install yet. Entries are
/// shaped like registry metadata (publisher, versions with their
/// permission sets, verified flag, Markdown README) so the fetch
/// only has to fill the same struct.
pub(crate) fn marketplace() -> &'static [MarketEntry] {
    MARKETPLACE
}

pub(crate) fn market_entry(id: &str) -> Option<&'static MarketEntry> {
    marketplace().iter().find(|entry| entry.id == id)
}

static MARKETPLACE: &[MarketEntry] = &[
    MarketEntry {
        id: "dev.nyawit.theme-sawit-senja",
        name: "Sawit Senja Theme",
        publisher: "Nyawit Dev",
        kind: "theme",
        description: "Tema senja di atas lahan sawit: oranye tanah, hijau tua, teks hangat.",
        verified: true,
        store_id: OFFICIAL_STORE_ID,
        versions: &[
            MarketVersion {
                version: "2.0.0",
                permissions: &[],
            },
            MarketVersion {
                version: "1.0.0",
                permissions: &[],
            },
        ],
        readme: "# Sawit Senja Theme\n\nTema gelap **senja** untuk Nyawit API, terinspirasi langit di atas kebun sawit.\n\n## Fungsi\n\n- Palet oranye tanah dan hijau tua\n- Kontras teks dijaga di atas 4.5:1\n- Cocok untuk kerja malam\n\n## Izin\n\nTema ini tidak meminta izin apa pun: hanya data warna.\n\n## Lisensi\n\nGPL-3.0-or-later. Laporan bug ke repo pembuat.",
    },
    MarketEntry {
        id: "dev.nyawit.snippets-graphql",
        name: "GraphQL Snippets",
        publisher: "Nyawit Dev",
        kind: "snippets",
        description: "Snippet query, mutation, dan fragment GraphQL siap pakai.",
        verified: true,
        store_id: OFFICIAL_STORE_ID,
        versions: &[
            MarketVersion {
                version: "2.0.0",
                permissions: &[],
            },
            MarketVersion {
                version: "1.0.0",
                permissions: &[],
            },
        ],
        readme: "# GraphQL Snippets\n\nSnippet **GraphQL** untuk editor request.\n\n## Contoh pakai\n\nKetik `gql-query` lalu Tab:\n\n```graphql\nquery ($id: ID!) {\n  node(id: $id) { id }\n}\n```\n\n## Izin\n\nTidak meminta izin; hanya data snippet.\n\n## Lisensi\n\nGPL-3.0-or-later.",
    },
    MarketEntry {
        id: "acme.importer-postman-plus",
        name: "Postman Importer Plus",
        publisher: "Acme Tools",
        kind: "importer",
        description: "Impor collection Postman beserta environment dan skripnya.",
        verified: false,
        store_id: OFFICIAL_STORE_ID,
        versions: &[
            MarketVersion {
                version: "2.1.0",
                permissions: &["collections.write", "network"],
            },
            MarketVersion {
                version: "1.4.0",
                permissions: &["collections.write"],
            },
        ],
        readme: "# Postman Importer Plus\n\nMengimpor collection **Postman** ke workspace Nyawit.\n\n## Izin dan alasannya\n\n- `collections.write` — menulis hasil impor sebagai collection baru\n- `network` (v2 saja) — mengambil collection dari URL Postman\n\n> Secret tidak pernah diberikan ke ekstensi, dengan izin apa pun.\n\n## Batasan\n\nSkrip Postman diterjemahkan sebisanya; periksa hasil impor sebelum dipakai.\n\n## Lisensi\n\nMIT. Laporan bug ke repo Acme Tools.",
    },
    MarketEntry {
        id: "komunitas.auth-jwt-helper",
        name: "JWT Auth Helper",
        publisher: "Komunitas Nyawit",
        kind: "auth",
        description: "Menandatangani request dengan JWT RS256 dari variabel environment.",
        verified: false,
        store_id: OFFICIAL_STORE_ID,
        versions: &[
            MarketVersion {
                version: "1.2.0",
                permissions: &["auth.sign", "variables.read"],
            },
            MarketVersion {
                version: "1.0.0",
                permissions: &["auth.sign"],
            },
        ],
        readme: "# JWT Auth Helper\n\nMembuat header `Authorization: Bearer <jwt>` untuk tiap request.\n\n## Izin dan alasannya\n\n- `auth.sign` — menandatangani request keluar\n- `variables.read` — membaca variabel non-secret (issuer, audience)\n\n## Contoh pakai\n\nAktifkan ekstensi, isi variabel `jwt_issuer`, lalu kirim request seperti biasa.\n\n## Lisensi\n\nMIT.",
    },
];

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

fn status_of(state: &AppState, ext: &CatalogEntry) -> &'static str {
    if !ext.actionable {
        "Not connected yet"
    } else if needs_reapproval(&state.extension_enabled, &state.extension_grants, ext) {
        "Permissions changed — approval needed"
    } else if is_enabled(&state.extension_enabled, &state.extension_grants, ext) {
        "Enabled"
    } else {
        "Disabled"
    }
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

/// The Extensions sidebar panel, VS Code style: a title, the
/// Installed / Marketplace / Stores tabs, a search box, and the
/// section list. Picking a row opens its detail in the main area
/// ([`detail_view`]).
pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let tab = state.sidebar.extension_tab;
    let header = container(
        row![
            text(crate::i18n::t!("sidebar.extensions").to_string())
                .size(TEXT_LG)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            hint(
                t,
                format!(
                    "{} installed · {} built-in",
                    state.extension_ui.installed.len(),
                    catalog().len()
                ),
            ),
        ]
        .align_y(Alignment::Center),
    )
    .height(TAB_STRIP_HEIGHT - HAIRLINE)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_LG,
        ..Padding::ZERO
    });
    let tabs = container(
        row![
            tab_button(
                t,
                tab,
                ExtTab::Installed,
                format!(
                    "{} ({})",
                    ExtTab::Installed.label(),
                    state.extension_ui.installed.len() + catalog().len()
                ),
            ),
            tab_button(
                t,
                tab,
                ExtTab::Marketplace,
                ExtTab::Marketplace.label().to_owned()
            ),
            tab_button(
                t,
                tab,
                ExtTab::Stores,
                format!(
                    "{} ({})",
                    ExtTab::Stores.label(),
                    state.extension_ui.stores.len()
                ),
            ),
        ]
        .spacing(SPACE_XS),
    )
    .padding([SPACE_MD, SPACE_LG]);
    let mut parts: Vec<Element<'_, Message>> = vec![header.into(), hairline(t), tabs.into()];
    if tab != ExtTab::Stores {
        let query = &state.sidebar.extension_query;
        parts.push(
            container(
                text_input("Search extensions", query)
                    .on_input(|value| Message::Sidebar(SidebarMsg::ExtensionQueryChanged(value)))
                    .size(TEXT_SM)
                    .padding([SPACE_XS + 2.0, SPACE_MD])
                    .style(move |_, status| field::field(t, status)),
            )
            .padding([0.0, SPACE_LG])
            .into(),
        );
    }
    if let Some(notice) = &state.sidebar.extension_notice {
        parts.push(
            container(
                row![
                    hint(t, notice.clone()).width(Length::Fill),
                    btn::button(t, "Dismiss", btn::Variant::Ghost, btn::Size::Compact)
                        .on_press(Message::Sidebar(SidebarMsg::ExtensionNoticeDismissed)),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            )
            .padding([SPACE_MD, SPACE_LG])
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

fn tab_button<'a>(
    t: &'static Tokens,
    current: ExtTab,
    tab: ExtTab,
    label: String,
) -> Element<'a, Message> {
    let selected = current == tab;
    button(
        text(crate::i18n::tr_owned(&label))
            .size(TEXT_SM)
            .font(if selected { UI_FONT_MEDIUM } else { UI_FONT })
            .color(if selected {
                t.text
            } else {
                t.on_raised.text_muted
            }),
    )
    .on_press(Message::Sidebar(SidebarMsg::ExtensionTabChanged(tab)))
    .padding([SPACE_XS + 2.0, SPACE_MD])
    .style(move |_, status| {
        use iced::widget::button::Status;
        let hovered = matches!(status, Status::Hovered | Status::Pressed);
        iced::widget::button::Style {
            background: if selected {
                Some(Background::Color(t.accent_soft))
            } else {
                hovered.then_some(Background::Color(t.on_raised.hover))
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

fn section_label<'a>(t: &'static Tokens, label: &str) -> Element<'a, Message> {
    container(
        text(crate::i18n::tr(label))
            .size(TEXT_SM)
            .font(UI_FONT_MEDIUM)
            .color(t.on_raised.text_muted),
    )
    .padding([SPACE_MD, SPACE_MD])
    .into()
}

/// Installed: marketplace installs first (with their switches),
/// then the built-ins, which can be disabled but never uninstalled.
fn installed_list<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let query = &state.sidebar.extension_query;
    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    let installed: Vec<(&'static MarketEntry, &InstalledExt)> = state
        .extension_ui
        .installed
        .iter()
        .filter_map(|ext| market_entry(&ext.id).map(|entry| (entry, ext)))
        .filter(|(entry, _)| entry.matches(query))
        .collect();
    rows.push(section_label(t, "Installed from stores"));
    if installed.is_empty() {
        rows.push(
            container(hint(
                t,
                "Nothing installed from a store yet. Browse the Marketplace tab.",
            ))
            .padding([0.0, SPACE_LG])
            .into(),
        );
    } else {
        rows.extend(
            installed
                .iter()
                .map(|(entry, ext)| installed_row(state, t, entry, ext)),
        );
    }
    let builtins: Vec<&CatalogEntry> = catalog()
        .iter()
        .filter(|ext| matches_query(ext, query))
        .collect();
    rows.push(section_label(
        t,
        "Built-in — can be disabled, not uninstalled",
    ));
    if builtins.is_empty() && installed.is_empty() {
        rows.push(
            container(hint(t, "No extension matches the search."))
                .padding([0.0, SPACE_LG])
                .into(),
        );
    }
    rows.extend(builtins.iter().map(|ext| list_row(state, t, ext)));
    scroll::visible(t, column(rows).spacing(SPACE_XS).padding(SPACE_MD))
        .height(Length::Fill)
        .into()
}

/// Marketplace: the sample catalog until the registry fetch lands
/// (labelled as such), each row with its verified/source labels and
/// an Install action that opens the detail's permission approval.
fn marketplace_list<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let query = &state.sidebar.extension_query;
    let mut rows: Vec<Element<'a, Message>> = vec![
        container(hint(
            t,
            "Sample catalog: fetching a store's registry and downloading extensions are not connected yet — installing records your choice locally, with the permissions you approve.",
        ))
        .padding([SPACE_MD, SPACE_LG])
        .into(),
    ];
    if state.extension_ui.stores.iter().any(|store| !store.builtin) {
        rows.push(
            container(hint(
                t,
                "Custom stores are under the Stores tab; their catalogs are not fetched yet.",
            ))
            .padding([0.0, SPACE_LG])
            .into(),
        );
    }
    let shown: Vec<&MarketEntry> = marketplace()
        .iter()
        .filter(|entry| entry.matches(query))
        .collect();
    if shown.is_empty() {
        rows.push(
            container(hint(t, "No extension matches the search."))
                .padding(SPACE_LG)
                .into(),
        );
    }
    rows.extend(shown.iter().map(|entry| marketplace_row(state, t, entry)));
    scroll::visible(t, column(rows).spacing(SPACE_XS).padding(SPACE_MD))
        .height(Length::Fill)
        .into()
}

/// Stores: add a custom store (name + URL), remove one, and see
/// the official store that ships with the app.
fn stores_list<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let sidebar = &state.sidebar;
    let mut rows: Vec<Element<'a, Message>> = vec![section_label(t, "Add Store")];
    rows.push(
        container(
            column![
                text_input("Store name", &sidebar.extension_store_name)
                    .on_input(|value| {
                        Message::Sidebar(SidebarMsg::ExtensionStoreNameChanged(value))
                    })
                    .size(TEXT_SM)
                    .padding([SPACE_XS + 2.0, SPACE_MD])
                    .style(move |_, status| field::field(t, status)),
                text_input(
                    "https://example.com/extensions",
                    &sidebar.extension_store_url
                )
                .on_input(|value| { Message::Sidebar(SidebarMsg::ExtensionStoreUrlChanged(value)) })
                .on_submit(Message::Sidebar(SidebarMsg::ExtensionStoreAdded))
                .size(TEXT_SM)
                .padding([SPACE_XS + 2.0, SPACE_MD])
                .style(move |_, status| field::field(t, status)),
                row![
                    btn::button(t, "Add Store", btn::Variant::Primary, btn::Size::Compact)
                        .on_press(Message::Sidebar(SidebarMsg::ExtensionStoreAdded)),
                    hint(t, "A registry URL serving the extension catalog."),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            ]
            .spacing(SPACE_MD),
        )
        .padding([0.0, SPACE_LG])
        .into(),
    );
    if let Some(error) = &sidebar.extension_store_error {
        rows.push(
            container(
                text(crate::i18n::tr_owned(error))
                    .size(TEXT_SM)
                    .line_height(line(LINE_SM))
                    .color(t.error_fill),
            )
            .padding([SPACE_MD, SPACE_LG])
            .into(),
        );
    }
    rows.push(section_label(t, "Stores"));
    rows.extend(
        state
            .extension_ui
            .stores
            .iter()
            .map(|store| store_row(state, t, store)),
    );
    rows.push(
        container(hint(
            t,
            "Fetching a store's catalog is not connected yet; stores are saved so the marketplace can use them when it lands. Removing a store keeps extensions installed from it.",
        ))
        .padding(SPACE_LG)
        .into(),
    );
    scroll::visible(t, column(rows).spacing(SPACE_XS).padding(SPACE_MD))
        .height(Length::Fill)
        .into()
}

fn store_row<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    store: &'a ExtStore,
) -> Element<'a, Message> {
    let confirming = matches!(
        &state.sidebar.extension_confirm,
        Some(ExtConfirm::RemoveStore { id }) if id == &store.id
    );
    let mut lines = column![
        row![
            body_text(t, store.name.clone()).font(UI_FONT_MEDIUM),
            if store.builtin {
                chip_accent(t, "Official · built-in".to_owned())
            } else {
                chip(t, "Custom".to_owned())
            },
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        hint(t, store.url.clone()),
        hint(
            t,
            format!(
                "{} installed from this store",
                state
                    .extension_ui
                    .installed
                    .iter()
                    .filter(|ext| ext.store_id == store.id)
                    .count()
            ),
        ),
    ]
    .spacing(SPACE_XS)
    .width(Length::Fill);
    if confirming {
        lines = lines.push(hint(
            t,
            "Remove this store? Extensions installed from it stay installed; their source will read \"Removed store\".",
        ));
        lines = lines.push(
            row![
                btn::button(t, "Remove store", btn::Variant::Danger, btn::Size::Compact)
                    .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmConfirmed)),
                btn::button(t, "Cancel", btn::Variant::Secondary, btn::Size::Compact)
                    .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled)),
            ]
            .spacing(SPACE_MD),
        );
    }
    let mut content = row![lines].spacing(SPACE_MD).align_y(Alignment::Center);
    if !store.builtin && !confirming {
        content = content.push(
            btn::button(t, "Remove", btn::Variant::Secondary, btn::Size::Compact).on_press(
                Message::Sidebar(SidebarMsg::ExtensionStoreRemoveAsked(store.id.clone())),
            ),
        );
    }
    container(content)
        .width(Length::Fill)
        .padding(SPACE_MD)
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
    button(container(lines).width(Length::Fill))
        .on_press(Message::Sidebar(SidebarMsg::ExtensionSelected(
            id.to_owned(),
        )))
        .width(Length::Fill)
        .padding(SPACE_MD)
        .style(move |_, status| {
            use iced::widget::button::Status;
            let hovered = matches!(status, Status::Hovered | Status::Pressed);
            iced::widget::button::Style {
                background: if selected {
                    Some(Background::Color(t.on_raised.selected))
                } else {
                    hovered.then_some(Background::Color(t.on_raised.hover))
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

fn verified_chip<'a>(t: &'static Tokens, verified: bool) -> Element<'a, Message> {
    if verified {
        chip_accent(t, "Verified".to_owned())
    } else {
        chip(t, "Unverified".to_owned())
    }
}

fn marketplace_row<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    entry: &'static MarketEntry,
) -> Element<'a, Message> {
    let installed = state.extension_ui.installed(entry.id);
    let selected = state.sidebar.extension_selected.as_deref() == Some(entry.id);
    let lines = column![
        row![
            body_text(t, entry.name.to_owned()).font(UI_FONT_MEDIUM),
            verified_chip(t, entry.verified),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        hint(
            t,
            format!(
                "{} · {} · v{} · {}",
                entry.publisher,
                entry.kind,
                entry.latest().version,
                state.extension_ui.source_label(entry.store_id),
            ),
        ),
        hint(t, entry.description.to_owned()),
    ]
    .spacing(SPACE_XS)
    .width(Length::Fill);
    let action: Element<'a, Message> = match installed {
        Some(ext) => match entry.update_for(ext) {
            Some(version) if !ext.pinned => btn::button(
                t,
                format!("Update to v{version}"),
                btn::Variant::Secondary,
                btn::Size::Compact,
            )
            .on_press(Message::Sidebar(SidebarMsg::ExtensionUpdateAsked(
                entry.id.to_owned(),
            )))
            .into(),
            _ => chip(t, format!("Installed v{}", ext.version)),
        },
        None => btn::button(t, "Install", btn::Variant::Primary, btn::Size::Compact)
            .on_press(Message::Sidebar(SidebarMsg::ExtensionInstallAsked(
                entry.id.to_owned(),
            )))
            .into(),
    };
    row![select_area(t, selected, entry.id, lines.into()), action]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center)
        .into()
}

fn installed_row<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    entry: &'static MarketEntry,
    ext: &'a InstalledExt,
) -> Element<'a, Message> {
    let selected = state.sidebar.extension_selected.as_deref() == Some(entry.id);
    let mut badges: Vec<Element<'a, Message>> = vec![verified_chip(t, entry.verified)];
    if ext.pinned {
        badges.push(chip(t, "Pinned".to_owned()));
    }
    if let Some(version) = entry.update_for(ext) {
        badges.push(chip_accent(t, format!("Update v{version}")));
    }
    let lines = column![
        row![
            body_text(t, entry.name.to_owned()).font(UI_FONT_MEDIUM),
            row(badges).spacing(SPACE_XS),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        hint(
            t,
            format!(
                "v{} · {} · {}",
                ext.version,
                state.extension_ui.source_label(&ext.store_id),
                if ext.enabled { "Enabled" } else { "Disabled" },
            ),
        ),
        hint(t, entry.description.to_owned()),
    ]
    .spacing(SPACE_XS)
    .width(Length::Fill);
    let switch = crate::ui::settings::switch_maybe(
        t,
        ext.enabled,
        Some(Message::Sidebar(SidebarMsg::ExtensionMarketToggled(
            entry.id.to_owned(),
        ))),
    );
    row![select_area(t, selected, entry.id, lines.into()), switch]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center)
        .into()
}

fn list_row<'a>(
    state: &AppState,
    t: &'static Tokens,
    ext: &'a CatalogEntry,
) -> Element<'a, Message> {
    let manifest = &ext.manifest;
    let selected = state.sidebar.extension_selected.as_deref() == Some(ext.id());
    let lines = column![
        row![
            body_text(t, manifest.name.clone()).font(UI_FONT_MEDIUM),
            chip_accent(t, "Verified · Built-in".to_owned()),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        hint(
            t,
            format!(
                "{} · v{} · {}",
                manifest.kind.as_str(),
                manifest.version,
                crate::i18n::tr(status_of(state, ext)),
            ),
        ),
        hint(t, manifest.description.clone()),
    ]
    .spacing(SPACE_XS)
    .width(Length::Fill);
    let content = row![lines, switch_for(state, t, ext)]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center);
    button(container(content).width(Length::Fill))
        .on_press(Message::Sidebar(SidebarMsg::ExtensionSelected(
            ext.id().to_owned(),
        )))
        .width(Length::Fill)
        .padding(SPACE_MD)
        .style(move |_, status| {
            use iced::widget::button::Status;
            let hovered = matches!(status, Status::Hovered | Status::Pressed);
            iced::widget::button::Style {
                background: if selected {
                    Some(Background::Color(t.on_raised.selected))
                } else {
                    hovered.then_some(Background::Color(t.on_raised.hover))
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

/// The selected extension's detail, filling the main area like a
/// VS Code extension page.
pub fn detail_view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let Some(id) = state.sidebar.extension_selected.as_deref() else {
        return container(hint(
            t,
            "Select an extension in the list to see its detail, permissions and documentation.",
        ))
        .padding(SPACE_2XL)
        .into();
    };
    if let Some(ext) = builtin(id) {
        return builtin_detail(state, t, ext);
    }
    if let Some(entry) = market_entry(id) {
        return market_detail(state, t, entry);
    }
    container(hint(t, "Select an extension in the list."))
        .padding(SPACE_2XL)
        .into()
}

fn detail_shell<'a>(
    t: &'static Tokens,
    body: iced::widget::Column<'a, Message>,
) -> Element<'a, Message> {
    scroll::visible(
        t,
        body.spacing(SPACE_XL)
            .padding(SPACE_2XL)
            .width(Length::Fill)
            .max_width(880.0),
    )
    .height(Length::Fill)
    .into()
}

fn builtin_detail<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    ext: &'static CatalogEntry,
) -> Element<'a, Message> {
    let manifest = &ext.manifest;
    let reapproval = needs_reapproval(&state.extension_enabled, &state.extension_grants, ext);
    let mut head = column![
        text(manifest.name.clone())
            .size(TEXT_XL)
            .line_height(line(LINE_LG))
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        row![
            chip_accent(t, "Verified".to_owned()),
            chip(t, "Source: Built-in".to_owned()),
            chip(t, format!("v{}", manifest.version)),
        ]
        .spacing(SPACE_XS),
        hint(
            t,
            format!(
                "{} · {} · by {} · {}",
                manifest.id,
                manifest.kind.as_str(),
                manifest.author,
                crate::i18n::tr(status_of(state, ext)),
            ),
        ),
        body_text(t, manifest.description.clone()),
        hint(
            t,
            "Built-in extensions ship with the app: they can be disabled, never uninstalled, and they update with the app (no pin or rollback).",
        ),
    ]
    .spacing(SPACE_MD);
    if !ext.actionable {
        head = head.push(hint(
            t,
            "Listed from its manifest; this build does not apply it yet, so the switch is disabled rather than decorative.",
        ));
    }
    if reapproval {
        head = head.push(hint(
            t,
            "You approved a different permission set than this build declares, so the switch is off. Switch it on again to approve the permissions shown below.",
        ));
    }
    let permissions: Vec<String> = manifest
        .permissions
        .iter()
        .map(|permission| permission.as_str().to_owned())
        .collect();
    let readme = format!(
        "# {}\n\n{}\n\n## Permissions\n\n{}\n\n## Source\n\nBuilt into Nyawit API by {}. License: {}.",
        manifest.name,
        manifest.description,
        if permissions.is_empty() {
            "This extension asks for no permissions.".to_owned()
        } else {
            permissions
                .iter()
                .map(|permission| format!("- `{permission}`"))
                .collect::<Vec<_>>()
                .join("\n")
        },
        manifest.author,
        manifest.license,
    );
    let body = column![
        row![head.width(Length::Fill), switch_for(state, t, ext)]
            .spacing(SPACE_XL)
            .align_y(Alignment::Center),
        permissions_row(t, &permissions),
        hint(
            t,
            "Switching on is your grant of exactly the permissions above, bound to that set: if a later build changes the set, the switch turns itself off until you approve again. The example auth extension is live within one surface only — its sandboxed WASM guest signs requests sent from a request tab; the runner, CLI, MCP sends and other protocols are not signed, and if the guest fails the send is cancelled rather than going out unsigned.",
        ),
        hint(
            t,
            "Sandbox: extensions never receive secret values. The request an auth guest signs is redacted first — credential headers, token-like parameters, URL userinfo and secret values reach the guest only as {{redacted}}, and a returned header containing that placeholder is dropped, never sent.",
        ),
        section_label(t, "Documentation"),
        markdown_view(t, &readme),
        hint(
            t,
            format!(
                "WASM host API {} · {} catalog extensions from the host crate.",
                nyawit_extensions::HOST_API_VERSION,
                catalog().len()
            ),
        ),
    ];
    detail_shell(t, body)
}

fn market_detail<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    entry: &'static MarketEntry,
) -> Element<'a, Message> {
    let installed = state.extension_ui.installed(entry.id);
    let chosen_version = state
        .sidebar
        .extension_version_choice
        .as_ref()
        .filter(|(id, _)| id == entry.id)
        .map(|(_, version)| version.as_str())
        .filter(|version| entry.version(version).is_some())
        .unwrap_or_else(|| installed.map_or(entry.latest().version, |ext| ext.version.as_str()));
    let chosen = entry.version(chosen_version).unwrap_or(entry.latest());
    let confirm = state
        .sidebar
        .extension_confirm
        .as_ref()
        .filter(|confirm| confirm.extension_id() == Some(entry.id));

    let mut body = column![
        text(entry.name.to_owned())
            .size(TEXT_XL)
            .line_height(line(LINE_LG))
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        row![
            verified_chip(t, entry.verified),
            chip(
                t,
                format!(
                    "Source: {}",
                    state.extension_ui.source_label(entry.store_id)
                ),
            ),
            chip(t, entry.kind.to_owned()),
        ]
        .spacing(SPACE_XS),
        hint(t, format!("{} · by {}", entry.id, entry.publisher),),
        body_text(t, entry.description.to_owned()),
    ]
    .spacing(SPACE_MD);

    if !entry.verified {
        body = body.push(hint(
            t,
            "This publisher is not verified. Check the permissions below before installing.",
        ));
    }
    if let Some(confirm) = confirm {
        body = body.push(confirm_panel(t, entry, confirm));
    }

    // Actions: install with a version choice, or the installed
    // lifecycle (enable/disable, pin, update, rollback, uninstall).
    match installed {
        None => {
            let version_buttons: Vec<Element<'a, Message>> = entry
                .versions
                .iter()
                .map(|version| {
                    let label = if version.version == entry.latest().version {
                        format!("v{} (latest)", version.version)
                    } else {
                        format!("v{}", version.version)
                    };
                    btn::button(
                        t,
                        label,
                        if version.version == chosen_version {
                            btn::Variant::Secondary
                        } else {
                            btn::Variant::Ghost
                        },
                        btn::Size::Compact,
                    )
                    .on_press(Message::Sidebar(SidebarMsg::ExtensionVersionChosen(
                        entry.id.to_owned(),
                        version.version.to_owned(),
                    )))
                    .into()
                })
                .collect();
            body = body.push(section_label(t, "Version to install"));
            body = body.push(row(version_buttons).spacing(SPACE_MD));
            body = body.push(
                row![
                    btn::button(
                        t,
                        format!("Install v{chosen_version}"),
                        btn::Variant::Primary,
                        btn::Size::Regular,
                    )
                    .on_press(Message::Sidebar(
                        SidebarMsg::ExtensionInstallAsked(entry.id.to_owned(),)
                    )),
                    hint(t, "You approve its permissions before anything installs."),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            );
        }
        Some(ext) => {
            let switch = crate::ui::settings::switch_maybe(
                t,
                ext.enabled,
                Some(Message::Sidebar(SidebarMsg::ExtensionMarketToggled(
                    entry.id.to_owned(),
                ))),
            );
            let mut actions: Vec<Element<'a, Message>> = vec![
                switch,
                body_text(
                    t,
                    if ext.enabled { "Enabled" } else { "Disabled" }.to_owned(),
                )
                .into(),
                btn::button(
                    t,
                    if ext.pinned {
                        format!("Unpin v{}", ext.version)
                    } else {
                        format!("Pin v{}", ext.version)
                    },
                    btn::Variant::Secondary,
                    btn::Size::Compact,
                )
                .on_press(Message::Sidebar(SidebarMsg::ExtensionPinToggled(
                    entry.id.to_owned(),
                )))
                .into(),
            ];
            if let Some(version) = entry.update_for(ext) {
                let update = btn::button(
                    t,
                    if ext.pinned {
                        format!("Update to v{version} (pinned)")
                    } else {
                        format!("Update to v{version}")
                    },
                    btn::Variant::Primary,
                    btn::Size::Compact,
                );
                actions.push(
                    if ext.pinned {
                        update
                    } else {
                        update.on_press(Message::Sidebar(SidebarMsg::ExtensionUpdateAsked(
                            entry.id.to_owned(),
                        )))
                    }
                    .into(),
                );
            }
            if let Some(previous) = &ext.previous_version {
                actions.push(
                    btn::button(
                        t,
                        format!("Rollback to v{previous}"),
                        btn::Variant::Secondary,
                        btn::Size::Compact,
                    )
                    .on_press(Message::Sidebar(SidebarMsg::ExtensionRollback(
                        entry.id.to_owned(),
                    )))
                    .into(),
                );
            }
            actions.push(
                btn::button(t, "Uninstall", btn::Variant::Danger, btn::Size::Compact)
                    .on_press(Message::Sidebar(SidebarMsg::ExtensionUninstallAsked(
                        entry.id.to_owned(),
                    )))
                    .into(),
            );
            body = body.push(hint(
                t,
                format!(
                    "Installed v{}{} · source {}",
                    ext.version,
                    if ext.pinned { " · pinned" } else { "" },
                    state.extension_ui.source_label(&ext.store_id),
                ),
            ));
            body = body.push(row(actions).spacing(SPACE_MD).align_y(Alignment::Center));
            if ext.pinned && entry.update_for(ext).is_some() {
                body = body.push(hint(
                    t,
                    "Pinned: this extension will not update until you unpin it.",
                ));
            }
        }
    }

    let shown_permissions: Vec<String> = match confirm {
        Some(ExtConfirm::Install { version, .. } | ExtConfirm::Update { version, .. }) => entry
            .version(version)
            .map(|v| {
                v.permissions
                    .iter()
                    .map(|permission| (*permission).to_owned())
                    .collect()
            })
            .unwrap_or_default(),
        _ => installed.map_or_else(
            || {
                chosen
                    .permissions
                    .iter()
                    .map(|permission| (*permission).to_owned())
                    .collect()
            },
            |ext| ext.permissions.clone(),
        ),
    };
    body = body.push(permissions_row(t, &shown_permissions));
    body = body.push(hint(
        t,
        "Permissions are shown before install and granted exactly as listed; an update that changes the set asks again. Extensions never receive secret values.",
    ));
    body = body.push(section_label(t, "Documentation"));
    body = body.push(markdown_view(t, entry.readme));
    body = body.push(hint(
        t,
        "Sample catalog entry: registry fetch, download and signature verification are not connected yet, so installing records the choice locally only.",
    ));
    detail_shell(t, body)
}

/// The approval step: what will happen, the exact permission set
/// being granted, and Confirm / Cancel. Nothing has happened yet
/// while this is showing.
fn confirm_panel<'a>(
    t: &'static Tokens,
    entry: &'static MarketEntry,
    confirm: &ExtConfirm,
) -> Element<'a, Message> {
    let (title, detail, permissions, confirm_label, danger) = match confirm {
        ExtConfirm::Install { version, .. } => (
            format!("Install {} v{version}?", entry.name),
            format!(
                "From {} · {}. Confirming grants exactly the permissions below.",
                entry.publisher,
                if entry.verified {
                    "verified publisher"
                } else {
                    "unverified publisher"
                },
            ),
            entry
                .version(version)
                .map(|v| v.permissions)
                .unwrap_or_default(),
            "Install".to_owned(),
            false,
        ),
        ExtConfirm::Update { version, .. } => (
            format!("Update {} to v{version}?", entry.name),
            "The current version is kept for rollback. Confirming grants exactly the permissions below for the new version.".to_owned(),
            entry
                .version(version)
                .map(|v| v.permissions)
                .unwrap_or_default(),
            format!("Update to v{version}"),
            false,
        ),
        ExtConfirm::Uninstall { .. } => (
            format!("Uninstall {}?", entry.name),
            "Its archive, assets and per-extension data are removed. Your collections and workspaces are not touched.".to_owned(),
            &[][..],
            "Uninstall".to_owned(),
            true,
        ),
        ExtConfirm::RemoveStore { .. } => return Space::new().into(),
    };
    let chips: Vec<Element<'a, Message>> = if permissions.is_empty() {
        vec![chip(t, "no permissions".to_owned())]
    } else {
        permissions
            .iter()
            .map(|permission| chip(t, (*permission).to_owned()))
            .collect()
    };
    container(
        column![
            body_text(t, title).font(UI_FONT_MEDIUM),
            hint(t, detail),
            row![hint(t, "Permissions:"), row(chips).spacing(SPACE_XS)]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            row![
                btn::button(
                    t,
                    confirm_label,
                    if danger {
                        btn::Variant::Danger
                    } else {
                        btn::Variant::Primary
                    },
                    btn::Size::Regular,
                )
                .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmConfirmed)),
                btn::button(t, "Cancel", btn::Variant::Secondary, btn::Size::Regular)
                    .on_press(Message::Sidebar(SidebarMsg::ExtensionConfirmCancelled)),
            ]
            .spacing(SPACE_MD),
        ]
        .spacing(SPACE_MD),
    )
    .width(Length::Fill)
    .padding(SPACE_LG)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.accent_soft)),
        border: Border {
            radius: RADIUS_SM.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

fn permissions_row<'a>(t: &'static Tokens, permissions: &[String]) -> Element<'a, Message> {
    let chips: Vec<Element<'a, Message>> = if permissions.is_empty() {
        vec![chip(t, "no permissions".to_owned())]
    } else {
        permissions
            .iter()
            .map(|permission| chip(t, permission.clone()))
            .collect()
    };
    row![hint(t, "Permissions:"), row(chips).spacing(SPACE_XS)]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center)
        .into()
}

/// The simple Markdown preview of an extension's README.
fn markdown_view<'a>(t: &'static Tokens, source: &str) -> Element<'a, Message> {
    let blocks: Vec<Element<'a, Message>> = markdown_blocks(source)
        .into_iter()
        .map(|block| match block {
            MdBlock::Heading(level, value) => text(crate::i18n::tr_owned(&value))
                .size(match level {
                    1 => TEXT_LG,
                    2 => TEXT_MD,
                    _ => TEXT_SM,
                })
                .line_height(line(LINE_MD))
                .font(UI_FONT_MEDIUM)
                .color(t.text)
                .into(),
            MdBlock::Paragraph(value) => body_text(t, value).into(),
            MdBlock::Bullet(value) => row![hint(t, "•"), body_text(t, value).width(Length::Fill),]
                .spacing(SPACE_MD)
                .into(),
            MdBlock::Quote(value) => text(crate::i18n::tr_owned(&value))
                .size(TEXT_MD)
                .line_height(line(LINE_MD))
                .font(UI_FONT_ITALIC)
                .color(t.on_raised.text_muted)
                .into(),
            MdBlock::Code(code) => container(
                text(code)
                    .size(TEXT_SM)
                    .line_height(line(LINE_SM))
                    .color(t.text),
            )
            .width(Length::Fill)
            .padding(SPACE_MD)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.on_raised.hover)),
                border: Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into(),
        })
        .collect();
    column(blocks).spacing(SPACE_MD).width(Length::Fill).into()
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

/// A declared permission, shown muted with its standard spelling: it
/// states what the extension may touch, it is not a control.
fn chip<'a>(t: &'static Tokens, label: String) -> Element<'a, Message> {
    container(
        text(label)
            .size(TEXT_SM)
            .line_height(line(LINE_SM))
            .color(t.on_raised.text_muted),
    )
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

/// A trust label (Verified, Official, an available update): accent
/// tinted so it reads as a positive mark, not a control.
fn chip_accent<'a>(t: &'static Tokens, label: String) -> Element<'a, Message> {
    container(
        text(crate::i18n::tr_owned(&label))
            .size(TEXT_SM)
            .line_height(line(LINE_SM))
            .color(t.accent_text),
    )
    .padding([SPACE_XS, SPACE_MD])
    .style(move |_| container::Style {
        background: Some(Background::Color(t.accent_soft)),
        border: Border {
            radius: RADIUS_SM.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_add_validate_and_remove_but_official_stays() {
        let mut ui = ExtUiState::default();
        assert!(ui.is_default());
        assert_eq!(ui.stores.len(), 1);
        assert!(ui.stores[0].builtin);

        // Blank name, non-http URL and a host without a dot refuse.
        assert!(ui.add_store("  ", "https://example.com").is_err());
        assert!(ui.add_store("Mine", "ftp://example.com").is_err());
        assert!(ui.add_store("Mine", "https://localhostish").is_err());
        assert!(ui.add_store("Mine", "https://exa mple.com").is_err());

        let id = ui
            .add_store("Toko Saya", "https://example.com/extensions/")
            .expect("custom store added");
        assert_eq!(id, "toko-saya");
        assert!(!ui.is_default());
        // The same URL again (any case, trailing slash) refuses.
        assert!(
            ui.add_store("Copy", "HTTPS://EXAMPLE.COM/EXTENSIONS")
                .is_err()
        );
        // A second store with the same name gets a distinct id.
        let id2 = ui
            .add_store("Toko Saya", "https://other.example.com")
            .expect("second store added");
        assert_eq!(id2, "toko-saya-2");

        // The official store cannot be removed; custom ones can.
        assert!(!ui.remove_store(OFFICIAL_STORE_ID));
        assert!(ui.remove_store(&id));
        assert!(!ui.remove_store(&id));
        assert_eq!(ui.source_label(&id), "Removed store");
    }

    #[test]
    fn install_chosen_version_then_pin_update_rollback_uninstall() {
        let entry = market_entry("acme.importer-postman-plus").expect("sample entry");
        let mut ui = ExtUiState::default();

        // A version the entry does not offer refuses.
        assert!(ui.install(entry, "9.9.9").is_err());
        // Install v1 (the older version) on purpose: its permission
        // set is the grant recorded.
        ui.install(entry, "1.4.0").expect("installed v1");
        assert!(ui.install(entry, "2.1.0").is_err(), "already installed");
        let ext = ui.installed(entry.id).expect("installed");
        assert_eq!(ext.version, "1.4.0");
        assert!(ext.enabled);
        assert_eq!(ext.permissions, ["collections.write"]);
        assert_eq!(entry.update_for(ext), Some("2.1.0"));

        // Disable/enable and pin: pinned refuses the update.
        assert!(ui.set_enabled(entry.id, false));
        assert!(!ui.installed(entry.id).expect("installed").enabled);
        assert!(ui.set_enabled(entry.id, true));
        assert_eq!(ui.toggle_pin(entry.id), Some(true));
        assert!(ui.update(entry).is_err(), "pinned");
        assert_eq!(ui.toggle_pin(entry.id), Some(false));

        // Update keeps v1 for rollback and records v2's wider grant
        // (the confirm step showed it before this ran).
        assert_eq!(ui.update(entry).expect("updated"), "2.1.0");
        let ext = ui.installed(entry.id).expect("installed");
        assert_eq!(ext.previous_version.as_deref(), Some("1.4.0"));
        assert_eq!(ext.permissions, ["collections.write", "network"]);
        assert!(ui.update(entry).is_err(), "already latest");

        // Rollback lands on v1 with v1's grant, and is reversible.
        assert_eq!(ui.rollback(entry.id).expect("rolled back"), "1.4.0");
        let ext = ui.installed(entry.id).expect("installed");
        assert_eq!(ext.permissions, ["collections.write"]);
        assert_eq!(ext.previous_version.as_deref(), Some("2.1.0"));

        // Uninstall removes the record; built-ins were never in it.
        assert!(ui.uninstall(entry.id));
        assert!(!ui.uninstall(entry.id));
        assert!(ui.rollback(entry.id).is_err());
    }

    #[test]
    fn sanitized_restores_official_store_and_drops_ghosts() {
        let restored = ExtUiState {
            stores: vec![
                ExtStore {
                    id: "mine".to_owned(),
                    name: "Mine".to_owned(),
                    url: "https://example.com".to_owned(),
                    builtin: true, // a hand-edited session cannot forge this
                },
                ExtStore {
                    id: "broken".to_owned(),
                    name: String::new(),
                    url: "not a url".to_owned(),
                    builtin: false,
                },
            ],
            installed: vec![
                InstalledExt {
                    id: "dev.nyawit.theme-sawit-senja".to_owned(),
                    version: "2.0.0".to_owned(),
                    previous_version: None,
                    pinned: true,
                    enabled: false,
                    store_id: OFFICIAL_STORE_ID.to_owned(),
                    permissions: Vec::new(),
                },
                InstalledExt {
                    id: "ghost.extension".to_owned(),
                    version: "1.0.0".to_owned(),
                    previous_version: None,
                    pinned: false,
                    enabled: true,
                    store_id: OFFICIAL_STORE_ID.to_owned(),
                    permissions: Vec::new(),
                },
                InstalledExt {
                    id: "dev.nyawit.snippets-graphql".to_owned(),
                    version: "9.9.9".to_owned(),
                    previous_version: None,
                    pinned: false,
                    enabled: true,
                    store_id: OFFICIAL_STORE_ID.to_owned(),
                    permissions: Vec::new(),
                },
            ],
        }
        .sanitized();
        assert_eq!(restored.stores.len(), 2);
        assert_eq!(restored.stores[0].id, OFFICIAL_STORE_ID);
        assert!(restored.stores[0].builtin);
        assert!(!restored.stores[1].builtin);
        assert_eq!(restored.installed.len(), 1);
        assert_eq!(restored.installed[0].id, "dev.nyawit.theme-sawit-senja");
        assert!(restored.installed[0].pinned);
    }

    #[test]
    fn marketplace_entries_are_well_formed_and_labelled() {
        for entry in marketplace() {
            assert!(
                entry.versions.len() >= 2,
                "{} offers a version choice",
                entry.id
            );
            assert_eq!(entry.latest().version, entry.versions[0].version);
            assert_eq!(entry.store_id, OFFICIAL_STORE_ID);
            assert!(entry.readme.starts_with("# "), "{}", entry.id);
            // Sample ids never collide with built-in catalog ids:
            // built-ins disable, marketplace entries uninstall.
            assert!(builtin(entry.id).is_none(), "{}", entry.id);
        }
        assert!(marketplace().iter().any(|entry| entry.verified));
        assert!(marketplace().iter().any(|entry| !entry.verified));
    }

    #[test]
    fn markdown_preview_parses_blocks_and_flattens_inline() {
        let blocks = markdown_blocks(
            "# Title\n\nSome **bold** and `code` and [a link](https://example.com).\n\n## Izin\n\n- `network` — fetch\n- plain\n\n> Secret tidak keluar.\n\n```rust\nfn main() {}\n```\n",
        );
        assert_eq!(
            blocks,
            [
                MdBlock::Heading(1, "Title".to_owned()),
                MdBlock::Paragraph("Some bold and code and a link.".to_owned()),
                MdBlock::Heading(2, "Izin".to_owned()),
                MdBlock::Bullet("network — fetch".to_owned()),
                MdBlock::Bullet("plain".to_owned()),
                MdBlock::Quote("Secret tidak keluar.".to_owned()),
                MdBlock::Code("fn main() {}".to_owned()),
            ]
        );
        // An unclosed fence still previews as code, never panics.
        assert_eq!(
            markdown_blocks("```\nopen"),
            [MdBlock::Code("open".to_owned())]
        );
    }

    #[test]
    fn catalog_comes_from_the_crate_with_real_ids_and_permissions() {
        let entries = catalog();
        assert_eq!(entries.len(), nyawit_extensions::catalog_extensions().len());
        for ext in entries {
            assert_eq!(
                builtin(ext.id()).map(|found| found.manifest.id.clone()),
                Some(ext.id().to_owned())
            );
            assert_eq!(
                entries.iter().filter(|e| e.id() == ext.id()).count(),
                1,
                "duplicate extension id {}",
                ext.id()
            );
            ext.manifest.validate().expect("catalog manifest valid");
        }
        assert!(builtin("no-such-extension").is_none());

        // The example auth entry is the real manifest, not a paraphrase.
        let sample = builtin(nyawit_extensions::EXAMPLE_AUTH_ID).expect("sample in catalog");
        assert_eq!(sample.manifest.id, "nyawit.example-auth");
        let chips: Vec<&str> = sample
            .manifest
            .permissions
            .iter()
            .map(|permission| permission.as_str())
            .collect();
        assert_eq!(chips, ["auth.sign", "variables.read"]);
        assert!(sample.actionable);
        // Data packs are listed but not actionable in this build.
        for ext in entries
            .iter()
            .filter(|e| e.manifest.kind != ExtensionKind::Auth)
        {
            assert!(!ext.actionable, "{} must render disabled", ext.id());
            assert!(ext.manifest.permissions.is_empty(), "{}", ext.id());
        }
    }

    #[test]
    fn defaults_apply_until_the_user_chooses() {
        let overrides = BTreeMap::new();
        let grants = BTreeMap::new();
        for ext in catalog() {
            assert_eq!(is_enabled(&overrides, &grants, ext), ext.default_enabled);
        }
        // The sample auth extension is opt-in.
        let sample = builtin(nyawit_extensions::EXAMPLE_AUTH_ID).expect("sample in catalog");
        assert!(!is_enabled(&overrides, &grants, sample));
        assert!(!example_auth_enabled(&overrides, &grants));
    }

    #[test]
    fn the_grant_is_bound_to_the_approved_permission_set() {
        let sample = builtin(nyawit_extensions::EXAMPLE_AUTH_ID).expect("sample in catalog");
        let mut overrides = BTreeMap::new();
        overrides.insert(nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(), true);

        // Switched on with no recorded grant (a pre-grant session):
        // off, and flagged for re-approval.
        let grants = BTreeMap::new();
        assert!(!is_enabled(&overrides, &grants, sample));
        assert!(!example_auth_enabled(&overrides, &grants));
        assert!(needs_reapproval(&overrides, &grants, sample));
        assert!(granted_permissions(&grants, sample).is_none());

        // The exact approved set, in any order: on.
        let mut grants = BTreeMap::new();
        grants.insert(
            nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(),
            vec!["variables.read".to_owned(), "auth.sign".to_owned()],
        );
        assert!(grant_matches(&grants, sample));
        assert!(is_enabled(&overrides, &grants, sample));
        assert!(example_auth_enabled(&overrides, &grants));
        assert!(!needs_reapproval(&overrides, &grants, sample));
        let mut granted = granted_permissions(&grants, sample).expect("grant parses");
        granted.sort();
        let mut declared = sample.manifest.permissions.clone();
        declared.sort();
        assert_eq!(granted, declared);

        // A set that gained, lost, or renamed a permission since
        // approval: off again until the user approves the new set.
        for changed in [
            vec!["auth.sign".to_owned()],
            vec![
                "auth.sign".to_owned(),
                "variables.read".to_owned(),
                "network".to_owned(),
            ],
            vec!["auth.sign".to_owned(), "collections.read".to_owned()],
        ] {
            let mut grants = BTreeMap::new();
            grants.insert(nyawit_extensions::EXAMPLE_AUTH_ID.to_owned(), changed);
            assert!(!grant_matches(&grants, sample));
            assert!(!is_enabled(&overrides, &grants, sample));
            assert!(needs_reapproval(&overrides, &grants, sample));
        }
    }

    #[test]
    fn panel_search_matches_name_id_kind_and_author() {
        let sample = builtin(nyawit_extensions::EXAMPLE_AUTH_ID).expect("sample in catalog");
        assert!(matches_query(sample, ""));
        assert!(matches_query(sample, "AUTH"));
        assert!(matches_query(sample, "example-auth"));
        assert!(!matches_query(sample, "no-such-thing"));
    }

    #[test]
    fn legacy_ids_map_to_the_manifest_ids() {
        assert_eq!(
            canonical_id("example-auth").as_deref(),
            Some(nyawit_extensions::EXAMPLE_AUTH_ID)
        );
        assert_eq!(
            canonical_id(nyawit_extensions::EXAMPLE_AUTH_ID).as_deref(),
            Some(nyawit_extensions::EXAMPLE_AUTH_ID)
        );
        assert_eq!(
            canonical_id("hutan-malam-theme").as_deref(),
            Some("dev.nyawit.theme-hutan")
        );
        assert!(canonical_id("nope").is_none());
    }
}
