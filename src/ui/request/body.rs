use iced::{
    Background, Border, Element, Length,
    widget::{Space, button, checkbox, column, container, row, stack, text, text_input},
};

use crate::{
    domain::request::{BodyType, FormField, FormFieldType, RawBodyType},
    message::{GqlSubMsg, Message, RequestMsg, ToolsMsg},
    state::tabs::{GqlFeedKind, GqlSubStatus, RequestTabState},
    ui::{
        icons,
        request::variables::{self, VariableSettings},
        theme::{MONO, Palette, TEXT_CAPTION, Tokens},
        widgets::keyed_list::keyed_list,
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
                text("none").size(13).color(Palette::text()),
                text("This request sends no body. Pick a body type — form-data, x-www-form-urlencoded, raw, binary or GraphQL — from the menu at the end of the tab bar.")
                    .size(11)
                    .color(Palette::text_muted()),
            ]
            .spacing(6)
            .align_x(iced::Alignment::Center),
        )
        .center_x(Length::Fill)
        .padding([28, 24])
        .width(Length::Fill)
        .into(),

        BodyType::Raw(kind) => {
            let editor = variables::nyawit_editor(
                tab.body_editor
                    .view_with_variables(settings)
                    .map(|m| Message::Request(RequestMsg::BodyEdited(m))),
                &tab.body_editor,
                settings,
                variables::hover_message,
            );
            let mut chips = row![text("raw").size(11).color(Palette::text_muted())]
                .spacing(4)
                .align_y(iced::Alignment::Center);
            for raw in RawBodyType::ALL {
                chips = chips.push(chip(
                    raw.content_type(),
                    raw == kind,
                    Message::Request(RequestMsg::BodyTypeChanged(BodyType::Raw(raw))),
                ));
            }
            let mut pane = column![
                container(chips)
                    .padding([6, 8])
                    .width(Length::Fill)
                    .style(|_| iced::widget::container::Style {
                        background: Some(Background::Color(Palette::surface_high())),
                        ..Default::default()
                    }),
                container(editor).height(Length::Fill).width(Length::Fill),
            ]
            .spacing(0);
            if kind == RawBodyType::Json {
                pane = pane.push(
                    container(
                        text("// and /* */ comments are removed before sending")
                            .size(10)
                            .color(Palette::text_subtle()),
                    )
                    .padding([4, 8])
                    .width(Length::Fill),
                );
            }
            pane.height(Length::Fill).into()
        }

        BodyType::FormData => form_view(tab, settings, true),
        BodyType::UrlEncoded => form_view(tab, settings, false),

        BodyType::Binary => binary_view(tab),

        BodyType::GraphQL => graphql_view(tab, settings, t),
    }
}

