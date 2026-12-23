use futures_util::{SinkExt as _, StreamExt as _};
use iced::event::{self, Event};
use iced::{Subscription, keyboard, window};

use crate::{
    message::{AppMsg, Message, PaletteMsg, RequestMsg, ResponseMsg, WsMsg},
    services::websocket,
};

use super::AppState;

pub(crate) fn subscription(state: &AppState) -> Subscription<Message> {
    let keys: KeyListener = if state.modal_open() {
        window_keys
    } else {
        global_keys
    };
    let global = event::listen_with(keys);
    let kbd = if state.palette_open {
        Subscription::batch([global, event::listen_with(palette_keys)])
    } else {
        global
    };

    // Plain iced::widget::text_input has no built-in Tab-to-next-field
    // handling in this version, so it's wired here as a global listener —
    // except while a code editor has focus, where Tab must stay a code
    // editor's own indent/Tab handling instead of hopping focus away.
    // `event::listen_with` takes a plain fn pointer (no captured state), so
    // that exclusion is done by only including the subscription at all.
    // See `AppState::any_visible_code_editor_focused` for why this checks
    // only the currently-visible editor(s), not every editor unconditionally.
    let code_editor_focused = state.any_visible_code_editor_focused();

    let ws_subs: Vec<_> = state
        .tabs
        .tabs
        .iter()
        .filter(|t| t.ws.connecting || t.ws.connected)
        .map(|t| {
            Subscription::run_with(
                WsConn {
                    tab_id: t.id.clone(),
                    url: t.ws.url.clone(),
                },
                ws_stream,
            )
        })
        .collect();

    // One subscription per tab with a live SSE stream, mirroring the
    // WebSocket subscriptions above. The HTTP client is cloned in only for
    // tabs that actually stream; a client that failed to build was already
    // reported as an error at Connect, so such a tab has no subscription.
    let sse_subs: Vec<_> = state
        .tabs
        .tabs
        .iter()
        .filter(|t| t.sse.connecting || t.sse.connected)
        .filter_map(|t| {
            state.http().ok().cloned().map(|client| {
                Subscription::run_with(
                    SseConn {
                        tab_id: t.id.clone(),
                        url: t.sse.url.clone(),
                        headers: t.sse.headers.clone(),
                        generation: t.sse.generation,
                        client,
                        cancel: t.sse.cancel.clone().unwrap_or_default(),
                    },
                    sse_stream,
                )
            })
        })
        .collect();

    // Modifier changes are rare (a Shift press, not every key), and knowing
    // Shift is what lets a click extend a text selection — see
    // `update::shift_click_extends_selection`.
    let mut all = vec![kbd, event::listen_with(modifier_changes)];

    // No autosave timer: the session is saved manually (Ctrl+Shift+S /
    // palette, see `global_keys`) or flushed on exit. A periodic tick used
    // to re-serialise every tab — including a full `content()` copy of all
    // four code editors per tab — plus a SQLite write, whenever the dirty
    // flag was set, and the deny-list dirty marking set that flag for all
    // kinds of non-edits (opening Settings, a response landing, a cursor
    // move). `state.session_dirty` now only records that a manual save
    // (or the exit flush) is owed.
    if let Some(store) = &state.store {
        all.push(store.failures());
    }
    if !code_editor_focused {
        all.push(event::listen_with(tab_key));
    }
    // While a collections-tree row is pressed or dragged, make sure the
    // gesture ends: the row widget reports the release itself, but this also
    // catches one it can't see (the row left the tree mid-drag, an overlay
    // swallowed the release, a press arrives while a drag still looks
    // active), and Escape / losing window focus abandon it. Only subscribed
    // during the gesture, so idle input costs nothing.
    if state.sidebar.drag.is_some() {
        all.push(event::listen_with(tree_drag_events));
    }
    // Only the loading pane's "1.2 s" counter needs rebuilding: its progress
    // bar animates itself, and a background tab's request shows nothing.
    if state.boot_loading
        || state.tabs.active_tab().is_loading
        || !state.lazy.loading_groups.is_empty()
    {
        all.push(
            iced::time::every(std::time::Duration::from_millis(100))
                .map(|_| Message::App(crate::message::AppMsg::SpinnerTick)),
        );
    }
    // Live watcher for the workspace folder: external edits (another
    // editor, a terminal `git pull`, Bruno itself) otherwise only appear
    // on the next open/switch. The stream polls file stamps every ~2 s
    // and reports confirmed changes — the handler decides whether
    // reloading is safe right now. Deliberately not gated on dialogs:
    // dropping this subscription under a dialog would restart the stream
    // afterwards and re-baseline it, silently consuming the very change
    // that should reload. Deferral lives in the handler instead.
    if nyawit_store::bruno_workspace::is_workspace(&state.workspace_dir) {
        all.push(Subscription::run_with(
            WorkspaceWatcher {
                dir: state.workspace_dir.clone(),
                generation: state.watch_generation.get(),
            },
            workspace_watch_stream,
        ));
    }
    // One watcher per distinct collection folder outside the workspace:
    // external edits there reload the same way (the handler re-reads
    // every folder). Folders inside the workspace are already covered
    // by the workspace watcher above.
    let folder_roots: std::collections::BTreeSet<std::path::PathBuf> =
        state.folder_collections.values().cloned().collect();
    for root in folder_roots
        .into_iter()
        .filter(|root| !root.starts_with(&state.workspace_dir))
    {
        all.push(Subscription::run_with(
            WorkspaceWatcher {
                dir: root,
                generation: state.watch_generation.get(),
            },
            workspace_watch_stream,
        ));
    }
    // The GUI's own MCP/control server, PhotoCraft-style: while AI
    // access is switched on in the MCP menu (off by default, then
    // nothing listens) it serves agents itself on loopback and
    // publishes agent-connection.json; tool activity and UI
    // requests arrive here as messages so changes show live.
    all.push(Subscription::run_with(
        McpServerDir {
            dir: super::update::settings::mcp_dir(state),
        },
        mcp_server_stream,
    ));
    all.push(
        iced::window::resize_events()
            .map(|(_, size)| Message::Window(crate::message::WindowMsg::Resized(size))),
    );
    all.extend(ws_subs);
    all.extend(sse_subs);
    Subscription::batch(all)
}

