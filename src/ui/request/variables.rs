//! Colouring for `{{variables}}` wherever they substitute: the URL bar,
//! params, headers, auth fields, form fields, and the body editors.
//!
//! A name the resolved environment (workspace global, the collection's
//! own environments, or the active one — what a send would use) or a
//! dynamic token resolves gets the accent, an unknown name the error
//! colour, so a typo is visible before sending. This is the URL bar's
//! original scheme, shared unchanged by every other field.
//!
//! `text_editor` fields take the [`Variables`] highlighter directly.
//! Single-line `text_input`s and the canvas code editor have no span
//! colouring of their own, so their variable spans are redrawn over the
//! field by an overlay widget that otherwise delegates everything —
//! focus, editing, paste, IME — to the field underneath.

use std::ops::Range;

use iced::advanced::text::highlighter::{Format, Highlighter};
use iced::advanced::text::{Paragraph as _, Renderer as _};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer, text};
use iced::widget::text_editor;
use iced::{Color, Element, Event, Font, Padding, Pixels, Point, Rectangle, Size, Vector};

use crate::domain::environment::AppEnvironment;
use crate::ui::theme::{EDITOR_PADDING, GUTTER_WIDTH, MONO, Tokens};

/// Which names resolve, and the two colours a `{{variable}}` can take.
#[derive(Debug, Clone, PartialEq)]
pub struct VariableSettings {
    resolved: Color,
    unresolved: Color,
    names: Vec<String>,
}

pub fn settings(env: Option<&AppEnvironment>, t: &Tokens) -> VariableSettings {
    let mut names: Vec<String> =
        env.map_or_else(Vec::new, |env| env.variables.keys().cloned().collect());
    names.sort();
    VariableSettings {
        resolved: t.accent_text,
        unresolved: t.status.error,
        names,
    }
}

impl VariableSettings {
    fn color(&self, resolved: bool) -> Color {
        if resolved {
            self.resolved
        } else {
            self.unresolved
        }
    }

    /// The coloured spans of one line of text.
    fn spans(&self, line: &str) -> Vec<(Range<usize>, Color)> {
        variable_spans(line, &self.names)
            .into_iter()
            .map(|(range, resolved)| (range, self.color(resolved)))
            .collect()
    }
}

/// `{{name}}` spans in `line` with whether `name` resolves; mirrors the
/// template engine: whitespace inside the braces is ignored, a name holds
/// no braces, unclosed braces stay plain.
pub fn variable_spans(line: &str, names: &[String]) -> Vec<(Range<usize>, bool)> {
    const DYNAMIC: [&str; 6] = [
        "$guid",
        "$uuid",
        "$timestamp",
        "$timestampMs",
        "$randomInt",
        "$randomString",
    ];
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
        let name = inner.trim();
        let resolved = DYNAMIC.contains(&name) || names.iter().any(|known| known == name);
        spans.push((base + open..base + open + 2 + close + 2, resolved));
        base += open + 2 + close + 2;
        rest = &rest[open + 2 + close + 2..];
    }
    spans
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
        self.settings.spans(line).into_iter()
    }

    fn current_line(&self) -> usize {
        self.line
    }
}

/// Applies the variable highlighter to a `text_editor`.
pub fn highlight<'a, M>(
    editor: text_editor::TextEditor<'a, text::highlighter::PlainText, M>,
    settings: &VariableSettings,
) -> text_editor::TextEditor<'a, Variables, M> {
    editor.highlight_with::<Variables>(settings.clone(), |color, _theme| Format {
        color: Some(*color),
        font: None,
    })
}

/// A field with its variable spans redrawn over it. `font`, `size` and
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
) -> Element<'a, M> {
    let spans = settings.spans(value);
    if spans.is_empty() {
        return content.into();
    }
    let value = value.to_owned();
    overlay(content, move |renderer, bounds| {
        let inner = bounds.width - padding.left - padding.right;
        if measure(&value, font, size) > inner {
            return;
        }
        let clip = Rectangle {
            x: bounds.x + padding.left,
            width: inner,
            ..bounds
        };
        // The input anchors its line centred in whatever height the
        // layout gave it (a table row is taller than the line), and
        // `fill_text` centres on the position it is given, so the
        // redrawn spans anchor at the same centre.
        let line_y = bounds.y + padding.top + (bounds.height - padding.top - padding.bottom) / 2.0;
        for (range, color) in &spans {
            let x = bounds.x + padding.left + measure(&value[..range.start], font, size);
            renderer.fill_text(
                text::Text {
                    content: value[range.clone()].to_owned(),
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
                *color,
                clip,
            );
        }
    })
}

