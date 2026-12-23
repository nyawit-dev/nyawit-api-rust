//! The request Settings tab, where Bruno edits a request's tags:
//! type a tag, Enter makes it a chip, the chip's × removes it. The
//! description (`info.description`) sits under it, then the request's
//! network settings (Bruno's `settings:` block). Folder tags are
//! inherited by the runner/docs filter, as in Bruno; the hint says so.

use iced::widget::{column, container, row, text, text_input};
use iced::{Alignment, Element, Length};

use crate::message::{Message, RequestMsg};
use crate::state::tabs::RequestTabState;
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::field;
use crate::ui::components::scroll;
use crate::ui::theme::{Palette, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_MD, TEXT_SM, Tokens};

/// A tags editor shared by request Settings and the folder/collection
/// settings dialog: chips with ×, plus the input (Enter adds).
pub fn tags_editor<'a>(
    t: &'a Tokens,
    placeholder: &'a str,
    tags: &'a [String],
    input: &'a str,
    on_input: impl Fn(String) -> Message + 'a,
    on_add: Message,
    on_remove: impl Fn(usize) -> Message + 'a,
) -> Element<'a, Message> {
    let mut chips = row![].spacing(SPACE_XS).align_y(Alignment::Center);
    for (index, tag) in tags.iter().enumerate() {
        chips = chips.push(
            container(
                row![
                    text(tag.clone()).size(TEXT_SM),
                    button(t, "×", Variant::Ghost, Size::Compact).on_press(on_remove(index)),
                ]
                .spacing(2)
                .align_y(Alignment::Center),
            )
            .padding([2, 6])
            .style(crate::ui::styles::chip),
        );
    }
    column![
        chips,
        row![
            text_input(placeholder, input)
                .on_input(on_input)
                .on_submit(on_add.clone())
                .size(TEXT_MD)
                .padding([6, 8])
                .style(move |_, status| field::field(t, status))
                .width(Length::FillPortion(1)),
            button(t, "Add tag", Variant::Ghost, Size::Compact).on_press(on_add),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD)
    .into()
}

pub fn view<'a>(tab: &'a RequestTabState, t: &'static Tokens) -> Element<'a, Message> {
    let col = column![
        text("Configure request settings for this item.")
            .size(TEXT_MD)
            .color(Palette::text_muted()),
        text("Tags").size(TEXT_SM).color(Palette::text_muted()),
        tags_editor(
            t,
            "e.g. Production ready",
            &tab.tags,
            &tab.tag_input,
            |value| Message::Request(RequestMsg::TagInputChanged(value)),
            Message::Request(RequestMsg::TagAdded),
            |index| Message::Request(RequestMsg::TagRemoved(index)),
        ),
        text("Folder tags are inherited: the runner and docs filters match this request by its own tags plus its folders', as in Bruno.")
            .size(TEXT_SM)
            .color(Palette::text_muted()),
        text("Description").size(TEXT_SM).color(Palette::text_muted()),
        text_input("Short description", &tab.description)
            .on_input(|value| Message::Request(RequestMsg::DescriptionChanged(value)))
            .size(TEXT_MD)
            .padding([6, 8])
            .style(move |_, status| field::field(t, status))
            .width(Length::Fill),
        network_section(tab, t),
    ]
    .spacing(SPACE_MD)
    .padding(SPACE_LG);
    scroll::vertical(t, col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The per-request network settings: Bruno's `followRedirects`,
/// `maxRedirects` and `encodeUrl`, plus TLS verification and a proxy
/// override for this request alone.
fn network_section<'a>(tab: &'a RequestTabState, t: &'static Tokens) -> Element<'a, Message> {
    let network = &tab.network;
    let label = |text_: &'static str| text(text_).size(TEXT_MD).color(t.text);
    let hint = |text_: &'static str| {
        text(text_)
            .size(TEXT_SM)
            .color(Palette::text_muted())
            .width(Length::Fill)
    };
    let input = |placeholder: &'static str,
                 value: &'a str,
                 on_input: fn(String) -> RequestMsg,
                 width: f32|
     -> Element<'a, Message> {
        text_input(placeholder, value)
            .on_input(move |value| Message::Request(on_input(value)))
            .size(TEXT_MD)
            .padding([6, 8])
            .style(move |_, status| field::field(t, status))
            .width(width)
            .into()
    };
    let verify_label = match network.verify_tls {
        None => "Inherit app setting",
        Some(true) => "Verify",
        Some(false) => "Don't verify",
    };
    column![
        text("Network").size(TEXT_SM).color(Palette::text_muted()),
        row![
            column![
                label("Follow redirects"),
                hint("Follow 301/302/303/307/308 responses (followRedirects)."),
            ]
            .width(Length::Fill),
            crate::ui::settings::switch(
                t,
                network.follow_redirects,
                Message::Request(RequestMsg::FollowRedirectsToggled),
            ),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        row![
            column![
                label("Max redirects"),
                hint("Redirects followed before giving up (maxRedirects)."),
            ]
            .width(Length::Fill),
            input(
                "5",
                &tab.max_redirects_input,
                RequestMsg::MaxRedirectsEdited,
                90.0,
            ),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        row![
            column![
                label("Encode URL"),
                hint("Percent-encode the query when sending (encodeUrl). Off sends it as typed."),
            ]
            .width(Length::Fill),
            crate::ui::settings::switch(
                t,
                network.encode_url,
                Message::Request(RequestMsg::EncodeUrlToggled),
            ),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        row![
            column![
                label("Verify TLS certificate"),
                hint("For this request only; click to cycle inherit / verify / don't verify."),
            ]
            .width(Length::Fill),
            button(t, verify_label, Variant::Ghost, Size::Compact)
                .on_press(Message::Request(RequestMsg::VerifyTlsCycled)),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        row![
            column![
                label("Proxy"),
                hint("Proxy URL for this request (http://… or socks5://…); empty inherits, \"direct\" bypasses."),
            ]
            .width(Length::Fill),
            input(
                "http://proxy.corp:8080",
                &tab.proxy_input,
                RequestMsg::ProxyEdited,
                260.0,
            ),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD)
    .into()
}
