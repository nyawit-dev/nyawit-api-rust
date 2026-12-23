use iced::Task;

use crate::app::AppState;
use crate::message::{GrpcMsg, Message};
use crate::services::grpc as grpc_service;
use crate::state::tabs::RequestTabState;

/// Handles a tab's gRPC panel messages. Unlike SSE/WebSocket there is no
/// standing connection: Discover and Call are one-shot `Task::perform`s
/// against `nyawit_http::grpc`, whose results come back tagged with the
/// tab and generation they started under (see [`GrpcMsg`]).

/// Collection Protobuf settings for the active tab, if any proto files
/// are configured: (files, import dirs, collection folder).
fn proto_settings(state: &AppState) -> Option<(Vec<String>, Vec<String>, Option<std::path::PathBuf>)> {
    let tab = state.tabs.active_tab();
    let collection_id = tab.saved_as.as_ref().map(|(id, _)| id.clone())?;
    let group_id = state.tab_group_id(tab);
    let defaults = state.defaults_for(Some(&collection_id), group_id.as_deref());
    if defaults.proto_files.is_empty() {
        return None;
    }
    let base = state.folder_collections.get(&collection_id).cloned();
    Some((defaults.proto_files, defaults.proto_import_dirs, base))
}

pub(super) fn handle(state: &mut AppState, msg: GrpcMsg) -> Task<Message> {
    match msg {
        GrpcMsg::Discover => {
            let collection_id = state
                .tabs
                .active_tab()
                .saved_as
                .as_ref()
                .map(|(id, _)| id.clone());
            let env = state.scoped_env_for(collection_id.as_deref());
            let tab = state.tabs.active_tab_mut();
            if !tab.is_grpc() || tab.grpc.discovering || tab.grpc.calling {
                return Task::none();
            }
            let resolved = nyawit_core::template::resolve_url(&tab.url, env.as_ref());
            let (endpoint, tls) = grpc_service::endpoint_and_tls(&resolved);
            tab.grpc.endpoint.clone_from(&endpoint);
            tab.grpc.tls = tls;
            tab.grpc.generation += 1;
            let generation = tab.grpc.generation;
            tab.grpc.discovering = true;
            tab.grpc.error = None;
            let tab_id = tab.id.clone();
            let proto = proto_settings(state);
            Task::perform(
                async move {
                    match proto {
                        Some((files, dirs, base)) => {
                            grpc_service::discover_proto(&files, &dirs, base.as_deref())
                        }
                        None => grpc_service::discover(endpoint, tls).await,
                    }
                },
                move |result| {
                    Message::Grpc(GrpcMsg::Discovered {
                        tab_id,
                        generation,
                        result,
                    })
                },
            )
        }
        GrpcMsg::Call => call(state),
        GrpcMsg::Cancel => {
            let tab = state.tabs.active_tab_mut();
            // Bumping the generation makes the in-flight result stale, so
            // it is dropped when it lands; the engine call itself runs to
            // its own timeout in the background (no engine-side cancel).
            tab.grpc.generation += 1;
            tab.grpc.discovering = false;
            tab.grpc.calling = false;
            Task::none()
        }
        GrpcMsg::ServiceSelected(name) => {
            let tab = state.tabs.active_tab_mut();
            if tab.grpc.services.iter().any(|s| s.name == name) {
                tab.grpc.selected_service = Some(name);
                tab.grpc.selected_method = default_method(tab);
            }
            Task::none()
        }
        GrpcMsg::MethodSelected(label) => {
            let tab = state.tabs.active_tab_mut();
            if let Some(method) = resolve_method(tab, &label) {
                tab.grpc.selected_method = Some(method.clone());
            }
            Task::none()
        }
        GrpcMsg::RequestEdited(editor_msg) => {
            let tab = state.tabs.active_tab_mut();
            let task = tab.grpc.request_editor.update(&editor_msg);
            task.map(|m| Message::Grpc(GrpcMsg::RequestEdited(m)))
        }
        GrpcMsg::Discovered {
            tab_id,
            generation,
            result,
        } => {
            if let Some(tab) = live_tab(state, &tab_id, generation).filter(|t| t.grpc.discovering) {
                tab.grpc.discovering = false;
                match result {
                    Ok(services) => {
                        let keep = tab
                            .grpc
                            .selected_service
                            .clone()
                            .filter(|name| services.iter().any(|s| &s.name == name));
                        tab.grpc.services = services;
                        tab.grpc.selected_service =
                            keep.or_else(|| tab.grpc.services.first().map(|s| s.name.clone()));
                        tab.grpc.selected_method = default_method(tab);
                    }
                    Err(error) => {
                        tab.grpc.services.clear();
                        tab.grpc.selected_service = None;
                        tab.grpc.selected_method = None;
                        tab.grpc.error = Some(error);
                    }
                }
            }
            Task::none()
        }
        GrpcMsg::CallFinished {
            tab_id,
            generation,
            result,
        } => {
            if let Some(tab) = live_tab(state, &tab_id, generation).filter(|t| t.grpc.calling) {
                tab.grpc.calling = false;
                match result {
                    Ok(json) => tab.grpc.response_json = json,
                    Err(error) => tab.grpc.error = Some(error),
                }
            }
            Task::none()
        }
    }
}

