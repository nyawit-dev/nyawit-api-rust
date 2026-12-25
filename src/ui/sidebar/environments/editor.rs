//! The main-area variables editor: Bruno's right-hand side of the
//! Environments split. It replaces the Get-started card / request view
//! while the Environments panel is open with a selection (see
//! `SidebarState::shows_environment_editor`); the sidebar list only
//! picks what is managed here. One editor at a time — an environment's
//! variables, or the collection variables entry's — as a full-width
//! Variable/Value table whose edits save per keystroke, exactly as the
//! old inline sidebar editor wrote them.

use iced::widget::{Space, column, container, hover, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::i18n::t;

use super::{badge, scope_label};
use crate::app::AppState;
use crate::domain::environment::is_global_environment;
use crate::message::{Message, SidebarMsg};
use crate::state::sidebar::{VarRow, shadowed};
use crate::ui::components::button::{self, Size, Variant, button_with_icon};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{field, hairline, scroll, tooltip, vhairline};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_SM, HAIRLINE, ICON_SM, LINE_LG, LINE_MD, MONO, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_XL,
    SPACE_XS, TABLE_ROW_HEIGHT, TEXT_CAPTION, TEXT_MD, TEXT_SM, TEXT_XL, Tokens, UI_FONT,
    UI_FONT_MEDIUM, line,
};

/// Width of the table's remove-button column.
const ACTIONS: f32 = CONTROL_SM + SPACE_MD;
/// Rows built per chunk when virtualizing large variable / compare tables.
const TABLE_BLOCK: usize = 16;
const TABLE_OVERSCAN: f32 = 8.0;
const TABLE_ROW_STRIDE: f32 = TABLE_ROW_HEIGHT + HAIRLINE;
/// Shares of a variable row: name, value, description.
const KEY_PORTION: u16 = 2;
const VALUE_PORTION: u16 = 3;
const DESCRIPTION_PORTION: u16 = 3;
/// The table stops growing here; past it the columns would be mostly
/// empty on a wide window.
const MAX_WIDTH: f32 = 1100.0;

/// Whose variables the table edits, carrying the id every row message
/// names. The two kinds differ only in where a keystroke lands.
#[derive(Clone)]
enum Owner {
    Environment(String),
    Collection(String),
}

impl Owner {
    fn added(&self) -> Message {
        Message::Sidebar(match self {
            Owner::Environment(id) => SidebarMsg::EnvironmentVarAdded(id.clone()),
            Owner::Collection(id) => SidebarMsg::CollectionVarAdded(id.clone()),
        })
    }

    fn key_changed(&self, row: &str, key: String) -> Message {
        Message::Sidebar(match self {
            Owner::Environment(id) => {
                SidebarMsg::EnvironmentVarKeyChanged(id.clone(), row.to_owned(), key)
            }
            Owner::Collection(id) => {
                SidebarMsg::CollectionVarKeyChanged(id.clone(), row.to_owned(), key)
            }
        })
    }

    fn value_changed(&self, row: &str, value: String) -> Message {
        Message::Sidebar(match self {
            Owner::Environment(id) => {
                SidebarMsg::EnvironmentVarValueChanged(id.clone(), row.to_owned(), value)
            }
            Owner::Collection(id) => {
                SidebarMsg::CollectionVarValueChanged(id.clone(), row.to_owned(), value)
            }
        })
    }

    fn description_changed(&self, row: &str, description: String) -> Message {
        Message::Sidebar(match self {
            Owner::Environment(id) => SidebarMsg::EnvironmentVarDescriptionChanged(
                id.clone(),
                row.to_owned(),
                description,
            ),
            Owner::Collection(id) => {
                SidebarMsg::CollectionVarDescriptionChanged(id.clone(), row.to_owned(), description)
            }
        })
    }

    fn removed(&self, row: &str) -> Message {
        Message::Sidebar(match self {
            Owner::Environment(id) => SidebarMsg::EnvironmentVarRemoved(id.clone(), row.to_owned()),
            Owner::Collection(id) => SidebarMsg::CollectionVarRemoved(id.clone(), row.to_owned()),
        })
    }
}

pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    if let Some(collection) = state
        .sidebar
        .coll_editing
        .as_ref()
        .and_then(|id| state.collections.iter().find(|c| &c.id == id))
    {
        return page(
            t,
            t!("sidebar.environments.collection_title").to_string(),
            vec![badge(collection.name.clone(), t.text_muted)],
            t!("sidebar.environments.collection_hint").to_string(),
            None,
            table(
                t,
                &Owner::Collection(collection.id.clone()),
                &state.sidebar.coll_edit_rows,
                &[],
                state.sidebar.env_editor_scroll,
                t!("sidebar.environments.no_variables_yet").to_string(),
            ),
        );
    }
    if let Some(env) = state
        .sidebar
        .env_editing
        .as_ref()
        .and_then(|id| state.environments.iter().find(|e| &e.id == id))
    {
        let mut badges = Vec::new();
        if env.is_active {
            badges.push(badge(
                t!("sidebar.environments.active").to_string(),
                t.accent_text,
            ));
        }
        if is_global_environment(env) {
            badges.push(badge(
                t!("sidebar.environments.global").to_string(),
                t.text_muted,
            ));
        }
        if let Some(scope) = scope_label(state, env) {
            badges.push(badge(scope, t.text_muted));
        }
        // Values Bruno marked secret stay masked here; the metadata
        // already rode along on import, the old inline editor just
        // never showed it.
        let secrets: Vec<&str> = env
            .var_meta
            .iter()
            .filter(|(_, meta)| meta.secret)
            .map(|(name, _)| name.as_str())
            .collect();
        if let Some(other) = state
            .sidebar
            .env_compare
            .as_ref()
            .and_then(|id| state.environments.iter().find(|e| &e.id == id))
            .filter(|other| other.id != env.id)
        {
            let close = button_with_icon(
                t,
                icons::close(),
                "Close comparison",
                Variant::Secondary,
                Size::Regular,
            )
            .on_press(Message::Sidebar(SidebarMsg::EnvironmentCompareClosed))
            .into();
            return page(
                t,
                format!("{} vs {}", env.name, other.name),
                badges,
                "Only in one side, different, and matching variables. \
                 Secret values stay masked."
                    .to_owned(),
                Some(close),
                compare_table(
                    t,
                    env,
                    other,
                    state.sidebar.env_compare_filter,
                    state.sidebar.env_compare_scroll,
                ),
            );
        }
        let use_this = (!env.is_active).then(|| {
            button_with_icon(
                t,
                icons::check(),
                t!("sidebar.environments.use_this").to_string(),
                Variant::Secondary,
                Size::Regular,
            )
            .on_press(Message::Sidebar(SidebarMsg::EnvironmentSelected(
                env.id.clone(),
            )))
            .into()
        });
        return page(
            t,
            env.name.clone(),
            badges,
            t!("sidebar.environments.editor_hint").to_string(),
            use_this,
            table(
                t,
                &Owner::Environment(env.id.clone()),
                &state.sidebar.env_edit_rows,
                &secrets,
                state.sidebar.env_editor_scroll,
                t!("sidebar.environments.editor_empty").to_string(),
            ),
        );
    }
    placeholder(state, t)
}

