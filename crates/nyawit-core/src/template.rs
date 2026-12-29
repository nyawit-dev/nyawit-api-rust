//! `{{variable}}` expansion and the URL a request is actually sent to.

use std::net::IpAddr;
use std::ops::Range;

use crate::domain::environment::AppEnvironment;

/// Maximum nesting of environment-variable expansions in [`substitute`]:
/// a placeholder met while expanding a value at this depth stays literal.
const MAX_RESOLUTION_DEPTH: usize = 10;

/// Most bytes one [`substitute`] call may grow its input by through
/// expansion. Depth alone does not bound the output: a value holding
/// the next variable twice (`a` = `{{b}}{{b}}`, `b` = `{{c}}{{c}}`, …)
/// doubles at every level, so ten levels of a wide fan-out is an
/// exponential allocation from a few small variables. Past this
/// budget a placeholder stays literal, exactly as past the depth
/// limit; the input's own literal text always passes through whole,
/// however large the body it came from.
const MAX_EXPANSION_BYTES: usize = 4 * 1024 * 1024;

/// `text` with every `{{name}}` replaced by its value.
///
/// Whitespace inside the braces is ignored; unknown names and unclosed
/// braces stay literal. As in Postman, a name holds no braces, so a stray
/// `{{` can't swallow the placeholder after it, and `{{{a}}}` is `{`, `a`'s
/// value, then `}`.
///
/// Resolution is recursive: a value that itself holds `{{other}}` is
/// expanded again, up to 10 nested environment expansions. A reference
/// that would revisit a variable already being
/// expanded on the same branch (a cycle such as `a` = `{{b}}`, `b` = `{{a}}`,
/// or a self-reference) stays literal exactly as written, so cycles stop
/// instead of looping, and a chain deeper than the limit stops at the
/// first placeholder past it. Only variables on the current branch count
/// as a cycle: sibling references to the same variable each expand.
///
/// Dynamic names take precedence over an environment variable of the same
/// name, are case-sensitive, and are evaluated fresh at every reference —
/// two `{{$guid}}` in one text, or two references to a variable holding
/// `{{$guid}}`, get different values:
///
/// - `$guid` / `$uuid`: a new random UUID v4.
/// - `$timestamp`: seconds since the Unix epoch (0 before it).
/// - `$timestampMs`: milliseconds since the Unix epoch.
/// - `$randomInt`: a random integer in `0..=1_000_000` (inclusive), drawn
///   from `UUID` bytes modulo `1_000_001`.
/// - `$randomString`: 16 random `[A-Za-z0-9]` characters, from UUID bytes.
/// - Faker tokens (`$randomFirstName`, `$randomEmail`, `$randomCity`, …,
///   plus `$faker.*` aliases): plausible Indonesian-flavoured sample data,
///   generated fresh at every reference. See [`DYNAMIC_TOKENS`].
///
/// Dynamic names expand even with `env` `None`; every other name stays
/// literal then, as an undefined variable does with an environment.
pub fn substitute(text: &str, env: Option<&AppEnvironment>) -> String {
    let mut budget = MAX_EXPANSION_BYTES;
    expand(text, env, 0, &mut Vec::new(), &mut budget)
}

/// One expansion pass over `text` at nesting `depth`, where `active` holds
/// the variable names being expanded on the current branch. No pass
/// returns more than about `limit` bytes: once the output reaches it,
/// further placeholders stay literal instead of expanding, which is
/// what stops a fan-out value from allocating exponentially — the
/// check runs before recursing, so the work is bounded too, not
/// just the result.
fn expand(
    text: &str,
    env: Option<&AppEnvironment>,
    depth: usize,
    active: &mut Vec<String>,
    budget: &mut usize,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((span, name)) = next_placeholder(rest) {
        out.push_str(&rest[..span.start]);
        let expanded = if *budget == 0 {
            None
        } else if let Some(dynamic) = dynamic_value(name) {
            Some(dynamic)
        } else if depth < MAX_RESOLUTION_DEPTH
            && !active.iter().any(|seen| seen.as_str() == name)
            && let Some(value) = env.and_then(|env| env.variables.get(name))
        {
            active.push(name.to_owned());
            let expanded = expand(value, env, depth + 1, active, budget);
            active.pop();
            Some(expanded)
        } else {
            None
        };
        match expanded {
            Some(expanded) => {
                // The shared budget is spent by every expansion in
                // the whole call, siblings included, so a fan-out
                // cannot redo exponential work once it is gone:
                // past it placeholders stay literal.
                let mut take = expanded.len().min(*budget);
                while take > 0 && !expanded.is_char_boundary(take) {
                    take -= 1;
                }
                *budget -= take;
                out.push_str(&expanded[..take]);
                if take < expanded.len() {
                    out.push_str(&rest[span.clone()]);
                }
            }
            None => out.push_str(&rest[span.clone()]),
        }
        rest = &rest[span.end..];
    }
    out.push_str(rest);
    out
}

