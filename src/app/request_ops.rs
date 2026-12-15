use std::time::Duration;

use iced::Task;
use nyawit_core::domain::environment::{AppEnvironment, global_environment, merged_variables};
use nyawit_core::domain::model::{Auth, Request};
use nyawit_core::run::{Runner, SendOptions};
use nyawit_core::script::prepare;
use nyawit_core::store::{Change, WorkspaceStore};
use nyawit_core::template::unresolved_tokens;

use crate::{
    domain::collection::SavedRequest,
    jobs::JobKind,
    message::{AppMsg, FormatTarget, Message},
    services::http::{HttpResult, ReqwestTransport},
    services::format,
    state::tabs::RequestTabState,
};


use super::scripting::{self, Engine};
use super::AppState;

pub(crate) fn format_body(
    tab: &mut RequestTabState,
    text: String,
    target: FormatTarget,
) -> Task<Message> {
    let use_tabs = tab.body_indent_tabs;
    let tab_id = tab.id.clone();
    let (generation, cancel) = tab.jobs.start(JobKind::Format);
    Task::perform(
        async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => AppMsg::Noop,
                out = tokio::task::spawn_blocking(move || format::pretty_json(&text, use_tabs).filter(|pretty| *pretty != text)) => {
                    match out {
                        Ok(Some(text)) => AppMsg::Formatted { generation, tab_id, target, text },
                        _ => AppMsg::Noop,
                    }
                }
            }
        },
        Message::App,
    )
}

/// Ends the active tab's send before anything went out, with `error` as its
/// outcome. A send still out from before is dropped: its late response
/// would otherwise land over this one.
fn fail_before_sending(state: &mut AppState, error: String) {
    let tab = state.tabs.active_tab_mut();
    tab.jobs.cancel(JobKind::Request);
    tab.is_loading = false;
    tab.response = Some(crate::domain::response::HttpResponse {
        error: Some(error),
        ..Default::default()
    });
}

/// A status-line warning for the `{{variables}}` in what `model` sends
/// that `env` does not define — the same texts resolution expands
/// (enabled rows only, the active auth scheme, the body as sent), so the
/// warning names what would really go out literally. Dynamic tokens are
/// defined by definition. The send still goes out; this only says so.
fn unresolved_variables_warning(model: &Request, env: Option<&AppEnvironment>) -> Option<String> {
    let mut texts: Vec<&str> = vec![model.url.as_str(), model.body.text.as_str()];
    texts.push(model.body.graphql_variables.as_str());
    texts.extend(
        model.params.iter().filter(|p| p.enabled).flat_map(|p| [p.key.as_str(), p.value.as_str()]),
    );
    texts.extend(
        model.headers.iter().filter(|h| h.enabled).flat_map(|h| [h.key.as_str(), h.value.as_str()]),
    );
    texts.extend(
        model.body.form.iter().filter(|f| f.enabled).flat_map(|f| [f.key.as_str(), f.value.as_str()]),
    );
    let auth_texts: Vec<&str> = match model.auth.effective() {
        Auth::None => Vec::new(),
        Auth::Basic { user, pass } => vec![user, pass],
        Auth::Bearer { token } => vec![token],
        Auth::ApiKey { name, value, .. } => vec![name, value],
        Auth::Cookie { cookies } => vec![cookies],
        Auth::Jwt { secret, subject } => vec![secret, subject],
        Auth::OAuth2 { access_token } => vec![access_token],
    };
    texts.extend(auth_texts);
    let unresolved = unresolved_tokens(&texts, env);
    if unresolved.is_empty() {
        return None;
    }
    let names: Vec<String> = unresolved.iter().map(|name| format!("{{{{{name}}}}}")).collect();
    Some(format!("Unresolved variables ({}); sending anyway", names.join(", ")))
}

