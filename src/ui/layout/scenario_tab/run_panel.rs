//! Right-hand Flow Run panel with a sticky footer so the Run button and
//! target are always visible on every viewport size.

use iced::widget::{Space, button, column, container, row, text, text_input, toggler};
use iced::{Alignment, Background, Border, Element, Length, Padding};

use crate::i18n::t;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::ScenarioDialogState;
use crate::ui::components::banner::{BannerTone, banner};
use crate::ui::components::field;
use crate::ui::components::{hairline, scroll};
use crate::ui::theme::{
    HAIRLINE, RADIUS_LG, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_CAPTION,
    TEXT_SM, Tokens,
};

use super::{
    SPACE_SM, body, caption, grouped, pill, quick_chip, run_button, section_title, send, soft,
    switch_style,
};

pub(super) fn view<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    narrow: bool,
) -> Element<'a, Message> {
    let mut body_col = column![].spacing(SPACE_MD);

    // Validation banners appear clearly at top of the panel with quick actions.
    let panel_errors = dialog.panel_errors();
    for err in &panel_errors {
        body_col = body_col.push(banner(t, BannerTone::Error, err.clone(), Vec::new()));
    }
    for err in &dialog.validation {
        if !panel_errors.contains(err) {
            let mut actions: Vec<Element<'a, Message>> = Vec::new();
            if let Some(step_idx) = parse_step_index(err)
                && step_idx < dialog.draft.steps.len()
            {
                if dialog.draft.steps[step_idx].request.is_some() {
                    actions.push(quick_chip(
                        t,
                        t!("scenario.fix_request").into_owned(),
                        false,
                        send(ScenarioMsg::PickerReplaceStep(step_idx)),
                    ));
                }
                actions.push(quick_chip(
                    t,
                    t!("scenario.step_remove").into_owned(),
                    false,
                    send(ScenarioMsg::StepRemoved(step_idx)),
                ));
            }
            body_col = body_col.push(banner(t, BannerTone::Warning, err.clone(), actions));
        }
    }

    body_col = body_col.push(flow_body(dialog, t));

    // Sticky footer: target + single primary Run Flow button + estimate.
    let target = if dialog.target_label.is_empty() {
        t!("scenario.target_unknown").into_owned()
    } else {
        dialog.target_label.clone()
    };
    let badge_color = if dialog.target_is_local {
        t.status.success
    } else {
        t.status.warning
    };
    let badge_label = if dialog.target_is_local {
        t!("scenario.target_local").into_owned()
    } else {
        t!("scenario.target_remote").into_owned()
    };

    let u = dialog.users_text.trim().parse::<u32>().unwrap_or(1);
    let r = dialog.iterations_text.trim().parse::<u32>().unwrap_or(1);
    let run_label = if u == 1 && r == 1 {
        t!("scenario.run_flow_btn").into_owned()
    } else {
        t!("scenario.run_flow_n", users = u, rounds = r).into_owned()
    };

    let mut footer = column![
        row![
            container(caption(t, target)).width(Length::Fill).clip(true),
            pill(badge_label, soft(badge_color, 0.14), badge_color, None),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center),
        run_button(dialog, t, run_label),
    ]
    .spacing(SPACE_SM);

    if let Some(estimate) = dialog.estimated_requests() {
        footer = footer.push(
            container(caption(
                t,
                t!("scenario.estimated_requests", count = grouped(estimate)).into_owned(),
            ))
            .center_x(Length::Fill),
        );
    }

    let footer_box = container(footer)
        .width(Length::Fill)
        .padding(Padding {
            top: SPACE_MD,
            right: SPACE_LG,
            bottom: SPACE_LG,
            left: SPACE_LG,
        })
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            ..Default::default()
        });

    if narrow {
        return container(column![
            container(body_col).padding(SPACE_LG).width(Length::Fill),
            hairline(t),
            footer_box,
        ])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.surface)),
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_LG.into(),
            },
            ..Default::default()
        })
        .into();
    }

    column![
        scroll::vertical(t, container(body_col).padding(SPACE_LG).width(Length::Fill))
            .height(Length::Fill),
        hairline(t),
        footer_box,
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// Calm, beginner-friendly Flow body: defaults to 1 user · 1 round;
/// advanced multi-user options fold away cleanly.
fn flow_body<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let users_num = dialog.users_text.trim().parse::<u32>().unwrap_or(1);
    let rounds_num = dialog.iterations_text.trim().parse::<u32>().unwrap_or(1);
    let enabled_steps = dialog.draft.steps.iter().filter(|s| s.enabled).count();
    let req_steps = dialog.requests_per_round();

    let mut col = column![
        section_title(t, t!("scenario.run_flow_title").into_owned()),
        container(
            column![
                body(
                    t,
                    t!(
                        "scenario.flow_who",
                        users = users_num,
                        rounds = rounds_num
                    )
                    .into_owned(),
                ),
                caption(
                    t,
                    t!(
                        "scenario.flow_simple_summary",
                        steps = enabled_steps,
                        requests = req_steps
                    )
                    .into_owned(),
                ),
            ]
            .spacing(SPACE_XS),
        )
        .width(Length::Fill)
        .padding([SPACE_MD, SPACE_LG])
        .style(move |_| container::Style {
            background: Some(Background::Color(t.canvas)),
            border: Border {
                color: t.border,
                width: HAIRLINE,
                radius: RADIUS_SM.into(),
            },
            ..Default::default()
        }),
        button(
            row![
                text(if dialog.flow_advanced_open { "▾" } else { "▸" })
                    .size(TEXT_CAPTION)
                    .color(t.text_muted),
                caption(t, t!("scenario.flow_options_toggle").into_owned()),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
        )
        .padding([SPACE_XS, 0.0])
        .style(move |_, _| button::Style {
            background: None,
            text_color: t.text_muted,
            ..Default::default()
        })
        .on_press(send(ScenarioMsg::FlowAdvancedToggled)),
    ]
    .spacing(SPACE_MD);

    if dialog.flow_advanced_open {
        col = col.push(
            column![
                row![
                    quick_chip(
                        t,
                        "1×1".to_owned(),
                        users_num == 1 && rounds_num == 1,
                        send(ScenarioMsg::FlowQuickPreset {
                            users: 1,
                            iterations: 1,
                        }),
                    ),
                    quick_chip(
                        t,
                        "5 user".to_owned(),
                        users_num == 5,
                        send(ScenarioMsg::FlowQuickPreset {
                            users: 5,
                            iterations: 1,
                        }),
                    ),
                    quick_chip(
                        t,
                        "10 user".to_owned(),
                        users_num == 10,
                        send(ScenarioMsg::FlowQuickPreset {
                            users: 10,
                            iterations: 1,
                        }),
                    ),
                    quick_chip(
                        t,
                        "20 user".to_owned(),
                        users_num == 20,
                        send(ScenarioMsg::FlowQuickPreset {
                            users: 20,
                            iterations: 1,
                        }),
                    ),
                ]
                .spacing(SPACE_XS)
                .wrap(),
                row![
                    column![
                        caption(t, t!("scenario.users_short").into_owned()),
                        text_input("1", &dialog.users_text)
                            .on_input(|v| send(ScenarioMsg::UsersChanged(v)))
                            .width(Length::Fill)
                            .size(TEXT_SM)
                            .padding([SPACE_XS, SPACE_SM])
                            .style(move |_, status| field::field(t, status)),
                    ]
                    .spacing(SPACE_XS)
                    .width(Length::FillPortion(1)),
                    column![
                        caption(t, t!("scenario.iterations_short").into_owned()),
                        text_input("1", &dialog.iterations_text)
                            .on_input(|v| send(ScenarioMsg::IterationsChanged(v)))
                            .width(Length::Fill)
                            .size(TEXT_SM)
                            .padding([SPACE_XS, SPACE_SM])
                            .style(move |_, status| field::field(t, status)),
                    ]
                    .spacing(SPACE_XS)
                    .width(Length::FillPortion(1)),
                ]
                .spacing(SPACE_SM),
                column![
                    caption(t, t!("scenario.think_optional").into_owned()),
                    text_input("0s / 500ms", &dialog.think_text)
                        .on_input(|v| send(ScenarioMsg::ThinkChanged(v)))
                        .width(Length::Fill)
                        .size(TEXT_SM)
                        .padding([SPACE_XS, SPACE_SM])
                        .style(move |_, status| field::field(t, status)),
                ]
                .spacing(SPACE_XS),
                row![
                    body(t, t!("scenario.stop_on_failure").into_owned()),
                    Space::new().width(Length::Fill),
                    toggler(dialog.flow_stop_on_failure)
                        .on_toggle(|on| send(ScenarioMsg::FlowStopOnFailureToggled(on)))
                        .size(20.0)
                        .style(move |_, status| switch_style(t, dialog.flow_stop_on_failure, status)),
                ]
                .align_y(Alignment::Center),
            ]
            .spacing(SPACE_MD),
        );
    }

    col.into()
}

fn parse_step_index(msg: &str) -> Option<usize> {
    let rest = msg.strip_prefix("steps[")?;
    let end = rest.find(']')?;
    let one_based = rest[..end].parse::<usize>().ok()?;
    one_based.checked_sub(1)
}
