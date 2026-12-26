use iced::Task;

use crate::app::AppState;
use crate::message::{GrpcMsg, Message};
use crate::services::grpc as grpc_service;
use crate::state::tabs::RequestTabState;

/// Collection Protobuf settings for the active tab, if any proto files
/// are configured: (files, import dirs, collection folder).
fn proto_settings(
    state: &AppState,
) -> Option<(Vec<String>, Vec<String>, Option<std::path::PathBuf>)> {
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

/// Handles a tab's gRPC panel messages. Discover and unary Call are
/// one-shot `Task::perform`s against `nyawit_http::grpc`; a streaming
/// Call runs as a `Task::stream` forwarding engine events. Results come
/// back tagged with the tab and generation they started under (see
/// [`GrpcMsg`]), and Cancel aborts a live stream through its handle as
/// well as staling its generation.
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
            let options = match grpc_service::options(
                &tab.grpc.schema_path,
                &state.tls_options,
                &tab.grpc.max_message_mb,
                tab.grpc.gzip,
            ) {
                Ok(options) => options,
                Err(error) => {
                    tab.grpc.error = Some(error);
                    return Task::none();
                }
            };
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
                        None => grpc_service::discover(endpoint, tls, &options).await,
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
            // Abort a live stream for real, and bump the generation so
            // anything already in flight lands stale.
            if let Some(handle) = tab.grpc.stream_handle.take() {
                handle.cancel();
            }
            tab.grpc.generation += 1;
            tab.grpc.discovering = false;
            tab.grpc.calling = false;
            Task::none()
        }
        GrpcMsg::SchemaPathChanged(path) => {
            state.tabs.active_tab_mut().grpc.schema_path = path;
            Task::none()
        }
        GrpcMsg::MaxMessageMbChanged(value) => {
            state.tabs.active_tab_mut().grpc.max_message_mb = value;
            Task::none()
        }
        GrpcMsg::GzipToggled => {
            let tab = state.tabs.active_tab_mut();
            tab.grpc.gzip = !tab.grpc.gzip;
            Task::none()
        }
        GrpcMsg::BrowseSchema => Task::perform(
            async {
                rfd::AsyncFileDialog::new()
                    .set_title("Select Protobuf schema or descriptor set")
                    .add_filter(
                        "Protobuf schema / descriptor",
                        &["proto", "binpb", "desc", "pb"],
                    )
                    .pick_file()
                    .await
                    .map(|file| file.path().to_string_lossy().into_owned())
            },
            |picked| match picked {
                Some(path) => Message::Grpc(GrpcMsg::SchemaPathChanged(path)),
                None => Message::App(crate::message::AppMsg::Noop),
            },
        ),
        GrpcMsg::SendStreamMessage => {
            let tab = state.tabs.active_tab_mut();
            let Some(handle) = tab.grpc.stream_handle.clone() else {
                tab.grpc.error = Some("No streaming call is live".to_owned());
                return Task::none();
            };
            let messages = match grpc_service::request_messages(&tab.grpc.request_editor.content())
            {
                Ok(messages) => messages,
                Err(error) => {
                    tab.grpc.error = Some(error);
                    return Task::none();
                }
            };
            let tab_id = tab.id.clone();
            let generation = tab.grpc.generation;
            Task::perform(
                async move {
                    for message in messages {
                        match handle.send_request(message).await {
                            Ok(true) => {}
                            Ok(false) => {
                                return Err("The stream is no longer accepting requests".into());
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    Ok(())
                },
                move |result: Result<(), String>| match result {
                    Ok(()) => Message::App(crate::message::AppMsg::Noop),
                    Err(error) => Message::Grpc(GrpcMsg::StreamEvent {
                        tab_id,
                        generation,
                        event: grpc_service::GrpcStreamEvent::Ended {
                            error: Some(error),
                            cancelled: false,
                            trailers: Vec::new(),
                        },
                    }),
                },
            )
        }
        GrpcMsg::HalfCloseStream => {
            let tab = state.tabs.active_tab_mut();
            if let Some(handle) = &tab.grpc.stream_handle {
                handle.half_close();
            }
            Task::none()
        }
        GrpcMsg::StreamStarted {
            tab_id,
            generation,
            handle,
        } => {
            if let Some(tab) = live_tab(state, &tab_id, generation).filter(|t| t.grpc.calling) {
                tab.grpc.stream_handle = Some(handle);
            } else {
                handle.cancel();
            }
            Task::none()
        }
        GrpcMsg::StreamEvent {
            tab_id,
            generation,
            event,
        } => {
            if let Some(tab) = live_tab(state, &tab_id, generation).filter(|t| t.grpc.calling) {
                match event {
                    grpc_service::GrpcStreamEvent::Headers(headers) => {
                        tab.grpc.last_metadata.extend(headers);
                    }
                    grpc_service::GrpcStreamEvent::Message(json) => {
                        tab.grpc.stream_messages += 1;
                        append_stream_message(&mut tab.grpc.response_json, &json);
                    }
                    grpc_service::GrpcStreamEvent::Ended {
                        error,
                        cancelled,
                        trailers,
                    } => {
                        tab.grpc.calling = false;
                        tab.grpc.stream_handle = None;
                        tab.grpc.last_duration_ms = tab
                            .grpc
                            .call_started_at
                            .take()
                            .map(|started| started.elapsed().as_millis() as u64);
                        tab.grpc.last_metadata.extend(trailers);
                        if let Some(error) = error {
                            let classified = grpc_service::classify_error(&error);
                            tab.grpc.last_status = grpc_service::extract_status(&error)
                                .or_else(|| Some("ERROR".to_owned()));
                            tab.grpc.error = Some(classified);
                        } else if cancelled {
                            tab.grpc.last_status = Some("1 CANCELLED".to_owned());
                            tab.grpc.error = Some("Streaming call cancelled".to_owned());
                        } else {
                            tab.grpc.last_status = Some("0 OK".to_owned());
                        }
                    }
                }
            }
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
            let streaming = tab
                .grpc
                .selected_method_info()
                .is_some_and(grpc_service::is_streaming);
            tab.grpc.validation_error =
                grpc_service::validate_request_json(&tab.grpc.request_editor.content(), streaming);
            if tab.grpc.validation_error.is_some() {
                // An invalid request has no result: the previous call's
                // response must not read as this request's outcome.
                tab.grpc.response_json.clear();
                tab.grpc.last_status = None;
                tab.grpc.last_duration_ms = None;
                tab.grpc.last_metadata.clear();
            }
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
                        // A method picked before (restored from the
                        // session, or chosen before a re-Discover) stays
                        // picked while the service still offers it.
                        let keep_method = tab.grpc.selected_method.clone().filter(|name| {
                            tab.grpc
                                .selected_service_info()
                                .is_some_and(|s| s.methods.iter().any(|m| &m.name == name))
                        });
                        tab.grpc.selected_method = keep_method.or_else(|| default_method(tab));
                    }
                    Err(error) => {
                        tab.grpc.services.clear();
                        tab.grpc.selected_service = None;
                        tab.grpc.selected_method = None;
                        tab.grpc.error = Some(grpc_service::classify_error(&error));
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
                tab.grpc.last_duration_ms = tab
                    .grpc
                    .call_started_at
                    .take()
                    .map(|started| started.elapsed().as_millis() as u64);
                match result {
                    Ok(resp) => {
                        tab.grpc.response_json = resp.json;
                        tab.grpc.last_status = Some(resp.status);
                        tab.grpc.last_metadata = resp.metadata;
                    }
                    Err(error) => {
                        let classified = grpc_service::classify_error(&error);
                        tab.grpc.last_status = grpc_service::extract_status(&error)
                            .or_else(|| Some("ERROR".to_owned()));
                        tab.grpc.error = Some(classified);
                    }
                }
            }
            Task::none()
        }
    }
}

