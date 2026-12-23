//! A saved response example in the main area, as Bruno shows it:
//! breadcrumb and description with `</>`, Edit Example and the orange
//! Try at the top right, the request (method, URL, body) on the left,
//! and the saved response (body or headers, with its status) on the
//! right. Edit Example switches the same panes to Bruno's inline edit
//! mode: name and description over editable query/headers/body on the
//! left and status/headers/body on the right, Cancel/Save on top.

use iced::widget::{Space, column, container, pick_list, row, text, text_editor, text_input};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use crate::app::AppState;
use crate::domain::request::{BodyType, HttpMethod, KeyValue};
use crate::message::{ExampleKvSection, KvField, LayoutMsg, Message, RequestMsg, ResponseMsg};
use crate::state::tabs::{ExampleEdit, RequestTabState};
use crate::ui::components::button::{BRUNO_ORANGE, Size, Variant, button, button_with_icon};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::tab_bar::{Tab, TabBar};
use crate::ui::components::{field, hairline, scroll, vhairline};
use crate::ui::icons;
use crate::ui::request::variables::{self, VariableSettings};
use crate::ui::theme::{
    CONTROL_XL, HAIRLINE, ICON_SM, MONO, RADIUS_SM, RADIUS_XS, REQUEST_PANE, SPACE_LG, SPACE_MD,
    SPACE_XL, SPACE_XS, TEXT_CAPTION, TEXT_MD, TEXT_SM, Tokens, UI_FONT, UI_FONT_MEDIUM,
};
use crate::ui::widgets::panel_splitter::{Orientation, pane_extent, panel_splitter};

pub(super) fn view<'a>(state: &'a AppState, t: &'a Tokens) -> Element<'a, Message> {
    let tab = state.tabs.active_tab();
    let Some(open) = &tab.example else {
        return Space::new().into();
    };
    let settings = state.variable_settings(Some(&open.collection_id));
    if let Some(edit) = &open.edit {
        return edit_view(state, tab, edit, settings, t);
    }
    column![
        header(tab, t),
        split_panes(
            state,
            t,
            {
                let settings = settings.clone();
                move || request_pane(tab, &settings, t)
            },
            move || response_pane(tab, &settings, t),
        )
    ]
    .height(Length::Fill)
    .into()
}

/// The split geometry the example tab shares with a request tab: the
/// saved direction picks the axis, the saved size on that axis picks
/// the request pane's extent.
fn split_geometry(
    side_by_side: bool,
    request_width: Option<f32>,
    request_height: Option<f32>,
    size: iced::Size,
) -> (Orientation, f32) {
    if side_by_side {
        (
            Orientation::SideBySide,
            pane_extent(
                request_width,
                REQUEST_PANE.width,
                size.width,
                Orientation::SideBySide,
            ),
        )
    } else {
        (
            Orientation::Stacked,
            pane_extent(
                request_height,
                REQUEST_PANE.height,
                size.height,
                Orientation::Stacked,
            ),
        )
    }
}

/// Request and response split exactly as a request tab splits them:
/// the saved direction (left/right or top/bottom), the saved pane
/// size on that axis, and the draggable splitter between them. The
/// example tab used to hard-code a 50/50 row, so the split direction
/// setting did nothing here.
fn split_panes<'a>(
    state: &'a AppState,
    t: &'a Tokens,
    request: impl Fn() -> Element<'a, Message> + 'a,
    response: impl Fn() -> Element<'a, Message> + 'a,
) -> Element<'a, Message> {
    let side_by_side = state.horizontal_layout;
    let prefs = state.window_prefs;
    iced::widget::responsive(move |size| {
        let (orientation, extent) = split_geometry(
            side_by_side,
            prefs.request_width,
            prefs.request_height,
            size,
        );
        // Clipped to their own bounds: the URL text never paints over
        // (or under) the response pane.
        let request = container(request()).clip(true);
        let response = container(response())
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
            panel_splitter(t, extent, orientation, |px| Message::Layout(
                LayoutMsg::RequestPaneResized(px)
            )),
        ]
        .into()
    })
    .into()
}