/// The value of a dynamic token such as `$guid`, generated per reference,
/// or `None` when `name` is not one of them.
/// Every dynamic/faker token with a one-line description, for the UI
/// catalog. `$faker.*` spellings are aliases of the `$random*` names.
pub const DYNAMIC_TOKENS: &[(&str, &str)] = &[
    ("$guid", "New UUID v4"),
    ("$uuid", "New UUID v4"),
    ("$timestamp", "Epoch seconds"),
    ("$timestampMs", "Epoch milliseconds"),
    ("$isoTimestamp", "ISO-8601 UTC time"),
    ("$randomInt", "Number 0–1,000,000"),
    ("$randomString", "16 random characters"),
    ("$randomBoolean", "true / false"),
    ("$randomFirstName", "First name"),
    ("$randomLastName", "Last name"),
    ("$randomFullName", "Full name"),
    ("$randomEmail", "Example email"),
    ("$randomUserName", "Username"),
    ("$randomPhoneNumber", "Indonesian mobile number"),
    ("$randomCity", "Indonesian city"),
    ("$randomCountry", "Country"),
    ("$randomCompanyName", "Company name"),
    ("$randomJobTitle", "Job title"),
    ("$randomWord", "One word"),
    ("$randomLoremSentence", "One example sentence"),
    ("$randomIP", "IPv4 address"),
    ("$randomUrl", "Example URL"),
    ("$randomColor", "Hex colour"),
    ("$randomPrice", "Decimal price"),
    ("$randomDate", "ISO date (past year)"),
    ("$randomHex", "16 hex digits"),
    ("$faker.name", "Full-name alias"),
    ("$faker.email", "Example-email alias"),
    ("$faker.phone", "Mobile-number alias"),
    ("$faker.city", "City alias"),
    ("$faker.company", "Company alias"),
    ("$faker.word", "One-word alias"),
    ("$faker.sentence", "One-sentence alias"),
];

/// Whether `name` is a dynamic token [`dynamic_value`] generates.
pub fn is_dynamic_token(name: &str) -> bool {
    DYNAMIC_TOKENS.iter().any(|(token, _)| *token == name)
}

const FIRST_NAMES: &[&str] = &[
    "Ringga", "Sari", "Budi", "Dewi", "Agus", "Rina", "Joko", "Maya", "Andi", "Putri", "Bambang",
    "Sri", "Dedi", "Lestari", "Rudi", "Fitri", "Hendra", "Nur", "Eko", "Wulan",
];
const LAST_NAMES: &[&str] = &[
    "Saputra",
    "Wijaya",
    "Pratama",
    "Nugroho",
    "Sari",
    "Hidayat",
    "Kusuma",
    "Rahmawati",
    "Firmansyah",
    "Anggraini",
    "Setiawan",
    "Puspita",
    "Hakim",
    "Maharani",
    "Utama",
    "Nugraha",
];
const CITIES: &[&str] = &[
    "Jakarta",
    "Bandung",
    "Surabaya",
    "Medan",
    "Semarang",
    "Makassar",
    "Palembang",
    "Yogyakarta",
    "Padang",
    "Denpasar",
    "Pontianak",
    "Manado",
    "Balikpapan",
    "Banjarmasin",
];
const COUNTRIES: &[&str] = &[
    "Indonesia",
    "Malaysia",
    "Singapura",
    "Thailand",
    "Vietnam",
    "Filipina",
    "Jepang",
    "Korea Selatan",
    "Australia",
    "Belanda",
];
const COMPANIES: &[&str] = &[
    "Nyawit Dev",
    "Sawit Emas Hijau",
    "Nusantara Digital",
    "Arunika Labs",
    "Bumi Data",
    "Cakra Teknologi",
    "Samudra Cloud",
    "Rimba Software",
    "Tunas Fintech",
    "Kala Studio",
];
const JOBS: &[&str] = &[
    "Software Engineer",
    "Product Manager",
    "QA Engineer",
    "Data Analyst",
    "DevOps Engineer",
    "UI Designer",
    "Backend Developer",
    "Mobile Developer",
    "System Analyst",
    "Support Engineer",
];
const WORDS: &[&str] = &[
    "hutan", "sungai", "api", "data", "awan", "daun", "batu", "laut", "gunung", "kota", "cahaya",
    "angin", "tanah", "bintang", "pohon", "jalan", "rumah", "buku", "kopi", "senja",
];

