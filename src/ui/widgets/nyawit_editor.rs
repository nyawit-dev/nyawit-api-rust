//! The iced adapter for Nyawit Dev's own editor (`nyawit-editor`):
//! the library `EditorState` (buffer, multi-cursor, transactional
//! undo, highlight registry) is the source of truth; this widget
//! only translates iced input into library `Action`s and draws the
//! visible lines from that state.
//!
//! Used for the body editor (JSON/text/GraphQL plus its variables,
//! expanded form values), the script editor (pre-request + test),
//! and the response viewer — one editor style everywhere. Its theme
//! is built from the active app theme tokens, not the library's own
/// theme, so body and response always follow the app theme.
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, mouse, renderer, text};
use iced::keyboard::{Key, Modifiers, key::Named};
use iced::{Background, Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Task};

use nyawit_editor::{Action, EditorState, HighlightSpan, Language, Selection, Theme};

use crate::ui::request::variables::VariableSettings;
use crate::ui::theme::{EDITOR_LINE_HEIGHT, GUTTER_WIDTH, MONO, Palette, TEXT_MD, Tokens};

const PADDING: f32 = 8.0;
/// Top inset of the first line, so text does not hug the panel edge.
const TOP_PADDING: f32 = 6.0;
/// Width of the folding-chevron zone at the gutter's right edge.
const FOLD_ZONE: f32 = 16.0;
/// Tabs stop at every multiple of this visual column.
const TAB_STOP: usize = 4;

/// The width of one character at `TEXT_MD`, measured from the bundled
/// monospace font's glyph advance (not approximated), so the cursor,
/// selection, and click mapping land exactly on characters. Falls
/// back to 0.6 em when the font fails to parse.
fn char_width() -> f32 {
    static WIDTH: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *WIDTH.get_or_init(|| {
        let data: &'static [u8] = include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf");
        ttf_parser::Face::parse(data, 0)
            .ok()
            .and_then(|face| {
                let advance = face
                    .glyph_index('M')
                    .and_then(|g| face.glyph_hor_advance(g))?;
                Some(f32::from(advance) / f32::from(face.units_per_em()) * TEXT_MD)
            })
            .unwrap_or(TEXT_MD * 0.6)
    })
}

/// The cell width of one character in the monospace grid: 0 for
/// combining marks/ZWJ/variation selectors, 2 for CJK/fullwidth/wide
/// emoji, 1 otherwise. Without this the cursor/selection/clicks drift
/// after CJK or emoji text (every char assumed 1 column).
fn char_cells(c: char) -> usize {
    let cp = c as u32;
    if cp < 0x20 || (0x7f..0xa0).contains(&cp) {
        return 0;
    }
    if matches!(cp,
        0x0300..=0x036f | 0x0483..=0x0489 | 0x0591..=0x05bd | 0x0610..=0x061a
        | 0x064b..=0x065f | 0x0670 | 0x06d6..=0x06dc | 0x0e31 | 0x0e34..=0x0e3a
        | 0x0e47..=0x0e4e | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x200b..=0x200f
        | 0x202a..=0x202e | 0x2060..=0x2064 | 0x20d0..=0x20ff | 0x3099..=0x309a
        | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f | 0xfeff | 0x1f3fb..=0x1f3ff
        | 0xe0100..=0xe01ef)
    {
        return 0;
    }
    if matches!(cp,
        0x1100..=0x115f | 0x2329..=0x232a | 0x2e80..=0x303e | 0x3040..=0xa4cf
        | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe10..=0xfe19 | 0xfe30..=0xfe6f
        | 0xff00..=0xff60 | 0xffe0..=0xffe6 | 0x1f300..=0x1f64f
        | 0x1f900..=0x1f9ff | 0x1f000..=0x1f02f | 0x20000..=0x2fffd
        | 0x30000..=0x3fffd)
    {
        return 2;
    }
    1
}

/// The visual column of the text `prefix`: a tab jumps to the next
/// [`TAB_STOP`] multiple, other characters are [`char_cells`] wide.
fn visual_col(prefix: &str) -> usize {
    let mut col = 0usize;
    for c in prefix.chars() {
        col = if c == '\t' {
            (col / TAB_STOP + 1) * TAB_STOP
        } else {
            col + char_cells(c)
        };
    }
    col
}

/// Text with tabs expanded according to its starting visual column.
fn expand_tabs(text: &str, start_col: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut col = start_col;
    for c in text.chars() {
        if c == '\t' {
            let next = (col / TAB_STOP + 1) * TAB_STOP;
            out.extend(std::iter::repeat_n(' ', next - col));
            col = next;
        } else {
            out.push(c);
            col += char_cells(c);
        }
    }
    out
}

/// Clip segment text (tabs already expanded) to the visible column
/// window `[first_col, end_col)`. A segment drawn whole from a
/// horizontally shifted position overlaps the gutter/line numbers
/// because the text renderer's clip does not hold back glyphs
/// outside the clip, so only the visible slice is drawn. A wide
/// character cut by the edge becomes spaces as wide as its visible
/// remainder; a combining mark with no visible base is dropped.
fn clip_segment_to_columns(
    expanded: &str,
    start_col: usize,
    first_col: usize,
    end_col: usize,
) -> (String, usize) {
    let mut col = start_col;
    let mut out = String::new();
    let mut out_start = first_col.max(start_col);
    let mut base_visible = false;
    for c in expanded.chars() {
        let cells = char_cells(c);
        if cells == 0 {
            if base_visible && col <= end_col {
                out.push(c);
            }
            continue;
        }
        let char_end = col + cells;
        if char_end <= first_col || col >= end_col {
            base_visible = false;
            col = char_end;
            continue;
        }
        if col < first_col || char_end > end_col {
            let visible_start = col.max(first_col);
            let visible_end = char_end.min(end_col);
            if out.is_empty() {
                out_start = visible_start;
            }
            for _ in visible_start..visible_end {
                out.push(' ');
            }
            base_visible = false;
        } else {
            if out.is_empty() {
                out_start = col;
            }
            out.push(c);
            base_visible = true;
        }
        col = char_end;
    }
    (out, out_start)
}

/// Consecutive-click count: a following click within 400 ms and
/// nearby raises the count 1 → 2 → 3 → 1 (single click, double-click
/// word block, triple-click line block).
fn next_click_count(
    previous: Option<(std::time::Instant, Point, u8)>,
    now: std::time::Instant,
    point: Point,
) -> u8 {
    match previous {
        Some((at, prev_point, count))
            if now.duration_since(at) <= std::time::Duration::from_millis(400)
                && (point.x - prev_point.x).abs() <= 6.0
                && (point.y - prev_point.y).abs() <= 6.0 =>
        {
            count % 3 + 1
        }
        _ => 1,
    }
}

/// The character index at visual column `target` in `line` (nearest boundary).
fn char_index_at_visual_col(line: &str, target: f32) -> usize {
    let mut col = 0usize;
    for (index, c) in line.chars().enumerate() {
        let width = if c == '\t' {
            (col / TAB_STOP + 1) * TAB_STOP - col
        } else {
            char_cells(c).max(1)
        };
        if target < col as f32 + width as f32 / 2.0 {
            return index;
        }
        col += width;
    }
    line.chars().count()
}

/// The top Y of display row `row` inside the widget area. iced's
/// `fill_text` uses the position as an anchor: `align_y: Center`
/// shifts text up by half the line height (the first line gets cut),
/// so all text is drawn `align_y: Top` at this Y.
fn row_top(area_y: f32, row: usize, scroll_y: f32) -> f32 {
    area_y + TOP_PADDING + row as f32 * EDITOR_LINE_HEIGHT - scroll_y
}

/// Line-number gutter width (at least `GUTTER_WIDTH`), widening
/// automatically for 4+-digit documents so numbers never collide with the fold chevron.
fn gutter_width(line_count: usize) -> f32 {
    let digits = line_count.max(1).to_string().len();
    let needed = (digits.max(3) as f32) * (char_width() * 0.92) + FOLD_ZONE + 14.0;
    GUTTER_WIDTH.max(needed)
}

/// The right-anchor X of a line number for gutter width `gw`:
/// `align_x: Right` means the text ends inside the gutter (before the chevron zone + margin).
fn number_anchor_x_for(area_x: f32, gw: f32) -> f32 {
    area_x + gw - FOLD_ZONE - 4.0
}

/// The right-anchor X of a line number: `align_x: Right` means the
/// text ends at this X, so it must be inside the gutter (before the
/// chevron zone), not at the area's left.
#[cfg_attr(not(test), allow(dead_code))]
fn number_anchor_x(area_x: f32) -> f32 {
    number_anchor_x_for(area_x, GUTTER_WIDTH)
}

/// Nyawit editor messages, matching the old widget's vocabulary as
/// far as the script/response surfaces use it.
#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// A library action (move, edit, undo, selection, comment, find).
    Action(Action),
    /// Insert pasted text; an empty string means "read the clipboard
    /// first" (Ctrl+V), and the result comes back as `Paste(text)`.
    Paste(String),
    /// Copy the selection to the clipboard.
    Copy,
    /// Cut the selection to the clipboard.
    Cut,
    /// A click at a byte offset; `extend` for Shift+click, `count`
    /// the consecutive-click count (2 = word block, 3 = line block).
    Click {
        offset: usize,
        extend: bool,
        count: u8,
    },
    /// Drag the selection to a byte offset.
    Drag { offset: usize },
    /// Release the mouse button.
    Release,
    /// A gutter-chevron click: fold/unfold the region on this line.
    ToggleFold { line: usize },
    /// Scroll vertically/horizontally, in pixels.
    Scrolled { dx: f32, dy: f32 },
    /// Jump straight to an absolute scroll position (scrollbar click/drag).
    ScrollTo { x: Option<f32>, y: Option<f32> },
    /// The latest viewport size from layout (for cursor reveal).
    Viewport { width: f32, height: f32 },
    /// The editor gained keyboard focus.
    FocusGained,
    /// The editor lost keyboard focus.
    FocusLost,
    /// Ctrl/Cmd+F: open the app find bar (response) / library find.
    OpenSearch,
    /// Escape: close the app find bar.
    CloseSearch,
    /// IME composition in progress (preedit), drawn at the cursor
    /// but not yet in the buffer.
    ImePreedit(String),
    /// IME committed text: insert it like typed text.
    ImeCommit(String),
    /// F3 / Ctrl+G: next match.
    FindNext,
    /// Shift+F3: previous match.
    FindPrevious,
}

