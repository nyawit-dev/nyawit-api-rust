//! Clean, full-width, dynamic Load Test studio (completely separate from Flows).
//!
//! - Zero `Detailed settings & limits` clutter! Just:
//!   1. Request tree picker (matching Collections)
//!   2. Load profile pills (`Fixed | Ramp | Spike | Peak`) + `Users` / `Ramp` / `Duration`
//!   3. Compact 1-line pass criteria chip (`error < 1% · p95 < 800ms` or `+ Apply defaults`)
//!   4. Sticky footer (`Target` + `Smoke (1×)` + `Run the load`)
//! - Draggable splitter + collapsible left config pane (`«`/`»`) for 100% width telemetry
//! - Clicking any step row in `Per langkah` opens a full **Step Detail Dialog** modal!

use std::collections::BTreeMap;
use std::time::Duration;

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use nyawit_core::scenario::{
    LoadPreset, ScenarioReport, StepResult, StepSeriesPoint, StepSummary, parse_duration,
};

use crate::i18n::t;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::ScenarioDialogState;
use crate::ui::components::banner::{BannerTone, banner};
use crate::ui::components::button::{Size as ButtonSize, Variant, button as text_button};
use crate::ui::components::field;
use crate::ui::components::icon_button::{IconSize, icon_button};
use crate::ui::components::{hairline, scroll};
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, LINE_LG, MONO, RADIUS_LG, RADIUS_SM, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS,
    TEXT_CAPTION, TEXT_LG, TEXT_MD, TEXT_SM, Tokens, UI_FONT_MEDIUM, line,
};

use super::{
    SPACE_SM, body, caption, card, chart, clock, grouped, human_duration, mono, muted, percent,
    pill, quick_chip, request_tree, right_panel_splitter, run_button, section_title, send, soft,
};