/// Identity + inputs for a tab's WebSocket subscription. `Hash` drives subscription
/// identity, so the stream is kept alive while a tab stays connected.
#[derive(Hash)]
struct WsConn {
    tab_id: String,
    url: String,
}

fn ws_stream(conn: &WsConn) -> impl iced::futures::Stream<Item = Message> + use<> {
    let url = conn.url.clone();
    let tab_id = conn.tab_id.clone();
    iced::stream::channel(
        256,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            use crate::services::websocket::WsEvent;
            match websocket::connect(url).await {
                Ok((handle, mut rx)) => {
                    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<String>(64);
                    let _ = output
                        .send(Message::WebSocket(WsMsg::Handshake {
                            tab_id: tab_id.clone(),
                            sender: out_tx,
                        }))
                        .await;
                    loop {
                        tokio::select! {
                            msg = out_rx.recv() => {
                                match msg {
                                    Some(m) => handle.send_text(m).await,
                                    None => break,
                                }
                            }
                            event = rx.recv() => {
                                match event {
                                    Some(WsEvent::Text(t)) => {
                                        let _ = output.send(Message::WebSocket(WsMsg::TextFrame { tab_id: tab_id.clone(), text: t })).await;
                                    }
                                    Some(WsEvent::Binary(data)) => {
                                        let _ = output.send(Message::WebSocket(WsMsg::BinaryFrame { tab_id: tab_id.clone(), data })).await;
                                    }
                                    Some(WsEvent::Disconnected) | None => {
                                        let _ = output.send(Message::WebSocket(WsMsg::Disconnected { tab_id: tab_id.clone() })).await;
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    let _ = output
                        .send(Message::WebSocket(WsMsg::Error { tab_id, error: e }))
                        .await;
                }
            }
        },
    )
}

/// Identity + inputs for a tab's SSE subscription. `Hash` drives
/// subscription identity (tab, URL, headers, connect generation), so the
/// stream is kept alive while a tab stays connected and replaced on a
/// reconnect; the client and cancel token are inputs that must not churn
/// the identity, so `Hash` is hand-written to skip them.
struct SseConn {
    tab_id: String,
    url: String,
    headers: Vec<(String, String)>,
    generation: u64,
    client: reqwest::Client,
    cancel: tokio_util::sync::CancellationToken,
}

impl std::hash::Hash for SseConn {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.tab_id.hash(state);
        self.url.hash(state);
        self.headers.hash(state);
        self.generation.hash(state);
    }
}

fn sse_stream(conn: &SseConn) -> impl iced::futures::Stream<Item = Message> + use<> {
    let client = conn.client.clone();
    let url = conn.url.clone();
    let headers = conn.headers.clone();
    let cancel = conn.cancel.clone();
    let tab_id = conn.tab_id.clone();
    let generation = conn.generation;
    iced::stream::channel(
        256,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            use crate::message::SseMsg;
            match crate::services::sse::connect_sse(client, url, headers, cancel).await {
                Ok(mut events) => {
                    let _ = output
                        .send(Message::Sse(SseMsg::Connected {
                            tab_id: tab_id.clone(),
                            generation,
                        }))
                        .await;
                    while let Some(event) = events.next().await {
                        match event {
                            Ok(event) => {
                                let sent = output
                                    .send(Message::Sse(SseMsg::EventReceived {
                                        tab_id: tab_id.clone(),
                                        generation,
                                        event,
                                    }))
                                    .await;
                                if sent.is_err() {
                                    break;
                                }
                            }
                            Err(error) => {
                                let _ = output
                                    .send(Message::Sse(SseMsg::Disconnected {
                                        tab_id: tab_id.clone(),
                                        generation,
                                        error: Some(error),
                                    }))
                                    .await;
                                return;
                            }
                        }
                    }
                    // The server closed the stream (or the user
                    // disconnected: the handler drops this because the
                    // tab's flags are already down).
                    let _ = output
                        .send(Message::Sse(SseMsg::Disconnected {
                            tab_id,
                            generation,
                            error: None,
                        }))
                        .await;
                }
                Err(error) => {
                    let _ = output
                        .send(Message::Sse(SseMsg::Disconnected {
                            tab_id,
                            generation,
                            error: Some(error),
                        }))
                        .await;
                }
            }
        },
    )
}

/// Identity + inputs for the folder watcher subscription. `Hash` drives
/// subscription identity, so the stream is kept alive while this folder
/// stays active and replaced when the user switches workspace.
#[derive(Hash)]
struct WorkspaceWatcher {
    dir: std::path::PathBuf,
    /// Bumped by the handler after a successful reload: restarting the
    /// stream re-baselines it on the just-loaded disk state, instead of
    /// re-reporting that same change every poll forever.
    generation: u64,
}

/// `(path, mtime-nanos, size)` of every collection file (YAML, legacy
/// `.bru`, `bruno.json`) under a folder, sorted — the stamp set polling
/// diffs.
fn folder_snapshot(root: &std::path::Path) -> Vec<(std::path::PathBuf, u64, u64)> {
    fn collect(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, u64, u64)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != ".git"
                    && name != ".nyawit"
                    && name != "node_modules"
                    && !name.starts_with('.')
                {
                    collect(&path, out);
                }
            } else if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml" | "bru" | "json")
            ) && let Ok(meta) = entry.metadata()
            {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos() as u64);
                out.push((path, mtime, meta.len()));
            }
        }
    }
    let mut out = Vec::new();
    collect(root, &mut out);
    out.sort();
    out
}

