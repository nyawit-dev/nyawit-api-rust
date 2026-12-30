use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};

use super::tabs::TabSnapshot;

/// Persisted session — survives app restarts.
///
/// Every user setting lives here too (the Settings panel, the layout, zoom),
/// written by `app::session::session_from_state` and read back by
/// `app::session::restore_settings` — keep those two in step when adding a
/// field (the round-trip test in `app::session` fails otherwise).
///
/// Every field is defaulted, and `tabs` skips entries it can't read, so a
/// session written by an older or newer version still restores the settings
/// it does have instead of failing as a whole and resetting all of them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSession {
    #[serde(default, deserialize_with = "lenient_tabs")]
    pub tabs: Vec<TabSnapshot>,
    #[serde(default)]
    pub active_tab: usize,
    #[serde(default)]
    pub active_env_id: Option<String>,
    #[serde(default)]
    pub sidebar_panel: String,
    /// Sidebar content width in px (issue #53).
    #[serde(default = "legacy_sidebar_width")]
    pub sidebar_width: f32,
    /// Sidebar collapsed to its icon rail.
    #[serde(default)]
    pub sidebar_collapsed: bool,
    #[serde(default)]
    pub theme_idx: usize,
    /// Request/response arrangement: false = stacked, true = side by side
    /// (Settings → Layout). Not persisted before issue #68.
    #[serde(default)]
    pub horizontal_layout: bool,
    /// Postman's "always open request in new tab"; absent = off
    /// (Bruno's focus-the-open-tab behaviour).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always_open_new_tab: bool,
    /// Request panel share of the request/response split (1–99).
    #[serde(default = "default_panel_split")]
    pub panel_split: u16,
    /// Native decorations instead of the custom title row.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system_title_bar: bool,
    /// Request pane width side by side, in px; absent means the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_width: Option<f32>,
    /// Request pane height when stacked, in px; absent means the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_height: Option<f32>,
    /// Bottom Git tool window (Log) height in px, once dragged;
    /// absent means its default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_log_height: Option<f32>,
    /// GraphQL Query pane height in px, once dragged; absent = default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graphql_query_height: Option<f32>,
    /// Request pane folded fully away; absent = open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub request_collapsed: bool,
    /// Response pane folded fully away; absent = open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub response_collapsed: bool,
    /// UI zoom (Ctrl +/-/0).
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f64,
    #[serde(default = "default_timeout_ms")]
    pub default_timeout_ms: u64,
    #[serde(default)]
    pub global_pre_request_script: String,
    #[serde(default)]
    pub global_test_script: String,
    /// Git identity from Settings. `None` in sessions that predate it — boot
    /// then falls back to the repository's git config. Stored here as well
    /// because the git config only reports it when *both* parts are set, and
    /// only for whichever repository was active when it was typed.
    #[serde(default)]
    pub git_user_name: Option<String>,
    #[serde(default)]
    pub git_user_email: Option<String>,
    /// Accept invalid/self-signed TLS certificates (issue #40).
    #[serde(default)]
    pub tls_accept_invalid_certs: bool,
    /// Offer only HTTP/1.1, avoiding servers that break on an h2 ALPN offer.
    #[serde(default)]
    pub tls_http1_only: bool,
    /// Pin the handshake to TLS 1.2.
    #[serde(default)]
    pub tls_force_tls12: bool,
    /// Pin the handshake to TLS 1.3.
    #[serde(default)]
    pub tls_force_tls13: bool,
    /// Extra root CA as a PEM file (Settings → Network & TLS). Absent is
    /// the system store alone, as before this was saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_ca_cert_path: Option<PathBuf>,
    /// Client certificate for mTLS, as a PEM file. Needs the key too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_client_cert_path: Option<PathBuf>,
    /// Private key for the mTLS client certificate, as a PEM file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_client_key_path: Option<PathBuf>,
    /// PAC script URL (Settings → Network & TLS). `None` (the default, and
    /// every session saved before this existed) means no PAC: requests use
    /// the environment proxies alone. The live value is held by
    /// `services::pac` — see there for why it isn't on `AppState`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pac_url: Option<String>,
    /// Check GitHub releases on launch (issue #57). Off by default: old
    /// sessions that predate the setting get the new quiet behavior too.
    #[serde(default)]
    pub auto_check_updates: bool,
    /// Shortcut chords changed from the stock ones, by action id
    /// (Settings → Shortcuts). Absent is the stock chords alone; an empty
    /// chord disables its action. Normalized on restore.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keybindings: BTreeMap<String, String>,
    /// Interface locale (Settings → General): `"en"` (the default) or
    /// `"id"`. The live value is the global `crate::i18n` locale — there is
    /// no `AppState` field yet (that needs `app/mod.rs` + `app/boot.rs`,
    /// outside this change's ownership) — so `session_from_state` reads
    /// `crate::i18n::locale()` and `restore_settings` calls
    /// `crate::i18n::set_locale`. Skipped while `"en"`, so existing
    /// sessions are unchanged byte for byte.
    #[serde(default = "default_locale", skip_serializing_if = "is_default_locale")]
    pub locale: String,
    /// Favorite request keys (`nyawit_core::productivity::request_key`),
    /// local app data — never written into collection files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub favorite_requests: Vec<String>,
    /// Pinned request keys, like `favorite_requests`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_requests: Vec<String>,
    /// The visual request chain, local app data like the marks above.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub request_chain: Vec<nyawit_core::productivity::ChainStep>,
    /// Extensions panel: on/off overrides per built-in extension
    /// id. Absent (the common case) means every extension is at its
    /// catalog default.
    #[serde(
        default,
        deserialize_with = "lenient_or_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub extension_enabled: BTreeMap<String, bool>,
    /// Extensions panel: the permission set (standard spellings)
    /// the user approved when switching each extension on. The grant
    /// is bound to that exact set: if a later build's manifest
    /// declares different permissions, the switch reads off until
    /// the user approves the new set. Absent for sessions saved
    /// before grants were recorded, which therefore also read off.
    #[serde(
        default,
        deserialize_with = "lenient_or_default",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub extension_grants: BTreeMap<String, Vec<String>>,
    /// Extensions panel state: the `nyawit-extensions` core
    /// registries (stores, catalog cache, installed records with
    /// pins, kept previous versions and approved permission
    /// sets, and the persisted per-store catalog cache for
    /// offline Marketplace browsing). Absent means only the
    /// official store, no cached catalog, and nothing installed
    /// from it. Sessions
    /// saved by the previous local model are migrated on load.
    #[serde(
        default,
        deserialize_with = "lenient_or_default",
        skip_serializing_if = "crate::ui::sidebar::extensions::ExtUiState::is_default"
    )]
    pub extension_ui: crate::ui::sidebar::extensions::ExtUiState,
    /// GitHub notification IDs dismissed by the user via Clear.
    #[serde(
        default,
        deserialize_with = "lenient_or_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub dismissed_notifications: Vec<String>,
    /// Collections-tree rows left expanded (collection and folder ids,
    /// sorted), so the tree reopens as it was left. Absent — every
    /// session saved before this existed — is a fully collapsed tree,
    /// as those sessions were shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expanded_tree: Vec<String>,
    /// Requests whose saved-examples rows were left expanded (request
    /// ids, sorted), like `expanded_tree`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expanded_examples: Vec<String>,
    /// Extension dock geometry; absent = the stock 320/240.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext_dock_sidebar_width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext_dock_panel_height: Option<f32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ext_dock_sidebar_collapsed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ext_dock_panel_collapsed: bool,
    /// Flows Inspector right panel width and Load Test left config geometry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flows_panel_width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_panel_width: Option<f32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub load_panel_collapsed: bool,
    /// Icon micro-motion off (Settings → General).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reduced_motion: bool,
}

