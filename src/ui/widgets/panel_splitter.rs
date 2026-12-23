//! The request/response splitter: an overlay across the whole pane area
//! that takes no layout space. The hairline itself is part of the layout;
//! this grabs presses within `GRAB` px of it, shows the resize cursor,
//! draws an accent line while hovered or dragged, and reports the request
//! pane's new size in px.

use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, mouse, renderer};
use iced::{Background, Border, Color, Element, Event, Length, Point, Rectangle, Size};

use crate::ui::theme::{HAIRLINE, MIN_REQUEST_PANE, MIN_RESPONSE_PANE, TAB_INDICATOR, Tokens};

/// How far from the hairline, either side, a press still grabs it.
const GRAB: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    /// Request on the left, response on the right.
    SideBySide,
    /// Request above, response below.
    Stacked,
}

impl Orientation {
    /// `(request, response)` minimum extents along this split's axis.
    fn minima(self) -> (f32, f32) {
        match self {
            Orientation::SideBySide => (MIN_REQUEST_PANE.width, MIN_RESPONSE_PANE.width),
            Orientation::Stacked => (MIN_REQUEST_PANE.height, MIN_RESPONSE_PANE.height),
        }
    }
}

/// The request pane's extent along the split, including its hairline:
/// the saved size (or `default`), clamped against the area it is laid
/// out in *now* so both panes stay readable. A saved size from an
/// older, narrower split (or an extreme legacy ratio) can therefore
/// never squeeze the request pane until its URL is cut off, nor grow
/// it until the response is. When `total` cannot hold both minima —
/// a narrow window — the minima shrink in proportion instead of
/// overflowing the area.
pub fn pane_extent(saved: Option<f32>, default: f32, total: f32, orientation: Orientation) -> f32 {
    let (min_request, min_response) = orientation.minima();
    let total = total.max(0.0);
    let scale = (total / (min_request + min_response)).min(1.0);
    let lo = min_request * scale;
    // `max(lo)`: at exactly the scaled fit, float rounding can put
    // `hi` a hair under `lo`, which `clamp` would panic on.
    let hi = (total - min_response * scale).max(lo);
    saved
        .filter(|px| px.is_finite())
        .unwrap_or(default)
        .clamp(lo, hi)
}

pub fn panel_splitter<'a, M: Clone + 'a>(
    t: &'a Tokens,
    extent: f32,
    orientation: Orientation,
    on_resize: fn(f32) -> M,
) -> Element<'a, M> {
    Element::new(PanelSplitter {
        tokens: t,
        extent,
        orientation,
        on_resize,
        collapse: None,
    })
}

/// Collapse controls for the request/response divider: a button on
/// each side of the line folds that pane fully away (or brings it
/// back), and dragging the line hard to an edge collapses that pane.
pub struct Collapse<M> {
    pub request_collapsed: bool,
    pub response_collapsed: bool,
    pub on_toggle_request: fn() -> M,
    pub on_toggle_response: fn() -> M,
    /// `true` = collapse the request pane, `false` = the response.
    pub on_collapse: fn(bool) -> M,
}

pub fn panel_splitter_collapsible<'a, M: Clone + 'a>(
    t: &'a Tokens,
    extent: f32,
    orientation: Orientation,
    on_resize: fn(f32) -> M,
    collapse: Collapse<M>,
) -> Element<'a, M> {
    Element::new(PanelSplitter {
        tokens: t,
        extent,
        orientation,
        on_resize,
        collapse: Some(collapse),
    })
}

/// Dragging within this many px of an edge collapses that pane.
const COLLAPSE_EDGE: f32 = 48.0;

struct PanelSplitter<'a, M> {
    tokens: &'a Tokens,
    extent: f32,
    orientation: Orientation,
    on_resize: fn(f32) -> M,
    collapse: Option<Collapse<M>>,
}

#[derive(Default)]
struct State {
    dragging: bool,
    hovered: bool,
    /// A collapse button pressed, awaiting release inside it.
    pressed_button: Option<bool>,
}

