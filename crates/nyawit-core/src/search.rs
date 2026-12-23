//! Global full-text search and replace across every collection's
//! requests: name, URL, params, headers, body, scripts, docs,
//! description, tags, assertions and saved examples are searched;
//! replace rewrites the editable fields (saved examples are historical
//! snapshots and auth credentials are never rewritten by a bulk
//! replace, so both are search-only).

use crate::domain::collection::SavedRequest;

/// How a search matches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
}

/// One field of one request that contains the query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub request_id: String,
    pub collection_id: String,
    pub request_name: String,
    /// The field label shown in the results ("URL", "Headers", …).
    pub field: &'static str,
    /// The text around the first match, one line.
    pub snippet: String,
    /// Matches in this field.
    pub occurrences: usize,
}

/// What a replace did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplaceReport {
    pub requests_changed: usize,
    pub replacements: usize,
    /// Ids of the changed requests, for persisting exactly those.
    pub changed_ids: Vec<String>,
}

/// Every field of every request containing `query`, in request order.
/// An empty query matches nothing.
pub fn search_requests(
    requests: &[SavedRequest],
    query: &str,
    options: SearchOptions,
) -> Vec<SearchHit> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for request in requests {
        for (field, text) in searchable_fields(request) {
            let occurrences = count_matches(&text, query, options);
            if occurrences > 0 {
                hits.push(SearchHit {
                    request_id: request.id.clone(),
                    collection_id: request.collection_id.clone(),
                    request_name: request.name.clone(),
                    field,
                    snippet: snippet(&text, query, options),
                    occurrences,
                });
            }
        }
    }
    hits
}

/// Replaces every match in the editable fields of `requests`.
pub fn replace_in_requests(
    requests: &mut [SavedRequest],
    query: &str,
    replacement: &str,
    options: SearchOptions,
) -> ReplaceReport {
    let mut report = ReplaceReport::default();
    if query.is_empty() {
        return report;
    }
    for request in requests {
        let mut changed = 0;
        for text in editable_fields(request) {
            let (next, count) = replace_all(text, query, replacement, options);
            if count > 0 {
                *text = next;
                changed += count;
            }
        }
        if changed > 0 {
            report.requests_changed += 1;
            report.replacements += changed;
            report.changed_ids.push(request.id.clone());
        }
    }
    report
}

