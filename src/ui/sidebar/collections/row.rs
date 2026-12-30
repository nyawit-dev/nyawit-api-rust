use std::ops::Range;
use std::sync::LazyLock;

use iced::widget::{Space, container, hover, row, text, text_input};
use iced::{Alignment, Background, Element, Length, Padding};

use crate::i18n::t;

use crate::app::tree::{DropZones, NodeKind, drop_zones};
use crate::domain::request::HttpMethod;
use crate::message::{Message, ScenarioMsg, SidebarMsg};
use crate::state::sidebar::{Rename, TreeDrag, rename_input_id};
use crate::ui::components::icon_button::{IconSize, icon_button, icon_button_toggled};
use crate::ui::components::menu::{self, Align};
use crate::ui::components::{button, field, progress, tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_SM, ICON_LG, ICON_SM, MONO, ROW_HEIGHT, SPACE_MD, SPACE_XS, TAB_INDICATOR,
    TEXT_CAPTION, TEXT_MD, Tokens,
};
use crate::ui::tree_label::{Face, Measured};

use super::cache::Line;
use super::drag_row::drag_row;
use super::menu::{refresh_message, row_menu};
use super::model::{Row, RowKind};

/// The chevron box in front of collection and folder names.
const DISCLOSURE: f32 = ICON_LG;
/// One level of nesting: children start under their parent's name.
const INDENT: f32 = DISCLOSURE + SPACE_XS;
/// Room kept free at the right for the "…" button.
const ACTIONS: f32 = CONTROL_SM + SPACE_XS;

/// Width of the method column: the widest method label plus a gap, on the
/// spacing grid, so "OPTIONS" never touches the name after it.
pub static METHOD_COLUMN: LazyLock<f32> = LazyLock::new(|| {
    let widest = HttpMethod::all()
        .iter()
        .map(|m| Measured::new(m.as_str(), TEXT_CAPTION, Face::Mono).width())
        .fold(0.0, f32::max);
    ((widest + SPACE_MD) / SPACE_XS).ceil() * SPACE_XS
});

/// What the rows of one frame share.
pub struct Context<'a> {
    pub t: &'static Tokens,
    /// The highlighted row's id: a request, or the open example's
    /// `example:<request>:<index>` row.
    pub selected: Option<String>,
    pub renaming: Option<&'a Rename>,
    pub menu: Option<&'a str>,
    pub drag: Option<Drag<'a>>,
    pub app_state: Option<&'a crate::app::AppState>,
}

/// An active drag: the dragged row and the rows nested under it.
pub struct Drag<'a> {
    pub state: &'a TreeDrag,
    pub kind: NodeKind,
    pub index: usize,
    pub subtree: Range<usize>,
}

impl<'a> Drag<'a> {
    pub fn find(drag: &'a TreeDrag, lines: &[Line]) -> Option<Self> {
        if !drag.active {
            return None;
        }
        let index = lines
            .iter()
            .position(|l| l.row.id == drag.item && l.row.node_kind().is_some())?;
        let depth = lines[index].row.depth;
        let end = lines[index + 1..]
            .iter()
            .position(|l| l.row.depth <= depth)
            .map_or(lines.len(), |n| index + 1 + n);
        Some(Drag {
            state: drag,
            kind: lines[index].row.node_kind()?,
            index,
            subtree: index + 1..end,
        })
    }
}

