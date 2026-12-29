use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, renderer, svg as core_svg};
use iced::{
    Border, Color, ContentFit, Element, Event, Length, Pixels, Point, Radians, Rectangle, Size,
    Vector,
    widget::{Space, Text, container, text},
};

/// The embedded icon font. The family name `lucide` is the one baked into the TTF.
pub const ICON_FONT: iced::Font = iced::Font::with_name("lucide");

/// The app logo, decoded once for the process. Building a fresh
/// `image::Handle::from_bytes` on every frame made the title-bar logo (and
/// the start/settings logos) flicker: each redraw handed the renderer a
/// new handle to upload instead of the cached texture.
pub fn logo_handle() -> iced::widget::image::Handle {
    static LOGO_BYTES: &[u8] = include_bytes!("../../public/icon.png");
    static HANDLE: std::sync::OnceLock<iced::widget::image::Handle> = std::sync::OnceLock::new();
    HANDLE
        .get_or_init(|| iced::widget::image::Handle::from_bytes(LOGO_BYTES))
        .clone()
}

/// Default on-screen size for an icon glyph.
const DEFAULT_SIZE: f32 = crate::ui::theme::ICON_LG;

/// Canonical customizable icon names supported by `icons.json` icon packs.
/// Every icon in Nyawit checks the active extension pack by its name (and
/// optional legacy alias) before falling back to its built-in Lucide glyph or
/// inline vector path.
pub const ALL_ICON_NAMES: &[&str] = &[
    // Core 12 (shipped by default packs such as Basic Icons)
    "folder",
    "folder_open",
    "file",
    "send",
    "key",
    "globe",
    "leaf",
    "plus",
    "search",
    "settings",
    "trash",
    "edit",
    "check",
    // Navigation & surfaces
    "history",
    "environments",
    "extensions",
    "layout",
    "sparkles",
    "store",
    "book",
    "bug",
    "puzzle",
    "shield",
    "pin",
    "tag",
    "archive",
    // Protocols
    "ws",
    "sse",
    "grpc",
    // Actions & chrome
    "close",
    "copy",
    "import",
    "export",
    "folder_plus",
    "file_plus",
    "file_input",
    "folder_git",
    "curl",
    "clipboard_paste",
    "eye",
    "eye_closed",
    "refresh",
    "rotate_ccw",
    "save",
    "play",
    "panel_left",
    "columns",
    "rows",
    "minimize",
    "maximize",
    "restore",
    // Status & indicators
    "timer",
    "braces",
    "alert",
    "alert_triangle",
    "shield_alert",
    "lock",
    "unplug",
    "wifi_off",
    "hourglass",
    "ellipsis",
    "bell",
    "update",
    "info",
    // Disclosure & arrows
    "chevron_up",
    "chevron_down",
    "chevron_right",
    "arrow_right",
    "arrow_left",
    "arrow_up",
    "arrow_down",
    // VCS & misc
    "git_branch",
    "pull",
    "push",
    "palette",
    "network",
    "keyboard",
    "database",
    "code",
    "enter_key",
];

/// Fallback artwork used when no active icon pack overrides an icon's name.
#[derive(Clone, Copy)]
enum IconFallback {
    Glyph(char),
    Svg {
        key: &'static str,
        body: &'static str,
    },
}

/// A theme- and extension-aware UI icon.
///
/// Converts into an `Element` by looking up `name` (and optional `alias`) in
/// the active extension icon pack first, then falling back to the built-in
/// Lucide glyph or inline SVG. When `.color(...)` is not set, extension and
/// inline SVGs inherit `renderer::Style::text_color` from their enclosing
/// button/container automatically (preserving hover, pressed, and disabled
/// tints).
#[derive(Clone, Copy)]
pub struct Icon {
    name: &'static str,
    alias: Option<&'static str>,
    fallback: IconFallback,
    size: f32,
    color: Option<Color>,
    force_builtin: bool,
}

impl Icon {
    const fn glyph(name: &'static str, c: char) -> Self {
        Self {
            name,
            alias: None,
            fallback: IconFallback::Glyph(c),
            size: DEFAULT_SIZE,
            color: None,
            force_builtin: false,
        }
    }

    const fn glyph_alias(name: &'static str, alias: &'static str, c: char) -> Self {
        Self {
            name,
            alias: Some(alias),
            fallback: IconFallback::Glyph(c),
            size: DEFAULT_SIZE,
            color: None,
            force_builtin: false,
        }
    }

    const fn svg(name: &'static str, key: &'static str, body: &'static str) -> Self {
        Self {
            name,
            alias: None,
            fallback: IconFallback::Svg { key, body },
            size: DEFAULT_SIZE,
            color: None,
            force_builtin: false,
        }
    }

    const fn svg_alias(
        name: &'static str,
        alias: &'static str,
        key: &'static str,
        body: &'static str,
    ) -> Self {
        Self {
            name,
            alias: Some(alias),
            fallback: IconFallback::Svg { key, body },
            size: DEFAULT_SIZE,
            color: None,
            force_builtin: false,
        }
    }

