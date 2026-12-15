use iced::Task;

use crate::app::AppState;
use crate::message::{Message, SettingsMsg, TlsOption};
use crate::services::http::TlsPin;

const MIN_ZOOM: f64 = 0.5;
const MAX_ZOOM: f64 = 2.0;

pub(super) fn handle(state: &mut AppState, msg: SettingsMsg) -> Task<Message> {
    match msg {
        SettingsMsg::PageSelected(page) => {
            state.keybinding_capture = None;
            state.settings_page = Some(page)
        }
        SettingsMsg::Closed => {
            state.keybinding_capture = None;
            state.settings_page = None
        }
        SettingsMsg::ThemeChanged(idx) => {
            state.theme_idx = idx;
            crate::ui::theme::Palette::set_theme_idx(idx);
            for tab in &mut state.tabs.tabs {
                tab.sync_editor_themes();
            }
        }
        SettingsMsg::LayoutDirectionToggled => state.horizontal_layout = !state.horizontal_layout,
        SettingsMsg::ZoomSelected(scale) => state.ui_scale = scale.clamp(MIN_ZOOM, MAX_ZOOM),
        SettingsMsg::DefaultTimeoutChanged(v) => {
            state.default_timeout_ms = v.trim().parse().unwrap_or(0);
            state.default_timeout_text = v;
        }
        SettingsMsg::GitNameChanged(name) => state.git_user_name = name,
        SettingsMsg::GitEmailChanged(email) => state.git_user_email = email,
        SettingsMsg::CommitOnSaveToggled => {
            state.commit_on_save = !state.commit_on_save;
        }
        SettingsMsg::GlobalPreRequestScriptEdited(action) => {
            state.global_pre_request_editor.perform(action)
        }
        SettingsMsg::GlobalTestScriptEdited(action) => state.global_test_editor.perform(action),
        SettingsMsg::TlsOptionToggled(option) => toggle_tls(state, option),
        SettingsMsg::TlsCaCertPathChanged(v) => {
            state.tls_options.ca_cert_path = path_from_input(&v);
            state.invalidate_http_client();
        }
        SettingsMsg::TlsClientCertPathChanged(v) => {
            state.tls_options.client_cert_path = path_from_input(&v);
            state.invalidate_http_client();
        }
        SettingsMsg::TlsClientKeyPathChanged(v) => {
            state.tls_options.client_key_path = path_from_input(&v);
            state.invalidate_http_client();
        }
        // The normal client is untouched: a PAC proxy client is built per
        // send from the decision for that request (see `services::pac`).
        SettingsMsg::PacUrlChanged(v) => {
            state.pac_url = crate::services::pac::normalize_pac_url(&v);
            state.pac_url_input = v;
        }
        SettingsMsg::KeybindingEdited(id, text) => edit_keybinding(state, &id, text),
        SettingsMsg::KeybindingReset(id) => {
            state.keybindings.remove(&id);
            state.keybinding_drafts.remove(&id);
            state.keybinding_error = None;
            if state.keybinding_capture.as_deref() == Some(id.as_str()) {
                state.keybinding_capture = None;
            }
        }
        SettingsMsg::KeybindingsReset => {
            state.keybindings.clear();
            state.keybinding_drafts.clear();
            state.keybinding_error = None;
            state.keybinding_capture = None;
        }
        SettingsMsg::KeybindingCaptureStarted(id) => {
            // Pressing Capture for the action already listening cancels it.
            state.keybinding_capture = if state.keybinding_capture.as_deref() == Some(id.as_str()) {
                None
            } else {
                Some(id)
            };
        }
        SettingsMsg::KeybindingCaptured(chord) => {
            if let Some(id) = state.keybinding_capture.take() {
                edit_keybinding(state, &id, chord);
            }
        }
        SettingsMsg::KeybindingCaptureCancelled => state.keybinding_capture = None,
        #[cfg(feature = "self-update")]
        SettingsMsg::AutoCheckUpdatesToggled => {
            state.auto_check_updates = !state.auto_check_updates
        }
        SettingsMsg::LocaleChanged(locale) => {
            // The live locale is rust-i18n's global one (see the `locale`
            // field on `AppSession`); the next autosave persists it.
            rust_i18n::set_locale(&crate::state::session::normalize_locale(&locale));
        }
    }
    Task::none()
}