/// Polls a folder every ~2 s for changes made outside the app and
/// reports each confirmed change as `AppMsg::WorkspaceFilesChanged`.
///
/// A change is only reported once the same set of paths shows up on two
/// consecutive polls: our own writes pass through a brief window where
/// files changed but the write has not landed everywhere, while a real
/// external edit (or a `git pull`) is stable. While a reported change
/// stays unloaded (the handler deferred it), it is re-reported each
/// tick; the handler is responsible for not nagging about it.
fn workspace_watch_stream(
    watcher: &WorkspaceWatcher,
) -> impl iced::futures::Stream<Item = Message> + use<> {
    let dir = watcher.dir.clone();
    iced::stream::channel(
        256,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let mut last_snapshot: Option<Vec<(std::path::PathBuf, u64, u64)>> = None;
            let mut last: Vec<std::path::PathBuf> = Vec::new();
            let mut streak: u32 = 0;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                let for_poll = dir.clone();
                let polled = tokio::task::spawn_blocking(move || folder_snapshot(&for_poll)).await;
                let changed: Vec<std::path::PathBuf> = match polled {
                    Ok(snapshot) => {
                        let changed = match &last_snapshot {
                            None => Vec::new(),
                            Some(previous) => previous
                                .iter()
                                .chain(snapshot.iter())
                                .map(|(path, _, _)| path.clone())
                                .collect::<std::collections::BTreeSet<_>>()
                                .into_iter()
                                .filter(|path| {
                                    previous.iter().find(|(p, _, _)| p == path)
                                        != snapshot.iter().find(|(p, _, _)| p == path)
                                })
                                .collect(),
                        };
                        last_snapshot = Some(snapshot);
                        changed
                    }
                    Err(_) => Vec::new(),
                };
                if changed.is_empty() {
                    last.clear();
                    streak = 0;
                } else {
                    if changed == last {
                        streak += 1;
                    } else {
                        last.clone_from(&changed);
                        streak = 1;
                    }
                    if streak >= 2 {
                        let msg = Message::App(AppMsg::WorkspaceFilesChanged {
                            dir: dir.clone(),
                            changed: changed.len(),
                        });
                        if output.send(msg).await.is_err() {
                            break;
                        }
                    }
                }
            }
        },
    )
}

