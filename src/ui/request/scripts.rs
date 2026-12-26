use iced::{
    Element, Length,
    widget::{Space, column, container, row, text},
};

use crate::{
    message::{Message, RequestMsg},
    state::tabs::RequestTabState,
    ui::{
        components::button as btn,
        styles,
        theme::{Palette, Tokens},
        widgets::nyawit_editor,
    },
};

pub fn view<'a>(
    tab: &'a RequestTabState,
    t: &'static Tokens,
    snippets: &[nyawit_extensions::Snippet],
) -> Element<'a, Message> {
    let pre_request: Element<Message> = tab
        .pre_request_editor
        .view()
        .map(|m| Message::Request(RequestMsg::PreRequestScriptEdited(m)));
    let test: Element<Message> = tab
        .test_editor
        .view()
        .map(|m| Message::Request(RequestMsg::TestScriptEdited(m)));

    let mut parts: Vec<Element<'a, Message>> = vec![
        script_section_header(
            "Pre-request Script",
            "JavaScript, as in Bruno · bru.getEnvVar(), req.setHeader(), await bru.sendRequest()",
        ),
        container(pre_request).height(Length::FillPortion(1)).into(),
        script_section_header(
            "Test Script",
            "JavaScript · test(name, () => { expect(res.status).to.equal(200); })",
        ),
    ];
    // Snippet Dasar (when installed and enabled): one click
    // inserts the snippet body at the test editor's cursor.
    if !snippets.is_empty() {
        let mut insert_row: Vec<Element<'a, Message>> = vec![
            text("Insert snippet:")
                .size(11)
                .color(Palette::text_muted())
                .into(),
        ];
        insert_row.extend(snippets.iter().map(|snippet| {
            btn::button(
                t,
                snippet.name.clone(),
                btn::Variant::Secondary,
                btn::Size::Compact,
            )
            .on_press(Message::Request(RequestMsg::TestScriptEdited(
                nyawit_editor::Msg::Paste(snippet.body.clone()),
            )))
            .into()
        }));
        parts.push(
            container(row(insert_row).spacing(6).align_y(iced::Alignment::Center))
                .padding([4, 10])
                .into(),
        );
    }
    parts.push(container(test).height(Length::FillPortion(1)).into());

    column(parts).spacing(0).height(Length::Fill).into()
}

fn script_section_header<'a>(title: &'a str, hint: &'a str) -> Element<'a, Message> {
    container(
        row![
            text(title).size(11).color(Palette::text_muted()),
            Space::new().width(Length::Fill),
            text(hint)
                .size(crate::ui::theme::TEXT_CAPTION)
                .color(Palette::text_subtle()),
        ]
        .align_y(iced::Alignment::Center)
        .padding([4, 10]),
    )
    .style(styles::section_header)
    .width(Length::Fill)
    .into()
}
