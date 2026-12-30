use futures_util::SinkExt as _;
use iced::event::{self, Event};
use iced::{Subscription, keyboard, window};

use crate::{
    message::{AppMsg, Message, PaletteMsg, RequestMsg, ResponseMsg, WsMsg},
    services::websocket,
};

use super::AppState;

/// Filesystem-derived inputs of [`subscription`], cached across calls.
/// iced asks for the subscription on every frame; uncached, that read
/// and YAML-parsed `workspace.yml`, re-read an environment variable and
/// rebuilt the deduplicated watcher-root set (cloning every folder
/// path) sixty times a second.
#[derive(Default)]
pub(crate) struct SubscriptionCache {
    /// `(workspace dir, manifest mtime-nanos, manifest size, verdict)`.
    /// The manifest is stat'ed per call (one syscall) but only read and
    /// parsed when its stamp changes, so an externally created or
    /// removed manifest is still picked up at once.
    workspace: Option<(std::path::PathBuf, u64, u64, bool)>,
    /// `(fingerprint of folder collections + workspace dir, roots
    /// outside the workspace, deduplicated)`.
    folder_roots: Option<(u64, Vec<std::path::PathBuf>)>,
    /// `(data dir, MCP state dir)`: the environment override is read
    /// once per data dir, not per frame.
    mcp_dir: Option<(std::path::PathBuf, std::path::PathBuf)>,
}

impl SubscriptionCache {
    fn is_workspace(&mut self, dir: &std::path::Path) -> bool {
        let manifest = dir.join(nyawit_store::bruno_workspace::WORKSPACE_YML);
        let (mtime, size) = std::fs::metadata(&manifest).map_or((0, 0), |meta| {
            (
                meta.modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos() as u64),
                meta.len(),
            )
        });
        if let Some((cached_dir, cached_mtime, cached_size, verdict)) = &self.workspace
            && cached_dir == dir
            && *cached_mtime == mtime
            && *cached_size == size
        {
            return *verdict;
        }
        let verdict = nyawit_store::bruno_workspace::is_workspace(dir);
        self.workspace = Some((dir.to_path_buf(), mtime, size, verdict));
        verdict
    }

    fn folder_roots(&mut self, state: &AppState) -> Vec<std::path::PathBuf> {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        state.workspace_dir.hash(&mut hasher);
        // HashMap iteration order is stable for an unchanged map, and a
        // spurious fingerprint change only costs one rebuild.
        for (id, root) in &state.folder_collections {
            id.hash(&mut hasher);
            root.hash(&mut hasher);
        }
        let fingerprint = hasher.finish();
        if let Some((cached, roots)) = &self.folder_roots
            && *cached == fingerprint
        {
            return roots.clone();
        }
        let roots: Vec<std::path::PathBuf> = state
            .folder_collections
            .values()
            .filter(|root| !root.starts_with(&state.workspace_dir))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        self.folder_roots = Some((fingerprint, roots.clone()));
        roots
    }

    fn mcp_dir(&mut self, state: &AppState) -> std::path::PathBuf {
        if let Some((data_dir, dir)) = &self.mcp_dir
            && *data_dir == state.data_dir
        {
            return dir.clone();
        }
        let dir = super::update::settings::mcp_dir(state);
        self.mcp_dir = Some((state.data_dir.clone(), dir.clone()));
        dir
    }
}

