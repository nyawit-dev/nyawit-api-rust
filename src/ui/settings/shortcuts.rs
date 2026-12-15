use std::collections::BTreeMap;
use std::sync::LazyLock;

use iced::keyboard::{Key, Modifiers, key::Named};
use iced::widget::{button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length};

use rust_i18n::t;

use crate::app::AppState;
use crate::message::{Message, SettingsMsg};
use crate::ui::components::Surface;
use crate::ui::components::field;
use crate::ui::components::kbd::{KeyCap, kbd};
use crate::ui::components::tooltip::shortcut;
use crate::ui::theme::{CONTROL_LG, RADIUS_SM, SPACE_MD, SPACE_XL, TEXT_MD, TEXT_SM, Tokens};

use super::rule;

/// One row of Settings → Shortcuts: a stable binding id, its label, the keys
/// it is shown with, its stock chord and whether the user may rebind it.
///
/// Every action matched by its chord in force — in
/// `ui::layout::{app,loading}_shortcuts`, in the global key listener
/// (`app::subscription`), or in the key guard (Send) — is editable. The
/// ranges (Alt+1–9, the three zoom chords) and closing a dialog stay
/// fixed — see the page hint.
struct ShortcutDef {
    id: &'static str,
    label: &'static str,
    keys: &'static str,
    with_modifier: bool,
    default_chord: &'static str,
    editable: bool,
}

const SHORTCUTS: [ShortcutDef; 13] = [
    ShortcutDef {
        id: "send_request",
        label: "Send request",
        keys: "Enter",
        with_modifier: true,
        default_chord: "ctrl+enter",
        editable: true,
    },
    ShortcutDef {
        id: "new_tab",
        label: "New tab",
        keys: "T",
        with_modifier: true,
        default_chord: "ctrl+t",
        editable: true,
    },
    ShortcutDef {
        id: "close_tab",
        label: "Close tab",
        keys: "W",
        with_modifier: true,
        default_chord: "ctrl+w",
        editable: true,
    },
    ShortcutDef {
        id: "save_request",
        label: "Save request",
        keys: "S",
        with_modifier: true,
        default_chord: "ctrl+s",
        editable: true,
    },
    ShortcutDef {
        id: "command_palette",
        label: "Search or run a command",
        keys: "K",
        with_modifier: true,
        default_chord: "ctrl+k",
        editable: true,
    },
    ShortcutDef {
        id: "focus_url",
        label: "Focus the URL",
        keys: "L",
        with_modifier: true,
        default_chord: "ctrl+l",
        editable: true,
    },
    ShortcutDef {
        id: "find_in_response",
        label: "Find in the response",
        keys: "F",
        with_modifier: true,
        default_chord: "ctrl+f",
        editable: true,
    },
    ShortcutDef {
        id: "copy_as_curl",
        label: "Copy as cURL",
        keys: "E",
        with_modifier: true,
        default_chord: "ctrl+e",
        editable: true,
    },
    ShortcutDef {
        id: "import_curl",
        label: "Import cURL from the clipboard",
        keys: "I",
        with_modifier: true,
        default_chord: "ctrl+i",
        editable: true,
    },
    ShortcutDef {
        id: "next_tab",
        label: "Next tab",
        keys: "Tab",
        with_modifier: true,
        default_chord: "ctrl+tab",
        editable: true,
    },
    ShortcutDef {
        id: "switch_to_tab",
        label: "Switch to tab 1–9",
        keys: "Alt 1–9",
        with_modifier: false,
        default_chord: "alt+1",
        editable: false,
    },
    ShortcutDef {
        id: "zoom",
        label: "Zoom in, out, reset",
        keys: "= − 0",
        with_modifier: true,
        default_chord: "ctrl+=",
        editable: false,
    },
    ShortcutDef {
        id: "close_dialog",
        label: "Close a dialog or menu",
        keys: "Esc",
        with_modifier: false,
        default_chord: "escape",
        editable: false,
    },
];

/// The key labels, with the platform modifier where it applies.
static KEYS: LazyLock<Vec<String>> = LazyLock::new(|| {
    SHORTCUTS
        .iter()
        .map(|def| {
            if def.with_modifier {
                shortcut(def.keys)
            } else {
                def.keys.to_owned()
            }
        })
        .collect()
});

fn def(id: &str) -> Option<&'static ShortcutDef> {
    SHORTCUTS.iter().find(|d| d.id == id)
}

