//! Request productivity: visual chaining, favorites/pinned/tag filtering
//! and bulk editing of saved requests.
//!
//! These are local, app-level conveniences. They deliberately do not add
//! fields to Bruno/OpenCollection request files: favorites, pins and a
//! chain live in the app session, while a bulk edit only changes fields a
//! request already has (tags, headers, URL, method).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::domain::collection::SavedRequest;
use crate::domain::request::{HttpMethod, KeyValue};
use crate::domain::tags::normalize_tags;

/// Stable local identity of one saved request across collections.
pub fn request_key(collection_id: &str, request_id: &str) -> String {
    format!("{collection_id}\u{1f}{request_id}")
}

/// One visual chain step: send a saved request, then optionally extract a
/// value from its response into a variable the next steps can reference as
/// `{{name}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainStep {
    /// [`request_key`] of the saved request.
    pub key: String,
    /// Display name captured when the step was added (the live request
    /// name wins in the UI when the request still exists).
    pub name: String,
    /// Variable to set from the response; empty extracts nothing.
    #[serde(default)]
    pub extract_var: String,
    /// Where the value comes from: a JSON path (`$.data.token`,
    /// `$.items[0].id`), `header:X-Request-Id`, or `$status`.
    #[serde(default)]
    pub extract_path: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

impl ChainStep {
    pub fn new(key: String, name: String) -> Self {
        Self {
            key,
            name,
            extract_var: String::new(),
            extract_path: String::new(),
            enabled: true,
        }
    }
}

/// Why a chain cannot run yet, in display order. An empty result means
/// every enabled step names an existing request and every extraction is
/// well formed.
pub fn validate_chain(steps: &[ChainStep], available: &HashSet<String>) -> Vec<String> {
    let mut errors = Vec::new();
    let enabled: Vec<&ChainStep> = steps.iter().filter(|s| s.enabled).collect();
    if enabled.is_empty() {
        errors.push("Chain kosong: tambahkan minimal satu request.".to_owned());
        return errors;
    }
    let mut vars: HashSet<&str> = HashSet::new();
    for (index, step) in enabled.iter().enumerate() {
        let label = format!("Langkah {}", index + 1);
        if !available.contains(&step.key) {
            errors.push(format!("{label} ({}) tidak ditemukan lagi.", step.name));
        }
        let var = step.extract_var.trim();
        if var.is_empty() {
            continue;
        }
        if !is_variable_name(var) {
            errors.push(format!(
                "{label}: nama variabel {var:?} tidak valid (huruf, angka, _ atau -, tidak diawali angka)."
            ));
        } else if !vars.insert(var) {
            errors.push(format!(
                "{label}: variabel {var:?} diekstrak lebih dari sekali."
            ));
        }
        if step.extract_path.trim().is_empty() {
            errors.push(format!(
                "{label}: isi path ekstraksi untuk variabel {var:?}."
            ));
        }
    }
    errors
}

fn is_variable_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The value `path` names in one response, as text. JSON scalars keep
/// their natural spelling; objects/arrays are compact JSON. `None` when
/// the path is absent or the body is not JSON for a JSON path.
pub fn extract_value(
    body: &str,
    headers: &[(String, String)],
    status: u16,
    path: &str,
) -> Option<String> {
    let path = path.trim();
    if path == "$status" {
        return Some(status.to_string());
    }
    if let Some(name) = path.strip_prefix("header:") {
        let name = name.trim();
        return headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone());
    }
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let mut current = &value;
    for segment in json_path_segments(path)? {
        current = match segment {
            Segment::Key(key) => current.get(key)?,
            Segment::Index(index) => current.get(index)?,
        };
    }
    Some(match current {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Null => return None,
        other => other.to_string(),
    })
}

enum Segment<'a> {
    Key(&'a str),
    Index(usize),
}

/// `$.a.b[0].c`, `a.b`, `$[0]` — the small JSON-path dialect the chain
/// editor documents. Anything else is `None`, never a panic.
fn json_path_segments(path: &str) -> Option<Vec<Segment<'_>>> {
    let mut rest = path.strip_prefix('$').unwrap_or(path);
    rest = rest.strip_prefix('.').unwrap_or(rest);
    let mut segments = Vec::new();
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('[') {
            let close = after.find(']')?;
            let index: usize = after[..close].trim().parse().ok()?;
            segments.push(Segment::Index(index));
            rest = &after[close + 1..];
            rest = rest.strip_prefix('.').unwrap_or(rest);
        } else {
            let end = rest.find(['.', '[']).unwrap_or(rest.len());
            let key = &rest[..end];
            if key.is_empty() {
                return None;
            }
            segments.push(Segment::Key(key));
            rest = &rest[end..];
            rest = rest.strip_prefix('.').unwrap_or(rest);
        }
    }
    Some(segments)
}