pub(crate) fn subscription(state: &AppState) -> Subscription<Message> {
    crate::ui::settings::shortcuts::set_active_state(
        &state.keybindings,
        state.keybinding_capture.as_deref(),
    );
    let keys: KeyListener = if state.modal_open() {
        window_keys
    } else {
        global_keys
    };
    let global = event::listen_with(keys);
    let mut kbd_parts = vec![global];
    if state.palette_open {
        kbd_parts.push(event::listen_with(palette_keys));
    }
    if state.keybinding_capture.is_some() {
        kbd_parts.push(event::listen_with(capture_keys));
    }
    let kbd = Subscription::batch(kbd_parts);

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
                    headers: t.ws.headers.clone(),
                    subprotocols: t
                        .ws
                        .subprotocols_input
                        .split(',')
                        .map(|p| p.trim().to_owned())
                        .filter(|p| !p.is_empty())
                        .collect(),
                    network: t.ws.network.clone(),
                },
                ws_stream,
            )
        })
        .collect();

    // One subscription per tab with a live SSE stream, mirroring the
    // WebSocket subscriptions above. The HTTP client is cloned in only for
    // tabs that actually stream; a client that failed to build was already
    // reported as an error at Connect, so such a tab has no subscription.
    let sse_client = state
        .tabs
        .tabs
        .iter()
        .any(|t| t.sse.connecting || t.sse.connected)
        .then(|| state.http().ok().cloned())
        .flatten();
    let sse_subs: Vec<_> = state
        .tabs
        .tabs
        .iter()
        .filter(|t| t.sse.connecting || t.sse.connected)
        .filter_map(|t| {
            sse_client.clone().map(|client| {
                Subscription::run_with(
                    SseConn {
                        tab_id: t.id.clone(),
                        url: t.sse.url.clone(),
                        headers: t.sse.headers.clone(),
                        method: t.sse.method.clone(),
                        body: t.sse.body.clone(),
                        content_type: t.sse.content_type.clone(),
                        generation: t.sse.generation,
                        client,
                        cancel: t.sse.cancel.clone().unwrap_or_default(),
                    },
                    sse_stream,
                )
            })
        })
        .collect();

    // One subscription per tab with a live GraphQL subscription, mirroring
    // the SSE subscriptions above. The captured spec is the input; the
    // cancel token must not churn the identity, so `Hash` skips it.
    let gql_subs: Vec<_> = state
        .tabs
        .tabs
        .iter()
        .filter(|t| t.gql_sub.active)
        .filter_map(|t| {
            t.gql_sub.spec.clone().map(|spec| {
                Subscription::run_with(
                    GqlSubConn {
                        tab_id: t.id.clone(),
                        generation: t.gql_sub.generation,
                        spec,
                        cancel: t.gql_sub.cancel.clone().unwrap_or_default(),
                    },
                    gql_sub_stream,
                )
            })
        })
        .collect();

    // Modifier changes are rare (a Shift press, not every key), and knowing
    // Shift is what lets a click extend a text selection — see
    // `update::shift_click_extends_selection`.
    let mut all = vec![kbd, event::listen_with(modifier_changes)];

    // Session autosave: while edits wait for it, a slow tick writes the
    // session snapshot alone (tabs + settings, never workspace/request
    // files — those still save manually, Ctrl+Shift+S / palette, see
    // `global_keys`), so unsaved tabs survive the process being killed
    // and not just the exit flush. The old autosave tick ran every
    // 250 ms and re-serialised every tab — a full `content()` copy of
    // all four code editors per tab — plus a SQLite write, for as long
    // as the dirty flag stood, and deny-list dirty marking set that
    // flag for all kinds of non-edits. This one is subscribed only
    // while `session_autosave_pending` holds (set with the dirty flag,
    // cleared by the tick's write), so it serializes once per batch of
    // edits, at most every few seconds, and costs nothing while idle
    // or while only a manual save is owed.
    if state.session_autosave_pending {
        all.push(
            iced::time::every(std::time::Duration::from_secs(5))
                .map(|_| Message::App(AppMsg::SessionAutosaveTick)),
        );
    }
    if let Some(store) = &state.store {
        all.push(store.failures());
    }
    // Always subscribed: a rebound focus chord must work even while a
    // code editor has focus; the stock Tab chords are excluded there by
    // `tab_key` checking the editor flag mirrored below.
    set_code_editor_focused(code_editor_focused);
    set_context_menu_open(state.sidebar.context_menu.is_some());
    all.push(event::listen_with(tab_key));
    all.push(event::listen_with(file_drop_events));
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
    // Hourly extension auto-update tick; the handler applies the
    // core due-interval (6h), so most ticks fetch nothing.
    all.push(
        iced::time::every(std::time::Duration::from_secs(60 * 60))
            .map(|_| Message::Sidebar(crate::message::SidebarMsg::ExtensionAutoUpdateTick)),
    );
    // While the Extensions panel is open, re-fetch catalogs every 5 minutes
    // so newly published store releases appear without clicking Refresh.
    if state.sidebar.panel == crate::message::SidebarPanel::Extensions {
        all.push(
            iced::time::every(std::time::Duration::from_secs(5 * 60)).map(|_| {
                Message::Sidebar(crate::message::SidebarMsg::ExtensionCatalogRefreshAsked)
            }),
        );
    }
    if !state.sidebar.extension_dev_watchers.is_empty() {
        all.push(
            iced::time::every(std::time::Duration::from_secs(2))
                .map(|_| Message::Sidebar(crate::message::SidebarMsg::ExtensionLocalPollTick)),
        );
    }
    if state.boot_loading
        || state.tabs.active_tab().is_loading
        || !state.lazy.loading_groups.is_empty()
        || state
            .scenario_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.running)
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
    let (is_workspace, folder_roots, mcp_dir) = {
        let mut cache = state.subscription_cache.borrow_mut();
        (
            cache.is_workspace(&state.workspace_dir),
            cache.folder_roots(state),
            cache.mcp_dir(state),
        )
    };
    if is_workspace {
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
    for root in folder_roots {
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
        McpServerDir { dir: mcp_dir },
        mcp_server_stream,
    ));
    all.push(
        iced::window::resize_events()
            .map(|(_, size)| Message::Window(crate::message::WindowMsg::Resized(size))),
    );
    all.extend(ws_subs);
    all.extend(sse_subs);
    all.extend(gql_subs);
    Subscription::batch(all)
}