/// "Request / Example" and its description on the left; `</>`, Edit
/// Example and Try on the right, as Bruno lays them out.
fn header<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let open = tab.example.as_ref().expect("example tab");
    let breadcrumb = row![
        text(open.request_name.as_str()).size(TEXT_MD),
        text(crate::i18n::tr(" / "))
            .size(TEXT_MD)
            .color(t.text_muted),
        text(open.example.name.as_str())
            .size(TEXT_MD)
            .font(UI_FONT_MEDIUM),
    ]
    .align_y(Alignment::Center);
    let mut title = column![breadcrumb].spacing(SPACE_XS);
    if !open.example.description.is_empty() {
        title = title.push(
            text(open.example.description.as_str())
                .size(TEXT_SM)
                .color(t.text_muted),
        );
    }
    let code = button(t, "</>", Variant::Secondary, Size::Regular)
        .on_press(Message::Request(RequestMsg::ExportCurl));
    let edit = button_with_icon(
        t,
        icons::edit(),
        "Edit Example",
        Variant::Secondary,
        Size::Regular,
    )
    .on_press(Message::Response(ResponseMsg::ExampleEditOpened));
    let try_it = button_with_icon(t, icons::play(), "Try", Variant::Bruno, Size::Regular)
        .on_press(Message::Response(ResponseMsg::ExampleTried));
    container(
        row![title, Space::new().width(Length::Fill), code, edit, try_it]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: SPACE_LG,
        right: SPACE_XL,
        bottom: SPACE_MD,
        left: SPACE_XL,
    })
    .width(Length::Fill)
    .into()
}

fn method_badge<'a>(t: &'a Tokens, method: &str) -> Element<'a, Message> {
    let method = method.to_owned();
    container(
        text(method.clone())
            .size(TEXT_CAPTION)
            .font(MONO)
            .color(Color::WHITE),
    )
    .padding([2.0, SPACE_MD - 2.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(t.method_color(&method))),
        border: Border {
            radius: RADIUS_XS.into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .into()
}

fn url_box<'a>(t: &'a Tokens, content: Element<'a, Message>) -> Element<'a, Message> {
    // Clipped to the box: the read-only URL is a no-wrap text, which
    // iced draws at its full text width; without a clip it painted
    // straight across the splitter into the response pane whenever
    // the request pane was narrower than the URL.
    container(content)
        .clip(true)
        .height(CONTROL_XL)
        .padding([0.0, SPACE_MD])
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .style(move |_| container::Style {
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        })
        .into()
}

/// The example's request: method badge and URL in a bordered box, then
/// its body under a "Body" label with the body type at the right.
fn request_pane<'a>(
    tab: &'a RequestTabState,
    settings: &VariableSettings,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let open = tab.example.as_ref().expect("example tab");
    let request = &open.example.request;
    let url = url_box(
        t,
        row![
            method_badge(t, request.method.as_str()),
            variables::read_only(
                &request.url,
                UI_FONT,
                TEXT_MD,
                t.text,
                iced_core::text::Wrapping::None,
                settings,
                variables::hover_message,
            ),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center)
        .into(),
    );
    let body_head = row![
        text(crate::i18n::tr("Body"))
            .size(TEXT_MD)
            .font(UI_FONT_MEDIUM),
        Space::new().width(Length::Fill),
        text(body_type_label(&request.body_type))
            .size(TEXT_SM)
            .color(t.text_muted),
        icons::chevron_down().size(ICON_SM).color(t.text_muted),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    let body: Element<'a, Message> = if request.body.is_empty() {
        text(crate::i18n::tr("No Body"))
            .size(TEXT_MD)
            .color(t.text_muted)
            .into()
    } else {
        variables::nyawit_editor(
            open.request_body_editor
                .view_with_variables(settings)
                .map(|m| Message::Response(ResponseMsg::ExampleRequestBodyEdited(m))),
            &open.request_body_editor,
            settings,
            variables::hover_message,
        )
    };
    container(
        column![
            url,
            body_head,
            container(body).width(Length::Fill).height(Length::Fill),
        ]
        .spacing(SPACE_LG)
        .height(Length::Fill),
    )
    .padding(Padding {
        top: SPACE_MD,
        right: SPACE_LG,
        bottom: SPACE_LG,
        left: SPACE_XL,
    })
    .height(Length::Fill)
    .into()
}