/// Starts the selected unary call: snapshots the endpoint, request JSON
/// and metadata (the tab's enabled header rows, `{{variables}}` expanded,
/// keys lowercased as gRPC metadata requires), then performs the call.
fn call(state: &mut AppState) -> Task<Message> {
    let collection_id = state
        .tabs
        .active_tab()
        .saved_as
        .as_ref()
        .map(|(id, _)| id.clone());
    let env = state.scoped_env_for(collection_id.as_deref());
    let tab = state.tabs.active_tab_mut();
    if !tab.is_grpc() || tab.grpc.discovering || tab.grpc.calling {
        return Task::none();
    }
    let (Some(service), Some(method)) = (
        tab.grpc.selected_service.clone(),
        tab.grpc.selected_method.clone(),
    ) else {
        tab.grpc.error = Some("Discover a server first, then pick a service and method".to_owned());
        return Task::none();
    };
    if let Some(info) = tab
        .grpc
        .selected_method_info()
        .filter(|m| grpc_service::is_streaming(m))
    {
        tab.grpc.error = Some(format!(
            "'{}' is a streaming method — streaming calls are not supported yet",
            info.name
        ));
        return Task::none();
    }
    // Prefer the endpoint captured at Discover; fall back to the current
    // URL when a call somehow precedes one.
    if tab.grpc.endpoint.is_empty() {
        let resolved = nyawit_core::template::resolve_url(&tab.url, env.as_ref());
        let (endpoint, tls) = grpc_service::endpoint_and_tls(&resolved);
        tab.grpc.endpoint = endpoint;
        tab.grpc.tls = tls;
    }
    let metadata: Vec<(String, String)> = tab
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.trim().is_empty())
        .map(|h| {
            (
                nyawit_core::template::substitute(&h.key, env.as_ref())
                    .trim()
                    .to_ascii_lowercase(),
                nyawit_core::template::substitute(&h.value, env.as_ref()),
            )
        })
        .collect();
    let endpoint = tab.grpc.endpoint.clone();
    let tls = tab.grpc.tls;
    let request_json = tab.grpc.request_editor.content();
    tab.grpc.generation += 1;
    let generation = tab.grpc.generation;
    tab.grpc.calling = true;
    tab.grpc.error = None;
    tab.grpc.response_json.clear();
    let tab_id = tab.id.clone();
    let proto = proto_settings(state);
    Task::perform(
        async move {
            match proto {
                Some((files, dirs, base)) => {
                    grpc_service::call_proto(
                        endpoint, tls, &service, &method, &request_json, metadata,
                        files, dirs, base,
                    )
                    .await
                }
                None => {
                    grpc_service::call(endpoint, tls, &service, &method, &request_json, metadata)
                        .await
                }
            }
        },
        move |result| {
            Message::Grpc(GrpcMsg::CallFinished {
                tab_id,
                generation,
                result,
            })
        },
    )
}

/// The tab an async result belongs to, when it is still the tab and the
/// generation current: a result from a superseded or cancelled operation
/// (generation moved on) is dropped here.
fn live_tab<'a>(
    state: &'a mut AppState,
    tab_id: &str,
    generation: u64,
) -> Option<&'a mut RequestTabState> {
    state
        .tabs
        .get_mut(tab_id)
        .filter(|t| t.grpc.generation == generation)
}

