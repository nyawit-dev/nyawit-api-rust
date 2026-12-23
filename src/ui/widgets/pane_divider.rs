//! A visible horizontal divider between two stacked panes (the GraphQL
//! Query over Variables): a hairline with a grip in the middle that is
//! also the resize handle. Dragging it publishes the top pane's new
//! height in px; the caller clamps and remembers it.

use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, mouse, renderer};
use iced::{Background, Border, Color, Element, Event, Length, Rectangle, Size};

use crate::ui::theme::{HAIRLINE, TAB_INDICATOR, Tokens};

/// Total height of the divider strip; the hairline sits in its middle.
const STRIP: f32 = 9.0;
/// How far from the strip, either side, a press still grabs it.
const GRAB: f32 = 3.0;

/// `top_height` is the top pane's current height; `on_resize` receives
/// the new value of the same measure while dragging.
pub fn pane_divider<'a, M: Clone + 'a>(
    t: &'a Tokens,
    top_height: f32,
    on_resize: fn(f32) -> M,
) -> Element<'a, M> {
    Element::new(PaneDivider {
        tokens: t,
        top_height,
        on_resize,
    })
}

struct PaneDivider<'a, M> {
    tokens: &'a Tokens,
    top_height: f32,
    on_resize: fn(f32) -> M,
}

#[derive(Default)]
struct State {
    drag_from: Option<(f32, f32)>,
    hovered: bool,
}

fn grab_zone(bounds: Rectangle) -> Rectangle {
    Rectangle {
        y: bounds.y - GRAB,
        height: bounds.height + 2.0 * GRAB,
        ..bounds
    }
}

impl<M: Clone, Theme, Renderer: renderer::Renderer> Widget<M, Theme, Renderer>
    for PaneDivider<'_, M>
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(STRIP))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fixed(STRIP))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let b = layout.bounds();
        let active = state.hovered || state.drag_from.is_some();
        let (line, color) = if active {
            (
                Rectangle {
                    y: b.y + (STRIP - TAB_INDICATOR) / 2.0,
                    height: TAB_INDICATOR,
                    ..b
                },
                Color {
                    a: 0.6,
                    ..self.tokens.accent
                },
            )
        } else {
            (
                Rectangle {
                    y: b.y + (STRIP - HAIRLINE) / 2.0,
                    height: HAIRLINE,
                    ..b
                },
                self.tokens.border,
            )
        };
        renderer.fill_quad(
            renderer::Quad {
                bounds: line,
                ..Default::default()
            },
            Background::Color(color),
        );
        // Grip: a short rounded bar in the middle, so the divider reads
        // as draggable even at rest.
        let grip_color = if active {
            self.tokens.accent
        } else {
            self.tokens.text_subtle
        };
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: b.x + (b.width - 36.0) / 2.0,
                    y: b.y + (STRIP - 3.0) / 2.0,
                    width: 36.0,
                    height: 3.0,
                },
                border: Border {
                    radius: 1.5.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            Background::Color(grip_color),
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        if state.drag_from.is_some() || cursor.is_over(grab_zone(layout.bounds())) {
            mouse::Interaction::ResizingRow
        } else {
            mouse::Interaction::None
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let zone = grab_zone(layout.bounds());
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if cursor.is_over(zone) =>
            {
                if let Some(at) = cursor.position() {
                    state.drag_from = Some((self.top_height, at.y));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some((start_height, start_y)) = state.drag_from {
                    let height = start_height + (position.y - start_y);
                    if (height - self.top_height).abs() >= 1.0 {
                        self.top_height = height;
                        shell.publish((self.on_resize)(height));
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.drag_from.is_some() =>
            {
                state.drag_from = None;
                shell.request_redraw();
            }
            _ => {}
        }
        let hovered = cursor.is_over(zone);
        if hovered != state.hovered {
            state.hovered = hovered;
            shell.request_redraw();
        }
    }
}