impl Msg {
    /// Whether this message changes the buffer contents.
    pub fn edits_content(&self) -> bool {
        match self {
            Msg::Paste(text) => !text.is_empty(),
            Msg::ImeCommit(text) => !text.is_empty(),
            Msg::Cut => true,
            Msg::Action(action) => matches!(
                action,
                Action::Insert(_)
                    | Action::InsertChar(_)
                    | Action::DeleteBackward
                    | Action::DeleteForward
                    | Action::DeleteWordLeft
                    | Action::DeleteWordRight
                    | Action::DeleteLine
                    | Action::DuplicateLineOrSelection
                    | Action::MoveLineUp
                    | Action::MoveLineDown
                    | Action::IndentSelection
                    | Action::OutdentSelection
                    | Action::Undo
                    | Action::Redo
                    | Action::ToggleLineComment
            ),
            _ => false,
        }
    }

    /// Whether this message only tracks pointer/focus/scroll.
    pub fn is_pointer_only(&self) -> bool {
        matches!(
            self,
            Msg::Drag { .. }
                | Msg::Release
                | Msg::ToggleFold { .. }
                | Msg::Scrolled { .. }
                | Msg::ScrollTo { .. }
                | Msg::Viewport { .. }
                | Msg::FocusGained
                | Msg::FocusLost
        )
    }
}

