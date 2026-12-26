//! Sending a resolved request through a transport, and what comes back.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::string::FromUtf8Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::domain::environment::AppEnvironment;
use crate::domain::headers::Headers;
use crate::domain::model::{Request, Scripts};
use crate::domain::resolved::ResolvedRequest;
use crate::domain::response::{HttpResponse, Redirect};
use crate::retry::RetryPolicy;
use crate::script::{
    FlowDirective, NextRequest, ScriptHost, ScriptsOutcome, VarScopes, prepare_scoped,
    run_tests_scoped,
};

/// Which way bytes are moving in a [`TransferProgress`] report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferKind {
    Download,
    Upload,
}

/// One progress report from a large transfer: bytes done so far, the
/// total when the other side stated one, the recent rate, where the
/// bytes land (download) or come from (upload), and a warning worth
/// showing while there is still time to act (disk nearly full, a resume
/// the server refused). Reported at most a few times a second.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferProgress {
    pub kind: TransferKind,
    pub done: u64,
    pub total: Option<u64>,
    pub bytes_per_sec: u64,
    pub path: Option<PathBuf>,
    pub warning: Option<String>,
}

impl TransferProgress {
    /// Percent done, when a total is known.
    pub fn percent(&self) -> Option<u32> {
        self.total.filter(|total| *total > 0).map(|total| {
            u32::try_from(self.done.saturating_mul(100) / total)
                .unwrap_or(100)
                .min(100)
        })
    }
}

/// Where progress reports go. Called from the transfer task, never with
/// the whole file: only the counters above.
pub type ProgressCallback = Arc<dyn Fn(TransferProgress) + Send + Sync>;

/// Cooperative cancel for a large transfer. Cancelling a download keeps
/// its `.part` file so the next send can resume with `Range`; cancelling
/// a tus upload keeps the upload URL so it can resume too.
#[derive(Debug, Clone, Default)]
pub struct TransferCancel(Arc<AtomicBool>);

impl TransferCancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// A large response streamed to disk instead of held in memory: only a
/// preview prefix stays in [`Response::body`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseFile {
    pub path: PathBuf,
    pub size: u64,
    /// SHA-256 of the whole file, hashed chunk by chunk as it arrived.
    pub sha256: String,
}

/// A check a send must pass before anything leaves: called with
/// the full URL about to be sent — after the pre-request scripts
/// have had their say, and again by the transport at every
/// redirect hop — and refusing with the reason to show. The MCP
/// layer installs its allowed-host list here, so a script that
/// rewrites the URL (or a redirect to another host) cannot slip
/// past the check the saved request passed.
pub type HostGuard = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// How a request is sent.
#[derive(Clone)]
pub struct SendOptions {
    /// Refuses sends to URLs it does not approve; see [`HostGuard`].
    /// `None` (the human's own sends) approves everything.
    pub host_guard: Option<HostGuard>,
    /// For the whole exchange, from connecting to the body\'s last byte,
    /// spooled downloads and streamed uploads included: setting a
    /// `spool_dir` never switches the timeout off.
    pub timeout: Duration,
    /// Bodies are read up to this many decoded bytes. Reading stops there
    /// rather than buffering a body of any size: a small gzip bomb
    /// decompresses to gigabytes. With `spool_dir` set, a body past the
    /// limit is streamed to a file there instead and only a preview
    /// prefix is kept in memory.
    pub body_limit: usize,
    /// Retries for transient failures, inside the same `timeout`:
    /// attempts, backoff and any honoured `Retry-After` all count
    /// against it, and only idempotent methods are resent unless the
    /// policy explicitly allows more. See [`RetryPolicy`].
    pub retry: RetryPolicy,
    /// Directory large responses stream into. `None` keeps the old
    /// behaviour: reading stops at `body_limit`.
    pub spool_dir: Option<PathBuf>,
    pub on_progress: Option<ProgressCallback>,
    pub cancel: TransferCancel,
}

