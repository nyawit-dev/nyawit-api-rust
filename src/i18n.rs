//! Interface translations, compiled in from `locales/en.yml` and
//! `locales/id.yml`.
//!
//! This replaces the `rust-i18n` dependency with the small part of it the
//! app actually used: a global current locale, a fallback to English, and
//! `t!("some.key")` lookups with no interpolation (every call site passes
//! exactly one key). The locale files keep their existing flat
//! `key: "value"` shape, so translators see no change. A key missing from
//! the current locale falls back to English; a key missing everywhere
//! renders as the key itself, matching `rust-i18n`'s behaviour so a typo
//! is visible in the UI instead of blank.
//!
//! Coverage is deliberately partial: only the surfaces that call `t!` are
//! localized. Everything else still shows hardcoded English strings.

use std::borrow::Cow;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

const ENGLISH: &str = include_str!("../locales/en.yml");
const INDONESIAN: &str = include_str!("../locales/id.yml");

/// `true` while the interface language is Indonesian; English otherwise.
/// Only two locales ship, so a flag is the whole state.
static INDONESIAN_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Sets the interface language. Anything that is not Indonesian (after
/// dropping a region suffix such as `-ID`) is English, the fallback.
pub(crate) fn set_locale(locale: &str) {
    let language = locale
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    INDONESIAN_ACTIVE.store(language == "id", Ordering::Relaxed);
}

/// The current interface language: `"id"` or `"en"`.
pub(crate) fn locale() -> &'static str {
    if INDONESIAN_ACTIVE.load(Ordering::Relaxed) {
        "id"
    } else {
        "en"
    }
}

/// Translates `key` in the current locale, falling back to English and
/// then to the key itself.
pub(crate) fn translate<'a>(key: &'a str) -> Cow<'a, str> {
    translate_in(locale(), key)
}

pub(crate) fn translate_in<'a>(locale: &str, key: &'a str) -> Cow<'a, str> {
    if locale == "id"
        && let Some(value) = lookup(indonesian_table(), key)
    {
        return Cow::Borrowed(value);
    }
    match lookup(english_table(), key) {
        Some(value) => Cow::Borrowed(value),
        None => Cow::Borrowed(key),
    }
}

/// Translates `key` and substitutes `%{name}` placeholders, the one
/// interpolation form the locale files use.
pub(crate) fn translate_args<'a>(
    key: &'a str,
    args: &[(&str, &dyn std::fmt::Display)],
) -> Cow<'a, str> {
    translate_args_in(locale(), key, args)
}

fn translate_args_in<'a>(
    locale: &str,
    key: &'a str,
    args: &[(&str, &dyn std::fmt::Display)],
) -> Cow<'a, str> {
    let template = translate_in(locale, key);
    if !template.contains("%{") {
        return template;
    }
    let mut out = String::with_capacity(template.len());
    let mut rest: &str = &template;
    while let Some(start) = rest.find("%{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let name = &after[..end];
        match args.iter().find(|(candidate, _)| *candidate == name) {
            Some((_, value)) => out.push_str(&value.to_string()),
            // An unfilled placeholder stays visible, like a missing key.
            None => {
                out.push_str("%{");
                out.push_str(name);
                out.push('}');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// `t!("settings.heading")` — the translation of a key in the current
/// locale. The key may be a literal or any `&str` expression; named
/// arguments fill `%{name}` placeholders:
/// `t!("dialog.bru_folder_of", index = 1, count = 3)`.
macro_rules! t {
    ($key:expr) => {
        $crate::i18n::translate($key)
    };
    ($key:expr, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::translate_args(
            $key,
            &[$( (stringify!($name), &$value as &dyn std::fmt::Display) ),+],
        )
    };
}
pub(crate) use t;

type Table = Vec<(&'static str, String)>;

fn english_table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| parse_table(ENGLISH))
}

fn indonesian_table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| parse_table(INDONESIAN))
}

fn lookup<'a>(table: &'a Table, key: &str) -> Option<&'a str> {
    table
        .binary_search_by(|(candidate, _)| (*candidate).cmp(key))
        .ok()
        .map(|index| table[index].1.as_str())
}

