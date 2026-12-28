use iced::{
    Border, Color, Element,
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

fn glyph<'a>(c: char) -> Text<'a> {
    text(c).font(ICON_FONT).size(DEFAULT_SIZE)
}

/// The switched-on icon extension's pack, when one is active.
/// Surfaces that ask through [`extension_icon`] / [`folder_element`]
/// draw the pack's SVG paths (recoloured to the caller's theme
/// colour); everything else keeps the lucide glyphs below, and
/// switching the pack off returns those surfaces to the glyphs.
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

/// Render a single validated SVG path string (cached by `(view_box, path)`).
fn render_svg_path<'a, M: 'a>(
    view_box: &str,
    path: &str,
    size: f32,
    color: Color,
) -> Element<'a, M> {
    static HANDLES: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<String, iced::widget::svg::Handle>>,
    > = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let key = format!("{view_box}\n{path}");
    let handle = {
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
    };
    crate::ui::components::animated_icon(
        iced::widget::svg(handle)
            .width(size)
            .height(size)
            .style(move |_, _| iced::widget::svg::Style { color: Some(color) }),
    )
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

/// One icon from the active pack by name (`folder`, `send`, …),
/// stroked in `color` at `size` px. `None` when no pack is on or
/// the pack does not carry that name — the caller falls back to
/// its glyph. Handles are cached by path, so a redraw never
/// re-uploads the same SVG.
pub fn extension_icon<'a, M: 'a>(name: &str, size: f32, color: Color) -> Option<Element<'a, M>> {
    let pack = EXTENSION_ICONS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|(_, pack)| std::sync::Arc::clone(pack))?;
    let icon = pack.icon(name)?;
    Some(render_svg_path(&pack.view_box, &icon.path, size, color))
}

/// The folder icon as an element: the active pack's `folder`
/// when a pack is on, the lucide glyph otherwise.
pub fn folder_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("folder", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(folder().size(size).color(color)))
}

pub fn file_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("file", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(example().size(size).color(color)))
}

pub fn send_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("send", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(send().size(size).color(color)))
}

pub fn key_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("key", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(lock().size(size).color(color)))
}

pub fn globe_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("globe", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(globe().size(size).color(color)))
}

pub fn leaf_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("leaf", size, color).unwrap_or_else(|| {
        crate::ui::components::animated_icon(environments().size(size).color(color))
    })
}

pub fn plus_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("plus", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(plus().size(size).color(color)))
}

pub fn search_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("search", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(search().size(size).color(color)))
}

pub fn settings_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("settings", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(settings().size(size).color(color)))
}

pub fn trash_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("trash", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(trash().size(size).color(color)))
}

pub fn edit_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("edit", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(edit().size(size).color(color)))
}

pub fn check_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("check", size, color)
        .unwrap_or_else(|| crate::ui::components::animated_icon(check().size(size).color(color)))
}

/// Render a crisp inline SVG icon (Lucide 24×24 stroke style), cached by key.
/// Used for icons whose codepoint is missing from the subsetted `lucide.ttf`
/// (such as `pin`) or for bespoke vector marks that must never render as tofu.
pub fn svg_icon<'a, M: 'a>(
    key: &'static str,
    body: &'static str,
    size: f32,
    color: Color,
) -> Element<'a, M> {
    static HANDLES: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<&'static str, iced::widget::svg::Handle>>,
    > = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let handle = {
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
    };
    crate::ui::components::animated_icon(
        iced::widget::svg(handle)
            .width(size)
            .height(size)
            .style(move |_, _| iced::widget::svg::Style { color: Some(color) }),
    )
}

/// Crisp vector pin icon (replaces the missing `U+E259` glyph in `lucide.ttf`).
pub fn pin_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "pin",
        "<path d=\"M12 17v5\"/>\
         <path d=\"M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z\"/>",
        size,
        color,
    )
}

/// Crisp vector tag icon (replaces the missing `U+E17F` glyph in `lucide.ttf`).
pub fn tag_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "tag",
        "<path d=\"M12.586 2.586A2 2 0 0 0 11.172 2H4a2 2 0 0 0-2 2v7.172a2 2 0 0 0 .586 1.414l8.704 8.704a2.426 2.426 0 0 0 3.42 0l6.58-6.58a2.426 2.426 0 0 0 0-3.42z\"/>\
         <circle cx=\"7.5\" cy=\"7.5\" r=\".5\" fill=\"#000\"/>",
        size,
        color,
    )
}

