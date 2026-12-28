//! Iced renderer for validated declarative extension UI trees (`UiTree`).
//!
//! Extensions never draw freely or touch application state: they emit an
//! arena-indexed [`UiTree`] validated by [`nyawit_extensions::validate_ui_tree`],
//! and this module renders it using the application's theme tokens and
//! components. Any invalid tree (or malformed `canvas` spec) falls back to a
//! safe error card.

use iced::advanced::widget::{Tree, Widget};
use iced::advanced::{Layout, layout, mouse, renderer, text as adv_text};
use iced::widget::{
    Space, checkbox, column, container, progress_bar, row, text, text_input, toggler,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Point, Rectangle, Size};
use nyawit_extensions::{UiDirection, UiNode, UiTree, parse_hex_color, validate_ui_tree};
use serde::Deserialize;

use crate::ui::components::button as btn;
use crate::ui::components::{field, hairline, style_override, tooltip};
use crate::ui::theme::{
    LINE_MD, RADIUS_LG, RADIUS_SM, SPACE_MD, SPACE_XS, TEXT_LG, TEXT_SM, Tokens, UI_FONT,
    UI_FONT_MEDIUM, line,
};

const MAX_CANVAS_OPS: usize = 128;
const MAX_CANVAS_PATH_POINTS: usize = 64;
const MAX_CANVAS_WIDTH: f32 = 1024.0;
const MAX_CANVAS_HEIGHT: f32 = 512.0;
const MAX_TABLE_ROWS: usize = 32;
const MAX_TABLE_COLS: usize = 12;
const MAX_SELECT_OPTIONS: usize = 16;

/// Registered UI slots that `component` extensions are permitted to override.
/// Any slot outside this allowlist is rejected so extensions cannot hijack
/// arbitrary chrome or security surfaces.
pub(crate) const OVERRIDABLE_COMPONENT_SLOTS: &[&str] = &[
    "sidebar.footer",
    "request.banner",
    "response.header",
    "status.badge",
];

/// Returns `true` when `slot` is an approved override target for `component`
/// extensions.
pub(crate) fn is_overridable_slot(slot: &str) -> bool {
    OVERRIDABLE_COMPONENT_SLOTS.contains(&slot)
}

/// Render a declarative `component` extension override into an approved slot.
/// Unapproved slot names render a safe error card instead of drawing.
pub(crate) fn render_component_slot<'a, M: Clone + 'a>(
    t: &'static Tokens,
    slot: &str,
    tree: &'a UiTree,
    on_action: &dyn Fn(String) -> M,
) -> Element<'a, M> {
    if !is_overridable_slot(slot) {
        return error_card(t, format!("Disallowed component slot: {slot}"));
    }
    render_ui_tree(t, tree, on_action)
}

/// Interactive draft-text binding passed when rendering a live extension view
/// whose `input` widgets may emit host-tracked updates before clicking Apply.
pub(crate) struct UiInputBinding<'a, M> {
    pub values: &'a std::collections::BTreeMap<(String, String, String), String>,
    pub extension_id: &'a str,
    pub view_id: &'a str,
    pub on_input: std::rc::Rc<dyn Fn(String, String) -> M + 'a>,
}

/// Render a declarative [`UiTree`] using the active theme `Tokens`.
/// Interactive nodes emit `on_action(action_id)` (or `action_id:value`).
pub(crate) fn render_ui_tree<'a, M: Clone + 'a>(
    t: &'static Tokens,
    tree: &'a UiTree,
    on_action: &dyn Fn(String) -> M,
) -> Element<'a, M> {
    render_ui_tree_interactive(t, tree, on_action, None)
}

/// Render a declarative [`UiTree`] with interactive `input` widgets backed by
/// host-owned draft state.
pub(crate) fn render_ui_tree_interactive<'a, M: Clone + 'a>(
    t: &'static Tokens,
    tree: &'a UiTree,
    on_action: &dyn Fn(String) -> M,
    input_binding: Option<UiInputBinding<'a, M>>,
) -> Element<'a, M> {
    if let Err(error) = validate_ui_tree(tree) {
        return error_card(t, format!("Invalid extension UI tree: {error}"));
    }
    render_node(t, tree, tree.root, on_action, input_binding.as_ref())
}

