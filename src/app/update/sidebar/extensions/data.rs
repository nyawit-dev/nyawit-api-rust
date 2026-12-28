//! Extension data packs: themes, icon packs, component style overrides, and
//! chrome slot rendering.

use super::{AppState, active_candidates, corrupt_reason};

fn display_for_variant(
    manifest_name: &str,
    variant_key: &str,
    payload_name: Option<&String>,
    multi: bool,
) -> String {
    payload_name.cloned().unwrap_or_else(|| {
        if multi {
            let file_part = variant_key
                .split_once('#')
                .map_or(variant_key, |(file, _)| file);
            let stem = std::path::Path::new(file_part)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(file_part);
            match variant_key.split_once('#') {
                Some((_, frag)) => format!("{manifest_name} — {stem} ({frag})"),
                None => format!("{manifest_name} — {stem}"),
            }
        } else {
            manifest_name.to_owned()
        }
    })
}

/// Apply enabled theme/icon/component/snippet extensions to the real surfaces.
/// Every healthy enabled pack stays enabled so all of its variants remain
/// selectable side-by-side in Settings → Appearance; explicit built-in choices
/// (`theme_prefers_builtin` / `icons_prefers_builtin`) are always honoured.
pub(crate) fn apply_data_extensions(state: &mut AppState, prefer: Option<&str>) -> Option<String> {
    use nyawit_extensions::ExtensionKind;
    let dir = state.data_dir.join("extensions");
    let mut problem = None;

    // Themes
    let before = crate::ui::theme::Palette::extension_theme_id();
    let mut available_themes: Vec<(String, String, String, nyawit_extensions::ThemePayload)> =
        Vec::new();
    for id in active_candidates(state, ExtensionKind::Theme, prefer) {
        if let Some(reason) = corrupt_reason(state, &dir, &id) {
            if prefer == Some(id.as_str()) {
                problem = Some(format!(
                    "Could not apply the theme extension: its files are corrupt ({reason}). Use Repair / reinstall in Extensions."
                ));
            }
            continue;
        }
        match nyawit_extensions::load_all_themes(&dir, &id) {
            Ok(variants) => {
                nyawit_extensions::record_extension_success(&id);
                let multi = variants.len() > 1;
                for (manifest, key, payload) in variants {
                    let display =
                        display_for_variant(&manifest.name, &key, payload.name.as_ref(), multi);
                    available_themes.push((id.clone(), key, display, payload));
                }
            }
            Err(error) => {
                nyawit_extensions::record_extension_failure(&id, &error.to_string());
                if prefer == Some(id.as_str()) {
                    problem = Some(format!("Could not apply the theme extension: {error}"));
                }
            }
        }
    }
    let chosen_theme = if state.extension_ui.theme_prefers_builtin {
        None
    } else if let Some((eid, epath)) = state.extension_ui.active_theme.as_ref() {
        available_themes
            .iter()
            .find(|(id, p, _, _)| id == eid && p == epath)
            .cloned()
            .or_else(|| {
                prefer
                    .and_then(|pref_id| available_themes.iter().find(|(id, _, _, _)| id == pref_id))
                    .cloned()
            })
            .or_else(|| available_themes.first().cloned())
    } else if let Some(pref_id) = prefer {
        available_themes
            .iter()
            .find(|(id, _, _, _)| id == pref_id)
            .cloned()
            .or_else(|| available_themes.first().cloned())
    } else {
        available_themes.first().cloned()
    };
    state.extension_ui.available_themes = available_themes;
    if let Some((id, path, name, payload)) = chosen_theme {
        state.extension_ui.active_theme = Some((id.clone(), path));
        crate::ui::theme::Palette::set_extension_theme(&id, &name, &payload);
    } else {
        state.extension_ui.active_theme = None;
        crate::ui::theme::Palette::clear_extension_theme();
    }
    if crate::ui::theme::Palette::extension_theme_id() != before {
        for tab in &mut state.tabs.tabs {
            tab.sync_editor_themes();
        }
        if let Some(diff) = &mut state.git_diff {
            if let Some(editor) = &mut diff.before {
                editor.sync_theme();
            }
            if let Some(editor) = &mut diff.after {
                editor.sync_theme();
            }
        }
    }

    // Icons
    let mut available_icons: Vec<(String, String, String, nyawit_extensions::IconPack)> =
        Vec::new();
    for id in active_candidates(state, ExtensionKind::Icons, prefer) {
        if let Some(reason) = corrupt_reason(state, &dir, &id) {
            if prefer == Some(id.as_str()) {
                problem = Some(format!(
                    "Could not apply the icon extension: its files are corrupt ({reason}). Use Repair / reinstall in Extensions."
                ));
            }
            continue;
        }
        match nyawit_extensions::load_all_icon_packs(&dir, &id) {
            Ok(variants) => {
                nyawit_extensions::record_extension_success(&id);
                let multi = variants.len() > 1;
                for (manifest, key, pack) in variants {
                    let display =
                        display_for_variant(&manifest.name, &key, pack.name.as_ref(), multi);
                    available_icons.push((id.clone(), key, display, pack));
                }
            }
            Err(error) => {
                nyawit_extensions::record_extension_failure(&id, &error.to_string());
                if prefer == Some(id.as_str()) {
                    problem = Some(format!("Could not apply the icon extension: {error}"));
                }
            }
        }
    }
    let chosen_icons = if state.extension_ui.icons_prefers_builtin {
        None
    } else if let Some((eid, epath)) = state.extension_ui.active_icons.as_ref() {
        available_icons
            .iter()
            .find(|(id, p, _, _)| id == eid && p == epath)
            .cloned()
            .or_else(|| {
                prefer
                    .and_then(|pref_id| available_icons.iter().find(|(id, _, _, _)| id == pref_id))
                    .cloned()
            })
            .or_else(|| available_icons.first().cloned())
    } else if let Some(pref_id) = prefer {
        available_icons
            .iter()
            .find(|(id, _, _, _)| id == pref_id)
            .cloned()
            .or_else(|| available_icons.first().cloned())
    } else {
        available_icons.first().cloned()
    };
    state.extension_ui.available_icons = available_icons;
    if let Some((id, path, _name, pack)) = chosen_icons {
        state.extension_ui.active_icons = Some((id.clone(), path));
        crate::ui::icons::set_extension_icons(&id, pack);
    } else {
        state.extension_ui.active_icons = None;
        crate::ui::icons::clear_extension_icons();
    }

    // Component style token packs
    let mut available_component_styles: Vec<(
        String,
        String,
        String,
        nyawit_extensions::ComponentStylePayload,
    )> = Vec::new();
    for id in active_candidates(state, ExtensionKind::Component, prefer) {
        if corrupt_reason(state, &dir, &id).is_some() {
            continue;
        }
        match nyawit_extensions::load_all_component_styles(&dir, &id) {
            Ok(variants) => {
                let multi = variants.len() > 1;
                for (manifest, key, payload) in variants {
                    let display =
                        display_for_variant(&manifest.name, &key, payload.name.as_ref(), multi);
                    available_component_styles.push((id.clone(), key, display, payload));
                }
            }
            Err(error) => {
                nyawit_extensions::record_extension_failure(&id, &error.to_string());
                if prefer == Some(id.as_str()) {
                    problem = Some(format!(
                        "Could not apply the component style extension: {error}"
                    ));
                }
            }
        }
    }
    let chosen_style =
        state
            .extension_ui
            .active_component_style
            .as_ref()
            .and_then(|(eid, epath)| {
                available_component_styles
                    .iter()
                    .find(|(id, p, _, _)| id == eid && p == epath)
                    .cloned()
            });
    state.extension_ui.available_component_styles = available_component_styles;
    if let Some((id, path, _name, payload)) = chosen_style {
        state.extension_ui.active_component_style = Some((id.clone(), path));
        crate::ui::components::style_override::set_component_style(&id, &payload);
    } else {
        state.extension_ui.active_component_style = None;
        crate::ui::components::style_override::clear_component_style();
    }

    // Snippet packs: discover every enabled healthy `snippets` provider so
    // Settings -> Extensions can toggle each pack independently.
    let mut available_snippet_packs: Vec<(String, String, usize)> = Vec::new();
    for id in active_candidates(state, ExtensionKind::Snippets, None) {
        if corrupt_reason(state, &dir, &id).is_some() {
            continue;
        }
        if let Ok(pack) = nyawit_extensions::load_snippets(&dir, &id) {
            let js_count = pack
                .iter()
                .filter(|s| s.language.eq_ignore_ascii_case("javascript"))
                .count();
            let display_name = state
                .extension_ui
                .installed(&id)
                .map_or_else(|| id.clone(), |r| r.name.clone());
            available_snippet_packs.push((id, display_name, js_count));
        }
    }
    state.extension_ui.available_snippet_packs = available_snippet_packs;

    refresh_component_slots(state);
    problem
}