/// The comparison grid: Variable | first | second | standing + copy actions,
/// with filter chips and a summary line. Matching rows are muted; differences lead.
fn compare_table<'a>(
    t: &'static Tokens,
    first: &'a crate::domain::environment::AppEnvironment,
    second: &'a crate::domain::environment::AppEnvironment,
    filter: crate::state::sidebar::EnvCompareFilter,
    scroll_y: f32,
) -> Element<'a, Message> {
    use crate::domain::environment::{EnvDiffKind, compare_environments};
    use crate::state::sidebar::EnvCompareFilter;
    let diffs = compare_environments(first, second);
    let count = |kind: EnvDiffKind| diffs.iter().filter(|d| d.kind == kind).count();
    let diff_count = count(EnvDiffKind::Different);
    let only_first = count(EnvDiffKind::OnlyFirst);
    let only_second = count(EnvDiffKind::OnlySecond);
    let same_count = count(EnvDiffKind::Same);
    let summary = format!(
        "{diff_count} different · {only_first} only in {} · {only_second} only in {} · {same_count} matching",
        first.name, second.name,
    );
    let total_diffs = diffs.len();
    let make_filters = move || {
        let chip = |label: String, target: EnvCompareFilter| -> Element<'a, Message> {
            let active = filter == target;
            iced::widget::button(
                text(label)
                    .size(TEXT_CAPTION)
                    .font(UI_FONT_MEDIUM)
                    .color(if active { t.accent_text } else { t.text_muted }),
            )
            .padding([4.0, SPACE_MD])
            .style(move |_, status| {
                let lit = matches!(
                    status,
                    iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed
                );
                iced::widget::button::Style {
                    background: Some(Background::Color(if active {
                        t.accent_soft
                    } else if lit {
                        t.hover
                    } else {
                        t.surface
                    })),
                    text_color: if active { t.accent_text } else { t.text_muted },
                    border: Border {
                        color: if active { t.accent_fill } else { t.border },
                        width: HAIRLINE,
                        radius: 999.0.into(),
                    },
                    ..Default::default()
                }
            })
            .on_press(Message::Sidebar(
                SidebarMsg::EnvironmentCompareFilterChanged(target),
            ))
            .into()
        };
        row![
            chip(format!("All ({total_diffs})"), EnvCompareFilter::All),
            chip(
                format!("Changed ({})", diff_count + only_first + only_second),
                EnvCompareFilter::Changed,
            ),
            chip(
                format!("Only in {} ({only_first})", first.name),
                EnvCompareFilter::OnlyLeft,
            ),
            chip(
                format!("Only in {} ({only_second})", second.name),
                EnvCompareFilter::OnlyRight,
            ),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center)
    };
    let head_cell = move |label: String, portion: u16| {
        container(
            text(label)
                .size(TEXT_CAPTION)
                .font(UI_FONT_MEDIUM)
                .color(t.text_muted)
                .wrapping(iced_core::text::Wrapping::None),
        )
        .width(Length::FillPortion(portion))
        .height(Length::Fill)
        .align_y(Alignment::Center)
        .padding(Padding {
            left: SPACE_MD,
            ..Padding::ZERO
        })
    };
    let make_header = move || {
        container(
            row![
                head_cell("Variable".to_owned(), KEY_PORTION),
                vhairline(t),
                head_cell(first.name.clone(), VALUE_PORTION),
                vhairline(t),
                head_cell(second.name.clone(), VALUE_PORTION),
                vhairline(t),
                head_cell("Standing / Copy".to_owned(), KEY_PORTION),
            ]
            .height(CONTROL_SM),
        )
        .style(move |_| container::Style {
            background: Some(Background::Color(t.hover)),
            ..Default::default()
        })
    };
    let filtered: Vec<_> = diffs
        .iter()
        .filter(|d| match filter {
            EnvCompareFilter::All => true,
            EnvCompareFilter::Changed => d.kind != EnvDiffKind::Same,
            EnvCompareFilter::OnlyLeft => d.kind == EnvDiffKind::OnlyFirst,
            EnvCompareFilter::OnlyRight => d.kind == EnvDiffKind::OnlySecond,
        })
        .collect();
    let mut list = column![make_header()];
    if filtered.is_empty() {
        let empty_msg = if diffs.is_empty() {
            "Neither environment has variables yet"
        } else {
            "No variables match this filter"
        };
        list = list.push(hairline(t)).push(
            container(text(empty_msg).size(TEXT_SM).color(t.text_muted))
                .padding([SPACE_MD, SPACE_MD]),
        );
    }
    let copy_btn = move |arrow: &'static str,
                         from_id: String,
                         to_id: String,
                         key: String,
                         tip: String|
          -> Element<'a, Message> {
        tooltip(
            t,
            iced::widget::button(
                text(arrow)
                    .size(TEXT_CAPTION)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text),
            )
            .padding([2.0, SPACE_XS + 2.0])
            .style(move |_, status| {
                let lit = matches!(
                    status,
                    iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed
                );
                iced::widget::button::Style {
                    background: Some(Background::Color(if lit { t.accent_soft } else { t.hover })),
                    text_color: if lit { t.accent_text } else { t.text },
                    border: Border {
                        color: if lit { t.accent_fill } else { t.border },
                        width: HAIRLINE,
                        radius: 4.0.into(),
                    },
                    ..Default::default()
                }
            })
            .on_press(Message::Sidebar(SidebarMsg::EnvironmentCompareCopy {
                from_id,
                to_id,
                key,
            })),
            tip,
            None,
        )
    };
    let copy_row = |diff: &crate::domain::environment::EnvDiff| -> Element<'a, Message> {
        let (standing, color) = match diff.kind {
            EnvDiffKind::Same => ("Matching", t.text_subtle),
            EnvDiffKind::Different => ("Different", t.accent_text),
            EnvDiffKind::OnlyFirst => ("Only here", t.status.warning),
            EnvDiffKind::OnlySecond => ("Only there", t.status.warning),
        };
        let value = |value: &Option<String>| -> String {
            match value {
                None => "—".to_owned(),
                Some(_) if diff.secret => "••••••••".to_owned(),
                Some(value) if value.is_empty() => "(empty)".to_owned(),
                Some(value) => value.clone(),
            }
        };
        let cell = |text_value: String, portion: u16, color| {
            container(
                text(text_value)
                    .size(TEXT_SM)
                    .font(MONO)
                    .color(color)
                    .wrapping(iced_core::text::Wrapping::None),
            )
            .width(Length::FillPortion(portion))
            .height(TABLE_ROW_HEIGHT)
            .align_y(Alignment::Center)
            .padding(Padding {
                left: SPACE_MD,
                right: SPACE_MD,
                ..Padding::ZERO
            })
            .clip(true)
        };
        let muted = diff.kind == EnvDiffKind::Same;
        let value_color = if muted { t.text_muted } else { t.text };
        let mut action_row = row![
            text(standing)
                .size(TEXT_CAPTION)
                .font(UI_FONT_MEDIUM)
                .color(color),
            Space::new().width(Length::Fill),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
        if !muted && diff.first.is_some() {
            action_row = action_row.push(copy_btn(
                "→",
                first.id.clone(),
                second.id.clone(),
                diff.key.clone(),
                format!("Copy to {}", second.name),
            ));
        }
        if !muted && diff.second.is_some() {
            action_row = action_row.push(copy_btn(
                "←",
                second.id.clone(),
                first.id.clone(),
                diff.key.clone(),
                format!("Copy to {}", first.name),
            ));
        }
        column![
            hairline(t),
            row![
                cell(diff.key.clone(), KEY_PORTION, value_color),
                vhairline(t),
                cell(value(&diff.first), VALUE_PORTION, value_color),
                vhairline(t),
                cell(value(&diff.second), VALUE_PORTION, value_color),
                vhairline(t),
                container(action_row)
                    .width(Length::FillPortion(KEY_PORTION))
                    .height(TABLE_ROW_HEIGHT)
                    .align_y(Alignment::Center)
                    .padding(Padding {
                        left: SPACE_MD,
                        right: SPACE_MD,
                        ..Padding::ZERO
                    }),
            ]
            .align_y(Alignment::Center),
        ]
        .into()
    };
    if filtered.len() <= TABLE_BLOCK * 2 {
        for diff in &filtered {
            list = list.push(copy_row(diff));
        }
        let grid = container(list).style(move |_| container::Style {
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: 6.0.into(),
            },
            ..Default::default()
        });
        let content = container(
            column![
                row![
                    make_filters(),
                    Space::new().width(Length::Fill),
                    text(summary).size(TEXT_SM).color(t.text_muted),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
                grid,
            ]
            .spacing(SPACE_MD),
        )
        .width(Length::Fill)
        .max_width(MAX_WIDTH)
        .padding(Padding {
            top: SPACE_LG,
            right: SPACE_2XL,
            bottom: SPACE_2XL,
            left: SPACE_2XL,
        });
        return scroll::vertical(t, content)
            .on_scroll(|v| Message::Sidebar(SidebarMsg::EnvCompareScrolled(v.absolute_offset().y)))
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }
    let total = filtered.len();
    let owned_filtered: Vec<_> = filtered.into_iter().cloned().collect();
    let first_id = first.id.clone();
    let first_name = first.name.clone();
    let second_id = second.id.clone();
    let second_name = second.name.clone();
    iced::widget::responsive(move |size| {
        let viewport = size.height;
        let content_h = total as f32 * TABLE_ROW_STRIDE;
        let top = scroll_y.min((content_h - viewport).max(0.0)).max(0.0);
        let first_idx = (top / TABLE_ROW_STRIDE - TABLE_OVERSCAN).max(0.0) as usize;
        let last_idx =
            (((top + viewport) / TABLE_ROW_STRIDE).ceil() + TABLE_OVERSCAN).max(0.0) as usize;
        let near = first_idx / TABLE_BLOCK..last_idx.min(total).div_ceil(TABLE_BLOCK);
        let mut vlist = column![make_header()];
        let _ = (&first_id, &first_name, &second_id, &second_name);
        for (b, chunk) in owned_filtered.chunks(TABLE_BLOCK).enumerate() {
            if near.contains(&b) {
                let rows = chunk.iter().map(|diff| {
                    let (standing, color) = match diff.kind {
                        EnvDiffKind::Same => ("Matching", t.text_subtle),
                        EnvDiffKind::Different => ("Different", t.accent_text),
                        EnvDiffKind::OnlyFirst => ("Only here", t.status.warning),
                        EnvDiffKind::OnlySecond => ("Only there", t.status.warning),
                    };
                    let val_fmt = |v: &Option<String>| -> String {
                        match v {
                            None => "—".to_owned(),
                            Some(_) if diff.secret => "••••••••".to_owned(),
                            Some(s) if s.is_empty() => "(empty)".to_owned(),
                            Some(s) => s.clone(),
                        }
                    };
                    let muted = diff.kind == EnvDiffKind::Same;
                    let value_color = if muted { t.text_muted } else { t.text };
                    let cell = |text_value: String, portion: u16| {
                        container(
                            text(text_value)
                                .size(TEXT_SM)
                                .font(MONO)
                                .color(value_color)
                                .wrapping(iced_core::text::Wrapping::None),
                        )
                        .width(Length::FillPortion(portion))
                        .height(TABLE_ROW_HEIGHT)
                        .align_y(Alignment::Center)
                        .padding(Padding {
                            left: SPACE_MD,
                            right: SPACE_MD,
                            ..Padding::ZERO
                        })
                        .clip(true)
                    };
                    let mut action_row = row![
                        text(standing)
                            .size(TEXT_CAPTION)
                            .font(UI_FONT_MEDIUM)
                            .color(color),
                        Space::new().width(Length::Fill),
                    ]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center);
                    if !muted && diff.first.is_some() {
                        action_row = action_row.push(copy_btn(
                            "→",
                            first_id.clone(),
                            second_id.clone(),
                            diff.key.clone(),
                            format!("Copy to {second_name}"),
                        ));
                    }
                    if !muted && diff.second.is_some() {
                        action_row = action_row.push(copy_btn(
                            "←",
                            second_id.clone(),
                            first_id.clone(),
                            diff.key.clone(),
                            format!("Copy to {first_name}"),
                        ));
                    }
                    column![
                        hairline(t),
                        row![
                            cell(diff.key.clone(), KEY_PORTION),
                            vhairline(t),
                            cell(val_fmt(&diff.first), VALUE_PORTION),
                            vhairline(t),
                            cell(val_fmt(&diff.second), VALUE_PORTION),
                            vhairline(t),
                            container(action_row)
                                .width(Length::FillPortion(KEY_PORTION))
                                .height(TABLE_ROW_HEIGHT)
                                .align_y(Alignment::Center)
                                .padding(Padding {
                                    left: SPACE_MD,
                                    right: SPACE_MD,
                                    ..Padding::ZERO
                                }),
                        ]
                        .align_y(Alignment::Center),
                    ]
                    .into()
                });
                vlist = vlist.push(column(rows));
            } else {
                vlist = vlist.push(Space::new().height(chunk.len() as f32 * TABLE_ROW_STRIDE));
            }
        }
        let grid = container(vlist).style(move |_| container::Style {
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: 6.0.into(),
            },
            ..Default::default()
        });
        let content = container(
            column![
                row![
                    make_filters(),
                    Space::new().width(Length::Fill),
                    text(summary.clone()).size(TEXT_SM).color(t.text_muted),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
                grid,
            ]
            .spacing(SPACE_MD),
        )
        .width(Length::Fill)
        .max_width(MAX_WIDTH)
        .padding(Padding {
            top: SPACE_LG,
            right: SPACE_2XL,
            bottom: SPACE_2XL,
            left: SPACE_2XL,
        });
        scroll::vertical(t, content)
            .on_scroll(|v| Message::Sidebar(SidebarMsg::EnvCompareScrolled(v.absolute_offset().y)))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    })
    .into()
}

