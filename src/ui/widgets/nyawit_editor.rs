//! Adapter iced untuk editor buatan Nyawit Dev (`nyawit-editor`):
//! `EditorState` library (buffer, multi-kursor, undo transaksional,
//! highlight registry, tema Hutan Malam/Siang) menjadi sumber kebenaran,
//! widget ini hanya menerjemahkan input iced menjadi `Action` library
//! dan menggambar baris yang terlihat dari state tersebut.
//!
//! Dipakai untuk editor script (pre-request + test) dan viewer response.
//! Editor body/GraphQL/form tetap widget lama; migrasi bertahap.

use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, mouse, renderer, text};
use iced::keyboard::{Key, Modifiers, key::Named};
use iced::{Background, Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Task};

use nyawit_editor::{Action, EditorState, HighlightSpan, Language, Selection, Theme};

use crate::ui::theme::{EDITOR_LINE_HEIGHT, GUTTER_WIDTH, MONO, Palette, TEXT_MD};

/// Lebar satu karakter monospace pada `TEXT_MD` (aproksimasi metrik font;
/// dipakai pemetaan klik dan posisi kursor/seleksi).
const CHAR_WIDTH: f32 = TEXT_MD * 0.6;
const PADDING: f32 = 8.0;

/// Pesan editor Nyawit, sejajar kosakata widget lama sebatas yang dipakai
/// permukaan script/response.
#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// Action library (gerak, edit, undo, seleksi, komentar, find).
    Action(Action),
    /// Sisipkan teks tempel; string kosong berarti "baca clipboard dulu"
    /// (Ctrl+V), hasilnya kembali sebagai `Paste(teks)`.
    Paste(String),
    /// Salin seleksi ke clipboard.
    Copy,
    /// Potong seleksi ke clipboard.
    Cut,
    /// Klik pada offset byte; `extend` untuk Shift+klik.
    Click { offset: usize, extend: bool },
    /// Seret seleksi ke offset byte.
    Drag { offset: usize },
    /// Lepas tombol mouse.
    Release,
    /// Gulir vertikal/horizontal dalam piksel.
    Scrolled { dx: f32, dy: f32 },
    /// Ukuran viewport terakhir dari layout (untuk reveal kursor).
    Viewport { width: f32, height: f32 },
    /// Editor mendapat fokus keyboard.
    FocusGained,
    /// Editor kehilangan fokus keyboard.
    FocusLost,
    /// Ctrl/Cmd+F: buka find bar aplikasi (response) / find library.
    OpenSearch,
    /// Escape: tutup find bar aplikasi.
    CloseSearch,
    /// F3 / Ctrl+G: kecocokan berikutnya.
    FindNext,
    /// Shift+F3: kecocokan sebelumnya.
    FindPrevious,
}

impl Msg {
    /// Apakah pesan ini mengubah isi buffer.
    pub fn edits_content(&self) -> bool {
        match self {
            Msg::Paste(text) => !text.is_empty(),
            Msg::Cut => true,
            Msg::Action(action) => matches!(
                action,
                Action::Insert(_)
                    | Action::InsertChar(_)
                    | Action::DeleteBackward
                    | Action::DeleteForward
                    | Action::Undo
                    | Action::Redo
                    | Action::ToggleLineComment
            ),
            _ => false,
        }
    }

    /// Apakah pesan ini hanya melacak pointer/fokus/gulir.
    pub fn is_pointer_only(&self) -> bool {
        matches!(
            self,
            Msg::Drag { .. }
                | Msg::Release
                | Msg::Scrolled { .. }
                | Msg::Viewport { .. }
                | Msg::FocusGained
                | Msg::FocusLost
        )
    }
}

/// Bahasa library dari nama sintaks lama aplikasi.
pub fn language_for(syntax: &str) -> Language {
    match syntax {
        "json" => Language::Json,
        "js" | "javascript" => Language::JavaScript,
        "ts" | "typescript" => Language::TypeScript,
        "yaml" | "yml" => Language::Yaml,
        "toml" => Language::Toml,
        "md" | "markdown" => Language::Markdown,
        "py" | "python" => Language::Python,
        "rs" | "rust" => Language::Rust,
        "kt" | "kotlin" => Language::Kotlin,
        _ => Language::PlainText,
    }
}