/// Sends the active tab the way [`Runner::run`] does, split where the app
/// has to touch its state: the pre-request scripts run here, the send runs
/// as a task, and the test scripts run when its result arrives.
pub(crate) fn send_request(state: &mut AppState) -> Task<Message> {
    // Phase two of a PAC lookup (see the phase-one branch below): the fetch
    // finished on a background task and re-issued this send. Consume its
    // outcome now, on the UI thread, where the status line and the client
    // choice live. A stale generation means the send was aborted while PAC
    // was resolving, so this re-issued send drops instead of firing.
    let pac_pending = crate::services::pac::take_pending(&state.tabs.active_tab().id);
    if let Some(pending) = &pac_pending
        && !state.tabs.active_tab().jobs.is_current(JobKind::Request, pending.generation)
    {
        return Task::none();
    }
    let global_script = state.global_pre_request_editor.text();
    let mut model = state.tabs.active_tab().to_request();
    let env = state.environments.iter_mut().find(|e| e.is_active);
    let env_id = env.as_ref().map(|e| e.id.clone());
    let scripts = prepare(&Engine, &global_script, &mut model, env);
    scripting::save_env_changes(state, env_id.as_deref(), &scripts);
    let tab = state.tabs.active_tab_mut();
    tab.set_script_logs(scripts.logs);
    tab.script_error.clone_from(&scripts.error);
    tab.test_results.clear();
    if let Some(error) = scripts.error {
        fail_before_sending(state, error);
        return Task::none();
    }
    let active_env = state.active_env().cloned();
    // Resolution layers, lowest first: the global scope, this request's
    // collection variables, then the active environment as the pre-request
    // scripts left it. The scripts themselves ran against the active
    // environment alone above, so what they wrote is still saved there;
    // the merged view is only what gets resolved and sent.
    let global_env = global_environment(&state.environments).cloned();
    let collection_variables = state
        .collections
        .iter()
        .find(|c| c.id == model.collection_id.as_str())
        .map(|c| c.variables.clone())
        .unwrap_or_default();
    let scoped_env =
        merged_variables(&collection_variables, global_env.as_ref(), active_env.as_ref());
    if let Some(warning) = unresolved_variables_warning(&model, scoped_env.as_ref()) {
        state.status_message = Some(warning);
    }
    let client = match state.http() {
        Ok(client) => client.clone(),
        Err(e) => {
            fail_before_sending(state, format!("Couldn't set up the HTTP client: {e}"));
            return Task::none();
        }
    };

    // PAC, phase one: with a PAC URL configured and no outcome yet, fetch
    // and evaluate it on a task, park the outcome (see `services::pac`), and
    // re-issue this send; the entry above then consumes it and falls
    // through to the real send below. The pre-request scripts therefore run
    // twice for a PAC send — their log replaces the first run's and their
    // environment writes are the same values again, so nothing observable
    // doubles. The fetch is cancellable like the send it precedes: an abort
    // lands as `Noop` and parks nothing.
    let pac_outcome = pac_pending.map(|pending| pending.outcome);
    if pac_outcome.is_none()
        && let Some(pac_url) = state.pac_url.clone()
    {
        let resolved_url = model.resolve(scoped_env.as_ref()).full_url();
        let tab = state.tabs.active_tab_mut();
        tab.is_loading = true;
        tab.response = None;
        let (generation, cancel) = tab.jobs.start(JobKind::Request);
        let tab_id = tab.id.clone();
        let fetch_client = client.clone();
        return Task::perform(
            async move {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Message::App(AppMsg::Noop),
                    outcome = crate::services::pac::resolve_pac(&fetch_client, &pac_url, &resolved_url) => {
                        crate::services::pac::store_pending(crate::services::pac::PendingPac { tab_id, generation, outcome });
                        Message::Request(crate::message::RequestMsg::Send)
                    }
                }
            },
            |message| message,
        );
    }
    // Phase two's verdict: a PAC failure never blocks the send — it warns
    // here and the request goes out on the normal client, exactly as if PAC
    // had said DIRECT. A PROXY verdict gets a client built for this send
    // alone (same TLS options, PAC proxy instead of the environment ones).
    if let Some(Err(error)) = &pac_outcome {
        state.status_message = Some(format!("PAC check failed ({error}); sending directly"));
    }
    let client = match &pac_outcome {
        Some(Ok(crate::services::pac::PacDecision::Proxy { host_port })) => {
            match crate::services::pac::build_pac_client(&state.tls_options, host_port) {
                Ok(pac_client) => pac_client,
                Err(error) => {
                    state.status_message =
                        Some(format!("Couldn't build the PAC proxy client ({error}); sending directly"));
                    client
                }
            }
        }
        _ => client,
    };

    let tab = state.tabs.active_tab_mut();
    tab.is_loading = true;
    tab.response = None;
    let (generation, cancel) = tab.jobs.start(JobKind::Request);

    let tab_id = tab.id.clone();
    // A per-request timeout the user typed wins over the app-wide default;
    // zero never reaches here (the field treats it as unset).
    let timeout = model
        .timeout_ms
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis)
        .unwrap_or_else(|| state.request_timeout());
    let runner = Runner::new(ReqwestTransport::new(client), send_options(timeout));

    Task::perform(
        async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                execution = runner.execute(model.resolve(scoped_env.as_ref())) => {
                    Some(HttpResult { tab_id, env_id, request: model, response: execution.into() })
                }
            }
        },
        move |outcome| match outcome {
            Some(result) => Message::App(AppMsg::HttpResponse { generation, result: Box::new(result) }),
            None => Message::App(AppMsg::Noop),
        },
    )
}