/// Crisp vector archive icon (replaces the missing `U+E041` glyph in `lucide.ttf`).
pub fn archive_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "archive",
        "<rect width=\"20\" height=\"5\" x=\"2\" y=\"3\" rx=\"1\"/>\
         <path d=\"M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8\"/>\
         <path d=\"M10 12h4\"/>",
        size,
        color,
    )
}

/// Crisp vector bidirectional icon for WebSocket (`WS`).
pub fn ws_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "proto-ws",
        "<path d=\"m17 2 4 4-4 4\"/>\
         <path d=\"M3 11v-1a4 4 0 0 1 4-4h14\"/>\
         <path d=\"m7 22-4-4 4-4\"/>\
         <path d=\"M21 13v1a4 4 0 0 1-4 4H3\"/>",
        size,
        color,
    )
}

/// Crisp vector radio/stream icon for Server-Sent Events (`SSE`).
pub fn sse_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "proto-sse",
        "<path d=\"M4.9 19.1C1 15.2 1 8.8 4.9 4.9\"/>\
         <path d=\"M7.8 16.2c-2.3-2.3-2.3-6.1 0-8.5\"/>\
         <circle cx=\"12\" cy=\"12\" r=\"2\"/>\
         <path d=\"M16.2 7.8c2.3 2.3 2.3 6.1 0 8.5\"/>\
         <path d=\"M19.1 4.9C23 8.8 23 15.1 19.1 19\"/>",
        size,
        color,
    )
}

/// Crisp vector cube/RPC icon for `gRPC`.
pub fn grpc_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "proto-grpc",
        "<path d=\"M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z\"/>\
         <path d=\"m3.3 7 8.7 5 8.7-5\"/>\
         <path d=\"M12 22V12\"/>",
        size,
        color,
    )
}

/// Crisp vector shield icon for permissions & trust sections.
pub fn shield_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "shield",
        "<path d=\"M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z\"/>\
         <path d=\"m9 12 2 2 4-4\"/>",
        size,
        color,
    )
}

/// Crisp vector puzzle icon for extensions / component packs.
pub fn puzzle_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "puzzle",
        "<path d=\"M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z\"/>",
        size,
        color,
    )
}

/// Modern blocks mark for Extensions: interlocking squares, the
/// VS Code / Lucide `blocks` shape. The subsetted icon font has no
/// blocks/puzzle glyph, so the rail used to fall back to the plain
/// `code` glyph — the same mark as Generate Code.
pub fn extensions_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "extensions-blocks",
        "<rect width=\"7\" height=\"7\" x=\"14\" y=\"3\" rx=\"1\"/>\
         <path d=\"M10 21V8a1 1 0 0 0-1-1H4a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-5a1 1 0 0 0-1-1H3\"/>",
        size,
        color,
    )
}

/// Crisp vector bug icon for Report bug actions.
pub fn bug_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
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
        size,
        color,
    )
}

/// Crisp vector store icon for the Stores tab.
pub fn store_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "store",
        "<path d=\"m2 7 4.41-4.41A2 2 0 0 1 7.83 2h8.34a2 2 0 0 1 1.42.59L22 7\"/>\
         <path d=\"M4 12v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8\"/>\
         <path d=\"M15 22v-4a2 2 0 0 0-2-2h-2a2 2 0 0 0-2 2v4\"/>\
         <path d=\"M2 7h20\"/>\
         <path d=\"M22 7v3a2 2 0 0 1-2 2a2.7 2.7 0 0 1-1.59-.63.7.7 0 0 0-.82 0A2.7 2.7 0 0 1 16 12a2.7 2.7 0 0 1-1.59-.63.7.7 0 0 0-.82 0A2.7 2.7 0 0 1 12 12a2.7 2.7 0 0 1-1.59-.63.7.7 0 0 0-.82 0A2.7 2.7 0 0 1 8 12a2.7 2.7 0 0 1-1.59-.63.7.7 0 0 0-.82 0A2.7 2.7 0 0 1 4 12a2 2 0 0 1-2-2V7\"/>",
        size,
        color,
    )
}

