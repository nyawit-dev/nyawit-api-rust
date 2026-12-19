//! A 2 px indeterminate progress bar: an accent segment sweeping left to
//! right, eased so it lingers in the middle. It animates itself from frame
//! to frame, so a loading view is not rebuilt just to move it.

use std::time::{Duration, Instant};

use iced::advanced::widget::{Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, mouse, renderer};
use iced::{Background, Color, Element, Event, Length, Rectangle, Size, window};

use crate::ui::theme::{TAB_INDICATOR, Tokens};

/// One sweep.
const CYCLE: Duration = Duration::from_millis(1300);
/// Segment length as a fraction of the track.
const SEGMENT: f32 = 0.28;
/// Time between the bar's frames.
const FRAME: Duration = Duration::from_millis(33);

/// How far into the current sweep `elapsed` is, in `0.0..1.0`.
fn phase(elapsed: Duration) -> f32 {
    elapsed.as_secs_f32().rem_euclid(CYCLE.as_secs_f32()) / CYCLE.as_secs_f32()
}

/// The visible part of the segment at `phase`, as `(start, end)` fractions
/// of the track, clipped to `0.0..=1.0`.
pub fn segment(phase: f32) -> (f32, f32) {
    let p = phase.clamp(0.0, 1.0);
    let eased = p * p * (3.0 - 2.0 * p);
    let left = -SEGMENT + eased * (1.0 + SEGMENT);
    (left.max(0.0), (left + SEGMENT).min(1.0))
}

pub struct Indeterminate {
    color: Color,
    started: Instant,
    phase: f32,
}

/// A bar sweeping since `started`.
pub fn indeterminate(t: &Tokens, started: Instant) -> Indeterminate {
    Indeterminate {
        color: t.accent,
        started,
        phase: phase(started.elapsed()),
    }
}

impl<M, Theme, Renderer: renderer::Renderer> Widget<M, Theme, Renderer> for Indeterminate {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(TAB_INDICATOR))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fixed(TAB_INDICATOR))
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            self.phase = phase(now.saturating_duration_since(self.started));
            shell.request_redraw_at(*now + FRAME);
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let (start, end) = segment(self.phase);
        if end <= start {
            return;
        }
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: b.x + b.width * start,
                    width: b.width * (end - start),
                    ..b
                },
                ..Default::default()
            },
            Background::Color(self.color),
        );
    }
}

impl<'a, M: 'a, Theme: 'a, Renderer: renderer::Renderer + 'a> From<Indeterminate>
    for Element<'a, M, Theme, Renderer>
{
    fn from(bar: Indeterminate) -> Self {
        Element::new(bar)
    }
}

/// One turn of the row spinner.
const SPIN_CYCLE: Duration = Duration::from_millis(800);
/// Dots around the spinner ring, VS Code's twistie spinner in dots.
const SPIN_DOTS: usize = 8;

/// A small ring of dots chasing each other, for a tree row whose
/// contents are still loading. Like the bar above it animates itself
/// frame to frame; the view only decides whether it is there.
pub struct Spinner {
    color: Color,
    started: Instant,
    phase: f32,
}

/// A spinner turning since now, `size` px square.
pub fn spinner(t: &Tokens) -> Spinner {
    Spinner {
        color: t.text_muted,
        started: Instant::now(),
        phase: 0.0,
    }
}

/// The alpha of dot `index` at `phase`: the head dot is solid and the
/// tail fades behind it.
fn dot_alpha(index: usize, phase: f32) -> f32 {
    let head = phase.rem_euclid(1.0) * SPIN_DOTS as f32;
    let behind = (head - index as f32).rem_euclid(SPIN_DOTS as f32);
    1.0 - behind / SPIN_DOTS as f32 * 0.85
}

impl<M, Theme, Renderer: renderer::Renderer> Widget<M, Theme, Renderer> for Spinner {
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

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            self.phase = now.saturating_duration_since(self.started).as_secs_f32()
                / SPIN_CYCLE.as_secs_f32();
            shell.request_redraw_at(*now + FRAME);
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        let center = (b.x + b.width / 2.0, b.y + b.height / 2.0);
        let ring = (b.width.min(b.height) / 2.0 - 1.5).max(1.0);
        let dot = 2.0;
        for index in 0..SPIN_DOTS {
            let angle = index as f32 / SPIN_DOTS as f32 * std::f32::consts::TAU
                - std::f32::consts::FRAC_PI_2;
            let x = center.0 + ring * angle.cos() - dot / 2.0;
            let y = center.1 + ring * angle.sin() - dot / 2.0;
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x,
                        y,
                        width: dot,
                        height: dot,
                    },
                    border: iced::Border {
                        radius: (dot / 2.0).into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Background::Color(Color {
                    a: dot_alpha(index, self.phase),
                    ..self.color
                }),
            );
        }
    }
}

impl<'a, M: 'a, Theme: 'a, Renderer: renderer::Renderer + 'a> From<Spinner>
    for Element<'a, M, Theme, Renderer>
{
    fn from(spinner: Spinner) -> Self {
        Element::new(spinner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_segment_enters_from_the_left_and_leaves_on_the_right() {
        assert_eq!(segment(0.0), (0.0, 0.0));
        assert_eq!(segment(1.0), (1.0, 1.0));
        let (start, end) = segment(0.5);
        assert!(start > 0.0 && end < 1.0);
        assert!(
            (end - start - SEGMENT).abs() < 1e-6,
            "full length mid-sweep"
        );
    }

    #[test]
    fn the_segment_only_moves_forward() {
        let mut last = segment(0.0).0;
        for i in 1..=100u8 {
            let (start, end) = segment(f32::from(i) / 100.0);
            assert!(start >= last && end >= start);
            last = start;
        }
    }

    #[test]
    fn phase_wraps_every_cycle() {
        assert_eq!(phase(Duration::ZERO), 0.0);
        assert_eq!(phase(CYCLE), 0.0);
        assert!((phase(CYCLE / 2) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn the_spinner_head_dot_is_solid_and_the_tail_fades() {
        assert_eq!(dot_alpha(0, 0.0), 1.0);
        assert!(dot_alpha(1, 0.0) < dot_alpha(0, 0.0));
        assert!(dot_alpha(SPIN_DOTS - 1, 0.0) > dot_alpha(1, 0.0));
        for index in 0..SPIN_DOTS {
            let alpha = dot_alpha(index, 0.37);
            assert!((0.0..=1.0).contains(&alpha), "{alpha}");
        }
    }

    /// Each frame moves the bar and asks for the next one, publishing
    /// nothing: the view around it is never rebuilt to animate it.
    #[test]
    fn the_bar_moves_itself_frame_to_frame() {
        let started = Instant::now();
        let mut bar = Indeterminate {
            color: Color::WHITE,
            started,
            phase: 0.0,
        };
        let mut messages: Vec<()> = Vec::new();
        let mut shell = Shell::new(&mut messages);
        let node = layout::Node::new(Size::new(100.0, TAB_INDICATOR));
        let now = started + CYCLE / 2;
        let frame = Event::Window(window::Event::RedrawRequested(now));
        Widget::<(), iced::Theme, ()>::update(
            &mut bar,
            &mut Tree::empty(),
            &frame,
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &(),
            &mut iced::advanced::clipboard::Null,
            &mut shell,
            &Rectangle::default(),
        );
        assert!((bar.phase - 0.5).abs() < 1e-3);
        assert_eq!(
            shell.redraw_request(),
            window::RedrawRequest::At(now + FRAME)
        );
        drop(shell);
        assert!(messages.is_empty());
    }
}
