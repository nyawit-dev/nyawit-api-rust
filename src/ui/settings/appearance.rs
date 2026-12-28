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

/// General appearance settings (layout direction and UI zoom).
/// Color themes, icon packs, and component styles each have their own
/// dedicated Settings page (`Themes`, `Icons`, `Styles`).
pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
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
    column![
        section(
            t,
            t!("settings.appearance.layout").to_string(),
            t!("settings.appearance.layout_desc").to_string(),
            layouts,
        ),
        Space::new().height(SPACE_2XL),
        rule(t),
        Space::new().height(SPACE_XL),
        setting_row(
            t,
            t!("settings.appearance.zoom").to_string(),
            t!("settings.appearance.zoom_desc").to_string(),
            zoom(state, t),
        ),
    ]
    .into()
}

/// Dedicated `Settings → Themes` page with built-in and extension color theme
/// mini-window preview cards.
pub fn themes_view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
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
    let mut page = column![section(
        t,
        t!("settings.appearance.theme").to_string(),
        theme_desc,
        theme_groups,
    )];
    if safe_mode {
        page = page.push(Space::new().height(SPACE_MD)).push(
            text("Started with --safe-mode — extension themes are paused for this launch.")
                .size(TEXT_SM)
                .color(t.on_raised.text_muted),
        );
    }
    page.push(Space::new().height(SPACE_2XL)).into()
}

/// Dedicated `Settings → Icons` page with side-by-side mini SVG icon-grid
/// preview cards for built-in Lucide icons and every extension icon pack variant.
pub fn icons_view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let active_icons = state.extension_ui.active_icons.as_ref();
    let safe_mode = state.extension_ui.installed.safe_mode();
    let default_cards = vec![builtin_icon_card(t, active_icons.is_none())];
    let mut icon_groups = column![
        column![
            text("Default").size(TEXT_SM).color(t.on_raised.text_muted),
            grid(default_cards),
        ]
        .spacing(SPACE_MD),
    ]
    .spacing(SPACE_XL);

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
        let cards: Vec<Element<'a, Message>> = variants
            .into_iter()
            .map(|(ext_id, rel_path, name, pack)| {
                let selected =
                    active_icons.is_some_and(|(eid, epath)| eid == ext_id && epath == rel_path);
                extension_icon_card(
                    t,
                    ext_id.clone(),
                    rel_path.clone(),
                    name.clone(),
                    pack,
                    selected,
                )
            })
            .collect();
        icon_groups = icon_groups.push(
            column![
                text(ext_name).size(TEXT_SM).color(t.on_raised.text_muted),
                grid(cards),
            ]
            .spacing(SPACE_MD),
        );
    }

    let all_names = [
        "folder", "file", "send", "key", "globe", "leaf", "plus", "search", "settings", "trash",
        "edit", "check",
    ];
    let chips: Vec<Element<'a, Message>> = all_names
        .into_iter()
        .map(|name| {
            let icon_el: Element<'a, Message> = match name {
                "folder" => icons::folder_element(crate::ui::theme::ICON_MD, t.text),
                "file" => icons::file_element(crate::ui::theme::ICON_MD, t.text),
                "send" => icons::send_element(crate::ui::theme::ICON_MD, t.text),
                "key" => icons::key_element(crate::ui::theme::ICON_MD, t.text),
                "globe" => icons::globe_element(crate::ui::theme::ICON_MD, t.text),
                "leaf" => icons::leaf_element(crate::ui::theme::ICON_MD, t.text),
                "plus" => icons::plus_element(crate::ui::theme::ICON_MD, t.text),
                "search" => icons::search_element(crate::ui::theme::ICON_MD, t.text),
                "settings" => icons::settings_element(crate::ui::theme::ICON_MD, t.text),
                "trash" => icons::trash_element(crate::ui::theme::ICON_MD, t.text),
                "edit" => icons::edit_element(crate::ui::theme::ICON_MD, t.text),
                _ => icons::check_element(crate::ui::theme::ICON_MD, t.text),
            };
            container(
                row![icon_el, text(name).size(TEXT_SM).color(t.on_raised.text_muted)]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center),
            )
            .padding([5, 10])
            .style(move |_| container::Style {
                background: Some(Background::Color(t.on_raised.hover)),
                border: Border {
                    radius: RADIUS_SM.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
        })
        .collect();

    let mut page = column![
        section(
            t,
            "Icon Theme".to_owned(),
            "Compare built-in icons and every icon pack variant contributed by enabled extensions."
                .to_owned(),
            icon_groups,
        ),
        Space::new().height(SPACE_2XL),
        rule(t),
        Space::new().height(SPACE_XL),
        section(
            t,
            "Active Icon Preview".to_owned(),
            "Live preview of the icons currently rendered across Nyawit.".to_owned(),
            row(chips).spacing(SPACE_XS).wrap(),
        ),
    ];
    if safe_mode {
        page = page.push(Space::new().height(SPACE_MD)).push(
            text("Started with --safe-mode — extension icon packs are paused for this launch.")
                .size(TEXT_SM)
                .color(t.on_raised.text_muted),
        );
    }
    page.push(Space::new().height(SPACE_2XL)).into()
}