/// The localized label for a stock action; `label` in the table stays as
/// the English fallback for any id without a translation key.
fn localized_label(d: &ShortcutDef) -> String {
    match d.id {
        "send_request" => t!("settings.shortcuts.send_request").to_string(),
        "new_tab" => t!("settings.shortcuts.new_tab").to_string(),
        "close_tab" => t!("settings.shortcuts.close_tab").to_string(),
        "save_request" => t!("settings.shortcuts.save_request").to_string(),
        "command_palette" => t!("settings.shortcuts.command_palette").to_string(),
        "focus_url" => t!("settings.shortcuts.focus_url").to_string(),
        "find_in_response" => t!("settings.shortcuts.find_in_response").to_string(),
        "copy_as_curl" => t!("settings.shortcuts.copy_as_curl").to_string(),
        "import_curl" => t!("settings.shortcuts.import_curl").to_string(),
        "next_tab" => t!("settings.shortcuts.next_tab").to_string(),
        "switch_to_tab" => t!("settings.shortcuts.switch_to_tab").to_string(),
        "zoom" => t!("settings.shortcuts.zoom").to_string(),
        "close_dialog" => t!("settings.shortcuts.close_dialog").to_string(),
        _ => d.label.to_owned(),
    }
}

/// Whether `id` is one of the actions the user may rebind.
pub(crate) fn is_editable(id: &str) -> bool {
    def(id).is_some_and(|d| d.editable)
}

/// The stock chord for `id`, if it is a known action.
pub(crate) fn default_chord(id: &str) -> Option<&'static str> {
    def(id).map(|d| d.default_chord)
}

/// The chord in force for `id`: the saved override when one exists (the
/// empty string disables the action), otherwise the stock chord.
pub(crate) fn effective_chord(bindings: &BTreeMap<String, String>, id: &str) -> Option<String> {
    match bindings.get(id) {
        Some(saved) if saved.is_empty() => None,
        Some(saved) => Some(saved.clone()),
        None => default_chord(id).map(str::to_owned),
    }
}

/// Drops overrides for unknown or fixed actions and chords that no longer
/// parse, and any override that merely restates the stock chord. Used when a
/// saved session comes back, so a hand-edited session can't install a
/// binding this build would not have accepted itself.
pub(crate) fn normalize_keybindings(raw: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut normalized = BTreeMap::new();
    for (id, chord) in raw {
        if !is_editable(id) {
            continue;
        }
        match parse_chord(chord) {
            // An empty chord disables the action, and that survives.
            Ok(None) => {
                normalized.insert(id.clone(), String::new());
            }
            Ok(Some(canonical)) if Some(canonical.as_str()) != default_chord(id) => {
                normalized.insert(id.clone(), canonical);
            }
            _ => {}
        }
    }
    normalized
}

/// Parses a typed chord into its canonical form: modifiers in the fixed
/// order `ctrl`, `alt`, `shift`, then the lower-cased key — so
/// `"Shift+Ctrl+P"`, `"ctrl+shift+p"` and `"CMD + SHIFT + p"` are one chord.
/// `ctrl` stands for the platform command key (Ctrl here, Cmd on macOS);
/// `cmd`/`command`/`super`/`meta` are accepted as spellings of it.
///
/// An empty string is a valid chord meaning "disabled". Anything else must
/// name at least one modifier and end in a single character or a known key
/// (`tab`, `enter`, `escape`, `space`, `pageup`, `f5`, …): a bare letter
/// would fire while typing in a field, because the shortcut layer runs
/// ahead of the fields.
pub(crate) fn parse_chord(input: &str) -> Result<Option<String>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parts: Vec<String> = trimmed
        .split('+')
        .map(|part| part.trim().to_lowercase())
        .collect();
    if parts.iter().any(std::string::String::is_empty) {
        return Err("an empty part (check for a stray \"+\")".to_owned());
    }
    let (modifiers, key_part) = parts.split_at(parts.len() - 1);
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    for modifier in modifiers {
        let flag = match modifier.as_str() {
            "ctrl" | "control" | "cmd" | "command" | "super" | "meta" | "logo" | "win" => &mut ctrl,
            "alt" | "option" => &mut alt,
            "shift" => &mut shift,
            other => {
                return Err(format!(
                    "unknown modifier \"{other}\" (use ctrl, alt or shift)"
                ));
            }
        };
        if *flag {
            return Err(format!("modifier \"{modifier}\" is repeated"));
        }
        *flag = true;
    }
    if !(ctrl || alt || shift) {
        return Err("needs a modifier, e.g. \"ctrl+k\"".to_owned());
    }
    let key = canonical_key(&key_part[0])?;
    let mut canonical = String::new();
    if ctrl {
        canonical.push_str("ctrl+");
    }
    if alt {
        canonical.push_str("alt+");
    }
    if shift {
        canonical.push_str("shift+");
    }
    canonical.push_str(&key);
    Ok(Some(canonical))
}

