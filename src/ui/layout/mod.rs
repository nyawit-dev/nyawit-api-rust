use iced::{
    Background, Border, Element, Length,
    widget::{Space, Text, button, column, container, mouse_area, row},
};

use crate::i18n::t;

use crate::{
    app::AppState,
    message::{LayoutMsg, Message, RequestMsg, RequestTab, SidebarMsg, SidebarPanel, WindowMsg},
    ui::{
        components::{hairline, vhairline},
        icons, request, response, sidebar,
        styles::tip_at,
        theme::{HAIRLINE, ICON_LG, Palette, RADIUS_SM, RAIL_WIDTH, REQUEST_PANE, Tokens},
        widgets::panel_splitter::{Collapse, Orientation, pane_extent, panel_splitter_collapsible},
    },
};

mod dialogs;
mod example_tab;
mod scenario_tab;
mod status_bar;
mod style;
mod tab_bar;
mod title_bar;

pub(crate) use tab_bar::{reveal_active_tab, sync_strip_labels};

use style::{canvas_style, icon_btn_style};

pub fn view(state: &AppState) -> Element<'_, Message> {
    crate::ui::settings::shortcuts::set_active_state(
        &state.keybindings,
        state.keybinding_capture.as_deref(),
    );
    let t = state.tokens();
    // Style closures that are not handed state read the global Palette;
    // keep it on the state's theme so no surface can paint another
    // theme's colors (the black top chrome was exactly that split:
    // state tokens in the panes, a stale global behind the tab strip).
    Palette::set_theme_idx(state.theme_idx);
    let custom_frame = !state.window_prefs.system_title_bar;
    // No root press-to-close for row menus: the menu overlay already
    // dismisses on an outside press, and a root mouse_area also fired
    // on presses *inside* the menu, closing it before the item button
    // saw the release — every context-menu item was dead.
    // Contributed `panel` views dock along the bottom of the
    // editor area only, like VS Code's panel; the left sidebar
    // and the right dock keep their full height.
    let mut center = column![main_area(state, t)].height(Length::Fill);
    if let Some(dock) =
        sidebar::extensions::docked_panels(state, t, nyawit_extensions::ViewPlacement::Panel)
    {
        if state.ext_dock_panel_collapsed {
            center = center.push(dock_reopen_bar(t, false));
        } else {
            // Draggable top edge, height remembered; clamped to the
            // window so a short window keeps a usable editor area.
            let height = dock_extent(
                state.ext_dock_panel_height,
                state.chrome.window.map(|w| w.height),
                0.55,
            );
            center = center
                .push(crate::ui::widgets::bottom_splitter::bottom_splitter(
                    t,
                    height,
                    |px| Message::Layout(LayoutMsg::ExtDockPanelResized(px)),
                ))
                .push(container(dock).height(height).width(Length::Fill));
        }
    }
    let mut body_row = row![
        crate::ui::widgets::typing_scope::typing_scope(left_panel(state)),
        center
    ]
    .height(Length::Fill);
    // Contributed `sidebar` views dock on the right, beside the
    // request area, like VS Code's secondary side bar.
    if let Some(dock) =
        sidebar::extensions::docked_panels(state, t, nyawit_extensions::ViewPlacement::Sidebar)
    {
        if state.ext_dock_sidebar_collapsed {
            body_row = body_row.push(dock_reopen_rail(t));
        } else {
            // Draggable left edge: the sidebar splitter measures
            // width + travel, so the right dock passes the negated
            // width and negates the result — dragging left grows it.
            let width = dock_extent(
                state.ext_dock_sidebar_width,
                state.chrome.window.map(|w| w.width),
                0.45,
            );
            body_row = body_row
                .push(crate::ui::widgets::sidebar_splitter::sidebar_splitter(
                    t,
                    -width,
                    ext_dock_sidebar_resized,
                ))
                .push(container(dock).width(width).height(Length::Fill));
        }
    }
    let body: Element<Message> = body_row.into();
    let mut frame = column![];
    if custom_frame {
        frame = frame.push(title_bar::view(state, t));
    }
    frame = frame.push(body);
    // IntelliJ's Git tool window: along the bottom, above the status
    // bar, apart from the Commit window in the sidebar.
    if let Some(git_window) = sidebar::git::bottom::view(state) {
        // Its top edge is the drag handle and draws its own hairline.
        frame = frame.push(git_window);
    }
    frame = frame
        .push(hairline(t))
        .push(status_bar::status_bar(state, t));
    // The whole frame paints the active theme's canvas itself. The tab
    // strip and URL row have no background of their own, and relying on
    // the window clear color left them pure black on Windows while the
    // title bar and panes already showed the theme.
    let frame = container(frame)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| iced::widget::container::Style {
            background: Some(Background::Color(t.canvas)),
            ..Default::default()
        });
    let root = crate::ui::widgets::resize_frame::resize_frame(
        frame,
        custom_frame && !state.chrome.maximized,
        |direction| Message::Window(WindowMsg::DragResize(direction)),
    );

    if state.boot_loading && state.bru_migration_dialog.is_none() {
        let dots = ".".repeat(1 + (state.spinner_frame % 3) as usize);
        let loading = container(
            Text::new(format!("{}{dots}", t!("dialog.loading_workspace")))
                .size(crate::ui::theme::TEXT_MD)
                .color(t.text_muted),
        )
        .center(Length::Fill)
        .style(canvas_style);
        return iced::widget::stack![root, loading].into();
    }
    // Always a stack, popover or not: swapping the root widget type
    // when the {{variable}} hover card appears rebuilds the whole
    // widget tree and throws away the focused input's state, so
    // typing {{ made focus run away from the field.
    let popover: Element<Message> =
        request::variable_popover::view(state, t).unwrap_or_else(|| Space::new().into());
    let root: Element<Message> = iced::widget::stack![root, popover].into();
    // The branch popup floats above the status bar's branch widget,
    // bottom-left, as IntelliJ's branches popup does. Esc, the widget
    // itself, or a click anywhere outside it closes it; clicks inside
    // never dismiss it, so the new-branch field stays usable. The
    // card is opaque inside a full-window mouse area, the modal
    // layer's pattern: presses the card does not take are swallowed
    // there, and only a press outside reaches the scrim.
    let root: Element<Message> = if state.git.branch_popup_open {
        let popup = container(column![
            Space::new().height(Length::Fill),
            row![
                iced::widget::opaque(sidebar::git::branch_popup(state, t)),
                Space::new().width(Length::Fill)
            ],
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(iced::Padding {
            left: crate::ui::theme::SPACE_LG,
            bottom: crate::ui::theme::STATUS_BAR_HEIGHT + crate::ui::theme::SPACE_MD,
            ..iced::Padding::ZERO
        });
        let popup =
            mouse_area(popup).on_press(Message::Git(crate::message::GitMsg::CloseBranchPopup));
        let popup = crate::ui::widgets::overlay::escape_catcher(
            popup,
            Message::Git(crate::message::GitMsg::CloseBranchPopup),
        );
        iced::widget::stack![root, popup].into()
    } else {
        root
    };
    // The version panel and the notifications panel float above
    // the bottom-right cluster, mirroring the branch popup
    // bottom-left, and close the same way: Esc, their X, the
    // cluster, or a click anywhere outside them. They are separate
    // panels — the bell opens notifications, the version opens
    // version & updates — and only one is open at a time.
    let status_panel = if state.version_panel_open {
        Some(status_bar::version_panel(state, t))
    } else if state.notifications_panel_open {
        Some(status_bar::notifications_panel(state, t))
    } else {
        None
    };
    let root: Element<Message> = if let Some(panel) = status_panel {
        let popup = container(column![
            Space::new().height(Length::Fill),
            row![
                Space::new().width(Length::Fill),
                iced::widget::opaque(panel),
            ],
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(iced::Padding {
            right: crate::ui::theme::SPACE_MD,
            bottom: crate::ui::theme::SPACE_MD,
            ..iced::Padding::ZERO
        });
        // The scrim stops above the status bar, so the bell and the
        // version stay clickable while a panel is open: clicking the
        // other one switches panels directly instead of only closing.
        let popup = column![
            container(
                mouse_area(popup).on_press(Message::App(crate::message::AppMsg::CloseStatusPanels)),
            )
            .height(Length::Fill),
            Space::new().height(crate::ui::theme::STATUS_BAR_HEIGHT),
        ];
        let popup = crate::ui::widgets::overlay::escape_catcher(
            popup,
            Message::App(crate::message::AppMsg::CloseStatusPanels),
        );
        iced::widget::stack![root, popup].into()
    } else {
        root
    };
    let modal = if state.quit_confirm {
        dialogs::quit_confirm_dialog(state)
    } else if state.close_confirm_tab.is_some() {
        dialogs::close_confirm_dialog(state)
    } else if state.productivity.open {
        crate::ui::productivity::view(state)
    } else if state.bru_migration_detail_open && state.bru_migration_dialog.is_some() {
        // The detail flag alone renders an empty Space; letting it win
        // this chain hid every lower modal (palette, Settings, the
        // collection dialogs) behind nothing visible.
        dialogs::bru_migration_dialog(state)
    } else if let Some(modal) = dialogs::collection::collection_modal(state) {
        modal
    } else if state.global_search.is_some() {
        crate::ui::global_search::view(state)
    } else if state.palette_open {
        crate::ui::command_palette::view(state)
    } else if state.git_restore_confirm.is_some() {
        dialogs::restore_confirm_dialog(state)
    } else if let Some(dialog) = sidebar::git::dialog(state, t) {
        // Push / Pull and the other Git questions: dialogs of their
        // own, asked from the status bar — not cards in the Commit
        // panel.
        dialog
    } else if let Some(dialog) = sidebar::git::conflict_dialog(state, t) {
        dialog
    } else if let Some(dialog) = sidebar::environments::compare_picker_dialog(state, t) {
        dialog
    } else if state.export_dialog_collection.is_some() {
        dialogs::export_dialog(state)
    } else if state.sidebar.import_clash.is_some() {
        dialogs::import_clash_dialog(state)
    } else if state.refresh.is_some() {
        dialogs::refresh_dialog(state)
    } else if state.sidebar.confirm_delete.is_some() {
        dialogs::delete_confirm_dialog(state)
    } else if state.sidebar.collection_location.is_some() {
        dialogs::collection_location_dialog(state)
    } else if state.sidebar.folder_dialog.is_some() {
        dialogs::folder_dialog(state)
    } else if state.example_dialog.is_some() {
        dialogs::example_dialog(state)
    } else if state.save_dialog.is_some() {
        dialogs::save_dialog(state)
    } else if state.workspace_dialog.is_some() {
        dialogs::workspace_dialog(state)
    } else if state.collab_dialog.is_some() {
        dialogs::collab_dialog(state)
    } else if state.tools_dialog.is_some() {
        dialogs::tools_dialog(state)
    } else if state.codegen_dialog.is_some() {
        dialogs::codegen_modal(state)
    } else if state.import_dialog_open {
        dialogs::import_dialog(state)
    } else if state.settings_page.is_some() {
        crate::ui::settings::view(state)
    } else if let Some(dialog) =
        sidebar::extensions::docked_panels(state, t, nyawit_extensions::ViewPlacement::Dialog)
    {
        // Contributed `dialog` views: a centred card over a scrim.
        // The host chrome inside carries Refresh/Close per panel.
        // It is a modal in the stack (see `app::modal`): Escape and a
        // scrim press close the topmost plugin dialog, and the card
        // clamps to the viewport instead of overflowing a narrow
        // window at a fixed 560 px.
        let close_top = state
            .sidebar
            .extension_panels
            .iter()
            .rev()
            .find(|panel| panel.placement == nyawit_extensions::ViewPlacement::Dialog)
            .map(|panel| {
                Message::Sidebar(SidebarMsg::ExtensionPanelClosed {
                    extension_id: panel.extension_id.clone(),
                    view_id: panel.view_id.clone(),
                })
            });
        let card = container(dialog)
            .width(Length::Fill)
            .max_width(560.0)
            .max_height(640.0)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.surface)),
                border: Border {
                    color: t.border,
                    width: HAIRLINE,
                    radius: crate::ui::theme::RADIUS_LG.into(),
                },
                ..Default::default()
            });
        // modal_layer: presses inside the card are swallowed, only
        // the scrim and Escape dismiss (a plain mouse_area around
        // the whole layer closed on any in-card press too).
        match close_top {
            Some(close) => crate::ui::widgets::overlay::modal_layer(card, close, |card| {
                container(card)
                    .center(Length::Fill)
                    .padding(crate::ui::theme::SPACE_XL)
                    .style(|_| container::Style {
                        background: Some(Background::Color(iced::Color {
                            a: 0.45,
                            ..iced::Color::BLACK
                        })),
                        ..Default::default()
                    })
                    .into()
            }),
            None => card.into(),
        }
    } else if let Some(dialog) = sidebar::extensions::dialog(state, t) {
        dialog
    } else {
        return root;
    };
    iced::widget::stack![root, iced::widget::container(modal).id(MODAL_ID)].into()
}

