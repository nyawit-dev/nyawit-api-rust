//! A local mock HTTP server for testing against Nyawit API without a real
//! backend.
//!
//! The server is deliberately minimal: it is built directly on
//! [`TcpListener`](tokio::net::TcpListener), speaks just enough `HTTP/1.1`
//! to answer one request per connection, and closes every connection after
//! replying (`Connection: close`, no keep-alive). Requests are handled
//! serially — one at a time, in accept order — so test traffic is
//! deterministic and a slow or broken client can only delay, never reorder,
//! the requests behind it.
//!
//! Matching is first-rule-wins. The request body is read (according to
//! `Content-Length`) and discarded so the connection stays clean, but it is
//! not used for matching in this version. `Transfer-Encoding: chunked`
//! request bodies are not supported.
//!
//! # Example
//!
//! ```no_run
//! use nyawit_http::mock::{MockResponse, MockRule, MockServer};
//!
//! # async fn run() -> std::io::Result<()> {
//! let (server, addr) = MockServer::bind("127.0.0.1:0").await?;
//! let rule = MockRule::get("/hello", MockResponse::text(200, "hi"))
//!     .header("x-api-key", "secret");
//! let handle = server.with_rules(vec![rule]).spawn();
//! println!("mock server at http://{addr}");
//! handle.shutdown().await;
//! # Ok(())
//! # }
//! ```

use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, ToSocketAddrs};
use tokio::task::JoinHandle;

/// Maximum size, in bytes, of a request head (request line plus headers,
/// including the terminating blank line). Larger heads are answered with
/// `431 Request Header Fields Too Large`.
pub const MAX_HEADER_BYTES: usize = 64 * 1024;

/// How long a connection may take to deliver its request head and body
/// before the server gives up on it and moves on to the next connection.
pub const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// A canned response: the status, headers, and body sent when a rule matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockResponse {
    /// The HTTP status code to send, e.g. `200`. Values outside
    /// `100..=999` are sent as `500`.
    pub status: u16,
    /// Extra headers to send, in order. `Content-Length` and `Connection`
    /// entries are ignored: the server always sends the real body length
    /// and `Connection: close`.
    pub headers: Vec<(String, String)>,
    /// The response body bytes.
    pub body: Vec<u8>,
}

impl Default for MockResponse {
    /// `200` with no headers and an empty body.
    fn default() -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
}

impl MockResponse {
    /// A response with `status` and no headers or body.
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// A response with `status`, a `text/plain; charset=utf-8`
    /// `Content-Type`, and `text` as the body.
    pub fn text(status: u16, text: impl Into<String>) -> Self {
        Self {
            status,
            headers: vec![(
                "Content-Type".to_owned(),
                "text/plain; charset=utf-8".to_owned(),
            )],
            body: text.into().into_bytes(),
        }
    }

    /// A response with `status`, an `application/json` `Content-Type`, and
    /// `json` as the body. The caller serializes; this crate does not pull
    /// in a JSON dependency for the mock server.
    pub fn json(status: u16, json: impl Into<String>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: json.into().into_bytes(),
        }
    }

    /// Sets the body bytes.
    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// Appends a header to send.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Sets the `Content-Type` header, replacing any existing one.
    pub fn content_type(mut self, value: impl Into<String>) -> Self {
        let value = value.into();
        if let Some((_, existing)) = self
            .headers
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        {
            *existing = value;
        } else {
            self.headers.push(("Content-Type".to_owned(), value));
        }
        self
    }
}

/// One matching rule: when a request satisfies every condition, `response`
/// is sent for it. Rules are tried in order and the first match wins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockRule {
    /// Required request method, compared case-insensitively. `None`
    /// matches every method.
    pub method: Option<String>,
    /// Required request path (the target without its query string). An
    /// exact match, unless the path ends with `*`, in which case the part
    /// before the `*` is a prefix that the request path must start with.
    /// Paths are compared exactly as sent, without percent-decoding.
    pub path: String,
    /// Query pairs that must all be present in the request query string,
    /// compared exactly as sent (no percent-decoding). Keys and values are
    /// case-sensitive.
    pub query_contains: Vec<(String, String)>,
    /// Headers that must all be present in the request. Header names are
    /// compared case-insensitively; values must match exactly (after
    /// trimming surrounding whitespace).
    pub headers_contains: Vec<(String, String)>,
    /// The response to send when this rule matches.
    pub response: MockResponse,
}