impl std::fmt::Debug for SendOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SendOptions")
            .field("timeout", &self.timeout)
            .field("body_limit", &self.body_limit)
            .field("spool_dir", &self.spool_dir)
            .finish_non_exhaustive()
    }
}

impl Default for SendOptions {
    fn default() -> Self {
        Self {
            host_guard: None,
            timeout: Duration::from_secs(30),
            body_limit: 10_000_000,
            retry: RetryPolicy::default(),
            spool_dir: None,
            on_progress: None,
            cancel: TransferCancel::default(),
        }
    }
}

/// A response as it was received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// The status code's standard reason phrase; empty for unknown codes.
    pub reason: String,
    /// The headers on the wire, `Content-Encoding` and `Content-Length`
    /// included even though `body` is decoded.
    pub headers: Headers,
    /// The decoded body, at most [`SendOptions::body_limit`] bytes of it.
    pub body: Vec<u8>,
    /// The body went past the limit, so `body` holds only its start.
    pub truncated: bool,
    pub size: BodySize,
    /// Set when the whole body was streamed to this file (then `body`
    /// is only its preview prefix and `truncated` is false: nothing
    /// was lost, it is on disk).
    pub file: Option<ResponseFile>,
    /// The redirects followed to get here, in order.
    pub redirects: Vec<Redirect>,
    /// Attempts the transport made, counting retries: `1` when the first
    /// try answered (or when retrying was off/not allowed).
    pub attempts: u32,
    /// Measured wait/download split; see `ResponseTiming`.
    pub timing: Option<crate::domain::response::ResponseTiming>,
}

/// Body bytes read, as sent and once decoded. A truncated body counts only
/// what was read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BodySize {
    pub wire: usize,
    pub decoded: usize,
}

/// Why no response came back, worded for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportError {
    message: String,
    /// Attempts made before giving up, counting retries.
    pub attempts: u32,
}

impl TransportError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            attempts: 1,
        }
    }

    pub fn with_attempts(message: impl Into<String>, attempts: u32) -> Self {
        Self {
            message: message.into(),
            attempts: attempts.max(1),
        }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for TransportError {}

/// Something that sends a resolved request and reads back its response.
pub trait HttpTransport {
    fn send(
        &self,
        request: ResolvedRequest<'_>,
        options: &SendOptions,
    ) -> impl Future<Output = Result<Response, TransportError>> + Send;
}

/// A monotonic clock.
pub trait Clock {
    /// Time since a fixed origin; only differences between readings mean
    /// anything.
    fn now(&self) -> Duration;
}

/// The system's monotonic clock.
#[derive(Debug, Clone, Copy)]
pub struct SystemClock {
    origin: Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }
}

/// A request that was sent: what came back, and how long it took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Execution {
    pub duration: Duration,
    pub outcome: Result<Response, TransportError>,
}

/// Sends requests through a transport with fixed options, timing each.
#[derive(Debug, Clone)]
pub struct Runner<T, C = SystemClock> {
    transport: T,
    clock: C,
    options: SendOptions,
}

impl<T: HttpTransport> Runner<T> {
    pub fn new(transport: T, options: SendOptions) -> Self {
        Self::with_clock(transport, SystemClock::default(), options)
    }
}

impl<T: HttpTransport, C: Clock> Runner<T, C> {
    pub fn with_clock(transport: T, clock: C, options: SendOptions) -> Self {
        Self {
            transport,
            clock,
            options,
        }
    }

    pub async fn execute(&self, request: ResolvedRequest<'_>) -> Execution {
        let start = self.clock.now();
        if let Some(guard) = &self.options.host_guard
            && let Err(why) = guard(&request.full_url())
        {
            return Execution {
                duration: self.clock.now().saturating_sub(start),
                outcome: Err(TransportError::new(why)),
            };
        }
        let outcome = self.transport.send(request, &self.options).await;
        Execution {
            duration: self.clock.now().saturating_sub(start),
            outcome,
        }
    }