/// The open modal's layer, the scope of Tab focus traversal while it is up.
pub(crate) const MODAL_ID: &str = "modal";

/// A dock extent clamped to a share of the window, so narrow/short
/// windows shrink the dock instead of squeezing the editor away.
/// Unknown window size (first frame) keeps the stored extent.
fn dock_extent(stored: f32, window: Option<f32>, share: f32) -> f32 {
    match window {
        Some(window) if window.is_finite() && window > 0.0 => {
            stored.min((window * share).max(160.0))
        }
        _ => stored,
    }
}

fn ext_dock_sidebar_resized(measure: f32) -> Message {
    Message::Layout(LayoutMsg::ExtDockSidebarResized(-measure))
}

/// The folded bottom dock: one slim bar that reopens it.
fn dock_reopen_bar(t: &'static Tokens, _sidebar: bool) -> Element<'static, Message> {
    container(
        button(
            iced::widget::text("Extension panel — show")
                .size(crate::ui::theme::TEXT_SM)
                .color(t.text_muted),
        )
        .on_press(Message::Layout(LayoutMsg::ToggleExtDock(false)))
        .padding([2.0, crate::ui::theme::SPACE_MD])
        .style(move |_, status| iced::widget::button::Style {
            background: matches!(
                status,
                iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed
            )
            .then_some(Background::Color(t.hover)),
            text_color: t.text_muted,
            ..Default::default()
        }),
    )
    .width(Length::Fill)
    .height(24.0)
    .style(canvas_style)
    .into()
}

/// The folded right dock: a slim rail that reopens it.
fn dock_reopen_rail(t: &'static Tokens) -> Element<'static, Message> {
    container(
        button(
            icons::arrow_left()
                .size(crate::ui::theme::ICON_MD)
                .color(t.text_muted),
        )
        .on_press(Message::Layout(LayoutMsg::ToggleExtDock(true)))
        .padding(crate::ui::theme::SPACE_XS)
        .style(move |_, status| iced::widget::button::Style {
            background: matches!(
                status,
                iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed
            )
            .then_some(Background::Color(t.hover)),
            text_color: t.text_muted,
            ..Default::default()
        }),
    )
    .width(28.0)
    .height(Length::Fill)
    .align_x(iced::alignment::Horizontal::Center)
    .style(canvas_style)
    .into()
}

fn left_panel(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let rail = row![icon_rail(state), vhairline(t)];
    if state.sidebar.collapsed {
        return container(rail)
            .style(canvas_style)
            .height(Length::Fill)
            .into();
    }
    let panel_content: Element<Message> = match state.sidebar.panel {
        SidebarPanel::Collections => sidebar::collections::view(state),
        SidebarPanel::Flows => sidebar::scenarios::view_for(state, nyawit_core::scenario::ScenarioMode::Flow),
        SidebarPanel::LoadTest => sidebar::scenarios::view_for(state, nyawit_core::scenario::ScenarioMode::Load),
        SidebarPanel::History => sidebar::history::view(state),
        SidebarPanel::Environments => sidebar::environments::view(state),
        SidebarPanel::Git => sidebar::git::view(state),
        SidebarPanel::Extensions => sidebar::extensions::view(state),
    };
    let content_width = dock_extent(
        crate::state::session::clamp_sidebar_width(state.sidebar_width),
        state.chrome.window.map(|w| w.width),
        0.4,
    );
    let mut panel = column![].height(Length::Fill);
    panel = panel.push(panel_content);
    if let Some((ext_id, tree)) = state
        .sidebar
        .extension_component_slots
        .get("sidebar.footer")
    {
        let on_action = |action_id: String| {
            Message::Sidebar(crate::message::SidebarMsg::ExtensionUiEvent {
                extension_id: ext_id.clone(),
                view_id: "sidebar.footer".to_owned(),
                action_id,
            })
        };
        panel = panel.push(hairline(t)).push(
            container(sidebar::ext_ui_renderer::render_component_slot(
                t,
                "sidebar.footer",
                tree,
                &on_action,
            ))
            .padding(crate::ui::theme::SPACE_MD),
        );
    }
    row![
        container(
            row![
                rail,
                container(panel).width(content_width).height(Length::Fill)
            ]
            .height(Length::Fill),
        )
        .style(canvas_style)
        .height(Length::Fill),
        crate::ui::widgets::sidebar_splitter::sidebar_splitter(
            t,
            RAIL_WIDTH + content_width,
            |w| {
                Message::Layout(crate::message::LayoutMsg::SidebarWidthChanged(
                    w - RAIL_WIDTH,
                ))
            }
        ),
    ]
    .height(Length::Fill)
    .into()
}

/// Rail glyph, or `None` for Extensions, whose modern blocks mark
/// is a vector icon (the subsetted font has no such glyph).
type RailIcon = (SidebarPanel, Option<fn() -> icons::Icon>, String);

fn icon_rail(state: &AppState) -> Element<'_, Message> {
    let top_icons: [RailIcon; 7] = [
        (
            SidebarPanel::Collections,
            Some(icons::collections),
            t!("sidebar.collections").to_string(),
        ),
        (
            SidebarPanel::Flows,
            Some(icons::play),
            t!("scenario.menu_flows").to_string(),
        ),
        (
            SidebarPanel::LoadTest,
            Some(icons::timer),
            t!("scenario.menu_load").to_string(),
        ),
        (
            SidebarPanel::History,
            Some(icons::history),
            t!("sidebar.history").to_string(),
        ),
        (
            SidebarPanel::Environments,
            Some(icons::environments),
            t!("sidebar.environments").to_string(),
        ),
        (
            SidebarPanel::Git,
            Some(icons::git_branch),
            t!("sidebar.source_control").to_string(),
        ),
        (
            SidebarPanel::Extensions,
            None,
            t!("sidebar.extensions").to_string(),
        ),
    ];

    let mut top_col = column![].spacing(crate::ui::theme::SPACE_XS);
    for (panel, icon, label) in top_icons {
        let active = state.sidebar.panel == panel;
        let color = if active {
            Palette::accent()
        } else {
            Palette::text_subtle()
        };
        let icon: Element<'static, Message> = match panel {
            SidebarPanel::Collections => crate::ui::components::animated_icon(
                container(icons::folder_element(ICON_LG, color))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
            ),
            SidebarPanel::Environments => crate::ui::components::animated_icon(
                container(icons::leaf_element(ICON_LG, color))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
            ),
            SidebarPanel::Extensions => crate::ui::components::animated_icon(
                container(icons::extensions_element(ICON_LG, color))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
            ),
            _ => match icon {
                Some(glyph) => crate::ui::components::animated_icon(
                    container(glyph().size(ICON_LG).color(color))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                ),
                None => crate::ui::components::animated_icon(
                    container(icons::extensions_element(ICON_LG, color))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                ),
            },
        };
        top_col = top_col.push(icon_btn(
            icon,
            Message::Sidebar(SidebarMsg::PanelSelected(panel)),
            active,
            label,
        ));
    }

    let settings_active = state.settings_page.is_some();
    let collapsed = state.sidebar.collapsed;
    container(
        column![
            top_col,
            Space::new().height(Length::Fill),
            collapse_toggle_btn(collapsed),
            icon_btn(
                crate::ui::components::animated_icon(
                    container(icons::settings_element(
                        ICON_LG,
                        if settings_active {
                            Palette::accent()
                        } else {
                            Palette::text_subtle()
                        }
                    ))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
                ),
                Message::Settings(crate::message::SettingsMsg::PageSelected(
                    crate::ui::settings::Page::General
                )),
                settings_active,
                t!("settings.heading").to_string()
            ),
        ]
        .height(Length::Fill)
        .padding(iced::Padding {
            top: 0.0,
            right: 0.0,
            bottom: 6.0,
            left: 0.0,
        })
        .spacing(2),
    )
    .width(RAIL_WIDTH - HAIRLINE)
    .height(Length::Fill)
    .style(canvas_style)
    .into()
}