fn modifier_changes(event: Event, _status: event::Status, _window: window::Id) -> Option<Message> {
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        // Modifiers released while another window had focus never arrive:
        // forget them, or Shift would look stuck after an Alt+Tab.
        Event::Window(window::Event::Unfocused) => {
            Some(Message::ModifiersChanged(keyboard::Modifiers::empty()))
        }
        _ => None,
    }
}

/// Gesture-ending events for an in-progress tree press/drag (see above).
/// Looks at captured events too: a release is a release no matter which
/// widget consumed it.
fn tree_drag_events(event: Event, _status: event::Status, _window: window::Id) -> Option<Message> {
    use crate::message::SidebarMsg;
    match event {
        Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))
        | Event::Touch(iced::touch::Event::FingerLifted { .. }) => {
            Some(Message::Sidebar(SidebarMsg::ItemDragStray {
                pressed: false,
            }))
        }
        Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
            Some(Message::Sidebar(SidebarMsg::ItemDragStray {
                pressed: true,
            }))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        })
        | Event::Window(window::Event::Unfocused)
        | Event::Touch(iced::touch::Event::FingerLost { .. }) => {
            Some(Message::Sidebar(SidebarMsg::ItemDragCancel))
        }
        _ => None,
    }
}

fn tab_key(event: Event, _status: event::Status, _window_id: window::Id) -> Option<Message> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    if key != keyboard::Key::Named(keyboard::key::Named::Tab)
        || modifiers.command()
        || modifiers.alt()
    {
        return None;
    }
    let msg = if modifiers.shift() {
        crate::message::AppMsg::FocusPreviousField
    } else {
        crate::message::AppMsg::FocusNextField
    };
    Some(Message::App(msg))
}

type KeyListener = fn(Event, event::Status, window::Id) -> Option<Message>;

/// The only key handling under a modal: the modal's own widgets take the
/// keys, and the window can still be closed.
fn window_keys(event: Event, _status: event::Status, window_id: window::Id) -> Option<Message> {
    matches!(event, Event::Window(window::Event::CloseRequested)).then_some(Message::App(
        crate::message::AppMsg::WindowCloseRequested(window_id),
    ))
}

