// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//! Domain-allowlisted outbound HTTP policy (`v0.3` host API foundation).
//!
//! Extensions with the `network` permission never receive unrestricted
//! sockets. Every host-mediated request must target HTTPS, omit embedded
//! credentials, avoid loopback/private IP literals, and match an explicitly
//! user-approved host pattern.

use std::net::IpAddr;

use crate::error::{ExtensionError, Result};

/// Redirect hops a host-mediated request may follow. Every hop is
/// re-validated against the allowlist; the client must not follow
/// redirects on its own.
pub const MAX_HTTP_REDIRECTS: usize = 5;
/// Largest request body a guest may send through the host.
pub const MAX_HTTP_REQUEST_BODY_BYTES: usize = 1024 * 1024;
/// Largest response body handed back to a guest; larger responses are
/// refused while streaming, never buffered whole first.
pub const MAX_HTTP_RESPONSE_BODY_BYTES: usize = 4 * 1024 * 1024;
/// Most headers (either direction) on a host-mediated request.
pub const MAX_HTTP_HEADERS: usize = 64;
/// Largest single header name+value, and largest total header block.
pub const MAX_HTTP_HEADER_BYTES: usize = 8 * 1024;

/// User-approved domain allowlist for a single extension.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpAllowlist {
    allowed_hosts: Vec<String>,
}

impl HttpAllowlist {
    /// Build an allowlist from exact hosts (`api.example.com`) or leading
    /// wildcard subdomains (`*.example.com`).
    pub fn new(hosts: impl IntoIterator<Item = String>) -> Self {
        let allowed_hosts = hosts
            .into_iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        Self { allowed_hosts }
    }

    /// Return all normalised host patterns in this allowlist.
    pub fn hosts(&self) -> &[String] {
        &self.allowed_hosts
    }

    /// Validate `url` against HTTPS-only, non-private-IP, and host allowlist rules.
    pub fn validate_url(&self, url: &str) -> Result<String> {
        let trimmed = url.trim();
        let Some(rest) = trimmed.strip_prefix("https://") else {
            return Err(ExtensionError::Guest(format!(
                "network host API requires https:// URL, got {trimmed:?}"
            )));
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.is_empty() {
            return Err(ExtensionError::Guest("URL is missing host".to_owned()));
        }
        if authority.contains('@') {
            return Err(ExtensionError::Guest(
                "URL must not contain embedded credentials".to_owned(),
            ));
        }
        let host = if let Some(inner) = authority.strip_prefix('[') {
            inner
                .split_once(']')
                .map(|(ip, _)| ip)
                .ok_or_else(|| ExtensionError::Guest("invalid IPv6 host".to_owned()))?
        } else {
            authority.split(':').next().unwrap_or_default()
        }
        .to_ascii_lowercase();
        if host.is_empty() {
            return Err(ExtensionError::Guest("URL host is empty".to_owned()));
        }
        // Percent-encoding, backslashes, underscores and trailing dots
        // are how a host string disagrees with the host the HTTP client
        // actually dials (or with DNS). Refuse them instead of guessing
        // which interpretation wins.
        if host.contains(['%', '\\', '_', ' ']) || host.ends_with('.') {
            return Err(ExtensionError::Guest(format!(
                "URL host {host:?} is not a plain DNS name or IP literal"
            )));
        }
        if let Some((_, port)) = authority.rsplit_once(':')
            && !authority.starts_with('[')
            && (port.is_empty() || port.parse::<u16>().is_err())
        {
            return Err(ExtensionError::Guest(format!(
                "URL port {port:?} is not a valid port"
            )));
        }
        if host == "localhost" || host.ends_with(".localhost") {
            return Err(ExtensionError::Guest(
                "loopback host is blocked by policy".to_owned(),
            ));
        }
        if let Ok(ip) = host.parse::<IpAddr>()
            && is_blocked_ip(ip)
        {
            return Err(ExtensionError::Guest(format!(
                "private/loopback IP {ip} is blocked by policy"
            )));
        }
        let allowed = self.allowed_hosts.iter().any(|pattern| {
            if let Some(suffix) = pattern.strip_prefix("*.") {
                host == suffix || host.ends_with(&format!(".{suffix}"))
            } else {
                host == *pattern
            }
        });
        if !allowed {
            return Err(ExtensionError::Guest(format!(
                "host {host:?} is not in the extension's approved allowlist"
            )));
        }
        Ok(host)
    }
}

fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_documentation()
                // 100.64.0.0/10 CGNAT and 192.0.0.0/24: not "private"
                // to std, but never a public API endpoint either.
                || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]))
                || v4.octets()[..3] == [192, 0, 0]
        }
        IpAddr::V6(v6) => {
            // An IPv4-mapped/compatible address is judged by the IPv4
            // rules, so ::ffff:127.0.0.1 cannot slip past as "public v6".
            if let Some(v4) = v6.to_ipv4() {
                return is_blocked_ip(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // fe80::/10 link-local, fc00::/7 unique-local.
                || (seg[0] & 0xffc0) == 0xfe80
                || (seg[0] & 0xfe00) == 0xfc00
        }
    }
}