/// Starts the selected call: snapshots the endpoint, request JSON and
/// metadata (the tab's enabled header rows, `{{variables}}` expanded,
/// keys lowercased as gRPC metadata requires; `-bin` values are base64).
/// A unary method is one perform; a streaming method opens a stream,
/// feeds the editor's messages (array/NDJSON/one object; only the
/// first for server-streaming), and forwards events until it ends —
/// client/bidirectional streams stay open for Send/Half-close.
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
    let streaming = tab
        .grpc
        .selected_method_info()
        .map(|info| (info.client_streaming, info.server_streaming));
    let options = match grpc_service::options(
        &tab.grpc.schema_path,
        &state.tls_options,
        &tab.grpc.max_message_mb,
        tab.grpc.gzip,
    ) {
        Ok(options) => options,
        Err(error) => {
            tab.grpc.error = Some(error);
            return Task::none();
        }
    };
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
    tab.grpc.last_status = None;
    tab.grpc.last_duration_ms = None;
    tab.grpc.last_metadata.clear();
    tab.grpc.call_started_at = Some(std::time::Instant::now());
    tab.grpc.stream_messages = 0;
    tab.grpc.stream_handle = None;
    let tab_id = tab.id.clone();
    let proto = proto_settings(state);
    if let Some((files, dirs, base)) = proto
        && streaming.is_none_or(|(client, server)| !client && !server)
    {
        return Task::perform(
            async move {
                grpc_service::call_proto_meta(
                    endpoint,
                    tls,
                    &service,
                    &method,
                    &request_json,
                    metadata,
                    files,
                    dirs,
                    base,
                )
                .await
            },
            move |result| {
                Message::Grpc(GrpcMsg::CallFinished {
                    tab_id,
                    generation,
                    result,
                })
            },
        );
    }
    let Some((client_streaming, server_streaming)) = streaming else {
        return Task::perform(
            async move {
                grpc_service::call_meta(
                    endpoint,
                    tls,
                    &service,
                    &method,
                    &request_json,
                    metadata,
                    &options,
                )
                .await
            },
            move |result| {
                Message::Grpc(GrpcMsg::CallFinished {
                    tab_id,
                    generation,
                    result,
                })
            },
        );
    };
    if !client_streaming && !server_streaming {
        return Task::perform(
            async move {
                grpc_service::call_meta(
                    endpoint,
                    tls,
                    &service,
                    &method,
                    &request_json,
                    metadata,
                    &options,
                )
                .await
            },
            move |result| {
                Message::Grpc(GrpcMsg::CallFinished {
                    tab_id,
                    generation,
                    result,
                })
            },
        );
    }
    let messages = match grpc_service::request_messages(&request_json) {
        Ok(messages) => messages,
        Err(error) => {
            let tab = state.tabs.active_tab_mut();
            tab.grpc.calling = false;
            tab.grpc.error = Some(error);
            return Task::none();
        }
    };
    Task::stream(iced::stream::channel(
        64,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            use iced::futures::SinkExt as _;
            let started =
                grpc_service::start_stream(endpoint, tls, &service, &method, metadata, &options)
                    .await;
            let (handle, mut events) = match started {
                Ok(pair) => pair,
                Err(error) => {
                    let _ = output
                        .send(Message::Grpc(GrpcMsg::StreamEvent {
                            tab_id,
                            generation,
                            event: grpc_service::GrpcStreamEvent::Ended {
                                error: Some(error),
                                cancelled: false,
                                trailers: Vec::new(),
                            },
                        }))
                        .await;
                    return;
                }
            };
            if output
                .send(Message::Grpc(GrpcMsg::StreamStarted {
                    tab_id: tab_id.clone(),
                    generation,
                    handle: handle.clone(),
                }))
                .await
                .is_err()
            {
                handle.cancel();
                return;
            }
            // Feed the editor's messages. Server-streaming takes the
            // first only; the others stay open for Send/Half-close.
            let feed = if server_streaming && !client_streaming {
                &messages[..messages.len().min(1)]
            } else {
                &messages[..]
            };
            for message in feed {
                if !matches!(handle.send_request(message.clone()).await, Ok(true)) {
                    break;
                }
            }
            while let Some(event) = events.recv().await {
                let ended = matches!(event, grpc_service::GrpcStreamEvent::Ended { .. });
                if output
                    .send(Message::Grpc(GrpcMsg::StreamEvent {
                        tab_id: tab_id.clone(),
                        generation,
                        event,
                    }))
                    .await
                    .is_err()
                {
                    handle.cancel();
                    return;
                }
                if ended {
                    return;
                }
            }
        },
    ))
}