pub(super) fn view<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    narrow: bool,
) -> Element<'a, Message> {
    let dashboard = dashboard_pane(dialog, t);

    if narrow {
        let mut stacked = column![].spacing(SPACE_LG).padding(SPACE_LG).width(Length::Fill);
        if !dialog.load_panel_collapsed {
            stacked = stacked.push(config_pane(dialog, t, true));
        }
        stacked = stacked.push(dashboard);
        return scroll::vertical(t, stacked).height(Length::Fill).into();
    }

    if dialog.load_panel_collapsed {
        return container(scroll::vertical(t, dashboard).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .into();
    }

    let left_w = dialog.load_panel_width.clamp(264.0, 520.0);
    let config = config_pane(dialog, t, false);
    row![
        container(config)
            .width(Length::Fixed(left_w))
            .height(Length::Fill)
            .clip(true),
        right_panel_splitter(t, left_w, false, |w| {
            send(ScenarioMsg::LoadPanelWidthChanged(w))
        }),
        container(scroll::vertical(t, dashboard).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .clip(true)
    .into()
}

/// Focused, zero-clutter left configuration pane (no `Detailed settings & limits`!).
fn config_pane<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    narrow: bool,
) -> Element<'a, Message> {
    let req_count = dialog.draft.steps.len();

    // Clean, spacious left section: header + `+ Add request` button (opens modal dialog!)
    // + compact list of added requests, each with isolated `Atur` (Settings modal) & `×`.
    let mut req_section = column![
        row![
            body(
                t,
                t!("scenario.load_pick_requests", count = req_count).into_owned(),
            ),
            Space::new().width(Length::Fill),
            quick_chip(
                t,
                "«".to_owned(),
                false,
                send(ScenarioMsg::LoadPanelCollapsedToggled),
            ),
        ]
        .align_y(Alignment::Center),
        text_button(
            t,
            t!("scenario.add_request_btn").into_owned(),
            Variant::Secondary,
            ButtonSize::Regular,
        )
        .width(Length::Fill)
        .on_press(send(ScenarioMsg::LoadAddDialogToggled(true))),
    ]
    .spacing(SPACE_SM);

    if dialog.draft.steps.is_empty() {
        req_section = req_section.push(
            container(caption(t, t!("scenario.no_added_requests_hint").into_owned()))
                .width(Length::Fill)
                .padding([SPACE_MD, SPACE_MD])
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

    let mut added_col = column![].spacing(SPACE_XS);
    if !dialog.draft.steps.is_empty() {
        for (idx, step) in dialog.draft.steps.iter().enumerate() {
            let color = chart::request_color(t, idx);
            let label = step.label();
            added_col = added_col.push(
                container(
                    row![
                        container(
                            Space::new()
                                .width(Length::Fixed(8.0))
                                .height(Length::Fixed(8.0))
                        )
                        .style(move |_| container::Style {
                            background: Some(Background::Color(if step.enabled {
                                color
                            } else {
                                soft(t.text_muted, 0.3)
                            })),
                            border: Border {
                                radius: 4.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                        container(
                            text(label.clone())
                                .size(TEXT_SM)
                                .color(if step.enabled { t.text } else { t.text_muted })
                                .wrapping(text::Wrapping::None),
                        )
                        .width(Length::Fill)
                        .clip(true),
                        quick_chip(
                            t,
                            t!("scenario.settings_btn").into_owned(),
                            false,
                            send(ScenarioMsg::LoadStepDialogChanged(Some(label))),
                        ),
                        icon_button(t, icons::close(), IconSize::Small)
                            .on_press(send(ScenarioMsg::StepRemoved(idx))),
                    ]
                    .spacing(SPACE_XS)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([4.0, SPACE_SM])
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

    let active_preset = LoadPreset::parse(&dialog.preset_text).unwrap_or(LoadPreset::RampUp);
    let show_ramp = active_preset != LoadPreset::Fixed;

    let mut inputs = row![
        column![
            caption(t, t!("scenario.users_short").into_owned()),
            text_input("10", &dialog.users_text)
                .on_input(|v| send(ScenarioMsg::UsersChanged(v)))
                .width(Length::Fill)
                .size(TEXT_SM)
                .padding([SPACE_XS + 2.0, SPACE_SM])
                .style(move |_, status| field::field(t, status)),
        ]
        .spacing(SPACE_XS)
        .width(Length::FillPortion(1)),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::End);

    if show_ramp {
        inputs = inputs.push(
            column![
                caption(t, t!("scenario.ramp_for").into_owned()),
                text_input("30s", &dialog.ramp_text)
                    .on_input(|v| send(ScenarioMsg::RampChanged(v)))
                    .width(Length::Fill)
                    .size(TEXT_SM)
                    .padding([SPACE_XS + 2.0, SPACE_SM])
                    .style(move |_, status| field::field(t, status)),
            ]
            .spacing(SPACE_XS)
            .width(Length::FillPortion(1)),
        );
    }

    inputs = inputs.push(
        column![
            caption(t, t!("scenario.total_duration").into_owned()),
            text_input("60s", &dialog.duration_text)
                .on_input(|v| send(ScenarioMsg::DurationChanged(v)))
                .width(Length::Fill)
                .size(TEXT_SM)
                .padding([SPACE_XS + 2.0, SPACE_SM])
                .style(move |_, status| field::field(t, status)),
        ]
        .spacing(SPACE_XS)
        .width(Length::FillPortion(1)),
    );

    let th = &dialog.draft.simulation.thresholds;
    let th_line: Element<'a, Message> = if th.is_empty() {
        row![
            caption(t, t!("scenario.pass_if").into_owned()),
            Space::new().width(Length::Fill),
            quick_chip(
                t,
                t!("scenario.threshold_apply_default").into_owned(),
                false,
                send(ScenarioMsg::ThresholdQuickPreset),
            ),
        ]
        .align_y(Alignment::Center)
        .into()
    } else {
        let mut parts = Vec::new();
        if let Some(e) = th.error_rate_max {
            parts.push(format!("error < {}", percent(e.0)));
        }
        if let Some(p) = th.p95_max {
            parts.push(format!("p95 < {}", human_duration(p)));
        }
        if let Some(r) = th.throughput_min {
            parts.push(format!("≥ {r} rps"));
        }
        caption(t, format!("{}: {}", t!("scenario.pass_if"), parts.join(" · ")))
    };

    let params = column![
        caption(t, t!("scenario.load_profile_label").into_owned()),
        row![
            quick_chip(
                t,
                t!("scenario.shape_fixed").into_owned(),
                active_preset == LoadPreset::Fixed,
                send(ScenarioMsg::PresetChanged("fixed".into())),
            ),
            quick_chip(
                t,
                t!("scenario.shape_ramp").into_owned(),
                active_preset == LoadPreset::RampUp,
                send(ScenarioMsg::PresetChanged("ramp-up".into())),
            ),
            quick_chip(
                t,
                t!("scenario.shape_spike").into_owned(),
                active_preset == LoadPreset::Spike,
                send(ScenarioMsg::PresetChanged("spike".into())),
            ),
            quick_chip(
                t,
                t!("scenario.shape_peak").into_owned(),
                active_preset == LoadPreset::Peak,
                send(ScenarioMsg::PresetChanged("peak".into())),
            ),
        ]
        .spacing(SPACE_XS)
        .wrap(),
        inputs,
        th_line,
    ]
    .spacing(SPACE_SM);

    let mut form = if dialog.draft.steps.is_empty() {
        column![req_section, hairline(t), params].spacing(SPACE_MD)
    } else {
        column![req_section, added_col, hairline(t), params].spacing(SPACE_MD)
    };
    for err in dialog.panel_errors() {
        form = form.push(banner(t, BannerTone::Error, err, Vec::new()));
    }

    let target_color = if dialog.target_is_local {
        t.status.success
    } else {
        t.status.warning
    };
    let badge_text = if dialog.target_is_local {
        t!("scenario.target_local").into_owned()
    } else {
        t!("scenario.target_remote").into_owned()
    };
    let footer = container(
        column![
            row![
                container(caption(t, dialog.target_label.clone()))
                    .width(Length::Fill)
                    .clip(true),
                pill(badge_text, soft(target_color, 0.14), target_color, None),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
            if !dialog.running && req_count > 0 {
                Element::from(
                    row![
                        container(
                            text_button(
                                t,
                                t!("scenario.smoke_check").into_owned(),
                                Variant::Secondary,
                                ButtonSize::Large,
                            )
                            .width(Length::Fill)
                            .on_press(send(ScenarioMsg::SmokeCheckRequested)),
                        )
                        .width(Length::FillPortion(2)),
                        container(run_button(dialog, t, t!("scenario.run_load").into_owned()))
                            .width(Length::FillPortion(3)),
                    ]
                    .spacing(SPACE_SM),
                )
            } else {
                run_button(dialog, t, t!("scenario.run_load").into_owned())
            },
        ]
        .spacing(SPACE_SM),
    )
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
            container(form).padding(SPACE_LG).width(Length::Fill),
            hairline(t),
            footer,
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
        scroll::vertical(
            t,
            container(form)
                .padding(SPACE_LG)
                .width(Length::Fill)
                .clip(true),
        )
        .height(Length::Fill),
        hairline(t),
        footer,
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn dashboard_pane<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
) -> Element<'a, Message> {
    let mut page = column![].spacing(SPACE_MD).padding(SPACE_LG).width(Length::Fill);

    if dialog.load_panel_collapsed {
        page = page.push(
            row![
                quick_chip(
                    t,
                    t!("scenario.config_btn").into_owned(),
                    false,
                    send(ScenarioMsg::LoadPanelCollapsedToggled),
                ),
                Space::new().width(Length::Fill),
                if dialog.running {
                    Element::from(run_button(dialog, t, t!("scenario.stop").into_owned()))
                } else {
                    Element::from(Space::new())
                },
            ]
            .align_y(Alignment::Center),
        );
    }

    if dialog.running {
        if let Some(snapshot) = dialog.live.lock().expect("live lock").clone() {
            let planned_ms = parse_duration(dialog.duration_text.trim())
                .unwrap_or(Duration::from_secs(60))
                .as_millis()
                .max(1) as u64;
            page = page.push(live_status_bar(
                t,
                snapshot.elapsed_ms,
                planned_ms,
                snapshot.active_users,
                dialog.control.is_cancelled(),
            ));
            page = page.push(scope_bar(dialog, t, &snapshot.steps, &snapshot.step_series));
            page = page.push(kpi_grid_live(dialog, t, &snapshot));
            page = page.push(card(
                t,
                chart::load_view(dialog, t, &snapshot.series, &snapshot.step_series, true),
                false,
            ));
            page = page.push(endpoint_table(
                t,
                &snapshot.steps,
                snapshot.elapsed_ms,
                &snapshot.step_series,
            ));
        } else {
            page = page.push(card(
                t,
                muted(t, t!("scenario.load_starting").into_owned()),
                false,
            ));
        }
        return page.into();
    }

    if let Some(report) = &dialog.report {
        if dialog.result_stale {
            page = page.push(banner(
                t,
                BannerTone::Warning,
                t!("scenario.result_stale").into_owned(),
                Vec::new(),
            ));
        }
        page = page.push(verdict_strip(t, report));
        page = page.push(scope_bar(dialog, t, &report.steps, &report.step_series));
        page = page.push(kpi_grid_report(dialog, t, report));
        if report.series.len() >= 2 {
            page = page.push(card(
                t,
                chart::load_view(dialog, t, &report.series, &report.step_series, false),
                false,
            ));
        }
        page = page.push(endpoint_table(
            t,
            &report.steps,
            report.duration_ms,
            &report.step_series,
        ));
        return page.into();
    }

    let preset = LoadPreset::parse(&dialog.preset_text).unwrap_or(LoadPreset::RampUp);
    let users = dialog.users_text.trim().parse::<u32>().unwrap_or(10);
    let ramp_secs = parse_duration(dialog.ramp_text.trim())
        .unwrap_or(Duration::from_secs(30))
        .as_secs();
    let total_secs = parse_duration(dialog.duration_text.trim())
        .unwrap_or(Duration::from_secs(60))
        .as_secs();
    let count = dialog.requests_per_round();

    page = page.push(card(
        t,
        chart::profile_preview(t, preset, users, ramp_secs, total_secs),
        false,
    ));

    if count == 0 {
        page = page.push(card(
            t,
            container(
                column![
                    text(t!("scenario.load_ready_title").into_owned())
                        .size(TEXT_LG)
                        .font(UI_FONT_MEDIUM)
                        .color(t.text),
                    text(t!("scenario.load_empty_pick_hint").into_owned())
                        .size(TEXT_MD)
                        .color(t.text_muted),
                ]
                .spacing(SPACE_XS)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .center_x(Length::Fill)
            .padding([SPACE_LG, SPACE_LG]),
            false,
        ));
    } else {
        let mut target_rows = column![
            row![
                caption(
                    t,
                    format!("{} ({count})", t!("scenario.load_requests_label")),
                ),
                Space::new().width(Length::Fill),
                caption(t, t!("scenario.click_configure_request").into_owned()),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_XS);
        for (idx, step) in dialog.draft.steps.iter().enumerate() {
            let color = chart::request_color(t, idx);
            let req_path = step.request.as_deref().unwrap_or_default().to_owned();
            let req_for_open = req_path.clone();
            let label = step.label();
            let mut badges = Vec::new();
            let ov = &step.request_override;
            if !ov.vars.is_empty() {
                badges.push(format!("{} var", ov.vars.len()));
            }
            if ov.url.as_ref().is_some_and(|u| !u.trim().is_empty()) {
                badges.push("URL".to_owned());
            }
            if !ov.headers.is_empty() {
                badges.push(format!("{} hdr", ov.headers.len()));
            }
            if ov.body.as_ref().is_some_and(|b| !b.is_empty()) {
                badges.push("body".to_owned());
            }
            if !step.extract.is_empty() {
                badges.push(format!("{} extract", step.extract.len()));
            }
            if !step.assert.is_empty() {
                badges.push(format!("{} assert", step.assert.len()));
            }
            let badge_str = if badges.is_empty() {
                String::new()
            } else {
                badges.join(" · ")
            };
            target_rows = target_rows.push(
                container(
                    row![
                        container(
                            Space::new()
                                .width(Length::Fixed(8.0))
                                .height(Length::Fixed(8.0))
                        )
                        .style(move |_| container::Style {
                            background: Some(Background::Color(if step.enabled {
                                color
                            } else {
                                soft(t.text_muted, 0.3)
                            })),
                            border: Border {
                                radius: 4.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                        text(label.clone())
                            .size(TEXT_SM)
                            .font(UI_FONT_MEDIUM)
                            .color(if step.enabled { t.text } else { t.text_muted })
                            .wrapping(text::Wrapping::None),
                        container(
                            text(req_path)
                                .size(TEXT_CAPTION)
                                .font(MONO)
                                .color(t.text_subtle)
                                .wrapping(text::Wrapping::None),
                        )
                        .width(Length::Fill)
                        .clip(true),
                        if !badge_str.is_empty() {
                            Element::from(caption(t, badge_str))
                        } else {
                            Element::from(Space::new().width(0.0))
                        },
                        quick_chip(
                            t,
                            t!("scenario.open_source_request").into_owned(),
                            false,
                            send(ScenarioMsg::OpenSourceRequest(req_for_open)),
                        ),
                    ]
                    .spacing(SPACE_SM)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([SPACE_XS + 2.0, SPACE_SM])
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
        page = page.push(card(t, target_rows, false));
    }

    page.into()
}

fn live_status_bar<'a>(
    t: &'static Tokens,
    elapsed_ms: u64,
    planned_ms: u64,
    users: u32,
    stopping: bool,
) -> Element<'a, Message> {
    let frac = (elapsed_ms as f32 / planned_ms.max(1) as f32).clamp(0.03, 1.0);
    let accent = if stopping {
        t.status.warning
    } else {
        t.accent
    };
    let label = if stopping {
        t!("scenario.stopping_status", users = users).into_owned()
    } else {
        t!("scenario.running_status", users = users).into_owned()
    };
    let fill_units = (frac * 100.0).round().clamp(3.0, 100.0) as u16;
    let empty_units = 100u16.saturating_sub(fill_units);
    let mut bar_row = row![
        container(Space::new().height(Length::Fixed(6.0)))
            .width(Length::FillPortion(fill_units))
            .style(move |_| container::Style {
                background: Some(Background::Color(accent)),
                border: Border {
                    radius: 3.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
    ]
    .width(Length::Fill);
    if empty_units > 0 {
        bar_row = bar_row.push(Space::new().width(Length::FillPortion(empty_units)));
    }
    let bar = container(bar_row)
        .width(Length::Fill)
        .height(Length::Fixed(6.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(t.border)),
            border: Border {
                radius: 3.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });
    container(
        column![
            row![
                icons::dot(accent),
                text(label)
                    .size(TEXT_SM)
                    .font(UI_FONT_MEDIUM)
                    .color(t.text),
                Space::new().width(Length::Fill),
                mono(
                    t,
                    format!(
                        "{} / {}",
                        clock(Duration::from_millis(elapsed_ms)),
                        clock(Duration::from_millis(planned_ms))
                    ),
                ),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
            bar,
        ]
        .spacing(SPACE_XS),
    )
    .width(Length::Fill)
    .padding([SPACE_SM, SPACE_MD])
    .style(move |_| container::Style {
        background: Some(Background::Color(soft(accent, 0.08))),
        border: Border {
            color: soft(accent, 0.35),
            width: HAIRLINE,
            radius: RADIUS_SM.into(),
        },
        ..Default::default()
    })
    .into()
}

fn scope_bar<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    steps: &[StepSummary],
    step_series: &BTreeMap<String, Vec<StepSeriesPoint>>,
) -> Element<'a, Message> {
    if steps.len() < 2 {
        return Space::new().height(0.0).into();
    }
    let mut bar = row![quick_chip(
        t,
        format!("{} ({})", t!("scenario.chart_all"), steps.len()),
        dialog.load_scope_step.is_none(),
        send(ScenarioMsg::LoadScopeChanged(None)),
    )]
    .spacing(SPACE_XS)
    .align_y(Alignment::Center);
    for (idx, step) in steps.iter().enumerate() {
        let color = if let Some(pos) = step_series.keys().position(|k| k == &step.step) {
            chart::request_color(t, pos)
        } else {
            chart::request_color(t, idx)
        };
        let active = dialog.load_scope_step.as_deref() == Some(step.step.as_str());
        let name = step.step.clone();
        bar = bar.push(
            button(
                row![
                    container(
                        Space::new()
                            .width(Length::Fixed(7.0))
                            .height(Length::Fixed(7.0))
                    )
                    .style(move |_| container::Style {
                        background: Some(Background::Color(color)),
                        border: Border {
                            radius: 3.5.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                    text(name.clone())
                        .size(TEXT_CAPTION)
                        .font(UI_FONT_MEDIUM)
                        .color(if active { t.text } else { t.text_muted })
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            )
            .padding([3.0, SPACE_MD])
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if active {
                    soft(color, 0.16)
                } else if matches!(status, button::Status::Hovered) {
                    t.hover
                } else {
                    t.canvas
                })),
                text_color: t.text,
                border: Border {
                    color: if active {
                        soft(color, 0.55)
                    } else {
                        t.border
                    },
                    width: HAIRLINE,
                    radius: RADIUS_LG.into(),
                },
                ..Default::default()
            })
            .on_press(send(ScenarioMsg::LoadScopeChanged(Some(name)))),
        );
    }
    bar.wrap().into()
}

fn kpi_grid_live<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    snap: &nyawit_core::scenario::LiveSnapshot,
) -> Element<'a, Message> {
    if let Some(scope) = &dialog.load_scope_step
        && let Some(step) = snap.steps.iter().find(|s| &s.step == scope)
    {
        let total = step.passed + step.failed;
        let secs = (snap.elapsed_ms as f64 / 1000.0).max(0.001);
        let rps = total as f64 / secs;
        let err = if total == 0 {
            0.0
        } else {
            step.failed as f64 * 100.0 / total as f64
        };
        return kpi_six(
            t,
            snap.active_users,
            rps,
            total,
            step.latency.avg_ms,
            step.latency.p95_ms,
            step.latency.p99_ms,
            err,
        );
    }
    kpi_six(
        t,
        snap.active_users,
        snap.throughput_rps,
        snap.total_requests,
        snap.avg_ms,
        snap.p95_ms,
        snap.p99_ms,
        snap.error_rate,
    )
}

fn kpi_grid_report<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    report: &ScenarioReport,
) -> Element<'a, Message> {
    if let Some(scope) = &dialog.load_scope_step
        && let Some(step) = report.steps.iter().find(|s| &s.step == scope)
    {
        let total = step.passed + step.failed;
        let secs = (report.duration_ms as f64 / 1000.0).max(0.001);
        let rps = total as f64 / secs;
        let err = if total == 0 {
            0.0
        } else {
            step.failed as f64 * 100.0 / total as f64
        };
        return kpi_six(
            t,
            report.users,
            rps,
            total,
            step.latency.avg_ms,
            step.latency.p95_ms,
            step.latency.p99_ms,
            err,
        );
    }
    kpi_six(
        t,
        report.users,
        report.throughput_rps,
        report.total_requests,
        report.latency.avg_ms,
        report.latency.p95_ms,
        report.latency.p99_ms,
        report.error_rate,
    )
}

fn fmt_ms_compact(ms: f64) -> String {
    if ms >= 1000.0 {
        format!("{:.1}s", ms / 1000.0)
    } else {
        format!("{ms:.0} ms")
    }
}

#[allow(clippy::too_many_arguments)]
fn kpi_six<'a>(
    t: &'static Tokens,
    users: u32,
    rps: f64,
    total: u64,
    avg_ms: f64,
    p95_ms: f64,
    _p99_ms: f64,
    error_rate: f64,
) -> Element<'a, Message> {
    let kpi = |label: String, val: String, color: Color| {
        container(card(
            t,
            column![
                container(
                    text(label)
                        .size(TEXT_CAPTION)
                        .color(t.text_muted)
                        .wrapping(text::Wrapping::None),
                )
                .width(Length::Fill)
                .clip(true),
                container(
                    text(val)
                        .size(TEXT_LG)
                        .font(UI_FONT_MEDIUM)
                        .color(color)
                        .wrapping(text::Wrapping::None),
                )
                .width(Length::Fill)
                .clip(true),
            ]
            .spacing(SPACE_XS),
            false,
        ))
        .width(Length::FillPortion(1))
        .clip(true)
    };
    row![
        kpi(t!("scenario.chart_users").into_owned(), format!("{users}"), t.text),
        kpi(t!("scenario.kpi_rps").into_owned(), format!("{rps:.0}"), t.text),
        kpi(t!("scenario.kpi_total").into_owned(), grouped(total), t.text),
        kpi(t!("scenario.kpi_avg").into_owned(), fmt_ms_compact(avg_ms), t.text),
        kpi("p95".to_owned(), fmt_ms_compact(p95_ms), t.text),
        kpi(
            t!("scenario.chart_error").into_owned(),
            percent(error_rate),
            if error_rate > 0.0 {
                t.status.error
            } else {
                t.text_muted
            },
        ),
    ]
    .spacing(SPACE_SM)
    .width(Length::Fill)
    .clip(true)
    .into()
}

fn verdict_strip<'a>(t: &'static Tokens, report: &ScenarioReport) -> Element<'a, Message> {
    let dur = human_duration(Duration::from_millis(report.duration_ms));
    let (accent, headline) = if report.cancelled {
        (
            t.status.warning,
            t!("scenario.verdict_stopped", users = report.users, duration = dur).into_owned(),
        )
    } else if report.passed {
        (
            t.status.success,
            t!(
                "scenario.verdict_passed",
                users = report.users,
                duration = dur,
                error = percent(report.error_rate)
            )
            .into_owned(),
        )
    } else {
        (
            t.status.error,
            t!(
                "scenario.verdict_failed",
                users = report.users,
                duration = dur,
                error = percent(report.error_rate)
            )
            .into_owned(),
        )
    };
    container(
        text(headline)
            .size(TEXT_LG)
            .line_height(line(LINE_LG))
            .font(UI_FONT_MEDIUM)
            .color(accent),
    )
    .width(Length::Fill)
    .padding([SPACE_SM + 2.0, SPACE_LG])
    .style(move |_| container::Style {
        background: Some(Background::Color(soft(accent, 0.12))),
        border: Border {
            color: soft(accent, 0.45),
            width: HAIRLINE,
            radius: RADIUS_LG.into(),
        },
        ..Default::default()
    })
    .into()
}

/// Clicking ANY row opens the full **Step Detail Dialog** modal!
fn endpoint_table<'a>(
    t: &'static Tokens,
    steps: &[StepSummary],
    elapsed_ms: u64,
    step_series: &BTreeMap<String, Vec<StepSeriesPoint>>,
) -> Element<'a, Message> {
    let max_p95 = steps
        .iter()
        .map(|s| s.latency.p95_ms)
        .fold(1.0_f64, f64::max);
    let secs = (elapsed_ms as f64 / 1000.0).max(0.001);

    let header = container(
        row![
            container(caption(t, t!("scenario.col_step").into_owned())).width(Length::Fill),
            container(caption(t, t!("scenario.kpi_reqs").into_owned()))
                .width(Length::Fixed(64.0))
                .align_x(Alignment::End),
            container(caption(t, t!("scenario.kpi_rps").into_owned()))
                .width(Length::Fixed(56.0))
                .align_x(Alignment::End),
            container(caption(t, "p50".to_owned()))
                .width(Length::Fixed(60.0))
                .align_x(Alignment::End),
            container(caption(t, "p95".to_owned()))
                .width(Length::Fixed(60.0))
                .align_x(Alignment::End),
            container(caption(t, "p99".to_owned()))
                .width(Length::Fixed(60.0))
                .align_x(Alignment::End),
            container(caption(t, t!("scenario.chart_error").into_owned()))
                .width(Length::Fixed(64.0))
                .align_x(Alignment::End),
        ]
        .spacing(SPACE_SM),
    )
    .padding([SPACE_XS, SPACE_MD]);

    let mut table = column![
        row![
            section_title(t, t!("scenario.per_step").into_owned()),
            Space::new().width(Length::Fill),
            caption(t, t!("scenario.click_row_detail").into_owned()),
        ]
        .align_y(Alignment::Center),
        header,
    ]
    .spacing(SPACE_XS);

    for (idx, s) in steps.iter().enumerate() {
        let total = s.passed + s.failed;
        let rps = total as f64 / secs;
        let err = if total == 0 {
            0.0
        } else {
            s.failed as f64 / total as f64 * 100.0
        };
        let color = if let Some(pos) = step_series.keys().position(|k| k == &s.step) {
            chart::request_color(t, pos)
        } else {
            chart::request_color(t, idx)
        };
        let frac = ((s.latency.p95_ms / max_p95) as f32).clamp(0.03, 1.0);
        let fill_units = (frac * 100.0).round() as u16;
        let empty_units = 100u16.saturating_sub(fill_units);
        let lat_bar = row![
            container(Space::new().height(Length::Fixed(4.0)))
                .width(Length::FillPortion(fill_units.max(1)))
                .style(move |_| container::Style {
                    background: Some(Background::Color(soft(color, 0.75))),
                    border: Border {
                        radius: 2.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            container(Space::new().height(Length::Fixed(4.0)))
                .width(Length::FillPortion(empty_units.max(1)))
                .style(move |_| container::Style {
                    background: Some(Background::Color(soft(t.border, 0.45))),
                    border: Border {
                        radius: 2.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        ]
        .width(Length::Fill);

        let step_label = s.step.clone();
        table = table.push(
            button(
                row![
                    container(
                        column![
                            row![
                                container(
                                    Space::new()
                                        .width(Length::Fixed(8.0))
                                        .height(Length::Fixed(8.0))
                                )
                                .style(move |_| container::Style {
                                    background: Some(Background::Color(color)),
                                    border: Border {
                                        radius: 4.0.into(),
                                        ..Default::default()
                                    },
                                    ..Default::default()
                                }),
                                container(
                                    text(step_label.clone())
                                        .size(TEXT_SM)
                                        .font(UI_FONT_MEDIUM)
                                        .color(t.text)
                                        .wrapping(text::Wrapping::None),
                                )
                                .width(Length::Fill)
                                .clip(true),
                            ]
                            .spacing(SPACE_SM)
                            .align_y(Alignment::Center),
                            lat_bar,
                        ]
                        .spacing(4.0),
                    )
                    .width(Length::Fill),
                    container(mono(t, grouped(total)))
                        .width(Length::Fixed(64.0))
                        .align_x(Alignment::End),
                    container(mono(t, format!("{rps:.0}")))
                        .width(Length::Fixed(56.0))
                        .align_x(Alignment::End),
                    container(mono(t, format!("{:.0}", s.latency.median_ms)))
                        .width(Length::Fixed(60.0))
                        .align_x(Alignment::End),
                    container(mono(t, format!("{:.0}", s.latency.p95_ms)))
                        .width(Length::Fixed(60.0))
                        .align_x(Alignment::End),
                    container(mono(t, format!("{:.0}", s.latency.p99_ms)))
                        .width(Length::Fixed(60.0))
                        .align_x(Alignment::End),
                    container(
                        text(percent(err))
                            .size(TEXT_SM)
                            .font(MONO)
                            .color(if s.failed > 0 {
                                t.status.error
                            } else {
                                t.text_muted
                            }),
                    )
                    .width(Length::Fixed(64.0))
                    .align_x(Alignment::End),
                ]
                .spacing(SPACE_SM)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([SPACE_SM + 1.0, SPACE_MD])
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if matches!(status, button::Status::Hovered) {
                        t.hover
                    } else {
                        t.surface
                    },
                )),
                text_color: t.text,
                border: Border {
                    color: if matches!(status, button::Status::Hovered) {
                        soft(color, 0.5)
                    } else {
                        t.border
                    },
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            })
            .on_press(send(ScenarioMsg::LoadStepDialogChanged(Some(step_label)))),
        );
    }
    table.into()
}

/// Spacious modal dialog to browse the full Collections tree and add
/// requests one-by-one into the Load Test (no cramped sidebar tree!).
pub(super) fn add_request_dialog<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
) -> Element<'a, Message> {
    let needle = dialog.load_search.trim().to_ascii_lowercase();
    let matching: Vec<_> = dialog
        .request_choices
        .iter()
        .filter(|c| {
            needle.is_empty()
                || c.name.to_ascii_lowercase().contains(&needle)
                || c.path.to_ascii_lowercase().contains(&needle)
                || c.method.to_ascii_lowercase().contains(&needle)
        })
        .collect();
    let searching = !needle.is_empty();

    let tree_body: Element<'a, Message> = if dialog.request_choices.is_empty() {
        caption(t, t!("scenario.no_requests").into_owned())
    } else if matching.is_empty() {
        caption(t, t!("scenario.picker_no_match").into_owned())
    } else {
        let cfg = request_tree::TreeConfig {
            expanded: &dialog.load_expanded_folders,
            searching,
            show_url: true,
            selected_paths: None,
            on_toggle_folder: |k| send(ScenarioMsg::LoadFolderToggled(k)),
            on_click_request: |p| send(ScenarioMsg::LoadRequestAdded(p)),
            on_toggle_checkbox: None,
        };
        let (el, _) = request_tree::view(t, &matching, &cfg);
        el
    };

    let added_count = dialog.draft.steps.len();
    let header = row![
        text(t!("scenario.add_request_dialog_title").into_owned())
            .size(TEXT_LG)
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        if added_count > 0 {
            Element::from(pill(
                t!("scenario.added_count_badge", count = added_count).into_owned(),
                soft(t.accent, 0.14),
                t.accent_text,
                None,
            ))
        } else {
            Element::from(Space::new().width(0.0))
        },
        Space::new().width(Length::Fill),
        icon_button(t, icons::close(), IconSize::Small)
            .on_press(send(ScenarioMsg::LoadAddDialogToggled(false))),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);

    let search = row![
        icons::search().size(15.0).color(t.text_muted),
        text_input(&t!("scenario.picker_search"), &dialog.load_search)
            .on_input(|v| send(ScenarioMsg::LoadSearchChanged(v)))
            .width(Length::Fill)
            .size(TEXT_MD)
            .padding([SPACE_SM, SPACE_MD])
            .style(move |_, status| field::field(t, status)),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);

    let modal_content = column![
        header,
        caption(t, t!("scenario.add_request_dialog_hint").into_owned()),
        search,
        container(
            scroll::both(t, tree_body)
                .width(Length::Fill)
                .height(Length::Fixed(340.0)),
        )
        .width(Length::Fill)
        .clip(true)
        .padding(SPACE_XS)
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
            Space::new().width(Length::Fill),
            text_button(
                t,
                t!("scenario.done_btn").into_owned(),
                Variant::Primary,
                ButtonSize::Regular,
            )
            .on_press(send(ScenarioMsg::LoadAddDialogToggled(false))),
        ],
    ]
    .spacing(SPACE_MD);

    let modal = container(modal_content)
        .width(Length::Fixed(660.0))
        .padding(SPACE_XL)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.raised)),
            border: Border {
                color: t.border_strong,
                width: HAIRLINE,
                radius: RADIUS_LG.into(),
            },
            ..Default::default()
        });

    crate::ui::widgets::overlay::modal_layer(
        modal,
        send(ScenarioMsg::LoadAddDialogToggled(false)),
        |card| {
            container(card)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .padding(SPACE_XL)
                .style(|_| container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.58))),
                    ..Default::default()
                })
                .into()
        },
    )
}

