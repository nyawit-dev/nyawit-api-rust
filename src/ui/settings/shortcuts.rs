use std::cell::RefCell;
use std::collections::BTreeMap;

use iced::keyboard::{Key, Modifiers, key::Named};
use iced::widget::{button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Element, Length};

use crate::i18n::t;

use crate::app::AppState;
use crate::message::{Message, SettingsMsg};
use crate::ui::components::Surface;
use crate::ui::components::field;
use crate::ui::theme::{
    CONTROL_LG, MOD_KEY, RADIUS_SM, SPACE_MD, SPACE_XL, TEXT_MD, TEXT_SM, Tokens,
};

use super::rule;

/// One rebindable action. Every action shown in Settings → Shortcuts is
/// editable: capture a real key press, type a chord, disable it, or reset
/// it. Aliases answer only while the action keeps its stock chord; a
/// rebound or disabled action replaces its aliases too.
struct ShortcutDef {
    id: &'static str,
    label: &'static str,
    default_chord: &'static str,
    aliases: &'static [&'static str],
}

const fn def(
    id: &'static str,
    label: &'static str,
    default_chord: &'static str,
    aliases: &'static [&'static str],
) -> ShortcutDef {
    ShortcutDef {
        id,
        label,
        default_chord,
        aliases,
    }
}

const SHORTCUTS: [ShortcutDef; 28] = [
    def("send_request", "Send request", "ctrl+enter", &[]),
    def("new_tab", "New tab", "ctrl+t", &[]),
    def("close_tab", "Close tab", "ctrl+w", &[]),
    def(
        "reopen_closed_tab",
        "Reopen closed tab",
        "ctrl+shift+t",
        &[],
    ),
    def("save_request", "Save request", "ctrl+s", &[]),
    def("save_session", "Save session", "ctrl+shift+s", &[]),
    def(
        "command_palette",
        "Search or run a command",
        "ctrl+k",
        &["ctrl+p", "ctrl+shift+f"],
    ),
    def("focus_url", "Focus the URL", "ctrl+l", &[]),
    def("find_in_response", "Find in the response", "ctrl+f", &[]),
    def("copy_as_curl", "Copy as cURL", "ctrl+e", &[]),
    def(
        "import_curl",
        "Import cURL from the clipboard",
        "ctrl+i",
        &[],
    ),
    def("next_tab", "Next tab", "ctrl+tab", &["ctrl+pagedown"]),
    def(
        "previous_tab",
        "Previous tab",
        "ctrl+shift+tab",
        &["ctrl+pageup"],
    ),
    def("switch_to_tab", "Switch to tab 1–9", "alt+1", &[]),
    def("zoom_in", "Zoom in", "ctrl+=", &[]),
    def("zoom_out", "Zoom out", "ctrl+-", &[]),
    def("zoom_reset", "Reset zoom", "ctrl+0", &[]),
    def("close_dialog", "Close a dialog or menu", "escape", &[]),
    def("comment_toggle", "Toggle comment", "ctrl+/", &[]),
    def("undo", "Undo", "ctrl+z", &[]),
    def("redo", "Redo", "ctrl+shift+z", &[]),
    def("focus_next_field", "Focus next field", "tab", &[]),
    def(
        "focus_previous_field",
        "Focus previous field",
        "shift+tab",
        &[],
    ),
    def(
        "tree_new_request",
        "New request in selected folder",
        "ctrl+n",
        &[],
    ),
    def("tree_clone", "Clone selected item", "ctrl+d", &[]),
    def("tree_copy", "Copy selected item", "ctrl+c", &[]),
    def("tree_rename", "Rename selected item", "ctrl+r", &[]),
    def(
        "tree_open_terminal",
        "Open terminal for selected item",
        "ctrl+alt+t",
        &[],
    ),
];

fn shortcut_def(id: &str) -> Option<&'static ShortcutDef> {
    SHORTCUTS.iter().find(|d| d.id == id)
}

