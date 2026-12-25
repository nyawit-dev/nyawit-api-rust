//! WebSocket connections: frames in as [`WsEvent`]s, text out via
//! [`WsHandle`], with bounded reconnect when the socket drops.
//!
//! One task owns the socket for its whole life: it dials, forwards
//! frames, sends queued text and pings, and — when the connection drops
//! or goes silent past the idle timeout — waits out the reconnect
//! policy's backoff and dials again, until the policy's attempt budget
//! is spent, the handle is dropped/cancelled, or the listener goes
//! away. Both directions are bounded channels, so a slow listener
//! back-pressures the socket instead of buffering without limit, and a
//! full outgoing queue is visible to the sender rather than silent.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use nyawit_core::retry::RetryPolicy;
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};
use tokio_util::sync::CancellationToken;

const EVENT_BUFFER: usize = 256;
const OUTGOING_BUFFER: usize = 64;

/// How a WebSocket connection behaves across drops.
#[derive(Debug, Clone)]
pub struct WsOptions {
    /// Reconnect attempts and backoff. [`RetryPolicy::disabled`]
    /// restores one-shot behaviour: the first drop is final.
    pub reconnect: RetryPolicy,
    /// How long one dial (TCP + handshake) may take.
    pub connect_timeout: Duration,
    /// Silence (no frame of any kind, ping/pong included) after which
    /// the socket is treated as dead and redialled. `None` waits
    /// forever.
    pub idle_timeout: Option<Duration>,
    /// How often a ping is sent on an otherwise quiet socket, so
    /// middleboxes do not reap it and the idle check has something to
    /// measure. `None` sends none.
    pub ping_interval: Option<Duration>,
    /// Frames buffered towards the listener before the socket is
    /// back-pressured.
    pub event_buffer: usize,
    /// Text frames queued for sending before [`WsHandle::send_text`]
    /// waits (and [`WsHandle::try_send_text`] reports full).
    pub outgoing_buffer: usize,
    /// Extra handshake headers (e.g. from the tab's Headers & Auth tabs).
    pub headers: Vec<(String, String)>,
}

impl Default for WsOptions {
    fn default() -> Self {
        Self {
            reconnect: RetryPolicy::reconnect(),
            connect_timeout: Duration::from_secs(10),
            idle_timeout: Some(Duration::from_secs(90)),
            ping_interval: Some(Duration::from_secs(30)),
            event_buffer: EVENT_BUFFER,
            outgoing_buffer: OUTGOING_BUFFER,
            headers: Vec::new(),
        }
    }
}

/// Something that happened on a socket.
#[derive(Debug, Clone)]
pub enum WsEvent {
    /// The socket is open. `attempt` counts dials from 1, so a value
    /// above 1 marks a reconnect.
    Connected {
        attempt: u32,
    },
    Text(String),
    Binary(Vec<u8>),
    /// The socket dropped and a redial is scheduled after `delay`.
    /// `attempt` is the dial that will be made next.
    Reconnecting {
        attempt: u32,
        delay: Duration,
        reason: String,
    },
    /// The connection is over for good: the reconnect budget ran out,
    /// or reconnecting is disabled. `error` says why when it was not a
    /// clean close.
    Disconnected {
        error: Option<String>,
    },
}

/// The sending half of a socket. Dropping it (or [`WsHandle::cancel`])
/// closes the connection and stops any reconnecting.
pub struct WsHandle {
    sender: mpsc::Sender<String>,
    cancel: CancellationToken,
}

impl WsHandle {
    /// Queues a text frame, waiting while the outgoing queue is full —
    /// that wait is the backpressure signal. Returns `false` when the
    /// connection is already over and the frame went nowhere.
    pub async fn send_text(&self, msg: String) -> bool {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => false,
            sent = self.sender.send(msg) => sent.is_ok(),
        }
    }

    /// Queues a text frame without waiting: `Err` says whether the
    /// queue is full (try again later) or the connection is over.
    pub fn try_send_text(&self, msg: String) -> Result<(), TrySendError> {
        if self.cancel.is_cancelled() {
            return Err(TrySendError::Closed);
        }
        self.sender.try_send(msg).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => TrySendError::Full,
            mpsc::error::TrySendError::Closed(_) => TrySendError::Closed,
        })
    }

    /// Ends the connection now: the socket is closed and no reconnect
    /// is attempted, whatever the policy says.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

