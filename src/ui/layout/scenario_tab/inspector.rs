//! Right-hand Step Inspector drawer: opens when any step card is clicked.
//! Progressive disclosure across 4 short tabs:
//! - `Utama`: name, request/kind fields, reorder, duplicate, enable, delete
//! - `Simpan & Cek`: variables from previous steps, extract, beginner assert presets
//! - `Lanjutan`: when condition, on_failure policy, step think time
//! - `Response`: status, headers, and clickable JSON leaves -> 1-click `extract`!

use iced::widget::{
    Space, button, checkbox, column, container, pick_list, row, text, text_input, toggler,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};
use serde_json::Value;

use nyawit_core::scenario::{ASSERT_OPERATORS, OnFailure, Step};

use crate::i18n::t;
use crate::message::{AssertField, ExtractField, InspectorTab, Message, ScenarioMsg};
use crate::state::scenario::{ScenarioDialogState, StepEditorDraft};
use crate::ui::components::button::{
    Size as ButtonSize, Variant, button as text_button,
};
use crate::ui::components::field;
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{hairline, scroll, tooltip::tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, MONO, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XS,
    TEXT_CAPTION, TEXT_MD, TEXT_SM, Tokens, UI_FONT_MEDIUM,
};

use super::{
    SPACE_SM, body, caption, dropdown_menu_style, dropdown_style, mono, muted,
    on_failure_label, pill, quick_chip, send, soft, switch_style,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OnFailureOption(Option<OnFailure>);

impl std::fmt::Display for OnFailureOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&on_failure_label(self.0))
    }
}