impl Default for AppSession {
    fn default() -> Self {
        // The values the derived `Default` produced before the locale
        // field, except `locale`, whose default is `"en"`, not `""`.
        // The custom `sidebar_width`/`panel_split`/`ui_scale`/
        // `default_timeout_ms` serde defaults still only apply to
        // sessions missing those fields, exactly as before.
        Self {
            tabs: Vec::new(),
            active_tab: 0,
            active_env_id: None,
            sidebar_panel: String::new(),
            sidebar_width: 0.0,
            sidebar_collapsed: false,
            theme_idx: 0,
            horizontal_layout: false,
            always_open_new_tab: false,
            panel_split: 0,
            system_title_bar: false,
            request_width: None,
            request_height: None,
            git_log_height: None,
            graphql_query_height: None,
            request_collapsed: false,
            response_collapsed: false,
            ui_scale: 0.0,
            default_timeout_ms: 0,
            global_pre_request_script: String::new(),
            global_test_script: String::new(),
            git_user_name: None,
            git_user_email: None,
            tls_accept_invalid_certs: false,
            tls_http1_only: false,
            tls_force_tls12: false,
            tls_force_tls13: false,
            tls_ca_cert_path: None,
            tls_client_cert_path: None,
            tls_client_key_path: None,
            pac_url: None,
            auto_check_updates: false,
            keybindings: BTreeMap::new(),
            locale: default_locale(),
            favorite_requests: Vec::new(),
            pinned_requests: Vec::new(),
            request_chain: Vec::new(),
            extension_enabled: BTreeMap::new(),
            extension_grants: BTreeMap::new(),
            extension_ui: Default::default(),
            dismissed_notifications: Vec::new(),
            expanded_tree: Vec::new(),
            expanded_examples: Vec::new(),
            ext_dock_sidebar_width: None,
            ext_dock_panel_height: None,
            ext_dock_sidebar_collapsed: false,
            ext_dock_panel_collapsed: false,
            flows_panel_width: None,
            load_panel_width: None,
            load_panel_collapsed: false,
            reduced_motion: false,
        }
    }
}