impl Drop for WsHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Why [`WsHandle::try_send_text`] could not queue a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrySendError {
    /// The outgoing queue is full; the frame was not queued.
    Full,
    /// The connection is over; the frame will never be sent.
    Closed,
}

/// Opens a socket to `url` with default options (bounded reconnect).
pub async fn connect(url: String) -> Result<(WsHandle, mpsc::Receiver<WsEvent>), String> {
    connect_with_options(url, WsOptions::default()).await
}

/// Starts a connection to `url`: the first dial happens in the owning
/// task, so this returns at once and the outcome arrives as
/// [`WsEvent::Connected`], [`WsEvent::Reconnecting`] or
/// [`WsEvent::Disconnected`] — a refused first dial reconnects under
/// the policy instead of failing the caller, exactly like a later drop.
pub async fn connect_with_options(
    url: String,
    options: WsOptions,
) -> Result<(WsHandle, mpsc::Receiver<WsEvent>), String> {
    ensure_crypto_provider();
    if url.trim().is_empty() {
        return Err("Enter a WebSocket URL, such as ws://localhost:8080".into());
    }
    let (events, event_rx) = mpsc::channel(options.event_buffer.max(1));
    let (sender, outgoing) = mpsc::channel::<String>(options.outgoing_buffer.max(1));
    let cancel = CancellationToken::new();
    tokio::spawn(run(url, options, outgoing, events, cancel.clone()));
    Ok((WsHandle { sender, cancel }, event_rx))
}

/// The owning task: dial, serve, and redial under the policy until it
/// is spent or the connection is cancelled/abandoned.
async fn run(
    url: String,
    options: WsOptions,
    mut outgoing: mpsc::Receiver<String>,
    events: mpsc::Sender<WsEvent>,
    cancel: CancellationToken,
) {
    let policy = options.reconnect.clone().normalized();
    let seed = u64::from_le_bytes(
        nyawit_core::oauth::random_bytes()[..8]
            .try_into()
            .unwrap_or_default(),
    );
    let mut failures: u32 = 0;
    let mut total_reconnects: u32 = 0;
    loop {
        if cancel.is_cancelled() || events.is_closed() {
            return;
        }
        let attempt = failures + 1;
        let session_started = std::time::Instant::now();
        let outcome = serve_once(&url, attempt, &options, &mut outgoing, &events, &cancel).await;
        let reason = match outcome {
            ServeOutcome::Cancelled => return,
            ServeOutcome::ListenerGone => return,
            ServeOutcome::Dropped {
                reason,
                made_progress,
            } => {
                if RetryPolicy::progress_resets_budget(made_progress, session_started.elapsed()) {
                    // A socket that carried frames for a good while
                    // earned a fresh budget; one that sends a frame
                    // and dies at once does not.
                    failures = 0;
                }
                reason
            }
        };
        failures += 1;
        total_reconnects += 1;
        let delay = (total_reconnects <= RetryPolicy::MAX_TOTAL_RECONNECTS)
            .then(|| policy.delay_after(failures, None, seed))
            .flatten();
        let Some(delay) = delay else {
            let _ = events
                .send(WsEvent::Disconnected {
                    error: Some(reason),
                })
                .await;
            return;
        };
        if events
            .send(WsEvent::Reconnecting {
                attempt: failures + 1,
                delay,
                reason,
            })
            .await
            .is_err()
        {
            return;
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            () = events.closed() => return,
            () = tokio::time::sleep(delay) => {}
        }
    }
}

enum ServeOutcome {
    Cancelled,
    ListenerGone,
    Dropped { reason: String, made_progress: bool },
}

