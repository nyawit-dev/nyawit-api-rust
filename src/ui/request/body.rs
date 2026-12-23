use iced::{
    Background, Border, Color, Element, Length,
    widget::{Space, button, column, container, row, stack, text},
};

use crate::{
    domain::request::{BodyType, FormField, FormFieldType},
    message::{Message, RequestMsg},
    state::tabs::RequestTabState,
    ui::{
        icons,
        request::variables::{self, VariableSettings},
        theme::{Palette, Tokens},
    },
};

pub fn view<'a>(
    tab: &'a RequestTabState,
    settings: &VariableSettings,
    t: &'static Tokens,
) -> Element<'a, Message> {
    match tab.body_type {
        BodyType::None => container(
            column![
                text("No body").size(13).color(Palette::text_muted()),
                text("Pick a body type at the end of the tab bar")
                    .size(11)
                    .color(Palette::text_subtle()),
            ]
            .spacing(4)
            .align_x(iced::Alignment::Center),
        )
        .center_x(Length::Fill)
        .padding([24, 8])
        .into(),

        BodyType::Json | BodyType::Text => variables::nyawit_editor(
            tab.body_editor
                .view_with_variables(settings)
                .map(|m| Message::Request(RequestMsg::BodyEdited(m))),
            &tab.body_editor,
            settings,
            variables::hover_message,
        ),

        BodyType::FormData => form_data_view(tab, settings),

        BodyType::File => file_body_view(tab),

        BodyType::GraphQL => {
            // Postman's layout: query on top, variables underneath. Both panes
            // are code editors, so both keep their own undo history and the
            // shared gutter/theme look.
            let query_editor: Element<Message> = variables::nyawit_editor(
                tab.body_editor
                    .view_with_variables(settings)
                    .map(|m| Message::Request(RequestMsg::BodyEdited(m))),
                &tab.body_editor,
                settings,
                variables::hover_message,
            );
            // The completion menu floats over the query editor,
            // driven by the fetched schema.
            let query: Element<Message> = match completion_popup(tab, t) {
                Some(popup) => stack![query_editor, popup].into(),
                None => query_editor,
            };
            let variables: Element<Message> = variables::nyawit_editor(
                tab.graphql_variables_editor
                    .view_with_variables(settings)
                    .map(|m| Message::Request(RequestMsg::GraphQLVariablesEdited(m))),
                &tab.graphql_variables_editor,
                settings,
                variables::hover_message,
            );
            let fetch_label = if tab.gql_fetching {
                "Fetching schema…"
            } else if tab.gql_schema.is_some() {
                "Refetch schema"
            } else {
                "Fetch schema"
            };
            let fetch = button(text(fetch_label).size(11).color(Palette::text_muted()))
                .on_press_maybe(
                    (!tab.gql_fetching).then_some(Message::Request(RequestMsg::GraphQLFetchSchema)),
                )
                .padding([2, 8]);

            column![
                row![pane_label("Query"), Space::new().width(Length::Fill), fetch,],
                container(query)
                    .height(Length::FillPortion(3))
                    .width(Length::Fill),
                pane_label("Variables"),
                container(variables)
                    .height(Length::FillPortion(2))
                    .width(Length::Fill),
            ]
            .spacing(0)
            .height(Length::Fill)
            .into()
        }
    }
}

/// Expand + copy buttons for a form row, shown only when the value is in
/// preview mode (too big/multiline for an inline input). Small values stay
/// directly editable/selectable, so they need neither.
fn preview_actions<'a>(tab: &'a RequestTabState, field: &'a FormField) -> Element<'a, Message> {
    let is_preview = field.field_type == FormFieldType::Text
        && !crate::ui::request::cell::is_inline(&field.value);
    if !is_preview {
        return Space::new().width(0).into();
    }
    let expanded = tab.form_viewers.contains_key(&field.id);
    row![
        button(
            (if expanded {
                icons::chevron_down()
            } else {
                icons::chevron_right()
            })
            .size(10)
            .color(Palette::text_muted())
        )
        .on_press(Message::Request(RequestMsg::FormValueExpandToggled(
            field.id.clone()
        )))
        .style(iced::widget::button::text)
        .padding([3, 4]),
        button(icons::copy().size(10).color(Palette::text_muted()))
            .on_press(Message::Request(RequestMsg::FormValueCopy(
                field.id.clone()
            )))
            .style(iced::widget::button::text)
            .padding([3, 4]),
    ]
    .spacing(0)
    .align_y(iced::Alignment::Center)
    .into()
}