/// No selection to manage: either there are no environments yet (the
/// create prompt, mirroring the sidebar's empty state) or the open one
/// went away under us (deleted in another window, a reload) and the
/// list is where the next pick happens.
fn placeholder<'a>(state: &AppState, t: &'static Tokens) -> Element<'a, Message> {
    let (title, body) = if state.environments.is_empty() {
        (
            t!("sidebar.environments.empty_title").to_string(),
            t!("sidebar.environments.empty_body").to_string(),
        )
    } else {
        (
            t!("sidebar.environments.select_title").to_string(),
            t!("sidebar.environments.select_body").to_string(),
        )
    };
    let mut content = column![
        text(title)
            .size(TEXT_XL)
            .line_height(line(LINE_LG))
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        text(body)
            .size(TEXT_MD)
            .line_height(line(LINE_MD))
            .color(t.text_muted),
    ]
    .spacing(SPACE_MD);
    if state.environments.is_empty() {
        content = content.push(Space::new().height(SPACE_XS)).push(
            button_with_icon(
                t,
                icons::plus(),
                t!("sidebar.environments.create").to_string(),
                Variant::Secondary,
                Size::Regular,
            )
            .on_press(Message::Sidebar(SidebarMsg::EnvironmentCreated)),
        );
    }
    container(container(content).width(Length::Fill).max_width(MAX_WIDTH))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([SPACE_2XL, SPACE_2XL])
        .into()
}

