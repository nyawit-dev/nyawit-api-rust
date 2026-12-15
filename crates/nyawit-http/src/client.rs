use std::path::{Path, PathBuf};

use reqwest::redirect::Policy;
use reqwest::tls::Version;
use reqwest::{Certificate, Client, Identity, NoProxy, Proxy};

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

/// A client with cookie storage and the given TLS behaviour, or why reqwest
/// rejected the combination.
///
/// TLS settings live on the client because it owns the connection pool, so
/// changing them means building a new one.
pub fn try_build_client(options: &TlsOptions) -> Result<Client, String> {
    build_client(options, None)
}

/// A client like [`try_build_client`]'s but sending everything through
/// `proxy` instead of the environment proxies. The proxy carries its own
/// no-proxy list; the caller decides what bypasses it.
pub fn try_build_client_with_proxy(options: &TlsOptions, proxy: Proxy) -> Result<Client, String> {
    build_client(options, Some(proxy))
}

/// [`try_build_client_with_proxy`]'s fallback-friendly form, mirroring
/// [`build_client_with`]: the proxy is kept, only the TLS settings fall back.
pub fn build_client_with_proxy(options: &TlsOptions, proxy: Proxy) -> Result<Client, String> {
    try_build_client_with_proxy(options, proxy.clone()).or_else(|err| {
        log::warn!("TLS options rejected ({err}); falling back to the default TLS settings");
        try_build_client_with_proxy(&TlsOptions::default(), proxy)
    })
}

fn build_client(options: &TlsOptions, proxy: Option<Proxy>) -> Result<Client, String> {
    // Bodies are decoded in `response::read`, behind the size cap.
    // Redirects are followed in `transport`, which strips what they mustn't
    // carry to another host.
    let mut builder = Client::builder()
        .cookie_store(true)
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
    if let Some(identity) = client_identity(&options)? {
        builder = builder.identity(identity);
    }
    match proxy {
        // An explicit proxy (PAC) replaces the environment ones entirely.
        Some(proxy) => {
            builder = builder.no_proxy().proxy(proxy);
        }
        None => {
            for proxy in env_proxies() {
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
fn env_proxies() -> Vec<Proxy> {
    let bypass = match first_env(&["NO_PROXY", "no_proxy"]) {
        Some(listed) => format!("{LOOPBACK},{listed}"),
        None => LOOPBACK.to_owned(),
    };
    let proxies = [
        first_env(&["HTTP_PROXY", "http_proxy"]).and_then(|url| Proxy::http(url).ok()),
        first_env(&["HTTPS_PROXY", "https_proxy"]).and_then(|url| Proxy::https(url).ok()),
        first_env(&["ALL_PROXY", "all_proxy"]).and_then(|url| Proxy::all(url).ok()),
    ];
    proxies
        .into_iter()
        .flatten()
        .map(|proxy| proxy.no_proxy(NoProxy::from_string(&bypass)))
        .collect()
}

fn first_env(names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| std::env::var(name).ok())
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
