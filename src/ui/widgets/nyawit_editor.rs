//! Adapter iced untuk editor buatan Nyawit Dev (`nyawit-editor`):
//! `EditorState` library (buffer, multi-kursor, undo transaksional,
//! highlight registry) menjadi sumber kebenaran, widget ini hanya
//! menerjemahkan input iced menjadi `Action` library dan menggambar
//! baris yang terlihat dari state tersebut.
//!
//! Dipakai untuk editor body (JSON/text/GraphQL + variabelnya, nilai
//! form yang diperluas), editor script (pre-request + test), dan
//! viewer response — satu gaya editor di mana-mana. Temanya dibangun
//! dari token tema aplikasi yang aktif, bukan tema library sendiri,
/// jadi body dan response selalu mengikuti tema aplikasi.
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, mouse, renderer, text};
use iced::keyboard::{Key, Modifiers, key::Named};
use iced::{Background, Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Task};

use nyawit_editor::{Action, EditorState, HighlightSpan, Language, Selection, Theme};

use crate::ui::request::variables::VariableSettings;
use crate::ui::theme::{EDITOR_LINE_HEIGHT, GUTTER_WIDTH, MONO, Palette, TEXT_MD, Tokens};

const PADDING: f32 = 8.0;
/// Inset atas baris pertama, supaya teks tidak menempel tepi panel.
const TOP_PADDING: f32 = 6.0;
/// Lebar zona chevron folding di tepi kanan gutter.
const FOLD_ZONE: f32 = 16.0;
/// Tab berhenti tiap kelipatan kolom visual ini.
const TAB_STOP: usize = 4;

/// Lebar satu karakter pada `TEXT_MD`, diukur dari advance glyph font
/// monospace yang dibundel (bukan aproksimasi), supaya kursor, seleksi,
/// dan pemetaan klik tepat di karakter. Jatuh ke 0,6 em bila font gagal
/// di-parse.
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

/// Lebar sel satu karakter di grid monospace: 0 untuk combining
/// mark/ZWJ/variation selector, 2 untuk CJK/fullwidth/emoji lebar,
/// 1 selainnya. Tanpa ini kursor/seleksi/klik meleset sesudah teks
/// CJK atau emoji (semua char dianggap 1 kolom).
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

/// Kolom visual teks `prefix`: tab melompat ke kelipatan [`TAB_STOP`]
/// berikutnya, karakter lain selebar [`char_cells`]-nya.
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

/// Teks dengan tab diperluas sesuai kolom visual awalnya.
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

/// Potong teks segmen (tab sudah diekspansi) ke jendela kolom
/// terlihat `[first_col, end_col)`. Segmen yang digambar utuh dari
/// posisi tergeser mendatar menimpa gutter/nomor baris karena clip
/// renderer teks tidak menahan glif di luar clip; jadi yang
/// digambar hanya potongan terlihat. Karakter lebar terpotong tepi
/// diganti spasi selebar sisa terlihatnya; tanda gabung tanpa
/// karakter dasar terlihat dibuang.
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

/// Hitungan klik beruntun: klik berikutnya dalam 400 ms dan
/// berdekatan menaikkan hitungan 1 → 2 → 3 → 1 (klik tunggal,
/// dobel klik blok kata, triple klik blok baris).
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

/// Indeks karakter pada kolom visual `target` di `line` (batas terdekat).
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

/// Y atas baris tampilan `row` di dalam area widget. `fill_text` iced
/// memakai posisi sebagai jangkar: `align_y: Center` menggeser teks naik
/// setengah tinggi baris (baris pertama terpotong), jadi semua teks
/// digambar `align_y: Top` pada Y ini.
fn row_top(area_y: f32, row: usize, scroll_y: f32) -> f32 {
    area_y + TOP_PADDING + row as f32 * EDITOR_LINE_HEIGHT - scroll_y
}