impl MockRule {
    /// A rule matching any method on the exact (or, with a trailing `*`,
    /// prefix) `path`.
    pub fn new(path: impl Into<String>, response: MockResponse) -> Self {
        Self {
            method: None,
            path: path.into(),
            query_contains: Vec::new(),
            headers_contains: Vec::new(),
            response,
        }
    }

    /// A rule matching `GET` requests on `path`.
    pub fn get(path: impl Into<String>, response: MockResponse) -> Self {
        Self::new(path, response).method("GET")
    }

    /// A rule matching `POST` requests on `path`.
    pub fn post(path: impl Into<String>, response: MockResponse) -> Self {
        Self::new(path, response).method("POST")
    }

    /// Restricts the rule to one method (compared case-insensitively).
    pub fn method(mut self, method: impl Into<String>) -> Self {
        self.method = Some(method.into());
        self
    }

    /// Requires the query pair `key=value` to be present in the request.
    pub fn query(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.query_contains.push((key.into(), value.into()));
        self
    }

    /// Requires the request to carry header `name` with exactly `value`.
    /// The name is matched case-insensitively.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers_contains.push((name.into(), value.into()));
        self
    }

    fn matches(&self, request: &ParsedRequest) -> bool {
        if let Some(method) = &self.method {
            if !method.eq_ignore_ascii_case(&request.method) {
                return false;
            }
        }
        let path_matches = match self.path.strip_suffix('*') {
            Some(prefix) => request.path.starts_with(prefix),
            None => request.path == self.path,
        };
        if !path_matches {
            return false;
        }
        if !self
            .query_contains
            .iter()
            .all(|(key, value)| request_has_query(&request.query, key, value))
        {
            return false;
        }
        self.headers_contains.iter().all(|(name, value)| {
            request.headers.iter().any(|(got_name, got_value)| {
                got_name.eq_ignore_ascii_case(name) && got_value == value
            })
        })
    }
}

/// The parsed head of one request. The body is drained and discarded, so
/// it is not kept here.
#[derive(Debug)]
struct ParsedRequest {
    method: String,
    target: String,
    path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
}

fn request_has_query(query: &[(String, String)], key: &str, value: &str) -> bool {
    query
        .iter()
        .any(|(got_key, got_value)| got_key == key && got_value == value)
}

/// What reading one connection produced.
enum ReadOutcome {
    /// A complete request head (and body, drained) was read.
    Request(ParsedRequest),
    /// The server should reply with this status and plain-text body
    /// (`400` for a malformed head, `431` for an oversized one).
    Reply(u16, &'static str),
    /// Nothing to answer: the peer closed early or the read timed out.
    Silent,
}

/// A mock server bound to a listener, not yet serving. Call
/// [`run`](MockServer::run) to serve inline or
/// [`spawn`](MockServer::spawn) to serve on a background task.
#[derive(Debug)]
pub struct MockServer {
    listener: TcpListener,
    addr: SocketAddr,
    rules: Vec<MockRule>,
}

impl MockServer {
    /// Binds a listener at `addr` (port `0` picks a free port) and returns
    /// the server plus the address it actually bound. The server has no
    /// rules until [`with_rules`](MockServer::with_rules) is called, so it
    /// answers `404` to everything.
    pub async fn bind(addr: impl ToSocketAddrs) -> std::io::Result<(Self, SocketAddr)> {
        let listener = TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        Ok((
            Self {
                listener,
                addr,
                rules: Vec::new(),
            },
            addr,
        ))
    }

    /// The address the listener is bound to.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Replaces the rules with `rules`, tried in order, first match wins.
    pub fn with_rules(mut self, rules: Vec<MockRule>) -> Self {
        self.rules = rules;
        self
    }

    /// Appends one rule to the end of the rule list.
    pub fn add_rule(&mut self, rule: MockRule) {
        self.rules.push(rule);
    }

