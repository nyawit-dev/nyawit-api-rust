//! Colouring and hover for `{{variables}}` wherever they substitute:
//! the URL bar, params, headers, auth fields, form fields, the body
//! editors, bulk editors, and the example tab's request surfaces.
//!
//! A name the layered resolution (workspace global, collection
//! variables, the collection's folder environments, the active
//! environment, `process.env.*`, dynamic tokens — what a send would
//! use) resolves gets the accent, an unknown name a calm clear red, so
//! a typo is visible before sending. The settings carry each name's
//! raw value, secret flag, and winning source, so hovering a span can
//! show Bruno's popover (name, value, scope) and edit it in place.
//!
//! Colouring is single-draw wherever the surface allows it: the
//! `text_editor` highlighter, the Nyawit editor's own segment merge,
//! and `rich_text` spans for read-only text each paint a variable
//! once, in its variable colour, with no syntax-coloured ghost
//! behind it. Only single-line `text_input`s have no span colouring
//! of their own in iced, so their spans are redrawn over the field
//! with a paragraph built exactly as the input builds its own —
//! same shaping, line height, and anchor — landing on the input's
//! glyphs pixel for pixel. The overlay otherwise delegates
//! everything — focus, editing, paste, IME — to the field
//! underneath, and watches the pointer for hover hits.

use std::collections::BTreeMap;
use std::ops::Range;

use iced::advanced::text::highlighter::{Format, Highlighter};
use iced::advanced::text::{Paragraph as _, Renderer as _};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer, text};
use iced::widget::text_editor as editor_widget;
use iced::{Color, Element, Event, Font, Length, Padding, Pixels, Point, Rectangle, Size, Vector};

use crate::domain::collection::Collection;
use crate::domain::environment::{AppEnvironment, is_global_environment};
use crate::message::{
    Message, ResolvedVariable, VariableEnvironmentKind, VariableHoverHit, VariableMsg,
    VariableSource,
};
use crate::ui::theme::Tokens;

/// Dynamic tokens, generated fresh at every reference (mirrors
/// `nyawit_core::template`).
/// Whether `name` is a dynamic/faker token (the core catalog is the
/// single source of truth, so highlighting never lags generation).
pub fn is_dynamic_token(name: &str) -> bool {
    nyawit_core::template::is_dynamic_token(name)
}

/// Which names resolve to what, and the two colours a `{{variable}}`
/// can take. Entries are the winning layer per name, in the same
/// precedence `merged_variables_scoped` applies, plus `process.env.*`
/// on top (as `with_process_env` injects it after the merge).
#[derive(Debug, Clone, PartialEq)]
pub struct VariableSettings {
    resolved: Color,
    unresolved: Color,
    entries: BTreeMap<String, ResolvedVariable>,
}

/// Builds the settings from the resolution layers, lowest first:
/// global scope, collection variables, the collection's folder
/// environments, the active environment, then `process.env.*`.
/// Disabled variables never enter a layer, exactly as a send sees it.
pub fn settings_from_layers(
    global: Option<&AppEnvironment>,
    collection: Option<&Collection>,
    scoped: &[&AppEnvironment],
    active: Option<&AppEnvironment>,
    process_env: &std::collections::HashMap<String, String>,
    t: &Tokens,
) -> VariableSettings {
    let mut entries: BTreeMap<String, ResolvedVariable> = BTreeMap::new();
    let active_is_global = active.is_some_and(is_global_environment);
    match global {
        Some(global) => extend_env(&mut entries, global, VariableEnvironmentKind::Global),
        None if active_is_global => {
            extend_env(
                &mut entries,
                active.expect("checked above"),
                VariableEnvironmentKind::Global,
            );
        }
        None => {}
    }
    if let Some(collection) = collection {
        for (name, value) in &collection.variables {
            entries.insert(
                name.clone(),
                ResolvedVariable {
                    // Collection/folder secrets are folded into
                    // `variables` by the caller, names kept in
                    // `defaults.secret_variables`.
                    secret: is_secret(
                        name,
                        value,
                        collection.defaults.secret_variables.contains_key(name),
                    ),
                    value: Some(value.clone()),
                    source: VariableSource::Collection {
                        id: collection.id.clone(),
                        name: collection.name.clone(),
                    },
                },
            );
        }
    }
    for env in scoped {
        if is_global_environment(env) {
            continue;
        }
        extend_env(&mut entries, env, VariableEnvironmentKind::Folder);
    }
    if let Some(active) = active.filter(|active| !is_global_environment(active)) {
        extend_env(&mut entries, active, VariableEnvironmentKind::Active);
    }
    for (key, value) in process_env {
        entries.insert(
            format!("process.env.{key}"),
            ResolvedVariable {
                secret: true,
                value: Some(value.clone()),
                source: VariableSource::ProcessEnv,
            },
        );
    }
    VariableSettings {
        resolved: t.accent_text,
        unresolved: unresolved_color(t),
        entries,
    }
}