    /// Canonical slug used by `icons.json` icon packs.
    #[allow(dead_code)]
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// Set rendered square icon size in logical pixels.
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = size.into().0;
        self
    }

    /// Set an explicit icon color (overriding inherited `text_color`).
    pub const fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Optionally set an explicit icon color.
    #[allow(dead_code)]
    pub const fn color_maybe(mut self, color: Option<Color>) -> Self {
        self.color = color;
        self
    }

    /// Always render the built-in Lucide glyph or inline SVG, bypassing any
    /// active extension icon pack (used for the "Built-in" preview card).
    pub const fn builtin(mut self) -> Self {
        self.force_builtin = true;
        self
    }

    /// Keep compatibility with `Text::line_height` calls if any.
    #[allow(dead_code)]
    pub fn line_height(self, _height: impl Into<iced::widget::text::LineHeight>) -> Self {
        self
    }

    fn resolve_override_handle(&self) -> Option<iced::widget::svg::Handle> {
        if self.force_builtin {
            return None;
        }
        let pack = EXTENSION_ICONS
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|(_, pack)| std::sync::Arc::clone(pack))?;
        let icon = pack
            .icon(self.name)
            .or_else(|| self.alias.and_then(|alias| pack.icon(alias)))?;
        Some(cached_path_handle(&pack.view_box, &icon.path))
    }

    fn into_element<'a, M: 'a>(self) -> Element<'a, M> {
        if let Some(handle) = self.resolve_override_handle() {
            return Element::new(ThemedSvg {
                handle,
                size: self.size,
                color: self.color,
            });
        }
        match self.fallback {
            IconFallback::Glyph(c) => {
                let mut t: Text<'a> = text(c).font(ICON_FONT).size(self.size);
                if let Some(color) = self.color {
                    t = t.color(color);
                }
                t.into()
            }
            IconFallback::Svg { key, body } => Element::new(ThemedSvg {
                handle: cached_svg_body_handle(key, body),
                size: self.size,
                color: self.color,
            }),
        }
    }
}

impl<'a, M: 'a> From<Icon> for Element<'a, M> {
    fn from(icon: Icon) -> Self {
        icon.into_element()
    }
}

/// An SVG widget that inherits `renderer::Style::text_color` when no explicit
/// color override is given, so extension icons inside buttons, menus, and
/// toolbars tint identically to font glyphs on hover, press, and disabled.
struct ThemedSvg {
    handle: iced::widget::svg::Handle,
    size: f32,
    color: Option<Color>,
}

impl<M, Theme, Renderer> Widget<M, Theme, Renderer> for ThemedSvg
where
    Renderer: core_svg::Renderer,
{
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(
            Length::Fixed(self.size),
            Length::Fixed(self.size),
            Size::new(self.size, self.size),
        ))
    }

    fn update(
        &mut self,
        _state: &mut Tree,
        _event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        _shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
    }

    fn draw(
        &self,
        _state: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let Size { width, height } = renderer.measure_svg(&self.handle);
        if width == 0 || height == 0 {
            return;
        }
        let image_size = Size::new(width as f32, height as f32);
        let bounds = layout.bounds();
        let adjusted_fit = ContentFit::Contain.fit(image_size, bounds.size());
        let scale = Vector::new(
            adjusted_fit.width / image_size.width,
            adjusted_fit.height / image_size.height,
        );
        let final_size = image_size * scale;
        let position = Point::new(
            bounds.center_x() - final_size.width / 2.0,
            bounds.center_y() - final_size.height / 2.0,
        );
        let drawing_bounds = Rectangle::new(position, final_size);
        renderer.draw_svg(
            core_svg::Svg {
                handle: self.handle.clone(),
                color: Some(self.color.unwrap_or(style.text_color)),
                rotation: Radians(0.0),
                opacity: 1.0,
            },
            drawing_bounds,
            bounds,
        );
    }
}

/// The switched-on icon extension's pack, when one is active.
/// Every icon in this module checks this pack before falling back to its
/// built-in Lucide glyph or inline SVG.
static EXTENSION_ICONS: std::sync::RwLock<
    Option<(String, std::sync::Arc<nyawit_extensions::IconPack>)>,
> = std::sync::RwLock::new(None);

/// Switch an icon extension on with its validated pack.
pub fn set_extension_icons(id: &str, pack: nyawit_extensions::IconPack) {
    *EXTENSION_ICONS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some((id.to_owned(), std::sync::Arc::new(pack)));
}

/// Switch the icon extension off, back to the lucide glyphs.
pub fn clear_extension_icons() {
    *EXTENSION_ICONS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// The active icon extension's id, when one is switched on.
#[cfg(test)]
pub fn extension_icons_id() -> Option<String> {
    EXTENSION_ICONS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|(id, _)| id.clone())
}

fn cached_path_handle(view_box: &str, path: &str) -> iced::widget::svg::Handle {
    static HANDLES: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<String, iced::widget::svg::Handle>>,
    > = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let key = format!("{view_box}\n{path}");
    let mut handles = HANDLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    handles
        .entry(key)
        .or_insert_with(|| {
            let document = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{view_box}\">\
                 <path d=\"{path}\" fill=\"none\" stroke=\"#000\" stroke-width=\"2\" \
                 stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>"
            );
            iced::widget::svg::Handle::from_memory(document.into_bytes())
        })
        .clone()
}

fn cached_svg_body_handle(key: &'static str, body: &'static str) -> iced::widget::svg::Handle {
    static HANDLES: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<&'static str, iced::widget::svg::Handle>>,
    > = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut handles = HANDLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    handles
        .entry(key)
        .or_insert_with(|| {
            let doc = format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" \
                 fill=\"none\" stroke=\"#000\" stroke-width=\"2\" \
                 stroke-linecap=\"round\" stroke-linejoin=\"round\">{body}</svg>"
            );
            iced::widget::svg::Handle::from_memory(doc.into_bytes())
        })
        .clone()
}

