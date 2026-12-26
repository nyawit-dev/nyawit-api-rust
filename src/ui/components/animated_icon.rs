//! Lucide-animated style micro-motion for icons, kept deliberately
//! cheap: the glyph/SVG itself is untouched (font glyphs cannot morph
//! their strokes the way the web original does), so hover plays a
//! short scale-and-lift "pop" with a slight overshoot and press dips
//! the icon down, then everything settles.
//!
//! Cost contract, so this can wrap every icon in the app:
//! - No subscription, no global tick, no view rebuild: like
//!   [`super::progress`], the widget advances itself on
//!   `RedrawRequested` and only asks for the next frame while an
//!   animation is actually running (at most ~200 ms per hover/press).
//!   Idle icons request nothing and draw untransformed.
//! - State is a few floats in the widget tree per visible icon; no
//!   allocations, no new dependencies, no cached textures.
//! - Layout is delegated unchanged, so wrapping an icon never moves
//!   anything around it; only the draw is transformed, about the
//!   icon's own centre.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Reduced motion (Settings → General, or `NYAWIT_REDUCED_MOTION=1`):
/// icons draw untransformed and never request animation frames. A
/// process-wide flag like the theme palette, because the widget is
/// built from dozens of call sites that do not carry the setting.
static REDUCED_MOTION: AtomicBool = AtomicBool::new(false);

pub fn set_reduced_motion(on: bool) {
    REDUCED_MOTION.store(on, Ordering::Relaxed);
}

pub fn reduced_motion() -> bool {
    REDUCED_MOTION.load(Ordering::Relaxed)
}

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Transformation, Vector, window};

/// Hover pop-in duration.
const HOVER_IN: Duration = Duration::from_millis(200);
/// Hover pop-out duration (leaving is snappier than arriving).
const HOVER_OUT: Duration = Duration::from_millis(140);
/// Press dip / release duration.
const PRESS: Duration = Duration::from_millis(90);
/// Time between animation frames while one is running.
const FRAME: Duration = Duration::from_millis(16);
/// Settled hover scale; the easing overshoots a little past it.
const HOVER_SCALE: f32 = 1.09;
/// Hover lift in px at full progress.
const HOVER_LIFT: f32 = -0.75;
/// Pressed scale multiplier, applied on top of the hover scale.
const PRESS_SCALE: f32 = 0.90;

/// How far beyond its own bounds the pointer still counts as hovering
/// the icon. `row` widens the area to the right so hovering a menu or
/// nav row (label included) animates the row's leading icon, the way
/// lucide-animated triggers from the parent element on the web.
#[derive(Debug, Clone, Copy)]
struct Reach {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
}

const OWN: Reach = Reach {
    left: 6.0,
    right: 6.0,
    top: 6.0,
    bottom: 6.0,
};

/// Wrap an icon (glyph text, SVG element, extension-pack icon) so it
/// pops on hover and dips on press. Hover is the icon's own bounds
/// plus a small margin — right for icon buttons, whose content fills
/// the button, and for standalone icons.
pub fn animated_icon<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    Element::new(AnimatedIcon {
        content: content.into(),
        reach: OWN,
    })
}

/// Like [`animated_icon`], but the hover area extends `right` px to
/// the right of the icon: for a leading icon in a labelled row
/// (menu item, settings nav, text button), so the whole row is the
/// trigger. Callers pick a reach that stays inside their own row.
pub fn animated_icon_row<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    right: f32,
) -> Element<'a, M> {
    Element::new(AnimatedIcon {
        content: content.into(),
        reach: Reach { right, ..OWN },
    })
}

/// Like [`animated_icon_row`], mirrored: the hover area extends
/// `left` px to the left, for a trailing icon (disclosure chevron).
pub fn animated_icon_row_end<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    left: f32,
) -> Element<'a, M> {
    Element::new(AnimatedIcon {
        content: content.into(),
        reach: Reach { left, ..OWN },
    })
}

struct AnimatedIcon<'a, M, Theme = iced::Theme, Renderer = iced::Renderer> {
    content: Element<'a, M, Theme, Renderer>,
    reach: Reach,
}