/// The red an unresolved `{{variable}}` takes, everywhere variable
/// highlighting applies (URL, params, headers, auth, body, form,
/// GraphQL). A clear red, but deeper and calmer than the status
/// error red: a long unresolved token in a JSON body read as a
/// glaring pink-red strip that hurt to look at. On dark themes
/// #d94f4f keeps ~4.8:1 contrast on the canvas; light themes keep
/// the already-deep error red.
pub fn unresolved_color(t: &Tokens) -> Color {
    if t.dark {
        Color::from_rgb(0.851, 0.310, 0.310) // #d94f4f
    } else {
        t.status.error
    }
}

fn extend_env(
    entries: &mut BTreeMap<String, ResolvedVariable>,
    env: &AppEnvironment,
    kind: VariableEnvironmentKind,
) {
    for (name, value) in &env.variables {
        if !env.var_enabled(name) {
            continue;
        }
        let marked_secret = env.var_meta.get(name).is_some_and(|meta| meta.secret);
        entries.insert(
            name.clone(),
            ResolvedVariable {
                secret: is_secret(name, value, marked_secret),
                value: Some(value.clone()),
                source: VariableSource::Environment {
                    id: env.id.clone(),
                    name: env.name.clone(),
                    kind,
                },
            },
        );
    }
}

/// A value stays masked when Bruno marked it secret, or when its name
/// is a credential name holding a literal — the same rule the file
/// writers use to keep it out of committed files.
fn is_secret(name: &str, value: &str, marked_secret: bool) -> bool {
    marked_secret
        || (nyawit_core::secrets::is_credential_name(name)
            && nyawit_core::secrets::is_secret_value(value))
}

impl VariableSettings {
    fn color(&self, resolved: bool) -> Color {
        if resolved {
            self.resolved
        } else {
            self.unresolved
        }
    }

    /// How `name` resolves: a dynamic token first (it wins over every
    /// layer), then the winning entry, else unknown.
    pub fn resolve(&self, name: &str) -> ResolvedVariable {
        if is_dynamic_token(name) {
            return ResolvedVariable {
                value: None,
                secret: false,
                source: VariableSource::Dynamic,
            };
        }
        self.entries.get(name).cloned().unwrap_or(ResolvedVariable {
            value: None,
            secret: false,
            source: VariableSource::Unknown,
        })
    }

    /// The value a send would substitute for `name`, recursively
    /// expanded through the other entries; `None` for dynamic and
    /// unknown names. A value that references a secret entry counts
    /// as secret itself, so the popover never expands one into view.
    pub fn expanded(&self, name: &str) -> Option<(String, bool)> {
        let resolved = self.resolve(name);
        let raw = resolved.value?;
        let env = AppEnvironment {
            id: String::new(),
            name: String::new(),
            variables: self
                .entries
                .iter()
                .filter_map(|(key, entry)| entry.value.clone().map(|value| (key.clone(), value)))
                .collect(),
            is_active: false,
            var_meta: Default::default(),
            extends: None,
        };
        let expanded = nyawit_core::template::substitute(&raw, Some(&env));
        Some((
            expanded,
            self.is_tainted(name, &mut std::collections::BTreeSet::new()),
        ))
    }

    /// Whether expanding `name` can reveal a secret, following
    /// references transitively (`a = {{b}}`, `b = {{api_token}}`).
    /// Cycles terminate: a name already on the path adds nothing new.
    fn is_tainted(&self, name: &str, seen: &mut std::collections::BTreeSet<String>) -> bool {
        if !seen.insert(name.to_owned()) {
            return false;
        }
        let resolved = self.resolve(name);
        if resolved.secret {
            return true;
        }
        let Some(raw) = resolved.value else {
            return false;
        };
        variable_names(&raw)
            .iter()
            .any(|referenced| self.is_tainted(referenced, seen))
    }

    /// The coloured spans of one line of text, with their names.
    pub(crate) fn spans(&self, line: &str) -> Vec<Span> {
        variable_spans(line)
            .into_iter()
            .map(|(range, name)| {
                let resolved = is_dynamic_token(&name) || self.entries.contains_key(&name);
                Span {
                    range,
                    name,
                    color: self.color(resolved),
                }
            })
            .collect()
    }
}

/// One `{{name}}` span in a line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Span {
    pub(crate) range: Range<usize>,
    pub(crate) name: String,
    pub(crate) color: Color,
}

