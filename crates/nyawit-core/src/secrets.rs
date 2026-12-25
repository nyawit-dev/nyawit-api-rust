//! Which saved values are credentials, so a shared file can leave them out.

use crate::domain::collection::{CollectionSource, SavedRequest};
use crate::domain::model::Auth;
use crate::domain::group::{ImportedCollection, ImportedGroup};
use crate::template::{has_placeholder, is_only_placeholders};
use crate::url::{decode_query_component, split_fragment, userinfo_password};

/// Whether `value` is a credential to leave out of a shared file. A value
/// that is only `{{variable}}` placeholders names where the secret is kept
/// rather than holding it, so it isn't one.
pub fn is_secret_value(value: &str) -> bool {
    !value.trim().is_empty() && !is_only_placeholders(value)
}

/// What the last word of a credential's name ends with.
const CREDENTIAL_WORDS: [&str; 12] = [
    "auth",
    "authorization",
    "cookie",
    "jwt",
    "key",
    "passwd",
    "password",
    "secret",
    "session",
    "sig",
    "signature",
    "token",
];

/// Names that end like a credential's but hold none.
const NOT_CREDENTIALS: [&str; 2] = ["idempotency-key", "sec-websocket-key"];

/// Whether a header or query param called `name` holds a credential, going
/// by the last word of its name, any case: `Authorization`, `X-Api-Key`,
/// `apikey`, `Private-Token`, `Ocp-Apim-Subscription-Key` and
/// `client_secret` do; `X-Api-Key-Id`, `Content-Type` and `Keep-Alive`
/// don't.
pub fn is_credential_name(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    let last = name
        .rsplit(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default();
    CREDENTIAL_WORDS.iter().any(|word| last.ends_with(word))
        && !NOT_CREDENTIALS.iter().any(|other| name.ends_with(other))
}

/// Blanks every credential [`is_secret_value`] flags in `request`: the
/// bearer token, Basic password, API key value, JWT secret, Cookie auth
/// string and the `OAuth2` client secret, access token and refresh token
/// whichever auth is active, every cookie row's value, the value of
/// each header row and each query param row [`is_credential_name`] flags,
/// the password in the URL's `user:password@`, and the value of each
/// credential-named pair in the URL's own query string. Names, enabled
/// flags and row order stay; an ordinary param (`page`, `q`, …) keeps its
/// value, as does any credential whose value is only `{{variable}}`
/// references.
pub fn strip_secrets(request: &mut SavedRequest) {
    let auth = [
        &mut request.bearer_token,
        &mut request.basic_pass,
        &mut request.api_key_value,
        &mut request.jwt_secret,
        &mut request.cookie_string,
        &mut request.oauth_client_secret,
        &mut request.oauth_access_token,
        &mut request.oauth_refresh_token,
        &mut request.digest_pass,
        &mut request.ntlm_pass,
        &mut request.aws_secret_access_key,
        &mut request.aws_session_token,
        &mut request.oauth1_consumer_secret,
        &mut request.oauth1_access_token,
        &mut request.oauth1_access_token_secret,
        &mut request.oauth1_private_key,
        &mut request.oauth_password,
    ];
    let cookies = request.cookies.iter_mut().map(|row| &mut row.value);
    let headers = request
        .headers
        .iter_mut()
        .filter(|row| is_credential_name(&row.key))
        .map(|row| &mut row.value);
    let params = request
        .params
        .iter_mut()
        .filter(|row| is_credential_name(&row.key))
        .map(|row| &mut row.value);
    for value in auth.into_iter().chain(cookies).chain(headers).chain(params) {
        if is_secret_value(value) {
            value.clear();
        }
    }
    if let Some(password) = userinfo_password(&request.url)
        && is_secret_value(&request.url[password.clone()])
    {
        request
            .url
            .replace_range(password.start - 1..password.end, "");
    }
    strip_url_query_secrets(&mut request.url);
    // A proxy URL can carry its own credentials.
    if let Some(proxy) = &mut request.network.proxy
        && let Some(password) = userinfo_password(proxy)
        && is_secret_value(&proxy[password.clone()])
    {
        proxy.replace_range(password.start - 1..password.end, "");
    }
}

/// Blanks the value of each credential-named pair in `url`'s query string
/// (`?api_key=k1&page=2` → `?api_key=&page=2`), keeping the name, the pairs
/// that name no credential, valueless pairs and the `#fragment` as
/// written. The URL bar and the params table are stored separately, so the
/// query string typed into the URL needs the same stripping the rows get.
fn strip_url_query_secrets(url: &mut String) {
    let (before, fragment) = split_fragment(url);
    let Some((base, query)) = before.split_once('?') else {
        return;
    };
    let pairs: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((name, value))
                if is_credential_name(&decode_query_component(name)) && is_secret_value(value) =>
            {
                format!("{name}=")
            }
            _ => pair.to_owned(),
        })
        .collect();
    let stripped = format!("{base}?{}{fragment}", pairs.join("&"));
    *url = stripped;
}