fn collapse_toggle_btn(collapsed: bool) -> Element<'static, Message> {
    let icon = if collapsed {
        icons::arrow_right()
    } else {
        icons::arrow_left()
    };

    let btn = button(crate::ui::components::animated_icon(
        container(icon.size(13).color(Palette::text_subtle()))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    ))
    .on_press(Message::Sidebar(SidebarMsg::ToggleCollapsed))
    .style(|_t, s| iced::widget::button::Style {
        background: if matches!(s, iced::widget::button::Status::Hovered) {
            Some(Background::Color(Palette::hover()))
        } else {
            None
        },
        text_color: Palette::text_subtle(),
        border: Border {
            radius: RADIUS_SM.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .width(30)
    .height(26)
    .padding(0);
    let btn = tip_at(
        btn,
        if collapsed {
            t!("layout.expand_sidebar").to_string()
        } else {
            t!("layout.collapse_sidebar").to_string()
        },
        iced::widget::tooltip::Position::Right,
    );

    container(btn)
        .width(RAIL_WIDTH - HAIRLINE)
        .height(30)
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Center)
        .into()
}

fn icon_btn(
    icon: Element<'static, Message>,
    on_press: Message,
    active: bool,
    label: String,
) -> Element<'static, Message> {
    let btn = crate::ui::widgets::focusable::focusable(
        button(icon)
            .on_press(on_press.clone())
            .style(move |t, s| icon_btn_style(t, s, active))
            .width(34)
            .height(34)
            .padding(0),
        on_press,
        Palette::accent(),
    );
    // The rail is icon-only: without a label on hover, "layers" for
    // Environments and "branch" for Source Control are guesswork.
    let btn = tip_at(btn, label, iced::widget::tooltip::Position::Right);

    container(btn)
        .width(RAIL_WIDTH - HAIRLINE)
        .height(40)
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Center)
        .into()
}