/// Render a single validated SVG path string (cached by `(view_box, path)`).
fn render_svg_path<'a, M: 'a>(
    view_box: &str,
    path: &str,
    size: f32,
    color: Color,
) -> Element<'a, M> {
    crate::ui::components::animated_icon(Element::new(ThemedSvg {
        handle: cached_path_handle(view_box, path),
        size,
        color: Some(color),
    }))
}

/// Render an icon from a specific [`nyawit_extensions::IconPack`] (used for
/// side-by-side preview cards in Settings -> Icons).
pub fn pack_icon<'a, M: 'a>(
    pack: &nyawit_extensions::IconPack,
    name: &str,
    size: f32,
    color: Color,
) -> Option<Element<'a, M>> {
    let icon = pack.icon(name)?;
    Some(render_svg_path(&pack.view_box, &icon.path, size, color))
}

/// Look up any icon in [`ALL_ICON_NAMES`] by slug (active pack override when
/// present, built-in fallback otherwise).
pub fn by_name<'a, M: 'a>(name: &str, size: f32, color: Color) -> Option<Element<'a, M>> {
    let icon = icon_struct_by_name(name)?;
    Some(crate::ui::components::animated_icon(
        icon.size(size).color(color),
    ))
}

fn anim_icon<'a, M: 'a>(icon: Icon, size: f32, color: Color) -> Element<'a, M> {
    crate::ui::components::animated_icon(icon.size(size).color(color))
}

/// Core animated element helpers (extension-pack aware, fallback to built-in).
pub fn folder_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(folder(), size, color)
}

pub fn send_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(send(), size, color)
}

pub fn globe_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(globe(), size, color)
}

pub fn leaf_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(
        Icon::glyph_alias("leaf", "environments", '\u{e529}'),
        size,
        color,
    )
}

pub fn plus_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(plus(), size, color)
}

pub fn search_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(search(), size, color)
}

pub fn settings_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(settings(), size, color)
}

pub fn check_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(check(), size, color)
}

const fn pin_icon() -> Icon {
    Icon::svg(
        "pin",
        "pin",
        "<path d=\"M12 17v5\"/>\
         <path d=\"M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z\"/>",
    )
}

/// Crisp vector pin icon (replaces the missing `U+E259` glyph in `lucide.ttf`).
pub fn pin_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(pin_icon(), size, color)
}

const fn tag_icon() -> Icon {
    Icon::svg(
        "tag",
        "tag",
        "<path d=\"M12.586 2.586A2 2 0 0 0 11.172 2H4a2 2 0 0 0-2 2v7.172a2 2 0 0 0 .586 1.414l8.704 8.704a2.426 2.426 0 0 0 3.42 0l6.58-6.58a2.426 2.426 0 0 0 0-3.42z\"/>\
         <circle cx=\"7.5\" cy=\"7.5\" r=\".5\" fill=\"#000\"/>",
    )
}

/// Crisp vector tag icon (replaces the missing `U+E17F` glyph in `lucide.ttf`).
pub fn tag_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(tag_icon(), size, color)
}

const fn archive_icon() -> Icon {
    Icon::svg(
        "archive",
        "archive",
        "<rect width=\"20\" height=\"5\" x=\"2\" y=\"3\" rx=\"1\"/>\
         <path d=\"M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8\"/>\
         <path d=\"M10 12h4\"/>",
    )
}

/// Crisp vector archive icon (replaces the missing `U+E041` glyph in `lucide.ttf`).
pub fn archive_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(archive_icon(), size, color)
}

const fn ws_icon() -> Icon {
    Icon::svg_alias(
        "ws",
        "proto-ws",
        "proto-ws",
        "<path d=\"m17 2 4 4-4 4\"/>\
         <path d=\"M3 11v-1a4 4 0 0 1 4-4h14\"/>\
         <path d=\"m7 22-4-4 4-4\"/>\
         <path d=\"M21 13v1a4 4 0 0 1-4 4H3\"/>",
    )
}

/// Crisp vector bidirectional icon for WebSocket (`WS`).
pub fn ws_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(ws_icon(), size, color)
}

const fn sse_icon() -> Icon {
    Icon::svg_alias(
        "sse",
        "proto-sse",
        "proto-sse",
        "<path d=\"M4.9 19.1C1 15.2 1 8.8 4.9 4.9\"/>\
         <path d=\"M7.8 16.2c-2.3-2.3-2.3-6.1 0-8.5\"/>\
         <circle cx=\"12\" cy=\"12\" r=\"2\"/>\
         <path d=\"M16.2 7.8c2.3 2.3 2.3 6.1 0 8.5\"/>\
         <path d=\"M19.1 4.9C23 8.8 23 15.1 19.1 19\"/>",
    )
}

/// Crisp vector radio/stream icon for Server-Sent Events (`SSE`).
pub fn sse_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(sse_icon(), size, color)
}

const fn grpc_icon() -> Icon {
    Icon::svg_alias(
        "grpc",
        "proto-grpc",
        "proto-grpc",
        "<path d=\"M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z\"/>\
         <path d=\"m3.3 7 8.7 5 8.7-5\"/>\
         <path d=\"M12 22V12\"/>",
    )
}