/// One bulk edit applied to every selected request. Empty fields change
/// nothing, so the same form covers tag-only, header-only and URL-only
/// passes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BulkEdit {
    pub add_tags: Vec<String>,
    pub remove_tags: Vec<String>,
    /// Header to upsert (case-insensitive) when non-empty.
    pub header_name: String,
    pub header_value: String,
    /// Header to remove (case-insensitive) when non-empty.
    pub remove_header: String,
    /// Literal URL replacement, when `url_from` is non-empty.
    pub url_from: String,
    pub url_to: String,
    pub method: Option<HttpMethod>,
}

impl BulkEdit {
    pub fn is_empty(&self) -> bool {
        normalize_tags(self.add_tags.iter().map(String::as_str)).is_empty()
            && normalize_tags(self.remove_tags.iter().map(String::as_str)).is_empty()
            && self.header_name.trim().is_empty()
            && self.remove_header.trim().is_empty()
            && self.url_from.is_empty()
            && self.method.is_none()
    }
}

/// Applies `edit` to each request, returning how many actually changed.
/// Applying the same edit twice changes nothing the second time.
pub fn apply_bulk_edit<'a>(
    requests: impl IntoIterator<Item = &'a mut SavedRequest>,
    edit: &BulkEdit,
) -> usize {
    let add = normalize_tags(edit.add_tags.iter().map(String::as_str));
    let remove = normalize_tags(edit.remove_tags.iter().map(String::as_str));
    let mut changed = 0;
    for request in requests {
        let before = (
            request.tags.clone(),
            request
                .headers
                .iter()
                .map(|h| (h.key.clone(), h.value.clone(), h.enabled))
                .collect::<Vec<_>>(),
            request.url.clone(),
            request.method.clone(),
        );
        let mut tags: Vec<String> = request
            .tags
            .iter()
            .filter(|tag| !remove.contains(tag))
            .cloned()
            .collect();
        for tag in &add {
            if !tags.contains(tag) {
                tags.push(tag.clone());
            }
        }
        request.tags = normalize_tags(tags.iter().map(String::as_str));

        let remove_header = edit.remove_header.trim();
        if !remove_header.is_empty() {
            request
                .headers
                .retain(|h| !h.key.eq_ignore_ascii_case(remove_header));
        }
        let header_name = edit.header_name.trim();
        if !header_name.is_empty() {
            if let Some(row) = request
                .headers
                .iter_mut()
                .find(|h| h.key.eq_ignore_ascii_case(header_name))
            {
                row.value.clone_from(&edit.header_value);
                row.enabled = true;
            } else {
                request.headers.push(KeyValue {
                    id: uuid::Uuid::new_v4().to_string(),
                    key: header_name.to_owned(),
                    value: edit.header_value.clone(),
                    enabled: true,
                });
            }
        }
        if !edit.url_from.is_empty() {
            request.url = request.url.replace(&edit.url_from, &edit.url_to);
        }
        if let Some(method) = &edit.method {
            request.method = method.clone();
        }
        let after = (
            request.tags.clone(),
            request
                .headers
                .iter()
                .map(|h| (h.key.clone(), h.value.clone(), h.enabled))
                .collect::<Vec<_>>(),
            request.url.clone(),
            request.method.clone(),
        );
        if after != before {
            changed += 1;
        }
    }
    changed
}

/// The productivity list filter: free text over name/tags/URL, one tag,
/// and the favorite/pinned switches. All present criteria must pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestFilter {
    pub query: String,
    pub tag: String,
    pub only_favorites: bool,
    pub only_pinned: bool,
}

pub fn matches_filter(
    request: &SavedRequest,
    key: &str,
    favorites: &HashSet<String>,
    pinned: &HashSet<String>,
    filter: &RequestFilter,
) -> bool {
    if filter.only_favorites && !favorites.contains(key) {
        return false;
    }
    if filter.only_pinned && !pinned.contains(key) {
        return false;
    }
    let tag = filter.tag.trim().to_ascii_lowercase();
    if !tag.is_empty()
        && !request
            .tags
            .iter()
            .any(|t| t.to_ascii_lowercase().contains(&tag))
    {
        return false;
    }
    let query = filter.query.trim().to_ascii_lowercase();
    query.is_empty()
        || request.name.to_ascii_lowercase().contains(&query)
        || request.url.to_ascii_lowercase().contains(&query)
        || request
            .tags
            .iter()
            .any(|t| t.to_ascii_lowercase().contains(&query))
}