fn hutan_theme() -> Theme {
    if Palette::is_dark() {
        Theme::hutan_malam()
    } else {
        Theme::hutan_siang()
    }
}

fn to_iced(color: nyawit_editor::Color) -> Color {
    Color::from_rgba8(color.r, color.g, color.b, f32::from(color.a) / 255.0)
}

/// Editor Nyawit yang hidup di state tab: state library + fokus + gulir.
pub struct NyawitEditor {
    state: EditorState,
    spans: Vec<HighlightSpan>,
    read_only: bool,
    focused: bool,
    scroll_x: f32,
    scroll_y: f32,
    viewport: Size,
}

impl NyawitEditor {
    pub fn new(content: &str, syntax: &str, read_only: bool) -> Self {
        let mut state = EditorState::with_text(content, language_for(syntax));
        state.set_theme(hutan_theme());
        let spans = state.highlights().to_vec();
        Self {
            state,
            spans,
            read_only,
            focused: false,
            scroll_x: 0.0,
            scroll_y: 0.0,
            viewport: Size::new(640.0, 400.0),
        }
    }

    pub fn content(&self) -> String {
        self.state.text()
    }

    pub fn has_keyboard_focus(&self) -> bool {
        self.focused
    }

    pub fn lose_focus(&mut self) {
        self.focused = false;
    }

    pub fn request_focus(&mut self) {
        self.focused = true;
    }

    /// Baris dan kolom karakter (bukan byte) kursor primer.
    pub fn cursor_position(&self) -> (usize, usize) {
        let pos = self.state.cursor_position();
        let line = self.state.buffer().line_text(pos.line).unwrap_or_default();
        let col = line
            .get(..pos.column.min(line.len()))
            .map_or(0, |head| head.chars().count());
        (pos.line, col)
    }

    /// Pilih `chars` karakter dari (`line`, `col` karakter) dan gulir
    /// sampai terlihat; dipakai reveal hasil find response.
    pub fn select_range(&mut self, line: usize, col: usize, chars: usize) {
        let text = self.state.text();
        let mut offset = 0usize;
        for (index, part) in text.split_inclusive('\n').enumerate() {
            if index == line {
                let head: String = part.chars().take(col).collect();
                offset += head.len();
                let tail: String = part.chars().skip(col).take(chars).collect();
                self.state
                    .set_selection(Selection::new(offset, offset + tail.len()));
                self.reveal_cursor();
                return;
            }
            offset += part.len();
        }
        let end = text.len();
        self.state.set_selection(Selection::cursor(end));
        self.reveal_cursor();
    }

    /// Sinkronkan tema Hutan dengan mode gelap/terang aplikasi.
    pub fn sync_theme(&mut self) {
        self.state.set_theme(hutan_theme());
    }