pub(super) fn view<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    index: usize,
) -> Element<'a, Message> {
    let step = &dialog.draft.steps[index];
    let has_response = dialog.last_step_result(step).is_some();
    let buf = dialog
        .step_drafts
        .get(index)
        .cloned()
        .unwrap_or_else(|| StepEditorDraft::from_step(step));

    // Header: Back to Run Panel + Step label + quick actions.
    let last = dialog.draft.steps.len().saturating_sub(1);
    let header = container(
        column![
            row![
                button(
                    row![
                        icons::arrow_left().size(13.0).color(t.text_muted),
                        caption(t, t!("scenario.back_to_run").into_owned()),
                    ]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center),
                )
                .padding([SPACE_XS, SPACE_SM])
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            t.hover
                        } else {
                            Color::TRANSPARENT
                        },
                    )),
                    text_color: t.text,
                    border: Border {
                        radius: RADIUS_SM.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .on_press(send(ScenarioMsg::InspectorClosed)),
                Space::new().width(Length::Fill),
                tooltip(
                    t,
                    icon_button(t, icons::arrow_up(), IconSize::Small).on_press_maybe(
                        (index > 0).then(|| send(ScenarioMsg::StepMoved(index, true)))
                    ),
                    t!("scenario.step_move_up").into_owned(),
                    None,
                ),
                tooltip(
                    t,
                    icon_button(t, icons::arrow_down(), IconSize::Small).on_press_maybe(
                        (index < last).then(|| send(ScenarioMsg::StepMoved(index, false)))
                    ),
                    t!("scenario.step_move_down").into_owned(),
                    None,
                ),
                tooltip(
                    t,
                    icon_button(t, icons::copy(), IconSize::Small)
                        .on_press(send(ScenarioMsg::StepDuplicated(index))),
                    t!("scenario.step_duplicate").into_owned(),
                    None,
                ),
                tooltip(
                    t,
                    icon_button(t, icons::trash(), IconSize::Small)
                        .on_press(send(ScenarioMsg::StepRemoved(index))),
                    t!("scenario.step_remove").into_owned(),
                    None,
                ),
            ]
            .spacing(2)
            .align_y(Alignment::Center),
            text(format!("{}. {}", index + 1, step.label()))
                .size(TEXT_MD)
                .font(UI_FONT_MEDIUM)
                .color(t.text),
        ]
        .spacing(SPACE_SM),
    )
    .padding(Padding {
        top: SPACE_MD,
        right: SPACE_LG,
        bottom: SPACE_SM,
        left: SPACE_LG,
    });

    // Streamlined 2-tab layout: `Detail` (everything in one clean scroll)
    // and `Response` (appears after running a Flow step).
    let active_tab = if dialog.inspector_tab == InspectorTab::Response && has_response {
        InspectorTab::Response
    } else {
        InspectorTab::Main
    };
    let tab_btn = |label: String, tab: InspectorTab| {
        let on = active_tab == tab;
        button(
            text(label)
                .size(TEXT_CAPTION)
                .font(UI_FONT_MEDIUM)
                .color(if on { t.accent_text } else { t.text_muted }),
        )
        .padding([SPACE_XS + 2.0, SPACE_SM])
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if on {
                t.accent_soft
            } else if matches!(status, button::Status::Hovered) {
                t.hover
            } else {
                Color::TRANSPARENT
            })),
            text_color: t.text,
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .on_press(send(ScenarioMsg::InspectorTabSelected(tab)))
    };

    let tabs = if has_response {
        row![
            tab_btn(t!("scenario.tab_detail").into_owned(), InspectorTab::Main),
            tab_btn(t!("scenario.tab_response").into_owned(), InspectorTab::Response),
        ]
        .spacing(2)
        .align_y(Alignment::Center)
    } else {
        row![tab_btn(
            t!("scenario.tab_detail").into_owned(),
            InspectorTab::Main,
        )]
        .spacing(2)
        .align_y(Alignment::Center)
    };

    let body_content: Element<'a, Message> = match active_tab {
        InspectorTab::Response => tab_response(dialog, t, index, step),
        _ => {
            let adv_toggle = button(
                row![
                    text(if dialog.inspector_advanced_open { "▾" } else { "▸" })
                        .size(TEXT_CAPTION)
                        .color(t.text_muted),
                    caption(t, t!("scenario.tab_advanced").into_owned()),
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
            .on_press(send(ScenarioMsg::InspectorAdvancedToggled));

            let mut detail = column![
                tab_main(dialog, t, index, step, &buf),
                hairline(t),
                tab_vars_and_checks(dialog, t, index, step, &buf),
                hairline(t),
                adv_toggle,
            ]
            .spacing(SPACE_MD);
            if dialog.inspector_advanced_open {
                detail = detail.push(tab_advanced(t, index, step, &buf));
            }
            detail.into()
        }
    };

    column![
        container(header).width(Length::Fill).clip(true),
        container(tabs.wrap())
            .width(Length::Fill)
            .padding([0.0, SPACE_LG])
            .clip(true),
        Space::new().height(SPACE_SM),
        hairline(t),
        scroll::vertical(
            t,
            container(body_content)
                .padding(SPACE_LG)
                .width(Length::Fill)
                .clip(true),
        )
        .height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn tab_main<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    index: usize,
    step: &'a Step,
    buf: &StepEditorDraft,
) -> Element<'a, Message> {
    let mut col = column![
        column![
            caption(t, t!("scenario.step_name_placeholder").into_owned()),
            text_input(&t!("scenario.step_name_placeholder"), &step.name)
                .on_input(move |v| send(ScenarioMsg::StepNameChanged(index, v)))
                .width(Length::Fill)
                .size(TEXT_SM)
                .padding([SPACE_XS + 2.0, SPACE_MD])
                .style(move |_, status| field::field(t, status)),
        ]
        .spacing(SPACE_XS),
        row![
            body(t, t!("scenario.step_enabled").into_owned()),
            Space::new().width(Length::Fill),
            toggler(step.enabled)
                .on_toggle(move |on| send(ScenarioMsg::StepEnabledToggled(index, on)))
                .size(20.0)
                .style(move |_, status| switch_style(t, step.enabled, status)),
        ]
        .align_y(Alignment::Center),
        hairline(t),
    ]
    .spacing(SPACE_MD);

    let req_paths: Vec<String> = dialog
        .request_choices
        .iter()
        .map(|c| c.path.clone())
        .collect();

    if let Some(current_req) = &step.request {
        let req_for_open = current_req.clone();
        col = col.push(
            column![
                caption(t, t!("scenario.editor_request").into_owned()),
                container(
                    row![
                        container(
                            text(current_req.clone())
                                .size(TEXT_SM)
                                .font(MONO)
                                .color(t.text)
                                .wrapping(iced::widget::text::Wrapping::None),
                        )
                        .width(Length::Fill)
                        .clip(true),
                    ]
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([SPACE_XS + 3.0, SPACE_MD])
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.canvas)),
                    border: Border {
                        color: t.border,
                        width: HAIRLINE,
                        radius: RADIUS_SM.into(),
                    },
                    ..Default::default()
                }),
                row![
                    quick_chip(
                        t,
                        t!("scenario.change_request").into_owned(),
                        dialog.picker_replace_step == Some(index),
                        send(ScenarioMsg::PickerReplaceStep(index)),
                    ),
                    quick_chip(
                        t,
                        t!("scenario.open_source_request").into_owned(),
                        false,
                        send(ScenarioMsg::OpenSourceRequest(req_for_open)),
                    ),
                ]
                .spacing(SPACE_SM)
                .wrap(),
                caption(t, t!("scenario.inherits_request_hint").into_owned()),
            ]
            .spacing(SPACE_XS),
        );
    } else if !step.set.is_empty() || !buf.set_rows.is_empty() {
        let mut set_col = column![
            row![
                caption(t, t!("scenario.editor_set_vars").into_owned()),
                Space::new().width(Length::Fill),
                text_button(
                    t,
                    t!("scenario.editor_add_var").into_owned(),
                    Variant::Ghost,
                    ButtonSize::Compact,
                )
                .on_press(send(ScenarioMsg::StepSetAdded(index))),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_SM);
        for (ri, (key, val)) in buf.set_rows.iter().enumerate() {
            set_col = set_col.push(
                row![
                    text_input("nama", key)
                        .on_input(move |v| send(ScenarioMsg::StepSetKeyChanged(index, ri, v)))
                        .width(Length::FillPortion(2))
                        .size(TEXT_SM)
                        .padding([SPACE_XS, SPACE_SM])
                        .style(move |_, status| field::field(t, status)),
                    text_input("nilai", val)
                        .on_input(move |v| send(ScenarioMsg::StepSetValueChanged(index, ri, v)))
                        .width(Length::FillPortion(3))
                        .size(TEXT_SM)
                        .padding([SPACE_XS, SPACE_SM])
                        .style(move |_, status| field::field(t, status)),
                    icon_button(t, icons::trash(), IconSize::Small)
                        .on_press(send(ScenarioMsg::StepSetRemoved(index, ri))),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            );
        }
        set_col = set_col.push(caption(t, t!("scenario.editor_vars_hint").into_owned()));
        col = col.push(set_col);
    } else if step.delay.is_some() {
        col = col.push(
            column![
                caption(t, t!("scenario.delay_quick_label").into_owned()),
                row![
                    quick_chip(t, "500 ms".into(), buf.delay_max_text == "500ms", send(ScenarioMsg::StepDelayPreset(index, 500))),
                    quick_chip(t, "1 dtk".into(), buf.delay_max_text == "1s", send(ScenarioMsg::StepDelayPreset(index, 1000))),
                    quick_chip(t, "2 dtk".into(), buf.delay_max_text == "2s", send(ScenarioMsg::StepDelayPreset(index, 2000))),
                    quick_chip(t, "5 dtk".into(), buf.delay_max_text == "5s", send(ScenarioMsg::StepDelayPreset(index, 5000))),
                ]
                .spacing(SPACE_XS)
                .wrap(),
                row![
                    column![
                        caption(t, t!("scenario.editor_delay_min").into_owned()),
                        text_input("1s", &buf.delay_min_text)
                            .on_input(move |v| send(ScenarioMsg::StepDelayMinChanged(index, v)))
                            .width(Length::Fill)
                            .size(TEXT_SM)
                            .padding([SPACE_XS, SPACE_SM])
                            .style(move |_, status| field::field(t, status)),
                    ]
                    .spacing(SPACE_XS)
                    .width(Length::FillPortion(1)),
                    column![
                        caption(t, t!("scenario.editor_delay_max").into_owned()),
                        text_input("2s", &buf.delay_max_text)
                            .on_input(move |v| send(ScenarioMsg::StepDelayMaxChanged(index, v)))
                            .width(Length::Fill)
                            .size(TEXT_SM)
                            .padding([SPACE_XS, SPACE_SM])
                            .style(move |_, status| field::field(t, status)),
                    ]
                    .spacing(SPACE_XS)
                    .width(Length::FillPortion(1)),
                ]
                .spacing(SPACE_SM),
            ]
            .spacing(SPACE_SM),
        );
    } else if let Some(loop_) = &step.loop_ {
        let inner_req = loop_.steps.first().and_then(|s| s.request.clone());
        let until_str = loop_.until.clone().unwrap_or_default();
        col = col.push(
            column![
                row![
                    column![
                        caption(t, t!("scenario.editor_loop_max").into_owned()),
                        text_input("5", &buf.loop_max_text)
                            .on_input(move |v| send(ScenarioMsg::StepLoopMaxChanged(index, v)))
                            .width(Length::Fill)
                            .size(TEXT_SM)
                            .padding([SPACE_XS, SPACE_SM])
                            .style(move |_, status| field::field(t, status)),
                    ]
                    .spacing(SPACE_XS)
                    .width(Length::FillPortion(1)),
                    column![
                        caption(t, t!("scenario.editor_loop_interval").into_owned()),
                        text_input("2s", &buf.loop_interval_text)
                            .on_input(move |v| send(ScenarioMsg::StepLoopIntervalChanged(index, v)))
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
                    caption(t, t!("scenario.editor_loop_until").into_owned()),
                    text_input("{{status}} == 'confirmed'", &until_str)
                        .on_input(move |v| send(ScenarioMsg::StepLoopUntilChanged(index, v)))
                        .width(Length::Fill)
                        .size(TEXT_SM)
                        .padding([SPACE_XS, SPACE_SM])
                        .style(move |_, status| field::field(t, status)),
                ]
                .spacing(SPACE_XS),
                column![
                    caption(t, t!("scenario.editor_loop_request").into_owned()),
                    pick_list(req_paths, inner_req, move |path: String| {
                        send(ScenarioMsg::StepLoopRequestChanged(index, path))
                    })
                    .placeholder(t!("scenario.picker_search").into_owned())
                    .width(Length::Fill)
                    .padding([SPACE_XS, SPACE_SM])
                    .style(move |_, status| dropdown_style(t, status))
                    .menu_style(move |_| dropdown_menu_style(t)),
                ]
                .spacing(SPACE_XS),
            ]
            .spacing(SPACE_SM),
        );
    } else if let Some(subflow) = &step.scenario {
        let own = dialog.selected.as_deref();
        let candidates: Vec<String> = dialog
            .scenarios
            .iter()
            .filter(|f| Some(f.stem.as_str()) != own)
            .map(|f| f.stem.clone())
            .collect();
        col = col.push(
            column![
                caption(t, t!("scenario.editor_subflow").into_owned()),
                if candidates.is_empty() {
                    Element::from(muted(t, t!("scenario.editor_no_other_scenario").into_owned()))
                } else {
                    pick_list(candidates, Some(subflow.clone()), move |stem: String| {
                        send(ScenarioMsg::StepSubflowChanged(index, stem))
                    })
                    .width(Length::Fill)
                    .padding([SPACE_XS, SPACE_SM])
                    .style(move |_, status| dropdown_style(t, status))
                    .menu_style(move |_| dropdown_menu_style(t))
                    .into()
                },
            ]
            .spacing(SPACE_XS),
        );
    } else if let Some(source) = &step.script {
        col = col.push(
            column![
                caption(t, t!("scenario.editor_script").into_owned()),
                text_input("set_var(\"stamp\", \"{{run_id}}\")", source)
                    .on_input(move |v| send(ScenarioMsg::StepScriptChanged(index, v)))
                    .width(Length::Fill)
                    .size(TEXT_SM)
                    .font(MONO)
                    .padding([SPACE_MD, SPACE_MD])
                    .style(move |_, status| field::field(t, status)),
            ]
            .spacing(SPACE_XS),
        );
    }

    col.into()
}

fn tab_vars_and_checks<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    index: usize,
    step: &'a Step,
    buf: &StepEditorDraft,
) -> Element<'a, Message> {
    let mut col = column![].spacing(SPACE_LG);

    // Clickable variables available from earlier steps!
    let prev_vars = dialog.produced_vars_with_source(index);
    if !prev_vars.is_empty() {
        let mut chips = row![].spacing(SPACE_XS);
        for (var, _src) in prev_vars {
            chips = chips.push(quick_chip(
                t,
                format!("{{{{{var}}}}}"),
                false,
                send(ScenarioMsg::CopyVarTemplate(var)),
            ));
        }
        col = col.push(
            column![
                caption(t, t!("scenario.available_vars_hint").into_owned()),
                chips.wrap(),
            ]
            .spacing(SPACE_XS),
        );
    }

    // Existing environment / collection variable names (inherited automatically!).
    if !dialog.env_var_names.is_empty() {
        let mut chips = row![].spacing(SPACE_XS);
        for var in dialog.env_var_names.iter().take(12) {
            chips = chips.push(quick_chip(
                t,
                format!("{{{{{var}}}}}"),
                false,
                send(ScenarioMsg::CopyVarTemplate(var.clone())),
            ));
        }
        col = col.push(
            column![
                caption(t, t!("scenario.inherited_env_vars").into_owned()),
                chips.wrap(),
            ]
            .spacing(SPACE_XS),
        );
    }

    // Extract section (request steps only).
    if step.request.is_some() {
        let mut ext_col = column![
            row![
                caption(t, t!("scenario.editor_extracts").into_owned()),
                Space::new().width(Length::Fill),
                text_button(
                    t,
                    t!("scenario.editor_add_extract").into_owned(),
                    Variant::Ghost,
                    ButtonSize::Compact,
                )
                .on_press(send(ScenarioMsg::StepExtractAdded(index))),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_SM);

        if step.extract.is_empty() {
            ext_col = ext_col.push(caption(t, t!("scenario.editor_no_extracts").into_owned()));
        } else {
            for (ei, ext) in step.extract.iter().enumerate() {
                ext_col = ext_col.push(
                    container(
                        column![
                            row![
                                text_input("token", &ext.var)
                                    .on_input(move |v| {
                                        send(ScenarioMsg::StepExtractChanged(
                                            index,
                                            ei,
                                            ExtractField::Var,
                                            v,
                                        ))
                                    })
                                    .width(Length::Fill)
                                    .size(TEXT_SM)
                                    .padding([SPACE_XS, SPACE_SM])
                                    .style(move |_, status| field::field(t, status)),
                                icon_button(t, icons::trash(), IconSize::Small)
                                    .on_press(send(ScenarioMsg::StepExtractRemoved(index, ei))),
                            ]
                            .spacing(SPACE_XS)
                            .align_y(Alignment::Center),
                            text_input("$.data.token", &ext.from)
                                .on_input(move |v| {
                                    send(ScenarioMsg::StepExtractChanged(
                                        index,
                                        ei,
                                        ExtractField::From,
                                        v,
                                    ))
                                })
                                .width(Length::Fill)
                                .size(TEXT_CAPTION)
                                .font(MONO)
                                .padding([SPACE_XS, SPACE_SM])
                                .style(move |_, status| field::field(t, status)),
                            checkbox(ext.optional)
                                .label(t!("scenario.editor_optional").into_owned())
                                .on_toggle(move |c| {
                                    send(ScenarioMsg::StepExtractOptionalToggled(index, ei, c))
                                })
                                .size(15.0)
                                .text_size(TEXT_CAPTION),
                        ]
                        .spacing(SPACE_XS),
                    )
                    .padding(SPACE_SM)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(t.canvas)),
                        border: Border {
                            color: t.border,
                            width: HAIRLINE,
                            radius: RADIUS_SM.into(),
                        },
                        ..Default::default()
                    }),
                );
            }
        }
        col = col.push(ext_col);
        col = col.push(hairline(t));
    }

    // Beginner-friendly Assertions with 1-click presets!
    let ops: Vec<String> = ASSERT_OPERATORS.iter().map(|s| (*s).to_owned()).collect();
    let mut assert_col = column![
        row![
            caption(t, t!("scenario.editor_asserts").into_owned()),
            Space::new().width(Length::Fill),
            text_button(
                t,
                t!("scenario.editor_add_assert").into_owned(),
                Variant::Ghost,
                ButtonSize::Compact,
            )
            .on_press(send(ScenarioMsg::StepAssertAdded(index))),
        ]
        .align_y(Alignment::Center),
        row![
            quick_chip(
                t,
                t!("scenario.assert_preset_ok").into_owned(),
                false,
                send(ScenarioMsg::StepAssertPresetAdded(index, "ok")),
            ),
            quick_chip(
                t,
                t!("scenario.assert_preset_data").into_owned(),
                false,
                send(ScenarioMsg::StepAssertPresetAdded(index, "has_data")),
            ),
            quick_chip(
                t,
                t!("scenario.assert_preset_fast").into_owned(),
                false,
                send(ScenarioMsg::StepAssertPresetAdded(index, "fast")),
            ),
        ]
        .spacing(SPACE_XS)
        .wrap(),
    ]
    .spacing(SPACE_SM);

    for (ai, assert) in step.assert.iter().enumerate() {
        let val_text = buf.assert_values.get(ai).cloned().unwrap_or_default();
        assert_col = assert_col.push(
            container(
                column![
                    row![
                        text_input("res.status", &assert.expression)
                            .on_input(move |v| {
                                send(ScenarioMsg::StepAssertChanged(
                                    index,
                                    ai,
                                    AssertField::Expression,
                                    v,
                                ))
                            })
                            .width(Length::Fill)
                            .size(TEXT_SM)
                            .padding([SPACE_XS, SPACE_SM])
                            .style(move |_, status| field::field(t, status)),
                        icon_button(t, icons::trash(), IconSize::Small)
                            .on_press(send(ScenarioMsg::StepAssertRemoved(index, ai))),
                    ]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center),
                    row![
                        pick_list(
                            ops.clone(),
                            Some(assert.operator.clone()),
                            move |op: String| {
                                send(ScenarioMsg::StepAssertChanged(
                                    index,
                                    ai,
                                    AssertField::Operator,
                                    op,
                                ))
                            },
                        )
                        .width(Length::FillPortion(1))
                        .padding([SPACE_XS, SPACE_SM])
                        .style(move |_, status| dropdown_style(t, status))
                        .menu_style(move |_| dropdown_menu_style(t)),
                        text_input("200", &val_text)
                            .on_input(move |v| {
                                send(ScenarioMsg::StepAssertChanged(
                                    index,
                                    ai,
                                    AssertField::Value,
                                    v,
                                ))
                            })
                            .width(Length::FillPortion(1))
                            .size(TEXT_SM)
                            .padding([SPACE_XS, SPACE_SM])
                            .style(move |_, status| field::field(t, status)),
                    ]
                    .spacing(SPACE_XS),
                ]
                .spacing(SPACE_XS),
            )
            .padding(SPACE_SM)
            .style(move |_| container::Style {
                background: Some(Background::Color(t.canvas)),
                border: Border {
                    color: t.border,
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            }),
        );
    }

    col = col.push(assert_col);
    col.into()
}