/// One dial and the life of that socket.
#[allow(clippy::too_many_lines)] // one dial and the life of that socket
async fn serve_once(
    url: &str,
    attempt: u32,
    options: &WsOptions,
    outgoing: &mut mpsc::Receiver<String>,
    events: &mpsc::Sender<WsEvent>,
    cancel: &CancellationToken,
) -> ServeOutcome {
    let request = {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
        use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
        let mut req = match url.into_client_request() {
            Ok(req) => req,
            Err(err) => {
                return ServeOutcome::Dropped {
                    reason: format!("invalid WebSocket URL: {err}"),
                    made_progress: false,
                };
            }
        };
        for (key, value) in &options.headers {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(key.trim().as_bytes()),
                HeaderValue::from_str(value),
            ) {
                req.headers_mut().insert(name, val);
            }
        }
        req
    };
    let dial = tokio::time::timeout(options.connect_timeout, connect_async(request));
    let stream = tokio::select! {
        biased;
        () = cancel.cancelled() => return ServeOutcome::Cancelled,
        () = events.closed() => return ServeOutcome::ListenerGone,
        dialled = dial => match dialled {
            Ok(Ok((stream, _))) => stream,
            Ok(Err(err)) => {
                return ServeOutcome::Dropped {
                    reason: format!("could not connect: {err}"),
                    made_progress: false,
                };
            }
            Err(_) => {
                return ServeOutcome::Dropped {
                    reason: format!(
                        "connecting timed out after {}s",
                        options.connect_timeout.as_secs()
                    ),
                    made_progress: false,
                };
            }
        },
    };
    if events.send(WsEvent::Connected { attempt }).await.is_err() {
        return ServeOutcome::ListenerGone;
    }
    let (mut write, mut read) = stream.split();
    let mut made_progress = false;
    let mut ping_tick = options
        .ping_interval
        .map(|interval| tokio::time::interval_at(tokio::time::Instant::now() + interval, interval));
    let idle = options.idle_timeout;
    let mut idle_deadline = idle.map(|d| tokio::time::Instant::now() + d);
    loop {
        let idle_wait = async {
            match idle_deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        let ping_wait = async {
            match &mut ping_tick {
                Some(tick) => {
                    tick.tick().await;
                }
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = write.close().await;
                return ServeOutcome::Cancelled;
            }
            () = events.closed() => {
                let _ = write.close().await;
                return ServeOutcome::ListenerGone;
            }
            () = idle_wait => {
                return ServeOutcome::Dropped {
                    reason: format!(
                        "no frame for {}s; treating the socket as dead",
                        idle.map_or(0, |d| d.as_secs())
                    ),
                    made_progress,
                };
            }
            () = ping_wait => {
                if write.send(WsMessage::Ping(Vec::new().into())).await.is_err() {
                    return ServeOutcome::Dropped {
                        reason: "sending a ping failed".into(),
                        made_progress,
                    };
                }
            }
            queued = outgoing.recv() => {
                match queued {
                    Some(text) => {
                        if write.send(WsMessage::Text(text.into())).await.is_err() {
                            return ServeOutcome::Dropped {
                                reason: "sending a message failed".into(),
                                made_progress,
                            };
                        }
                    }
                    None => {
                        // Every handle is gone.
                        let _ = write.close().await;
                        return ServeOutcome::Cancelled;
                    }
                }
            }
            frame = read.next() => {
                if let Some(d) = idle {
                    idle_deadline = Some(tokio::time::Instant::now() + d);
                }
                match frame {
                    Some(Ok(WsMessage::Text(text))) => {
                        made_progress = true;
                        if events.send(WsEvent::Text(text.as_str().to_owned())).await.is_err() {
                            return ServeOutcome::ListenerGone;
                        }
                    }
                    Some(Ok(WsMessage::Binary(data))) => {
                        made_progress = true;
                        if events.send(WsEvent::Binary(data.to_vec())).await.is_err() {
                            return ServeOutcome::ListenerGone;
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None => {
                        return ServeOutcome::Dropped {
                            reason: "the server closed the socket".into(),
                            made_progress,
                        };
                    }
                    Some(Err(err)) => {
                        return ServeOutcome::Dropped {
                            reason: ws_error_reason(&err),
                            made_progress,
                        };
                    }
                    // Ping/Pong/Frame: tungstenite answers pings itself;
                    // their arrival already reset the idle deadline.
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

fn ws_error_reason(err: &WsError) -> String {
    match err {
        WsError::ConnectionClosed | WsError::AlreadyClosed => "the server closed the socket".into(),
        other => format!("the socket failed: {other}"),
    }
}

/// rustls needs a process-wide crypto provider before the first handshake.
/// aws-lc is the only one linked in; installing fails only when one is
/// already in place, which is just as good.
pub(crate) fn ensure_crypto_provider() {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}
