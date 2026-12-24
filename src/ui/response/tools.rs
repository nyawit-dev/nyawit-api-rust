//! The response body pane's advanced views: an array-of-objects table, a
//! JSONPath query/filter, and a diff against an example, the previous run
//! or a history entry. Everything shown was computed into
//! [`ResponseTools`] when the inputs changed; rendering only lays it out.

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Color, Element, Length};
use nyawit_core::domain::history::HistorySummary;
use nyawit_core::response_tools::DiffLine;

use crate::message::{AppMsg, MenuId, Message, ResponseMsg};
use crate::state::response_tools::{BodyViewMode, DiffSource};
use crate::state::tabs::RequestTabState;
use crate::ui::components::menu::{self, Align, Entry, Item};
use crate::ui::components::scroll;
use crate::ui::icons;
use crate::ui::theme::{MONO, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_CAPTION, TEXT_SM, Tokens};

/// Rows/lines/hits laid out at once; the rest is counted in a note. The
/// state already caps what is computed — this caps what is drawn.
const DISPLAY_LIMIT: usize = 300;

/// The segmented Body / Table / JSONPath / Diff switch plus the active
/// view's own control (query field, diff source picker, table summary).
/// Matches the Request raw body sub-toolbar (36 px height, shared track
/// styling, and bottom hairline).
pub fn toolbar<'a>(
    tab: &'a RequestTabState,
    history: &'a [HistorySummary],
    open_menu: Option<MenuId>,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let tools = &tab.response_tools;
    let mut segments = row![].spacing(2).align_y(Alignment::Center);
    for mode in BodyViewMode::ALL {
        let active = tools.mode == mode;
        segments = segments.push(
            button(
                text(mode.label())
                    .size(TEXT_SM)
                    .font(if active {
                        crate::ui::theme::UI_FONT_MEDIUM
                    } else {
                        crate::ui::theme::UI_FONT
                    }),
            )
            .on_press(Message::Response(ResponseMsg::BodyViewModeChanged(mode)))
            .padding([2, 9])
            .style(move |_, status| {
                let hovered = matches!(status, iced::widget::button::Status::Hovered);
                iced::widget::button::Style {
                    background: if active {
                        Some(Background::Color(t.accent_soft))
                    } else if hovered {
                        Some(Background::Color(t.hover))
                    } else {
                        None
                    },
                    text_color: if active {
                        t.accent_text
                    } else if hovered {
                        t.text
                    } else {
                        t.text_muted
                    },
                    border: Border {
                        radius: 4.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            }),
        );
    }
    let track = container(segments)
        .padding(2)
        .style(move |_| iced::widget::container::Style {
            background: Some(Background::Color(t.canvas)),
            border: Border {
                color: t.border,
                width: crate::ui::theme::HAIRLINE,
                radius: crate::ui::theme::RADIUS_SM.into(),
            },
            ..Default::default()
        });
    let mut bar = row![track].spacing(SPACE_MD).align_y(Alignment::Center);
    match tools.mode {
        BodyViewMode::Body => {}
        BodyViewMode::Table => {
            if let Some((wrapper, table)) = &tools.table {
                let source = wrapper
                    .as_ref()
                    .map_or_else(String::new, |key| format!("$.{key} · "));
                bar = bar.push(
                    text(format!(
                        "{source}{} rows × {} columns — click a header to sort",
                        table.rows.len() + table.omitted_rows,
                        table.columns.len() + table.omitted_columns
                    ))
                    .size(TEXT_CAPTION)
                    .color(t.text_subtle),
                );
            }
        }
        BodyViewMode::Query => {
            bar = bar.push(
                text_input("$.items[*].name", &tools.query)
                    .on_input(|q| Message::Response(ResponseMsg::QueryChanged(q)))
                    .font(MONO)
                    .size(TEXT_SM)
                    .padding([3, 8])
                    .width(Length::Fixed(300.0))
                    .style(crate::ui::styles::field_input),
            );
            if let Some(Ok(hits)) = &tools.query_result {
                bar = bar.push(
                    text(format!(
                        "{} match{}",
                        hits.len(),
                        if hits.len() == 1 { "" } else { "es" }
                    ))
                    .size(TEXT_CAPTION)
                    .color(t.text_subtle),
                );
                if !hits.is_empty() {
                    bar = bar.push(
                        button(
                            row![icons::copy().size(11), text("Copy").size(TEXT_SM)]
                                .spacing(4)
                                .align_y(Alignment::Center),
                        )
                        .on_press(Message::Response(ResponseMsg::CopyQueryResult))
                        .padding([3, 8])
                        .style(crate::ui::styles::ghost_button),
                    );
                }
            }
        }
        BodyViewMode::Diff => {
            bar = bar.push(diff_source_menu(tab, history, open_menu, t));
            if let Some((_, stats)) = &tools.diff {
                bar = bar.push(
                    text(if stats.is_identical() {
                        "identical".to_owned()
                    } else {
                        format!("+{} −{} lines", stats.added, stats.removed)
                    })
                    .size(TEXT_CAPTION)
                    .color(t.text_subtle),
                );
            }
        }
    }
    column![
        container(bar)
            .height(Length::Fixed(36.0))
            .padding([0.0, SPACE_LG])
            .width(Length::Fill)
            .center_y(Length::Fixed(36.0)),
        crate::ui::components::hairline(t),
    ]
    .width(Length::Fill)
    .into()
}

fn diff_source_menu<'a>(
    tab: &'a RequestTabState,
    history: &'a [HistorySummary],
    open_menu: Option<MenuId>,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let tools = &tab.response_tools;
    let label = tools
        .diff_base
        .as_ref()
        .map_or("Compare with…", |(label, _)| label.as_str());
    let trigger = menu::trigger(
        t,
        text(label.to_owned()).size(TEXT_SM),
        open_menu == Some(MenuId::DiffSource),
    )
    .on_press(Message::App(AppMsg::MenuToggled(MenuId::DiffSource)));
    let panel = (open_menu == Some(MenuId::DiffSource))
        .then(|| menu::scrollable_panel(t, diff_entries(tab, history), 340.0));
    menu::popover(
        trigger,
        panel,
        Align::Start,
        Message::App(AppMsg::MenuDismissed),
    )
}

