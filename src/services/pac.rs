//! Proxy Auto-Config (PAC) support: fetch a PAC script, evaluate it for a
//! request URL, and build an HTTP client that sends through the proxy it
//! names. Fetched and evaluated at the app layer, so `nyawit-http` (which
//! only knows the environment proxies) stays PAC-free.
//!
//! # Evaluation: Boa JavaScript, with the subset evaluator as fallback
//!
//! A PAC file is JavaScript (`FindProxyForURL(url, host)` plus helper
//! functions). The app's scripting engine (`nyawit-engine`, exposed as
//! `nyawit_script::Engine` / `nyawit_core::script::ScriptHost`) cannot run
//! one: it has no function definitions, no `if`/`return`, no string return
//! channel (its effects are `set_env`/`set_header`/`set_body`/`test`/`print`),
//! and none of the PAC helper built-ins. So PAC scripts run on a real
//! JavaScript engine, Boa ([`boa_engine`]), with the PAC helper functions
//! registered natively and a loop-iteration limit as the sandbox bound.
//! If Boa fails — a script error, the loop limit, anything — the small
//! deterministic subset evaluator below gets the same script: it covers
//! the PAC patterns corporate files actually use (`return` strings,
//! `if`/`else` chains, `var` strings, `||`/`&&`/`!` conditions, and the
//! `shExpMatch`/`isPlainHostName`/`dnsDomainIs`/`localHostOrDomainIs`/
//! `isInNet`/`isResolvable` helpers). If both fail, the error is reported
//! and the caller falls back to sending directly — visible in the status
//! line, never a silent misroute.
//!
//! Helpers registered in Boa: `shExpMatch`, `isPlainHostName`,
//! `dnsDomainIs`, `localHostOrDomainIs`, `isInNet`/`isInSubnet`,
//! `isResolvable`, `dnsResolve`, `myIpAddress`, plus no-op `alert` and
//! identity `sortIPList`. Still not supported: SOCKS proxies in the
//! result (an error, as before).
//!
//! The PAC script is fetched fresh for every send (no caching): PAC files
//! are small, and a cached copy silently going stale when the network or
//! the file changes is worse than one extra fetch. A per-send proxy client
//! is likewise built fresh when the decision is a proxy.

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr, ToSocketAddrs as _};
use std::time::Duration;

use crate::services::http::TlsOptions;

/// Largest PAC script accepted; real files are a few kilobytes.
const MAX_PAC_BYTES: usize = 1_000_000;

/// Hosts a PAC proxy is never used for. Mirrors the private `LOOPBACK` list
/// in `nyawit-http`'s client builder: a proxy cannot reach the user's own
/// machine. Kept in step by hand until `nyawit-http` exports it.
const LOOPBACK: &str = "localhost,127.0.0.0/8,::1";

/// What PAC decided for one request URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PacDecision {
    /// Send without a proxy (the normal client, environment proxies and all).
    Direct,
    /// Send through this HTTP proxy `host:port` (an IPv6 host keeps its
    /// brackets: `[::1]:8080`).
    Proxy { host_port: String },
}

/// Normalizes a PAC URL typed in Settings: trimmed, with a blank field
/// turning PAC off.
pub(crate) fn normalize_pac_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// A PAC outcome computed for a send that has not gone out yet, handed back
/// to the UI thread through [`store_pending`] / [`take_pending`] so the send
/// can pick its client (and report a PAC failure in the status line) there.
pub(crate) struct PendingPac {
    pub(crate) tab_id: String,
    /// `JobManager` generation of the fetch that produced this, so an abort
    /// issued while PAC was resolving drops the send instead of firing it.
    pub(crate) generation: u64,
    pub(crate) outcome: Result<PacDecision, String>,
}

/// Where the in-flight PAC outcome waits; a single slot is enough because
/// only the active tab's send resolves PAC, and storing overwrites.
static PENDING_PAC: std::sync::Mutex<Option<PendingPac>> = std::sync::Mutex::new(None);

/// Records `pending` for the tab whose re-issued send consumes it.
pub(crate) fn store_pending(pending: PendingPac) {
    let mut slot = PENDING_PAC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = Some(pending);
}

/// Takes the pending outcome for `tab_id`, leaving another tab's in place.
pub(crate) fn take_pending(tab_id: &str) -> Option<PendingPac> {
    let mut slot = PENDING_PAC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    slot.as_ref()
        .is_some_and(|pending| pending.tab_id == tab_id)
        .then(|| slot.take())
        .flatten()
}

/// How long a send waits for its PAC script. The normal client sets no
/// timeout of its own (the per-request timeout is the runner's), and a PAC
/// fetch must never hang a send indefinitely.
const PAC_FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// Fetches the PAC script at `url` with `client` (the app's normal client,
/// so environment proxies apply to the fetch itself), giving up after
/// [`PAC_FETCH_TIMEOUT`].
pub(crate) async fn fetch_pac(client: &reqwest::Client, url: &str) -> Result<String, String> {
    match tokio::time::timeout(PAC_FETCH_TIMEOUT, fetch_pac_unbounded(client, url)).await {
        Ok(outcome) => outcome,
        Err(_) => Err(format!(
            "couldn't fetch the PAC script from {url}: timed out after {}s",
            PAC_FETCH_TIMEOUT.as_secs()
        )),
    }
}

async fn fetch_pac_unbounded(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("couldn't fetch the PAC script from {url}: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "couldn't fetch the PAC script from {url}: HTTP {status}"
        ));
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_PAC_BYTES as u64)
    {
        return Err(format!(
            "the PAC script at {url} is larger than {MAX_PAC_BYTES} bytes"
        ));
    }
    let script = response
        .text()
        .await
        .map_err(|e| format!("couldn't read the PAC script from {url}: {e}"))?;
    if script.len() > MAX_PAC_BYTES {
        return Err(format!(
            "the PAC script at {url} is larger than {MAX_PAC_BYTES} bytes"
        ));
    }
    Ok(script)
}

/// Fetches the PAC script at `pac_url` and decides how `target_url` goes
/// out. Every failure is a plain, user-worded message; the caller decides
/// whether to fall back to a direct send.
pub(crate) async fn resolve_pac(
    client: &reqwest::Client,
    pac_url: &str,
    target_url: &str,
) -> Result<PacDecision, String> {
    let script = fetch_pac(client, pac_url).await?;
    evaluate_pac(&script, target_url)
}

