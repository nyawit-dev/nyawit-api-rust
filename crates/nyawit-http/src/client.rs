use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use nyawit_core::cookies::CookieJar;
use reqwest::cookie::CookieStore;
use reqwest::header::HeaderValue;
use reqwest::redirect::Policy;
use reqwest::tls::Version;
use reqwest::{Certificate, Client, Identity, NoProxy, Proxy, Url};

const USER_AGENT: &str = concat!("nyawit/", env!("CARGO_PKG_VERSION"));

/// Hosts never sent through a proxy, whatever the environment says: a
/// proxy can't reach the user's own machine, and browsers bypass it too.
const LOOPBACK: &str = "localhost,127.0.0.0/8,::1";

/// Connection-level TLS behaviour, for endpoints a browser or curl reaches but
/// a default rustls client does not.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TlsOptions {
    /// Accept self-signed, untrusted or mismatched certificates, like `curl -k`.
    pub accept_invalid_certs: bool,
    /// Offer only HTTP/1.1 in ALPN. Some servers and middleboxes reset the
    /// connection when offered `h2`, and unlike a browser a plain client
    /// doesn't retry without it.
    pub http1_only: bool,
    pub pin: TlsPin,
    /// A PEM file holding an extra root CA to trust, on top of the system
    /// store. For internal PKIs a browser or curl was pointed at by hand.
    pub ca_cert_path: Option<PathBuf>,
    /// PEM client certificate presented when a server asks for one (mTLS).
    /// Needs [`TlsOptions::client_key_path`] too.
    pub client_cert_path: Option<PathBuf>,
    /// PEM private key matching [`TlsOptions::client_cert_path`].
    pub client_key_path: Option<PathBuf>,
}

/// The TLS version the handshake is restricted to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TlsPin {
    #[default]
    Any,
    /// For servers that break on 1.3.
    Tls12,
    /// For servers that require it.
    Tls13,
}

/// The app's cookie jar, shared by every client it builds and persisted
/// to `path` whenever a response changes it, so cookies survive
/// restarts and Settings → Cookies shows the same jar requests use.
/// At rest it is AES-256-GCM encrypted under a random local key
/// (`cookies.key` beside the jar, owner-only) — the same scheme and
/// honest limit as the secret stores: the jar file alone reveals no
/// session cookie. Plain jars written before encryption still load;
/// the next persist rewrites them encrypted. Cloning shares the jar.
#[derive(Debug, Clone)]
pub struct SharedCookieJar {
    inner: Arc<Mutex<CookieJar>>,
    path: Option<PathBuf>,
}