/// Bruno's body-type names on the example surfaces.
fn body_type_label(kind: &BodyType) -> &'static str {
    match kind {
        BodyType::None => crate::i18n::tr("No Body"),
        BodyType::Json => "JSON",
        BodyType::Text => crate::i18n::tr("TEXT"),
        BodyType::FormData => crate::i18n::tr("Multipart Form"),
        BodyType::GraphQL => "GraphQL",
        BodyType::File => "File",
        BodyType::Binary => "Binary / File",
    }
}

fn body_type_of(label: &str) -> BodyType {
    match label {
        "JSON" => BodyType::Json,
        "TEXT" => BodyType::Text,
        "Multipart Form" => BodyType::FormData,
        "GraphQL" => BodyType::GraphQL,
        "Binary / File" => BodyType::Binary,
        _ => BodyType::None,
    }
}

/// The example's response: Response / Headers tabs with the saved
/// status (Bruno's database mark before it) at the right, then the
/// highlighted body or the Key/Value header table.
fn response_pane<'a>(
    tab: &'a RequestTabState,
    settings: &VariableSettings,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let open = tab.example.as_ref().expect("example tab");
    let response = &open.example.response;
    let status = if response.status_text.is_empty() {
        response.status.to_string()
    } else {
        format!("{} {}", response.status, response.status_text)
    };
    let bar = TabBar::new(t)
        .indicator(BRUNO_ORANGE)
        .tab(
            Tab::new(
                "Response",
                Message::Response(ResponseMsg::ExamplePaneSelected(false)),
            )
            .active(!open.show_headers),
        )
        .tab(
            Tab::new(
                "Headers",
                Message::Response(ResponseMsg::ExamplePaneSelected(true)),
            )
            .active(open.show_headers)
            .count(response.headers.len()),
        )
        .trailing(
            row![
                icons::database().size(ICON_SM).color(t.text_muted),
                text(status)
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.status_color(response.status)),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        );
    let content: Element<'a, Message> = if open.show_headers {
        headers_table(t, &response.headers, settings)
    } else if response.body.is_empty() {
        container(
            text(crate::i18n::tr("No Body"))
                .size(TEXT_MD)
                .color(t.text_muted),
        )
        .padding([SPACE_MD, SPACE_LG])
        .into()
    } else {
        tab.response_editor
            .view()
            .map(|m| Message::Response(ResponseMsg::ViewerEdited(m)))
    };
    column![
        bar,
        container(content).width(Length::Fill).height(Length::Fill)
    ]
    .height(Length::Fill)
    .into()
}

/// Bruno's read-only header table: a shaded Key | Value head over
/// bordered rows.
fn headers_table<'a>(
    t: &'a Tokens,
    headers: &'a [KeyValue],
    settings: &VariableSettings,
) -> Element<'a, Message> {
    let cell = |value: &'a str, muted: bool| {
        let content: Element<'a, Message> = if muted {
            text(value)
                .size(TEXT_SM)
                .color(t.text_muted)
                .wrapping(iced_core::text::Wrapping::WordOrGlyph)
                .into()
        } else {
            variables::read_only(
                value,
                UI_FONT,
                TEXT_SM,
                t.text,
                iced_core::text::Wrapping::WordOrGlyph,
                settings,
                variables::hover_message,
            )
        };
        container(content)
            .padding([SPACE_MD - 2.0, SPACE_LG])
            .width(Length::Fill)
    };
    let mut rows = column![
        container(
            row![
                cell(crate::i18n::tr("Key"), true),
                vhairline(t),
                cell(crate::i18n::tr("Value"), true)
            ]
            .align_y(Alignment::Center),
        )
        .style(move |_| container::Style {
            background: Some(Background::Color(t.hover)),
            ..Default::default()
        })
    ];
    for header in headers {
        rows = rows.push(hairline(t));
        rows = rows.push(
            row![
                cell(header.key.as_str(), false),
                vhairline(t),
                cell(header.value.as_str(), false)
            ]
            .align_y(Alignment::Center),
        );
    }
    let table = container(rows).style(move |_| container::Style {
        border: Border {
            color: t.border,
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    });
    scroll::vertical(
        t,
        container(table).padding(Padding {
            top: SPACE_LG,
            right: SPACE_LG,
            bottom: SPACE_LG,
            left: SPACE_LG,
        }),
    )
    .height(Length::Fill)
    .into()
}

// ── Bruno's inline Edit Example ─────────────────────────────────────

