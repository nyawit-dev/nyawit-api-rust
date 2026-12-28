use super::*;
use iced::widget::column;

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
                    container(icons::extensions_element(28.0, t.accent_text))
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

/// Render the body of any host-owned extension UI surface (main tab, docked
/// panel, dialog, inline settings page, or OS window) with consistent loading
/// and error recovery chrome (Reload, Disable, Report bug).
pub(crate) fn render_surface_body<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    ext_id: &'a str,
    view_id: &'a str,
    tree: Option<&'a nyawit_extensions::UiTree>,
) -> Element<'a, Message> {
    if let Some(err) = state.sidebar.extension_ops.error(ext_id, view_id) {
        return container(
            column![
                row![
                    icons::alert_triangle().size(14.0).color(t.status.error),
                    text("Extension view error")
                        .size(TEXT_SM)
                        .font(UI_FONT_MEDIUM)
                        .color(t.text),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
                body_text(t, err.to_owned()),
                row![
                    btn::button(t, "Reload", btn::Variant::Secondary, btn::Size::Compact)
                        .on_press(Message::Sidebar(SidebarMsg::ExtensionUiOpen {
                            extension_id: ext_id.to_owned(),
                            view_id: view_id.to_owned(),
                        })),
                    btn::button(t, "Disable", btn::Variant::Ghost, btn::Size::Compact).on_press(
                        Message::Sidebar(SidebarMsg::ExtensionToggled(ext_id.to_owned())),
                    ),
                    btn::button(t, "Report bug", btn::Variant::Ghost, btn::Size::Compact).on_press(
                        Message::Sidebar(SidebarMsg::ExtensionReportBug(ext_id.to_owned())),
                    ),
                ]
                .spacing(SPACE_XS),
            ]
            .spacing(SPACE_MD),
        )
        .padding(SPACE_MD)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.raised)),
            border: Border {
                color: t.status.error,
                width: 1.0,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        })
        .into();
    }
    if let Some(tree) = tree {
        let ext_id_ev = ext_id.to_owned();
        let view_id_ev = view_id.to_owned();
        let ext_id_in = ext_id.to_owned();
        let view_id_in = view_id.to_owned();
        let on_action = move |action_id: String| {
            Message::Sidebar(SidebarMsg::ExtensionUiEvent {
                extension_id: ext_id_ev.clone(),
                view_id: view_id_ev.clone(),
                action_id,
            })
        };
        let on_input = move |action_id: String, value: String| {
            Message::Sidebar(SidebarMsg::ExtensionUiInputChanged {
                extension_id: ext_id_in.clone(),
                view_id: view_id_in.clone(),
                action_id,
                value,
            })
        };
        return crate::ui::sidebar::ext_ui_renderer::render_ui_tree_interactive(
            t,
            tree,
            &on_action,
            Some(crate::ui::sidebar::ext_ui_renderer::UiInputBinding {
                values: &state.sidebar.extension_ui_inputs,
                extension_id: ext_id,
                view_id,
                on_input: std::rc::Rc::new(on_input),
            }),
        );
    }
    if state.sidebar.extension_ops.is_loading(ext_id, view_id) {
        return body_text(t, "Loading extension view…".to_owned()).into();
    }
    let notice = state
        .sidebar
        .extension_notice
        .as_deref()
        .unwrap_or("Loading extension view…");
    body_text(t, notice.to_owned()).into()
}

/// Host-owned view for a secondary OS window hosting an extension's
/// `ViewPlacement::Window` surface.
pub(crate) fn os_window_view<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    window_id: iced::window::Id,
) -> Element<'a, Message> {
    let Some(win) = state
        .sidebar
        .extension_windows
        .iter()
        .find(|w| w.window_id == window_id)
    else {
        return Space::new().into();
    };
    let ext_label = state
        .extension_ui
        .installed(&win.extension_id)
        .map_or_else(|| win.extension_id.as_str(), |r| r.name.as_str());
    let header = row![
        column![
            text(win.title.clone())
                .size(TEXT_LG)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            text(format!("{ext_label} · view: {}", win.view_id))
                .size(TEXT_SM)
                .color(t.text_muted),
        ]
        .spacing(2.0),
        Space::new().width(Length::Fill),
        btn::button(t, "Refresh", btn::Variant::Secondary, btn::Size::Compact).on_press(
            Message::Sidebar(SidebarMsg::ExtensionUiOpen {
                extension_id: win.extension_id.clone(),
                view_id: win.view_id.clone(),
            }),
        ),
        btn::button(t, "Close", btn::Variant::Ghost, btn::Size::Compact).on_press(Message::App(
            crate::message::AppMsg::WindowCloseRequested(window_id),
        )),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);

    let body: Element<'a, Message> = render_surface_body(
        state,
        t,
        &win.extension_id,
        &win.view_id,
        win.tree.as_ref(),
    );
    container(
        column![
            container(header)
                .width(Length::Fill)
                .padding([SPACE_MD, SPACE_LG])
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.surface)),
                    border: Border {
                        color: t.border,
                        width: HAIRLINE,
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            scroll::visible(t, container(body).width(Length::Fill).padding(SPACE_LG))
                .height(Length::Fill),
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.canvas)),
        ..Default::default()
    })
    .into()
}

