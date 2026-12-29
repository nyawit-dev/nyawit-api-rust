//! Environments, Bruno's split: this sidebar is only the list — one row
//! per environment, the active one badged, the one open in the main
//! area highlighted — and the variables themselves are managed in the
//! main area (see [`editor`]), never expanded inline here. The
//! environment with the fixed global id is badged "Global": it is the
//! lowest variable scope, under each collection's variables and the
//! active environment. Folder-owned environments (4334227's per-
//! collection scope over the workspace global) carry their scope on
//! the row: the workspace name, or the owning collection's name.
//!
//! Collection variables get one entry at the foot of the list — the
//! collection of the active tab, else the first, as before — opening
//! their editor in the main area like an environment row does. They
//! are not an environment, so they sit apart under their own label
//! instead of mixing into the environment rows.

mod editor;

use iced::widget::{Space, button, column, container, hover, mouse_area, row, text, text_input};
use iced::{Alignment, Background, Element, Length, Padding};

use crate::i18n::t;

use crate::app::AppState;
use crate::domain::environment::{AppEnvironment, is_global_environment};
use crate::message::{Message, SidebarMsg};
use crate::state::sidebar::{RenameTarget, rename_input_id, variables_editor_collection};
use crate::ui::components::button::{Size, Variant, button_with_icon};
use crate::ui::components::icon_button::{IconSize, icon_button_toggled};
use crate::ui::components::menu::{self, Align, Entry, Item};
use crate::ui::components::{field, hairline, scroll};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_SM, HAIRLINE, LINE_MD, LINE_SM, ROW_HEIGHT, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS,
    TAB_INDICATOR, TAB_STRIP_HEIGHT, TEXT_CAPTION, TEXT_LG, TEXT_MD, TEXT_SM, Tokens, UI_FONT,
    UI_FONT_MEDIUM, line,
};

/// Room kept free at the right for the row's "…" button.
const ACTIONS: f32 = CONTROL_SM + SPACE_MD;
const MENU_WIDTH: f32 = 200.0;
const COMPARE_DIALOG_WIDTH: f32 = 420.0;
const COMPARE_LIST_MAX_HEIGHT: f32 = 340.0;
const PICKER_SHOWN: usize = 200;
pub(crate) const COMPARE_SEARCH_ID: &str = "env-compare-search";