/// The row element for `line`, the `index`th visible row.
pub fn view(cx: &Context<'_>, index: usize, line: &Line) -> Element<'static, Message> {
    let row = &line.row;
    if let RowKind::Empty {
        parent_is_collection,
    } = row.kind
    {
        return empty_row(cx.t, row.id.clone(), row.depth, parent_is_collection);
    }
    // Scenario rows are not tree nodes: no drag, no rename, no "…"
    // menu. They open the scenario tab in the main area.
    match &row.kind {
        RowKind::ScenarioGroup {
            collection_id,
            count,
        } => return scenario_group_row(cx, line, collection_id, *count),
        RowKind::Scenario {
            collection_id,
            stem,
            error,
        } => return scenario_row(cx, line, collection_id, stem, error.as_deref()),
        RowKind::ScenarioEmpty { collection_id } => {
            let open = scenario_open(cx, collection_id);
            return scenario_empty_row(cx.t, collection_id, row.depth, open);
        }
        _ => {}
    }
    if cx.renaming.is_some_and(|r| r.target.id() == row.id) {
        return rename_row(cx, row);
    }
    let menu_open = cx.menu == Some(row.id.as_str());
    let panel = menu_open.then(|| {
        let location = match &row.kind {
            RowKind::Collection { .. } => Some("collection.context"),
            RowKind::Folder { .. } => Some("folder.context"),
            RowKind::Request { .. } => Some("request.context"),
            _ => None,
        };
        let contributed = match (cx.app_state, location) {
            (Some(state), Some(loc)) => crate::app::update::palette::menu_contributions(state, loc),
            _ => Vec::new(),
        };
        row_menu(cx.t, row, &contributed)
    });
    let selected = cx.selected.as_deref() == Some(row.id.as_str())
        && matches!(
            row.kind,
            RowKind::Request { .. } | RowKind::Example { .. } | RowKind::File { .. }
        );
    let base = draggable(cx, index, line, selected);
    let actions = actions_button(cx.t, row, menu_open);
    // One shape in every state — selected, menu open, dragging, or
    // plain. iced diffs by widget type per slot, so swapping
    // hover/stack/popover as the selection moved threw away the
    // DragRow's press state: a release could vanish and the click
    // never reach the handler (the "closed tab won't reopen" bug).
    // The actions show on hover, as in Bruno; the popover panel is
    // simply absent while no menu is open.
    menu::popover(
        hover(base, actions),
        panel,
        Align::End,
        Message::Sidebar(SidebarMsg::ContextMenuClosed),
    )
}

fn draggable(
    cx: &Context<'_>,
    index: usize,
    line: &Line,
    selected: bool,
) -> Element<'static, Message> {
    let t = cx.t;
    let row = &line.row;
    let id = row.id.clone();
    let row_kind = row.node_kind();
    let open = row.is_open();
    let dragged = cx.drag.as_ref().is_some_and(|d| d.index == index);
    let fill = if selected {
        Some(t.accent_soft)
    } else if dragged {
        Some(t.hover)
    } else {
        None
    };
    // A request with examples keeps its method and name where they
    // were: the chevron takes the indent gutter in front of them.
    let indent = SPACE_MD + row.depth as f32 * INDENT - chevron_gutter(row);
    let padded = |indent: f32| {
        container(body(t, line))
            .height(Length::Fill)
            .align_y(Alignment::Center)
            .padding(Padding {
                left: indent,
                right: actions_width(row),
                ..Padding::ZERO
            })
    };
    // The selection bar is always in the tree (transparent when not
    // selected) so selecting a row never changes the widget shape.
    let bar = container(Space::new().width(TAB_INDICATOR).height(Length::Fill)).style(move |_| {
        container::Style {
            background: selected.then_some(Background::Color(t.accent)),
            ..Default::default()
        }
    });
    let inner: Element<'static, Message> = row![bar, padded(indent - TAB_INDICATOR)].into();
    let content = container(inner)
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .style(move |_| container::Style {
            background: fill.map(Background::Color),
            ..Default::default()
        });

    let mut gesture = drag_row(content)
        .on_press(
            Message::Sidebar(SidebarMsg::ItemPressed(id.clone())),
            Message::Sidebar(SidebarMsg::ItemDragEnd),
        )
        .on_drag_start(Message::Sidebar(SidebarMsg::ItemDragStarted(id.clone())))
        .on_right_press(Message::Sidebar(SidebarMsg::ContextMenuOpened(id.clone())))
        .hover_background((!selected).then_some(t.hover), 0.0)
        .indicator_colors(t.accent, t.accent_soft);
    if let (Some(drag), Some(row_kind)) = (&cx.drag, row_kind) {
        gesture = gesture.dragging(true).indicator(
            drag.state
                .target
                .as_ref()
                .filter(|d| d.id == id)
                .map(|d| d.position),
        );
        if let Some((zones, after_allowed)) = drop_slots(drag, index, row_kind, open) {
            let hover_id = id.clone();
            gesture = gesture.drop_target(
                zones,
                after_allowed,
                move |position| {
                    Message::Sidebar(SidebarMsg::ItemDragHover {
                        id: hover_id.clone(),
                        position,
                    })
                },
                Message::Sidebar(SidebarMsg::ItemDragLeave(id)),
            );
        }
    }
    gesture.into()
}

