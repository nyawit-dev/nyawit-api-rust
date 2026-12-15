//! Mock-server state: the sidebar section's rules and editor draft, kept
//! with the sidebar's (see `state::sidebar::SidebarState`, the Flows
//! pattern in `state::flow`).
//!
//! Runtime only, by design for now: rules are **not** persisted — not in
//! the session (`app::session` never sees them), not in the store and not
//! in the workspace files. They live for this window's run and are reset
//! wholesale on a workspace switch (see `MockState::reset`, called from
//! `app::update::workspaces::apply`). Persisting rules with the workspace
//! is a follow-up.
//!
//! The running server's [`MockHandle`] cannot live in an
//! `Option<MockHandle>` field that the update handler spawns into
//! directly: `MockHandle` is neither `Clone` (every `Message` is) nor
//! spawnable outside a Tokio runtime, and `update` is routinely called
//! outside one (in tests). So the handle sits in a shared slot
//! ([`MockHandleSlot`]): the start handler clones the `Arc` into a
//! `Task::perform` future — which runs inside iced's runtime, where
//! `MockServer::spawn`'s `tokio::spawn` is legal — and that future stores
//! the handle in the slot. Stop and workspace switch take the handle out
//! and drop it (dropping aborts the serving task, per the engine docs).

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use nyawit_http::mock::{MockHandle, MockResponse, MockRule};

/// Methods the editor offers; `ANY` becomes a rule with no method
/// restriction (`MockRule::method` unset).
pub const MOCK_METHODS: [&str; 6] = ["ANY", "GET", "POST", "PUT", "PATCH", "DELETE"];

const DEFAULT_BODY: &str = "{\n  \"ok\": true\n}";

/// One editable mock rule, as typed in the sidebar editor. `status` stays
/// text (like the timeout field) so a half-typed code is not a parse error
/// on every keystroke; it is validated when the rule is saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockRuleDraft {
    /// `ANY` or an HTTP method, as picked from [`MOCK_METHODS`].
    pub method: String,
    /// Request path, e.g. `/hello` (a trailing `*` is a prefix match,
    /// per the engine).
    pub path: String,
    /// Response status code as typed, e.g. `200`.
    pub status: String,
    /// Response `Content-Type`; empty omits the header.
    pub content_type: String,
    /// Response body text.
    pub body: String,
}

impl Default for MockRuleDraft {
    fn default() -> Self {
        Self {
            method: "GET".to_owned(),
            path: "/hello".to_owned(),
            status: "200".to_owned(),
            content_type: "application/json".to_owned(),
            body: DEFAULT_BODY.to_owned(),
        }
    }
}

impl MockRuleDraft {
    /// This draft as an engine rule, or why it cannot be one yet. A path
    /// without a leading `/` gets one rather than an error: every request
    /// target starts with one, so the rule as typed could never match.
    pub fn to_rule(&self) -> Result<MockRule, String> {
        let path = self.path.trim();
        if path.is_empty() {
            return Err("the rule needs a path (e.g. /hello)".to_owned());
        }
        let path = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        let status: u16 = self
            .status
            .trim()
            .parse()
            .map_err(|_| format!("status '{}' is not a number", self.status.trim()))?;
        if !(100..=999).contains(&status) {
            return Err(format!("status {status} is outside 100-999"));
        }
        let mut response = MockResponse::new(status).body(self.body.clone().into_bytes());
        let content_type = self.content_type.trim();
        if !content_type.is_empty() {
            response = response.content_type(content_type.to_owned());
        }
        let rule = MockRule::new(path, response);
        Ok(if self.method.eq_ignore_ascii_case("ANY") {
            rule
        } else {
            rule.method(self.method.trim().to_owned())
        })
    }
}

/// Shared slot for the running server's handle. See the module docs for
/// why the handle lives here and not in a plain field. The generation
/// guards a start that was still binding when the server was reset (Stop
/// during Starting is not offered, but a workspace switch is): a stale
/// start finds its generation gone, drops its just-spawned server and
/// reports nothing the new state would act on.
#[derive(Debug)]
pub struct MockHandleSlot {
    inner: Mutex<SlotInner>,
}

#[derive(Debug)]
struct SlotInner {
    generation: u64,
    handle: Option<MockHandle>,
}

impl Default for MockHandleSlot {
    fn default() -> Self {
        Self {
            inner: Mutex::new(SlotInner {
                generation: 0,
                handle: None,
            }),
        }
    }
}

impl MockHandleSlot {
    /// The generation a start begun now must store under.
    pub fn generation(&self) -> u64 {
        self.inner.lock().expect("mock handle slot").generation
    }

    /// Stores `handle` if `generation` is still current. On a mismatch the
    /// handle is dropped (aborting its server) and `false` returned.
    pub fn store(&self, handle: MockHandle, generation: u64) -> bool {
        let mut inner = self.inner.lock().expect("mock handle slot");
        if inner.generation == generation {
            inner.handle = Some(handle);
            true
        } else {
            false
        }
    }

    /// Whether a server handle is currently stored.
    pub fn is_running(&self) -> bool {
        self.inner.lock().expect("mock handle slot").handle.is_some()
    }

    /// Takes the handle out, leaving the slot empty (test-only helper;
    /// production stops servers through `reset`).
    #[cfg(test)]
    pub fn take(&self) -> Option<MockHandle> {
        self.inner.lock().expect("mock handle slot").handle.take()
    }