/// Standalone workspace view rendered in the main area when one or more
/// contributed `[[views]]` tabs are open from active `ui` extensions.
pub(crate) fn workspace_ui_view<'a>(
    state: &'a AppState,
    t: &'static Tokens,
) -> Element<'a, Message> {
    let Some(active_tab) = state.sidebar.active_extension_workspace_tab() else {
        return Space::new().into();
    };
    let ext_id = &active_tab.extension_id;
    let view_id = &active_tab.view_id;
    let title = &active_tab.title;
    let active_idx = state.sidebar.active_extension_tab.unwrap_or(0);
    let ext_label = state
        .extension_ui
        .installed(ext_id)
        .map_or_else(|| ext_id.as_str(), |r| r.name.as_str());

    let tab_strip: Element<'a, Message> = if state.sidebar.extension_workspace_tabs.len() > 1 {
        let mut tabs_row = row![].spacing(SPACE_XS).align_y(Alignment::Center);
        for (idx, tab) in state.sidebar.extension_workspace_tabs.iter().enumerate() {
            let is_active = idx == active_idx;
            let select_msg = Message::Sidebar(SidebarMsg::ExtensionWorkspaceTabSelected {
                extension_id: tab.extension_id.clone(),
                view_id: tab.view_id.clone(),
            });
            let close_msg = Message::Sidebar(SidebarMsg::ExtensionWorkspaceTabClosed {
                extension_id: tab.extension_id.clone(),
                view_id: tab.view_id.clone(),
            });
            tabs_row = tabs_row.push(
                row![
                    btn::button(
                        t,
                        tab.title.clone(),
                        if is_active {
                            btn::Variant::Secondary
                        } else {
                            btn::Variant::Ghost
                        },
                        btn::Size::Compact,
                    )
                    .on_press(select_msg),
                    btn::button(t, "×", btn::Variant::Ghost, btn::Size::Compact)
                        .on_press(close_msg),
                ]
                .spacing(2.0)
                .align_y(Alignment::Center),
            );
        }
        tabs_row.wrap().into()
    } else {
        Space::new().height(0.0).into()
    };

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

    let fallback_tree = match &state.sidebar.extension_ui_panel {
        Some((panel_ext, panel_view, tree)) if panel_ext == ext_id && panel_view == view_id => {
            Some(tree)
        }
        _ => None,
    };
    let active_tree = active_tab.tree.as_ref().or(fallback_tree);
    let content: Element<'a, Message> =
        render_surface_body(state, t, ext_id, view_id, active_tree);

    scroll::visible(
        t,
        column![tab_strip, header, hairline(t), content]
            .spacing(SPACE_XL)
            .padding(SPACE_2XL)
            .width(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}

/// One docked extension panel with host chrome: title, the owning
/// extension, Refresh, and Close. The guest supplies only the
/// declarative body below the hairline.
fn docked_panel<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    panel: &'a crate::state::sidebar::OpenExtensionPanel,
) -> Element<'a, Message> {
    let ext_label = state
        .extension_ui
        .installed(&panel.extension_id)
        .map_or_else(|| panel.extension_id.as_str(), |r| r.name.as_str());
    let header = row![
        column![
            text(panel.title.clone())
                .size(TEXT_MD)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            text(format!("{ext_label} · {}", panel.placement.as_str()))
                .size(TEXT_SM)
                .color(t.text_muted),
        ]
        .spacing(2.0),
        Space::new().width(Length::Fill),
        btn::button(t, "Refresh", btn::Variant::Secondary, btn::Size::Compact).on_press(
            Message::Sidebar(SidebarMsg::ExtensionUiOpen {
                extension_id: panel.extension_id.clone(),
                view_id: panel.view_id.clone(),
            }),
        ),
        btn::button(t, "Close", btn::Variant::Ghost, btn::Size::Compact).on_press(
            Message::Sidebar(SidebarMsg::ExtensionPanelClosed {
                extension_id: panel.extension_id.clone(),
                view_id: panel.view_id.clone(),
            }),
        ),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    let content: Element<'a, Message> = render_surface_body(
        state,
        t,
        &panel.extension_id,
        &panel.view_id,
        panel.tree.as_ref(),
    );
    column![header, hairline(t), content]
        .spacing(SPACE_MD)
        .padding(SPACE_LG)
        .width(Length::Fill)
        .into()
}

