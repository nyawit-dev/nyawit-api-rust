//! The `extension.toml` manifest: what an extension is, which host API it
//! targets, and which permissions it asks for. The field set follows
//! `docs/EXTENSION-STANDARD.md` section 4.
//!
//! ```toml
//! id = "nyawit.example-auth"
//! name = "Example Auth"
//! version = "0.1.0"
//! api-version = "0.1.0"
//! kind = "auth"
//! description = "Tanda tangan request contoh."
//! author = "Nyawit Dev"
//! license = "MIT"
//! permissions = ["auth.sign", "variables.read"]
//! entry = "example_auth.wasm"
//! ```
//!
//! `api_version` is accepted as an alias of `api-version` (the spelling
//! early manifests used); serialisation always writes `api-version`.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{ExtensionError, Result};
use crate::permission::Permission;

/// Legacy core-WASM contract (`wit/since_v0.1.0`).
pub const HOST_API_VERSION_V0_1: &str = "0.1.0";

/// WebAssembly Component Model contract (`wit/since_v0.2.0`).
pub const HOST_API_VERSION_V0_2: &str = "0.2.0";

/// WebAssembly Component Model contract with the v0.3 host surface
/// (`wit/since_v0.3.0`): the v0.2 kind worlds plus isolated storage,
/// allowlisted HTTP and scoped collections on the `run-action` world.
pub const HOST_API_VERSION_V0_3: &str = "0.3.0";

/// All extension API versions this host dispatches (Zed-style multi-version
/// linker selection).
pub const SUPPORTED_API_VERSIONS: [&str; 3] = [
    HOST_API_VERSION_V0_1,
    HOST_API_VERSION_V0_2,
    HOST_API_VERSION_V0_3,
];

/// Human-readable supported-range label for error messages: patch
/// releases of each listed minor are accepted (see
/// [`api_version_compatible`]).
pub const SUPPORTED_API_VERSIONS_LABEL: &str = "0.1.x, 0.2.x and 0.3.x";

/// The latest extension API version this host implements. Manifests declare the
/// version they were written against in `api-version`; see
/// [`api_version_compatible`] for the acceptance rule.
pub const HOST_API_VERSION: &str = HOST_API_VERSION_V0_3;

/// Which host contract/linker matches an extension's `api-version`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApiContract {
    /// Legacy core-WASM ABI (`wit/since_v0.1.0`, `src/host.rs`).
    V0_1Core,
    /// WebAssembly Component Model ABI (`wit/since_v0.2.0`, `src/component_host.rs`).
    V0_2Component,
    /// WebAssembly Component Model ABI with the v0.3 host surface
    /// (`wit/since_v0.3.0`, `src/component_host.rs` kind worlds and
    /// `src/v03_host.rs` `run-action` world).
    V0_3Component,
}

impl ApiContract {
    /// Resolve the host contract for a parsed `(major, minor, patch)` API version.
    pub fn from_version(api: (u64, u64, u64)) -> Option<Self> {
        match (api.0, api.1) {
            (0, 1) => Some(ApiContract::V0_1Core),
            (0, 2) => Some(ApiContract::V0_2Component),
            (0, 3) => Some(ApiContract::V0_3Component),
            _ => None,
        }
    }
}

/// What sort of extension this is: exactly the `kind` vocabulary of
/// `docs/EXTENSION-STANDARD.md` section 2. The kind decides which payload
/// the host expects (data for themes/icons/snippets, a WASM guest for the
/// code kinds) and which permissions may be declared at all (see
/// [`ExtensionKind::allowed_permissions`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtensionKind {
    /// A colour theme (data only, no permissions).
    Theme,
    /// An icon pack (data only, no permissions).
    Icons,
    /// A snippet/template pack (data only, no permissions). The singular
    /// `snippet` spelling of early manifests is accepted as an alias.
    #[serde(alias = "snippet")]
    Snippets,
    /// A `{{name}}` dynamic-variable function (WASM guest).
    DynamicVariable,
    /// A request-signing guest module (`sign_request` WASM export).
    Auth,
    /// Request/response transformation and validation (WASM guest).
    Transform,
    /// Imports a foreign file format into a collection (WASM guest).
    Importer,
    /// Exports a collection to a foreign file format (WASM guest).
    Exporter,
    /// Generates code for a request (WASM guest, no permissions).
    Codegen,
    /// Talks to an outside service (WASM guest).
    Integration,
    /// Contributes a panel/tab/dialog/menu (WASM guest). The early
    /// `panel` spelling is accepted as an alias.
    #[serde(alias = "panel")]
    Ui,
    /// A new send protocol or mock handler (WASM guest).
    Protocol,
    /// Custom UI component styles/variants (WASM guest or data).
    Component,
}

