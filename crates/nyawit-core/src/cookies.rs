//! The persistent cookie jar: cookies servers set with `Set-Cookie`,
//! kept across restarts and shown in Settings → Cookies, where they can
//! be inspected, edited and deleted. Matching follows RFC 6265: domain
//! (host-only unless a `Domain` attribute widens it), path, `Secure`,
//! and expiry (`Max-Age` wins over `Expires`).
//!
//! The jar is plain data; the app owns where it is stored (a JSON file
//! in the app data directory, never inside a collection, so a session
//! cookie is not committed to git with the requests).

use serde::{Deserialize, Serialize};

/// One stored cookie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Lower-case host the cookie belongs to, without a leading dot.
    pub domain: String,
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    /// Set without a `Domain` attribute: only the exact host gets it.
    #[serde(default)]
    pub host_only: bool,
    /// Unix seconds; `None` is a session cookie, kept until deleted
    /// (the jar persists, so it survives restarts like a browser's
    /// "restore session" would keep it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

impl Cookie {
    fn expired(&self, now: i64) -> bool {
        self.expires_at.is_some_and(|at| at <= now)
    }

    fn matches(&self, scheme: &str, host: &str, path: &str, now: i64) -> bool {
        if self.expired(now) || (self.secure && scheme != "https") {
            return false;
        }
        let domain_ok = if self.host_only {
            host == self.domain
        } else {
            host == self.domain
                || host
                    .strip_suffix(&self.domain)
                    .is_some_and(|head| head.ends_with('.'))
        };
        domain_ok && path_matches(path, &self.path)
    }
}

/// RFC 6265 path-match: equal, or a prefix ending at a `/` boundary.
fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    if request_path == cookie_path {
        return true;
    }
    match request_path.strip_prefix(cookie_path) {
        Some(rest) => cookie_path.ends_with('/') || rest.starts_with('/'),
        None => false,
    }
}

/// The cookies, in the order they were set (re-setting one keeps its
/// place, as browsers keep creation order for the `Cookie` header).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookieJar {
    #[serde(default)]
    pub cookies: Vec<Cookie>,
}

impl CookieJar {
    /// Stores (or, when already expired, deletes) the cookie a
    /// `Set-Cookie` header from `url` carries. Returns whether the jar
    /// changed. A header a browser would reject — no name, a `Domain`
    /// the host is not under — changes nothing.
    pub fn set_from_header(&mut self, url: &str, header: &str, now: i64) -> bool {
        let Some((scheme, host, path)) = split_url(url) else {
            return false;
        };
        let _ = scheme;
        let mut parts = header.split(';');
        let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else {
            return false;
        };
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let mut cookie = Cookie {
            name: name.to_owned(),
            value: value.trim().trim_matches('"').to_owned(),
            domain: host.clone(),
            path: default_path(&path),
            secure: false,
            http_only: false,
            host_only: true,
            expires_at: None,
        };
        let mut max_age: Option<i64> = None;
        for attribute in parts {
            let (key, value) = match attribute.split_once('=') {
                Some((key, value)) => (key.trim(), value.trim()),
                None => (attribute.trim(), ""),
            };
            match key.to_ascii_lowercase().as_str() {
                "domain" => {
                    let domain = value.trim_start_matches('.').to_ascii_lowercase();
                    // A host may only set cookies for itself or a parent.
                    let allowed = host == domain
                        || host
                            .strip_suffix(&domain)
                            .is_some_and(|head| head.ends_with('.'));
                    if domain.is_empty() || !allowed {
                        return false;
                    }
                    cookie.domain = domain;
                    cookie.host_only = false;
                }
                "path" if value.starts_with('/') => value.clone_into(&mut cookie.path),
                "secure" => cookie.secure = true,
                "httponly" => cookie.http_only = true,
                "max-age" => max_age = value.parse().ok(),
                "expires" => cookie.expires_at = parse_http_date(value),
                _ => {}
            }
        }
        if let Some(age) = max_age {
            cookie.expires_at = Some(now.saturating_add(age));
        }
        let existing = self.cookies.iter().position(|c| {
            c.name == cookie.name && c.domain == cookie.domain && c.path == cookie.path
        });
        if cookie.expired(now) {
            return match existing {
                Some(index) => {
                    self.cookies.remove(index);
                    true
                }
                None => false,
            };
        }
        match existing {
            Some(index) => {
                let changed = self.cookies[index] != cookie;
                self.cookies[index] = cookie;
                changed
            }
            None => {
                self.cookies.push(cookie);
                true
            }
        }
    }