fn global_keys(event: Event, status: event::Status, window_id: window::Id) -> Option<Message> {
    if let Event::Window(window::Event::CloseRequested) = event {
        return window_keys(event, status, window_id);
    }
    // A widget took the key: a field being typed in, or the key guard.
    if status == event::Status::Captured {
        return None;
    }
    let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };

    match key.as_ref() {
        keyboard::Key::Character("p") if modifiers.command() => {
            Some(Message::Palette(PaletteMsg::Open))
        }
        keyboard::Key::Character("t") if modifiers.command() => {
            Some(Message::Request(RequestMsg::NewTab))
        }
        keyboard::Key::Character("w") if modifiers.command() => {
            Some(Message::Request(RequestMsg::CloseCurrentTab))
        }
        keyboard::Key::Character("e") if modifiers.command() => {
            Some(Message::Request(RequestMsg::ExportCurl))
        }
        // Import a curl/HTTPie command straight from the clipboard, bypassing
        // text widgets entirely: pasting megabytes into an input freezes
        // iced's shaping for minutes (see `URL_GUARD_LEN`), so huge commands
        // go through here instead of Ctrl+V. Explicit gesture, never polled.
        keyboard::Key::Character("i") if modifiers.command() => {
            Some(Message::Request(RequestMsg::ImportFromClipboard))
        }
        keyboard::Key::Character("f") if modifiers.command() && !modifiers.shift() => {
            Some(Message::Response(ResponseMsg::SearchOpen))
        }
        keyboard::Key::Character("f") if modifiers.command() && modifiers.shift() => {
            Some(Message::Palette(PaletteMsg::Open))
        }
        // Manual session save. Plain Ctrl+S stays "save request" (handled
        // in the layout's key guard); this one persists open tabs +
        // settings without touching the saved-request path.
        keyboard::Key::Character("s") if modifiers.command() && modifiers.shift() => {
            Some(Message::App(AppMsg::SaveSession))
        }
        keyboard::Key::Character("=") if modifiers.command() => {
            Some(Message::Layout(crate::message::LayoutMsg::ZoomIn))
        }
        keyboard::Key::Character("-") if modifiers.command() => {
            Some(Message::Layout(crate::message::LayoutMsg::ZoomOut))
        }
        keyboard::Key::Character("0") if modifiers.command() => {
            Some(Message::Layout(crate::message::LayoutMsg::ZoomReset))
        }
        // Cmd+Enter is handled in key_guard.rs to prevent body editors from inserting a newline.
        keyboard::Key::Character("1") if modifiers.alt() => {
            Some(Message::Request(RequestMsg::SwitchTab(0)))
        }
        keyboard::Key::Character("2") if modifiers.alt() => {
            Some(Message::Request(RequestMsg::SwitchTab(1)))
        }
        keyboard::Key::Character("3") if modifiers.alt() => {
            Some(Message::Request(RequestMsg::SwitchTab(2)))
        }
        keyboard::Key::Character("4") if modifiers.alt() => {
            Some(Message::Request(RequestMsg::SwitchTab(3)))
        }
        keyboard::Key::Character("5") if modifiers.alt() => {
            Some(Message::Request(RequestMsg::SwitchTab(4)))
        }
        keyboard::Key::Character("6") if modifiers.alt() => {
            Some(Message::Request(RequestMsg::SwitchTab(5)))
        }
        keyboard::Key::Character("7") if modifiers.alt() => {
            Some(Message::Request(RequestMsg::SwitchTab(6)))
        }
        keyboard::Key::Character("8") if modifiers.alt() => {
            Some(Message::Request(RequestMsg::SwitchTab(7)))
        }
        keyboard::Key::Character("9") if modifiers.alt() => {
            Some(Message::Request(RequestMsg::SwitchTab(8)))
        }
        // Escape cancels an in-progress sidebar rename, restoring the name
        // captured when the field opened, and closes an open tree-row menu
        // (each a no-op when there is none). A tree drag in progress is
        // cancelled by `tree_drag_events`.
        keyboard::Key::Named(keyboard::key::Named::Escape) => {
            Some(Message::Sidebar(crate::message::SidebarMsg::CancelRename))
        }
        _ => None,
    }
}