/// List order: pinned first, then favorites, then name — so the requests
/// the user marked stay at the top of the filtered list.
pub fn mark_rank(key: &str, favorites: &HashSet<String>, pinned: &HashSet<String>) -> u8 {
    match (pinned.contains(key), favorites.contains(key)) {
        (true, true) => 0,
        (true, false) => 1,
        (false, true) => 2,
        (false, false) => 3,
    }
}

/// Every tag in use, sorted, for the filter chips.
pub fn all_tags<'a>(requests: impl IntoIterator<Item = &'a SavedRequest>) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for request in requests {
        for tag in &request.tags {
            if !tags.contains(tag) {
                tags.push(tag.clone());
            }
        }
    }
    tags.sort_by_key(|t| t.to_ascii_lowercase());
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(name: &str) -> SavedRequest {
        let mut request = SavedRequest::new_in("c1".into(), name.into());
        request.url = "https://old.example.com/items".into();
        request.tags = vec!["smoke".into()];
        request.headers = vec![KeyValue {
            id: "h1".into(),
            key: "X-Old".into(),
            value: "1".into(),
            enabled: true,
        }];
        request
    }

    #[test]
    fn extraction_reads_json_header_and_status() {
        let body = r#"{"data":{"token":"abc","items":[{"id":7}]},"ok":true}"#;
        let headers = vec![("X-Request-Id".into(), "req-9".into())];
        assert_eq!(
            extract_value(body, &headers, 201, "$.data.token").as_deref(),
            Some("abc")
        );
        assert_eq!(
            extract_value(body, &headers, 201, "data.items[0].id").as_deref(),
            Some("7")
        );
        assert_eq!(
            extract_value(body, &headers, 201, "header:x-request-id").as_deref(),
            Some("req-9")
        );
        assert_eq!(
            extract_value(body, &headers, 201, "$status").as_deref(),
            Some("201")
        );
        assert_eq!(extract_value(body, &headers, 201, "$.missing"), None);
        assert_eq!(extract_value("not json", &headers, 200, "$.a"), None);
        assert_eq!(extract_value(body, &headers, 200, "$..a"), None);
    }

    #[test]
    fn chain_validation_names_every_problem() {
        let available = HashSet::from([request_key("c1", "r1")]);
        let mut bad = ChainStep::new(request_key("c1", "gone"), "Gone".into());
        bad.extract_var = "1token".into();
        let mut dup_a = ChainStep::new(request_key("c1", "r1"), "A".into());
        dup_a.extract_var = "token".into();
        dup_a.extract_path = "$.token".into();
        let mut dup_b = dup_a.clone();
        dup_b.extract_path = String::new();
        let errors = validate_chain(&[bad, dup_a, dup_b], &available);
        assert_eq!(errors.len(), 5, "{errors:?}");
        assert!(validate_chain(&[], &available).len() == 1);
    }

    #[test]
    fn bulk_edit_is_idempotent_and_counts_changes() {
        let mut a = request("A");
        let mut b = request("B");
        b.url = "https://other.example.com".into();
        let edit = BulkEdit {
            add_tags: vec![" regression ".into(), "smoke".into()],
            remove_tags: vec![],
            header_name: "x-old".into(),
            header_value: "2".into(),
            remove_header: String::new(),
            url_from: "old.example.com".into(),
            url_to: "new.example.com".into(),
            method: Some(HttpMethod::Post),
        };
        assert_eq!(apply_bulk_edit([&mut a, &mut b], &edit), 2);
        assert_eq!(a.tags, vec!["smoke", "regression"]);
        assert_eq!(a.headers.len(), 1);
        assert_eq!(a.headers[0].value, "2");
        assert_eq!(a.url, "https://new.example.com/items");
        assert_eq!(apply_bulk_edit([&mut a, &mut b], &edit), 0);
    }

    #[test]
    fn filter_and_rank_put_pinned_favorites_first() {
        let mut a = request("Login");
        a.tags.push("auth".into());
        let key = request_key("c1", &a.id);
        let favorites = HashSet::from([key.clone()]);
        let pinned = HashSet::from([key.clone()]);
        let filter = RequestFilter {
            query: "log".into(),
            tag: "AUT".into(),
            only_favorites: true,
            only_pinned: true,
        };
        assert!(matches_filter(&a, &key, &favorites, &pinned, &filter));
        assert_eq!(mark_rank(&key, &favorites, &pinned), 0);
        assert_eq!(all_tags([&a]), vec!["auth", "smoke"]);
    }
}