impl ExtensionKind {
    /// Every kind, in the standard's table order.
    pub const ALL: [ExtensionKind; 13] = [
        ExtensionKind::Theme,
        ExtensionKind::Icons,
        ExtensionKind::Snippets,
        ExtensionKind::DynamicVariable,
        ExtensionKind::Auth,
        ExtensionKind::Transform,
        ExtensionKind::Importer,
        ExtensionKind::Exporter,
        ExtensionKind::Codegen,
        ExtensionKind::Integration,
        ExtensionKind::Ui,
        ExtensionKind::Protocol,
        ExtensionKind::Component,
    ];

    /// The manifest spelling of this kind.
    pub fn as_str(self) -> &'static str {
        match self {
            ExtensionKind::Theme => "theme",
            ExtensionKind::Icons => "icons",
            ExtensionKind::Snippets => "snippets",
            ExtensionKind::DynamicVariable => "dynamic-variable",
            ExtensionKind::Auth => "auth",
            ExtensionKind::Transform => "transform",
            ExtensionKind::Importer => "importer",
            ExtensionKind::Exporter => "exporter",
            ExtensionKind::Codegen => "codegen",
            ExtensionKind::Integration => "integration",
            ExtensionKind::Ui => "ui",
            ExtensionKind::Protocol => "protocol",
            ExtensionKind::Component => "component",
        }
    }

    /// Whether this kind ships code and must therefore declare an
    /// `entry` `.wasm` file. Data kinds (theme/icons/snippets) and
    /// `component` (code or data) may omit it.
    pub fn requires_entry(self) -> bool {
        !matches!(
            self,
            ExtensionKind::Theme
                | ExtensionKind::Icons
                | ExtensionKind::Snippets
                | ExtensionKind::Component
        )
    }

    /// The kind-permission matrix of the standard (section 2 "izin khas",
    /// plus `variables.read` where a guest plausibly reads non-secret
    /// variables): a manifest declaring a permission outside its kind's
    /// row is rejected, so a theme can never ask for `network` and an
    /// auth guest can never ask for `collections.write`.
    ///
    /// `integration` is the synchronisation kind, and its commands run
    /// on the v0.3 `run-action` world, whose whole point is the
    /// round trip: fetch from an outside service (`network`), read
    /// the scoped collection (`collections.read`), write the merged
    /// result back (`collections.write`). All three together are
    /// therefore one kind's row — no multi-capability detour through
    /// `importer` is needed to declare them. `importer` likewise
    /// reads as well as writes, so it can merge into (and de-duplicate
    /// against) the collection it imports into. Allowing a permission
    /// in the matrix grants nothing by itself: the user still consents
    /// to every declared permission before install/load
    /// (`MissingGrant`), the run-action host still scopes collections
    /// and domains per call, and permissions irrelevant to a kind
    /// (`auth.sign` for an integration, `network` for an importer)
    /// stay rejected.
    pub fn allowed_permissions(self) -> &'static [Permission] {
        match self {
            ExtensionKind::Theme
            | ExtensionKind::Icons
            | ExtensionKind::Snippets
            | ExtensionKind::Codegen => &[],
            ExtensionKind::DynamicVariable => &[Permission::VariablesRead],
            ExtensionKind::Auth => &[Permission::AuthSign, Permission::VariablesRead],
            ExtensionKind::Transform | ExtensionKind::Exporter => {
                &[Permission::CollectionsRead, Permission::VariablesRead]
            }
            ExtensionKind::Importer => &[
                Permission::CollectionsRead,
                Permission::CollectionsWrite,
                Permission::VariablesRead,
            ],
            ExtensionKind::Integration => &[
                Permission::Network,
                Permission::CollectionsRead,
                Permission::CollectionsWrite,
                Permission::VariablesRead,
            ],
            ExtensionKind::Ui => &[
                Permission::UiPanel,
                Permission::UiSettings,
                Permission::UiWindow,
                Permission::VariablesRead,
            ],
            ExtensionKind::Protocol => &[Permission::Network, Permission::VariablesRead],
            ExtensionKind::Component => &[Permission::UiComponent],
        }
    }

    /// Permissions a manifest of this kind must declare: without them the
    /// extension cannot do the one thing its kind exists for.
    pub fn required_permissions(self) -> &'static [Permission] {
        match self {
            ExtensionKind::Auth => &[Permission::AuthSign],
            ExtensionKind::Ui => &[Permission::UiPanel],
            ExtensionKind::Component => &[Permission::UiComponent],
            ExtensionKind::Integration | ExtensionKind::Protocol => &[Permission::Network],
            _ => &[],
        }
    }
}