/// Parses a `FindProxyForURL` result: `DIRECT`, `PROXY host:port`, separated
/// by `;`. The first entry that can be used wins; an unusable entry is
/// passed over, but a `SOCKS` entry is an error rather than a skip — it is
/// a real directive this build cannot honor (the `socks` feature is off),
/// and quietly using the fallback behind it would hide that.
pub(crate) fn parse_pac_result(result: &str) -> Result<PacDecision, String> {
    let mut last_error: Option<String> = None;
    for token in result.split(';') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let mut words = token.split_whitespace();
        let Some(keyword) = words.next() else {
            continue;
        };
        let upper = keyword.to_ascii_uppercase();
        match upper.as_str() {
            "DIRECT" => return Ok(PacDecision::Direct),
            "PROXY" => match words.next() {
                Some(host_port) if valid_host_port(host_port) => {
                    return Ok(PacDecision::Proxy {
                        host_port: host_port.to_owned(),
                    });
                }
                Some(host_port) => {
                    last_error = Some(format!(
                        "PAC returned an invalid PROXY endpoint '{host_port}'"
                    ));
                }
                None => last_error = Some("PAC returned PROXY without a host:port".to_owned()),
            },
            "SOCKS" | "SOCKS4" | "SOCKS5" => {
                return Err(format!(
                    "PAC returned a {keyword} proxy, which Nyawit API does not support (only HTTP PROXY endpoints)"
                ));
            }
            other => last_error = Some(format!("PAC returned an unknown directive '{other}'")),
        }
    }
    Err(last_error.unwrap_or_else(|| "PAC returned no DIRECT/PROXY directive".to_owned()))
}

/// Whether `value` is a usable `host:port` (bracketed IPv6 included, port
/// in 1..=65535).
fn valid_host_port(value: &str) -> bool {
    let value = value.trim();
    if value.starts_with('[') {
        return value.rsplit_once("]:").is_some_and(|(host, port)| {
            !host[1..].is_empty() && port.parse::<u16>().is_ok_and(|port| port > 0)
        });
    }
    let Some((host, port)) = value.rsplit_once(':') else {
        return false;
    };
    !host.is_empty()
        && !host.contains(char::is_whitespace)
        && !host.contains('/')
        && port.parse::<u16>().is_ok_and(|port| port > 0)
}

/// A client like the app's normal one (same [`TlsOptions`] handling as
/// `nyawit_http::build_client_with`, including its fall-back to default TLS
/// settings) but sending everything through `http://host_port` instead of
/// the environment proxies, except loopback hosts. The TLS/client-building
/// logic lives in `nyawit-http` (`build_client_with_proxy`); this only
/// translates the PAC decision into a reqwest proxy.
pub(crate) fn build_pac_client(
    options: &TlsOptions,
    host_port: &str,
) -> Result<reqwest::Client, String> {
    let proxy = reqwest::Proxy::all(format!("http://{host_port}"))
        .map_err(|e| format!("invalid PAC proxy '{host_port}': {e}"))?
        .no_proxy(reqwest::NoProxy::from_string(LOOPBACK));
    nyawit_http::build_client_with_proxy(options, proxy)
}

// ── The subset evaluator ─────────────────────────────────────────────────────

/// Runs `script` for `url` and parses what `FindProxyForURL` returns:
/// Boa JavaScript first (full language, PAC helpers registered), the
/// subset evaluator below as fallback when Boa fails.
pub(crate) fn evaluate_pac(script: &str, url: &str) -> Result<PacDecision, String> {
    match evaluate_pac_js(script, url) {
        Ok(decision) => Ok(decision),
        Err(js_error) => evaluate_pac_subset(script, url).map_err(|_| js_error),
    }
}

/// Loop iterations Boa may run before it errors out: PAC files decide in
/// microseconds, so this is a sandbox bound, not a working limit.
const PAC_LOOP_LIMIT: u64 = 1_000_000;