/// Full-detail modal dialog shown when a user clicks any step row in Load Test.
pub(super) fn step_detail_dialog<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    step_name: &str,
) -> Element<'a, Message> {
    let live_snap = if dialog.running {
        dialog.live.lock().expect("live lock").clone()
    } else {
        None
    };

    let (step_summary, elapsed_ms, step_pts, success_samples, failed_samples): (
        Option<StepSummary>,
        u64,
        Vec<StepSeriesPoint>,
        Vec<StepResult>,
        Vec<StepResult>,
    ) = if let Some(snap) = live_snap {
        let s = snap.steps.iter().find(|s| s.step == step_name).cloned();
        let pts = snap
            .step_series
            .get(step_name)
            .cloned()
            .unwrap_or_default();
        let ok_res = snap
            .recent_success
            .get(step_name)
            .cloned()
            .unwrap_or_default();
        let err_res = snap
            .recent_failed
            .get(step_name)
            .cloned()
            .unwrap_or_default();
        (s, snap.elapsed_ms, pts, ok_res, err_res)
    } else if let Some(report) = &dialog.report {
        let s = report.steps.iter().find(|s| s.step == step_name).cloned();
        let pts = report
            .step_series
            .get(step_name)
            .cloned()
            .unwrap_or_default();
        let ok_res: Vec<StepResult> = report
            .results
            .iter()
            .filter(|r| r.step == step_name && r.status == "passed")
            .take(24)
            .cloned()
            .collect();
        let err_res: Vec<StepResult> = report
            .results
            .iter()
            .filter(|r| r.step == step_name && r.status == "failed")
            .take(24)
            .cloned()
            .collect();
        (s, report.duration_ms, pts, ok_res, err_res)
    } else {
        (None, 0, Vec::new(), Vec::new(), Vec::new())
    };

    let color_idx = dialog
        .report
        .as_ref()
        .and_then(|r| r.step_series.keys().position(|k| k == step_name))
        .unwrap_or(0);
    let accent = chart::request_color(t, color_idx);

    let step_idx = dialog
        .draft
        .steps
        .iter()
        .position(|s| s.label() == step_name);
    let step_ref = step_idx.and_then(|i| dialog.draft.steps.get(i));
    let req_path_opt = step_ref.and_then(|s| s.request.clone());

    let mut header = row![
        container(
            Space::new()
                .width(Length::Fixed(10.0))
                .height(Length::Fixed(10.0))
        )
        .style(move |_| container::Style {
            background: Some(Background::Color(accent)),
            border: Border {
                radius: 5.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }),
        text(step_name.to_owned())
            .size(TEXT_LG)
            .font(UI_FONT_MEDIUM)
            .color(t.text),
        Space::new().width(Length::Fill),
    ]
    .spacing(SPACE_SM)
    .align_y(Alignment::Center);
    if let Some(req_p) = req_path_opt.clone() {
        header = header.push(quick_chip(
            t,
            t!("scenario.open_source_request").into_owned(),
            false,
            send(ScenarioMsg::OpenSourceRequest(req_p)),
        ));
    }
    header = header.push(
        icon_button(t, icons::close(), IconSize::Small)
            .on_press(send(ScenarioMsg::LoadStepDialogChanged(None))),
    );

    let mut content = column![header, hairline(t)].spacing(SPACE_MD);

    // Per-request independent settings (enabled, extract variables, assertions, condition).
    if let (Some(idx), Some(step)) = (step_idx, step_ref) {
        let mut settings_col = column![
            row![
                caption(t, t!("scenario.request_settings_isolated").into_owned()),
                Space::new().width(Length::Fill),
                iced::widget::toggler(step.enabled)
                    .label(t!("scenario.step_enabled").into_owned())
                    .on_toggle(move |on| send(ScenarioMsg::StepEnabledToggled(idx, on)))
                    .size(18.0)
                    .style(move |_, status| super::switch_style(t, step.enabled, status)),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_SM);

        if let Some(req_p) = &step.request {
            let saved_choice = dialog.request_choices.iter().find(|c| c.path == *req_p);
            let mut info_row = row![
                text(req_p.clone())
                    .size(TEXT_CAPTION)
                    .font(MONO)
                    .color(t.text_muted),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center);
            if let Some(choice) = saved_choice
                && !choice.url.trim().is_empty()
            {
                let method = choice.method.to_ascii_uppercase();
                let m_color = t.method_color(&method);
                info_row = info_row
                    .push(pill(method, soft(m_color, 0.14), m_color, None))
                    .push(
                        container(
                            text(choice.url.clone())
                                .size(TEXT_CAPTION)
                                .font(MONO)
                                .color(t.text_subtle)
                                .wrapping(text::Wrapping::None),
                        )
                        .width(Length::Fill)
                        .clip(true),
                    );
            }
            settings_col = settings_col.push(info_row);
        }

        // Per-request Extract variables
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
                .on_press(send(ScenarioMsg::StepExtractAdded(idx))),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_XS);
        for (ei, ext) in step.extract.iter().enumerate() {
            ext_col = ext_col.push(
                row![
                    text_input("token", &ext.var)
                        .on_input(move |v| {
                            send(ScenarioMsg::StepExtractChanged(
                                idx,
                                ei,
                                crate::message::ExtractField::Var,
                                v,
                            ))
                        })
                        .width(Length::FillPortion(2))
                        .size(TEXT_SM)
                        .padding([SPACE_XS, SPACE_SM])
                        .style(move |_, status| field::field(t, status)),
                    text_input("$.data.token", &ext.from)
                        .on_input(move |v| {
                            send(ScenarioMsg::StepExtractChanged(
                                idx,
                                ei,
                                crate::message::ExtractField::From,
                                v,
                            ))
                        })
                        .width(Length::FillPortion(3))
                        .size(TEXT_CAPTION)
                        .font(MONO)
                        .padding([SPACE_XS, SPACE_SM])
                        .style(move |_, status| field::field(t, status)),
                    icon_button(t, icons::trash(), IconSize::Small)
                        .on_press(send(ScenarioMsg::StepExtractRemoved(idx, ei))),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            );
        }
        settings_col = settings_col.push(ext_col);

        // Per-request Assertions (1-click presets + editable rows)
        let buf_asserts = dialog.step_drafts.get(idx);
        let mut assert_col = column![
            row![
                caption(t, t!("scenario.editor_asserts").into_owned()),
                Space::new().width(Length::Fill),
                quick_chip(
                    t,
                    t!("scenario.assert_preset_ok").into_owned(),
                    false,
                    send(ScenarioMsg::StepAssertPresetAdded(idx, "ok")),
                ),
                quick_chip(
                    t,
                    t!("scenario.assert_preset_data").into_owned(),
                    false,
                    send(ScenarioMsg::StepAssertPresetAdded(idx, "has_data")),
                ),
                quick_chip(
                    t,
                    t!("scenario.assert_preset_fast").into_owned(),
                    false,
                    send(ScenarioMsg::StepAssertPresetAdded(idx, "fast")),
                ),
            ]
            .spacing(SPACE_XS)
            .align_y(Alignment::Center),
        ]
        .spacing(SPACE_XS);
        for (ai, assert) in step.assert.iter().enumerate() {
            let val_text = buf_asserts
                .and_then(|b| b.assert_values.get(ai))
                .cloned()
                .unwrap_or_default();
            assert_col = assert_col.push(
                row![
                    text_input("res.status", &assert.expression)
                        .on_input(move |v| {
                            send(ScenarioMsg::StepAssertChanged(
                                idx,
                                ai,
                                crate::message::AssertField::Expression,
                                v,
                            ))
                        })
                        .width(Length::FillPortion(3))
                        .size(TEXT_SM)
                        .padding([SPACE_XS, SPACE_SM])
                        .style(move |_, status| field::field(t, status)),
                    text_input("in", &assert.operator)
                        .on_input(move |v| {
                            send(ScenarioMsg::StepAssertChanged(
                                idx,
                                ai,
                                crate::message::AssertField::Operator,
                                v,
                            ))
                        })
                        .width(Length::FillPortion(1))
                        .size(TEXT_SM)
                        .padding([SPACE_XS, SPACE_SM])
                        .style(move |_, status| field::field(t, status)),
                    text_input("[200, 201]", &val_text)
                        .on_input(move |v| {
                            send(ScenarioMsg::StepAssertChanged(
                                idx,
                                ai,
                                crate::message::AssertField::Value,
                                v,
                            ))
                        })
                        .width(Length::FillPortion(2))
                        .size(TEXT_SM)
                        .padding([SPACE_XS, SPACE_SM])
                        .style(move |_, status| field::field(t, status)),
                    icon_button(t, icons::trash(), IconSize::Small)
                        .on_press(send(ScenarioMsg::StepAssertRemoved(idx, ai))),
                ]
                .spacing(SPACE_XS)
                .align_y(Alignment::Center),
            );
        }
        settings_col = settings_col.push(assert_col);
        content = content.push(
            container(settings_col)
                .width(Length::Fill)
                .padding(SPACE_MD)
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

    if let Some(s) = &step_summary {
        let total = s.passed + s.failed;
        let secs = (elapsed_ms as f64 / 1000.0).max(0.001);
        let rps = total as f64 / secs;
        let err = if total == 0 {
            0.0
        } else {
            s.failed as f64 * 100.0 / total as f64
        };
        let stat = |label: &str, value: String, color: Color| {
            container(
                column![
                    caption(t, label.to_owned()),
                    text(value)
                        .size(TEXT_LG)
                        .font(UI_FONT_MEDIUM)
                        .color(color),
                ]
                .spacing(2.0),
            )
            .width(Length::FillPortion(1))
            .padding([SPACE_SM, SPACE_MD])
            .style(move |_| container::Style {
                background: Some(Background::Color(t.canvas)),
                border: Border {
                    color: t.border,
                    width: HAIRLINE,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            })
        };

        content = content.push(
            row![
                stat(&t!("scenario.kpi_total"), grouped(total), t.text),
                stat(&t!("scenario.kpi_passed"), grouped(s.passed), t.status.success),
                stat(
                    &t!("scenario.kpi_failed"),
                    grouped(s.failed),
                    if s.failed > 0 { t.status.error } else { t.text_muted },
                ),
                stat(&t!("scenario.kpi_skipped"), grouped(s.skipped), t.text_muted),
                stat(&t!("scenario.kpi_rps"), format!("{rps:.1}"), t.text),
                stat(
                    &format!("{} %", t!("scenario.chart_error")),
                    percent(err),
                    if err > 0.0 { t.status.error } else { t.text_muted },
                ),
            ]
            .spacing(SPACE_SM),
        );

        content = content.push(caption(t, t!("scenario.latency_breakdown").into_owned()));
        content = content.push(
            row![
                stat(&t!("scenario.kpi_avg"), format!("{:.1} ms", s.latency.avg_ms), t.text),
                stat("p50", format!("{:.1} ms", s.latency.median_ms), t.text),
                stat("p90", format!("{:.1} ms", s.latency.p90_ms), t.text),
                stat("p95", format!("{:.1} ms", s.latency.p95_ms), t.status.warning),
                stat("p99", format!("{:.1} ms", s.latency.p99_ms), t.text),
                stat(&t!("scenario.kpi_max"), format!("{:.1} ms", s.latency.max_ms), t.text),
            ]
            .spacing(SPACE_SM),
        );
    }

    if step_pts.len() >= 2 {
        content = content.push(card(
            t,
            chart::single_step_chart(t, step_name, accent, &step_pts, 2),
            false,
        ));
    }

    // HTTP status code breakdown pills + separated All | Success | Failed response tabs!
    let status_counts = step_summary
        .as_ref()
        .map(|s| &s.status_counts)
        .filter(|m| !m.is_empty());
    if let Some(counts) = status_counts {
        let mut status_bar = row![
            caption(t, t!("scenario.status_breakdown").into_owned()),
            quick_chip(
                t,
                t!("scenario.chart_all").into_owned(),
                dialog.load_status_filter.is_none(),
                send(ScenarioMsg::LoadStatusFilterChanged(None)),
            ),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
        for (code, count) in counts {
            let is_err = code == "ERR" || code.starts_with('4') || code.starts_with('5');
            let active = dialog.load_status_filter.as_deref() == Some(code.as_str());
            let code_color = if is_err {
                t.status.error
            } else if code.starts_with('3') {
                t.status.warning
            } else {
                t.status.success
            };
            let code_owned = code.clone();
            status_bar = status_bar.push(
                button(
                    text(format!("{code} × {count}"))
                        .size(TEXT_CAPTION)
                        .font(MONO)
                        .color(if active { code_color } else { t.text }),
                )
                .padding([2.0, SPACE_SM])
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(if active {
                        soft(code_color, 0.22)
                    } else if matches!(status, button::Status::Hovered) {
                        soft(code_color, 0.14)
                    } else {
                        soft(code_color, 0.08)
                    })),
                    text_color: t.text,
                    border: Border {
                        color: soft(code_color, if active { 0.7 } else { 0.35 }),
                        width: HAIRLINE,
                        radius: RADIUS_LG.into(),
                    },
                    ..Default::default()
                })
                .on_press(send(ScenarioMsg::LoadStatusFilterChanged(Some(code_owned)))),
            );
        }
        content = content.push(status_bar.wrap());
    }

    let ok_total = step_summary
        .as_ref()
        .map_or(success_samples.len() as u64, |s| s.passed);
    let err_total = step_summary
        .as_ref()
        .map_or(failed_samples.len() as u64, |s| s.failed);
    if !success_samples.is_empty() || !failed_samples.is_empty() {
        let filter = dialog.load_response_filter.min(2);
        let status_filter = dialog.load_status_filter.as_deref();
        let combined: Vec<&StepResult> = match filter {
            1 => success_samples.iter().collect(),
            2 => failed_samples.iter().collect(),
            _ => failed_samples
                .iter()
                .chain(success_samples.iter())
                .collect(),
        };
        let filtered: Vec<&StepResult> = combined
            .into_iter()
            .filter(|r| match status_filter {
                None => true,
                Some("ERR") => r.http_status.is_none_or(|c| c == 0),
                Some(code) => r.http_status.is_some_and(|c| c.to_string() == code),
            })
            .collect();

        let tab_bar = row![
            quick_chip(
                t,
                format!("{} ({})", t!("scenario.chart_all"), ok_total + err_total),
                filter == 0,
                send(ScenarioMsg::LoadResponseFilterChanged(0)),
            ),
            quick_chip(
                t,
                format!("{} ({ok_total})", t!("scenario.kpi_passed")),
                filter == 1,
                send(ScenarioMsg::LoadResponseFilterChanged(1)),
            ),
            quick_chip(
                t,
                format!("{} ({err_total})", t!("scenario.kpi_failed")),
                filter == 2,
                send(ScenarioMsg::LoadResponseFilterChanged(2)),
            ),
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center);
        content = content.push(tab_bar);

        if filtered.is_empty() {
            content = content.push(caption(t, t!("scenario.no_matching_responses").into_owned()));
        } else {
            let mut rows = column![].spacing(SPACE_XS);
            for r in filtered.iter().take(12) {
                let status_color = if r.status == "failed" {
                    t.status.error
                } else {
                    t.status.success
                };
                let code = r
                    .http_status
                    .filter(|&c| c > 0)
                    .map_or_else(|| "ERR".to_owned(), |c| format!("HTTP {c}"));
                let outcome_label = if r.status == "failed" {
                    t!("scenario.kpi_failed").into_owned()
                } else {
                    t!("scenario.kpi_passed").into_owned()
                };
                let detail = r
                    .error
                    .clone()
                    .filter(|e| !e.is_empty())
                    .unwrap_or_else(|| r.response_excerpt.clone());
                rows = rows.push(
                    container(
                        column![
                            row![
                                pill(code, soft(status_color, 0.14), status_color, None),
                                pill(outcome_label, soft(status_color, 0.08), status_color, None),
                                container(
                                    text(r.url.clone())
                                        .size(TEXT_CAPTION)
                                        .font(MONO)
                                        .color(t.text_muted)
                                        .wrapping(text::Wrapping::None),
                                )
                                .width(Length::Fill)
                                .clip(true),
                                mono(t, format!("{} ms", r.duration_ms)),
                            ]
                            .spacing(SPACE_SM)
                            .align_y(Alignment::Center),
                            if !detail.trim().is_empty() {
                                Element::from(
                                    text(detail.chars().take(220).collect::<String>())
                                        .size(TEXT_CAPTION)
                                        .font(MONO)
                                        .color(t.text_subtle),
                                )
                            } else {
                                Element::from(Space::new().height(0.0))
                            },
                        ]
                        .spacing(3.0),
                    )
                    .width(Length::Fill)
                    .padding([SPACE_XS + 2.0, SPACE_MD])
                    .style(move |_| container::Style {
                        background: Some(Background::Color(t.canvas)),
                        border: Border {
                            color: soft(status_color, 0.3),
                            width: HAIRLINE,
                            radius: RADIUS_SM.into(),
                        },
                        ..Default::default()
                    }),
                );
            }
            content = content.push(rows);
        }
    }

    let modal = container(
        scroll::vertical(t, content)
            .height(Length::Shrink),
    )
    .width(Length::Fixed(780.0))
    .max_height(640.0)
    .padding(SPACE_XL)
    .style(move |_| container::Style {
        background: Some(Background::Color(t.raised)),
        border: Border {
            color: t.border_strong,
            width: HAIRLINE,
            radius: RADIUS_LG.into(),
        },
        ..Default::default()
    });

    crate::ui::widgets::overlay::modal_layer(
        modal,
        send(ScenarioMsg::LoadStepDialogChanged(None)),
        |card| {
            container(card)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .padding(SPACE_XL)
                .style(|_| container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.58))),
                    ..Default::default()
                })
                .into()
        },
    )
}