fn palette_keys(event: Event, _status: event::Status, _id: window::Id) -> Option<Message> {
    use keyboard::key::Named;
    let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    match key.as_ref() {
        keyboard::Key::Named(Named::Escape) => Some(Message::Palette(PaletteMsg::Close)),
        keyboard::Key::Named(Named::ArrowDown) => Some(Message::Palette(PaletteMsg::MoveDown)),
        keyboard::Key::Named(Named::ArrowUp) => Some(Message::Palette(PaletteMsg::MoveUp)),
        keyboard::Key::Named(Named::Enter) => Some(Message::Palette(PaletteMsg::Confirm)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use iced::keyboard::{Key, Location, Modifiers, key};

    use super::*;

    fn press(c: &str, modifiers: Modifiers) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character(c.into()),
            modified_key: Key::Character(c.into()),
            physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
            location: Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    }

    fn ctrl_w() -> Event {
        press("w", Modifiers::COMMAND)
    }

    #[test]
    fn a_key_a_field_took_is_not_a_shortcut() {
        let id = window::Id::unique();
        assert!(matches!(
            global_keys(ctrl_w(), event::Status::Ignored, id),
            Some(Message::Request(RequestMsg::CloseCurrentTab))
        ));
        assert!(global_keys(ctrl_w(), event::Status::Captured, id).is_none());
        let close = Event::Window(window::Event::CloseRequested);
        assert!(
            global_keys(close, event::Status::Captured, id).is_some(),
            "closing the window always works"
        );
    }

    /// Ctrl+F opens the response find bar unless a widget took it: a focused
    /// code editor captures it for its own search.
    #[test]
    fn ctrl_f_opens_response_search_unless_an_editor_took_it() {
        let id = window::Id::unique();
        let ctrl_f = || press("f", Modifiers::COMMAND);
        assert!(matches!(
            global_keys(ctrl_f(), event::Status::Ignored, id),
            Some(Message::Response(ResponseMsg::SearchOpen))
        ));
        assert!(global_keys(ctrl_f(), event::Status::Captured, id).is_none());
    }

    #[test]
    fn ctrl_shift_s_is_the_manual_session_save() {
        let id = window::Id::unique();
        let chord = press("s", Modifiers::COMMAND | Modifiers::SHIFT);
        assert!(matches!(
            global_keys(chord, event::Status::Ignored, id),
            Some(Message::App(AppMsg::SaveSession))
        ));
        // Plain Ctrl+S is left to the Save Request key guard.
        assert!(!matches!(
            global_keys(press("s", Modifiers::COMMAND), event::Status::Ignored, id),
            Some(Message::App(AppMsg::SaveSession))
        ));
    }

    #[test]
    fn escape_closes_the_palette_even_when_a_field_captured_it() {
        let id = window::Id::unique();
        let escape = Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(key::Named::Escape),
            modified_key: Key::Named(key::Named::Escape),
            physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
            location: Location::Standard,
            modifiers: Modifiers::empty(),
            text: None,
            repeat: false,
        });
        assert!(matches!(
            palette_keys(escape, event::Status::Captured, id),
            Some(Message::Palette(PaletteMsg::Close))
        ));
    }

    #[test]
    fn only_a_loading_active_tab_ticks() {
        let dir = crate::test_support::TempDir::new("loading-tick");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.tabs.new_tab();
        let idle = subscription(&state).units();
        state.tabs.tabs[0].is_loading = true;
        assert_eq!(
            subscription(&state).units(),
            idle,
            "a background tab's request redraws nothing"
        );
        state.tabs.active_tab_mut().is_loading = true;
        assert_eq!(subscription(&state).units(), idle + 1);
    }

    #[test]
    fn the_workspace_watcher_subscribes_only_for_a_bruno_workspace() {
        let dir = crate::test_support::TempDir::new("watcher-subscription");
        let state = crate::app::scratch_state(dir.path().to_path_buf());
        let with_manifest = subscription(&state).units();
        std::fs::remove_file(
            state
                .workspace_dir
                .join(nyawit_store::bruno_workspace::WORKSPACE_YML),
        )
        .unwrap();
        assert_eq!(
            subscription(&state).units(),
            with_manifest - 1,
            "no manifest, no watcher (booting created one, so this proves it was subscribed)"
        );
    }

    #[test]
    fn under_a_modal_only_closing_the_window_gets_through() {
        let id = window::Id::unique();
        for key in [
            ctrl_w(),
            press("t", Modifiers::COMMAND),
            press("i", Modifiers::COMMAND),
            press("1", Modifiers::ALT),
        ] {
            assert!(window_keys(key, event::Status::Ignored, id).is_none());
        }
        let close = Event::Window(window::Event::CloseRequested);
        assert!(window_keys(close, event::Status::Ignored, id).is_some());
    }
}

/// Identity for the MCP server subscription: the app-data dir whose
/// `mcp.json` holds the human's choices.
#[derive(Hash)]
struct McpServerDir {
    dir: std::path::PathBuf,
}