/// `{{name}}` spans in `line` with their trimmed names; mirrors the
/// template engine: whitespace inside the braces is ignored, a name
/// holds no braces, unclosed braces stay plain.
pub fn variable_spans(line: &str) -> Vec<(Range<usize>, String)> {
    let mut spans = Vec::new();
    let mut rest = line;
    let mut base = 0usize;
    while let Some(open) = rest.find("{{") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else { break };
        let inner = &after[..close];
        if inner.contains('{') || inner.contains('}') {
            // Not a placeholder; keep scanning past this opening.
            base += open + 2;
            rest = after;
            continue;
        }
        spans.push((
            base + open..base + open + 2 + close + 2,
            inner.trim().to_owned(),
        ));
        base += open + 2 + close + 2;
        rest = &rest[open + 2 + close + 2..];
    }
    spans
}

/// Every variable name `text` references, in order.
fn variable_names(text: &str) -> Vec<String> {
    variable_spans(text)
        .into_iter()
        .map(|(_, name)| name)
        .collect()
}

/// The hover message every field publishes: a hit, or leaving.
pub fn hover_message(hit: Option<VariableHoverHit>, left: Option<VariableHoverHit>) -> Message {
    Message::Variable(VariableMsg::Hovered { hit, left })
}

/// The `text_editor` highlighter: one line at a time, like the URL bar.
pub struct Variables {
    settings: VariableSettings,
    line: usize,
}

impl Highlighter for Variables {
    type Settings = VariableSettings;
    type Highlight = Color;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, Color)>;

    fn new(settings: &Self::Settings) -> Self {
        Self {
            settings: settings.clone(),
            line: 0,
        }
    }

    fn update(&mut self, settings: &Self::Settings) {
        self.settings = settings.clone();
        self.line = 0;
    }

    fn change_line(&mut self, line: usize) {
        self.line = self.line.min(line);
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        self.line += 1;
        self.settings
            .spans(line)
            .into_iter()
            .map(|span| (span.range, span.color))
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn current_line(&self) -> usize {
        self.line
    }
}

/// Applies the variable highlighter to a `text_editor`.
pub fn highlight<'a, M>(
    editor: editor_widget::TextEditor<'a, text::highlighter::PlainText, M>,
    settings: &VariableSettings,
) -> editor_widget::TextEditor<'a, Variables, M> {
    editor.highlight_with::<Variables>(settings.clone(), |color, _theme| Format {
        color: Some(*color),
        font: None,
    })
}

/// A span's rectangle relative to its field's bounds.
#[derive(Debug, Clone, PartialEq)]
struct HoverSpan {
    name: String,
    rect: Rectangle,
}

/// The hover span at `point` (field-relative), if any.
fn span_at(spans: &[HoverSpan], point: Point) -> Option<&HoverSpan> {
    spans.iter().find(|span| span.rect.contains(point))
}

/// A field with its variable spans redrawn over it, and hover hits
/// published while the pointer rests on a span. `font`, `size` and
/// `padding` must be the ones the input itself was built with, so the
/// redrawn glyphs land exactly on the input's own.
///
/// A value wider than the field is left plain: the input scrolls it
/// sideways by an offset only it knows, and a misplaced span is worse
/// than an uncoloured one.
pub fn input<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    value: &str,
    font: Font,
    size: f32,
    padding: Padding,
    settings: &VariableSettings,
    on_hover: impl Fn(Option<VariableHoverHit>, Option<VariableHoverHit>) -> M + 'a,
) -> Element<'a, M> {
    // Always wrapped, spans or not: typing the first `{{` must not
    // change the widget type in this slot, or iced rebuilds the
    // input's state and the field loses focus mid-keystroke.
    let spans = settings.spans(value);
    let value = value.to_owned();
    let hover_spans: Vec<HoverSpan> = spans
        .iter()
        .map(|span| {
            let x = padding.left + measure(&value[..span.range.start], font, size);
            let width = measure(&value[span.range.clone()], font, size);
            HoverSpan {
                name: span.name.clone(),
                rect: Rectangle {
                    x,
                    y: 0.0,
                    width,
                    height: f32::MAX,
                },
            }
        })
        .collect();
    let total = measure(&value, font, size);
    overlay(
        content,
        move |renderer, bounds| {
            let inner = bounds.width - padding.left - padding.right;
            if total > inner {
                return;
            }
            let clip = Rectangle {
                x: bounds.x + padding.left,
                width: inner,
                ..bounds
            };
            // Redraw each span exactly as `text_input` draws its
            // value: Advanced shaping, 1.3 line height, the line
            // centre one half line below the padding origin (the
            // input's text node is one line tall there, however tall
            // the row around it is), so the coloured glyphs land on
            // the input's own glyphs instead of beside them.
            let line_y = bounds.y + padding.top + size * 1.3 / 2.0;
            for span in &spans {
                let x = bounds.x + padding.left + measure(&value[..span.range.start], font, size);
                renderer.fill_text(
                    text::Text {
                        content: value[span.range.clone()].to_owned(),
                        bounds: Size::new(inner, size * 1.3),
                        size: Pixels(size),
                        line_height: text::LineHeight::Relative(1.3),
                        font,
                        align_x: text::Alignment::Default,
                        align_y: iced::alignment::Vertical::Center,
                        shaping: text::Shaping::Advanced,
                        wrapping: text::Wrapping::None,
                    },
                    Point::new(x, line_y),
                    span.color,
                    clip,
                );
            }
        },
        Hover {
            spans: Box::new(move |bounds| {
                if total > bounds.width - padding.left - padding.right {
                    Vec::new()
                } else {
                    hover_spans.clone()
                }
            }),
            on_hover: Box::new(on_hover),
        },
    )
}

