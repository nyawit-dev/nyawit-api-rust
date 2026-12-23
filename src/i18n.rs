//! Literal-message localization for surfaces whose labels are plain
//! `&str`s (menu items, tab labels, auth field names, command labels).
//!
//! The English text is the rust-i18n key; `locales/id.yml` carries the
//! Indonesian rendering under that exact key and `locales/en.yml`
//! repeats it, so a missing translation is visible in the parity test
//! instead of silently falling back. Results are leaked once per
//! (locale, key) so callers keep the `&'static str` shape their widget
//! helpers already take; the set of keys is bounded by the source.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The localized rendering of an English UI literal.
pub fn tr(english: &'static str) -> &'static str {
    static CACHE: OnceLock<Mutex<HashMap<(String, &'static str), &'static str>>> =
        OnceLock::new();
    let locale = rust_i18n::locale().to_string();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().expect("i18n cache");
    if let Some(hit) = cache.get(&(locale.clone(), english)) {
        return hit;
    }
    let translated: &'static str =
        Box::leak(rust_i18n::t!(english).to_string().into_boxed_str());
    cache.insert((locale, english), translated);
    translated
}

/// [`tr`] for an owned label: translates when the text is a known
/// English UI literal, otherwise returns it unchanged (dynamic names,
/// already-localized strings).
pub fn tr_owned(text: &str) -> String {
    rust_i18n::t!(text).to_string()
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
    fn literal_messages_localize_and_keep_placeholders() {
        rust_i18n::set_locale("en");
        assert_eq!(tr("New Request"), "New Request");
        assert_eq!(
            tr_format(
                "Move \"{name}\" into the \"{workspace}\" workspace?",
                &[("name", "A".into()), ("workspace", "B".into())]
            ),
            "Move \"A\" into the \"B\" workspace?"
        );
        rust_i18n::set_locale("id");
        assert_eq!(tr("New Request"), "Request baru");
        rust_i18n::set_locale("en");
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
                        } else if !quoted
                            && *byte == b':'
                            && bytes.get(index + 1) == Some(&b' ')
                        {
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
                        && name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_')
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
