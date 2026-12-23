use iced::widget::{button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Padding};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{Message, SettingsMsg, TlsOption};
use crate::services::http::TlsPin;
use crate::ui::components::{Surface, field, tooltip::tooltip};
use crate::ui::icons;
use crate::ui::theme::{
    CONTROL_MD, CONTROL_SM, RADIUS_XS, SPACE_MD, SPACE_XL, SPACE_XS, TEXT_CAPTION, TEXT_SM, Tokens,
};

use super::{Page, rows, setting_row, switch};

/// Width of the PEM path fields, as in the Git settings.
const FIELD_WIDTH: f32 = 260.0;

pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let tls = &state.tls_options;
    let path_input = |placeholder: &'a str,
                      value: &'a str,
                      on_input: fn(String) -> SettingsMsg|
     -> Element<'a, Message> {
        container(
            text_input(placeholder, value)
                .on_input(move |v| Message::Settings(on_input(v)))
                .size(TEXT_SM)
                .padding([SPACE_XS + 1.0, SPACE_MD])
                .width(FIELD_WIDTH)
                .style(move |_, s| field::field_on(t, s, Surface::Raised)),
        )
        .height(CONTROL_MD)
        .center_y(CONTROL_MD)
        .into()
    };
    // A path the OS can't spell in UTF-8 shows blank here; typing still
    // works, and the stored path is only replaced once the user edits it.
    let shown = |path: &'a Option<std::path::PathBuf>| -> &'a str {
        path.as_deref().and_then(|p| p.to_str()).unwrap_or("")
    };
    let toggle = |label, hint, on, option| {
        setting_row(
            t,
            label,
            hint,
            switch(
                t,
                on,
                Message::Settings(SettingsMsg::TlsOptionToggled(option)),
            ),
        )
    };
    column![
        rows(
            t,
            vec![
                toggle(
                    t!("settings.network.http1_only").to_string(),
                    t!("settings.network.http1_only_desc").to_string(),
                    tls.http1_only,
                    TlsOption::Http1Only,
                ),
                toggle(
                    t!("settings.network.ignore_cert_errors").to_string(),
                    t!("settings.network.ignore_cert_errors_desc").to_string(),
                    tls.accept_invalid_certs,
                    TlsOption::AcceptInvalidCerts,
                ),
                toggle(
                    t!("settings.network.force_tls12").to_string(),
                    t!("settings.network.force_tls12_desc").to_string(),
                    tls.pin == TlsPin::Tls12,
                    TlsOption::ForceTls12
                ),
                toggle(
                    t!("settings.network.force_tls13").to_string(),
                    t!("settings.network.force_tls13_desc").to_string(),
                    tls.pin == TlsPin::Tls13,
                    TlsOption::ForceTls13
                ),
                setting_row(
                    t,
                    t!("settings.network.ca_cert").to_string(),
                    t!("settings.network.ca_cert_desc").to_string(),
                    path_input(
                        "/path/to/ca.pem",
                        shown(&tls.ca_cert_path),
                        SettingsMsg::TlsCaCertPathChanged
                    ),
                ),
                setting_row(
                    t,
                    t!("settings.network.client_cert").to_string(),
                    t!("settings.network.client_cert_desc").to_string(),
                    path_input(
                        "/path/to/client.pem",
                        shown(&tls.client_cert_path),
                        SettingsMsg::TlsClientCertPathChanged
                    ),
                ),
                setting_row(
                    t,
                    t!("settings.network.client_key").to_string(),
                    t!("settings.network.client_key_desc").to_string(),
                    path_input(
                        "/path/to/client.key",
                        shown(&tls.client_key_path),
                        SettingsMsg::TlsClientKeyPathChanged
                    ),
                ),
                setting_row(
                    t,
                    t!("settings.network.pac_proxy_url").to_string(),
                    t!("settings.network.pac_proxy_url_desc").to_string(),
                    path_input(
                        "http://proxy.corp/proxy.pac",
                        &state.pac_url_input,
                        SettingsMsg::PacUrlChanged
                    ),
                ),
            ],
        ),
        text(t!("settings.network.changes_apply").to_string())
            .size(TEXT_SM)
            .color(t.on_raised.text_muted),
    ]
    .spacing(SPACE_XL)
    .into()
}

/// The status-bar warning while certificate checks are off. It holds for
/// every request and survives restarts, so it stays in sight until turned
/// off; a click opens this page.
pub fn tls_chip<'a>(state: &AppState, t: &'a Tokens) -> Option<Element<'a, Message>> {
    if !state.tls_options.accept_invalid_certs {
        return None;
    }
    let content = row![
        icons::shield_alert().size(TEXT_SM).color(t.status.error),
        text(t!("settings.network.tls_checks_off").to_string())
            .size(TEXT_CAPTION)
            .color(t.text),
    ]
    .spacing(SPACE_XS + 2.0)
    .align_y(Alignment::Center);
    let pill = button(content)
        .height(CONTROL_SM - SPACE_XS)
        .padding(Padding::from([0.0, SPACE_MD]))
        .on_press(Message::Settings(SettingsMsg::PageSelected(Page::Network)))
        .style(move |_, _| button::Style {
            background: Some(Background::Color(t.error_soft)),
            text_color: t.text,
            border: Border {
                radius: RADIUS_XS.into(),
                ..Border::default()
            },
            ..Default::default()
        });
    let tip = t!("settings.network.tls_checks_off_tip").to_string();
    Some(
        container(tooltip(t, pill, tip, None))
            .padding(Padding {
                left: SPACE_XS,
                ..Padding::ZERO
            })
            .into(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tls_chip_shows_only_while_certificate_checks_are_off() {
        let dir = crate::test_support::TempDir::new("tls-chip");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let t = state.tokens();
        assert!(super::tls_chip(&state, t).is_none());
        state.tls_options.accept_invalid_certs = true;
        assert!(super::tls_chip(&state, t).is_some());
    }
}