/// Runs `script` on Boa for `url`. The script sees only the PAC helpers
/// registered below — no host objects, no IO — and its loops are bounded
/// by [`PAC_LOOP_LIMIT`].
fn evaluate_pac_js(script: &str, url: &str) -> Result<PacDecision, String> {
    use boa_engine::{Context, JsValue, Source, js_string};

    let parsed = reqwest::Url::parse(url)
        .map_err(|e| format!("PAC: couldn't parse the request URL '{url}': {e}"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| format!("PAC: the request URL '{url}' has no host"))?
        .to_owned();

    let mut context = Context::default();
    context
        .runtime_limits_mut()
        .set_loop_iteration_limit(PAC_LOOP_LIMIT);
    register_pac_helpers(&mut context)?;
    context
        .eval(Source::from_bytes(script))
        .map_err(|e| format!("PAC script failed to run: {e}"))?;

    let found = context
        .global_object()
        .get(js_string!("FindProxyForURL"), &mut context)
        .map_err(|e| format!("PAC script failed to run: {e}"))?;
    let Some(function) = found.as_callable() else {
        return Err("PAC script does not define FindProxyForURL".to_owned());
    };
    let result = function
        .call(
            &JsValue::undefined(),
            &[
                JsValue::from(boa_engine::js_string!(url)),
                JsValue::from(boa_engine::js_string!(host.as_str())),
            ],
            &mut context,
        )
        .map_err(|e| format!("FindProxyForURL failed: {e}"))?;
    if result.is_undefined() {
        return Err(
            "FindProxyForURL returned nothing (no return statement was reached)".to_owned(),
        );
    }
    let text = result
        .to_string(&mut context)
        .map_err(|e| format!("FindProxyForURL failed: {e}"))?
        .to_std_string_lossy();
    parse_pac_result(&text)
}

fn register_pac_helpers(context: &mut boa_engine::Context) -> Result<(), String> {
    use boa_engine::{Context, JsResult, JsValue, NativeFunction, js_string};
    type PacFn = fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>;
    let helpers: &[(&str, usize, PacFn)] = &[
        ("shExpMatch", 2, pac_sh_exp_match),
        ("isPlainHostName", 1, pac_is_plain_host_name),
        ("dnsDomainIs", 2, pac_dns_domain_is),
        ("localHostOrDomainIs", 2, pac_local_host_or_domain_is),
        ("isInNet", 3, pac_is_in_net),
        ("isInSubnet", 3, pac_is_in_net),
        ("isResolvable", 1, pac_is_resolvable),
        ("dnsResolve", 1, pac_dns_resolve),
        ("myIpAddress", 0, pac_my_ip_address),
        ("alert", 1, pac_alert),
        ("sortIPList", 1, pac_sort_ip_list),
    ];
    for (name, arity, function) in helpers {
        context
            .register_global_builtin_callable(
                js_string!(*name),
                *arity,
                NativeFunction::from_fn_ptr(*function),
            )
            .map_err(|e| format!("PAC helpers could not be registered: {e}"))?;
    }
    Ok(())
}

/// The `index`th argument as a string the way JavaScript would spell it
/// (missing arguments and conversion failures read as empty).
fn pac_arg(
    args: &[boa_engine::JsValue],
    index: usize,
    context: &mut boa_engine::Context,
) -> String {
    args.get(index).map_or_else(String::new, |value| {
        value
            .to_string(context)
            .map_or_else(|_| String::new(), |s| s.to_std_string_lossy())
    })
}

fn pac_sh_exp_match(
    _this: &boa_engine::JsValue,
    args: &[boa_engine::JsValue],
    context: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    let text = pac_arg(args, 0, context);
    let pattern = pac_arg(args, 1, context);
    Ok(boa_engine::JsValue::from(sh_exp_match(&text, &pattern)))
}

fn pac_is_plain_host_name(
    _this: &boa_engine::JsValue,
    args: &[boa_engine::JsValue],
    context: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    Ok(boa_engine::JsValue::from(is_plain_host_name(&pac_arg(
        args, 0, context,
    ))))
}

fn pac_dns_domain_is(
    _this: &boa_engine::JsValue,
    args: &[boa_engine::JsValue],
    context: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    let host = pac_arg(args, 0, context);
    let domain = pac_arg(args, 1, context);
    Ok(boa_engine::JsValue::from(dns_domain_is(&host, &domain)))
}

fn pac_local_host_or_domain_is(
    _this: &boa_engine::JsValue,
    args: &[boa_engine::JsValue],
    context: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    let host = pac_arg(args, 0, context);
    let domain = pac_arg(args, 1, context);
    Ok(boa_engine::JsValue::from(local_host_or_domain_is(
        &host, &domain,
    )))
}

fn pac_is_in_net(
    _this: &boa_engine::JsValue,
    args: &[boa_engine::JsValue],
    context: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    let host = pac_arg(args, 0, context);
    let pattern = pac_arg(args, 1, context);
    let mask = pac_arg(args, 2, context);
    let mask = (!mask.is_empty()).then_some(mask.as_str());
    Ok(boa_engine::JsValue::from(is_in_net(&host, &pattern, mask)))
}

fn pac_is_resolvable(
    _this: &boa_engine::JsValue,
    args: &[boa_engine::JsValue],
    context: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    Ok(boa_engine::JsValue::from(is_resolvable(&pac_arg(
        args, 0, context,
    ))))
}

fn pac_dns_resolve(
    _this: &boa_engine::JsValue,
    args: &[boa_engine::JsValue],
    context: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    let host = pac_arg(args, 0, context);
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Ok(boa_engine::JsValue::from(boa_engine::js_string!(
            ip.to_string().as_str()
        )));
    }
    let resolved = (host.as_str(), 0)
        .to_socket_addrs()
        .ok()
        .and_then(|mut addrs| addrs.next())
        .map_or_else(String::new, |addr| addr.ip().to_string());
    Ok(boa_engine::JsValue::from(boa_engine::js_string!(
        resolved.as_str()
    )))
}

fn pac_my_ip_address(
    _this: &boa_engine::JsValue,
    _args: &[boa_engine::JsValue],
    _context: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    // The user's outbound-facing address, without sending anything: a
    // UDP socket "connected" to a public resolver only picks a route.
    let mine = std::net::UdpSocket::bind("0.0.0.0:0")
        .ok()
        .and_then(|socket| {
            socket.connect("8.8.8.8:80").ok()?;
            socket.local_addr().ok()
        })
        .map_or_else(|| "127.0.0.1".to_owned(), |addr| addr.ip().to_string());
    Ok(boa_engine::JsValue::from(boa_engine::js_string!(
        mine.as_str()
    )))
}

fn pac_alert(
    _this: &boa_engine::JsValue,
    _args: &[boa_engine::JsValue],
    _context: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    Ok(boa_engine::JsValue::undefined())
}

fn pac_sort_ip_list(
    _this: &boa_engine::JsValue,
    args: &[boa_engine::JsValue],
    _context: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    Ok(args
        .first()
        .cloned()
        .unwrap_or_else(boa_engine::JsValue::undefined))
}

/// Runs the supported subset of `script` for `url` (see the module docs) and
/// parses what `FindProxyForURL` returns.
fn evaluate_pac_subset(script: &str, url: &str) -> Result<PacDecision, String> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|e| format!("PAC: couldn't parse the request URL '{url}': {e}"))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| format!("PAC: the request URL '{url}' has no host"))?
        .to_owned();
    let tokens = tokenize(script)?;
    let (params, body) = extract_find_proxy(&tokens)?;
    let mut env: HashMap<String, String> = HashMap::new();
    if let Some(url_param) = params.first() {
        env.insert(url_param.clone(), url.to_owned());
    }
    if let Some(host_param) = params.get(1) {
        env.insert(host_param.clone(), host);
    }
    let mut pos = 0;
    let returned = exec_block(&body, &mut pos, &mut env)?;
    let Some(result) = returned else {
        return Err(
            "PAC: FindProxyForURL returned nothing (no return statement was reached)".to_owned(),
        );
    };
    parse_pac_result(&result)
}

// ── PAC helpers ──────────────────────────────────────────────────────────────