/// Dedicated `Settings → Styles` page with miniature widget preview cards for
/// built-in metrics and every `components.json` style pack variant.
pub fn styles_view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let active_style = state.extension_ui.active_component_style.as_ref();
    let default_cards = vec![component_style_card(
        t,
        "Built-in".to_owned(),
        None,
        active_style.is_none(),
        Message::Settings(SettingsMsg::ExtensionComponentStyleSelected(None)),
    )];
    let mut style_groups = column![
        column![
            text("Default").size(TEXT_SM).color(t.on_raised.text_muted),
            grid(default_cards),
        ]
        .spacing(SPACE_MD),
    ]
    .spacing(SPACE_XL);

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
        let cards: Vec<Element<'a, Message>> = variants
            .into_iter()
            .map(|(ext_id, rel_path, name, payload)| {
                let selected =
                    active_style.is_some_and(|(eid, epath)| eid == ext_id && epath == rel_path);
                component_style_card(
                    t,
                    name.clone(),
                    Some(payload),
                    selected,
                    Message::Settings(SettingsMsg::ExtensionComponentStyleSelected(Some((
                        ext_id.clone(),
                        rel_path.clone(),
                    )))),
                )
            })
            .collect();
        style_groups = style_groups.push(
            column![
                text(ext_name).size(TEXT_SM).color(t.on_raised.text_muted),
                grid(cards),
            ]
            .spacing(SPACE_MD),
        );
    }
    let body = if state.extension_ui.available_component_styles.is_empty() {
        column![
            style_groups,
            text("Enable a component style pack extension (such as Component Style Pack) to compare extra presets here.")
                .size(TEXT_SM)
                .color(t.on_raised.text_muted),
        ]
        .spacing(SPACE_LG)
    } else {
        style_groups
    };
    column![
        section(
            t,
            "Component Style".to_owned(),
            "Choose built-in widget metrics or any components.json style pack contributed by enabled extensions."
                .to_owned(),
            body,
        ),
        Space::new().height(SPACE_2XL),
    ]
    .into()
}

fn builtin_icon_card<'a>(t: &'static Tokens, on: bool) -> Element<'a, Message> {
    let icon_color = t.text;
    let preview = column![
        preview_frame(
            t.canvas,
            t.on_raised.border,
            container(
                column![
                    row![
                        icons::folder().size(15.0).color(icon_color),
                        icons::example().size(15.0).color(icon_color),
                        icons::send().size(15.0).color(t.accent_text),
                    ]
                    .spacing(14.0)
                    .align_y(Alignment::Center),
                    row![
                        icons::search().size(15.0).color(icon_color),
                        icons::settings().size(15.0).color(icon_color),
                        icons::environments().size(15.0).color(icon_color),
                    ]
                    .spacing(14.0)
                    .align_y(Alignment::Center),
                ]
                .spacing(10.0)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
        ),
        hline(t.on_raised.border),
    ];
    card(
        t,
        preview.into(),
        "Built-in".to_owned(),
        on,
        Message::Settings(SettingsMsg::ExtensionIconsSelected(None)),
    )
}