/// The interface locales the app offers in Settings → General.
pub const SUPPORTED_LOCALES: [&str; 2] = ["en", "id"];

fn default_locale() -> String {
    "en".to_owned()
}

fn is_default_locale(locale: &String) -> bool {
    locale == "en"
}

/// A saved or typed locale as one of [`SUPPORTED_LOCALES`]: `"id-ID"`,
/// `"ID"` and friends select Indonesian; everything else (including
/// `"en"`, empty and unknown values) is English, so a hand-edited
/// session can never boot into a locale with no translations.
///
pub fn normalize_locale(locale: &str) -> String {
    let language = locale.trim().to_ascii_lowercase();
    let language = language.split(['-', '_']).next().unwrap_or("");
    if SUPPORTED_LOCALES.contains(&language) && language != "en" {
        language.to_owned()
    } else {
        default_locale()
    }
}

fn default_timeout_ms() -> u64 {
    30_000
}

/// Narrowest sidebar content: the Collections header (title and New)
/// and a collection name must fit whole at this width.
pub(crate) const MIN_SIDEBAR_WIDTH: f32 = 224.0;
pub(crate) const MAX_SIDEBAR_WIDTH: f32 = 600.0;

pub(crate) fn clamp_sidebar_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
    } else {
        default_sidebar_width()
    }
}

/// Sidebar width on a fresh install.
pub(crate) fn default_sidebar_width() -> f32 {
    255.0
}

/// Sidebar width a saved session without the field was shown at.
fn legacy_sidebar_width() -> f32 {
    200.0
}

pub(crate) fn default_panel_split() -> u16 {
    50
}

pub(crate) fn default_ui_scale() -> f64 {
    1.0
}

/// Read one field leniently: a value that no longer parses
/// (a hand-edited or corrupt extension field, say) falls back to
/// the field's default instead of failing the whole session and
/// resetting every setting with it — the same rule `lenient_tabs`
/// applies to tabs.
fn lenient_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + serde::de::DeserializeOwned,
{
    let raw = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(raw).unwrap_or_default())
}