/// X jangkar kanan nomor baris: `align_x: Right` berarti teks berakhir di
/// X ini, jadi harus di dalam gutter (sebelum zona chevron), bukan di
/// kiri area.
fn number_anchor_x(area_x: f32) -> f32 {
    area_x + GUTTER_WIDTH - FOLD_ZONE - 2.0
}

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
    /// Klik pada offset byte; `extend` untuk Shift+klik, `count`
    /// hitungan klik beruntun (2 = blok kata, 3 = blok baris).
    Click {
        offset: usize,
        extend: bool,
        count: u8,
    },
    /// Seret seleksi ke offset byte.
    Drag { offset: usize },
    /// Lepas tombol mouse.
    Release,
    /// Klik chevron gutter: lipat/buka wilayah di baris ini.
    ToggleFold { line: usize },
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
    /// IME composition in progress (preedit), drawn at the cursor
    /// but not yet in the buffer.
    ImePreedit(String),
    /// IME committed text: insert it like typed text.
    ImeCommit(String),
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
            Msg::ImeCommit(text) => !text.is_empty(),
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
                | Msg::ToggleFold { .. }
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
/// instead of the library's own Hutan palette. Syntax colours are
/// the app's own code colours; the error red is the calm red an
/// unresolved variable takes.
fn app_theme() -> Theme {
    let t: &'static Tokens = Palette::tokens();
    let mut theme = if t.dark {
        Theme::hutan_malam()
    } else {
        Theme::hutan_siang()
    };
    "Nyawit API".clone_into(&mut theme.name);
    theme.is_dark = t.dark;
    theme.background = from_iced(t.canvas);
    theme.foreground = from_iced(t.text);
    theme.current_line = from_iced(t.hover);
    theme.selection = from_iced(t.accent_soft);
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

/// Editor Nyawit yang hidup di state tab: state library + fokus + gulir.
pub struct NyawitEditor {
    state: EditorState,
    spans: Vec<HighlightSpan>,
    /// Baris yang terlihat menurut lipatan (cache untuk `view` &self).
    visible: Vec<usize>,
    /// Wilayah lipat (baris awal, baris akhir) yang tersedia.
    fold_ranges: Vec<(usize, usize)>,
    /// Baris awal wilayah yang sedang dilipat.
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

    /// Perbarui cache lipatan dari state library.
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

    /// Baris tampilan (row) untuk baris dokumen `line`; baris tersembunyi
    /// lipatan memetakan ke kepala lipatannya.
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

    /// Scrolls to `y`, clamped to this editor's own content.
    pub fn set_scroll_y(&mut self, y: f32) {
        let max_y = (TOP_PADDING + self.visible.len().max(1) as f32 * EDITOR_LINE_HEIGHT
            - self.viewport.height)
            .max(0.0);
        self.scroll_y = y.clamp(0.0, max_y);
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
        self.visible
            .iter()
            .enumerate()
            .skip(first_row)
            .take(rows)
            .filter_map(|(row, index)| {
                self.line_slice(*index).map(|(_, line)| VariableLine {
                    text: line,
                    x: GUTTER_WIDTH + PADDING - self.scroll_x,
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

    /// Baris dan kolom karakter (bukan byte) kursor primer.
    pub fn cursor_position(&self) -> (usize, usize) {
        let pos = self.state.cursor_position();
        let line = self.line_slice(pos.line).map_or_default(|(_, text)| text);
        let col = line
            .get(..pos.column.min(line.len()))
            .map_or(0, |head| head.chars().count());
        (pos.line, col)
    }

    /// Pilih `chars` karakter dari (`line`, `col` karakter) dan gulir
    /// sampai terlihat; dipakai reveal hasil find response.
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

    /// Sinkronkan tema editor dengan tema aplikasi yang aktif.
    pub fn sync_theme(&mut self) {
        self.state.set_theme(app_theme());
        self.refresh_spans();
    }

    /// Ganti bahasa highlight mengikuti nama sintaks lama aplikasi;
    /// no-op bila sama, supaya aman dipanggil tiap ketikan.
    #[cfg(test)]
    pub fn syntax(&self) -> &str {
        &self.syntax
    }

    pub fn set_syntax(&mut self, syntax: &str) {
        if self.syntax != syntax {
            syntax.clone_into(&mut self.syntax);
            self.state.set_language(language_for(syntax));
            self.refresh_spans();
            self.refresh_folds();
        }
    }

    /// Apakah buffer berbentuk struktural (diawali `{`/`[` dan
    /// diakhiri pasangan penutupnya) — penanda JSON untuk sniffing
    /// sintaks body, tanpa menyalin seluruh buffer.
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

    /// Posisi kursor relatif widget, untuk jangkar popup completion.
    pub fn cursor_screen_position(&self) -> Option<Point> {
        let (line, col) = self.cursor_position();
        let line_text = self.line_slice(line).map_or_default(|(_, text)| text);
        let prefix: String = line_text.chars().take(col).collect();
        Some(Point::new(
            GUTTER_WIDTH + PADDING + visual_col(&prefix) as f32 * char_width() - self.scroll_x,
            TOP_PADDING + self.row_of_line(line) as f32 * EDITOR_LINE_HEIGHT - self.scroll_y,
        ))
    }

    /// Tab menyisipkan tab sungguhan, bukan empat spasi.
    pub fn set_indent_tabs(&mut self, tabs: bool) {
        self.indent_tabs = tabs;
    }

    /// Terapkan satu pesan; task yang kembali hanya untuk clipboard.
    pub fn update(&mut self, msg: &Msg) -> Task<Msg> {
        match msg {
            Msg::FocusGained => self.focused = true,
            Msg::FocusLost => {
                self.focused = false;
                self.preedit.clear();
            }
            Msg::Viewport { width, height } => {
                self.viewport = Size::new(*width, *height);
            }
            Msg::Scrolled { dx, dy } => {
                let max_y = (TOP_PADDING + self.visible.len().max(1) as f32 * EDITOR_LINE_HEIGHT
                    - self.viewport.height)
                    .max(0.0);
                self.scroll_y = (self.scroll_y + dy).clamp(0.0, max_y);
                // Clamp horizontal scroll to the widest line seen:
                // scrolling right used to run away into empty space
                // with no way to tell where the text ended.
                let visible =
                    (self.viewport.width - GUTTER_WIDTH - PADDING * 2.0).max(char_width());
                let max_x = (self.longest_seen.get() - visible).max(0.0);
                self.scroll_x = (self.scroll_x + dx).clamp(0.0, max_x);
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
                    // Dobel klik memblok kata utuh, triple klik
                    // memblok baris, memakai batas kata library.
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
                self.refresh_spans();
                self.refresh_folds();
                self.reveal_cursor();
            }
            Msg::Action(action) => {
                if self.read_only && msg.edits_content() {
                    return Task::none();
                }
                // Typing a bracket or quote over a selection replaces
                // the selection, as in Bruno/Postman. The library
                // instead auto-surrounds the selection, so Ctrl+A then
                // typing `{"text": ...}` in the gRPC editor produced
                // `{{}"text": ...}` — select-all looked broken.
                // Auto-close stays on for an empty cursor.
                let typed = match action {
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
                    let effect = self.state.apply(action.clone());
                    settings.auto_close_brackets = auto_close;
                    self.state.set_settings(settings);
                    effect
                } else {
                    self.state.apply(action.clone())
                };
                if effect.text_changed {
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
        let visible = (self.viewport.width - GUTTER_WIDTH - PADDING * 2.0).max(char_width());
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

#[derive(Default)]
struct WidgetState {
    dragging: bool,
    viewport_sent: Option<Size>,
    /// Klik terakhir (waktu, titik, hitungan) untuk dobel/triple klik.
    last_click: Option<(std::time::Instant, Point, u8)>,
    /// Modifier terakhir, untuk Shift+roda = gulir mendatar.
    modifiers: Modifiers,
}

impl EditorWidget<'_> {
    /// Baris dokumen pada titik Y (memperhitungkan inset atas + lipatan).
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

    /// Offset byte dari titik di dalam area widget.
    fn offset_at(&self, area: Rectangle, point: Point) -> usize {
        let line = self.line_at_y(area, point.y);
        let target =
            (point.x - area.x - GUTTER_WIDTH - PADDING + self.editor.scroll_x) / char_width();
        match self.editor.line_slice(line) {
            Some((start, body)) => {
                let col = char_index_at_visual_col(&body, target.max(0.0));
                let head: String = body.chars().take(col).collect();
                start + head.len()
            }
            None => self.editor.state.buffer().len_bytes(),
        }
    }

    /// Baris lipat bila titik mengenai chevron gutter-nya.
    fn fold_at(&self, area: Rectangle, point: Point) -> Option<usize> {
        if point.x < area.x + GUTTER_WIDTH - FOLD_ZONE || point.x > area.x + GUTTER_WIDTH {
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
                         color: Color| {
            renderer.fill_text(
                text::Text {
                    content,
                    bounds: Size::new(area.width, EDITOR_LINE_HEIGHT),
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
                area,
            );
        };

        for row in first_row..(first_row + visible_rows).min(editor.visible.len()) {
            let index = editor.visible[row];
            let Some((start, line)) = editor.line_slice(index) else {
                continue;
            };
            let line = line.as_str();
            let y = row_top(area.y, row, editor.scroll_y);
            // Baris di luar area widget tidak digambar: baris
            // terbawah tadinya bocor menimpa footer/komentar di
            // bawah panel editor.
            if y + EDITOR_LINE_HEIGHT <= area.y || y >= area.y + area.height {
                continue;
            }
            // The diff editor's removed/added tint, under everything
            // else on the row but over the plain background.
            if let Some(tint) = editor.line_tints.get(&index) {
                fill(
                    renderer,
                    Rectangle {
                        x: area.x,
                        y,
                        width: area.width,
                        height: EDITOR_LINE_HEIGHT,
                    },
                    *tint,
                );
            }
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
            // Nomor baris rata kanan di dalam gutter, sejajar barisnya.
            draw_text(
                renderer,
                format!("{}", index + 1),
                TEXT_MD - 1.0,
                text::Alignment::Right,
                Point::new(number_anchor_x(area.x), y),
                to_iced(if index == cursor_line {
                    theme.line_number_active
                } else {
                    theme.line_number
                }),
            );
            // Chevron folding: berfungsi, bukan sisa widget lama.
            if editor.is_fold_start(index) {
                let folded = editor.folded.contains(&index);
                draw_text(
                    renderer,
                    if folded {
                        "\u{25b8}".into()
                    } else {
                        "\u{25be}".into()
                    },
                    TEXT_MD - 2.0,
                    text::Alignment::Center,
                    Point::new(area.x + GUTTER_WIDTH - FOLD_ZONE / 2.0, y),
                    to_iced(theme.line_number),
                );
            }

            let content_x = area.x + GUTTER_WIDTH + PADDING - editor.scroll_x;
            // Jendela kolom terlihat: teks di luar ini tidak digambar
            // sama sekali, supaya tidak menimpa gutter/nomor baris
            // saat tergeser mendatar.
            let first_col = (editor.scroll_x / cw).ceil().max(0.0) as usize;
            let end_col = ((editor.scroll_x + (area.width - GUTTER_WIDTH - PADDING).max(0.0)) / cw)
                .ceil() as usize
                + 1;
            // Latar seleksi pada baris ini, dijepit ke area kode.
            let sel_start = selection.start.max(start);
            let sel_end = selection.end.min(start + line.len());
            if sel_start < sel_end {
                let before = &line[..sel_start - start];
                let inside = &line[sel_start - start..sel_end - start];
                let rect_x = content_x + visual_col(before) as f32 * cw;
                let rect_w =
                    (visual_col(&format!("{before}{inside}")) - visual_col(before)) as f32 * cw;
                let clipped_x = rect_x.max(area.x + GUTTER_WIDTH);
                let clipped_w = (rect_x + rect_w).min(area.x + area.width) - clipped_x;
                if clipped_w > 0.0 {
                    fill(
                        renderer,
                        Rectangle {
                            x: clipped_x,
                            y,
                            width: clipped_w,
                            height: EDITOR_LINE_HEIGHT,
                        },
                        to_iced(theme.selection),
                    );
                }
            }

            // Segmen teks per span highlight; sisanya warna foreground.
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
            // Variable spans win over syntax colour inside the same
            // draw pass; nothing is painted over the glyphs later.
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
                );
            }
            // Penanda wilayah terlipat di ujung baris kepala, hanya
            // bila ujungnya masih di dalam area kode.
            if editor.folded.contains(&index) {
                let marker_x = content_x + visual_col(line) as f32 * cw;
                if marker_x >= area.x + GUTTER_WIDTH && marker_x < area.x + area.width {
                    draw_text(
                        renderer,
                        " \u{22ef}".into(),
                        TEXT_MD,
                        text::Alignment::Left,
                        Point::new(marker_x, y),
                        to_iced(theme.line_number),
                    );
                }
            }

            let cursor_prefix: String = line.chars().take(cursor_col).collect();
            let cursor_x = content_x + visual_col(&cursor_prefix) as f32 * cw;
            if index == cursor_line
                && editor.focused
                && cursor_x >= area.x + GUTTER_WIDTH
                && cursor_x < area.x + area.width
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
                    );
                    fill(
                        renderer,
                        Rectangle {
                            x: cursor_x,
                            y: y + EDITOR_LINE_HEIGHT - 3.0,
                            width: visual_col(&editor.preedit) as f32 * cw,
                            height: 1.0,
                        },
                        to_iced(theme.cursor),
                    );
                }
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
            let line_px = visual_col(line) as f32 * cw;
            if line_px > editor.longest_seen.get() {
                editor.longest_seen.set(line_px);
            }
        }
        // Horizontal scrollbar: only when some line is wider than
        // the viewport, thumb sized/positioned by scroll_x.
        let visible_w = (area.width - GUTTER_WIDTH - PADDING * 2.0).max(1.0);
        let longest = editor.longest_seen.get();
        if longest > visible_w {
            let track_x = area.x + GUTTER_WIDTH;
            let track_w = (area.width - GUTTER_WIDTH).max(1.0);
            let thumb_w = (track_w * visible_w / longest).clamp(24.0, track_w);
            let max_x = (longest - visible_w).max(1.0);
            let thumb_x = track_x + (track_w - thumb_w) * (editor.scroll_x / max_x).clamp(0.0, 1.0);
            fill(
                renderer,
                Rectangle {
                    x: thumb_x,
                    y: area.y + area.height - 6.0,
                    width: thumb_w,
                    height: 4.0,
                },
                to_iced(theme.line_number),
            );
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
                    if let Some(line) = self.fold_at(area, point) {
                        shell.publish(Msg::ToggleFold { line });
                        shell.capture_event();
                        return;
                    }
                    state.dragging = true;
                    let count =
                        next_click_count(state.last_click, std::time::Instant::now(), point);
                    state.last_click = Some((std::time::Instant::now(), point, count));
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
            Event::Keyboard(iced::keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(area) => {
                let (dx, dy) = match delta {
                    mouse::ScrollDelta::Lines { x, y } => {
                        (-x * char_width() * 3.0, -y * EDITOR_LINE_HEIGHT * 3.0)
                    }
                    mouse::ScrollDelta::Pixels { x, y } => (-x, -y),
                };
                // Shift+roda menggulir mendatar (macOS menukar sumbu
                // roda saat Shift, jadi dx yang membawa gerakan).
                let (dx, dy) = if state.modifiers.shift() {
                    (if dx != 0.0 { dx } else { dy }, 0.0)
                } else {
                    (dx, dy)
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

/// Terjemahan tombol keyboard menjadi pesan editor.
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
        Key::Named(Named::Tab) if !read_only => Some(Msg::Action(Action::Insert(
            if indent_tabs { "\t" } else { "    " }.to_owned(),
        ))),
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
            NyawitEditor::new("{\"title\": \"Batam news\"}\n{\"id\": 19}", "json", true);
        let _ = editor.update(&Msg::Click {
            offset: 12,
            extend: false,
            count: 2,
        });
        assert_eq!(editor.state.selected_text(), "Batam");
        let _ = editor.update(&Msg::Click {
            offset: 12,
            extend: false,
            count: 3,
        });
        // Blok baris menyertakan newline-nya, seperti editor lazim.
        assert_eq!(
            editor.state.selected_text(),
            "{\"title\": \"Batam news\"}\n"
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
        // Regresi screenshot Tuan: baris JSON panjang tergeser
        // mendatar menimpa gutter/nomor baris. Hanya potongan
        // jendela kolom terlihat yang boleh digambar.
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
    }

    #[test]
    fn anchors_keep_numbers_in_gutter_and_first_row_below_top() {
        // Nomor berakhir di dalam gutter, sebelum zona chevron.
        assert!(number_anchor_x(100.0) < 100.0 + GUTTER_WIDTH - FOLD_ZONE);
        assert!(number_anchor_x(100.0) > 100.0);
        // Baris pertama mulai di bawah tepi atas, bukan terpotong.
        assert_eq!(row_top(50.0, 0, 0.0), 50.0 + TOP_PADDING);
        assert_eq!(
            row_top(50.0, 2, 0.0) - row_top(50.0, 1, 0.0),
            EDITOR_LINE_HEIGHT
        );
    }

    #[test]
    fn char_width_is_the_bundled_mono_advance() {
        // JetBrains Mono: advance 0,6 em persis pada TEXT_MD.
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
        for ch in "{\"text\": \"halo-grpc\"}".chars() {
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
        assert_eq!(editor.content(), "{\"text\": \"halo-grpc\"}");
    }
}