impl SharedCookieJar {
    /// The jar stored at `path`, or an empty one when the file is
    /// missing or unreadable (a corrupt jar must not stop the app;
    /// the next change rewrites it).
    pub fn load(path: PathBuf) -> Self {
        let jar = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| decode_jar(&path, &text))
            .unwrap_or_default();
        Self {
            inner: Arc::new(Mutex::new(jar)),
            path: Some(path),
        }
    }

    /// An in-memory jar (tests, one-shot sends).
    pub fn ephemeral() -> Self {
        Self {
            inner: Arc::new(Mutex::new(CookieJar::default())),
            path: None,
        }
    }

    /// A copy of the jar as it stands, expired cookies purged.
    pub fn snapshot(&self) -> CookieJar {
        let mut jar = self.lock();
        jar.purge_expired(now_secs());
        jar.clone()
    }

    /// The `Cookie` header value for `url`, when the jar holds
    /// cookies for it — how streaming handshakes (WebSocket, GraphQL
    /// subscriptions) send the same cookies an HTTP send would.
    pub fn header_for_url(&self, url: &str) -> Option<String> {
        self.lock().header_for(url, now_secs())
    }

    /// Replaces the jar (the Settings UI edited it) and persists it.
    pub fn replace(&self, jar: CookieJar) {
        *self.lock() = jar;
        self.persist();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CookieJar> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn persist(&self) {
        let Some(path) = &self.path else { return };
        let Some(text) = encode_jar(path, &self.lock()) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Write-then-rename, so a crash mid-write keeps the old jar.
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

const JAR_AAD: &[u8] = b"nyawit cookie-jar v2";

fn jar_key_path(path: &Path) -> PathBuf {
    path.with_file_name("cookies.key")
}

fn jar_key(path: &Path, create: bool) -> Option<aes_gcm::Key<aes_gcm::Aes256Gcm>> {
    use std::io::Write as _;

    use aes_gcm::aead::{KeyInit, OsRng};
    use base64::Engine as _;
    let key_path = jar_key_path(path);
    if let Ok(text) = std::fs::read_to_string(&key_path) {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(text.trim())
            .ok()?;
        let bytes: [u8; 32] = bytes.try_into().ok()?;
        return Some(*aes_gcm::Key::<aes_gcm::Aes256Gcm>::from_slice(&bytes));
    }
    if !create {
        return None;
    }
    if let Some(parent) = key_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let key = aes_gcm::Aes256Gcm::generate_key(OsRng);
    let text = base64::engine::general_purpose::STANDARD.encode(key.as_slice());
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options
        .open(&key_path)
        .and_then(|mut file| file.write_all(format!("{text}\n").as_bytes()))
    {
        Ok(()) => Some(key),
        // Lost the race: use the winner's key.
        Err(_) => jar_key(path, false),
    }
}

/// The jar as written since encryption: version-2 envelope JSON.
/// `None` when it cannot be encrypted — the caller then keeps the
/// previous file rather than writing session cookies in cleartext.
fn encode_jar(path: &Path, jar: &CookieJar) -> Option<String> {
    use aes_gcm::aead::{Aead, AeadCore, KeyInit, OsRng, Payload};
    use base64::Engine as _;
    let plaintext = serde_json::to_vec(jar).ok()?;
    let key = jar_key(path, true)?;
    let nonce = aes_gcm::Aes256Gcm::generate_nonce(&mut OsRng);
    let ciphertext = aes_gcm::Aes256Gcm::new(&key)
        .encrypt(
            &nonce,
            Payload {
                msg: &plaintext,
                aad: JAR_AAD,
            },
        )
        .ok()?;
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    serde_json::to_string_pretty(&serde_json::json!({
        "version": 2,
        "cipher": "aes-256-gcm",
        "nonce": encode(&nonce),
        "ciphertext": encode(&ciphertext),
    }))
    .ok()
}

/// A stored jar: the encrypted envelope, or a plain jar from before
/// encryption (migrated on the next persist).
fn decode_jar(path: &Path, text: &str) -> Option<CookieJar> {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use base64::Engine as _;
    let probe: serde_json::Value = serde_json::from_str(text).ok()?;
    if probe.get("version").and_then(serde_json::Value::as_u64) != Some(2) {
        return serde_json::from_value(probe).ok();
    }
    if probe.get("cipher").and_then(serde_json::Value::as_str) != Some("aes-256-gcm") {
        return None;
    }
    let key = jar_key(path, false)?;
    let decode = |field: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(probe.get(field)?.as_str()?)
            .ok()
    };
    let nonce: [u8; 12] = decode("nonce")?.try_into().ok()?;
    let ciphertext = decode("ciphertext")?;
    let plaintext = aes_gcm::Aes256Gcm::new(&key)
        .decrypt(
            aes_gcm::Nonce::from_slice(&nonce),
            Payload {
                msg: &ciphertext,
                aad: JAR_AAD,
            },
        )
        .ok()?;
    serde_json::from_slice(&plaintext).ok()
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

impl CookieStore for SharedCookieJar {
    fn set_cookies(&self, cookie_headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let now = now_secs();
        let mut changed = false;
        {
            let mut jar = self.lock();
            for header in cookie_headers {
                if let Ok(text) = header.to_str() {
                    changed |= jar.set_from_header(url.as_str(), text, now);
                }
            }
        }
        if changed {
            self.persist();
        }
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        let header = self.lock().header_for(url.as_str(), now_secs())?;
        HeaderValue::from_str(&header).ok()
    }
}

/// Where a client's requests go: the environment proxies, straight
/// out, or one named proxy.
#[derive(Debug, Clone)]
pub enum ProxyMode {
    Environment,
    Direct,
    Proxy(Box<Proxy>),
}

/// A client with cookie storage and the given TLS behaviour, or why reqwest
/// rejected the combination.
///
/// TLS settings live on the client because it owns the connection pool, so
/// changing them means building a new one.
pub fn try_build_client(options: &TlsOptions) -> Result<Client, String> {
    build_client(options, ProxyMode::Environment, None)
}

/// [`try_build_client`] sharing the app's persistent cookie jar.
pub fn try_build_client_with_jar(
    options: &TlsOptions,
    jar: SharedCookieJar,
) -> Result<Client, String> {
    build_client(options, ProxyMode::Environment, Some(jar))
}

/// A client for one request's own network settings: its TLS behaviour,
/// its proxy choice and the shared cookie jar.
pub fn try_build_client_for_request(
    options: &TlsOptions,
    proxy: ProxyMode,
    jar: Option<SharedCookieJar>,
) -> Result<Client, String> {
    build_client(options, proxy, jar)
}

/// A client like [`try_build_client`]'s but sending everything through
/// `proxy` instead of the environment proxies. The proxy carries its own
/// no-proxy list; the caller decides what bypasses it.
pub fn try_build_client_with_proxy(options: &TlsOptions, proxy: Proxy) -> Result<Client, String> {
    build_client(options, ProxyMode::Proxy(Box::new(proxy)), None)
}

/// [`try_build_client_with_proxy`] sharing the persistent cookie jar.
pub fn try_build_client_with_proxy_and_jar(
    options: &TlsOptions,
    proxy: Proxy,
    jar: SharedCookieJar,
) -> Result<Client, String> {
    build_client(options, ProxyMode::Proxy(Box::new(proxy)), Some(jar))
}

/// A client that never proxies, sharing the persistent cookie jar:
/// what a PAC `DIRECT` verdict (or an explicit direct choice) means.
/// The environment proxies are bypassed, not merely left to decide.
pub fn try_build_direct_client_with_jar(
    options: &TlsOptions,
    jar: SharedCookieJar,
) -> Result<Client, String> {
    build_client(options, ProxyMode::Direct, Some(jar))
}

/// [`try_build_client_with_proxy`]'s fallback-friendly form, mirroring
/// [`build_client_with`]: the proxy is kept, only the TLS settings fall back.
pub fn build_client_with_proxy(options: &TlsOptions, proxy: Proxy) -> Result<Client, String> {
    try_build_client_with_proxy(options, proxy.clone()).or_else(|err| {
        log::warn!("TLS options rejected ({err}); falling back to the default TLS settings");
        try_build_client_with_proxy(&TlsOptions::default(), proxy)
    })
}

fn build_client(
    options: &TlsOptions,
    proxy: ProxyMode,
    jar: Option<SharedCookieJar>,
) -> Result<Client, String> {
    // Bodies are decoded in `response::read`, behind the size cap.
    // Redirects are followed in `transport`, which strips what they mustn't
    // carry to another host.
    let mut builder = Client::builder();
    builder = match jar {
        Some(jar) => builder.cookie_provider(Arc::new(jar)),
        None => builder.cookie_store(true),
    };
    let mut builder = builder
        .redirect(Policy::none())
        .user_agent(USER_AGENT)
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd();
    if options.accept_invalid_certs {
        builder = builder
            .danger_accept_invalid_certs(true)
            .danger_accept_invalid_hostnames(true);
    }
    if options.http1_only {
        builder = builder.http1_only();
    }
    let pinned = match options.pin {
        TlsPin::Any => None,
        TlsPin::Tls12 => Some(Version::TLS_1_2),
        TlsPin::Tls13 => Some(Version::TLS_1_3),
    };
    if let Some(version) = pinned {
        builder = builder.min_tls_version(version).max_tls_version(version);
    }
    if let Some(path) = &options.ca_cert_path {
        let pem = read_pem(path, "CA certificate")?;
        let cert = Certificate::from_pem(&pem)
            .map_err(|e| format!("invalid CA certificate '{}': {e}", path.display()))?;
        builder = builder.add_root_certificate(cert);
    }
    if let Some(identity) = client_identity(options)? {
        builder = builder.identity(identity);
    }
    match proxy {
        // An explicit proxy (PAC, per-request) replaces the
        // environment ones entirely; direct bypasses them all.
        ProxyMode::Proxy(proxy) => {
            builder = builder.no_proxy().proxy(*proxy);
        }
        ProxyMode::Direct => {
            builder = builder.no_proxy();
        }
        ProxyMode::Environment => {
            for proxy in env_proxies()? {
                builder = builder.proxy(proxy);
            }
        }
    }
    builder.build().map_err(|e| e.to_string())
}

/// The mTLS identity for `options`, reading the PEM cert and key named
/// there into one buffer for [`Identity::from_pem`]. `None` when neither
/// path is set; exactly one of them set is a mistake the caller should
/// hear about rather than a client that silently presents nothing.
fn client_identity(options: &TlsOptions) -> Result<Option<Identity>, String> {
    match (&options.client_cert_path, &options.client_key_path) {
        (None, None) => Ok(None),
        (Some(cert_path), Some(key_path)) => {
            let cert = read_pem(cert_path, "client certificate")?;
            let key = read_pem(key_path, "client key")?;
            let mut pem = cert;
            if pem.last().is_some_and(|byte| *byte != b'\n') {
                pem.push(b'\n');
            }
            pem.extend_from_slice(&key);
            Identity::from_pem(&pem).map(Some).map_err(|e| {
                format!(
                    "invalid client certificate/key pair ('{}', '{}'): {e}",
                    cert_path.display(),
                    key_path.display()
                )
            })
        }
        (Some(cert_path), None) => Err(format!(
            "client certificate '{}' has no client key: set both, or neither",
            cert_path.display()
        )),
        (None, Some(key_path)) => Err(format!(
            "client key '{}' has no client certificate: set both, or neither",
            key_path.display()
        )),
    }
}

/// A PEM file's bytes, or why they couldn't be read. The path is the
/// user's own setting, so the error names it: a client that quietly
/// dropped a mistyped path would fail later, at the handshake, with
/// nothing tying it back to the typo.
fn read_pem(path: &Path, what: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("cannot read {what} '{}': {e}", path.display()))
}

/// The proxies `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY` (or their
/// lower-case forms) name, read as reqwest reads them, but never used for
/// [`LOOPBACK`] hosts or those `NO_PROXY` lists. The first that applies to
/// a URL wins, so a scheme's own proxy goes before `ALL_PROXY`.
fn env_proxies() -> Result<Vec<Proxy>, String> {
    env_proxies_from(|name| std::env::var(name).ok())
}

/// [`env_proxies`] over a lookup, so the invalid-value behaviour is
/// testable without mutating the process environment. A set but
/// unparseable proxy variable is an error, never silently ignored:
/// quietly sending direct (or through a different proxy) when the
/// user configured one is how traffic leaks past a required proxy.
/// The error names the variable only — the value can carry a
/// password, and reqwest's parse error echoes it.
fn env_proxies_from(lookup: impl Fn(&str) -> Option<String>) -> Result<Vec<Proxy>, String> {
    let bypass = match first_env(&lookup, &["NO_PROXY", "no_proxy"]) {
        Some((_, listed)) => format!("{LOOPBACK},{listed}"),
        None => LOOPBACK.to_owned(),
    };
    let mut proxies = Vec::new();
    for (names, make) in [
        (
            ["HTTP_PROXY", "http_proxy"].as_slice(),
            Proxy::http as fn(String) -> Result<Proxy, reqwest::Error>,
        ),
        (
            ["HTTPS_PROXY", "https_proxy"].as_slice(),
            Proxy::https as fn(String) -> Result<Proxy, reqwest::Error>,
        ),
        (
            ["ALL_PROXY", "all_proxy"].as_slice(),
            Proxy::all as fn(String) -> Result<Proxy, reqwest::Error>,
        ),
    ] {
        if let Some((name, url)) = first_env(&lookup, names) {
            let proxy = make(url)
                .map_err(|_| format!("invalid proxy in the {name} environment variable"))?;
            proxies.push(proxy.no_proxy(NoProxy::from_string(&bypass)));
        }
    }
    Ok(proxies)
}

fn first_env<'a>(
    lookup: &impl Fn(&str) -> Option<String>,
    names: &[&'a str],
) -> Option<(&'a str, String)> {
    names.iter().find_map(|name| {
        lookup(name)
            .filter(|value| !value.trim().is_empty())
            .map(|value| (*name, value))
    })
}

/// [`try_build_client`], falling back to default TLS settings (and logging
/// why) when `options` are rejected. Fails only when even those can't be
/// set up, as with a broken system certificate store.
pub fn build_client_with(options: &TlsOptions) -> Result<Client, String> {
    try_build_client(options).or_else(|err| {
        log::warn!("TLS options rejected ({err}); falling back to the default TLS settings");
        try_build_client(&TlsOptions::default())
    })
}

/// [`build_client_with`] sharing the persistent cookie jar.
pub fn build_client_with_jar(options: &TlsOptions, jar: SharedCookieJar) -> Result<Client, String> {
    try_build_client_with_jar(options, jar.clone()).or_else(|err| {
        log::warn!("TLS options rejected ({err}); falling back to the default TLS settings");
        try_build_client_with_jar(&TlsOptions::default(), jar)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_option_combination_builds_without_falling_back() {
        for accept_invalid_certs in [false, true] {
            for http1_only in [false, true] {
                for pin in [TlsPin::Any, TlsPin::Tls12, TlsPin::Tls13] {
                    let options = TlsOptions {
                        accept_invalid_certs,
                        http1_only,
                        pin,
                        ..TlsOptions::default()
                    };
                    assert!(try_build_client(&options).is_ok(), "{options:?}");
                }
            }
        }
    }

    #[test]
    fn an_invalid_env_proxy_is_an_error_without_the_password() {
        let lookup = |name: &str| match name {
            "HTTPS_PROXY" => Some("http://user:s3cret@".to_owned()),
            _ => None,
        };
        let err = env_proxies_from(lookup).unwrap_err();
        assert!(err.contains("HTTPS_PROXY"), "{err}");
        assert!(!err.contains("s3cret"), "password leaked: {err}");
        // Unset and empty variables are simply no proxy.
        assert!(env_proxies_from(|_| None).unwrap().is_empty());
        assert!(
            env_proxies_from(|_| Some(String::new()))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            env_proxies_from(
                |name| (name == "ALL_PROXY").then(|| "http://127.0.0.1:8080".to_owned())
            )
            .unwrap()
            .len(),
            1
        );
    }

    #[test]
    fn default_options_are_all_off() {
        assert_eq!(
            TlsOptions::default(),
            TlsOptions {
                accept_invalid_certs: false,
                http1_only: false,
                pin: TlsPin::Any,
                ca_cert_path: None,
                client_cert_path: None,
                client_key_path: None,
            }
        );
    }

    #[test]
    fn a_missing_pem_path_is_an_error_not_a_panic() {
        let missing = PathBuf::from("nyawit-nonexistent-dir/missing.pem");
        for options in [
            TlsOptions {
                ca_cert_path: Some(missing.clone()),
                ..TlsOptions::default()
            },
            TlsOptions {
                client_cert_path: Some(missing.clone()),
                client_key_path: Some(missing.clone()),
                ..TlsOptions::default()
            },
        ] {
            let err = try_build_client(&options).expect_err("a missing PEM must not build");
            assert!(err.contains("missing.pem"), "{err}");
        }
    }

    #[test]
    fn a_client_identity_needs_both_halves() {
        let cert_only = TlsOptions {
            client_cert_path: Some(PathBuf::from("client.pem")),
            ..TlsOptions::default()
        };
        let err = try_build_client(&cert_only).expect_err("a cert without a key must not build");
        assert!(err.contains("no client key"), "{err}");

        let key_only = TlsOptions {
            client_key_path: Some(PathBuf::from("client-key.pem")),
            ..TlsOptions::default()
        };
        let err = try_build_client(&key_only).expect_err("a key without a cert must not build");
        assert!(err.contains("no client certificate"), "{err}");
    }
}