fn toggle_tls(state: &mut AppState, option: TlsOption) {
    let tls = &mut state.tls_options;
    match option {
        TlsOption::AcceptInvalidCerts => tls.accept_invalid_certs = !tls.accept_invalid_certs,
        TlsOption::Http1Only => tls.http1_only = !tls.http1_only,
        TlsOption::ForceTls12 => tls.pin = toggled_pin(tls.pin, TlsPin::Tls12),
        TlsOption::ForceTls13 => tls.pin = toggled_pin(tls.pin, TlsPin::Tls13),
    }
    // The client owns its TLS config and pool, so a change needs a new one.
    state.invalidate_http_client();
}

/// One chord field's text. The text itself is kept as the draft either way;
/// the binding only moves once it parses (or is cleared, disabling the
/// action), so a half-typed chord never fires half-way. A canonical chord
/// that merely restates the stock one drops the override instead.
fn edit_keybinding(state: &mut AppState, id: &str, text: String) {
    use crate::ui::settings::shortcuts;
    if !shortcuts::is_editable(id) {
        return;
    }
    state.keybinding_drafts.insert(id.to_owned(), text.clone());
    match shortcuts::parse_chord(&text) {
        Ok(None) => {
            state.keybindings.insert(id.to_owned(), String::new());
            state.keybinding_error = None;
        }
        Ok(Some(canonical)) => {
            if Some(canonical.as_str()) == shortcuts::default_chord(id) {
                state.keybindings.remove(id);
            } else {
                state.keybindings.insert(id.to_owned(), canonical.clone());
            }
            state.keybinding_drafts.insert(id.to_owned(), canonical);
            state.keybinding_error = None;
        }
        Err(error) => state.keybinding_error = Some(error),
    }
}

/// A typed PEM path, or `None` when the field is blank: an empty field
/// means "no custom file", not a file named "". Whitespace around a pasted
/// path is never part of it.
fn path_from_input(v: &str) -> Option<std::path::PathBuf> {
    let trimmed = v.trim();
    (!trimmed.is_empty()).then(|| std::path::PathBuf::from(trimmed))
}