/// A small selectable pill: the raw content types, the GraphQL protocol
/// and its actions all read as one family, never the default button bar.
fn chip(label: &'static str, selected: bool, msg: Message) -> Element<'static, Message> {
    button(text(label).size(11).color(if selected {
        Palette::accent()
    } else {
        Palette::text_muted()
    }))
    .on_press(msg)
    .style(move |_, status| iced::widget::button::Style {
        background: Some(Background::Color(if selected {
            Palette::accent_soft()
        } else if matches!(status, iced::widget::button::Status::Hovered) {
            Palette::hover()
        } else {
            Palette::surface_raised()
        })),
        text_color: if selected {
            Palette::accent()
        } else {
            Palette::text_muted()
        },
        border: Border {
            color: if selected {
                Palette::accent()
            } else {
                Palette::border_subtle()
            },
            width: 1.0,
            radius: 6.0.into(),
        },
        ..Default::default()
    })
    .padding([3, 8])
    .into()
}

/// GraphQL: Query over Variables, each clearly labelled, with the schema
/// actions on their own row so nothing squeezes or stacks.
fn graphql_view<'a>(
    tab: &'a RequestTabState,
    settings: &VariableSettings,
    t: &'static Tokens,
) -> Element<'a, Message> {
    let query_editor: Element<Message> = variables::nyawit_editor(
        tab.body_editor
            .view_with_variables(settings)
            .map(|m| Message::Request(RequestMsg::BodyEdited(m))),
        &tab.body_editor,
        settings,
        variables::hover_message,
    );
    // The completion menu floats over the query editor, driven by the
    // fetched schema.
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
        .style(|_, status| iced::widget::button::Style {
            background: Some(Background::Color(
                if matches!(status, iced::widget::button::Status::Hovered) {
                    Palette::hover()
                } else {
                    Palette::surface_raised()
                },
            )),
            text_color: Palette::text_muted(),
            border: Border {
                color: Palette::border_subtle(),
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        })
        .padding([3, 8]);

    let mut pane = column![
        container(
            row![
                text("GraphQL").size(11).color(Palette::text()),
                text("application/json")
                    .size(10)
                    .color(Palette::text_subtle()),
                Space::new().width(Length::Fill),
                chip(
                    "Schema explorer",
                    false,
                    Message::Tools(ToolsMsg::Opened {
                        tab: crate::state::tools::ToolsTab::GraphQl,
                        collection_id: None,
                    }),
                ),
                fetch,
            ]
            .spacing(6)
            .align_y(iced::Alignment::Center),
        )
        .padding([6, 8])
        .width(Length::Fill)
        .style(|_| iced::widget::container::Style {
            background: Some(Background::Color(Palette::surface_high())),
            ..Default::default()
        }),
        container(
            row![
                text("Query").size(11).color(Palette::text()),
                Space::new().width(Length::Fill),
                protocol_toggle(tab),
                subscribe_button(tab),
            ]
            .spacing(6)
            .align_y(iced::Alignment::Center),
        )
        .padding([5, 8])
        .width(Length::Fill),
        container(query)
            .height(Length::FillPortion(3))
            .width(Length::Fill),
        container(
            row![
                text("Variables").size(11).color(Palette::text()),
                text("JSON object").size(10).color(Palette::text_subtle()),
            ]
            .spacing(6)
            .align_y(iced::Alignment::Center),
        )
        .padding([5, 8])
        .width(Length::Fill),
        container(variables)
            .height(Length::FillPortion(2))
            .width(Length::Fill),
    ]
    .spacing(0);
    // The subscription feed takes its share only once a run exists, so a
    // plain query tab keeps the two-editor layout.
    if tab.gql_sub.feed_visible() {
        pane = pane.push(subscription_feed(tab));
    }
    pane.height(Length::Fill).into()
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

/// Section header above a split pane (the subscription feed).
fn pane_label(label: &'static str) -> Element<'static, Message> {
    container(text(label).size(11).color(Palette::text()))
        .padding([5, 8])
        .width(Length::Fill)
        .into()
}

/// The dialect toggle beside Subscribe: modern `graphql-ws` or the legacy
/// Apollo protocol. Locked while a run is live (it speaks the dialect it
/// started with).
fn protocol_toggle(tab: &RequestTabState) -> Element<'_, Message> {
    use nyawit_http::graphql_ws::GqlProtocol;
    let mut toggle = row![].spacing(4).align_y(iced::Alignment::Center);
    for protocol in [GqlProtocol::GraphqlWs, GqlProtocol::Legacy] {
        let selected = tab.gql_sub.protocol == protocol;
        let msg = (!tab.gql_sub.active && !selected)
            .then_some(Message::GraphQLSub(GqlSubMsg::ProtocolChanged(protocol)));
        toggle = toggle.push(
            button(text(protocol.label()).size(11).color(if selected {
                Palette::accent()
            } else {
                Palette::text_muted()
            }))
            .on_press_maybe(msg)
            .style(move |_, status| iced::widget::button::Style {
                background: Some(Background::Color(if selected {
                    Palette::accent_soft()
                } else if matches!(status, iced::widget::button::Status::Hovered) {
                    Palette::hover()
                } else {
                    Palette::surface_raised()
                })),
                text_color: if selected {
                    Palette::accent()
                } else {
                    Palette::text_muted()
                },
                border: Border {
                    color: if selected {
                        Palette::accent()
                    } else {
                        Palette::border_subtle()
                    },
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..Default::default()
            })
            .padding([3, 8]),
        );
    }
    toggle.into()
}

/// Subscribe/Stop for the document's subscription operation. A document
/// without one is refused by the handler with a feed error explaining
/// why, so the button is always offered in the GraphQL pane.
fn subscribe_button(tab: &RequestTabState) -> Element<'_, Message> {
    let (label, msg) = if tab.gql_sub.active {
        ("Stop", GqlSubMsg::Stop)
    } else {
        ("Subscribe", GqlSubMsg::Start)
    };
    let active = tab.gql_sub.active;
    button(text(label).size(11).color(if active {
        Palette::error()
    } else {
        Palette::accent()
    }))
    .on_press(Message::GraphQLSub(msg))
    .style(move |_, status| iced::widget::button::Style {
        background: Some(Background::Color(
            if matches!(status, iced::widget::button::Status::Hovered) {
                Palette::hover()
            } else {
                Palette::surface_raised()
            },
        )),
        text_color: if active {
            Palette::error()
        } else {
            Palette::accent()
        },
        border: Border {
            color: if active {
                Palette::error()
            } else {
                Palette::accent()
            },
            width: 1.0,
            radius: 6.0.into(),
        },
        ..Default::default()
    })
    .padding([3, 8])
    .into()
}

/// Feed entries the pane draws, newest last (the WS/SSE feed cap).
const FEED_SHOWN: usize = 200;

/// The subscription feed under the variables editor: a status line
/// (state, payload count, Clear) over the payloads received so far,
/// errors in the error colour and lifecycle notes muted.
fn subscription_feed(tab: &RequestTabState) -> Element<'_, Message> {
    let sub = &tab.gql_sub;
    let (label, status_color) = match &sub.status {
        GqlSubStatus::Idle => ("Stopped".to_owned(), Palette::text_muted()),
        GqlSubStatus::Connecting => ("Connecting…".to_owned(), Palette::accent()),
        GqlSubStatus::Connected => ("Subscribed".to_owned(), Palette::success()),
        GqlSubStatus::Reconnecting { attempt } => (
            format!("Reconnecting (attempt {attempt})…"),
            Palette::warning(),
        ),
        GqlSubStatus::Completed => ("Completed".to_owned(), Palette::text_muted()),
        GqlSubStatus::Error(reason) => (reason.clone(), Palette::error()),
    };
    let status_bar = container(
        row![
            icons::dot(status_color),
            text(label).size(TEXT_CAPTION).color(status_color),
            text(format!("{} received", sub.received))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle()),
            Space::new().width(Length::Fill),
            button(text("Clear").size(10).color(Palette::text_muted()))
                .on_press(Message::GraphQLSub(GqlSubMsg::ClearFeed))
                .style(iced::widget::button::text)
                .padding([2, 6]),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center),
    )
    .padding([4, 8]);

    let mut feed = column![].spacing(4).padding([8, 10]);
    let hidden = sub.feed.len().saturating_sub(FEED_SHOWN);
    if hidden > 0 {
        feed = feed.push(
            text(format!("{hidden} earlier messages not shown"))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle()),
        );
    }
    if sub.feed.is_empty() {
        feed = feed.push(
            container(
                text("Waiting for the first payload…")
                    .size(11)
                    .color(Palette::text_subtle()),
            )
            .padding([16, 0])
            .center_x(Length::Fill)
            .width(Length::Fill),
        );
    } else {
        feed = feed.push(
            keyed_list(sub.feed.newest(FEED_SHOWN).map(|(seq, entry)| {
                let (mark, color) = match entry.kind {
                    GqlFeedKind::Next => ("← next", Palette::success()),
                    GqlFeedKind::Error => ("← error", Palette::error()),
                    GqlFeedKind::Info => ("·", Palette::text_subtle()),
                };
                let row_el: Element<Message> = container(
                    column![
                        text(mark).size(TEXT_CAPTION).color(color),
                        text(entry.text.as_str())
                            .size(11)
                            .color(match entry.kind {
                                GqlFeedKind::Info => Palette::text_muted(),
                                _ => Palette::text(),
                            })
                            .font(MONO),
                    ]
                    .spacing(2),
                )
                .padding([6, 10])
                .style(move |_| iced::widget::container::Style {
                    background: Some(Background::Color(Palette::surface_high())),
                    border: Border {
                        color: Palette::border_subtle(),
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..Default::default()
                })
                .width(Length::Fill)
                .into();
                (seq, row_el)
            }))
            .spacing(4),
        );
    }

    column![
        pane_label("Subscription"),
        status_bar,
        crate::ui::components::scroll::vertical(Palette::tokens(), feed).height(Length::Fill),
    ]
    .spacing(0)
    .height(Length::FillPortion(3))
    .into()
}