pub(crate) fn action_label(id: &str) -> String {
    match id {
        "send_request" => t!("settings.shortcuts.send_request").to_string(),
        "new_tab" => t!("settings.shortcuts.new_tab").to_string(),
        "close_tab" => t!("settings.shortcuts.close_tab").to_string(),
        "save_request" => t!("settings.shortcuts.save_request").to_string(),
        "save_session" => t!("settings.shortcuts.save_session").to_string(),
        "command_palette" => t!("settings.shortcuts.command_palette").to_string(),
        "focus_url" => t!("settings.shortcuts.focus_url").to_string(),
        "find_in_response" => t!("settings.shortcuts.find_in_response").to_string(),
        "copy_as_curl" => t!("settings.shortcuts.copy_as_curl").to_string(),
        "import_curl" => t!("settings.shortcuts.import_curl").to_string(),
        "next_tab" => t!("settings.shortcuts.next_tab").to_string(),
        "previous_tab" => t!("settings.shortcuts.previous_tab").to_string(),
        "switch_to_tab" => t!("settings.shortcuts.switch_to_tab").to_string(),
        "zoom_in" => t!("settings.shortcuts.zoom_in").to_string(),
        "zoom_out" => t!("settings.shortcuts.zoom_out").to_string(),
        "zoom_reset" => t!("settings.shortcuts.zoom_reset").to_string(),
        "close_dialog" => t!("settings.shortcuts.close_dialog").to_string(),
        "comment_toggle" => t!("settings.shortcuts.comment_toggle").to_string(),
        "undo" => t!("settings.shortcuts.undo").to_string(),
        "redo" => t!("settings.shortcuts.redo").to_string(),
        "focus_next_field" => t!("settings.shortcuts.focus_next_field").to_string(),
        "focus_previous_field" => t!("settings.shortcuts.focus_previous_field").to_string(),
        "tree_new_request" => t!("settings.shortcuts.tree_new_request").to_string(),
        "tree_clone" => t!("settings.shortcuts.tree_clone").to_string(),
        "tree_copy" => t!("settings.shortcuts.tree_copy").to_string(),
        "tree_rename" => t!("settings.shortcuts.tree_rename").to_string(),
        "tree_open_terminal" => t!("settings.shortcuts.tree_open_terminal").to_string(),
        _ => shortcut_def(id).map_or_else(|| id.to_owned(), |d| d.label.to_owned()),
    }
}

pub(crate) fn is_editable(id: &str) -> bool {
    shortcut_def(id).is_some()
}

pub(crate) fn default_chord(id: &str) -> Option<&'static str> {
    shortcut_def(id).map(|d| d.default_chord)
}

/// The primary chord in force. Previous-tab follows a rebound next-tab
/// chord (Shift added) until it is rebound itself, preserving the old
/// behaviour for sessions saved before it had its own row.
pub(crate) fn effective_chord(bindings: &BTreeMap<String, String>, id: &str) -> Option<String> {
    if let Some(saved) = bindings.get(id) {
        return (!saved.is_empty()).then(|| saved.clone());
    }
    if id == "previous_tab" {
        match bindings.get("next_tab") {
            Some(saved) if saved.is_empty() => return None,
            Some(saved) => {
                return chord_with_shift(saved)
                    .filter(|derived| derived != saved)
                    .or_else(|| {
                        (saved != default_chord("previous_tab").unwrap_or_default())
                            .then(|| default_chord("previous_tab").unwrap_or_default().to_owned())
                    });
            }
            None => {}
        }
    }
    default_chord(id).map(str::to_owned)
}

/// Primary chord plus stock aliases still in force.
pub(crate) fn chords_for_action(bindings: &BTreeMap<String, String>, id: &str) -> Vec<String> {
    let Some(primary) = effective_chord(bindings, id) else {
        return Vec::new();
    };
    let mut chords = vec![primary];
    let stock =
        !bindings.contains_key(id) && !(id == "previous_tab" && bindings.contains_key("next_tab"));
    if stock && let Some(d) = shortcut_def(id) {
        chords.extend(d.aliases.iter().map(|alias| (*alias).to_owned()));
    }
    if id == "redo" && stock && !cfg!(target_os = "macos") {
        chords.push("ctrl+y".to_owned());
    }
    chords
}