/// Crisp vector cube/RPC icon for `gRPC`.
pub fn grpc_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(grpc_icon(), size, color)
}

const fn shield_icon() -> Icon {
    Icon::svg(
        "shield",
        "shield",
        "<path d=\"M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z\"/>\
         <path d=\"m9 12 2 2 4-4\"/>",
    )
}

/// Crisp vector shield icon for permissions & trust sections.
pub fn shield_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(shield_icon(), size, color)
}

const fn puzzle_icon() -> Icon {
    Icon::svg(
        "puzzle",
        "puzzle",
        "<path d=\"M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z\"/>",
    )
}

/// Crisp vector puzzle icon for extensions / component packs.
pub fn puzzle_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(puzzle_icon(), size, color)
}

const fn extensions_icon() -> Icon {
    Icon::svg_alias(
        "extensions",
        "extensions-blocks",
        "extensions-blocks",
        "<rect width=\"7\" height=\"7\" x=\"14\" y=\"3\" rx=\"1\"/>\
         <path d=\"M10 21V8a1 1 0 0 0-1-1H4a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-5a1 1 0 0 0-1-1H3\"/>",
    )
}

/// Modern blocks mark for Extensions: interlocking squares, the
/// VS Code / Lucide `blocks` shape. The subsetted icon font has no
/// blocks/puzzle glyph, so the rail used to fall back to the plain
/// `code` glyph — the same mark as Generate Code.
pub fn extensions_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(extensions_icon(), size, color)
}

const fn bug_icon() -> Icon {
    Icon::svg(
        "bug",
        "bug",
        "<path d=\"m8 2 1.88 1.88\"/>\
         <path d=\"M14.12 3.88 16 2\"/>\
         <path d=\"M9 7.13v-1a3.003 3.003 0 1 1 6 0v1\"/>\
         <path d=\"M12 20c-3.3 0-6-2.7-6-6v-3a4 4 0 0 1 4-4h4a4 4 0 0 1 4 4v3c0 3.3-2.7 6-6 6\"/>\
         <path d=\"M12 20v-9\"/>\
         <path d=\"M6.53 9C4.6 8.8 3 7.1 3 5\"/>\
         <path d=\"M6 13H2\"/>\
         <path d=\"M3 21c0-2.1 1.7-3.9 3.8-4\"/>\
         <path d=\"M20.97 5c0 2.1-1.6 3.8-3.5 4\"/>\
         <path d=\"M22 13h-4\"/>\
         <path d=\"M17.2 17c2.1.1 3.8 1.9 3.8 4\"/>",
    )
}

/// Crisp vector bug icon for Report bug actions.
pub fn bug_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(bug_icon(), size, color)
}

const fn store_icon() -> Icon {
    Icon::svg(
        "store",
        "store",
        "<path d=\"m2 7 4.41-4.41A2 2 0 0 1 7.83 2h8.34a2 2 0 0 1 1.42.59L22 7\"/>\
         <path d=\"M4 12v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8\"/>\
         <path d=\"M15 22v-4a2 2 0 0 0-2-2h-2a2 2 0 0 0-2 2v4\"/>\
         <path d=\"M2 7h20\"/>\
         <path d=\"M22 7v3a2 2 0 0 1-2 2a2.7 2.7 0 0 1-1.59-.63.7.7 0 0 0-.82 0A2.7 2.7 0 0 1 16 12a2.7 2.7 0 0 1-1.59-.63.7.7 0 0 0-.82 0A2.7 2.7 0 0 1 12 12a2.7 2.7 0 0 1-1.59-.63.7.7 0 0 0-.82 0A2.7 2.7 0 0 1 8 12a2.7 2.7 0 0 1-1.59-.63.7.7 0 0 0-.82 0A2.7 2.7 0 0 1 4 12a2 2 0 0 1-2-2V7\"/>",
    )
}

/// Crisp vector store icon for the Stores tab.
pub fn store_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(store_icon(), size, color)
}

const fn layout_icon() -> Icon {
    Icon::svg_alias(
        "layout",
        "layout_dashboard",
        "layout_dashboard",
        "<rect width=\"7\" height=\"9\" x=\"3\" y=\"3\" rx=\"1\"/>\
         <rect width=\"7\" height=\"5\" x=\"14\" y=\"3\" rx=\"1\"/>\
         <rect width=\"7\" height=\"9\" x=\"14\" y=\"12\" rx=\"1\"/>\
         <rect width=\"7\" height=\"5\" x=\"3\" y=\"16\" rx=\"1\"/>",
    )
}

/// Crisp vector layout-dashboard icon for UI panel extensions.
pub fn layout_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(layout_icon(), size, color)
}

const fn sparkles_icon() -> Icon {
    Icon::svg(
        "sparkles",
        "sparkles",
        "<path d=\"M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z\"/>\
         <path d=\"M20 3v4\"/>\
         <path d=\"M22 5h-4\"/>",
    )
}

/// Crisp vector sparkles icon for icon packs.
pub fn sparkles_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(sparkles_icon(), size, color)
}

const fn book_icon() -> Icon {
    Icon::svg_alias(
        "book",
        "book_open",
        "book_open",
        "<path d=\"M12 7v14\"/>\
         <path d=\"M3 18a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h5a4 4 0 0 1 4 4 4 4 0 0 1 4-4h5a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6a3 3 0 0 0-3 3 3 3 0 0 0-3-3z\"/>",
    )
}