/// Title, badges and hint over a hairline, then the scrolling table.
fn page<'a>(
    t: &'static Tokens,
    title: String,
    badges: Vec<Element<'a, Message>>,
    hint: String,
    action: Option<Element<'a, Message>>,
    table: Element<'a, Message>,
) -> Element<'a, Message> {
    let mut head = row![
        text(title)
            .size(TEXT_XL)
            .line_height(line(LINE_LG))
            .font(UI_FONT_MEDIUM)
            .color(t.text)
            .width(Length::Fill)
            .wrapping(iced_core::text::Wrapping::None),
    ]
    .spacing(SPACE_LG)
    .align_y(Alignment::Center);
    for badge in badges {
        head = head.push(badge);
    }
    if let Some(action) = action {
        head = head.push(action);
    }
    let header = container(
        column![
            head,
            text(hint)
                .size(TEXT_SM)
                .line_height(line(LINE_MD))
                .color(t.text_muted),
        ]
        .spacing(SPACE_XS),
    )
    .width(Length::Fill)
    .max_width(MAX_WIDTH)
    .padding(Padding {
        top: SPACE_2XL,
        right: SPACE_2XL,
        bottom: SPACE_XL,
        left: SPACE_2XL,
    });
    column![
        container(header).width(Length::Fill),
        hairline(t),
        container(table).width(Length::Fill).height(Length::Fill),
    ]
    .height(Length::Fill)
    .into()
}