/// Selecting the active pin clears it; selecting another replaces it.
fn toggled_pin(current: TlsPin, selected: TlsPin) -> TlsPin {
    if current == selected {
        TlsPin::Any
    } else {
        selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::settings::Page;

    fn app() -> (AppState, crate::test_support::TempDir) {
        let dir = crate::test_support::TempDir::new("settings");
        (crate::app::boot::load(dir.path().to_path_buf()), dir)
    }

    fn send(state: &mut AppState, msg: SettingsMsg) -> Task<Message> {
        crate::app::update::update(state, Message::Settings(msg))
    }

    #[test]
    fn settings_open_on_a_page_and_close() {
        let (mut state, _dir) = app();
        let _ = send(&mut state, SettingsMsg::PageSelected(Page::General));
        assert_eq!(state.settings_page, Some(Page::General));
        assert!(
            state.any_visible_code_editor_focused(),
            "app undo stands down for the script editors"
        );
        let _ = send(&mut state, SettingsMsg::PageSelected(Page::Appearance));
        assert!(!state.any_visible_code_editor_focused());
        let _ = send(&mut state, SettingsMsg::Closed);
        assert_eq!(state.settings_page, None);
    }

    #[test]
    fn zoom_choices_are_clamped_like_the_shortcuts() {
        let (mut state, _dir) = app();
        let _ = send(&mut state, SettingsMsg::ZoomSelected(1.25));
        assert!((state.ui_scale - 1.25).abs() < f64::EPSILON);
        let _ = send(&mut state, SettingsMsg::ZoomSelected(9.0));
        assert!((state.ui_scale - MAX_ZOOM).abs() < f64::EPSILON);
    }

    #[test]
    fn the_identity_is_kept_in_settings_and_never_written_to_git_config() {
        let (mut state, _dir) = app();
        assert_eq!(
            send(&mut state, SettingsMsg::GitNameChanged("Ada".into())).units(),
            0
        );
        assert_eq!(
            send(
                &mut state,
                SettingsMsg::GitEmailChanged("ada@example.invalid".into())
            )
            .units(),
            0
        );
        assert_eq!(
            (state.git_user_name.as_str(), state.git_user_email.as_str()),
            ("Ada", "ada@example.invalid")
        );
    }

    #[test]
    fn commit_on_save_toggles_and_persists_in_the_session() {
        let (mut state, _dir) = app();
        assert!(!state.commit_on_save, "off by default");
        assert_eq!(
            send(&mut state, SettingsMsg::CommitOnSaveToggled).units(),
            0
        );
        assert!(state.commit_on_save);
        assert!(crate::app::session::session_from_state(&state).commit_on_save);
        let _ = send(&mut state, SettingsMsg::CommitOnSaveToggled);
        assert!(!state.commit_on_save);
        assert!(!crate::app::session::session_from_state(&state).commit_on_save);
    }

    #[test]
    fn the_tls_pem_paths_are_kept_and_a_blank_field_clears_them() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::TlsCaCertPathChanged(" certs/ca.pem ".into()),
        );
        assert_eq!(
            state.tls_options.ca_cert_path,
            Some(std::path::PathBuf::from("certs/ca.pem"))
        );
        let _ = send(
            &mut state,
            SettingsMsg::TlsClientCertPathChanged("certs/client.pem".into()),
        );
        let _ = send(
            &mut state,
            SettingsMsg::TlsClientKeyPathChanged("certs/client.key".into()),
        );
        assert_eq!(
            state.tls_options.client_cert_path,
            Some(std::path::PathBuf::from("certs/client.pem"))
        );
        assert_eq!(
            state.tls_options.client_key_path,
            Some(std::path::PathBuf::from("certs/client.key"))
        );
        let _ = send(&mut state, SettingsMsg::TlsCaCertPathChanged("  ".into()));
        assert_eq!(
            state.tls_options.ca_cert_path, None,
            "a blank field is no custom CA"
        );
    }

    #[test]
    fn a_typed_chord_applies_canonicalized_and_resets_to_stock() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("focus_url".into(), "Shift+Alt+L".into()),
        );
        assert_eq!(
            state.keybindings.get("focus_url").map(String::as_str),
            Some("alt+shift+l")
        );
        assert_eq!(
            state.keybinding_drafts.get("focus_url").map(String::as_str),
            Some("alt+shift+l")
        );
        assert!(state.keybinding_error.is_none());
        assert!(
            crate::app::session::session_from_state(&state)
                .keybindings
                .contains_key("focus_url")
        );

        // Typing back to the stock chord drops the override again.
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("focus_url".into(), "ctrl+l".into()),
        );
        assert!(!state.keybindings.contains_key("focus_url"));

        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("focus_url".into(), "alt+l".into()),
        );
        let _ = send(&mut state, SettingsMsg::KeybindingReset("focus_url".into()));
        assert!(state.keybindings.is_empty() && state.keybinding_drafts.is_empty());
    }

    #[test]
    fn a_captured_chord_applies_and_escape_cancels() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingCaptureStarted("send_request".into()),
        );
        assert_eq!(state.keybinding_capture.as_deref(), Some("send_request"));
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingCaptured("ctrl+shift+enter".into()),
        );
        assert!(state.keybinding_capture.is_none());
        assert_eq!(
            state.keybindings.get("send_request").map(String::as_str),
            Some("ctrl+shift+enter")
        );

        // Starting capture again for the same action cancels it.
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingCaptureStarted("new_tab".into()),
        );
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingCaptureStarted("new_tab".into()),
        );
        assert!(state.keybinding_capture.is_none());
        let _ = send(&mut state, SettingsMsg::KeybindingCaptureCancelled);
        assert!(state.keybinding_capture.is_none());
        assert!(!state.keybindings.contains_key("new_tab"));
    }

    #[test]
    fn a_half_typed_chord_keeps_the_old_binding_and_reports_why() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("save_request".into(), "alt+s".into()),
        );
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("save_request".into(), "ctrl+".into()),
        );
        assert_eq!(
            state
                .keybinding_drafts
                .get("save_request")
                .map(String::as_str),
            Some("ctrl+")
        );
        assert_eq!(
            state.keybindings.get("save_request").map(String::as_str),
            Some("alt+s"),
            "the binding in force is untouched until the text parses"
        );
        assert!(
            state
                .keybinding_error
                .as_deref()
                .is_some_and(|e| !e.is_empty())
        );

        // Empty disables; reset-all brings the stock chord back.
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("save_request".into(), String::new()),
        );
        assert_eq!(
            state.keybindings.get("save_request").map(String::as_str),
            Some("")
        );
        assert!(state.keybinding_error.is_none());
        let _ = send(&mut state, SettingsMsg::KeybindingsReset);
        assert!(state.keybindings.is_empty() && state.keybinding_drafts.is_empty());
    }

    #[test]
    fn fixed_actions_cannot_be_rebound_from_a_stray_message() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("send_request".into(), "alt+enter".into()),
        );
        let _ = send(
            &mut state,
            SettingsMsg::KeybindingEdited("nope".into(), "alt+n".into()),
        );
        assert!(state.keybindings.is_empty() && state.keybinding_drafts.is_empty());
    }

    #[test]
    fn the_pac_url_is_kept_trimmed_and_a_blank_field_turns_it_off() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::PacUrlChanged(" http://pac.corp/proxy.pac ".into()),
        );
        assert_eq!(state.pac_url.as_deref(), Some("http://pac.corp/proxy.pac"));
        assert_eq!(
            crate::app::session::session_from_state(&state)
                .pac_url
                .as_deref(),
            Some("http://pac.corp/proxy.pac"),
            "and it is what the session saves"
        );
        let _ = send(&mut state, SettingsMsg::PacUrlChanged("  ".into()));
        assert_eq!(state.pac_url, None, "a blank field is no PAC");
        assert_eq!(
            crate::app::session::session_from_state(&state).pac_url,
            None
        );
    }

    #[test]
    fn the_locale_switches_live_and_is_what_the_session_saves() {
        let (mut state, _dir) = app();
        let _ = send(&mut state, SettingsMsg::LocaleChanged("id".into()));
        assert_eq!(&*rust_i18n::locale(), "id");
        assert_eq!(crate::app::session::session_from_state(&state).locale, "id");

        // An unknown locale falls back to English rather than stranding
        // the UI in a language it has no strings for.
        let _ = send(&mut state, SettingsMsg::LocaleChanged("fr".into()));
        assert_eq!(&*rust_i18n::locale(), "en");
        assert_eq!(crate::app::session::session_from_state(&state).locale, "en");

        let _ = send(&mut state, SettingsMsg::LocaleChanged("en".into()));
        assert_eq!(&*rust_i18n::locale(), "en", "left as the tests found it");
    }

    #[test]
    fn the_tls_version_pins_exclude_each_other() {
        let (mut state, _dir) = app();
        let _ = send(
            &mut state,
            SettingsMsg::TlsOptionToggled(TlsOption::ForceTls12),
        );
        let _ = send(
            &mut state,
            SettingsMsg::TlsOptionToggled(TlsOption::ForceTls13),
        );
        assert_eq!(state.tls_options.pin, TlsPin::Tls13);
    }
}
