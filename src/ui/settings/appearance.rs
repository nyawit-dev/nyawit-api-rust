use iced::border::Radius;
use iced::widget::{Space, column, container, row, stack, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Shadow};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{AppMsg, MenuId, Message, SettingsMsg};
use crate::ui::components::menu::{self, Align, Item};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_LG, CONTROL_MD, HAIRLINE, ICON_SM, RADIUS_SM, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_XL,
    SPACE_XS, TEXT_SM, THEMES, Tokens,
};

use super::{rule, section, setting_row};

const COLUMNS: usize = 4;
const GAP: f32 = SPACE_LG;
/// The preview fill; with the hairline under it the preview is 68 px.
const PREVIEW_HEIGHT: f32 = 67.0;
const PREVIEW_RAIL: f32 = 10.0;
const PREVIEW_SIDEBAR: f32 = 34.0;
const PREVIEW_URL: f32 = 12.0;
const PREVIEW_SEND: f32 = 18.0;
const BAR: f32 = 3.0;
const BAR_RADIUS: f32 = 2.0;
const SMALL_RADIUS: f32 = 3.0;
/// Interface zoom levels offered by the menu.
pub const ZOOM_LEVELS: [f64; 8] = [0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];
const ZOOM_MENU_WIDTH: f32 = 120.0;