fn send_options(timeout: Duration) -> SendOptions {
    SendOptions { timeout, ..SendOptions::default() }
}

/// Where a saved request lives.
pub(crate) struct Placement {
    pub collection_id: String,
    pub group_id: Option<String>,
    pub sort_order: i64,
}

impl Placement {
    /// After the last request directly in `group_id`, or in the collection's
    /// root without one.
    pub(crate) fn last_in(state: &AppState, collection_id: String, group_id: Option<String>) -> Self {
        let parent = group_id.as_deref().unwrap_or(&collection_id);
        let sort_order = state
            .requests
            .get(&collection_id)
            .map_or(0, |reqs| crate::app::tree::next_request_order(reqs, parent, group_id.is_none()));
        Self {
            collection_id,
            group_id,
            sort_order,
        }
    }
}

/// The request tab `tab_id` is saved as and where it lives, while that
/// place still exists. A request missing from a live collection goes back
/// to its root.
pub(crate) fn current_placement(state: &AppState, tab_id: &str) -> Option<(String, Placement)> {
    let (collection_id, request_id) = state.tabs.tabs.iter().find(|t| t.id == tab_id)?.saved_as.clone()?;
    if !state.collections.iter().any(|c| c.id == collection_id) {
        return None;
    }
    let existing = state.requests.get(&collection_id).and_then(|reqs| reqs.iter().find(|r| r.id == request_id));
    let placement = match existing {
        Some(r) if r.group_id.as_ref().is_some_and(|g| !state.groups.iter().any(|x| &x.id == g)) => return None,
        Some(r) => Placement {
            collection_id,
            group_id: r.group_id.clone(),
            sort_order: r.sort_order,
        },
        None => Placement::last_in(state, collection_id, None),
    };
    Some((request_id, placement))
}

/// Writes tab `tab_id` as request `request_id` at `placement`, binds the
/// tab to it and reveals it in the tree.
pub(crate) fn save_request(state: &mut AppState, tab_id: &str, request_id: String, placement: Placement) -> Task<Message> {
    let Some(tab) = state.tabs.get_mut(tab_id) else {
        return Task::none();
    };
    let mut model = tab.to_request();
    model.id = request_id.clone().into();
    model.collection_id = placement.collection_id.clone().into();
    model.group_id = placement.group_id.clone().map(Into::into);
    model.sort_order = placement.sort_order;
    let req = SavedRequest::from(model);
    tab.saved_as = Some((placement.collection_id.clone(), request_id.clone()));
    tab.last_edit = None;
    // Saved once the write is queued; one that fails marks the tab unsaved
    // again (`AppMsg::RequestSaveFailed`).
    match &state.store {
        Some(store) if store.writable() => {
            tab.modified = false;
            state.status_message = Some("Saved!".to_owned());
            let (tab_id, request) = (tab_id.to_owned(), Box::new(req.clone()));
            store.write_with(
                move |store| store.apply(&[Change::PutRequest(request)]),
                move |error| Message::App(AppMsg::RequestSaveFailed { tab_id, error }),
            );
        }
        Some(_) => state.status_message = Some("Couldn't save the request: this window is read-only".to_owned()),
        None => state.status_message = Some("Couldn't save the request: the database isn't open".to_owned()),
    }
    let bucket = state.requests.entry(placement.collection_id.clone()).or_default();
    match bucket.iter_mut().find(|r| r.id == request_id) {
        Some(existing) => *existing = req,
        None => bucket.push(req),
    }
    reveal(state, &placement);
    Task::none()
}