fn tab_advanced<'a>(
    t: &'static Tokens,
    index: usize,
    step: &'a Step,
    buf: &StepEditorDraft,
) -> Element<'a, Message> {
    let policy_options = vec![
        OnFailureOption(None),
        OnFailureOption(Some(OnFailure::StopUser)),
        OnFailureOption(Some(OnFailure::Continue)),
        OnFailureOption(Some(OnFailure::StopRun)),
    ];
    let when_val = step.when.clone().unwrap_or_default();
    column![
        column![
            caption(t, t!("scenario.when_label").into_owned()),
            text_input("{{booking_id}} != null", &when_val)
                .on_input(move |v| send(ScenarioMsg::StepWhenChanged(index, v)))
                .width(Length::Fill)
                .size(TEXT_SM)
                .padding([SPACE_XS + 2.0, SPACE_MD])
                .style(move |_, status| field::field(t, status)),
        ]
        .spacing(SPACE_XS),
        column![
            caption(t, t!("scenario.on_failure_label").into_owned()),
            pick_list(
                policy_options,
                Some(OnFailureOption(step.on_failure)),
                move |opt: OnFailureOption| send(ScenarioMsg::StepOnFailureChanged(index, opt.0)),
            )
            .width(Length::Fill)
            .padding([SPACE_XS + 2.0, SPACE_MD])
            .style(move |_, status| dropdown_style(t, status))
            .menu_style(move |_| dropdown_menu_style(t)),
        ]
        .spacing(SPACE_XS),
        column![
            caption(t, t!("scenario.think_override_label").into_owned()),
            text_input("500ms", &buf.think_text)
                .on_input(move |v| send(ScenarioMsg::StepThinkChanged(index, v)))
                .width(Length::Fill)
                .size(TEXT_SM)
                .padding([SPACE_XS + 2.0, SPACE_MD])
                .style(move |_, status| field::field(t, status)),
        ]
        .spacing(SPACE_XS),
    ]
    .spacing(SPACE_LG)
    .into()
}