fn main_area<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let active_tab = state.tabs.active_tab();
    // Bruno's Environments split: while that panel is open with a
    // selection, the main area manages its variables instead of the
    // Get-started card / request view. The tab strip stays, and going
    // to a tab (or another rail panel) returns the request view.
    let env_editor = state
        .sidebar
        .shows_environment_editor(state.environments.is_empty());

    // Any *currently visible* code editor having focus means Cmd+Z/Cmd+Shift+Z
    // should stay scoped to that editor's own undo/redo, not the app-level
    // request undo stack. See `AppState::any_visible_code_editor_focused` for
    // why this can't just OR every editor's has_keyboard_focus() together
    // regardless of which tab is showing — a hidden editor's focus flag goes
    // stale and never clears once you've typed in it. In the variables
    // editor there is no request history at all: undo belongs to the
    // field being typed in.
    let history = |redo: bool, message: RequestMsg| {
        (!env_editor
            && !active_tab.is_example()
            && !active_tab.is_git_diff()
            && !state.code_editor_keeps_history_key(redo))
        .then_some(Message::Request(message))
    };
    let undo_delete = (state.sidebar.undo.is_some() && !state.any_visible_code_editor_focused())
        .then_some(Message::Sidebar(SidebarMsg::UndoDelete));

    // App shortcuts belong to the main window, not to whatever modal is on
    // top of it: Ctrl+Tab must not switch tabs behind an open dialog.
    let modal_open = state.modal_open();

    let file_editor = state.sidebar.file_editor.is_some();
    let extension_detail = state.sidebar.panel == SidebarPanel::Extensions
        && state.sidebar.extension_selected.is_some();
    let extension_workspace_view = state.sidebar.active_extension_workspace_tab().is_some();
    let content = if extension_detail {
        column![
            tab_bar::multi_tab_bar(state, !custom_frame(state), t),
            sidebar::extensions::detail_view(state, t)
        ]
    } else if extension_workspace_view {
        column![
            tab_bar::multi_tab_bar(state, !custom_frame(state), t),
            sidebar::extensions::workspace_ui_view(state, t)
        ]
    } else if file_editor {
        column![
            tab_bar::multi_tab_bar(state, !custom_frame(state), t),
            crate::ui::widgets::typing_scope::typing_scope(dialogs::collection::file_editor_view(
                state
            ))
        ]
    } else if env_editor {
        column![
            tab_bar::multi_tab_bar(state, !custom_frame(state), t),
            // A typing scope, as around the sidebar: a modified key in a
            // variable field must not reach the app's key listener
            // (Ctrl+W would close the hidden tab behind the editor).
            crate::ui::widgets::typing_scope::typing_scope(
                sidebar::environments::main_view(state,)
            )
        ]
    } else if matches!(
        state.sidebar.panel,
        SidebarPanel::Flows | SidebarPanel::LoadTest
    ) && state.scenario_dialog.is_some()
    {
        // Dedicated Flows or Load Test workspace — completely separate menus,
        // no competing HTTP request tab bar above them.
        column![crate::ui::widgets::typing_scope::typing_scope(
            scenario_tab::view(state, t)
        )]
    } else if state.tabs.shows_start() {
        column![
            tab_bar::multi_tab_bar(state, !custom_frame(state), t),
            crate::ui::start::view(t)
        ]
    } else if active_tab.is_git_diff() {
        // IntelliJ's Diff Viewer as an editor tab: the sidebar keeps
        // the changes list, the diff takes the main area's width.
        column![
            tab_bar::multi_tab_bar(state, !custom_frame(state), t),
            crate::ui::widgets::typing_scope::typing_scope(sidebar::git::changes::diff_tab_view(
                state,
                state.tokens()
            ))
        ]
    } else if active_tab.is_example() {
        // Bruno's example tab replaces the URL row and both panes
        // with its own read-only request/response split.
        column![
            tab_bar::multi_tab_bar(state, !custom_frame(state), t),
            example_tab::view(state, t)
        ]
    } else {
        let main_col = column![
            tab_bar::multi_tab_bar(state, !custom_frame(state), t),
            url_bar(state, t),
            panes(state, t)
        ];
        main_col
    }
    .spacing(0)
    .height(Length::Fill);

    let guard = crate::ui::widgets::key_guard::key_guard(
        content,
        history(false, RequestMsg::Undo),
        history(true, RequestMsg::Redo),
        Message::Request(RequestMsg::Send),
    )
    .on_idle_undo(undo_delete)
    .send_map(send_shortcut)
    .history_map(history_shortcut)
    .untracked(&UNTRACKED_INPUTS)
    .enabled(!modal_open)
    .shortcuts((!modal_open).then_some(if env_editor {
        env_editor_shortcuts as _
    } else if active_tab.is_loading {
        loading_shortcuts as _
    } else {
        app_shortcuts as _
    }));
    // No send chord over the variables editor or an example tab:
    // Ctrl+Enter there must not fire a request.
    let guard = if env_editor
        || file_editor
        || active_tab.is_example()
        || active_tab.is_git_diff()
        || state.scenario_dialog.is_some()
    {
        guard.without_send()
    } else {
        guard
    };
    container(guard)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The URL row, with the environment picker scoped to this workspace's
/// environments plus the active tab collection's folder environments —
/// never another collection's, whose variables would silently apply
/// here. Variable highlighting follows the same scoped resolution the
/// send uses (collection env included), while the chip still names the
/// explicitly active environment.
fn url_bar<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let active_tab = state.tabs.active_tab();
    let saved_in = active_tab
        .saved_as
        .as_ref()
        .map(|(collection_id, _)| collection_id.as_str());
    let scoped_environments = state.scoped_environments(saved_in);
    let settings = state.variable_settings(saved_in);
    request::url_bar::view(
        active_tab,
        state.environments.iter().find(|e| e.is_active),
        &settings,
        &scoped_environments,
        state.chrome.open_menu.clone(),
        t,
    )
}

/// Shortcuts that still make sense over the variables editor: focus
/// the URL (which returns to the request view), the palette, and tab
/// cycling (likewise). Save/comment-toggle act on the hidden request,
/// so they stay out.
fn env_editor_shortcuts(
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
) -> Option<Message> {
    use crate::message::{AppMsg, PaletteMsg};
    app_shortcuts(key, modifiers).filter(|message| {
        matches!(
            message,
            Message::App(AppMsg::FocusUrlBar | AppMsg::CycleTab(_))
                | Message::Palette(PaletteMsg::Open)
        )
    })
}

/// Main-area inputs no undo step records: the find bar, the socket draft and
/// the script console.
static UNTRACKED_INPUTS: [iced::widget::Id; 3] = [
    iced::widget::Id::new(response::body::SEARCH_INPUT_ID),
    iced::widget::Id::new(request::websocket::DRAFT_INPUT_ID),
    iced::widget::Id::new(response::console::CONSOLE_ID),
];

fn active_keybindings() -> std::collections::BTreeMap<String, String> {
    crate::ui::settings::shortcuts::active_bindings()
}

fn send_shortcut(key: &iced::keyboard::Key, modifiers: iced::keyboard::Modifiers) -> bool {
    crate::ui::settings::shortcuts::active_matches("send_request", key, modifiers)
}

/// Undo/redo under the bindings in force. Stock chords keep the
/// physical-key spelling (the Z key undoes on non-Latin layouts); a
/// rebound chord matches by its canonical spelling.
fn history_shortcut(
    key: &iced::keyboard::Key,
    physical: iced::keyboard::key::Physical,
    modifiers: iced::keyboard::Modifiers,
) -> Option<bool> {
    use crate::ui::settings::shortcuts;
    let bindings = shortcuts::active_bindings();
    if !bindings.contains_key("undo") && !bindings.contains_key("redo") {
        return crate::ui::widgets::key_guard::history_key(key, physical, modifiers);
    }
    if shortcuts::active_matches("redo", key, modifiers) {
        Some(true)
    } else if shortcuts::active_matches("undo", key, modifiers) {
        Some(false)
    } else {
        None
    }
}

/// App-level shortcuts matched against the chords in force, ahead of the
/// fields: focus URL, palette (aliases included while stock), save
/// request/session, comment toggle and tab cycling. The remaining
/// actions live in `app::subscription`, which reads the same bindings.
fn app_shortcuts(
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
) -> Option<Message> {
    app_shortcuts_with(&active_keybindings(), key, modifiers)
}

fn app_shortcuts_with(
    bindings: &std::collections::BTreeMap<String, String>,
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
) -> Option<Message> {
    use crate::message::{AppMsg, PaletteMsg};
    use crate::ui::settings::shortcuts::{chord_from_key, chords_for_action};
    let pressed = chord_from_key(key, modifiers)?;
    let bound = |id: &str| chords_for_action(bindings, id).contains(&pressed);
    if bound("focus_url") {
        Some(Message::App(AppMsg::FocusUrlBar))
    } else if bound("command_palette") {
        Some(Message::Palette(PaletteMsg::Open))
    } else if bound("save_request") {
        Some(Message::Request(RequestMsg::SaveRequest))
    } else if bound("save_session") {
        Some(Message::App(AppMsg::SaveSession))
    } else if bound("comment_toggle") {
        Some(Message::Request(RequestMsg::CommentToggle))
    } else if bound("next_tab") {
        Some(Message::App(AppMsg::CycleTab(1)))
    } else if bound("previous_tab") {
        Some(Message::App(AppMsg::CycleTab(-1)))
    } else {
        None
    }
}