/// Parses the flat locale format: one `key: "value"` (or unquoted value)
/// per line, `_version` and comments skipped. The result is sorted by key
/// for binary search; a duplicated key keeps its last value.
fn parse_table(text: &'static str) -> Table {
    let mut table: Table = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') || line.starts_with(char::is_whitespace) {
            continue;
        }
        // Literal keys are quoted and may contain `: ` themselves; the
        // separator is the first `: ` outside quotes.
        let split = {
            let bytes = line.as_bytes();
            let mut quoted = false;
            let mut escaped = false;
            let mut found = None;
            for (index, byte) in bytes.iter().enumerate() {
                if escaped {
                    escaped = false;
                } else if quoted && *byte == b'\\' {
                    escaped = true;
                } else if *byte == b'"' {
                    quoted = !quoted;
                } else if !quoted && *byte == b':' {
                    found = Some(index);
                    break;
                }
            }
            found
        };
        let Some(split) = split else {
            continue;
        };
        let (key, value) = (&line[..split], &line[split + 1..]);
        let key_owned;
        let key = if key.trim().starts_with('"') {
            key_owned = parse_value(key.trim());
            // Leaked once per distinct key at first parse; the locale
            // files are compiled in and bounded.
            Box::leak(key_owned.into_boxed_str()) as &str
        } else {
            key.trim()
        };
        if key.is_empty() || key == "_version" {
            continue;
        }
        let value = parse_value(value.trim());
        match table.binary_search_by(|(candidate, _)| (*candidate).cmp(key)) {
            Ok(index) => table[index].1 = value,
            Err(index) => table.insert(index, (key, value)),
        }
    }
    table
}

/// A YAML double-quoted scalar (with the usual escapes), a single-quoted
/// scalar (`''` is one quote), or a plain scalar as written.
fn parse_value(value: &str) -> String {
    if let Some(quoted) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        let mut out = String::with_capacity(quoted.len());
        let mut chars = quoted.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('0') => out.push('\0'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        }
        out
    } else if let Some(quoted) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        quoted.replace("''", "'")
    } else {
        value.to_owned()
    }
}

/// The localized rendering of an English UI literal: the English text is
/// itself a locale key (see `locales/id.yml`), so a missing translation
/// renders as the English. Results are leaked once per (locale, key) so
/// callers keep the `&'static str` shape their widget helpers take; the
/// set of keys is bounded by the source.
pub fn tr(english: &'static str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: OnceLock<Mutex<HashMap<(&'static str, &'static str), &'static str>>> =
        OnceLock::new();
    let locale = locale();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().expect("i18n cache");
    if let Some(hit) = cache.get(&(locale, english)) {
        return hit;
    }
    let translated: &'static str = Box::leak(translate(english).into_owned().into_boxed_str());
    cache.insert((locale, english), translated);
    translated
}

/// [`tr`] for an owned label: translates when the text is a known
/// English UI literal, otherwise returns it unchanged (dynamic names,
/// already-localized strings).
pub fn tr_owned(text: &str) -> String {
    translate(text).into_owned()
}

