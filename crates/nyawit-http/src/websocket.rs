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
    /// `Sec-WebSocket-Protocol` values to offer, in preference order.
    pub subprotocols: Vec<String>,
    /// Proxy/TLS behaviour from Settings, shared with HTTP sends.
    pub network: WsNetworkOptions,
}

/// Network settings a WebSocket dial honours, mirroring the HTTP
/// client's: an HTTP proxy (CONNECT tunnel), and TLS overrides
/// (accept-invalid, extra root CA, mTLS identity as PEM bytes).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct WsNetworkOptions {
    /// `http://host:port` proxy, optionally with `user:pass@`.
    pub proxy_url: Option<String>,
    pub accept_invalid_certs: bool,
    pub ca_cert_pem: Option<Vec<u8>>,
    pub client_cert_pem: Option<Vec<u8>>,
    pub client_key_pem: Option<Vec<u8>>,
}

impl WsNetworkOptions {
    fn tls_customised(&self) -> bool {
        self.accept_invalid_certs
            || self.ca_cert_pem.is_some()
            || (self.client_cert_pem.is_some() && self.client_key_pem.is_some())
    }
}

/// One frame the caller asks the socket to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsOutgoing {
    Text(String),
    Binary(Vec<u8>),
    /// Close with a status code and reason, then end the connection
    /// without reconnecting.
    Close {
        code: u16,
        reason: String,
    },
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
            subprotocols: Vec::new(),
            network: WsNetworkOptions::default(),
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
        /// The subprotocol the server selected, if any.
        protocol: Option<String>,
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
        /// The server's close code/reason, when it sent a close frame.
        close_code: Option<u16>,
        close_reason: Option<String>,
    },
}

/// The sending half of a socket. Dropping it (or [`WsHandle::cancel`])
/// closes the connection and stops any reconnecting.
pub struct WsHandle {
    sender: mpsc::Sender<WsOutgoing>,
    cancel: CancellationToken,
}

impl WsHandle {
    /// Queues a text frame, waiting while the outgoing queue is full —
    /// that wait is the backpressure signal. Returns `false` when the
    /// connection is already over and the frame went nowhere.
    pub async fn send_text(&self, msg: String) -> bool {
        self.send(WsOutgoing::Text(msg)).await
    }

    /// Queues a binary frame; same backpressure contract as text.
    pub async fn send_binary(&self, data: Vec<u8>) -> bool {
        self.send(WsOutgoing::Binary(data)).await
    }

    /// Queues a close frame with code/reason and ends the connection.
    pub async fn close(&self, code: u16, reason: String) -> bool {
        self.send(WsOutgoing::Close { code, reason }).await
    }