/// A masked field (auth secrets): spans are never redrawn — that
/// would unmask the literal text — but hover still works, mapped
/// over the bullet glyphs the mask draws, one per grapheme.
pub fn secure_input<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    value: &str,
    font: Font,
    size: f32,
    padding: Padding,
    settings: &VariableSettings,
    on_hover: impl Fn(Option<VariableHoverHit>, Option<VariableHoverHit>) -> M + 'a,
) -> Element<'a, M> {
    // Always wrapped (see `input`): the shape must not change when
    // the first `{{` lands, or focus is lost.
    let spans = settings.spans(value);
    let bullet = measure("•", font, size);
    let graphemes = |text: &str| text.chars().count() as f32;
    let hover_spans: Vec<HoverSpan> = spans
        .iter()
        .map(|span| HoverSpan {
            name: span.name.clone(),
            rect: Rectangle {
                x: padding.left + graphemes(&value[..span.range.start]) * bullet,
                y: 0.0,
                width: graphemes(&value[span.range.clone()]) * bullet,
                height: f32::MAX,
            },
        })
        .collect();
    let total = graphemes(value) * bullet;
    overlay(
        content,
        |_, _| {},
        Hover {
            spans: Box::new(move |bounds| {
                if total > bounds.width - padding.left - padding.right {
                    Vec::new()
                } else {
                    hover_spans.clone()
                }
            }),
            on_hover: Box::new(on_hover),
        },
    )
}

/// The Nyawit editor (body, GraphQL, form viewer, example body):
/// the editor colours variable spans inside its own draw pass (see
/// `NyawitEditor::view_with_variables`), so this overlay only maps
/// the pointer for hover and paints nothing.
pub fn nyawit_editor<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    editor: &crate::ui::widgets::nyawit_editor::NyawitEditor,
    settings: &VariableSettings,
    on_hover: impl Fn(Option<VariableHoverHit>, Option<VariableHoverHit>) -> M + 'a,
) -> Element<'a, M> {
    let geometry = editor.variable_geometry();
    let mut hover_spans: Vec<HoverSpan> = Vec::new();
    for line in &geometry {
        for span in settings.spans(&line.text) {
            let x = line.x + line.char_width * visual_columns(&line.text[..span.range.start]);
            let width = line.char_width * visual_columns(&line.text[span.range.clone()]);
            hover_spans.push(HoverSpan {
                name: span.name,
                rect: Rectangle {
                    x,
                    y: line.y,
                    width,
                    height: line.height,
                },
            });
        }
    }
    // Always wrapped (see `input`).
    overlay(
        content,
        |_, _| {},
        Hover {
            spans: Box::new(move |bounds| {
                hover_spans
                    .iter()
                    .filter(|span| {
                        span.rect.y + span.rect.height >= 0.0 && span.rect.y <= bounds.height
                    })
                    .cloned()
                    .collect()
            }),
            on_hover: Box::new(on_hover),
        },
    )
}

/// Read-only text with variable spans coloured in a single
/// `rich_text` draw — no glyph is painted twice — plus hover.
/// Replaces the old text-plus-redraw overlay on read-only surfaces
/// (example URL and headers, capped value previews).
pub fn read_only<'a, M: 'a>(
    value: &str,
    font: Font,
    size: f32,
    color: Color,
    wrapping: text::Wrapping,
    settings: &VariableSettings,
    on_hover: impl Fn(Option<VariableHoverHit>, Option<VariableHoverHit>) -> M + 'a,
) -> Element<'a, M> {
    let spans = settings.spans(value);
    let mut fragments: Vec<iced::widget::text::Span<'static, (), Font>> = Vec::new();
    let mut covered = 0usize;
    for span in &spans {
        if span.range.start > covered {
            fragments.push(
                iced::widget::span(value[covered..span.range.start].to_owned())
                    .font(font)
                    .color(color),
            );
        }
        fragments.push(
            iced::widget::span(value[span.range.clone()].to_owned())
                .font(font)
                .color(span.color),
        );
        covered = span.range.end;
    }
    if covered < value.len() {
        fragments.push(
            iced::widget::span(value[covered..].to_owned())
                .font(font)
                .color(color),
        );
    }
    if fragments.is_empty() {
        fragments.push(iced::widget::span(String::new()).font(font).color(color));
    }
    let content = iced::widget::rich_text(fragments)
        .size(size)
        .font(font)
        .color(color)
        .wrapping(wrapping)
        .width(Length::Fill);
    // Always wrapped (see `input`).
    let hover_spans: Vec<HoverSpan> = spans
        .iter()
        .map(|span| HoverSpan {
            name: span.name.clone(),
            rect: Rectangle {
                x: measure(&value[..span.range.start], font, size),
                y: 0.0,
                width: measure(&value[span.range.clone()], font, size),
                height: f32::MAX,
            },
        })
        .collect();
    overlay(
        content,
        |_, _| {},
        Hover {
            spans: Box::new(move |_| hover_spans.clone()),
            on_hover: Box::new(on_hover),
        },
    )
}