/// The (label, text) pairs a search reads, rows joined so one hit
/// covers a whole table.
fn searchable_fields(request: &SavedRequest) -> Vec<(&'static str, String)> {
    let rows = |rows: &[crate::domain::request::KeyValue]| {
        rows.iter()
            .map(|row| format!("{}: {}", row.key, row.value))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut fields = vec![
        ("Name", request.name.clone()),
        ("URL", request.url.clone()),
        ("Params", rows(&request.params)),
        ("Headers", rows(&request.headers)),
        ("Body", request.body.clone()),
        ("GraphQL variables", request.graphql_variables.clone()),
        (
            "Form fields",
            request
                .form_data_fields
                .iter()
                .map(|f| format!("{}: {}", f.key, f.value))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        ("Pre-request script", request.pre_request_script.clone()),
        ("Test script", request.test_script.clone()),
        ("Docs", request.docs.clone()),
        ("Description", request.description.clone()),
        ("Tags", request.tags.join(", ")),
        (
            "Assertions",
            request
                .assertions
                .iter()
                .map(|a| format!("{} {} {}", a.expression, a.operator, a.value))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        (
            "Saved examples",
            request
                .examples
                .iter()
                .map(|e| {
                    format!(
                        "{} {} {} {}",
                        e.name, e.description, e.request.url, e.response.body
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    ];
    fields.retain(|(_, text)| !text.is_empty());
    fields
}

/// The fields a replace may rewrite, as mutable references.
fn editable_fields(request: &mut SavedRequest) -> Vec<&mut String> {
    let mut fields: Vec<&mut String> = vec![
        &mut request.name,
        &mut request.url,
        &mut request.body,
        &mut request.graphql_variables,
        &mut request.pre_request_script,
        &mut request.test_script,
        &mut request.docs,
        &mut request.description,
    ];
    for row in request
        .params
        .iter_mut()
        .chain(request.headers.iter_mut())
        .chain(request.cookies.iter_mut())
    {
        fields.push(&mut row.key);
        fields.push(&mut row.value);
    }
    for field in &mut request.form_data_fields {
        fields.push(&mut field.key);
        fields.push(&mut field.value);
    }
    for tag in &mut request.tags {
        fields.push(tag);
    }
    for assertion in &mut request.assertions {
        fields.push(&mut assertion.expression);
        fields.push(&mut assertion.value);
    }
    fields
}

/// Byte ranges of every non-overlapping match. Case-insensitive
/// matching compares char by char, so a fold that changes byte length
/// (ß, İ) can't shift the ranges.
fn match_ranges(text: &str, query: &str, options: SearchOptions) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    if options.case_sensitive {
        return text
            .match_indices(query)
            .map(|(start, matched)| (start, start + matched.len()))
            .collect();
    }
    let query_chars: Vec<char> = query.chars().collect();
    let text_chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i + query_chars.len() <= text_chars.len() {
        let matches = query_chars.iter().enumerate().all(|(offset, wanted)| {
            text_chars[i + offset]
                .1
                .to_lowercase()
                .eq(wanted.to_lowercase())
        });
        if matches {
            let start = text_chars[i].0;
            let end = text_chars
                .get(i + query_chars.len())
                .map_or(text.len(), |(index, _)| *index);
            ranges.push((start, end));
            i += query_chars.len();
        } else {
            i += 1;
        }
    }
    ranges
}

fn count_matches(text: &str, query: &str, options: SearchOptions) -> usize {
    match_ranges(text, query, options).len()
}

fn replace_all(
    text: &str,
    query: &str,
    replacement: &str,
    options: SearchOptions,
) -> (String, usize) {
    let ranges = match_ranges(text, query, options);
    if ranges.is_empty() {
        return (text.to_owned(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end) in &ranges {
        out.push_str(&text[cursor..*start]);
        out.push_str(replacement);
        cursor = *end;
    }
    out.push_str(&text[cursor..]);
    (out, ranges.len())
}

/// The line holding the first match, cut around it when long.
fn snippet(text: &str, query: &str, options: SearchOptions) -> String {
    let Some((start, _)) = match_ranges(text, query, options).first().copied() else {
        return String::new();
    };
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let line = &text[line_start..line_end];
    const MAX: usize = 120;
    if line.chars().count() <= MAX {
        return line.trim().to_owned();
    }
    let match_at = text[line_start..start].chars().count();
    let from = match_at.saturating_sub(40);
    let cut: String = line.chars().skip(from).take(MAX).collect();
    format!("{}{}{}", if from > 0 { "…" } else { "" }, cut.trim(), "…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::request::KeyValue;

    fn request(name: &str, url: &str) -> SavedRequest {
        let mut request = SavedRequest::new_in("col-1".into(), name.into());
        request.url = url.into();
        request
    }

    #[test]
    fn search_covers_every_field_across_requests() {
        let mut a = request("List users", "https://api.example.com/users");
        a.headers = vec![KeyValue {
            id: "1".into(),
            key: "X-Tenant".into(),
            value: "example".into(),
            enabled: true,
        }];
        a.docs = "See example.com docs".into();
        let b = request("Health", "https://status.example.com/");
        let hits = search_requests(&[a, b], "EXAMPLE", SearchOptions::default());
        let fields: Vec<&str> = hits.iter().map(|h| h.field).collect();
        assert_eq!(fields, ["URL", "Headers", "Docs", "URL"]);
        assert!(hits[0].snippet.contains("api.example.com"));
    }

    #[test]
    fn replace_rewrites_editable_fields_and_reports_counts() {
        let mut a = request("Old API", "https://old.example.com/old");
        a.body = "{\"host\":\"old.example.com\"}".into();
        let mut b = request("Other", "https://new.example.com/");
        let mut requests = vec![a, b.clone()];
        b.url = "https://old.example.com/".into();
        requests[1] = b;
        let report = replace_in_requests(
            &mut requests,
            "old.example.com",
            "api.nyawit.dev",
            SearchOptions::default(),
        );
        assert_eq!(report.requests_changed, 2);
        assert_eq!(report.replacements, 3);
        assert_eq!(requests[0].url, "https://api.nyawit.dev/old");
        assert!(requests[0].body.contains("api.nyawit.dev"));
    }

    #[test]
    fn case_sensitive_search_and_replace() {
        let mut requests = vec![request("Api api API", "https://x.test/")];
        let options = SearchOptions {
            case_sensitive: true,
        };
        let hits = search_requests(&requests, "api", options);
        assert_eq!(hits[0].occurrences, 1);
        let report = replace_in_requests(&mut requests, "api", "svc", options);
        assert_eq!(report.replacements, 1);
        assert_eq!(requests[0].name, "Api svc API");
    }
}