/// `url` safe to print: the password in its `user:password@` and the value
/// of each query param [`is_credential_name`] flags are masked.
pub fn redact_url(url: &str) -> String {
    const MASK: &str = "***";
    let (before, fragment) = split_fragment(url);
    let (base, query) = match before.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (before, None),
    };
    let mut out = String::with_capacity(url.len());
    match userinfo_password(base) {
        Some(password) if is_secret_value(&base[password.clone()]) => {
            out.push_str(&base[..password.start]);
            out.push_str(MASK);
            out.push_str(&base[password.end..]);
        }
        _ => match single_token_userinfo(base) {
            // `https://ghp_…@github.com/…`: the lone userinfo is
            // the credential (a Git remote's token).
            Some(userinfo) => {
                out.push_str(&base[..userinfo.start]);
                out.push_str(MASK);
                out.push_str(&base[userinfo.end..]);
            }
            None => out.push_str(base),
        },
    }
    if let Some(query) = query {
        let pairs: Vec<String> = query
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((name, value))
                    if is_credential_name(&decode_query_component(name))
                        && is_secret_value(value) =>
                {
                    format!("{name}={MASK}")
                }
                _ => pair.to_owned(),
            })
            .collect();
        out.push('?');
        out.push_str(&pairs.join("&"));
    }
    out.push_str(fragment);
    out
}

/// Where a lone, token-length userinfo (`https://ghp_…@host`) sits
/// in `url`, when it has one: no colon, long enough to be a token
/// rather than a plain user name, and no `{{variable}}` reference.
fn single_token_userinfo(url: &str) -> Option<std::ops::Range<usize>> {
    let start = url.find("://").map_or(0, |i| i + 3);
    let rest = &url[start..];
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let userinfo = &authority[..authority.rfind('@')?];
    (!userinfo.contains(':') && userinfo.len() >= 8 && !userinfo.starts_with("{{"))
        .then_some(start..start + userinfo.len())
}

/// The mask every text surface shows instead of a credential value.
pub const SECRET_MASK: &str = "••••••";

/// `text` with every exact occurrence of a known secret `values`
/// entry masked, wherever it appears — a response body echoing the
/// token it was sent, a script error quoting the environment, a
/// test name built from a secret. Shape-based masking
/// ([`mask_secret_text`]) cannot see a value under an innocuous
/// name; this can, because the caller knows the values. Values
/// shorter than four characters are left alone (masking `1` or
/// `id` would shred ordinary text), as are `{{variable}}`
/// references. Longest first, so a secret containing another is
/// masked whole.
pub fn mask_secret_values<'a>(text: &str, values: impl IntoIterator<Item = &'a str>) -> String {
    let mut secrets: Vec<&str> = values
        .into_iter()
        .filter(|value| value.len() >= 4 && !is_only_placeholders(value))
        .collect();
    secrets.sort_by_key(|value| std::cmp::Reverse(value.len()));
    secrets.dedup();
    let mut out = text.to_owned();
    for secret in secrets {
        if out.contains(secret) {
            out = out.replace(secret, SECRET_MASK);
        }
    }
    out
}

/// `text` with credential values masked, for surfaces that carry free
/// text rather than structured fields: a Git diff, a curl command, an
/// audit-log argument, a panic message. Masking by field name alone
/// cannot see inside those strings, so this masks by shape:
///
/// - `name: value` / `name=value` / `"name": "value"` where `name`
///   is a credential name ([`is_credential_name`]) — a `:` value is
///   masked to the end of the line (an `Authorization:` or `Cookie:`
///   header carries the whole credential there), an `=` value to the
///   next delimiter (query string, form body);
/// - the password in a URL's `user:password@`;
/// - a `Bearer`/`Basic` token, and curl's `-u user:password` and
///   `-b`/`--cookie` arguments;
/// - a `value:` line whose preceding `name:`/`key:` line names a
///   credential (the YAML/JSON row shape request files use).
///
/// `{{variable}}` references, empty values and booleans (`secret:
/// true`) stay: they name where a secret is kept, or hold none. This
/// is a display mask, not a parser — it errs toward masking a word
/// of prose after `token:` rather than letting a value through.
pub fn mask_secret_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // A `name: Authorization` row makes the next `value:` row a
    // credential, across lines (YAML) as within one (JSON).
    let mut pending_row = false;
    for chunk in text.split_inclusive('\n') {
        let (line, newline) = match chunk.strip_suffix('\n') {
            Some(line) => (line.strip_suffix('\r').unwrap_or(line), "\n"),
            None => (chunk, ""),
        };
        out.push_str(&mask_secret_line(line, &mut pending_row));
        out.push_str(newline);
    }
    out
}

