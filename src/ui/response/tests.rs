use iced::{
    Background, Border, Element, Length,
    widget::{column, container, row, text},
};

use crate::{
    message::Message,
    state::tabs::RequestTabState,
    ui::{
        theme::{Palette, Tokens},
        widgets::kv_table,
    },
};

/// Tallest the console grows in this tab.
const CONSOLE_MAX_HEIGHT: f32 = 400.0;

pub fn view<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    if tab.script_error.is_none()
        && tab.test_results.is_empty()
        && tab.assertion_results.is_empty()
        && tab.script_logs.is_empty()
    {
        return kv_table::empty_state(
            "No tests or output yet. In the Scripts tab, test(\"name\", () => { expect(res.status).to.equal(200); }) adds a test, console.log writes here, and the Assert tab holds declarative assertions.",
        );
    }

    let mut col = column![].spacing(0);

    if let Some(err) = &tab.script_error {
        col = col.push(
            container(column![
                text(crate::i18n::tr("Script error"))
                    .size(13)
                    .color(Palette::error())
                    .font(crate::ui::theme::UI_FONT_MEDIUM),
                iced::widget::Space::new().height(6),
                text(err.as_str())
                    .size(12)
                    .color(Palette::text_muted())
                    .font(crate::ui::theme::MONO),
            ])
            .padding(12)
            .width(Length::Fill),
        );
    }

    if !tab.script_logs.is_empty() {
        col = col.push(super::console::view(tab, t, CONSOLE_MAX_HEIGHT));
    }

    if tab.test_results.is_empty() && tab.assertion_results.is_empty() {
        return crate::ui::components::scroll::vertical(t, col)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }

    let passed_count = tab.test_results.iter().filter(|r| r.passed).count()
        + tab.assertion_results.iter().filter(|r| r.passed).count();
    let total = tab.test_results.len() + tab.assertion_results.len();

    col = col.push(
        container(
            text(format!("{passed_count} / {total} passed"))
                .size(11)
                .color(if passed_count == total {
                    Palette::success()
                } else {
                    Palette::error()
                })
                .font(crate::ui::theme::UI_FONT_MEDIUM),
        )
        .padding([8, 12]),
    );

    for result in &tab.test_results {
        let (icon, color) = if result.passed {
            ("✓", Palette::success())
        } else {
            ("✗", Palette::error())
        };
        col = col.push(
            container(
                row![
                    container(
                        text(icon)
                            .size(12)
                            .color(color)
                            .font(crate::ui::theme::MONO)
                    )
                    .width(24),
                    text(match &result.error {
                        Some(error) => format!("{} — {error}", result.name),
                        None => result.name.clone(),
                    })
                    .size(12)
                    .color(Palette::text()),
                ]
                .align_y(iced::Alignment::Center)
                .width(Length::Fill),
            )
            .style(move |_| iced::widget::container::Style {
                background: Some(Background::Color(Palette::surface())),
                border: Border {
                    color: Palette::border_subtle(),
                    width: 0.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            })
            .padding([6, 12])
            .width(Length::Fill),
        );
    }

    for result in &tab.assertion_results {
        let (icon, color) = if result.passed {
            ("✓", Palette::success())
        } else {
            ("✗", Palette::error())
        };
        let label = format!("{} {} {}", result.expression, result.operator, result.value);
        let mut row = row![
            container(
                text(icon)
                    .size(12)
                    .color(color)
                    .font(crate::ui::theme::MONO)
            )
            .width(24),
            text(label.trim().to_owned())
                .size(12)
                .color(Palette::text())
                .font(crate::ui::theme::MONO),
        ]
        .align_y(iced::Alignment::Center)
        .width(Length::Fill);
        if let Some(error) = &result.error {
            row = row.push(text(error.clone()).size(11).color(Palette::error()));
        }
        col = col.push(
            container(row)
                .style(move |_| iced::widget::container::Style {
                    background: Some(Background::Color(Palette::surface())),
                    border: Border {
                        color: Palette::border_subtle(),
                        width: 0.0,
                        radius: 0.0.into(),
                    },
                    ..Default::default()
                })
                .padding([6, 12])
                .width(Length::Fill),
        );
    }

    crate::ui::components::scroll::vertical(t, col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