    /// The `Cookie` header value for a request to `url`, longest path
    /// first (RFC 6265 order), or `None` when nothing matches. Expired
    /// cookies are dropped as a side effect.
    pub fn header_for(&mut self, url: &str, now: i64) -> Option<String> {
        self.purge_expired(now);
        let (scheme, host, path) = split_url(url)?;
        let mut matching: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|c| c.matches(&scheme, &host, &path, now))
            .collect();
        if matching.is_empty() {
            return None;
        }
        matching.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
        Some(
            matching
                .iter()
                .map(|c| format!("{}={}", c.name, c.value))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    /// Drops every expired cookie; returns whether any went.
    pub fn purge_expired(&mut self, now: i64) -> bool {
        let before = self.cookies.len();
        self.cookies.retain(|c| !c.expired(now));
        self.cookies.len() != before
    }

    /// Adds or replaces a cookie typed in the UI.
    pub fn upsert(&mut self, cookie: Cookie) {
        match self.cookies.iter().position(|c| {
            c.name == cookie.name && c.domain == cookie.domain && c.path == cookie.path
        }) {
            Some(index) => self.cookies[index] = cookie,
            None => self.cookies.push(cookie),
        }
    }

    /// Removes the cookie at `index` (the UI's row), if it exists.
    pub fn remove_at(&mut self, index: usize) -> bool {
        if index < self.cookies.len() {
            self.cookies.remove(index);
            true
        } else {
            false
        }
    }
}

/// `(scheme, lower-case host, path)` of an absolute URL, without a URL
/// parser: the jar only needs those three pieces.
fn split_url(url: &str) -> Option<(String, String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let rest = rest.rsplit('@').next().unwrap_or(rest);
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    let host = if let Some(end) = authority.find(']') {
        &authority[..=end]
    } else {
        authority.split(':').next().unwrap_or(authority)
    }
    .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or("/");
    Some((
        scheme,
        host,
        if path.is_empty() {
            "/".into()
        } else {
            path.into()
        },
    ))
}

/// RFC 6265 default-path: the request path's directory.
fn default_path(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".into(),
        Some(index) => path[..index].into(),
    }
}

/// An HTTP date (`Wed, 21 Oct 2015 07:28:00 GMT`) as Unix seconds.
/// The weekday is not checked, as RFC 6265's own parser ignores it.
fn parse_http_date(text: &str) -> Option<i64> {
    let text = text.split_once(',').map_or(text, |(_, rest)| rest).trim();
    let mut fields = text.split_whitespace();
    let day: i64 = fields.next()?.parse().ok()?;
    let month = match fields.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = fields.next()?.parse().ok()?;
    let year = if year < 70 {
        year + 2000
    } else if year < 100 {
        year + 1900
    } else {
        year
    };
    let mut time = fields.next()?.split(':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    let second: i64 = time.next().unwrap_or("0").parse().ok()?;
    // Days since the epoch, Howard Hinnant's civil-from-days inverse.
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_700_000_000;

    #[test]
    fn set_and_send_round_trip_with_domain_path_and_secure_rules() {
        let mut jar = CookieJar::default();
        assert!(jar.set_from_header(
            "https://api.example.com/v1/login",
            "session=abc; Path=/v1; Secure; HttpOnly",
            NOW
        ));
        assert!(jar.set_from_header(
            "https://api.example.com/",
            "theme=dark; Domain=example.com",
            NOW
        ));
        // Host-only + path + secure: only the exact place gets `session`.
        assert_eq!(
            jar.header_for("https://api.example.com/v1/me", NOW)
                .as_deref(),
            Some("session=abc; theme=dark")
        );
        assert_eq!(
            jar.header_for("https://api.example.com/other", NOW)
                .as_deref(),
            Some("theme=dark")
        );
        assert_eq!(
            jar.header_for("http://api.example.com/v1/me", NOW)
                .as_deref(),
            Some("theme=dark")
        );
        // The Domain cookie reaches subdomains; the host-only one doesn't.
        assert_eq!(
            jar.header_for("https://www.example.com/v1/me", NOW)
                .as_deref(),
            Some("theme=dark")
        );
        assert_eq!(jar.header_for("https://other.test/", NOW), None);
    }

    #[test]
    fn a_host_cannot_set_a_cookie_for_another_domain() {
        let mut jar = CookieJar::default();
        assert!(!jar.set_from_header(
            "https://api.example.com/",
            "session=abc; Domain=other.com",
            NOW
        ));
        assert!(jar.cookies.is_empty());
    }

    #[test]
    fn max_age_wins_over_expires_and_zero_deletes() {
        let mut jar = CookieJar::default();
        jar.set_from_header(
            "https://api.example.com/",
            "a=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT; Max-Age=3600",
            NOW,
        );
        assert_eq!(jar.cookies[0].expires_at, Some(NOW + 3600));
        assert!(jar.set_from_header("https://api.example.com/", "a=; Max-Age=0", NOW));
        assert!(jar.cookies.is_empty());
    }

    #[test]
    fn http_dates_parse_to_unix_seconds() {
        assert_eq!(
            parse_http_date("Wed, 21 Oct 2015 07:28:00 GMT"),
            Some(1_445_412_480)
        );
    }

    #[test]
    fn the_jar_survives_a_json_round_trip() {
        let mut jar = CookieJar::default();
        jar.set_from_header("https://api.example.com/", "a=1; Max-Age=60", NOW);
        let json = serde_json::to_string(&jar).unwrap();
        let back: CookieJar = serde_json::from_str(&json).unwrap();
        assert_eq!(back, jar);
    }
}
