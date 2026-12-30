//! Modern, smooth, PANNABLE & ZOOMABLE time-series charts:
//! - Smooth cubic Bézier curves + soft layered area fill
//! - True **drag-to-pan** + **scroll-wheel zoom** inside the chart canvas!
//! - Fixed scrolling window (`15s | 30s | 60s | All`, default `30s`) + pan slider
//!   so long tests NEVER squish into an unreadable wall!
//! - Per-request comparison mode (distinct colored curve per endpoint)
//! - Live endpoint glow dot & clean crosshair tooltip
//! - Dedicated `single_step_chart` for the Step Detail Dialog
//! - Smooth `profile_preview` chart before running

use std::collections::BTreeMap;
use std::time::Duration;

use iced::widget::canvas::{self, Action, Event, Frame, Geometry, Path, Stroke, Text as CanvasText};
use iced::widget::{Space, button, column, container, row, slider, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Point, Rectangle, Size, mouse};

use nyawit_core::scenario::{LoadPreset, SeriesPoint, StepSeriesPoint};

use crate::i18n::t;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::ScenarioDialogState;
use crate::ui::theme::{
    HAIRLINE, MONO, RADIUS_LG, RADIUS_SM, SPACE_MD, SPACE_XS, TEXT_CAPTION, Tokens, UI_FONT_MEDIUM,
};

use super::{SPACE_SM, body, caption, clock, quick_chip, send, soft};

const CHART_HEIGHT: f32 = 248.0;
const DIALOG_CHART_HEIGHT: f32 = 176.0;
const PREVIEW_HEIGHT: f32 = 160.0;
const MAX_PLOTTED_POINTS: usize = 96;

/// Distinct, accessible series palette for comparing multiple requests.
pub(super) fn request_color(t: &'static Tokens, idx: usize) -> Color {
    let palette = [
        t.accent,
        t.methods.get,
        t.status.warning,
        t.methods.post,
        t.methods.patch,
        t.status.error,
    ];
    palette[idx % palette.len()]
}

fn format_axis_value(metric: usize, value: f64) -> String {
    match metric {
        0 => format!("{value:.0}"),
        1 => {
            if value >= 10.0 {
                format!("{value:.0}")
            } else {
                format!("{value:.1}")
            }
        }
        2 => {
            if value >= 1000.0 {
                format!("{:.1}s", value / 1000.0)
            } else {
                format!("{value:.0} ms")
            }
        }
        _ => {
            if value >= 10.0 {
                format!("{value:.0}%")
            } else {
                format!("{value:.1}%")
            }
        }
    }
}

fn metric_unit(metric: usize) -> String {
    match metric {
        0 => t!("scenario.chart_unit_users").into_owned(),
        1 => t!("scenario.chart_unit_rps").into_owned(),
        2 => t!("scenario.chart_unit_ms").into_owned(),
        _ => t!("scenario.chart_unit_pct").into_owned(),
    }
}

/// Decimates `(t_ms, val)` pairs to at most `max_pts`, preserving start/end and local peaks.
fn decimate(points: &[(u64, f64)], max_pts: usize) -> Vec<(u64, f64)> {
    if points.len() <= max_pts || max_pts < 4 {
        return points.to_vec();
    }
    let step = (points.len() as f64 / max_pts as f64).ceil() as usize;
    let mut out = Vec::with_capacity(max_pts + 2);
    out.push(points[0]);
    for chunk in points[1..points.len() - 1].chunks(step) {
        if let Some(&peak) = chunk
            .iter()
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        {
            out.push(peak);
        }
    }
    out.push(points[points.len() - 1]);
    out
}

fn smooth_path(pts: &[Point]) -> Path {
    Path::new(|b| {
        if pts.is_empty() {
            return;
        }
        b.move_to(pts[0]);
        if pts.len() == 1 {
            return;
        }
        for pair in pts.windows(2) {
            let p0 = pair[0];
            let p1 = pair[1];
            let cx = (p0.x + p1.x) * 0.5;
            b.bezier_curve_to(Point::new(cx, p0.y), Point::new(cx, p1.y), p1);
        }
    })
}