/// Read the saved tabs one by one, dropping any that no longer parse (say,
/// a body type or auth kind a later version removed). A strict `Vec` would
/// fail the whole session on one bad tab, and with it every setting.
fn lenient_tabs<'de, D>(deserializer: D) -> Result<Vec<TabSnapshot>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .filter_map(|tab| serde_json::from_value(tab).ok())
        .collect())
}

/// Extension dock bounds: readable minimums, and never so large the
/// request area disappears (the layout also clamps to the window).
pub(crate) fn clamp_ext_dock_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(200.0, 720.0)
    } else {
        320.0
    }
}
pub(crate) fn clamp_ext_dock_height(height: f32) -> f32 {
    if height.is_finite() {
        height.clamp(120.0, 640.0)
    } else {
        240.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_unreadable_tab_does_not_reset_the_settings() {
        let json = r#"{
            "tabs": [{"id": "broken", "method": "NOT_A_METHOD"}],
            "active_tab": 0,
            "active_env_id": null,
            "sidebar_panel": "History",
            "theme_idx": 3,
            "horizontal_layout": true,
            "default_timeout_ms": 1234
        }"#;
        let session: AppSession = serde_json::from_str(json).expect("session still loads");
        assert!(session.tabs.is_empty(), "the bad tab is dropped");
        assert_eq!(session.theme_idx, 3);
        assert!(session.horizontal_layout);
        assert_eq!(session.default_timeout_ms, 1234);
        assert_eq!(session.sidebar_panel, "History");
    }

    #[test]
    fn one_corrupt_extension_field_does_not_reset_the_session() {
        // Each extension field corrupt in turn — and all at once:
        // the rest of the session (tabs, settings) still loads,
        // and the corrupt field falls back to its default.
        for extension_fields in [
            r#""extension_ui": "broken""#,
            r#""extension_ui": {"stores": 42, "installed": [1, 2]}"#,
            r#""extension_enabled": {"nyawit.example-auth": "yes"}"#,
            r#""extension_grants": {"nyawit.example-auth": "auth.sign"}"#,
            r#""extension_ui": 42, "extension_enabled": [true],
               "extension_grants": "broken""#,
        ] {
            let json = format!(
                r#"{{"tabs": [], "theme_idx": 3, "horizontal_layout": true,
                     "default_timeout_ms": 1234, {extension_fields}}}"#
            );
            let session: AppSession = serde_json::from_str(&json).expect("session still loads");
            assert_eq!(session.theme_idx, 3);
            assert!(session.horizontal_layout);
            assert_eq!(session.default_timeout_ms, 1234);
            assert!(session.extension_enabled.is_empty());
            assert!(session.extension_grants.is_empty());
            assert!(
                session
                    .extension_ui
                    .store(nyawit_extensions::OFFICIAL_STORE_ID)
                    .is_some_and(|store| store.enabled),
                "the official store is present and enabled"
            );
        }
    }

    #[test]
    fn sessions_from_before_the_layout_settings_get_defaults() {
        let session: AppSession = serde_json::from_str(r#"{"tabs": []}"#).unwrap();
        assert!(!session.horizontal_layout);
        assert_eq!(session.panel_split, 50);
        assert_eq!(session.ui_scale, 1.0);
        assert_eq!(session.sidebar_width, 200.0);
        assert_eq!(session.default_timeout_ms, 30_000);
        assert_eq!(session.git_user_name, None);
    }

    #[test]
    fn keybindings_are_skipped_at_their_default_and_round_trip() {
        let json = serde_json::to_value(AppSession::default()).unwrap();
        assert!(
            json.get("keybindings").is_none(),
            "stock chords add nothing to the saved session"
        );
        let custom = AppSession {
            keybindings: BTreeMap::from([
                ("focus_url".to_owned(), "alt+l".to_owned()),
                ("save_request".to_owned(), String::new()),
            ]),
            ..AppSession::default()
        };
        let restored: AppSession =
            serde_json::from_str(&serde_json::to_string(&custom).unwrap()).unwrap();
        assert_eq!(restored.keybindings, custom.keybindings);
    }

    #[test]
    fn expanded_tree_is_skipped_at_its_default_and_round_trips() {
        let json = serde_json::to_value(AppSession::default()).unwrap();
        assert!(
            json.get("expanded_tree").is_none(),
            "a collapsed tree adds nothing to the saved session"
        );
        assert!(json.get("expanded_examples").is_none());
        let back: AppSession = serde_json::from_str(r#"{"tabs": []}"#).unwrap();
        assert!(
            back.expanded_tree.is_empty() && back.expanded_examples.is_empty(),
            "sessions from before the fields restore collapsed, as shown"
        );
        let open = AppSession {
            expanded_tree: vec!["col-a".into(), "folder-b".into()],
            expanded_examples: vec!["req-c".into()],
            ..AppSession::default()
        };
        let restored: AppSession =
            serde_json::from_str(&serde_json::to_string(&open).unwrap()).unwrap();
        assert_eq!(restored.expanded_tree, open.expanded_tree);
        assert_eq!(restored.expanded_examples, open.expanded_examples);
    }

    #[test]
    fn pac_url_is_skipped_at_its_default() {
        let json = serde_json::to_value(AppSession::default()).unwrap();
        assert!(
            json.get("pac_url").is_none(),
            "the default adds nothing to the saved session"
        );
        let on = AppSession {
            pac_url: Some("http://pac.corp/proxy.pac".into()),
            ..AppSession::default()
        };
        assert_eq!(
            serde_json::to_value(on).unwrap()["pac_url"],
            "http://pac.corp/proxy.pac"
        );
        let back: AppSession = serde_json::from_str(r#"{"tabs": []}"#).unwrap();
        assert_eq!(back.pac_url, None, "sessions from before PAC get no PAC");
    }

    #[test]
    fn locale_defaults_to_english_and_is_skipped_at_its_default() {
        assert_eq!(
            AppSession::default().locale,
            "en",
            "a new session is English"
        );
        let json = serde_json::to_value(AppSession::default()).unwrap();
        assert!(
            json.get("locale").is_none(),
            "the default adds nothing to the saved session"
        );
        let back: AppSession = serde_json::from_str(r#"{"tabs": []}"#).unwrap();
        assert_eq!(
            back.locale, "en",
            "sessions from before the locale get English"
        );
        let on = AppSession {
            locale: "id".into(),
            ..AppSession::default()
        };
        assert_eq!(serde_json::to_value(on).unwrap()["locale"], "id");
        let restored: AppSession = serde_json::from_str(r#"{"tabs": [], "locale": "id"}"#).unwrap();
        assert_eq!(restored.locale, "id");
    }

    #[test]
    fn locales_are_normalized_to_the_supported_ones() {
        assert_eq!(normalize_locale("en"), "en");
        assert_eq!(normalize_locale("id"), "id");
        assert_eq!(normalize_locale("id-ID"), "id");
        assert_eq!(normalize_locale(" ID "), "id");
        assert_eq!(
            normalize_locale("fr"),
            "en",
            "unknown locales fall back to English"
        );
        assert_eq!(normalize_locale(""), "en");
    }

    /// The top-level keys of a `_version: 1` locale file, in file order.
    fn locale_keys(yaml: &str) -> Vec<&str> {
        yaml.lines()
            .filter_map(|line| {
                let (key, _) = line.split_once(": ")?;
                (!key.starts_with(|c: char| c.is_whitespace() || c == '#')
                    && !key.trim().is_empty())
                .then_some(key)
            })
            .filter(|key| *key != "_version")
            .collect()
    }

    #[test]
    fn the_indonesian_locale_covers_every_english_key() {
        let en = locale_keys(include_str!("../../locales/en.yml"));
        let id = locale_keys(include_str!("../../locales/id.yml"));
        assert!(!en.is_empty(), "the subset has keys");
        for key in &en {
            assert!(id.contains(key), "{key} is missing from locales/id.yml");
        }
        assert_eq!(
            en.len(),
            id.len(),
            "no key is translated that English does not have"
        );
    }
}