fn custom_frame(state: &AppState) -> bool {
    !state.window_prefs.system_title_bar
}

/// Request and response, split by a hairline at the saved size (or the
/// default geometry), with the splitter overlaid on the boundary.
fn panes<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let tab = state.tabs.active_tab();
    if tab.is_websocket() {
        return container(request::websocket::view(state, tab, t))
            .style(canvas_style)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }
    if tab.is_sse() {
        return container(request::sse::view(state, tab, t))
            .style(canvas_style)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }
    if tab.is_grpc() {
        // A gRPC tab is not an HTTP request: its own toolbar, editor and
        // response take the whole area, with no Params/Headers tabs or
        // second HTTP response pane underneath.
        return container(request::grpc::view(tab))
            .style(canvas_style)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }
    let side_by_side = state.horizontal_layout;
    let prefs = state.window_prefs;
    iced::widget::responsive(move |size| {
        let (total, default, saved, orientation) = if side_by_side {
            (
                size.width,
                REQUEST_PANE.width,
                prefs.request_width,
                Orientation::SideBySide,
            )
        } else {
            (
                size.height,
                REQUEST_PANE.height,
                prefs.request_height,
                Orientation::Stacked,
            )
        };
        // A collapsed pane folds fully away: only the edge hairline
        // remains, draggable back open like Bruno/Postman.
        let extent = if prefs.request_collapsed {
            HAIRLINE
        } else if prefs.response_collapsed {
            total
        } else {
            pane_extent(saved, default, total, orientation)
        };
        // Clipped to their own bounds: no pane's content (a long URL,
        // say) ever paints over its neighbour.
        let request = container(request_pane(state, t))
            .style(canvas_style)
            .clip(true);
        let response_inner: Element<Message> = if let Some((ext_id, tree)) = state
            .sidebar
            .extension_component_slots
            .get("response.header")
        {
            let on_action = |action_id: String| {
                Message::Sidebar(crate::message::SidebarMsg::ExtensionUiEvent {
                    extension_id: ext_id.clone(),
                    view_id: "response.header".to_owned(),
                    action_id,
                })
            };
            column![
                container(sidebar::ext_ui_renderer::render_component_slot(
                    t,
                    "response.header",
                    tree,
                    &on_action,
                ))
                .padding([crate::ui::theme::SPACE_XS, crate::ui::theme::SPACE_MD]),
                response::pane(tab, &state.history, state.chrome.open_menu.clone(), t),
            ]
            .height(Length::Fill)
            .into()
        } else {
            response::pane(tab, &state.history, state.chrome.open_menu.clone(), t)
        };
        let response = container(response_inner)
            .style(canvas_style)
            .clip(true)
            .width(Length::Fill)
            .height(Length::Fill);
        let split: Element<Message> = if side_by_side {
            row![
                request.width(extent - HAIRLINE).height(Length::Fill),
                vhairline(t),
                response
            ]
            .into()
        } else {
            column![
                request.height(extent - HAIRLINE).width(Length::Fill),
                hairline(t),
                response
            ]
            .into()
        };
        iced::widget::stack![
            split,
            panel_splitter_collapsible(
                t,
                extent,
                orientation,
                |px| Message::Layout(LayoutMsg::RequestPaneResized(px)),
                Collapse {
                    request_collapsed: prefs.request_collapsed,
                    response_collapsed: prefs.response_collapsed,
                    on_collapse: |request| Message::Layout(LayoutMsg::CollapsePane(request)),
                },
            ),
        ]
        .into()
    })
    .into()
}

fn request_pane<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let tab = state.tabs.active_tab();
    // Variable highlighting in every field follows the same scoped
    // resolution the URL bar and a send use.
    let saved_in = tab
        .saved_as
        .as_ref()
        .map(|(collection_id, _)| collection_id.as_str());
    let settings = state.variable_settings(saved_in);
    let content: Element<Message> = match tab.active_request_tab {
        RequestTab::Params => request::params::view(tab, &settings, t),
        RequestTab::Headers => {
            request::headers::view(tab, &settings, state.chrome.open_menu.clone(), t)
        }
        RequestTab::Body => {
            request::body::view(tab, &settings, t, state.window_prefs.graphql_query_height)
        }
        RequestTab::Auth => {
            let request_key = tab
                .saved_as
                .as_ref()
                .map_or(tab.id.as_str(), |(_, req_id)| req_id.as_str());
            let active_auth: Vec<(String, String)> = state
                .extension_ui
                .installed
                .extensions()
                .iter()
                .filter(|r| {
                    r.kind == nyawit_extensions::ExtensionKind::Auth
                        && state.extension_ui.installed.effective_enabled(&r.id)
                })
                .map(|r| (r.id.clone(), r.name.clone()))
                .collect();
            let selected = state
                .extension_ui
                .request_auth_override
                .get(request_key)
                .map(String::as_str);
            request::auth::view(tab, &settings, request_key, &active_auth, selected, t)
        }
        RequestTab::Assert => request::assert::view(tab, t),
        RequestTab::Scripts => request::scripts::view(
            tab,
            t,
            &crate::ui::sidebar::extensions::enabled_script_snippets(state),
        ),
        RequestTab::Docs => request::docs::view(tab, t),
        RequestTab::Settings => request::settings::view(tab, t),
        RequestTab::WebSocket => request::websocket::view(state, tab, t),
    };
    let mut pane = column![];
    if let Some((ext_id, tree)) = state
        .sidebar
        .extension_component_slots
        .get("request.banner")
    {
        let on_action = |action_id: String| {
            Message::Sidebar(crate::message::SidebarMsg::ExtensionUiEvent {
                extension_id: ext_id.clone(),
                view_id: "request.banner".to_owned(),
                action_id,
            })
        };
        pane = pane.push(
            container(sidebar::ext_ui_renderer::render_component_slot(
                t,
                "request.banner",
                tree,
                &on_action,
            ))
            .padding([crate::ui::theme::SPACE_XS, crate::ui::theme::SPACE_MD]),
        );
    }
    if state.git.changed_upstream.contains(&tab.id) {
        pane = pane.push(request::upstream::view(&tab.id, t));
    }
    pane.push(request::tabs::view(tab, t, state.chrome.open_menu.clone()))
        .push(content)
        .height(Length::Fill)
        .into()
}

/// While a request runs, the close-dialog chord cancels it.
fn loading_shortcuts(
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
) -> Option<Message> {
    loading_shortcuts_with(&active_keybindings(), key, modifiers)
}

fn loading_shortcuts_with(
    bindings: &std::collections::BTreeMap<String, String>,
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
) -> Option<Message> {
    use crate::ui::settings::shortcuts::{chord_from_key, chords_for_action};
    let pressed = chord_from_key(key, modifiers);
    if pressed.is_some_and(|pressed| chords_for_action(bindings, "close_dialog").contains(&pressed))
    {
        Some(Message::Request(RequestMsg::Abort))
    } else {
        app_shortcuts_with(bindings, key, modifiers)
    }
}

#[cfg(test)]
mod view_cost {
    use crate::domain::response::HttpResponse;