    /// Terapkan satu pesan; task yang kembali hanya untuk clipboard.
    pub fn update(&mut self, msg: &Msg) -> Task<Msg> {
        match msg {
            Msg::FocusGained => self.focused = true,
            Msg::FocusLost => self.focused = false,
            Msg::Viewport { width, height } => {
                self.viewport = Size::new(*width, *height);
            }
            Msg::Scrolled { dx, dy } => {
                let max_y =
                    (self.line_count() as f32 * EDITOR_LINE_HEIGHT - self.viewport.height).max(0.0);
                self.scroll_y = (self.scroll_y + dy).clamp(0.0, max_y);
                self.scroll_x = (self.scroll_x + dx).max(0.0);
            }
            Msg::Click { offset, extend } => {
                self.focused = true;
                let offset = (*offset).min(self.state.text().len());
                if *extend {
                    let anchor = self.state.selection().anchor;
                    self.state.set_selection(Selection::new(anchor, offset));
                } else {
                    self.state.set_selection(Selection::cursor(offset));
                }
            }
            Msg::Drag { offset } => {
                let offset = (*offset).min(self.state.text().len());
                let anchor = self.state.selection().anchor;
                self.state.set_selection(Selection::new(anchor, offset));
            }
            Msg::Release | Msg::OpenSearch | Msg::CloseSearch => {}
            Msg::FindNext => {
                self.state.apply(Action::FindNext);
                self.reveal_cursor();
            }
            Msg::FindPrevious => {
                self.state.apply(Action::FindPrevious);
                self.reveal_cursor();
            }
            Msg::Copy => {
                let selected = self.state.selected_text();
                if !selected.is_empty() {
                    return iced::clipboard::write(selected);
                }
            }
            Msg::Cut => {
                if self.read_only {
                    return Task::none();
                }
                let selected = self.state.selected_text();
                if selected.is_empty() {
                    return Task::none();
                }
                self.state.apply(Action::DeleteBackward);
                self.refresh_spans();
                return iced::clipboard::write(selected);
            }
            Msg::Paste(text) => {
                if self.read_only {
                    return Task::none();
                }
                if text.is_empty() {
                    return iced::clipboard::read()
                        .map(|read| Msg::Paste(read.unwrap_or_default()));
                }
                self.state.apply(Action::Insert(text.clone()));
                self.refresh_spans();
                self.reveal_cursor();
            }
            Msg::Action(action) => {
                if self.read_only && msg.edits_content() {
                    return Task::none();
                }
                let effect = self.state.apply(action.clone());
                if effect.text_changed {
                    self.refresh_spans();
                }
                self.reveal_cursor();
            }
        }
        Task::none()
    }

    fn refresh_spans(&mut self) {
        self.spans = self.state.highlights().to_vec();
    }

    fn line_count(&self) -> usize {
        self.state.buffer().line_count().max(1)
    }

    fn reveal_cursor(&mut self) {
        let (line, col) = self.cursor_position();
        let top = line as f32 * EDITOR_LINE_HEIGHT;
        if top < self.scroll_y {
            self.scroll_y = top;
        } else if top + EDITOR_LINE_HEIGHT > self.scroll_y + self.viewport.height {
            self.scroll_y = top + EDITOR_LINE_HEIGHT - self.viewport.height;
        }
        let x = col as f32 * CHAR_WIDTH;
        let visible = (self.viewport.width - GUTTER_WIDTH - PADDING * 2.0).max(CHAR_WIDTH);
        if x < self.scroll_x {
            self.scroll_x = x;
        } else if x > self.scroll_x + visible {
            self.scroll_x = x - visible;
        }
    }

    pub fn view(&self) -> Element<'_, Msg> {
        Element::new(EditorWidget { editor: self })
    }
}

struct EditorWidget<'a> {
    editor: &'a NyawitEditor,
}

#[derive(Default)]
struct WidgetState {
    dragging: bool,
    viewport_sent: Option<Size>,
}

impl EditorWidget<'_> {
    /// Offset byte dari titik di dalam area widget.
    fn offset_at(&self, area: Rectangle, point: Point) -> usize {
        let text = self.editor.state.text();
        let line = (((point.y - area.y + self.editor.scroll_y) / EDITOR_LINE_HEIGHT)
            .floor()
            .max(0.0)) as usize;
        let col = (((point.x - area.x - GUTTER_WIDTH - PADDING + self.editor.scroll_x)
            / CHAR_WIDTH)
            .round()
            .max(0.0)) as usize;
        let mut offset = 0usize;
        for (index, part) in text.split_inclusive('\n').enumerate() {
            let body = part.trim_end_matches(['\n', '\r']);
            if index == line {
                let head: String = body.chars().take(col).collect();
                return offset + head.len();
            }
            offset += part.len();
        }
        text.len()
    }
}

