//! The one inline banner style.
//!
//! Four surfaces had grown their own banner (`.bru` migration, gRPC
//! errors, the saved-to-disk response note, Git diff notes), each
//! with its own padding, border alpha and text size. They now share
//! this shell and differ only by tone: icon, accent and soft
//! background come from the theme's status colors.

use iced::widget::{container, row, text};
use iced::{Alignment, Background, Border, Element, Length};

use crate::ui::icons;
use crate::ui::theme::{HAIRLINE, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_SM, Tokens};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // tones for banners as they adopt the shell
pub enum BannerTone {
    Info,
    Success,
    Warning,
    Error,
}

impl BannerTone {
    fn colors(self, t: &Tokens) -> (iced::Color, iced::Color) {
        match self {
            BannerTone::Info => (t.accent_text, t.accent_soft),
            BannerTone::Success => (
                t.status.success,
                iced::Color {
                    a: 0.14,
                    ..t.status.success
                },
            ),
            BannerTone::Warning => (
                t.status.warning,
                iced::Color {
                    a: 0.14,
                    ..t.status.warning
                },
            ),
            BannerTone::Error => (t.error_fill, t.error_soft),
        }
    }
}

/// A full-width banner: tone icon, message (fills), then any actions.
pub fn banner<'a, M: 'a>(
    t: &'static Tokens,
    tone: BannerTone,
    message: impl Into<String>,
    actions: Vec<Element<'a, M>>,
) -> Element<'a, M> {
    let (accent, bg) = tone.colors(t);
    let icon = match tone {
        BannerTone::Info => icons::info(),
        BannerTone::Success => icons::check(),
        BannerTone::Warning | BannerTone::Error => icons::alert_triangle(),
    };
    let mut bar = row![
        icon.size(13.0).color(accent),
        text(message.into())
            .size(TEXT_SM)
            .color(t.text)
            .width(Length::Fill),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    for action in actions {
        bar = bar.push(action);
    }
    container(bar)
        .width(Length::Fill)
        .padding([SPACE_XS + 2.0, SPACE_LG])
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: iced::Color { a: 0.38, ..accent },
                width: HAIRLINE,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .into()
}

/// The same shell around arbitrary content (multi-line notes), for
/// banners whose body is more than one line of text.
#[allow(dead_code)] // shell for multi-line banners as they adopt it
pub fn banner_content<'a, M: 'a>(
    t: &'static Tokens,
    tone: BannerTone,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let (accent, bg) = tone.colors(t);
    container(content)
        .width(Length::Fill)
        .padding([SPACE_XS + 2.0, SPACE_LG])
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: iced::Color { a: 0.38, ..accent },
                width: HAIRLINE,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .into()
}
