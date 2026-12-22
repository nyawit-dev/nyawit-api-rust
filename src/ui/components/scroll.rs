//! The one scrollable look: no permanent bar and no reserved gutter. A thin
//! scroller floats over the content's edge while the pointer is over the
//! area, so the content keeps its full width.
//!
//! iced gives a style no clock, so the scroller appears and hides with the
//! hover instead of fading.

use iced::widget::container;
use iced::widget::scrollable::{
    self, AutoScroll, Direction, Rail, Scrollable, Scrollbar, Scroller, Status,
};
use iced::{Background, Border, Color, Element, Padding, Shadow, Theme};

use crate::ui::theme::Tokens;

/// Width of the scroller, and of the strip it captures the pointer in.
pub const SCROLLER_WIDTH: f32 = 4.0;
/// Gap between the scroller and the scrollable's edge.
const INSET: f32 = 2.0;
/// Opacity of the scroller while the pointer is over the area.
const AREA_HOVER_ALPHA: f32 = 0.6;

pub fn vertical<'a, M: 'a>(t: &'a Tokens, content: impl Into<Element<'a, M>>) -> Scrollable<'a, M> {
    styled(t, content, Direction::Vertical(bar()))
}

/// Like [`vertical`], but the scroller stays visible at rest. For pages
/// whose content continues below the fold with nothing else hinting at
/// it — the Settings dialog hid its bar entirely, so the collection
/// list under AI / MCP looked like it did not exist.
///
/// A bar that is always drawn must not float over the content: the
/// content keeps a right gutter the bar sits in, so switches and text
/// at the right edge are never covered by it.
pub fn visible<'a, M: 'a>(t: &'a Tokens, content: impl Into<Element<'a, M>>) -> Scrollable<'a, M> {
    let content = container(content).padding(Padding {
        right: GUTTER,
        ..Padding::ZERO
    });
    Scrollable::with_direction(content, Direction::Vertical(bar()))
        .style(move |_: &Theme, status| style_with_rest(t, status, REST_ALPHA))
}

/// Right gutter [`visible`] reserves for its bar: the scroller, its
/// inset, and clear space between the bar and the content.
const GUTTER: f32 = SCROLLER_WIDTH + INSET + 6.0;

/// Opacity of the scroller at rest for [`visible`].
const REST_ALPHA: f32 = 0.45;

/// Scrolls with the wheel and trackpad but never draws a bar, not even on
/// hover, and reserves no gutter.
pub fn hidden<'a, M: 'a>(t: &'a Tokens, content: impl Into<Element<'a, M>>) -> Scrollable<'a, M> {
    let none = Scrollbar::new().width(0.0).scroller_width(0.0).margin(0.0);
    styled(t, content, Direction::Vertical(none))
}

pub fn both<'a, M: 'a>(t: &'a Tokens, content: impl Into<Element<'a, M>>) -> Scrollable<'a, M> {
    styled(
        t,
        content,
        Direction::Both {
            vertical: bar(),
            horizontal: bar(),
        },
    )
}

fn styled<'a, M: 'a>(
    t: &'a Tokens,
    content: impl Into<Element<'a, M>>,
    direction: Direction,
) -> Scrollable<'a, M> {
    Scrollable::with_direction(content, direction).style(move |_: &Theme, status| style(t, status))
}

fn bar() -> Scrollbar {
    Scrollbar::new()
        .width(SCROLLER_WIDTH)
        .scroller_width(SCROLLER_WIDTH)
        .margin(INSET)
}

/// Invisible at rest, muted over the area, full strength on the scroller
/// itself and while dragging it.
pub fn style(t: &Tokens, status: Status) -> scrollable::Style {
    style_with_rest(t, status, 0.0)
}

fn style_with_rest(t: &Tokens, status: Status, rest: f32) -> scrollable::Style {
    let (vertical, horizontal) = match status {
        Status::Active { .. } => (rest, rest),
        Status::Hovered {
            is_vertical_scrollbar_hovered,
            is_horizontal_scrollbar_hovered,
            ..
        } => (
            alpha(is_vertical_scrollbar_hovered),
            alpha(is_horizontal_scrollbar_hovered),
        ),
        Status::Dragged {
            is_vertical_scrollbar_dragged,
            is_horizontal_scrollbar_dragged,
            ..
        } => (
            alpha(is_vertical_scrollbar_dragged),
            alpha(is_horizontal_scrollbar_dragged),
        ),
    };
    scrollable::Style {
        container: iced::widget::container::Style::default(),
        vertical_rail: rail(t.border_strong.scale_alpha(vertical)),
        horizontal_rail: rail(t.border_strong.scale_alpha(horizontal)),
        gap: None,
        auto_scroll: AutoScroll {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            shadow: Shadow::default(),
            icon: Color::TRANSPARENT,
        },
    }
}

fn alpha(engaged: bool) -> f32 {
    if engaged { 1.0 } else { AREA_HOVER_ALPHA }
}

fn rail(scroller: Color) -> Rail {
    Rail {
        background: None,
        border: Border::default(),
        scroller: Scroller {
            background: Background::Color(scroller),
            border: Border {
                radius: (SCROLLER_WIDTH / 2.0).into(),
                ..Border::default()
            },
        },
    }
}
