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

use std::collections::BTreeMap;

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length, Padding};
use nyawit_extensions::{ExtensionKind, Manifest};

use crate::app::AppState;
use crate::message::{Message, SidebarMsg};
use crate::ui::components::{field, hairline, scroll};
use crate::ui::theme::{
    HAIRLINE, LINE_LG, LINE_MD, LINE_SM, RADIUS_SM, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_XL,
    SPACE_XS, TAB_STRIP_HEIGHT, TEXT_LG, TEXT_MD, TEXT_SM, TEXT_XL, Tokens, UI_FONT_MEDIUM, line,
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

/// The Extensions sidebar panel, VS Code style: a title, a search
/// box, and the catalog list. Picking a row opens its detail in the
/// main area ([`detail_view`]); the switch on the row is the same
/// grant-bound toggle the detail shows.
pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let query = &state.sidebar.extension_query;
    let shown: Vec<&CatalogEntry> = catalog()
        .iter()
        .filter(|ext| matches_query(ext, query))
        .collect();
    let header = container(
        row![
            text(crate::i18n::t!("sidebar.extensions").to_string())
                .size(TEXT_LG)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            hint(t, format!("{} built-in", catalog().len())),
        ]
        .align_y(Alignment::Center),
    )
    .height(TAB_STRIP_HEIGHT - HAIRLINE)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_LG,
        ..Padding::ZERO
    });
    let search = container(
        text_input("Search extensions", query)
            .on_input(|value| Message::Sidebar(SidebarMsg::ExtensionQueryChanged(value)))
            .size(TEXT_SM)
            .padding([SPACE_XS + 2.0, SPACE_MD])
            .style(move |_, status| field::field(t, status)),
    )
    .padding([SPACE_MD, SPACE_LG]);
    let list: Element<'_, Message> = if shown.is_empty() {
        container(hint(
            t,
            "No extension matches. Clear the search to see the whole catalog.",
        ))
        .padding(SPACE_LG)
        .into()
    } else {
        let rows: Vec<Element<'_, Message>> =
            shown.iter().map(|ext| list_row(state, t, ext)).collect();
        scroll::visible(t, column(rows).spacing(SPACE_XS).padding(SPACE_MD))
            .height(Length::Fill)
            .into()
    };
    column![header, hairline(t), search, hairline(t), list]
        .height(Length::Fill)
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
        body_text(t, manifest.name.clone()).font(UI_FONT_MEDIUM),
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
/// VS Code extension page: identity, status, the grant-bound switch,
/// declared permissions, and the sandbox rules that bound it.
pub fn detail_view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let Some(ext) = state
        .sidebar
        .extension_selected
        .as_deref()
        .and_then(builtin)
    else {
        return container(hint(t, "Select an extension in the list."))
            .padding(SPACE_2XL)
            .into();
    };
    let manifest = &ext.manifest;
    let reapproval = needs_reapproval(&state.extension_enabled, &state.extension_grants, ext);
    let mut head = column![
        text(manifest.name.clone())
            .size(TEXT_XL)
            .line_height(line(LINE_LG))
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        hint(
            t,
            format!(
                "{} · {} · v{} · by {} · {}",
                manifest.id,
                manifest.kind.as_str(),
                manifest.version,
                manifest.author,
                crate::i18n::tr(status_of(state, ext)),
            ),
        ),
        body_text(t, manifest.description.clone()),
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
    let chips: Vec<Element<'a, Message>> = if manifest.permissions.is_empty() {
        vec![chip(t, "no permissions".to_owned())]
    } else {
        manifest
            .permissions
            .iter()
            .map(|permission| chip(t, permission.as_str().to_owned()))
            .collect()
    };
    let body = column![
        row![
            head.width(Length::Fill),
            switch_for(state, t, ext),
        ]
        .spacing(SPACE_XL)
        .align_y(Alignment::Center),
        row![hint(t, "Permissions:"), row(chips).spacing(SPACE_XS)]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        hint(
            t,
            "Switching on is your grant of exactly the permissions above, bound to that set: if a later build changes the set, the switch turns itself off until you approve again. The example auth extension is live within one surface only — its sandboxed WASM guest signs requests sent from a request tab; the runner, CLI, MCP sends and other protocols are not signed, and if the guest fails the send is cancelled rather than going out unsigned.",
        ),
        hint(
            t,
            "Sandbox: extensions never receive secret values. The request an auth guest signs is redacted first — credential headers, token-like parameters, URL userinfo and secret values reach the guest only as {{redacted}}, and a returned header containing that placeholder is dropped, never sent.",
        ),
        hint(
            t,
            &format!(
                "WASM host API {} · {} catalog extensions from the host crate.",
                nyawit_extensions::HOST_API_VERSION,
                catalog().len()
            ),
        ),
    ]
    .spacing(SPACE_XL)
    .padding(SPACE_2XL)
    .width(Length::Fill)
    .max_width(880.0);
    scroll::visible(t, body).height(Length::Fill).into()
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