/// The library language for the app's legacy syntax name.
///
/// Syntax-registry limit: `nyawit-editor` 0.4.0 only knows fixed
/// languages (Rust/JSON/Kotlin/TypeScript/JavaScript/Python/
/// Markdown/YAML/TOML/plain text) and offers no custom-language
/// registration, so there is no dedicated nyawit-engine grammar yet.
/// The `"nyawit"` syntax for the script editor maps to the nearest
/// JavaScript grammar (strings, `//`/`/* */` comments, numbers, and
/// shared keywords such as `let`/`if`/`for`/`while`/`return` are
/// highlighted; `fn` and the nyawit builtins are not). This is only
/// colouring: the language that runs is still nyawit-engine.
pub fn language_for(syntax: &str) -> Language {
    match syntax {
        "json" => Language::Json,
        "nyawit" | "js" | "javascript" => Language::JavaScript,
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

fn from_iced(color: Color) -> nyawit_editor::Color {
    nyawit_editor::Color::rgba(
        (color.r * 255.0).round() as u8,
        (color.g * 255.0).round() as u8,
        (color.b * 255.0).round() as u8,
        (color.a * 255.0).round() as u8,
    )
}

/// The library theme built from the app's active theme tokens, so
/// every editor surface (body, script, response) reads as one app
/// instead of the library's own built-in palette. Syntax colours are
/// the app's own code colours; the error red is the calm red an
/// unresolved variable takes.
fn app_theme() -> Theme {
    let t: &'static Tokens = Palette::tokens();
    // Every colour field is overwritten from the app tokens below;
    // the library default only supplies density, font choice, and
    // reduced-motion, which its dark and light built-ins share.
    let mut theme = Theme::default();
    "Nyawit API".clone_into(&mut theme.name);
    theme.is_dark = t.dark;
    theme.background = from_iced(t.canvas);
    theme.foreground = from_iced(t.text);
    theme.current_line = from_iced(Color {
        a: if t.dark { 0.5 } else { 0.65 },
        ..t.hover
    });
    // High-contrast, VS Code-style selection fill so selected text is
    // unmistakable on every theme (including dark green/amber extensions
    // where `t.accent_soft` or `t.accent` blended into canvas and syntax).
    theme.selection = from_iced(if t.dark {
        Color::from_rgba8(0x2d, 0x61, 0x91, 0.72)
    } else {
        Color::from_rgba8(0x9f, 0xc8, 0xf8, 0.65)
    });
    theme.cursor = from_iced(t.accent);
    theme.gutter_background = from_iced(t.canvas);
    theme.line_number = from_iced(t.text_subtle);
    theme.line_number_active = from_iced(t.text_muted);
    theme.border = from_iced(t.border);
    theme.accent = from_iced(t.accent_text);
    theme.primary = from_iced(t.accent_fill);
    theme.on_primary = from_iced(t.on_accent);
    theme.surface_variant = from_iced(t.surface);
    theme.primary_container = from_iced(t.accent_soft);
    theme.on_primary_container = from_iced(t.text);
    let calm_red = crate::ui::request::variables::unresolved_color(t);
    theme.syntax.text = from_iced(t.text);
    theme.syntax.keyword = from_iced(t.syntax.literal);
    theme.syntax.string = from_iced(t.syntax.string);
    theme.syntax.number = from_iced(t.syntax.number);
    theme.syntax.comment = from_iced(t.text_subtle);
    theme.syntax.function = from_iced(t.syntax.key);
    theme.syntax.r#type = from_iced(t.syntax.key);
    theme.syntax.variable = from_iced(t.text);
    theme.syntax.property = from_iced(t.syntax.key);
    theme.syntax.punctuation = from_iced(t.syntax.punctuation);
    theme.syntax.operator = from_iced(t.syntax.punctuation);
    theme.syntax.constant = from_iced(t.syntax.literal);
    theme.syntax.attribute = from_iced(t.syntax.key);
    theme.syntax.tag = from_iced(t.syntax.key);
    theme.syntax.error = from_iced(calm_red);
    theme
}

fn to_iced(color: nyawit_editor::Color) -> Color {
    Color::from_rgba8(color.r, color.g, color.b, f32::from(color.a) / 255.0)
}

/// One visible line's geometry for the variable overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct VariableLine {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub height: f32,
    pub font_size: f32,
    pub char_width: f32,
}

/// The Nyawit editor living in tab state: library state + focus + scroll.
pub struct NyawitEditor {
    state: EditorState,
    spans: Vec<HighlightSpan>,
    /// Lines visible under folding (a cache for `view` &self).
    visible: Vec<usize>,
    /// The available fold regions (start line, end line).
    fold_ranges: Vec<(usize, usize)>,
    /// Start lines of the regions currently folded.
    folded: std::collections::BTreeSet<usize>,
    read_only: bool,
    syntax: String,
    indent_tabs: bool,
    focused: bool,
    /// IME preedit being composed, drawn underlined at the cursor.
    preedit: String,
    /// Widest line (px) seen while drawing, for scroll-x clamping
    /// and the horizontal scrollbar. A `Cell` because draw is `&self`.
    longest_seen: std::cell::Cell<f32>,
    scroll_x: f32,
    scroll_y: f32,
    viewport: Size,
    /// Background tint per document line, for the Git diff editor:
    /// removed lines on the Before side, added lines on the After
    /// side, as Android Studio colours them. Empty everywhere else.
    line_tints: std::collections::HashMap<usize, Color>,
}

impl NyawitEditor {
    pub fn new(content: &str, syntax: &str, read_only: bool) -> Self {
        let mut state = EditorState::with_text(content, language_for(syntax));
        state.set_theme(app_theme());
        let spans = state.highlights().to_vec();
        let mut editor = Self {
            state,
            spans,
            visible: Vec::new(),
            fold_ranges: Vec::new(),
            folded: std::collections::BTreeSet::new(),
            read_only,
            syntax: syntax.to_owned(),
            indent_tabs: false,
            focused: false,
            preedit: String::new(),
            longest_seen: std::cell::Cell::new(0.0),
            scroll_x: 0.0,
            scroll_y: 0.0,
            viewport: Size::new(640.0, 400.0),
            line_tints: std::collections::HashMap::new(),
        };
        editor.refresh_folds();
        editor
    }

    /// Refresh the fold cache from the library state.
    fn refresh_folds(&mut self) {
        self.visible = self.state.visible_lines();
        let folds = self.state.fold_state();
        self.fold_ranges = folds
            .ranges()
            .iter()
            .map(|range| (range.start_line, range.end_line))
            .collect();
        // Sorted by start line so draw/click can binary-search instead of
        // scanning every fold range for every visible row.
        self.fold_ranges.sort_unstable();
        self.folded = folds.folded_lines().collect();
    }

    /// The display row for document line `line`; a fold-hidden line
    /// maps to its fold head.
    fn row_of_line(&self, line: usize) -> usize {
        match self.visible.binary_search(&line) {
            Ok(row) => row,
            Err(row) => row.saturating_sub(1),
        }
    }

    /// Byte start and text of one document line, sliced from the rope.
    /// The viewport paths (draw, hover geometry, click mapping) use this
    /// instead of copying and splitting the whole buffer per frame: on a
    /// 10 MB response page that copy was the frame cost, however few
    /// rows were on screen. `line_text` on the library buffer copies the
    /// whole text too, so it is not used here.
    fn line_slice(&self, line: usize) -> Option<(usize, String)> {
        let buffer = self.state.buffer();
        let start = buffer.line_index().line_start(line)?;
        let end = buffer
            .line_index()
            .line_start(line + 1)
            .map_or_else(|| buffer.len_bytes(), |next| next.saturating_sub(1));
        let mut text = buffer.slice(start..end.max(start)).ok()?;
        if text.ends_with('\r') {
            text.pop();
        }
        Some((start, text))
    }

    /// Whether `line` starts a fold region (binary search over the
    /// sorted ranges).
    fn is_fold_start(&self, line: usize) -> bool {
        self.fold_ranges
            .binary_search_by_key(&line, |(start, _)| *start)
            .is_ok()
    }

    pub fn content(&self) -> String {
        self.state.text()
    }

    /// Tint these document lines' backgrounds (the Git diff editor's
    /// removed/added rows); replaces any tints set before.
    pub fn set_line_tints(&mut self, lines: &[usize], color: Color) {
        self.line_tints = lines.iter().map(|line| (*line, color)).collect();
    }

    /// The vertical scroll offset, so the diff editor's two sides can
    /// be kept in step.
    pub fn scroll_y(&self) -> f32 {
        self.scroll_y
    }

    fn gutter_width(&self) -> f32 {
        gutter_width(self.state.buffer().line_count())
    }

    fn max_scroll_y(&self) -> f32 {
        let total_h = TOP_PADDING + self.visible.len().max(1) as f32 * EDITOR_LINE_HEIGHT + PADDING;
        (total_h - self.viewport.height).max(0.0)
    }

    fn max_scroll_x(&self) -> f32 {
        let gw = self.gutter_width();
        let visible = (self.viewport.width - gw - PADDING * 2.0).max(char_width());
        (self.longest_seen.get() - visible).max(0.0)
    }

    /// Scrolls to `y`, clamped to this editor's own content.
    pub fn set_scroll_y(&mut self, y: f32) {
        self.scroll_y = y.clamp(0.0, self.max_scroll_y());
    }

    /// Geometry of every visible line for the variable overlay:
    /// widget-relative text origin, row height, and character width,
    /// honouring folds and both scroll offsets.
    pub fn variable_geometry(&self) -> Vec<VariableLine> {
        // Viewport rows only: the hover overlay filters to the viewport
        // anyway, and building geometry (with a text copy) for every
        // unfolded line of a large body on every view build was pure
        // waste. One row of overscan each side keeps hover exact at the
        // edges while scrolling.
        let first_row = ((self.scroll_y - TOP_PADDING) / EDITOR_LINE_HEIGHT)
            .floor()
            .max(0.0) as usize;
        let first_row = first_row.saturating_sub(1);
        let rows = (self.viewport.height / EDITOR_LINE_HEIGHT).ceil() as usize + 2;
        let gw = self.gutter_width();
        self.visible
            .iter()
            .enumerate()
            .skip(first_row)
            .take(rows)
            .filter_map(|(row, index)| {
                self.line_slice(*index).map(|(_, line)| VariableLine {
                    text: line,
                    x: gw + PADDING - self.scroll_x,
                    y: TOP_PADDING + row as f32 * EDITOR_LINE_HEIGHT - self.scroll_y,
                    height: EDITOR_LINE_HEIGHT,
                    font_size: TEXT_MD,
                    char_width: char_width(),
                })
            })
            .collect()
    }

    pub fn can_undo(&self) -> bool {
        self.state.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.state.can_redo()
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

    /// The primary cursor's line and character (not byte) column.
    pub fn cursor_position(&self) -> (usize, usize) {
        let pos = self.state.cursor_position();
        let line = self.line_slice(pos.line).map_or_default(|(_, text)| text);
        let col = line
            .get(..pos.column.min(line.len()))
            .map_or(0, |head| head.chars().count());
        (pos.line, col)
    }

    /// Select `chars` characters from (`line`, character `col`) and
    /// scroll until visible; used to reveal response find results.
    pub fn select_range(&mut self, line: usize, col: usize, chars: usize) {
        match self.line_slice(line) {
            Some((start, text)) => {
                let head: String = text.chars().take(col).collect();
                let tail: String = text.chars().skip(col).take(chars).collect();
                let offset = start + head.len();
                self.state
                    .set_selection(Selection::new(offset, offset + tail.len()));
            }
            None => {
                let end = self.state.buffer().len_bytes();
                self.state.set_selection(Selection::cursor(end));
            }
        }
        self.reveal_cursor();
    }

    /// Sync the editor theme with the active app theme.
    pub fn sync_theme(&mut self) {
        self.state.set_theme(app_theme());
        self.refresh_spans();
    }

    /// Change the highlight language to follow the app's legacy syntax
    /// name; a no-op when unchanged, so it is safe on every keystroke.
    #[cfg(test)]
    pub fn syntax(&self) -> &str {
        &self.syntax
    }

    pub fn set_syntax(&mut self, syntax: &str) {
        if self.syntax != syntax {
            syntax.clone_into(&mut self.syntax);
            self.state.set_language(language_for(syntax));
            self.longest_seen.set(0.0);
            self.refresh_spans();
            self.refresh_folds();
        }
    }

    /// Whether the buffer is structural in shape (starts with `{`/`[`
    /// and ends with its closing pair) — a JSON marker for body-syntax
    /// sniffing, without copying the whole buffer.
    pub fn looks_structural(&self) -> bool {
        let rope = self.state.buffer().rope();
        let first = rope
            .chunks()
            .flat_map(str::chars)
            .find(|c| !c.is_whitespace());
        let chunks: Vec<&str> = rope.chunks().collect();
        let last = chunks
            .iter()
            .rev()
            .flat_map(|chunk| chunk.chars().rev())
            .find(|c| !c.is_whitespace());
        matches!(
            (first, last),
            (Some('{'), Some('}')) | (Some('['), Some(']'))
        )
    }

    /// The cursor position relative to the widget, anchoring the completion popup.
    pub fn cursor_screen_position(&self) -> Option<Point> {
        let (line, col) = self.cursor_position();
        let line_text = self.line_slice(line).map_or_default(|(_, text)| text);
        let prefix: String = line_text.chars().take(col).collect();
        let gw = self.gutter_width();
        Some(Point::new(
            gw + PADDING + visual_col(&prefix) as f32 * char_width() - self.scroll_x,
            TOP_PADDING + self.row_of_line(line) as f32 * EDITOR_LINE_HEIGHT - self.scroll_y,
        ))
    }

    /// Tab inserts a real tab, not four spaces.
    pub fn set_indent_tabs(&mut self, tabs: bool) {
        self.indent_tabs = tabs;
    }

    /// Apply one message; the returned task is only for the clipboard.
    pub fn update(&mut self, msg: &Msg) -> Task<Msg> {
        match msg {
            Msg::FocusGained => self.focused = true,
            Msg::FocusLost => {
                self.focused = false;
                self.preedit.clear();
            }
            Msg::Viewport { width, height } => {
                self.viewport = Size::new(*width, *height);
                self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y());
                self.scroll_x = self.scroll_x.clamp(0.0, self.max_scroll_x());
            }
            Msg::Scrolled { dx, dy } => {
                self.scroll_y = (self.scroll_y + dy).clamp(0.0, self.max_scroll_y());
                self.scroll_x = (self.scroll_x + dx).clamp(0.0, self.max_scroll_x());
            }
            Msg::ScrollTo { x, y } => {
                if let Some(y) = y {
                    self.scroll_y = y.clamp(0.0, self.max_scroll_y());
                }
                if let Some(x) = x {
                    self.scroll_x = x.clamp(0.0, self.max_scroll_x());
                }
            }
            Msg::ImePreedit(text) => {
                if !self.read_only {
                    self.preedit.clone_from(text);
                }
            }
            Msg::ImeCommit(text) => {
                self.preedit.clear();
                if !self.read_only && !text.is_empty() {
                    self.state.apply(Action::Insert(text.clone()));
                    self.longest_seen.set(0.0);
                    self.refresh_spans();
                    self.refresh_folds();
                    self.reveal_cursor();
                }
            }
            Msg::Click {
                offset,
                extend,
                count,
            } => {
                self.focused = true;
                let offset = (*offset).min(self.state.buffer().len_bytes());
                if *extend {
                    let anchor = self.state.selection().anchor;
                    self.state.set_selection(Selection::new(anchor, offset));
                } else {
                    self.state.set_selection(Selection::cursor(offset));
                    // Double-click blocks the whole word, triple-click
                    // blocks the line, using the library's word bounds.
                    match count {
                        2 => {
                            self.state.apply(Action::SelectWord);
                        }
                        3.. => {
                            self.state.apply(Action::SelectLine);
                        }
                        _ => {}
                    }
                }
            }
            Msg::Drag { offset } => {
                let offset = (*offset).min(self.state.buffer().len_bytes());
                let anchor = self.state.selection().anchor;
                self.state.set_selection(Selection::new(anchor, offset));
            }
            Msg::Release | Msg::OpenSearch | Msg::CloseSearch => {}
            Msg::ToggleFold { line } => {
                self.state.toggle_fold(*line);
                self.refresh_folds();
            }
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
                self.longest_seen.set(0.0);
                self.refresh_spans();
                self.refresh_folds();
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
                self.longest_seen.set(0.0);
                self.refresh_spans();
                self.refresh_folds();
                self.reveal_cursor();
            }
            Msg::Action(action) => {
                if self.read_only && msg.edits_content() {
                    return Task::none();
                }
                let action = match action {
                    Action::MovePageUp { extend, rows: 0 } => Action::MovePageUp {
                        extend: *extend,
                        rows: (self.viewport.height / EDITOR_LINE_HEIGHT).floor().max(1.0) as usize,
                    },
                    Action::MovePageDown { extend, rows: 0 } => Action::MovePageDown {
                        extend: *extend,
                        rows: (self.viewport.height / EDITOR_LINE_HEIGHT).floor().max(1.0) as usize,
                    },
                    other => other.clone(),
                };
                // Typing a bracket or quote over a selection replaces
                // the selection, as in Bruno/Postman. The library
                // instead auto-surrounds the selection, so Ctrl+A then
                // typing `{"text": ...}` in the gRPC editor produced
                // `{{}"text": ...}` — select-all looked broken.
                // Auto-close stays on for an empty cursor.
                let typed = match &action {
                    Action::InsertChar(ch) => Some(*ch),
                    Action::Insert(text) => {
                        let mut chars = text.chars();
                        match (chars.next(), chars.next()) {
                            (Some(ch), None) => Some(ch),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                let replace_selection = typed.is_some_and(|ch| {
                    matches!(ch, '{' | '[' | '(' | '"' | '\'' | '`')
                        && self
                            .state
                            .selections()
                            .iter()
                            .any(|selection| !selection.is_empty())
                });
                let effect = if replace_selection {
                    let mut settings = self.state.settings();
                    let auto_close = settings.auto_close_brackets;
                    settings.auto_close_brackets = false;
                    self.state.set_settings(settings);
                    let effect = self.state.apply(action);
                    settings.auto_close_brackets = auto_close;
                    self.state.set_settings(settings);
                    effect
                } else {
                    self.state.apply(action)
                };
                if effect.text_changed {
                    self.longest_seen.set(0.0);
                    self.refresh_spans();
                    self.refresh_folds();
                }
                self.reveal_cursor();
            }
        }
        Task::none()
    }

    fn refresh_spans(&mut self) {
        self.spans = self.state.highlights().to_vec();
    }

    fn reveal_cursor(&mut self) {
        let (line, _col) = self.cursor_position();
        let top = TOP_PADDING + self.row_of_line(line) as f32 * EDITOR_LINE_HEIGHT;
        if top < self.scroll_y {
            self.scroll_y = top;
        } else if top + EDITOR_LINE_HEIGHT > self.scroll_y + self.viewport.height {
            self.scroll_y = top + EDITOR_LINE_HEIGHT - self.viewport.height;
        }
        let line_text = self.line_slice(line).map_or_default(|(_, text)| text);
        let prefix: String = line_text.chars().take(_col).collect();
        let x = visual_col(&prefix) as f32 * char_width();
        let gw = self.gutter_width();
        let visible = (self.viewport.width - gw - PADDING * 2.0).max(char_width());
        if x < self.scroll_x {
            self.scroll_x = x;
        } else if x > self.scroll_x + visible {
            self.scroll_x = x - visible;
        }
    }

    pub fn view(&self) -> Element<'_, Msg> {
        Element::new(EditorWidget {
            editor: self,
            variables: None,
        })
    }

    /// View with `{{variable}}` spans coloured in the editor's own
    /// single draw pass: a variable span replaces the syntax colour
    /// of its bytes instead of being redrawn over them, so no
    /// syntax-coloured ghost shows behind the variable colour.
    pub fn view_with_variables(&self, settings: &VariableSettings) -> Element<'_, Msg> {
        Element::new(EditorWidget {
            editor: self,
            variables: Some(settings.clone()),
        })
    }
}

struct EditorWidget<'a> {
    editor: &'a NyawitEditor,
    variables: Option<VariableSettings>,
}