/// Identity + inputs for a tab's WebSocket subscription. `Hash` drives subscription
/// identity, so the stream is kept alive while a tab stays connected.
#[derive(Hash)]
struct WsConn {
    tab_id: String,
    url: String,
    headers: Vec<(String, String)>,
    subprotocols: Vec<String>,
    network: nyawit_http::websocket::WsNetworkOptions,
}

fn ws_stream(conn: &WsConn) -> impl iced::futures::Stream<Item = Message> + use<> {
    let url = conn.url.clone();
    let headers = conn.headers.clone();
    let subprotocols = conn.subprotocols.clone();
    let network = conn.network.clone();
    let tab_id = conn.tab_id.clone();
    iced::stream::channel(
        256,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            use crate::services::websocket::{WsEvent, WsOptions};
            let options = WsOptions {
                headers,
                subprotocols,
                network,
                ..WsOptions::default()
            };
            let (handle, mut rx) = match websocket::connect_with_options(url, options).await {
                Ok(pair) => pair,
                Err(error) => {
                    let _ = output
                        .send(Message::WebSocket(WsMsg::Error { tab_id, error }))
                        .await;
                    return;
                }
            };
            let (out_tx, mut out_rx) =
                tokio::sync::mpsc::channel::<nyawit_http::websocket::WsOutgoing>(64);
            loop {
                tokio::select! {
                    msg = out_rx.recv() => {
                        match msg {
                            Some(frame) => {
                                // Bounded queue in the engine: a full
                                // queue back-pressures here instead of
                                // buffering without limit. During a
                                // reconnect the frame waits in the queue.
                                // The result settles the pending feed
                                // entry, so "sent" is only claimed once
                                // the frame is really queued to write.
                                let is_close = matches!(
                                    frame,
                                    nyawit_http::websocket::WsOutgoing::Close { .. }
                                );
                                let ok = match frame {
                                    nyawit_http::websocket::WsOutgoing::Text(text) => {
                                        handle.send_text(text).await
                                    }
                                    nyawit_http::websocket::WsOutgoing::Binary(data) => {
                                        handle.send_binary(data).await
                                    }
                                    nyawit_http::websocket::WsOutgoing::Close {
                                        code,
                                        reason,
                                    } => handle.close(code, reason).await,
                                };
                                if !is_close {
                                    let _ = output
                                        .send(Message::WebSocket(WsMsg::SendSettled {
                                            tab_id: tab_id.clone(),
                                            ok,
                                        }))
                                        .await;
                                }
                            }
                            None => break,
                        }
                    }
                    event = rx.recv() => {
                        match event {
                            Some(WsEvent::Connected { protocol, .. }) => {
                                // First connect and every reconnect:
                                // the outgoing sender never changes,
                                // the handshake just (re)opens the tab
                                // and clears any reconnecting notice.
                                let _ = output
                                    .send(Message::WebSocket(WsMsg::Handshake {
                                        tab_id: tab_id.clone(),
                                        sender: out_tx.clone(),
                                        protocol,
                                    }))
                                    .await;
                            }
                            Some(WsEvent::Text(t)) => {
                                let _ = output.send(Message::WebSocket(WsMsg::TextFrame { tab_id: tab_id.clone(), text: t })).await;
                            }
                            Some(WsEvent::Binary(data)) => {
                                let _ = output.send(Message::WebSocket(WsMsg::BinaryFrame { tab_id: tab_id.clone(), data })).await;
                            }
                            Some(WsEvent::Reconnecting { attempt, delay, reason }) => {
                                let _ = output.send(Message::WebSocket(WsMsg::Reconnecting {
                                    tab_id: tab_id.clone(),
                                    attempt,
                                    delay_ms: u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                                    reason,
                                })).await;
                            }
                            Some(WsEvent::Disconnected { error, .. }) => {
                                match error {
                                    Some(error) => {
                                        let _ = output.send(Message::WebSocket(WsMsg::Error { tab_id: tab_id.clone(), error })).await;
                                    }
                                    None => {
                                        let _ = output.send(Message::WebSocket(WsMsg::Disconnected { tab_id: tab_id.clone() })).await;
                                    }
                                }
                                break;
                            }
                            None => {
                                let _ = output.send(Message::WebSocket(WsMsg::Disconnected { tab_id: tab_id.clone() })).await;
                                break;
                            }
                        }
                    }
                }
            }
            handle.cancel();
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
    method: String,
    body: Option<Vec<u8>>,
    content_type: Option<String>,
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
    let method = conn.method.clone();
    let body = conn.body.clone();
    let content_type = conn.content_type.clone();
    let cancel = conn.cancel.clone();
    let tab_id = conn.tab_id.clone();
    let generation = conn.generation;
    iced::stream::channel(
        256,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            use crate::message::SseMsg;
            use crate::services::sse::SseStreamEvent;
            let mut events = crate::services::sse::connect_sse_reconnecting(
                client,
                url,
                headers,
                method,
                body,
                content_type,
                cancel,
            );
            while let Some(event) = events.recv().await {
                let message = match event {
                    SseStreamEvent::Connected { .. } => Message::Sse(SseMsg::Connected {
                        tab_id: tab_id.clone(),
                        generation,
                    }),
                    SseStreamEvent::Event(event) => Message::Sse(SseMsg::EventReceived {
                        tab_id: tab_id.clone(),
                        generation,
                        event,
                    }),
                    SseStreamEvent::Reconnecting {
                        attempt,
                        delay,
                        reason,
                    } => Message::Sse(SseMsg::Reconnecting {
                        tab_id: tab_id.clone(),
                        generation,
                        attempt,
                        delay_ms: u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                        reason,
                    }),
                    SseStreamEvent::Notice(text) => Message::Sse(SseMsg::Notice {
                        tab_id: tab_id.clone(),
                        generation,
                        text,
                    }),
                    SseStreamEvent::Ended { error } => Message::Sse(SseMsg::Disconnected {
                        tab_id: tab_id.clone(),
                        generation,
                        error,
                    }),
                };
                if output.send(message).await.is_err() {
                    break;
                }
            }
        },
    )
}

