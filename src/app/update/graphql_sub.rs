use iced::Task;

use nyawit_http::graphql_ws::{GqlEvent, GqlSubscriptionSpec, subscription_operation, ws_url};

use crate::app::AppState;
use crate::domain::request::BodyType;
use crate::message::{GqlSubMsg, Message};
use crate::state::tabs::{GqlFeedKind, GqlSubStatus, RequestTabState};

/// Handles a tab's GraphQL subscription messages. Start resolves the
/// URL, query, variables and headers against the scoped environment and
/// captures them in the tab; the per-tab subscription (see
/// `app::subscription`) does the dialling, reconnecting included.
pub(super) fn handle(state: &mut AppState, msg: GqlSubMsg) -> Task<Message> {
    match msg {
        GqlSubMsg::Start => start(state),
        GqlSubMsg::Stop => {
            let tab = state.tabs.active_tab_mut();
            if tab.gql_sub.active {
                stop(tab);
                tab.gql_sub.status = GqlSubStatus::Idle;
                tab.gql_sub
                    .feed
                    .push(GqlFeedKind::Info, "Subscription stopped.");
            }
        }
        GqlSubMsg::ClearFeed => {
            let tab = state.tabs.active_tab_mut();
            tab.gql_sub.feed.clear();
            tab.gql_sub.received = 0;
        }
        GqlSubMsg::ProtocolChanged(protocol) => {
            let tab = state.tabs.active_tab_mut();
            if !tab.gql_sub.active {
                tab.gql_sub.protocol = protocol;
            }
        }
        GqlSubMsg::Event {
            tab_id,
            generation,
            event,
        } => {
            if let Some(tab) = state
                .tabs
                .get_mut(&tab_id)
                .filter(|t| t.gql_sub.generation == generation && t.gql_sub.active)
            {
                apply_event(tab, event);
            }
        }
    }
    Task::none()
}

fn start(state: &mut AppState) {
    let collection_id = state
        .tabs
        .active_tab()
        .saved_as
        .as_ref()
        .map(|(id, _)| id.clone());
    let env = state.scoped_env_for(collection_id.as_deref());
    let env = env.as_ref();
    let tls_options = state.tls_options.clone();
    let cookie_jar = state.cookie_jar.clone();
    let tab = state.tabs.active_tab_mut();
    if tab.gql_sub.active || tab.body_type != BodyType::GraphQL {
        return;
    }
    let fail = |tab: &mut RequestTabState, reason: String| {
        tab.gql_sub.status = GqlSubStatus::Error(reason.clone());
        tab.gql_sub.feed.push(GqlFeedKind::Error, &reason);
    };

    let query = nyawit_core::template::substitute(&tab.body_text(), env);
    let Some(operation_name) = subscription_operation(&query) else {
        fail(
            tab,
            "This document has no subscription operation. Write one \
             (e.g. `subscription { … }`), or use Send for a query/mutation."
                .to_owned(),
        );
        return;
    };
    let variables_text = nyawit_core::template::substitute(&tab.graphql_variables_text(), env);
    let variables = if variables_text.trim().is_empty() {
        None
    } else {
        match serde_json::from_str::<serde_json::Value>(&variables_text) {
            Ok(value) if value.is_object() => Some(value),
            Ok(_) => {
                fail(
                    tab,
                    "GraphQL variables must be a JSON object, e.g. {\"id\": 1}".to_owned(),
                );
                return;
            }
            Err(error) => {
                fail(
                    tab,
                    format!("GraphQL variables are not valid JSON: {error}"),
                );
                return;
            }
        }
    };
    // Same resolution as a WebSocket tab: enabled headers, Auth-tab
    // credentials synthesized, invalid headers named. The old path
    // took header rows only, so Bearer auth and cookies silently
    // never reached a subscription.
    let (resolved_url, mut headers) = match super::request::resolve_stream_url_and_headers(tab, env)
    {
        Ok(pair) => pair,
        Err(reason) => {
            fail(tab, reason);
            return;
        }
    };
    let url = ws_url(&resolved_url);
    if !(url.starts_with("ws://") || url.starts_with("wss://")) {
        fail(
            tab,
            format!("Cannot subscribe over `{url}`: the URL must be http(s):// or ws(s)://."),
        );
        return;
    }
    let network = super::request::capture_stream_network(
        &tls_options,
        &cookie_jar,
        tab.network.proxy.clone(),
        &url,
        &mut headers,
    );

    tab.gql_sub.spec = Some(GqlSubscriptionSpec {
        url,
        headers,
        protocol: tab.gql_sub.protocol,
        query,
        variables,
        operation_name,
        network,
    });
    tab.gql_sub.generation += 1;
    tab.gql_sub.cancel = Some(tokio_util::sync::CancellationToken::new());
    tab.gql_sub.active = true;
    tab.gql_sub.received = 0;
    tab.gql_sub.status = GqlSubStatus::Connecting;
    tab.gql_sub.feed.push(
        GqlFeedKind::Info,
        &format!("Connecting ({})…", tab.gql_sub.protocol.subprotocol()),
    );
}