impl<M> PanelSplitter<'_, M> {
    /// Distance of `point` from the area's origin along the split.
    fn along(&self, area: Rectangle, point: Point) -> f32 {
        match self.orientation {
            Orientation::SideBySide => point.x - area.x,
            Orientation::Stacked => point.y - area.y,
        }
    }

    fn total(&self, area: Rectangle) -> f32 {
        match self.orientation {
            Orientation::SideBySide => area.width,
            Orientation::Stacked => area.height,
        }
    }

    fn near_line(&self, area: Rectangle, cursor: mouse::Cursor) -> bool {
        cursor.position_over(area).is_some_and(|p| {
            let line = self.extent - HAIRLINE;
            (self.along(area, p) - line).abs() <= GRAB
        })
    }

    /// The collapse button zones, keyed by the pane they toggle:
    /// `(toggle_request, toggle_response)`. Both open: one button on
    /// each side folds that side away. One collapsed: a single reopen
    /// button sits on the open pane's side of the edge line.
    fn button_zones(&self, area: Rectangle) -> (Option<Rectangle>, Option<Rectangle>) {
        let Some(collapse) = &self.collapse else {
            return (None, None);
        };
        let line = self.extent - HAIRLINE;
        let (along_size, across_size) = (20.0, 36.0);
        let zone = |along_center: f32| match self.orientation {
            Orientation::SideBySide => Rectangle {
                x: area.x + along_center - along_size / 2.0,
                y: area.y + (area.height - across_size) / 2.0,
                width: along_size,
                height: across_size,
            },
            Orientation::Stacked => Rectangle {
                x: area.x + (area.width - across_size) / 2.0,
                y: area.y + along_center - along_size / 2.0,
                width: across_size,
                height: along_size,
            },
        };
        let request = if collapse.request_collapsed {
            Some(zone(line + 13.0))
        } else if collapse.response_collapsed {
            None
        } else {
            Some(zone(line - 13.0))
        };
        let response = if collapse.response_collapsed {
            Some(zone(line - 13.0))
        } else if collapse.request_collapsed {
            None
        } else {
            Some(zone(line + 13.0))
        };
        (request, response)
    }

    /// Which pane's toggle the cursor is over: `true` = request.
    fn button_at(&self, area: Rectangle, cursor: mouse::Cursor) -> Option<bool> {
        let position = cursor.position_over(area)?;
        let (request, response) = self.button_zones(area);
        if request.is_some_and(|zone| zone.contains(position)) {
            Some(true)
        } else if response.is_some_and(|zone| zone.contains(position)) {
            Some(false)
        } else {
            None
        }
    }

    /// The collapse buttons on the divider: a small raised tab with a
    /// chevron pointing the way the pane will fold (or unfold).
    fn draw_buttons(&self, renderer: &mut impl renderer::Renderer, area: Rectangle) {
        let Some(collapse) = &self.collapse else {
            return;
        };
        let (request, response) = self.button_zones(area);
        // Chevron direction along the split: -1 = toward the request
        // edge, +1 = toward the response edge.
        let buttons = [
            (
                request,
                if collapse.request_collapsed {
                    1.0
                } else {
                    -1.0
                },
            ),
            (
                response,
                if collapse.response_collapsed {
                    -1.0
                } else {
                    1.0
                },
            ),
        ];
        for (zone, direction) in buttons {
            let Some(zone) = zone else { continue };
            renderer.fill_quad(
                renderer::Quad {
                    bounds: zone,
                    border: Border {
                        color: self.tokens.border,
                        width: 1.0,
                        radius: 5.0.into(),
                    },
                    ..Default::default()
                },
                Background::Color(self.tokens.raised),
            );
            // Chevron from two short bars meeting at the point.
            let (cx, cy) = (zone.x + zone.width / 2.0, zone.y + zone.height / 2.0);
            for side in [-1.0_f32, 1.0] {
                let bounds = match self.orientation {
                    Orientation::SideBySide => Rectangle {
                        x: cx + direction * 1.5 - 1.0,
                        y: cy + side * 3.5 - 1.0,
                        width: 2.0,
                        height: 5.0,
                    },
                    Orientation::Stacked => Rectangle {
                        x: cx + side * 3.5 - 1.0,
                        y: cy + direction * 1.5 - 1.0,
                        width: 5.0,
                        height: 2.0,
                    },
                };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds,
                        border: Border {
                            radius: 1.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    Background::Color(self.tokens.text_muted),
                );
            }
        }
    }

    /// The accent line drawn over the hairline while active.
    fn indicator(&self, area: Rectangle) -> Rectangle {
        let start = self.extent - HAIRLINE - (TAB_INDICATOR - HAIRLINE) / 2.0;
        match self.orientation {
            Orientation::SideBySide => Rectangle {
                x: (area.x + start).round(),
                width: TAB_INDICATOR,
                ..area
            },
            Orientation::Stacked => Rectangle {
                y: (area.y + start).round(),
                height: TAB_INDICATOR,
                ..area
            },
        }
    }
}