/// The drop zones the row at `index` offers the active drag, and whether
/// "after" is among them.
fn drop_slots(
    drag: &Drag<'_>,
    index: usize,
    target: NodeKind,
    open: bool,
) -> Option<(DropZones, bool)> {
    let zones = drop_zones(
        drag.kind,
        target,
        index == drag.index,
        drag.subtree.contains(&index),
    );
    (zones != DropZones::default()).then_some((zones, !open))
}

/// The label face: collections and the Scenarios heading stand out
/// in medium weight.
pub fn face(row: &Row) -> Face {
    if matches!(
        row.kind,
        RowKind::Collection { .. } | RowKind::ScenarioGroup { .. }
    ) {
        Face::Medium
    } else {
        Face::Regular
    }
}

/// Room for the label of `row` in a tree `width` px wide.
pub fn label_budget(row: &Row, width: f32) -> f32 {
    width - SPACE_MD - row.depth as f32 * INDENT + chevron_gutter(row)
        - lead_width(row)
        - actions_width(row)
}

/// The gutter a request's examples chevron sits in, borrowed from the
/// row's indent so the method column never moves.
fn chevron_gutter(row: &Row) -> f32 {
    match row.kind {
        RowKind::Request {
            examples_expanded: Some(_),
            ..
        } => DISCLOSURE,
        _ => 0.0,
    }
}

/// Room kept free at the right for the row's buttons.
fn actions_width(row: &Row) -> f32 {
    let (git, bru) = match row.kind {
        RowKind::Collection {
            git_connected,
            legacy_bru,
            ..
        } => (git_connected, legacy_bru),
        _ => (false, false),
    };
    let base = match row.kind {
        RowKind::Collection {
            refreshable: true, ..
        } => ACTIONS + CONTROL_SM,
        // Scenario rows carry no "…" button; the group's room is its
        // "+" button, a scenario's label runs to the edge.
        RowKind::Scenario { .. } | RowKind::ScenarioEmpty { .. } => 0.0,
        _ => ACTIONS,
    };
    let base = if git { base + ICON_SM + SPACE_XS } else { base };
    if bru { base + 48.0 } else { base }
}

/// Width reserved for the VS Code-style folder icon next to the chevron.
const FOLDER_ICON_BOX: f32 = ICON_SM + SPACE_XS;

fn lead_width(row: &Row) -> f32 {
    match row.kind {
        RowKind::Request { .. } => *METHOD_COLUMN + chevron_gutter(row),
        // Collections and folders show a disclosure chevron plus a
        // name-detected folder icon (VS Code style). The Scenarios
        // heading mirrors them: chevron plus its play mark.
        RowKind::Collection { .. } | RowKind::Folder { .. } | RowKind::ScenarioGroup { .. } => {
            INDENT + FOLDER_ICON_BOX
        }
        // Bruno's example name follows its icon closely; a scenario's
        // name follows its play mark the same way.
        RowKind::Example { .. } | RowKind::File { .. } | RowKind::Scenario { .. } => {
            DISCLOSURE + SPACE_MD
        }
        RowKind::Empty { .. } | RowKind::ScenarioEmpty { .. } => INDENT,
    }
}