/// Interactive Response tab with 1-click JSON leaf -> `extract`!
fn tab_response<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    index: usize,
    step: &'a Step,
) -> Element<'a, Message> {
    let Some(result) = dialog.last_step_result(step) else {
        return muted(t, t!("scenario.response_none").into_owned());
    };
    let status_color = match result.status.as_str() {
        "passed" => t.status.success,
        "failed" => t.status.error,
        _ => t.text_muted,
    };
    let mut col = column![
        row![
            pill(
                result
                    .http_status
                    .map_or_else(|| result.status.clone(), |c| format!("HTTP {c}")),
                soft(status_color, 0.14),
                status_color,
                None,
            ),
            mono(t, format!("{} ms", result.duration_ms)),
        ]
        .spacing(SPACE_SM)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_MD);

    if !result.url.is_empty() {
        col = col.push(
            container(
                text(result.url.clone())
                    .size(TEXT_SM)
                    .font(MONO)
                    .color(t.text_muted)
                    .wrapping(iced::widget::text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        );
    }
    if let Some(err) = &result.error {
        col = col.push(
            text(err.clone())
                .size(TEXT_SM)
                .color(t.status.error),
        );
    }

    // Parse JSON body into clickable leaf rows for 1-click Extract!
    let raw_body = if !result.response_body.is_empty() {
        &result.response_body
    } else {
        &result.response_excerpt
    };
    if let Ok(json) = serde_json::from_str::<Value>(raw_body) {
        let mut leaves = Vec::new();
        collect_json_leaves(&json, "$", 0, &mut leaves);
        if !leaves.is_empty() {
            col = col.push(hairline(t));
            col = col.push(caption(t, t!("scenario.click_to_extract_hint").into_owned()));
            let mut tree = column![].spacing(3);
            for (path, key_hint, preview) in leaves.into_iter().take(40) {
                let already = step.extract.iter().any(|e| e.from == path);
                let json_path = path.clone();
                let var_name = sanitize_var_name(&key_hint);
                tree = tree.push(
                    button(
                        row![
                            container(
                                text(path.trim_start_matches("$.").to_owned())
                                    .size(TEXT_CAPTION)
                                    .font(MONO)
                                    .color(if already { t.status.success } else { t.accent_text })
                                    .wrapping(iced::widget::text::Wrapping::None),
                            )
                            .width(Length::Fill)
                            .clip(true),
                            container(
                                text(preview)
                                    .size(TEXT_CAPTION)
                                    .color(t.text_muted)
                                    .wrapping(iced::widget::text::Wrapping::None),
                            )
                            .max_width(110.0)
                            .clip(true),
                            pill(
                                if already { "✓" } else { "+" },
                                soft(
                                    if already { t.status.success } else { t.accent },
                                    0.15,
                                ),
                                if already { t.status.success } else { t.accent_text },
                                None,
                            ),
                        ]
                        .spacing(SPACE_SM)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([SPACE_XS, SPACE_SM])
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(if already {
                            soft(t.status.success, 0.08)
                        } else if matches!(status, button::Status::Hovered) {
                            t.hover
                        } else {
                            t.canvas
                        })),
                        text_color: t.text,
                        border: Border {
                            color: if already {
                                soft(t.status.success, 0.35)
                            } else {
                                t.border
                            },
                            width: HAIRLINE,
                            radius: RADIUS_SM.into(),
                        },
                        ..Default::default()
                    })
                    .on_press(send(ScenarioMsg::ExtractFromResponse {
                        step_index: index,
                        var_name,
                        json_path,
                    })),
                );
            }
            col = col.push(tree);
        }
    } else if !raw_body.is_empty() {
        col = col.push(hairline(t));
        col = col.push(
            container(mono(t, raw_body.chars().take(1200).collect::<String>()))
                .width(Length::Fill)
                .padding(SPACE_SM)
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.canvas)),
                    border: Border {
                        color: t.border,
                        width: HAIRLINE,
                        radius: RADIUS_SM.into(),
                    },
                    ..Default::default()
                }),
        );
    }

    if !result.extracted.is_empty() {
        col = col.push(hairline(t));
        col = col.push(caption(t, t!("scenario.saved_vars_title").into_owned()));
        for (k, v) in &result.extracted {
            col = col.push(
                row![
                    pill(k.clone(), soft(t.status.success, 0.12), t.status.success, None),
                    mono(t, v.clone()),
                ]
                .spacing(SPACE_SM)
                .align_y(Alignment::Center),
            );
        }
    }

    col.into()
}