fn error_card<'a, M: 'a>(t: &'static Tokens, message: String) -> Element<'a, M> {
    container(text(message).size(TEXT_SM).color(t.error_fill))
        .padding(SPACE_MD)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.raised)),
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

fn split_pair(raw: &str) -> (&str, Option<&str>) {
    match raw.split_once('|') {
        Some((left, right)) => (left.trim(), Some(right.trim())),
        None => (raw.trim(), None),
    }
}

fn parse_bool_flag(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "on" | "yes" | "checked"
    )
}

fn parse_progress(raw: &str) -> f32 {
    let trimmed = raw.trim().trim_end_matches('%');
    let Ok(value) = trimmed.parse::<f32>() else {
        return 0.0;
    };
    if !value.is_finite() {
        return 0.0;
    }
    if value > 1.0 {
        (value / 100.0).clamp(0.0, 1.0)
    } else {
        value.clamp(0.0, 1.0)
    }
}

fn render_node<'a, M: Clone + 'a>(
    t: &'static Tokens,
    tree: &'a UiTree,
    idx: u32,
    on_action: &dyn Fn(String) -> M,
    input_binding: Option<&UiInputBinding<'a, M>>,
) -> Element<'a, M> {
    let node: &UiNode = &tree.nodes[idx as usize];
    let overrides = style_override::active();
    match node.kind.as_str() {
        "container" => {
            let children: Vec<Element<'a, M>> = node
                .children
                .iter()
                .map(|&child| render_node(t, tree, child, on_action, input_binding))
                .collect();
            match node.direction {
                UiDirection::Row => row(children).spacing(SPACE_XS).into(),
                UiDirection::Column => column(children).spacing(SPACE_XS).into(),
            }
        }
        "card" => {
            let children: Vec<Element<'a, M>> = node
                .children
                .iter()
                .map(|&child| render_node(t, tree, child, on_action, input_binding))
                .collect();
            let inner: Element<'a, M> = if children.is_empty() {
                text(node.text.as_deref().unwrap_or_default().to_owned())
                    .size(TEXT_SM)
                    .color(t.text)
                    .into()
            } else {
                match node.direction {
                    UiDirection::Row => row(children).spacing(SPACE_MD).into(),
                    UiDirection::Column => column(children).spacing(SPACE_MD).into(),
                }
            };
            let bg = overrides.card_bg.unwrap_or(t.raised);
            let radius = overrides.card_radius.unwrap_or(RADIUS_LG);
            let border_color = overrides.border_color.unwrap_or(t.border);
            let border_width = overrides.border_width.unwrap_or(1.0);
            let pad = (SPACE_MD + SPACE_XS) * overrides.padding_scale.unwrap_or(1.0);
            container(inner)
                .padding(pad)
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(bg)),
                    border: Border {
                        color: border_color,
                        width: border_width,
                        radius: radius.into(),
                    },
                    ..Default::default()
                })
                .into()
        }
        "heading" => text(node.text.as_deref().unwrap_or_default().to_owned())
            .size(TEXT_LG)
            .font(UI_FONT_MEDIUM)
            .line_height(line(LINE_MD))
            .color(t.text)
            .into(),
        "text" => text(node.text.as_deref().unwrap_or_default().to_owned())
            .size(TEXT_SM)
            .color(t.text_muted)
            .into(),
        "badge" => {
            let bg = overrides.badge_bg.unwrap_or(t.accent_soft);
            let radius = overrides.badge_radius.unwrap_or(RADIUS_SM);
            container(
                text(node.text.as_deref().unwrap_or_default().to_owned())
                    .size(TEXT_SM)
                    .color(t.text),
            )
            .padding([2, 8])
            .style(move |_| container::Style {
                background: Some(Background::Color(bg)),
                border: Border {
                    radius: radius.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
        }
        "button" => {
            let label = node.text.as_deref().unwrap_or("Action").to_owned();
            let b = btn::button(t, label, btn::Variant::Secondary, btn::Size::Compact);
            match &node.action_id {
                Some(action_id) => b.on_press(on_action(action_id.clone())).into(),
                None => b.into(),
            }
        }
        "input" => {
            let raw = node.text.as_deref().unwrap_or_default();
            let (placeholder, initial_value) = split_pair(raw);
            let current_value = match (input_binding, node.action_id.as_deref()) {
                (Some(binding), Some(action_id)) => binding
                    .values
                    .get(&(
                        binding.extension_id.to_owned(),
                        binding.view_id.to_owned(),
                        action_id.to_owned(),
                    ))
                    .map(String::as_str)
                    .or(initial_value)
                    .unwrap_or_default(),
                _ => initial_value.unwrap_or_default(),
            };
            let mut input = text_input(placeholder, current_value)
                .size(TEXT_SM)
                .padding([4, 8])
                .style(move |_, status| field::field(t, status));
            if let (Some(binding), Some(action_id)) = (input_binding, node.action_id.as_deref()) {
                let on_input = std::rc::Rc::clone(&binding.on_input);
                let aid = action_id.to_owned();
                input = input.on_input(move |val| on_input(aid.clone(), val));
            }
            match &node.action_id {
                Some(action_id) => {
                    let payload = format!("{action_id}:{current_value}");
                    row![
                        input,
                        btn::button(t, "Apply", btn::Variant::Secondary, btn::Size::Compact)
                            .on_press(on_action(payload)),
                    ]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center)
                    .into()
                }
                None => input.into(),
            }
        }
        "switch" => {
            let raw = node.text.as_deref().unwrap_or_default();
            let (label, state_opt) = split_pair(raw);
            let checked = state_opt.is_some_and(parse_bool_flag);
            let sw = toggler(checked)
                .label(label.to_owned())
                .text_size(TEXT_SM)
                .style(move |_, status| {
                    let hovered = matches!(status, iced::widget::toggler::Status::Hovered { .. });
                    iced::widget::toggler::Style {
                        background: Background::Color(if checked {
                            t.accent_fill
                        } else {
                            t.border_strong
                        }),
                        background_border_width: 0.0,
                        background_border_color: t.border,
                        foreground: Background::Color(if checked {
                            t.on_accent
                        } else if hovered {
                            t.text
                        } else {
                            t.raised
                        }),
                        foreground_border_width: 0.0,
                        foreground_border_color: t.border,
                        text_color: Some(t.text),
                        border_radius: None,
                        padding_ratio: 0.1,
                    }
                });
            match &node.action_id {
                Some(action_id) => {
                    let next = on_action(format!("{action_id}:{}", !checked));
                    sw.on_toggle(move |_| next.clone()).into()
                }
                None => sw.into(),
            }
        }
        "checkbox" => {
            let raw = node.text.as_deref().unwrap_or_default();
            let (label, state_opt) = split_pair(raw);
            let checked = state_opt.is_some_and(parse_bool_flag);
            let cb = checkbox(checked)
                .label(label.to_owned())
                .size(14)
                .text_size(TEXT_SM)
                .style(move |_, status| {
                    let hovered = matches!(status, iced::widget::checkbox::Status::Hovered { .. });
                    iced::widget::checkbox::Style {
                        background: Background::Color(if checked {
                            t.accent_fill
                        } else {
                            t.surface
                        }),
                        icon_color: t.on_accent,
                        border: Border {
                            color: if checked {
                                t.accent_fill
                            } else if hovered {
                                t.text_muted
                            } else {
                                t.border_strong
                            },
                            width: 1.0,
                            radius: 3.0.into(),
                        },
                        text_color: Some(t.text),
                    }
                });
            match &node.action_id {
                Some(action_id) => {
                    let next = on_action(format!("{action_id}:{}", !checked));
                    cb.on_toggle(move |_| next.clone()).into()
                }
                None => cb.into(),
            }
        }
        "select" => {
            let raw = node.text.as_deref().unwrap_or_default();
            let (first, second) = split_pair(raw);
            let (selected, options_csv) = match second {
                Some(opts) => (first, opts),
                None => ("", first),
            };
            let items: Vec<Element<'a, M>> = options_csv
                .split(',')
                .map(str::trim)
                .filter(|opt| !opt.is_empty())
                .take(MAX_SELECT_OPTIONS)
                .map(|opt| {
                    let is_active = opt == selected;
                    let b = btn::button(
                        t,
                        opt.to_owned(),
                        if is_active {
                            btn::Variant::Secondary
                        } else {
                            btn::Variant::Ghost
                        },
                        btn::Size::Compact,
                    );
                    match &node.action_id {
                        Some(action_id) => {
                            b.on_press(on_action(format!("{action_id}:{opt}"))).into()
                        }
                        None => b.into(),
                    }
                })
                .collect();
            row(items).spacing(SPACE_XS).wrap().into()
        }
        "table" => render_table(t, tree, node, on_action, input_binding),
        "progress" => {
            let value = node.text.as_deref().map_or(0.0, parse_progress);
            let bar_bg = t.raised;
            let bar_fill = t.accent_fill;
            progress_bar(0.0..=1.0, value)
                .girth(6.0)
                .style(move |_| progress_bar::Style {
                    background: Background::Color(bar_bg),
                    bar: Background::Color(bar_fill),
                    border: Border {
                        radius: RADIUS_SM.into(),
                        ..Default::default()
                    },
                })
                .into()
        }
        "tooltip" => {
            let raw = node.text.as_deref().unwrap_or_default();
            let (label, hint) = split_pair(raw);
            let target: Element<'a, M> = if let Some(&first_child) = node.children.first() {
                render_node(t, tree, first_child, on_action, input_binding)
            } else {
                text(label.to_owned()).size(TEXT_SM).color(t.text).into()
            };
            let tip_text = hint.unwrap_or(label).to_owned();
            tooltip(t, target, tip_text, None)
        }
        "canvas" => match parse_canvas_spec(node.text.as_deref().unwrap_or_default()) {
            Ok(spec) => Element::new(DeclarativeCanvas { spec, tokens: t }),
            Err(error) => error_card(t, format!("Invalid canvas spec: {error}")),
        },
        "divider" => hairline(t),
        "spacer" => Space::new()
            .width(Length::Fill)
            .height(Length::Shrink)
            .into(),
        _ => Space::new().into(),
    }
}