/// Split base colour segments at override spans, the override colour
/// winning inside its range. The result covers exactly the base
/// range, once: no byte is drawn twice and none is dropped.
fn merge_overrides(
    base: Vec<(usize, usize, Color)>,
    overrides: &[(usize, usize, Color)],
) -> Vec<(usize, usize, Color)> {
    let mut out = Vec::new();
    for (start, end, color) in base {
        let mut cuts = vec![start, end];
        for (o_start, o_end, _) in overrides {
            if *o_start > start && *o_start < end {
                cuts.push(*o_start);
            }
            if *o_end > start && *o_end < end {
                cuts.push(*o_end);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for pair in cuts.windows(2) {
            let (s, e) = (pair[0], pair[1]);
            if s >= e {
                continue;
            }
            let colour = overrides
                .iter()
                .find(|(o_start, o_end, _)| s >= *o_start && e <= *o_end)
                .map_or(color, |(_, _, c)| *c);
            out.push((s, e, colour));
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragMode {
    Selection,
    VScrollbar { grab_offset: u32 },
    HScrollbar { grab_offset: u32 },
}

#[derive(Default)]
struct WidgetState {
    drag: Option<DragMode>,
    viewport_sent: Option<Size>,
    modifiers: Modifiers,
    last_click: Option<(std::time::Instant, Point, u8)>,
}

const SCROLLBAR_THICKNESS: f32 = 8.0;
const SCROLLBAR_THUMB: f32 = 5.0;

impl EditorWidget<'_> {
    fn gw(&self) -> f32 {
        self.editor.gutter_width()
    }

    fn vscroll_metrics(&self, area: Rectangle) -> Option<(Rectangle, Rectangle, f32)> {
        let total_h =
            TOP_PADDING + self.editor.visible.len().max(1) as f32 * EDITOR_LINE_HEIGHT + PADDING;
        if total_h <= area.height + 0.5 || area.height <= 16.0 {
            return None;
        }
        let has_h = self.hscroll_needed(area);
        let track_h = (area.height - if has_h { SCROLLBAR_THICKNESS } else { 0.0 }).max(16.0);
        let track = Rectangle {
            x: area.x + area.width - SCROLLBAR_THICKNESS,
            y: area.y,
            width: SCROLLBAR_THICKNESS,
            height: track_h,
        };
        let thumb_h = (track_h * (area.height / total_h)).clamp(24.0, track_h);
        let max_y = (total_h - area.height).max(1.0);
        let thumb_y =
            track.y + (track_h - thumb_h) * (self.editor.scroll_y / max_y).clamp(0.0, 1.0);
        let thumb = Rectangle {
            x: track.x + (SCROLLBAR_THICKNESS - SCROLLBAR_THUMB) * 0.5,
            y: thumb_y,
            width: SCROLLBAR_THUMB,
            height: thumb_h,
        };
        Some((track, thumb, max_y))
    }

    fn hscroll_needed(&self, area: Rectangle) -> bool {
        let gw = self.gw();
        let visible_w = (area.width - gw - PADDING * 2.0).max(1.0);
        self.editor.longest_seen.get() > visible_w + 0.5
    }

    fn hscroll_metrics(&self, area: Rectangle) -> Option<(Rectangle, Rectangle, f32)> {
        let gw = self.gw();
        let visible_w = (area.width - gw - PADDING * 2.0).max(1.0);
        let longest = self.editor.longest_seen.get();
        if longest <= visible_w + 0.5 || area.width <= gw + 16.0 {
            return None;
        }
        let has_v =
            TOP_PADDING + self.editor.visible.len().max(1) as f32 * EDITOR_LINE_HEIGHT + PADDING
                > area.height + 0.5;
        let track_w = (area.width - gw - if has_v { SCROLLBAR_THICKNESS } else { 0.0 }).max(16.0);
        let track = Rectangle {
            x: area.x + gw,
            y: area.y + area.height - SCROLLBAR_THICKNESS,
            width: track_w,
            height: SCROLLBAR_THICKNESS,
        };
        let thumb_w = (track_w * visible_w / longest).clamp(24.0, track_w);
        let max_x = (longest - visible_w).max(1.0);
        let thumb_x =
            track.x + (track_w - thumb_w) * (self.editor.scroll_x / max_x).clamp(0.0, 1.0);
        let thumb = Rectangle {
            x: thumb_x,
            y: track.y + (SCROLLBAR_THICKNESS - SCROLLBAR_THUMB) * 0.5,
            width: thumb_w,
            height: SCROLLBAR_THUMB,
        };
        Some((track, thumb, max_x))
    }

    /// The document line at point Y (accounting for top inset + folding).
    fn line_at_y(&self, area: Rectangle, y: f32) -> usize {
        let row = (((y - area.y - TOP_PADDING + self.editor.scroll_y) / EDITOR_LINE_HEIGHT)
            .floor()
            .max(0.0)) as usize;
        let visible = &self.editor.visible;
        if visible.is_empty() {
            0
        } else {
            visible[row.min(visible.len() - 1)]
        }
    }

    /// The byte offset of a point inside the widget area.
    fn offset_at(&self, area: Rectangle, point: Point) -> usize {
        let line = self.line_at_y(area, point.y);
        let gw = self.gw();
        let target = (point.x - area.x - gw - PADDING + self.editor.scroll_x) / char_width();
        match self.editor.line_slice(line) {
            Some((start, body)) => {
                let col = char_index_at_visual_col(&body, target.max(0.0));
                let head: String = body.chars().take(col).collect();
                start + head.len()
            }
            None => self.editor.state.buffer().len_bytes(),
        }
    }

    /// The fold line when a point hits its gutter chevron.
    fn fold_at(&self, area: Rectangle, point: Point) -> Option<usize> {
        let gw = self.gw();
        if point.x < area.x + gw - FOLD_ZONE - 2.0 || point.x > area.x + gw {
            return None;
        }
        let line = self.line_at_y(area, point.y);
        self.editor.is_fold_start(line).then_some(line)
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
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let area = layout.bounds();
        let editor = self.editor;
        let theme = editor.state.theme();
        let gw = self.gw();
        let code_clip = Rectangle {
            x: area.x + gw,
            y: area.y,
            width: (area.width - gw).max(0.0),
            height: area.height,
        };
        let gutter_clip = Rectangle {
            x: area.x,
            y: area.y,
            width: gw.min(area.width),
            height: area.height,
        };
        let fill = |renderer: &mut Renderer, bounds: Rectangle, color: Color| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    ..Default::default()
                },
                Background::Color(color),
            );
        };
        let fill_rounded =
            |renderer: &mut Renderer, bounds: Rectangle, color: Color, radius: f32| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds,
                        border: iced::Border {
                            radius: radius.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    Background::Color(color),
                );
            };
        fill(renderer, area, to_iced(theme.background));

        // Viewport-only: rows on screen slice their line from the rope;
        // the whole buffer is never copied or split to draw ~40 rows.
        let first_row = ((editor.scroll_y - TOP_PADDING) / EDITOR_LINE_HEIGHT)
            .floor()
            .max(0.0) as usize;
        let visible_rows = (area.height / EDITOR_LINE_HEIGHT).ceil() as usize + 1;
        let selection = editor.state.selection().range();
        let (cursor_line, cursor_col) = editor.cursor_position();
        let cw = char_width();

        let draw_text = |renderer: &mut Renderer,
                         content: String,
                         size: f32,
                         align_x: text::Alignment,
                         position: Point,
                         color: Color,
                         clip: Rectangle| {
            renderer.fill_text(
                text::Text {
                    content,
                    bounds: Size::new(area.width.max(clip.width), EDITOR_LINE_HEIGHT),
                    size: Pixels(size),
                    line_height: text::LineHeight::Absolute(Pixels(EDITOR_LINE_HEIGHT)),
                    font: MONO,
                    align_x,
                    align_y: iced::alignment::Vertical::Top,
                    shaping: text::Shaping::Basic,
                    wrapping: text::Wrapping::None,
                },
                position,
                color,
                clip,
            );
        };

        let hovered_fold = cursor
            .position_over(gutter_clip)
            .and_then(|pt| self.fold_at(area, pt));

        let rows_end = (first_row + visible_rows).min(editor.visible.len());
        let mut visible_slice: Vec<(usize, usize, usize, String)> =
            Vec::with_capacity(rows_end.saturating_sub(first_row));
        for row in first_row..rows_end {
            let index = editor.visible[row];
            let Some((start, line)) = editor.line_slice(index) else {
                continue;
            };
            visible_slice.push((row, index, start, line));
        }

        // Layer 1: code pane (strictly clipped to `code_clip`, so scrolled
        // text, selection highlights, and cursor never bleed onto the gutter).
        for (row, index, start, line) in &visible_slice {
            let line = line.as_str();
            let start = *start;
            let index = *index;
            let y = row_top(area.y, *row, editor.scroll_y);
            // Lines outside the widget area are not drawn: the bottom
            // line used to leak over the footer/comments below the
            // editor panel.
            if y + EDITOR_LINE_HEIGHT <= area.y || y >= area.y + area.height {
                continue;
            }
            // The diff editor's removed/added tint.
            if let Some(tint) = editor.line_tints.get(&index) {
                fill(
                    renderer,
                    Rectangle {
                        x: code_clip.x,
                        y,
                        width: code_clip.width,
                        height: EDITOR_LINE_HEIGHT,
                    },
                    *tint,
                );
            }
            if index == cursor_line && editor.focused {
                fill(
                    renderer,
                    Rectangle {
                        x: code_clip.x,
                        y,
                        width: code_clip.width,
                        height: EDITOR_LINE_HEIGHT,
                    },
                    to_iced(theme.current_line),
                );
            }

            let content_x = area.x + gw + PADDING - editor.scroll_x;
            // The visible column window: text segments outside it are not
            // drawn at all, so horizontally shifted glyphs never leak
            // into the gutter/line numbers on any renderer.
            let first_col = (editor.scroll_x / cw).ceil().max(0.0) as usize;
            let end_col =
                ((editor.scroll_x + (area.width - gw - PADDING).max(0.0)) / cw).ceil() as usize + 1;
            // The selection background on this line (clipped to `code_clip`).
            // When the selection crosses the line end (multi-line), extend it
            // by 1 cell so empty lines and line breaks still read as one
            // continuous selection, as in VS Code.
            let line_end = start + line.len();
            let crosses_newline = selection.start < selection.end
                && selection.start <= line_end
                && selection.end > line_end;
            let sel_start = selection.start.max(start);
            let sel_end = selection.end.min(line_end);
            if sel_start < sel_end || crosses_newline {
                let local_start = sel_start.saturating_sub(start).min(line.len());
                let local_end = sel_end.saturating_sub(start).min(line.len());
                let before = &line[..local_start];
                let before_col = visual_col(before);
                let inside_end_col = visual_col(&line[..local_end]);
                let raw_x = content_x + before_col as f32 * cw;
                let mut raw_w = (inside_end_col.saturating_sub(before_col)) as f32 * cw;
                if crosses_newline {
                    raw_w += cw;
                } else if raw_w <= 0.0 && local_start < local_end {
                    raw_w = cw;
                }
                let left = raw_x.max(code_clip.x);
                let right = (raw_x + raw_w).min(code_clip.x + code_clip.width);
                if right > left {
                    fill(
                        renderer,
                        Rectangle {
                            x: left,
                            y,
                            width: right - left,
                            height: EDITOR_LINE_HEIGHT,
                        },
                        to_iced(theme.selection),
                    );
                }
            }

            // Text segments per highlight span; the rest foreground-coloured.
            let mut segments: Vec<(usize, usize, Color)> = Vec::new();
            let mut covered = start;
            let span_from = editor.spans.partition_point(|span| span.range.end <= start);
            for span in &editor.spans[span_from..] {
                if span.range.start >= start + line.len() {
                    break;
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
            let segments = match &self.variables {
                Some(settings) => {
                    let overrides: Vec<(usize, usize, Color)> = settings
                        .spans(line)
                        .into_iter()
                        .map(|span| (start + span.range.start, start + span.range.end, span.color))
                        .collect();
                    merge_overrides(segments, &overrides)
                }
                None => segments,
            };
            for (s, e, color) in segments {
                let slice = &line[s - start..e - start];
                if slice.is_empty() {
                    continue;
                }
                let col = visual_col(&line[..s - start]);
                let (clipped, clipped_start) =
                    clip_segment_to_columns(&expand_tabs(slice, col), col, first_col, end_col);
                if clipped.is_empty() {
                    continue;
                }
                draw_text(
                    renderer,
                    clipped,
                    TEXT_MD,
                    text::Alignment::Left,
                    Point::new(content_x + clipped_start as f32 * cw, y),
                    color,
                    code_clip,
                );
            }
            // The folded-region marker at the head line's end, only when
            // that end is still inside the code area.
            if editor.folded.contains(&index) {
                let marker_x = content_x + visual_col(line) as f32 * cw;
                if marker_x >= code_clip.x && marker_x < code_clip.x + code_clip.width {
                    draw_text(
                        renderer,
                        " \u{22ef}".into(),
                        TEXT_MD,
                        text::Alignment::Left,
                        Point::new(marker_x, y),
                        to_iced(theme.line_number),
                        code_clip,
                    );
                }
            }

            let cursor_prefix: String = line.chars().take(cursor_col).collect();
            let cursor_x = content_x + visual_col(&cursor_prefix) as f32 * cw;
            if index == cursor_line
                && editor.focused
                && cursor_x >= code_clip.x
                && cursor_x < code_clip.x + code_clip.width
            {
                // IME preedit: composed text at the cursor, underlined,
                // not yet part of the buffer.
                if !editor.preedit.is_empty() {
                    draw_text(
                        renderer,
                        editor.preedit.clone(),
                        TEXT_MD,
                        text::Alignment::Left,
                        Point::new(cursor_x, y),
                        to_iced(theme.foreground),
                        code_clip,
                    );
                    let u_left = cursor_x.max(code_clip.x);
                    let u_right = (cursor_x + visual_col(&editor.preedit) as f32 * cw)
                        .min(code_clip.x + code_clip.width);
                    if u_right > u_left {
                        fill(
                            renderer,
                            Rectangle {
                                x: u_left,
                                y: y + EDITOR_LINE_HEIGHT - 3.0,
                                width: u_right - u_left,
                                height: 1.0,
                            },
                            to_iced(theme.cursor),
                        );
                    }
                }
                if cursor_x >= code_clip.x && cursor_x + 2.0 <= code_clip.x + code_clip.width {
                    fill(
                        renderer,
                        Rectangle {
                            x: cursor_x,
                            y: y + 2.0,
                            width: 2.0,
                            height: EDITOR_LINE_HEIGHT - 4.0,
                        },
                        to_iced(theme.cursor),
                    );
                }
            }
            let line_px = visual_col(line) as f32 * cw;
            if line_px > editor.longest_seen.get() {
                editor.longest_seen.set(line_px);
            }
        }

        // Layer 2: gutter (drawn on top with its own clip and crisp separator
        // hairline so nothing from the code pane can ever overlap line numbers).
        fill(renderer, gutter_clip, to_iced(theme.gutter_background));
        for (row, index, _, _) in &visible_slice {
            let index = *index;
            let y = row_top(area.y, *row, editor.scroll_y);
            if let Some(tint) = editor.line_tints.get(&index) {
                fill(
                    renderer,
                    Rectangle {
                        x: gutter_clip.x,
                        y,
                        width: gutter_clip.width,
                        height: EDITOR_LINE_HEIGHT,
                    },
                    *tint,
                );
            } else if index == cursor_line && editor.focused {
                fill(
                    renderer,
                    Rectangle {
                        x: gutter_clip.x,
                        y,
                        width: gutter_clip.width,
                        height: EDITOR_LINE_HEIGHT,
                    },
                    to_iced(theme.current_line),
                );
            }
            draw_text(
                renderer,
                format!("{}", index + 1),
                TEXT_MD - 1.0,
                text::Alignment::Right,
                Point::new(number_anchor_x_for(area.x, gw), y),
                to_iced(if index == cursor_line {
                    theme.line_number_active
                } else {
                    theme.line_number
                }),
                gutter_clip,
            );
            if editor.is_fold_start(index) {
                let folded = editor.folded.contains(&index);
                let is_hovered = hovered_fold == Some(index);
                draw_text(
                    renderer,
                    if folded {
                        "\u{25b8}".into()
                    } else {
                        "\u{25be}".into()
                    },
                    TEXT_MD - 2.0,
                    text::Alignment::Center,
                    Point::new(area.x + gw - FOLD_ZONE / 2.0 - 1.0, y),
                    to_iced(if is_hovered || folded {
                        theme.line_number_active
                    } else {
                        theme.line_number
                    }),
                    gutter_clip,
                );
            }
        }
        // Subtle vertical divider separating gutter and code pane.
        let mut sep = to_iced(theme.border);
        sep.a *= 0.45;
        fill(
            renderer,
            Rectangle {
                x: area.x + gw - 1.0,
                y: area.y,
                width: 1.0,
                height: area.height,
            },
            sep,
        );

        // Layer 3: scrollbars (vertical + horizontal).
        if let Some((track, thumb, _)) = self.vscroll_metrics(area) {
            let over = cursor.is_over(track);
            let mut color = to_iced(theme.line_number);
            color.a = if over { 0.85 } else { 0.42 };
            fill_rounded(renderer, thumb, color, SCROLLBAR_THUMB * 0.5);
        }
        if let Some((track, thumb, _)) = self.hscroll_metrics(area) {
            let over = cursor.is_over(track);
            let mut color = to_iced(theme.line_number);
            color.a = if over { 0.85 } else { 0.42 };
            fill_rounded(renderer, thumb, color, SCROLLBAR_THUMB * 0.5);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let area = layout.bounds();
        let state = tree.state.downcast_ref::<WidgetState>();
        if matches!(
            state.drag,
            Some(DragMode::VScrollbar { .. } | DragMode::HScrollbar { .. })
        ) {
            return mouse::Interaction::Grabbing;
        }
        if let Some(point) = cursor.position_over(area) {
            if self
                .vscroll_metrics(area)
                .is_some_and(|(track, _, _)| track.contains(point))
                || self
                    .hscroll_metrics(area)
                    .is_some_and(|(track, _, _)| track.contains(point))
            {
                return mouse::Interaction::Pointer;
            }
            if self.fold_at(area, point).is_some() {
                return mouse::Interaction::Pointer;
            }
            if point.x < area.x + self.gw() {
                return mouse::Interaction::Idle;
            }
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
        if let Event::Keyboard(iced::keyboard::Event::ModifiersChanged(mods)) = event {
            state.modifiers = *mods;
        }
        // Keep the OS input method pointed at the cursor while this
        // editor has focus, so CJK/emoji composition opens here and
        // its candidate window does not cover the text.
        if self.editor.focused && !self.editor.read_only {
            let cursor = self
                .editor
                .cursor_screen_position()
                .map_or(Point::new(area.x, area.y), |pos| {
                    Point::new(area.x + pos.x, area.y + pos.y)
                });
            shell.request_input_method(&iced_core::InputMethod::Enabled {
                cursor: Rectangle::new(cursor, Size::new(2.0, EDITOR_LINE_HEIGHT)),
                purpose: iced_core::input_method::Purpose::Normal,
                preedit: (!self.editor.preedit.is_empty()).then(|| {
                    iced_core::input_method::Preedit {
                        content: self.editor.preedit.clone(),
                        selection: None,
                        text_size: Some(Pixels(TEXT_MD)),
                    }
                }),
            });
        }
        match event {
            Event::InputMethod(iced_core::input_method::Event::Preedit(text, _))
                if self.editor.focused =>
            {
                shell.publish(Msg::ImePreedit(text.clone()));
                shell.capture_event();
            }
            Event::InputMethod(iced_core::input_method::Event::Commit(text))
                if self.editor.focused =>
            {
                shell.publish(Msg::ImeCommit(text.clone()));
                shell.capture_event();
            }
            Event::InputMethod(iced_core::input_method::Event::Closed) => {
                shell.publish(Msg::ImePreedit(String::new()));
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(point) = cursor.position_over(area) {
                    // 1. Vertical scrollbar hit / drag
                    if let Some((track, thumb, max_y)) = self.vscroll_metrics(area)
                        && track.contains(point)
                    {
                        let grab = if point.y >= thumb.y && point.y <= thumb.y + thumb.height {
                            point.y - thumb.y
                        } else {
                            let target_y = ((point.y - track.y - thumb.height * 0.5)
                                / (track.height - thumb.height).max(1.0))
                            .clamp(0.0, 1.0)
                                * max_y;
                            shell.publish(Msg::ScrollTo {
                                x: None,
                                y: Some(target_y),
                            });
                            thumb.height * 0.5
                        };
                        state.drag = Some(DragMode::VScrollbar {
                            grab_offset: grab.to_bits(),
                        });
                        shell.capture_event();
                        return;
                    }
                    // 2. Horizontal scrollbar hit / drag
                    if let Some((track, thumb, max_x)) = self.hscroll_metrics(area)
                        && track.contains(point)
                    {
                        let grab = if point.x >= thumb.x && point.x <= thumb.x + thumb.width {
                            point.x - thumb.x
                        } else {
                            let target_x = ((point.x - track.x - thumb.width * 0.5)
                                / (track.width - thumb.width).max(1.0))
                            .clamp(0.0, 1.0)
                                * max_x;
                            shell.publish(Msg::ScrollTo {
                                x: Some(target_x),
                                y: None,
                            });
                            thumb.width * 0.5
                        };
                        state.drag = Some(DragMode::HScrollbar {
                            grab_offset: grab.to_bits(),
                        });
                        shell.capture_event();
                        return;
                    }
                    // 3. Fold chevron toggle
                    if let Some(line) = self.fold_at(area, point) {
                        shell.publish(Msg::FocusGained);
                        shell.publish(Msg::ToggleFold { line });
                        shell.capture_event();
                        return;
                    }
                    // 4. Multi-click detection (double = word, triple = line)
                    let now = std::time::Instant::now();
                    let count = next_click_count(state.last_click, now, point);
                    state.last_click = Some((now, point, count));
                    state.drag = if count == 1 {
                        Some(DragMode::Selection)
                    } else {
                        // Keep word/line selection intact against tiny mouse jitter.
                        None
                    };
                    shell.publish(Msg::FocusGained);
                    shell.publish(Msg::Click {
                        offset: self.offset_at(area, point),
                        extend: state.modifiers.shift(),
                        count,
                    });
                    shell.capture_event();
                } else if self.editor.focused {
                    shell.publish(Msg::FocusLost);
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => match state.drag {
                Some(DragMode::Selection) => {
                    // Auto-scroll when drag-selecting past any viewport edge
                    // so multi-line selections can extend beyond the screen.
                    let gw = self.gw();
                    let dy = if position.y < area.y + TOP_PADDING {
                        -EDITOR_LINE_HEIGHT
                    } else if position.y > area.y + area.height - PADDING {
                        EDITOR_LINE_HEIGHT
                    } else {
                        0.0
                    };
                    let dx = if position.x < area.x + gw {
                        -char_width() * 3.0
                    } else if position.x > area.x + area.width - SCROLLBAR_THICKNESS {
                        char_width() * 3.0
                    } else {
                        0.0
                    };
                    if dx != 0.0 || dy != 0.0 {
                        shell.publish(Msg::Scrolled { dx, dy });
                    }
                    shell.publish(Msg::Drag {
                        offset: self.offset_at(area, *position),
                    });
                    shell.capture_event();
                }
                Some(DragMode::VScrollbar { grab_offset }) => {
                    if let Some((track, thumb, max_y)) = self.vscroll_metrics(area) {
                        let grab = f32::from_bits(grab_offset);
                        let frac = ((position.y - track.y - grab)
                            / (track.height - thumb.height).max(1.0))
                        .clamp(0.0, 1.0);
                        shell.publish(Msg::ScrollTo {
                            x: None,
                            y: Some(frac * max_y),
                        });
                        shell.capture_event();
                    }
                }
                Some(DragMode::HScrollbar { grab_offset }) => {
                    if let Some((track, thumb, max_x)) = self.hscroll_metrics(area) {
                        let grab = f32::from_bits(grab_offset);
                        let frac = ((position.x - track.x - grab)
                            / (track.width - thumb.width).max(1.0))
                        .clamp(0.0, 1.0);
                        shell.publish(Msg::ScrollTo {
                            x: Some(frac * max_x),
                            y: None,
                        });
                        shell.capture_event();
                    }
                }
                None => {}
            },
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.drag.is_some() =>
            {
                state.drag = None;
                shell.publish(Msg::Release);
            }
            Event::Keyboard(iced::keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(area) => {
                let (raw_dx, raw_dy) = match delta {
                    mouse::ScrollDelta::Lines { x, y } => {
                        (-x * char_width() * 4.0, -y * EDITOR_LINE_HEIGHT * 3.0)
                    }
                    mouse::ScrollDelta::Pixels { x, y } => (-x, -y),
                };
                // Shift+wheel scrolls horizontally (macOS swaps the
                // wheel axis under Shift, so dx carries the motion).
                let (dx, dy) = if state.modifiers.shift() {
                    (if raw_dx != 0.0 { raw_dx } else { raw_dy }, 0.0)
                } else {
                    (raw_dx, raw_dy)
                };
                shell.publish(Msg::Scrolled { dx, dy });
                shell.capture_event();
            }
            Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key,
                physical_key,
                modifiers,
                text: typed,
                ..
            }) if self.editor.focused => {
                state.modifiers = *modifiers;
                if let Some(msg) = key_message(
                    key,
                    *physical_key,
                    *modifiers,
                    typed.as_deref(),
                    self.editor.read_only,
                    self.editor.indent_tabs,
                ) {
                    shell.publish(msg);
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }
}

/// A command chord by its physical key's Latin letter, for layouts
/// where the logical key is not that letter (Ctrl+A must still
/// select all, as the history chords already arrange).
fn command_letter(
    key: &Key,
    physical: iced::keyboard::key::Physical,
    read_only: bool,
) -> Option<Msg> {
    match key.to_latin(physical)?.to_ascii_lowercase() {
        'a' => Some(Msg::Action(Action::SelectAll)),
        'c' => Some(Msg::Copy),
        'x' if !read_only => Some(Msg::Cut),
        'v' if !read_only => Some(Msg::Paste(String::new())),
        'f' => Some(Msg::OpenSearch),
        _ => None,
    }
}

/// Translation of keyboard keys into editor messages.
fn key_message(
    key: &Key,
    physical: iced::keyboard::key::Physical,
    modifiers: Modifiers,
    typed: Option<&str>,
    read_only: bool,
    indent_tabs: bool,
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
        Key::Named(Named::ArrowUp) => Some(Msg::Action(if modifiers.alt() && !read_only {
            if extend {
                Action::DuplicateLineOrSelection
            } else {
                Action::MoveLineUp
            }
        } else {
            Action::MoveUp { extend }
        })),
        Key::Named(Named::ArrowDown) => Some(Msg::Action(if modifiers.alt() && !read_only {
            if extend {
                Action::DuplicateLineOrSelection
            } else {
                Action::MoveLineDown
            }
        } else {
            Action::MoveDown { extend }
        })),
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
        Key::Named(Named::PageUp) if !command => {
            Some(Msg::Action(Action::MovePageUp { extend, rows: 0 }))
        }
        Key::Named(Named::PageDown) if !command => {
            Some(Msg::Action(Action::MovePageDown { extend, rows: 0 }))
        }
        Key::Named(Named::Backspace) if !read_only => Some(Msg::Action(if command {
            Action::DeleteWordLeft
        } else {
            Action::DeleteBackward
        })),
        Key::Named(Named::Delete) if !read_only => Some(Msg::Action(if command {
            Action::DeleteWordRight
        } else {
            Action::DeleteForward
        })),
        Key::Named(Named::Enter) if !read_only && !command => {
            Some(Msg::Action(Action::InsertChar('\n')))
        }
        Key::Named(Named::Tab) if !read_only && !command => Some(Msg::Action(if extend {
            Action::OutdentSelection
        } else {
            Action::Insert(if indent_tabs { "\t" } else { "    " }.to_owned())
        })),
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
            "a" | "\u{1}" => Some(Msg::Action(Action::SelectAll)),
            "d" => Some(Msg::Action(Action::SelectWord)),
            "k" if extend && !read_only => Some(Msg::Action(Action::DeleteLine)),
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
            _ => command_letter(key, physical, read_only),
        },
        _ if command => command_letter(key, physical, read_only),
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
    fn ctrl_a_selects_all_by_logical_or_physical_key() {
        use iced::keyboard::key::{Code, Physical};
        let cmd = if cfg!(target_os = "macos") {
            Modifiers::LOGO
        } else {
            Modifiers::CTRL
        };
        let logical = key_message(
            &Key::Character("a".into()),
            Physical::Code(Code::KeyA),
            cmd,
            None,
            false,
            false,
        );
        assert_eq!(logical, Some(Msg::Action(Action::SelectAll)));
        // A layout whose A key reports another character still selects.
        let physical = key_message(
            &Key::Character("ф".into()),
            Physical::Code(Code::KeyA),
            cmd,
            None,
            false,
            false,
        );
        assert_eq!(physical, Some(Msg::Action(Action::SelectAll)));
        let mut editor = NyawitEditor::new("{\"a\": 1}", "json", false);
        let _ = editor.update(&Msg::Action(Action::SelectAll));
        assert_eq!(editor.state.selected_text(), "{\"a\": 1}");
    }

    #[test]
    fn double_click_blocks_word_and_triple_click_blocks_line() {
        let mut editor =
            NyawitEditor::new("{\"title\": \"Harbor news\"}\n{\"id\": 19}", "json", true);
        let _ = editor.update(&Msg::Click {
            offset: 12,
            extend: false,
            count: 2,
        });
        assert_eq!(editor.state.selected_text(), "Harbor");
        let _ = editor.update(&Msg::Click {
            offset: 12,
            extend: false,
            count: 3,
        });
        // The line block includes its newline, as in typical editors.
        assert_eq!(
            editor.state.selected_text(),
            "{\"title\": \"Harbor news\"}\n"
        );
    }

    #[test]
    fn click_count_cycles_within_window_and_distance() {
        let now = std::time::Instant::now();
        let point = Point::new(100.0, 50.0);
        assert_eq!(next_click_count(None, now, point), 1);
        assert_eq!(next_click_count(Some((now, point, 1)), now, point), 2);
        assert_eq!(next_click_count(Some((now, point, 2)), now, point), 3);
        assert_eq!(next_click_count(Some((now, point, 3)), now, point), 1);
        let far = Point::new(200.0, 50.0);
        assert_eq!(next_click_count(Some((now, point, 1)), now, far), 1);
        let later = now + std::time::Duration::from_millis(500);
        assert_eq!(next_click_count(Some((now, point, 1)), later, point), 1);
    }

    #[test]
    fn segments_clip_to_visible_columns_when_scrolled_sideways() {
        // Regression from the owner's screenshot: a long JSON line
        // shifted horizontally over the gutter/line numbers. Only
        // the visible column window slice may be drawn.
        let text = "0123456789".repeat(30);
        let (clipped, start) = clip_segment_to_columns(&text, 0, 250, 290);
        assert_eq!(start, 250);
        assert_eq!(clipped, "0123456789".repeat(4));
        let (clipped, start) = clip_segment_to_columns("a\u{4e2d}b", 0, 2, 4);
        assert_eq!(start, 2);
        assert_eq!(clipped, " b");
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
        // The script editor uses the nyawit syntax (the nearest
        // highlight from the library registry; see language_for).
        let nyawit = NyawitEditor::new(
            "let x = 1; // hi\ntest(\"ok\", response.status == 200);",
            "nyawit",
            false,
        );
        assert!(!nyawit.spans.is_empty());
    }

    #[test]
    fn anchors_keep_numbers_in_gutter_and_first_row_below_top() {
        // Numbers end inside the gutter, before the chevron zone.
        assert!(number_anchor_x(100.0) < 100.0 + GUTTER_WIDTH - FOLD_ZONE);
        assert!(number_anchor_x(100.0) > 100.0);
        // The first line starts below the top edge, not cut off.
        assert_eq!(row_top(50.0, 0, 0.0), 50.0 + TOP_PADDING);
        assert_eq!(
            row_top(50.0, 2, 0.0) - row_top(50.0, 1, 0.0),
            EDITOR_LINE_HEIGHT
        );
    }

    #[test]
    fn char_width_is_the_bundled_mono_advance() {
        // JetBrains Mono: exactly a 0.6 em advance at TEXT_MD.
        assert!((char_width() - TEXT_MD * 0.6).abs() < 0.01);
    }

    #[test]
    fn wide_and_combining_chars_take_their_real_cells() {
        assert_eq!(visual_col("a\u{4e2d}b"), 4, "CJK is two cells");
        assert_eq!(visual_col("e\u{301}x"), 2, "combining mark is zero");
        assert_eq!(visual_col("\u{1f600}x"), 3, "emoji is two cells");
        assert_eq!(char_index_at_visual_col("a\u{4e2d}b", 2.4), 2);
        assert_eq!(char_index_at_visual_col("a\u{4e2d}b", 3.6), 3);
    }

    #[test]
    fn ime_commit_inserts_and_preedit_does_not() {
        let mut editor = NyawitEditor::new("", "txt", false);
        let _ = editor.update(&Msg::ImePreedit("\u{3042}".to_owned()));
        assert_eq!(editor.content(), "");
        let _ = editor.update(&Msg::ImeCommit("\u{3042}".to_owned()));
        assert_eq!(editor.content(), "\u{3042}");
        assert!(editor.preedit.is_empty());
    }

    #[test]
    fn tabs_map_between_visual_and_char_columns() {
        assert_eq!(visual_col("\tx"), 5);
        assert_eq!(expand_tabs("\tx", 0), "    x");
        assert_eq!(char_index_at_visual_col("\tx", 3.6), 1);
        assert_eq!(char_index_at_visual_col("abc", 1.4), 1);
        assert_eq!(char_index_at_visual_col("abc", 9.0), 3);
    }

    #[test]
    fn variable_geometry_is_viewport_bounded_on_a_huge_body() {
        let body = (0..50_000)
            .map(|i| format!("{{{{var{i}}}}} line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut editor = NyawitEditor::new(&body, "txt", true);
        let _ = editor.update(&Msg::Viewport {
            width: 800.0,
            height: 400.0,
        });
        let geometry = editor.variable_geometry();
        assert!(
            geometry.len() < 60,
            "viewport rows only, got {}",
            geometry.len()
        );
        assert!(geometry[0].text.contains("line 0"));
        editor.set_scroll_y(EDITOR_LINE_HEIGHT * 10_000.0);
        let geometry = editor.variable_geometry();
        assert!(geometry.len() < 60);
        assert!(
            geometry.iter().any(|line| line.text.contains("line 10000")),
            "scrolled geometry follows the viewport"
        );
        // Line slicing agrees with the buffer, CRLF included.
        let crlf = NyawitEditor::new("a\r\nbb\r\nccc", "txt", true);
        assert_eq!(crlf.line_slice(1), Some((3, "bb".to_owned())));
        assert_eq!(crlf.line_slice(9), None);
    }

    #[test]
    fn folding_hides_and_restores_lines() {
        let mut editor = NyawitEditor::new("{\n  \"a\": 1\n}", "json", true);
        assert_eq!(editor.visible, vec![0, 1, 2]);
        let _ = editor.update(&Msg::ToggleFold { line: 0 });
        assert_eq!(editor.visible, vec![0, 2]);
        assert!(editor.folded.contains(&0));
        let _ = editor.update(&Msg::ToggleFold { line: 0 });
        assert_eq!(editor.visible, vec![0, 1, 2]);
    }

    #[test]
    fn variable_override_draws_each_byte_once() {
        // JSON string span (yellow) with a variable inside it: the
        // merged segments cover the line exactly once, variable red
        // inside its range, syntax colour outside.
        let yellow = Color::from_rgb(0.9, 0.8, 0.3);
        let red = Color::from_rgb(0.85, 0.31, 0.31);
        let merged = merge_overrides(vec![(0, 40, yellow)], &[(10, 38, red)]);
        assert_eq!(
            merged,
            vec![(0, 10, yellow), (10, 38, red), (38, 40, yellow)]
        );
        let covered: usize = merged.iter().map(|(s, e, _)| e - s).sum();
        assert_eq!(covered, 40);
        // Override spanning several base segments.
        let merged = merge_overrides(
            vec![(0, 5, yellow), (5, 9, yellow), (9, 12, yellow)],
            &[(3, 10, red)],
        );
        assert_eq!(
            merged,
            vec![
                (0, 3, yellow),
                (3, 5, red),
                (5, 9, red),
                (9, 10, red),
                (10, 12, yellow)
            ]
        );
    }

    #[test]
    fn edit_classification() {
        assert!(Msg::Paste("x".into()).edits_content());
        assert!(!Msg::Paste(String::new()).edits_content());
        assert!(Msg::Scrolled { dx: 0.0, dy: 1.0 }.is_pointer_only());
        assert!(!Msg::Action(Action::MoveLeft { extend: false }).edits_content());
    }

    /// The gRPC request editor sequence from the GUI test: click into
    /// the `{}` editor, Ctrl+A, type a replacement object. The typed
    /// text must replace the whole selection, not land inside the
    /// old braces.
    #[test]
    fn click_ctrl_a_then_typing_replaces_the_whole_editor() {
        use iced::advanced::renderer::{Headless, Style};
        use iced::keyboard::key::{Code, Physical};
        use iced::{Pixels, Point, Size, mouse};
        use iced_runtime::user_interface::{Cache, UserInterface};

        let mut editor = NyawitEditor::new("{}", "json", false);
        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        let theme = crate::ui::theme::Palette::iced_theme_for(0);
        let style = Style {
            text_color: Color::WHITE,
        };
        let size = Size::new(600.0, 300.0);
        let mut cache = Cache::default();
        let cmd = if cfg!(target_os = "macos") {
            Modifiers::LOGO
        } else {
            Modifiers::CTRL
        };
        let key = |key: Key, physical: Physical, modifiers: Modifiers, text: Option<&str>| {
            Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key,
                modified_key: Key::Unidentified,
                physical_key: physical,
                location: iced::keyboard::Location::Standard,
                modifiers,
                text: text.map(Into::into),
                repeat: false,
            })
        };
        let mut frames: Vec<Vec<Event>> = vec![
            vec![
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
            vec![key(
                Key::Character("a".into()),
                Physical::Code(Code::KeyA),
                cmd,
                None,
            )],
        ];
        for ch in "{\"text\": \"hello-grpc\"}".chars() {
            frames.push(vec![key(
                Key::Character(ch.to_string().into()),
                Physical::Unidentified(iced::keyboard::key::NativeCode::Unidentified),
                Modifiers::empty(),
                Some(&ch.to_string()),
            )]);
        }
        for events in frames {
            let mut messages: Vec<Msg> = Vec::new();
            {
                let mut ui = UserInterface::build(editor.view(), size, cache, &mut renderer);
                let _ = ui.update(
                    &events,
                    mouse::Cursor::Available(Point::new(120.0, 20.0)),
                    &mut renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut messages,
                );
                ui.draw(
                    &mut renderer,
                    &theme,
                    &style,
                    mouse::Cursor::Available(Point::new(120.0, 20.0)),
                );
                cache = ui.into_cache();
            }
            for message in &messages {
                let _ = editor.update(message);
            }
        }
        assert!(editor.focused, "click must focus the editor");
        assert_eq!(editor.content(), "{\"text\": \"hello-grpc\"}");
    }

    #[test]
    fn gutter_widens_for_large_files_and_keeps_numbers_clear() {
        let small = gutter_width(50);
        let large = gutter_width(100_000);
        assert_eq!(small, GUTTER_WIDTH);
        assert!(large > small);
        assert!(number_anchor_x_for(100.0, large) < 100.0 + large - FOLD_ZONE);
        assert!(number_anchor_x_for(100.0, large) > 100.0);
    }

    #[test]
    fn double_and_triple_click_select_word_and_line() {
        let mut editor = NyawitEditor::new("hello world\nsecond line", "txt", true);
        let _ = editor.update(&Msg::Click {
            offset: 7,
            extend: false,
            count: 2,
        });
        assert_eq!(editor.state.selected_text(), "world");
        let _ = editor.update(&Msg::Click {
            offset: 14,
            extend: false,
            count: 3,
        });
        assert!(editor.state.selected_text().starts_with("second line"));
    }

    #[test]
    fn ide_keyboard_shortcuts_and_read_only_guard() {
        use iced::keyboard::key::{Code, Physical};
        let cmd = if cfg!(target_os = "macos") {
            Modifiers::LOGO
        } else {
            Modifiers::CTRL
        };
        let edit_bs = key_message(
            &Key::Named(Named::Backspace),
            Physical::Code(Code::Backspace),
            cmd,
            None,
            false,
            false,
        );
        assert_eq!(edit_bs, Some(Msg::Action(Action::DeleteWordLeft)));
        let ro_bs = key_message(
            &Key::Named(Named::Backspace),
            Physical::Code(Code::Backspace),
            cmd,
            None,
            true,
            false,
        );
        assert_eq!(ro_bs, None);
        let pg_down = key_message(
            &Key::Named(Named::PageDown),
            Physical::Code(Code::PageDown),
            Modifiers::SHIFT,
            None,
            true,
            false,
        );
        assert_eq!(
            pg_down,
            Some(Msg::Action(Action::MovePageDown {
                extend: true,
                rows: 0
            }))
        );
        // App-level chords stay uncaptured by the editor.
        assert_eq!(
            key_message(
                &Key::Named(Named::Enter),
                Physical::Code(Code::Enter),
                cmd,
                None,
                false,
                false,
            ),
            None
        );
        assert_eq!(
            key_message(
                &Key::Named(Named::Tab),
                Physical::Code(Code::Tab),
                cmd,
                None,
                false,
                false,
            ),
            None
        );
        assert_eq!(
            key_message(
                &Key::Character("d".into()),
                Physical::Code(Code::KeyD),
                cmd,
                None,
                true,
                false,
            ),
            Some(Msg::Action(Action::SelectWord))
        );
        assert_eq!(
            key_message(
                &Key::Character("k".into()),
                Physical::Code(Code::KeyK),
                cmd | Modifiers::SHIFT,
                None,
                false,
                false,
            ),
            Some(Msg::Action(Action::DeleteLine))
        );
    }

    #[test]
    fn selection_color_is_clearly_visible_and_multi_line_select_works() {
        let theme = app_theme();
        assert!(
            theme.selection.a >= 150,
            "selection alpha must be clearly visible: {}",
            theme.selection.a
        );
        let mut editor = NyawitEditor::new("line one\n\nline three\nline four", "txt", true);
        // Drag downward across an empty line.
        let _ = editor.update(&Msg::Click {
            offset: 5,
            extend: false,
            count: 1,
        });
        let _ = editor.update(&Msg::Drag { offset: 15 });
        assert_eq!(editor.state.selected_text(), "one\n\nline ");
        // Drag upward from line 4 to line 1.
        let _ = editor.update(&Msg::Click {
            offset: 26,
            extend: false,
            count: 1,
        });
        let _ = editor.update(&Msg::Drag { offset: 5 });
        assert_eq!(editor.state.selected_text(), "one\n\nline three\nline ");
        // Keyboard Shift+ArrowDown extends selection across lines.
        let _ = editor.update(&Msg::Click {
            offset: 0,
            extend: false,
            count: 1,
        });
        let _ = editor.update(&Msg::Action(Action::MoveDown { extend: true }));
        let _ = editor.update(&Msg::Action(Action::MoveDown { extend: true }));
        assert!(editor.state.selected_text().contains('\n'));
    }
}
