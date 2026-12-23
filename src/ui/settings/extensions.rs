//! Settings → Extensions: the catalog and its on/off switches.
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

use std::collections::BTreeMap;

use iced::widget::{column, container, row, text};
use iced::{Alignment, Background, Border, Element, Length, Padding};
use nyawit_extensions::{ExtensionKind, Manifest};

use crate::app::AppState;
use crate::message::{Message, SettingsMsg};
use crate::ui::theme::{
    LINE_SM, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_SM, Tokens, UI_FONT_MEDIUM, line,
};

use super::{body_text, hint, rows, section, switch_maybe};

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

pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let entries = catalog();
    let cards: Vec<Element<'a, Message>> = entries
        .iter()
        .map(|ext| extension_card(state, t, ext))
        .collect();
    rows(
        t,
        vec![
            section(
                t,
                "Built-in extensions",
                "Extensions that ship with the app, listed from their real manifests. The example auth extension is live, within one surface only: switch it on and its sandboxed WASM guest adds a signature header to requests sent from a request tab. The collection runner, the CLI, MCP sends and the other protocols (GraphQL subscriptions, gRPC, SSE, WebSocket) are not signed in this build. That switch is also your grant of the permissions its chips declare, bound to that exact set: if a later build changes the set, the switch turns itself off until you approve the new permissions. If the guest fails, the send is cancelled rather than going out unsigned. Theme, icon and snippet packs are listed honestly as not connected yet — no surface consumes them in this build, so their switches are disabled rather than decorative.",
                column(cards).spacing(SPACE_MD),
            ),
            section(
                t,
                "Sandbox",
                "Extensions run sandboxed and never receive secret values. The request an auth guest signs is redacted first: credential headers (including a custom API-key header), token-like query and fragment parameters, URL userinfo, and any secret value in the URL or headers — percent-encoded forms included — reach the guest only as {{redacted}}. Secret variables of every layer (environment, collection/folder, and process.env.* from .env) stay inside the app, and a header an extension returns containing that placeholder is dropped, never sent.",
                hint(
                    t,
                    &format!(
                        "WASM host API {} · {} catalog extensions from the host crate.",
                        nyawit_extensions::HOST_API_VERSION,
                        entries.len()
                    ),
                ),
            ),
        ],
    )
}

fn extension_card<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    ext: &'a CatalogEntry,
) -> Element<'a, Message> {
    let manifest = &ext.manifest;
    let enabled = is_enabled(&state.extension_enabled, &state.extension_grants, ext);
    let reapproval = needs_reapproval(&state.extension_enabled, &state.extension_grants, ext);
    let status = if !ext.actionable {
        "Not connected yet"
    } else if reapproval {
        "Permissions changed — approval needed"
    } else if enabled {
        "Enabled"
    } else {
        "Disabled"
    };
    let meta = format!(
        "{} · v{} · {} · {}",
        manifest.kind.as_str(),
        manifest.version,
        manifest.author,
        crate::i18n::tr(status),
    );
    let mut lines = column![
        body_text(t, manifest.name.clone()).font(UI_FONT_MEDIUM),
        hint(t, meta),
        hint(t, manifest.description.clone()),
    ]
    .spacing(SPACE_XS);
    if !ext.actionable {
        lines = lines.push(hint(
            t,
            "Listed from its manifest; this build does not apply it yet, so the switch is disabled.",
        ));
    }
    if reapproval {
        lines = lines.push(hint(
            t,
            "You approved a different permission set than this build declares, so the switch is off. Switch it on again to approve the permissions shown below.",
        ));
    }
    let chips: Vec<Element<'a, Message>> = if manifest.permissions.is_empty() {
        vec![chip(t, "no permissions".to_owned())]
    } else {
        manifest
            .permissions
            .iter()
            .map(|permission| chip(t, permission.as_str().to_owned()))
            .collect()
    };
    let block = column![
        row![
            lines.width(Length::Fill),
            switch_maybe(
                t,
                enabled && ext.actionable,
                ext.actionable.then(|| {
                    Message::Settings(SettingsMsg::ExtensionToggled(ext.id().to_owned()))
                }),
            ),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        row![hint(t, "Permissions:"), row(chips).spacing(SPACE_XS),]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD);
    container(block)
        .padding(Padding {
            top: SPACE_MD,
            right: SPACE_LG,
            bottom: SPACE_MD,
            left: SPACE_LG,
        })
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.on_raised.selected)),
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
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

#[cfg(test)]
mod tests {
    use super::*;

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