fn render_table<'a, M: Clone + 'a>(
    t: &'static Tokens,
    tree: &'a UiTree,
    node: &UiNode,
    on_action: &dyn Fn(String) -> M,
    input_binding: Option<&UiInputBinding<'a, M>>,
) -> Element<'a, M> {
    let mut rows: Vec<Element<'a, M>> = Vec::new();
    if !node.children.is_empty() {
        for (i, &child) in node.children.iter().take(MAX_TABLE_ROWS).enumerate() {
            if i > 0 {
                rows.push(hairline(t));
            }
            rows.push(render_node(t, tree, child, on_action, input_binding));
        }
    } else if let Some(raw) = node.text.as_deref() {
        for (row_idx, line_str) in raw.lines().take(MAX_TABLE_ROWS).enumerate() {
            if row_idx > 0 {
                rows.push(hairline(t));
            }
            let cells: Vec<Element<'a, M>> = line_str
                .split('|')
                .take(MAX_TABLE_COLS)
                .map(|cell| {
                    let mut txt = text(cell.trim().to_owned())
                        .size(TEXT_SM)
                        .width(Length::FillPortion(1));
                    txt = if row_idx == 0 {
                        txt.font(UI_FONT_MEDIUM).color(t.text)
                    } else {
                        txt.color(t.text_muted)
                    };
                    txt.into()
                })
                .collect();
            rows.push(row(cells).spacing(SPACE_MD).padding([2, 0]).into());
        }
    }
    container(column(rows).spacing(SPACE_XS))
        .width(Length::Fill)
        .padding(SPACE_XS)
        .style(move |_| container::Style {
            border: Border {
                color: t.border,
                width: 1.0,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// Declarative 2D Canvas (quads + fill_text so wgpu AND tiny-skia render it)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct CanvasSpec {
    #[serde(default = "default_canvas_width")]
    width: f32,
    #[serde(default = "default_canvas_height")]
    height: f32,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    ops: Vec<CanvasOp>,
}

fn default_canvas_width() -> f32 {
    240.0
}

fn default_canvas_height() -> f32 {
    120.0
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum CanvasOp {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        #[serde(default)]
        fill: Option<String>,
        #[serde(default)]
        stroke: Option<String>,
        #[serde(default)]
        stroke_width: Option<f32>,
        #[serde(default)]
        radius: Option<f32>,
    },
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        #[serde(default)]
        fill: Option<String>,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        width: Option<f32>,
    },
    Path {
        points: Vec<[f32; 2]>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        width: Option<f32>,
        #[serde(default)]
        closed: bool,
    },
    Text {
        x: f32,
        y: f32,
        text: String,
        #[serde(default)]
        size: Option<f32>,
        #[serde(default)]
        color: Option<String>,
    },
}

#[derive(Debug, Clone)]
enum ValidOp {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Option<Color>,
        stroke: Color,
        stroke_width: f32,
        radius: f32,
    },
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
        fill: Color,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: Color,
        width: f32,
    },
    Path {
        points: Vec<(f32, f32)>,
        color: Color,
        width: f32,
        closed: bool,
    },
    Text {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        color: Option<Color>,
    },
}

