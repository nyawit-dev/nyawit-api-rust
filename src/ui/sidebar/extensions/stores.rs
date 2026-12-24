use super::*;
use iced::widget::column;

/// Stores: add a custom store (name + HTTPS URL), enable/disable
/// or remove one, and see the official store that ships with the
/// app. Custom stores are labelled unverified: their catalog is
/// fetched and cached like the official one, but nothing they
/// publish is ever labelled verified.
pub(super) fn stores_list<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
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