/// Height of an expanded form value, in pixels. The page editor scrolls
/// internally, so the row never grows with the value.
const FORM_VIEWER_HEIGHT: f32 = 240.0;

/// Paged full-value editor under an expanded preview row. Pages reuse the
/// response viewer's windowing (`page_starts`), and the page itself renders in
/// the shared code-editor UI — selectable, searchable, scrollable and
/// editable — so working with everything costs one bounded page regardless of
/// value size. Edits write back into the field value at once.
fn form_value_viewer<'a>(
    tab: &'a RequestTabState,
    field: &'a FormField,
    settings: &VariableSettings,
) -> Option<Element<'a, Message>> {
    let viewer = tab.form_viewers.get(&field.id)?;
    let count = viewer.page_count();
    let page = viewer.page().min(count - 1);
    let (start, end) = viewer.page_span(&field.value);
    let id = field.id.as_str();
    let editor: Element<'a, Message> = variables::nyawit_editor(
        viewer
            .editor()
            .view_with_variables(settings)
            .map(move |editor_message| {
                Message::Request(RequestMsg::FormValueEdited(id.to_owned(), editor_message))
            }),
        viewer.editor(),
        settings,
        variables::hover_message,
    );

    let prev = button(icons::arrow_left().size(11).color(Palette::text_muted()))
        .padding([4, 6])
        .style(iced::widget::button::text);
    let prev = if page > 0 {
        prev.on_press(Message::Request(RequestMsg::FormValuePagePrev(
            id.to_owned(),
        )))
    } else {
        prev
    };
    let next = button(icons::arrow_right().size(11).color(Palette::text_muted()))
        .padding([4, 6])
        .style(iced::widget::button::text);
    let next = if page + 1 < count {
        next.on_press(Message::Request(RequestMsg::FormValuePageNext(
            id.to_owned(),
        )))
    } else {
        next
    };
    Some(
        container(
            column![
                row![
                    prev,
                    text(format!("Page {}/{}", page + 1, count))
                        .size(10)
                        .color(Palette::text_muted()),
                    next,
                    Space::new().width(Length::Fill),
                    text(format!(
                        "{} of {}",
                        nyawit_core::text::human_size(end - start),
                        nyawit_core::text::human_size(field.value.len())
                    ))
                    .size(10)
                    .color(Palette::text_subtle()),
                ]
                .spacing(4)
                .align_y(iced::Alignment::Center),
                container(editor)
                    .height(Length::Fixed(FORM_VIEWER_HEIGHT))
                    .width(Length::Fill),
            ]
            .spacing(4),
        )
        .style(|_| iced::widget::container::Style {
            background: Some(Background::Color(Palette::surface_high())),
            border: Border {
                color: Palette::border_subtle(),
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        })
        .padding([6, 8])
        .width(Length::Fill)
        .into(),
    )
}

