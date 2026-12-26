use iced::Task;

use crate::app::AppState;
use crate::message::{Message, SseMsg};
use crate::state::tabs::RequestTabState;

/// Handles a tab's SSE messages. Mirrors the WebSocket split: Connect
/// resolves the URL and headers against the active environment and leaves
/// the dialling to the per-tab subscription.
pub(super) fn handle(state: &mut AppState, msg: SseMsg) -> Task<Message> {
    match msg {
        SseMsg::Connect => {
            // Building the client here (rather than in the subscription)
            // surfaces a TLS setup failure as a stream error at once
            // instead of leaving the tab "connecting" forever.
            if let Err(error) = state.http() {
                let tab = state.tabs.active_tab_mut();
                tab.sse.error = Some(error);
                return Task::none();
            }
            let collection_id = state
                .tabs
                .active_tab()
                .saved_as
                .as_ref()
                .map(|(id, _)| id.clone());
            let env = state.scoped_env_for(collection_id.as_deref());
            let tab = state.tabs.active_tab_mut();
            if !tab.is_sse() || tab.sse.connecting || tab.sse.connected {
                return Task::none();
            }
            // Resolve URL, enabled headers, and synthesized Auth headers
            // (Bearer, Basic, ApiKey, Cookie, JWT, OAuth2, AWS SigV4, OAuth1,
            // NTLM Type 1) using the same helper WebSocket Connect uses.
            let (url, headers) =
                match super::request::resolve_stream_url_and_headers(tab, env.as_ref()) {
                    Ok(pair) => pair,
                    Err(error) => {
                        tab.sse.error = Some(error);
                        return Task::none();
                    }
                };
            tab.sse.url = url;
            tab.sse.headers = headers;
            // Non-GET streams: the tab's method and raw/GraphQL body
            // ride the dial (and every reconnect resends them).
            tab.sse.method = tab.method.as_str().to_owned();
            let sends_body = !matches!(tab.sse.method.as_str(), "GET" | "HEAD");
            if sends_body
                && matches!(
                    tab.body_type,
                    crate::domain::request::BodyType::Raw(_)
                        | crate::domain::request::BodyType::GraphQL
                )
            {
                let text = nyawit_core::template::substitute(&tab.body_text(), env.as_ref());
                tab.sse.content_type = Some(
                    if tab.body_type == crate::domain::request::BodyType::GraphQL {
                        "application/json".to_owned()
                    } else {
                        "text/plain".to_owned()
                    },
                );
                tab.sse.body = Some(text.into_bytes());
            } else {
                tab.sse.body = None;
                tab.sse.content_type = None;
            }
            tab.sse.generation += 1;
            tab.sse.cancel = Some(tokio_util::sync::CancellationToken::new());
            tab.sse.connecting = true;
            tab.sse.connected = false;
            tab.sse.error = None;
            tab.sse.notice = None;
            tab.sse.reconnect_count = 0;
            tab.sse.connected_at = None;
            tab.sse.bytes_received = 0;
            tab.sse.last_event_at = None;
            tab.sse.events.clear();
        }
        SseMsg::Disconnect => {
            let tab = state.tabs.active_tab_mut();
            disconnect(tab);
        }
        SseMsg::Clear => {
            let tab = state.tabs.active_tab_mut();
            tab.sse.events.clear();
            tab.sse.bytes_received = 0;
            tab.sse.last_event_at = None;
        }
        SseMsg::TabSelected(sse_tab) => {
            let tab = state.tabs.active_tab_mut();
            tab.sse.active_tab = sse_tab;
        }
        SseMsg::Connected { tab_id, generation } => {
            if let Some(tab) = live_tab(state, &tab_id, generation) {
                tab.sse.connecting = false;
                tab.sse.connected = true;
                tab.sse.notice = None;
                tab.sse.connected_at = Some(std::time::Instant::now());
            }
        }
        SseMsg::Reconnecting {
            tab_id,
            generation,
            attempt,
            delay_ms,
            reason,
        } => {
            if let Some(tab) = live_tab(state, &tab_id, generation) {
                tab.sse.connected = false;
                tab.sse.connecting = true;
                tab.sse.reconnect_count = tab.sse.reconnect_count.saturating_add(1);
                tab.sse.notice = Some(format!(
                    "Reconnecting (attempt {attempt} in {:.1}s): {reason}",
                    (delay_ms as f64 / 1000.0).max(0.1)
                ));
            }
        }
        SseMsg::EventReceived {
            tab_id,
            generation,
            event,
        } => {
            if let Some(tab) = live_tab(state, &tab_id, generation) {
                tab.sse.bytes_received = tab.sse.bytes_received.saturating_add(event.data.len());
                tab.sse.last_event_at = Some(chrono::Local::now().format("%H:%M:%S").to_string());
                tab.sse.events.push(event);
            }
        }
        SseMsg::Notice {
            tab_id,
            generation,
            text,
        } => {
            if let Some(tab) = live_tab(state, &tab_id, generation) {
                tab.sse.notice = Some(text);
            }
        }
        SseMsg::Disconnected {
            tab_id,
            generation,
            error,
        } => {
            if let Some(tab) = live_tab(state, &tab_id, generation) {
                disconnect(tab);
                if let Some(error) = error {
                    tab.sse.error = Some(error);
                }
            }
        }
    }
    Task::none()
}

