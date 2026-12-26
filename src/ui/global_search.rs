//! The global search & replace dialog: full-text across every
//! collection, results grouped by request and field, one Replace All.

use iced::widget::{Space, column, container, row, text, text_input};
use iced::{Alignment, Background, Element, Length, Padding};

use crate::app::AppState;
use crate::app::update::global_search::QUERY_ID;
use crate::message::{GlobalSearchMsg, Message};
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::menu::panel_style;
use crate::ui::components::{field, scroll};
use crate::ui::theme::{
    HAIRLINE, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_MD, TEXT_SM, TEXT_XL, UI_FONT_MEDIUM,
};

pub fn view(state: &AppState) -> Element<'_, Message> {
    let t = state.tokens();
    let Some(search) = &state.global_search else {
        return Space::new().into();
    };
    let collection_name = |id: &str| {
        state
            .collections
            .iter()
            .find(|c| c.id == id)
            .map_or("", |c| c.name.as_str())
    };
    let input = |id: Option<&'static str>,
                 placeholder: &'static str,
                 value: &str,
                 on_input: fn(String) -> GlobalSearchMsg|
     -> Element<'_, Message> {
        let mut input = text_input(placeholder, value)
            .on_input(move |value| Message::GlobalSearch(on_input(value)))
            .size(TEXT_MD)
            .padding([6, 8])
            .style(move |_, status| field::field(t, status))
            .width(Length::Fill);
        if let Some(id) = id {
            input = input.id(id);
        }
        input.into()
    };
    let total: usize = search.hits.iter().map(|hit| hit.occurrences).sum();
    let summary = if search.query.is_empty() {
        "Type to search every collection: name, URL, params, headers, body, scripts, docs and examples.".to_owned()
    } else {
        format!(
            "{total} match(es) in {} field(s). Replace rewrites editable fields only — saved examples and credentials are never rewritten.",
            search.hits.len()
        )
    };
    let mut results = column![].spacing(SPACE_XS);
    for (index, hit) in search.hits.iter().take(200).enumerate() {
        results = results.push(
            iced::widget::button(
                column![
                    row![
                        text(hit.request_name.clone())
                            .size(TEXT_MD)
                            .color(t.text)
                            .width(Length::Fill),
                        text(format!(
                            "{} · {} · ×{}",
                            collection_name(&hit.collection_id),
                            hit.field,
                            hit.occurrences
                        ))
                        .size(TEXT_SM)
                        .color(t.on_raised.text_muted),
                    ]
                    .spacing(SPACE_MD),
                    text(hit.snippet.clone())
                        .size(TEXT_SM)
                        .color(t.on_raised.text_muted),
                ]
                .spacing(2),
            )
            .on_press(Message::GlobalSearch(GlobalSearchMsg::HitSelected(index)))
            .width(Length::Fill)
            .padding([SPACE_XS, SPACE_MD])
            .style(move |_, status| {
                use iced::widget::button::Status;
                iced::widget::button::Style {
                    background: matches!(status, Status::Hovered | Status::Pressed)
                        .then_some(Background::Color(t.on_raised.hover)),
                    text_color: t.text,
                    ..Default::default()
                }
            }),
        );
    }
    if search.hits.len() > 200 {
        results = results.push(
            text(format!("… and {} more", search.hits.len() - 200))
                .size(TEXT_SM)
                .color(t.on_raised.text_muted),
        );
    }
    let mut card = column![
        row![
            text("Search & Replace")
                .size(TEXT_XL)
                .font(UI_FONT_MEDIUM)
                .color(t.text)
                .width(Length::Fill),
            button(t, "Close", Variant::Ghost, Size::Compact)
                .on_press(Message::GlobalSearch(GlobalSearchMsg::Close)),
        ]
        .align_y(Alignment::Center),
        input(
            Some(QUERY_ID),
            "Search across all collections",
            &search.query,
            GlobalSearchMsg::QueryChanged,
        ),
        row![
            input(
                None,
                "Replace with",
                &search.replacement,
                GlobalSearchMsg::ReplacementChanged,
            ),
            button(
                t,
                if search.case_sensitive {
                    "Case: sensitive"
                } else {
                    "Case: insensitive"
                },
                Variant::Ghost,
                Size::Compact,
            )
            .on_press(Message::GlobalSearch(GlobalSearchMsg::CaseSensitiveToggled,)),
            button(t, "Replace All", Variant::Primary, Size::Compact)
                .on_press(Message::GlobalSearch(GlobalSearchMsg::ReplaceAll)),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
        text(summary).size(TEXT_SM).color(t.on_raised.text_muted),
    ]
    .spacing(SPACE_MD);
    if let Some(status) = &search.status {
        card = card.push(text(status.clone()).size(TEXT_SM).color(t.accent_text));
    }
    card = card.push(
        scroll::vertical(t, results)
            .width(Length::Fill)
            .height(Length::Fill),
    );
    let card = container(card)
        .width(Length::Fill)
        .max_width(720.0)
        .height(560.0)
        .padding(SPACE_XL)
        .style(move |_| panel_style(t));
    crate::ui::widgets::overlay::modal_layer(
        card,
        Message::GlobalSearch(GlobalSearchMsg::Close),
        move |card| {
            container(card)
                .center(Length::Fill)
                .padding(Padding {
                    top: SPACE_LG + HAIRLINE,
                    ..Padding::from(SPACE_XL)
                })
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.scrim)),
                    ..Default::default()
                })
                .into()
        },
    )
}