#[derive(Debug, Clone)]
struct ValidCanvasSpec {
    width: f32,
    height: f32,
    background: Option<Color>,
    ops: Vec<ValidOp>,
}

fn check_finite(v: f32, label: &str) -> Result<f32, String> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(format!("{label} must be finite"))
    }
}

fn parse_color_opt(raw: Option<&str>) -> Result<Option<Color>, String> {
    match raw {
        None => Ok(None),
        Some(hex) => parse_hex_color(hex)
            .map(|(r, g, b)| Some(Color::from_rgb8(r, g, b)))
            .ok_or_else(|| format!("invalid hex color {hex:?}")),
    }
}

fn parse_canvas_spec(raw: &str) -> Result<ValidCanvasSpec, String> {
    let spec: CanvasSpec =
        serde_json::from_str(raw).map_err(|e| format!("JSON parse error: {e}"))?;
    if spec.ops.len() > MAX_CANVAS_OPS {
        return Err(format!("too many canvas ops (max {MAX_CANVAS_OPS})"));
    }
    let width = check_finite(spec.width, "width")?.clamp(16.0, MAX_CANVAS_WIDTH);
    let height = check_finite(spec.height, "height")?.clamp(16.0, MAX_CANVAS_HEIGHT);
    let background = parse_color_opt(spec.background.as_deref())?;
    let mut ops = Vec::with_capacity(spec.ops.len());
    for op in spec.ops {
        match op {
            CanvasOp::Rect {
                x,
                y,
                w,
                h,
                fill,
                stroke,
                stroke_width,
                radius,
            } => ops.push(ValidOp::Rect {
                x: check_finite(x, "rect.x")?.clamp(-width, width),
                y: check_finite(y, "rect.y")?.clamp(-height, height),
                w: check_finite(w, "rect.w")?.clamp(0.0, MAX_CANVAS_WIDTH),
                h: check_finite(h, "rect.h")?.clamp(0.0, MAX_CANVAS_HEIGHT),
                fill: parse_color_opt(fill.as_deref())?,
                stroke: parse_color_opt(stroke.as_deref())?.unwrap_or(Color::TRANSPARENT),
                stroke_width: check_finite(stroke_width.unwrap_or(0.0), "rect.stroke_width")?
                    .clamp(0.0, 12.0),
                radius: check_finite(radius.unwrap_or(0.0), "rect.radius")?.clamp(0.0, 128.0),
            }),
            CanvasOp::Circle { cx, cy, r, fill } => ops.push(ValidOp::Circle {
                cx: check_finite(cx, "circle.cx")?.clamp(-width, width),
                cy: check_finite(cy, "circle.cy")?.clamp(-height, height),
                r: check_finite(r, "circle.r")?.clamp(0.5, MAX_CANVAS_HEIGHT),
                fill: parse_color_opt(fill.as_deref())?.unwrap_or(Color::WHITE),
            }),
            CanvasOp::Line {
                x1,
                y1,
                x2,
                y2,
                color,
                width: lw,
            } => ops.push(ValidOp::Line {
                x1: check_finite(x1, "line.x1")?.clamp(-width, width),
                y1: check_finite(y1, "line.y1")?.clamp(-height, height),
                x2: check_finite(x2, "line.x2")?.clamp(-width, width),
                y2: check_finite(y2, "line.y2")?.clamp(-height, height),
                color: parse_color_opt(color.as_deref())?.unwrap_or(Color::WHITE),
                width: check_finite(lw.unwrap_or(1.5), "line.width")?.clamp(0.5, 16.0),
            }),
            CanvasOp::Path {
                points,
                color,
                width: lw,
                closed,
            } => {
                if points.len() > MAX_CANVAS_PATH_POINTS {
                    return Err(format!("path exceeds {MAX_CANVAS_PATH_POINTS} points"));
                }
                let mut valid_pts = Vec::with_capacity(points.len());
                for pt in points {
                    valid_pts.push((
                        check_finite(pt[0], "path.x")?.clamp(-width, width),
                        check_finite(pt[1], "path.y")?.clamp(-height, height),
                    ));
                }
                ops.push(ValidOp::Path {
                    points: valid_pts,
                    color: parse_color_opt(color.as_deref())?.unwrap_or(Color::WHITE),
                    width: check_finite(lw.unwrap_or(1.5), "path.width")?.clamp(0.5, 16.0),
                    closed,
                });
            }
            CanvasOp::Text {
                x,
                y,
                text,
                size,
                color,
            } => ops.push(ValidOp::Text {
                x: check_finite(x, "text.x")?.clamp(-width, width),
                y: check_finite(y, "text.y")?.clamp(-height, height),
                text: text.chars().take(128).collect(),
                size: check_finite(size.unwrap_or(TEXT_SM), "text.size")?.clamp(8.0, 48.0),
                color: parse_color_opt(color.as_deref())?,
            }),
        }
    }
    Ok(ValidCanvasSpec {
        width,
        height,
        background,
        ops,
    })
}