#[allow(clippy::type_complexity)]
pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    // A switched-on theme extension paints over the built-in
    // index: no built-in card reads selected while it is active,
    // and picking one switches the extension off.
    let active_ext_theme = state.extension_ui.active_theme.as_ref();
    let extension_theme = crate::ui::theme::Palette::extension_theme_id();
    let safe_mode = state.extension_ui.installed.safe_mode();
    let theme_desc = match &extension_theme {
        Some(id) => format!(
            "Using extension theme {}. Pick any built-in or extension theme below.",
            state
                .extension_ui
                .installed(id)
                .map_or(id.as_str(), |record| record.name.as_str())
        ),
        None if !state.extension_ui.available_themes.is_empty() => {
            "Built-in themes plus variants from enabled theme extensions.".to_owned()
        }
        None => t!("settings.appearance.theme_desc").to_string(),
    };
    let built_in_cards: Vec<Element<'a, Message>> = THEMES
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            theme_card(
                t,
                i,
                spec.name.to_owned(),
                extension_theme.is_none() && i == state.theme_idx,
            )
        })
        .collect();
    let mut theme_groups = column![].spacing(SPACE_XL);
    if !state.extension_ui.available_themes.is_empty() {
        theme_groups = theme_groups.push(
            column![
                text("Default").size(TEXT_SM).color(t.on_raised.text_muted),
                grid(built_in_cards),
            ]
            .spacing(SPACE_MD),
        );
        let mut by_ext: std::collections::BTreeMap<
            (String, String),
            Vec<&(String, String, String, nyawit_extensions::ThemePayload)>,
        > = std::collections::BTreeMap::new();
        for entry in &state.extension_ui.available_themes {
            let ext_name = state
                .extension_ui
                .installed(&entry.0)
                .map_or_else(|| entry.0.clone(), |r| r.name.clone());
            by_ext
                .entry((ext_name, entry.0.clone()))
                .or_default()
                .push(entry);
        }
        for ((ext_name, _ext_id), variants) in by_ext {
            let cards: Vec<Element<'a, Message>> = variants
                .into_iter()
                .map(|(ext_id, rel_path, name, payload)| {
                    let is_active = extension_theme.as_deref() == Some(ext_id.as_str())
                        && active_ext_theme
                            .is_some_and(|(eid, epath)| eid == ext_id && epath == rel_path);
                    extension_theme_card(
                        t,
                        ext_id.clone(),
                        rel_path.clone(),
                        name.clone(),
                        payload,
                        is_active,
                    )
                })
                .collect();
            theme_groups = theme_groups.push(
                column![
                    text(ext_name).size(TEXT_SM).color(t.on_raised.text_muted),
                    grid(cards),
                ]
                .spacing(SPACE_MD),
            );
        }
    } else {
        theme_groups = theme_groups.push(grid(built_in_cards));
    }
    let themes: Element<'a, Message> = theme_groups.into();

    let active_icons = state.extension_ui.active_icons.as_ref();
    let mut icon_groups = column![
        column![
            text("Default").size(TEXT_SM).color(t.on_raised.text_muted),
            row![
                crate::ui::components::button::button(
                    t,
                    "Built-in",
                    if active_icons.is_none() {
                        crate::ui::components::button::Variant::Secondary
                    } else {
                        crate::ui::components::button::Variant::Ghost
                    },
                    crate::ui::components::button::Size::Compact,
                )
                .on_press(Message::Settings(SettingsMsg::ExtensionIconsSelected(None))),
            ]
            .spacing(SPACE_XS),
        ]
        .spacing(SPACE_XS),
    ]
    .spacing(SPACE_MD);
    let mut icons_by_ext: std::collections::BTreeMap<
        (String, String),
        Vec<&(String, String, String, nyawit_extensions::IconPack)>,
    > = std::collections::BTreeMap::new();
    for entry in &state.extension_ui.available_icons {
        let ext_name = state
            .extension_ui
            .installed(&entry.0)
            .map_or_else(|| entry.0.clone(), |r| r.name.clone());
        icons_by_ext
            .entry((ext_name, entry.0.clone()))
            .or_default()
            .push(entry);
    }
    for ((ext_name, _ext_id), variants) in icons_by_ext {
        let buttons: Vec<Element<'a, Message>> = variants
            .into_iter()
            .map(|(ext_id, rel_path, name, _pack)| {
                let selected =
                    active_icons.is_some_and(|(eid, epath)| eid == ext_id && epath == rel_path);
                crate::ui::components::button::button(
                    t,
                    name.clone(),
                    if selected {
                        crate::ui::components::button::Variant::Secondary
                    } else {
                        crate::ui::components::button::Variant::Ghost
                    },
                    crate::ui::components::button::Size::Compact,
                )
                .on_press(Message::Settings(SettingsMsg::ExtensionIconsSelected(
                    Some((ext_id.clone(), rel_path.clone())),
                )))
                .into()
            })
            .collect();
        icon_groups = icon_groups.push(
            column![
                text(ext_name).size(TEXT_SM).color(t.on_raised.text_muted),
                row(buttons).spacing(SPACE_XS).wrap(),
            ]
            .spacing(SPACE_XS),
        );
    }
    let layouts = grid(vec![
        layout_card(
            t,
            t!("settings.appearance.layout_left_right").to_string(),
            true,
            state.horizontal_layout,
        ),
        layout_card(
            t,
            t!("settings.appearance.layout_top_bottom").to_string(),
            false,
            !state.horizontal_layout,
        ),
    ]);
    let mut page = column![section(
        t,
        t!("settings.appearance.theme").to_string(),
        theme_desc,
        themes
    ),];
    if safe_mode {
        page = page.push(Space::new().height(SPACE_MD)).push(
            text("Started with --safe-mode — extension themes and icon packs are paused for this launch.")
                .size(TEXT_SM)
                .color(t.on_raised.text_muted),
        );
    }
    if !state.extension_ui.available_icons.is_empty() {
        page = page.push(Space::new().height(SPACE_2XL)).push(section(
            t,
            "Icon Theme".to_owned(),
            "Choose built-in icons or any icon pack variant contributed by enabled extensions."
                .to_owned(),
            icon_groups,
        ));
    }
    if !state.extension_ui.available_component_styles.is_empty() {
        let active_style = state.extension_ui.active_component_style.as_ref();
        let mut style_groups = column![
            column![
                text("Default").size(TEXT_SM).color(t.on_raised.text_muted),
                row![
                    crate::ui::components::button::button(
                        t,
                        "Built-in",
                        if active_style.is_none() {
                            crate::ui::components::button::Variant::Secondary
                        } else {
                            crate::ui::components::button::Variant::Ghost
                        },
                        crate::ui::components::button::Size::Compact,
                    )
                    .on_press(Message::Settings(
                        SettingsMsg::ExtensionComponentStyleSelected(None)
                    )),
                ]
                .spacing(SPACE_XS),
            ]
            .spacing(SPACE_XS),
        ]
        .spacing(SPACE_MD);
        let mut styles_by_ext: std::collections::BTreeMap<
            (String, String),
            Vec<&(
                String,
                String,
                String,
                nyawit_extensions::ComponentStylePayload,
            )>,
        > = std::collections::BTreeMap::new();
        for entry in &state.extension_ui.available_component_styles {
            let ext_name = state
                .extension_ui
                .installed(&entry.0)
                .map_or_else(|| entry.0.clone(), |r| r.name.clone());
            styles_by_ext
                .entry((ext_name, entry.0.clone()))
                .or_default()
                .push(entry);
        }
        for ((ext_name, _ext_id), variants) in styles_by_ext {
            let buttons: Vec<Element<'a, Message>> = variants
                .into_iter()
                .map(|(ext_id, rel_path, name, _payload)| {
                    let selected =
                        active_style.is_some_and(|(eid, epath)| eid == ext_id && epath == rel_path);
                    crate::ui::components::button::button(
                        t,
                        name.clone(),
                        if selected {
                            crate::ui::components::button::Variant::Secondary
                        } else {
                            crate::ui::components::button::Variant::Ghost
                        },
                        crate::ui::components::button::Size::Compact,
                    )
                    .on_press(Message::Settings(
                        SettingsMsg::ExtensionComponentStyleSelected(Some((
                            ext_id.clone(),
                            rel_path.clone(),
                        ))),
                    ))
                    .into()
                })
                .collect();
            style_groups = style_groups.push(
                column![
                    text(ext_name).size(TEXT_SM).color(t.on_raised.text_muted),
                    row(buttons).spacing(SPACE_XS).wrap(),
                ]
                .spacing(SPACE_XS),
            );
        }
        page = page.push(Space::new().height(SPACE_2XL)).push(section(
            t,
            "Component Style".to_owned(),
            "Choose built-in widget metrics or any components.json style pack contributed by enabled extensions.".to_owned(),
            style_groups,
        ));
    }
    page.push(Space::new().height(SPACE_2XL))
        .push(section(
            t,
            t!("settings.appearance.layout").to_string(),
            t!("settings.appearance.layout_desc").to_string(),
            layouts,
        ))
        .push(Space::new().height(SPACE_2XL))
        .push(rule(t))
        .push(Space::new().height(SPACE_XL))
        .push(setting_row(
            t,
            t!("settings.appearance.zoom").to_string(),
            t!("settings.appearance.zoom_desc").to_string(),
            zoom(state, t),
        ))
        .into()
}