    /// Builds the main window 1,000 times for a tab with a JSON response,
    /// and again while it loads. Run with `--ignored --nocapture`.
    #[test]
    #[ignore = "bench: main view build"]
    fn main_view_build_time() {
        let dir = crate::test_support::TempDir::new("view-cost");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let body = r#"{"data":[{"id":1,"name":"Ada"}],"total":1}"#.to_owned();
        let tab = state.tabs.active_tab_mut();
        tab.url = "http://127.0.0.1:18931/users?page=1".to_owned();
        tab.set_response(
            HttpResponse {
                status: 200,
                status_text: "OK".to_owned(),
                body_size: body.len(),
                body,
                duration_ms: 2,
                ..Default::default()
            },
            30_000,
        );
        let time = |state: &crate::app::AppState| {
            let start = std::time::Instant::now();
            for _ in 0..1000 {
                std::hint::black_box(super::view(state));
            }
            start.elapsed() / 1000
        };
        let idle = time(&state);
        state.tabs.active_tab_mut().is_loading = true;
        let loading = time(&state);
        println!("main view build: {idle:?} with a response, {loading:?} while loading");
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;
    use iced::keyboard::{Key, Modifiers, key::Named};

    fn cmd() -> Modifiers {
        if cfg!(target_os = "macos") {
            Modifiers::LOGO
        } else {
            Modifiers::CTRL
        }
    }

    #[test]
    fn ctrl_tab_cycles_forward_and_shift_reverses() {
        let fwd = app_shortcuts(&Key::Named(Named::Tab), cmd());
        assert!(matches!(
            fwd,
            Some(Message::App(crate::message::AppMsg::CycleTab(1)))
        ));
        let back = app_shortcuts(&Key::Named(Named::Tab), cmd() | Modifiers::SHIFT);
        assert!(matches!(
            back,
            Some(Message::App(crate::message::AppMsg::CycleTab(-1)))
        ));
    }

    #[test]
    fn escape_cancels_only_while_loading() {
        let esc = Key::Named(Named::Escape);
        assert!(matches!(
            loading_shortcuts(&esc, Modifiers::empty()),
            Some(Message::Request(RequestMsg::Abort))
        ));
        assert!(app_shortcuts(&esc, Modifiers::empty()).is_none());
        assert!(loading_shortcuts(&esc, Modifiers::SHIFT).is_none());
    }

    #[test]
    fn plain_keys_are_never_shortcuts() {
        // Typing "l" or "k" in a field, or Tab for focus traversal, must pass.
        assert!(app_shortcuts(&Key::Character("l".into()), Modifiers::empty()).is_none());
        assert!(app_shortcuts(&Key::Character("k".into()), Modifiers::SHIFT).is_none());
        assert!(app_shortcuts(&Key::Named(Named::Tab), Modifiers::empty()).is_none());
    }

    #[test]
    fn ctrl_s_and_ctrl_slash_are_taken_ahead_of_the_fields() {
        assert!(matches!(
            app_shortcuts(&Key::Character("s".into()), cmd()),
            Some(Message::Request(RequestMsg::SaveRequest))
        ));
        assert!(matches!(
            app_shortcuts(&Key::Character("/".into()), cmd()),
            Some(Message::Request(RequestMsg::CommentToggle))
        ));
        assert!(app_shortcuts(&Key::Character("s".into()), Modifiers::empty()).is_none());
    }

    #[test]
    fn ctrl_l_and_ctrl_k_map_to_url_focus_and_palette() {
        assert!(matches!(
            app_shortcuts(&Key::Character("l".into()), cmd()),
            Some(Message::App(crate::message::AppMsg::FocusUrlBar))
        ));
        assert!(matches!(
            app_shortcuts(&Key::Character("k".into()), cmd()),
            Some(Message::Palette(crate::message::PaletteMsg::Open))
        ));
    }

    fn bindings(pairs: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(id, chord)| (id.to_string(), chord.to_string()))
            .collect()
    }

    #[test]
    fn with_no_bindings_the_stock_chords_and_page_aliases_run() {
        let stock = bindings(&[]);
        assert!(matches!(
            app_shortcuts_with(&stock, &Key::Character("l".into()), cmd()),
            Some(Message::App(crate::message::AppMsg::FocusUrlBar))
        ));
        assert!(matches!(
            app_shortcuts_with(&stock, &Key::Named(Named::PageDown), cmd()),
            Some(Message::App(crate::message::AppMsg::CycleTab(1)))
        ));
        assert!(matches!(
            app_shortcuts_with(&stock, &Key::Named(Named::PageUp), cmd()),
            Some(Message::App(crate::message::AppMsg::CycleTab(-1)))
        ));
        assert!(matches!(
            app_shortcuts_with(&stock, &Key::Character("/".into()), cmd()),
            Some(Message::Request(RequestMsg::CommentToggle))
        ));
    }

    #[test]
    fn a_rebound_chord_replaces_the_stock_one() {
        let rebound = bindings(&[("focus_url", "alt+l")]);
        assert!(matches!(
            app_shortcuts_with(&rebound, &Key::Character("l".into()), Modifiers::ALT),
            Some(Message::App(crate::message::AppMsg::FocusUrlBar))
        ));
        assert!(
            app_shortcuts_with(&rebound, &Key::Character("l".into()), cmd()).is_none(),
            "the stock chord is gone"
        );
    }

    #[test]
    fn a_disabled_action_answers_to_no_chord() {
        let disabled = bindings(&[("save_request", "")]);
        assert!(app_shortcuts_with(&disabled, &Key::Character("s".into()), cmd()).is_none());
        // Other actions are unaffected.
        assert!(matches!(
            app_shortcuts_with(&disabled, &Key::Character("k".into()), cmd()),
            Some(Message::Palette(crate::message::PaletteMsg::Open))
        ));
    }

    #[test]
    fn a_rebound_next_tab_replaces_its_chord_aliases_and_shift_meaning() {
        let rebound = bindings(&[("next_tab", "alt+tab")]);
        assert!(matches!(
            app_shortcuts_with(&rebound, &Key::Named(Named::Tab), Modifiers::ALT),
            Some(Message::App(crate::message::AppMsg::CycleTab(1)))
        ));
        assert!(matches!(
            app_shortcuts_with(
                &rebound,
                &Key::Named(Named::Tab),
                Modifiers::ALT | Modifiers::SHIFT
            ),
            Some(Message::App(crate::message::AppMsg::CycleTab(-1)))
        ));
        assert!(app_shortcuts_with(&rebound, &Key::Named(Named::Tab), cmd()).is_none());
        assert!(
            app_shortcuts_with(&rebound, &Key::Named(Named::PageDown), cmd()).is_none(),
            "the aliases went with the chord"
        );
    }

    #[test]
    fn loading_keeps_escape_abort_ahead_of_a_rebound_chord() {
        let rebound = bindings(&[("command_palette", "alt+k")]);
        assert!(matches!(
            loading_shortcuts_with(&rebound, &Key::Character("k".into()), Modifiers::ALT),
            Some(Message::Palette(crate::message::PaletteMsg::Open))
        ));
        assert!(matches!(
            loading_shortcuts_with(&rebound, &Key::Named(Named::Escape), Modifiers::empty()),
            Some(Message::Request(RequestMsg::Abort))
        ));
    }
}

#[cfg(test)]
mod undo_key_tests {
    use iced::advanced::renderer::Headless;
    use iced::advanced::widget::Operation as _;
    use iced::advanced::widget::operation::{self, Outcome, focusable};
    use iced::keyboard::{self, Key, Location, Modifiers, key};
    use iced::{Event, Pixels, Size, mouse};
    use iced_runtime::user_interface::{Cache, UserInterface};

    use crate::app::AppState;
    use crate::message::{Message, RequestMsg, SidebarMsg};
    use crate::test_support::TempDir;

    fn app(name: &str) -> (TempDir, AppState) {
        let dir = TempDir::new(name);
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.tabs.reveal_active();
        state.tabs.active_tab_mut().set_url("https://x.io".into());
        (dir, state)
    }