/// The canonical spelling of one key token, or why it isn't a key.
fn canonical_key(token: &str) -> Result<String, String> {
    let named = match token {
        "enter" | "return" => Some("enter"),
        "esc" | "escape" => Some("escape"),
        "tab" => Some("tab"),
        "space" => Some("space"),
        "pageup" => Some("pageup"),
        "pagedown" => Some("pagedown"),
        "home" => Some("home"),
        "end" => Some("end"),
        "arrowup" | "up" => Some("arrowup"),
        "arrowdown" | "down" => Some("arrowdown"),
        "arrowleft" | "left" => Some("arrowleft"),
        "arrowright" | "right" => Some("arrowright"),
        "delete" | "del" => Some("delete"),
        "backspace" => Some("backspace"),
        _ => None,
    };
    if let Some(named) = named {
        return Ok(named.to_owned());
    }
    if let Some(number) = token.strip_prefix('f').filter(|rest| {
        !rest.is_empty()
            && rest.bytes().all(|b| b.is_ascii_digit())
            && rest.parse::<u32>().is_ok_and(|n| (1..=12).contains(&n))
    }) {
        return Ok(format!("f{number}"));
    }
    let mut chars = token.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() && c != ' ' => Ok(c.to_lowercase().collect()),
        _ => Err(format!(
            "unknown key \"{token}\" (a letter, a digit, or tab/enter/escape/space/pageup/pagedown/f1–f12)"
        )),
    }
}

/// The canonical chord a key press amounts to, for comparison with a stored
/// binding. `None` for keys with no chord spelling (IME composition, media
/// keys…), which can never match a binding.
pub(crate) fn chord_from_key(key: &Key, modifiers: Modifiers) -> Option<String> {
    let key_name = match key.as_ref() {
        Key::Character(c) => {
            let mut chars = c.chars();
            match (chars.next(), chars.next()) {
                (Some(ch), None) => ch.to_lowercase().collect::<String>(),
                _ => return None,
            }
        }
        Key::Named(named) => named_key_name(named)?,
        Key::Unidentified => return None,
    };
    let mut chord = String::new();
    if modifiers.command() {
        chord.push_str("ctrl+");
    }
    if modifiers.alt() {
        chord.push_str("alt+");
    }
    if modifiers.shift() {
        chord.push_str("shift+");
    }
    chord.push_str(&key_name);
    Some(chord)
}

/// The chord `canonical` with Shift added — how "previous tab" is spelled
/// from "next tab"'s chord. `None` when Shift is already part of it, so the
/// two directions can no longer be told apart.
pub(crate) fn chord_with_shift(canonical: &str) -> Option<String> {
    if canonical.split('+').any(|part| part == "shift") {
        return None;
    }
    // Canonical order is ctrl, alt, shift, key: insert before the key.
    let key = canonical.rsplit('+').next()?;
    Some(match canonical.rfind('+') {
        Some(split) => format!("{}shift+{key}", &canonical[..=split]),
        None => format!("shift+{key}"),
    })
}

fn named_key_name(named: Named) -> Option<String> {
    let name = match named {
        Named::Enter => "enter",
        Named::Escape => "escape",
        Named::Tab => "tab",
        Named::Space => "space",
        Named::PageUp => "pageup",
        Named::PageDown => "pagedown",
        Named::Home => "home",
        Named::End => "end",
        Named::ArrowUp => "arrowup",
        Named::ArrowDown => "arrowdown",
        Named::ArrowLeft => "arrowleft",
        Named::ArrowRight => "arrowright",
        Named::Delete => "delete",
        Named::Backspace => "backspace",
        other => {
            // Function keys: read the number off the variant instead of
            // naming twelve variants ("F5" or "F(5)" depending on iced).
            let debug = format!("{other:?}");
            let digits: String = debug.chars().filter(char::is_ascii_digit).collect();
            let number: u32 = digits.parse().ok()?;
            if debug.starts_with('F') && (1..=12).contains(&number) {
                return Some(format!("f{number}"));
            }
            return None;
        }
    };
    Some(name.to_owned())
}

pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let mut list = column![];
    for (i, (def, keys)) in SHORTCUTS.iter().zip(KEYS.iter()).enumerate() {
        if i > 0 {
            list = list.push(rule(t));
        }
        let control: Element<Message> = if def.editable {
            editable_control(state, t, def)
        } else {
            kbd(t, KeyCap::Text(keys), Surface::Raised)
        };
        list = list.push(
            container(
                row![
                    text(localized_label(def))
                        .size(TEXT_MD)
                        .color(t.text)
                        .width(Length::Fill),
                    control
                ]
                .spacing(SPACE_MD)
                .align_y(Alignment::Center),
            )
            .height(CONTROL_LG)
            .align_y(Alignment::Center),
        );
    }
    let mut page = column![list].spacing(SPACE_XL);
    if let Some(error) = &state.keybinding_error {
        page = page.push(text(error.as_str()).size(TEXT_SM).color(t.status.error));
    }
    page = page.push(
        text(t!("settings.shortcuts.hint").to_string())
            .size(TEXT_SM)
            .color(t.on_raised.text_muted),
    );
    if !state.keybindings.is_empty() {
        page = page.push(reset_all_button(t));
    }
    page.into()
}

fn editable_control<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    def: &'static ShortcutDef,
) -> Element<'a, Message> {
    // A half-typed chord stays on screen as typed; until it parses, the
    // binding in force is unchanged. No draft yet: the chord in force (blank
    // when the action is disabled).
    let effective = effective_chord(&state.keybindings, def.id);
    let shown: &str = match state.keybinding_drafts.get(def.id) {
        Some(draft) => draft.as_str(),
        None => effective.as_deref().unwrap_or(""),
    };
    let input = text_input(def.default_chord, shown)
        .on_input(move |v| Message::Settings(SettingsMsg::KeybindingEdited(def.id.to_owned(), v)))
        .size(TEXT_SM)
        .padding([4.0, SPACE_MD])
        .width(170.0)
        .style(move |_, s| field::field_on(t, s, Surface::Raised));
    let mut controls = row![
        container(input)
            .height(CONTROL_LG)
            .align_y(Alignment::Center)
    ]
    .spacing(SPACE_MD);
    // Press-to-capture: the next key press becomes this row's chord
    // instead of being typed or fired.
    let capturing = state.keybinding_capture.as_deref() == Some(def.id);
    controls = controls.push(small_button(
        t,
        if capturing {
            t!("settings.shortcuts.capturing").to_string()
        } else {
            t!("settings.shortcuts.capture").to_string()
        },
        Message::Settings(SettingsMsg::KeybindingCaptureStarted(def.id.to_owned())),
    ));
    if state.keybindings.contains_key(def.id) {
        controls = controls.push(small_button(
            t,
            t!("settings.shortcuts.reset").to_string(),
            Message::Settings(SettingsMsg::KeybindingReset(def.id.to_owned())),
        ));
    }
    controls.into()
}

fn reset_all_button<'a>(t: &'static Tokens) -> Element<'a, Message> {
    small_button(
        t,
        t!("settings.shortcuts.reset_all").to_string(),
        Message::Settings(SettingsMsg::KeybindingsReset),
    )
}