fn mask_url_userinfo(rest: &str) -> Option<(String, usize)> {
    if !rest.starts_with("://") {
        return None;
    }
    let authority = &rest[3..];
    let authority_len = authority
        .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '\'' | '"'))
        .unwrap_or(authority.len());
    let at = authority[..authority_len].rfind('@')?;
    let userinfo = &authority[..at];
    match userinfo.find(':') {
        Some(colon) => {
            let pass = &userinfo[colon + 1..];
            if pass.is_empty() || pass.starts_with("{{") {
                return None;
            }
            Some((format!("{}{SECRET_MASK}", &rest[..3 + colon + 1]), 3 + at))
        }
        None if userinfo.len() >= 8 && !userinfo.starts_with("{{") => {
            Some((format!("://{SECRET_MASK}"), 3 + at))
        }
        None => None,
    }
}

fn mask_secret_line(line: &str, pending_row: &mut bool) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // curl basic-auth and cookie arguments: `-u user:pass`,
        // `--user user:pass`, `-b sid=…`, `--cookie sid=…`.
        let at_word_start = i == 0
            || !line[..i]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        if at_word_start && let Some(consumed) = mask_curl_flag(&line[i..], &mut out) {
            i += consumed;
            continue;
        }
        // `Bearer <token>` / `Basic <token>` anywhere in the line.
        if at_word_start && let Some(token_start) = bearer_token_start(&line[i..]) {
            let token = &line[i + token_start..];
            let token_len = token
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '\'' | '"' | ',' | ';' | '}' | ']' | ')')
                })
                .unwrap_or(token.len());
            let value = &token[..token_len];
            if value.len() >= 8 && !value.starts_with("{{") {
                out.push_str(&line[i..i + token_start]);
                out.push_str(SECRET_MASK);
                i += token_start + token_len;
                continue;
            }
        }
        // URL userinfo: `://user:pass@`, and the single-token form
        // `://token@` a Git remote URL carries
        // (`https://ghp_…@github.com/…` — the whole userinfo is
        // the credential, no colon to split on).
        if let Some((masked, consumed)) = mask_url_userinfo(&line[i..]) {
            out.push_str(&masked);
            i += consumed;
            continue;
        }
        // `name: value` / `name=value`, the name possibly quoted.
        if (bytes[i] == b':' || bytes[i] == b'=')
            && let Some((_, key)) = key_before(line, i)
        {
            let separator = bytes[i] as char;
            let after = &line[i + 1..];
            let value_offset = after.len() - after.trim_start().len();
            let value = after.trim_start();
            let row_name = matches!(key.to_ascii_lowercase().as_str(), "name" | "key");
            if row_name {
                // The row's name decides whether its `value`
                // (later on this line, or the next) is secret.
                let named = value
                    .trim_matches(|c| matches!(c, '"' | '\'' | ',' | '}' | ']' | ' '))
                    .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ','))
                    .next()
                    .unwrap_or_default();
                *pending_row = is_credential_name(named);
            }
            let mask_this =
                is_credential_name(key) || (key.eq_ignore_ascii_case("value") && *pending_row);
            if mask_this && !value.is_empty() {
                if key.eq_ignore_ascii_case("value") {
                    *pending_row = false;
                }
                let (masked, consumed) = mask_value(value, separator);
                if let Some(masked) = masked {
                    out.push_str(&line[i..=i]);
                    out.push_str(&after[..value_offset]);
                    out.push_str(&masked);
                    i += 1 + value_offset + consumed;
                    continue;
                }
            }
        }
        // Copy one char (UTF-8 safe: `i` only ever rests on a
        // boundary because every jump above lands on ASCII).
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&line[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// The value after a curl `-u`/`--user`/`-b`/`--cookie` flag at the
/// start of `text`, when the flag stands as its own word.
/// Mask a curl `-u user:pass` / `-b sid=…` argument at the start
/// of `text`, appending the masked form to `out`. Returns the
/// bytes consumed, or `None` when `text` does not start with
/// such a flag.
fn mask_curl_flag(text: &str, out: &mut String) -> Option<usize> {
    let rest = curl_flag_value(text)?;
    let flag_len = text.len() - rest.len();
    out.push_str(&text[..flag_len]);
    let token_len = rest
        .find(|c: char| c.is_whitespace() || c == '\'' || c == '"')
        .unwrap_or(rest.len());
    let token = &rest[..token_len];
    match token.split_once(':') {
        Some((user, pass)) if !pass.is_empty() && !pass.starts_with("{{") => {
            out.push_str(user);
            out.push(':');
            out.push_str(SECRET_MASK);
        }
        _ if token.contains('=') && !token.starts_with("{{") => {
            out.push_str(SECRET_MASK);
        }
        _ => out.push_str(token),
    }
    Some(flag_len + token_len)
}

fn curl_flag_value(text: &str) -> Option<&str> {
    for flag in ["-u ", "--user ", "--user=", "-b ", "--cookie ", "--cookie="] {
        if let Some(rest) = text.strip_prefix(flag) {
            return Some(rest.trim_start_matches(['\'', '"']));
        }
    }
    None
}

/// Where the token after `Bearer `/`Basic ` starts in `text`, when
/// `text` begins with that scheme as its own word.
fn bearer_token_start(text: &str) -> Option<usize> {
    for scheme in ["Bearer ", "Basic ", "bearer ", "basic "] {
        if let Some(rest) = text.strip_prefix(scheme) {
            let skipped = rest.len() - rest.trim_start().len();
            return Some(scheme.len() + skipped);
        }
    }
    None
}

/// The key token ending just before the separator at `at`: letters,
/// digits, `-`, `_` and `.`, optionally quoted (`"password":`).
fn key_before(line: &str, at: usize) -> Option<(usize, &str)> {
    let before = line[..at].trim_end();
    let before = before.strip_suffix(['"', '\'']).unwrap_or(before);
    let start = before
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .map_or(0, |(index, c)| index + c.len_utf8());
    let key = &before[start..];
    (!key.is_empty() && key.chars().next().is_some_and(|c| c.is_ascii_alphabetic()))
        .then_some((start, key))
}

/// Masks one credential value. Returns the replacement text and how
/// many bytes of `value` it consumed, or `None` when the value
/// holds no secret (empty, a `{{variable}}` reference, a boolean).
fn mask_value(value: &str, separator: char) -> (Option<String>, usize) {
    // A quoted value masks inside its quotes, keeping them (and
    // whatever follows) intact.
    if let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\''))
        && let Some(end) = value[1..].find(quote)
    {
        let inner = &value[1..1 + end];
        if inner.is_empty() || is_reference(inner) || is_non_secret_word(inner) {
            return (None, 0);
        }
        return (Some(format!("{quote}{SECRET_MASK}{quote}")), end + 2);
    }
    if is_reference(value) {
        return (None, 0);
    }
    if separator == ':' {
        // To the end of the line, keeping a trailing quote, comma,
        // bracket or curl line-continuation that closes the value.
        let trimmed = value.trim_end();
        let suffix_len = trimmed
            .chars()
            .rev()
            .take_while(|c| matches!(c, '\'' | '"' | ',' | '}' | ']' | ')' | '\\' | ' '))
            .map(char::len_utf8)
            .sum::<usize>();
        let core = &trimmed[..trimmed.len() - suffix_len];
        if core.is_empty() || is_non_secret_word(core) {
            return (None, 0);
        }
        let suffix = &trimmed[trimmed.len() - suffix_len..];
        return (Some(format!("{SECRET_MASK}{suffix}")), value.len());
    }
    // `name=value`: to the next delimiter.
    let token_len = value
        .find(|c: char| {
            c.is_whitespace() || matches!(c, '&' | ';' | ',' | '\'' | '"' | '}' | ']' | ')')
        })
        .unwrap_or(value.len());
    let token = &value[..token_len];
    if token.is_empty() || is_non_secret_word(token) {
        return (None, 0);
    }
    (Some(SECRET_MASK.to_owned()), token_len)
}