impl<M: Clone, Theme, Renderer: renderer::Renderer> Widget<M, Theme, Renderer>
    for PanelSplitter<'_, M>
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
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
        self.draw_buttons(renderer, layout.bounds());
        if !(state.hovered || state.dragging) {
            return;
        }
        let alpha = if state.dragging { 0.9 } else { 0.6 };
        renderer.fill_quad(
            renderer::Quad {
                bounds: self.indicator(layout.bounds()),
                ..Default::default()
            },
            Background::Color(Color {
                a: alpha,
                ..self.tokens.accent
            }),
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
        if self.button_at(layout.bounds(), cursor).is_some() {
            return mouse::Interaction::Pointer;
        }
        if !(state.dragging || self.near_line(layout.bounds(), cursor)) {
            return mouse::Interaction::None;
        }
        match self.orientation {
            Orientation::SideBySide => mouse::Interaction::ResizingColumn,
            Orientation::Stacked => mouse::Interaction::ResizingRow,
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
        let area = layout.bounds();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(button) = self.button_at(area, cursor) {
                    state.pressed_button = Some(button);
                    shell.capture_event();
                } else if self.near_line(area, cursor) {
                    state.dragging = true;
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if state.dragging => {
                let along = self.along(area, *position);
                if let Some(collapse) = &self.collapse {
                    if along <= COLLAPSE_EDGE && !collapse.request_collapsed {
                        state.dragging = false;
                        shell.publish((collapse.on_collapse)(true));
                        return;
                    }
                    if along >= self.total(area) - COLLAPSE_EDGE && !collapse.response_collapsed {
                        state.dragging = false;
                        shell.publish((collapse.on_collapse)(false));
                        return;
                    }
                }
                let extent = pane_extent(
                    Some(along + HAIRLINE),
                    0.0,
                    self.total(area),
                    self.orientation,
                );
                if (extent - self.extent).abs() >= 1.0 {
                    self.extent = extent;
                    shell.publish((self.on_resize)(extent));
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if let Some(button) = state.pressed_button.take() {
                    if self.button_at(area, cursor) == Some(button)
                        && let Some(collapse) = &self.collapse
                    {
                        shell.publish(if button {
                            (collapse.on_toggle_request)()
                        } else {
                            (collapse.on_toggle_response)()
                        });
                    }
                    shell.request_redraw();
                } else if state.dragging {
                    state.dragging = false;
                    shell.request_redraw();
                }
            }
            _ => {}
        }
        let hovered = self.near_line(area, cursor);
        if hovered != state.hovered {
            state.hovered = hovered;
            shell.request_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_extent_is_used_until_the_user_drags() {
        let side = Orientation::SideBySide;
        assert!((pane_extent(None, 520.0, 1136.0, side) - 520.0).abs() < f32::EPSILON);
        assert!((pane_extent(Some(600.0), 520.0, 1136.0, side) - 600.0).abs() < f32::EPSILON);
        assert!(
            (pane_extent(Some(f32::NAN), 520.0, 1136.0, side) - 520.0).abs() < f32::EPSILON,
            "a non-finite saved size falls back to the default"
        );
    }

    #[test]
    fn extreme_saved_sizes_are_clamped_side_by_side() {
        let side = Orientation::SideBySide;
        // A 5% legacy ratio (or a drag hard left): the request pane
        // keeps its readable minimum instead of the old 160 px sliver
        // that cut the method badge and URL off.
        assert_eq!(
            pane_extent(Some(1136.0 * 0.05), 520.0, 1136.0, side),
            MIN_REQUEST_PANE.width
        );
        assert_eq!(pane_extent(Some(10.0), 520.0, 1136.0, side), 320.0);
        // A 95% ratio: the response keeps its minimum.
        assert_eq!(
            pane_extent(Some(1136.0 * 0.95), 520.0, 1136.0, side),
            1136.0 - MIN_RESPONSE_PANE.width
        );
        assert_eq!(pane_extent(Some(5000.0), 520.0, 1136.0, side), 856.0);
    }

    #[test]
    fn extreme_saved_sizes_are_clamped_stacked() {
        let stacked = Orientation::Stacked;
        assert_eq!(
            pane_extent(Some(748.0 * 0.05), 320.0, 748.0, stacked),
            MIN_REQUEST_PANE.height
        );
        assert_eq!(pane_extent(Some(10.0), 320.0, 748.0, stacked), 240.0);
        assert_eq!(
            pane_extent(Some(748.0 * 0.95), 320.0, 748.0, stacked),
            748.0 - MIN_RESPONSE_PANE.height
        );
        assert_eq!(pane_extent(Some(5000.0), 320.0, 748.0, stacked), 548.0);
        // An in-range saved height is kept as-is.
        assert_eq!(pane_extent(Some(320.0), 320.0, 748.0, stacked), 320.0);
    }

    #[test]
    fn a_narrow_area_shrinks_both_minima_in_proportion() {
        // 400 px cannot hold 320 + 280: both minima scale by 400/600,
        // the split stays proportional and never overflows the area,
        // whatever extreme size was saved.
        for saved in [Some(10.0), Some(200.0), Some(5000.0), None] {
            let extent = pane_extent(saved, 520.0, 400.0, Orientation::SideBySide);
            assert!(
                (extent - 320.0 * 400.0 / 600.0).abs() < 0.01,
                "saved {saved:?} gave {extent}"
            );
            assert!(extent <= 400.0 && 400.0 - extent > 0.0);
        }
        // Same stacked: 330 px against 240 + 200 minima.
        let extent = pane_extent(Some(10.0), 320.0, 330.0, Orientation::Stacked);
        assert!((extent - 240.0 * 330.0 / 440.0).abs() < 0.01);
        assert!(extent <= 330.0 && 330.0 - extent > 0.0);
    }
}