    /// What Ctrl+Z in the window publishes while the widget `focused` has
    /// the focus, or nothing does.
    fn ctrl_z(state: &AppState, focused: Option<&'static str>) -> Vec<Message> {
        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        let mut ui = UserInterface::build(
            super::view(state),
            Size::new(1280.0, 800.0),
            Cache::default(),
            &mut renderer,
        );
        if let Some(id) = focused {
            ui.operate(&renderer, &mut focusable::focus(id.into()));
            let mut probe = focusable::is_focused(id.into());
            ui.operate(&renderer, &mut operation::black_box(&mut probe));
            assert!(
                matches!(probe.finish(), Outcome::Some(true)),
                "{id} is on screen and took the focus"
            );
        }
        let press = Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character("z".into()),
            modified_key: Key::Character("z".into()),
            physical_key: key::Physical::Code(key::Code::KeyZ),
            location: Location::Standard,
            modifiers: if cfg!(target_os = "macos") {
                Modifiers::LOGO
            } else {
                Modifiers::CTRL
            },
            text: None,
            repeat: false,
        });
        let mut messages = Vec::new();
        let _ = ui.update(
            &[press],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        messages
    }

    fn undoes_request(messages: &[Message]) -> bool {
        messages
            .iter()
            .any(|m| matches!(m, Message::Request(RequestMsg::Undo)))
    }

    /// Ctrl+Z in an input no step records must not revert the request.
    #[test]
    fn ctrl_z_in_an_untracked_input_leaves_the_request_alone() {
        let (_dir, mut state) = app("undo-key-untracked");
        let tab = state.tabs.active_tab_mut();
        tab.set_response(
            crate::domain::response::HttpResponse {
                status: 200,
                body: "{}".into(),
                ..Default::default()
            },
            30_000,
        );
        tab.set_viewer_content("{}".into(), true);
        tab.viewer_search.open("{}");
        assert!(
            undoes_request(&ctrl_z(
                &state,
                Some(crate::ui::request::url_bar::URL_EDITOR_ID)
            )),
            "the URL bar's edits are the request's"
        );
        assert!(
            !undoes_request(&ctrl_z(
                &state,
                Some(crate::ui::response::body::SEARCH_INPUT_ID)
            )),
            "find bar"
        );

        let tab = state.tabs.active_tab_mut();
        tab.active_response_tab = crate::message::ResponseTab::Tests;
        tab.set_script_logs(vec![nyawit_core::script::ScriptLog {
            source: nyawit_core::script::ScriptSource::Test,
            text: "printed".into(),
        }]);
        assert!(
            !undoes_request(&ctrl_z(
                &state,
                Some(crate::ui::response::console::CONSOLE_ID)
            )),
            "console"
        );

        state.tabs.active_tab_mut().set_url("ws://x.io".into());
        assert!(
            !undoes_request(&ctrl_z(
                &state,
                Some(crate::ui::request::websocket::DRAFT_INPUT_ID)
            )),
            "socket draft"
        );
    }

    /// With a deletion on offer and no field focused, Ctrl+Z takes the
    /// deletion back; a field being typed in still undoes its own edits.
    #[test]
    fn ctrl_z_with_nothing_focused_takes_a_deletion_back() {
        use crate::state::sidebar::{Deleted, Undo};
        let (_dir, mut state) = app("undo-key-delete");
        let env = crate::domain::environment::AppEnvironment {
            id: "dev".into(),
            name: "dev".into(),
            variables: Default::default(),
            is_active: false,
            var_meta: Default::default(),
            extends: None,
        };
        state.sidebar.undo = Some(Undo {
            seq: 1,
            item: Deleted::Environment { env, index: 0 },
        });
        let restores = |messages: &[Message]| {
            messages
                .iter()
                .any(|m| matches!(m, Message::Sidebar(SidebarMsg::UndoDelete)))
        };

        let idle = ctrl_z(&state, None);
        assert!(restores(&idle) && !undoes_request(&idle), "{idle:?}");
        let typing = ctrl_z(&state, Some(crate::ui::request::url_bar::URL_EDITOR_ID));
        assert!(undoes_request(&typing) && !restores(&typing), "{typing:?}");
        state.sidebar.undo = None;
        assert!(
            undoes_request(&ctrl_z(&state, None)),
            "without a deletion, undo is the request's"
        );
    }
}

#[cfg(test)]
mod popup_dismiss_tests {
    use iced::advanced::renderer::Headless;
    use iced::{Event, Pixels, Point, Size, mouse};
    use iced_runtime::user_interface::{Cache, UserInterface};

    use crate::app::AppState;
    use crate::message::{
        AppMsg, GitMsg, MenuId, Message, PaletteMsg, RunnerMsg, SettingsMsg, SidebarMsg,
        SidebarPanel, WorkspaceMsg,
    };
    use crate::test_support::TempDir;

    fn renderer() -> iced::Renderer {
        iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer")
    }

    /// What a left press at `at` in the 1280×800 window publishes.
    fn press(state: &AppState, at: Point) -> Vec<Message> {
        press_button(state, at, mouse::Button::Left)
    }

    fn press_button(state: &AppState, at: Point, button: mouse::Button) -> Vec<Message> {
        press_with_button(&mut renderer(), state, at, button)
    }

    fn press_with(renderer: &mut iced::Renderer, state: &AppState, at: Point) -> Vec<Message> {
        press_with_button(renderer, state, at, mouse::Button::Left)
    }