fn body(t: &'static Tokens, line: &Line) -> Element<'static, Message> {
    let lead: Element<'static, Message> = match &line.row.kind {
        RowKind::Request {
            method,
            examples_expanded,
            ..
        } => {
            let method = text(method.as_str().to_owned())
                .size(TEXT_CAPTION)
                .font(MONO)
                .color(t.method_color(method.as_str()))
                .width(*METHOD_COLUMN);
            match examples_expanded {
                Some(expanded) => row![examples_chevron(t, line.row.id.clone(), *expanded), method]
                    .align_y(Alignment::Center)
                    .into(),
                None => method.into(),
            }
        }
        RowKind::Collection { expanded, .. }
        | RowKind::Folder {
            expanded,
            loading: false,
            ..
        } => {
            let chevron = if *expanded {
                icons::chevron_down()
            } else {
                icons::chevron_right()
            };
            let folder_icon = icons::folder_for_name(&line.row.name, *expanded);
            row![
                crate::ui::components::animated_icon_row(
                    container(chevron.size(ICON_SM).color(t.text_muted))
                        .center_x(DISCLOSURE)
                        .center_y(DISCLOSURE),
                    140.0,
                ),
                container(folder_icon.size(ICON_SM).color(t.text_muted))
                    .width(FOLDER_ICON_BOX)
                    .align_x(Alignment::Center),
                Space::new().width(INDENT - DISCLOSURE),
            ]
            .align_y(Alignment::Center)
            .into()
        }
        // A folder still reading its level: the spinner takes the
        // chevron's exact box, so nothing in the row moves when it
        // appears or when the children land.
        RowKind::Folder { loading: true, .. } => row![
            container(progress::spinner(t))
                .width(DISCLOSURE)
                .height(DISCLOSURE)
                .padding(2.0),
            container(
                icons::folder_for_name(&line.row.name, true)
                    .size(ICON_SM)
                    .color(t.text_muted),
            )
            .width(FOLDER_ICON_BOX)
            .align_x(Alignment::Center),
            Space::new().width(INDENT - DISCLOSURE),
        ]
        .align_y(Alignment::Center)
        .into(),
        // Bruno leads an example row with its document icon, not the
        // saved status; the name starts where a request's name does.
        RowKind::Example { .. } => crate::ui::components::animated_icon_row(
            container(icons::example().size(ICON_SM).color(t.text_muted))
                .width(DISCLOSURE + SPACE_MD),
            140.0,
        ),
        RowKind::File { kind, .. } => {
            let (icon, color) = match kind {
                nyawit_store::collection_folder::CollectionFileKind::App => {
                    (icons::example(), t.text_muted)
                }
                nyawit_store::collection_folder::CollectionFileKind::Js => {
                    (icons::code(), t.status.warning)
                }
            };
            crate::ui::components::animated_icon_row(
                container(icon.size(ICON_SM).color(color)).width(DISCLOSURE + SPACE_MD),
                140.0,
            )
        }
        RowKind::Empty { .. } => Space::new().into(),
        // Scenario rows render through their own row views, never
        // through this body; the arms keep the match exhaustive.
        RowKind::ScenarioGroup { .. }
        | RowKind::Scenario { .. }
        | RowKind::ScenarioEmpty { .. } => Space::new().into(),
    };
    let label_color = match &line.row.kind {
        RowKind::File {
            kind: nyawit_store::collection_folder::CollectionFileKind::Js,
            ..
        } => t.status.warning,
        _ => t.text,
    };
    let label = line.label.view(line.fitted.as_deref(), label_color, t);
    // Bruno: a Git icon and/or `.bru` migration badge directly on the
    // collection row so the user sees legacy format status at a glance
    // and can click to open the full migration detail dialog.
    if let RowKind::Collection {
        git_connected,
        legacy_bru,
        ..
    } = line.row.kind
        && (git_connected || legacy_bru)
    {
        let label_width = line.fitted.as_deref().map_or_else(
            || line.label.width(),
            |f| Measured::new(f, TEXT_MD, Face::Medium).width(),
        );
        let mut r = row![lead, container(label).width(label_width)].align_y(Alignment::Center);
        if legacy_bru {
            let col_id = line.row.id.clone();
            let badge = iced::widget::button(
                text(".bru")
                    .size(TEXT_CAPTION - 1.0)
                    .font(MONO)
                    .color(t.status.warning),
            )
            // A generous hit area: the badge is the migration entry
            // point, and at [1, 5] padding a click a few px off the
            // text landed on the label and only collapsed the row.
            .padding([3.0, 7.0])
            .style(move |_, status| {
                let hovered = matches!(
                    status,
                    iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed
                );
                iced::widget::button::Style {
                    background: Some(Background::Color(iced::Color {
                        a: if hovered { 0.24 } else { 0.14 },
                        ..t.status.warning
                    })),
                    text_color: t.status.warning,
                    border: iced::Border {
                        color: iced::Color {
                            a: 0.45,
                            ..t.status.warning
                        },
                        width: 1.0,
                        radius: 999.0.into(),
                    },
                    ..Default::default()
                }
            })
            .on_press(Message::Workspace(
                crate::message::WorkspaceMsg::BruMigrationDetailOpened(col_id),
            ));
            r = r.push(Space::new().width(SPACE_XS)).push(tooltip(
                t,
                badge,
                "Legacy .bru collection — click for migration details",
                None,
            ));
        }
        if git_connected {
            r = r.push(Space::new().width(SPACE_XS)).push(tooltip(
                t,
                icons::git_branch().size(ICON_SM).color(t.text_muted),
                "Connected to Git (this collection's own repository)",
                None,
            ));
        }
        return r.into();
    }
    row![lead, label].align_y(Alignment::Center).into()
}