/// The method a (new) selected service opens on: its first unary method,
/// or its first method when every one streams.
fn default_method(tab: &RequestTabState) -> Option<String> {
    let service = tab.grpc.selected_service_info()?;
    service
        .methods
        .iter()
        .find(|m| !grpc_service::is_streaming(m))
        .or_else(|| service.methods.first())
        .map(|m| m.name.clone())
}

/// The method name behind a picker label (see
/// [`grpc_service::method_label`]), in the selected service.
fn resolve_method(tab: &RequestTabState, label: &str) -> Option<String> {
    let service = tab.grpc.selected_service_info()?;
    service
        .methods
        .iter()
        .find(|m| m.name == label || grpc_service::method_label(m) == label)
        .map(|m| m.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::grpc::{GrpcMethod, GrpcService};
    use crate::test_support::TempDir;

    fn send(state: &mut AppState, msg: GrpcMsg) {
        let _ = crate::app::update::update(state, Message::Grpc(msg));
    }

    fn method(name: &str, client_streaming: bool, server_streaming: bool) -> GrpcMethod {
        GrpcMethod {
            name: name.to_owned(),
            input_type: "pkg.In".to_owned(),
            output_type: "pkg.Out".to_owned(),
            client_streaming,
            server_streaming,
        }
    }

    fn greeter() -> GrpcService {
        GrpcService {
            name: "greet.v1.Greeter".into(),
            methods: vec![method("SayHello", false, false), method("Chat", true, true)],
        }
    }

    fn state_with_tab(grpc_url: &str) -> (TempDir, AppState) {
        let dir = TempDir::new("grpc");
        let mut state = crate::app::boot::load(dir.path().to_path_buf());
        state.tabs.active_tab_mut().set_url(grpc_url.to_owned());
        (dir, state)
    }

    #[test]
    fn grpc_mode_is_detected_from_the_scheme() {
        let mut tab = RequestTabState::new();
        for url in [
            "grpc://localhost:50051",
            "grpcs://example.com:443",
            " GRPC://localhost:50051 ",
        ] {
            tab.set_url(url.to_owned());
            assert!(tab.is_grpc(), "{url}");
            assert!(!tab.is_sse() && !tab.is_websocket(), "{url}");
        }
        for url in ["http://localhost:50051", "sse://localhost:50051", ""] {
            tab.set_url(url.to_owned());
            assert!(!tab.is_grpc(), "{url}");
        }
    }

    #[test]
    fn discovered_services_land_in_their_tab_and_autoselect() {
        let (_dir, mut state) = state_with_tab("grpc://localhost:50051");
        let tab_id = state.tabs.active_tab().id.clone();
        {
            let tab = state.tabs.active_tab_mut();
            tab.grpc.discovering = true;
            tab.grpc.generation = 7;
        }
        // A stale generation is dropped, the live one lands.
        send(
            &mut state,
            GrpcMsg::Discovered {
                tab_id: tab_id.clone(),
                generation: 6,
                result: Ok(vec![greeter()]),
            },
        );
        assert!(state.tabs.active_tab().grpc.services.is_empty());
        send(
            &mut state,
            GrpcMsg::Discovered {
                tab_id: tab_id.clone(),
                generation: 7,
                result: Ok(vec![greeter()]),
            },
        );
        let grpc = &state.tabs.active_tab().grpc;
        assert!(!grpc.discovering && grpc.error.is_none());
        assert_eq!(grpc.services.len(), 1);
        assert_eq!(grpc.selected_service.as_deref(), Some("greet.v1.Greeter"));
        // The first unary method opens selected, not the streaming one.
        assert_eq!(grpc.selected_method.as_deref(), Some("SayHello"));
    }

    #[test]
    fn a_failed_discover_reports_its_error_and_clears_services() {
        let (_dir, mut state) = state_with_tab("grpc://localhost:50051");
        let tab = state.tabs.active_tab_mut();
        tab.grpc.services = vec![greeter()];
        tab.grpc.selected_service = Some("greet.v1.Greeter".into());
        tab.grpc.selected_method = Some("SayHello".into());
        tab.grpc.discovering = true;
        tab.grpc.generation = 2;
        let tab_id = tab.id.clone();
        send(
            &mut state,
            GrpcMsg::Discovered {
                tab_id,
                generation: 2,
                result: Err("Could not reach the gRPC server".into()),
            },
        );
        let grpc = &state.tabs.active_tab().grpc;
        assert!(!grpc.discovering);
        assert!(grpc.services.is_empty() && grpc.selected_service.is_none());
        assert_eq!(
            grpc.error.as_deref(),
            Some("Could not reach the gRPC server")
        );
    }

    #[test]
    fn picking_resolves_labels_and_calling_a_streaming_method_is_refused() {
        let (_dir, mut state) = state_with_tab("grpc://localhost:50051");
        {
            let tab = state.tabs.active_tab_mut();
            tab.grpc.services = vec![greeter()];
            tab.grpc.selected_service = Some("greet.v1.Greeter".into());
            tab.grpc.selected_method = Some("SayHello".into());
        }
        // The picker sends the display label; the handler resolves it.
        send(
            &mut state,
            GrpcMsg::MethodSelected("Chat (streaming)".into()),
        );
        assert_eq!(
            state.tabs.active_tab().grpc.selected_method.as_deref(),
            Some("Chat")
        );
        // Streaming: refused locally, no call in flight.
        send(&mut state, GrpcMsg::Call);
        let grpc = &state.tabs.active_tab().grpc;
        assert!(!grpc.calling, "a streaming method must not start a call");
        assert!(
            grpc.error
                .as_deref()
                .is_some_and(|e| e.contains("streaming")),
            "{:?}",
            grpc.error
        );
        // Back to the unary method: selection changes only.
        send(&mut state, GrpcMsg::MethodSelected("SayHello".into()));
        assert_eq!(
            state.tabs.active_tab().grpc.selected_method.as_deref(),
            Some("SayHello")
        );
    }

    #[test]
    fn call_without_a_selection_says_discover_first() {
        let (_dir, mut state) = state_with_tab("grpc://localhost:50051");
        send(&mut state, GrpcMsg::Call);
        let grpc = &state.tabs.active_tab().grpc;
        assert!(!grpc.calling);
        assert!(
            grpc.error
                .as_deref()
                .is_some_and(|e| e.contains("Discover")),
            "{:?}",
            grpc.error
        );
    }

    #[test]
    fn cancel_makes_the_outstanding_result_stale() {
        let (_dir, mut state) = state_with_tab("grpc://localhost:50051");
        let tab_id = state.tabs.active_tab().id.clone();
        {
            let tab = state.tabs.active_tab_mut();
            tab.grpc.discovering = true;
            tab.grpc.generation = 4;
        }
        send(&mut state, GrpcMsg::Cancel);
        send(
            &mut state,
            GrpcMsg::Discovered {
                tab_id,
                generation: 4,
                result: Ok(vec![greeter()]),
            },
        );
        let grpc = &state.tabs.active_tab().grpc;
        assert!(
            !grpc.discovering && grpc.services.is_empty(),
            "a cancelled discover must not land"
        );
    }

    #[test]
    fn call_finished_lands_only_for_the_live_generation() {
        let (_dir, mut state) = state_with_tab("grpc://localhost:50051");
        let tab_id = state.tabs.active_tab().id.clone();
        {
            let tab = state.tabs.active_tab_mut();
            tab.grpc.calling = true;
            tab.grpc.generation = 9;
        }
        send(
            &mut state,
            GrpcMsg::CallFinished {
                tab_id: tab_id.clone(),
                generation: 8,
                result: Ok("{\"stale\":true}".into()),
            },
        );
        assert!(state.tabs.active_tab().grpc.calling);
        assert!(state.tabs.active_tab().grpc.response_json.is_empty());
        send(
            &mut state,
            GrpcMsg::CallFinished {
                tab_id,
                generation: 9,
                result: Ok("{\"message\":\"hi\"}".into()),
            },
        );
        let grpc = &state.tabs.active_tab().grpc;
        assert!(!grpc.calling);
        assert_eq!(grpc.response_json, "{\"message\":\"hi\"}");
    }

    #[test]
    fn discovering_snapshots_the_resolved_endpoint() {
        let (_dir, mut state) = state_with_tab("grpcs://{{host}}:443");
        state.environments = vec![crate::domain::environment::AppEnvironment {
            id: "e".into(),
            name: "e".into(),
            variables: [("host".to_owned(), "api.example".to_owned())].into(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        }];
        send(&mut state, GrpcMsg::Discover);
        let grpc = &state.tabs.active_tab().grpc;
        assert_eq!(grpc.endpoint, "api.example:443");
        assert!(grpc.tls);
        assert!(grpc.discovering);
        assert_eq!(grpc.generation, 1);
    }
}