/// Appends one streamed response message to the panel text, keeping at
/// most about a megabyte: past that the count in the status line is
/// the record, not an ever-growing string.
fn append_stream_message(response: &mut String, json: &str) {
    const CAP: usize = 1024 * 1024;
    if response.len() >= CAP {
        return;
    }
    if !response.is_empty() {
        response.push('\n');
    }
    response.push_str(json);
    if response.len() > CAP {
        response.truncate(CAP);
        response.push_str("\n… (further messages counted, not shown)");
    }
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

/// The method a (new) selected service opens on: its first method.
fn default_method(tab: &RequestTabState) -> Option<String> {
    tab.grpc
        .selected_service_info()?
        .methods
        .first()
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
        // The first method opens selected.
        assert_eq!(grpc.selected_method.as_deref(), Some("SayHello"));

        // A method picked before the Discover (restored from the
        // session) stays picked while the service still offers it.
        {
            let tab = state.tabs.active_tab_mut();
            tab.grpc.selected_method = Some("Chat".into());
            tab.grpc.discovering = true;
            tab.grpc.generation = 8;
        }
        send(
            &mut state,
            GrpcMsg::Discovered {
                tab_id,
                generation: 8,
                result: Ok(vec![greeter()]),
            },
        );
        assert_eq!(
            state.tabs.active_tab().grpc.selected_method.as_deref(),
            Some("Chat")
        );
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
    fn picking_resolves_labels_and_calling_a_streaming_method_starts_a_stream() {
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
        // Streaming: the call starts (the stream task itself is not
        // run by this harness, so no handle has landed yet).
        send(&mut state, GrpcMsg::Call);
        let grpc = &state.tabs.active_tab().grpc;
        assert!(grpc.calling, "a streaming method starts a stream");
        assert!(grpc.error.is_none(), "{:?}", grpc.error);
        // Cancel ends it locally.
        send(&mut state, GrpcMsg::Cancel);
        assert!(!state.tabs.active_tab().grpc.calling);
    }

    #[test]
    fn stream_events_append_messages_and_end_the_call() {
        let (_dir, mut state) = state_with_tab("grpc://localhost:50051");
        let tab_id = state.tabs.active_tab().id.clone();
        {
            let tab = state.tabs.active_tab_mut();
            tab.grpc.calling = true;
            tab.grpc.generation = 3;
        }
        for json in [r#"{"text":"a"}"#, r#"{"text":"b"}"#] {
            send(
                &mut state,
                GrpcMsg::StreamEvent {
                    tab_id: tab_id.clone(),
                    generation: 3,
                    event: grpc_service::GrpcStreamEvent::Message(json.into()),
                },
            );
        }
        // A stale generation's message is dropped.
        send(
            &mut state,
            GrpcMsg::StreamEvent {
                tab_id: tab_id.clone(),
                generation: 2,
                event: grpc_service::GrpcStreamEvent::Message(r#"{"text":"stale"}"#.into()),
            },
        );
        let grpc = &state.tabs.active_tab().grpc;
        assert_eq!(grpc.stream_messages, 2);
        assert_eq!(grpc.response_json, "{\"text\":\"a\"}\n{\"text\":\"b\"}");
        send(
            &mut state,
            GrpcMsg::StreamEvent {
                tab_id,
                generation: 3,
                event: grpc_service::GrpcStreamEvent::Ended {
                    error: None,
                    cancelled: false,
                    trailers: Vec::new(),
                },
            },
        );
        let grpc = &state.tabs.active_tab().grpc;
        assert!(!grpc.calling && grpc.error.is_none());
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
                result: Ok(grpc_service::GrpcUnaryResponse {
                    json: "{\"stale\":true}".into(),
                    status: "0 OK".into(),
                    metadata: Vec::new(),
                }),
            },
        );
        assert!(state.tabs.active_tab().grpc.calling);
        assert!(state.tabs.active_tab().grpc.response_json.is_empty());
        send(
            &mut state,
            GrpcMsg::CallFinished {
                tab_id,
                generation: 9,
                result: Ok(grpc_service::GrpcUnaryResponse {
                    json: "{\"message\":\"hi\"}".into(),
                    status: "0 OK".into(),
                    metadata: vec![("x-trace".into(), "abc".into())],
                }),
            },
        );
        let grpc = &state.tabs.active_tab().grpc;
        assert!(!grpc.calling);
        assert_eq!(grpc.response_json, "{\"message\":\"hi\"}");
        assert_eq!(grpc.last_status.as_deref(), Some("0 OK"));
        assert_eq!(grpc.last_metadata.len(), 1);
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

    /// A tab whose last call left a full result on show.
    fn state_with_grpc_result() -> (TempDir, AppState) {
        let (dir, mut state) = state_with_tab("grpc://localhost:50051");
        let tab = state.tabs.active_tab_mut();
        tab.grpc.response_json = "{\"message\":\"hi\"}".into();
        tab.grpc.last_status = Some("0 OK".into());
        tab.grpc.last_duration_ms = Some(42);
        tab.grpc.last_metadata = vec![("x-trace".into(), "abc".into())];
        (dir, state)
    }

    /// Replaces the whole request JSON the way the editor reports it:
    /// select all, then paste the new text over the selection.
    fn replace_request_json(state: &mut AppState, json: &str) {
        send(
            state,
            GrpcMsg::RequestEdited(crate::ui::widgets::nyawit_editor::Msg::Action(
                nyawit_editor::Action::SelectAll,
            )),
        );
        send(
            state,
            GrpcMsg::RequestEdited(crate::ui::widgets::nyawit_editor::Msg::Paste(
                json.to_owned(),
            )),
        );
    }

    #[test]
    fn editing_the_request_into_invalid_json_clears_the_previous_result() {
        let (_dir, mut state) = state_with_grpc_result();
        replace_request_json(&mut state, "{not json");
        let grpc = &state.tabs.active_tab().grpc;
        assert!(grpc.validation_error.is_some(), "the edit is invalid");
        assert!(
            grpc.response_json.is_empty(),
            "the old response must not read as this request's result"
        );
        assert!(grpc.last_status.is_none());
        assert!(grpc.last_duration_ms.is_none());
        assert!(grpc.last_metadata.is_empty());
    }

    #[test]
    fn editing_the_request_into_valid_json_keeps_the_previous_result() {
        let (_dir, mut state) = state_with_grpc_result();
        replace_request_json(&mut state, "{\"name\":\"x\"}");
        let grpc = &state.tabs.active_tab().grpc;
        assert!(
            grpc.validation_error.is_none(),
            "{:?}",
            grpc.validation_error
        );
        assert_eq!(grpc.response_json, "{\"message\":\"hi\"}");
        assert_eq!(grpc.last_status.as_deref(), Some("0 OK"));
        assert_eq!(grpc.last_duration_ms, Some(42));
        assert_eq!(grpc.last_metadata.len(), 1);
    }
}