fn diff_entries<'a>(tab: &RequestTabState, history: &[HistorySummary]) -> Vec<Entry<'a, Message>> {
    let tools = &tab.response_tools;
    let mut entries: Vec<Entry<'a, Message>> = Vec::new();
    if let Some(previous) = &tab.previous_response {
        entries.push(
            Item::new(
                format!(
                    "Previous run · {} {}",
                    previous.status, previous.status_text
                ),
                Message::Response(ResponseMsg::DiffSourceSelected(DiffSource::Previous)),
            )
            .checked(tools.diff_source == Some(DiffSource::Previous))
            .into(),
        );
    }
    if !tab.examples.is_empty() {
        entries.push(Entry::Section("Examples".into()));
        for (index, example) in tab.examples.iter().enumerate() {
            entries.push(
                Item::new(
                    format!(
                        "{} · {} {}",
                        example.name, example.response.status, example.response.status_text
                    ),
                    Message::Response(ResponseMsg::DiffSourceSelected(DiffSource::Example(index))),
                )
                .checked(tools.diff_source == Some(DiffSource::Example(index)))
                .into(),
            );
        }
    }
    if !history.is_empty() {
        entries.push(Entry::Section("History".into()));
        for entry in history.iter().take(15) {
            entries.push(
                Item::new(
                    history_label(entry),
                    Message::Response(ResponseMsg::DiffSourceSelected(DiffSource::History(
                        entry.id.clone(),
                    ))),
                )
                .checked(tools.diff_source.as_ref() == Some(&DiffSource::History(entry.id.clone())))
                .into(),
            );
        }
    }
    if entries.is_empty() {
        entries.push(Entry::Section(
            "Send again, save an example, or build history first".into(),
        ));
    }
    entries
}