fn apply_event(tab: &mut RequestTabState, event: GqlEvent) {
    match event {
        GqlEvent::Connected => {
            tab.gql_sub.status = GqlSubStatus::Connected;
            tab.gql_sub
                .feed
                .push(GqlFeedKind::Info, "Connected — subscribed.");
        }
        GqlEvent::Next(payload) => {
            tab.gql_sub.received += 1;
            let pretty =
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
            tab.gql_sub.feed.push(GqlFeedKind::Next, &pretty);
        }
        GqlEvent::OperationError(payload) => {
            let pretty =
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
            tab.gql_sub.feed.push(GqlFeedKind::Error, &pretty);
        }
        GqlEvent::Complete => {
            tab.gql_sub.status = GqlSubStatus::Completed;
            tab.gql_sub
                .feed
                .push(GqlFeedKind::Info, "Subscription completed by the server.");
        }
        GqlEvent::Reconnecting {
            attempt,
            delay,
            reason,
        } => {
            tab.gql_sub.status = GqlSubStatus::Reconnecting { attempt };
            tab.gql_sub.feed.push(
                GqlFeedKind::Info,
                &format!(
                    "Connection dropped ({reason}). Reconnecting in {}s (attempt {attempt})…",
                    delay.as_secs()
                ),
            );
        }
        GqlEvent::Closed { reason } => {
            let was_completed = tab.gql_sub.status == GqlSubStatus::Completed;
            stop(tab);
            match reason {
                Some(reason) => {
                    tab.gql_sub.status = GqlSubStatus::Error(reason.clone());
                    tab.gql_sub.feed.push(GqlFeedKind::Error, &reason);
                }
                None if !was_completed => {
                    tab.gql_sub.status = GqlSubStatus::Idle;
                }
                None => {}
            }
        }
    }
}

