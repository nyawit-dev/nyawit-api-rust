//! Settings → Cookies: the persistent cookie jar requests send from
//! and responses write to. Rows can be deleted, the jar cleared, and a
//! cookie added by hand (a session cookie copied from a browser).

use iced::widget::{column, container, row, text, text_input};
use iced::{Alignment, Element, Length};

use crate::app::AppState;
use crate::message::{CookieDraftField, Message, SettingsMsg};
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::field;
use crate::ui::theme::{Palette, SPACE_LG, SPACE_MD, SPACE_XS, TEXT_MD, TEXT_SM, Tokens};

pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let jar = state.cookie_jar.snapshot();
    let mut col = column![
        text(
            "Cookies servers set are kept here across restarts and sent back \
             when domain, path and Secure rules match. They live in the app \
             data folder, never in a collection file."
        )
        .size(TEXT_SM)
        .color(t.on_raised.text_muted),
    ]
    .spacing(SPACE_LG);
    if jar.cookies.is_empty() {
        col = col.push(
            text("The jar is empty. Send a request that sets a cookie, or add one below.")
                .size(TEXT_MD)
                .color(Palette::text_muted()),
        );
    }
    for (index, cookie) in jar.cookies.iter().enumerate() {
        let flags = [
            cookie.secure.then_some("Secure"),
            cookie.http_only.then_some("HttpOnly"),
            cookie.host_only.then_some("Host-only"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let expires = match cookie.expires_at {
            Some(at) => format!("expires {}", format_date(at)),
            None => "session".to_owned(),
        };
        col = col.push(
            container(
                row![
                    column![
                        text(format!("{} = {}", cookie.name, cookie.value))
                            .size(TEXT_MD)
                            .color(t.text),
                        text(format!(
                            "{}{} · {expires}{}",
                            cookie.domain,
                            cookie.path,
                            if flags.is_empty() {
                                String::new()
                            } else {
                                format!(" · {flags}")
                            }
                        ))
                        .size(TEXT_SM)
                        .color(t.on_raised.text_muted),
                    ]
                    .spacing(SPACE_XS)
                    .width(Length::Fill),
                    button(t, "Delete", Variant::Ghost, Size::Compact)
                        .on_press(Message::Settings(SettingsMsg::CookieRemoved(index))),
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            )
            .padding([SPACE_XS, SPACE_MD])
            .style(crate::ui::styles::chip),
        );
    }
    if !jar.cookies.is_empty() {
        col = col.push(
            button(t, "Clear all cookies", Variant::Ghost, Size::Compact)
                .on_press(Message::Settings(SettingsMsg::CookiesCleared)),
        );
    }
    let draft = &state.cookie_draft;
    let input = |placeholder: &'static str,
                 value: &'a str,
                 field_: CookieDraftField,
                 width: f32|
     -> Element<'a, Message> {
        text_input(placeholder, value)
            .on_input(move |value| {
                Message::Settings(SettingsMsg::CookieDraftChanged(field_, value))
            })
            .size(TEXT_MD)
            .padding([6, 8])
            .style(move |_, status| field::field(t, status))
            .width(width)
            .into()
    };
    col = col.push(
        text("Add a cookie")
            .size(TEXT_SM)
            .color(Palette::text_muted()),
    );
    col = col.push(
        row![
            input("name", &draft[0], CookieDraftField::Name, 130.0),
            input("value", &draft[1], CookieDraftField::Value, 160.0),
            input("domain", &draft[2], CookieDraftField::Domain, 170.0),
            input("path", &draft[3], CookieDraftField::Path, 80.0),
            button(t, "Add", Variant::Ghost, Size::Compact)
                .on_press(Message::Settings(SettingsMsg::CookieAdded)),
        ]
        .spacing(SPACE_MD)
        .align_y(Alignment::Center),
    );
    col.into()
}

/// `2030-01-02` for a Unix timestamp, UTC.
fn format_date(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02}")
}
