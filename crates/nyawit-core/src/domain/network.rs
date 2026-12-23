//! Per-request network behaviour: the settings Bruno keeps in a request
//! file's `settings:` block (`followRedirects`, `maxRedirects`,
//! `encodeUrl`, beside `timeout`), plus the two Nyawit API adds there
//! (`verifyTls`, `proxy`) for the request that needs its own TLS or
//! proxy behaviour instead of the app-wide one.

use serde::{Deserialize, Serialize};

fn yes() -> bool {
    true
}

fn bruno_max_redirects() -> u32 {
    5
}

/// How one request goes over the network. The defaults are Bruno's, so a
/// request that never touched them writes the same `settings:` block
/// Bruno writes, and a file written before this existed reads as them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSettings {
    /// Follow 301/302/303/307/308 responses (`followRedirects`).
    #[serde(default = "yes")]
    pub follow_redirects: bool,
    /// Redirects followed before giving up (`maxRedirects`).
    #[serde(default = "bruno_max_redirects")]
    pub max_redirects: u32,
    /// Percent-encode the query when sending (`encodeUrl`). Off sends
    /// keys and values exactly as typed, for servers that read a raw
    /// query (a pre-encoded value, a `+` that means plus).
    #[serde(default = "yes")]
    pub encode_url: bool,
    /// Verify the server's TLS certificate (`verifyTls`). `None`
    /// inherits the app-wide setting; `Some(false)` accepts a
    /// self-signed certificate for this request only, `Some(true)`
    /// verifies even while the app-wide check is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_tls: Option<bool>,
    /// Proxy URL for this request (`proxy`, e.g.
    /// `http://proxy.corp:8080` or `socks5://127.0.0.1:1080`). `None`
    /// inherits the app-wide proxy (PAC/environment); `Some("")` — or
    /// `direct`/`none` — bypasses every proxy for this request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            follow_redirects: true,
            max_redirects: bruno_max_redirects(),
            encode_url: true,
            verify_tls: None,
            proxy: None,
        }
    }
}

impl NetworkSettings {
    /// Whether this is exactly Bruno's default block, so the saved file
    /// can leave the field out and stay byte-identical to older files.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The proxy to use: `None` inherits, `Some(None)` goes direct,
    /// `Some(Some(url))` goes through that proxy.
    pub fn proxy_choice(&self) -> Option<Option<&str>> {
        let proxy = self.proxy.as_deref()?.trim();
        if proxy.is_empty()
            || proxy.eq_ignore_ascii_case("direct")
            || proxy.eq_ignore_ascii_case("none")
        {
            Some(None)
        } else {
            Some(Some(proxy))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_brunos_and_absent_fields_read_as_them() {
        let settings: NetworkSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, NetworkSettings::default());
        assert!(settings.follow_redirects && settings.encode_url);
        assert_eq!(settings.max_redirects, 5);
        assert_eq!(settings.verify_tls, None);
        assert_eq!(settings.proxy_choice(), None);
    }

    #[test]
    fn proxy_spellings_mean_inherit_direct_or_that_proxy() {
        let mut settings = NetworkSettings {
            proxy: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(settings.proxy_choice(), Some(None));
        settings.proxy = Some("direct".into());
        assert_eq!(settings.proxy_choice(), Some(None));
        settings.proxy = Some(" http://proxy.corp:8080 ".into());
        assert_eq!(
            settings.proxy_choice(),
            Some(Some("http://proxy.corp:8080"))
        );
    }
}