/// The chevron that shows or hides a request's saved examples. Its
/// press is captured by the button, so the row's own click (open the
/// request) never sees it.
fn examples_chevron(
    t: &'static Tokens,
    request_id: String,
    expanded: bool,
) -> Element<'static, Message> {
    let chevron = if expanded {
        icons::chevron_down()
    } else {
        icons::chevron_right()
    };
    // Full-size glyph in the text color on a bordered chip, so the
    // examples disclosure reads at a glance instead of vanishing
    // into the row; the box (and so the method column) is unchanged.
    // A plain `hover` fill was not enough: on a selected row
    // (`accent_soft`) and on the canvas alike it sat within a shade
    // of the row behind it, so the chevron still read as absent.
    let chip = iced::widget::button(crate::ui::components::animated_icon(
        container(chevron.size(ICON_LG).color(t.text))
            .center_x(DISCLOSURE)
            .center_y(DISCLOSURE),
    ))
    .on_press(Message::Sidebar(SidebarMsg::ExamplesToggled(request_id)))
    .padding(0)
    .width(DISCLOSURE)
    .height(DISCLOSURE)
    .style(move |_, status| examples_chevron_style(t, status));
    tooltip(
        t,
        chip,
        if expanded {
            "Hide examples"
        } else {
            "Show examples"
        },
        None,
    )
}

/// The examples chevron's chip: a `surface` fill with a
/// `border_strong` outline at rest, so it separates from both the
/// canvas and a selected row's `accent_soft`; hover deepens it.
fn examples_chevron_style(
    t: &Tokens,
    status: iced::widget::button::Status,
) -> iced::widget::button::Style {
    use iced::widget::button::Status;
    let hovered = matches!(status, Status::Hovered | Status::Pressed);
    iced::widget::button::Style {
        background: Some(Background::Color(if hovered {
            t.surface_hover
        } else {
            t.surface
        })),
        text_color: t.text,
        border: iced::Border {
            color: t.border_strong,
            width: 1.0,
            radius: 4.0.into(),
        },
        ..Default::default()
    }
}

