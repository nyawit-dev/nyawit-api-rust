//! Per-environment network configuration: a manual proxy (HTTP, HTTPS or
//! SOCKS5, with optional credentials and a bypass list) and DNS/hosts
//! overrides that pin a hostname to an address for that environment only.
//!
//! The configuration is deliberately *not* part of the environment files:
//! a proxy password must never land in a Bruno/OpenCollection file that
//! gets committed, so the app keeps this in its local session store keyed
//! by environment id (the same reason secret environment values live in
//! local app data). Nothing here performs I/O; `nyawit-http` turns a
//! configuration into a client and into connection diagnostics.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};

/// The protocol spoken to the manual proxy server. `Https` means the
/// connection *to the proxy itself* is TLS (an HTTPS proxy endpoint);
/// the target's own scheme is unaffected either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyProtocol {
    #[default]
    Http,
    Https,
    Socks5,
}

impl ProxyProtocol {
    pub const ALL: [ProxyProtocol; 3] = [
        ProxyProtocol::Http,
        ProxyProtocol::Https,
        ProxyProtocol::Socks5,
    ];

    pub fn scheme(self) -> &'static str {
        match self {
            ProxyProtocol::Http => "http",
            ProxyProtocol::Https => "https",
            // `socks5h` resolves the target name at the proxy, which is
            // what a user configuring SOCKS for an internal network
            // expects: local DNS never sees the internal hostname.
            ProxyProtocol::Socks5 => "socks5h",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ProxyProtocol::Http => "HTTP",
            ProxyProtocol::Https => "HTTPS",
            ProxyProtocol::Socks5 => "SOCKS5",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            ProxyProtocol::Http => 8080,
            ProxyProtocol::Https => 8443,
            ProxyProtocol::Socks5 => 1080,
        }
    }
}

/// One hosts override: requests to `host` connect to `address` instead of
/// resolving the name, while TLS SNI and certificate checks still use
/// `host` (like a `/etc/hosts` line, scoped to one environment).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostOverride {
    pub host: String,
    pub address: String,
}

impl HostOverride {
    /// The parsed address, when the typed text is a valid IP.
    pub fn ip(&self) -> Option<IpAddr> {
        self.address.trim().parse().ok()
    }

    /// The normalized hostname (trimmed, lower-cased, no trailing dot).
    pub fn normalized_host(&self) -> String {
        normalize_host(&self.host)
    }
}

/// The network configuration of one environment. The default (proxy off,
/// no overrides) changes nothing: environment proxies and PAC apply as
/// before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvNetworkConfig {
    /// Whether the manual proxy below is used. Off keeps the fields for
    /// later without routing anything through them.
    pub proxy_enabled: bool,
    pub proxy_protocol: ProxyProtocol,
    pub proxy_host: String,
    /// 0 = the protocol's default port.
    pub proxy_port: u16,
    pub proxy_username: String,
    /// Stored only in local app data, never in project files.
    pub proxy_password: String,
    /// Comma/space separated hosts that bypass the proxy: exact hosts,
    /// `.suffix` / `*.suffix` domain suffixes, and IP CIDRs — the
    /// `NO_PROXY` vocabulary. Loopback always bypasses on top of this.
    pub proxy_bypass: String,
    pub hosts: Vec<HostOverride>,
}

impl Default for EnvNetworkConfig {
    fn default() -> Self {
        Self {
            proxy_enabled: false,
            proxy_protocol: ProxyProtocol::Http,
            proxy_host: String::new(),
            proxy_port: 0,
            proxy_username: String::new(),
            proxy_password: String::new(),
            proxy_bypass: String::new(),
            hosts: Vec::new(),
        }
    }
}

impl EnvNetworkConfig {
    /// Whether this configuration changes anything at all.
    pub fn is_active(&self) -> bool {
        (self.proxy_enabled && !self.proxy_host.trim().is_empty())
            || self.hosts.iter().any(|h| h.ip().is_some())
    }

    /// Whether the manual proxy should carry requests (enabled and with
    /// a host typed). An enabled-but-hostless proxy is a half-typed
    /// setting, not an error: sends fall back to the normal routing and
    /// the settings page shows the validation message.
    pub fn proxy_active(&self) -> bool {
        self.proxy_enabled && !self.proxy_host.trim().is_empty()
    }