fn collect_json_leaves(
    value: &Value,
    path: &str,
    depth: usize,
    out: &mut Vec<(String, String, String)>,
) {
    if depth > 5 || out.len() >= 40 {
        return;
    }
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let child = format!("{path}.{k}");
                match v {
                    Value::Object(_) | Value::Array(_) => {
                        collect_json_leaves(v, &child, depth + 1, out);
                    }
                    _ => {
                        let preview: String = value_preview(v).chars().take(28).collect();
                        out.push((child, k.clone(), preview));
                    }
                }
            }
        }
        Value::Array(items) => {
            if let Some(first) = items.first() {
                let child = format!("{path}[0]");
                let key = path.rsplit('.').next().unwrap_or("item").to_owned();
                match first {
                    Value::Object(_) | Value::Array(_) => {
                        collect_json_leaves(first, &child, depth + 1, out);
                    }
                    _ => {
                        let preview: String = value_preview(first).chars().take(28).collect();
                        out.push((child, key, preview));
                    }
                }
            }
        }
        _ => {}
    }
}

fn value_preview(value: &Value) -> String {
    match value {
        Value::String(s) => format!("\"{s}\""),
        other => other.to_string(),
    }
}

fn sanitize_var_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        format!("var_{out}")
    } else {
        out
    }
}