/// form-data (`multipart`: text and file fields mixed) and
/// x-www-form-urlencoded (text only): one table, a checkbox per row for
/// whether it is sent, the field type, key, value and delete.
fn form_view<'a>(
    tab: &'a RequestTabState,
    settings: &VariableSettings,
    multipart: bool,
) -> Element<'a, Message> {
    let fields = &tab.form_fields;
    let mut col = column![
        container(
            row![
                text(if multipart {
                    "form-data"
                } else {
                    "x-www-form-urlencoded"
                })
                .size(11)
                .color(Palette::text()),
                text(if multipart {
                    "multipart/form-data"
                } else {
                    "application/x-www-form-urlencoded"
                })
                .size(10)
                .color(Palette::text_subtle()),
            ]
            .spacing(6)
            .align_y(iced::Alignment::Center),
        )
        .padding([6, 8])
        .width(Length::Fill)
        .style(|_| iced::widget::container::Style {
            background: Some(Background::Color(Palette::surface_high())),
            ..Default::default()
        }),
        container(
            row![
                Space::new().width(28),
                text("Type")
                    .size(10)
                    .color(Palette::text_subtle())
                    .width(52),
                text("Key")
                    .size(10)
                    .color(Palette::text_subtle())
                    .width(Length::FillPortion(2)),
                text("Value").size(10).color(Palette::text_subtle()),
            ]
            .spacing(6)
            .align_y(iced::Alignment::Center),
        )
        .padding([5, 8])
        .width(Length::Fill),
    ]
    .spacing(0);
    if fields.is_empty() {
        col = col.push(
            container(
                column![
                    text("No fields yet").size(12).color(Palette::text_muted()),
                    text(if multipart {
                        "Add a text field, or switch a row to File to upload files with it."
                    } else {
                        "Add key-value fields; they are sent URL-encoded."
                    })
                    .size(11)
                    .color(Palette::text_subtle()),
                ]
                .spacing(4)
                .align_x(iced::Alignment::Center),
            )
            .center_x(Length::Fill)
            .padding([20, 16])
            .width(Length::Fill),
        );
    }
    for (i, field) in fields.iter().enumerate() {
        let id = field.id.as_str();
        let is_file = multipart && field.field_type == FormFieldType::File;
        let accent = Palette::accent();
        let muted = Palette::text_muted();

        let check = checkbox(field.enabled)
            .on_toggle(move |_| {
                Message::Request(RequestMsg::FormFieldEnabledToggled(id.to_owned()))
            })
            .size(14)
            .spacing(0);
        let check = container(check).width(28).center_x(28);

        let type_btn: Element<Message> = if multipart {
            button(
                text(if is_file { "File" } else { "Text" })
                    .size(10)
                    .color(if is_file { accent } else { muted }),
            )
            .on_press(Message::Request(RequestMsg::FormFieldTypeToggled(
                id.to_owned(),
            )))
            .style(move |_, status| iced::widget::button::Style {
                background: Some(Background::Color(if is_file {
                    Palette::accent_soft()
                } else if matches!(status, iced::widget::button::Status::Hovered) {
                    Palette::hover()
                } else {
                    Palette::surface_raised()
                })),
                text_color: if is_file { accent } else { muted },
                border: Border {
                    color: if is_file {
                        accent
                    } else {
                        Palette::border_subtle()
                    },
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..Default::default()
            })
            .padding([2, 6])
            .width(52)
            .into()
        } else {
            container(text("Text").size(10).color(muted))
                .width(52)
                .padding([2, 6])
                .into()
        };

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
            button(text(label).size(11).color(Palette::text()))
                .on_press(Message::Request(RequestMsg::FormFieldPickFile(
                    id.to_owned(),
                )))
                .style(|_, s| iced::widget::button::Style {
                    background: Some(Background::Color(
                        if matches!(s, iced::widget::button::Status::Hovered) {
                            Palette::surface_raised()
                        } else {
                            Palette::surface_high()
                        },
                    )),
                    text_color: Palette::text(),
                    border: Border {
                        color: Palette::border_subtle(),
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..Default::default()
                })
                .padding([4, 10])
                .width(Length::FillPortion(3))
                .into()
        } else {
            crate::ui::request::cell::text_cell(
                "Value",
                &field.value,
                12.0,
                [4, 6],
                Length::FillPortion(3),
                move |s| Message::Request(RequestMsg::FormFieldValueChanged(id.to_owned(), s)),
                settings,
            )
        };

        let enabled = field.enabled;
        let row_el = container(
            row![
                check,
                type_btn,
                crate::ui::request::cell::text_cell(
                    "Key",
                    &field.key,
                    12.0,
                    [4, 6],
                    Length::FillPortion(2),
                    move |s| Message::Request(RequestMsg::FormFieldKeyChanged(id.to_owned(), s)),
                    settings,
                ),
                value_widget,
                preview_actions(tab, field),
                button(icons::close().size(10).color(Palette::text_muted()))
                    .on_press(Message::Request(RequestMsg::FormFieldRemoved(
                        id.to_owned(),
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
            text_color: (!enabled).then_some(Palette::text_subtle()),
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
            row![
                button(
                    row![
                        text("+").size(13).color(Palette::accent()),
                        text(" Add field").size(11).color(Palette::text()),
                    ]
                    .spacing(4)
                    .align_y(iced::Alignment::Center),
                )
                .on_press(Message::Request(RequestMsg::FormFieldAdded))
                .style(|_, status| iced::widget::button::Style {
                    background: Some(Background::Color(
                        if matches!(status, iced::widget::button::Status::Hovered) {
                            Palette::hover()
                        } else {
                            Palette::surface_raised()
                        },
                    )),
                    text_color: Palette::text(),
                    border: Border {
                        color: Palette::border_subtle(),
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..Default::default()
                })
                .padding([4, 10]),
                text("Unchecked rows are not sent.")
                    .size(10)
                    .color(Palette::text_subtle()),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
        )
        .padding([8, 8])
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

/// binary: one file as the whole body, byte for byte. A picked file is
/// streamed from its path (never loaded whole); a request imported with
/// inline bytes sends those. Content-Type is the file's MIME type or
/// `application/octet-stream`.
fn binary_view(tab: &RequestTabState) -> Element<'_, Message> {
    let binary = &tab.binary_body;
    let path = tab.body_file_path.as_str();
    let name = if !tab.body_file_name.is_empty() {
        Some(tab.body_file_name.as_str())
    } else {
        binary.file_name.as_deref()
    };
    let mime = if !tab.body_file_mime.is_empty() {
        tab.body_file_mime.as_str()
    } else {
        binary.mime_type.as_deref().unwrap_or("")
    };
    let pick = button(
        text(if name.is_some() {
            "Choose another file…"
        } else {
            "Choose file…"
        })
        .size(12)
        .color(Palette::text()),
    )
    .on_press(Message::Request(RequestMsg::BinaryPickFile))
    .padding([6, 14])
    .style(|_t, status| {
        let hovered = matches!(status, iced::widget::button::Status::Hovered);
        iced::widget::button::Style {
            background: Some(Background::Color(if hovered {
                Palette::hover()
            } else {
                Palette::surface_high()
            })),
            text_color: Palette::text(),
            border: Border {
                color: Palette::border(),
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        }
    });
    let mut content = column![
        text("binary").size(13).color(Palette::text()),
        text("One file sent as the whole request body, byte for byte — streamed from disk, never loaded into memory.")
            .size(11)
            .color(Palette::text_subtle()),
        Space::new().height(10),
    ]
    .spacing(4);
    if let Some(name) = name {
        let size = tab
            .body_file_size
            .map(|size| usize::try_from(size).unwrap_or(usize::MAX))
            .or_else(|| binary.byte_len());
        let label = match size {
            Some(bytes) => format!("{name} · {}", nyawit_core::text::human_size(bytes)),
            None => name.to_owned(),
        };
        content = content.push(
            row![
                icons::import().size(13).color(Palette::text_muted()),
                text(label).size(12).color(Palette::text()),
                button(text("Remove").size(11).color(Palette::text_muted()))
                    .on_press(Message::Request(RequestMsg::BinaryClear))
                    .padding([3, 8])
                    .style(iced::widget::button::text),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
        );
        if !path.is_empty() {
            content = content.push(text(path.to_owned()).size(11).color(Palette::text_subtle()));
        } else if binary.data.is_none() {
            content = content.push(
                text("Pick the file again to send it (its bytes aren't stored in the collection file).")
                    .size(11)
                    .color(Palette::warning()),
            );
        }
    } else {
        content = content.push(
            text("No file picked yet — sending now would fail with “no file”.")
                .size(11)
                .color(Palette::warning()),
        );
    }
    let tus_label = if tab.body_file_tus {
        "✓ Resumable upload (tus) when the endpoint supports it"
    } else {
        "Resumable upload (tus) when the endpoint supports it"
    };
    content = content
        .push(Space::new().height(8))
        .push(pick)
        .push(Space::new().height(14))
        .push(
            row![
                text("Content-Type").size(11).color(Palette::text_muted()),
                text_input("application/octet-stream", mime)
                    .on_input(|v| Message::Request(RequestMsg::BinaryMimeChanged(v)))
                    .size(12)
                    .padding([4, 8])
                    .width(Length::Fixed(280.0))
                    .style(crate::ui::styles::field_input),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
        )
        .push(
            text("Guessed from the file extension when picked; a Content-Type header row wins over this.")
                .size(11)
                .color(Palette::text_subtle()),
        )
        .push(Space::new().height(6))
        .push(
            button(text(tus_label).size(11).color(if tab.body_file_tus {
                Palette::accent()
            } else {
                Palette::text_muted()
            }))
            .on_press(Message::Request(RequestMsg::BodyFileTusToggled))
            .style(iced::widget::button::text)
            .padding([3, 0]),
        )
        .push(
            text("Progress, cancel and SHA-256 are shown while sending. If tus is not supported, the upload falls back to a plain streamed request.")
                .size(11)
                .color(Palette::text_subtle()),
        );
    container(content)
        .padding([16, 16])
        .width(Length::Fill)
        .into()
}