/// Centered picker dialog opened by "Compare with…" in an environment's
/// row menu. Selecting an environment opens the side-by-side comparison page.
pub fn compare_picker_dialog<'a>(
    state: &'a AppState,
    t: &'static Tokens,
) -> Option<Element<'a, Message>> {
    let (source_id, query) = state.sidebar.env_compare_picker.as_ref()?;
    let source = state.environments.iter().find(|e| &e.id == source_id)?;
    let needle = query.trim().to_ascii_lowercase();
    let matches: Vec<&AppEnvironment> = state
        .environments
        .iter()
        .filter(|other| {
            other.id != *source_id
                && (needle.is_empty() || other.name.to_ascii_lowercase().contains(&needle))
        })
        .collect();
    let dismiss = Message::Sidebar(SidebarMsg::EnvironmentComparePickerClosed);
    let close =
        crate::ui::components::icon_button::icon_button(t, icons::close(), IconSize::Medium)
            .on_press(dismiss.clone());
    let header = row![
        column![
            text("Compare Environment")
                .size(TEXT_LG)
                .line_height(line(LINE_MD))
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            text(format!(
                "Select an environment to compare with \"{}\"",
                source.name
            ))
            .size(TEXT_SM)
            .color(t.on_raised.text_muted),
        ]
        .spacing(2.0)
        .width(Length::Fill),
        close,
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    let search = text_input("Search environments…", query)
        .id(COMPARE_SEARCH_ID)
        .on_input(|q| Message::Sidebar(SidebarMsg::EnvironmentComparePickerQueryChanged(q)))
        .size(TEXT_MD)
        .padding([SPACE_XS + 2.0, SPACE_MD])
        .style(move |_, status| field::field(t, status));
    let list_body: Element<'a, Message> = if matches.is_empty() {
        container(
            text("No matching environments")
                .size(TEXT_SM)
                .color(t.on_raised.text_muted),
        )
        .padding([SPACE_XL, SPACE_MD])
        .center_x(Length::Fill)
        .into()
    } else {
        let total_matches = matches.len();
        let rows = matches.into_iter().take(PICKER_SHOWN).map(|other| {
            let mut label_row = row![
                icons::columns().size(TEXT_MD).color(t.on_raised.text_muted),
                text(other.name.clone()).size(TEXT_MD).color(t.text),
                Space::new().width(Length::Fill),
            ]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center);
            if let Some(scope) = scope_label(state, other) {
                label_row = label_row.push(badge(scope, t.on_raised.text_muted));
            }
            if other.is_active {
                label_row = label_row.push(badge(
                    t!("sidebar.environments.active").to_string(),
                    t.accent_text,
                ));
            }
            button(container(label_row).center_y(Length::Fill))
                .on_press(Message::Sidebar(SidebarMsg::EnvironmentCompareOpened(
                    source_id.clone(),
                    other.id.clone(),
                )))
                .width(Length::Fill)
                .height(ROW_HEIGHT + 4.0)
                .padding([0.0, SPACE_MD])
                .style(move |_, status| menu::item_style(t, status))
                .into()
        });
        let mut col = column(rows).spacing(2.0).width(Length::Fill);
        if total_matches > PICKER_SHOWN {
            col = col.push(
                container(
                    text(format!(
                        "Showing first {PICKER_SHOWN} of {total_matches} — type to filter"
                    ))
                    .size(TEXT_CAPTION)
                    .color(t.on_raised.text_muted),
                )
                .padding([SPACE_XS, SPACE_MD]),
            );
        }
        container(scroll::vertical(t, col))
            .max_height(COMPARE_LIST_MAX_HEIGHT)
            .into()
    };
    let card = container(
        column![
            header,
            search,
            hairline(t),
            list_body,
            row![
                Space::new().width(Length::Fill),
                crate::ui::components::button::button_on(
                    t,
                    crate::ui::components::Surface::Raised,
                    "Cancel",
                    Variant::Ghost,
                    Size::Regular,
                )
                .on_press(dismiss.clone()),
            ],
        ]
        .spacing(SPACE_MD),
    )
    .width(COMPARE_DIALOG_WIDTH)
    .padding(Padding {
        top: SPACE_XL,
        right: SPACE_XL,
        bottom: SPACE_LG,
        left: SPACE_XL,
    })
    .style(move |_| menu::panel_style(t));
    Some(crate::ui::widgets::overlay::modal_layer(
        card,
        dismiss,
        move |card| {
            container(column![
                Space::new().height(Length::FillPortion(11)),
                row![
                    Space::new().width(Length::Fill),
                    card,
                    Space::new().width(Length::Fill),
                ],
                Space::new().height(Length::FillPortion(17)),
            ])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.scrim)),
                ..Default::default()
            })
            .into()
        },
    ))
}

/// The main-area variables editor for the environment (or collection)
/// selected in this list.
pub fn main_view(state: &AppState) -> Element<'_, Message> {
    editor::view(state)
}

/// Widget id of the environments list scrollable, so scroll position is
/// restored when switching back from another sidebar panel.
pub const ENV_LIST_ID: &str = "sidebar-environments-list";

pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let list: Element<'_, Message> = if state.environments.is_empty() {
        container(empty_state(t)).height(Length::Fill).into()
    } else if state.environments.len() <= ENV_BLOCK * 2 {
        let mut rows = column![].padding([SPACE_XS, 0.0]);
        for env in &state.environments {
            rows = rows.push(environment_row(state, t, env));
        }
        scroll::vertical(t, rows)
            .on_scroll(|v| Message::Sidebar(SidebarMsg::EnvScrolled(v.absolute_offset().y)))
            .height(Length::Fill)
            .into()
    } else {
        iced::widget::responsive(move |size| env_blocks(state, t, size.height))
            .height(Length::Fill)
            .into()
    };
    let body = column![list, hairline(t), collection_entry(state, t)];
    super::undo::layer(
        state,
        column![header(t), hairline(t), body]
            .height(Length::Fill)
            .into(),
    )
}

const ENV_BLOCK: usize = 16;
const ENV_OVERSCAN: f32 = 6.0;