    /// Serves until the surrounding task is aborted: accepts one
    /// connection at a time and handles it fully before accepting the
    /// next. A failed or malformed connection is logged and skipped; the
    /// server only stops on a listener error or when this future is
    /// dropped (e.g. its task is aborted).
    pub async fn run(self) -> std::io::Result<()> {
        loop {
            let (mut stream, _) = self.listener.accept().await?;
            if let Err(err) = handle_connection(&mut stream, &self.rules).await {
                log::warn!("mock server: connection ended with error: {err}");
            }
        }
    }

    /// Spawns [`run`](MockServer::run) on a background task and returns a
    /// handle that owns it. Dropping the handle (or calling
    /// [`shutdown`](MockHandle::shutdown)) aborts the task and closes the
    /// listener. Must be called from within a Tokio runtime.
    pub fn spawn(self) -> MockHandle {
        let addr = self.addr;
        MockHandle {
            addr,
            handle: Some(tokio::spawn(self.run())),
        }
    }
}

/// Owns the background task serving a [`MockServer`]. Dropping it aborts
/// the serving task.
#[derive(Debug)]
pub struct MockHandle {
    addr: SocketAddr,
    handle: Option<JoinHandle<std::io::Result<()>>>,
}

impl MockHandle {
    /// The address the server is bound to.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Aborts the serving task, closes the listener, and waits for the
    /// task to finish. Consumes the handle; dropping it without awaiting
    /// aborts the task just the same.
    pub async fn shutdown(mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
            let _ = handle.await;
        }
    }
}

impl Drop for MockHandle {
    fn drop(&mut self) {
        if let Some(handle) = &self.handle {
            handle.abort();
        }
    }
}

/// Reads one request from `stream`, answers it, and finishes the
/// connection. Read failures after a request head was parsed are reported
/// to the caller; the serving loop logs them and carries on.
async fn handle_connection(stream: &mut TcpStream, rules: &[MockRule]) -> std::io::Result<()> {
    let response = match read_request(stream).await? {
        ReadOutcome::Request(request) => match rules.iter().find(|rule| rule.matches(&request)) {
            Some(rule) => rule.response.clone(),
            None => no_rule_matched(&request, rules.len()),
        },
        ReadOutcome::Reply(status, body) => MockResponse::text(status, body),
        ReadOutcome::Silent => return Ok(()),
    };
    write_response(stream, &response).await
}

fn no_rule_matched(request: &ParsedRequest, rule_count: usize) -> MockResponse {
    let body = format!(
        "Mock server: no rule matched {} {} ({} rule(s) configured)\n",
        request.method, request.target, rule_count
    );
    MockResponse::text(404, body).header("X-Mock", "no-rule-matched")
}

/// Reads a request head plus its `Content-Length` body (discarded) from
/// `stream`, bounded by [`MAX_HEADER_BYTES`] and [`READ_TIMEOUT`].
async fn read_request(stream: &mut TcpStream) -> std::io::Result<ReadOutcome> {
    match tokio::time::timeout(READ_TIMEOUT, read_request_inner(stream)).await {
        Ok(outcome) => outcome,
        Err(_) => {
            log::debug!("mock server: timed out reading a request");
            Ok(ReadOutcome::Silent)
        }
    }
}

async fn read_request_inner(stream: &mut TcpStream) -> std::io::Result<ReadOutcome> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(start) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
            break start + 4;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Ok(ReadOutcome::Reply(
                431,
                "Mock server: request head is too large\n",
            ));
        }
        match stream.read(&mut chunk).await? {
            0 => return Ok(ReadOutcome::Silent),
            n => buf.extend_from_slice(&chunk[..n]),
        }
    };
    if head_end > MAX_HEADER_BYTES {
        return Ok(ReadOutcome::Reply(
            431,
            "Mock server: request head is too large\n",
        ));
    }
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let Some(request) = parse_head(&head) else {
        return Ok(ReadOutcome::Reply(
            400,
            "Mock server: malformed request head\n",
        ));
    };
    // An unparsable Content-Length is a malformed head, not a silent 0:
    // draining the wrong number of bytes would desynchronize the reply.
    let content_length = match content_length_of(&request.headers) {
        Ok(length) => length,
        Err(()) => {
            return Ok(ReadOutcome::Reply(
                400,
                "Mock server: malformed Content-Length\n",
            ));
        }
    };
    // Drain (and discard) the body the client already announced, so the
    // reply goes out on a clean connection. Bytes past the body in the
    // buffer are ignored: this server speaks one request per connection.
    let already_read = buf.len().saturating_sub(head_end);
    let mut remaining = content_length.saturating_sub(already_read);
    while remaining > 0 {
        match stream.read(&mut chunk).await? {
            0 => break,
            n => remaining = remaining.saturating_sub(n),
        }
    }
    Ok(ReadOutcome::Request(request))
}

