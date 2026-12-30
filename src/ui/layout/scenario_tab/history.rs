//! Filterable run history with pick-any-2 side-by-side comparison.

use std::time::Duration;

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Background, Border, Element, Length};

use nyawit_core::scenario::{HistoryEntry, ScenarioMode, history_compare};

use crate::i18n::t;
use crate::message::{Message, ScenarioMsg};
use crate::state::scenario::ScenarioDialogState;
use crate::ui::components::button::{Size as ButtonSize, Variant, button as text_button};
use crate::ui::components::scroll;
use crate::ui::icons;
use crate::ui::theme::{
    HAIRLINE, MONO, RADIUS_LG, SPACE_LG, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_SM, Tokens,
};

use super::{
    SPACE_SM, body, caption, card, grouped, human_duration, mono, muted, percent, pill,
    quick_chip, section_title, send, soft,
};

pub(super) fn view<'a>(dialog: &'a ScenarioDialogState, t: &'static Tokens) -> Element<'a, Message> {
    let current_name = dialog.draft.info.name.clone();
    let entries: Vec<(usize, &HistoryEntry)> = dialog
        .history
        .iter()
        .enumerate()
        .filter(|(_, entry)| !dialog.history_filter_current || entry.scenario == current_name)
        .collect();

    let mut page = column![
        row![
            section_title(t, t!("scenario.history").into_owned()),
            Space::new().width(Length::Fill),
            quick_chip(
                t,
                if dialog.history_filter_current {
                    t!("scenario.history_filter_this").into_owned()
                } else {
                    t!("scenario.history_filter_all").into_owned()
                },
                dialog.history_filter_current,
                send(ScenarioMsg::HistoryFilterToggled),
            ),
            text_button(
                t,
                t!("scenario.back").into_owned(),
                Variant::Secondary,
                ButtonSize::Regular,
            )
            .on_press(send(ScenarioMsg::HistoryToggled)),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACE_LG);

    if entries.is_empty() {
        page = page.push(card(
            t,
            muted(t, t!("scenario.history_empty").into_owned()),
            false,
        ));
    } else {
        page = page.push(caption(t, t!("scenario.history_pick_hint").into_owned()));
    }

    for (raw_idx, entry) in &entries {
        let idx = *raw_idx;
        let is_selected = dialog.history_compare_selected.contains(&idx);
        let verdict = if entry.passed {
            t!("scenario.history_passed").into_owned()
        } else {
            t!("scenario.history_failed").into_owned()
        };
        let verdict_color = if entry.passed {
            t.status.success
        } else {
            t.status.error
        };
        let mode = match entry.mode {
            ScenarioMode::Flow => t!("scenario.mode_flow_short").into_owned(),
            ScenarioMode::Load => t!("scenario.mode_load_short").into_owned(),
        };
        page = page.push(
            button(
                row![
                    icons::dot(if is_selected { t.accent } else { t.border_strong }),
                    column![
                        body(t, entry.scenario.clone()),
                        caption(
                            t,
                            format!(
                                "{} · {} · {}",
                                entry.run_id,
                                mode,
                                human_duration(Duration::from_millis(entry.duration_ms))
                            ),
                        ),
                    ]
                    .spacing(SPACE_XS)
                    .width(Length::Fill),
                    muted(
                        t,
                        t!(
                            "scenario.history_line",
                            users = entry.users,
                            requests = grouped(entry.total_requests),
                            error = percent(entry.error_rate),
                            ms = format!("{:.0}", entry.p95_ms)
                        )
                        .into_owned(),
                    ),
                    pill(verdict, soft(verdict_color, 0.14), verdict_color, None),
                ]
                .spacing(SPACE_XL)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(SPACE_LG)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if is_selected {
                    t.accent_soft
                } else if matches!(status, button::Status::Hovered) {
                    t.hover
                } else {
                    t.surface
                })),
                text_color: t.text,
                border: Border {
                    color: if is_selected { t.accent } else { t.border },
                    width: HAIRLINE,
                    radius: RADIUS_LG.into(),
                },
                ..Default::default()
            })
            .on_press(send(ScenarioMsg::HistoryCompareToggled(idx))),
        );
    }

    let pair: Option<(&HistoryEntry, &HistoryEntry)> =
        if dialog.history_compare_selected.len() == 2 {
            let a = dialog.history_compare_selected[0];
            let b = dialog.history_compare_selected[1];
            let (older, newer) = if a > b { (a, b) } else { (b, a) };
            dialog.history.get(older).zip(dialog.history.get(newer))
        } else if entries.len() >= 2 {
            Some((entries[1].1, entries[0].1))
        } else {
            None
        };

    if let Some((older, newer)) = pair {
        let mut compare = column![
            section_title(t, t!("scenario.history_compare").into_owned()),
            caption(t, format!("{} → {}", older.run_id, newer.run_id)),
        ]
        .spacing(SPACE_SM);
        for (metric, old_v, new_v, delta) in history_compare(older, newer) {
            let delta_color = if delta.is_empty() || delta.starts_with("+0.00") {
                t.text_muted
            } else if metric == "error rate" || metric == "p95" || metric == "p99" {
                if delta.starts_with('-') {
                    t.status.success
                } else {
                    t.status.error
                }
            } else if metric == "throughput" {
                if delta.starts_with('+') {
                    t.status.success
                } else {
                    t.status.warning
                }
            } else {
                t.text_muted
            };
            compare = compare.push(
                row![
                    muted(t, metric),
                    Space::new().width(Length::Fill),
                    mono(t, format!("{old_v} → {new_v}")),
                    text(delta)
                        .size(TEXT_SM)
                        .font(MONO)
                        .color(delta_color)
                        .width(Length::Fixed(110.0)),
                ]
                .spacing(SPACE_XL)
                .align_y(Alignment::Center),
            );
        }
        page = page.push(card(t, compare, false));
    }

    scroll::vertical(t, container(page).padding(SPACE_XL).width(Length::Fill))
        .height(Length::Fill)
        .into()
}