/// All open panels of one dock placement, stacked in open order.
/// `None` when that dock is empty, so the layout collapses it.
pub(crate) fn docked_panels<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    placement: nyawit_extensions::ViewPlacement,
) -> Option<Element<'a, Message>> {
    let mut stack = column![].spacing(0.0).width(Length::Fill);
    let mut any = false;
    for panel in state
        .sidebar
        .extension_panels
        .iter()
        .filter(|panel| panel.placement == placement)
    {
        if any {
            stack = stack.push(hairline(t));
        }
        stack = stack.push(docked_panel(state, t, panel));
        any = true;
    }
    any.then(|| {
        // A dialog card hugs its content; the docks fill theirs.
        let height = if placement == nyawit_extensions::ViewPlacement::Dialog {
            Length::Shrink
        } else {
            Length::Fill
        };
        scroll::visible(t, stack)
            .height(height)
            .width(Length::Fill)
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
    scroll::visible(
        t,
        container(inner).width(Length::Fill).center_x(Length::Fill),
    )
    .height(Length::Fill)
    .into()
}

fn push_ui_panel_and_logs<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    mut body: iced::widget::Column<'a, Message>,
    ext_id: &str,
) -> iced::widget::Column<'a, Message> {
    if let Some(events) = state.sidebar.extension_activation_events.get(ext_id)
        && events.iter().any(|e| e.eq_ignore_ascii_case("onStartup"))
    {
        body = body.push(
            container(
                row![
                    icons::alert_triangle().size(14.0).color(t.status.warning),
                    hint(
                        t,
                        "This extension declares privileged `onStartup` activation. Review its permissions carefully before keeping it enabled."
                    ),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            )
            .padding(SPACE_MD)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.raised)),
                border: Border {
                    color: t.status.warning,
                    width: 1.0,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            }),
        );
    }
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
                let dock = match view.placement() {
                    Some(nyawit_extensions::ViewPlacement::Sidebar) => "sidebar dock",
                    Some(nyawit_extensions::ViewPlacement::Panel) => "bottom panel",
                    Some(nyawit_extensions::ViewPlacement::Dialog) => "dialog",
                    Some(nyawit_extensions::ViewPlacement::Settings) => "settings",
                    Some(nyawit_extensions::ViewPlacement::Window) => "window",
                    Some(nyawit_extensions::ViewPlacement::Tab) | None => "workspace",
                };
                actions = actions.push(
                    btn::button(
                        t,
                        format!("Open '{}' in {dock}", view.title),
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
        let ext_id_in = panel_ext.clone();
        let view_id_in = view_id.clone();
        let on_action = move |action_id: String| {
            Message::Sidebar(SidebarMsg::ExtensionUiEvent {
                extension_id: panel_ext.clone(),
                view_id: view_id.clone(),
                action_id,
            })
        };
        let on_input = move |action_id: String, value: String| {
            Message::Sidebar(SidebarMsg::ExtensionUiInputChanged {
                extension_id: ext_id_in.clone(),
                view_id: view_id_in.clone(),
                action_id,
                value,
            })
        };
        body = body.push(
            crate::ui::sidebar::ext_ui_renderer::render_ui_tree_interactive(
                t,
                tree,
                &on_action,
                Some(crate::ui::sidebar::ext_ui_renderer::UiInputBinding {
                    values: &state.sidebar.extension_ui_inputs,
                    extension_id: panel_ext,
                    view_id,
                    on_input: std::rc::Rc::new(on_input),
                }),
            ),
        );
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
                        text_input(setting.default.as_deref().unwrap_or(""), &current,)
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
        let needs_net = record.granted_permissions.contains(&Permission::Network);
        let needs_col = record.granted_permissions.iter().any(|p| {
            matches!(
                p,
                Permission::CollectionsRead | Permission::CollectionsWrite
            )
        });
        if needs_net || needs_col {
            let mut policies = column![].spacing(SPACE_MD);
            if needs_net {
                let hosts_csv = state
                    .extension_ui
                    .http_allowlist
                    .get(ext_id)
                    .map_or_default(|v| v.join(", "));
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
                    .map_or_default(|v| v.join(", "));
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
                    body_text(t, s.clone())
                        .color(t.text_muted)
                        .width(Length::Fill),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Start)
                .into(),
                MdBlock::Quote(s) => container(
                    row![
                        container(Space::new().width(3.0).height(Length::Fill)).style(move |_| {
                            container::Style {
                                background: Some(Background::Color(t.accent)),
                                border: Border {
                                    radius: 2.0.into(),
                                    ..Default::default()
                                },
                                ..Default::default()
                            }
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
    body = body.push(capabilities_row(t, &manifest.all_capabilities()));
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
            super::switch_on(record),
            Some(Message::Sidebar(SidebarMsg::ExtensionToggled(
                record.id.clone(),
            ))),
        ),
        body_text(
            t,
            if record.kind == nyawit_extensions::ExtensionKind::Theme && record.enabled {
                let is_active = crate::ui::theme::Palette::extension_theme_id().as_deref()
                    == Some(record.id.as_str());
                if is_active {
                    format!("{} · active theme", enabled_label(state, record))
                } else {
                    format!("{} · available in Appearance", enabled_label(state, record))
                }
            } else {
                enabled_label(state, record)
            },
        )
        .into(),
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
    body = body.push(capabilities_row(t, &record.granted_capability_set()));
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
    let latest =
        nyawit_extensions::select_latest_for_channel(entry, state.sidebar.extension_channel)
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
                                    .on_press(
                                        Message::Sidebar(SidebarMsg::ExtensionChannelChanged(
                                            nyawit_extensions::ReleaseChannel::Stable,
                                        ))
                                    ),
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
                                    .on_press(
                                        Message::Sidebar(SidebarMsg::ExtensionChannelChanged(
                                            nyawit_extensions::ReleaseChannel::Beta,
                                        ))
                                    ),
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
                        super::switch_on(record),
                        Some(Message::Sidebar(SidebarMsg::ExtensionToggled(
                            record.id.clone(),
                        ))),
                    ),
                    row![
                        icons::dot(dot_color),
                        body_text(
                            t,
                            if record.kind == nyawit_extensions::ExtensionKind::Theme
                                && record.enabled
                            {
                                let is_active = crate::ui::theme::Palette::extension_theme_id()
                                    .as_deref()
                                    == Some(record.id.as_str());
                                if is_active {
                                    format!("{} · active theme", enabled_label(state, record))
                                } else {
                                    format!(
                                        "{} · available in Appearance",
                                        enabled_label(state, record)
                                    )
                                }
                            } else {
                                enabled_label(state, record)
                            },
                        ),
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
                let same_store =
                    state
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
    let shown_capabilities: Vec<nyawit_extensions::ExtensionKind> = installed.map_or_else(
        || {
            chosen.map_or_else(
                || vec![entry.kind],
                |release| release.all_capabilities(entry.kind),
            )
        },
        nyawit_extensions::InstalledExtension::granted_capability_set,
    );
    body = body.push(capabilities_row(t, &shown_capabilities));
    body = body.push(permissions_row(t, &shown_permissions));
    if let Some(record) = installed {
        body = push_ui_panel_and_logs(state, t, body, &record.id);
    }
    detail_shell(t, body)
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
            row(title)
                .spacing(SPACE_MD - 2.0)
                .align_y(Alignment::Center),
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

fn capabilities_row<'a>(
    t: &'static Tokens,
    capabilities: &[nyawit_extensions::ExtensionKind],
) -> Element<'a, Message> {
    let chips: Vec<Element<'a, Message>> = capabilities
        .iter()
        .map(|cap| chip(t, cap.as_str().to_owned()))
        .collect();
    detail_card(
        t,
        column![
            row![
                icons::shield_element(14.0, t.accent_text),
                text(crate::i18n::tr("Capabilities"))
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text),
            ]
            .spacing(SPACE_MD - 2.0)
            .align_y(Alignment::Center),
            row(chips).spacing(SPACE_XS).wrap(),
            hint(
                t,
                "Only these capabilities were approved. A package declaring more is refused.",
            ),
        ]
        .spacing(SPACE_MD),
        SPACE_LG,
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

pub(super) fn hint<'a>(t: &'static Tokens, s: impl Into<String>) -> iced::widget::Text<'a> {
    text(crate::i18n::tr_owned(&s.into()))
        .size(TEXT_SM)
        .line_height(line(LINE_SM))
        .color(t.on_raised.text_muted)
}

/// A declared permission or label chip: shrink-to-fit with no
/// wrapping, so its text is never clipped inside the chip; rows
/// give it its own line instead of squeezing it next to a name.
pub(super) fn chip<'a>(t: &'static Tokens, label: String) -> Element<'a, Message> {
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
