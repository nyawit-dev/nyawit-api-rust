//! A bordered `surface` card (the error card, the start card).

use iced::widget::container;
use iced::{Background, Border, Element};

use crate::ui::theme::{RADIUS_LG, SPACE_2XL, Tokens};

pub fn card<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
) -> container::Container<'a, M> {
    let scale = crate::ui::components::style_override::active()
        .padding_scale
        .unwrap_or(1.0);
    container(content)
        .padding(SPACE_2XL * scale)
        .style(move |_| style(t))
}

pub fn style(t: &Tokens) -> container::Style {
    let overrides = crate::ui::components::style_override::active();
    container::Style {
        background: Some(Background::Color(overrides.card_bg.unwrap_or(t.surface))),
        text_color: Some(t.text),
        border: Border {
            color: overrides.border_color.unwrap_or(t.border),
            width: overrides.border_width.unwrap_or(1.0),
            radius: overrides.card_radius.unwrap_or(RADIUS_LG).into(),
        },
        ..Default::default()
    }
}