/// The variables table: a bordered grid — header row, one editable
/// row per variable (Variable | Value | Description | remove), hairlines
/// between columns and rows — with the add row under it, scrolling as
/// a whole.
fn table<'a>(
    t: &'static Tokens,
    owner: &Owner,
    rows: &'a [VarRow],
    secrets: &[&str],
    scroll_y: f32,
    empty_hint: String,
) -> Element<'a, Message> {
    let head_cell = |label: String, portion: u16| {
        container(
            text(label)
                .size(TEXT_CAPTION)
                .font(UI_FONT_MEDIUM)
                .color(t.text_muted),
        )
        .width(Length::FillPortion(portion))
        .height(Length::Fill)
        .align_y(Alignment::Center)
        .padding(Padding {
            left: SPACE_MD,
            ..Padding::ZERO
        })
    };
    let header = container(
        row![
            head_cell(t!("sidebar.environments.variable").to_string(), KEY_PORTION),
            vhairline(t),
            head_cell(t!("sidebar.environments.value").to_string(), VALUE_PORTION),
            vhairline(t),
            head_cell(
                t!("sidebar.environments.description").to_string(),
                DESCRIPTION_PORTION
            ),
            vhairline(t),
            Space::new().width(ACTIONS),
        ]
        .height(CONTROL_SM),
    )
    .style(move |_| container::Style {
        background: Some(Background::Color(t.hover)),
        ..Default::default()
    });
    let mut list = column![header];
    if rows.is_empty() {
        list = list.push(hairline(t)).push(
            container(
                text(empty_hint)
                    .size(TEXT_SM)
                    .line_height(line(LINE_MD))
                    .color(t.text_muted),
            )
            .padding([SPACE_MD, SPACE_MD]),
        );
    }
    let add_button = || {
        iced::widget::button(
            row![
                icons::plus().size(ICON_SM),
                text(t!("sidebar.environments.add_variable").to_string()).size(TEXT_SM)
            ]
            .spacing(SPACE_XS + 2.0)
            .align_y(Alignment::Center),
        )
        .on_press(owner.added())
        .padding([0.0, SPACE_XS])
        .height(CONTROL_SM)
        .style(move |_, status| button::style(t, Variant::Ghost, status))
    };
    if rows.len() <= TABLE_BLOCK * 2 {
        for (index, variable) in rows.iter().enumerate() {
            let secret = secrets.contains(&variable.key.trim());
            list = list.push(hairline(t)).push(variable_row(
                t,
                owner,
                variable,
                shadowed(rows, index),
                secret,
            ));
        }
        list = list.push(hairline(t)).push(
            container(add_button())
                .height(TABLE_ROW_HEIGHT)
                .align_y(Alignment::Center)
                .padding(Padding {
                    left: SPACE_XS,
                    ..Padding::ZERO
                }),
        );
        let grid = container(list).style(move |_| container::Style {
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: 6.0.into(),
            },
            ..Default::default()
        });
        let content = container(grid)
            .width(Length::Fill)
            .max_width(MAX_WIDTH)
            .padding(Padding {
                top: SPACE_LG,
                right: SPACE_2XL,
                bottom: SPACE_2XL,
                left: SPACE_2XL,
            });
        return scroll::vertical(t, content)
            .on_scroll(|v| Message::Sidebar(SidebarMsg::EnvEditorScrolled(v.absolute_offset().y)))
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }
    let owner_owned = owner.clone();
    let secrets_owned: Vec<String> = secrets.iter().map(|s| (*s).to_owned()).collect();
    let total = rows.len();
    iced::widget::responsive(move |size| {
        let viewport = size.height;
        let content_h = total as f32 * TABLE_ROW_STRIDE;
        let top = scroll_y.min((content_h - viewport).max(0.0)).max(0.0);
        let first_idx = (top / TABLE_ROW_STRIDE - TABLE_OVERSCAN).max(0.0) as usize;
        let last_idx =
            (((top + viewport) / TABLE_ROW_STRIDE).ceil() + TABLE_OVERSCAN).max(0.0) as usize;
        let near = first_idx / TABLE_BLOCK..last_idx.min(total).div_ceil(TABLE_BLOCK);
        let header_row = container(
            row![
                head_cell(t!("sidebar.environments.variable").to_string(), KEY_PORTION),
                vhairline(t),
                head_cell(t!("sidebar.environments.value").to_string(), VALUE_PORTION),
                vhairline(t),
                head_cell(
                    t!("sidebar.environments.description").to_string(),
                    DESCRIPTION_PORTION
                ),
                vhairline(t),
                Space::new().width(ACTIONS),
            ]
            .height(CONTROL_SM),
        )
        .style(move |_| container::Style {
            background: Some(Background::Color(t.hover)),
            ..Default::default()
        });
        let mut vlist = column![header_row];
        for (b, chunk) in rows.chunks(TABLE_BLOCK).enumerate() {
            if near.contains(&b) {
                let start = b * TABLE_BLOCK;
                let built = chunk.iter().enumerate().map(|(offset, variable)| {
                    let index = start + offset;
                    let secret = secrets_owned.iter().any(|s| s == variable.key.trim());
                    column![
                        hairline(t),
                        variable_row(t, &owner_owned, variable, shadowed(rows, index), secret),
                    ]
                    .into()
                });
                vlist = vlist.push(column(built));
            } else {
                vlist = vlist.push(Space::new().height(chunk.len() as f32 * TABLE_ROW_STRIDE));
            }
        }
        vlist = vlist.push(hairline(t)).push(
            container(
                iced::widget::button(
                    row![
                        icons::plus().size(ICON_SM),
                        text(t!("sidebar.environments.add_variable").to_string()).size(TEXT_SM)
                    ]
                    .spacing(SPACE_XS + 2.0)
                    .align_y(Alignment::Center),
                )
                .on_press(owner_owned.added())
                .padding([0.0, SPACE_XS])
                .height(CONTROL_SM)
                .style(move |_, status| button::style(t, Variant::Ghost, status)),
            )
            .height(TABLE_ROW_HEIGHT)
            .align_y(Alignment::Center)
            .padding(Padding {
                left: SPACE_XS,
                ..Padding::ZERO
            }),
        );
        let grid = container(vlist).style(move |_| container::Style {
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: 6.0.into(),
            },
            ..Default::default()
        });
        let content = container(grid)
            .width(Length::Fill)
            .max_width(MAX_WIDTH)
            .padding(Padding {
                top: SPACE_LG,
                right: SPACE_2XL,
                bottom: SPACE_2XL,
                left: SPACE_2XL,
            });
        scroll::vertical(t, content)
            .on_scroll(|v| Message::Sidebar(SidebarMsg::EnvEditorScrolled(v.absolute_offset().y)))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    })
    .into()
}