/// Visual columns of `text` with tabs expanded to multiples of four,
/// as the Nyawit editor lays them out.
fn visual_columns(text: &str) -> f32 {
    let mut col = 0usize;
    for ch in text.chars() {
        col = if ch == '\t' {
            (col / 4 + 1) * 4
        } else {
            col + 1
        };
    }
    col as f32
}

/// A `text_editor` field (URL bar, bulk editors) with hover over its
/// spans. The highlighter already colours them; this overlay only
/// maps the pointer. Geometry is exact while the whole text fits the
/// field: a longer text scrolls inside the editor by an offset only
/// it knows, so hover stays off then (the colours remain).
/// The layout a `text_editor` field was built with, so hover
/// rectangles land on its glyphs.
#[derive(Debug, Clone, Copy)]
pub struct TextEditorGeometry {
    pub font: Font,
    pub size: f32,
    pub padding: Padding,
    pub wrapping: bool,
}

pub fn text_editor<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    text: &str,
    geometry: TextEditorGeometry,
    settings: &VariableSettings,
    on_hover: impl Fn(Option<VariableHoverHit>, Option<VariableHoverHit>) -> M + 'a,
) -> Element<'a, M> {
    let TextEditorGeometry {
        font,
        size,
        padding,
        wrapping,
    } = geometry;
    // Always wrapped (see `input`): the URL bar must keep focus
    // while `{{` is being typed into it.
    let text = text.to_owned();
    let settings = settings.clone();
    overlay(
        content,
        |_, _| {},
        Hover {
            spans: Box::new(move |bounds| {
                text_editor_spans(&text, &settings, font, size, padding, wrapping, bounds)
            }),
            on_hover: Box::new(on_hover),
        },
    )
}

/// Span rectangles for a `text_editor`, simulating its line layout:
/// logical lines, each wrapped greedily at the inner width when
/// `wrapping` (the mono font makes the simulation exact for the
/// fields that use it), 1.3 line height. Empty when the laid-out
/// text overflows the field, where the editor would scroll.
fn text_editor_spans(
    text: &str,
    settings: &VariableSettings,
    font: Font,
    size: f32,
    padding: Padding,
    wrapping: bool,
    bounds: Rectangle,
) -> Vec<HoverSpan> {
    let inner_width = bounds.width - padding.left - padding.right;
    let inner_height = bounds.height - padding.top - padding.bottom;
    if inner_width <= 0.0 || inner_height <= 0.0 {
        return Vec::new();
    }
    let line_height = size * 1.3;
    let mut out = Vec::new();
    let mut row = 0usize;
    for line in text.split('\n') {
        let rows = wrapped_rows(line, font, size, inner_width, wrapping);
        let Some(rows) = rows else {
            return Vec::new();
        };
        for span in settings.spans(line) {
            // Which wrapped row holds the span's start, and its x there.
            let mut placed = None;
            for (index, range) in rows.iter().enumerate() {
                if range.contains(&span.range.start)
                    || (span.range.start == range.end && index + 1 == rows.len())
                {
                    placed = Some((index, range.clone()));
                    break;
                }
            }
            let Some((index, range)) = placed else {
                continue;
            };
            if span.range.end > range.end {
                // The span itself wraps; its first row still hovers.
            }
            let x = padding.left + measure(&line[range.start..span.range.start], font, size);
            let width = measure(
                &line[span.range.start..span.range.end.min(range.end)],
                font,
                size,
            );
            out.push(HoverSpan {
                name: span.name,
                rect: Rectangle {
                    x,
                    y: padding.top + (row + index) as f32 * line_height,
                    width,
                    height: line_height,
                },
            });
        }
        row += rows.len();
    }
    if row as f32 * line_height > inner_height + 0.5 {
        return Vec::new();
    }
    out
}

