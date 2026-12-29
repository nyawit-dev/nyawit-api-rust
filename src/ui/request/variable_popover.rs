//! Bruno's variable popover: hovering a `{{variable}}` shows its name,
//! value (masked when secret), and scope, with inline editing that
//! saves back to the layer the value came from.

use iced::widget::{Space, column, container, mouse_area, opaque, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::app::AppState;
use crate::message::{
    Message, VariableEnvironmentKind, VariableHover, VariableMsg, VariableSource,
};
use crate::ui::components::button::{Size, Variant, button_on, button_with_icon};
use crate::ui::components::{Surface, field};
use crate::ui::icons;
use crate::ui::theme::{
    MONO, RADIUS_LG, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_CAPTION, TEXT_MD, TEXT_SM,
    Tokens, UI_FONT_MEDIUM,
};
use crate::ui::widgets::overlay::escape_catcher;

/// Widget id of the popover's edit field, for focus on Edit.
pub const EDIT_INPUT_ID: &str = "variable-hover-edit";

const CARD_WIDTH: f32 = 340.0;
const CARD_ESTIMATED_HEIGHT: f32 = 196.0;

/// The popover layer over the whole window, or `None` when no variable
/// is hovered. Positioned under its span, flipped above near the
/// bottom edge, clamped inside the window.
pub fn view<'a>(state: &'a AppState, t: &'a Tokens) -> Option<Element<'a, Message>> {
    let hover = state.chrome.variable_hover.as_ref()?;
    if state.modal_open() || state.boot_loading {
        return None;
    }
    let window = state
        .chrome
        .window
        .unwrap_or(iced::Size::new(1280.0, 800.0));
    let (x, y) = card_position(hover.span, window);
    let card = escape_catcher(
        opaque(
            mouse_area(card(state, hover, t))
                .on_enter(Message::Variable(VariableMsg::CardEntered))
                .on_exit(Message::Variable(VariableMsg::CardLeft)),
        ),
        Message::Variable(VariableMsg::Close),
    );
    Some(
        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: y,
                right: 0.0,
                bottom: 0.0,
                left: x,
            })
            .into(),
    )
}

/// Top-left of the card for a span in a window of `window` size.
fn card_position(span: iced::Rectangle, window: iced::Size) -> (f32, f32) {
    let x = span
        .x
        .clamp(8.0, (window.width - CARD_WIDTH - 8.0).max(8.0));
    let below = span.y + span.height + 6.0;
    let y = if below + CARD_ESTIMATED_HEIGHT <= window.height - 8.0 {
        below
    } else {
        (span.y - CARD_ESTIMATED_HEIGHT - 6.0).max(8.0)
    };
    (x, y)
}

/// Short scope badge, as Bruno labels it.
fn badge(source: &VariableSource) -> &'static str {
    match source {
        VariableSource::Environment {
            kind: VariableEnvironmentKind::Global,
            ..
        } => "Global",
        VariableSource::Environment { .. } => "Environment",
        VariableSource::Collection { .. } => "Collection",
        VariableSource::ProcessEnv => "process.env",
        VariableSource::Dynamic => "Dynamic",
        VariableSource::Unknown => "Unknown",
    }
}

/// The exact source line under the value.
fn source_label(state: &AppState, resolved: &crate::message::ResolvedVariable) -> String {
    match &resolved.source {
        VariableSource::Environment { name, kind, .. } => match kind {
            VariableEnvironmentKind::Active => {
                crate::i18n::tr_format("Active environment · {name}", &[("name", name.clone())])
            }
            VariableEnvironmentKind::Folder => {
                crate::i18n::tr_format("Collection environment · {name}", &[("name", name.clone())])
            }
            VariableEnvironmentKind::Global => {
                crate::i18n::tr_format("Global · {name}", &[("name", name.clone())])
            }
        },
        VariableSource::Collection { name, .. } => {
            crate::i18n::tr_format("Collection · {name}", &[("name", name.clone())])
        }
        VariableSource::ProcessEnv => crate::i18n::tr("process.env · workspace .env").to_owned(),
        VariableSource::Dynamic => {
            crate::i18n::tr("Dynamic · generated when the request is sent").to_owned()
        }
        VariableSource::Unknown => crate::i18n::tr_format(
            "Unknown · will be created in {target}",
            &[("target", state.variable_create_target_name())],
        ),
    }
}