/// Shell-expression match for `shExpMatch`: `*` matches any run of
/// characters, `?` exactly one. ASCII case-insensitive, as PAC matching on
/// hostnames is.
fn sh_exp_match(text: &str, pattern: &str) -> bool {
    let text: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let pattern: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let (mut ti, mut pi) = (0, 0);
    let (mut star, mut star_text) = (usize::MAX, 0);
    while ti < text.len() {
        if pi < pattern.len() && (pattern[pi] == '?' || pattern[pi] == text[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < pattern.len() && pattern[pi] == '*' {
            star = pi;
            star_text = ti;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            star_text += 1;
            ti = star_text;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == '*' {
        pi += 1;
    }
    pi == pattern.len()
}

fn is_plain_host_name(host: &str) -> bool {
    !host.is_empty() && !host.contains('.')
}

/// `dnsDomainIs(host, domain)`: true when `host` is a subdomain of `domain`.
/// The domain is normally written with a leading dot (`".corp.example"`),
/// which a missing dot is supplied for here, so the bare domain itself
/// never matches — only names under it.
fn dns_domain_is(host: &str, domain: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let domain = domain.to_ascii_lowercase();
    if host.is_empty() || domain.is_empty() {
        return false;
    }
    let suffix = if domain.starts_with('.') {
        domain
    } else {
        format!(".{domain}")
    };
    host.len() > suffix.len() && host.ends_with(&suffix)
}

fn local_host_or_domain_is(host: &str, domain: &str) -> bool {
    (is_plain_host_name(host) && host.eq_ignore_ascii_case(domain)) || dns_domain_is(host, domain)
}

/// The IPv4 `host` names: itself when it is a literal, else its first
/// resolved IPv4 address. `None` means unresolvable (PAC treats that as
/// "not in the net").
fn host_ipv4(host: &str) -> Option<Ipv4Addr> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Some(ip);
    }
    (host, 0u16)
        .to_socket_addrs()
        .ok()?
        .filter_map(|addr| match addr.ip() {
            std::net::IpAddr::V4(v4) => Some(v4),
            std::net::IpAddr::V6(_) => None,
        })
        .next()
}

fn is_resolvable(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
        || (host, 0u16)
            .to_socket_addrs()
            .is_ok_and(|mut addrs| addrs.next().is_some())
}

/// `isInNet(host, pattern, mask)` in its classic three-argument form, or
/// `isInNet(host, "10.0.0.0/8")` with a CIDR pattern. IPv4 only with a
/// dotted mask; IPv6 works with CIDR patterns.
fn is_in_net(host: &str, pattern: &str, mask: Option<&str>) -> bool {
    if let Some((network, prefix)) = pattern.split_once('/') {
        let Ok(bits) = prefix.parse::<u32>() else {
            return false;
        };
        if let Ok(network6) = network.parse::<Ipv6Addr>() {
            return host.parse::<Ipv6Addr>().is_ok_and(|host6| {
                bits <= 128
                    && (bits == 0
                        || (u128::from(host6) >> (128 - bits))
                            == (u128::from(network6) >> (128 - bits)))
            });
        }
        if bits > 32 {
            return false;
        }
        let (Some(host4), Ok(network4)) = (host_ipv4(host), network.parse::<Ipv4Addr>()) else {
            return false;
        };
        let mask = if bits == 0 {
            0
        } else {
            u32::MAX << (32 - bits)
        };
        return u32::from(host4) & mask == u32::from(network4) & mask;
    }
    let (Some(host4), Ok(network4)) = (host_ipv4(host), pattern.parse::<Ipv4Addr>()) else {
        return false;
    };
    match mask {
        None => host4 == network4,
        Some(mask) => mask.parse::<Ipv4Addr>().is_ok_and(|mask| {
            u32::from(host4) & u32::from(mask) == u32::from(network4) & u32::from(mask)
        }),
    }
}

// ── Tokenizer ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Str(String),
    Num(String),
    Sym(String),
}

fn is_sym(tok: &Tok, sym: &str) -> bool {
    matches!(tok, Tok::Sym(value) if value == sym)
}

fn is_sym_at(toks: &[Tok], idx: usize, sym: &str) -> bool {
    toks.get(idx).is_some_and(|tok| is_sym(tok, sym))
}

fn peek_ident(toks: &[Tok], idx: usize, name: &str) -> bool {
    matches!(toks.get(idx), Some(Tok::Ident(value)) if value == name)
}

fn tok_text(tok: &Tok) -> String {
    match tok {
        Tok::Ident(value) | Tok::Str(value) | Tok::Num(value) | Tok::Sym(value) => value.clone(),
    }
}

fn tokenize(script: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = script.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            let mut closed = false;
            while i + 1 < chars.len() {
                if chars[i] == '*' && chars[i + 1] == '/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("PAC: unterminated /* comment".to_owned());
            }
            continue;
        }
        if c == '"' || c == '\'' {
            let quote = c;
            i += 1;
            let mut value = String::new();
            let mut closed = false;
            while i < chars.len() {
                let ch = chars[i];
                i += 1;
                if ch == quote {
                    closed = true;
                    break;
                }
                if ch == '\\' {
                    if i >= chars.len() {
                        break;
                    }
                    let escaped = chars[i];
                    i += 1;
                    value.push(match escaped {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                } else {
                    value.push(ch);
                }
            }
            if !closed {
                return Err("PAC: unterminated string literal".to_owned());
            }
            toks.push(Tok::Str(value));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' || c == '$' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                i += 1;
            }
            toks.push(Tok::Ident(chars[start..i].iter().collect::<String>()));
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            toks.push(Tok::Num(chars[start..i].iter().collect::<String>()));
            continue;
        }
        if i + 1 < chars.len() {
            let two: String = chars[i..i + 2].iter().collect();
            if ["||", "&&", "==", "!="].contains(&two.as_str()) {
                toks.push(Tok::Sym(two));
                i += 2;
                continue;
            }
        }
        toks.push(Tok::Sym(c.to_string()));
        i += 1;
    }
    Ok(toks)
}

/// Index of the `close` matching the `open` at `open_idx`.
fn find_matching(toks: &[Tok], open_idx: usize, open: &str, close: &str) -> Result<usize, String> {
    let mut depth = 0usize;
    for (idx, tok) in toks.iter().enumerate().skip(open_idx) {
        if is_sym(tok, open) {
            depth += 1;
        } else if is_sym(tok, close) {
            depth -= 1;
            if depth == 0 {
                return Ok(idx);
            }
        }
    }
    Err(format!("PAC: unbalanced '{open}' in the PAC script"))
}