/// The byte ranges of `line`'s display rows under greedy wrapping at
/// `inner_width`; `None` when a no-wrap line is wider than the field.
fn wrapped_rows(
    line: &str,
    font: Font,
    size: f32,
    inner_width: f32,
    wrapping: bool,
) -> Option<Vec<Range<usize>>> {
    if !wrapping {
        if measure(line, font, size) > inner_width {
            return None;
        }
        return Some(std::iter::once(0..line.len()).collect());
    }
    let mut rows = Vec::new();
    let mut start = 0usize;
    let mut last_break: Option<usize> = None;
    for (index, ch) in line.char_indices() {
        if ch == ' ' || ch == '\t' {
            last_break = Some(index + ch.len_utf8());
        }
        if measure(&line[start..index + ch.len_utf8()], font, size) > inner_width {
            // Break at the last space if there is one on this row,
            // else mid-word (WordOrGlyph).
            let cut = match last_break {
                Some(break_at) if break_at > start => break_at,
                _ => index,
            };
            if cut == start {
                return None;
            }
            rows.push(start..cut);
            start = cut;
            last_break = None;
        }
    }
    rows.push(start..line.len());
    Some(rows)
}

/// The rendered width of one line of text in `font` at `size`, shaped
/// the way `text_input` shapes its value.
fn measure(text: &str, font: Font, size: f32) -> f32 {
    <<iced::Renderer as text::Renderer>::Paragraph as text::Paragraph>::with_text(text::Text {
        content: text,
        bounds: Size::new(f32::INFINITY, size * 1.3),
        size: Pixels(size),
        line_height: text::LineHeight::Relative(1.3),
        font,
        align_x: text::Alignment::Default,
        align_y: iced::alignment::Vertical::Center,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    })
    .min_width()
}

type DrawFn<'a> = Box<dyn Fn(&mut iced::Renderer, Rectangle) + 'a>;
type SpansFn<'a> = Box<dyn Fn(Rectangle) -> Vec<HoverSpan> + 'a>;
type HoverFn<'a, M> = Box<dyn Fn(Option<VariableHoverHit>, Option<VariableHoverHit>) -> M + 'a>;

struct Hover<'a, M> {
    spans: SpansFn<'a>,
    on_hover: HoverFn<'a, M>,
}

/// Wraps `content`, delegating everything to it, then paints over it
/// and watches the pointer for span hovers.
fn overlay<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    draw: impl Fn(&mut iced::Renderer, Rectangle) + 'a,
    hover: Hover<'a, M>,
) -> Element<'a, M> {
    Element::new(Overlay {
        content: content.into(),
        draw: Box::new(draw),
        hover,
    })
}

struct Overlay<'a, M> {
    content: Element<'a, M>,
    draw: DrawFn<'a>,
    hover: Hover<'a, M>,
}