fn small_button<'a>(t: &'static Tokens, label: String, message: Message) -> Element<'a, Message> {
    button(text(label).size(TEXT_SM).color(t.text))
        .on_press(message)
        .padding([4.0, SPACE_MD])
        .style(move |_, status| {
            use iced::widget::button::Status;
            let r = &t.on_raised;
            button::Style {
                background: Some(Background::Color(
                    if matches!(status, Status::Hovered | Status::Pressed) {
                        r.hover
                    } else {
                        t.raised
                    },
                )),
                text_color: t.text,
                border: Border {
                    color: r.border,
                    width: 1.0,
                    radius: RADIUS_SM.into(),
                },
                ..Default::default()
            }
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(input: &str) -> String {
        parse_chord(input)
            .expect("a valid chord")
            .expect("a non-empty chord")
    }

    #[test]
    fn chords_canonicalize_modifier_order_and_case() {
        assert_eq!(parsed("Shift+Ctrl+P"), "ctrl+shift+p");
        assert_eq!(parsed("ctrl+shift+p"), "ctrl+shift+p");
        assert_eq!(parsed(" CMD + SHIFT + p "), "ctrl+shift+p");
        assert_eq!(parsed("alt+Enter"), "alt+enter");
        assert_eq!(parsed("CONTROL+PAGEUP"), "ctrl+pageup");
        assert_eq!(parsed("ctrl+/"), "ctrl+/");
        assert_eq!(parsed("ctrl+1"), "ctrl+1");
        assert_eq!(parse_chord(""), Ok(None), "empty disables");
        assert_eq!(parse_chord("  "), Ok(None));
    }

    #[test]
    fn chords_reject_what_cannot_be_a_shortcut() {
        for input in [
            "k",
            "tab",
            "ctrl+",
            "ctrl",
            "ctrl+ctrl+k",
            "ctrl+banana",
            "meta+alt",
            "ctrl+shift",
            "f13+ctrl",
        ] {
            assert!(parse_chord(input).is_err(), "{input:?} must not parse");
        }
        assert!(parse_chord("ctrl+banana").unwrap_err().contains("banana"));
    }

    #[test]
    fn a_pressed_key_matches_its_canonical_chord() {
        let cmd = if cfg!(target_os = "macos") {
            Modifiers::LOGO
        } else {
            Modifiers::CTRL
        };
        assert_eq!(
            chord_from_key(&Key::Character("K".into()), cmd | Modifiers::SHIFT).as_deref(),
            Some("ctrl+shift+k")
        );
        assert_eq!(
            chord_from_key(&Key::Named(Named::Tab), cmd).as_deref(),
            Some("ctrl+tab")
        );
        assert_eq!(
            chord_from_key(&Key::Character("ab".into()), cmd),
            None,
            "composition text is no chord"
        );
    }

    #[test]
    fn shift_adds_before_the_key() {
        assert_eq!(
            chord_with_shift("ctrl+tab").as_deref(),
            Some("ctrl+shift+tab")
        );
        assert_eq!(chord_with_shift("alt+l").as_deref(), Some("alt+shift+l"));
        assert_eq!(chord_with_shift("ctrl+shift+tab"), None);
    }

    #[test]
    fn effective_chords_fall_back_to_the_stock_binding() {
        let none: BTreeMap<String, String> = BTreeMap::new();
        assert_eq!(
            effective_chord(&none, "save_request").as_deref(),
            Some("ctrl+s")
        );
        let mut bindings = BTreeMap::from([("save_request".to_owned(), "alt+s".to_owned())]);
        assert_eq!(
            effective_chord(&bindings, "save_request").as_deref(),
            Some("alt+s")
        );
        bindings.insert("save_request".into(), String::new());
        assert_eq!(
            effective_chord(&bindings, "save_request"),
            None,
            "empty disables"
        );
        assert!(
            is_editable("next_tab")
                && is_editable("send_request")
                && is_editable("new_tab")
                && is_editable("find_in_response")
                && !is_editable("zoom")
                && !is_editable("switch_to_tab")
                && !is_editable("close_dialog")
        );
    }

    #[test]
    fn normalization_keeps_only_usable_overrides() {
        let raw: BTreeMap<String, String> = [
            ("focus_url", "ALT+L"),        // canonicalized
            ("save_request", ""),          // disabled: kept
            ("command_palette", "ctrl+k"), // the stock chord: dropped
            ("new_tab", "alt+t"),          // fixed action: dropped
            ("next_tab", "banana"),        // unusable: dropped
            ("nope", "ctrl+n"),            // unknown action: dropped
        ]
        .into_iter()
        .map(|(id, chord)| (id.to_owned(), chord.to_owned()))
        .collect();
        let normalized = normalize_keybindings(&raw);
        assert_eq!(
            normalized.get("focus_url").map(String::as_str),
            Some("alt+l")
        );
        assert_eq!(normalized.get("save_request").map(String::as_str), Some(""));
        assert!(!normalized.contains_key("command_palette"));
        assert!(!normalized.contains_key("new_tab"));
        assert!(!normalized.contains_key("next_tab"));
        assert!(!normalized.contains_key("nope"));
    }
}