impl std::fmt::Display for ExtensionKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One static command contributed by an extension (shown in Command Palette / detail).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributedCommand {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
}

/// One static setting contributed by an extension (declarative configuration schema).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributedSetting {
    pub key: String,
    pub title: String,
    #[serde(rename = "type", default = "default_setting_type")]
    pub setting_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
}

fn default_setting_type() -> String {
    "string".to_owned()
}

/// One menu contribution binding a command to a host menu location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributedMenu {
    pub location: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
}

/// Declares a settings page/section backed by an extension view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributedSettingsPage {
    pub id: String,
    pub title: String,
    /// View id (must exist in `[[views]]` and resolve to settings placement).
    pub view: String,
}

/// Activation events controlling lazy loading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Activation {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
}

/// Where a contributed view docks when the user opens it. The
/// manifest spells it as `location` in `[[views]]`; the host owns
/// the chrome (header, close, refresh) and the guest only supplies
/// the declarative `UiTree` body, so a panel can never paint over
/// the rest of the window or keep itself open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ViewPlacement {
    /// Right-hand dock beside the main area.
    Sidebar,
    /// Bottom dock above the status bar.
    Panel,
    /// The main area, like an editor tab / screen.
    Tab,
    /// A modal dialog card.
    Dialog,
    /// A settings-hosted screen/section inside the app Settings.
    Settings,
    /// A separate OS window (host-managed). Falls back safely when
    /// multi-window is unavailable.
    Window,
}

impl ViewPlacement {
    /// Parse a manifest `location`, accepting the historical
    /// spellings (`workspace`, `bottom`, `right`) as aliases.
    pub fn parse(location: &str) -> Option<Self> {
        match location.trim().to_ascii_lowercase().as_str() {
            "sidebar" | "right" => Some(Self::Sidebar),
            "panel" | "bottom" => Some(Self::Panel),
            "tab" | "workspace" | "request-tab" | "response-tab" | "main_tab" | "main-tab"
            | "editor" => Some(Self::Tab),
            "dialog" | "modal" => Some(Self::Dialog),
            "settings" | "settings_page" | "settings-page" => Some(Self::Settings),
            "window" | "external-window" => Some(Self::Window),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sidebar => "sidebar",
            Self::Panel => "panel",
            Self::Tab => "tab",
            Self::Dialog => "dialog",
            Self::Settings => "settings",
            Self::Window => "window",
        }
    }
}

/// One static view contributed by an extension. `location` picks
/// the surface: `sidebar`, `panel`, `tab/main_tab`, `dialog`, `settings`, `window`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributedView {
    pub id: String,
    pub title: String,
    #[serde(default = "default_view_location")]
    pub location: String,
    /// Optional command id that opens this view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Optional host icon key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Whether only one instance may be open.
    #[serde(default = "default_true")]
    pub singleton: bool,
    /// Whether the host shows close controls.
    #[serde(default = "default_true")]
    pub closable: bool,
}

fn default_true() -> bool {
    true
}

impl ContributedView {
    /// The dock/surface this view opens in; `None` for a location the
    /// manifest validator would have rejected.
    pub fn placement(&self) -> Option<ViewPlacement> {
        ViewPlacement::parse(&self.location)
    }
}

fn default_view_location() -> String {
    "sidebar".to_owned()
}

