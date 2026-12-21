//! The bottom Git tool window's top edge: a 1 px hairline that is also
//! the resize handle, mirroring the sidebar's splitter. Presses within
//! `GRAB` px of it start a drag; dragging up grows the window, and the
//! new height is the height at drag start minus the cursor's travel.

use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, mouse, renderer};
use iced::{Background, Color, Element, Event, Length, Rectangle, Size};

use crate::ui::theme::{HAIRLINE, TAB_INDICATOR, Tokens};

/// How far from the hairline, either side, a press still grabs it.
const GRAB: f32 = 3.0;

/// `height` is the tool window's current height; `on_resize` receives
/// the new value of the same measure.
pub fn bottom_splitter<'a, M: Clone + 'a>(
    t: &'a Tokens,
    height: f32,
    on_resize: fn(f32) -> M,
) -> Element<'a, M> {
    Element::new(BottomSplitter {
        tokens: t,
        height,
        on_resize,
    })
}

struct BottomSplitter<'a, M> {
    tokens: &'a Tokens,
    height: f32,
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
    for BottomSplitter<'_, M>
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(HAIRLINE))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fixed(HAIRLINE))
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
        let (bounds, color) = if state.hovered || state.drag_from.is_some() {
            let y = (b.y - (TAB_INDICATOR - HAIRLINE) / 2.0).round();
            (
                Rectangle {
                    y,
                    height: TAB_INDICATOR,
                    ..b
                },
                Color {
                    a: 0.6,
                    ..self.tokens.accent
                },
            )
        } else {
            (b, self.tokens.border)
        };
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                ..Default::default()
            },
            Background::Color(color),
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
                    state.drag_from = Some((self.height, at.y));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some((start_height, start_y)) = state.drag_from {
                    // The window hangs from its top edge: dragging up
                    // (a smaller y) makes it taller.
                    let height = start_height - (position.y - start_y);
                    if (height - self.height).abs() >= 1.0 {
                        self.height = height;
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
