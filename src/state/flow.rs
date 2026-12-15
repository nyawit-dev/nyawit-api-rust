//! The flow dialog's transient state, kept with the sidebar's (see
//! `state::sidebar::SidebarState`): flows themselves live in the store and
//! the workspace files, and are mirrored in `SidebarState::flows`, loaded
//! at boot (`app::boot`).

use crate::domain::flow::Flow;

/// The open flow dialog: a working copy of the flow being edited. Every
/// edit is written through to the store at once (the rename pattern), so
/// there is no Save button and closing never loses a change.
#[derive(Debug, Clone)]
pub struct FlowDialog {
    pub flow: Flow,
    /// A flow created by "New flow" that no edit has persisted yet.
    pub is_new: bool,
    /// The request picked in the add-step list, by id.
    pub picked_request: Option<String>,
    /// Per-step extract drafts, parallel to `flow.steps`:
    /// `(source text, variable name)` as typed. The source text is
    /// `body:<dot path>`, `header:<name>` or `status` (a bare value is a
    /// body path).
    pub extract_drafts: Vec<(String, String)>,
}

impl FlowDialog {
    pub fn new(flow: Flow, is_new: bool) -> Self {
        let extract_drafts = flow.steps.iter().map(|_| (String::new(), String::new())).collect();
        Self {
            flow,
            is_new,
            picked_request: None,
            extract_drafts,
        }
    }
}