/// Identity + inputs for a tab's GraphQL subscription. `Hash` drives
/// subscription identity (tab + run generation; the spec is captured per
/// generation), so the stream is kept alive while the run is live and
/// replaced on a fresh Subscribe.
struct GqlSubConn {
    tab_id: String,
    generation: u64,
    spec: nyawit_http::graphql_ws::GqlSubscriptionSpec,
    cancel: tokio_util::sync::CancellationToken,
}

impl std::hash::Hash for GqlSubConn {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.tab_id.hash(state);
        self.generation.hash(state);
    }
}

fn gql_sub_stream(conn: &GqlSubConn) -> impl iced::futures::Stream<Item = Message> + use<> {
    let spec = conn.spec.clone();
    let cancel = conn.cancel.clone();
    let tab_id = conn.tab_id.clone();
    let generation = conn.generation;
    iced::stream::channel(
        256,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            use crate::message::GqlSubMsg;
            let (events, mut event_rx) = tokio::sync::mpsc::channel(256);
            let run = tokio::spawn(nyawit_http::graphql_ws::run(spec, cancel, events));
            while let Some(event) = event_rx.recv().await {
                let sent = output
                    .send(Message::GraphQLSub(GqlSubMsg::Event {
                        tab_id: tab_id.clone(),
                        generation,
                        event,
                    }))
                    .await;
                if sent.is_err() {
                    break;
                }
            }
            run.abort();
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

/// Incremental folder watcher: what changed under a root since the
/// last poll, without rescanning the whole tree every two seconds.
///
/// The old poll recursively listed every directory, sorted every
/// collection file and diffed the two snapshots with a linear search
/// per path — O(n²) string comparisons plus a full walk, per watcher,
/// forever, however large the workspace. This keeps the stamp of every
/// known file and directory instead: a poll stats the known files
/// (content edits do not move a directory's mtime) and only lists
/// directories whose own mtime moved, which is exactly when entries
/// were created, deleted or renamed inside them.
struct FolderWatch {
    root: std::path::PathBuf,
    /// Collection file -> `(mtime-nanos, size, content hash)`.
    /// The hash catches an edit that preserves mtime+size
    /// (`touch -r`, a coarse filesystem clock), checked on a
    /// rotating slice each poll so no poll reads the whole tree.
    files: std::collections::HashMap<std::path::PathBuf, (u64, u64, Option<String>)>,
    hash_cursor: usize,
    /// Directories seen at the last poll.
    dirs: std::collections::HashMap<std::path::PathBuf, u64>,
    /// The first poll only baselines; it reports nothing.
    baselined: bool,
    /// Paths changed since the last report, held until a poll finds no
    /// further change: our own writes pass through a brief window where
    /// files changed but the write has not landed everywhere, while a
    /// real external edit (or a `git pull`) goes quiet.
    pending: std::collections::HashSet<std::path::PathBuf>,
}

fn stamp(meta: &std::fs::Metadata) -> (u64, u64) {
    (
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64),
        meta.len(),
    )
}

fn watched_file(path: &std::path::Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("yml" | "yaml" | "bru" | "json")
    )
}