/// Every concrete chord an action answers to; switch-to-tab expands its
/// modifier range over digits 1–9.
fn expanded_chords(bindings: &BTreeMap<String, String>, id: &str) -> Vec<String> {
    if id != "switch_to_tab" {
        return chords_for_action(bindings, id);
    }
    let Some(primary) = effective_chord(bindings, id) else {
        return Vec::new();
    };
    let prefix = primary
        .rsplit_once('+')
        .map_or_else(String::new, |(prefix, _)| format!("{prefix}+"));
    (1..=9).map(|digit| format!("{prefix}{digit}")).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BindingChange {
    Stock,
    Disabled,
    Chord(String),
}

/// Applies one binding change if it does not steal another action's
/// chord (aliases and the switch-to-tab range included). The returned
/// map is the whole new override set; on conflict nothing changes.
pub(crate) fn validate_binding(
    bindings: &BTreeMap<String, String>,
    id: &str,
    change: BindingChange,
) -> Result<BTreeMap<String, String>, String> {
    if !is_editable(id) {
        return Err(t!("settings.shortcuts.error_unknown_action").to_string());
    }
    let mut candidate = bindings.clone();
    match change {
        BindingChange::Stock => {
            candidate.remove(id);
        }
        BindingChange::Disabled => {
            candidate.insert(id.to_owned(), String::new());
        }
        BindingChange::Chord(chord) => {
            let chord = normalize_chord_for_action(id, &chord)?;
            if Some(chord.as_str()) == default_chord(id)
                && !(id == "previous_tab" && candidate.contains_key("next_tab"))
            {
                candidate.remove(id);
            } else {
                candidate.insert(id.to_owned(), chord);
            }
        }
    }
    let affected: Vec<&str> = if id == "next_tab" {
        vec!["next_tab", "previous_tab"]
    } else {
        vec![id]
    };
    for action in affected {
        let mine = expanded_chords(&candidate, action);
        for other in SHORTCUTS.iter().filter(|d| d.id != action) {
            let theirs = expanded_chords(&candidate, other.id);
            if let Some(chord) = mine.iter().find(|chord| theirs.contains(chord)) {
                return Err(t!(
                    "settings.shortcuts.error_conflict",
                    chord = display_chord(chord),
                    action = action_label(other.id)
                )
                .to_string());
            }
        }
    }
    Ok(candidate)
}

/// Switch-to-tab is a range: any digit names the same modifier set, so
/// `alt+5` is stored as `alt+1` and answers Alt+1 through Alt+9.
pub(crate) fn normalize_chord_for_action(id: &str, chord: &str) -> Result<String, String> {
    if id != "switch_to_tab" {
        return Ok(chord.to_owned());
    }
    let Some((prefix, key)) = chord.rsplit_once('+') else {
        return Err(t!("settings.shortcuts.error_switch_digit").to_string());
    };
    if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() && key != "0" {
        Ok(format!("{prefix}+1"))
    } else {
        Err(t!("settings.shortcuts.error_switch_digit").to_string())
    }
}

/// Drops unknown/unusable/conflicting overrides from a saved session.
/// Overrides are considered in registry order, so moving an action away
/// first (new tab) can free its stock chord for a later one (save).
pub(crate) fn normalize_keybindings(raw: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut normalized = BTreeMap::new();
    for d in &SHORTCUTS {
        let Some(chord) = raw.get(d.id) else {
            continue;
        };
        let change = if chord.trim().is_empty() {
            BindingChange::Disabled
        } else {
            match parse_chord(chord) {
                Ok(Some(canonical)) => BindingChange::Chord(canonical),
                _ => continue,
            }
        };
        if let Ok(candidate) = validate_binding(&normalized, d.id, change) {
            normalized = candidate;
        }
    }
    normalized
}

/// Parses a typed chord into canonical form (`ctrl`, `alt`, `shift`, key).
/// Empty disables. Bare Escape/Tab/F-keys and Shift+Tab are allowed;
/// a bare or Shift-only letter would fire while typing, so it is not.
pub(crate) fn parse_chord(input: &str) -> Result<Option<String>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    // The plus key itself: "ctrl++" / "ctrl+plus".
    let normalized = if let Some(prefix) = trimmed.strip_suffix("++") {
        format!("{prefix}+plus")
    } else {
        trimmed.to_owned()
    };
    let parts: Vec<String> = normalized
        .split('+')
        .map(|part| part.trim().to_lowercase())
        .collect();
    if parts.iter().any(String::is_empty) {
        return Err(t!("settings.shortcuts.error_empty_part").to_string());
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
                return Err(t!(
                    "settings.shortcuts.error_unknown_modifier",
                    modifier = other
                )
                .to_string());
            }
        };
        if *flag {
            return Err(t!(
                "settings.shortcuts.error_repeated_modifier",
                modifier = modifier.as_str()
            )
            .to_string());
        }
        *flag = true;
    }
    let key = canonical_key(&key_part[0])?;
    let safe_bare = matches!(key.as_str(), "escape" | "tab")
        || (key.starts_with('f') && key[1..].bytes().all(|b| b.is_ascii_digit()));
    if !(ctrl || alt) && !safe_bare {
        return Err(t!("settings.shortcuts.error_needs_modifier").to_string());
    }
    if shift && !(ctrl || alt) && !safe_bare {
        return Err(t!("settings.shortcuts.error_needs_modifier").to_string());
    }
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
        "plus" => Some("+"),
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
        _ => Err(t!("settings.shortcuts.error_unknown_key", key = token).to_string()),
    }
}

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

