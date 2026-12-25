//! Hover tooltips: a raised bubble with the label and, beside it, the
//! shortcut in muted text ("New request  Ctrl T").

use iced::widget::{container, row, text, tooltip::Position};
use iced::{Alignment, Background, Border, Element, Shadow};

use crate::ui::theme::{RADIUS_SM, SPACE_MD, SPACE_XS, TEXT_SM, TOOLTIP_DELAY, Tokens};

/// Wraps `content` in a tooltip shown below it.
pub fn tooltip<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    label: impl Into<String>,
    shortcut: Option<String>,
) -> Element<'a, M> {
    tooltip_at(t, content, label, shortcut, Position::Bottom)
}

pub fn tooltip_at<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    label: impl Into<String>,
    shortcut: Option<String>,
    position: Position,
) -> Element<'a, M> {
    let mut body = row![
        // Capped and wrapped, so a long label (a workspace name and
        // its folder path) stays inside the window instead of
        // running off its edge; snap_within_viewport only shifts a
        // bubble that fits.
        text(crate::i18n::tr_owned(&label.into()))
            .size(TEXT_SM)
            .color(t.text)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if let Some(keys) = shortcut {
        body = body.push(text(keys).size(TEXT_SM).color(t.on_raised.text_muted));
    }
    iced::widget::tooltip(
        content,
        container(body)
            .padding([0.0, SPACE_XS / 2.0])
            .max_width(360.0)
            .clip(true),
        position,
    )
    .gap(SPACE_MD - 2.0)
    .padding(SPACE_MD - 2.0)
    .delay(TOOLTIP_DELAY)
    .snap_within_viewport(true)
    .style(move |_| bubble(t))
    .into()
}

/// The floating-surface style shared by tooltips and menus.
pub fn bubble(t: &Tokens) -> container::Style {
    container::Style {
        background: Some(Background::Color(t.raised)),
        text_color: Some(t.text),
        border: Border {
            color: t.on_raised.border,
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        // No blurred shadow: the tiny-skia fallback renderer
        // draws a quad's shadow pixmap without the damage clip
        // mask, so every partial redraw darkens the panel
        // interior that was not repainted (the env-menu
        // footer and palette list turned black over time).
        // Elevation reads from the border and raised surface.
        shadow: Shadow::default(),
        ..Default::default()
    }
}