fn edit_view<'a>(
    state: &'a AppState,
    tab: &'a RequestTabState,
    edit: &'a ExampleEdit,
    settings: VariableSettings,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let open = tab.example.as_ref().expect("example tab");
    let name = text_input(crate::i18n::tr("Example Name"), &edit.name)
        .on_input(|s| Message::Response(ResponseMsg::ExampleEditNameChanged(s)))
        .size(TEXT_MD)
        .padding([SPACE_MD - 2.0, SPACE_LG])
        .style(move |_, status| field::field(t, status))
        .width(Length::Fill);
    let cancel = button(t, "Cancel", Variant::Secondary, Size::Regular)
        .on_press(Message::Response(ResponseMsg::ExampleEditCancelled));
    let save = button_with_icon(t, icons::save(), "Save", Variant::Bruno, Size::Regular)
        .on_press(Message::Response(ResponseMsg::ExampleEditSaved));
    let description = text_editor(&edit.description_editor)
        .on_action(|action| Message::Response(ResponseMsg::ExampleEditDescriptionEdited(action)))
        .placeholder(crate::i18n::tr("Description"))
        .size(TEXT_MD)
        .padding([SPACE_MD - 2.0, SPACE_LG])
        .height(72.0)
        .style(move |_, status| plain_editor(t, status));
    let head = container(
        column![
            row![name, cancel, save]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            row![
                container(description).width(Length::Fill),
                Space::new().width(196.0),
            ]
            .spacing(SPACE_MD),
        ]
        .spacing(SPACE_MD),
    )
    .padding(Padding {
        top: SPACE_LG,
        right: SPACE_XL,
        bottom: SPACE_LG,
        left: SPACE_XL,
    })
    .width(Length::Fill);
    column![
        head,
        hairline(t),
        split_panes(
            state,
            t,
            {
                let settings = settings.clone();
                move || edit_request_pane(edit, &settings, t)
            },
            move || edit_response_pane(tab, edit, open.show_headers, &settings, t)
        ),
    ]
    .height(Length::Fill)
    .into()
}

fn edit_request_pane<'a>(
    edit: &'a ExampleEdit,
    settings: &VariableSettings,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let method = pick_list(
        HttpMethod::all().to_vec(),
        Some(edit.method.clone()),
        |method| Message::Response(ResponseMsg::ExampleEditMethodChanged(method)),
    )
    .text_size(TEXT_CAPTION)
    .font(MONO)
    .width(64)
    .padding([3, 8])
    .style(move |_, _| iced::widget::pick_list::Style {
        text_color: Color::WHITE,
        placeholder_color: Color::WHITE,
        handle_color: Color::WHITE,
        background: Background::Color(t.method_color(edit.method.as_str())),
        border: Border {
            radius: RADIUS_XS.into(),
            ..Default::default()
        },
    });
    let url = text_input("URL", &edit.url)
        .on_input(|s| Message::Response(ResponseMsg::ExampleEditUrlChanged(s)))
        .size(TEXT_MD)
        .padding([2.0, SPACE_XS])
        .style(move |_, status| field::cell(t, status))
        .width(Length::Fill);
    let url = variables::input(
        url,
        &edit.url,
        UI_FONT,
        TEXT_MD,
        Padding {
            top: 2.0,
            right: SPACE_XS,
            bottom: 2.0,
            left: SPACE_XS,
        },
        settings,
        variables::hover_message,
    );
    let url = url_box(
        t,
        row![method, url]
            .spacing(SPACE_MD)
            .align_y(Alignment::Center)
            .into(),
    );
    let body_type = pick_list(
        vec!["No Body", "JSON", "TEXT", "Multipart Form", "GraphQL"],
        Some(body_type_label(&edit.body_type)),
        |label: &str| {
            Message::Response(ResponseMsg::ExampleEditBodyTypeChanged(body_type_of(label)))
        },
    )
    .text_size(TEXT_SM)
    .padding([2, 6])
    .style(move |_, _| iced::widget::pick_list::Style {
        text_color: BRUNO_ORANGE,
        placeholder_color: BRUNO_ORANGE,
        handle_color: t.text_muted,
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
    });
    let body: Element<'a, Message> = if edit.body_type == BodyType::None {
        text(crate::i18n::tr("No Body"))
            .size(TEXT_MD)
            .color(t.text_muted)
            .into()
    } else {
        container(variables::nyawit_editor(
            edit.request_body_editor
                .view_with_variables(settings)
                .map(|m| Message::Response(ResponseMsg::ExampleEditRequestBodyEdited(m))),
            &edit.request_body_editor,
            settings,
            variables::hover_message,
        ))
        .height(160.0)
        .into()
    };
    let content = column![
        url,
        section_label(t, crate::i18n::tr("Query parameters")),
        kv_section(
            t,
            edit,
            ExampleKvSection::Params,
            "Name",
            &edit.params,
            settings
        ),
        section_label(t, crate::i18n::tr("Headers")),
        kv_section(
            t,
            edit,
            ExampleKvSection::RequestHeaders,
            "Key",
            &edit.headers,
            settings,
        ),
        row![
            text(crate::i18n::tr("Body"))
                .size(TEXT_MD)
                .font(UI_FONT_MEDIUM),
            Space::new().width(Length::Fill),
            body_type,
        ]
        .align_y(Alignment::Center),
        body,
    ]
    .spacing(SPACE_LG);
    scroll::vertical(
        t,
        container(content).padding(Padding {
            top: SPACE_LG,
            right: SPACE_LG,
            bottom: SPACE_LG,
            left: SPACE_XL,
        }),
    )
    .height(Length::Fill)
    .into()
}