struct DeclarativeCanvas {
    spec: ValidCanvasSpec,
    tokens: &'static Tokens,
}

#[allow(clippy::too_many_arguments)]
fn draw_segment<Renderer: renderer::Renderer>(
    renderer: &mut Renderer,
    origin: Point,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    color: Color,
    width: f32,
) {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len = (dx * dx + dy * dy).sqrt();
    let steps = (len / (width * 0.5).max(0.5)).ceil().clamp(1.0, 256.0) as usize;
    let half = width * 0.5;
    for i in 0..=steps {
        let f = i as f32 / steps as f32;
        let px = origin.x + x1 + dx * f - half;
        let py = origin.y + y1 + dy * f - half;
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: px,
                    y: py,
                    width,
                    height: width,
                },
                border: Border {
                    radius: half.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            Background::Color(color),
        );
    }
}

impl<M, Theme, Renderer> Widget<M, Theme, Renderer> for DeclarativeCanvas
where
    Renderer: renderer::Renderer + adv_text::Renderer<Font = iced::Font>,
{
    fn size(&self) -> Size<Length> {
        Size::new(
            Length::Fixed(self.spec.width),
            Length::Fixed(self.spec.height),
        )
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(
            limits,
            Length::Fixed(self.spec.width),
            Length::Fixed(self.spec.height),
        )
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
        let area = layout.bounds();
        let origin = Point::new(area.x, area.y);
        let bg = self.spec.background.unwrap_or(self.tokens.raised);
        renderer.fill_quad(
            renderer::Quad {
                bounds: area,
                border: Border {
                    color: self.tokens.border,
                    width: 1.0,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            },
            Background::Color(bg),
        );
        renderer.with_layer(area, |renderer| {
            for op in &self.spec.ops {
                match op {
                    ValidOp::Rect {
                        x,
                        y,
                        w,
                        h,
                        fill,
                        stroke,
                        stroke_width,
                        radius,
                    } => {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle {
                                    x: origin.x + *x,
                                    y: origin.y + *y,
                                    width: *w,
                                    height: *h,
                                },
                                border: Border {
                                    color: *stroke,
                                    width: *stroke_width,
                                    radius: (*radius).into(),
                                },
                                ..Default::default()
                            },
                            Background::Color(fill.unwrap_or(Color::TRANSPARENT)),
                        );
                    }
                    ValidOp::Circle { cx, cy, r, fill } => {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle {
                                    x: origin.x + *cx - *r,
                                    y: origin.y + *cy - *r,
                                    width: *r * 2.0,
                                    height: *r * 2.0,
                                },
                                border: Border {
                                    radius: (*r).into(),
                                    ..Default::default()
                                },
                                ..Default::default()
                            },
                            Background::Color(*fill),
                        );
                    }
                    ValidOp::Line {
                        x1,
                        y1,
                        x2,
                        y2,
                        color,
                        width,
                    } => draw_segment(renderer, origin, *x1, *y1, *x2, *y2, *color, *width),
                    ValidOp::Path {
                        points,
                        color,
                        width,
                        closed,
                    } => {
                        for pair in points.windows(2) {
                            draw_segment(
                                renderer, origin, pair[0].0, pair[0].1, pair[1].0, pair[1].1,
                                *color, *width,
                            );
                        }
                        if *closed && points.len() >= 3 {
                            let first = points[0];
                            let last = points[points.len() - 1];
                            draw_segment(
                                renderer, origin, last.0, last.1, first.0, first.1, *color, *width,
                            );
                        }
                    }
                    ValidOp::Text {
                        x,
                        y,
                        text,
                        size,
                        color,
                    } => {
                        renderer.fill_text(
                            adv_text::Text {
                                content: text.clone(),
                                bounds: Size::new(area.width, *size * 1.4),
                                size: iced::Pixels(*size),
                                line_height: adv_text::LineHeight::Relative(1.2),
                                font: UI_FONT,
                                align_x: adv_text::Alignment::Default,
                                align_y: iced::alignment::Vertical::Top,
                                shaping: adv_text::Shaping::Advanced,
                                wrapping: adv_text::Wrapping::None,
                            },
                            Point::new(origin.x + *x, origin.y + *y),
                            color.unwrap_or(self.tokens.text),
                            area,
                        );
                    }
                }
            }
        });
    }
}