fn mcp_server_stream(server: &McpServerDir) -> impl iced::futures::Stream<Item = Message> + use<> {
    let dir = server.dir.clone();
    iced::stream::channel(
        256,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            // Bounded: an agent calling tools in a tight loop must not
            // queue activity messages without limit while the UI is busy.
            // Activity is a status/notification feed, so a full queue
            // drops (coalesces) the newest activity; a UI request instead
            // fails back to its caller, which can retry.
            let (tx, mut rx) = tokio::sync::mpsc::channel::<Message>(MCP_QUEUE_CAPACITY);
            let activity_tx = tx.clone();
            let on_activity: nyawit_commands::ActivityHandler =
                std::sync::Arc::new(move |activity| {
                    let _ = activity_tx.try_send(Message::App(AppMsg::McpAgentActivity {
                        tool: activity.tool,
                        ok: activity.ok,
                        mutating: activity.mutating,
                        agent: activity.agent,
                        collection: activity.collection,
                    }));
                });
            let ui_tx = tx.clone();
            let ui: nyawit_commands::UiHandler = std::sync::Arc::new(move |request| {
                let (reply, rx) = nyawit_commands::UiReply::new();
                ui_tx
                    .try_send(Message::App(AppMsg::McpUiRequest {
                        method: request.method,
                        collection: request.collection,
                        reply,
                    }))
                    .map_err(|e| match e {
                        tokio::sync::mpsc::error::TrySendError::Full(_) => {
                            "the Nyawit API window is busy; retry the UI request".to_owned()
                        }
                        tokio::sync::mpsc::error::TrySendError::Closed(_) => {
                            "the Nyawit API window is closing".to_owned()
                        }
                    })?;
                rx.recv_timeout(std::time::Duration::from_secs(60))
                    .map_err(|_| "the window did not answer in time".to_owned())?
            });
            // AI access is off by default: nothing listens until
            // the human turns it on in the MCP menu. The config is
            // polled so flipping the switch starts the server and
            // flipping it back stops it, live, in this window.
            let mut running: Option<nyawit_commands::GuiServer> = None;
            loop {
                let may_run = nyawit_commands::server_may_run(&dir);
                match (&running, may_run) {
                    (None, true) => {
                        match nyawit_commands::start_gui_server(
                            dir.clone(),
                            ui.clone(),
                            on_activity.clone(),
                        ) {
                            Ok(server) => {
                                let url = server.url.clone();
                                running = Some(server);
                                if output
                                    .send(Message::App(AppMsg::McpServerStarted(url)))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(e) => {
                                eprintln!("nyawit: MCP server could not start: {e}");
                            }
                        }
                    }
                    (Some(server), false) => {
                        server.stop();
                        running = None;
                        if output
                            .send(Message::App(AppMsg::McpServerStopped))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    _ => {}
                }
                tokio::select! {
                    message = rx.recv() => {
                        let Some(message) = message else { break };
                        // Drain whatever else is already pending and
                        // coalesce consecutive identical activity, so a
                        // burst of the same tool call reaches the UI once.
                        let mut batch = vec![message];
                        while let Ok(message) = rx.try_recv() {
                            batch.push(message);
                        }
                        let mut closed = false;
                        for message in coalesce_mcp_activity(batch) {
                            if output.send(message).await.is_err() {
                                closed = true;
                                break;
                            }
                        }
                        if closed {
                            break;
                        }
                    }
                    () = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
                }
            }
            if let Some(server) = running {
                server.stop();
            }
        },
    )
}

/// Pending MCP messages (agent activity + UI requests) kept for the UI.
const MCP_QUEUE_CAPACITY: usize = 256;

/// Collapses consecutive identical agent-activity messages into one.
/// UI requests are never dropped here: each carries a reply channel a
/// caller is blocked on.
fn coalesce_mcp_activity(batch: Vec<Message>) -> Vec<Message> {
    let mut coalesced: Vec<Message> = Vec::with_capacity(batch.len());
    for message in batch {
        let duplicate = matches!(
            (coalesced.last(), &message),
            (
                Some(Message::App(AppMsg::McpAgentActivity {
                    tool: tool_a,
                    ok: ok_a,
                    mutating: mutating_a,
                    agent: agent_a,
                    collection: collection_a,
                })),
                Message::App(AppMsg::McpAgentActivity {
                    tool: tool_b,
                    ok: ok_b,
                    mutating: mutating_b,
                    agent: agent_b,
                    collection: collection_b,
                }),
            ) if tool_a == tool_b
                && ok_a == ok_b
                && mutating_a == mutating_b
                && agent_a == agent_b
                && collection_a == collection_b
        );
        if !duplicate {
            coalesced.push(message);
        }
    }
    coalesced
}

#[cfg(test)]
mod mcp_queue_tests {
    use super::*;

    fn activity(tool: &str) -> Message {
        Message::App(AppMsg::McpAgentActivity {
            tool: tool.to_owned(),
            ok: true,
            mutating: false,
            agent: Some("agent".to_owned()),
            collection: None,
        })
    }

    #[test]
    fn consecutive_identical_activity_coalesces() {
        let batch = vec![
            activity("request.list"),
            activity("request.list"),
            activity("request.get"),
            activity("request.list"),
        ];
        assert_eq!(coalesce_mcp_activity(batch).len(), 3);
    }
}