    fn press_with_button(
        renderer: &mut iced::Renderer,
        state: &AppState,
        at: Point,
        button: mouse::Button,
    ) -> Vec<Message> {
        let mut ui = UserInterface::build(
            super::view(state),
            Size::new(1280.0, 800.0),
            Cache::default(),
            renderer,
        );
        let events = [
            Event::Mouse(mouse::Event::CursorMoved { position: at }),
            Event::Mouse(mouse::Event::ButtonPressed(button)),
            Event::Mouse(mouse::Event::ButtonReleased(button)),
        ];
        let mut messages = Vec::new();
        let _ = ui.update(
            &events,
            mouse::Cursor::Available(at),
            renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        messages
    }

    fn app(name: &str) -> (TempDir, AppState) {
        let dir = TempDir::new(name);
        let state = crate::app::scratch_state(dir.path().to_path_buf());
        (dir, state)
    }

    /// A press far from the bottom-left branch popup closes it; a press
    /// on the card itself (its header row) does not.
    #[test]
    fn clicking_outside_the_branch_popup_closes_it() {
        let (_dir, mut state) = app("branch-popup-outside");
        state.git.branch_popup_open = true;
        let outside = press(&state, Point::new(900.0, 200.0));
        assert!(
            outside
                .iter()
                .any(|m| matches!(m, Message::Git(GitMsg::CloseBranchPopup))),
            "{outside:?}"
        );
        let inside = press(&state, Point::new(80.0, 740.0));
        assert!(
            !inside
                .iter()
                .any(|m| matches!(m, Message::Git(GitMsg::CloseBranchPopup))),
            "a press on the card stays inside: {inside:?}"
        );
    }

    /// The same for the bottom-right version panel.
    #[test]
    fn clicking_outside_the_version_panel_closes_it() {
        let (_dir, mut state) = app("version-panel-outside");
        state.version_panel_open = true;
        let outside = press(&state, Point::new(300.0, 200.0));
        assert!(
            outside
                .iter()
                .any(|m| matches!(m, Message::App(AppMsg::CloseStatusPanels))),
            "{outside:?}"
        );
        let inside = press(&state, Point::new(1150.0, 720.0));
        assert!(
            !inside
                .iter()
                .any(|m| matches!(m, Message::App(AppMsg::CloseStatusPanels))),
            "a press on the panel stays inside: {inside:?}"
        );
    }

    /// With one bottom-right panel open, the other cluster button
    /// stays reachable: a press on it switches panels instead of
    /// being swallowed by the dismiss scrim.
    #[test]
    fn pressing_the_other_cluster_button_switches_panels() {
        let (_dir, mut state) = app("status-panel-switch");
        // The cluster's exact x depends on the platform font metrics
        // (the version text is wider on some CI fonts), so scan the
        // status-bar row for the button instead of pressing a fixed
        // coordinate that only fits one font.
        let scan = |state: &AppState| -> Vec<Vec<Message>> {
            let mut renderer = renderer();
            (0..=20)
                .map(|step| {
                    press_with(
                        &mut renderer,
                        state,
                        Point::new(1100.0 + step as f32 * 8.0, 786.0),
                    )
                })
                .collect()
        };
        state.notifications_panel_open = true;
        let to_version = scan(&state)
            .into_iter()
            .find(|messages| {
                messages
                    .iter()
                    .any(|m| matches!(m, Message::App(AppMsg::ToggleVersionPanel)))
            })
            .unwrap_or_default();
        assert!(
            to_version
                .iter()
                .any(|m| matches!(m, Message::App(AppMsg::ToggleVersionPanel))),
            "{to_version:?}"
        );
        assert!(
            !to_version
                .iter()
                .any(|m| matches!(m, Message::App(AppMsg::CloseStatusPanels))),
            "{to_version:?}"
        );
        state.notifications_panel_open = false;
        state.version_panel_open = true;
        let to_notifications = scan(&state)
            .into_iter()
            .find(|messages| {
                messages
                    .iter()
                    .any(|m| matches!(m, Message::App(AppMsg::ToggleNotificationsPanel)))
            })
            .unwrap_or_default();
        assert!(
            to_notifications
                .iter()
                .any(|m| matches!(m, Message::App(AppMsg::ToggleNotificationsPanel))),
            "{to_notifications:?}"
        );
    }

    /// And for the separate bottom-right notifications panel.
    #[test]
    fn clicking_outside_the_notifications_panel_closes_it() {
        let (_dir, mut state) = app("notifications-panel-outside");
        state.notifications_panel_open = true;
        let outside = press(&state, Point::new(300.0, 200.0));
        assert!(
            outside
                .iter()
                .any(|m| matches!(m, Message::App(AppMsg::CloseStatusPanels))),
            "{outside:?}"
        );
        let inside = press(&state, Point::new(1150.0, 720.0));
        assert!(
            !inside
                .iter()
                .any(|m| matches!(m, Message::App(AppMsg::CloseStatusPanels))),
            "a press on the panel stays inside: {inside:?}"
        );
    }

    /// The chrome actions the GUI sweep reported dead — Settings gear,
    /// command search, bell, Git/Extensions rail icons — publish their
    /// messages on a plain press/release, tooltip wrappers included.
    #[test]
    fn chrome_clicks_publish_their_actions() {
        let (_dir, state) = app("chrome-clicks");
        let gear = press(&state, Point::new(24.0, 745.0));
        assert!(
            gear.iter()
                .any(|m| matches!(m, Message::Settings(SettingsMsg::PageSelected(_)))),
            "gear: {gear:?}"
        );
        let search = press(&state, Point::new(640.0, 18.0));
        assert!(
            search
                .iter()
                .any(|m| matches!(m, Message::Palette(PaletteMsg::Open))),
            "search: {search:?}"
        );
        // The cluster's exact x depends on platform font metrics,
        // so scan the status-bar row for the bell.
        let bell: Vec<Message> = (0..=20)
            .flat_map(|step| press(&state, Point::new(1100.0 + step as f32 * 8.0, 786.0)))
            .collect();
        assert!(
            bell.iter()
                .any(|m| matches!(m, Message::App(AppMsg::ToggleNotificationsPanel))),
            "bell: {bell:?}"
        );
        let git = press(&state, Point::new(24.0, 188.0));
        assert!(
            git.iter().any(|m| matches!(
                m,
                Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::Git))
            )),
            "git rail: {git:?}"
        );
        let extensions = press(&state, Point::new(24.0, 232.0));
        assert!(
            extensions.iter().any(|m| matches!(
                m,
                Message::Sidebar(SidebarMsg::PanelSelected(SidebarPanel::Extensions))
            )),
            "extensions rail: {extensions:?}"
        );
    }

    /// The same chrome clicks with many-data state (40 collections,
    /// 145 environments): the gear and the command search must still
    /// publish, so a dead click there is not the tree's size.
    #[test]
    fn chrome_clicks_publish_with_many_collections_and_environments() {
        let (_dir, mut state) = app("chrome-clicks-many");
        for c in 0..40 {
            state
                .collections
                .push(crate::domain::collection::Collection {
                    id: format!("c{c}"),
                    name: format!("Collection {c} API"),
                    created_at: 0,
                    source: None,
                    variables: Default::default(),
                    variable_descriptions: Default::default(),
                    docs: String::new(),
                    description: String::new(),
                    tags: Vec::new(),
                    defaults: Default::default(),
                });
        }
        for e in 0..145 {
            state
                .environments
                .push(crate::domain::environment::AppEnvironment {
                    id: format!("env{e}"),
                    name: format!("Global Env {e}"),
                    variables: Default::default(),
                    is_active: e == 0,
                    var_meta: Default::default(),
                    extends: None,
                });
        }
        let gear = press(&state, Point::new(24.0, 745.0));
        assert!(
            gear.iter()
                .any(|m| matches!(m, Message::Settings(SettingsMsg::PageSelected(_)))),
            "gear with many data: {gear:?}"
        );
        let search = press(&state, Point::new(640.0, 18.0));
        assert!(
            search
                .iter()
                .any(|m| matches!(m, Message::Palette(PaletteMsg::Open))),
            "search with many data: {search:?}"
        );
    }

    /// Menu items publish theirs too: New > Create Collection and the
    /// collection row menu's Run, through the popover overlay.
    #[test]
    fn menu_item_clicks_publish_their_actions() {
        let (_dir, mut state) = app("menu-item-clicks");
        state.chrome.open_menu = Some(MenuId::SidebarNew);
        let create = press(&state, Point::new(320.0, 92.0));
        assert!(
            create
                .iter()
                .any(|m| matches!(m, Message::Sidebar(SidebarMsg::CreateCollectionOpened))),
            "new > create: {create:?}"
        );

        state.chrome.open_menu = None;
        state.collections = vec![crate::domain::collection::Collection {
            id: "c".into(),
            name: "C".into(),
            created_at: 0,
            source: None,
            variables: Default::default(),
            variable_descriptions: Default::default(),
            docs: String::new(),
            description: String::new(),
            tags: Vec::new(),
            defaults: Default::default(),
        }];
        state.sidebar.context_menu = Some("c".into());
        let run = press(&state, Point::new(180.0, 257.0));
        assert!(
            run.iter()
                .any(|m| matches!(m, Message::Runner(RunnerMsg::Opened(id)) if id == "c")),
            "collection > run: {run:?}"
        );
    }

    /// Right-clicking an environment row opens its menu, like the
    /// collection rows; only the "…" button used to.
    #[test]
    fn right_clicking_an_environment_opens_its_menu() {
        let (_dir, mut state) = app("env-right-click");
        state.sidebar.panel = SidebarPanel::Environments;
        state.environments = vec![crate::domain::environment::AppEnvironment {
            id: "dev".into(),
            name: "dev".into(),
            variables: Default::default(),
            is_active: false,
            var_meta: Default::default(),
            extends: None,
        }];
        let messages = press_button(&state, Point::new(180.0, 90.0), mouse::Button::Right);
        assert!(
            messages.iter().any(|m| matches!(
                m,
                Message::Sidebar(SidebarMsg::ContextMenuOpened(id)) if id == "dev"
            )),
            "{messages:?}"
        );
    }

    /// A .bru badge click with nothing pending answers in the status
    /// line instead of silence, and the detail flag alone is no modal.
    #[test]
    fn bru_detail_without_a_dialog_is_not_a_silent_modal() {
        let (_dir, mut state) = app("bru-detail-feedback");
        state.bru_migration_dialog = None;
        state.bru_migration_detail_open = true;
        assert!(!state.modal_open(), "no dialog, no modal");
        state.bru_migration_detail_open = false;
        let _ = crate::app::update::update(
            &mut state,
            Message::Workspace(WorkspaceMsg::BruMigrationDetailOpened("gone".into())),
        );
        assert!(
            state
                .status_message
                .as_deref()
                .is_some_and(|m| m.contains("No .bru migration pending")),
            "{:?}",
            state.status_message
        );
    }
}