fn smooth_area_path(pts: &[Point], baseline: f32) -> Path {
    Path::new(|b| {
        if pts.is_empty() {
            return;
        }
        b.move_to(Point::new(pts[0].x, baseline));
        b.line_to(pts[0]);
        for pair in pts.windows(2) {
            let p0 = pair[0];
            let p1 = pair[1];
            let cx = (p0.x + p1.x) * 0.5;
            b.bezier_curve_to(Point::new(cx, p0.y), Point::new(cx, p1.y), p1);
        }
        if let Some(last) = pts.last() {
            b.line_to(Point::new(last.x, baseline));
        }
        b.close();
    })
}

#[derive(Clone)]
struct PlottedSeries {
    label: String,
    color: Color,
    points: Vec<(u64, f64)>,
}

/// Main pannable & zoomable Load Test chart.
pub(super) fn load_view<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    series: &[SeriesPoint],
    step_series: &BTreeMap<String, Vec<StepSeriesPoint>>,
    live: bool,
) -> Element<'a, Message> {
    let metric = dialog.load_chart_metric.min(3);
    let total_end_ms = series.last().map_or(0, |p| p.t_ms);
    let window_ms = dialog.load_window_secs.saturating_mul(1000);
    let can_pan = window_ms > 0 && total_end_ms > window_ms;

    // Resolve viewport `[start_ms, end_ms]` — auto-follows latest unless user dragged back!
    let end_ms = if can_pan {
        dialog
            .load_chart_pan_ms
            .map_or(total_end_ms, |p| p.clamp(window_ms, total_end_ms))
    } else {
        total_end_ms
    };
    let start_ms = if can_pan {
        end_ms.saturating_sub(window_ms)
    } else {
        0
    };
    let is_panned_back = can_pan && dialog.load_chart_pan_ms.is_some_and(|p| p < total_end_ms);

    let mut plotted: Vec<PlottedSeries> = Vec::new();
    let multi_req =
        dialog.load_scope_step.is_none() && metric != 0 && step_series.len() >= 2;

    if let Some(scope_name) = &dialog.load_scope_step
        && metric != 0
        && let Some(pts) = step_series.get(scope_name)
    {
        let idx = step_series
            .keys()
            .position(|k| k == scope_name)
            .unwrap_or(0);
        let values: Vec<(u64, f64)> = pts
            .iter()
            .filter(|p| p.t_ms >= start_ms && p.t_ms <= end_ms)
            .map(|p| {
                let v = match metric {
                    1 => p.throughput_rps,
                    2 => p.p95_ms,
                    _ => p.error_rate,
                };
                (p.t_ms, v)
            })
            .collect();
        plotted.push(PlottedSeries {
            label: scope_name.clone(),
            color: request_color(t, idx),
            points: decimate(&values, MAX_PLOTTED_POINTS),
        });
    } else if multi_req {
        for (idx, (name, pts)) in step_series.iter().enumerate().take(6) {
            let values: Vec<(u64, f64)> = pts
                .iter()
                .filter(|p| p.t_ms >= start_ms && p.t_ms <= end_ms)
                .map(|p| {
                    let v = match metric {
                        1 => p.throughput_rps,
                        2 => p.p95_ms,
                        _ => p.error_rate,
                    };
                    (p.t_ms, v)
                })
                .collect();
            plotted.push(PlottedSeries {
                label: name.clone(),
                color: request_color(t, idx),
                points: decimate(&values, MAX_PLOTTED_POINTS),
            });
        }
    } else {
        let color = match metric {
            0 => t.accent,
            1 => t.methods.get,
            2 => t.status.warning,
            _ => t.status.error,
        };
        let label = match metric {
            0 => t!("scenario.chart_users").into_owned(),
            1 => t!("scenario.kpi_rps").into_owned(),
            2 => "p95".to_owned(),
            _ => t!("scenario.chart_error").into_owned(),
        };
        let values: Vec<(u64, f64)> = series
            .iter()
            .filter(|p| p.t_ms >= start_ms && p.t_ms <= end_ms)
            .map(|p| {
                let v = match metric {
                    0 => f64::from(p.active_users),
                    1 => p.throughput_rps,
                    2 => p.p95_ms,
                    _ => p.error_rate,
                };
                (p.t_ms, v)
            })
            .collect();
        plotted.push(PlottedSeries {
            label,
            color,
            points: decimate(&values, MAX_PLOTTED_POINTS),
        });
    }

    let metric_bar = row![
        quick_chip(
            t,
            t!("scenario.chart_users").into_owned(),
            metric == 0,
            send(ScenarioMsg::LoadChartMetricChanged(0)),
        ),
        quick_chip(
            t,
            t!("scenario.kpi_rps").into_owned(),
            metric == 1,
            send(ScenarioMsg::LoadChartMetricChanged(1)),
        ),
        quick_chip(
            t,
            "p95".to_owned(),
            metric == 2,
            send(ScenarioMsg::LoadChartMetricChanged(2)),
        ),
        quick_chip(
            t,
            t!("scenario.chart_error").into_owned(),
            metric == 3,
            send(ScenarioMsg::LoadChartMetricChanged(3)),
        ),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    let mut window_bar = row![
        quick_chip(
            t,
            "5s".to_owned(),
            dialog.load_window_secs == 5,
            send(ScenarioMsg::LoadWindowChanged(5)),
        ),
        quick_chip(
            t,
            "15s".to_owned(),
            dialog.load_window_secs == 15,
            send(ScenarioMsg::LoadWindowChanged(15)),
        ),
        quick_chip(
            t,
            "30s".to_owned(),
            dialog.load_window_secs == 30,
            send(ScenarioMsg::LoadWindowChanged(30)),
        ),
        quick_chip(
            t,
            "60s".to_owned(),
            dialog.load_window_secs == 60,
            send(ScenarioMsg::LoadWindowChanged(60)),
        ),
        quick_chip(
            t,
            t!("scenario.chart_all").into_owned(),
            dialog.load_window_secs == 0,
            send(ScenarioMsg::LoadWindowChanged(0)),
        ),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);

    if is_panned_back {
        window_bar = window_bar.push(quick_chip(
            t,
            t!("scenario.chart_latest").into_owned(),
            true,
            send(ScenarioMsg::LoadChartPanChanged(None)),
        ));
    }

    let mut legend = row![].spacing(SPACE_SM).align_y(Alignment::Center);
    for ps in &plotted {
        let peak = ps.points.iter().map(|p| p.1).fold(0.0_f64, f64::max);
        let color = ps.color;
        let label_txt = format!("{} ({})", ps.label, format_axis_value(metric, peak));
        let click_msg = if multi_req {
            send(ScenarioMsg::LoadScopeChanged(Some(ps.label.clone())))
        } else if dialog.load_scope_step.is_some() {
            send(ScenarioMsg::LoadScopeChanged(None))
        } else {
            send(ScenarioMsg::LoadChartMetricChanged(metric))
        };
        legend = legend.push(
            button(
                row![
                    container(
                        Space::new()
                            .width(Length::Fixed(8.0))
                            .height(Length::Fixed(8.0))
                    )
                    .style(move |_| container::Style {
                        background: Some(Background::Color(color)),
                        border: Border {
                            radius: 4.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                    text(label_txt)
                        .size(TEXT_CAPTION)
                        .font(UI_FONT_MEDIUM)
                        .color(t.text)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            )
            .padding([3.0, SPACE_MD])
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if matches!(status, button::Status::Hovered) {
                    soft(color, 0.18)
                } else {
                    soft(color, 0.09)
                })),
                text_color: t.text,
                border: Border {
                    color: soft(color, 0.32),
                    width: HAIRLINE,
                    radius: RADIUS_LG.into(),
                },
                ..Default::default()
            })
            .on_press(click_msg),
        );
    }

    let canvas_widget = canvas::Canvas::new(ModernSeriesChart {
        series: plotted,
        metric,
        start_ms,
        end_ms: end_ms.max(start_ms + 500),
        total_end_ms,
        window_ms,
        window_secs: dialog.load_window_secs,
        can_pan,
        live: live && !is_panned_back,
        grid: t.border,
        text_color: t.text_muted,
        bg_tooltip: t.raised,
        dot_border: t.surface,
    })
    .width(Length::Fill)
    .height(Length::Fixed(CHART_HEIGHT));

    let mut col = column![
        row![
            metric_bar.wrap(),
            Space::new().width(Length::Fill),
            window_bar.wrap(),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        legend.wrap(),
        canvas_widget,
        row![
            caption(t, clock(Duration::from_millis(start_ms))),
            Space::new().width(Length::Fill),
            caption(
                t,
                if can_pan {
                    t!("scenario.chart_pan_hint", unit = metric_unit(metric)).into_owned()
                } else {
                    metric_unit(metric)
                },
            ),
            Space::new().width(Length::Fill),
            caption(t, clock(Duration::from_millis(end_ms))),
        ],
    ]
    .spacing(SPACE_SM);

    // Explicit horizontal pan slider + ◀ / ▶ buttons whenever the test exceeds the viewport window!
    if can_pan {
        let min_end = window_ms as f64;
        let max_end = total_end_ms as f64;
        let current = end_ms as f64;
        let step_ms = (window_ms / 3).max(1_000);
        let prev_end = end_ms.saturating_sub(step_ms).max(window_ms);
        let next_end = end_ms.saturating_add(step_ms).min(total_end_ms);
        let prev_msg = ScenarioMsg::LoadChartPanChanged(Some(prev_end));
        let next_msg = if next_end >= total_end_ms.saturating_sub(250) {
            ScenarioMsg::LoadChartPanChanged(None)
        } else {
            ScenarioMsg::LoadChartPanChanged(Some(next_end))
        };
        let pan_slider = slider(min_end..=max_end, current, move |val| {
            if val >= max_end - 500.0 {
                send(ScenarioMsg::LoadChartPanChanged(None))
            } else {
                send(ScenarioMsg::LoadChartPanChanged(Some(val as u64)))
            }
        })
        .step(500.0)
        .width(Length::Fill);
        col = col.push(
            row![
                quick_chip(t, "◀".to_owned(), false, send(prev_msg)),
                caption(t, "0:00".to_owned()),
                pan_slider,
                caption(t, clock(Duration::from_millis(total_end_ms))),
                quick_chip(t, "▶".to_owned(), false, send(next_msg)),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
        );
    }

    col.into()
}

/// Compact smooth single-request chart shown inside the Step Detail Dialog.
pub(super) fn single_step_chart<'a>(
    t: &'static Tokens,
    name: &str,
    color: Color,
    pts: &[StepSeriesPoint],
    metric: usize,
) -> Element<'a, Message> {
    let start_ms = pts.first().map_or(0, |p| p.t_ms);
    let end_ms = pts.last().map_or(start_ms + 500, |p| p.t_ms);
    let values: Vec<(u64, f64)> = pts
        .iter()
        .map(|p| {
            let v = match metric {
                1 => p.throughput_rps,
                3 => p.error_rate,
                _ => p.p95_ms,
            };
            (p.t_ms, v)
        })
        .collect();
    let plotted = vec![PlottedSeries {
        label: name.to_owned(),
        color,
        points: decimate(&values, MAX_PLOTTED_POINTS),
    }];
    let canvas_widget = canvas::Canvas::new(ModernSeriesChart {
        series: plotted,
        metric,
        start_ms,
        end_ms: end_ms.max(start_ms + 500),
        total_end_ms: end_ms,
        window_ms: 0,
        window_secs: 0,
        can_pan: false,
        live: false,
        grid: t.border,
        text_color: t.text_muted,
        bg_tooltip: t.raised,
        dot_border: t.surface,
    })
    .width(Length::Fill)
    .height(Length::Fixed(DIALOG_CHART_HEIGHT));

    column![
        canvas_widget,
        row![
            caption(t, clock(Duration::from_millis(start_ms))),
            Space::new().width(Length::Fill),
            caption(t, metric_unit(metric)),
            Space::new().width(Length::Fill),
            caption(t, clock(Duration::from_millis(end_ms))),
        ],
    ]
    .spacing(SPACE_XS)
    .into()
}