/// Crisp vector box/book icon for README & documentation.
pub fn book_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    anim_icon(book_icon(), size, color)
}

// ── Sidebar rail ────────────────────────────────────────────────────────────────
pub const fn collections() -> Icon {
    Icon::glyph("folder", '\u{e0d7}')
} // folder
pub const fn history() -> Icon {
    Icon::glyph("history", '\u{e1f5}')
} // history
pub const fn environments() -> Icon {
    Icon::glyph_alias("environments", "leaf", '\u{e529}')
} // layers
pub const fn settings() -> Icon {
    Icon::glyph("settings", '\u{e154}')
} // settings

// ── Actions ─────────────────────────────────────────────────────────────────────
pub const fn close() -> Icon {
    Icon::glyph("close", '\u{e1b2}')
} // x
pub const fn edit() -> Icon {
    Icon::glyph("edit", '\u{e1f9}')
} // pencil
pub const fn copy() -> Icon {
    Icon::glyph("copy", '\u{e09e}')
} // copy
pub const fn import() -> Icon {
    Icon::glyph("import", '\u{e0b2}')
} // download
pub const fn export() -> Icon {
    Icon::glyph("export", '\u{e19e}')
} // upload
pub const fn search() -> Icon {
    Icon::glyph("search", '\u{e151}')
} // search
pub const fn plus() -> Icon {
    Icon::glyph("plus", '\u{e13d}')
} // plus
pub const fn folder() -> Icon {
    Icon::glyph("folder", '\u{e0d7}')
} // folder

/// Expanded folder icon (overrides via `folder_open` in `icons.json`).
pub const fn folder_open() -> Icon {
    Icon::svg_alias(
        "folder_open",
        "folder",
        "folder_open",
        "<path d=\"m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2\"/>",
    )
}

/// Resolve a VS Code-style folder icon from its display name and open state.
///
/// Order of precedence:
/// 1. Active extension pack's `folder_names_open` / `folder_names` mapping.
/// 2. Built-in semantic API/project folder-name mapping (exact name, then
///    tokens split by `-`, `_`, ` `, `.`, `/`).
/// 3. `folder_open()` when expanded, or `folder()` when collapsed.
pub fn folder_for_name(name: &str, open: bool) -> Icon {
    if let Some(pack) = EXTENSION_ICONS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|(_, pack)| std::sync::Arc::clone(pack))
        && let Some(target_slug) = pack.folder_icon_name(name, open)
        && let Some(icon) = icon_struct_by_name(target_slug)
    {
        return icon;
    }
    let lower = name.trim().to_ascii_lowercase();
    let trimmed = lower.trim_start_matches(['.', '_']);
    if let Some(icon) = semantic_folder_icon(trimmed) {
        return icon;
    }
    for token in trimmed.split(['-', '_', ' ', '.', '/']) {
        if !token.is_empty()
            && let Some(icon) = semantic_folder_icon(token)
        {
            return icon;
        }
    }
    if open { folder_open() } else { folder() }
}

fn semantic_folder_icon(token: &str) -> Option<Icon> {
    let icon = match token {
        "auth" | "oauth" | "login" | "logout" | "signin" | "signup" | "session" | "sessions"
        | "token" | "tokens" | "security" | "rbac" | "permission" | "permissions" => lock(),
        "key" | "keys" | "secret" | "secrets" | "cert" | "certs" | "ssl" | "tls" | "crypto" => {
            Icon::glyph("key", '\u{e10b}')
        }
        "admin" | "internal" | "system" | "ops" | "devops" | "infra" | "user" | "users"
        | "profile" | "profiles" | "account" | "accounts" | "member" | "members" | "team"
        | "teams" => shield_icon(),
        "api" | "apis" | "rest" | "v1" | "v2" | "v3" | "v4" | "endpoint" | "endpoints"
        | "route" | "routes" => globe(),
        "graphql" | "gql" => braces(),
        "grpc" | "proto" | "protobuf" | "rpc" => grpc_icon(),
        "ws" | "websocket" | "websockets" | "socket" | "sockets" | "realtime" => ws_icon(),
        "sse" | "stream" | "streams" | "event" | "events" | "webhook" | "webhooks" | "hook"
        | "hooks" => sse_icon(),
        "config" | "configs" | "configuration" | "setting" | "settings" | "env" | "envs"
        | "environment" | "environments" => settings(),
        "doc" | "docs" | "documentation" | "guide" | "guides" | "readme" | "wiki" | "manual" => {
            book_icon()
        }
        "test" | "tests" | "spec" | "specs" | "e2e" | "integration" | "unit" | "mock" | "mocks"
        | "fixture" | "fixtures" | "debug" | "qa" => bug_icon(),
        "db" | "database" | "databases" | "data" | "sql" | "postgres" | "mysql" | "mongo"
        | "redis" | "storage" | "cache" | "model" | "models" | "schema" | "schemas"
        | "migration" | "migrations" => database(),
        "git" | "github" | "gitlab" | "vcs" | "repo" | "repos" | "ci" => folder_git(),
        "billing" | "payment" | "payments" | "order" | "orders" | "invoice" | "invoices"
        | "store" | "shop" | "cart" | "checkout" | "product" | "products" | "catalog" => {
            store_icon()
        }
        "search" | "find" | "filter" | "query" | "queries" => search(),
        "upload" | "uploads" | "download" | "downloads" | "import" | "imports" | "export"
        | "exports" | "archive" | "backup" | "backups" => archive_icon(),
        "code" | "script" | "scripts" | "src" | "lib" | "util" | "utils" | "helper" | "helpers"
        | "core" | "common" | "shared" | "sdk" | "component" | "components" | "module"
        | "modules" | "plugin" | "plugins" | "extension" | "extensions" => code(),
        "tag" | "tags" | "label" | "labels" | "category" | "categories" => tag_icon(),
        "pin" | "pinned" | "favorite" | "favorites" | "starred" | "bookmark" | "bookmarks" => {
            pin_icon()
        }
        "notify" | "notification" | "notifications" | "mail" | "email" | "emails" | "inbox"
        | "message" | "messages" | "alert" | "alerts" => bell(),
        "history" | "log" | "logs" | "audit" | "activity" | "changelog" => history(),
        "health" | "status" | "metric" | "metrics" | "monitor" | "monitoring" | "telemetry"
        | "ping" | "timer" | "cron" | "job" | "jobs" | "scheduler" => timer(),
        "network" | "proxy" | "gateway" | "dns" | "cdn" | "http" | "https" => network(),
        "theme" | "themes" | "style" | "styles" | "ui" | "design" | "appearance" | "color"
        | "colors" | "asset" | "assets" | "image" | "images" | "media" | "icon" | "icons" => {
            palette()
        }
        _ => return None,
    };
    Some(icon)
}

