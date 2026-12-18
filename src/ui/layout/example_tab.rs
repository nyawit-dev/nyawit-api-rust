//! A saved response example open read-only in the main area, as Bruno
//! shows it: breadcrumb and description with Edit Example / Try at the
//! top right, the request (method, URL, body) on the left, and the
//! saved response (body or headers, with its status) on the right.

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use crate::app::AppState;
use crate::domain::request::BodyType;
use crate::message::{Message, RequestMsg, ResponseMsg};
use crate::state::tabs::RequestTabState;
use crate::ui::components::button::{Size, Variant, button, button_with_icon};
use crate::ui::components::tab_bar::{Tab, TabBar};
use crate::ui::components::{scroll, tooltip, vhairline};
use crate::ui::icons;
use crate::ui::request::tabs::body_type_label;
use crate::ui::theme::{
    CONTROL_XL, HAIRLINE, ICON_SM, MONO, RADIUS_SM, RADIUS_XS, SPACE_LG, SPACE_MD, SPACE_XL,
    SPACE_XS, TEXT_CAPTION, TEXT_MD, TEXT_SM, Tokens, UI_FONT_MEDIUM,
};

pub(super) fn view<'a>(state: &'a AppState, t: &'a Tokens) -> Element<'a, Message> {
    let tab = state.tabs.active_tab();
    if tab.example.is_none() {
        return Space::new().into();
    }
    column![header(tab, t), panes(tab, t)]
        .height(Length::Fill)
        .into()
}

/// "Request / Example" and its description on the left; code, Edit
/// Example and Try on the right, as Bruno lays them out.
fn header<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let open = tab.example.as_ref().expect("example tab");
    let breadcrumb = row![
        text(open.request_name.as_str()).size(TEXT_MD),
        text(" / ").size(TEXT_MD).color(t.text_muted),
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
    let code = tooltip(
        t,
        button(t, "</>", Variant::Secondary, Size::Regular)
            .on_press(Message::Request(RequestMsg::ExportCurl)),
        "Generate code".to_owned(),
        None,
    );
    let edit = button_with_icon(
        t,
        icons::edit(),
        "Edit Example",
        Variant::Secondary,
        Size::Regular,
    )
    .on_press(Message::Response(ResponseMsg::ExampleEditOpened));
    let try_it = button_with_icon(t, icons::play(), "Try", Variant::Primary, Size::Regular)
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

fn panes<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    row![
        container(request_pane(tab, t))
            .width(Length::FillPortion(1))
            .height(Length::Fill),
        vhairline(t),
        container(response_pane(tab, t))
            .width(Length::FillPortion(1))
            .height(Length::Fill),
    ]
    .height(Length::Fill)
    .into()
}

/// The example's request: method badge and URL in a bordered box, then
/// its body under a "Body" label with the body type at the right.
fn request_pane<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let open = tab.example.as_ref().expect("example tab");
    let request = &open.example.request;
    let method = request.method.as_str();
    let badge = container(
        text(method)
            .size(TEXT_CAPTION)
            .font(MONO)
            .color(Color::WHITE),
    )
    .padding([2.0, SPACE_MD - 2.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(t.method_color(method))),
        border: Border {
            radius: RADIUS_XS.into(),
            ..Default::default()
        },
        ..Default::default()
    });
    let url_box = container(
        row![
            badge,
            text(request.url.as_str())
                .size(TEXT_MD)
                .wrapping(iced_core::text::Wrapping::None)
                .width(Length::Fill),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    )
    .height(CONTROL_XL)
    .padding([0.0, SPACE_MD])
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        border: Border {
            color: t.border,
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    });
    let body_type = if request.body_type == BodyType::None {
        "No Body".to_owned()
    } else {
        body_type_label(&request.body_type)
    };
    let body_head = row![
        text("Body").size(TEXT_MD).font(UI_FONT_MEDIUM),
        Space::new().width(Length::Fill),
        text(body_type).size(TEXT_SM).color(t.text_muted),
        icons::chevron_down().size(ICON_SM).color(t.text_muted),
    ]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    let body: Element<'a, Message> = if request.body.is_empty() {
        text("No Body").size(TEXT_MD).color(t.text_muted).into()
    } else {
        open.request_body_editor
            .view()
            .map(|m| Message::Response(ResponseMsg::ExampleRequestBodyEdited(m)))
    };
    container(
        column![
            url_box,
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

/// The example's response: Response / Headers tabs with the saved
/// status at the right, then the highlighted body or the header rows.
fn response_pane<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let open = tab.example.as_ref().expect("example tab");
    let response = &open.example.response;
    let status = if response.status_text.is_empty() {
        response.status.to_string()
    } else {
        format!("{} {}", response.status, response.status_text)
    };
    let bar = TabBar::new(t)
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
            text(status)
                .size(TEXT_SM)
                .font(UI_FONT_MEDIUM)
                .color(t.status_color(response.status)),
        );
    let content: Element<'a, Message> = if open.show_headers {
        headers(tab, t)
    } else if response.body.is_empty() {
        container(text("No Body").size(TEXT_MD).color(t.text_muted))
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

fn headers<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let open = tab.example.as_ref().expect("example tab");
    let rows = open.example.response.headers.iter().map(|header| {
        container(
            row![
                container(
                    text(header.key.as_str())
                        .size(TEXT_SM)
                        .font(MONO)
                        .color(t.accent_text),
                )
                .width(200.0)
                .padding([2.0, SPACE_XS]),
                container(
                    text(header.value.as_str())
                        .size(TEXT_SM)
                        .font(MONO)
                        .width(Length::Fill)
                        .wrapping(iced_core::text::Wrapping::WordOrGlyph),
                )
                .width(Length::Fill)
                .padding([2.0, SPACE_XS]),
            ]
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .padding([1.0, SPACE_XS])
        .width(Length::Fill)
        .into()
    });
    scroll::vertical(t, column(rows).padding([SPACE_XS, SPACE_MD]))
        .height(Length::Fill)
        .into()
}