/// Ends the run locally: flags down and the cancel token fired, so the
/// engine sends its stop message at once. The subscription leaving the
/// batch next frame is the backstop.
fn stop(tab: &mut RequestTabState) {
    tab.gql_sub.active = false;
    if let Some(cancel) = tab.gql_sub.cancel.take() {
        cancel.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn send(state: &mut AppState, msg: GqlSubMsg) {
        let _ = crate::app::update::update(state, Message::GraphQLSub(msg));
    }

    fn graphql_tab(state: &mut AppState, url: &str, query: &str, variables: &str) {
        let tab = state.tabs.active_tab_mut();
        tab.set_url(url.to_owned());
        tab.body_type = BodyType::GraphQL;
        let _ = tab.replace_body_text(query.to_owned());
        tab.graphql_variables_editor = crate::state::tabs::make_nyawit_editor(variables, "json");
    }

    #[test]
    fn start_captures_resolved_spec_and_activates() {
        let dir = TempDir::new("gql-sub");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state.environments = vec![crate::domain::environment::AppEnvironment {
            id: "e".into(),
            name: "e".into(),
            variables: [
                ("host".to_owned(), "api.example".to_owned()),
                ("room".to_owned(), "42".to_owned()),
            ]
            .into(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        }];
        graphql_tab(
            &mut state,
            "https://{{host}}/graphql",
            "subscription OnMsg($room: ID!) { message(room: $room) { text } }",
            r#"{"room": "{{room}}"}"#,
        );
        send(&mut state, GqlSubMsg::Start);
        let sub = &state.tabs.active_tab().gql_sub;
        assert!(sub.active);
        assert_eq!(sub.status, GqlSubStatus::Connecting);
        let spec = sub.spec.as_ref().unwrap();
        assert_eq!(spec.url, "wss://api.example/graphql");
        assert_eq!(spec.operation_name.as_deref(), Some("OnMsg"));
        assert_eq!(spec.variables.as_ref().unwrap()["room"], "42");
    }

    #[test]
    fn a_query_document_is_refused_with_a_feed_error() {
        let dir = TempDir::new("gql-sub");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        graphql_tab(&mut state, "https://x.test/graphql", "query { me }", "");
        send(&mut state, GqlSubMsg::Start);
        let sub = &state.tabs.active_tab().gql_sub;
        assert!(!sub.active && sub.spec.is_none());
        assert!(matches!(sub.status, GqlSubStatus::Error(_)));
        assert_eq!(sub.feed.len(), 1);
    }

    #[test]
    fn invalid_variables_are_refused() {
        let dir = TempDir::new("gql-sub");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        graphql_tab(
            &mut state,
            "https://x.test/graphql",
            "subscription { tick }",
            "[1,2]",
        );
        send(&mut state, GqlSubMsg::Start);
        assert!(!state.tabs.active_tab().gql_sub.active);
    }

    #[test]
    fn events_land_only_on_their_generation_and_stop_cancels() {
        let dir = TempDir::new("gql-sub");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        graphql_tab(
            &mut state,
            "https://x.test/graphql",
            "subscription { tick }",
            "",
        );
        send(&mut state, GqlSubMsg::Start);
        let tab_id = state.tabs.active_tab().id.clone();
        let generation = state.tabs.active_tab().gql_sub.generation;
        // A stale generation's payload is dropped.
        send(
            &mut state,
            GqlSubMsg::Event {
                tab_id: tab_id.clone(),
                generation: generation + 1,
                event: GqlEvent::Next(serde_json::json!({"data": {"tick": 0}})),
            },
        );
        assert_eq!(state.tabs.active_tab().gql_sub.received, 0);
        send(
            &mut state,
            GqlSubMsg::Event {
                tab_id: tab_id.clone(),
                generation,
                event: GqlEvent::Connected,
            },
        );
        send(
            &mut state,
            GqlSubMsg::Event {
                tab_id,
                generation,
                event: GqlEvent::Next(serde_json::json!({"data": {"tick": 1}})),
            },
        );
        let sub = &state.tabs.active_tab().gql_sub;
        assert_eq!(sub.status, GqlSubStatus::Connected);
        assert_eq!(sub.received, 1);
        let cancel = sub.cancel.clone().unwrap();
        send(&mut state, GqlSubMsg::Stop);
        let sub = &state.tabs.active_tab().gql_sub;
        assert!(!sub.active && cancel.is_cancelled());
        assert_eq!(sub.status, GqlSubStatus::Idle);
    }

    #[test]
    fn reconnecting_and_closed_update_the_status() {
        let dir = TempDir::new("gql-sub");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        graphql_tab(
            &mut state,
            "https://x.test/graphql",
            "subscription { tick }",
            "",
        );
        send(&mut state, GqlSubMsg::Start);
        let tab_id = state.tabs.active_tab().id.clone();
        let generation = state.tabs.active_tab().gql_sub.generation;
        send(
            &mut state,
            GqlSubMsg::Event {
                tab_id: tab_id.clone(),
                generation,
                event: GqlEvent::Reconnecting {
                    attempt: 2,
                    delay: std::time::Duration::from_secs(2),
                    reason: "reset".into(),
                },
            },
        );
        assert_eq!(
            state.tabs.active_tab().gql_sub.status,
            GqlSubStatus::Reconnecting { attempt: 2 }
        );
        send(
            &mut state,
            GqlSubMsg::Event {
                tab_id,
                generation,
                event: GqlEvent::Closed {
                    reason: Some("gave up".into()),
                },
            },
        );
        let sub = &state.tabs.active_tab().gql_sub;
        assert!(!sub.active);
        assert_eq!(sub.status, GqlSubStatus::Error("gave up".into()));
    }
}