#[derive(Default)]
struct OverlayState {
    current: Option<VariableHoverHit>,
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Overlay<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<OverlayState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(OverlayState::default())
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
        renderer: &iced::Renderer,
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
        renderer: &iced::Renderer,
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
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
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
        let moved = matches!(
            event,
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
        );
        if !moved {
            return;
        }
        let bounds = layout.bounds();
        let hit = cursor.position().and_then(|position| {
            if !bounds.contains(position) {
                return None;
            }
            let relative = Point::new(position.x - bounds.x, position.y - bounds.y);
            let spans = (self.hover.spans)(bounds);
            span_at(&spans, relative).map(|span| VariableHoverHit {
                name: span.name.clone(),
                span: Rectangle {
                    x: bounds.x + span.rect.x,
                    y: bounds.y + span.rect.y.min(bounds.height),
                    width: span.rect.width,
                    height: span.rect.height.min(bounds.height),
                },
            })
        });
        let state = tree.state.downcast_mut::<OverlayState>();
        if state.current != hit {
            let left = state.current.clone();
            state.current.clone_from(&hit);
            shell.publish((self.hover.on_hover)(hit, left));
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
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
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        (self.draw)(renderer, layout.bounds());
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, iced::Theme, iced::Renderer>> {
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
    use crate::domain::environment::EnvVarMeta;
    use crate::ui::theme::MONO;

    fn env(id: &str, name: &str, vars: &[(&str, &str)], active: bool) -> AppEnvironment {
        AppEnvironment {
            id: id.to_owned(),
            name: name.to_owned(),
            variables: vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            is_active: active,
            var_meta: Default::default(),
            extends: None,
        }
    }

    #[test]
    fn variables_are_spanned_with_their_names() {
        assert_eq!(
            variable_spans("{{url}}/api/{{missing}}/{{$guid}}"),
            vec![
                (0..7, "url".to_owned()),
                (12..23, "missing".to_owned()),
                (24..33, "$guid".to_owned())
            ]
        );
        assert_eq!(variable_spans("{{ url }}"), vec![(0..9, "url".to_owned())]);
        assert!(variable_spans("{{unclosed").is_empty());
        assert!(variable_spans("plain").is_empty());
    }

    #[test]
    fn layers_resolve_with_the_winning_source() {
        let t = Tokens::for_theme(0);
        let global = env(
            "global",
            "Global",
            &[("shared", "global"), ("g", "1")],
            false,
        );
        let mut collection = Collection::new("Shop".to_owned());
        collection.id = "c1".to_owned();
        collection
            .variables
            .insert("shared".to_owned(), "collection".to_owned());
        collection.variables.insert("c".to_owned(), "2".to_owned());
        let scoped = env(
            "folder-dev",
            "dev",
            &[("shared", "folder"), ("f", "3")],
            false,
        );
        let active = env("env-1", "Staging", &[("shared", "active")], true);
        let process = std::collections::HashMap::from([("KEY".to_owned(), "p".to_owned())]);
        let settings = settings_from_layers(
            Some(&global),
            Some(&collection),
            &[&scoped],
            Some(&active),
            &process,
            t,
        );

        let shared = settings.resolve("shared");
        assert_eq!(shared.value.as_deref(), Some("active"));
        assert_eq!(
            shared.source,
            VariableSource::Environment {
                id: "env-1".to_owned(),
                name: "Staging".to_owned(),
                kind: VariableEnvironmentKind::Active,
            }
        );
        assert_eq!(
            settings.resolve("f").source,
            VariableSource::Environment {
                id: "folder-dev".to_owned(),
                name: "dev".to_owned(),
                kind: VariableEnvironmentKind::Folder,
            }
        );
        assert_eq!(
            settings.resolve("c").source,
            VariableSource::Collection {
                id: "c1".to_owned(),
                name: "Shop".to_owned(),
            }
        );
        assert_eq!(
            settings.resolve("g").source,
            VariableSource::Environment {
                id: "global".to_owned(),
                name: "Global".to_owned(),
                kind: VariableEnvironmentKind::Global,
            }
        );
        let process_var = settings.resolve("process.env.KEY");
        assert_eq!(process_var.source, VariableSource::ProcessEnv);
        assert!(process_var.secret, "process.env values stay masked");
        assert_eq!(settings.resolve("$guid").source, VariableSource::Dynamic);
        assert_eq!(settings.resolve("nope").source, VariableSource::Unknown);

        // Without the active layer the folder environment wins, and
        // so on down: the same precedence a send applies.
        let settings = settings_from_layers(
            Some(&global),
            Some(&collection),
            &[&scoped],
            None,
            &Default::default(),
            t,
        );
        assert_eq!(settings.resolve("shared").value.as_deref(), Some("folder"));
        let settings = settings_from_layers(
            Some(&global),
            Some(&collection),
            &[],
            None,
            &Default::default(),
            t,
        );
        assert_eq!(
            settings.resolve("shared").value.as_deref(),
            Some("collection")
        );
        let settings = settings_from_layers(Some(&global), None, &[], None, &Default::default(), t);
        assert_eq!(settings.resolve("shared").value.as_deref(), Some("global"));
    }

    #[test]
    fn secrets_are_masked_by_metadata_and_by_credential_name() {
        let t = Tokens::for_theme(0);
        let mut active = env(
            "env-1",
            "dev",
            &[
                ("plain", "visible"),
                ("api_token", "sekret"),
                ("marked", "also-secret"),
                ("reference", "{{plain}}"),
            ],
            true,
        );
        active.var_meta.insert(
            "marked".to_owned(),
            EnvVarMeta {
                secret: true,
                ..EnvVarMeta::default()
            },
        );
        let settings = settings_from_layers(None, None, &[], Some(&active), &Default::default(), t);
        assert!(!settings.resolve("plain").secret);
        assert!(settings.resolve("api_token").secret);
        assert!(settings.resolve("marked").secret);
        assert!(
            !settings.resolve("reference").secret,
            "a placeholder reference is not itself a secret"
        );
    }

    #[test]
    fn disabled_variables_do_not_resolve_and_lower_layers_show_through() {
        let t = Tokens::for_theme(0);
        let global = env("global", "Global", &[("host", "global-host")], false);
        let mut active = env("env-1", "dev", &[("host", "dev-host"), ("off", "x")], true);
        for name in ["host", "off"] {
            active.var_meta.insert(
                name.to_owned(),
                EnvVarMeta {
                    enabled: false,
                    ..EnvVarMeta::default()
                },
            );
        }
        let settings = settings_from_layers(
            Some(&global),
            None,
            &[],
            Some(&active),
            &Default::default(),
            t,
        );
        assert_eq!(
            settings.resolve("host").value.as_deref(),
            Some("global-host")
        );
        assert_eq!(settings.resolve("off").source, VariableSource::Unknown);
    }

    #[test]
    fn expanded_values_follow_references_but_never_unmask_a_secret() {
        let t = Tokens::for_theme(0);
        let active = env(
            "env-1",
            "dev",
            &[
                ("host", "https://api.example"),
                ("base", "{{host}}/v1"),
                ("api_token", "sekret"),
                ("auth_header", "Bearer {{api_token}}"),
                ("wrapped", "{{auth_header}}"),
                ("loop_a", "{{loop_b}}"),
                ("loop_b", "{{loop_a}}"),
            ],
            true,
        );
        let settings = settings_from_layers(None, None, &[], Some(&active), &Default::default(), t);
        assert_eq!(
            settings.expanded("base"),
            Some(("https://api.example/v1".to_owned(), false))
        );
        let (expanded, secret) = settings.expanded("auth_header").expect("resolves");
        assert!(secret, "expanding a secret reference stays masked");
        assert_eq!(expanded, "Bearer sekret", "the value itself is computed");
        let (_, secret) = settings.expanded("wrapped").expect("resolves");
        assert!(secret, "secret taint is transitive through references");
        let (_, secret) = settings.expanded("loop_a").expect("resolves");
        assert!(!secret, "reference cycles terminate untainted");
        assert_eq!(settings.expanded("missing"), None);
        assert_eq!(settings.expanded("$uuid"), None);
    }

    #[test]
    fn hover_spans_hit_test_by_rectangle() {
        let spans = vec![
            HoverSpan {
                name: "a".to_owned(),
                rect: Rectangle {
                    x: 10.0,
                    y: 0.0,
                    width: 30.0,
                    height: 20.0,
                },
            },
            HoverSpan {
                name: "b".to_owned(),
                rect: Rectangle {
                    x: 50.0,
                    y: 0.0,
                    width: 30.0,
                    height: 20.0,
                },
            },
        ];
        assert_eq!(
            span_at(&spans, Point::new(25.0, 10.0)).map(|s| s.name.as_str()),
            Some("a")
        );
        assert_eq!(
            span_at(&spans, Point::new(79.0, 10.0)).map(|s| s.name.as_str()),
            Some("b")
        );
        assert!(span_at(&spans, Point::new(45.0, 10.0)).is_none());
        assert!(span_at(&spans, Point::new(25.0, 25.0)).is_none());
    }

    #[test]
    fn text_editor_spans_map_lines_and_wrapping() {
        let t = Tokens::for_theme(0);
        let active = env("env-1", "dev", &[("host", "h")], true);
        let settings = settings_from_layers(None, None, &[], Some(&active), &Default::default(), t);
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 200.0,
        };
        let spans = text_editor_spans(
            "X-Host: {{host}}\nX-Miss: {{nope}}",
            &settings,
            MONO,
            13.0,
            Padding::new(5.0),
            true,
            bounds,
        );
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].name, "host");
        assert_eq!(spans[1].name, "nope");
        assert!(spans[1].rect.y > spans[0].rect.y, "second line sits lower");
        assert!(spans[0].rect.x > 5.0);

