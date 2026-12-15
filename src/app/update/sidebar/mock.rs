//! The mock-server section at the foot of the Collections panel: rule
//! drafts and the local server's start/stop (see `state::mock` for why
//! the handle lives in a shared slot and the rules are runtime-only).
//!
//! Lifecycle: Start snapshots the drafts into engine rules and binds
//! them inside a `Task::perform` future (the only place known to run in
//! iced's Tokio runtime, where `MockServer::spawn` is legal); the future
//! stores the handle in the slot and reports the bound address back as
//! [`MockMsg::Started`]. Stop resets the slot, dropping the handle —
//! the engine documents that dropping aborts the serving task, so no
//! async shutdown hop is needed. A workspace switch resets the whole section
//! (`state::mock::MockState::reset` from `workspaces::apply`), which also
//! drops the handle and invalidates any in-flight start's generation.

use iced::Task;
use nyawit_http::mock::MockServer;

use crate::app::AppState;
use crate::message::{Message, MockMsg, SidebarMsg};
use crate::state::mock::MockRuleDraft;

pub(super) fn handle(state: &mut AppState, msg: MockMsg) -> Task<Message> {
    match msg {
        MockMsg::StartRequested => start(state),
        MockMsg::StopRequested => {
            stop(state);
            Task::none()
        }
        MockMsg::Started { generation, result } => {
            started(state, generation, result);
            Task::none()
        }
        MockMsg::RuleAddRequested => {
            state.sidebar.mock.open_editor(MockRuleDraft::default(), None);
            Task::none()
        }
        MockMsg::RuleEditRequested(index) => {
            if let Some(draft) = state.sidebar.mock.rules.get(index).cloned() {
                let mock = &mut state.sidebar.mock;
                mock.open_editor(draft, Some(index));
            }
            Task::none()
        }
        MockMsg::RuleDeleteRequested(index) => {
            let mock = &mut state.sidebar.mock;
            if index < mock.rules.len() {
                mock.rules.remove(index);
                mock.changed_since_start |= mock.running_addr.is_some();
                match mock.editing {
                    Some(editing) if editing == index => mock.close_editor(),
                    Some(editing) if editing > index => mock.editing = Some(editing - 1),
                    _ => {}
                }
            }
            Task::none()
        }
        MockMsg::EditorPathChanged(path) => {
            state.sidebar.mock.draft.path = path;
            Task::none()
        }
        MockMsg::EditorMethodChanged(method) => {
            state.sidebar.mock.draft.method = method;
            Task::none()
        }
        MockMsg::EditorStatusChanged(status) => {
            state.sidebar.mock.draft.status = status;
            Task::none()
        }
        MockMsg::EditorContentTypeChanged(content_type) => {
            state.sidebar.mock.draft.content_type = content_type;
            Task::none()
        }
        MockMsg::EditorBodyEdited(action) => {
            state.sidebar.mock.body_editor.perform(action);
            Task::none()
        }
        MockMsg::EditorSaveRequested => {
            save_editor(state);
            Task::none()
        }
        MockMsg::EditorCancelRequested => {
            state.sidebar.mock.close_editor();
            Task::none()
        }
    }
}

/// Binds the server on an OS-chosen port and serves the current rules.
/// A no-op while a start is in flight or a server is already running —
/// restarting is Stop, then Start.
fn start(state: &mut AppState) -> Task<Message> {
    let mock = &state.sidebar.mock;
    if mock.starting || mock.running_addr.is_some() || mock.slot.is_running() {
        return Task::none();
    }
    let rules = match mock.engine_rules() {
        Ok(rules) => rules,
        Err(error) => {
            state.status_message = Some(format!("Mock rule: {error}"));
            return Task::none();
        }
    };
    let slot = mock.slot.clone();
    let generation = mock.slot.generation();
    state.sidebar.mock.starting = true;
    Task::perform(
        async move {
            match MockServer::bind("127.0.0.1:0").await {
                Ok((server, addr)) => {
                    let handle = server.with_rules(rules).spawn();
                    // A generation mismatch means a workspace switch reset
                    // the section while binding: `store` drops the handle,
                    // aborting this just-spawned server.
                    if slot.store(handle, generation) {
                        Ok(addr)
                    } else {
                        Err("the mock server start was superseded".to_owned())
                    }
                }
                Err(error) => Err(error.to_string()),
            }
        },
        move |result| {
            Message::Sidebar(SidebarMsg::Mock(MockMsg::Started { generation, result }))
        },
    )
}

