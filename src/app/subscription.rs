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

    // Autosave only while there is actually something new to save.
    //
    // This timer used to run unconditionally and `persist_session` re-serialised
    // every tab on each tick — including a full `content()` copy of all four
    // code editors per tab — plus a SQLite write, every 3 seconds forever, even
    // with the app sitting completely idle. Gating on the dirty flag lets a
    // quiescent app go genuinely idle. `AppMsg::WindowCloseRequested` still
    // persists on exit, so nothing is lost by not polling.
    if state.session_dirty {
        all.push(
            iced::time::every(std::time::Duration::from_millis(250))
                .map(|_| Message::App(crate::message::AppMsg::AutoSaveSession)),
        );
    }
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
    if state.tabs.active_tab().is_loading {
        all.push(
            iced::time::every(std::time::Duration::from_millis(100))
                .map(|_| Message::App(crate::message::AppMsg::SpinnerTick)),
        );
    }
    // Live watcher for the workspace folder: external edits (another
    // editor, a terminal `git pull`) otherwise only appear on the next
    // open/switch. Subscribed whenever the active folder is a file
    // workspace; the stream itself polls every ~2 s and reports confirmed
    // changes — the handler decides whether reloading is safe right now.
    // Deliberately not gated on dialogs: dropping this subscription under
    // a dialog would restart the stream afterwards, and reopening the
    // file workspace refreshes its index, silently consuming the very
    // change that should reload. Deferral lives in the handler instead.
    if nyawit_store::file_workspace::FileWorkspace::is_workspace(&state.workspace_dir) {
        all.push(Subscription::run_with(
            WorkspaceWatcher {
                dir: state.workspace_dir.clone(),
            },
            workspace_watch_stream,
        ));
    }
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

/// Identity + inputs for the workspace-folder watcher subscription. `Hash`
/// drives subscription identity, so the stream (and the open file
/// workspace it holds) is kept alive while this workspace stays active
/// and replaced when the user switches to another one.
#[derive(Hash)]
struct WorkspaceWatcher {
    dir: std::path::PathBuf,
}