    /// The proxy port in force (the typed one, or the protocol default).
    pub fn effective_proxy_port(&self) -> u16 {
        if self.proxy_port == 0 {
            self.proxy_protocol.default_port()
        } else {
            self.proxy_port
        }
    }

    /// The proxy URL for the HTTP client, credentials percent-encoded.
    /// `None` when the proxy is not active.
    pub fn proxy_url(&self) -> Option<String> {
        if !self.proxy_active() {
            return None;
        }
        let host = self.proxy_host.trim();
        let host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]") // a bare IPv6 literal
        } else {
            host.to_owned()
        };
        let auth = if self.proxy_username.is_empty() {
            String::new()
        } else if self.proxy_password.is_empty() {
            format!("{}@", percent_encode(&self.proxy_username))
        } else {
            format!(
                "{}:{}@",
                percent_encode(&self.proxy_username),
                percent_encode(&self.proxy_password)
            )
        };
        Some(format!(
            "{}://{auth}{host}:{}",
            self.proxy_protocol.scheme(),
            self.effective_proxy_port()
        ))
    }

    /// The bypass list as entries, split on commas and whitespace.
    pub fn bypass_entries(&self) -> Vec<String> {
        self.proxy_bypass
            .split(|c: char| c == ',' || c.is_whitespace())
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Whether `host` bypasses the manual proxy under this list
    /// (loopback included, matching the client builder's rule).
    pub fn bypasses(&self, host: &str) -> bool {
        let host = normalize_host(host);
        if host == "localhost" || host == "::1" {
            return true;
        }
        if let Ok(ip) = host.parse::<IpAddr>()
            && ip.is_loopback()
        {
            return true;
        }
        self.bypass_entries()
            .iter()
            .any(|entry| bypass_entry_matches(entry, &host))
    }

    /// The override address for `host`, if one is configured and valid.
    pub fn override_for(&self, host: &str) -> Option<IpAddr> {
        let host = normalize_host(host);
        self.hosts
            .iter()
            .find(|entry| entry.normalized_host() == host)
            .and_then(HostOverride::ip)
    }

    /// Human-readable problems with the typed configuration, for the
    /// settings page. Empty means the configuration is usable as typed.
    pub fn validation_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.proxy_enabled && self.proxy_host.trim().is_empty() {
            errors.push("Proxy is on but no proxy host is set.".to_owned());
        }
        if self.proxy_host.contains(char::is_whitespace) {
            errors.push("Proxy host must not contain spaces.".to_owned());
        }
        if !self.proxy_password.is_empty() && self.proxy_username.is_empty() {
            errors.push("Proxy password needs a username.".to_owned());
        }
        for entry in &self.hosts {
            if entry.host.trim().is_empty() && entry.address.trim().is_empty() {
                continue; // a blank row being typed
            }
            if entry.normalized_host().is_empty() {
                errors.push("A hosts override is missing its hostname.".to_owned());
            } else if entry.ip().is_none() {
                errors.push(format!(
                    "Hosts override for {} needs a valid IP address.",
                    entry.normalized_host()
                ));
            }
        }
        errors
    }
}