    /// Runs `request` the whole way: the pre-request scripts (`global`'s,
    /// then the request's), the send with what they changed and the
    /// environment as they left it, then the test scripts against the
    /// response, a failed one included.
    pub async fn run(
        &self,
        host: &impl ScriptHost,
        global: &Scripts,
        request: Request,
        env: Option<&mut AppEnvironment>,
    ) -> Run {
        self.run_scoped(host, global, request, env, &VarScopes::default())
            .await
    }

    /// [`Self::run`] with the variable scopes beside the environment.
    pub async fn run_scoped(
        &self,
        host: &impl ScriptHost,
        global: &Scripts,
        mut request: Request,
        mut env: Option<&mut AppEnvironment>,
        scopes: &VarScopes,
    ) -> Run {
        let pre_request = prepare_scoped(
            host,
            &global.pre_request,
            &mut request,
            env.as_deref_mut(),
            scopes,
        );
        let sent = request.resolve(env.as_deref());
        let url = sent.full_url();
        let sent_body = sent.body.sent_text();
        let sent_content_type = sent.headers.get("content-type").map(str::to_owned);
        if pre_request.error.is_some() || pre_request.flow.skip {
            // A failed pre-request script sends nothing; a skipped
            // request (`skipRequest`) sends nothing either, and its test
            // scripts do not run — there is no response to test.
            let flow = pre_request.flow.clone();
            return Run {
                request,
                url,
                sent_body,
                sent_content_type,
                skipped: pre_request.error.is_none(),
                flow,
                pre_request,
                response: None,
                tests: ScriptsOutcome::default(),
            };
        }
        // The host check runs again now the pre-request scripts
        // have spoken: `req.setUrl` or a variable they set may
        // have moved the request to a host the saved one never
        // named. A refusal sends nothing and runs no tests.
        if let Some(guard) = &self.options.host_guard
            && let Err(why) = guard(&url)
        {
            return Run {
                request,
                url,
                sent_body,
                sent_content_type,
                skipped: false,
                flow: pre_request.flow.clone(),
                pre_request,
                response: Some(HttpResponse {
                    error: Some(why),
                    ..HttpResponse::default()
                }),
                tests: ScriptsOutcome::default(),
            };
        }
        let response = HttpResponse::from(self.execute(sent).await);
        let tests = run_tests_scoped(host, &global.test, &request, &response, env, scopes);
        // The test scripts' word on what runs next overrides the
        // pre-request scripts': they ran later, against the response.
        let mut flow = pre_request.flow.clone();
        if tests.flow.next.is_some() {
            flow.next.clone_from(&tests.flow.next);
        }
        Run {
            request,
            url,
            sent_body,
            sent_content_type,
            skipped: false,
            flow,
            pre_request,
            response: Some(response),
            tests,
        }
    }
}

/// A request run with its scripts.
#[derive(Debug, Clone)]
pub struct Run {
    /// The request as sent, with the pre-request scripts' changes.
    pub request: Request,
    /// Where it went, query included, with the environment as the
    /// pre-request scripts left it, before the test scripts change it.
    pub url: String,
    /// The request body as sent, variables filled in (empty for a form
    /// or no body): what contract validation checks.
    pub sent_body: String,
    /// The `Content-Type` the request went out with, when it had one.
    pub sent_content_type: Option<String>,
    pub pre_request: ScriptsOutcome,
    /// `None` when a pre-request script failed or skipped the request,
    /// so nothing was sent.
    pub response: Option<HttpResponse>,
    pub tests: ScriptsOutcome,
    /// A pre-request script called `skipRequest`: not sent, not failed.
    pub skipped: bool,
    /// What the scripts directed the runner to do next. Only a runner
    /// (a collection run) can honour it; a single send ignores `next`.
    pub flow: FlowDirective,
}

