//! Live load block rendered inside the Flow canvas when a load test runs.
//! The full Load Test dashboard lives in `load_dashboard.rs`.

use std::time::Duration;

use iced::widget::{Space, column, row};
use iced::{Alignment, Element, Length};

use nyawit_core::scenario::LiveSnapshot;

use crate::i18n::t;
use crate::message::Message;
use crate::state::scenario::ScenarioDialogState;
use crate::ui::icons;
use crate::ui::theme::{SPACE_MD, Tokens};

use super::{SPACE_SM, chart, clock, muted, percent, section_title};

pub(super) fn live_block<'a>(
    dialog: &'a ScenarioDialogState,
    t: &'static Tokens,
    snapshot: &LiveSnapshot,
) -> Element<'a, Message> {
    let headline = t!(
        "scenario.live_headline",
        elapsed = clock(Duration::from_millis(snapshot.elapsed_ms)),
        users = snapshot.active_users,
        rps = format!("{:.0}", snapshot.throughput_rps),
        error = percent(snapshot.error_rate)
    )
    .into_owned();
    super::card(
        t,
        column![
            row![
                icons::dot(t.status.success),
                section_title(t, t!("scenario.live").into_owned()),
                Space::new().width(Length::Fill),
                muted(t, headline),
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
            chart::load_view(dialog, t, &snapshot.series, &snapshot.step_series, true),
        ]
        .spacing(SPACE_MD),
        false,
    )
}
