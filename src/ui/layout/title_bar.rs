//! The custom title row: logo and name, the centered command search, the
//! layout toggles, and the window controls. Empty space drags the window;
//! a double click maximizes it.

use iced::widget::{Space, button, container, image, mouse_area, row, text};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{LayoutMsg, Message, PaletteMsg, SettingsMsg, SidebarMsg, WindowMsg};
use crate::ui::components::Surface;
use crate::ui::components::icon_button::{IconSize, icon_button, icon_button_toggled};
use crate::ui::components::kbd::{KeyCap, kbd};
use crate::ui::components::{hairline, tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_MD, ICON_LG, RADIUS_SM, SPACE_MD, SPACE_XS, TAB_STRIP_HEIGHT, TEXT_MD, TEXT_SM, Tokens,
};

/// The row's height without its bottom hairline.
const HEIGHT: f32 = TAB_STRIP_HEIGHT - 1.0;
/// Width of the centered search field.
const SEARCH_WIDTH: f32 = 280.0;
/// The logo cell lines up with the 48 px rail below it.
#[cfg(not(target_os = "macos"))]
const LOGO_CELL: f32 = 48.0;
const LOGO: f32 = 20.0;
/// Room left for the macOS traffic lights.
#[cfg(target_os = "macos")]
const TRAFFIC_LIGHTS: f32 = 72.0;

pub fn view<'a>(state: &'a AppState, t: &'a Tokens) -> Element<'a, Message> {
    let bar = row![
        container(brand(state, t)).width(Length::Fill),
        search(t),
        container(controls(state, t))
            .width(Length::Fill)
            .align_x(Alignment::End),
    ]
    .align_y(Alignment::Center)
    .height(HEIGHT);
    let draggable = mouse_area(bar)
        .on_press(Message::Window(WindowMsg::Drag))
        .on_double_click(Message::Window(WindowMsg::ToggleMaximize));
    // The bar paints its own canvas: relying on the window clear color
    // left it pure black whenever that color desynced from the theme
    // (boot placeholder, monitor/DPI move), while the panes below
    // already showed the theme.
    container(iced::widget::column![draggable, hairline(t)])
        .style(move |_| iced::widget::container::Style {
            background: Some(Background::Color(t.canvas)),
            ..Default::default()
        })
        .into()
}

fn brand<'a>(state: &'a AppState, _t: &'a Tokens) -> Element<'a, Message> {
    let logo = image(icons::logo_handle()).width(LOGO).height(LOGO);
    #[cfg(target_os = "macos")]
    let lead: Element<'a, Message> = row![Space::new().width(TRAFFIC_LIGHTS), logo].into();
    #[cfg(not(target_os = "macos"))]
    let lead: Element<'a, Message> = container(logo).center_x(LOGO_CELL).into();
    row![lead, crate::ui::sidebar::workspaces::view(state),]
        .align_y(Alignment::Center)
        .into()
}