/// Methods a guest may use through the host. Anything else (CONNECT,
/// TRACE, invented verbs) is refused before a socket opens.
pub fn validate_http_method(method: &str) -> Result<String> {
    let upper = method.trim().to_ascii_uppercase();
    match upper.as_str() {
        "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS" => Ok(upper),
        _ => Err(ExtensionError::Guest(format!(
            "HTTP method {method:?} is not allowed for extensions"
        ))),
    }
}

/// Whether a header name carries a credential and must be stripped
/// when a redirect crosses to a different host.
pub fn credential_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "cookie2"
            | "x-api-key"
            | "api-key"
            | "x-auth-token"
            | "x-access-token"
    ) || lower.contains("token")
        || lower.contains("secret")
        || lower.contains("password")
}

/// Headers a guest may never set: hop-by-hop/framing headers the HTTP
/// client owns, and anything that would smuggle a second request.
fn forbidden_outbound_header(lower: &str) -> bool {
    matches!(
        lower,
        "host"
            | "content-length"
            | "transfer-encoding"
            | "connection"
            | "keep-alive"
            | "te"
            | "trailer"
            | "upgrade"
            | "proxy-connection"
            | "expect"
    ) || lower.starts_with("proxy-")
}

/// Validate and filter guest-supplied outbound headers: count/size
/// caps, RFC token names, no CR/LF or control bytes in values, no
/// hop-by-hop/framing headers. Credential headers are dropped when
/// `strip_credentials` (a cross-host redirect hop); they are never
/// forwarded to a host the guest did not name first.
pub fn sanitize_outbound_headers(
    headers: &[(String, String)],
    strip_credentials: bool,
) -> Result<Vec<(String, String)>> {
    if headers.len() > MAX_HTTP_HEADERS {
        return Err(ExtensionError::Guest(format!(
            "{} headers, over the {MAX_HTTP_HEADERS} header limit",
            headers.len()
        )));
    }
    let mut total = 0usize;
    let mut out = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let lower = name.trim().to_ascii_lowercase();
        if lower.is_empty()
            || !lower
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return Err(ExtensionError::Guest(format!(
                "invalid HTTP header name {name:?}"
            )));
        }
        if value.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(ExtensionError::Guest(format!(
                "HTTP header {name:?} value contains control characters"
            )));
        }
        total += name.len() + value.len();
        if name.len() + value.len() > MAX_HTTP_HEADER_BYTES || total > MAX_HTTP_HEADER_BYTES * 4 {
            return Err(ExtensionError::Guest(
                "HTTP headers exceed the size limit".to_owned(),
            ));
        }
        if forbidden_outbound_header(&lower) {
            continue;
        }
        if strip_credentials && credential_header(&lower) {
            continue;
        }
        out.push((name.trim().to_owned(), value.clone()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_permits_only_approved_public_https_hosts() {
        let list = HttpAllowlist::new(["api.example.com".to_owned(), "*.hooks.test".to_owned()]);
        assert_eq!(
            list.validate_url("https://api.example.com/v1/notify")
                .expect("exact host allowed"),
            "api.example.com"
        );
        assert_eq!(
            list.validate_url("https://eu.hooks.test/callback")
                .expect("wildcard allowed"),
            "eu.hooks.test"
        );
        assert!(list.validate_url("http://api.example.com/v1").is_err());
        assert!(
            list.validate_url("https://user:pass@api.example.com/")
                .is_err()
        );
        assert!(list.validate_url("https://evil.example.com/").is_err());
        assert!(list.validate_url("https://127.0.0.1/").is_err());
        assert!(list.validate_url("https://10.0.0.1/").is_err());
        assert!(list.validate_url("https://localhost/").is_err());
    }

    #[test]
    fn mapped_and_special_ips_and_host_tricks_are_blocked() {
        let list = HttpAllowlist::new([
            "api.example.com".to_owned(),
            "[::ffff:127.0.0.1]".to_owned(),
            "100.64.0.1".to_owned(),
        ]);
        assert!(list.validate_url("https://[::ffff:127.0.0.1]/").is_err());
        assert!(list.validate_url("https://100.64.0.1/").is_err());
        assert!(list.validate_url("https://api.example.com./").is_err());
        assert!(list.validate_url("https://api%2eexample.com/").is_err());
        assert!(list.validate_url("https://api.example.com:99999/").is_err());
        assert!(list.validate_url("https://api.example.com:8443/v1").is_ok());
    }

    #[test]
    fn headers_are_sanitised_and_credentials_stripped_cross_host() {
        let headers = vec![
            ("Authorization".to_owned(), "Bearer x".to_owned()),
            ("Host".to_owned(), "evil.test".to_owned()),
            ("Content-Length".to_owned(), "5".to_owned()),
            ("X-Custom".to_owned(), "ok".to_owned()),
        ];
        let same = sanitize_outbound_headers(&headers, false).expect("same host");
        assert_eq!(same.len(), 2);
        let cross = sanitize_outbound_headers(&headers, true).expect("cross host");
        assert_eq!(cross, vec![("X-Custom".to_owned(), "ok".to_owned())]);
        assert!(
            sanitize_outbound_headers(&[("X-A".to_owned(), "a\r\nInjected: 1".to_owned())], false)
                .is_err()
        );
        assert!(validate_http_method("connect").is_err());
        assert_eq!(validate_http_method("post").unwrap(), "POST");
    }
}
