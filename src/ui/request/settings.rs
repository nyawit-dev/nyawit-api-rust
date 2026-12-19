//! The request Settings tab, where Bruno edits a request's tags:
//! type a tag, Enter makes it a chip, the chip's × removes it. The
//! description (`info.description`) sits under it. Folder tags are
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

pub fn view<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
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
    ]
    .spacing(SPACE_MD)
    .padding(SPACE_LG);
    scroll::vertical(t, col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
