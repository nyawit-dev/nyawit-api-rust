use iced::widget::{Space, column, row, text};
use iced::{Alignment, Element, Length};

use crate::app::AppState;
use crate::message::{Message, SettingsMsg, SidebarMsg};
use crate::ui::components::button as btn;
use crate::ui::sidebar::ext_ui_renderer::OVERRIDABLE_COMPONENT_SLOTS;
use crate::ui::theme::{SPACE_2XL, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_SM, Tokens};

use super::{hint, rule, section, setting_row, switch};

/// Settings → Extensions: choose which active variant/provider wins when
/// multiple extensions of the same kind are enabled simultaneously, and open
/// extension-contributed `settings` pages.
pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let mut page = column![hint(
        t,
        "Multiple extensions of every kind can stay enabled at once. Use Appearance for themes, icon packs and component styles; choose providers for other shared surfaces below.",
    )]
    .spacing(SPACE_MD);

    if state.extension_ui.installed.safe_mode() {
        page = page.push(
            text(
                "Safe mode is on — all extensions are paused until you turn it off in Extensions.",
            )
            .size(TEXT_SM)
            .color(t.status.warning),
        );
    }

    // 1. Default Auth Extension
    let auth_providers: Vec<(String, String)> = state
        .extension_ui
        .installed
        .extensions()
        .iter()
        .filter(|r| {
            r.kind == nyawit_extensions::ExtensionKind::Auth
                && state.extension_ui.installed.effective_enabled(&r.id)
        })
        .map(|r| (r.id.clone(), r.name.clone()))
        .collect();
    let default_auth = state.extension_ui.default_auth_extension.as_deref();
    let mut auth_buttons: Vec<Element<'a, Message>> = vec![
        btn::button(
            t,
            "All active",
            if default_auth.is_none() {
                btn::Variant::Secondary
            } else {
                btn::Variant::Ghost
            },
            btn::Size::Compact,
        )
        .on_press(Message::Settings(
            SettingsMsg::ExtensionDefaultAuthSelected(None),
        ))
        .into(),
        btn::button(
            t,
            "Off by default",
            if default_auth == Some("none") {
                btn::Variant::Secondary
            } else {
                btn::Variant::Ghost
            },
            btn::Size::Compact,
        )
        .on_press(Message::Settings(
            SettingsMsg::ExtensionDefaultAuthSelected(Some("none".to_owned())),
        ))
        .into(),
    ];
    for (id, name) in &auth_providers {
        let selected = default_auth == Some(id.as_str());
        auth_buttons.push(
            btn::button(
                t,
                name.clone(),
                if selected {
                    btn::Variant::Secondary
                } else {
                    btn::Variant::Ghost
                },
                btn::Size::Compact,
            )
            .on_press(Message::Settings(
                SettingsMsg::ExtensionDefaultAuthSelected(Some(id.clone())),
            ))
            .into(),
        );
    }
    page = page
        .push(Space::new().height(SPACE_XL))
        .push(rule(t))
        .push(Space::new().height(SPACE_XL))
        .push(section(
            t,
            "Default Auth Extension".to_owned(),
            "Choose which enabled auth extension signs requests by default. Individual requests can still override this in the Auth tab.".to_owned(),
            row(auth_buttons).spacing(SPACE_XS).wrap(),
        ));

    // 2. Snippet Packs
    let snippet_content: Element<'a, Message> =
        if state.extension_ui.available_snippet_packs.is_empty() {
            hint(t, "No enabled snippet packs found.").into()
        } else {
            let mut rows = column![].spacing(SPACE_MD);
            for (id, name, js_count) in &state.extension_ui.available_snippet_packs {
                let active = !state.extension_ui.disabled_snippet_packs.contains(id);
                rows = rows.push(setting_row(
                    t,
                    name.clone(),
                    format!("{id} · {js_count} script snippet(s)"),
                    switch(
                        t,
                        active,
                        Message::Settings(SettingsMsg::ExtensionSnippetPackToggled(id.clone())),
                    ),
                ));
            }
            rows.into()
        };
    page = page
        .push(Space::new().height(SPACE_2XL))
        .push(rule(t))
        .push(Space::new().height(SPACE_XL))
        .push(section(
            t,
            "Snippet Packs".to_owned(),
            "Include or mute snippet packs in the script editor without disabling a whole extension."
                .to_owned(),
            snippet_content,
        ));

    // 3. Component Chrome Slots
    let mut slot_rows = column![].spacing(SPACE_MD);
    let mut any_slot_provider = false;
    for &slot in OVERRIDABLE_COMPONENT_SLOTS {
        let providers = state.extension_ui.available_component_slots.get(slot);
        let current = state
            .extension_ui
            .active_component_slots
            .get(slot)
            .map(String::as_str);
        if providers.is_none_or(Vec::is_empty) && current.is_none() {
            continue;
        }
        any_slot_provider = true;
        let mut buttons: Vec<Element<'a, Message>> = vec![
            btn::button(
                t,
                "Auto",
                if current.is_none() {
                    btn::Variant::Secondary
                } else {
                    btn::Variant::Ghost
                },
                btn::Size::Compact,
            )
            .on_press(Message::Settings(
                SettingsMsg::ExtensionComponentSlotSelected {
                    slot: slot.to_owned(),
                    extension_id: None,
                },
            ))
            .into(),
            btn::button(
                t,
                "Hidden",
                if current == Some("none") {
                    btn::Variant::Secondary
                } else {
                    btn::Variant::Ghost
                },
                btn::Size::Compact,
            )
            .on_press(Message::Settings(
                SettingsMsg::ExtensionComponentSlotSelected {
                    slot: slot.to_owned(),
                    extension_id: Some("none".to_owned()),
                },
            ))
            .into(),
        ];
        if let Some(list) = providers {
            for (ext_id, ext_name) in list {
                let selected = current == Some(ext_id.as_str());
                buttons.push(
                    btn::button(
                        t,
                        ext_name.clone(),
                        if selected {
                            btn::Variant::Secondary
                        } else {
                            btn::Variant::Ghost
                        },
                        btn::Size::Compact,
                    )
                    .on_press(Message::Settings(
                        SettingsMsg::ExtensionComponentSlotSelected {
                            slot: slot.to_owned(),
                            extension_id: Some(ext_id.clone()),
                        },
                    ))
                    .into(),
                );
            }
        }
        slot_rows = slot_rows.push(
            column![
                text(slot).size(TEXT_SM).color(t.text),
                row(buttons).spacing(SPACE_XS).wrap(),
            ]
            .spacing(SPACE_XS),
        );
    }
    let slots_content: Element<'a, Message> = if any_slot_provider {
        slot_rows.into()
    } else {
        hint(
            t,
            "No enabled component extensions currently contribute chrome slots (sidebar.footer, request.banner, response.header, status.badge).",
        )
        .into()
    };
    page = page
        .push(Space::new().height(SPACE_2XL))
        .push(rule(t))
        .push(Space::new().height(SPACE_XL))
        .push(section(
            t,
            "Component Slots".to_owned(),
            "Choose which enabled component extension renders in each chrome slot.".to_owned(),
            slots_content,
        ));

    // 4. Contributed Settings Pages & Views (`[[settings_pages]]` + `ViewPlacement::Settings`)
    let mut settings_views = column![].spacing(SPACE_XS);
    let mut any_settings_view = false;
    let mut seen_settings_views: std::collections::BTreeSet<(String, String)> =
        std::collections::BTreeSet::new();
    for (ext_id, pages) in &state.sidebar.extension_settings_pages_schema {
        if !state.extension_ui.installed.effective_enabled(ext_id) {
            continue;
        }
        for sp in pages {
            any_settings_view = true;
            seen_settings_views.insert((ext_id.clone(), sp.view.clone()));
            settings_views = settings_views.push(setting_row(
                t,
                sp.title.clone(),
                format!("{ext_id} · page: {} (view: {})", sp.id, sp.view),
                btn::button(t, "Open", btn::Variant::Secondary, btn::Size::Compact).on_press(
                    Message::Sidebar(SidebarMsg::ExtensionWorkspaceViewOpen {
                        extension_id: ext_id.clone(),
                        view_id: sp.view.clone(),
                        title: sp.title.clone(),
                    }),
                ),
            ));
        }
    }
    for (ext_id, views) in &state.sidebar.extension_views_schema {
        if !state.extension_ui.installed.effective_enabled(ext_id) {
            continue;
        }
        for view in views {
            if view.placement() == Some(nyawit_extensions::ViewPlacement::Settings)
                && !seen_settings_views.contains(&(ext_id.clone(), view.id.clone()))
            {
                any_settings_view = true;
                settings_views = settings_views.push(setting_row(
                    t,
                    view.title.clone(),
                    format!("{ext_id} · {}", view.id),
                    btn::button(t, "Open", btn::Variant::Secondary, btn::Size::Compact).on_press(
                        Message::Sidebar(SidebarMsg::ExtensionWorkspaceViewOpen {
                            extension_id: ext_id.clone(),
                            view_id: view.id.clone(),
                            title: view.title.clone(),
                        }),
                    ),
                ));
            }
        }
    }
    if any_settings_view || state.sidebar.extension_settings_view.is_some() {
        let mut settings_section_body = column![settings_views].spacing(SPACE_MD);
        if let Some(sv) = &state.sidebar.extension_settings_view {
            let ext_id = &sv.extension_id;
            let view_id = &sv.view_id;
            let header = row![
                text(format!("{} — {ext_id}", sv.title))
                    .size(TEXT_SM)
                    .color(t.text),
                Space::new().width(Length::Fill),
                btn::button(t, "Refresh", btn::Variant::Secondary, btn::Size::Compact).on_press(
                    Message::Sidebar(SidebarMsg::ExtensionUiOpen {
                        extension_id: ext_id.clone(),
                        view_id: view_id.clone(),
                    }),
                ),
                btn::button(t, "Close", btn::Variant::Ghost, btn::Size::Compact)
                    .on_press(Message::Sidebar(SidebarMsg::ExtensionSettingsViewClosed)),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center);
            let inline_body = crate::ui::sidebar::extensions::render_surface_body(
                state,
                t,
                ext_id,
                view_id,
                sv.tree.as_ref(),
            );
            settings_section_body = settings_section_body
                .push(rule(t))
                .push(header)
                .push(inline_body);
        }
        page = page
            .push(Space::new().height(SPACE_2XL))
            .push(rule(t))
            .push(Space::new().height(SPACE_XL))
            .push(section(
                t,
                "Extension Settings Screens".to_owned(),
                "Open custom configuration screens contributed by enabled extensions inline here."
                    .to_owned(),
                settings_section_body,
            ));
    }

    // 5. Summary of enabled extensions by kind
    let mut counts: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::new();
    for record in state.extension_ui.installed.extensions() {
        if state.extension_ui.installed.effective_enabled(&record.id) {
            *counts.entry(record.kind.as_str()).or_default() += 1;
        }
    }
    let summary_content: Element<'a, Message> = if counts.is_empty() {
        hint(t, "No extensions are currently active.").into()
    } else {
        let mut lines = column![].spacing(SPACE_XS);
        for (kind, count) in counts {
            lines = lines.push(
                row![
                    text(kind).size(TEXT_SM).color(t.text),
                    Space::new().width(Length::Fill),
                    text(format!("{count} enabled"))
                        .size(TEXT_SM)
                        .color(t.on_raised.text_muted),
                ]
                .align_y(Alignment::Center),
            );
        }
        lines.into()
    };
    page.push(Space::new().height(SPACE_2XL))
        .push(rule(t))
        .push(Space::new().height(SPACE_XL))
        .push(section(
            t,
            "Enabled by Kind".to_owned(),
            "Overview of all extensions currently enabled across categories.".to_owned(),
            summary_content,
        ))
        .into()
}