fn edit_response_pane<'a>(
    _tab: &'a RequestTabState,
    edit: &'a ExampleEdit,
    show_headers: bool,
    settings: &VariableSettings,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let statuses: Vec<String> = [
        (200, "OK"),
        (201, "Created"),
        (202, "Accepted"),
        (204, "No Content"),
        (301, "Moved Permanently"),
        (302, "Found"),
        (304, "Not Modified"),
        (400, "Bad Request"),
        (401, "Unauthorized"),
        (403, "Forbidden"),
        (404, "Not Found"),
        (405, "Method Not Allowed"),
        (409, "Conflict"),
        (422, "Unprocessable Entity"),
        (429, "Too Many Requests"),
        (500, "Internal Server Error"),
        (502, "Bad Gateway"),
        (503, "Service Unavailable"),
    ]
    .into_iter()
    .map(|(code, text)| format!("{code} {text}"))
    .collect();
    let current = if edit.status_text.is_empty() {
        edit.status.to_string()
    } else {
        format!("{} {}", edit.status, edit.status_text)
    };
    let status = pick_list(statuses, Some(current), |label: String| {
        Message::Response(ResponseMsg::ExampleEditStatusChanged(label))
    })
    .text_size(TEXT_SM)
    .padding([5, 10])
    .style(crate::ui::styles::pick_list)
    .width(220);
    let bar = TabBar::new(t)
        .indicator(BRUNO_ORANGE)
        .tab(
            Tab::new(
                "Response",
                Message::Response(ResponseMsg::ExamplePaneSelected(false)),
            )
            .active(!show_headers),
        )
        .tab(
            Tab::new(
                "Headers",
                Message::Response(ResponseMsg::ExamplePaneSelected(true)),
            )
            .active(show_headers)
            .count(edit.response_headers.len()),
        )
        .trailing(
            row![icons::database().size(ICON_SM).color(t.text_muted), status]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
        );
    let content: Element<'a, Message> = if show_headers {
        scroll::vertical(
            t,
            container(kv_section(
                t,
                edit,
                ExampleKvSection::ResponseHeaders,
                "Key",
                &edit.response_headers,
                settings,
            ))
            .padding(Padding {
                top: SPACE_LG,
                right: SPACE_LG,
                bottom: SPACE_LG,
                left: SPACE_LG,
            }),
        )
        .height(Length::Fill)
        .into()
    } else {
        edit.response_body_editor
            .view()
            .map(|m| Message::Response(ResponseMsg::ExampleEditResponseBodyEdited(m)))
    };
    column![
        bar,
        container(content).width(Length::Fill).height(Length::Fill)
    ]
    .height(Length::Fill)
    .into()
}

fn section_label<'a>(t: &'a Tokens, label: &'a str) -> Element<'a, Message> {
    let _ = t;
    text(label).size(TEXT_MD).font(UI_FONT_MEDIUM).into()
}

