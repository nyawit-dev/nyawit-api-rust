//! Typed status toasts.
//!
//! `AppState::status_message` is still a plain string assigned from
//! hundreds of handlers (changing its type would touch every worker's
//! files at once). New code sets the tone explicitly through
//! `AppState::set_status`, which records the tone next to the exact
//! text it belongs to; the status bar uses that tone when the text
//! still matches and only falls back to wording inference for legacy
//! direct assignments. A direct assignment therefore can never inherit
//! a stale explicit tone.

/// How a status toast should read, chosen by the code that raises it
/// instead of guessed from its wording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // tones for callers as they adopt set_status
pub enum ToastTone {
    /// Still working: muted, never auto-dismissed.
    Progress,
    Success,
    /// Neutral information.
    Info,
    /// Nothing went wrong, but nothing happened either.
    Warning,
    Error,
}

impl ToastTone {
    /// The tone recorded for `shown`, when an explicit tone was set for
    /// exactly that text.
    pub fn for_text(recorded: Option<&(ToastTone, String)>, shown: &str) -> Option<ToastTone> {
        recorded
            .filter(|(_, text)| text == shown)
            .map(|(tone, _)| *tone)
    }
}

#[cfg(test)]
mod tests {
    use super::ToastTone;

    #[test]
    fn explicit_tone_only_applies_to_its_own_text() {
        let recorded = (ToastTone::Error, "Saved".to_owned());
        assert_eq!(
            ToastTone::for_text(Some(&recorded), "Saved"),
            Some(ToastTone::Error),
            "an error whose wording sounds like success keeps its tone"
        );
        assert_eq!(ToastTone::for_text(Some(&recorded), "Other"), None);
        assert_eq!(ToastTone::for_text(None, "Saved"), None);
    }
}