/// Parses the request line and headers of a request head. Returns `None`
/// when there is no request line to speak of; header lines without a `:`
/// are skipped rather than failing the whole request.
fn parse_head(head: &str) -> Option<ParsedRequest> {
    let mut lines = head.lines();
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let (path, query) = split_target(&target);
    let headers = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_owned(), value.trim().to_owned()))
        })
        .collect();
    Some(ParsedRequest {
        method,
        target,
        path,
        query,
        headers,
    })
}

/// Splits a request target into its path and raw query pairs. Absolute-form
/// targets (`http://host/path`) are reduced to their path; everything else
/// is taken as written — no percent-decoding.
fn split_target(target: &str) -> (String, Vec<(String, String)>) {
    let path_and_query = match target.split_once("://") {
        Some((_, rest)) => match rest.find('/') {
            Some(index) => &rest[index..],
            None => "/",
        },
        None => target,
    };
    let (path, query) = match path_and_query.split_once('?') {
        Some((path, query)) => (path, query),
        None => (path_and_query, ""),
    };
    let query = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((key, value)) => (key.to_owned(), value.to_owned()),
            None => (pair.to_owned(), String::new()),
        })
        .collect();
    (path.to_owned(), query)
}

/// The first `Content-Length` header, or `0` when absent. `Err(())` when
/// present but unparsable.
fn content_length_of(headers: &[(String, String)]) -> Result<usize, ()> {
    match headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
    {
        Some((_, value)) => value.trim().parse().map_err(|_| ()),
        None => Ok(0),
    }
}

/// Writes `response` as one `HTTP/1.1` reply with `Connection: close` and
/// shuts the write side down. Headers carrying CR or LF in the name or
/// value are dropped instead of being sent.
async fn write_response(stream: &mut TcpStream, response: &MockResponse) -> std::io::Result<()> {
    let status = if (100..=999).contains(&response.status) {
        response.status
    } else {
        500
    };
    let phrase = reason_phrase(status);
    let mut out = format!("HTTP/1.1 {status}{phrase}\r\n").into_bytes();
    for (name, value) in &response.headers {
        if name.eq_ignore_ascii_case("content-length") || name.eq_ignore_ascii_case("connection") {
            continue;
        }
        if name.contains(['\r', '\n']) || value.contains(['\r', '\n']) {
            log::warn!("mock server: dropping header with CR/LF: {name}");
            continue;
        }
        out.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            response.body.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&response.body);
    stream.write_all(&out).await?;
    stream.flush().await?;
    stream.shutdown().await
}

/// The status line suffix for `status`, such as ` OK` (note the leading
/// space), or empty for codes without a known phrase.
fn reason_phrase(status: u16) -> &'static str {
    match status {
        100 => " Continue",
        101 => " Switching Protocols",
        200 => " OK",
        201 => " Created",
        202 => " Accepted",
        204 => " No Content",
        301 => " Moved Permanently",
        302 => " Found",
        304 => " Not Modified",
        400 => " Bad Request",
        401 => " Unauthorized",
        403 => " Forbidden",
        404 => " Not Found",
        405 => " Method Not Allowed",
        408 => " Request Timeout",
        409 => " Conflict",
        418 => " I'm a Teapot",
        422 => " Unprocessable Entity",
        429 => " Too Many Requests",
        431 => " Request Header Fields Too Large",
        500 => " Internal Server Error",
        502 => " Bad Gateway",
        503 => " Service Unavailable",
        _ => "",
    }
}
