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
        if self.expired(now)
            || (self.secure && scheme != "https" && !is_loopback_host(host))
        {
            return false;
        }
        // An IP domain or a public suffix only ever matches itself,
        // however the cookie got into the jar (a hand-edited file, an
        // older build): `Domain=0.1` must not ride to every `*.0.1`,
        // and `Domain=com` must not ride to every `.com`.
        let domain_ok = if self.host_only
            || is_ip_host(&self.domain)
            || is_public_suffix(&self.domain)
        {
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
        let secure_origin = scheme == "https" || is_loopback_host(&host);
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
        let mut domain_attribute = false;
        let mut path_attribute: Option<String> = None;
        for attribute in parts {
            let (key, value) = match attribute.split_once('=') {
                Some((key, value)) => (key.trim(), value.trim()),
                None => (attribute.trim(), ""),
            };
            match key.to_ascii_lowercase().as_str() {
                "domain" => {
                    domain_attribute = true;
                    let domain = value
                        .strip_prefix('.')
                        .unwrap_or(value)
                        .trim_end_matches('.')
                        .to_ascii_lowercase();
                    // A host may only set cookies for itself or a
                    // parent — never a public suffix (`com`, `co.uk`,
                    // any single label), and an IP host only for
                    // itself exactly, never an IP suffix (`0.1`).
                    let allowed = valid_domain(&domain)
                        && !is_public_suffix(&domain)
                        && if is_ip_host(&host) {
                            host == domain
                        } else {
                            host == domain
                                || host
                                    .strip_suffix(&domain)
                                    .is_some_and(|head| head.ends_with('.'))
                        };
                    if !allowed {
                        return false;
                    }
                    cookie.domain = domain;
                    cookie.host_only = false;
                }
                "path" if value.starts_with('/') => {
                    path_attribute = Some(value.to_owned());
                    value.clone_into(&mut cookie.path);
                }
                "secure" => cookie.secure = true,
                "httponly" => cookie.http_only = true,
                "max-age" => max_age = value.parse().ok(),
                "expires" => cookie.expires_at = parse_http_date(value),
                _ => {}
            }
        }
        // `Secure` only sticks from a secure origin: a plain-HTTP
        // response must not plant a cookie the browser would then
        // treat as HTTPS-only (or overwrite one that is).
        if cookie.secure && !secure_origin {
            return false;
        }
        // Cookie prefixes (RFC 6265bis), checked case-insensitively
        // so `__host-` cannot sneak past the rule it names.
        let lower_name = cookie.name.to_ascii_lowercase();
        if lower_name.starts_with("__secure-") && !(cookie.secure && secure_origin) {
            return false;
        }
        if lower_name.starts_with("__host-")
            && !(cookie.secure
                && secure_origin
                && !domain_attribute
                && path_attribute.as_deref() == Some("/"))
        {
            return false;
        }
        if let Some(age) = max_age {
            cookie.expires_at = Some(now.saturating_add(age));
        }
        let existing = self.cookies.iter().position(|c| {
            c.name == cookie.name && c.domain == cookie.domain && c.path == cookie.path
        });
        // A plain-HTTP response cannot overwrite or delete a Secure
        // cookie (cookie tossing): the secure cookie stays.
        if !secure_origin
            && existing.is_some_and(|index| self.cookies[index].secure)
        {
            return false;
        }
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

/// Common public suffixes a `Domain` attribute may never name. This
/// is a deliberately small built-in list (the full public suffix
/// list is thousands of entries), plus the list's default rule that
/// any single label is a suffix. It covers the suffixes a cookie
/// tossing attempt would realistically use; it is not a substitute
/// for the full list.
const PUBLIC_SUFFIXES: &[&str] = &[
    "co.uk", "org.uk", "ac.uk", "gov.uk", "me.uk", "net.uk", "nhs.uk", "police.uk",
    "com.au", "net.au", "org.au", "edu.au", "gov.au", "asn.au", "id.au",
    "co.nz", "org.nz", "net.nz", "ac.nz", "govt.nz",
    "com.br", "com.cn", "com.tw", "com.hk", "com.sg", "com.mx", "com.ar",
    "com.co", "com.pl", "com.tr", "com.vn", "com.my", "com.ph", "com.pk",
    "com.bd", "com.ng", "com.eg", "com.ua", "com.pe", "com.ve", "com.ec",
    "co.jp", "co.kr", "co.in", "co.za", "co.id", "co.th", "co.il", "co.ke",
    "or.id", "ac.id", "go.id", "sch.id", "web.id", "my.id", "biz.id",
    "desa.id", "mil.id", "net.id", "ponpes.id",
    "com.ru", "net.ru", "org.ru", "com.es", "com.pt", "com.gr", "com.ro",
    "com.hu", "com.cz", "com.sk", "com.hr", "com.rs", "com.bg", "com.lt",
    "github.io", "gitlab.io", "herokuapp.com", "appspot.com", "s3.amazonaws.com",
    "azurewebsites.net", "cloudfront.net", "firebaseapp.com", "web.app",
];

fn is_public_suffix(domain: &str) -> bool {
    // `localhost` is a host, not a suffix, whatever the default rule
    // would say about single labels.
    domain != "localhost"
        && (!domain.contains('.') || PUBLIC_SUFFIXES.contains(&domain))
}

/// A syntactically plausible cookie domain: dot-separated labels of
/// letters, digits and interior hyphens.
fn valid_domain(domain: &str) -> bool {
    !domain.is_empty()
        && domain.len() <= 253
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// Whether `host` is an IP literal (bracketed IPv6 as `split_url`
/// keeps it, or dotted IPv4).
fn is_ip_host(host: &str) -> bool {
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    bare.parse::<std::net::IpAddr>().is_ok()
}

/// Loopback hosts are potentially trustworthy origins: `Secure`
/// cookies may be set from `http://localhost` as browsers allow.
fn is_loopback_host(host: &str) -> bool {
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    bare.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

/// `(scheme, lower-case host, path)` of an absolute URL, without a URL
/// parser: the jar only needs those three pieces.
fn split_url(url: &str) -> Option<(String, String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    // The authority ends at the first `/`, `?` or `#`; userinfo's `@`
    // is only looked for inside it. Splitting the whole remainder on
    // `@` would let an `@` in the path or query (`/x@evil.test`,
    // `?a=@evil.test`) replace the real host.
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(end) = authority.find(']') {
        &authority[..=end]
    } else {
        authority.split(':').next().unwrap_or(authority)
    }
    .to_ascii_lowercase();
    let host = host.trim_end_matches('.').to_owned();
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
    let year = if (0..70).contains(&year) {
        year + 2000
    } else if (70..100).contains(&year) {
        year + 1900
    } else {
        year
    };
    // Out-of-range fields are not a date: a year like 999999999 used
    // to overflow the epoch arithmetic below (panic in debug, wrap
    // in release) instead of being ignored as browsers ignore it.
    if !(1601..=9999).contains(&year) || !(1..=31).contains(&day) {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days_in_month = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if day > days_in_month {
        return None;
    }
    let mut time = fields.next()?.split(':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    let second: i64 = time.next().unwrap_or("0").parse().ok()?;
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }
    // Days since the epoch, Howard Hinnant's civil-from-days inverse.
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days.checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)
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
    fn public_suffix_and_ip_suffix_domains_are_rejected() {
        let mut jar = CookieJar::default();
        for header in [
            "a=1; Domain=com",
            "a=1; Domain=co.uk",
            "a=1; Domain=uk",
            "a=1; Domain=github.io",
        ] {
            assert!(
                !jar.set_from_header("https://api.example.co.uk/", header, NOW),
                "{header}"
            );
        }
        assert!(!jar.set_from_header(
            "https://user.github.io/",
            "a=1; Domain=github.io",
            NOW
        ));
        // An IP host may only set a cookie for itself exactly.
        assert!(!jar.set_from_header("http://127.0.0.1/", "a=1; Domain=0.1", NOW));
        assert!(!jar.set_from_header("http://127.0.0.1/", "a=1; Domain=1", NOW));
        assert!(jar.set_from_header(
            "http://127.0.0.1/",
            "a=1; Domain=127.0.0.1",
            NOW
        ));
        assert_eq!(jar.cookies.len(), 1);
        assert_eq!(
            jar.header_for("http://127.0.0.1/", NOW).as_deref(),
            Some("a=1")
        );
        assert_eq!(jar.header_for("http://10.0.0.1/", NOW), None);
    }

    #[test]
    fn secure_and_prefixed_cookies_need_a_secure_origin() {
        let mut jar = CookieJar::default();
        // Secure from plain HTTP is refused, loopback excepted.
        assert!(!jar.set_from_header("http://api.example.com/", "a=1; Secure", NOW));
        assert!(jar.set_from_header("http://localhost:8080/", "a=1; Secure", NOW));
        assert_eq!(
            jar.header_for("http://localhost:8080/", NOW).as_deref(),
            Some("a=1"),
            "loopback is a trustworthy origin for Secure cookies"
        );
        // __Secure- needs the attribute and a secure origin.
        assert!(!jar.set_from_header("https://api.example.com/", "__Secure-a=1", NOW));
        assert!(!jar.set_from_header(
            "http://api.example.com/",
            "__Secure-a=1; Secure",
            NOW
        ));
        assert!(jar.set_from_header(
            "https://api.example.com/",
            "__Secure-a=1; Secure",
            NOW
        ));
        // __Host- additionally needs Path=/ and no Domain.
        assert!(!jar.set_from_header(
            "https://api.example.com/",
            "__Host-b=1; Secure; Path=/x",
            NOW
        ));
        assert!(!jar.set_from_header(
            "https://api.example.com/",
            "__Host-b=1; Secure; Path=/; Domain=example.com",
            NOW
        ));
        assert!(jar.set_from_header(
            "https://api.example.com/",
            "__Host-b=1; Secure; Path=/",
            NOW
        ));
    }

    #[test]
    fn plain_http_cannot_overwrite_or_delete_a_secure_cookie() {
        let mut jar = CookieJar::default();
        assert!(jar.set_from_header("https://api.example.com/", "a=secret; Secure", NOW));
        assert!(!jar.set_from_header("http://api.example.com/", "a=planted", NOW));
        assert!(!jar.set_from_header(
            "http://api.example.com/",
            "a=; Max-Age=0",
            NOW
        ));
        assert_eq!(
            jar.header_for("https://api.example.com/", NOW).as_deref(),
            Some("a=secret")
        );
    }

    #[test]
    fn an_at_sign_in_the_path_or_query_is_not_userinfo() {
        let mut jar = CookieJar::default();
        assert!(jar.set_from_header(
            "https://api.example.com/x@evil.test",
            "a=1",
            NOW
        ));
        assert!(jar.set_from_header(
            "https://api.example.com/?next=@evil.test",
            "b=2",
            NOW
        ));
        assert_eq!(jar.cookies[0].domain, "api.example.com");
        assert_eq!(jar.cookies[1].domain, "api.example.com");
        assert_eq!(jar.header_for("https://evil.test/", NOW), None);
        // Real userinfo still resolves to the host after the last @.
        assert!(jar.set_from_header(
            "https://user:pass@api.example.com/",
            "c=3",
            NOW
        ));
        assert_eq!(jar.cookies[2].domain, "api.example.com");
    }

    #[test]
    fn absurd_expires_dates_are_ignored_not_overflowed() {
        assert_eq!(
            parse_http_date("Wed, 21 Oct 999999999 07:28:00 GMT"),
            None
        );
        assert_eq!(parse_http_date("Wed, 32 Oct 2015 07:28:00 GMT"), None);
        assert_eq!(parse_http_date("Wed, 21 Oct 2015 25:28:00 GMT"), None);
        assert_eq!(parse_http_date("Wed, 30 Feb 2015 07:28:00 GMT"), None);
        let mut jar = CookieJar::default();
        assert!(jar.set_from_header(
            "https://api.example.com/",
            "a=1; Expires=Wed, 21 Oct 999999999 07:28:00 GMT",
            NOW
        ));
        assert_eq!(jar.cookies[0].expires_at, None, "session cookie, no panic");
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