/// Section header above a split pane (GraphQL's Query / Variables).
fn pane_label(label: &'static str) -> Element<'static, Message> {
    container(text(label).size(10).color(Palette::text_muted()))
        .style(|_| iced::widget::container::Style {
            background: Some(Background::Color(Palette::background())),
            ..Default::default()
        })
        .padding(iced::Padding {
            top: 3.0,
            right: 8.0,
            bottom: 3.0,
            left: 8.0,
        })
        .width(Length::Fill)
        .into()
}

fn form_data_view<'a>(
    tab: &'a RequestTabState,
    settings: &VariableSettings,
) -> Element<'a, Message> {
    let fields = &tab.form_fields;
    let mut col = column![].spacing(0);
    for (i, field) in fields.iter().enumerate() {
        let id = field.id.as_str();
        let is_file = field.field_type == FormFieldType::File;
        let accent = Palette::accent();
        let muted = Palette::text_muted();

        let type_btn = button(
            text(if is_file { "File" } else { "Text" })
                .size(10)
                .color(if is_file { accent } else { muted }),
        )
        .on_press(Message::Request(RequestMsg::FormFieldTypeToggled(
            id.to_owned(),
        )))
        .style(move |_, _| iced::widget::button::Style {
            background: if is_file {
                Some(Background::Color(Palette::accent_soft()))
            } else {
                None
            },
            text_color: if is_file { accent } else { muted },
            border: iced::Border {
                color: if is_file { accent } else { Color::TRANSPARENT },
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        })
        .padding([2, 6]);

        let value_widget: Element<Message> = if is_file {
            let label = match (&field.file_name, field.file_size) {
                (Some(name), Some(size)) => {
                    format!(
                        "{name} · {}",
                        nyawit_core::text::human_size(usize::try_from(size).unwrap_or(usize::MAX))
                    )
                }
                (Some(name), None) => name.clone(),
                _ => "Choose file…".to_owned(),
            };
            row![
                button(text(label).size(11).color(Palette::text()))
                    .on_press(Message::Request(RequestMsg::FormFieldPickFile(
                        id.to_owned()
                    )))
                    .style(|_, s| iced::widget::button::Style {
                        background: Some(Background::Color(
                            if matches!(s, iced::widget::button::Status::Hovered) {
                                Palette::surface_raised()
                            } else {
                                Palette::surface_high()
                            }
                        )),
                        text_color: Palette::text(),
                        border: iced::Border {
                            color: Palette::border_subtle(),
                            width: 1.0,
                            radius: 6.0.into()
                        },
                        ..Default::default()
                    })
                    .padding([4, 10])
                    .width(Length::Fill),
            ]
            .width(Length::Fill)
            .into()
        } else {
            crate::ui::request::cell::text_cell(
                "Value",
                &field.value,
                12.0,
                [4, 6],
                Length::Fill,
                move |s| Message::Request(RequestMsg::FormFieldValueChanged(id.to_owned(), s)),
                settings,
            )
        };

        let row_el = container(
            row![
                type_btn,
                crate::ui::request::cell::text_cell(
                    "Key",
                    &field.key,
                    12.0,
                    [4, 6],
                    120,
                    move |s| Message::Request(RequestMsg::FormFieldKeyChanged(id.to_owned(), s)),
                    settings,
                ),
                value_widget,
                preview_actions(tab, field),
                button(icons::close().size(10).color(Palette::text_muted()))
                    .on_press(Message::Request(RequestMsg::FormFieldRemoved(
                        id.to_owned()
                    )))
                    .style(iced::widget::button::text)
                    .padding([3, 6]),
            ]
            .spacing(6)
            .align_y(iced::Alignment::Center),
        )
        .style(move |_| iced::widget::container::Style {
            background: if i % 2 == 0 {
                Some(Background::Color(Palette::row_odd()))
            } else {
                None
            },
            ..Default::default()
        })
        .padding(iced::Padding {
            top: 2.0,
            right: 8.0,
            bottom: 2.0,
            left: 8.0,
        })
        .width(Length::Fill);
        col = col.push(row_el);
        if let Some(expanded) = form_value_viewer(tab, field, settings) {
            col = col.push(expanded);
        }
    }
    col = col.push(
        container(
            button(
                row![
                    text("+").size(13).color(Palette::accent()),
                    text(" Add field").size(11).color(Palette::text_muted()),
                ]
                .spacing(4)
                .align_y(iced::Alignment::Center),
            )
            .on_press(Message::Request(RequestMsg::FormFieldAdded))
            .style(iced::widget::button::text)
            .padding([6, 14]),
        )
        .width(Length::Fill),
    );
    crate::ui::components::scroll::vertical(crate::ui::theme::Palette::tokens(), col)
        .height(Length::Fill)
        .into()
}