#[allow(dead_code)]
pub(super) fn view<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    series: &[SeriesPoint],
) -> Element<'a, Message> {
    let empty = BTreeMap::new();
    load_view(dialog, t, series, &empty, dialog.running)
}

pub(super) fn profile_preview<'a>(
    t: &'static Tokens,
    preset: LoadPreset,
    users: u32,
    ramp_secs: u64,
    total_secs: u64,
) -> Element<'a, Message> {
    let total = total_secs.max(10);
    let ramp = ramp_secs.min(total / 2).max(1) as f32 / total as f32;
    let raw: Vec<(f32, f32)> = match preset {
        LoadPreset::Fixed => vec![(0.0, 1.0), (0.33, 1.0), (0.66, 1.0), (1.0, 1.0)],
        LoadPreset::RampUp => vec![(0.0, 0.0), (ramp.max(0.15), 1.0), (1.0, 1.0)],
        LoadPreset::Spike => vec![
            (0.0, 0.15),
            (0.32, 0.15),
            (0.45, 1.0),
            (0.55, 1.0),
            (0.68, 0.15),
            (1.0, 0.15),
        ],
        LoadPreset::Peak => vec![
            (0.0, 0.0),
            (ramp.max(0.25), 1.0),
            ((1.0 - ramp.max(0.25)).max(0.55), 1.0),
            (1.0, 0.0),
        ],
    };
    let chart = canvas::Canvas::new(ProfilePreviewCanvas {
        pts: raw,
        max_users: users.max(1),
        total_secs: total,
        accent: t.accent,
        grid: t.border,
        text_color: t.text_muted,
    })
    .width(Length::Fill)
    .height(Length::Fixed(PREVIEW_HEIGHT));

    column![
        row![
            body(t, t!("scenario.load_profile_label").into_owned()),
            Space::new().width(Length::Fill),
            caption(
                t,
                t!(
                    "scenario.load_profile_meta",
                    preset = preset.as_str(),
                    users = users.max(1),
                    duration = clock(Duration::from_secs(total))
                )
                .into_owned(),
            ),
        ]
        .align_y(Alignment::Center),
        chart,
    ]
    .spacing(SPACE_SM)
    .into()
}

