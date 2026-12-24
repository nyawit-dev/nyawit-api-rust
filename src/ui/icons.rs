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

/// One icon from the active pack by name (`folder`, `send`, …),
/// stroked in `color` at `size` px. `None` when no pack is on or
/// the pack does not carry that name — the caller falls back to
/// its glyph. Handles are cached by path, so a redraw never
/// re-uploads the same SVG.
pub fn extension_icon<'a, M: 'a>(name: &str, size: f32, color: Color) -> Option<Element<'a, M>> {
    static HANDLES: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<String, iced::widget::svg::Handle>>,
    > = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let pack = EXTENSION_ICONS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|(_, pack)| std::sync::Arc::clone(pack))?;
    let icon = pack.icon(name)?;
    let key = format!("{}\n{}", pack.view_box, icon.path);
    let handle = {
        let mut handles = HANDLES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        handles
            .entry(key)
            .or_insert_with(|| {
                // Path data and view box were validated by
                // `nyawit_extensions::parse_icons` (plain path
                // characters, four numbers), so this document
                // carries no markup of the pack's own.
                let document = format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{}\">\
                     <path d=\"{}\" fill=\"none\" stroke=\"#000\" stroke-width=\"2\" \
                     stroke-linecap=\"round\" stroke-linejoin=\"round\"/></svg>",
                    pack.view_box, icon.path
                );
                iced::widget::svg::Handle::from_memory(document.into_bytes())
            })
            .clone()
    };
    Some(
        iced::widget::svg(handle)
            .width(size)
            .height(size)
            .style(move |_, _| iced::widget::svg::Style { color: Some(color) })
            .into(),
    )
}

/// The folder icon as an element: the active pack's `folder`
/// when a pack is on, the lucide glyph otherwise.
pub fn folder_element<'a, M: 'a>(size: f32, color: Color) -> Element<'a, M> {
    extension_icon("folder", size, color).unwrap_or_else(|| folder().size(size).color(color).into())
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
pub fn extensions<'a>() -> Text<'a> {
    glyph('\u{e093}')
} // code (Extensions rail, VS Code style)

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
pub fn pin<'a>() -> Text<'a> {
    glyph('\u{e259}')
} // pin
pub fn tag<'a>() -> Text<'a> {
    glyph('\u{e17f}')
} // tag
pub fn archive<'a>() -> Text<'a> {
    glyph('\u{e041}')
} // archive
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