#[derive(Debug, Default)]
struct State {
    hovered: bool,
    pressed: bool,
    /// Hover progress `0.0..=1.0`.
    hover: f32,
    /// Press progress `0.0..=1.0`.
    press: f32,
    /// Timestamp of the last animation frame, while animating.
    last_frame: Option<Instant>,
}

impl State {
    fn animating(&self) -> bool {
        self.hover != f32::from(self.hovered) || self.press != f32::from(self.pressed)
    }

    /// Advance both progresses by `dt`. Returns whether another frame
    /// is needed; once settled this is `false` and the widget goes
    /// completely quiet.
    fn advance(&mut self, dt: Duration) -> bool {
        let step = |value: f32, on: bool, in_dur: Duration, out_dur: Duration| {
            let target = f32::from(on);
            if value == target {
                return value;
            }
            let dur = if on { in_dur } else { out_dur }.as_secs_f32();
            let delta = dt.as_secs_f32() / dur;
            if on {
                (value + delta).min(1.0)
            } else {
                (value - delta).max(0.0)
            }
        };
        self.hover = step(self.hover, self.hovered, HOVER_IN, HOVER_OUT);
        self.press = step(self.press, self.pressed, PRESS, PRESS);
        self.animating()
    }

    /// `(scale, lift_px)` for the current progresses. Identity at
    /// rest, so idle icons draw exactly as before.
    fn transform(&self) -> (f32, f32) {
        if reduced_motion() {
            return (1.0, 0.0);
        }
        let hover = ease_out_back(self.hover);
        let scale = (1.0 + (HOVER_SCALE - 1.0) * hover)
            * (1.0 - (1.0 - PRESS_SCALE) * ease_out(self.press));
        (scale, HOVER_LIFT * hover)
    }
}

/// Mild overshoot past 1.0 before settling, the "pop".
fn ease_out_back(p: f32) -> f32 {
    const S: f32 = 1.4;
    if p <= 0.0 {
        return 0.0;
    }
    if p >= 1.0 {
        return 1.0;
    }
    let q = p - 1.0;
    1.0 + (S + 1.0) * q * q * q + S * q * q
}

fn ease_out(p: f32) -> f32 {
    1.0 - (1.0 - p) * (1.0 - p)
}