fn env_blocks<'a>(state: &'a AppState, t: &'static Tokens, viewport: f32) -> Element<'a, Message> {
    let envs = &state.environments;
    let content = envs.len() as f32 * ROW_HEIGHT + 2.0 * SPACE_XS;
    let top = state.sidebar.env_scroll.min(content - viewport).max(0.0) - SPACE_XS;
    let first = (top / ROW_HEIGHT - ENV_OVERSCAN).max(0.0) as usize;
    let last = (((top + viewport) / ROW_HEIGHT).ceil() + ENV_OVERSCAN).max(0.0) as usize;
    let near = first / ENV_BLOCK..last.min(envs.len()).div_ceil(ENV_BLOCK);
    let keep = |env: &AppEnvironment| {
        state
            .sidebar
            .renaming
            .as_ref()
            .is_some_and(|r| r.target.id() == env.id)
            || state.sidebar.context_menu.as_deref() == Some(env.id.as_str())
    };
    let kept: Vec<usize> = envs
        .iter()
        .enumerate()
        .filter(|(_, env)| keep(env))
        .map(|(i, _)| i / ENV_BLOCK)
        .collect();
    let built = envs
        .chunks(ENV_BLOCK)
        .enumerate()
        .map(|(b, chunk)| -> Element<'a, Message> {
            if near.contains(&b) || kept.contains(&b) {
                column(chunk.iter().map(|env| environment_row(state, t, env))).into()
            } else {
                Space::new().height(chunk.len() as f32 * ROW_HEIGHT).into()
            }
        });
    scroll::vertical(t, column(built).padding([SPACE_XS, 0.0]))
        .id(ENV_LIST_ID)
        .on_scroll(|v| Message::Sidebar(SidebarMsg::EnvScrolled(v.absolute_offset().y)))
        .height(Length::Fill)
        .into()
}

/// The collection-variables entry: a single list row under its own
/// label, for the collection of the active tab (else the first).
/// Clicking it opens that collection's variables in the main area,
/// replacing the environment editor there; the row is highlighted
/// while it is the open one. With no collection yet, the hint that
/// used to sit under the inline editor stays.
fn collection_entry<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let saved_in = state
        .tabs
        .active_tab()
        .saved_as
        .as_ref()
        .map(|(collection_id, _)| collection_id.as_str());
    let collection = variables_editor_collection(&state.collections, saved_in);
    let label = container(
        text(t!("sidebar.environments.collection_title").to_string())
            .size(TEXT_CAPTION)
            .font(UI_FONT_MEDIUM)
            .color(t.text_muted),
    )
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_LG,
        ..Padding::ZERO
    });
    let section = match collection {
        None => column![
            label,
            container(
                text(t!("sidebar.environments.collection_create_hint").to_string())
                    .size(TEXT_SM)
                    .line_height(line(LINE_SM))
                    .color(t.text_muted),
            )
            .padding(Padding {
                left: SPACE_LG,
                right: SPACE_LG,
                ..Padding::ZERO
            }),
        ]
        .spacing(SPACE_XS),
        Some(collection) => {
            let open = state.sidebar.coll_editing.as_deref() == Some(collection.id.as_str());
            column![
                label,
                list_row(
                    t,
                    text(collection.name.as_str())
                        .size(TEXT_MD)
                        .font(if open { UI_FONT_MEDIUM } else { UI_FONT })
                        .color(t.text)
                        .width(Length::Fill)
                        .wrapping(iced_core::text::Wrapping::None)
                        .into(),
                    open,
                    Message::Sidebar(SidebarMsg::CollectionVariablesOpened(collection.id.clone(),)),
                ),
            ]
            .spacing(SPACE_XS)
        }
    };
    container(section)
        .padding([SPACE_MD, 0.0])
        .width(Length::Fill)
        .into()
}

fn header<'a>(t: &'static Tokens) -> Element<'a, Message> {
    let new = button_with_icon(
        t,
        icons::plus(),
        t!("sidebar.action.new").to_string(),
        Variant::Secondary,
        Size::Regular,
    )
    .on_press(Message::Sidebar(SidebarMsg::EnvironmentCreated));
    container(
        row![
            text(t!("sidebar.environments").to_string())
                .size(TEXT_LG)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            Space::new().width(Length::Fill),
            new,
        ]
        .align_y(Alignment::Center),
    )
    .height(TAB_STRIP_HEIGHT - HAIRLINE)
    .padding(Padding {
        left: SPACE_LG,
        right: SPACE_MD,
        ..Padding::ZERO
    })
    .align_y(Alignment::Center)
    .into()
}