fn icon_struct_by_name(name: &str) -> Option<Icon> {
    let icon = match name {
        "folder" => folder(),
        "folder_open" => folder_open(),
        "file" => example(),
        "send" => send(),
        "key" => Icon::glyph("key", '\u{e10b}'),
        "globe" => globe(),
        "leaf" => Icon::glyph_alias("leaf", "environments", '\u{e529}'),
        "plus" => plus(),
        "search" => search(),
        "settings" => settings(),
        "trash" => trash(),
        "edit" => edit(),
        "check" => check(),
        "history" => history(),
        "environments" => environments(),
        "extensions" => extensions_icon(),
        "layout" => layout_icon(),
        "sparkles" => sparkles_icon(),
        "store" => store_icon(),
        "book" => book_icon(),
        "bug" => bug_icon(),
        "puzzle" => puzzle_icon(),
        "shield" => shield_icon(),
        "pin" => pin_icon(),
        "tag" => tag_icon(),
        "archive" => archive_icon(),
        "ws" => ws_icon(),
        "sse" => sse_icon(),
        "grpc" => grpc_icon(),
        "close" => close(),
        "copy" => copy(),
        "import" => import(),
        "export" => export(),
        "folder_plus" => folder_plus(),
        "file_plus" => file_plus(),
        "file_input" => file_input(),
        "folder_git" => folder_git(),
        "curl" => curl(),
        "clipboard_paste" => clipboard_paste(),
        "eye" => eye(),
        "eye_closed" => eye_closed(),
        "refresh" => refresh(),
        "rotate_ccw" => rotate_ccw(),
        "save" => save(),
        "play" => play(),
        "panel_left" => panel_left(),
        "columns" => columns(),
        "rows" => rows(),
        "minimize" => Icon::glyph("minimize", '\u{e11c}'),
        "maximize" => Icon::glyph("maximize", '\u{e167}'),
        "restore" => Icon::glyph("restore", '\u{e09e}'),
        "timer" => timer(),
        "braces" => braces(),
        "alert" => alert(),
        "alert_triangle" => alert_triangle(),
        "shield_alert" => shield_alert(),
        "lock" => lock(),
        "unplug" => unplug(),
        "wifi_off" => wifi_off(),
        "hourglass" => hourglass(),
        "ellipsis" => ellipsis(),
        "bell" => bell(),
        "update" => Icon::glyph("update", '\u{e07b}'),
        "info" => info(),
        "chevron_up" => chevron_up(),
        "chevron_down" => chevron_down(),
        "chevron_right" => chevron_right(),
        "arrow_right" => arrow_right(),
        "arrow_left" => arrow_left(),
        "arrow_up" => arrow_up(),
        "arrow_down" => arrow_down(),
        "git_branch" => git_branch(),
        "pull" => pull(),
        "push" => push(),
        "palette" => palette(),
        "network" => network(),
        "keyboard" => keyboard(),
        "database" => database(),
        "code" => code(),
        "enter_key" => enter_key(),
        _ => return None,
    };
    Some(icon)
}
pub const fn folder_plus() -> Icon {
    Icon::glyph("folder_plus", '\u{e0d9}')
} // folder-plus
pub const fn send() -> Icon {
    Icon::glyph("send", '\u{e152}')
} // send
/// cURL export. Was `settings-2` (a sliders glyph), which read as a settings
/// toggle sitting next to Send; a terminal prompt says "command line".
pub const fn curl() -> Icon {
    Icon::glyph("curl", '\u{e20a}')
} // square-terminal
pub const fn clipboard_paste() -> Icon {
    Icon::glyph("clipboard_paste", '\u{e3e8}')
} // clipboard-paste
pub const fn eye() -> Icon {
    Icon::glyph("eye", '\u{e0ba}')
}
pub const fn eye_closed() -> Icon {
    Icon::glyph("eye_closed", '\u{e0bb}')
}