impl<M, Theme, Renderer> Widget<M, Theme, Renderer> for AnimatedIcon<'_, M, Theme, Renderer>
where
    Renderer: renderer::Renderer,
{
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<State>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let reach = Rectangle {
            x: bounds.x - self.reach.left,
            y: bounds.y - self.reach.top,
            width: bounds.width + self.reach.left + self.reach.right,
            height: bounds.height + self.reach.top + self.reach.bottom,
        };
        let state = tree.state.downcast_mut::<State>();
        let hovered = cursor.is_over(reach);
        let mut changed = false;
        if hovered != state.hovered {
            state.hovered = hovered;
            if !hovered {
                state.pressed = false;
            }
            changed = true;
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if hovered => {
                if !state.pressed {
                    state.pressed = true;
                    changed = true;
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.pressed {
                    state.pressed = false;
                    changed = true;
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                if reduced_motion() {
                    state.hover = f32::from(state.hovered);
                    state.press = f32::from(state.pressed);
                    state.last_frame = None;
                } else if state.animating() {
                    // First frame after a change has no predecessor;
                    // step one nominal frame so motion starts at once.
                    let dt = state
                        .last_frame
                        .map_or(FRAME, |last| now.saturating_duration_since(last));
                    state.last_frame = Some(*now);
                    if state.advance(dt) {
                        shell.request_redraw_at(*now + FRAME);
                    } else {
                        state.last_frame = None;
                    }
                } else {
                    state.last_frame = None;
                }
            }
            _ => {}
        }
        if changed && state.animating() && !reduced_motion() {
            shell.request_redraw();
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let (scale, lift) = state.transform();
        if (scale - 1.0).abs() < f32::EPSILON && lift.abs() < f32::EPSILON {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
            return;
        }
        let bounds = layout.bounds();
        let center = bounds.center();
        let transformation = Transformation::translate(center.x, center.y + lift)
            * Transformation::scale(scale)
            * Transformation::translate(-center.x, -center.y);
        renderer.with_transformation(transformation, |renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rest_is_identity_and_settled() {
        let state = State::default();
        assert_eq!(state.transform(), (1.0, 0.0));
        assert!(!state.animating());
    }

    #[test]
    fn hover_pops_with_overshoot_then_settles() {
        let mut state = State {
            hovered: true,
            ..State::default()
        };
        // Half-way in, the back-easing already overshoots the settled
        // scale; that overshoot is the pop.
        assert!(state.advance(HOVER_IN / 2));
        let (mid_scale, mid_lift) = state.transform();
        assert!(mid_scale > HOVER_SCALE, "overshoot: {mid_scale}");
        assert!(mid_lift < 0.0);
        // Finite: one more half and it is done, asking for no frames.
        assert!(!state.advance(HOVER_IN / 2));
        let (scale, lift) = state.transform();
        assert!((scale - HOVER_SCALE).abs() < 1e-6);
        assert!((lift - HOVER_LIFT).abs() < 1e-6);
        assert!(!state.advance(FRAME), "settled stays settled");
    }

    #[test]
    fn leaving_and_pressing_return_to_rest() {
        let mut state = State {
            hovered: true,
            pressed: true,
            hover: 1.0,
            press: 1.0,
            last_frame: None,
        };
        let (scale, _) = state.transform();
        assert!(scale < 1.0, "pressed dips below rest: {scale}");
        state.hovered = false;
        state.pressed = false;
        // Bounded total work: out + press durations at most.
        let mut frames = 0;
        while state.advance(FRAME) {
            frames += 1;
            assert!(frames < 30, "animation must terminate");
        }
        assert_eq!(state.transform(), (1.0, 0.0));
    }

    /// An idle icon never requests a redraw — no tick, no loop — and
    /// a hovered one requests frames only until it settles.
    #[test]
    fn idle_requests_nothing_and_hover_terminates() {
        let mut icon: Element<'_, (), iced::Theme, ()> = Element::new(AnimatedIcon {
            content: iced::widget::Space::new().width(16).height(16).into(),
            reach: OWN,
        });
        let mut tree = Tree::new(&icon);
        let node = layout::Node::new(Size::new(16.0, 16.0));
        let mut messages: Vec<()> = Vec::new();
        let mut shell = Shell::new(&mut messages);
        let now = Instant::now();
        let frame = Event::Window(window::Event::RedrawRequested(now));
        icon.as_widget_mut().update(
            &mut tree,
            &frame,
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &(),
            &mut iced::advanced::clipboard::Null,
            &mut shell,
            &Rectangle::default(),
        );
        assert_eq!(shell.redraw_request(), window::RedrawRequest::Wait);

        // Pointer arrives: one redraw to start, then timed frames.
        let over = mouse::Cursor::Available(iced::Point::new(8.0, 8.0));
        icon.as_widget_mut().update(
            &mut tree,
            &Event::Mouse(mouse::Event::CursorMoved {
                position: iced::Point::new(8.0, 8.0),
            }),
            Layout::new(&node),
            over,
            &(),
            &mut iced::advanced::clipboard::Null,
            &mut shell,
            &Rectangle::default(),
        );
        assert_eq!(shell.redraw_request(), window::RedrawRequest::NextFrame);

        let mut at = now;
        let mut settled = false;
        for _ in 0..40 {
            at += FRAME;
            // The runtime hands each event a fresh shell.
            let mut shell = Shell::new(&mut messages);
            let frame = Event::Window(window::Event::RedrawRequested(at));
            icon.as_widget_mut().update(
                &mut tree,
                &frame,
                Layout::new(&node),
                over,
                &(),
                &mut iced::advanced::clipboard::Null,
                &mut shell,
                &Rectangle::default(),
            );
            if shell.redraw_request() == window::RedrawRequest::Wait {
                settled = true;
                break;
            }
        }
        assert!(
            settled,
            "hover animation settles and stops requesting frames"
        );
        assert!(messages.is_empty(), "publishes nothing");
    }
}