fn search(t: &Tokens) -> Element<'_, Message> {
    let field = button(
        row![
            container(icons::search().size(TEXT_MD + 1.0)).center(ICON_LG),
            text(t!("layout.search_command").to_string()).size(TEXT_SM),
            Space::new().width(Length::Fill),
            kbd(
                t,
                KeyCap::Text(crate::ui::settings::shortcuts::active_display_static(
                    "command_palette"
                )),
                Surface::Canvas
            ),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .on_press(Message::Palette(PaletteMsg::Open))
    .width(SEARCH_WIDTH)
    .height(CONTROL_MD)
    .padding(Padding {
        left: SPACE_MD,
        right: SPACE_XS - 1.0,
        ..Padding::ZERO
    })
    .style(move |_, status| search_style(t, status));
    tooltip(t, field, t!("layout.command_palette").to_string(), None)
}

pub fn search_style(
    t: &Tokens,
    status: iced::widget::button::Status,
) -> iced::widget::button::Style {
    use iced::widget::button::Status;
    iced::widget::button::Style {
        background: Some(Background::Color(t.surface)),
        text_color: t.text_muted,
        border: Border {
            color: if matches!(status, Status::Hovered | Status::Pressed) {
                t.border_strong
            } else {
                t.border
            },
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    }
}

fn controls<'a>(state: &'a AppState, t: &'a Tokens) -> Element<'a, Message> {
    let layout_icon = if state.horizontal_layout {
        icons::columns()
    } else {
        icons::rows()
    };
    let toggles = row![
        tooltip(
            t,
            icon_button(t, icons::panel_left(), IconSize::Medium)
                .on_press(Message::Sidebar(SidebarMsg::ToggleCollapsed)),
            t!("layout.toggle_sidebar").to_string(),
            None,
        ),
        tooltip(
            t,
            icon_button(t, layout_icon, IconSize::Medium)
                .on_press(Message::Settings(SettingsMsg::LayoutDirectionToggled)),
            t!("layout.split_direction").to_string(),
            None,
        ),
        // Bruno/Postman-style pane toggles live in the toolbar, not
        // as buttons floating on the divider.
        tooltip(
            t,
            icon_button_toggled(
                t,
                if state.window_prefs.request_collapsed {
                    icons::eye_closed()
                } else {
                    icons::eye()
                },
                IconSize::Medium,
                !state.window_prefs.request_collapsed,
            )
            .on_press(Message::Layout(LayoutMsg::ToggleRequestPane)),
            "Toggle request pane".to_string(),
            None,
        ),
        tooltip(
            t,
            icon_button_toggled(
                t,
                if state.window_prefs.response_collapsed {
                    icons::eye_closed()
                } else {
                    icons::eye()
                },
                IconSize::Medium,
                !state.window_prefs.response_collapsed,
            )
            .on_press(Message::Layout(LayoutMsg::ToggleResponsePane)),
            "Toggle response pane".to_string(),
            None,
        ),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    #[cfg(target_os = "macos")]
    return container(toggles).padding([0.0, SPACE_MD]).into();
    #[cfg(not(target_os = "macos"))]
    row![
        toggles,
        Space::new().width(SPACE_MD),
        window_controls(state, t)
    ]
    .align_y(Alignment::Center)
    .into()
}

/// Warna tombol jendela mengikuti macOS, sesuai permintaan Tuan:
/// minimize kuning, maximize biru, close merah. Layout dan ukurannya
/// tidak berubah, hanya warnanya.
#[cfg(not(target_os = "macos"))]
const MAC_YELLOW: iced::Color = iced::Color::from_rgb8(0xFE, 0xBC, 0x2E);
#[cfg(not(target_os = "macos"))]
const MAC_BLUE: iced::Color = iced::Color::from_rgb8(0x0A, 0x84, 0xFF);
#[cfg(not(target_os = "macos"))]
const MAC_RED: iced::Color = iced::Color::from_rgb8(0xFF, 0x5F, 0x57);

/// Minimize, maximize/restore and close, each a full-height square.
#[cfg(not(target_os = "macos"))]
fn window_controls<'a>(state: &'a AppState, _t: &'a Tokens) -> Element<'a, Message> {
    let control = |glyph: iced::widget::Text<'a>, msg: WindowMsg, color: iced::Color| {
        button(container(glyph.size(ICON_LG)).center(Length::Fill))
            .on_press(Message::Window(msg))
            .width(TAB_STRIP_HEIGHT)
            .height(HEIGHT)
            .padding(0)
            .style(move |_, status| window_control_style(status, color))
    };
    let maximize = if state.chrome.maximized {
        icons::restore()
    } else {
        icons::maximize()
    };
    row![
        control(icons::minimize(), WindowMsg::Minimize, MAC_YELLOW),
        control(maximize, WindowMsg::ToggleMaximize, MAC_BLUE),
        control(icons::close(), WindowMsg::Close, MAC_RED),
    ]
    .into()
}

#[cfg(not(target_os = "macos"))]
fn window_control_style(
    status: iced::widget::button::Status,
    color: iced::Color,
) -> iced::widget::button::Style {
    use iced::widget::button::Status;
    let hovered = matches!(status, Status::Hovered | Status::Pressed);
    let background = hovered.then_some(Background::Color(iced::Color { a: 0.18, ..color }));
    iced::widget::button::Style {
        background,
        text_color: color,
        ..Default::default()
    }
}