pub(crate) fn chord_with_shift(canonical: &str) -> Option<String> {
    if canonical.split('+').any(|part| part == "shift") {
        return None;
    }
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

/// Human spelling of a canonical chord, with the platform modifier.
pub(crate) fn display_chord(chord: &str) -> String {
    chord
        .split('+')
        .map(|part| match part {
            "ctrl" => MOD_KEY.to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => "Shift".to_owned(),
            "enter" => "Enter".to_owned(),
            "escape" => "Esc".to_owned(),
            "tab" => "Tab".to_owned(),
            "space" => "Space".to_owned(),
            "pageup" => "PageUp".to_owned(),
            "pagedown" => "PageDown".to_owned(),
            "arrowup" => "↑".to_owned(),
            "arrowdown" => "↓".to_owned(),
            "arrowleft" => "←".to_owned(),
            "arrowright" => "→".to_owned(),
            other if other.len() == 1 => other.to_uppercase(),
            other => {
                let mut chars = other.chars();
                chars.next().map_or_else(String::new, |first| {
                    first.to_uppercase().collect::<String>() + chars.as_str()
                })
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

pub(crate) fn display_effective(bindings: &BTreeMap<String, String>, id: &str) -> Option<String> {
    let chord = effective_chord(bindings, id)?;
    if id == "switch_to_tab" {
        let prefix = chord
            .rsplit_once('+')
            .map_or_else(String::new, |(prefix, _)| format!("{prefix}+"));
        Some(format!(
            "{}1–9",
            display_chord(&format!("{prefix}1")).trim_end_matches('1')
        ))
    } else {
        Some(display_chord(&chord))
    }
}

thread_local! {
    /// Mirror for plain-fn key listeners and widgets, refreshed by the
    /// view and subscription on the UI thread every frame.
    static ACTIVE: RefCell<(BTreeMap<String, String>, Option<String>)> =
        const { RefCell::new((BTreeMap::new(), None)) };
}

pub(crate) fn set_active_state(bindings: &BTreeMap<String, String>, capture: Option<&str>) {
    ACTIVE.with(|active| {
        *active.borrow_mut() = (bindings.clone(), capture.map(str::to_owned));
    });
}

pub(crate) fn active_bindings() -> BTreeMap<String, String> {
    ACTIVE.with(|active| active.borrow().0.clone())
}

pub(crate) fn capture_active() -> bool {
    ACTIVE.with(|active| active.borrow().1.is_some())
}

pub(crate) fn active_matches(id: &str, key: &Key, modifiers: Modifiers) -> bool {
    let Some(pressed) = chord_from_key(key, modifiers) else {
        return false;
    };
    expanded_chords(&active_bindings(), id).contains(&pressed)
}

pub(crate) fn active_display(id: &str) -> Option<String> {
    display_effective(&active_bindings(), id)
}

/// [`active_display`] as a `'static` label for key-cap widgets whose
/// element borrows the text. Each distinct display string is leaked
/// once; the set is bounded by the chords a user actually binds.
pub(crate) fn active_display_static(id: &str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let Some(display) = active_display(id) else {
        return "";
    };
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().expect("shortcut display cache");
    if let Some(hit) = cache.get(&display) {
        return hit;
    }
    let leaked: &'static str = Box::leak(display.clone().into_boxed_str());
    cache.insert(display, leaked);
    leaked
}

/// Display label for one switch-to-tab target, e.g. `Alt+2` under the
/// stock binding or the rebound modifier prefix plus the digit.
pub(crate) fn switch_tab_display(index: usize) -> String {
    let Some(chord) = effective_chord(&active_bindings(), "switch_to_tab") else {
        return String::new();
    };
    let prefix = chord
        .rsplit_once('+')
        .map_or_else(String::new, |(prefix, _)| format!("{prefix}+"));
    display_chord(&format!("{prefix}{index}"))
}

/// Tab index for a switch-to-tab range press, if this press is one.
pub(crate) fn switch_tab_index(key: &Key, modifiers: Modifiers) -> Option<usize> {
    let pressed = chord_from_key(key, modifiers)?;
    let (prefix, digit) = pressed.rsplit_once('+')?;
    let digit: usize = digit.parse().ok()?;
    if !(1..=9).contains(&digit) {
        return None;
    }
    let primary = effective_chord(&active_bindings(), "switch_to_tab")?;
    let (want_prefix, _) = primary.rsplit_once('+')?;
    (prefix == want_prefix).then_some(digit - 1)
}

pub fn view<'a>(state: &'a AppState, t: &'static Tokens) -> Element<'a, Message> {
    let mut list = column![];
    for (i, d) in SHORTCUTS.iter().enumerate() {
        if i > 0 {
            list = list.push(rule(t));
        }
        list = list.push(
            container(
                row![
                    text(action_label(d.id))
                        .size(TEXT_MD)
                        .color(t.text)
                        .width(Length::Fill),
                    editable_control(state, t, d)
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
        page = page.push(small_button(
            t,
            t!("settings.shortcuts.reset_all").to_string(),
            Message::Settings(SettingsMsg::KeybindingsReset),
        ));
    }
    page.into()
}

fn editable_control<'a>(
    state: &'a AppState,
    t: &'static Tokens,
    d: &'static ShortcutDef,
) -> Element<'a, Message> {
    let effective = effective_chord(&state.keybindings, d.id);
    let shown: &str = match state.keybinding_drafts.get(d.id) {
        Some(draft) => draft.as_str(),
        None => effective.as_deref().unwrap_or(""),
    };
    let capturing = state.keybinding_capture.as_deref() == Some(d.id);
    let input = text_input(d.default_chord, shown)
        .on_input(move |v| Message::Settings(SettingsMsg::KeybindingEdited(d.id.to_owned(), v)))
        .size(TEXT_SM)
        .padding([4.0, SPACE_MD])
        .width(145.0)
        .style(move |_, s| field::field_on(t, s, Surface::Raised));
    let mut controls = row![
        container(input)
            .height(CONTROL_LG)
            .align_y(Alignment::Center),
        small_button(
            t,
            if capturing {
                t!("settings.shortcuts.press_keys").to_string()
            } else {
                t!("settings.shortcuts.capture").to_string()
            },
            Message::Settings(SettingsMsg::KeybindingCaptureStarted(d.id.to_owned())),
        ),
    ]
    .spacing(SPACE_MD)
    .align_y(Alignment::Center);
    if effective.is_some() {
        controls = controls.push(small_button(
            t,
            t!("settings.shortcuts.disable").to_string(),
            Message::Settings(SettingsMsg::KeybindingDisabled(d.id.to_owned())),
        ));
    }
    if state.keybindings.contains_key(d.id) {
        controls = controls.push(small_button(
            t,
            t!("settings.shortcuts.reset").to_string(),
            Message::Settings(SettingsMsg::KeybindingReset(d.id.to_owned())),
        ));
    }
    controls.into()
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
        parse_chord(input).expect("valid").expect("non-empty")
    }

    #[test]
    fn chords_canonicalize_and_allow_safe_bare_keys() {
        assert_eq!(parsed("Shift+Ctrl+P"), "ctrl+shift+p");
        assert_eq!(parsed(" CMD + SHIFT + p "), "ctrl+shift+p");
        assert_eq!(parsed("escape"), "escape");
        assert_eq!(parsed("tab"), "tab");
        assert_eq!(parsed("shift+tab"), "shift+tab");
        assert_eq!(parsed("f5"), "f5");
        assert_eq!(parsed("ctrl++"), "ctrl++");
        assert_eq!(parse_chord(""), Ok(None));
        for input in [
            "k",
            "shift+k",
            "ctrl+",
            "ctrl",
            "ctrl+ctrl+k",
            "ctrl+banana",
        ] {
            assert!(parse_chord(input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn every_action_is_editable_and_conflicts_are_rejected() {
        assert!(SHORTCUTS.iter().all(|d| is_editable(d.id)));
        let none = BTreeMap::new();
        // Ctrl+T is new-tab's stock chord.
        assert!(
            validate_binding(&none, "save_request", BindingChange::Chord("ctrl+t".into())).is_err()
        );
        // Moving new tab away frees it.
        let moved =
            validate_binding(&none, "new_tab", BindingChange::Chord("alt+t".into())).unwrap();
        let both = validate_binding(
            &moved,
            "save_request",
            BindingChange::Chord("ctrl+t".into()),
        )
        .unwrap();
        assert_eq!(
            effective_chord(&both, "save_request").as_deref(),
            Some("ctrl+t")
        );
        // Aliases and the Alt+1–9 range are protected too.
        assert!(
            validate_binding(&none, "save_request", BindingChange::Chord("ctrl+p".into())).is_err()
        );
        assert!(
            validate_binding(&none, "save_request", BindingChange::Chord("alt+5".into())).is_err()
        );
        // Resetting into a stolen stock chord is rejected, not silent.
        assert!(validate_binding(&both, "new_tab", BindingChange::Stock).is_err());
    }

    #[test]
    fn switch_range_and_previous_tab_follow_their_rules() {
        let none = BTreeMap::new();
        let rebound = validate_binding(
            &none,
            "switch_to_tab",
            BindingChange::Chord("ctrl+shift+7".into()),
        )
        .unwrap();
        assert_eq!(
            effective_chord(&rebound, "switch_to_tab").as_deref(),
            Some("ctrl+shift+1")
        );
        assert!(expanded_chords(&rebound, "switch_to_tab").contains(&"ctrl+shift+9".to_owned()));
        assert!(
            validate_binding(&none, "switch_to_tab", BindingChange::Chord("alt+k".into())).is_err()
        );

        let next =
            validate_binding(&none, "next_tab", BindingChange::Chord("alt+tab".into())).unwrap();
        assert_eq!(
            effective_chord(&next, "previous_tab").as_deref(),
            Some("alt+shift+tab")
        );
        let disabled = validate_binding(&none, "next_tab", BindingChange::Disabled).unwrap();
        assert_eq!(effective_chord(&disabled, "previous_tab"), None);
    }

    #[test]
    fn normalization_keeps_only_usable_non_conflicting_overrides() {
        let raw: BTreeMap<String, String> = [
            ("focus_url", "ALT+L"),
            ("save_request", ""),
            ("command_palette", "ctrl+k"),
            ("new_tab", "alt+t"),
            ("close_tab", "alt+t"),
            ("next_tab", "banana"),
            ("nope", "ctrl+n"),
            ("zoom_in", "ctrl+shift+="),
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
        assert_eq!(normalized.get("new_tab").map(String::as_str), Some("alt+t"));
        assert!(!normalized.contains_key("command_palette"));
        assert!(!normalized.contains_key("close_tab"), "conflict dropped");
        assert!(!normalized.contains_key("next_tab"));
        assert!(!normalized.contains_key("nope"));
        assert_eq!(
            normalized.get("zoom_in").map(String::as_str),
            Some("ctrl+shift+=")
        );
    }

    #[test]
    fn pressed_keys_match_canonical_chords() {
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
            chord_from_key(&Key::Named(Named::Escape), Modifiers::empty()).as_deref(),
            Some("escape")
        );
        assert_eq!(
            chord_with_shift("ctrl+tab").as_deref(),
            Some("ctrl+shift+tab")
        );
    }
}