/// Splits `toks` on `sep` symbols that are not inside parentheses/braces.
fn split_top_level<'a>(toks: &'a [Tok], sep: &str) -> Vec<&'a [Tok]> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (idx, tok) in toks.iter().enumerate() {
        match tok {
            Tok::Sym(value) if value == "(" || value == "{" => depth += 1,
            Tok::Sym(value) if value == ")" || value == "}" => depth -= 1,
            Tok::Sym(value) if value == sep && depth == 0 => {
                parts.push(&toks[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&toks[start..]);
    parts
}

fn find_top_level_sym(toks: &[Tok], sym: &str) -> Option<usize> {
    let mut depth = 0i32;
    for (idx, tok) in toks.iter().enumerate() {
        match tok {
            Tok::Sym(value) if value == "(" || value == "{" => depth += 1,
            Tok::Sym(value) if value == ")" || value == "}" => depth -= 1,
            Tok::Sym(value) if value == sym && depth == 0 => return Some(idx),
            _ => {}
        }
    }
    None
}

/// `FindProxyForURL`'s parameter names and body tokens. Everything else in
/// the file (other functions, globals) is ignored — which is also why a
/// PAC file that calls its own helper functions fails evaluation instead
/// of running them.
fn extract_find_proxy(toks: &[Tok]) -> Result<(Vec<String>, Vec<Tok>), String> {
    let Some(idx) = toks
        .iter()
        .position(|tok| matches!(tok, Tok::Ident(value) if value == "FindProxyForURL"))
    else {
        return Err("PAC: the script has no FindProxyForURL function".to_owned());
    };
    if !is_sym_at(toks, idx + 1, "(") {
        return Err("PAC: FindProxyForURL is not followed by a parameter list".to_owned());
    }
    let close = find_matching(toks, idx + 1, "(", ")")?;
    let params: Vec<String> = toks[idx + 2..close]
        .iter()
        .filter_map(|tok| match tok {
            Tok::Ident(value) => Some(value.clone()),
            _ => None,
        })
        .collect();
    if !is_sym_at(toks, close + 1, "{") {
        return Err("PAC: FindProxyForURL has no body".to_owned());
    }
    let end = find_matching(toks, close + 1, "{", "}")?;
    Ok((params, toks[close + 2..end].to_vec()))
}

// ── String expressions ───────────────────────────────────────────────────────

fn eval_string_expr(toks: &[Tok], env: &HashMap<String, String>) -> Result<String, String> {
    if toks.is_empty() {
        return Err("PAC: empty string expression".to_owned());
    }
    let mut out = String::new();
    for part in split_top_level(toks, "+") {
        out.push_str(&eval_string_atom(part, env)?);
    }
    Ok(out)
}

fn eval_string_atom(toks: &[Tok], env: &HashMap<String, String>) -> Result<String, String> {
    if toks.is_empty() {
        return Err("PAC: empty string expression".to_owned());
    }
    if let Some(dot) = find_top_level_sym(toks, ".")
        && let [Tok::Ident(method), Tok::Sym(open), .., Tok::Sym(close)] = &toks[dot + 1..]
        && open.as_str() == "("
        && close.as_str() == ")"
    {
        let base = eval_string_expr(&toks[..dot], env)?;
        return match method.as_str() {
            "toLowerCase" => Ok(base.to_ascii_lowercase()),
            "toUpperCase" => Ok(base.to_ascii_uppercase()),
            other => Err(format!("PAC: unsupported string method '{other}'")),
        };
    }
    match toks {
        [Tok::Str(value)] => Ok(value.clone()),
        [Tok::Num(value)] => Ok(value.clone()),
        [Tok::Ident(name)] => env
            .get(name)
            .cloned()
            .ok_or_else(|| format!("PAC: unknown name '{name}' in a string expression")),
        [Tok::Sym(open), inner @ .., Tok::Sym(close)]
            if open.as_str() == "(" && close.as_str() == ")" =>
        {
            eval_string_expr(inner, env)
        }
        _ => Err(format!(
            "PAC: unsupported string expression '{}'",
            toks.iter().map(tok_text).collect::<Vec<_>>().join(" ")
        )),
    }
}

// ── Conditions ───────────────────────────────────────────────────────────────

enum BoolExpr {
    Literal(bool),
    Or(Box<BoolExpr>, Box<BoolExpr>),
    And(Box<BoolExpr>, Box<BoolExpr>),
    Not(Box<BoolExpr>),
    Call {
        name: String,
        args: Vec<Vec<Tok>>,
    },
    Compare {
        lhs: Vec<Tok>,
        rhs: Vec<Tok>,
        negated: bool,
    },
    Name(String),
}

/// Parses a condition into an AST first, so evaluation can short-circuit
/// `||` / `&&` (and so an unsupported helper in an untaken alternative is
/// never evaluated).
fn parse_bool_expr(toks: &[Tok]) -> Result<BoolExpr, String> {
    let mut parser = BoolParser { toks, pos: 0 };
    let expr = parser.parse_or()?;
    if parser.pos != toks.len() {
        return Err(format!(
            "PAC: unexpected '{}' in a condition",
            toks.get(parser.pos).map_or_else(Default::default, tok_text)
        ));
    }
    Ok(expr)
}

struct BoolParser<'a> {
    toks: &'a [Tok],
    pos: usize,
}

impl BoolParser<'_> {
    fn parse_or(&mut self) -> Result<BoolExpr, String> {
        let mut left = self.parse_and()?;
        while is_sym_at(self.toks, self.pos, "||") {
            self.pos += 1;
            let right = self.parse_and()?;
            left = BoolExpr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<BoolExpr, String> {
        let mut left = self.parse_unary()?;
        while is_sym_at(self.toks, self.pos, "&&") {
            self.pos += 1;
            let right = self.parse_unary()?;
            left = BoolExpr::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<BoolExpr, String> {
        if is_sym_at(self.toks, self.pos, "!") {
            self.pos += 1;
            return Ok(BoolExpr::Not(Box::new(self.parse_unary()?)));
        }
        if is_sym_at(self.toks, self.pos, "(") {
            self.pos += 1;
            let inner = self.parse_or()?;
            if !is_sym_at(self.toks, self.pos, ")") {
                return Err("PAC: expected ')' in a condition".to_owned());
            }
            self.pos += 1;
            return Ok(inner);
        }
        self.parse_atom()
    }

    fn parse_atom(&mut self) -> Result<BoolExpr, String> {
        let lhs = self.collect_primary()?;
        for (sym, negated) in [("==", false), ("!=", true)] {
            if is_sym_at(self.toks, self.pos, sym) {
                self.pos += 1;
                let rhs = self.collect_primary()?;
                return Ok(BoolExpr::Compare { lhs, rhs, negated });
            }
        }
        match lhs.as_slice() {
            [Tok::Ident(name)] if name == "true" => Ok(BoolExpr::Literal(true)),
            [Tok::Ident(name)] if name == "false" => Ok(BoolExpr::Literal(false)),
            [Tok::Ident(name)] => Ok(BoolExpr::Name(name.clone())),
            [
                Tok::Ident(name),
                Tok::Sym(open),
                inner @ ..,
                Tok::Sym(close),
            ] if open.as_str() == "(" && close.as_str() == ")" => Ok(BoolExpr::Call {
                name: name.clone(),
                args: split_top_level(inner, ",")
                    .iter()
                    .map(|part| part.to_vec())
                    .collect(),
            }),
            _ => Err(format!(
                "PAC: unsupported condition '{}'",
                lhs.iter().map(tok_text).collect::<Vec<_>>().join(" ")
            )),
        }
    }

    /// One value primary: a literal, a name, a parenthesized run, or a call
    /// (`name(...)`), each with any `.method(...)` postfixes.
    fn collect_primary(&mut self) -> Result<Vec<Tok>, String> {
        let start = self.pos;
        let was_ident = matches!(self.toks.get(self.pos), Some(Tok::Ident(_)));
        match self.toks.get(self.pos) {
            Some(Tok::Ident(_) | Tok::Str(_) | Tok::Num(_)) => self.pos += 1,
            Some(tok) if is_sym(tok, "(") => {
                self.pos = find_matching(self.toks, self.pos, "(", ")")? + 1;
            }
            other => {
                return Err(format!(
                    "PAC: expected a value in a condition, found '{}'",
                    other.map_or_else(Default::default, tok_text)
                ));
            }
        }
        // A call's argument list belongs to the primary: `name(...)`.
        if was_ident && is_sym_at(self.toks, self.pos, "(") {
            self.pos = find_matching(self.toks, self.pos, "(", ")")? + 1;
        }
        while is_sym_at(self.toks, self.pos, ".") {
            self.pos += 1;
            if !matches!(self.toks.get(self.pos), Some(Tok::Ident(_))) {
                return Err("PAC: expected a method name after '.'".to_owned());
            }
            self.pos += 1;
            if is_sym_at(self.toks, self.pos, "(") {
                self.pos = find_matching(self.toks, self.pos, "(", ")")? + 1;
            }
        }
        Ok(self.toks[start..self.pos].to_vec())
    }
}

fn eval_bool_expr(expr: &BoolExpr, env: &HashMap<String, String>) -> Result<bool, String> {
    match expr {
        BoolExpr::Literal(value) => Ok(*value),
        BoolExpr::Or(left, right) => {
            if eval_bool_expr(left, env)? {
                Ok(true)
            } else {
                eval_bool_expr(right, env)
            }
        }
        BoolExpr::And(left, right) => {
            if eval_bool_expr(left, env)? {
                eval_bool_expr(right, env)
            } else {
                Ok(false)
            }
        }
        BoolExpr::Not(inner) => Ok(!eval_bool_expr(inner, env)?),
        BoolExpr::Name(name) => match env.get(name).map(String::as_str) {
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            Some(other) => Err(format!(
                "PAC: '{name}' is a string ('{other}'), not a condition"
            )),
            None => Err(format!("PAC: unknown name '{name}' in a condition")),
        },
        BoolExpr::Compare { lhs, rhs, negated } => {
            let equal = eval_string_expr(lhs, env)? == eval_string_expr(rhs, env)?;
            Ok(equal != *negated)
        }
        BoolExpr::Call { name, args } => eval_pac_helper(name, args, env),
    }
}

fn eval_pac_helper(
    name: &str,
    args: &[Vec<Tok>],
    env: &HashMap<String, String>,
) -> Result<bool, String> {
    let mut values = Vec::with_capacity(args.len());
    for arg in args {
        values.push(eval_string_expr(arg, env)?);
    }
    match (name, values.as_slice()) {
        ("shExpMatch", [text, pattern]) => Ok(sh_exp_match(text, pattern)),
        ("isPlainHostName", [host]) => Ok(is_plain_host_name(host)),
        ("dnsDomainIs", [host, domain]) => Ok(dns_domain_is(host, domain)),
        ("localHostOrDomainIs", [host, domain]) => Ok(local_host_or_domain_is(host, domain)),
        ("isInNet", [host, pattern]) => Ok(is_in_net(host, pattern, None)),
        ("isInNet", [host, pattern, mask]) => Ok(is_in_net(host, pattern, Some(mask))),
        ("isResolvable", [host]) => Ok(is_resolvable(host)),
        _ => Err(format!(
            "PAC: unsupported PAC helper '{name}' with {} argument(s) (supported: shExpMatch, isPlainHostName, dnsDomainIs, localHostOrDomainIs, isInNet, isResolvable)",
            args.len()
        )),
    }
}

// ── Statements ───────────────────────────────────────────────────────────────

fn expect_sym(toks: &[Tok], pos: &mut usize, sym: &str) -> Result<(), String> {
    if is_sym_at(toks, *pos, sym) {
        *pos += 1;
        Ok(())
    } else {
        Err(format!(
            "PAC: expected '{sym}', found '{}'",
            toks.get(*pos).map_or_else(Default::default, tok_text)
        ))
    }
}

fn expect_ident(toks: &[Tok], pos: &mut usize) -> Result<String, String> {
    match toks.get(*pos) {
        Some(Tok::Ident(name)) => {
            *pos += 1;
            Ok(name.clone())
        }
        other => Err(format!(
            "PAC: expected a name, found '{}'",
            other.map_or_else(Default::default, tok_text)
        )),
    }
}

/// Tokens from `*pos` up to and including the next top-level `;`.
fn collect_until_semi(toks: &[Tok], pos: &mut usize) -> Result<Vec<Tok>, String> {
    let start = *pos;
    let mut depth = 0i32;
    while *pos < toks.len() {
        match &toks[*pos] {
            Tok::Sym(value) if value == "(" || value == "{" => depth += 1,
            Tok::Sym(value) if value == ")" || value == "}" => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            Tok::Sym(value) if value == ";" && depth == 0 => {
                let out = toks[start..*pos].to_vec();
                *pos += 1;
                return Ok(out);
            }
            _ => {}
        }
        *pos += 1;
    }
    Err("PAC: expected ';'".to_owned())
}

/// The tokens inside the parenthesized run at `*pos`, consuming through `)`.
fn collect_paren_inner(toks: &[Tok], pos: &mut usize) -> Result<Vec<Tok>, String> {
    expect_sym(toks, pos, "(")?;
    let end = find_matching(toks, *pos - 1, "(", ")")?;
    let inner = toks[*pos..end].to_vec();
    *pos = end + 1;
    Ok(inner)
}

/// Executes statements until `}` or the end; `Some` is a `return`'s value.
fn exec_block(
    toks: &[Tok],
    pos: &mut usize,
    env: &mut HashMap<String, String>,
) -> Result<Option<String>, String> {
    while *pos < toks.len() && !is_sym(&toks[*pos], "}") {
        if is_sym(&toks[*pos], ";") {
            *pos += 1;
            continue;
        }
        if let Some(value) = exec_statement(toks, pos, env)? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn exec_statement(
    toks: &[Tok],
    pos: &mut usize,
    env: &mut HashMap<String, String>,
) -> Result<Option<String>, String> {
    let Some(tok) = toks.get(*pos).cloned() else {
        return Err("PAC: unexpected end of FindProxyForURL".to_owned());
    };
    match &tok {
        Tok::Sym(value) if value == "{" => {
            *pos += 1;
            let returned = exec_block(toks, pos, env)?;
            expect_sym(toks, pos, "}")?;
            Ok(returned)
        }
        Tok::Ident(name) if name == "return" => {
            *pos += 1;
            let expr = collect_until_semi(toks, pos)?;
            Ok(Some(eval_string_expr(&expr, env)?))
        }
        Tok::Ident(name) if name == "if" => {
            *pos += 1;
            let condition_toks = collect_paren_inner(toks, pos)?;
            let condition = eval_bool_expr(&parse_bool_expr(&condition_toks)?, env)?;
            if condition {
                let returned = exec_statement(toks, pos, env)?;
                if returned.is_some() {
                    return Ok(returned);
                }
                if peek_ident(toks, *pos, "else") {
                    *pos += 1;
                    skip_statement(toks, pos)?;
                }
                Ok(None)
            } else {
                skip_statement(toks, pos)?;
                if peek_ident(toks, *pos, "else") {
                    *pos += 1;
                    exec_statement(toks, pos, env)
                } else {
                    Ok(None)
                }
            }
        }
        Tok::Ident(name) if name == "var" => {
            *pos += 1;
            let var_name = expect_ident(toks, pos)?;
            expect_sym(toks, pos, "=")?;
            let expr = collect_until_semi(toks, pos)?;
            env.insert(var_name, eval_string_expr(&expr, env)?);
            Ok(None)
        }
        Tok::Ident(name) if is_sym_at(toks, *pos + 1, "=") => {
            let var_name = name.clone();
            *pos += 1;
            expect_sym(toks, pos, "=")?;
            let expr = collect_until_semi(toks, pos)?;
            env.insert(var_name, eval_string_expr(&expr, env)?);
            Ok(None)
        }
        _ => Err(format!(
            "PAC: unsupported statement in FindProxyForURL starting with '{}'",
            tok_text(&tok)
        )),
    }
}

/// Advances past one statement without evaluating it (an untaken `if` /
/// `else` branch), so unsupported constructs there cannot fail the run.
fn skip_statement(toks: &[Tok], pos: &mut usize) -> Result<(), String> {
    let Some(tok) = toks.get(*pos).cloned() else {
        return Ok(());
    };
    match &tok {
        Tok::Sym(value) if value == "{" => {
            *pos = find_matching(toks, *pos, "{", "}")? + 1;
            Ok(())
        }
        Tok::Ident(name) if name == "if" => {
            *pos += 1;
            let _ = collect_paren_inner(toks, pos)?;
            skip_statement(toks, pos)?;
            if peek_ident(toks, *pos, "else") {
                *pos += 1;
                skip_statement(toks, pos)?;
            }
            Ok(())
        }
        Tok::Sym(value) if value == ";" => {
            *pos += 1;
            Ok(())
        }
        _ => {
            let _ = collect_until_semi(toks, pos);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_parse_direct_proxy_and_chains() {
        assert_eq!(parse_pac_result("DIRECT"), Ok(PacDecision::Direct));
        assert_eq!(parse_pac_result(" direct "), Ok(PacDecision::Direct));
        assert_eq!(
            parse_pac_result("PROXY proxy.corp:8080"),
            Ok(PacDecision::Proxy {
                host_port: "proxy.corp:8080".into()
            })
        );
        assert_eq!(
            parse_pac_result("PROXY proxy.corp:8080; DIRECT"),
            Ok(PacDecision::Proxy {
                host_port: "proxy.corp:8080".into()
            })
        );
        assert_eq!(
            parse_pac_result("PROXY [2001:db8::1]:3128"),
            Ok(PacDecision::Proxy {
                host_port: "[2001:db8::1]:3128".into()
            })
        );
        assert_eq!(
            parse_pac_result("PROXY missing-port; DIRECT"),
            Ok(PacDecision::Direct)
        );
        assert_eq!(
            parse_pac_result("PROXY proxy.corp:99999; DIRECT"),
            Ok(PacDecision::Direct)
        );
    }

    #[test]
    fn results_reject_socks_unknown_and_empty() {
        let socks = parse_pac_result("SOCKS5 proxy.corp:1080; DIRECT").unwrap_err();
        assert!(socks.contains("does not support"), "{socks}");
        assert!(parse_pac_result("").is_err());
        assert!(
            parse_pac_result("MAYBE")
                .unwrap_err()
                .contains("unknown directive")
        );
        assert!(parse_pac_result("PROXY").is_err());
    }

    #[test]
    fn shell_matching_covers_star_question_and_case() {
        assert!(sh_exp_match("api.corp.example", "*.corp.example"));
        assert!(!sh_exp_match("corp.example", "*.corp.example"));
        assert!(sh_exp_match("API.Corp.Example", "*.corp.example"));
        assert!(sh_exp_match("api1.corp", "api?.corp"));
        assert!(!sh_exp_match("api12.corp", "api?.corp"));
        assert!(sh_exp_match("anything/at/all", "*"));
        assert!(!sh_exp_match("api.other", "*.corp"));
    }

    #[test]
    fn hostname_helpers_follow_pac_shapes() {
        assert!(is_plain_host_name("intranet"));
        assert!(!is_plain_host_name("api.corp"));
        assert!(dns_domain_is("api.corp.example", ".corp.example"));
        assert!(dns_domain_is("api.corp.example", "corp.example"));
        assert!(!dns_domain_is("corp.example", ".corp.example"));
        assert!(!dns_domain_is("api.other.example", ".corp.example"));
        assert!(local_host_or_domain_is("intranet", "intranet"));
        assert!(local_host_or_domain_is("api.corp.example", ".corp.example"));
        assert!(!local_host_or_domain_is("api.corp.example", "intranet"));
    }

    #[test]
    fn is_in_net_checks_dotted_masks_and_cidr() {
        assert!(is_in_net("10.2.3.4", "10.0.0.0", Some("255.0.0.0")));
        assert!(!is_in_net("192.168.1.1", "10.0.0.0", Some("255.0.0.0")));
        assert!(is_in_net("10.2.3.4", "10.0.0.0/8", None));
        assert!(!is_in_net("172.16.0.1", "10.0.0.0/8", None));
        assert!(is_in_net("2001:db8::1", "2001:db8::/32", None));
        assert!(!is_in_net("2001:db9::1", "2001:db8::/32", None));
        assert!(!is_in_net("not-an-ip.invalid", "10.0.0.0/8", None));
    }

    #[test]
    fn a_typical_corp_pac_routes_by_host_pattern() {
        let script = r#"
            function FindProxyForURL(url, host) {
                if (isPlainHostName(host)) return "DIRECT";
                if (shExpMatch(host, "*.corp.example")) {
                    return "PROXY proxy.corp.example:8080";
                }
                return "DIRECT";
            }
        "#;
        assert_eq!(
            evaluate_pac(script, "http://api.corp.example/items").unwrap(),
            PacDecision::Proxy {
                host_port: "proxy.corp.example:8080".into()
            }
        );
        assert_eq!(
            evaluate_pac(script, "http://intranet/").unwrap(),
            PacDecision::Direct
        );
        assert_eq!(
            evaluate_pac(script, "https://example.com/").unwrap(),
            PacDecision::Direct
        );
    }

    #[test]
    fn else_if_assignment_concat_and_comments_run() {
        let script = r#"
            // corporate routing
            function FindProxyForURL(url, host) {
                var proxy = "PROXY proxy.corp.example:8080";
                if (host == "blocked.corp.example") {
                    return "DIRECT";
                } else if (isInNet(host, "10.0.0.0/8")) {
                    return proxy;
                }
                /* fall through */ return "DIRECT";
            }
        "#;
        assert_eq!(
            evaluate_pac(script, "http://10.4.5.6/").unwrap(),
            PacDecision::Proxy {
                host_port: "proxy.corp.example:8080".into()
            }
        );
        assert_eq!(
            evaluate_pac(script, "http://blocked.corp.example/").unwrap(),
            PacDecision::Direct
        );
        assert_eq!(
            evaluate_pac(script, "http://8.8.8.8/").unwrap(),
            PacDecision::Direct
        );

        let concat =
            r#"function FindProxyForURL(url, host) { return "PROXY " + "proxy.corp:3128"; }"#;
        assert_eq!(
            evaluate_pac(concat, "http://example.com/").unwrap(),
            PacDecision::Proxy {
                host_port: "proxy.corp:3128".into()
            }
        );
    }

    #[test]
    fn an_untaken_branch_never_evaluates_its_helpers() {
        let script = r#"
            function FindProxyForURL(url, host) {
                if (isPlainHostName(host)) return "DIRECT";
                if (dnsResolve(host)) return "PROXY proxy.corp:8080";
                return "DIRECT";
            }
        "#;
        // dnsResolve is outside the subset, but this branch is not taken.
        assert_eq!(
            evaluate_pac(script, "http://intranet/").unwrap(),
            PacDecision::Direct
        );
        // Taken (an IP-literal host, so dnsResolve needs no network), the
        // registered helper answers and the branch routes via proxy.
        assert_eq!(
            evaluate_pac(script, "http://10.0.0.5/").unwrap(),
            PacDecision::Proxy {
                host_port: "proxy.corp:8080".into()
            }
        );
    }

    #[test]
    fn missing_function_and_missing_return_are_errors() {
        assert!(
            evaluate_pac("var x = 1;", "http://example.com/")
                .unwrap_err()
                .contains("FindProxyForURL")
        );
        let script = "function FindProxyForURL(url, host) { var p = \"PROXY x:1\"; }";
        assert!(
            evaluate_pac(script, "http://example.com/")
                .unwrap_err()
                .contains("returned nothing")
        );
        let socks = "function FindProxyForURL(url, host) { return \"SOCKS proxy.corp:1080\"; }";
        assert!(
            evaluate_pac(socks, "http://example.com/")
                .unwrap_err()
                .contains("does not support")
        );
    }

    #[test]
    fn the_url_parameter_and_negation_run() {
        let script = r#"
            function FindProxyForURL(pageUrl, hostName) {
                if (!shExpMatch(pageUrl, "https://*.corp.example/*")) return "DIRECT";
                return "PROXY proxy.corp:8443";
            }
        "#;
        assert_eq!(
            evaluate_pac(script, "https://api.corp.example/x").unwrap(),
            PacDecision::Proxy {
                host_port: "proxy.corp:8443".into()
            }
        );
        assert_eq!(
            evaluate_pac(script, "http://api.corp.example/x").unwrap(),
            PacDecision::Direct
        );
    }

    #[test]
    fn full_javascript_with_user_functions_loops_and_regex_runs() {
        let script = r#"
            function isInternal(host) {
                const suffixes = [".corp.example", ".lan"];
                for (let i = 0; i < suffixes.length; i++) {
                    if (host.endsWith(suffixes[i])) return true;
                }
                return /special/.test(host);
            }
            function FindProxyForURL(url, host) {
                if (isInternal(host) || isPlainHostName(host)) return "DIRECT";
                return "PROXY proxy.example:3128";
            }
        "#;
        assert_eq!(
            evaluate_pac(script, "http://api.corp.example/").unwrap(),
            PacDecision::Direct
        );
        assert_eq!(
            evaluate_pac(script, "http://special.example.com/").unwrap(),
            PacDecision::Direct
        );
        assert_eq!(
            evaluate_pac(script, "http://example.com/").unwrap(),
            PacDecision::Proxy {
                host_port: "proxy.example:3128".into()
            }
        );
    }

    #[test]
    fn dns_helpers_are_registered() {
        let script = r#"
            function FindProxyForURL(url, host) {
                if (dnsResolve(host) === host && isInNet(host, "127.0.0.0", "255.0.0.0")) {
                    return "DIRECT";
                }
                return "PROXY p:8080";
            }
        "#;
        assert_eq!(
            evaluate_pac(script, "http://127.0.0.1/").unwrap(),
            PacDecision::Direct
        );
        assert_eq!(
            evaluate_pac(script, "http://example.com/").unwrap(),
            PacDecision::Proxy {
                host_port: "p:8080".into()
            }
        );
    }

    #[test]
    fn an_infinite_loop_is_bounded_by_the_iteration_limit() {
        let script = r#"
            function FindProxyForURL(url, host) {
                while (true) {}
                return "DIRECT";
            }
        "#;
        assert!(evaluate_pac(script, "http://example.com/").is_err());
    }

    #[test]
    fn the_subset_evaluator_still_runs_on_its_own() {
        let script = r#"
            function FindProxyForURL(url, host) {
                if (!shExpMatch(host, "*.internal")) return "PROXY p:9000";
                return "DIRECT";
            }
        "#;
        assert_eq!(
            evaluate_pac_subset(script, "http://api.internal/").unwrap(),
            PacDecision::Direct
        );
    }

    #[test]
    fn pac_url_normalization_trims_and_blanks_turn_it_off() {
        assert_eq!(
            normalize_pac_url("  http://pac.corp/proxy.pac  ").as_deref(),
            Some("http://pac.corp/proxy.pac")
        );
        assert_eq!(normalize_pac_url("   "), None);
        assert_eq!(normalize_pac_url(""), None);
        // The pending slot is a process-wide handshake with `send_request`;
        // its round trip is covered by the pac integration tests there, not
        // here, where a parallel test's outcome could overwrite this one's.
    }
}
