//! The request/response splitter: an overlay across the whole pane area
//! that takes no layout space. The hairline itself is part of the layout;
//! this grabs presses within `GRAB` px of it, shows the resize cursor,
//! draws an accent line while hovered or dragged, and reports the request
//! pane's new size in px.

use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, mouse, renderer};
use iced::{Background, Color, Element, Event, Length, Point, Rectangle, Size};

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

/// Pane collapse the Bruno/Postman way: no eye toggle and no
/// buttons floating on the divider. Dragging the line hard to an
/// edge folds that pane fully away; dragging it back from the edge
/// brings it back. The title-bar layout icon only switches the
/// split orientation.
pub struct Collapse<M> {
    pub request_collapsed: bool,
    pub response_collapsed: bool,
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
    /// Cursor offset from the line where the press landed, so the
    /// pane follows the drag instead of jumping to the cursor.
    grab_offset: f32,
}

/// What one drag move does: collapse a pane, resize to an extent, or
/// nothing (still folded against the edge).
#[derive(Debug, Clone, Copy, PartialEq)]
enum DragOutcome {
    Collapse(bool),
    Resize(f32),
    Hold,
}

/// The Bruno/Postman divider rule, pure for tests. `along` is the
/// cursor position along the split, `extent` the request pane's
/// current size, `grab_offset` where on the line the press landed.
/// Dragging the line into an edge collapses that pane; while
/// collapsed, the pane only reopens once the line is dragged back
/// out past the edge — a tremble against the edge changes nothing.
fn drag_outcome(
    along: f32,
    total: f32,
    grab_offset: f32,
    request_collapsed: bool,
    response_collapsed: bool,
    orientation: Orientation,
) -> DragOutcome {
    let line = along - grab_offset;
    if request_collapsed {
        return if line > COLLAPSE_EDGE {
            DragOutcome::Resize(pane_extent(Some(line + HAIRLINE), 0.0, total, orientation))
        } else {
            DragOutcome::Hold
        };
    }
    if response_collapsed {
        return if line < total - COLLAPSE_EDGE {
            DragOutcome::Resize(pane_extent(Some(line + HAIRLINE), 0.0, total, orientation))
        } else {
            DragOutcome::Hold
        };
    }
    if line <= COLLAPSE_EDGE {
        return DragOutcome::Collapse(true);
    }
    if line >= total - COLLAPSE_EDGE {
        return DragOutcome::Collapse(false);
    }
    DragOutcome::Resize(pane_extent(Some(line + HAIRLINE), 0.0, total, orientation))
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
        // A collapsed pane leaves only the edge hairline; give it a
        // wider grab so it can be dragged back open.
        let collapsed = self
            .collapse
            .as_ref()
            .is_some_and(|c| c.request_collapsed || c.response_collapsed);
        let grab = if collapsed { 8.0 } else { GRAB };
        cursor.position_over(area).is_some_and(|p| {
            let line = self.extent - HAIRLINE;
            (self.along(area, p) - line).abs() <= grab
        })
    }

    /// Which pane's toggle the cursor is over: `true` = request.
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
                if self.near_line(area, cursor) {
                    state.dragging = true;
                    state.grab_offset = cursor
                        .position_over(area)
                        .map_or(0.0, |p| self.along(area, p) - (self.extent - HAIRLINE));
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if state.dragging => {
                // A drag whose release was swallowed (window drag,
                // focus loss) must not stay armed: moving up to the
                // title-bar toggles then read as dragging the line
                // into an edge and folded a pane shut. Leaving the
                // pane area cancels the drag instead.
                if !area.contains(*position) {
                    state.dragging = false;
                    shell.request_redraw();
                    return;
                }
                let along = self.along(area, *position);
                let (request_collapsed, response_collapsed) =
                    self.collapse.as_ref().map_or((false, false), |c| {
                        (c.request_collapsed, c.response_collapsed)
                    });
                let outcome = if self.collapse.is_some() {
                    drag_outcome(
                        along,
                        self.total(area),
                        state.grab_offset,
                        request_collapsed,
                        response_collapsed,
                        self.orientation,
                    )
                } else {
                    DragOutcome::Resize(pane_extent(
                        Some(along - state.grab_offset + HAIRLINE),
                        0.0,
                        self.total(area),
                        self.orientation,
                    ))
                };
                match outcome {
                    DragOutcome::Collapse(request) => {
                        state.dragging = false;
                        if let Some(collapse) = &self.collapse {
                            shell.publish((collapse.on_collapse)(request));
                        }
                        return;
                    }
                    DragOutcome::Resize(extent) => {
                        if (extent - self.extent).abs() >= 1.0 {
                            self.extent = extent;
                            shell.publish((self.on_resize)(extent));
                        }
                    }
                    DragOutcome::Hold => {}
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.dragging => {
                state.dragging = false;
                shell.request_redraw();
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
    fn dragging_to_the_edge_collapses_and_dragging_back_reopens() {
        let side = Orientation::SideBySide;
        // Line dragged into either edge folds that pane (Bruno/Postman).
        assert_eq!(
            drag_outcome(30.0, 1000.0, 0.0, false, false, side),
            DragOutcome::Collapse(true)
        );
        assert_eq!(
            drag_outcome(970.0, 1000.0, 0.0, false, false, side),
            DragOutcome::Collapse(false)
        );
        // While folded, trembling against the edge holds; dragging
        // back out past it reopens at the dragged size.
        assert_eq!(
            drag_outcome(20.0, 1000.0, 0.0, true, false, side),
            DragOutcome::Hold
        );
        assert!(matches!(
            drag_outcome(400.0, 1000.0, 0.0, true, false, side),
            DragOutcome::Resize(_)
        ));
        assert_eq!(
            drag_outcome(990.0, 1000.0, 0.0, false, true, side),
            DragOutcome::Hold
        );
        // The grab offset is honoured: pressing 3px right of the line
        // and moving 100px moves the line 100px, never jumps.
        match drag_outcome(503.0, 1000.0, 3.0, false, false, side) {
            DragOutcome::Resize(extent) => {
                assert!((extent - 500.0 - HAIRLINE).abs() < 0.01, "{extent}");
            }
            other => panic!("expected resize, got {other:?}"),
        }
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