/// Polls the workspace folder every ~2 s for changes made outside the app
/// and reports each confirmed change as `AppMsg::WorkspaceFilesChanged`.
///
/// The stream holds one opened `FileWorkspace` for its whole life: polling
/// a fresh instance would be useless, because `open` refreshes the index,
/// consuming exactly the divergence `poll_changes` reports. Holding the
/// instance keeps it stale in the right way — until the handler reloads
/// (which reopens and refreshes) or the app itself writes through
/// `sync_from` (whose final refresh brings the index back in step, so our
/// own autosave writes never look like external edits).
///
/// A change is only reported once the same set of paths shows up on two
/// consecutive polls. Our own writes pass through a brief window where
/// the files already changed but the index refresh has not landed; that
/// transient divergence is gone by the next poll, while a real external
/// edit (or a `git pull`) is stable. While a reported change stays
/// unloaded (the handler deferred it), it is re-reported each tick; the
/// handler is responsible for not nagging about it.
fn workspace_watch_stream(
    watcher: &WorkspaceWatcher,
) -> impl iced::futures::Stream<Item = Message> + use<> {
    let dir = watcher.dir.clone();
    iced::stream::channel(
        256,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            use nyawit_store::file_workspace::FileWorkspace;

            let mut files: Option<FileWorkspace> = None;
            let mut last: Vec<std::path::PathBuf> = Vec::new();
            let mut streak: u32 = 0;
            let mut warned = false;
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                let for_open = dir.clone();
                let taken = files.take();
                // The scan and index queries are blocking I/O; keep them
                // off the async runtime. The workspace itself moves into
                // the blocking task and back out, so it stays the same
                // (stale-index) instance across polls.
                let polled = tokio::task::spawn_blocking(move || -> (Option<FileWorkspace>, Result<Vec<std::path::PathBuf>, String>) {
                    let mut files = taken;
                    if files.is_none() {
                        match FileWorkspace::open(&for_open, "Workspace") {
                            Ok(opened) => files = Some(opened),
                            Err(e) => return (None, Err(e.to_string())),
                        }
                    }
                    let result = files
                        .as_ref()
                        .expect("just opened above")
                        .poll_changes()
                        .map_err(|e| e.to_string());
                    (files, result)
                })
                .await;
                let (back, result) = match polled {
                    Ok(pair) => pair,
                    // The blocking task died; drop the instance and reopen
                    // (and re-baseline) on the next tick.
                    Err(_) => (None, Err("the workspace poll didn't finish".to_owned())),
                };
                files = back;
                match result {
                    Ok(changed) if changed.is_empty() => {
                        last.clear();
                        streak = 0;
                        warned = false;
                    }
                    Ok(changed) => {
                        warned = false;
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
                    Err(e) => {
                        // Require re-confirmation after an unreadable
                        // poll, and say so once, not every 2 s.
                        streak = 0;
                        if !warned {
                            log::warn!("watching the workspace folder for changes: {e}");
                            warned = true;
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

    // Press-to-capture (Settings → Shortcuts) claims the press first, so
    // the key being captured never also fires the action it names.
    if let Some(message) = crate::ui::layout::capture_keybinding(&key, modifiers) {
        return Some(message);
    }
    // The rebindable actions handled here (the rest live in the key
    // guard's shortcut map) match the chord in force for their id; a
    // rebound press is taken before the stock match below, and each stock
    // arm stands only while its id has no override. Ctrl+P and
    // Ctrl+Shift+F stay as stock palette aliases alongside the rebound
    // chord, like the PageDown/PageUp tab aliases.
    let bindings = crate::ui::layout::active_keybindings();
    if let Some(pressed) = crate::ui::settings::shortcuts::chord_from_key(&key, modifiers) {
        let bound = |id: &str| {
            crate::ui::settings::shortcuts::effective_chord(&bindings, id)
                .is_some_and(|chord| chord == pressed)
        };
        if bound("new_tab") {
            return Some(Message::Request(RequestMsg::NewTab));
        }
        if bound("close_tab") {
            return Some(Message::Request(RequestMsg::CloseCurrentTab));
        }
        if bound("copy_as_curl") {
            return Some(Message::Request(RequestMsg::ExportCurl));
        }
        if bound("import_curl") {
            return Some(Message::Request(RequestMsg::ImportFromClipboard));
        }
        if bound("find_in_response") {
            return Some(Message::Response(ResponseMsg::SearchOpen));
        }
        if bound("command_palette") {
            return Some(Message::Palette(PaletteMsg::Open));
        }
    }

    match key.as_ref() {
        keyboard::Key::Character("p") if modifiers.command() => {
            Some(Message::Palette(PaletteMsg::Open))
        }
        keyboard::Key::Character("t")
            if modifiers.command() && !bindings.contains_key("new_tab") =>
        {
            Some(Message::Request(RequestMsg::NewTab))
        }
        keyboard::Key::Character("w")
            if modifiers.command() && !bindings.contains_key("close_tab") =>
        {
            Some(Message::Request(RequestMsg::CloseCurrentTab))
        }
        keyboard::Key::Character("e")
            if modifiers.command() && !bindings.contains_key("copy_as_curl") =>
        {
            Some(Message::Request(RequestMsg::ExportCurl))
        }
        // Import a curl/HTTPie command straight from the clipboard, bypassing
        // text widgets entirely: pasting megabytes into an input freezes
        // iced's shaping for minutes (see `URL_GUARD_LEN`), so huge commands
        // go through here instead of Ctrl+V. Explicit gesture, never polled.
        keyboard::Key::Character("i")
            if modifiers.command() && !bindings.contains_key("import_curl") =>
        {
            Some(Message::Request(RequestMsg::ImportFromClipboard))
        }
        keyboard::Key::Character("f")
            if modifiers.command()
                && !modifiers.shift()
                && !bindings.contains_key("find_in_response") =>
        {
            Some(Message::Response(ResponseMsg::SearchOpen))
        }
        keyboard::Key::Character("f") if modifiers.command() && modifiers.shift() => {
            Some(Message::Palette(PaletteMsg::Open))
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
    fn only_a_loading_active_tab_ticks() {
        let dir = crate::test_support::TempDir::new("loading-tick");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        state.tabs.reveal_active();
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
    fn the_workspace_watcher_subscribes_only_for_a_file_workspace() {
        let dir = crate::test_support::TempDir::new("watcher-subscription");
        let state = crate::app::scratch_state(dir.path().to_path_buf());
        let with_manifest = subscription(&state).units();
        std::fs::remove_file(
            state
                .workspace_dir
                .join(nyawit_store::file_workspace::MANIFEST_FILE),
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