fn pick<'a>(items: &[&'a str]) -> &'a str {
    let len = u64::try_from(items.len()).unwrap_or(u64::MAX);
    // The remainder is below `len`, so it fits back into a `usize`.
    let index = usize::try_from(random_u64() % len).unwrap_or_default();
    items[index]
}

fn digits(count: usize) -> String {
    (0..count)
        .map(|_| char::from(b'0' + (random_u64() % 10) as u8))
        .collect()
}

fn faker_email() -> String {
    format!(
        "{}.{}{}@example.com",
        pick(FIRST_NAMES).to_ascii_lowercase(),
        pick(LAST_NAMES).to_ascii_lowercase(),
        random_u64() % 1000
    )
}

fn faker_sentence() -> String {
    let mut words: Vec<&str> = (0..8).map(|_| pick(WORDS)).collect();
    let first = words[0];
    let mut sentence = format!("{}{}", first[..1].to_ascii_uppercase(), &first[1..]);
    for word in words.drain(1..) {
        sentence.push(' ');
        sentence.push_str(word);
    }
    sentence.push('.');
    sentence
}

/// Civil date (Howard Hinnant's algorithm) for a day count since the epoch.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = u32::try_from(doy - (153 * mp + 2) / 5 + 1).expect("day of month in range");
    let m = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).expect("month in range");
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn iso_timestamp() -> String {
    let millis = crate::time::now_millis();
    let days = millis.div_euclid(86_400_000);
    let secs = millis.rem_euclid(86_400_000) / 1000;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

fn dynamic_value(name: &str) -> Option<String> {
    Some(match name {
        "$guid" | "$uuid" => uuid::Uuid::new_v4().to_string(),
        "$timestamp" => (crate::time::now_millis() / 1_000).to_string(),
        "$timestampMs" => crate::time::now_millis().to_string(),
        "$isoTimestamp" => iso_timestamp(),
        "$randomInt" => (random_u64() % 1_000_001).to_string(),
        "$randomString" => random_string(),
        "$randomBoolean" => random_u64().is_multiple_of(2).to_string(),
        "$randomFirstName" => pick(FIRST_NAMES).to_owned(),
        "$randomLastName" => pick(LAST_NAMES).to_owned(),
        "$randomFullName" | "$faker.name" => {
            format!("{} {}", pick(FIRST_NAMES), pick(LAST_NAMES))
        }
        "$randomEmail" | "$faker.email" => faker_email(),
        "$randomUserName" => format!(
            "{}{}",
            pick(FIRST_NAMES).to_ascii_lowercase(),
            random_u64() % 1000
        ),
        "$randomPhoneNumber" | "$faker.phone" => format!("+628{}", digits(9)),
        "$randomCity" | "$faker.city" => pick(CITIES).to_owned(),
        "$randomCountry" => pick(COUNTRIES).to_owned(),
        "$randomCompanyName" | "$faker.company" => pick(COMPANIES).to_owned(),
        "$randomJobTitle" => pick(JOBS).to_owned(),
        "$randomWord" | "$faker.word" => pick(WORDS).to_owned(),
        "$randomLoremSentence" | "$faker.sentence" => faker_sentence(),
        "$randomIP" => format!(
            "{}.{}.{}.{}",
            1 + random_u64() % 254,
            random_u64() % 256,
            random_u64() % 256,
            1 + random_u64() % 254
        ),
        "$randomUrl" => format!(
            "https://example.com/{}/{}",
            pick(WORDS),
            random_u64() % 100_000
        ),
        "$randomColor" => format!("#{:06x}", random_u64() % 0x1_000_000),
        "$randomPrice" => format!("{}.{:02}", 1 + random_u64() % 100_000, random_u64() % 100),
        "$randomDate" => {
            let days = crate::time::now_millis().div_euclid(86_400_000)
                - i64::try_from(random_u64() % 365).unwrap_or_default();
            let (y, m, d) = civil_from_days(days);
            format!("{y:04}-{m:02}-{d:02}")
        }
        "$randomHex" => format!("{:016x}", random_u64()),
        _ => return None,
    })
}

/// Randomness from the `uuid` crate's v4 generator (OS entropy), the same
/// source the rest of the crate draws on; no extra dependency.
fn random_u64() -> u64 {
    let bytes = uuid::Uuid::new_v4().into_bytes();
    let mut value = 0_u64;
    for byte in &bytes[..8] {
        value = (value << 8) | u64::from(*byte);
    }
    value
}

/// 16 random alphanumeric characters drawn from UUID bytes.
fn random_string() -> String {
    const ALPHABET: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    uuid::Uuid::new_v4()
        .into_bytes()
        .iter()
        .map(|byte| ALPHABET[usize::from(*byte) % ALPHABET.len()] as char)
        .collect()
}

/// The `{{name}}` tokens in `texts` that [`substitute`] would leave
/// unresolved: neither a dynamic token nor a name `env` defines (with no
/// environment, every non-dynamic token counts). Names are trimmed,
/// de-duplicated, and returned in order of first appearance; empty names
/// (`{{}}`) are not tokens and are skipped. Whether a defined variable's
/// own value references something undefined is not followed — only the
/// tokens in `texts` themselves are reported. For a UI warning before a
/// request is sent.
pub fn unresolved_tokens(texts: &[&str], env: Option<&AppEnvironment>) -> Vec<String> {
    let mut unresolved: Vec<String> = Vec::new();
    for text in texts {
        let mut rest = *text;
        while let Some((span, name)) = next_placeholder(rest) {
            if !name.is_empty()
                && !is_dynamic_token(name)
                && !env.is_some_and(|env| env.variables.contains_key(name))
                && !unresolved.iter().any(|seen| seen.as_str() == name)
            {
                unresolved.push(name.to_owned());
            }
            rest = &rest[span.end..];
        }
    }
    unresolved
}

/// Whether `text` is only `{{name}}` placeholders, at least one, and
/// whitespace: a reference to values kept elsewhere rather than a value.
pub fn is_only_placeholders(text: &str) -> bool {
    let mut rest = text;
    let mut any = false;
    while let Some((span, name)) = next_placeholder(rest) {
        if name.is_empty() || !rest[..span.start].trim().is_empty() {
            return false;
        }
        any = true;
        rest = &rest[span.end..];
    }
    any && rest.trim().is_empty()
}

/// Whether `text` holds a `{{name}}` placeholder.
pub fn has_placeholder(text: &str) -> bool {
    let mut rest = text;
    while let Some((span, name)) = next_placeholder(rest) {
        if !name.is_empty() {
            return true;
        }
        rest = &rest[span.end..];
    }
    false
}

/// Where the first `{{name}}` in `text` is, and its name, trimmed.
fn next_placeholder(text: &str) -> Option<(Range<usize>, &str)> {
    let mut from = 0;
    while let Some(i) = text[from..].find("{{") {
        let start = from + i;
        let after = &text[start + 2..];
        let name_len = after.find(['{', '}']).unwrap_or(after.len());
        if after[name_len..].starts_with("}}") {
            return Some((start..start + name_len + 4, after[..name_len].trim()));
        }
        from = start + 1;
    }
    None
}

/// The URL as sent: variables (recursively, and dynamic tokens) expanded
/// first, then `http://` (localhost, loopback and private addresses) or
/// `https://` added when no scheme is left.
///
/// Expansion has to come first because a variable may carry the scheme
/// itself (`{{base}}/x` with `base = https://api.example.com`).
pub fn resolve_url(raw_url: &str, env: Option<&AppEnvironment>) -> String {
    let url = substitute(raw_url, env);
    let url = url.trim();
    if url.is_empty() {
        return String::new();
    }
    for scheme in [
        "http://", "https://", "ws://", "wss://", "sse://", "sses://", "grpc://", "grpcs://",
    ] {
        if let Some(prefix) = url.get(..scheme.len())
            && prefix.eq_ignore_ascii_case(scheme)
        {
            return format!("{scheme}{}", &url[scheme.len()..]);
        }
    }
    let scheme = if is_local(host(url)) { "http" } else { "https" };
    format!("{scheme}://{url}")
}

/// The host of a URL that has no scheme, without its user, port or the
/// brackets around an IPv6 address.
fn host(url: &str) -> &str {
    let authority = url.split(['/', '?', '#']).next().unwrap_or(url);
    let host_and_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    match host_and_port.strip_prefix('[') {
        Some(bracketed) => bracketed.split_once(']').map_or(bracketed, |(ip, _)| ip),
        None => host_and_port.split(':').next().unwrap_or(host_and_port),
    }
}

/// `localhost` and its subdomains, loopback addresses, and the private
/// ranges `10/8`, `172.16/12`, `192.168/16` and `fc00::/7`.
fn is_local(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private(),
        Ok(IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_catalog_token_generates_a_value() {
        for (token, _) in DYNAMIC_TOKENS {
            let out = substitute(&format!("{{{{{token}}}}}"), None);
            assert!(!out.contains("{{"), "{token} stayed literal: {out}");
            assert!(!out.is_empty(), "{token} generated nothing");
            assert!(is_dynamic_token(token));
            assert!(unresolved_tokens(&[&format!("{{{{{token}}}}}")], None).is_empty());
        }
        assert!(substitute("{{$randomEmail}}", None).ends_with("@example.com"));
        assert!(substitute("{{$randomPhoneNumber}}", None).starts_with("+628"));
        assert_eq!(substitute("{{$randomHex}}", None).len(), 16);
        assert_eq!(substitute("{{$randomDate}}", None).len(), 10);
        assert!(substitute("{{$isoTimestamp}}", None).ends_with('Z'));
        assert!(matches!(
            substitute("{{$randomBoolean}}", None).as_str(),
            "true" | "false"
        ));
    }

    fn env(vars: &[(&str, &str)]) -> AppEnvironment {
        AppEnvironment {
            id: "test".to_owned(),
            name: "test".to_owned(),
            variables: vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        }
    }

    #[test]
    fn only_placeholders_make_a_reference() {
        for reference in ["{{token}}", " {{ a }} {{b}} ", "{{a}}{{b}}"] {
            assert!(is_only_placeholders(reference), "{reference:?}");
        }
        for value in [
            "",
            "  ",
            "s3cret",
            "Bearer {{token}}",
            "{{a}}x",
            "{{}}",
            "{{a}",
            "{{{a}}}",
        ] {
            assert!(!is_only_placeholders(value), "{value:?}");
        }
    }

    #[test]
    fn variable_supplied_host_gets_one_scheme() {
        let e = env(&[
            ("API_BACKEND", "api.www.visitdenmark.com"),
            ("GRAPHQL", "e9e32dbc-0bae-4278-b349-1bcdecb53f7d"),
        ]);
        assert_eq!(
            resolve_url("{{API_BACKEND}}/graphql/{{GRAPHQL}}", Some(&e)),
            "https://api.www.visitdenmark.com/graphql/e9e32dbc-0bae-4278-b349-1bcdecb53f7d"
        );
    }

    #[test]
    fn scheme_inside_the_variable_is_honoured() {
        let e = env(&[
            ("API_BACKEND", "https://api.www.visitdenmark.com"),
            ("GRAPHQL", "abc"),
        ]);
        assert_eq!(
            resolve_url("{{API_BACKEND}}/graphql/{{GRAPHQL}}", Some(&e)),
            "https://api.www.visitdenmark.com/graphql/abc"
        );
    }

    #[test]
    fn schemeless_urls_get_a_scheme_by_host() {
        assert_eq!(
            resolve_url("api.example.com/x", None),
            "https://api.example.com/x"
        );
        assert_eq!(
            resolve_url("localhost:8899/x", None),
            "http://localhost:8899/x"
        );
        assert_eq!(resolve_url("10.0.0.7/x", None), "http://10.0.0.7/x");
        assert_eq!(resolve_url("  wss://x.io  ", None), "wss://x.io");
    }

    #[test]
    fn a_typed_scheme_is_recognised_in_any_case() {
        for (typed, sent) in [
            ("HTTPS://x.io", "https://x.io"),
            ("Http://localhost", "http://localhost"),
            ("WSS://x.io/ws", "wss://x.io/ws"),
            ("https://x.io/A", "https://x.io/A"),
        ] {
            assert_eq!(resolve_url(typed, None), sent);
        }
        assert_eq!(resolve_url("дом.рф", None), "https://дом.рф");
    }

    #[test]
    fn only_local_hosts_get_plain_http() {
        for local in [
            "LOCALHOST:3000",
            "api.localhost/x",
            "127.1.2.3",
            "192.168.1.20:80/x",
            "172.31.255.255",
            "me:pw@10.1.1.1/x",
            "[::1]/x",
            "[fd12::7]:8080",
        ] {
            assert!(resolve_url(local, None).starts_with("http://"), "{local}");
        }
        for public in [
            "172.32.0.1",
            "192.169.0.1",
            "11.0.0.1",
            "localhost.example.com",
            "127.example.com",
            "[2001:db8::1]",
            "10.0.0.1@evil.example",
        ] {
            assert!(
                resolve_url(public, None).starts_with("https://"),
                "{public}"
            );
        }
    }

    #[test]
    fn dynamic_guid_differs_per_reference_and_is_uuid_v4() {
        let out = substitute("{{$guid}} {{ $uuid }}", None);
        let mut parts = out.split_whitespace();
        let (first, second) = (parts.next().unwrap(), parts.next().unwrap());
        assert_ne!(first, second);
        for part in [first, second] {
            let parsed = uuid::Uuid::parse_str(part).unwrap_or_else(|_| panic!("{part}"));
            assert_eq!(parsed.get_version(), Some(uuid::Version::Random), "{part}");
        }
    }

    #[test]
    fn dynamic_timestamps_are_now() {
        let before = crate::time::now_millis();
        let out = substitute("{{$timestamp}} {{$timestampMs}}", None);
        let after = crate::time::now_millis();
        let mut parts = out.split_whitespace();
        let seconds: i64 = parts.next().unwrap().parse().expect("seconds");
        let millis: i64 = parts.next().unwrap().parse().expect("millis");
        assert!(
            (before / 1_000..=after / 1_000).contains(&seconds),
            "{seconds}"
        );
        assert!((before..=after).contains(&millis), "{millis}");
    }

    #[test]
    fn dynamic_random_int_and_string_in_documented_ranges() {
        for _ in 0..100 {
            let value: i64 = substitute("{{$randomInt}}", None).parse().expect("int");
            assert!((0..=1_000_000).contains(&value), "{value}");
        }
        let out = substitute("{{$randomString}} {{$randomString}}", None);
        let mut parts = out.split_whitespace();
        let (first, second) = (parts.next().unwrap(), parts.next().unwrap());
        assert_ne!(first, second);
        for part in [first, second] {
            assert_eq!(part.len(), 16, "{part}");
            assert!(part.bytes().all(|b| b.is_ascii_alphanumeric()), "{part}");
        }
    }

    #[test]
    fn dynamic_names_win_over_env_and_are_case_sensitive() {
        let e = env(&[("$guid", "fixed"), ("$GUID", "upper")]);
        let out = substitute("{{$guid}}", Some(&e));
        assert_ne!(out, "fixed");
        assert!(uuid::Uuid::parse_str(&out).is_ok(), "{out}");
        assert_eq!(substitute("{{$GUID}}", Some(&e)), "upper");
    }

    #[test]
    fn environment_names_stay_literal_without_an_environment() {
        assert_eq!(substitute("{{a}}", None), "{{a}}");
        assert_eq!(substitute("{{a}}", Some(&env(&[]))), "{{a}}");
        assert!(!substitute("{{$timestamp}}", None).contains('$'));
    }

    #[test]
    fn recursive_values_expand_to_the_end_of_the_chain() {
        let e = env(&[
            ("a", "{{b}}"),
            ("b", "x{{c}}y"),
            ("c", "{{d}}"),
            ("d", "final"),
            ("dangling", "{{missing}}"),
        ]);
        assert_eq!(substitute(">{{a}}<", Some(&e)), ">xfinaly<");
        assert_eq!(substitute("{{dangling}}", Some(&e)), "{{missing}}");
        assert_eq!(substitute("{{unknown}}", Some(&e)), "{{unknown}}");
        // A variable referenced twice on one branch is not a cycle.
        let siblings = env(&[("a", "{{b}}{{b}}"), ("b", "1")]);
        assert_eq!(substitute("{{a}} {{a}}", Some(&siblings)), "11 11");
    }

    #[test]
    fn cycles_stop_and_stay_literal_as_written() {
        let e = env(&[("a", "{{b}}"), ("b", "{{a}}"), ("self", "{{self}}")]);
        assert_eq!(substitute("{{a}}", Some(&e)), "{{a}}");
        assert_eq!(substitute("{{b}}", Some(&e)), "{{b}}");
        assert_eq!(substitute("{{self}}", Some(&e)), "{{self}}");
    }

    #[test]
    fn chains_deeper_than_the_limit_stop_at_the_limit() {
        let mut variables = std::collections::HashMap::new();
        for i in 0..12 {
            let next = "{{".to_owned() + &format!("v{}", i + 1) + "}}";
            variables.insert(format!("v{i}"), next);
        }
        variables.insert("v12".to_owned(), "end".to_owned());
        let deep = AppEnvironment {
            id: "test".to_owned(),
            name: "test".to_owned(),
            variables,
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        };
        // v0..v9 expand (10 nested expansions); v10 is past the limit.
        assert_eq!(substitute("{{v0}}", Some(&deep)), "{{v10}}");
    }

    #[test]
    fn a_fan_out_value_cannot_expand_without_bound() {
        // Each variable holds the next many times: depth alone
        // would let this allocate astronomically.
        let mut variables = std::collections::HashMap::new();
        for i in 0..10 {
            variables.insert(format!("v{i}"), format!("{{{{v{}}}}}", i + 1).repeat(64));
        }
        variables.insert("v10".to_owned(), "x".repeat(64));
        let e = AppEnvironment {
            id: "test".to_owned(),
            name: "test".to_owned(),
            variables,
            is_active: true,
            var_meta: Default::default(),
            extends: None,
        };
        let out = substitute("{{v0}}", Some(&e));
        assert!(
            out.len() <= MAX_EXPANSION_BYTES + "{{v0}}".len(),
            "expansion grew to {} bytes",
            out.len()
        );
        assert!(out.contains("{{"), "past the budget stays literal");
        // Ordinary expansion is untouched, and a large literal
        // input passes through whole.
        let big = "y".repeat(MAX_EXPANSION_BYTES + 1);
        assert_eq!(substitute(&big, Some(&e)).len(), big.len());
        assert_eq!(substitute("{{v10}}", Some(&e)), "x".repeat(64));
    }

    #[test]
    fn dynamic_tokens_inside_env_values_evaluate_per_reference() {
        let e = env(&[("id", "{{$guid}}"), ("at", "{{$timestampMs}}")]);
        let out = substitute("{{id}} {{id}}", Some(&e));
        let mut parts = out.split_whitespace();
        let (first, second) = (parts.next().unwrap(), parts.next().unwrap());
        assert_ne!(first, second);
        assert!(uuid::Uuid::parse_str(first).is_ok(), "{first}");
        assert!(uuid::Uuid::parse_str(second).is_ok(), "{second}");

        let before = crate::time::now_millis();
        let millis: i64 = substitute("{{at}}", Some(&e)).parse().expect("millis");
        let after = crate::time::now_millis();
        assert!((before..=after).contains(&millis), "{millis}");
    }

    #[test]
    fn recursive_url_variables_expand_before_scheme_defaulting() {
        let e = env(&[("base", "{{host}}/api"), ("host", "example.com")]);
        assert_eq!(
            resolve_url("{{base}}/x", Some(&e)),
            "https://example.com/api/x"
        );
    }

    #[test]
    fn unresolved_tokens_distinguish_known_unknown_and_dynamic() {
        let e = env(&[("known", "1"), ("ref", "{{missing}}")]);
        assert_eq!(
            unresolved_tokens(
                &[
                    "{{known}} {{missing}} {{$guid}} {{missing}} {{ $timestamp }}",
                    "{{other}} {{}} {{known}}",
                ],
                Some(&e),
            ),
            ["missing", "other"]
        );
        // A defined variable is resolved, even if its value points onwards.
        assert!(unresolved_tokens(&["{{ref}}"], Some(&e)).is_empty());
        assert_eq!(
            unresolved_tokens(&["{{known}} {{$randomInt}} {{known}}"], None),
            ["known"]
        );
        assert!(unresolved_tokens(&["no placeholders"], Some(&e)).is_empty());
        assert!(unresolved_tokens(&[], Some(&e)).is_empty());
    }
}