/// Crisp vector layout-dashboard icon for UI panel extensions.
pub fn layout_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "layout_dashboard",
        "<rect width=\"7\" height=\"9\" x=\"3\" y=\"3\" rx=\"1\"/>\
         <rect width=\"7\" height=\"5\" x=\"14\" y=\"3\" rx=\"1\"/>\
         <rect width=\"7\" height=\"9\" x=\"14\" y=\"12\" rx=\"1\"/>\
         <rect width=\"7\" height=\"5\" x=\"3\" y=\"16\" rx=\"1\"/>",
        size,
        color,
    )
}

/// Crisp vector sparkles icon for icon packs.
pub fn sparkles_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "sparkles",
        "<path d=\"M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z\"/>\
         <path d=\"M20 3v4\"/>\
         <path d=\"M22 5h-4\"/>",
        size,
        color,
    )
}

/// Crisp vector box/book icon for README & documentation.
pub fn book_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    svg_icon(
        "book_open",
        "<path d=\"M12 7v14\"/>\
         <path d=\"M3 18a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h5a4 4 0 0 1 4 4 4 4 0 0 1 4-4h5a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6a3 3 0 0 0-3 3 3 3 0 0 0-3-3z\"/>",
        size,
        color,
    )
}

// ── Sidebar rail ────────────────────────────────────────────────────────────────
pub fn collections<'a>() -> Text<'a> {
    glyph('\u{e0d7}')
} // folder
pub fn history<'a>() -> Text<'a> {
    glyph('\u{e1f5}')
} // history
pub fn environments<'a>() -> Text<'a> {
    glyph('\u{e529}')
} // layers
pub fn settings<'a>() -> Text<'a> {
    glyph('\u{e154}')
} // settings

// ── Actions ─────────────────────────────────────────────────────────────────────
pub fn close<'a>() -> Text<'a> {
    glyph('\u{e1b2}')
} // x
pub fn edit<'a>() -> Text<'a> {
    glyph('\u{e1f9}')
} // pencil
pub fn copy<'a>() -> Text<'a> {
    glyph('\u{e09e}')
} // copy
pub fn import<'a>() -> Text<'a> {
    glyph('\u{e0b2}')
} // download
pub fn export<'a>() -> Text<'a> {
    glyph('\u{e19e}')
} // upload
pub fn search<'a>() -> Text<'a> {
    glyph('\u{e151}')
} // search
pub fn plus<'a>() -> Text<'a> {
    glyph('\u{e13d}')
} // plus
pub fn folder<'a>() -> Text<'a> {
    glyph('\u{e0d7}')
} // folder
pub fn folder_plus<'a>() -> Text<'a> {
    glyph('\u{e0d9}')
} // folder-plus
pub fn send<'a>() -> Text<'a> {
    glyph('\u{e152}')
} // send
/// cURL export. Was `settings-2` (a sliders glyph), which read as a settings
/// toggle sitting next to Send; a terminal prompt says "command line".
pub fn curl<'a>() -> Text<'a> {
    glyph('\u{e20a}')
} // square-terminal
pub fn clipboard_paste<'a>() -> Text<'a> {
    glyph('\u{e3e8}')
} // clipboard-paste
pub fn eye<'a>() -> Text<'a> {
    glyph('\u{e0ba}')
}
pub fn eye_closed<'a>() -> Text<'a> {
    glyph('\u{e0bb}')
}

// ── Meta / status ───────────────────────────────────────────────────────────────
pub fn timer<'a>() -> Text<'a> {
    glyph('\u{e1e0}')
} // timer
pub fn globe<'a>() -> Text<'a> {
    glyph('\u{e0e8}')
} // globe
pub fn braces<'a>() -> Text<'a> {
    glyph('\u{e36a}')
} // braces
pub fn check<'a>() -> Text<'a> {
    glyph('\u{e06c}')
} // check
pub fn alert<'a>() -> Text<'a> {
    glyph('\u{e077}')
} // alert-circle
pub fn lock<'a>() -> Text<'a> {
    glyph('\u{e10b}')
} // lock
pub fn refresh<'a>() -> Text<'a> {
    glyph('\u{e145}')
} // refresh-cw