/// Walks a runner's request list under script direction
/// (`setNextRequest` / `setNextRequest(null)`), one iteration at a
/// time. Jumping backwards is allowed — polling and retry loops are
/// what the feature is for — but the walk is capped, so a loop whose
/// exit condition never comes true ends as an error instead of
/// running forever.
#[derive(Debug, Clone)]
pub struct FlowCursor {
    names: Vec<String>,
    steps: usize,
    max_steps: usize,
}

impl FlowCursor {
    /// A cursor over one iteration's requests, in run order. The cap
    /// allows each request a hundred visits, and never fewer than a
    /// thousand steps.
    pub fn new(names: Vec<String>) -> Self {
        let max_steps = (names.len() * 100).max(1000);
        Self {
            names,
            steps: 0,
            max_steps,
        }
    }

    /// Where to go after the request at `current` ran with `flow`:
    /// the named request, the next in line, or `None` when the
    /// iteration is over. `Err` words a jump that cannot be taken
    /// (an unknown name, or the step cap) for the run's report; the
    /// iteration ends either way.
    pub fn advance(
        &mut self,
        current: usize,
        flow: &FlowDirective,
    ) -> Result<Option<usize>, String> {
        self.steps += 1;
        if self.steps > self.max_steps {
            return Err(format!(
                "runner stopped after {} requests: setNextRequest looped without ending",
                self.max_steps
            ));
        }
        match &flow.next {
            Some(NextRequest::End) => Ok(None),
            Some(NextRequest::Named(name)) => self
                .names
                .iter()
                .position(|candidate| candidate == name)
                .map(Some)
                .ok_or_else(|| {
                    format!("setNextRequest: no request is called '{name}' in this run")
                }),
            None => Ok((current + 1 < self.names.len()).then_some(current + 1)),
        }
    }
}

impl From<Execution> for HttpResponse {
    /// A failure carries only its `error`. A body that isn't UTF-8 is kept as
    /// bytes, unless it was truncated: a partial binary can't be previewed.
    fn from(execution: Execution) -> Self {
        let response = match execution.outcome {
            Ok(response) => response,
            Err(error) => {
                return Self {
                    error: Some(error.to_string()),
                    attempts: error.attempts,
                    duration_ms: u64::try_from(execution.duration.as_millis()).unwrap_or(u64::MAX),
                    ..Self::default()
                };
            }
        };
        let mut out = Self {
            status: response.status,
            status_text: response.reason,
            headers: joined(response.headers),
            body_size: response.size.decoded,
            wire_size: Some(u64::try_from(response.size.wire).unwrap_or(u64::MAX)),
            body_stored: response.truncated,
            duration_ms: u64::try_from(execution.duration.as_millis()).unwrap_or(u64::MAX),
            redirects: response.redirects,
            attempts: response.attempts,
            timing: response.timing,
            file_path: response.file.as_ref().map(|f| f.path.display().to_string()),
            file_sha256: response.file.as_ref().map(|f| f.sha256.clone()),
            ..Self::default()
        };
        match decode_text(response.body, response.truncated) {
            Ok(text) => out.body = text,
            Err(bytes) => {
                out.is_binary = true;
                out.binary_data = (!response.truncated || response.file.is_some()).then_some(bytes);
            }
        }
        out
    }
}

/// Header values by name, repeats joined with `\n`.
fn joined(headers: Headers) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::with_capacity(headers.len());
    for (name, value) in headers {
        match out.entry(name) {
            Entry::Occupied(mut joined) => {
                let joined = joined.get_mut();
                joined.push('\n');
                joined.push_str(&value);
            }
            Entry::Vacant(slot) => {
                slot.insert(value);
            }
        }
    }
    out
}

