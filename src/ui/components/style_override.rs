//! Global active component style token overrides (`components.json`).
//!
//! Mirrors `Palette::EXTENSION_THEME`: when no component style extension is
//! selected, [`active`] returns an empty [`ComponentStyleSnapshot`] and every
//! built-in widget keeps its exact default metrics and colours.

use std::sync::RwLock;

use iced::Color;
use nyawit_extensions::ComponentStylePayload;

/// Copyable snapshot of the currently active `components.json` overrides.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ComponentStyleSnapshot {
    pub button_radius: Option<f32>,
    pub input_radius: Option<f32>,
    pub card_radius: Option<f32>,
    pub badge_radius: Option<f32>,
    pub button_height_delta: Option<f32>,
    pub padding_scale: Option<f32>,
    pub border_width: Option<f32>,
    pub font_size_delta: Option<f32>,
    pub button_bg: Option<Color>,
    pub button_text: Option<Color>,
    pub input_bg: Option<Color>,
    pub card_bg: Option<Color>,
    pub border_color: Option<Color>,
    pub badge_bg: Option<Color>,
}

#[derive(Debug, Clone)]
struct ActiveComponentStyle {
    id: String,
    snapshot: ComponentStyleSnapshot,
}

static ACTIVE: RwLock<Option<ActiveComponentStyle>> = RwLock::new(None);

#[cfg(test)]
pub(crate) static TEST_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn rgb_opt(payload: &ComponentStylePayload, role: &str) -> Option<Color> {
    let (r, g, b) = payload.color(role)?;
    Some(Color::from_rgb8(r, g, b))
}

impl ComponentStyleSnapshot {
    pub fn from_payload(payload: &ComponentStylePayload) -> Self {
        Self {
            button_radius: payload.button_radius,
            input_radius: payload.input_radius,
            card_radius: payload.card_radius,
            badge_radius: payload.badge_radius,
            button_height_delta: payload.button_height_delta,
            padding_scale: payload.padding_scale,
            border_width: payload.border_width,
            font_size_delta: payload.font_size_delta,
            button_bg: rgb_opt(payload, "button_bg"),
            button_text: rgb_opt(payload, "button_text"),
            input_bg: rgb_opt(payload, "input_bg"),
            card_bg: rgb_opt(payload, "card_bg"),
            border_color: rgb_opt(payload, "border_color"),
            badge_bg: rgb_opt(payload, "badge_bg"),
        }
    }
}

/// Apply a validated `components.json` payload as the active style override.
pub fn set_component_style(id: &str, payload: &ComponentStylePayload) {
    *ACTIVE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ActiveComponentStyle {
        id: id.to_owned(),
        snapshot: ComponentStyleSnapshot::from_payload(payload),
    });
}

/// Clear any active component style override, restoring built-in defaults.
pub fn clear_component_style() {
    *ACTIVE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// Return the active component style extension id, if any.
#[allow(dead_code)]
pub fn active_component_style_id() -> Option<String> {
    ACTIVE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map(|entry| entry.id.clone())
}

/// Return a snapshot of the currently active style overrides (empty if none).
pub fn active() -> ComponentStyleSnapshot {
    ACTIVE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .map_or_else(ComponentStyleSnapshot::default, |entry| entry.snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_and_clear_component_style_updates_snapshot() {
        let _guard = TEST_MUTEX
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        clear_component_style();
        assert_eq!(active(), ComponentStyleSnapshot::default());

        let payload = nyawit_extensions::parse_component_style(
            br##"{"button_radius":14,"padding_scale":1.2,"colors":{"button_bg":"#224466"}}"##,
        )
        .expect("parse");
        set_component_style("dev.example.pill", &payload);
        assert_eq!(
            active_component_style_id().as_deref(),
            Some("dev.example.pill")
        );
        let snap = active();
        assert_eq!(snap.button_radius, Some(14.0));
        assert_eq!(snap.padding_scale, Some(1.2));
        assert_eq!(snap.button_bg, Some(Color::from_rgb8(0x22, 0x44, 0x66)));

        clear_component_style();
        assert_eq!(active_component_style_id(), None);
    }
}