fn extension_icon_card<'a>(
    t: &'static Tokens,
    extension_id: String,
    rel_path: String,
    name: String,
    pack: &nyawit_extensions::IconPack,
    on: bool,
) -> Element<'a, Message> {
    let slot = |icon_name: &str, color: Color| -> Element<'a, Message> {
        icons::pack_icon(pack, icon_name, 15.0, color)
            .unwrap_or_else(|| Space::new().width(15.0).height(15.0).into())
    };
    let preview = column![
        preview_frame(
            t.canvas,
            t.on_raised.border,
            container(
                column![
                    row![
                        slot("folder", t.text),
                        slot("file", t.text),
                        slot("send", t.accent_text),
                    ]
                    .spacing(14.0)
                    .align_y(Alignment::Center),
                    row![
                        slot("search", t.text),
                        slot("settings", t.text),
                        slot("leaf", t.text),
                    ]
                    .spacing(14.0)
                    .align_y(Alignment::Center),
                ]
                .spacing(10.0)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
        ),
        hline(t.on_raised.border),
    ];
    card(
        t,
        preview.into(),
        name,
        on,
        Message::Settings(SettingsMsg::ExtensionIconsSelected(Some((
            extension_id,
            rel_path,
        )))),
    )
}

fn component_style_card<'a>(
    t: &'static Tokens,
    name: String,
    payload: Option<&nyawit_extensions::ComponentStylePayload>,
    on: bool,
    message: Message,
) -> Element<'a, Message> {
    let parse_role = |key: &str, fallback: Color| -> Color {
        payload
            .and_then(|p| p.colors.get(key))
            .and_then(|hex| nyawit_extensions::parse_hex_color(hex))
            .map_or(fallback, |(r, g, b)| Color::from_rgb8(r, g, b))
    };
    let card_r = payload.and_then(|p| p.card_radius).unwrap_or(6.0).clamp(0.0, 14.0);
    let input_r = payload.and_then(|p| p.input_radius).unwrap_or(4.0).clamp(0.0, 12.0);
    let btn_r = payload.and_then(|p| p.button_radius).unwrap_or(4.0).clamp(0.0, 14.0);
    let badge_r = payload.and_then(|p| p.badge_radius).unwrap_or(4.0).clamp(0.0, 12.0);
    let border_w = payload.and_then(|p| p.border_width).unwrap_or(1.0).clamp(0.5, 2.5);
    let card_bg = parse_role("card_bg", t.raised);
    let input_bg = parse_role("input_bg", t.canvas);
    let btn_bg = parse_role("button_bg", t.accent_fill);
    let badge_bg = parse_role("badge_bg", t.accent_soft);
    let border_c = parse_role("border_color", t.border_strong);

    let mini = container(
        column![
            row![
                container(Space::new().width(28.0).height(6.0)).style(move |_| container::Style {
                    background: Some(Background::Color(badge_bg)),
                    border: Border {
                        radius: badge_r.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                Space::new().width(Length::Fill),
                container(Space::new().width(18.0).height(6.0)).style(move |_| container::Style {
                    background: Some(Background::Color(t.border_strong)),
                    border: Border {
                        radius: 2.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            ]
            .align_y(Alignment::Center),
            row![
                container(Space::new().width(Length::Fill).height(16.0))
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(input_bg)),
                        border: Border {
                            color: border_c,
                            width: border_w,
                            radius: input_r.into(),
                        },
                        ..Default::default()
                    }),
                container(Space::new().width(24.0).height(16.0)).style(move |_| container::Style {
                    background: Some(Background::Color(btn_bg)),
                    border: Border {
                        radius: btn_r.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center),
        ]
        .spacing(7.0),
    )
    .width(Length::Fill)
    .padding(8.0)
    .style(move |_| container::Style {
        background: Some(Background::Color(card_bg)),
        border: Border {
            color: border_c,
            width: border_w,
            radius: card_r.into(),
        },
        ..Default::default()
    });

    let preview = column![
        preview_frame(
            t.canvas,
            t.on_raised.border,
            container(mini)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding([0.0, 12.0])
                .align_y(Alignment::Center),
        ),
        hline(t.on_raised.border),
    ];
    card(t, preview.into(), name, on, message)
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
        label = label.push(crate::ui::icons::check_element(ICON_SM, t.accent_text));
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