fn reveal(state: &mut AppState, placement: &Placement) {
    let Some(mut current) = placement.group_id.clone() else {
        state.sidebar.expanded.insert(placement.collection_id.clone());
        return;
    };
    for _ in 0..=state.groups.len() {
        state.sidebar.expanded.insert(current.clone());
        let Some(g) = state.groups.iter().find(|g| g.id == current) else {
            break;
        };
        if g.parent_is_collection {
            state.sidebar.expanded.insert(g.parent_id.clone());
            break;
        }
        current = g.parent_id.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::environment::AppEnvironment;
    use crate::domain::request::{BodyType, HttpMethod, KeyValue};
    use crate::state::tabs::make_code_editor;
    use crate::test_support::{TempDir, serve_once};

    #[test]
    fn scripts_shape_the_request_that_is_sent_and_test_what_was_sent() {
        let dir = TempDir::new("send-with-scripts");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.environments = vec![AppEnvironment {
            id: "env".into(),
            name: "env".into(),
            variables: [("token".to_owned(), "old".to_owned())].into(),
            is_active: true,
        }];
        let (url, server) = serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        let tab = state.tabs.active_tab_mut();
        tab.url = url;
        tab.method = HttpMethod::Post;
        tab.body_type = BodyType::Text;
        tab.reset_body_editor("typed");
        tab.headers = vec![KeyValue {
            id: "h".into(),
            key: "X-Token".into(),
            value: "{{token}}".into(),
            enabled: true,
        }];
        tab.pre_request_editor = make_code_editor("set_env(\"token\", \"new\")\nset_body(\"sent\")", "txt");
        tab.test_editor = make_code_editor("test(\"saw the sent body\", body() == \"sent\")", "txt");

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        let tab = state.tabs.active_tab();
        assert_eq!(tab.response.as_ref().and_then(|r| r.error.clone()), None);
        let wire = server.join().unwrap();
        assert!(wire.to_ascii_lowercase().contains("x-token: new"), "set_env then {{{{token}}}}: {wire}");
        assert!(wire.ends_with("\r\n\r\nsent"), "set_body is what goes out: {wire}");
        assert_eq!(tab.script_error, None);
        let results: Vec<_> = tab.test_results.iter().map(|t| (t.name.as_str(), t.passed)).collect();
        assert_eq!(results, [("saw the sent body", true)], "body() in a test is the body sent");
    }

    #[test]
    fn a_failed_pre_request_script_shows_this_sends_logs_not_the_last_ones() {
        use nyawit_core::script::{ScriptLog, ScriptSource};
        let dir = TempDir::new("send-script-fails");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.global_pre_request_editor = iced::widget::text_editor::Content::with_text("print(\"this send\")");
        let tab = state.tabs.active_tab_mut();
        tab.url = "http://127.0.0.1:9".into();
        tab.pre_request_editor = make_code_editor("set_env(", "txt");
        tab.set_script_logs(vec![ScriptLog { source: ScriptSource::Test, text: "last send".into() }]);
        tab.test_results = vec![crate::state::tabs::TestResult { name: "old".into(), passed: true }];

        let _ = send_request(&mut state);

        let tab = state.tabs.active_tab();
        assert_eq!(tab.script_logs, [ScriptLog { source: ScriptSource::GlobalPreRequest, text: "this send".into() }]);
        assert_eq!(tab.console_editor.text(), "[global pre] this send");
        assert!(tab.test_results.is_empty());
        assert!(tab.script_error.as_deref().is_some_and(|e| e.starts_with("Pre-request script error")));
    }

    #[test]
    fn a_pac_direct_decision_fetches_the_script_then_sends_normally() {
        let dir = TempDir::new("pac-direct");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let script = "function FindProxyForURL(url, host) { return \"DIRECT\"; }";
        let pac_response =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{script}", script.len());
        let (pac_url, pac_server) = serve_once(pac_response.into_bytes());
        let (target_url, server) =
            serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        state.pac_url = Some(format!("{pac_url}/proxy.pac"));
        state.tabs.active_tab_mut().url = format!("{target_url}/thing");

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        assert!(pac_server.join().unwrap().starts_with("GET /proxy.pac"), "the PAC script was fetched first");
        let wire = server.join().unwrap();
        assert!(wire.starts_with("GET /thing"), "DIRECT then sends origin-form: {wire}");
        assert_eq!(state.tabs.active_tab().response.as_ref().and_then(|r| r.error.clone()), None);
    }

    #[test]
    fn a_failed_pac_fetch_warns_and_still_sends_directly() {
        let dir = TempDir::new("pac-fetch-fails");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let (target_url, server) =
            serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        state.pac_url = Some("http://127.0.0.1:9/proxy.pac".into());
        state.tabs.active_tab_mut().url = format!("{target_url}/thing");

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        let wire = server.join().unwrap();
        assert!(wire.starts_with("GET /thing"), "the send went out anyway: {wire}");
        assert_eq!(state.tabs.active_tab().response.as_ref().and_then(|r| r.error.clone()), None);
        assert!(
            state.status_message.as_deref().is_some_and(|m| m.contains("PAC check failed")),
            "the status line says why PAC was skipped: {:?}",
            state.status_message
        );
    }

    #[test]
    fn a_send_resolves_collection_and_global_variables_and_warns_on_the_rest() {
        use std::collections::BTreeMap;

        use crate::domain::collection::Collection;

        let dir = TempDir::new("send-scoped-vars");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let (url, server) =
            serve_once(&b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"[..]);
        // The tab's request names no collection on the wire (`to_request`
        // leaves it empty until saved), so the collection it resolves
        // against is the one with that id here.
        state.collections = vec![Collection {
            id: String::new(),
            name: "c".into(),
            created_at: 0,
            source: None,
            variables: BTreeMap::from([("base_url".to_owned(), url)]),
        }];
        state.environments = vec![
            AppEnvironment {
                id: "global".into(),
                name: "Global".into(),
                variables: [("token".to_owned(), "from-global".to_owned())].into(),
                is_active: false,
            },
            AppEnvironment {
                id: "env".into(),
                name: "env".into(),
                variables: std::collections::HashMap::new(),
                is_active: true,
            },
        ];
        let tab = state.tabs.active_tab_mut();
        tab.url = "{{base_url}}/thing".into();
        tab.headers = vec![
            KeyValue { id: "h1".into(), key: "X-Token".into(), value: "{{token}}".into(), enabled: true },
            KeyValue { id: "h2".into(), key: "X-Missing".into(), value: "{{missing}}".into(), enabled: true },
        ];

        let task = send_request(&mut state);
        crate::app::settle(&mut state, task);

        let wire = server.join().unwrap();
        assert!(wire.starts_with("GET /thing"), "the collection variable carried the URL: {wire}");
        assert!(wire.to_ascii_lowercase().contains("x-token: from-global"), "the global scope filled the token: {wire}");
        assert!(wire.to_ascii_lowercase().contains("x-missing: {{missing}}"), "unresolved stays literal: {wire}");
        assert_eq!(state.tabs.active_tab().response.as_ref().and_then(|r| r.error.clone()), None);
        assert!(
            state.status_message.as_deref().is_some_and(|m| m.contains("Unresolved variables ({{missing}}); sending anyway")),
            "one warning, still sent: {:?}",
            state.status_message
        );
    }

    #[test]
    fn revealing_a_request_in_a_folder_cycle_ends() {
        use crate::domain::group::Group;
        let dir = TempDir::new("reveal-cycle");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let group = |id: &str, parent: &str| Group {
            id: id.into(),
            parent_id: parent.into(),
            parent_is_collection: false,
            name: id.into(),
            sort_order: 0,
        };
        state.groups = vec![group("a", "b"), group("b", "a")];
        let placement = Placement { collection_id: "c".into(), group_id: Some("a".into()), sort_order: 0 };

        reveal(&mut state, &placement);

        assert!(state.sidebar.expanded.contains("a") && state.sidebar.expanded.contains("b"));
    }
}
