//! Searchable, collapsible folder-tree request picker matching the
//! Collections sidebar, plus beginner-friendly non-request step buttons.

use iced::widget::{column, container, row, text_input};
use iced::{Alignment, Element, Length};

use crate::i18n::t;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::ScenarioDialogState;
use crate::ui::components::button::{Size as ButtonSize, Variant, button as text_button};
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{field, hairline, scroll, tooltip::tooltip};
use crate::ui::icons;
use crate::ui::theme::{ICON_MD, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_MD, Tokens};

use super::{caption, card, muted, request_tree, section_title, send};

pub(super) fn view<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let title = if let Some(pos) = dialog.picker_replace_step {
        t!("scenario.picker_replace_title", position = pos + 1).into_owned()
    } else if let Some(pos) = dialog.picker_insert_at {
        t!("scenario.picker_insert_title", position = pos + 1).into_owned()
    } else {
        t!("scenario.picker_title").into_owned()
    };
    let search = row![
        icons::search().size(ICON_MD).color(t.text_muted),
        text_input(&t!("scenario.picker_search"), &dialog.picker_search)
            .on_input(|value| send(ScenarioMsg::PickerSearchChanged(value)))
            .width(Length::Fill)
            .size(TEXT_MD)
            .padding([SPACE_MD, SPACE_LG])
            .style(move |_, status| field::field(t, status)),
        tooltip(
            t,
            icon_button(t, icons::close(), IconSize::Small)
                .on_press(send(ScenarioMsg::PickerToggled(false))),
            t!("scenario.picker_close").into_owned(),
            None,
        ),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);

    let matches = dialog.picker_matches();
    let searching = !dialog.picker_search.trim().is_empty();
    let (tree_body, list_height): (Element<'a, Message>, f32) = if dialog.request_choices.is_empty()
    {
        (muted(t, t!("scenario.no_requests").into_owned()), 44.0)
    } else if matches.is_empty() {
        (muted(t, t!("scenario.picker_no_match").into_owned()), 44.0)
    } else {
        let cfg = request_tree::TreeConfig {
            expanded: &dialog.picker_expanded_folders,
            searching,
            show_url: true,
            selected_paths: None,
            on_toggle_folder: |k| send(ScenarioMsg::PickerFolderToggled(k)),
            on_click_request: |p| send(ScenarioMsg::RequestPicked(p)),
            on_toggle_checkbox: None,
        };
        let (el, rows) = request_tree::view(t, &matches, &cfg);
        (el, request_tree::estimated_height(rows, 56.0, 320.0))
    };

    let other = |label: String, kind: &'static str| {
        text_button(t, label, Variant::Secondary, ButtonSize::Regular)
            .on_press(send(ScenarioMsg::StepAdded(kind)))
    };
    let mut others = row![
        other(t!("scenario.add_identity").into_owned(), "identity"),
        other(t!("scenario.add_delay").into_owned(), "delay"),
        other(t!("scenario.add_assert").into_owned(), "assert"),
        text_button(
            t,
            if dialog.picker_more_open {
                format!("▾ {}", t!("scenario.picker_more"))
            } else {
                format!("▸ {}", t!("scenario.picker_more"))
            },
            Variant::Ghost,
            ButtonSize::Regular,
        )
        .on_press(send(ScenarioMsg::PickerMoreToggled)),
    ]
    .spacing(SPACE_XS);
    if dialog.picker_more_open {
        others = others
            .push(other(t!("scenario.add_set").into_owned(), "set"))
            .push(other(t!("scenario.add_loop").into_owned(), "loop"))
            .push(other(t!("scenario.add_subflow").into_owned(), "scenario"))
            .push(other(t!("scenario.add_script").into_owned(), "script"));
    }

    card(
        t,
        column![
            section_title(t, title),
            search,
            container(
                scroll::both(t, tree_body)
                    .width(Length::Fill)
                    .height(Length::Fixed(list_height)),
            )
            .width(Length::Fill)
            .clip(true),
            hairline(t),
            caption(t, t!("scenario.picker_other_steps").into_owned()),
            others.wrap(),
        ]
        .spacing(SPACE_MD),
        true,
    )
}
