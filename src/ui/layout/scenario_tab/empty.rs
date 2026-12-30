//! Beginner-friendly empty state with 3 clear doors to get started.

use iced::widget::{Space, column, container, row};
use iced::{Alignment, Border, Background, Element, Length};

use crate::i18n::t;
use crate::message::{Message, ScenarioMsg, SidebarPanel};
use crate::state::scenario::ScenarioDialogState;
use crate::ui::components::button::{Size as ButtonSize, Variant, button as text_button, button_with_icon};
use crate::ui::components::scroll;
use crate::ui::icons;
use crate::ui::theme::{HAIRLINE, ICON_MD, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_XL, Tokens};

use super::{body, caption, card, muted, pill, section_title, send, soft};

pub(super) fn no_collection_state<'a>(t: &'static Tokens) -> Element<'a, Message> {
    container(
        card(
            t,
            column![
                section_title(t, t!("scenario.sidebar_no_collection").into_owned()),
                muted(t, t!("scenario.no_requests").into_owned()),
                button_with_icon(
                    t,
                    icons::collections(),
                    t!("sidebar.collections").into_owned(),
                    Variant::Primary,
                    ButtonSize::Large,
                )
                .on_press(Message::Sidebar(crate::message::SidebarMsg::PanelSelected(
                    SidebarPanel::Collections,
                ))),
            ]
            .spacing(SPACE_LG)
            .align_x(Alignment::Center),
            false,
        ),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center(Length::Fill)
    .padding(SPACE_2XL)
    .into()
}

pub(super) fn view<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let has_requests = !dialog.request_choices.is_empty() || !dialog.request_paths.is_empty();
    let mut intro = column![
        container(icons::play().size(20.0).color(t.accent))
            .width(Length::Fixed(52.0))
            .height(Length::Fixed(52.0))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(move |_| container::Style {
                background: Some(Background::Color(soft(t.accent, 0.14))),
                border: Border {
                    color: soft(t.accent, 0.35),
                    width: HAIRLINE,
                    radius: 26.0.into(),
                },
                ..Default::default()
            }),
        section_title(t, t!("scenario.empty_title").into_owned()),
        muted(t, t!("scenario.empty_hint").into_owned()),
    ]
    .spacing(SPACE_MD)
    .align_x(Alignment::Center);

    if has_requests {
        intro = intro.push(Space::new().height(4));
        intro = intro.push(
            button_with_icon(
                t,
                icons::plus(),
                t!("scenario.new_flow").into_owned(),
                Variant::Primary,
                ButtonSize::Large,
            )
            .on_press(send(ScenarioMsg::NewInMode(
                nyawit_core::scenario::ScenarioMode::Flow,
            ))),
        );
    } else {
        intro = intro.push(muted(t, t!("scenario.no_requests").into_owned()));
    }

    let how = |number: &str, icon: icons::Icon, title: String, hint: String| {
        card(
            t,
            column![
                row![
                    pill(number.to_owned(), t.accent_soft, t.accent_text, None),
                    icon.size(ICON_MD).color(t.accent_text),
                    body(t, title),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
                caption(t, hint),
            ]
            .spacing(SPACE_MD),
            false,
        )
    };

    let page = column![
        card(
            t,
            container(intro).center_x(Length::Fill).padding(SPACE_2XL),
            false,
        ),
        section_title(t, t!("scenario.how_title").into_owned()),
        row![
            container(how(
                "1",
                icons::plus(),
                t!("scenario.how_steps").into_owned(),
                t!("scenario.how_steps_hint").into_owned(),
            ))
            .width(Length::FillPortion(1)),
            container(how(
                "2",
                icons::play(),
                t!("scenario.how_run").into_owned(),
                t!("scenario.how_run_hint").into_owned(),
            ))
            .width(Length::FillPortion(1)),
            container(how(
                "3",
                icons::braces(),
                t!("scenario.how_click_var").into_owned(),
                t!("scenario.how_click_var_hint").into_owned(),
            ))
            .width(Length::FillPortion(1)),
        ]
        .spacing(SPACE_LG),
        if dialog.has_productivity_chain {
            Element::from(
                row![
                    Space::new().width(Length::Fill),
                    text_button(
                        t,
                        t!("scenario.migrate_chain").into_owned(),
                        Variant::Ghost,
                        ButtonSize::Regular,
                    )
                    .on_press(send(ScenarioMsg::MigrateChain)),
                ],
            )
        } else {
            Element::from(Space::new())
        },
    ]
    .spacing(SPACE_XL);

    scroll::vertical(t, container(page).padding(SPACE_XL).width(Length::Fill))
        .height(Length::Fill)
        .into()
}