/// [`tr`] for a message with `{name}` placeholders, filled from `args`.
/// Placeholder names and order are part of the locale entry, so a
/// translation may reorder them.
pub fn tr_format(english: &'static str, args: &[(&str, String)]) -> String {
    let mut out = tr(english).to_owned();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_keys_translate_in_both_locales() {
        // The exact wording lives in the locale catalogs; here the
        // contract is that each locale resolves its own entry and
        // the two do not collapse into one another.
        for (key, english) in [("settings.heading", "Settings"), ("request.send", "Send")] {
            assert_eq!(translate_in("en", key), english);
            let indonesian = translate_in("id", key);
            assert_eq!(
                indonesian,
                lookup(indonesian_table(), key).expect("Indonesian entry"),
                "{key} resolves from the Indonesian catalog"
            );
            assert_ne!(indonesian, english, "{key} is actually translated");
        }
    }

    #[test]
    fn a_missing_key_renders_as_itself() {
        assert_eq!(
            translate_in("id", "no.such.key"),
            "no.such.key",
            "a typo stays visible instead of blank, as rust-i18n rendered it"
        );
        assert_eq!(translate_in("en", "no.such.key"), "no.such.key");
    }

    #[test]
    fn both_tables_cover_the_same_keys() {
        let english: Vec<&str> = english_table().iter().map(|(key, _)| *key).collect();
        let indonesian: Vec<&str> = indonesian_table().iter().map(|(key, _)| *key).collect();
        assert!(!english.is_empty());
        assert_eq!(english, indonesian);
        for (_, value) in english_table().iter().chain(indonesian_table()) {
            assert!(!value.is_empty(), "no translation is blank");
        }
    }

    #[test]
    fn every_literal_key_used_in_the_source_exists() {
        // `t!("...")` call sites are the contract: a renamed or mistyped
        // key would silently render as itself in the UI.
        fn collect(dir: &std::path::Path, keys: &mut Vec<String>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, keys);
                } else if path.extension().is_some_and(|ext| ext == "rs")
                    && let Ok(text) = std::fs::read_to_string(&path)
                {
                    for (index, _) in text.match_indices("t!(\"") {
                        // `format!("...")` and friends also contain `t!("`;
                        // only a bare `t!` (not preceded by an identifier
                        // character) is a translation lookup, and a match
                        // on a comment line is a doc example, not a call.
                        let line_start = text[..index].rfind('\n').map_or(0, |at| at + 1);
                        if text[line_start..index].trim_start().starts_with("//") {
                            continue;
                        }
                        let before = text[..index].chars().next_back();
                        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                            continue;
                        }
                        let rest = &text[index + 4..];
                        if let Some(end) = rest.find('"') {
                            keys.push(rest[..end].to_owned());
                        }
                    }
                }
            }
        }
        let mut keys = Vec::new();
        collect(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut keys,
        );
        assert!(keys.len() > 100, "the scan found the call sites");
        for key in &keys {
            assert!(
                lookup(english_table(), key).is_some(),
                "t!({key:?}) has no English translation"
            );
            assert!(
                lookup(indonesian_table(), key).is_some(),
                "t!({key:?}) has no Indonesian translation"
            );
        }
    }

    #[test]
    fn placeholders_are_filled_by_name() {
        let index = 2;
        let count = 5;
        assert_eq!(
            translate_args_in(
                "en",
                "dialog.bru_folder_of",
                &[("index", &index), ("count", &count)]
            ),
            "Folder 2 of 5"
        );
        let indonesian =
            translate_args_in("id", "dialog.bru_folder_of", &[("index", &index)]);
        assert!(
            indonesian.starts_with("Folder 2 ") && indonesian.ends_with("%{count}"),
            "an unfilled placeholder stays visible: {indonesian}"
        );
    }

    #[test]
    fn quoted_values_unescape() {
        assert_eq!(parse_value(r#""a \"b\" c\nd""#), "a \"b\" c\nd");
        assert_eq!(parse_value("'it''s'"), "it's");
        assert_eq!(parse_value("plain"), "plain");
    }

    #[test]
    fn literal_messages_localize_and_keep_placeholders() {
        set_locale("en");
        assert_eq!(tr("New Request"), "New Request");
        assert_eq!(
            tr_format(
                "Move \"{name}\" into the \"{workspace}\" workspace?",
                &[("name", "A".into()), ("workspace", "B".into())]
            ),
            "Move \"A\" into the \"B\" workspace?"
        );
        set_locale("id");
        assert_eq!(
            tr("New Request"),
            lookup(indonesian_table(), "New Request").expect("Indonesian entry")
        );
        assert_ne!(tr("New Request"), "New Request");
        set_locale("en");
    }

    #[test]
    fn locale_files_have_the_same_keys_and_placeholders() {
        fn entries(text: &str) -> std::collections::BTreeMap<String, String> {
            fn unquote(raw: &str) -> String {
                let raw = raw.trim();
                if raw.starts_with('"') {
                    serde_json::from_str(raw).unwrap_or_else(|_| raw.to_owned())
                } else {
                    raw.to_owned()
                }
            }
            text.lines()
                .filter_map(|line| {
                    // The separator is the first `: ` outside a quoted
                    // key; literal keys may themselves contain `: `.
                    let bytes = line.as_bytes();
                    let mut quoted = false;
                    let mut escaped = false;
                    let mut split = None;
                    for (index, byte) in bytes.iter().enumerate() {
                        if escaped {
                            escaped = false;
                        } else if quoted && *byte == b'\\' {
                            escaped = true;
                        } else if *byte == b'"' {
                            quoted = !quoted;
                        } else if !quoted && *byte == b':' && bytes.get(index + 1) == Some(&b' ') {
                            split = Some(index);
                            break;
                        }
                    }
                    let split = split?;
                    Some((unquote(&line[..split]), unquote(&line[split + 2..])))
                })
                .collect()
        }
        let en = entries(include_str!("../locales/en.yml"));
        let id = entries(include_str!("../locales/id.yml"));
        assert_eq!(
            en.keys().collect::<Vec<_>>(),
            id.keys().collect::<Vec<_>>(),
            "every locale key exists in both files"
        );
        for (key, value) in &en {
            let placeholders = |s: &str| {
                let mut found: Vec<String> = Vec::new();
                let mut rest = s;
                while let Some(start) = rest.find('{') {
                    let name_start = start + 1;
                    let Some(end) = rest[name_start..].find('}') else {
                        break;
                    };
                    let name = &rest[name_start..name_start + end];
                    if !name.is_empty()
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        found.push(name.to_owned());
                    }
                    rest = &rest[name_start + end + 1..];
                }
                found.sort();
                found
            };
            assert_eq!(
                placeholders(value),
                placeholders(&id[key]),
                "placeholder parity for {key}"
            );
        }
    }
}