/// A parsed, validated `extension.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Unique id, `publisher.nama-ekstensi` (further dot segments are
    /// allowed, e.g. `dev.nyawit.theme-hutan`).
    pub id: String,
    /// Human-readable name shown in the UI.
    pub name: String,
    /// The extension's own version, `major.minor.patch`.
    pub version: String,
    /// The host API version the extension was written against, spelled
    /// `api-version` in the manifest (`api_version` accepted as alias).
    #[serde(rename = "api-version", alias = "api_version")]
    pub api_version: String,
    /// What sort of extension this is.
    pub kind: ExtensionKind,
    /// One-line description for the UI, as in the standard's example
    /// manifest. An empty one is rejected.
    pub description: String,
    /// Who made it (publisher display name).
    pub author: String,
    /// SPDX license identifier, e.g. `MIT` or `GPL-3.0-or-later`
    /// (expressions joined with `AND`/`OR` are accepted).
    pub license: String,
    /// Capabilities the extension asks for. Anything not listed is
    /// denied; duplicates and permissions outside the kind's row of the
    /// matrix are rejected.
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// Entry file inside the extension folder (the `.wasm` module for
    /// code kinds). Required for code kinds, optional for data kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Additional capabilities beyond primary `kind` (Zed-style
    /// multi-capability extensions: e.g. a single package shipping
    /// `theme` + `icons` + `snippets` + `auth`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<ExtensionKind>,
    /// Optional relative paths to theme JSON files (defaults to `["theme.json"]`
    /// when empty and the manifest has the `theme` capability).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub themes: Vec<String>,
    /// Optional relative paths to icon pack JSON files (defaults to
    /// `["icons.json"]` when empty and the manifest has the `icons` capability).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        rename = "icon-themes",
        alias = "icon_themes"
    )]
    pub icon_themes: Vec<String>,
    /// Optional relative path to a snippets JSON file (defaults to
    /// `"snippets.json"` when omitted and the manifest has the `snippets`
    /// capability).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippets: Option<String>,
    /// Optional relative paths to multiple snippet JSON files (allows one
    /// extension to ship several snippet packs, alongside `themes` and
    /// `icon-themes`).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        rename = "snippet-files",
        alias = "snippet_files"
    )]
    pub snippet_files: Vec<String>,
    /// Optional relative paths to component style token JSON files (defaults
    /// to `["components.json"]` when empty and the manifest has the
    /// `component` capability).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<String>,
    /// Static commands contributed by this extension (VS Code `contributes.commands`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<ContributedCommand>,
    /// Static settings contributed by this extension (VS Code `contributes.configuration`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<ContributedSetting>,
    /// Static views contributed by this extension (VS Code `contributes.views`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<ContributedView>,
    /// Menu contributions binding commands to host locations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menus: Vec<ContributedMenu>,
    /// Settings pages backed by extension views.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        rename = "settings-pages",
        alias = "settings_pages"
    )]
    pub settings_pages: Vec<ContributedSettingsPage>,
    /// Activation events (lazy load hints).
    #[serde(default)]
    pub activation: Activation,
}