    /// Invalidates in-flight starts and stops any running server.
    pub fn reset(&self) {
        let handle = {
            let mut inner = self.inner.lock().expect("mock handle slot");
            inner.generation = inner.generation.wrapping_add(1);
            inner.handle.take()
        };
        drop(handle);
    }
}

/// The mock section's whole state: the rule drafts, the open editor (one
/// draft being added or edited, its body in a `text_editor` like the
/// global scripts), and whether/what the server is running.
#[derive(Debug, Clone)]
pub struct MockState {
    /// Rule drafts, oldest first; tried in order, first match wins.
    pub rules: Vec<MockRuleDraft>,
    /// Index into `rules` the open editor edits; `None` while adding.
    pub editing: Option<usize>,
    /// Whether the rule editor is shown.
    pub editor_open: bool,
    /// The editor's fields (`body` mirrors `body_editor`'s text whenever
    /// the editor is populated or saved).
    pub draft: MockRuleDraft,
    /// The body field's editor.
    pub body_editor: iced::widget::text_editor::Content,
    /// The bound address while the server runs.
    pub running_addr: Option<SocketAddr>,
    /// A start is in flight (`Started` has not landed yet).
    pub starting: bool,
    /// Rules changed after the running server took its snapshot; it
    /// serves the old rules until restarted.
    pub changed_since_start: bool,
    /// The running server's handle slot (see [`MockHandleSlot`]).
    pub slot: Arc<MockHandleSlot>,
}

impl Default for MockState {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            editing: None,
            editor_open: false,
            draft: MockRuleDraft::default(),
            body_editor: iced::widget::text_editor::Content::with_text(DEFAULT_BODY),
            running_addr: None,
            starting: false,
            changed_since_start: false,
            slot: Arc::new(MockHandleSlot::default()),
        }
    }
}

impl MockState {
    /// Clears everything mock-related: on a workspace switch the server
    /// stops and the old workspace's rules go with it (they were never
    /// persisted anywhere, so there is nothing to keep or reload).
    pub fn reset(&mut self) {
        self.slot.reset();
        self.rules.clear();
        self.editing = None;
        self.editor_open = false;
        self.draft = MockRuleDraft::default();
        self.body_editor = iced::widget::text_editor::Content::with_text(DEFAULT_BODY);
        self.running_addr = None;
        self.starting = false;
        self.changed_since_start = false;
    }

    /// `http://127.0.0.1:<port>` while running — the base URL to point
    /// requests at.
    pub fn url(&self) -> Option<String> {
        self.running_addr.map(|addr| format!("http://{addr}"))
    }

    /// Every draft as an engine rule, in order.
    pub fn engine_rules(&self) -> Result<Vec<MockRule>, String> {
        self.rules.iter().map(MockRuleDraft::to_rule).collect()
    }

    /// Opens the editor on `draft`, syncing the body editor to it.
    pub fn open_editor(&mut self, draft: MockRuleDraft, editing: Option<usize>) {
        self.body_editor = iced::widget::text_editor::Content::with_text(&draft.body);
        self.draft = draft;
        self.editing = editing;
        self.editor_open = true;
    }

    /// Closes the editor without saving.
    pub fn close_editor(&mut self) {
        self.editor_open = false;
        self.editing = None;
    }

    /// Copies the body editor's text back into the draft (the editor owns
    /// the text while typing; the draft owns it outside the editor).
    pub fn sync_body_from_editor(&mut self) {
        self.draft.body = self.body_editor.text();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(method: &str, path: &str, status: &str) -> MockRuleDraft {
        MockRuleDraft {
            method: method.to_owned(),
            path: path.to_owned(),
            status: status.to_owned(),
            content_type: "application/json".to_owned(),
            body: "hi".to_owned(),
        }
    }

    #[test]
    fn a_draft_becomes_a_rule_with_method_status_and_content_type() {
        let rule = draft("POST", "/users", "201").to_rule().unwrap();
        assert_eq!(rule.method.as_deref(), Some("POST"));
        assert_eq!(rule.path, "/users");
        assert_eq!(rule.response.status, 201);
        assert_eq!(rule.response.body, b"hi");
        assert_eq!(
            rule.response.headers,
            vec![("Content-Type".to_owned(), "application/json".to_owned())]
        );

        // ANY leaves the method unrestricted, and a missing leading slash
        // is added rather than producing a rule that can never match.
        let any = draft("ANY", "users", "200").to_rule().unwrap();
        assert_eq!(any.method, None);
        assert_eq!(any.path, "/users");
    }

    #[test]
    fn an_empty_content_type_omits_the_header() {
        let mut draft = draft("GET", "/x", "200");
        draft.content_type = "  ".into();
        let rule = draft.to_rule().unwrap();
        assert!(rule.response.headers.is_empty());
    }

    #[test]
    fn a_blank_path_and_a_bad_status_are_refused() {
        assert!(draft("GET", "  ", "200").to_rule().is_err());
        assert!(draft("GET", "/x", "abc").to_rule().is_err());
        assert!(draft("GET", "/x", "99").to_rule().is_err());
        assert!(draft("GET", "/x", "1000").to_rule().is_err());
    }

    #[test]
    fn a_stale_generation_cannot_store_its_handle() {
        // No server is spawned here: a handle only exists inside the
        // runtime (the handler lifecycle test covers spawn/store/stop).
        // What the slot alone guarantees is the generation guard a stale
        // start checks.
        let slot = MockHandleSlot::default();
        let generation = slot.generation();
        slot.reset();
        assert_ne!(slot.generation(), generation);
        assert!(!slot.is_running());
        assert!(slot.take().is_none());
    }
}