/// A selectable list row: highlighted with the accent bar while it is
/// the one open in the main area. `content` leaves room at the right
/// for a hover action when the caller overlays one.
fn list_row<'a>(
    t: &'static Tokens,
    content: Element<'a, Message>,
    selected: bool,
    on_press: Message,
) -> Element<'a, Message> {
    let fill = selected.then_some(t.accent_soft);
    let inset = if selected {
        SPACE_LG - TAB_INDICATOR
    } else {
        SPACE_LG
    };
    let padded = container(content)
        .height(Length::Fill)
        .align_y(Alignment::Center)
        .padding(Padding {
            left: inset,
            right: ACTIONS,
            ..Padding::ZERO
        });
    let inner: Element<'a, Message> = if selected {
        row![accent_bar(t), padded].into()
    } else {
        padded.into()
    };
    iced::widget::button(inner)
        .on_press(on_press)
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .padding(0)
        .style(move |_, status| {
            use iced::widget::button::Status;
            let hovered = matches!(status, Status::Hovered | Status::Pressed);
            iced::widget::button::Style {
                background: fill.or(hovered.then_some(t.hover)).map(Background::Color),
                text_color: t.text,
                ..Default::default()
            }
        })
        .into()
}

fn environment_row<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    env: &'a AppEnvironment,
) -> Element<'a, Message> {
    if state
        .sidebar
        .renaming
        .as_ref()
        .is_some_and(|r| r.target.id() == env.id)
    {
        return rename_row(t, &env.name);
    }
    let selected = state.sidebar.env_editing.as_deref() == Some(env.id.as_str());
    let mut content = row![
        text(env.name.as_str())
            .size(TEXT_MD)
            .font(if env.is_active || selected {
                UI_FONT_MEDIUM
            } else {
                UI_FONT
            })
            .color(t.text)
            .width(Length::Fill)
            .wrapping(iced_core::text::Wrapping::None),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if env.is_active {
        content = content.push(badge(
            t!("sidebar.environments.active").to_string(),
            t.accent_text,
        ));
    }
    if is_global_environment(env) {
        // The fixed-id environment is the global scope: its variables
        // apply under every collection's and the active environment's.
        content = content.push(badge(
            t!("sidebar.environments.global").to_string(),
            t.text_muted,
        ));
    }
    if let Some(scope) = scope_label(state, env) {
        content = content.push(badge(scope, t.text_muted));
    }
    let base = list_row(
        t,
        content.into(),
        selected,
        Message::Sidebar(SidebarMsg::EnvironmentOpened(env.id.clone())),
    );
    let menu_open = state.sidebar.context_menu.as_deref() == Some(env.id.as_str());
    let more = icon_button_toggled(t, icons::more(), IconSize::Small, menu_open).on_press(
        Message::Sidebar(SidebarMsg::ContextMenuOpened(env.id.clone())),
    );
    let actions = container(more)
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .align_x(Alignment::End)
        .align_y(Alignment::Center)
        .padding(Padding {
            right: SPACE_XS,
            ..Padding::ZERO
        });
    // Right-click opens the same menu as the "…" button, as on the
    // collection rows; the row had no right-press handler at all, so
    // only the button worked. One shape in both states (popover with
    // the panel absent while closed), like the tree rows: swapping
    // hover for popover/stack when the menu opened threw away the
    // row button's press state.
    let base = mouse_area(base).on_right_press(Message::Sidebar(SidebarMsg::ContextMenuOpened(
        env.id.clone(),
    )));
    let panel =
        menu_open.then(|| menu::scrollable_panel(t, environment_menu(state, t, env), MENU_WIDTH));
    menu::popover(
        hover(base, actions),
        panel,
        Align::End,
        Message::Sidebar(SidebarMsg::ContextMenuClosed),
    )
}

fn badge<'a>(label: String, color: iced::Color) -> Element<'a, Message> {
    text(label)
        .size(TEXT_CAPTION)
        .font(UI_FONT_MEDIUM)
        .color(color)
        .wrapping(iced_core::text::Wrapping::None)
        .into()
}