/// Cards in rows of [`COLUMNS`] equal columns; a short last row keeps the
/// same column widths.
fn grid<'a>(cards: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let mut rows = column![].spacing(GAP);
    let mut cards = cards.into_iter().peekable();
    while cards.peek().is_some() {
        let mut line = row![].spacing(GAP);
        let mut filled = 0;
        for card in cards.by_ref().take(COLUMNS) {
            line = line.push(container(card).width(Length::FillPortion(1)));
            filled += 1;
        }
        for _ in filled..COLUMNS {
            line = line.push(Space::new().width(Length::FillPortion(1)));
        }
        rows = rows.push(line);
    }
    rows.into()
}

/// A selectable card: a preview on top, its name and a check below.
fn card<'a>(
    t: &'static Tokens,
    preview: Element<'a, Message>,
    name: String,
    on: bool,
    message: Message,
) -> Element<'a, Message> {
    let mut label = row![
        text(name).size(TEXT_SM).color(t.text),
        Space::new().width(Length::Fill)
    ]
    .align_y(Alignment::Center);
    if on {
        label = label.push(icons::check().size(ICON_SM).color(t.accent_text));
    }
    let label = container(label)
        .height(CONTROL_LG)
        .align_y(Alignment::Center)
        .padding(Padding {
            left: SPACE_LG,
            right: SPACE_MD,
            ..Padding::ZERO
        });
    let ring = container(Space::new().width(Length::Fill).height(Length::Fill)).style(move |_| {
        container::Style {
            border: Border {
                color: if on { t.accent } else { Color::TRANSPARENT },
                width: 2.0 * HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        }
    });
    let button = iced::widget::button(column![preview, label])
        .on_press(message)
        .width(Length::Fill)
        .padding(HAIRLINE)
        .style(move |_, status| {
            use iced::widget::button::Status;
            let color = if matches!(status, Status::Hovered | Status::Pressed) {
                t.border_strong
            } else {
                t.on_raised.border
            };
            iced::widget::button::Style {
                background: None,
                text_color: t.text,
                border: Border {
                    color,
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                shadow: Shadow::default(),
                ..Default::default()
            }
        });
    stack![button, ring].into()
}

/// The preview area: the given fill, rounded only at the card's top, with
/// a hairline under it.
fn preview_frame<'a>(
    fill: Color,
    line: Color,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .height(PREVIEW_HEIGHT)
        .style(move |_| container::Style {
            background: Some(Background::Color(fill)),
            border: Border {
                color: line,
                width: 0.0,
                radius: Radius {
                    top_left: RADIUS_SM - HAIRLINE,
                    top_right: RADIUS_SM - HAIRLINE,
                    bottom_right: 0.0,
                    bottom_left: 0.0,
                },
            },
            ..Default::default()
        })
        .into()
}