fn skipped_dir(name: &str) -> bool {
    name == ".git" || name == ".nyawit" || name == "node_modules" || name.starts_with('.')
}

impl FolderWatch {
    fn new(root: std::path::PathBuf) -> Self {
        Self {
            root,
            files: std::collections::HashMap::new(),
            hash_cursor: 0,
            dirs: std::collections::HashMap::new(),
            baselined: false,
            pending: std::collections::HashSet::new(),
        }
    }

    /// One poll. Returns `Some(changed)` once a change has been seen
    /// and the next poll found the tree quiet again — the confirmed
    /// external edit the handler reloads for.
    fn poll(&mut self) -> Option<usize> {
        let mut changed: std::collections::HashSet<std::path::PathBuf> =
            std::collections::HashSet::new();

        // Known files: stat each; a vanished or restamped file changed.
        let mut known: Vec<std::path::PathBuf> = self.files.keys().cloned().collect();
        known.sort();
        // Rotating hash slice: every known file is content-checked
        // about every 15 polls (~30 s), a few files per poll.
        let slice = (known.len() / 15).max(8).min(known.len().max(1));
        let hash_paths: std::collections::HashSet<std::path::PathBuf> = if known.is_empty() {
            Default::default()
        } else {
            (0..slice)
                .map(|i| known[(self.hash_cursor + i) % known.len()].clone())
                .collect()
        };
        self.hash_cursor = self.hash_cursor.wrapping_add(slice);
        for path in known {
            match std::fs::metadata(&path) {
                Ok(meta) => {
                    let (mtime, size) = stamp(&meta);
                    let previous = self.files.get(&path).cloned();
                    let stamp_changed = previous.as_ref().is_none_or(|(old_mtime, old_size, _)| {
                        (*old_mtime, *old_size) != (mtime, size)
                    });
                    let mut hash = previous.and_then(|(_, _, hash)| hash);
                    if (stamp_changed || hash_paths.contains(&path) || hash.is_none())
                        && size <= 4 * 1024 * 1024
                        && let Ok(bytes) = std::fs::read(&path)
                    {
                        let now_hash = nyawit_core::auth_sign::sha256_hex(&bytes);
                        if let Some(old_hash) = &hash
                            && *old_hash != now_hash
                            && !stamp_changed
                        {
                            changed.insert(path.clone());
                        }
                        hash = Some(now_hash);
                    }
                    if stamp_changed {
                        changed.insert(path.clone());
                    }
                    self.files.insert(path, (mtime, size, hash));
                }
                Err(_) => {
                    self.files.remove(&path);
                    changed.insert(path);
                }
            }
        }

        // Directories: list every one, every poll. Gating the listing on
        // the directory's mtime missed new folders where that timestamp
        // is coarse or delayed (Windows), so a created folder could stay
        // invisible forever; listing is cheap at this poll rate and the
        // skipped trees (.git, node_modules) stay out.
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                self.dirs.remove(&dir);
                continue;
            };
            self.dirs.insert(dir.clone(), 0);
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() {
                    if !skipped_dir(&name) {
                        stack.push(path);
                    }
                } else if watched_file(&path)
                    && let Ok(meta) = entry.metadata()
                    && !self.files.contains_key(&path)
                {
                    let (mtime, size) = stamp(&meta);
                    let hash = if size <= 4 * 1024 * 1024 {
                        std::fs::read(&path)
                            .ok()
                            .map(|bytes| nyawit_core::auth_sign::sha256_hex(&bytes))
                    } else {
                        None
                    };
                    self.files.insert(path.clone(), (mtime, size, hash));
                    if self.baselined {
                        changed.insert(path);
                    }
                }
            }
        }
        // Forget directories that no longer exist.
        self.dirs.retain(|dir, _| dir.exists());

        if !self.baselined {
            self.baselined = true;
            return None;
        }
        if changed.is_empty() {
            if self.pending.is_empty() {
                None
            } else {
                let count = self.pending.len();
                self.pending.clear();
                Some(count)
            }
        } else {
            self.pending.extend(changed);
            None
        }
    }
}