/// One variable. A key repeating an earlier row's is shown in the error
/// color, since only the first row's value is used; a secret value is
/// masked.
fn variable_row<'a>(
    t: &'static Tokens,
    owner: &Owner,
    variable: &'a VarRow,
    duplicate: bool,
    secret: bool,
) -> Element<'a, Message> {
    let id = variable.id.as_str();
    let cell = |placeholder: String, value: &'a str| {
        text_input(&placeholder, value)
            .size(TEXT_MD)
            .font(MONO)
            .padding([SPACE_XS, SPACE_MD])
            .style(move |_, status| field::cell(t, status))
    };
    let owner_key = owner.clone();
    let key_cell = cell(
        t!("sidebar.environments.name_placeholder").to_string(),
        &variable.key,
    )
    .style(move |_, status| iced::widget::text_input::Style {
        value: if duplicate { t.status.error } else { t.text },
        ..field::cell(t, status)
    })
    .on_input(move |k| owner_key.key_changed(id, k))
    .width(Length::FillPortion(KEY_PORTION));
    let owner_value = owner.clone();
    let value_cell = cell(
        t!("sidebar.environments.value_placeholder").to_string(),
        &variable.value,
    )
    .secure(secret)
    .on_input(move |v| owner_value.value_changed(id, v))
    .width(Length::FillPortion(VALUE_PORTION));
    let owner_description = owner.clone();
    let description_cell = text_input(
        t!("sidebar.environments.description_placeholder").as_ref(),
        &variable.description,
    )
    .size(TEXT_MD)
    .font(UI_FONT)
    .padding([SPACE_XS, SPACE_MD])
    .style(move |_, status| field::cell(t, status))
    .on_input(move |d| owner_description.description_changed(id, d))
    .width(Length::FillPortion(DESCRIPTION_PORTION));
    let remove = icon_button(t, icons::close(), IconSize::Small).on_press(owner.removed(id));
    let actions = container(remove)
        .width(ACTIONS)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center);
    let base = row![
        key_cell,
        vhairline(t),
        value_cell,
        vhairline(t),
        description_cell,
        vhairline(t),
        actions,
    ]
    .height(TABLE_ROW_HEIGHT)
    .align_y(Alignment::Center);
    // The hint rides on the hover layer, which spans the row: wrapping the
    // fields instead would rebuild them, and drop the focus of the one being
    // typed in, as the name turns into a duplicate.
    let overlay = container(Space::new())
        .width(Length::Fill)
        .height(TABLE_ROW_HEIGHT);
    let overlay: Element<'a, Message> = if duplicate {
        tooltip::tooltip(
            t,
            overlay,
            t!("sidebar.environments.duplicate_hint").to_string(),
            None,
        )
    } else {
        overlay.into()
    };
    hover(base, overlay)
}