/// Stops the running server. Resetting the slot drops the handle (which
/// aborts the serving task) and bumps its generation, so a start still
/// in flight cannot resurrect the server afterwards.
fn stop(state: &mut AppState) {
    let mock = &mut state.sidebar.mock;
    let was_running = mock.running_addr.take().is_some() || mock.starting;
    mock.slot.reset();
    mock.starting = false;
    mock.changed_since_start = false;
    if was_running {
        state.status_message = Some("Mock server stopped".to_owned());
    }
}

/// Lands a finished start. A stale generation — or a server that is no
/// longer starting, e.g. stopped meanwhile — changes nothing.
fn started(state: &mut AppState, generation: u64, result: Result<std::net::SocketAddr, String>) {
    let mock = &mut state.sidebar.mock;
    if generation != mock.slot.generation() {
        return;
    }
    mock.starting = false;
    mock.changed_since_start = false;
    match result {
        Ok(addr) => {
            mock.running_addr = Some(addr);
            state.status_message = Some(format!("Mock server running at http://{addr}"));
        }
        Err(error) => {
            mock.running_addr = None;
            state.status_message = Some(format!("Couldn't start the mock server: {error}"));
        }
    }
}

/// Validates the editor's draft and adds it, or replaces the rule being
/// edited. The body text comes from the editor widget, its owner while
/// the editor is open.
fn save_editor(state: &mut AppState) {
    let mock = &mut state.sidebar.mock;
    mock.sync_body_from_editor();
    if let Err(error) = mock.draft.to_rule() {
        state.status_message = Some(format!("Mock rule: {error}"));
        return;
    }
    let draft = mock.draft.clone();
    match mock.editing {
        Some(index) if index < mock.rules.len() => mock.rules[index] = draft,
        _ => mock.rules.push(draft),
    }
    let running = mock.running_addr.is_some();
    mock.changed_since_start |= running;
    mock.close_editor();
    if running {
        state.status_message =
            Some("Mock rule saved — restart the mock server to apply it".to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::SidebarMsg;
    use crate::test_support::TempDir;

    fn send(state: &mut AppState, msg: MockMsg) {
        let _ = crate::app::update::update(state, Message::Sidebar(SidebarMsg::Mock(msg)));
    }

    fn send_and_settle(state: &mut AppState, msg: MockMsg) {
        let task = crate::app::update::update(state, Message::Sidebar(SidebarMsg::Mock(msg)));
        crate::app::settle(state, task);
    }

    /// Adds one rule through the editor messages, as the UI drives them.
    fn add_rule(state: &mut AppState, method: &str, path: &str, status: &str, body: &str) {
        send(state, MockMsg::RuleAddRequested);
        send(state, MockMsg::EditorMethodChanged(method.to_owned()));
        send(state, MockMsg::EditorPathChanged(path.to_owned()));
        send(state, MockMsg::EditorStatusChanged(status.to_owned()));
        // The body editor only takes keystroke-level actions; append the
        // text as one edit per character would be slow, so replace its
        // content the way opening an editor does.
        state.sidebar.mock.body_editor =
            iced::widget::text_editor::Content::with_text(body);
        send(state, MockMsg::EditorSaveRequested);
    }

    #[test]
    fn saving_a_rule_validates_and_stores_the_draft() {
        let dir = TempDir::new("mock-save");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        add_rule(&mut state, "POST", "/users", "201", "created");
        assert_eq!(state.sidebar.mock.rules.len(), 1);
        let rule = state.sidebar.mock.rules[0].to_rule().unwrap();
        assert_eq!(rule.method.as_deref(), Some("POST"));
        assert_eq!(rule.response.status, 201);
        assert_eq!(rule.response.body, b"created");
        assert!(!state.sidebar.mock.editor_open, "saving closes the editor");

        // An invalid draft stays open for correction and stores nothing.
        add_rule(&mut state, "GET", "/bad", "nope", "x");
        assert_eq!(state.sidebar.mock.rules.len(), 1, "the bad rule was not added");
        assert!(state.sidebar.mock.editor_open);
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.contains("status"), "{status}");
        send(&mut state, MockMsg::EditorCancelRequested);
        assert!(!state.sidebar.mock.editor_open);
    }

    #[test]
    fn editing_and_deleting_rules_keeps_indexes_straight() {
        let dir = TempDir::new("mock-edit");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        add_rule(&mut state, "GET", "/a", "200", "a");
        add_rule(&mut state, "GET", "/b", "200", "b");

        send(&mut state, MockMsg::RuleEditRequested(1));
        assert_eq!(state.sidebar.mock.editing, Some(1));
        assert_eq!(state.sidebar.mock.draft.path, "/b");
        send(&mut state, MockMsg::EditorPathChanged("/b2".into()));
        send(&mut state, MockMsg::EditorSaveRequested);
        assert_eq!(state.sidebar.mock.rules[1].path, "/b2");

        // Deleting a rule before the edited one shifts the edit target.
        send(&mut state, MockMsg::RuleEditRequested(1));
        send(&mut state, MockMsg::RuleDeleteRequested(0));
        assert_eq!(state.sidebar.mock.editing, Some(0));
        assert_eq!(state.sidebar.mock.rules.len(), 1);

        // Deleting the rule under edit closes the editor.
        send(&mut state, MockMsg::RuleDeleteRequested(0));
        assert!(!state.sidebar.mock.editor_open);
        assert!(state.sidebar.mock.rules.is_empty());
    }

    #[test]
    fn start_binds_a_loopback_port_and_stop_releases_it() {
        let dir = TempDir::new("mock-lifecycle");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        add_rule(&mut state, "GET", "/hello", "200", "hi");

        send_and_settle(&mut state, MockMsg::StartRequested);
        let addr = state
            .sidebar
            .mock
            .running_addr
            .expect("the mock server is running");
        assert!(addr.ip().is_loopback());
        assert_ne!(addr.port(), 0, "the OS chose the port");
        assert_eq!(
            state.sidebar.mock.url().as_deref(),
            Some(format!("http://{addr}").as_str())
        );
        assert!(state.sidebar.mock.slot.is_running(), "the handle is stored");
        assert!(!state.sidebar.mock.starting);

        // A second start while running is a no-op: same address, no rebind.
        send_and_settle(&mut state, MockMsg::StartRequested);
        assert_eq!(state.sidebar.mock.running_addr, Some(addr));

        send_and_settle(&mut state, MockMsg::StopRequested);
        assert_eq!(state.sidebar.mock.running_addr, None);
        assert!(!state.sidebar.mock.slot.is_running());
        let status = state.status_message.clone().unwrap_or_default();
        assert!(status.contains("stopped"), "{status}");

        // Rules survive a stop; only the server stopped.
        assert_eq!(state.sidebar.mock.rules.len(), 1);
    }

    #[test]
    fn reset_stops_the_server_and_clears_the_rules() {
        let dir = TempDir::new("mock-reset");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        add_rule(&mut state, "GET", "/hello", "200", "hi");
        send_and_settle(&mut state, MockMsg::StartRequested);
        assert!(state.sidebar.mock.running_addr.is_some());

        // The workspace-switch reset (`workspaces::apply` calls this).
        state.sidebar.mock.reset();
        assert_eq!(state.sidebar.mock.running_addr, None);
        assert!(!state.sidebar.mock.slot.is_running());
        assert!(state.sidebar.mock.rules.is_empty());
        assert!(!state.sidebar.mock.starting);
    }
}