/// One edit-mode table (query, request headers, response headers)
/// with its Bulk Edit link, as Bruno lays them out.
fn kv_section<'a>(
    t: &'a Tokens,
    edit: &'a ExampleEdit,
    section: ExampleKvSection,
    key_label: &'a str,
    rows: &'a [KeyValue],
    settings: &VariableSettings,
) -> Element<'a, Message> {
    let bulk_open = edit.bulk.as_ref().is_some_and(|(open, _)| *open == section);
    let bulk_link = row![
        Space::new().width(Length::Fill),
        button(t, "Bulk Edit", Variant::Ghost, Size::Compact).on_press(Message::Response(
            ResponseMsg::ExampleEditBulkToggled(section)
        )),
    ]
    .align_y(Alignment::Center);
    if bulk_open {
        let bulk_text = edit.bulk.as_ref().expect("bulk editor").1.text();
        let editor = variables::highlight(
            text_editor(&edit.bulk.as_ref().expect("bulk editor").1)
                .on_action(move |action| {
                    Message::Response(ResponseMsg::ExampleEditBulkEdited(section, action))
                })
                .size(TEXT_SM)
                .font(MONO)
                .padding([SPACE_MD - 2.0, SPACE_LG])
                .height(160.0),
            settings,
        )
        .style(move |_, status| plain_editor(t, status));
        let editor = variables::text_editor(
            editor,
            &bulk_text,
            variables::TextEditorGeometry {
                font: MONO,
                size: TEXT_SM,
                padding: Padding {
                    top: SPACE_MD - 2.0,
                    right: SPACE_LG,
                    bottom: SPACE_MD - 2.0,
                    left: SPACE_LG,
                },
                wrapping: true,
            },
            settings,
            variables::hover_message,
        );
        return column![editor, bulk_link].spacing(SPACE_XS).into();
    }
    let head_cell = |label: &'a str| {
        container(text(label).size(TEXT_SM).color(t.text_muted))
            .padding([SPACE_MD - 2.0, SPACE_LG])
            .width(Length::Fill)
    };
    let mut table = column![
        container(
            row![
                container(head_cell(key_label)).width(Length::FillPortion(1)),
                vhairline(t),
                container(head_cell(crate::i18n::tr("Value"))).width(Length::FillPortion(1)),
                Space::new().width(56.0),
            ]
            .align_y(Alignment::Center),
        )
        .style(move |_| container::Style {
            background: Some(Background::Color(t.hover)),
            ..Default::default()
        })
    ];
    for row_data in rows {
        table = table.push(hairline(t));
        table = table.push(kv_row(t, section, key_label, row_data, settings));
    }
    table = table.push(hairline(t));
    table = table.push(placeholder_row(t, section, key_label, settings));
    let table = container(table).style(move |_| container::Style {
        border: Border {
            color: t.border,
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    });
    column![table, bulk_link].spacing(SPACE_XS).into()
}

fn kv_cell<'a>(
    t: &'a Tokens,
    placeholder: &'a str,
    value: &'a str,
    on_input: impl Fn(String) -> Message + 'a,
    settings: &VariableSettings,
) -> Element<'a, Message> {
    let input = text_input(placeholder, value)
        .on_input(on_input)
        .size(TEXT_SM)
        .font(MONO)
        .padding([SPACE_MD - 2.0, SPACE_LG])
        .style(move |_, status| field::cell(t, status))
        .width(Length::Fill);
    variables::input(
        input,
        value,
        MONO,
        TEXT_SM,
        Padding {
            top: SPACE_MD - 2.0,
            right: SPACE_LG,
            bottom: SPACE_MD - 2.0,
            left: SPACE_LG,
        },
        settings,
        variables::hover_message,
    )
}