impl<Theme, Renderer> Widget<Msg, Theme, Renderer> for EditorWidget<'_>
where
    Renderer: text::Renderer<Font = Font>,
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<WidgetState>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(WidgetState::default())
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
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let area = layout.bounds();
        let editor = self.editor;
        let theme = editor.state.theme();
        let fill = |renderer: &mut Renderer, bounds: Rectangle, color: Color| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    ..Default::default()
                },
                Background::Color(color),
            );
        };
        fill(renderer, area, to_iced(theme.background));
        fill(
            renderer,
            Rectangle {
                width: GUTTER_WIDTH,
                ..area
            },
            to_iced(theme.gutter_background),
        );

        let text = editor.state.text();
        let lines: Vec<&str> = text.split('\n').collect();
        let first = (editor.scroll_y / EDITOR_LINE_HEIGHT).floor().max(0.0) as usize;
        let visible = (area.height / EDITOR_LINE_HEIGHT).ceil() as usize + 1;
        let selection = editor.state.selection().range();
        let (cursor_line, cursor_col) = editor.cursor_position();

        // Offset byte awal tiap baris yang digambar.
        let mut line_starts = Vec::with_capacity(lines.len());
        let mut acc = 0usize;
        for line in &lines {
            line_starts.push(acc);
            acc += line.len() + 1;
        }

        for index in first..(first + visible).min(lines.len()) {
            let y = area.y + index as f32 * EDITOR_LINE_HEIGHT - editor.scroll_y;
            if index == cursor_line && editor.focused {
                fill(
                    renderer,
                    Rectangle {
                        x: area.x + GUTTER_WIDTH,
                        y,
                        width: area.width - GUTTER_WIDTH,
                        height: EDITOR_LINE_HEIGHT,
                    },
                    to_iced(theme.current_line),
                );
            }
            // Nomor baris rata kanan di gutter.
            let number = format!("{}", index + 1);
            renderer.fill_text(
                text::Text {
                    content: number.clone(),
                    bounds: Size::new(GUTTER_WIDTH, EDITOR_LINE_HEIGHT),
                    size: Pixels(TEXT_MD - 1.0),
                    line_height: text::LineHeight::Absolute(Pixels(EDITOR_LINE_HEIGHT)),
                    font: MONO,
                    align_x: text::Alignment::Right,
                    align_y: iced::alignment::Vertical::Center,
                    shaping: text::Shaping::Basic,
                    wrapping: text::Wrapping::None,
                },
                Point::new(area.x - PADDING, y),
                to_iced(if index == cursor_line {
                    theme.line_number_active
                } else {
                    theme.line_number
                }),
                area,
            );

            let line = lines[index];
            let start = line_starts[index];
            // Latar seleksi pada baris ini.
            let sel_start = selection.start.max(start);
            let sel_end = selection.end.min(start + line.len());
            if sel_start < sel_end {
                let before = &line[..sel_start - start];
                let inside = &line[sel_start - start..sel_end - start];
                fill(
                    renderer,
                    Rectangle {
                        x: area.x
                            + GUTTER_WIDTH
                            + PADDING
                            + before.chars().count() as f32 * CHAR_WIDTH
                            - editor.scroll_x,
                        y,
                        width: inside.chars().count() as f32 * CHAR_WIDTH,
                        height: EDITOR_LINE_HEIGHT,
                    },
                    to_iced(theme.selection),
                );
            }

            // Segmen teks per span highlight; sisanya warna foreground.
            let mut segments: Vec<(usize, usize, Color)> = Vec::new();
            let mut covered = start;
            for span in &editor.spans {
                if span.range.end <= start || span.range.start >= start + line.len() {
                    continue;
                }
                let s = span.range.start.max(start);
                let e = span.range.end.min(start + line.len());
                if s > covered {
                    segments.push((covered, s, to_iced(theme.foreground)));
                }
                if e > s.max(covered) {
                    segments.push((s.max(covered), e, to_iced(editor.state.span_color(span))));
                    covered = e;
                }
            }
            if covered < start + line.len() {
                segments.push((covered, start + line.len(), to_iced(theme.foreground)));
            }
            for (s, e, color) in segments {
                let slice = &line[s - start..e - start];
                if slice.is_empty() {
                    continue;
                }
                let col = line[..s - start].chars().count();
                renderer.fill_text(
                    text::Text {
                        content: slice.replace('\t', "    "),
                        bounds: Size::new(area.width, EDITOR_LINE_HEIGHT),
                        size: Pixels(TEXT_MD),
                        line_height: text::LineHeight::Absolute(Pixels(EDITOR_LINE_HEIGHT)),
                        font: MONO,
                        align_x: text::Alignment::Left,
                        align_y: iced::alignment::Vertical::Center,
                        shaping: text::Shaping::Basic,
                        wrapping: text::Wrapping::None,
                    },
                    Point::new(
                        area.x + GUTTER_WIDTH + PADDING + col as f32 * CHAR_WIDTH - editor.scroll_x,
                        y,
                    ),
                    color,
                    area,
                );
            }

            if index == cursor_line && editor.focused {
                fill(
                    renderer,
                    Rectangle {
                        x: area.x + GUTTER_WIDTH + PADDING + cursor_col as f32 * CHAR_WIDTH
                            - editor.scroll_x,
                        y: y + 2.0,
                        width: 2.0,
                        height: EDITOR_LINE_HEIGHT - 4.0,
                    },
                    to_iced(theme.cursor),
                );
            }
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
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
        shell: &mut Shell<'_, Msg>,
        _viewport: &Rectangle,
    ) {
        let area = layout.bounds();
        let state = tree.state.downcast_mut::<WidgetState>();
        if state.viewport_sent != Some(area.size()) {
            state.viewport_sent = Some(area.size());
            shell.publish(Msg::Viewport {
                width: area.width,
                height: area.height,
            });
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(point) = cursor.position_over(area) {
                    state.dragging = true;
                    shell.publish(Msg::FocusGained);
                    shell.publish(Msg::Click {
                        offset: self.offset_at(area, point),
                        extend: false,
                    });
                    shell.capture_event();
                } else if self.editor.focused {
                    shell.publish(Msg::FocusLost);
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if state.dragging => {
                shell.publish(Msg::Drag {
                    offset: self.offset_at(area, *position),
                });
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.dragging => {
                state.dragging = false;
                shell.publish(Msg::Release);
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(area) => {
                let (dx, dy) = match delta {
                    mouse::ScrollDelta::Lines { x, y } => {
                        (-x * CHAR_WIDTH * 3.0, -y * EDITOR_LINE_HEIGHT * 3.0)
                    }
                    mouse::ScrollDelta::Pixels { x, y } => (-x, -y),
                };
                shell.publish(Msg::Scrolled { dx, dy });
                shell.capture_event();
            }
            Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key,
                modifiers,
                text: typed,
                ..
            }) if self.editor.focused => {
                if let Some(msg) =
                    key_message(key, *modifiers, typed.as_deref(), self.editor.read_only)
                {
                    shell.publish(msg);
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }
}

/// Terjemahan tombol keyboard menjadi pesan editor.
fn key_message(
    key: &Key,
    modifiers: Modifiers,
    typed: Option<&str>,
    read_only: bool,
) -> Option<Msg> {
    let command = modifiers.command();
    let extend = modifiers.shift();
    match key {
        Key::Named(Named::ArrowLeft) => Some(Msg::Action(if command {
            Action::MoveWordLeft { extend }
        } else {
            Action::MoveLeft { extend }
        })),
        Key::Named(Named::ArrowRight) => Some(Msg::Action(if command {
            Action::MoveWordRight { extend }
        } else {
            Action::MoveRight { extend }
        })),
        Key::Named(Named::ArrowUp) => Some(Msg::Action(Action::MoveUp { extend })),
        Key::Named(Named::ArrowDown) => Some(Msg::Action(Action::MoveDown { extend })),
        Key::Named(Named::Home) => Some(Msg::Action(if command {
            Action::MoveDocumentStart { extend }
        } else {
            Action::MoveLineStart { extend }
        })),
        Key::Named(Named::End) => Some(Msg::Action(if command {
            Action::MoveDocumentEnd { extend }
        } else {
            Action::MoveLineEnd { extend }
        })),
        Key::Named(Named::PageUp) => Some(Msg::Scrolled {
            dx: 0.0,
            dy: -EDITOR_LINE_HEIGHT * 20.0,
        }),
        Key::Named(Named::PageDown) => Some(Msg::Scrolled {
            dx: 0.0,
            dy: EDITOR_LINE_HEIGHT * 20.0,
        }),
        Key::Named(Named::Backspace) if !read_only => Some(Msg::Action(Action::DeleteBackward)),
        Key::Named(Named::Delete) if !read_only => Some(Msg::Action(Action::DeleteForward)),
        Key::Named(Named::Enter) if !read_only => Some(Msg::Action(Action::InsertChar('\n'))),
        Key::Named(Named::Tab) if !read_only => {
            Some(Msg::Action(Action::Insert("    ".to_owned())))
        }
        Key::Named(Named::Escape) => Some(Msg::CloseSearch),
        Key::Named(Named::F3) => Some(if extend {
            Msg::FindPrevious
        } else {
            Msg::FindNext
        }),
        Key::Character(c) if command => match c.to_lowercase().as_str() {
            "c" => Some(Msg::Copy),
            "x" if !read_only => Some(Msg::Cut),
            "v" if !read_only => Some(Msg::Paste(String::new())),
            "a" => Some(Msg::Action(Action::SelectAll)),
            "z" if !read_only => Some(Msg::Action(if extend {
                Action::Redo
            } else {
                Action::Undo
            })),
            "y" if !read_only => Some(Msg::Action(Action::Redo)),
            "f" => Some(Msg::OpenSearch),
            "g" => Some(if extend {
                Msg::FindPrevious
            } else {
                Msg::FindNext
            }),
            "/" if !read_only => Some(Msg::Action(Action::ToggleLineComment)),
            _ => None,
        },
        _ if !read_only && !command && !modifiers.alt() => typed
            .filter(|t| !t.is_empty() && t.chars().all(|c| !c.is_control()))
            .map(|t| Msg::Action(Action::Insert(t.to_owned()))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_editing_round_trips_through_library_state() {
        let mut editor = NyawitEditor::new("test(\"ok\", true)", "js", false);
        let _ = editor.update(&Msg::Action(Action::SelectAll));
        let _ = editor.update(&Msg::Paste("set_env(\"a\", 1)".to_owned()));
        assert_eq!(editor.content(), "set_env(\"a\", 1)");
        let _ = editor.update(&Msg::Action(Action::Undo));
        assert_eq!(editor.content(), "test(\"ok\", true)");
    }

    #[test]
    fn response_viewer_is_read_only_but_selectable() {
        let mut editor = NyawitEditor::new("{\"a\": 1}", "json", true);
        let _ = editor.update(&Msg::Action(Action::InsertChar('x')));
        let _ = editor.update(&Msg::Paste("x".to_owned()));
        assert_eq!(editor.content(), "{\"a\": 1}");
        editor.select_range(0, 2, 1);
        assert_eq!(editor.cursor_position(), (0, 3));
        assert!(editor.state.selected_text() == "a");
    }

    #[test]
    fn json_and_js_get_highlight_spans() {
        let json = NyawitEditor::new("{\"a\": 1}", "json", true);
        assert!(!json.spans.is_empty());
        let js = NyawitEditor::new("const x = 1; // hi", "js", false);
        assert!(!js.spans.is_empty());
    }

    #[test]
    fn edit_classification() {
        assert!(Msg::Paste("x".into()).edits_content());
        assert!(!Msg::Paste(String::new()).edits_content());
        assert!(Msg::Scrolled { dx: 0.0, dy: 1.0 }.is_pointer_only());
        assert!(!Msg::Action(Action::MoveLeft { extend: false }).edits_content());
    }
}