/// The tab a stream message belongs to, when it is still the stream the tab
/// thinks it is on: same tab, same generation, and not already ended by a
/// user disconnect (which clears both flags). Late messages from a dead
/// stream are dropped here.
fn live_tab<'a>(
    state: &'a mut AppState,
    tab_id: &str,
    generation: u64,
) -> Option<&'a mut RequestTabState> {
    state
        .tabs
        .get_mut(tab_id)
        .filter(|t| t.sse.generation == generation && (t.sse.connecting || t.sse.connected))
}

/// Ends a tab's stream: flags down and the cancel token fired, so the
/// subscription stream stops at once instead of at the next event (the
/// subscription leaving the batch on the next frame is the backstop).
fn disconnect(tab: &mut RequestTabState) {
    tab.sse.connected = false;
    tab.sse.connecting = false;
    tab.sse.notice = None;
    if let Some(cancel) = tab.sse.cancel.take() {
        cancel.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::SseMsg;
    use crate::test_support::TempDir;

    fn send(state: &mut AppState, msg: SseMsg) {
        let _ = crate::app::update::update(state, Message::Sse(msg));
    }

    #[test]
    fn sse_mode_is_detected_from_the_scheme() {
        let mut tab = RequestTabState::new();
        for url in [
            "sse://example.com/s",
            "sses://example.com/s",
            " SSE://example.com/s ",
        ] {
            tab.set_url(url.to_owned());
            assert!(tab.is_sse(), "{url}");
            assert!(!tab.is_websocket());
        }
        for url in [
            "http://example.com/s",
            "https://example.com/s",
            "ws://example.com/s",
            "",
        ] {
            tab.set_url(url.to_owned());
            assert!(!tab.is_sse(), "{url}");
        }
    }

    #[test]
    fn connecting_resolves_url_and_headers_against_the_active_environment() {
        let dir = TempDir::new("sse");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state.environments = vec![crate::domain::environment::AppEnvironment {
            id: "e".into(),
            name: "e".into(),
            variables: [
                ("host".to_owned(), "events.example".to_owned()),
                ("key".to_owned(), "s3cret".to_owned()),
            ]
            .into(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        }];
        let tab = state.tabs.active_tab_mut();
        tab.set_url("sse://{{host}}/stream".to_owned());
        tab.headers = vec![
            crate::domain::request::KeyValue {
                key: "Authorization".into(),
                value: "Bearer {{key}}".into(),
                enabled: true,
                ..crate::domain::request::KeyValue::new_empty()
            },
            crate::domain::request::KeyValue {
                key: "X-Off".into(),
                value: "no".into(),
                enabled: false,
                ..crate::domain::request::KeyValue::new_empty()
            },
        ];
        send(&mut state, SseMsg::Connect);
        let sse = &state.tabs.active_tab().sse;
        assert_eq!(sse.url, "sse://events.example/stream");
        assert_eq!(
            sse.headers,
            [("Authorization".to_owned(), "Bearer s3cret".to_owned())]
        );
        assert!(sse.connecting && !sse.connected);
        assert_eq!(sse.generation, 1);
    }

    #[test]
    fn connecting_synthesizes_auth_headers_from_auth_tab() {
        let dir = TempDir::new("sse-auth");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let tab = state.tabs.active_tab_mut();
        tab.url = "sse://events.example/stream".into();
        tab.auth_type = crate::domain::request::AuthType::Bearer;
        tab.bearer_token = "tok-123".into();
        send(&mut state, SseMsg::Connect);
        let sse = &state.tabs.active_tab().sse;
        assert_eq!(
            sse.headers,
            [("authorization".to_owned(), "Bearer tok-123".to_owned())]
        );
    }

    #[test]
    fn events_land_in_their_own_tab_and_stale_generations_are_dropped() {
        let dir = TempDir::new("sse");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        let background = state.tabs.active_tab().id.clone();
        state.tabs.tabs.push(RequestTabState::new());
        state.tabs.active = state.tabs.tabs.len() - 1;
        let foreground = state.tabs.active_tab().id.clone();

        let event = crate::services::sse::SseEvent {
            event: "tick".into(),
            data: "hi".into(),
            id: Some("7".into()),
        };
        for tab in &mut state.tabs.tabs {
            tab.sse.connecting = true;
            tab.sse.generation = 3;
        }
        send(
            &mut state,
            SseMsg::EventReceived {
                tab_id: background.clone(),
                generation: 3,
                event: event.clone(),
            },
        );
        // A late event from the previous stream (generation 2) is dropped.
        send(
            &mut state,
            SseMsg::EventReceived {
                tab_id: background.clone(),
                generation: 2,
                event,
            },
        );
        send(
            &mut state,
            SseMsg::Disconnected {
                tab_id: "closed-tab".into(),
                generation: 3,
                error: Some("x".into()),
            },
        );

        let tab = |id: &str| state.tabs.tabs.iter().find(|t| t.id == id).unwrap();
        assert_eq!(tab(&background).sse.events.len(), 1);
        assert_eq!(
            tab(&background).sse.events.newest(1).next().unwrap().1.data,
            "hi"
        );
        assert!(tab(&foreground).sse.events.is_empty());
    }

    #[test]
    fn disconnect_before_connect_opens_is_final() {
        let dir = TempDir::new("sse");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state
            .tabs
            .active_tab_mut()
            .set_url("sse://example.com/s".to_owned());
        send(&mut state, SseMsg::Connect);
        let tab_id = state.tabs.active_tab().id.clone();
        let generation = state.tabs.active_tab().sse.generation;
        send(&mut state, SseMsg::Disconnect);
        // The stream answering after the user disconnected must not
        // reconnect the tab or record an error over the clean ending.
        send(
            &mut state,
            SseMsg::Connected {
                tab_id: tab_id.clone(),
                generation,
            },
        );
        send(
            &mut state,
            SseMsg::Disconnected {
                tab_id,
                generation,
                error: Some("stream closed".into()),
            },
        );
        let sse = &state.tabs.active_tab().sse;
        assert!(!sse.connected && !sse.connecting && sse.error.is_none());
    }

    #[test]
    fn reconnecting_shows_a_notice_and_connected_clears_it() {
        let dir = TempDir::new("sse-reconnect");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state
            .tabs
            .active_tab_mut()
            .set_url("sse://example.com/s".to_owned());
        send(&mut state, SseMsg::Connect);
        let tab_id = state.tabs.active_tab().id.clone();
        let generation = state.tabs.active_tab().sse.generation;
        send(
            &mut state,
            SseMsg::Connected {
                tab_id: tab_id.clone(),
                generation,
            },
        );
        send(
            &mut state,
            SseMsg::Reconnecting {
                tab_id: tab_id.clone(),
                generation,
                attempt: 2,
                delay_ms: 500,
                reason: "the server closed the stream".into(),
            },
        );
        let sse = &state.tabs.active_tab().sse;
        assert!(sse.connecting && !sse.connected);
        assert!(
            sse.notice
                .as_deref()
                .is_some_and(|n| n.contains("attempt 2")),
            "{:?}",
            sse.notice
        );
        send(&mut state, SseMsg::Connected { tab_id, generation });
        let sse = &state.tabs.active_tab().sse;
        assert!(sse.connected && sse.notice.is_none());
    }

    #[test]
    fn the_feed_keeps_only_the_newest_events() {
        let mut feed = crate::state::tabs::SseFeed::default();
        for i in 0..crate::state::tabs::SSE_FEED_EVENTS + 5 {
            feed.push(crate::services::sse::SseEvent {
                event: "message".into(),
                data: i.to_string(),
                id: None,
            });
        }
        assert_eq!(feed.len(), crate::state::tabs::SSE_FEED_EVENTS);
        assert_eq!(
            feed.newest(usize::MAX).next().map(|(_, e)| e.data.as_str()),
            Some("5")
        );
        assert_eq!(
            feed.newest(1).next().map(|(_, e)| e.data.as_str()),
            Some("1004")
        );
    }
}