#[cfg(test)]
mod tests {
    use iced::advanced::widget::Tree;
    use iced::advanced::widget::tree::Tag;

    use super::*;

    type InputState = iced::widget::text_input::State<
        <iced::Renderer as iced::advanced::text::Renderer>::Paragraph,
    >;

    fn first_input(tree: &mut Tree) -> Option<&mut InputState> {
        if tree.tag == Tag::of::<InputState>() {
            return Some(tree.state.downcast_mut::<InputState>());
        }
        tree.children.iter_mut().find_map(first_input)
    }

    /// iced rebuilds a widget's state, focus included, when its place in
    /// the tree changes kind. Typing a name that repeats an earlier one
    /// flags the row, and the field being typed in must keep the keyboard.
    #[test]
    fn the_name_field_keeps_focus_when_it_becomes_a_duplicate() {
        let t = crate::ui::theme::Tokens::for_theme(0);
        let typed = |key: &str| VarRow {
            key: key.to_owned(),
            value: "x".to_owned(),
            ..VarRow::new_empty()
        };
        let (before, after) = (typed("bas"), typed("base"));
        let owner = Owner::Environment("env".to_owned());
        let mut tree = Tree::new(variable_row(t, &owner, &before, false, false));
        first_input(&mut tree).expect("the name field").focus();

        tree.diff(variable_row(t, &owner, &after, true, false));
        assert!(first_input(&mut tree).is_some_and(|input| input.is_focused()));
    }
}