/// A hostname as comparisons see it: trimmed, lower-cased, brackets and
/// one trailing dot removed.
pub fn normalize_host(host: &str) -> String {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// One `NO_PROXY`-style entry against a normalized host: `*` matches
/// everything, `.example.com` / `*.example.com` match the domain and its
/// subdomains, a CIDR matches IP hosts inside it, anything else is an
/// exact host (a leading dot-less domain also matches subdomains, as
/// curl and browsers treat `NO_PROXY=example.com`).
fn bypass_entry_matches(entry: &str, host: &str) -> bool {
    let entry = entry.trim().to_ascii_lowercase();
    if entry == "*" {
        return true;
    }
    if let Some((network, prefix)) = entry.split_once('/')
        && let (Ok(network), Ok(prefix), Ok(ip)) = (
            network.parse::<IpAddr>(),
            prefix.parse::<u32>(),
            host.parse::<IpAddr>(),
        )
    {
        return cidr_contains(network, prefix, ip);
    }
    let suffix = entry
        .strip_prefix("*.")
        .or_else(|| entry.strip_prefix('.'))
        .unwrap_or(&entry);
    host == suffix || host.ends_with(&format!(".{suffix}"))
}

fn cidr_contains(network: IpAddr, prefix: u32, ip: IpAddr) -> bool {
    match (network, ip) {
        (IpAddr::V4(network), IpAddr::V4(ip)) => {
            if prefix > 32 {
                return false;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            u32::from(network) & mask == u32::from(ip) & mask
        }
        (IpAddr::V6(network), IpAddr::V6(ip)) => {
            if prefix > 128 {
                return false;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            u128::from(network) & mask == u128::from(ip) & mask
        }
        _ => false,
    }
}

/// Percent-encodes a credential for a URL userinfo part (RFC 3986
/// unreserved characters pass through).
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> EnvNetworkConfig {
        EnvNetworkConfig {
            proxy_enabled: true,
            proxy_protocol: ProxyProtocol::Socks5,
            proxy_host: "proxy.corp".into(),
            proxy_port: 0,
            proxy_username: "user@corp".into(),
            proxy_password: "p:ss/word".into(),
            proxy_bypass: "internal.corp, .local 10.0.0.0/8".into(),
            hosts: vec![HostOverride {
                host: "API.Corp.".into(),
                address: "10.1.2.3".into(),
            }],
        }
    }

    #[test]
    fn proxy_url_encodes_credentials_and_defaults_the_port() {
        assert_eq!(
            config().proxy_url().as_deref(),
            Some("socks5h://user%40corp:p%3Ass%2Fword@proxy.corp:1080")
        );
        let mut http = config();
        http.proxy_protocol = ProxyProtocol::Http;
        http.proxy_port = 3128;
        http.proxy_username.clear();
        http.proxy_password.clear();
        assert_eq!(http.proxy_url().as_deref(), Some("http://proxy.corp:3128"));
        http.proxy_enabled = false;
        assert_eq!(http.proxy_url(), None, "off means no proxy URL");
    }

    #[test]
    fn bypass_matches_suffixes_cidrs_and_loopback() {
        let config = config();
        assert!(config.bypasses("api.internal.corp"));
        assert!(config.bypasses("internal.corp"));
        assert!(config.bypasses("printer.local"));
        assert!(config.bypasses("10.9.8.7"));
        assert!(config.bypasses("localhost"));
        assert!(config.bypasses("127.0.0.1"));
        assert!(!config.bypasses("example.com"));
        assert!(!config.bypasses("notinternal.corp"));
        assert!(!config.bypasses("11.0.0.1"));
    }

    #[test]
    fn hosts_override_is_case_insensitive() {
        let config = config();
        assert_eq!(
            config.override_for("api.corp"),
            Some("10.1.2.3".parse().unwrap())
        );
        assert_eq!(config.override_for("other.corp"), None);
    }

    #[test]
    fn validation_names_half_typed_settings() {
        let mut config = EnvNetworkConfig {
            proxy_enabled: true,
            ..EnvNetworkConfig::default()
        };
        assert_eq!(config.validation_errors().len(), 1);
        config.proxy_host = "proxy.corp".into();
        config.proxy_password = "secret".into();
        assert!(
            config
                .validation_errors()
                .iter()
                .any(|e| e.contains("username"))
        );
        config.hosts.push(HostOverride {
            host: "api.corp".into(),
            address: "not-an-ip".into(),
        });
        assert!(
            config
                .validation_errors()
                .iter()
                .any(|e| e.contains("valid IP"))
        );
        assert!(!EnvNetworkConfig::default().is_active());
    }

    #[test]
    fn config_round_trips_through_json_and_old_sessions_default() {
        let text = serde_json::to_string(&config()).unwrap();
        let back: EnvNetworkConfig = serde_json::from_str(&text).unwrap();
        assert_eq!(back, config());
        let partial: EnvNetworkConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(partial, EnvNetworkConfig::default());
    }
}