fn kv_row<'a>(
    t: &'a Tokens,
    section: ExampleKvSection,
    key_label: &'a str,
    row_data: &'a KeyValue,
    settings: &VariableSettings,
) -> Element<'a, Message> {
    let key_id = row_data.id.clone();
    let value_id = row_data.id.clone();
    let remove_id = row_data.id.clone();
    row![
        container(kv_cell(
            t,
            key_label,
            &row_data.key,
            move |value| {
                Message::Response(ResponseMsg::ExampleEditKvChanged {
                    section,
                    id: key_id.clone(),
                    field: KvField::Key,
                    value,
                })
            },
            settings
        ))
        .width(Length::FillPortion(1)),
        vhairline(t),
        container(kv_cell(
            t,
            "Value",
            &row_data.value,
            move |value| {
                Message::Response(ResponseMsg::ExampleEditKvChanged {
                    section,
                    id: value_id.clone(),
                    field: KvField::Value,
                    value,
                })
            },
            settings
        ))
        .width(Length::FillPortion(1)),
        container(
            icon_button(t, icons::trash(), IconSize::Small).on_press(Message::Response(
                ResponseMsg::ExampleEditKvRemoved(section, remove_id),
            )),
        )
        .width(56.0)
        .center_x(56.0),
    ]
    .align_y(Alignment::Center)
    .into()
}

fn placeholder_row<'a>(
    t: &'a Tokens,
    section: ExampleKvSection,
    key_label: &'a str,
    settings: &VariableSettings,
) -> Element<'a, Message> {
    row![
        container(kv_cell(
            t,
            key_label,
            "",
            move |value| {
                Message::Response(ResponseMsg::ExampleEditKvAppended {
                    section,
                    field: KvField::Key,
                    value,
                })
            },
            settings
        ))
        .width(Length::FillPortion(1)),
        vhairline(t),
        container(kv_cell(
            t,
            "Value",
            "",
            move |value| {
                Message::Response(ResponseMsg::ExampleEditKvAppended {
                    section,
                    field: KvField::Value,
                    value,
                })
            },
            settings
        ))
        .width(Length::FillPortion(1)),
        Space::new().width(56.0),
    ]
    .align_y(Alignment::Center)
    .into()
}

/// A plain textarea (Bruno's description and Bulk Edit boxes): field
/// background and border, no line numbers or code colours.
fn plain_editor(t: &Tokens, status: text_editor::Status) -> text_editor::Style {
    let focused = matches!(status, text_editor::Status::Focused { .. });
    text_editor::Style {
        background: Background::Color(t.raised),
        border: Border {
            color: if focused { t.accent } else { t.border },
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        placeholder: t.text_muted,
        value: t.text,
        selection: field::selection(t),
    }
}

#[cfg(test)]
mod split_tests {
    use super::*;

    #[test]
    fn example_split_follows_the_saved_direction() {
        let size = iced::Size::new(1000.0, 700.0);
        // Left/right: the saved request width decides the extent.
        let (orientation, extent) = split_geometry(true, Some(420.0), Some(260.0), size);
        assert_eq!(orientation, Orientation::SideBySide);
        assert_eq!(extent, 420.0);
        // Top/bottom: the saved request height decides it instead —
        // the example tab used to ignore this and stay side by side.
        let (orientation, extent) = split_geometry(false, Some(420.0), Some(260.0), size);
        assert_eq!(orientation, Orientation::Stacked);
        assert_eq!(extent, 260.0);
    }

    #[test]
    fn an_extreme_saved_size_never_squeezes_the_example_panes() {
        let size = iced::Size::new(1000.0, 700.0);
        // The reported screenshot: a tiny saved width left the example
        // request pane a sliver and its URL painted across the splitter
        // into the response pane (the clip now stops that at any width;
        // this clamp also keeps the pane readable).
        assert_eq!(split_geometry(true, Some(50.0), None, size).1, 320.0);
        assert_eq!(split_geometry(true, Some(950.0), None, size).1, 720.0);
        assert_eq!(split_geometry(false, None, Some(35.0), size).1, 240.0);
        assert_eq!(split_geometry(false, None, Some(665.0), size).1, 500.0);
        // A narrow area shrinks both minima in proportion, no overflow.
        let narrow = iced::Size::new(400.0, 330.0);
        let extent = split_geometry(true, Some(50.0), None, narrow).1;
        assert!((extent - 320.0 * 400.0 / 600.0).abs() < 0.01);
        let extent = split_geometry(false, None, Some(35.0), narrow).1;
        assert!((extent - 240.0 * 330.0 / 440.0).abs() < 0.01);
    }

    #[test]
    fn example_split_defaults_match_a_request_tab() {
        let size = iced::Size::new(1000.0, 700.0);
        assert_eq!(split_geometry(true, None, None, size).1, REQUEST_PANE.width);
        assert_eq!(
            split_geometry(false, None, None, size).1,
            REQUEST_PANE.height
        );
    }
}