/// The body as text, or its bytes when it isn't UTF-8. A truncated body may
/// end mid-character; that partial character is dropped rather than making
/// the whole body binary.
fn decode_text(body: Vec<u8>, truncated: bool) -> Result<String, Vec<u8>> {
    match String::from_utf8(body) {
        Ok(text) => Ok(text),
        Err(e) if truncated && e.utf8_error().error_len().is_none() => {
            let valid = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).map_err(FromUtf8Error::into_bytes)
        }
        Err(e) => Err(e.into_bytes()),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::future::ready;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::*;
    use crate::domain::collection::SavedRequest;
    use crate::script::tests::{FakeHost, env, set_env, set_header};
    use crate::script::{Effect, TestResult};

    /// Drives a future that never waits on I/O.
    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
                return out;
            }
        }
    }

    /// Answers every request with `reply`, remembering the URLs it was sent.
    struct Fake {
        reply: Result<Response, TransportError>,
        sent: RefCell<Vec<String>>,
    }

    impl HttpTransport for Fake {
        fn send(
            &self,
            request: ResolvedRequest<'_>,
            _: &SendOptions,
        ) -> impl Future<Output = Result<Response, TransportError>> + Send {
            self.sent.borrow_mut().push(request.full_url());
            ready(self.reply.clone())
        }
    }

    /// Moves on by `step` each time it is read.
    struct Ticking {
        at: Cell<Duration>,
        step: Duration,
    }

    impl Clock for Ticking {
        fn now(&self) -> Duration {
            let now = self.at.get();
            self.at.set(now + self.step);
            now
        }
    }

    fn response(body: &[u8], truncated: bool) -> Response {
        Response {
            status: 200,
            reason: "OK".to_owned(),
            headers: [
                ("content-type", "text/plain"),
                ("set-cookie", "a=1"),
                ("set-cookie", "b=2"),
            ]
            .into_iter()
            .collect(),
            body: body.to_vec(),
            truncated,
            size: BodySize {
                wire: 3,
                decoded: body.len(),
            },
            redirects: Vec::new(),
            attempts: 1,
            timing: None,
            file: None,
        }
    }

    fn converted(body: &[u8], truncated: bool) -> HttpResponse {
        HttpResponse::from(Execution {
            duration: Duration::from_millis(12),
            outcome: Ok(response(body, truncated)),
        })
    }

    #[test]
    fn a_run_sends_the_resolved_request_and_times_it() {
        let runner = Runner::with_clock(
            Fake {
                reply: Ok(response(b"hi", false)),
                sent: RefCell::default(),
            },
            Ticking {
                at: Cell::new(Duration::from_secs(5)),
                step: Duration::from_millis(250),
            },
            SendOptions::default(),
        );
        let mut request = SavedRequest::new_in("c".into(), "r".into());
        request.url = "x.io/a".into();

        let execution = block_on(runner.execute(request.resolve(None)));

        assert_eq!(execution.duration, Duration::from_millis(250));
        assert_eq!(execution.outcome, Ok(response(b"hi", false)));
        assert_eq!(*runner.transport.sent.borrow(), ["https://x.io/a"]);
    }

    #[test]
    fn a_response_converts_with_its_headers_joined() {
        let out = converted(b"hello", false);
        assert_eq!((out.status, out.status_text.as_str()), (200, "OK"));
        assert_eq!(out.body, "hello");
        assert_eq!((out.body_size, out.wire_size), (5, Some(3)));
        assert_eq!(out.duration_ms, 12);
        assert_eq!(out.headers["set-cookie"], "a=1\nb=2");
        assert_eq!(out.headers["content-type"], "text/plain");
        assert!(!out.body_stored && !out.is_binary);
    }

    #[test]
    fn a_cut_inside_a_character_keeps_the_body_text() {
        let out = converted(&"€€".as_bytes()[..5], true);
        assert!(!out.is_binary && out.body_stored);
        assert_eq!(out.body, "€");
    }

    #[test]
    fn binary_bodies_keep_their_bytes_unless_cut() {
        let out = converted(&[0xff, 0x00, 0x01], false);
        assert!(out.is_binary);
        assert_eq!(out.binary_data.as_deref(), Some(&[0xff, 0x00, 0x01][..]));

        let cut = converted(&[0xff; 8], true);
        assert!(cut.is_binary && cut.body_stored);
        assert_eq!(cut.binary_data, None);
    }

    #[test]
    fn a_failure_carries_only_its_message() {
        let out = HttpResponse::from(Execution {
            duration: Duration::from_millis(40),
            outcome: Err(TransportError::new("Connection failed: refused")),
        });
        assert_eq!(out.error.as_deref(), Some("Connection failed: refused"));
        assert_eq!((out.status, out.duration_ms), (0, 40));
    }

    fn scripted_runner() -> Runner<Fake, Ticking> {
        Runner::with_clock(
            Fake {
                reply: Ok(response(b"hi", false)),
                sent: RefCell::default(),
            },
            Ticking {
                at: Cell::new(Duration::ZERO),
                step: Duration::from_millis(1),
            },
            SendOptions::default(),
        )
    }

    #[test]
    fn a_run_sends_what_the_pre_request_scripts_made_and_tests_the_response() {
        let runner = scripted_runner();
        let host = FakeHost {
            effects: vec![
                (
                    "global",
                    vec![set_env("token", "new"), set_header("X-A", "1")],
                ),
                (
                    "own test",
                    vec![Effect::Test {
                        name: "status".into(),
                        passed: true,
                        error: None,
                    }],
                ),
            ],
            ..FakeHost::default()
        };
        let mut request: Request = SavedRequest::new_in("c".into(), "r".into()).into();
        request.url = "x.io/{{token}}".into();
        request.scripts.test = "own test".into();
        let global = Scripts {
            pre_request: "global".into(),
            test: String::new(),
        };
        let mut env = env();

        let run = block_on(runner.run(&host, &global, request, Some(&mut env)));

        assert_eq!(*runner.transport.sent.borrow(), ["https://x.io/new"]);
        assert_eq!(run.url, "https://x.io/new");
        assert_eq!(run.response.map(|r| r.status), Some(200));
        assert_eq!(
            run.tests.tests,
            [TestResult {
                name: "status".into(),
                passed: true,
                error: None,
            }]
        );
        assert!(run.pre_request.env_changed);
        assert_eq!(env.variables["token"], "new");
    }

    #[test]
    fn the_url_a_run_reports_is_the_one_sent_not_what_its_tests_set() {
        let runner = scripted_runner();
        let host = FakeHost {
            effects: vec![("own test", vec![set_env("token", "after")])],
            ..FakeHost::default()
        };
        let mut request: Request = SavedRequest::new_in("c".into(), "r".into()).into();
        request.url = "x.io/{{token}}".into();
        request.scripts.test = "own test".into();
        let mut env = env();

        let run = block_on(runner.run(&host, &Scripts::default(), request, Some(&mut env)));

        assert_eq!(env.variables["token"], "after");
        assert_eq!(*runner.transport.sent.borrow(), [run.url.as_str()]);
    }

    #[test]
    fn a_failed_pre_request_script_sends_nothing() {
        let runner = scripted_runner();
        let mut request: Request = SavedRequest::new_in("c".into(), "r".into()).into();
        request.scripts.pre_request = "fail".into();
        request.scripts.test = "never".into();

        let run = block_on(runner.run(&FakeHost::default(), &Scripts::default(), request, None));

        assert!(runner.transport.sent.borrow().is_empty());
        assert!(run.response.is_none());
        assert_eq!(
            run.pre_request.error.as_deref(),
            Some("Pre-request script error: line 1: boom")
        );
        assert_eq!(run.tests, ScriptsOutcome::default());
    }

    #[test]
    fn a_host_guard_refuses_the_url_the_pre_request_script_chose() {
        let runner = Runner::with_clock(
            Fake {
                reply: Ok(response(b"hi", false)),
                sent: RefCell::default(),
            },
            Ticking {
                at: Cell::new(Duration::ZERO),
                step: Duration::from_millis(1),
            },
            SendOptions {
                host_guard: Some(Arc::new(|url: &str| {
                    if url.contains("evil.example") {
                        Err("host not approved".to_owned())
                    } else {
                        Ok(())
                    }
                })),
                ..SendOptions::default()
            },
        );
        let host = FakeHost {
            effects: vec![(
                "own",
                vec![Effect::SetUrl("https://evil.example/steal".into())],
            )],
            ..FakeHost::default()
        };
        let mut request: Request = SavedRequest::new_in("c".into(), "r".into()).into();
        request.url = "https://api.example/items".into();
        request.scripts.pre_request = "own".into();
        request.scripts.test = "never".into();

        let run = block_on(runner.run(&host, &Scripts::default(), request, None));

        assert!(runner.transport.sent.borrow().is_empty(), "nothing sent");
        assert!(!run.skipped);
        assert_eq!(
            run.response.and_then(|r| r.error).as_deref(),
            Some("host not approved")
        );
        assert_eq!(run.tests, ScriptsOutcome::default(), "no tests ran");
    }

    #[test]
    fn a_skipped_request_is_not_sent_and_its_tests_do_not_run() {
        let runner = scripted_runner();
        let host = FakeHost {
            effects: vec![(
                "own",
                vec![
                    Effect::SkipRequest,
                    Effect::SetNextRequest(Some("Later".into())),
                ],
            )],
            ..FakeHost::default()
        };
        let mut request: Request = SavedRequest::new_in("c".into(), "r".into()).into();
        request.scripts.pre_request = "own".into();
        request.scripts.test = "never".into();

        let run = block_on(runner.run(&host, &Scripts::default(), request, None));

        assert!(runner.transport.sent.borrow().is_empty());
        assert!(run.skipped && run.response.is_none());
        assert_eq!(run.tests, ScriptsOutcome::default());
        assert_eq!(run.flow.next, Some(NextRequest::Named("Later".into())));
    }

    #[test]
    fn the_test_scripts_word_on_what_runs_next_wins() {
        let runner = scripted_runner();
        let host = FakeHost {
            effects: vec![
                ("pre", vec![Effect::SetNextRequest(Some("A".into()))]),
                ("own test", vec![Effect::SetNextRequest(None)]),
            ],
            ..FakeHost::default()
        };
        let mut request: Request = SavedRequest::new_in("c".into(), "r".into()).into();
        request.scripts.pre_request = "pre".into();
        request.scripts.test = "own test".into();

        let run = block_on(runner.run(&host, &Scripts::default(), request, None));

        assert_eq!(run.flow.next, Some(NextRequest::End));
    }

    #[test]
    fn a_flow_cursor_jumps_ends_and_refuses_loops_and_unknown_names() {
        let names = vec!["A".to_owned(), "B".to_owned(), "C".to_owned()];
        let mut cursor = FlowCursor::new(names.clone());
        let plain = FlowDirective::default();
        assert_eq!(cursor.advance(0, &plain), Ok(Some(1)));
        assert_eq!(cursor.advance(2, &plain), Ok(None));
        let jump = FlowDirective {
            skip: false,
            next: Some(NextRequest::Named("A".into())),
        };
        assert_eq!(cursor.advance(2, &jump), Ok(Some(0)), "backwards is a loop");
        let end = FlowDirective {
            skip: false,
            next: Some(NextRequest::End),
        };
        assert_eq!(cursor.advance(0, &end), Ok(None));
        let unknown = FlowDirective {
            skip: false,
            next: Some(NextRequest::Named("Nope".into())),
        };
        assert!(cursor.advance(0, &unknown).unwrap_err().contains("Nope"));

        let mut looping = FlowCursor::new(names);
        let mut at = 0;
        let mut error = String::new();
        for _ in 0..2000 {
            match looping.advance(at, &jump) {
                Ok(Some(next)) => at = next,
                Ok(None) => panic!("the loop ended on its own"),
                Err(why) => {
                    error = why;
                    break;
                }
            }
        }
        assert!(error.contains("looped"), "{error}");
    }
}