impl Manifest {
    /// Parse and validate a manifest from TOML text.
    pub fn from_toml(text: &str) -> Result<Self> {
        let manifest: Manifest =
            toml::from_str(text).map_err(|e| ExtensionError::ManifestParse(e.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Read, parse, and validate the manifest at `path`. The read
    /// is bounded: a manifest is a small declaration, and health
    /// checks read one per installed extension, so a planted
    /// multi-gigabyte `extension.toml` must not be loaded whole
    /// just to be refused.
    pub fn from_path(path: &Path) -> Result<Self> {
        use std::io::Read as _;
        const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|source| ExtensionError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(ExtensionError::ManifestParse(format!(
                "extension.toml is larger than {MAX_MANIFEST_BYTES} bytes"
            )));
        }
        let text = String::from_utf8(bytes).map_err(|error| {
            ExtensionError::ManifestParse(format!("extension.toml is not UTF-8: {error}"))
        })?;
        Self::from_toml(&text)
    }

    /// Check every field against the manifest rules. Called by the parsers;
    /// public so programmatically built manifests (built-ins) go through the
    /// same gate.
    #[allow(clippy::too_many_lines)]
    pub fn validate(&self) -> Result<()> {
        if !valid_extension_id(&self.id) {
            return Err(ExtensionError::InvalidId(self.id.clone()));
        }
        if self.name.trim().is_empty() {
            return Err(ExtensionError::EmptyName);
        }
        if self.description.trim().is_empty() {
            return Err(ExtensionError::EmptyDescription);
        }
        if self.author.trim().is_empty() {
            return Err(ExtensionError::EmptyAuthor);
        }
        if !valid_license(&self.license) {
            return Err(ExtensionError::InvalidLicense(self.license.clone()));
        }
        parse_version("version", &self.version)?;
        let api = parse_version("api-version", &self.api_version)?;
        if !api_version_compatible(api) {
            return Err(ExtensionError::UnsupportedApiVersion {
                found: self.api_version.clone(),
                supported: SUPPORTED_API_VERSIONS_LABEL,
            });
        }
        let mut seen: Vec<Permission> = Vec::new();
        let capabilities = self.all_capabilities();
        for permission in &self.permissions {
            if seen.contains(permission) {
                return Err(ExtensionError::DuplicatePermission(*permission));
            }
            seen.push(*permission);
            if !capabilities
                .iter()
                .any(|cap| cap.allowed_permissions().contains(permission))
            {
                return Err(ExtensionError::PermissionNotAllowed {
                    kind: self.kind,
                    permission: *permission,
                });
            }
        }
        for cap in &capabilities {
            for required in cap.required_permissions() {
                self.require_permission(*required)?;
            }
        }
        let needs_entry = self.requires_entry();
        match (&self.entry, needs_entry) {
            (None, true) => {
                return Err(ExtensionError::MissingEntry {
                    id: self.id.clone(),
                    kind: self.kind,
                });
            }
            (Some(entry), _) if !valid_entry_path(entry) => {
                return Err(ExtensionError::InvalidEntry(entry.clone()));
            }
            (Some(entry), true) if !entry.ends_with(".wasm") => {
                return Err(ExtensionError::InvalidEntry(entry.clone()));
            }
            _ => {}
        }
        for path in self
            .themes
            .iter()
            .chain(self.icon_themes.iter())
            .chain(self.snippets.iter())
            .chain(self.snippet_files.iter())
            .chain(self.components.iter())
        {
            if !valid_entry_path(path) {
                return Err(ExtensionError::InvalidEntry(path.clone()));
            }
        }
        let mut cmd_ids: Vec<&str> = Vec::new();
        for cmd in &self.commands {
            if cmd.id.trim().is_empty() || cmd.title.trim().is_empty() {
                return Err(ExtensionError::ManifestParse(
                    "contributed command needs non-empty id and title".to_owned(),
                ));
            }
            if cmd_ids.contains(&cmd.id.as_str()) {
                return Err(ExtensionError::ManifestParse(format!(
                    "duplicate contributed command id {:?}",
                    cmd.id
                )));
            }
            cmd_ids.push(&cmd.id);
        }
        let mut setting_keys: Vec<&str> = Vec::new();
        for setting in &self.settings {
            if setting.key.trim().is_empty() || setting.title.trim().is_empty() {
                return Err(ExtensionError::ManifestParse(
                    "contributed setting needs non-empty key and title".to_owned(),
                ));
            }
            if !matches!(
                setting.setting_type.as_str(),
                "string" | "bool" | "number" | "select"
            ) {
                return Err(ExtensionError::ManifestParse(format!(
                    "invalid setting type {:?} for {:?}",
                    setting.setting_type, setting.key
                )));
            }
            if setting_keys.contains(&setting.key.as_str()) {
                return Err(ExtensionError::ManifestParse(format!(
                    "duplicate contributed setting key {:?}",
                    setting.key
                )));
            }
            setting_keys.push(&setting.key);
        }
        let mut view_ids: Vec<&str> = Vec::new();
        for view in &self.views {
            if view.id.trim().is_empty() || view.title.trim().is_empty() {
                return Err(ExtensionError::ManifestParse(
                    "contributed view needs non-empty id and title".to_owned(),
                ));
            }
            if view_ids.contains(&view.id.as_str()) {
                return Err(ExtensionError::ManifestParse(format!(
                    "duplicate contributed view id {:?}",
                    view.id
                )));
            }
            if view.placement().is_none() {
                return Err(ExtensionError::ManifestParse(format!(
                    "invalid view location {:?} for {:?} (use sidebar, panel, tab/main_tab, dialog, settings, or window)",
                    view.location, view.id
                )));
            }
            if let Some(command) = &view.command
                && !cmd_ids.contains(&command.as_str())
            {
                return Err(ExtensionError::ManifestParse(format!(
                    "view {:?} references unknown command {:?}",
                    view.id, command
                )));
            }
            view_ids.push(&view.id);
        }

        let mut menu_keys: Vec<String> = Vec::new();
        for menu in &self.menus {
            if menu.location.trim().is_empty() || menu.command.trim().is_empty() {
                return Err(ExtensionError::ManifestParse(
                    "contributed menu needs non-empty location and command".to_owned(),
                ));
            }
            if !cmd_ids.contains(&menu.command.as_str()) {
                return Err(ExtensionError::ManifestParse(format!(
                    "menu references unknown command {:?}",
                    menu.command
                )));
            }
            let key = format!("{}::{}", menu.location, menu.command);
            if menu_keys.contains(&key) {
                return Err(ExtensionError::ManifestParse(format!(
                    "duplicate menu contribution for {key}"
                )));
            }
            menu_keys.push(key);
        }

        let mut settings_page_ids: Vec<&str> = Vec::new();
        for page in &self.settings_pages {
            if page.id.trim().is_empty()
                || page.title.trim().is_empty()
                || page.view.trim().is_empty()
            {
                return Err(ExtensionError::ManifestParse(
                    "settings page needs non-empty id, title, and view".to_owned(),
                ));
            }
            if settings_page_ids.contains(&page.id.as_str()) {
                return Err(ExtensionError::ManifestParse(format!(
                    "duplicate settings page id {:?}",
                    page.id
                )));
            }
            let Some(view) = self.views.iter().find(|v| v.id == page.view) else {
                return Err(ExtensionError::ManifestParse(format!(
                    "settings page {:?} references unknown view {:?}",
                    page.id, page.view
                )));
            };
            if view.placement() != Some(ViewPlacement::Settings) {
                return Err(ExtensionError::ManifestParse(format!(
                    "settings page {:?} must reference a settings view, got {:?}",
                    page.id, view.location
                )));
            }
            settings_page_ids.push(&page.id);
        }

        for event in &self.activation.events {
            if event.trim().is_empty() {
                return Err(ExtensionError::ManifestParse(
                    "activation event must not be empty".to_owned(),
                ));
            }
        }
        Ok(())
    }

    /// Primary `kind` plus any additional `capabilities`, deduplicated.
    pub fn all_capabilities(&self) -> Vec<ExtensionKind> {
        let mut caps = vec![self.kind];
        for cap in &self.capabilities {
            if !caps.contains(cap) {
                caps.push(*cap);
            }
        }
        caps
    }

    /// Whether this manifest provides `kind` (either as primary `kind` or
    /// in `capabilities`).
    pub fn has_capability(&self, kind: ExtensionKind) -> bool {
        self.kind == kind || self.capabilities.contains(&kind)
    }

    /// Whether any capability declared by this manifest requires a WASM `entry`.
    pub fn requires_entry(&self) -> bool {
        self.all_capabilities()
            .into_iter()
            .any(ExtensionKind::requires_entry)
    }

    /// Theme JSON paths declared by this manifest (defaults to `["theme.json"]`
    /// when `themes` is empty and the manifest provides `Theme`).
    pub fn theme_paths(&self) -> Vec<&str> {
        if !self.themes.is_empty() {
            return self.themes.iter().map(String::as_str).collect();
        }
        if self.has_capability(ExtensionKind::Theme) {
            vec!["theme.json"]
        } else {
            Vec::new()
        }
    }

    /// Icon pack JSON paths declared by this manifest (defaults to
    /// `["icons.json"]` when `icon_themes` is empty and the manifest provides
    /// `Icons`).
    pub fn icon_theme_paths(&self) -> Vec<&str> {
        if !self.icon_themes.is_empty() {
            return self.icon_themes.iter().map(String::as_str).collect();
        }
        if self.has_capability(ExtensionKind::Icons) {
            vec!["icons.json"]
        } else {
            Vec::new()
        }
    }

    /// Snippets JSON path declared by this manifest (defaults to
    /// `Some("snippets.json")` when omitted and the manifest provides `Snippets`).
    pub fn snippets_path(&self) -> Option<&str> {
        if let Some(path) = self.snippets.as_deref() {
            return Some(path);
        }
        if let Some(path) = self.snippet_files.first().map(String::as_str) {
            return Some(path);
        }
        self.has_capability(ExtensionKind::Snippets)
            .then_some("snippets.json")
    }

    /// All snippet JSON paths declared by this manifest (`snippets` and
    /// `snippet-files`, deduplicated; defaults to `["snippets.json"]` when
    /// neither is set and the manifest provides `Snippets`).
    pub fn snippets_paths(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        if let Some(path) = self.snippets.as_deref() {
            out.push(path);
        }
        for path in &self.snippet_files {
            if !out.contains(&path.as_str()) {
                out.push(path.as_str());
            }
        }
        if out.is_empty() && self.has_capability(ExtensionKind::Snippets) {
            out.push("snippets.json");
        }
        out
    }

    /// Component style JSON paths declared by this manifest (defaults to
    /// `["components.json"]` when `components` is empty and the manifest
    /// provides `Component`).
    pub fn component_style_paths(&self) -> Vec<&str> {
        if !self.components.is_empty() {
            return self.components.iter().map(String::as_str).collect();
        }
        if self.has_capability(ExtensionKind::Component) {
            vec!["components.json"]
        } else {
            Vec::new()
        }
    }

    /// Which host contract/linker this manifest targets.
    pub fn api_contract(&self) -> Option<ApiContract> {
        parse_version("api-version", &self.api_version)
            .ok()
            .and_then(ApiContract::from_version)
    }

    /// Whether the manifest declares `permission`.
    pub fn has_permission(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }

    /// `Ok` when the manifest declares `permission`, otherwise
    /// [`ExtensionError::MissingPermission`].
    pub fn require_permission(&self, permission: Permission) -> Result<()> {
        if self.has_permission(permission) {
            Ok(())
        } else {
            Err(ExtensionError::MissingPermission {
                id: self.id.clone(),
                permission,
            })
        }
    }

    /// The entry file resolved inside `directory`, when one is declared.
    pub fn entry_path(&self, directory: &Path) -> Option<PathBuf> {
        self.entry.as_ref().map(|entry| directory.join(entry))
    }
}

/// A valid extension id is at least two dot-separated segments; each segment
/// is lowercase ASCII letters/digits with interior hyphens, starting and
/// ending with a letter or digit (`nyawit.example-auth`).
pub fn valid_extension_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 128 {
        return false;
    }
    let segments: Vec<&str> = id.split('.').collect();
    segments.len() >= 2
        && segments.iter().all(|segment| {
            !segment.is_empty()
                && segment.len() <= 63
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && segment.bytes().next().is_some_and(|b| b != b'-')
                && segment.bytes().last().is_some_and(|b| b != b'-')
        })
}

/// An SPDX license identifier or `AND`/`OR` expression of them: tokens of
/// ASCII letters, digits, `.`, `-`, `+`, and `:` (the `LicenseRef-`
/// prefix), never empty and never a bare operator.
pub fn valid_license(license: &str) -> bool {
    let tokens: Vec<&str> = license.split_whitespace().collect();
    if tokens.is_empty() || tokens.len().is_multiple_of(2) {
        return false;
    }
    tokens.iter().enumerate().all(|(index, token)| {
        if index % 2 == 1 {
            matches!(*token, "AND" | "OR")
        } else {
            !matches!(*token, "AND" | "OR")
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b':'))
                && token
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphanumeric())
        }
    })
}

/// Parse `major.minor.patch` (digits only, no pre-release suffixes yet).
pub fn parse_version(field: &'static str, value: &str) -> Result<(u64, u64, u64)> {
    let invalid = || ExtensionError::InvalidVersion {
        field,
        value: value.to_owned(),
    };
    let mut parts = value.split('.');
    let mut next = || -> Result<u64> {
        let part = parts.next().ok_or_else(invalid)?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        part.parse().map_err(|_| invalid())
    };
    let version = (next()?, next()?, next()?);
    if parts.next().is_some() {
        return Err(invalid());
    }
    Ok(version)
}

/// Whether an extension written against `api` can run on this host.
///
/// Mirrors Zed's multi-version WIT host: `0.1.x` (legacy core-WASM),
/// `0.2.x` and `0.3.x` (WebAssembly Component Model) are supported
/// simultaneously. A future minor (`0.4.x`) is refused until its
/// contract and linker actually exist in this host.
pub fn api_version_compatible(api: (u64, u64, u64)) -> bool {
    ApiContract::from_version(api).is_some()
}

fn valid_entry_path(entry: &str) -> bool {
    let path = Path::new(entry);
    !entry.is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}