/// Whether `value` only names where a secret is kept: a
/// `{{variable}}` reference, optionally behind an auth scheme
/// (`Bearer {{token}}`).
fn is_reference(value: &str) -> bool {
    let value = value.trim();
    let value = ["Bearer ", "Basic ", "bearer ", "basic "]
        .iter()
        .find_map(|scheme| value.strip_prefix(scheme))
        .unwrap_or(value)
        .trim_start();
    value.starts_with("{{")
}

/// Words that follow a credential name without holding a credential:
/// `secret: true`, `token: null`, a bare count.
fn is_non_secret_word(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "none"
    ) || value.chars().all(|c| c.is_ascii_digit())
}

/// Blanks every header value of `source` that names no `{{variable}}`.
/// Its headers exist to authenticate the fetch, so any literal value is
/// taken for a credential, while `Bearer {{token}}` keeps the token where
/// it is kept.
pub fn strip_source_secrets(source: &mut CollectionSource) {
    for row in &mut source.headers {
        if !has_placeholder(&row.value) {
            row.value.clear();
        }
    }
}

/// [`strip_secrets`] for every request in `collection`, folders included,
/// [`strip_source_secrets`] for its source, and a blank for every
/// collection variable whose name flags a credential and whose value is
/// no `{{variable}}` reference — the same rule the file workspace applies
/// to environment variables. Names stay, so a shared `{}` variable can be
/// filled in again where it is kept. Free-text fields (body, GraphQL
/// variables, scripts, docs, examples) are masked by shape with
/// [`mask_secret_text`]: a login body's literal `"password": "…"` is a
/// credential even though no field name on the request says so.
pub fn strip_collection_secrets(collection: &mut ImportedCollection) {
    if let Some(source) = &mut collection.collection.source {
        strip_source_secrets(source);
    }
    for (name, value) in &mut collection.collection.variables {
        if is_credential_name(name) && is_secret_value(value) {
            value.clear();
        }
    }
    strip_defaults_secrets(&mut collection.collection.defaults);
    collection
        .requests
        .iter_mut()
        .for_each(strip_request_for_sharing);
    collection.groups.iter_mut().for_each(strip_group_secrets);
}