// ── Meta / status ───────────────────────────────────────────────────────────────
pub const fn timer() -> Icon {
    Icon::glyph("timer", '\u{e1e0}')
} // timer
pub const fn globe() -> Icon {
    Icon::glyph("globe", '\u{e0e8}')
} // globe
pub const fn braces() -> Icon {
    Icon::glyph("braces", '\u{e36a}')
} // braces
pub const fn check() -> Icon {
    Icon::glyph("check", '\u{e06c}')
} // check
pub const fn alert() -> Icon {
    Icon::glyph("alert", '\u{e077}')
} // alert-circle
pub const fn lock() -> Icon {
    Icon::glyph("lock", '\u{e10b}')
} // lock
pub const fn refresh() -> Icon {
    Icon::glyph("refresh", '\u{e145}')
} // refresh-cw

pub const fn unplug() -> Icon {
    Icon::glyph("unplug", '\u{e45d}')
}
pub const fn wifi_off() -> Icon {
    Icon::glyph("wifi_off", '\u{e1af}')
}
pub const fn shield_alert() -> Icon {
    Icon::glyph("shield_alert", '\u{e1fe}')
}
pub const fn hourglass() -> Icon {
    Icon::glyph("hourglass", '\u{e296}')
}
pub const fn alert_triangle() -> Icon {
    Icon::glyph("alert_triangle", '\u{e193}')
}
pub const fn ellipsis() -> Icon {
    Icon::glyph("ellipsis", '\u{e0b6}')
}
#[cfg(not(target_os = "macos"))]
pub const fn minimize() -> Icon {
    Icon::glyph("minimize", '\u{e11c}')
}
#[cfg(not(target_os = "macos"))]
pub const fn maximize() -> Icon {
    Icon::glyph("maximize", '\u{e167}')
}
#[cfg(not(target_os = "macos"))]
pub const fn restore() -> Icon {
    Icon::glyph("restore", '\u{e09e}')
}
pub const fn panel_left() -> Icon {
    Icon::glyph("panel_left", '\u{e12a}')
}
pub const fn columns() -> Icon {
    Icon::glyph("columns", '\u{e098}')
}
pub const fn rows() -> Icon {
    Icon::glyph("rows", '\u{e439}')
}
pub const fn bell() -> Icon {
    Icon::glyph("bell", '\u{e059}')
}
#[cfg(feature = "self-update")]
pub const fn update() -> Icon {
    Icon::glyph("update", '\u{e07b}')
}
pub const fn chevron_up() -> Icon {
    Icon::glyph("chevron_up", '\u{e070}')
}

// ── Tree / disclosure ─────────────────────────────────────────────────────────────
pub const fn chevron_down() -> Icon {
    Icon::glyph("chevron_down", '\u{e06d}')
}
pub const fn chevron_right() -> Icon {
    Icon::glyph("chevron_right", '\u{e06f}')
}

// ── Direction / VCS / keys ────────────────────────────────────────────────────────
pub const fn arrow_right() -> Icon {
    Icon::glyph("arrow_right", '\u{e049}')
}
pub const fn arrow_left() -> Icon {
    Icon::glyph("arrow_left", '\u{e048}')
}
pub const fn git_branch() -> Icon {
    Icon::glyph("git_branch", '\u{e0e2}')
} // git-branch
pub const fn arrow_up() -> Icon {
    Icon::glyph("arrow_up", '\u{e04a}')
} // arrow-up
pub const fn arrow_down() -> Icon {
    Icon::glyph("arrow_down", '\u{e042}')
} // arrow-down
/// The corner-down-left icon, for the Enter keycap.
pub const fn enter_key() -> Icon {
    Icon::glyph("enter_key", '\u{e0a1}')
}

pub const fn more() -> Icon {
    Icon::glyph("ellipsis", '\u{e0b6}')
} // ellipsis
pub const fn file_plus() -> Icon {
    Icon::glyph("file_plus", '\u{e0c9}')
}
pub const fn trash() -> Icon {
    Icon::glyph("trash", '\u{e18e}')
} // trash-2
pub const fn file_input() -> Icon {
    Icon::glyph("file_input", '\u{e0c5}')
}
pub const fn folder_git() -> Icon {
    Icon::glyph("folder_git", '\u{e409}')
}
pub const fn rotate_ccw() -> Icon {
    Icon::glyph("rotate_ccw", '\u{e148}')
}
pub const fn pull() -> Icon {
    Icon::glyph("pull", '\u{e455}')
} // arrow-down-to-line
pub const fn push() -> Icon {
    Icon::glyph("push", '\u{e45a}')
} // arrow-up-from-line

pub const fn palette() -> Icon {
    Icon::glyph("palette", '\u{e1dd}')
}
pub const fn network() -> Icon {
    Icon::glyph("network", '\u{e125}')
}
pub const fn keyboard() -> Icon {
    Icon::glyph("keyboard", '\u{e284}')
}
pub const fn info() -> Icon {
    Icon::glyph("info", '\u{e0f9}')
}

pub const fn play() -> Icon {
    Icon::glyph("play", '\u{e13c}')
}