fn theme_card<'a>(
    t: &'static Tokens,
    index: usize,
    name: String,
    on: bool,
) -> Element<'a, Message> {
    let p = Tokens::for_theme(index);
    let bar = |width: f32, color: Color| -> Element<'a, Message> {
        container(Space::new().width(width).height(BAR))
            .style(move |_| container::Style {
                background: Some(Background::Color(color)),
                border: Border {
                    radius: BAR_RADIUS.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
    };
    let divided = |content: Element<'a, Message>, width: f32| -> Element<'a, Message> {
        row![content, vline(p.border)]
            .width(width + HAIRLINE)
            .into()
    };
    let side = column![
        bar(18.0, p.methods.get),
        bar(14.0, p.methods.post),
        bar(20.0, p.text_subtle),
        bar(12.0, p.methods.delete)
    ]
    .spacing(SPACE_XS + 2.0)
    .padding([SPACE_MD, 5.0]);
    let url = container(row![
        Space::new().width(Length::Fill),
        container(Space::new().width(PREVIEW_SEND).height(Length::Fill)).style(move |_| {
            container::Style {
                background: Some(Background::Color(p.accent_fill)),
                ..Default::default()
            }
        })
    ])
    .height(PREVIEW_URL)
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(p.surface)),
        border: Border {
            color: p.border,
            width: HAIRLINE,
            radius: SMALL_RADIUS.into(),
        },
        ..Default::default()
    })
    .clip(true);
    let code = |key: f32, value: f32, color: Color| {
        row![bar(key, p.syntax.key), bar(value, color)].spacing(SPACE_XS)
    };
    let main = column![
        url,
        code(22.0, 30.0, p.syntax.string),
        code(16.0, 14.0, p.syntax.number),
        code(26.0, 20.0, p.syntax.literal),
    ]
    .spacing(SPACE_XS + 2.0)
    .padding(SPACE_MD)
    .width(Length::Fill);
    let preview = column![
        preview_frame(
            p.canvas,
            t.on_raised.border,
            row![
                divided(
                    Space::new().width(PREVIEW_RAIL).height(Length::Fill).into(),
                    PREVIEW_RAIL
                ),
                divided(side.width(PREVIEW_SIDEBAR).into(), PREVIEW_SIDEBAR),
                main,
            ]
        ),
        hline(t.on_raised.border),
    ];
    card(
        t,
        preview.into(),
        name,
        on,
        Message::Settings(SettingsMsg::ThemeChanged(index)),
    )
}

fn extension_theme_card<'a>(
    t: &'static Tokens,
    ext_id: String,
    rel_path: String,
    name: String,
    payload: &nyawit_extensions::ThemePayload,
    on: bool,
) -> Element<'a, Message> {
    let rgb = |role: &str, fallback: Color| -> Color {
        payload
            .color(role)
            .map_or(fallback, |(r, g, b)| Color::from_rgb8(r, g, b))
    };
    let canvas = rgb("background", t.canvas);
    let surface = rgb("surface", t.surface);
    let surface_var = rgb("surface_variant", surface);
    let primary = rgb("primary", t.accent_fill);
    let secondary = rgb("secondary", primary);
    let fg = rgb("text", t.text);
    let muted = rgb("text_muted", t.text_muted);
    let line = if payload.dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.12)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.12)
    };
    let bar = |width: f32, color: Color| -> Element<'a, Message> {
        container(Space::new().width(width).height(BAR))
            .style(move |_| container::Style {
                background: Some(Background::Color(color)),
                border: Border {
                    radius: BAR_RADIUS.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
    };
    let divided = |content: Element<'a, Message>, width: f32| -> Element<'a, Message> {
        row![content, vline(line)].width(width + HAIRLINE).into()
    };
    let side = column![
        bar(18.0, primary),
        bar(14.0, secondary),
        bar(20.0, muted),
        bar(12.0, primary),
    ]
    .spacing(SPACE_XS + 2.0)
    .padding([SPACE_MD, 5.0]);
    let url = container(row![
        Space::new().width(Length::Fill),
        container(Space::new().width(PREVIEW_SEND).height(Length::Fill)).style(move |_| {
            container::Style {
                background: Some(Background::Color(primary)),
                ..Default::default()
            }
        })
    ])
    .height(PREVIEW_URL)
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(surface)),
        border: Border {
            color: line,
            width: HAIRLINE,
            radius: SMALL_RADIUS.into(),
        },
        ..Default::default()
    })
    .clip(true);
    let main = column![
        url,
        row![bar(20.0, fg), bar(28.0, primary)].spacing(SPACE_XS),
        row![bar(14.0, muted), bar(18.0, secondary)].spacing(SPACE_XS),
        bar(26.0, surface_var),
    ]
    .spacing(SPACE_XS + 2.0)
    .padding(SPACE_MD)
    .width(Length::Fill);
    let preview = column![
        preview_frame(
            canvas,
            t.on_raised.border,
            row![
                divided(
                    Space::new().width(PREVIEW_RAIL).height(Length::Fill).into(),
                    PREVIEW_RAIL,
                ),
                divided(side.width(PREVIEW_SIDEBAR).into(), PREVIEW_SIDEBAR),
                main,
            ],
        ),
        hline(t.on_raised.border),
    ];
    card(
        t,
        preview.into(),
        name,
        on,
        Message::Settings(SettingsMsg::ExtensionThemeSelected {
            extension_id: ext_id,
            path: rel_path,
        }),
    )
}