/// Collection/folder Settings defaults follow the request rule: auth
/// credentials, credential header values and secret-variable values are
/// blanked (names stay), `{{variable}}` references are kept.
pub fn strip_defaults_secrets(defaults: &mut crate::domain::collection::CollectionDefaults) {
    let mut probe = crate::domain::collection::SavedRequest::new_in(String::new(), String::new());
    defaults.auth.apply_to(&mut probe);
    strip_secrets(&mut probe);
    defaults.auth = crate::domain::collection::AuthDefaults::from_request(&probe);
    for row in &mut defaults.headers {
        if is_credential_name(&row.key) && is_secret_value(&row.value) {
            row.value.clear();
        }
    }
    for value in defaults.secret_variables.values_mut() {
        if is_secret_value(value) {
            value.clear();
        }
    }
    for (name, value) in &mut defaults.variables {
        if is_credential_name(name) && is_secret_value(value) {
            value.clear();
        }
    }
}

fn strip_group_secrets(group: &mut ImportedGroup) {
    strip_defaults_secrets(&mut group.defaults);
    group
        .requests
        .iter_mut()
        .for_each(strip_request_for_sharing);
    group.groups.iter_mut().for_each(strip_group_secrets);
}

/// [`strip_secrets`] plus the free-text fields a shared file
/// carries: body, GraphQL variables, scripts and docs masked by
/// shape, credential form rows blanked, and examples treated the
/// same (their response `Set-Cookie` included).
fn strip_request_for_sharing(request: &mut SavedRequest) {
    strip_secrets(request);
    for text in [
        &mut request.body,
        &mut request.graphql_variables,
        &mut request.pre_request_script,
        &mut request.test_script,
        &mut request.docs,
        &mut request.description,
    ] {
        *text = mask_secret_text(text);
    }
    for field in &mut request.form_data_fields {
        if is_credential_name(&field.key) && is_secret_value(&field.value) {
            field.value.clear();
        }
    }
    for example in &mut request.examples {
        example.description = mask_secret_text(&example.description);
        example.request.url = redact_url(&example.request.url);
        for row in example
            .request
            .headers
            .iter_mut()
            .chain(example.request.params.iter_mut())
            .chain(example.response.headers.iter_mut())
        {
            if is_credential_name(&row.key) && is_secret_value(&row.value) {
                row.value.clear();
            }
        }
        example.request.body = mask_secret_text(&example.request.body);
        example.response.body = mask_secret_text(&example.response.body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::request::KeyValue;

    fn row(key: &str, value: &str, enabled: bool) -> KeyValue {
        KeyValue {
            id: key.into(),
            key: key.into(),
            value: value.into(),
            enabled,
        }
    }

    fn rows(rows: &[KeyValue]) -> Vec<(&str, &str, bool)> {
        rows.iter()
            .map(|r| (r.key.as_str(), r.value.as_str(), r.enabled))
            .collect()
    }

    #[test]
    fn placeholders_are_references_not_secrets() {
        assert!(is_secret_value("hunter2"));
        assert!(is_secret_value("Bearer {{token}}"));
        assert!(is_secret_value("{{user}}:{{pass}}"));
        assert!(!is_secret_value("{{token}}"));
        assert!(!is_secret_value(" {{a}}{{b}} "));
        assert!(!is_secret_value(""));
    }

    #[test]
    fn every_credential_is_blanked_and_references_are_kept() {
        let mut request = SavedRequest::new_in("c".into(), "r".into());
        request.bearer_token = "t0k".into();
        request.basic_user = "admin".into();
        request.basic_pass = "{{password}}".into();
        request.api_key_name = "X-Key".into();
        request.api_key_value = "k3y".into();
        request.jwt_secret = "signing".into();
        request.jwt_subject = "user-1".into();
        request.cookie_string = "sid=abc".into();
        request.oauth_client_secret = "csecret".into();
        request.oauth_access_token = "atok".into();
        request.oauth_refresh_token = "rtok".into();
        request.oauth_expires_at = Some(1_800_000_000);
        request.oauth_client_id = "cid".into();

        strip_secrets(&mut request);

        assert_eq!(request.bearer_token, "");
        assert_eq!(request.basic_pass, "{{password}}");
        assert_eq!(request.api_key_value, "");
        assert_eq!(request.jwt_secret, "");
        assert_eq!(request.cookie_string, "");
        assert_eq!(request.oauth_client_secret, "");
        assert_eq!(request.oauth_access_token, "");
        assert_eq!(request.oauth_refresh_token, "");
        // The expiry instant is metadata, not a credential: it stays.
        assert_eq!(request.oauth_expires_at, Some(1_800_000_000));
        assert_eq!(request.oauth_client_id, "cid");
        assert_eq!(
            (
                request.basic_user.as_str(),
                request.api_key_name.as_str(),
                request.jwt_subject.as_str()
            ),
            ("admin", "X-Key", "user-1")
        );
    }

    #[test]
    fn oauth_placeholders_are_references_not_secrets() {
        let mut request = SavedRequest::new_in("c".into(), "r".into());
        request.oauth_client_secret = "{{client_secret}}".into();
        request.oauth_access_token = "{{access_token}}".into();
        request.oauth_refresh_token = "{{refresh_token}}".into();

        strip_secrets(&mut request);

        assert_eq!(request.oauth_client_secret, "{{client_secret}}");
        assert_eq!(request.oauth_access_token, "{{access_token}}");
        assert_eq!(request.oauth_refresh_token, "{{refresh_token}}");
    }

    #[test]
    fn a_source_keeps_only_header_values_that_name_a_variable() {
        let mut collection = ImportedCollection {
            collection: crate::domain::collection::Collection::new("c".into()),
            requests: Vec::new(),
            groups: Vec::new(),
        };
        collection.collection.source = Some(CollectionSource {
            url: "https://{{host}}/openapi.json".into(),
            format: "OpenAPI spec".into(),
            fetched_at: 0,
            etag: Some("\"v1\"".into()),
            last_modified: None,
            headers: vec![
                row("Authorization", "Bearer {{token}}", true),
                row("Private-Token", "glpat-123", true),
                row("X-Key", "{{key}}", true),
                row("X-Empty", "{{}}", true),
            ],
            operations: Default::default(),
        });

        strip_collection_secrets(&mut collection);

        let source = collection.collection.source.unwrap();
        assert_eq!(
            rows(&source.headers),
            [
                ("Authorization", "Bearer {{token}}", true),
                ("Private-Token", "", true),
                ("X-Key", "{{key}}", true),
                ("X-Empty", "", true),
            ]
        );
        assert_eq!(source.url, "https://{{host}}/openapi.json");
    }

    #[test]
    fn a_collections_credential_variables_are_blanked_but_references_stay() {
        let mut collection = ImportedCollection {
            collection: crate::domain::collection::Collection::new("c".into()),
            requests: Vec::new(),
            groups: Vec::new(),
        };
        collection.collection.variables = [
            ("base_url".to_owned(), "https://api.example".to_owned()),
            ("api_token".to_owned(), "sekret".to_owned()),
            ("session_token".to_owned(), "{{vault_token}}".to_owned()),
        ]
        .into_iter()
        .collect();

        strip_collection_secrets(&mut collection);

        let variables = &collection.collection.variables;
        assert_eq!(variables["base_url"], "https://api.example");
        assert_eq!(variables["api_token"], "");
        assert_eq!(variables["session_token"], "{{vault_token}}");
    }

    #[test]
    fn credential_headers_and_cookie_rows_lose_their_values_in_place() {
        let mut request = SavedRequest::new_in("c".into(), "r".into());
        request.headers = vec![
            row("authorization", "Bearer t0k", true),
            row("X-Tag", "keep-me", true),
            row("Proxy-Authorization", "Basic eHk=", false),
            row("COOKIE", "sid=1", true),
            row("x-api-key", "k3y", true),
            row("Api-Key", "{{api_key}}", true),
            row("X-Auth-Token", "tok", true),
            row("X-Api-Key-Id", "not-a-secret-name", true),
            row("Private-Token", "glpat", true),
            row("Ocp-Apim-Subscription-Key", "azure", true),
            row("apikey", "kong", true),
            row("X-Access-Token", "tok", true),
            row("Content-Type", "application/json", true),
            row("Keep-Alive", "timeout=5", true),
            row("Idempotency-Key", "42", true),
        ];
        request.cookies = vec![row("session", "abc", true), row("csrf", "{{csrf}}", false)];
        request.params = vec![row("token", "in-a-param", true)];

        strip_secrets(&mut request);

        assert_eq!(
            rows(&request.headers),
            [
                ("authorization", "", true),
                ("X-Tag", "keep-me", true),
                ("Proxy-Authorization", "", false),
                ("COOKIE", "", true),
                ("x-api-key", "", true),
                ("Api-Key", "{{api_key}}", true),
                ("X-Auth-Token", "", true),
                ("X-Api-Key-Id", "not-a-secret-name", true),
                ("Private-Token", "", true),
                ("Ocp-Apim-Subscription-Key", "", true),
                ("apikey", "", true),
                ("X-Access-Token", "", true),
                ("Content-Type", "application/json", true),
                ("Keep-Alive", "timeout=5", true),
                ("Idempotency-Key", "42", true),
            ]
        );
        assert_eq!(
            rows(&request.cookies),
            [("session", "", true), ("csrf", "{{csrf}}", false)]
        );
        assert_eq!(rows(&request.params), [("token", "", true)]);
    }

    #[test]
    fn credential_params_lose_literal_values_but_keep_references_and_plain_params() {
        let mut request = SavedRequest::new_in("c".into(), "r".into());
        request.params = vec![
            row("api_key", "k1-live", true),
            row("Token", "t0k", true),
            row("password", "hunter2", false),
            row("client_secret", "shh", true),
            row("X-Api-Key", "{{api_key}}", true),
            row("access_token", "{{token}}", true),
            row("page", "2", true),
            row("q", "search term", true),
            row("api_key_id", "not-a-secret-name", true),
        ];

        strip_secrets(&mut request);

        assert_eq!(
            rows(&request.params),
            [
                ("api_key", "", true),
                ("Token", "", true),
                ("password", "", false),
                ("client_secret", "", true),
                ("X-Api-Key", "{{api_key}}", true),
                ("access_token", "{{token}}", true),
                ("page", "2", true),
                ("q", "search term", true),
                ("api_key_id", "not-a-secret-name", true),
            ]
        );
    }

    #[test]
    fn credential_pairs_in_the_url_query_lose_their_values() {
        let mut request = SavedRequest::new_in("c".into(), "r".into());
        for (url, stripped) in [
            (
                "https://x.io/a?api_key=k1&page=2&token&q=a%20b&access%5Ftoken=t#top",
                "https://x.io/a?api_key=&page=2&token&q=a%20b&access%5Ftoken=#top",
            ),
            (
                "https://x.io/a?token={{token}}&password=hunter2&key={{key}}",
                "https://x.io/a?token={{token}}&password=&key={{key}}",
            ),
            ("https://x.io/a?page=2", "https://x.io/a?page=2"),
            ("https://x.io/a", "https://x.io/a"),
            (
                "https://me:pw@x.io/a?api_key=k1",
                "https://me@x.io/a?api_key=",
            ),
        ] {
            url.clone_into(&mut request.url);
            strip_secrets(&mut request);
            assert_eq!(request.url, stripped);
        }
    }

    #[test]
    fn a_password_in_the_url_is_blanked_and_the_user_kept() {
        let mut request = SavedRequest::new_in("c".into(), "r".into());
        for (url, stripped) in [
            ("https://me:pw@x.io/a?q=1", "https://me@x.io/a?q=1"),
            ("me:pw@x.io:8443/a", "me@x.io:8443/a"),
            (
                "https://{{user}}:{{pass}}@x.io",
                "https://{{user}}:{{pass}}@x.io",
            ),
            ("https://token@x.io", "https://token@x.io"),
            (
                "https://x.io:8443/a@b?u=me:pw@y",
                "https://x.io:8443/a@b?u=me:pw@y",
            ),
        ] {
            url.clone_into(&mut request.url);
            strip_secrets(&mut request);
            assert_eq!(request.url, stripped);
        }
    }

    #[test]
    fn credential_names_go_by_their_last_word() {
        for name in [
            "Authorization",
            "proxy-authorization",
            "Cookie",
            "X-Api-Key",
            "api_key",
            "apiKey",
            "X-Auth-Token",
            "access_token",
            "client_secret",
            "password",
            "sig",
        ] {
            assert!(is_credential_name(name), "{name}");
        }
        for name in [
            "Content-Type",
            "Keep-Alive",
            "Accept",
            "X-Api-Key-Id",
            "X-Request-Id",
            "X-Idempotency-Key",
            "Sec-WebSocket-Key",
            "page",
            "",
        ] {
            assert!(!is_credential_name(name), "{name}");
        }
    }

    #[test]
    fn a_printed_url_masks_its_password_and_credential_params() {
        assert_eq!(
            redact_url("https://me:pw@x.io/a?api_key=k1&page=2&token&q=a%20b&access%5Ftoken=t#top"),
            "https://me:***@x.io/a?api_key=***&page=2&token&q=a%20b&access%5Ftoken=***#top"
        );
        let plain = "https://x.io/a?page=2&key={{key}}";
        assert_eq!(redact_url(plain), plain);
    }

    #[test]
    fn free_text_masks_credentials_by_shape_and_keeps_references() {
        // A Git diff of a request file: auth fields, header rows
        // (name/value across lines), a query secret in the URL.
        let diff = "\
+    url: https://me:hunter2@x.io/a?api_key=k1-live&page=2
+    auth:
+      type: bearer
+      token: t0k-live
+    headers:
+      - name: Authorization
+        value: Bearer abc12345
+      - name: Content-Type
+        value: application/json
+      - name: token
+        secret: true
";
        let masked = mask_secret_text(diff);
        for secret in ["hunter2", "k1-live", "t0k-live", "abc12345"] {
            assert!(!masked.contains(secret), "{secret} leaked:\n{masked}");
        }
        assert!(masked.contains("page=2"), "{masked}");
        assert!(masked.contains("application/json"), "{masked}");
        assert!(masked.contains("secret: true"), "{masked}");

        // A curl command: header, cookie, basic auth, query, body.
        let curl = "\
curl 'https://x.io/a?access_token=tok-live&page=1' \\
  -H 'Authorization: Bearer abc12345' \\
  -H 'Cookie: sid=s3ssion; theme=dark' \\
  -H 'X-Custom-Token: custom-live' \\
  -b 'sid=cook-live' \\
  -u admin:hunter2 \\
  --data '{\"password\": \"hunter2\", \"page\": 2}'";
        let masked = mask_secret_text(curl);
        for secret in [
            "tok-live",
            "abc12345",
            "s3ssion",
            "custom-live",
            "cook-live",
            "hunter2",
        ] {
            assert!(!masked.contains(secret), "{secret} leaked:\n{masked}");
        }
        assert!(masked.contains("page=1"), "{masked}");
        assert!(masked.contains("admin:"), "the user name stays: {masked}");

        // References and ordinary text are untouched.
        let plain = "token: {{token}}\nAuthorization: Bearer {{token}}\n\
                     api_key={{api_key}}&page=2\nthe token expires soon";
        assert_eq!(mask_secret_text(plain), plain);

        // JSON rows on one line, and a form body.
        let masked = mask_secret_text(
            "{\"name\": \"api_key\", \"value\": \"k1-live\"} grant_type=password&password=hunter2",
        );
        assert!(!masked.contains("k1-live"), "{masked}");
        assert!(!masked.contains("hunter2"), "{masked}");
        assert!(masked.contains("grant_type=password"), "{masked}");

        // Non-ASCII text before a credential name must not panic
        // the masker (it runs inside the panic hook).
        let masked = mask_secret_text("café ☕ épassword: hunter2 token=abc12345");
        assert!(!masked.contains("hunter2"), "{masked}");
        assert!(!masked.contains("abc12345"), "{masked}");
    }

    #[test]
    fn a_single_token_userinfo_is_masked_in_text_and_urls() {
        // A Git remote URL: the lone userinfo is the token, with
        // no colon for the password rule to split on.
        let diff = "+  url = https://ghp_liveToken123@github.com/nyawit/api.git";
        let masked = mask_secret_text(diff);
        assert!(!masked.contains("ghp_liveToken123"), "{masked}");
        assert!(masked.contains("github.com/nyawit/api.git"), "{masked}");
        assert_eq!(
            redact_url("https://ghp_liveToken123@github.com/nyawit/api.git"),
            "https://***@github.com/nyawit/api.git"
        );
        // A short plain user name and a reference stay.
        assert_eq!(
            redact_url("https://git@github.com/x"),
            "https://git@github.com/x"
        );
        assert_eq!(
            redact_url("https://{{token}}@github.com/x"),
            "https://{{token}}@github.com/x"
        );
    }

    #[test]
    fn known_secret_values_are_masked_wherever_they_appear() {
        let body = "{\"echo\": \"s3cr3t-value\", \"note\": \"s3cr3t\", \"id\": 42}";
        let masked = mask_secret_values(body, ["s3cr3t-value", "s3cr3t", "42", "{{token}}"]);
        assert!(!masked.contains("s3cr3t"), "{masked}");
        assert!(masked.contains("\"id\": 42"), "short values stay: {masked}");
        assert_eq!(mask_secret_values("plain", [] as [&str; 0]), "plain");
    }
}

/// Resolved auth credentials as secret values to scrub, plus
/// custom credential names (the API-key header/parameter) to
/// redact whatever they are called. Shared by every guest
/// surface — auth, transform, codegen, protocol — so a literal
/// bearer token or API key in the request's auth config reaches
/// no guest in plain text.
pub fn auth_secret_values<S: AsRef<str>>(auth: &Auth<S>) -> (Vec<String>, Vec<String>) {
    let mut secrets: Vec<String> = Vec::new();
    let mut credential_names: Vec<String> = Vec::new();
    let mut push = |value: &S| {
        if !value.as_ref().is_empty() {
            secrets.push(value.as_ref().to_owned());
        }
    };
    match auth {
        Auth::None => {}
        Auth::Basic { user, pass } => {
            push(user);
            push(pass);
        }
        Auth::Bearer { token } => push(token),
        Auth::ApiKey { name, value, .. } => {
            if !name.as_ref().is_empty() {
                credential_names.push(name.as_ref().to_owned());
            }
            push(value);
        }
        Auth::Cookie { cookies } => push(cookies),
        Auth::Jwt { secret, .. } => push(secret),
        Auth::OAuth2 {
            access_token,
            client_secret,
            username,
            password,
            ..
        } => {
            push(access_token);
            push(client_secret);
            push(username);
            push(password);
        }
        Auth::Digest { user, pass } => {
            push(user);
            push(pass);
        }
        Auth::Ntlm { user, pass, .. } => {
            push(user);
            push(pass);
        }
        Auth::AwsV4 {
            access_key_id,
            secret_access_key,
            session_token,
            ..
        } => {
            push(access_key_id);
            push(secret_access_key);
            push(session_token);
        }
        Auth::OAuth1 {
            consumer_key,
            consumer_secret,
            access_token,
            access_token_secret,
            verifier,
            private_key,
            ..
        } => {
            push(consumer_key);
            push(consumer_secret);
            push(access_token);
            push(access_token_secret);
            push(verifier);
            push(private_key);
        }
    }
    (secrets, credential_names)
}

