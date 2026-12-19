//! The Assert tab: Bruno's declarative assertions as a table — an
//! expression over `res`/`req`/`bru`, an operator, and the value it is
//! compared with. They run after the response; the last run's verdict
//! shows at the row's end.

use iced::widget::{Space, checkbox, column, container, pick_list, row, text, text_input};
use iced::{Alignment, Element, Length};

use crate::message::{Message, RequestMsg};
use crate::state::tabs::RequestTabState;
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::field;
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::scroll;
use crate::ui::icons;
use crate::ui::theme::{MONO, Palette, SPACE_LG, SPACE_MD, TEXT_SM, Tokens};

/// Bruno's assertion operators, in Bruno's order.
const OPERATORS: [&str; 28] = [
    "eq",
    "neq",
    "gt",
    "gte",
    "lt",
    "lte",
    "in",
    "notIn",
    "contains",
    "notContains",
    "length",
    "matches",
    "notMatches",
    "startsWith",
    "endsWith",
    "between",
    "isEmpty",
    "isNotEmpty",
    "isNull",
    "isUndefined",
    "isDefined",
    "isTruthy",
    "isFalsy",
    "isJson",
    "isNumber",
    "isString",
    "isBoolean",
    "isArray",
];

pub fn view<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let mut col = column![].spacing(0);
    col = col.push(
        container(
            row![
                Space::new().width(36),
                text("Expression")
                    .size(11)
                    .color(Palette::text_muted())
                    .width(Length::FillPortion(4)),
                text("Operator")
                    .size(11)
                    .color(Palette::text_muted())
                    .width(120),
                text("Value")
                    .size(11)
                    .color(Palette::text_muted())
                    .width(Length::FillPortion(3)),
                Space::new().width(64),
            ]
            .align_y(Alignment::Center)
            .padding([6, 12]),
        )
        .style(crate::ui::styles::section_header)
        .width(Length::Fill),
    );

    if tab.assertions.is_empty() {
        col = col.push(
            container(
                text(
                    "No assertions yet. Add one, like res.status eq 200 — it runs after the response, as in Bruno's Assert tab.",
                )
                .size(12)
                .color(Palette::text_muted()),
            )
            .padding(SPACE_LG)
            .width(Length::Fill),
        );
    }

    // Results line up with the enabled rows, in order.
    let mut results = tab.assertion_results.iter();
    for (index, assertion) in tab.assertions.iter().enumerate() {
        let result = assertion.enabled.then(|| results.next()).flatten();
        let verdict: Element<Message> = match result {
            Some(result) if result.passed => text("✓ pass")
                .size(TEXT_SM)
                .color(Palette::success())
                .font(MONO)
                .into(),
            Some(_) => text("✗ fail")
                .size(TEXT_SM)
                .color(Palette::error())
                .font(MONO)
                .into(),
            None => Space::new().into(),
        };
        let operator = pick_list(
            OPERATORS.to_vec(),
            Some(
                OPERATORS
                    .iter()
                    .copied()
                    .find(|op| *op == assertion.operator)
                    .unwrap_or("eq"),
            ),
            move |op| Message::Request(RequestMsg::AssertionOperatorChanged(index, op.to_owned())),
        )
        .text_size(TEXT_SM)
        .font(MONO)
        .width(120)
        .padding([4, 8])
        .style(crate::ui::styles::pick_list);
        col = col.push(
            container(
                row![
                    container(
                        checkbox(assertion.enabled)
                            .on_toggle(move |_| {
                                Message::Request(RequestMsg::AssertionToggled(index))
                            })
                            .size(16)
                            .spacing(0)
                    )
                    .width(36),
                    text_input("res.status", &assertion.expression)
                        .on_input(move |s| {
                            Message::Request(RequestMsg::AssertionExpressionChanged(index, s))
                        })
                        .size(TEXT_SM)
                        .font(MONO)
                        .padding([4, 8])
                        .style(move |_, status| field::field(t, status))
                        .width(Length::FillPortion(4)),
                    operator,
                    text_input("200", &assertion.value)
                        .on_input(move |s| {
                            Message::Request(RequestMsg::AssertionValueChanged(index, s))
                        })
                        .size(TEXT_SM)
                        .font(MONO)
                        .padding([4, 8])
                        .style(move |_, status| field::field(t, status))
                        .width(Length::FillPortion(3)),
                    container(verdict).width(56),
                    icon_button(t, icons::close().size(TEXT_SM), IconSize::Small)
                        .on_press(Message::Request(RequestMsg::AssertionRemoved(index))),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center)
                .padding([4, 12]),
            )
            .width(Length::Fill),
        );
        if let Some(result) = result
            && !result.passed
            && let Some(error) = &result.error
        {
            col = col.push(
                container(
                    text(error.clone())
                        .size(11)
                        .color(Palette::error())
                        .font(MONO),
                )
                .padding([0, 48])
                .width(Length::Fill),
            );
        }
    }

    col = col.push(
        container(
            button(t, "Add assertion", Variant::Ghost, Size::Compact)
                .on_press(Message::Request(RequestMsg::AssertionAdded)),
        )
        .padding([8, 12]),
    );

    scroll::vertical(t, col)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