/// Polls a folder every ~2 s for changes made outside the app and
/// reports each confirmed change as `AppMsg::WorkspaceFilesChanged`.
/// While a reported change stays unloaded (the handler deferred it),
/// the handler re-checks on its own; the watcher itself reports each
/// quiet-after-change once.
fn workspace_watch_stream(
    watcher: &WorkspaceWatcher,
) -> impl iced::futures::Stream<Item = Message> + use<> {
    let dir = watcher.dir.clone();
    iced::stream::channel(
        256,
        move |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let mut watch = FolderWatch::new(dir.clone());
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                // The poll stats files; keep it off the async workers.
                // FolderWatch moves into the blocking task and back.
                let mut taken = std::mem::replace(&mut watch, FolderWatch::new(dir.clone()));
                let (returned, confirmed) = match tokio::task::spawn_blocking(move || {
                    let confirmed = taken.poll();
                    (taken, confirmed)
                })
                .await
                {
                    Ok(pair) => pair,
                    Err(_) => (FolderWatch::new(dir.clone()), None),
                };
                watch = returned;
                if let Some(changed) = confirmed {
                    let msg = Message::App(AppMsg::WorkspaceFilesChanged {
                        dir: dir.clone(),
                        changed,
                    });
                    if output.send(msg).await.is_err() {
                        break;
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
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
            if crate::ui::settings::shortcuts::active_matches("close_dialog", &key, modifiers) =>
        {
            Some(Message::Sidebar(SidebarMsg::ItemDragCancel))
        }
        Event::Window(window::Event::Unfocused)
        | Event::Touch(iced::touch::Event::FingerLost { .. }) => {
            Some(Message::Sidebar(SidebarMsg::ItemDragCancel))
        }
        _ => None,
    }
}

thread_local! {
    static CODE_EDITOR_FOCUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CONTEXT_MENU_OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn set_context_menu_open(open: bool) {
    CONTEXT_MENU_OPEN.with(|flag| flag.set(open));
}

fn set_code_editor_focused(focused: bool) {
    CODE_EDITOR_FOCUSED.with(|flag| flag.set(focused));
}

fn tab_key(event: Event, _status: event::Status, _window_id: window::Id) -> Option<Message> {
    use crate::ui::settings::shortcuts;
    if shortcuts::capture_active() {
        return None;
    }
    let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    // Stock Tab/Shift+Tab stay with a focused code editor (indent);
    // a rebound focus chord is the user's explicit choice and runs.
    let stock_tab = key == keyboard::Key::Named(keyboard::key::Named::Tab)
        && !modifiers.command()
        && !modifiers.alt();
    if stock_tab && CODE_EDITOR_FOCUSED.with(std::cell::Cell::get) {
        return None;
    }
    if shortcuts::active_matches("focus_previous_field", &key, modifiers) {
        Some(Message::App(AppMsg::FocusPreviousField))
    } else if shortcuts::active_matches("focus_next_field", &key, modifiers) {
        Some(Message::App(AppMsg::FocusNextField))
    } else {
        None
    }
}

/// While Settings → Shortcuts captures, every key press is the chord
/// being recorded (modifier-only presses produce no chord and are
/// ignored). The handler decides validity, conflicts and Escape.
fn capture_keys(event: Event, _status: event::Status, _id: window::Id) -> Option<Message> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    let chord = crate::ui::settings::shortcuts::chord_from_key(&key, modifiers)?;
    Some(Message::Settings(
        crate::message::SettingsMsg::KeybindingCaptured(chord),
    ))
}

type KeyListener = fn(Event, event::Status, window::Id) -> Option<Message>;

/// The only key handling under a modal: the modal's own widgets take the
/// keys, and the window can still be closed.
/// OS drag-and-drop onto the window: routes dropped files/folders through
/// `ImportMsg::FileDropped` so `.bru` collections open via the migration dialog
/// and single `.bru`/JSON/YAML files import as a read-only copy.
fn file_drop_events(
    event: Event,
    _status: event::Status,
    _window_id: window::Id,
) -> Option<Message> {
    if let Event::Window(window::Event::FileDropped(path)) = event {
        return Some(Message::Import(crate::message::ImportMsg::FileDropped(
            path,
        )));
    }
    None
}

fn window_keys(event: Event, _status: event::Status, window_id: window::Id) -> Option<Message> {
    matches!(event, Event::Window(window::Event::CloseRequested)).then_some(Message::App(
        crate::message::AppMsg::WindowCloseRequested(window_id),
    ))
}

fn global_keys(event: Event, status: event::Status, window_id: window::Id) -> Option<Message> {
    use crate::ui::settings::shortcuts;
    if let Event::Window(window::Event::CloseRequested) = event {
        return window_keys(event, status, window_id);
    }
    if shortcuts::capture_active() {
        return None;
    }
    let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    let bound = |id: &str| shortcuts::active_matches(id, &key, modifiers);
    // Escape (the close-dialog chord) works even when a field took the
    // key: the rename field itself captures it, which used to leave an
    // inline rename — and any open menu behind a focused field — with
    // no way out but Enter or a click. Cancelling is a no-op when
    // nothing is open, as in `palette_keys`.
    if bound("close_dialog") {
        return Some(Message::Sidebar(crate::message::SidebarMsg::CancelRename));
    }
    // The command palette chord is global, as in VS Code: a focused
    // field or code editor capturing Ctrl+K must not leave the
    // palette dead (the key guard and typing scopes already let it
    // through; editors outside them capture every key they see).
    if bound("command_palette") {
        return Some(Message::Palette(PaletteMsg::Open));
    }
    // A widget took the key: a field being typed in, or the key guard.
    if status == event::Status::Captured {
        return None;
    }
    if CONTEXT_MENU_OPEN.with(std::cell::Cell::get) {
        for action in [
            "tree_new_request",
            "tree_clone",
            "tree_copy",
            "tree_rename",
            "tree_open_terminal",
        ] {
            if bound(action) {
                return Some(Message::Sidebar(
                    crate::message::SidebarMsg::ContextShortcut(action.to_owned()),
                ));
            }
        }
    }
    if bound("command_palette") {
        Some(Message::Palette(PaletteMsg::Open))
    } else if bound("save_session") {
        Some(Message::App(AppMsg::SaveSession))
    } else if modifiers.command()
        && modifiers.shift()
        && matches!(key.as_ref(), keyboard::Key::Character("h"))
    {
        Some(Message::GlobalSearch(crate::message::GlobalSearchMsg::Open))
    } else if bound("new_tab") {
        Some(Message::Request(RequestMsg::NewTab))
    } else if bound("reopen_closed_tab") {
        Some(Message::Request(RequestMsg::ReopenClosedTab))
    } else if bound("close_tab") {
        Some(Message::Request(RequestMsg::CloseCurrentTab))
    } else if bound("copy_as_curl") {
        Some(Message::Request(RequestMsg::ExportCurl))
    } else if bound("import_curl") {
        // Straight from the clipboard, bypassing text widgets: pasting
        // megabytes into an input freezes shaping (see `URL_GUARD_LEN`).
        Some(Message::Request(RequestMsg::ImportFromClipboard))
    } else if bound("find_in_response") {
        Some(Message::Response(ResponseMsg::SearchOpen))
    } else if bound("send_request") {
        Some(Message::Request(RequestMsg::Send))
    } else if bound("save_request") {
        Some(Message::Request(RequestMsg::SaveRequest))
    } else if bound("focus_url") {
        Some(Message::App(AppMsg::FocusUrlBar))
    } else if bound("next_tab") {
        Some(Message::App(AppMsg::CycleTab(1)))
    } else if bound("previous_tab") {
        Some(Message::App(AppMsg::CycleTab(-1)))
    } else if bound("zoom_in") {
        Some(Message::Layout(crate::message::LayoutMsg::ZoomIn))
    } else if bound("zoom_out") {
        Some(Message::Layout(crate::message::LayoutMsg::ZoomOut))
    } else if bound("zoom_reset") {
        Some(Message::Layout(crate::message::LayoutMsg::ZoomReset))
    } else {
        shortcuts::switch_tab_index(&key, modifiers)
            .map(|index| Message::Request(RequestMsg::SwitchTab(index)))
    }
}

fn palette_keys(event: Event, _status: event::Status, _id: window::Id) -> Option<Message> {
    use keyboard::key::Named;
    let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    if crate::ui::settings::shortcuts::active_matches("close_dialog", &key, modifiers) {
        return Some(Message::Palette(PaletteMsg::Close));
    }
    match key.as_ref() {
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
    fn escape_cancels_a_rename_even_when_the_field_captured_it() {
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
            global_keys(escape, event::Status::Captured, id),
            Some(Message::Sidebar(crate::message::SidebarMsg::CancelRename))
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
    fn the_autosave_tick_subscribes_only_while_edits_wait_for_it() {
        let dir = crate::test_support::TempDir::new("autosave-tick");
        let mut state = crate::app::scratch_state(dir.path().to_path_buf());
        let idle = subscription(&state).units();
        // A manual save owed alone does not subscribe the tick: the
        // snapshot was already autosaved for those edits.
        state.session_dirty = true;
        assert_eq!(subscription(&state).units(), idle);
        state.session_autosave_pending = true;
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
    fn folder_watch_reports_a_quiet_external_edit_once() {
        let dir = crate::test_support::TempDir::new("folder-watch");
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("api")).unwrap();
        std::fs::write(root.join("api/get.yml"), "name: Get\n").unwrap();
        std::fs::write(root.join("notes.txt"), "ignored\n").unwrap();
        let mut watch = FolderWatch::new(root.clone());
        assert_eq!(watch.poll(), None, "first poll only baselines");
        assert_eq!(watch.poll(), None, "quiet tree reports nothing");

        // Content edit: seen on one poll, confirmed when quiet.
        std::fs::write(root.join("api/get.yml"), "name: Get v2 longer\n").unwrap();
        assert_eq!(watch.poll(), None, "not yet confirmed");
        assert_eq!(watch.poll(), Some(1));
        assert_eq!(watch.poll(), None, "reported once");

        // New file in a new folder, then a deletion.
        std::fs::create_dir_all(root.join("api/sub")).unwrap();
        std::fs::write(root.join("api/sub/post.yml"), "name: Post\n").unwrap();
        assert_eq!(watch.poll(), None);
        assert_eq!(watch.poll(), Some(1));
        std::fs::remove_file(root.join("api/sub/post.yml")).unwrap();
        assert_eq!(watch.poll(), None);
        assert_eq!(watch.poll(), Some(1));

        // Same size, mtime preserved (touch -r): the rotating
        // content hash still sees the edit. Simulate the preserved
        // stamp by writing the new stamp over the stored one,
        // keeping the old hash.
        let get = root.join("api/get.yml");
        std::fs::write(&get, "name: Get v2 longer!\n").unwrap();
        let meta = std::fs::metadata(&get).unwrap();
        let (mtime, size) = stamp(&meta);
        if let Some(entry) = watch.files.get_mut(&get) {
            entry.0 = mtime;
            entry.1 = size;
        }
        assert_eq!(watch.poll(), None, "hash change seen, not yet confirmed");
        assert_eq!(watch.poll(), Some(1), "same-size edit reported");

        // Ignored trees never report.
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/config.yml"), "x: 1\n").unwrap();
        std::fs::write(root.join("notes.txt"), "changed but unwatched\n").unwrap();
        assert_eq!(watch.poll(), None);
        assert_eq!(watch.poll(), None);
    }

    #[test]
    fn ctrl_k_opens_the_palette_like_ctrl_p() {
        let id = window::Id::unique();
        for chord in ["p", "k"] {
            assert!(matches!(
                global_keys(press(chord, Modifiers::COMMAND), event::Status::Ignored, id),
                Some(Message::Palette(PaletteMsg::Open))
            ));
        }
    }

    #[test]
    fn ctrl_k_opens_the_palette_even_when_a_field_captured_it() {
        let id = window::Id::unique();
        assert!(matches!(
            global_keys(press("k", Modifiers::COMMAND), event::Status::Captured, id),
            Some(Message::Palette(PaletteMsg::Open))
        ));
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