/// The scope badge of a folder-owned environment: a Bruno workspace's
/// globals live at the workspace root, a collection's own environments
/// live in its folder and apply to that collection's requests (under
/// the explicitly active environment). `None` for a plain workspace
/// environment stored in the database.
pub(super) fn scope_label(state: &AppState, env: &AppEnvironment) -> Option<String> {
    let owner = state.folder_environments.get(&env.id)?;
    if owner == &state.workspace_dir {
        Some(t!("sidebar.environments.workspace_scope").to_string())
    } else {
        Some(
            state
                .collections
                .iter()
                .find(|c| state.folder_collections.get(&c.id) == Some(owner))
                .map_or_else(
                    || t!("sidebar.environments.collection_scope").to_string(),
                    |c| c.name.clone(),
                ),
        )
    }
}

fn environment_menu(
    state: &AppState,
    t: &'static Tokens,
    env: &AppEnvironment,
) -> Vec<Entry<'static, Message>> {
    let side = Message::Sidebar;
    let mut entries = Vec::new();
    if !env.is_active {
        entries.push(
            Item::new(
                t!("sidebar.environments.use_this").to_string(),
                side(SidebarMsg::EnvironmentSelected(env.id.clone())),
            )
            .icon(icons::check())
            .into(),
        );
    }
    entries.push(
        Item::new(
            t!("sidebar.action.rename").to_string(),
            side(SidebarMsg::RenameStarted(RenameTarget::Environment {
                id: env.id.clone(),
            })),
        )
        .icon(icons::edit())
        .into(),
    );
    entries.push(
        Item::new(
            "Duplicate",
            side(SidebarMsg::EnvironmentDuplicated(env.id.clone())),
        )
        .icon(icons::copy())
        .into(),
    );
    if state.environments.iter().any(|other| other.id != env.id) {
        entries.push(Entry::Separator);
        entries.push(
            Item::new(
                "Compare with…",
                side(SidebarMsg::EnvironmentComparePickerOpened(env.id.clone())),
            )
            .icon(icons::columns())
            .into(),
        );
    }
    entries.push(Entry::Separator);
    entries.push(
        Item::new(
            t!("sidebar.action.delete").to_string(),
            side(SidebarMsg::EnvironmentDeleted(env.id.clone())),
        )
        .icon(icons::trash())
        .styled(t.on_raised.status.error, UI_FONT)
        .into(),
    );
    entries
}

fn accent_bar<'a>(t: &'static Tokens) -> Element<'a, Message> {
    container(Space::new().width(TAB_INDICATOR).height(Length::Fill))
        .style(move |_| container::Style {
            background: Some(Background::Color(t.accent)),
            ..Default::default()
        })
        .into()
}

fn rename_row<'a>(t: &'static Tokens, name: &'a str) -> Element<'a, Message> {
    let name_placeholder = t!("sidebar.rename.placeholder").to_string();
    let input = text_input(&name_placeholder, name)
        .id(rename_input_id())
        .on_input(|name| Message::Sidebar(SidebarMsg::RenameEdited(name)))
        .on_submit(Message::Sidebar(SidebarMsg::RenameFinished))
        .size(TEXT_MD)
        .padding([2.0, SPACE_XS + 2.0])
        .style(move |_, status| field::field(t, status));
    container(input)
        .padding(Padding {
            left: SPACE_LG - SPACE_XS - 2.0,
            right: SPACE_MD,
            ..Padding::ZERO
        })
        .height(ROW_HEIGHT)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

fn empty_state<'a>(t: &'static Tokens) -> Element<'a, Message> {
    let create = button_with_icon(
        t,
        icons::plus(),
        t!("sidebar.environments.create").to_string(),
        Variant::Secondary,
        Size::Regular,
    )
    .on_press(Message::Sidebar(SidebarMsg::EnvironmentCreated));
    container(
        column![
            text(t!("sidebar.environments.empty_title").to_string())
                .size(TEXT_MD)
                .line_height(line(LINE_MD))
                .font(UI_FONT_MEDIUM)
                .color(t.text),
            text(t!("sidebar.environments.empty_body").to_string())
                .size(TEXT_SM)
                .line_height(line(LINE_SM))
                .color(t.text_muted),
            Space::new().height(SPACE_XS),
            create,
        ]
        .spacing(SPACE_XS),
    )
    .padding([SPACE_XL, SPACE_LG])
    .into()
}