fn layout_card<'a>(
    t: &'static Tokens,
    name: String,
    horizontal: bool,
    on: bool,
) -> Element<'a, Message> {
    let pane = || -> Element<'a, Message> {
        container(Space::new().width(Length::Fill).height(Length::Fill))
            .style(move |_| container::Style {
                background: Some(Background::Color(t.surface)),
                border: Border {
                    color: t.border_strong,
                    width: HAIRLINE,
                    radius: SMALL_RADIUS.into(),
                },
                ..Default::default()
            })
            .into()
    };
    let panes: Element<'a, Message> = if horizontal {
        row![pane(), pane()].spacing(SPACE_XS).into()
    } else {
        column![pane(), pane()].spacing(SPACE_XS).into()
    };
    let preview = column![
        preview_frame(
            t.canvas,
            t.on_raised.border,
            container(panes).padding(SPACE_MD)
        ),
        hline(t.on_raised.border),
    ];
    let message = if on {
        Message::App(AppMsg::Noop)
    } else {
        Message::Settings(SettingsMsg::LayoutDirectionToggled)
    };
    card(t, preview.into(), name, on, message)
}

fn zoom<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let open = state.chrome.open_menu == Some(MenuId::SettingsZoom);
    let label = row![
        text(zoom_label(state.ui_scale)).size(TEXT_SM).color(t.text),
        icons::chevron_down()
            .size(ICON_SM)
            .color(t.on_raised.text_muted),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    let trigger = iced::widget::button(container(label).center_y(Length::Fill))
        .on_press(Message::App(AppMsg::MenuToggled(MenuId::SettingsZoom)))
        .height(CONTROL_MD)
        .padding(Padding {
            left: SPACE_LG + HAIRLINE,
            right: SPACE_MD + HAIRLINE,
            ..Padding::ZERO
        })
        .style(move |_, status| {
            use iced::widget::button::Status;
            iced::widget::button::Style {
                background: Some(Background::Color(t.surface)),
                text_color: t.text,
                border: Border {
                    color: if open || matches!(status, Status::Hovered) {
                        t.border_strong
                    } else {
                        t.border
                    },
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            }
        });
    let panel = open.then(|| {
        let items = ZOOM_LEVELS
            .iter()
            .map(|&level| {
                Item::new(
                    zoom_label(level),
                    Message::Settings(SettingsMsg::ZoomSelected(level)),
                )
                .checked((state.ui_scale - level).abs() < f64::EPSILON)
                .into()
            })
            .collect();
        menu::panel(t, items, ZOOM_MENU_WIDTH)
    });
    menu::popover(
        trigger,
        panel,
        Align::End,
        Message::App(AppMsg::MenuDismissed),
    )
}

/// "100%".
pub fn zoom_label(scale: f64) -> String {
    format!("{:.0}%", scale * 100.0)
}

fn vline<'a>(color: Color) -> Element<'a, Message> {
    container(Space::new().width(HAIRLINE).height(Length::Fill))
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            ..Default::default()
        })
        .into()
}

fn hline<'a>(color: Color) -> Element<'a, Message> {
    container(Space::new().width(Length::Fill).height(HAIRLINE))
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            ..Default::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_levels_read_as_percentages() {
        assert_eq!(zoom_label(1.0), "100%");
        assert_eq!(zoom_label(1.25), "125%");
        assert!(
            ZOOM_LEVELS.contains(&1.0),
            "the default is one of the choices"
        );
    }
}