pub fn unplug<'a>() -> Text<'a> {
    glyph('\u{e45d}')
}
pub fn wifi_off<'a>() -> Text<'a> {
    glyph('\u{e1af}')
}
pub fn shield_alert<'a>() -> Text<'a> {
    glyph('\u{e1fe}')
}
pub fn hourglass<'a>() -> Text<'a> {
    glyph('\u{e296}')
}
pub fn alert_triangle<'a>() -> Text<'a> {
    glyph('\u{e193}')
}
pub fn ellipsis<'a>() -> Text<'a> {
    glyph('\u{e0b6}')
}
#[cfg(not(target_os = "macos"))]
pub fn minimize<'a>() -> Text<'a> {
    glyph('\u{e11c}')
}
#[cfg(not(target_os = "macos"))]
pub fn maximize<'a>() -> Text<'a> {
    glyph('\u{e167}')
}
#[cfg(not(target_os = "macos"))]
pub fn restore<'a>() -> Text<'a> {
    glyph('\u{e09e}')
}
pub fn panel_left<'a>() -> Text<'a> {
    glyph('\u{e12a}')
}
pub fn columns<'a>() -> Text<'a> {
    glyph('\u{e098}')
}
pub fn rows<'a>() -> Text<'a> {
    glyph('\u{e439}')
}
pub fn bell<'a>() -> Text<'a> {
    glyph('\u{e059}')
}
#[cfg(feature = "self-update")]
pub fn update<'a>() -> Text<'a> {
    glyph('\u{e07b}')
}
pub fn chevron_up<'a>() -> Text<'a> {
    glyph('\u{e070}')
}

// ── Tree / disclosure ─────────────────────────────────────────────────────────────
pub fn chevron_down<'a>() -> Text<'a> {
    glyph('\u{e06d}')
}
pub fn chevron_right<'a>() -> Text<'a> {
    glyph('\u{e06f}')
}

// ── Direction / VCS / keys ────────────────────────────────────────────────────────
pub fn arrow_right<'a>() -> Text<'a> {
    glyph('\u{e049}')
}
pub fn arrow_left<'a>() -> Text<'a> {
    glyph('\u{e048}')
}
pub fn git_branch<'a>() -> Text<'a> {
    glyph('\u{e0e2}')
} // git-branch
pub fn arrow_up<'a>() -> Text<'a> {
    glyph('\u{e04a}')
} // arrow-up
pub fn arrow_down<'a>() -> Text<'a> {
    glyph('\u{e042}')
} // arrow-down
/// The corner-down-left glyph, for the Enter keycap.
pub const ENTER_KEY: char = '\u{e0a1}';

pub fn more<'a>() -> Text<'a> {
    glyph('\u{e0b6}')
} // ellipsis
pub fn file_plus<'a>() -> Text<'a> {
    glyph('\u{e0c9}')
}
pub fn trash<'a>() -> Text<'a> {
    glyph('\u{e18e}')
} // trash-2
pub fn file_input<'a>() -> Text<'a> {
    glyph('\u{e0c5}')
}
pub fn folder_git<'a>() -> Text<'a> {
    glyph('\u{e409}')
}
pub fn rotate_ccw<'a>() -> Text<'a> {
    glyph('\u{e148}')
}
pub fn pull<'a>() -> Text<'a> {
    glyph('\u{e455}')
} // arrow-down-to-line
pub fn push<'a>() -> Text<'a> {
    glyph('\u{e45a}')
} // arrow-up-from-line

pub fn palette<'a>() -> Text<'a> {
    glyph('\u{e1dd}')
}
pub fn network<'a>() -> Text<'a> {
    glyph('\u{e125}')
}
pub fn keyboard<'a>() -> Text<'a> {
    glyph('\u{e284}')
}
pub fn info<'a>() -> Text<'a> {
    glyph('\u{e0f9}')
}

pub fn play<'a>() -> Text<'a> {
    glyph('\u{e13c}')
}

/// Bruno's saved-example mark: a document with lines, in the sidebar
/// row and on the example tab.
pub fn example<'a>() -> Text<'a> {
    glyph('\u{e0cc}')
} // file-text
/// The stacked-disc mark Bruno puts before an example's saved status.
pub fn database<'a>() -> Text<'a> {
    glyph('\u{e0ad}')
} // database
/// Bruno's Generate Code mark.
pub fn code<'a>() -> Text<'a> {
    glyph('\u{e093}')
} // code
pub fn save<'a>() -> Text<'a> {
    glyph('\u{e14d}')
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
