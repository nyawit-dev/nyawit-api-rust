//! The response header at the end of the response tab bar: colored status,
//! muted timing and size, then the body actions.

use std::sync::LazyLock;

use iced::widget::{Space, Text, container, row, text};
use iced::{Alignment, Background, Border, Element, Length};

use crate::i18n::t;

use crate::domain::response::HttpResponse;
use crate::message::{Message, ResponseMsg};
use crate::state::response_view::ResponseView;
use crate::state::tabs::RequestTabState;
use crate::ui::components::icon_button::IconSize;
use crate::ui::components::{icon_button, status_dot, tooltip, vsep};
use crate::ui::icons;
use crate::ui::theme::{INLINE_SEPARATOR, SPACE_MD, TEXT_SM, Tokens};
use crate::ui::tree_label::Face;

/// The gap between the header's muted items: one space of its text, so
/// "2 ms · 1.4 KB" reads as the one line it was before it was split up for
/// the tooltips.
static GAP: LazyLock<f32> = LazyLock::new(|| Face::Regular.advance(' ', TEXT_SM));
const DOT: &str = "·";

/// `None` until there is a response to describe.
pub fn trailing<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Option<Element<'a, Message>> {
    trailing_inner(tab, t, false)
}

/// Narrow-pane form: status and actions only, so the tabs keep room to
/// scroll beside them instead of being squeezed out entirely.
pub fn trailing_compact<'a>(
    tab: &'a RequestTabState,
    t: &'a Tokens,
) -> Option<Element<'a, Message>> {
    trailing_inner(tab, t, true)
}

fn trailing_inner<'a>(
    tab: &'a RequestTabState,
    t: &'a Tokens,
    compact: bool,
) -> Option<Element<'a, Message>> {
    let resp = tab.response.as_ref().filter(|r| r.error.is_none())?;
    let view = tab.response_view.as_ref()?;
    let mut line = row![status_dot::status_text(
        view.status.as_str(),
        t.status_color(resp.status)
    )]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if !compact {
        line = line
            .push(meta(view, resp, t))
            .push(vsep(t, INLINE_SEPARATOR));
    }
    Some(line.push(actions(resp, t)).into())
}

/// "2 ms · 1.4 KB · ↪ 2 redirects", muted. Only the size and the redirects
/// have more to say on hover.
fn meta<'a>(view: &'a ResponseView, resp: &'a HttpResponse, t: &'a Tokens) -> Element<'a, Message> {
    fn muted<'a>(s: &'a str, t: &Tokens) -> Text<'a> {
        text(s).size(TEXT_SM).color(t.text_muted)
    }
    let with_tip = |item: Text<'a>, tip: Option<&'a str>| -> Element<'a, Message> {
        match tip {
            Some(tip) => tooltip(t, item, tip, None),
            None => item.into(),
        }
    };
    let mut line = row![muted(&view.elapsed, t)]
        .spacing(*GAP)
        .align_y(Alignment::Center);
    if let Some(timing) = resp.timing {
        line = line.push(waterfall(timing.wait_ms, timing.download_ms, t));
    }
    if let Some(size) = &view.size {
        line = line
            .push(muted(DOT, t))
            .push(with_tip(muted(size, t), view.size_tip.as_deref()));
    }
    if let Some(redirects) = &view.redirects {
        line = line
            .push(muted(DOT, t))
            .push(with_tip(muted(&redirects.label, t), Some(&redirects.hops)));
    }
    line.into()
}

fn actions<'a>(resp: &HttpResponse, t: &'a Tokens) -> Element<'a, Message> {
    let action = |icon, msg: Option<ResponseMsg>, label: String, keys: Option<String>| {
        tooltip(
            t,
            icon_button(t, icon, IconSize::Small).on_press_maybe(msg.map(Message::Response)),
            label,
            keys,
        )
    };
    let savable = !resp.body_stored || resp.binary_data.is_some();
    // An example stores only the text body: a binary response would save
    // an empty example and a truncated one only its prefix, both looking
    // complete. Only a whole text response can become an example.
    let example_block = if resp.is_binary {
        Some("Save Response unavailable: binary responses can't be saved as examples")
    } else if resp.body_stored {
        Some("Save Response unavailable: this response was truncated")
    } else {
        None
    };
    row![
        action(
            icons::search(),
            Some(ResponseMsg::SearchOpen),
            t!("response.header.search").to_string(),
            crate::ui::settings::shortcuts::active_display("find_in_response")
        ),
        action(
            icons::import(),
            savable.then_some(ResponseMsg::SaveBody),
            t!("response.header.save_to_file").to_string(),
            None
        ),
        action(
            icons::check(),
            example_block
                .is_none()
                .then_some(ResponseMsg::SaveAsExample),
            example_block.map_or_else(|| "Save Response".to_owned(), str::to_owned),
            None
        ),
        action(
            icons::copy(),
            (!resp.is_binary).then_some(ResponseMsg::CopyBody),
            t!("response.header.copy_body").to_string(),
            None
        ),
    ]
    .spacing(SPACE_MD)
    .into()
}

/// The wait/download split as a 72px two-segment bar (wait muted,
/// download accent), with the numbers on hover. Only the phases the
/// transport actually measured — no invented DNS/TCP/TLS slices.
fn waterfall<'a>(wait_ms: u64, download_ms: u64, t: &'a Tokens) -> Element<'a, Message> {
    let total = (wait_ms + download_ms).max(1) as f32;
    let wait_width = (72.0 * wait_ms as f32 / total).clamp(2.0, 70.0);
    let segment = |width: f32, color: iced::Color| {
        container(
            Space::new()
                .width(Length::Fixed(width))
                .height(Length::Fixed(5.0)),
        )
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            border: Border {
                radius: 2.5.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    let bar = row![
        segment(wait_width, t.text_subtle),
        segment(72.0 - wait_width, t.accent_fill),
    ]
    .spacing(1)
    .align_y(Alignment::Center);
    tooltip(
        t,
        bar,
        format!("Wait {wait_ms} ms · Download {download_ms} ms"),
        None,
    )
}