        // A no-wrap line wider than the field scrolls inside the
        // editor: no hover rather than a wrong rectangle.
        let narrow = Rectangle {
            width: 60.0,
            ..bounds
        };
        assert!(
            text_editor_spans(
                "https://example.com/{{host}}/users",
                &settings,
                MONO,
                13.0,
                Padding {
                    left: 12.0,
                    right: 12.0,
                    ..Padding::ZERO
                },
                false,
                narrow,
            )
            .is_empty()
        );
        // The same text fits a wide field.
        assert_eq!(
            text_editor_spans(
                "https://example.com/{{host}}/users",
                &settings,
                MONO,
                13.0,
                Padding {
                    left: 12.0,
                    right: 12.0,
                    ..Padding::ZERO
                },
                false,
                bounds,
            )
            .len(),
            1
        );
    }

    #[test]
    fn unresolved_variables_are_a_calm_clear_red() {
        // Every theme: red-dominant, and on dark themes calmer
        // (darker) than the glaring status error red.
        for idx in 0..crate::ui::theme::THEMES.len() {
            let t = Tokens::for_theme(idx);
            let red = unresolved_color(t);
            assert!(red.r > red.g && red.r > red.b, "theme {idx}: {red:?}");
            if t.dark {
                assert!(red.r < t.status.error.r, "theme {idx}");
            }
        }
        // The settings every surface shares carry that same red for
        // a name nothing resolves.
        let t = Tokens::for_theme(0);
        let settings =
            settings_from_layers(None, None, &[], None, &std::collections::HashMap::new(), t);
        let spans = settings.spans("{{cx_membership_setup_token}}");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].color, unresolved_color(t));
    }

    #[test]
    fn tabs_expand_to_the_next_multiple_of_four() {
        assert_eq!(visual_columns("a\tb"), 5.0);
    }
}