/// Bruno's saved-example mark: a document with lines, in the sidebar
/// row and on the example tab.
pub const fn example() -> Icon {
    Icon::glyph("file", '\u{e0cc}')
} // file-text
/// The stacked-disc mark Bruno puts before an example's saved status.
pub const fn database() -> Icon {
    Icon::glyph("database", '\u{e0ad}')
} // database
/// Bruno's Generate Code mark.
pub const fn code() -> Icon {
    Icon::glyph("code", '\u{e093}')
} // code
pub const fn save() -> Icon {
    Icon::glyph("save", '\u{e14d}')
} // save

pub fn dot<'a, M: 'a>(color: Color) -> Element<'a, M> {
    container(Space::new())
        .width(8)
        .height(8)
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: crate::ui::theme::RADIUS_XS.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    static ICON_TEST_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn all_icon_names_are_unique_resolvable_and_pack_valid() {
        let mut seen = std::collections::HashSet::new();
        let mut entries = Vec::with_capacity(ALL_ICON_NAMES.len());
        for &name in ALL_ICON_NAMES {
            assert!(seen.insert(name), "duplicate icon slug: {name}");
            assert!(
                by_name::<()>(name, 14.0, Color::WHITE).is_some(),
                "missing by_name() arm for icon slug: {name}"
            );
            entries.push(format!(r#"{{"name":"{name}","path":"M4 4h16v16H4z"}}"#));
        }
        let json = format!(
            r#"{{"name":"Full Pack","view_box":"0 0 24 24","icons":[{}]}}"#,
            entries.join(",")
        );
        let pack = nyawit_extensions::parse_icons(json.as_bytes())
            .expect("full pack of ALL_ICON_NAMES must pass extension validation");
        assert_eq!(pack.icons.len(), ALL_ICON_NAMES.len());
        for &name in ALL_ICON_NAMES {
            assert!(pack.icon(name).is_some(), "pack should carry {name}");
        }
    }

    #[test]
    fn extension_pack_overrides_every_icon_and_builtin_bypasses_it() {
        let _guard = ICON_TEST_MUTEX
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut entries = Vec::with_capacity(ALL_ICON_NAMES.len());
        for &name in ALL_ICON_NAMES {
            entries.push(format!(r#"{{"name":"{name}","path":"M2 2h20v20H2z"}}"#));
        }
        let json = format!(
            r#"{{"name":"Override All","view_box":"0 0 24 24","icons":[{}]}}"#,
            entries.join(",")
        );
        let pack = nyawit_extensions::parse_icons(json.as_bytes()).expect("valid pack");
        set_extension_icons("test.full-override", pack);
        assert!(folder().resolve_override_handle().is_some());
        assert!(close().resolve_override_handle().is_some());
        assert!(pin_icon().resolve_override_handle().is_some());
        assert!(extensions_icon().resolve_override_handle().is_some());
        assert!(enter_key().resolve_override_handle().is_some());
        assert!(ws_icon().resolve_override_handle().is_some());
        assert!(sse_icon().resolve_override_handle().is_some());
        assert!(grpc_icon().resolve_override_handle().is_some());
        assert!(git_branch().resolve_override_handle().is_some());
        assert!(history().resolve_override_handle().is_some());
        assert!(environments().resolve_override_handle().is_some());
        assert!(folder().builtin().resolve_override_handle().is_none());
        clear_extension_icons();
        assert!(folder().resolve_override_handle().is_none());
    }

    #[test]
    fn legacy_leaf_alias_still_overrides_environments() {
        let _guard = ICON_TEST_MUTEX
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pack = nyawit_extensions::parse_icons(
            br#"{"name":"Legacy 12","view_box":"0 0 24 24","icons":[{"name":"leaf","path":"M5 19C5 10 12 4 21 3"}]}"#,
        )
        .expect("valid legacy pack");
        set_extension_icons("test.legacy", pack);
        assert!(
            environments().resolve_override_handle().is_some(),
            "existing packs using `leaf` must still override the Environments icon"
        );
        clear_extension_icons();
    }

    #[test]
    fn folder_for_name_matches_semantic_names_and_pack_overrides() {
        let _guard = ICON_TEST_MUTEX
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        clear_extension_icons();
        assert_eq!(folder_for_name("Auth", false).name(), "lock");
        assert_eq!(folder_for_name("01-auth-flow", false).name(), "lock");
        assert_eq!(folder_for_name("webhooks", false).name(), "sse");
        assert_eq!(folder_for_name("v2/billing", false).name(), "globe");
        assert_eq!(folder_for_name("billing-api", false).name(), "store");
        assert_eq!(folder_for_name("Database", false).name(), "database");
        assert_eq!(folder_for_name("random-group", false).name(), "folder");
        assert_eq!(folder_for_name("random-group", true).name(), "folder_open");

        let pack = nyawit_extensions::parse_icons(
            br#"{
                "name": "Custom Folder Rules",
                "view_box": "0 0 24 24",
                "icons": [{"name": "sparkles", "path": "M12 2l2 7h7l-6 4 2 7-5-4-5 4 2-7-6-4h7z"}],
                "folder_names": {"custom": "sparkles"},
                "folder_names_open": {"custom": "database"}
            }"#,
        )
        .expect("valid folder_names pack");
        set_extension_icons("test.folders", pack);
        assert_eq!(folder_for_name("My Custom", false).name(), "sparkles");
        assert_eq!(folder_for_name("My Custom", true).name(), "database");
        clear_extension_icons();
    }
}