struct ProfilePreviewCanvas {
    pts: Vec<(f32, f32)>,
    max_users: u32,
    total_secs: u64,
    accent: Color,
    grid: Color,
    text_color: Color,
}

impl canvas::Program<Message> for ProfilePreviewCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        let pad_left = 48.0;
        let pad_bottom = 22.0;
        let pad_top = 12.0;
        let plot_w = (w - pad_left - 8.0).max(1.0);
        let plot_h = (h - pad_top - pad_bottom).max(1.0);
        let baseline = pad_top + plot_h;

        for (frac, label) in [
            (1.0_f32, format!("{}", self.max_users)),
            (0.5, format!("{}", (self.max_users / 2).max(1))),
            (0.0, "0".to_owned()),
        ] {
            let y = baseline - frac * plot_h;
            frame.stroke(
                &Path::line(Point::new(pad_left, y), Point::new(w - 8.0, y)),
                Stroke::default()
                    .with_color(soft(self.grid, 0.45))
                    .with_width(HAIRLINE),
            );
            frame.fill_text(CanvasText {
                content: label,
                position: Point::new(4.0, y - 6.0),
                color: self.text_color,
                size: 10.0.into(),
                ..CanvasText::default()
            });
        }

        let screen_pts: Vec<Point> = self
            .pts
            .iter()
            .map(|&(fx, fy)| Point::new(pad_left + fx * plot_w, baseline - fy * plot_h))
            .collect();
        frame.fill(&smooth_area_path(&screen_pts, baseline), soft(self.accent, 0.14));
        frame.stroke(
            &smooth_path(&screen_pts),
            Stroke::default().with_color(self.accent).with_width(2.5),
        );

        for (fx, secs) in [
            (0.0_f32, 0),
            (0.5, self.total_secs / 2),
            (1.0, self.total_secs),
        ] {
            let x = (pad_left + fx * plot_w).min(w - 34.0);
            frame.fill_text(CanvasText {
                content: clock(Duration::from_secs(secs)),
                position: Point::new(x, baseline + 6.0),
                color: self.text_color,
                size: 10.0.into(),
                ..CanvasText::default()
            });
        }

        vec![frame.into_geometry()]
    }
}