/// The body editors (JSON/text body, GraphQL query and variables) with
/// their variable spans redrawn over the canvas editor, at the geometry
/// `make_code_editor` sets up: the shared gutter, padding, line height
/// and mono font, scrolled by the editor's own vertical offset.
///
/// Lines after the first folded or wrapped line are left plain: their
/// screen rows no longer follow the logical line count, and guessing
/// would paint spans over the wrong text. A body too large to scan per
/// frame is likewise left plain.
pub fn code_editor<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    editor: &iced_code_editor::CodeEditor,
    settings: &VariableSettings,
) -> Element<'a, M> {
    /// Bodies past this are not scanned for spans on every frame.
    const SCAN_LIMIT: usize = 128 * 1024;
    let text = editor.content();
    if text.len() > SCAN_LIMIT || !text.contains("{{") {
        return content.into();
    }
    let mut lines: Vec<EditorLine> = Vec::new();
    for (row, line) in text.lines().enumerate() {
        let spans = settings
            .spans(line)
            .into_iter()
            .map(|(range, color)| EditorSpan {
                x: editor.measure_text_width(&expand_tabs(&line[..range.start])),
                text: line[range].to_owned(),
                color,
            })
            .collect();
        lines.push(EditorLine {
            width: editor.measure_text_width(&expand_tabs(line)),
            spans,
        });
        if editor.is_folded(row) {
            // The folded header itself is visible; everything under it
            // shifts up by the hidden rows.
            break;
        }
    }
    if lines.iter().all(|line| line.spans.is_empty()) {
        return content.into();
    }
    let scroll = editor.viewport_scroll();
    let font_size = editor.font_size();
    let line_height = editor.line_height();
    overlay(content, move |renderer, bounds| {
        let area_width = bounds.width - GUTTER_WIDTH;
        let clip = Rectangle {
            x: bounds.x + GUTTER_WIDTH,
            width: area_width,
            ..bounds
        };
        for (row, line) in lines.iter().enumerate() {
            let y = bounds.y + EDITOR_PADDING + row as f32 * line_height - scroll;
            if y + line_height >= bounds.y && y <= bounds.y + bounds.height {
                for span in &line.spans {
                    if span.x > area_width {
                        continue;
                    }
                    renderer.fill_text(
                        text::Text {
                            content: span.text.clone(),
                            bounds: Size::new(area_width, line_height),
                            size: Pixels(font_size),
                            line_height: text::LineHeight::Absolute(Pixels(line_height)),
                            font: MONO,
                            align_x: text::Alignment::Default,
                            align_y: iced::alignment::Vertical::Top,
                            shaping: text::Shaping::Advanced,
                            wrapping: text::Wrapping::None,
                        },
                        Point::new(bounds.x + GUTTER_WIDTH + span.x - 2.0, y),
                        span.color,
                        clip,
                    );
                }
            }
            if line.width > area_width {
                // This line wraps; later rows sit lower than the logical
                // count says.
                break;
            }
        }
    })
}

struct EditorLine {
    width: f32,
    spans: Vec<EditorSpan>,
}

struct EditorSpan {
    x: f32,
    text: String,
    color: Color,
}

/// Tabs as the canvas editor displays them: expanded to the next
/// multiple of four columns.
fn expand_tabs(text: &str) -> String {
    if !text.contains('\t') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut col = 0usize;
    for ch in text.chars() {
        if ch == '\t' {
            let spaces = 4 - col % 4;
            out.extend(std::iter::repeat_n(' ', spaces));
            col += spaces;
        } else {
            out.push(ch);
            col += 1;
        }
    }
    out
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
        shaping: text::Shaping::Basic,
        wrapping: text::Wrapping::None,
    })
    .min_width()
}

/// Wraps `content`, delegating everything to it, then paints over it.
fn overlay<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    draw: impl Fn(&mut iced::Renderer, Rectangle) + 'a,
) -> Element<'a, M> {
    Element::new(Overlay {
        content: content.into(),
        draw: Box::new(draw),
    })
}

type DrawFn<'a> = Box<dyn Fn(&mut iced::Renderer, Rectangle) + 'a>;

struct Overlay<'a, M> {
    content: Element<'a, M>,
    draw: DrawFn<'a>,
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Overlay<'_, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<iced::Length> {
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

    #[test]
    fn variables_are_spanned_and_classified_by_resolution() {
        let names = vec!["url".to_owned()];
        assert_eq!(
            variable_spans("{{url}}/api/{{missing}}/{{$guid}}", &names),
            vec![(0..7, true), (12..23, false), (24..33, true)]
        );
        assert_eq!(variable_spans("{{ url }}", &names), vec![(0..9, true)]);
        assert!(variable_spans("{{unclosed", &names).is_empty());
        assert!(variable_spans("plain", &names).is_empty());
    }

    #[test]
    fn settings_colour_resolved_and_unknown_apart() {
        let t = Tokens::for_theme(0);
        let mut env = AppEnvironment {
            id: "a".to_owned(),
            name: "Local".to_owned(),
            variables: std::collections::HashMap::new(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        };
        env.variables.insert("token".to_owned(), "x".to_owned());
        let settings = super::settings(Some(&env), t);
        assert_eq!(
            settings.spans("Bearer {{token}} {{nope}}"),
            vec![(7..16, t.accent_text), (17..25, t.status.error)]
        );
        // No environment: everything but dynamic tokens is unknown.
        let settings = super::settings(None, t);
        assert_eq!(
            settings.spans("{{token}} {{$uuid}}"),
            vec![(0..9, t.status.error), (10..19, t.accent_text)]
        );
    }

    #[test]
    fn tabs_expand_to_the_next_multiple_of_four() {
        assert_eq!(expand_tabs("a\tb"), "a   b");
        assert_eq!(expand_tabs("\t{{x}}"), "    {{x}}");
        assert_eq!(expand_tabs("plain"), "plain");
    }
}
