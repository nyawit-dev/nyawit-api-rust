//! Domain-allowlisted outbound HTTP policy (`v0.3` host API foundation).
//!
//! Extensions with the `network` permission never receive unrestricted
//! sockets. Every host-mediated request must target HTTPS, omit embedded
//! credentials, avoid loopback/private IP literals, and match an explicitly
//! user-approved host pattern.

use std::net::IpAddr;

use crate::error::{ExtensionError, Result};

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
        }
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified(),
    }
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
}