fn card<'a>(state: &'a AppState, hover: &'a VariableHover, t: &'a Tokens) -> Element<'a, Message> {
    let settings = state.variable_settings(hover.collection_id.as_deref());
    // While not editing, show the live resolution so a save (or an
    // environment switch) is reflected at once; the draft's source
    // stays the one captured when editing opened.
    let resolved = if hover.editing {
        hover.resolved.clone()
    } else {
        settings.resolve(&hover.name)
    };
    let known = !matches!(
        resolved.source,
        VariableSource::Unknown | VariableSource::Dynamic
    );
    let dynamic = matches!(resolved.source, VariableSource::Dynamic);

    let header = row![
        text(hover.name.as_str())
            .size(TEXT_MD)
            .font(UI_FONT_MEDIUM)
            .color(if known || dynamic {
                t.accent_text
            } else {
                super::variables::unresolved_color(t)
            })
            .width(Length::Fill),
        container(
            text(crate::i18n::tr(badge(&resolved.source)))
                .size(TEXT_CAPTION)
                .color(t.text_muted)
        )
        .padding([2.0, SPACE_MD])
        .style(move |_| container::Style {
            background: Some(Background::Color(t.accent_soft)),
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        }),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);

    let mut body = column![header].spacing(SPACE_MD);
    if hover.editing {
        let input = text_input(crate::i18n::tr("Value"), &hover.draft)
            .id(EDIT_INPUT_ID)
            .on_input(|value| Message::Variable(VariableMsg::DraftChanged(value)))
            .on_submit(Message::Variable(VariableMsg::Save))
            .secure(resolved.secret)
            .size(TEXT_SM)
            .font(MONO)
            .padding([SPACE_MD - 2.0, SPACE_LG])
            .width(Length::Fill)
            .style(move |_, status| field::field_on(t, status, Surface::Raised));
        body = body.push(input);
        body = body.push(
            row![
                Space::new().width(Length::Fill),
                button_on(
                    t,
                    Surface::Raised,
                    crate::i18n::tr("Cancel"),
                    Variant::Secondary,
                    Size::Compact
                )
                .on_press(Message::Variable(VariableMsg::Cancel)),
                button_on(
                    t,
                    Surface::Raised,
                    crate::i18n::tr("Save"),
                    Variant::Primary,
                    Size::Compact,
                )
                .on_press(Message::Variable(VariableMsg::Save)),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
        );
    } else if dynamic {
        body = body.push(
            text(crate::i18n::tr("Generates a random value on each request"))
                .size(TEXT_SM)
                .color(t.on_raised.text_muted),
        );
    } else {
        body = body.push(value_box(hover, &settings, t));
        let mut actions = row![Space::new().width(Length::Fill)].spacing(SPACE_MD);
        if resolved
            .value
            .as_deref()
            .is_some_and(|value| !value.is_empty())
        {
            actions = actions.push(
                button_with_icon(
                    t,
                    icons::copy(),
                    crate::i18n::tr("Copy"),
                    Variant::Ghost,
                    Size::Compact,
                )
                .on_press(Message::Variable(VariableMsg::Copy)),
            );
        }
        actions = actions.push(
            button_with_icon(
                t,
                icons::edit(),
                if known {
                    crate::i18n::tr("Edit")
                } else {
                    crate::i18n::tr("Add")
                },
                Variant::Primary,
                Size::Compact,
            )
            .on_press(Message::Variable(VariableMsg::EditOpened)),
        );
        body = body.push(actions.align_y(Alignment::Center));
    }
    body = body.push(
        text(source_label(state, &resolved))
            .size(TEXT_CAPTION)
            .color(t.on_raised.text_muted),
    );

    container(body)
        .width(CARD_WIDTH)
        .padding(SPACE_LG)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.raised)),
            text_color: Some(t.text),
            border: Border {
                color: t.on_raised.border,
                width: 1.0,
                radius: RADIUS_LG.into(),
            },
            // No blurred shadow: over the request pane it rendered as
            // an opaque black slab covering the card while editing.
            shadow: iced::Shadow::default(),
            ..Default::default()
        })
        .into()
}

/// The value as Bruno shows it: expanded, masked when secret (or when
/// expanding it would reveal a secret), with the stored text under it
/// when the two differ.
fn value_box<'a>(
    hover: &'a VariableHover,
    settings: &crate::ui::request::variables::VariableSettings,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let resolved = settings.resolve(&hover.name);
    let (shown, note) = match &resolved.value {
        None => (crate::i18n::tr("(no value yet)").to_owned(), None),
        Some(raw) if raw.is_empty() => (
            if resolved.secret {
                crate::i18n::tr("•••••••• (secret, no value yet)").to_owned()
            } else {
                crate::i18n::tr("(empty)").to_owned()
            },
            None,
        ),
        Some(raw) => match settings.expanded(&hover.name) {
            Some((_, true)) => (
                "••••••••".to_owned(),
                Some(crate::i18n::tr("secret").to_owned()),
            ),
            Some((expanded, false)) => {
                let note = (expanded != *raw)
                    .then(|| crate::i18n::tr_format("Stored: {value}", &[("value", raw.clone())]));
                (expanded, note)
            }
            None => (raw.clone(), None),
        },
    };
    let mut content = column![
        text(shown)
            .size(TEXT_SM)
            .font(MONO)
            .color(t.text)
            .width(Length::Fill)
    ]
    .spacing(SPACE_XS);
    if let Some(note) = note {
        content = content.push(
            text(note)
                .size(TEXT_CAPTION)
                .font(MONO)
                .color(t.on_raised.text_muted)
                .width(Length::Fill),
        );
    }
    container(content)
        .width(Length::Fill)
        .padding([SPACE_MD - 2.0, SPACE_LG])
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.on_raised.border,
                width: 1.0,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_stays_inside_the_window_and_flips_above() {
        let window = iced::Size::new(1280.0, 800.0);
        let span = iced::Rectangle {
            x: 400.0,
            y: 100.0,
            width: 120.0,
            height: 20.0,
        };
        assert_eq!(card_position(span, window), (400.0, 126.0));
        // Near the right edge the card slides left; near the bottom
        // it opens above the span instead of below.
        let edge = iced::Rectangle {
            x: 1200.0,
            y: 760.0,
            ..span
        };
        let (x, y) = card_position(edge, window);
        assert_eq!(x, 1280.0 - CARD_WIDTH - 8.0);
        assert!(y < edge.y, "flipped above: {y}");
        assert!(y >= 8.0);
    }
}