#[derive(Default)]
struct ChartInteraction {
    drag_start: Option<(f32, u64)>,
    shift_held: bool,
}

struct ModernSeriesChart {
    series: Vec<PlottedSeries>,
    metric: usize,
    start_ms: u64,
    end_ms: u64,
    total_end_ms: u64,
    window_ms: u64,
    window_secs: u64,
    can_pan: bool,
    live: bool,
    grid: Color,
    text_color: Color,
    bg_tooltip: Color,
    dot_border: Color,
}

impl canvas::Program<Message> for ModernSeriesChart {
    type State = ChartInteraction;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let pad_left = 58.0_f32;
        let pad_right = 14.0_f32;
        let plot_w = (bounds.width - pad_left - pad_right).max(1.0);

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if self.can_pan => {
                if let Some(pos) = cursor.position_in(bounds)
                    && pos.x >= pad_left
                {
                    state.drag_start = Some((pos.x, self.end_ms));
                    return Some(Action::capture());
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.drag_start.take().is_some() {
                    return Some(Action::capture());
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let (Some((start_x, start_end)), Some(pos)) =
                    (state.drag_start, cursor.position_in(bounds))
                {
                    let dx = pos.x - start_x;
                    let ms_per_px = self.window_ms as f32 / plot_w;
                    // Dragging right scrolls backward in time; dragging left scrolls forward.
                    let delta_ms = (dx * ms_per_px) as i64;
                    let new_end = (start_end as i64 - delta_ms)
                        .clamp(self.window_ms as i64, self.total_end_ms as i64)
                        as u64;
                    let msg = if new_end >= self.total_end_ms.saturating_sub(250) {
                        ScenarioMsg::LoadChartPanChanged(None)
                    } else {
                        ScenarioMsg::LoadChartPanChanged(Some(new_end))
                    };
                    return Some(Action::publish(send(msg)).and_capture());
                }
            }
            Event::Keyboard(iced::keyboard::Event::ModifiersChanged(mods)) => {
                state.shift_held = mods.shift();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if cursor.is_over(bounds) {
                    let (dx, dy) = match delta {
                        mouse::ScrollDelta::Lines { x, y } => (*x, *y),
                        mouse::ScrollDelta::Pixels { x, y } => (*x / 24.0, *y / 24.0),
                    };
                    // Horizontal wheel / trackpad swipe, or Shift + vertical wheel -> PAN!
                    let pan_input = if dx.abs() > 0.01 {
                        dx
                    } else if state.shift_held {
                        dy
                    } else {
                        0.0
                    };
                    if self.can_pan && pan_input.abs() > 0.01 {
                        let pan_step = (self.window_ms as f32 * 0.18 * pan_input) as i64;
                        let new_end = (self.end_ms as i64 - pan_step)
                            .clamp(self.window_ms as i64, self.total_end_ms as i64)
                            as u64;
                        let msg = if new_end >= self.total_end_ms.saturating_sub(250) {
                            ScenarioMsg::LoadChartPanChanged(None)
                        } else {
                            ScenarioMsg::LoadChartPanChanged(Some(new_end))
                        };
                        return Some(Action::publish(send(msg)).and_capture());
                    }
                    // Plain vertical wheel -> ZOOM window (`5s <-> 15s <-> 30s <-> 60s <-> All`).
                    if self.total_end_ms > 5_000 {
                        let steps: &[u64] = &[5, 15, 30, 60, 0];
                        let idx = steps
                            .iter()
                            .position(|&s| s == self.window_secs)
                            .unwrap_or(2);
                        let next_idx = if dy > 0.0 {
                            idx.saturating_sub(1)
                        } else if dy < 0.0 {
                            (idx + 1).min(steps.len() - 1)
                        } else {
                            idx
                        };
                        if next_idx != idx {
                            return Some(
                                Action::publish(send(ScenarioMsg::LoadWindowChanged(
                                    steps[next_idx],
                                )))
                                .and_capture(),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.drag_start.is_some() {
            mouse::Interaction::Grabbing
        } else if self.can_pan && cursor.is_over(bounds) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        let pad_left = 58.0_f32;
        let pad_right = 14.0_f32;
        let pad_top = 14.0_f32;
        let pad_bottom = 14.0_f32;
        let plot_w = (w - pad_left - pad_right).max(1.0);
        let plot_h = (h - pad_top - pad_bottom).max(1.0);
        let baseline = pad_top + plot_h;
        let span_ms = (self.end_ms.saturating_sub(self.start_ms)).max(500) as f32;

        let raw_max = self
            .series
            .iter()
            .flat_map(|s| s.points.iter().map(|p| p.1))
            .fold(0.0_f64, f64::max);
        let top = if raw_max <= 0.0 {
            if self.metric == 3 { 10.0 } else { 1.0 }
        } else {
            raw_max * 1.12
        };

        for step in 0..=3 {
            let frac = step as f32 / 3.0;
            let y = baseline - frac * plot_h;
            frame.stroke(
                &Path::line(Point::new(pad_left, y), Point::new(w - pad_right, y)),
                Stroke::default()
                    .with_color(soft(self.grid, if step == 0 { 0.7 } else { 0.38 }))
                    .with_width(HAIRLINE),
            );
            frame.fill_text(CanvasText {
                content: format_axis_value(self.metric, top * f64::from(frac)),
                position: Point::new(4.0, y - 6.0),
                color: self.text_color,
                size: 10.0.into(),
                font: MONO,
                ..CanvasText::default()
            });
        }

        for ps in &self.series {
            if ps.points.is_empty() {
                continue;
            }
            let screen_pts: Vec<Point> = ps
                .points
                .iter()
                .map(|&(t_ms, v)| {
                    let rx = (t_ms.saturating_sub(self.start_ms)) as f32 / span_ms;
                    let ry = (v / top).clamp(0.0, 1.0) as f32;
                    Point::new(pad_left + rx * plot_w, baseline - ry * plot_h)
                })
                .collect();

            if screen_pts.len() >= 2 {
                let alpha = if self.series.len() == 1 { 0.14 } else { 0.06 };
                frame.fill(&smooth_area_path(&screen_pts, baseline), soft(ps.color, alpha));
                frame.stroke(
                    &smooth_path(&screen_pts),
                    Stroke::default().with_color(ps.color).with_width(2.2),
                );
            }

            if let Some(&last) = screen_pts.last()
                && (self.live || screen_pts.len() == 1)
            {
                frame.fill(&Path::circle(last, 7.0), soft(ps.color, 0.24));
                frame.fill(&Path::circle(last, 3.8), ps.color);
                frame.stroke(
                    &Path::circle(last, 3.8),
                    Stroke::default().with_color(self.dot_border).with_width(1.2),
                );
            }
        }

        if state.drag_start.is_none()
            && let Some(pos) = cursor.position_in(bounds)
            && pos.x >= pad_left
            && pos.x <= w - pad_right
        {
            let ratio = ((pos.x - pad_left) / plot_w).clamp(0.0, 1.0);
            let target_ms = self.start_ms + (ratio * span_ms) as u64;
            let x = pad_left + ratio * plot_w;
            frame.stroke(
                &Path::line(Point::new(x, pad_top), Point::new(x, baseline)),
                Stroke::default()
                    .with_color(soft(self.text_color, 0.5))
                    .with_width(1.0),
            );

            let mut lines = vec![clock(Duration::from_millis(target_ms))];
            for ps in &self.series {
                if let Some(&(_, v)) = ps
                    .points
                    .iter()
                    .min_by_key(|(tm, _)| tm.abs_diff(target_ms))
                {
                    let ry = (v / top).clamp(0.0, 1.0) as f32;
                    let py = baseline - ry * plot_h;
                    frame.fill(&Path::circle(Point::new(x, py), 4.0), ps.color);
                    lines.push(format!("{}: {}", ps.label, format_axis_value(self.metric, v)));
                }
            }
            let tip_w = 216.0_f32;
            let tip_h = (lines.len() as f32 * 16.0 + 14.0).max(36.0);
            let tip_x = if x + tip_w + 12.0 > w {
                x - tip_w - 10.0
            } else {
                x + 10.0
            };
            frame.fill(
                &Path::rounded_rectangle(
                    Point::new(tip_x, pad_top),
                    Size::new(tip_w, tip_h),
                    RADIUS_SM.into(),
                ),
                self.bg_tooltip,
            );
            frame.stroke(
                &Path::rounded_rectangle(
                    Point::new(tip_x, pad_top),
                    Size::new(tip_w, tip_h),
                    RADIUS_SM.into(),
                ),
                Stroke::default().with_color(self.grid).with_width(HAIRLINE),
            );
            for (i, line_txt) in lines.iter().enumerate() {
                frame.fill_text(CanvasText {
                    content: line_txt.clone(),
                    position: Point::new(tip_x + 10.0, pad_top + 8.0 + i as f32 * 16.0),
                    color: self.text_color,
                    size: 10.5.into(),
                    font: MONO,
                    ..CanvasText::default()
                });
            }
        }

        vec![frame.into_geometry()]
    }
}