    async fn send(&self, frame: WsOutgoing) -> bool {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => false,
            sent = self.sender.send(frame) => sent.is_ok(),
        }
    }

    /// Queues a text frame without waiting: `Err` says whether the
    /// queue is full (try again later) or the connection is over.
    pub fn try_send_text(&self, msg: String) -> Result<(), TrySendError> {
        if self.cancel.is_cancelled() {
            return Err(TrySendError::Closed);
        }
        self.sender
            .try_send(WsOutgoing::Text(msg))
            .map_err(|err| match err {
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
    let (sender, outgoing) = mpsc::channel::<WsOutgoing>(options.outgoing_buffer.max(1));
    let cancel = CancellationToken::new();
    tokio::spawn(run(url, options, outgoing, events, cancel.clone()));
    Ok((WsHandle { sender, cancel }, event_rx))
}

/// The owning task: dial, serve, and redial under the policy until it
/// is spent or the connection is cancelled/abandoned.
async fn run(
    url: String,
    options: WsOptions,
    mut outgoing: mpsc::Receiver<WsOutgoing>,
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
        let (reason, close_info) = match outcome {
            ServeOutcome::Cancelled => return,
            ServeOutcome::ListenerGone => return,
            ServeOutcome::Dropped {
                reason,
                made_progress,
                close_code,
                close_reason,
            } => {
                if RetryPolicy::progress_resets_budget(made_progress, session_started.elapsed()) {
                    // A socket that carried frames for a good while
                    // earned a fresh budget; one that sends a frame
                    // and dies at once does not.
                    failures = 0;
                }
                (reason, (close_code, close_reason))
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
                    close_code: close_info.0,
                    close_reason: close_info.1,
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
    Dropped {
        reason: String,
        made_progress: bool,
        close_code: Option<u16>,
        close_reason: Option<String>,
    },
}

impl ServeOutcome {
    fn dropped(reason: String, made_progress: bool) -> Self {
        ServeOutcome::Dropped {
            reason,
            made_progress,
            close_code: None,
            close_reason: None,
        }
    }
}

/// One dial and the life of that socket.
#[allow(clippy::too_many_lines)] // one dial and the life of that socket
async fn serve_once(
    url: &str,
    attempt: u32,
    options: &WsOptions,
    outgoing: &mut mpsc::Receiver<WsOutgoing>,
    events: &mpsc::Sender<WsEvent>,
    cancel: &CancellationToken,
) -> ServeOutcome {
    let request = match handshake_request(url, &options.headers, &options.subprotocols) {
        Ok(request) => request,
        Err(reason) => return ServeOutcome::dropped(reason, false),
    };
    let dial = tokio::time::timeout(
        options.connect_timeout,
        dial(request, url, &options.network),
    );
    let (stream, response) = tokio::select! {
        biased;
        () = cancel.cancelled() => return ServeOutcome::Cancelled,
        () = events.closed() => return ServeOutcome::ListenerGone,
        dialled = dial => match dialled {
            Ok(Ok(pair)) => pair,
            Ok(Err(reason)) => {
                return ServeOutcome::dropped(format!("could not connect: {reason}"), false);
            }
            Err(_) => {
                return ServeOutcome::dropped(
                    format!(
                        "connecting timed out after {}s",
                        options.connect_timeout.as_secs()
                    ),
                    false,
                );
            }
        },
    };
    let protocol = response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    if events
        .send(WsEvent::Connected { attempt, protocol })
        .await
        .is_err()
    {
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
                return ServeOutcome::dropped(
                    format!(
                        "no frame for {}s; treating the socket as dead",
                        idle.map_or(0, |d| d.as_secs())
                    ),
                    made_progress,
                );
            }
            () = ping_wait => {
                if write.send(WsMessage::Ping(Vec::new().into())).await.is_err() {
                    return ServeOutcome::dropped("sending a ping failed".into(), made_progress);
                }
            }
            queued = outgoing.recv() => {
                match queued {
                    Some(WsOutgoing::Text(text)) => {
                        if write.send(WsMessage::Text(text.into())).await.is_err() {
                            return ServeOutcome::dropped(
                                "sending a message failed".into(),
                                made_progress,
                            );
                        }
                    }
                    Some(WsOutgoing::Binary(data)) => {
                        if write.send(WsMessage::Binary(data.into())).await.is_err() {
                            return ServeOutcome::dropped(
                                "sending a binary message failed".into(),
                                made_progress,
                            );
                        }
                    }
                    Some(WsOutgoing::Close { code, reason }) => {
                        let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame {
                            code: code.into(),
                            reason: reason.into(),
                        };
                        let _ = write.send(WsMessage::Close(Some(frame))).await;
                        let _ = write.close().await;
                        return ServeOutcome::Cancelled;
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
                    Some(Ok(WsMessage::Close(frame))) => {
                        let (code, reason) = match &frame {
                            Some(frame) => (
                                Some(u16::from(frame.code)),
                                (!frame.reason.is_empty())
                                    .then(|| frame.reason.to_string()),
                            ),
                            None => (None, None),
                        };
                        let text = match (code, &reason) {
                            (Some(code), Some(reason)) => {
                                format!("the server closed the socket ({code}): {reason}")
                            }
                            (Some(code), None) => {
                                format!("the server closed the socket ({code})")
                            }
                            _ => "the server closed the socket".into(),
                        };
                        return ServeOutcome::Dropped {
                            reason: text,
                            made_progress,
                            close_code: code,
                            close_reason: reason,
                        };
                    }
                    None => {
                        return ServeOutcome::dropped(
                            "the server closed the socket".into(),
                            made_progress,
                        );
                    }
                    Some(Err(err)) => {
                        return ServeOutcome::dropped(ws_error_reason(&err), made_progress);
                    }
                    // Ping/Pong/Frame: tungstenite answers pings itself;
                    // their arrival already reset the idle deadline.
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

/// The upgrade request. An invalid header is an error naming the
/// header — silently dropping it (the old behaviour) made auth
/// failures undebuggable.
pub(crate) fn handshake_request(
    url: &str,
    headers: &[(String, String)],
    subprotocols: &[String],
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, String> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
    let mut request = url
        .into_client_request()
        .map_err(|err| format!("invalid WebSocket URL: {err}"))?;
    for (key, value) in headers {
        let name = HeaderName::from_bytes(key.trim().as_bytes())
            .map_err(|_| format!("invalid header name '{key}'"))?;
        let value = HeaderValue::from_str(value)
            .map_err(|_| format!("invalid value for header '{key}'"))?;
        request.headers_mut().insert(name, value);
    }
    if !subprotocols.is_empty() {
        let joined = subprotocols.join(", ");
        let value = HeaderValue::from_str(&joined)
            .map_err(|_| format!("invalid subprotocol '{joined}'"))?;
        request
            .headers_mut()
            .insert("sec-websocket-protocol", value);
    }
    Ok(request)
}

/// A dialled socket, whichever route it took.
pub(crate) type WsSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Dials `request` honouring the network options: through an HTTP
/// proxy's CONNECT tunnel when one is set, with the Settings TLS
/// overrides (accept-invalid / extra CA / mTLS) when customised,
/// and plain native-roots otherwise — the same behaviour an HTTP
/// send gets, which streaming used to ignore entirely.
pub(crate) async fn dial(
    request: tokio_tungstenite::tungstenite::http::Request<()>,
    url: &str,
    network: &WsNetworkOptions,
) -> Result<
    (
        WsSocket,
        tokio_tungstenite::tungstenite::handshake::client::Response,
    ),
    String,
> {
    ensure_crypto_provider();
    let connector = if network.tls_customised() {
        Some(tokio_tungstenite::Connector::Rustls(tls_config(network)?))
    } else {
        None
    };
    match &network.proxy_url {
        None => tokio_tungstenite::connect_async_tls_with_config(request, None, false, connector)
            .await
            .map_err(|err| err.to_string()),
        Some(proxy) => {
            let stream = proxy_connect(proxy, url).await?;
            tokio_tungstenite::client_async_tls_with_config(request, stream, None, connector)
                .await
                .map_err(|err| err.to_string())
        }
    }
}

/// Opens a TCP connection to the target through an HTTP proxy's
/// CONNECT tunnel (with Basic proxy auth when the URL carries it).
async fn proxy_connect(proxy_url: &str, target_url: &str) -> Result<tokio::net::TcpStream, String> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let (proxy_host, proxy_port, auth) = parse_proxy(proxy_url)?;
    let (target_host, target_port) = target_authority(target_url)?;
    let mut stream = tokio::net::TcpStream::connect((proxy_host.as_str(), proxy_port))
        .await
        .map_err(|err| format!("proxy {proxy_host}:{proxy_port}: {err}"))?;
    let mut request = format!(
        "CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\n"
    );
    if let Some(auth) = auth {
        use base64::Engine as _;
        request.push_str(&format!(
            "Proxy-Authorization: Basic {}\r\n",
            base64::engine::general_purpose::STANDARD.encode(auth)
        ));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|err| format!("proxy CONNECT write: {err}"))?;
    // Read the response head (bounded), leaving any tunneled bytes —
    // a proxy must not send any before the client speaks, but a
    // buffered read could still swallow the first TLS bytes if the
    // server spoke first, so read byte-wise to the header end.
    let mut head = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 {
            return Err("proxy CONNECT response too large".into());
        }
        let read = stream
            .read(&mut byte)
            .await
            .map_err(|err| format!("proxy CONNECT read: {err}"))?;
        if read == 0 {
            return Err("proxy closed during CONNECT".into());
        }
        head.push(byte[0]);
    }
    let status = String::from_utf8_lossy(&head);
    let code: u16 = status
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    if code != 200 {
        return Err(format!(
            "proxy CONNECT refused: {}",
            status.lines().next().unwrap_or("no status")
        ));
    }
    Ok(stream)
}

/// `http://[user:pass@]host[:port]` → (host, port, auth).
fn parse_proxy(proxy_url: &str) -> Result<(String, u16, Option<String>), String> {
    let rest = proxy_url
        .trim()
        .strip_prefix("http://")
        .ok_or_else(|| format!("unsupported proxy '{proxy_url}': only http:// proxies"))?;
    let authority = rest.split('/').next().unwrap_or(rest);
    let (auth, host_port) = match authority.rsplit_once('@') {
        Some((auth, host_port)) => (Some(auth.to_owned()), host_port),
        None => (None, authority),
    };
    let (host, port) = split_host_port(host_port, 8080)?;
    Ok((host, port, auth))
}

/// The `host:port` a WebSocket URL dials (default 80/443 by scheme).
fn target_authority(url: &str) -> Result<(String, u16), String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("invalid WebSocket URL: {url}"))?;
    let default_port = if scheme.eq_ignore_ascii_case("wss") {
        443
    } else {
        80
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    split_host_port(authority, default_port)
}

fn split_host_port(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    if let Some(rest) = authority.strip_prefix('[') {
        // IPv6 literal: [::1]:8080
        let (host, tail) = rest
            .split_once(']')
            .ok_or_else(|| format!("invalid authority '{authority}'"))?;
        let port = tail
            .strip_prefix(':')
            .map(str::parse::<u16>)
            .transpose()
            .map_err(|_| format!("invalid port in '{authority}'"))?
            .unwrap_or(default_port);
        return Ok((host.to_owned(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() => Ok((
            host.to_owned(),
            port.parse()
                .map_err(|_| format!("invalid port in '{authority}'"))?,
        )),
        _ if !authority.is_empty() => Ok((authority.to_owned(), default_port)),
        _ => Err("empty host".into()),
    }
}

/// A rustls client config from the TLS overrides: native roots plus
/// the extra CA, mTLS identity when both halves are present, and a
/// permissive verifier for accept-invalid (curl -k parity).
fn tls_config(network: &WsNetworkOptions) -> Result<std::sync::Arc<rustls::ClientConfig>, String> {
    let mut roots = rustls::RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    let _ = roots.add_parsable_certificates(native.certs);
    if let Some(pem) = &network.ca_cert_pem {
        for cert in pem_certificates(pem) {
            roots
                .add(cert)
                .map_err(|err| format!("extra CA certificate: {err}"))?;
        }
    }
    let builder = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|err| format!("TLS protocol versions: {err}"))?
    .with_root_certificates(roots);
    let config = match (&network.client_cert_pem, &network.client_key_pem) {
        (Some(cert_pem), Some(key_pem)) => {
            let certs = pem_certificates(cert_pem);
            let key = pem_private_key(key_pem)
                .ok_or_else(|| "client key PEM holds no private key".to_owned())?;
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|err| format!("client certificate: {err}"))?
        }
        _ => builder.with_no_client_auth(),
    };
    let mut config = config;
    if network.accept_invalid_certs {
        config
            .dangerous()
            .set_certificate_verifier(std::sync::Arc::new(AcceptAnyCert));
    }
    Ok(std::sync::Arc::new(config))
}

/// `curl -k` verifier: accepts any certificate. Only installed when
/// the user turned on accept-invalid in Settings.
#[derive(Debug)]
struct AcceptAnyCert;

impl rustls::client::danger::ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Every `CERTIFICATE` block in a PEM bundle, DER-decoded.
fn pem_certificates(pem: &[u8]) -> Vec<rustls::pki_types::CertificateDer<'static>> {
    pem_blocks(pem, "CERTIFICATE")
        .into_iter()
        .map(rustls::pki_types::CertificateDer::from)
        .collect()
}

/// The first private key block in a PEM bundle, by its label.
fn pem_private_key(pem: &[u8]) -> Option<rustls::pki_types::PrivateKeyDer<'static>> {
    use rustls::pki_types::{
        PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
    };
    for (label, der) in [
        ("PRIVATE KEY", pem_blocks(pem, "PRIVATE KEY")),
        ("RSA PRIVATE KEY", pem_blocks(pem, "RSA PRIVATE KEY")),
        ("EC PRIVATE KEY", pem_blocks(pem, "EC PRIVATE KEY")),
    ] {
        if let Some(first) = der.into_iter().next() {
            return Some(match label {
                "RSA PRIVATE KEY" => PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(first)),
                "EC PRIVATE KEY" => PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(first)),
                _ => PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(first)),
            });
        }
    }
    None
}

/// DER bodies of every `-----BEGIN {label}-----` block in `pem`.
fn pem_blocks(pem: &[u8], label: &str) -> Vec<Vec<u8>> {
    use base64::Engine as _;
    let text = String::from_utf8_lossy(pem);
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let mut out = Vec::new();
    let mut rest = text.as_ref();
    while let Some(start) = rest.find(&begin) {
        let after = &rest[start + begin.len()..];
        let Some(stop) = after.find(&end) else { break };
        let body: String = after[..stop]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if let Ok(der) = base64::engine::general_purpose::STANDARD.decode(body) {
            out.push(der);
        }
        rest = &after[stop + end.len()..];
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_header_is_named_not_dropped() {
        let err = handshake_request("ws://x.test/", &[("Bad Header".into(), "v".into())], &[])
            .unwrap_err();
        assert!(err.contains("Bad Header"), "{err}");
        let err = handshake_request(
            "ws://x.test/",
            &[("X-Test".into(), "bad\nvalue".into())],
            &[],
        )
        .unwrap_err();
        assert!(err.contains("X-Test"), "{err}");
    }

    #[test]
    fn subprotocols_join_into_one_header() {
        let request =
            handshake_request("ws://x.test/", &[], &["chat".into(), "super".into()]).unwrap();
        assert_eq!(request.headers()["sec-websocket-protocol"], "chat, super");
    }

    #[test]
    fn proxy_and_target_authorities_parse() {
        assert_eq!(
            parse_proxy("http://user:pass@proxy.test:3128").unwrap(),
            ("proxy.test".into(), 3128, Some("user:pass".into()))
        );
        assert_eq!(
            parse_proxy("http://proxy.test").unwrap(),
            ("proxy.test".into(), 8080, None)
        );
        assert!(parse_proxy("socks5://proxy.test:1080").is_err());
        assert_eq!(
            target_authority("wss://api.test/socket").unwrap(),
            ("api.test".into(), 443)
        );
        assert_eq!(
            target_authority("ws://127.0.0.1:9000/").unwrap(),
            ("127.0.0.1".into(), 9000)
        );
        assert_eq!(
            target_authority("ws://[::1]:9000/").unwrap(),
            ("::1".into(), 9000)
        );
    }
}