/// The GraphQL completion menu: the schema candidates at the cursor,
/// in the app's own raised surface. Arrow keys and Enter are owned
/// by the body handler while it is up; clicking picks an item.
fn completion_popup<'a>(
    tab: &'a RequestTabState,
    t: &'static Tokens,
) -> Option<Element<'a, Message>> {
    use crate::ui::theme::{RADIUS_LG, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_SM};
    use iced::widget::scrollable;

    let overlay = &tab.gql_overlay;
    if !overlay.is_visible() {
        return None;
    }
    let position = overlay.position.unwrap_or_default();
    let mut list = column![].spacing(0);
    for (index, item) in overlay.items().into_iter().take(12).enumerate() {
        let selected = index == overlay.selected_index();
        list = list.push(
            button(text(item).size(TEXT_SM).color(t.text))
                .width(Length::Fill)
                .padding([SPACE_XS, SPACE_MD])
                .style(move |_, status| {
                    use iced::widget::button::Status;
                    iced::widget::button::Style {
                        background: (selected
                            || matches!(status, Status::Hovered | Status::Pressed))
                        .then_some(Background::Color(if selected {
                            t.accent_soft
                        } else {
                            t.hover
                        })),
                        text_color: t.text,
                        ..Default::default()
                    }
                })
                .on_press(Message::Request(RequestMsg::GraphQlOverlay(
                    crate::message::GraphQlOverlayMsg::Selected(index),
                ))),
        );
    }
    let menu = container(scrollable(list).height(Length::Shrink))
        .width(280.0)
        .padding(SPACE_XS)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.raised)),
            text_color: Some(t.text),
            border: Border {
                color: t.border,
                width: 1.0,
                radius: RADIUS_LG.into(),
            },
            shadow: iced::Shadow {
                color: t.shadow,
                offset: iced::Vector::new(0.0, 4.0),
                blur_radius: 16.0,
            },
            ..Default::default()
        });
    Some(
        container(column![
            Space::new().height(Length::Fixed((position.y + SPACE_LG).max(0.0))),
            row![Space::new().width(Length::Fixed(position.x.max(0.0))), menu,],
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .into(),
    )
}

/// Raw-file body: streamed from disk as `application/octet-stream`
/// (or the content type typed here), with optional tus resumable
/// upload when the endpoint supports it. Only the path is stored.
fn file_body_view(tab: &RequestTabState) -> Element<'_, Message> {
    let chosen = !tab.body_file_path.is_empty();
    let title = if chosen {
        tab.body_file_name.clone()
    } else {
        "No file chosen".to_owned()
    };
    let detail = if chosen {
        let size = tab
            .body_file_size
            .map(|size| nyawit_core::text::human_size(usize::try_from(size).unwrap_or(usize::MAX)))
            .unwrap_or_else(|| "size unknown".to_owned());
        format!(
            "{} · {size} · streamed from disk, never loaded into memory",
            tab.body_file_path
        )
    } else {
        "The file is streamed chunk by chunk at send time — a 100 GB file costs the same memory as a small one.".to_owned()
    };
    let tus_label = if tab.body_file_tus {
        "✓ Resumable upload (tus) when the endpoint supports it"
    } else {
        "Resumable upload (tus) when the endpoint supports it"
    };
    container(
        column![
            text("Raw file body").size(13).color(Palette::text()),
            text(title).size(12).color(Palette::accent()),
            text(detail).size(11).color(Palette::text_muted()),
            row![
                button(text("Choose file…").size(11).color(Palette::text()))
                    .on_press(Message::Request(RequestMsg::BodyFilePick))
                    .padding([5, 12]),
                iced::widget::text_input("application/octet-stream", &tab.body_file_mime)
                    .on_input(|mime| Message::Request(RequestMsg::BodyFileMimeChanged(mime)))
                    .size(11)
                    .width(Length::Fixed(240.0))
                    .padding([5, 8]),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
            button(text(tus_label).size(11).color(if tab.body_file_tus {
                Palette::accent()
            } else {
                Palette::text_muted()
            }))
            .on_press(Message::Request(RequestMsg::BodyFileTusToggled))
            .style(iced::widget::button::text)
            .padding([3, 0]),
            text("Progress, cancel and SHA-256 are shown while sending. If tus is not supported, the upload falls back to a plain streamed request.")
                .size(11)
                .color(Palette::text_subtle()),
        ]
        .spacing(8),
    )
    .padding([16, 16])
    .width(Length::Fill)
    .into()
}