/// Render an installed extension's static contribution points (`commands`,
/// `views`, `settings`) and recent `host.log` diagnostic output lines.
pub(crate) fn render_extension_extras<'a, M: 'a>(
    t: &'static Tokens,
    manifest: Option<&nyawit_extensions::Manifest>,
    logs: &[(String, String)],
) -> Element<'a, M> {
    let mut parts: Vec<Element<'a, M>> = Vec::new();
    if let Some(manifest) = manifest {
        if !manifest.commands.is_empty() {
            parts.push(
                text("Contributed Commands")
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text)
                    .into(),
            );
            for cmd in &manifest.commands {
                let line = cmd.category.as_deref().map_or_else(
                    || format!("{} ({})", cmd.title, cmd.id),
                    |cat| format!("{cat}: {} ({})", cmd.title, cmd.id),
                );
                parts.push(text(line).size(TEXT_SM).color(t.text_muted).into());
            }
        }
        if !manifest.views.is_empty() {
            parts.push(
                text("Contributed Views")
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text)
                    .into(),
            );
            for view in &manifest.views {
                parts.push(
                    text(format!("{} [{}]", view.title, view.location))
                        .size(TEXT_SM)
                        .color(t.text_muted)
                        .into(),
                );
            }
        }
        if !manifest.settings.is_empty() {
            parts.push(
                text("Settings Schema")
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text)
                    .into(),
            );
            for setting in &manifest.settings {
                let default = setting.default.as_deref().unwrap_or("—");
                parts.push(
                    text(format!(
                        "{} ({}: {}, default: {default})",
                        setting.title, setting.key, setting.setting_type
                    ))
                    .size(TEXT_SM)
                    .color(t.text_muted)
                    .into(),
                );
            }
        }
    }
    if !logs.is_empty() {
        parts.push(
            text("Extension Output Log")
                .size(TEXT_SM)
                .font(UI_FONT_MEDIUM)
                .color(t.text)
                .into(),
        );
        for (level, message) in logs.iter().rev().take(20).rev() {
            parts.push(
                text(format!("[{level}] {message}"))
                    .size(TEXT_SM)
                    .color(t.text_subtle)
                    .into(),
            );
        }
    }
    if parts.is_empty() {
        return Space::new().into();
    }
    container(column(parts).spacing(SPACE_XS))
        .padding(SPACE_MD)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.raised)),
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(kind: &str, text: &str, action_id: Option<&str>) -> UiNode {
        UiNode {
            kind: kind.to_owned(),
            text: Some(text.to_owned()),
            action_id: action_id.map(str::to_owned),
            direction: UiDirection::Row,
            children: vec![],
        }
    }

    #[test]
    fn renderer_builds_element_for_valid_and_invalid_trees() {
        let t = crate::ui::theme::Tokens::for_theme(0);
        let canvas_json = r##"{"width":200,"height":80,"background":"#18241a","ops":[{"op":"rect","x":8,"y":8,"w":40,"h":20,"fill":"#7fb069","radius":4},{"op":"circle","cx":80,"cy":40,"r":12,"fill":"#d9a441"},{"op":"line","x1":100,"y1":10,"x2":180,"y2":60,"color":"#e6f0e4","width":2},{"op":"path","points":[[10,60],[50,40],[90,70]],"color":"#8fce6e","closed":true},{"op":"text","x":10,"y":62,"text":"OK","size":12,"color":"#e6f0e4"}]}"##;
        let tree = UiTree {
            root: 0,
            nodes: vec![
                UiNode {
                    kind: "card".to_owned(),
                    text: None,
                    action_id: None,
                    direction: UiDirection::Column,
                    children: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
                },
                leaf("heading", "Panel", None),
                leaf("button", "Run", Some("run")),
                leaf("input", "Token|abc", Some("token")),
                leaf("switch", "Auto|true", Some("auto")),
                leaf("checkbox", "Verify|false", Some("verify")),
                leaf("select", "Beta|Alpha,Beta,Gamma", Some("channel")),
                leaf("table", "Name|Status\napi|200\ndb|ok", None),
                leaf("progress", "65%", None),
                leaf("tooltip", "Hover|Details", None),
                leaf("canvas", canvas_json, None),
            ],
        };
        let on_action = |action: String| action;
        let _el = render_ui_tree(t, &tree, &on_action);

        let bad = UiTree {
            root: 0,
            nodes: vec![],
        };
        let _fallback = render_ui_tree(t, &bad, &on_action);
        assert!(is_overridable_slot("sidebar.footer"));
        assert!(!is_overridable_slot("chrome.security"));
        let _allowed_slot = render_component_slot(t, "request.banner", &tree, &on_action);
        let _blocked_slot = render_component_slot(t, "chrome.security", &tree, &on_action);
        let logs = vec![("info".to_owned(), "extension booted".to_owned())];
        let _extras: Element<'_, String> = render_extension_extras(t, None, &logs);
    }

    #[test]
    fn canvas_spec_validates_and_clamps_bounds() {
        let valid = parse_canvas_spec(
            r##"{"width":9999,"height":-5,"ops":[{"op":"circle","cx":10,"cy":10,"r":5,"fill":"#ff00aa"}]}"##,
        )
        .expect("clamps cleanly");
        assert_eq!(valid.width, MAX_CANVAS_WIDTH);
        assert_eq!(valid.height, 16.0);
        assert!(parse_canvas_spec("not json").is_err());
        assert!(
            parse_canvas_spec(r#"{"ops":[{"op":"circle","cx":0,"cy":0,"r":5,"fill":"red"}]}"#)
                .is_err()
        );
        let too_many = serde_json::json!({
            "ops": (0..=MAX_CANVAS_OPS)
                .map(|_| serde_json::json!({"op":"circle","cx":1,"cy":1,"r":1}))
                .collect::<Vec<_>>()
        });
        assert!(parse_canvas_spec(&too_many.to_string()).is_err());
    }
}