/// "GET https://…/users · 200" for a history row, URL trimmed to fit.
pub fn history_label(entry: &HistorySummary) -> String {
    let url: String = entry.url.chars().take(48).collect();
    let ellipsis = if entry.url.chars().count() > 48 {
        "…"
    } else {
        ""
    };
    format!("{} {url}{ellipsis} · {}", entry.method, entry.status)
}

/// The active advanced view (anything but the plain body).
pub fn view<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    match tab.response_tools.mode {
        BodyViewMode::Body => Space::new().into(),
        BodyViewMode::Table => table_view(tab, t),
        BodyViewMode::Query => query_view(tab, t),
        BodyViewMode::Diff => diff_view(tab, t),
    }
}

fn note<'a>(message: String, t: &'a Tokens) -> Element<'a, Message> {
    container(text(message).size(TEXT_SM).color(t.text_muted))
        .padding([16, 16])
        .width(Length::Fill)
        .into()
}

fn table_view<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let tools = &tab.response_tools;
    let Some((_, table)) = &tools.table else {
        return note(
            "No table here: this body is not a JSON array of objects (nor an object holding one under data/items/results). Try the JSONPath view to pick an array first.".into(),
            t,
        );
    };
    let widths: Vec<f32> = table
        .columns
        .iter()
        .map(|column| (column.chars().count() as f32 * 8.0 + 36.0).clamp(96.0, 240.0))
        .collect();
    let mut header = row![].spacing(0);
    for (index, column) in table.columns.iter().enumerate() {
        let arrow = match tools.table_sort {
            Some((sorted, true)) if sorted == index => " ↑",
            Some((sorted, false)) if sorted == index => " ↓",
            _ => "",
        };
        header = header.push(
            button(
                text(format!("{column}{arrow}"))
                    .size(TEXT_SM)
                    .font(crate::ui::theme::UI_FONT_MEDIUM)
                    .color(t.text),
            )
            .on_press(Message::Response(ResponseMsg::TableColumnClicked(index)))
            .padding([5, 8])
            .width(Length::Fixed(widths[index]))
            .style(move |_, status| {
                let hovered = matches!(status, iced::widget::button::Status::Hovered);
                iced::widget::button::Style {
                    background: Some(Background::Color(if hovered { t.hover } else { t.surface })),
                    text_color: t.text,
                    border: Border {
                        color: t.border,
                        width: 1.0,
                        ..Default::default()
                    },
                    ..Default::default()
                }
            }),
        );
    }
    let mut rows = column![header].spacing(0);
    for (row_index, cells) in table.rows.iter().take(DISPLAY_LIMIT).enumerate() {
        let mut line = row![].spacing(0);
        for (index, cell) in cells.iter().enumerate() {
            line = line.push(
                container(
                    text(cell.as_str())
                        .size(TEXT_SM)
                        .font(MONO)
                        .color(t.text_muted)
                        .wrapping(iced_core::text::Wrapping::None),
                )
                .padding([4, 8])
                .width(Length::Fixed(widths[index]))
                .clip(true)
                .style(move |_| container::Style {
                    background: (row_index % 2 == 1).then_some(Background::Color(t.surface)),
                    border: Border {
                        color: t.border,
                        width: 0.5,
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            );
        }
        rows = rows.push(line);
    }
    let hidden = table.rows.len().saturating_sub(DISPLAY_LIMIT) + table.omitted_rows;
    if hidden > 0 {
        rows = rows.push(
            text(format!("… {hidden} more rows not shown"))
                .size(TEXT_CAPTION)
                .color(t.text_subtle),
        );
    }
    scroll::both(t, container(rows).padding([SPACE_XS, SPACE_LG]))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn query_view<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let tools = &tab.response_tools;
    let Some(result) = &tools.query_result else {
        return note(
            "Type a JSONPath query above, e.g. $.items[?(@.price < 10)].name".into(),
            t,
        );
    };
    let hits = match result {
        Ok(hits) => hits,
        Err(error) => return note(error.clone(), t),
    };
    if hits.is_empty() {
        return note(format!("No matches for {}", tools.query), t);
    }
    let mut list = column![].spacing(2);
    for hit in hits.iter().take(DISPLAY_LIMIT) {
        let value = serde_json::to_string_pretty(&hit.value).unwrap_or_default();
        list = list.push(
            container(
                column![
                    text(hit.path.as_str())
                        .size(TEXT_CAPTION)
                        .font(MONO)
                        .color(t.accent_text),
                    text(value).size(TEXT_SM).font(MONO).color(t.text),
                ]
                .spacing(1),
            )
            .padding([4, 8])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.surface)),
                border: Border {
                    color: t.border,
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..Default::default()
            }),
        );
    }
    if hits.len() > DISPLAY_LIMIT {
        list = list.push(
            text(format!(
                "… {} more matches not shown",
                hits.len() - DISPLAY_LIMIT
            ))
            .size(TEXT_CAPTION)
            .color(t.text_subtle),
        );
    }
    scroll::vertical(
        t,
        container(list)
            .padding([SPACE_XS, SPACE_LG])
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn diff_view<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let tools = &tab.response_tools;
    if let Some(error) = &tools.diff_error {
        return note(error.clone(), t);
    }
    let Some((lines, stats)) = &tools.diff else {
        return note(
            "Pick what to compare against: the previous run of this tab, a saved example, or a history entry.".into(),
            t,
        );
    };
    if stats.is_identical() {
        return note(
            "This response is identical to the one compared against.".into(),
            t,
        );
    }
    let mut list = column![].spacing(0);
    // Long unchanged runs collapse to a marker, keeping the changes in view.
    let mut index = 0;
    let mut shown = 0;
    while index < lines.len() && shown < DISPLAY_LIMIT {
        if matches!(lines[index], DiffLine::Same(_)) {
            let start = index;
            while index < lines.len() && matches!(lines[index], DiffLine::Same(_)) {
                index += 1;
            }
            let run = &lines[start..index];
            let context = 3;
            if run.len() > context * 2 + 1 {
                for line in &run[..context] {
                    list = list.push(diff_row(line, t));
                    shown += 1;
                }
                list = list.push(
                    container(
                        text(format!("⋯ {} unchanged lines", run.len() - context * 2))
                            .size(TEXT_CAPTION)
                            .color(t.text_subtle),
                    )
                    .padding([2, 8]),
                );
                for line in &run[run.len() - context..] {
                    list = list.push(diff_row(line, t));
                    shown += 1;
                }
            } else {
                for line in run {
                    list = list.push(diff_row(line, t));
                    shown += 1;
                }
            }
        } else {
            list = list.push(diff_row(&lines[index], t));
            shown += 1;
            index += 1;
        }
    }
    if index < lines.len() {
        list = list.push(
            text(format!("… {} more lines not shown", lines.len() - index))
                .size(TEXT_CAPTION)
                .color(t.text_subtle),
        );
    }
    scroll::both(t, container(list).padding([SPACE_XS, SPACE_LG]))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn diff_row<'a>(line: &'a DiffLine, t: &'a Tokens) -> Element<'a, Message> {
    let (marker, color, background) = match line {
        DiffLine::Same(_) => (" ", t.text_muted, None),
        DiffLine::Removed(_) => (
            "−",
            t.status.error,
            Some(Color {
                a: 0.14,
                ..t.status.error
            }),
        ),
        DiffLine::Added(_) => (
            "+",
            t.status.success,
            Some(Color {
                a: 0.14,
                ..t.status.success
            }),
        ),
    };
    container(
        row![
            text(marker).size(TEXT_SM).font(MONO).color(color).width(14),
            text(line.text())
                .size(TEXT_SM)
                .font(MONO)
                .color(if matches!(line, DiffLine::Same(_)) {
                    t.text_muted
                } else {
                    t.text
                })
                .wrapping(iced_core::text::Wrapping::None),
        ]
        .spacing(4),
    )
    .padding([1, 8])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: background.map(Background::Color),
        ..Default::default()
    })
    .into()
}