/// The "…" menu button, after a Refresh button on collections imported
/// from a URL.
fn actions_button(t: &'static Tokens, item: &Row, open: bool) -> Element<'static, Message> {
    let more = icon_button_toggled(t, icons::more(), IconSize::Small, open).on_press(
        Message::Sidebar(SidebarMsg::ContextMenuOpened(item.id.clone())),
    );
    let mut buttons = row![].align_y(Alignment::Center);
    if let RowKind::Collection {
        refreshable: true, ..
    } = item.kind
    {
        let refresh = icon_button(t, icons::refresh(), IconSize::Small)
            .on_press(refresh_message(item.id.clone()));
        buttons = buttons.push(tooltip(
            t,
            refresh,
            t!("sidebar.action.refresh_from_source").to_string(),
            None,
        ));
    }
    container(buttons.push(more))
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .align_x(Alignment::End)
        .align_y(Alignment::Center)
        .padding(Padding {
            right: SPACE_XS,
            ..Padding::ZERO
        })
        .into()
}

fn rename_row(cx: &Context<'_>, row: &Row) -> Element<'static, Message> {
    let t = cx.t;
    let indent = SPACE_MD + row.depth as f32 * INDENT;
    let name_placeholder = t!("sidebar.rename.placeholder").to_string();
    let input = text_input(&name_placeholder, &row.name)
        .id(rename_input_id())
        .on_input(|name| Message::Sidebar(SidebarMsg::RenameEdited(name)))
        .on_submit(Message::Sidebar(SidebarMsg::RenameFinished))
        .size(TEXT_MD)
        .padding([2.0, SPACE_XS + 2.0])
        .style(move |_, status| field::field(t, status));
    container(input)
        .padding(Padding {
            left: indent,
            right: SPACE_MD,
            ..Padding::ZERO
        })
        .height(ROW_HEIGHT)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

/// The child row of an open collection or folder that has none: an action
/// rather than a dead "empty" label.
fn empty_row(
    t: &'static Tokens,
    parent_id: String,
    depth: usize,
    parent_is_collection: bool,
) -> Element<'static, Message> {
    let content = row![
        icons::plus().size(ICON_SM),
        text(t!("sidebar.collections.add_request").to_string()).size(TEXT_MD),
    ]
    .spacing(SPACE_XS + 2.0)
    .align_y(Alignment::Center);
    let add = iced::widget::button(content)
        .on_press(Message::Sidebar(SidebarMsg::NewRequestIn {
            parent_id,
            parent_is_collection,
        }))
        .padding([0.0, SPACE_XS])
        .height(CONTROL_SM)
        .style(move |_, status| button::style(t, button::Variant::Ghost, status));
    container(add)
        .padding(Padding {
            left: SPACE_MD + depth as f32 * INDENT - SPACE_XS,
            ..Padding::ZERO
        })
        .height(ROW_HEIGHT)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

/// Whether the scenario tab is open on this collection. The tree
/// reads the same state the tab renders from, so the highlight and
/// the click messages below never disagree with the main area.
fn scenario_open(cx: &Context<'_>, collection_id: &str) -> bool {
    cx.app_state
        .and_then(|state| state.scenario_dialog.as_ref())
        .is_some_and(|dialog| dialog.collection_id == collection_id)
}

/// The "+" action (and the empty row's): with the tab already open on
/// this collection it creates an empty scenario; otherwise it opens
/// the tab, whose empty state offers the example or a blank
/// scenario — creating is never guessed from the tree.
fn new_scenario_message(open: bool, collection_id: &str) -> Message {
    if open {
        Message::Scenario(ScenarioMsg::EmptyCreated)
    } else {
        Message::Scenario(ScenarioMsg::Opened(collection_id.to_owned()))
    }
}

/// The Scenarios heading: chevron, play mark, name, count, and the
/// always-visible "+" for a new scenario. Clicking the heading opens
/// the scenario tab; while it is open on this collection the heading
/// is inert (re-opening would reset the draft and any run).
fn scenario_group_row(
    cx: &Context<'_>,
    line: &Line,
    collection_id: &str,
    count: usize,
) -> Element<'static, Message> {
    let t = cx.t;
    let open = scenario_open(cx, collection_id);
    let indent = SPACE_MD + line.row.depth as f32 * INDENT;
    let lead = row![
        container(icons::chevron_down().size(ICON_SM).color(t.text_muted))
            .center_x(DISCLOSURE)
            .center_y(DISCLOSURE),
        container(icons::play().size(ICON_SM).color(t.text_muted))
            .width(FOLDER_ICON_BOX)
            .align_x(Alignment::Center),
        Space::new().width(INDENT - DISCLOSURE),
    ]
    .align_y(Alignment::Center);
    let mut content =
        row![lead, line.label.view(line.fitted.as_deref(), t.text, t)].align_y(Alignment::Center);
    if count > 0 {
        content = content.push(Space::new().width(SPACE_MD)).push(
            text(count.to_string())
                .size(TEXT_CAPTION)
                .color(t.text_muted),
        );
    }
    let heading = iced::widget::button(
        container(content)
            .height(Length::Fill)
            .align_y(Alignment::Center)
            .padding(Padding {
                left: indent,
                ..Padding::ZERO
            }),
    )
    .on_press_maybe(
        (!open).then(|| Message::Scenario(ScenarioMsg::Opened(collection_id.to_owned()))),
    )
    .width(Length::Fill)
    .height(ROW_HEIGHT)
    .padding(0)
    .style(move |_, status| {
        use iced::widget::button::Status;
        // Disabled here means "already open", not unavailable: keep
        // the resting look, with the open tab's soft fill.
        let hovered = matches!(status, Status::Hovered | Status::Pressed);
        iced::widget::button::Style {
            background: if open {
                Some(Background::Color(t.accent_soft))
            } else if hovered {
                Some(Background::Color(t.hover))
            } else {
                None
            },
            text_color: t.text,
            ..Default::default()
        }
    });
    let add = tooltip(
        t,
        icon_button(t, icons::plus(), IconSize::Small)
            .on_press(new_scenario_message(open, collection_id)),
        t!("scenario.create").to_string(),
        None,
    );
    container(row![heading, add].align_y(Alignment::Center))
        .height(ROW_HEIGHT)
        .padding(Padding {
            right: SPACE_XS,
            ..Padding::ZERO
        })
        .into()
}

/// One scenario: click opens the scenario tab on it. A click is two
/// messages in order — press opens the tab (`Opened`, which lands on
/// the first scenario), release selects the clicked one — because a
/// single message cannot carry both. With the tab already open on
/// this collection both are `Selected`: re-opening would reset the
/// draft and any run in flight.
fn scenario_row(
    cx: &Context<'_>,
    line: &Line,
    collection_id: &str,
    stem: &str,
    error: Option<&str>,
) -> Element<'static, Message> {
    let t = cx.t;
    let open = scenario_open(cx, collection_id);
    let selected = open
        && cx
            .app_state
            .and_then(|state| state.scenario_dialog.as_ref())
            .is_some_and(|dialog| dialog.selected.as_deref() == Some(stem));
    let indent = SPACE_MD + line.row.depth as f32 * INDENT;
    let (icon, color) = if error.is_some() {
        (icons::alert_triangle(), t.status.warning)
    } else {
        (icons::play(), t.text_muted)
    };
    let lead = container(icon.size(ICON_SM).color(color)).width(DISCLOSURE + SPACE_MD);
    let label_color = if error.is_some() {
        t.status.warning
    } else {
        t.text
    };
    let body = container(
        row![
            lead,
            line.label.view(line.fitted.as_deref(), label_color, t)
        ]
        .align_y(Alignment::Center),
    )
    .height(Length::Fill)
    .align_y(Alignment::Center)
    .padding(Padding {
        left: indent - TAB_INDICATOR,
        right: SPACE_MD,
        ..Padding::ZERO
    });
    // The selection bar is always in the tree, as on request rows,
    // so selecting a scenario never changes the widget shape.
    let bar = container(Space::new().width(TAB_INDICATOR).height(Length::Fill)).style(move |_| {
        container::Style {
            background: selected.then_some(Background::Color(t.accent)),
            ..Default::default()
        }
    });
    let content = container(row![bar, body])
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .style(move |_| container::Style {
            background: selected.then_some(Background::Color(t.accent_soft)),
            ..Default::default()
        });
    let press = if open {
        Message::Scenario(ScenarioMsg::Selected(stem.to_owned()))
    } else {
        Message::Scenario(ScenarioMsg::Opened(collection_id.to_owned()))
    };
    let gesture = drag_row(content)
        .on_press(
            press,
            Message::Scenario(ScenarioMsg::Selected(stem.to_owned())),
        )
        .hover_background((!selected).then_some(t.hover), 0.0)
        .indicator_colors(t.accent, t.accent_soft);
    match error {
        Some(why) => tooltip(t, gesture, why.to_owned(), None),
        None => gesture.into(),
    }
}

/// The guiding row under an empty Scenarios group: one click into
/// creating the first scenario, never a dead "none yet" label.
fn scenario_empty_row(
    t: &'static Tokens,
    collection_id: &str,
    depth: usize,
    open: bool,
) -> Element<'static, Message> {
    let content = row![
        icons::plus().size(ICON_SM),
        text(t!("scenario.create").to_string()).size(TEXT_MD),
    ]
    .spacing(SPACE_XS + 2.0)
    .align_y(Alignment::Center);
    let add = iced::widget::button(content)
        .on_press(new_scenario_message(open, collection_id))
        .padding([0.0, SPACE_XS])
        .height(CONTROL_SM)
        .style(move |_, status| button::style(t, button::Variant::Ghost, status));
    container(add)
        .padding(Padding {
            left: SPACE_MD + depth as f32 * INDENT - SPACE_XS,
            ..Padding::ZERO
        })
        .height(ROW_HEIGHT)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_method_column_leaves_a_gap_after_the_longest_method() {
        for method in HttpMethod::all() {
            let label = Measured::new(method.as_str(), TEXT_CAPTION, Face::Mono).width();
            assert!(
                *METHOD_COLUMN - label >= SPACE_MD,
                "{} leaves {:.1}px",
                method.as_str(),
                *METHOD_COLUMN - label
            );
        }
        assert_eq!(*METHOD_COLUMN % SPACE_XS, 0.0, "on the spacing grid");
    }

    use crate::ui::theme::Tokens;
    use iced::Background;

    #[test]
    fn the_examples_chevron_chip_separates_from_the_row_at_rest() {
        for idx in 0..8 {
            let t = Tokens::for_theme(idx);
            let style = examples_chevron_style(t, iced::widget::button::Status::Active);
            assert_eq!(
                style.background,
                Some(Background::Color(t.surface)),
                "theme {idx}: chip fill is the surface color, not a faint hover tint"
            );
            assert_eq!(style.border.width, 1.0, "theme {idx}: chip is outlined");
            assert_eq!(style.border.color, t.border_strong, "theme {idx}");
            assert_eq!(style.text_color, t.text, "theme {idx}");
        }
    }

    /// Clicking the `.bru` badge opens the migration detail (the
    /// same message as the context menu's Migration item) and does
    /// not also press/collapse the row.
    #[test]
    fn clicking_the_bru_badge_opens_migration_detail_without_pressing_the_row() {
        use iced::advanced::renderer::{Headless, Style};
        use iced::{Pixels, Point, Size, mouse};
        use iced_runtime::user_interface::{Cache, UserInterface};

        let t = Tokens::for_theme(0);
        let line = Line {
            row: Row {
                id: "legacy".to_owned(),
                name: "Legacy API".to_owned(),
                depth: 0,
                kind: RowKind::Collection {
                    expanded: true,
                    refreshable: false,
                    git_connected: false,
                    legacy_bru: true,
                },
            },
            label: Measured::new("Legacy API", TEXT_MD, Face::Medium),
            fitted: None,
        };
        let cx = Context {
            t,
            selected: None,
            renaming: None,
            menu: None,
            drag: None,
            app_state: None,
        };
        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::ui::theme::UI_FONT,
            Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("software renderer");
        let theme = crate::ui::theme::Palette::iced_theme_for(0);
        let style = Style { text_color: t.text };
        let size = Size::new(280.0, ROW_HEIGHT);
        // Scan across the row: exactly the badge's span must publish
        // the migration detail, and no click there may press the row.
        let mut badge_clicks = 0;
        for x in (60..220).step_by(4) {
            let cursor = mouse::Cursor::Available(Point::new(x as f32, ROW_HEIGHT / 2.0));
            let mut messages: Vec<Message> = Vec::new();
            {
                let mut ui = UserInterface::build(
                    view(&cx, 0, &line),
                    size,
                    Cache::default(),
                    &mut renderer,
                );
                let events = [
                    iced::Event::Mouse(mouse::Event::CursorMoved {
                        position: Point::new(x as f32, ROW_HEIGHT / 2.0),
                    }),
                    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ];
                let _ = ui.update(
                    &events,
                    cursor,
                    &mut renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut messages,
                );
                ui.draw(&mut renderer, &theme, &style, cursor);
            }
            let opens_detail = messages.iter().any(|message| {
                matches!(
                    message,
                    Message::Workspace(crate::message::WorkspaceMsg::BruMigrationDetailOpened(id))
                        if id == "legacy"
                )
            });
            if opens_detail {
                badge_clicks += 1;
                assert!(
                    !messages.iter().any(|message| matches!(
                        message,
                        Message::Sidebar(SidebarMsg::ItemPressed(_))
                    )),
                    "badge click at x={x} must not press/collapse the row: {messages:?}"
                );
            }
        }
        assert!(
            badge_clicks >= 5,
            "the badge hit area should span several scan points, got {badge_clicks}"
        );
    }
}