/// Populate the 4 approved chrome slots (`sidebar.footer`, `request.banner`,
/// `response.header`, `status.badge`) from active `component` extensions,
/// honouring `state.extension_ui.active_component_slots` (`"none"` hides a slot).
pub(crate) fn refresh_component_slots(state: &mut AppState) {
    let dir = state.data_dir.join("extensions");
    state.sidebar.extension_component_slots.clear();
    let active = state.active_component_extensions();
    let mut available_slots: std::collections::BTreeMap<String, Vec<(String, String)>> =
        std::collections::BTreeMap::new();
    let mut providers: std::collections::BTreeMap<
        String,
        Vec<(String, Vec<nyawit_extensions::Permission>)>,
    > = std::collections::BTreeMap::new();
    for (id, granted) in active {
        let Ok(manifest) =
            nyawit_extensions::Manifest::from_path(&dir.join(&id).join("extension.toml"))
        else {
            continue;
        };
        let display_name = state
            .extension_ui
            .installed(&id)
            .map_or_else(|| manifest.name.clone(), |r| r.name.clone());
        let mut seen_for_ext: Vec<String> = Vec::new();
        for v in &manifest.views {
            let slot = if crate::ui::sidebar::ext_ui_renderer::is_overridable_slot(&v.location) {
                Some(&v.location)
            } else if crate::ui::sidebar::ext_ui_renderer::is_overridable_slot(&v.id) {
                Some(&v.id)
            } else {
                None
            };
            if let Some(slot) = slot
                && !seen_for_ext.contains(slot)
            {
                seen_for_ext.push(slot.clone());
                available_slots
                    .entry(slot.clone())
                    .or_default()
                    .push((id.clone(), display_name.clone()));
                providers
                    .entry(slot.clone())
                    .or_default()
                    .push((id.clone(), granted.clone()));
            }
        }
    }
    state.extension_ui.available_component_slots = available_slots;
    for (slot, list) in providers {
        let choice = state
            .extension_ui
            .active_component_slots
            .get(&slot)
            .map(String::as_str);
        if choice == Some("none") {
            continue;
        }
        let selected = match choice {
            Some(chosen_id) => list
                .iter()
                .find(|(id, _)| id == chosen_id)
                .or_else(|| list.first()),
            None => list.first(),
        };
        let Some((id, granted)) = selected else {
            continue;
        };
        let Ok(ext) = nyawit_extensions::load_component_from_dir(&dir, id, granted) else {
            continue;
        };
        if let Ok(tree) = ext.render_component(&slot, "{}") {
            state
                .sidebar
                .extension_component_slots
                .insert(slot, (id.clone(), tree));
        }
    }
}
