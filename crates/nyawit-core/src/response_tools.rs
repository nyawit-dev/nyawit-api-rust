//! Pure helpers behind the response pane's advanced views: a line diff
//! against another response, a JSONPath query/filter over a JSON body, and
//! an array-of-objects table. Nothing here performs I/O; the UI computes
//! these once when the inputs change, never per frame.

use serde_json::Value;

/// One line of a [`diff_lines`] result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffLine {
    /// Present on both sides.
    Same(String),
    /// Only in the older text (the example, history entry or previous run).
    Removed(String),
    /// Only in the current response.
    Added(String),
}

impl DiffLine {
    /// The line's text, without its `+`/`-` marker.
    pub fn text(&self) -> &str {
        match self {
            Self::Same(text) | Self::Removed(text) | Self::Added(text) => text,
        }
    }
}

/// Counts of a diff, for the summary line above it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStats {
    pub added: usize,
    pub removed: usize,
    pub same: usize,
}

impl DiffStats {
    /// Whether the two texts were identical line for line.
    pub fn is_identical(&self) -> bool {
        self.added == 0 && self.removed == 0
    }
}

/// The most lines one side of a diff may hold before the middle is reported
/// as one replaced block instead of an exact alignment. Keeps a multi-MB
/// body from turning the diff into a quadratic allocation.
pub const DIFF_LINE_LIMIT: usize = 4_000;

/// A line diff of `old` against `new`. When both sides parse as JSON they
/// are pretty-printed first, so key order and indentation noise do not show
/// up as changes; otherwise the raw lines are compared.
pub fn diff_texts(old: &str, new: &str) -> (Vec<DiffLine>, DiffStats) {
    let old = pretty_or_raw(old);
    let new = pretty_or_raw(new);
    diff_lines(&old, &new)
}

fn pretty_or_raw(text: &str) -> String {
    match serde_json::from_str::<Value>(text.trim()) {
        Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| text.to_owned()),
        Err(_) => text.to_owned(),
    }
}

/// A line diff of two texts (Myers' algorithm over the lines, with the
/// common prefix/suffix trimmed first). Past [`DIFF_LINE_LIMIT`] differing
/// lines the changed middle is emitted as one removed block followed by one
/// added block, which is still exact about *what* changed, just not aligned.
pub fn diff_lines(old: &str, new: &str) -> (Vec<DiffLine>, DiffStats) {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix
        && suffix < new.len() - prefix
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old_mid = &old[prefix..old.len() - suffix];
    let new_mid = &new[prefix..new.len() - suffix];

    let mut out: Vec<DiffLine> = old[..prefix]
        .iter()
        .map(|line| DiffLine::Same((*line).to_owned()))
        .collect();
    if old_mid.len() + new_mid.len() > DIFF_LINE_LIMIT {
        out.extend(
            old_mid
                .iter()
                .map(|line| DiffLine::Removed((*line).to_owned())),
        );
        out.extend(
            new_mid
                .iter()
                .map(|line| DiffLine::Added((*line).to_owned())),
        );
    } else {
        out.extend(myers(old_mid, new_mid));
    }
    out.extend(
        old[old.len() - suffix..]
            .iter()
            .map(|line| DiffLine::Same((*line).to_owned())),
    );

    let mut stats = DiffStats::default();
    for line in &out {
        match line {
            DiffLine::Same(_) => stats.same += 1,
            DiffLine::Removed(_) => stats.removed += 1,
            DiffLine::Added(_) => stats.added += 1,
        }
    }
    (out, stats)
}

/// Myers' greedy algorithm with the full trace kept, so the edit script can
/// be walked back. Inputs are bounded by [`DIFF_LINE_LIMIT`].
fn myers(old: &[&str], new: &[&str]) -> Vec<DiffLine> {
    // The caller bounds both sides by `DIFF_LINE_LIMIT`, and every index
    // below stays inside them, so these conversions cannot fail.
    let index = |value: isize| usize::try_from(value).expect("myers index in range");
    let n = isize::try_from(old.len()).expect("diff input bounded by DIFF_LINE_LIMIT");
    let m = isize::try_from(new.len()).expect("diff input bounded by DIFF_LINE_LIMIT");
    if n == 0 {
        return new
            .iter()
            .map(|line| DiffLine::Added((*line).to_owned()))
            .collect();
    }
    if m == 0 {
        return old
            .iter()
            .map(|line| DiffLine::Removed((*line).to_owned()))
            .collect();
    }
    let max = n + m;
    let offset = max;
    let width = index(2 * max + 1);
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut v = vec![0isize; width];
    let mut found = None;
    'outer: for d in 0..=max {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let idx = index(k + offset);
            let mut x = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while x < n && y < m && old[index(x)] == new[index(y)] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                found = Some(d);
                break 'outer;
            }
            k += 2;
        }
    }
    let total = found.unwrap_or(max);
    // Walk the trace back from (n, m) to (0, 0), collecting reversed lines.
    let mut reversed: Vec<DiffLine> = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (0..=total).rev() {
        let v = &trace[index(d)];
        let k = x - y;
        let idx = index(k + offset);
        let prev_k = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = v[index(prev_k + offset)];
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            reversed.push(DiffLine::Same(old[index(x - 1)].to_owned()));
            x -= 1;
            y -= 1;
        }
        if d == 0 {
            break;
        }
        if x == prev_x {
            reversed.push(DiffLine::Added(new[index(y - 1)].to_owned()));
            y -= 1;
        } else {
            reversed.push(DiffLine::Removed(old[index(x - 1)].to_owned()));
            x -= 1;
        }
    }
    reversed.reverse();
    reversed
}

// ── JSONPath ────────────────────────────────────────────────────────────────

/// One JSONPath hit: the concrete path (`$.items[2].name`) and the value.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryHit {
    pub path: String,
    pub value: Value,
}

/// The most hits one query returns, so `$..*` over a huge body stays a
/// bounded list. The caller can say the list was cut.
pub const QUERY_HIT_LIMIT: usize = 1_000;

#[derive(Debug, Clone, PartialEq)]
enum Segment {
    Child(String),
    Index(usize),
    Wildcard,
    /// `..name`: the named child at any depth, the root's own included.
    Recursive(String),
    /// `..*`: every descendant value.
    RecursiveWildcard,
    /// `[?(@.field op literal)]` or `[?(@.field)]` (existence).
    Filter(Filter),
}

#[derive(Debug, Clone, PartialEq)]
struct Filter {
    /// Path under `@`, e.g. `["price"]` for `@.price`; empty for `@` itself.
    field: Vec<String>,
    op: Option<(FilterOp, Value)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilterOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// `=~`: substring for strings, membership for arrays.
    Contains,
}

/// Runs a JSONPath `query` over `root`.
///
/// Supported: `$`, `.name`, `['name']`, `[0]`, `[*]` and `.*`, `..name`,
/// `..*`, and filters `[?(@.field op literal)]` with `==`, `!=`, `<`, `<=`,
/// `>`, `>=`, `=~` (contains) against a JSON literal, plus the existence
/// form `[?(@.field)]`. A bare query without `$` (`items[0].name`) is read
/// as if it started with `$.`. Errors name the offending position.
pub fn jsonpath_query(root: &Value, query: &str) -> Result<Vec<QueryHit>, String> {
    let segments = parse_query(query)?;
    let mut hits = vec![QueryHit {
        path: "$".to_owned(),
        value: root.clone(),
    }];
    for segment in &segments {
        let mut next = Vec::new();
        for hit in &hits {
            apply_segment(hit, segment, &mut next);
            if next.len() >= QUERY_HIT_LIMIT {
                break;
            }
        }
        next.truncate(QUERY_HIT_LIMIT);
        hits = next;
        if hits.is_empty() {
            break;
        }
    }
    Ok(hits)
}

fn apply_segment(hit: &QueryHit, segment: &Segment, out: &mut Vec<QueryHit>) {
    match segment {
        Segment::Child(name) => {
            if let Some(value) = hit.value.get(name.as_str()) {
                out.push(QueryHit {
                    path: child_path(&hit.path, name),
                    value: value.clone(),
                });
            }
        }
        Segment::Index(index) => {
            if let Some(value) = hit.value.get(*index) {
                out.push(QueryHit {
                    path: format!("{}[{index}]", hit.path),
                    value: value.clone(),
                });
            }
        }
        Segment::Wildcard => match &hit.value {
            Value::Array(items) => {
                for (index, value) in items.iter().enumerate() {
                    out.push(QueryHit {
                        path: format!("{}[{index}]", hit.path),
                        value: value.clone(),
                    });
                }
            }
            Value::Object(map) => {
                for (name, value) in map {
                    out.push(QueryHit {
                        path: child_path(&hit.path, name),
                        value: value.clone(),
                    });
                }
            }
            _ => {}
        },
        Segment::Recursive(name) => collect_recursive(&hit.path, &hit.value, Some(name), out),
        Segment::RecursiveWildcard => collect_recursive(&hit.path, &hit.value, None, out),
        Segment::Filter(filter) => {
            let candidates: Vec<(String, &Value)> = match &hit.value {
                Value::Array(items) => items
                    .iter()
                    .enumerate()
                    .map(|(index, value)| (format!("{}[{index}]", hit.path), value))
                    .collect(),
                // A filter on an object tests the object itself, as in
                // `$.book[?(@.price < 10)]` written without the array step.
                other => vec![(hit.path.clone(), other)],
            };
            for (path, value) in candidates {
                if filter_matches(value, filter) {
                    out.push(QueryHit {
                        path,
                        value: value.clone(),
                    });
                }
            }
        }
    }
}

fn collect_recursive(path: &str, value: &Value, name: Option<&str>, out: &mut Vec<QueryHit>) {
    if out.len() >= QUERY_HIT_LIMIT {
        return;
    }
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let child_path = child_path(path, key);
                if name.is_none_or(|wanted| wanted == key) {
                    out.push(QueryHit {
                        path: child_path.clone(),
                        value: child.clone(),
                    });
                }
                collect_recursive(&child_path, child, name, out);
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                let child_path = format!("{path}[{index}]");
                if name.is_none() {
                    out.push(QueryHit {
                        path: child_path.clone(),
                        value: child.clone(),
                    });
                }
                collect_recursive(&child_path, child, name, out);
            }
        }
        _ => {}
    }
}

fn child_path(parent: &str, name: &str) -> String {
    if !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !name.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        format!("{parent}.{name}")
    } else {
        format!(
            "{parent}['{}']",
            name.replace('\\', "\\\\").replace('\'', "\\'")
        )
    }
}

fn filter_matches(value: &Value, filter: &Filter) -> bool {
    let mut current = value;
    for step in &filter.field {
        match current.get(step.as_str()) {
            Some(next) => current = next,
            None => return false,
        }
    }
    let Some((op, literal)) = &filter.op else {
        return true;
    };
    compare(current, *op, literal)
}

fn compare(value: &Value, op: FilterOp, literal: &Value) -> bool {
    match op {
        FilterOp::Eq => value == literal,
        FilterOp::Ne => value != literal,
        FilterOp::Contains => match (value, literal) {
            (Value::String(text), Value::String(part)) => text.contains(part.as_str()),
            (Value::Array(items), _) => items.contains(literal),
            _ => false,
        },
        FilterOp::Lt | FilterOp::Le | FilterOp::Gt | FilterOp::Ge => {
            let ordering = match (value, literal) {
                (Value::Number(a), Value::Number(b)) => a
                    .as_f64()
                    .zip(b.as_f64())
                    .and_then(|(a, b)| a.partial_cmp(&b)),
                (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
                _ => None,
            };
            ordering.is_some_and(|ordering| match op {
                FilterOp::Lt => ordering.is_lt(),
                FilterOp::Le => ordering.is_le(),
                FilterOp::Gt => ordering.is_gt(),
                FilterOp::Ge => ordering.is_ge(),
                _ => unreachable!(),
            })
        }
    }
}

fn parse_query(query: &str) -> Result<Vec<Segment>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("Type a JSONPath query, e.g. $.items[*].name".to_owned());
    }
    let chars: Vec<char> = query.chars().collect();
    let mut pos = 0usize;
    if chars.first() == Some(&'$') {
        pos = 1;
    }
    let mut segments = Vec::new();
    // A bare leading name (`items[0]`) reads as `$.items[0]`.
    if pos == 0 && chars.first().is_some_and(|c| is_name_start(*c)) {
        let name = read_name(&chars, &mut pos);
        segments.push(Segment::Child(name));
    }
    while pos < chars.len() {
        match chars[pos] {
            '.' => {
                if chars.get(pos + 1) == Some(&'.') {
                    pos += 2;
                    if chars.get(pos) == Some(&'*') {
                        pos += 1;
                        segments.push(Segment::RecursiveWildcard);
                    } else if chars.get(pos) == Some(&'[') {
                        // `..['name']` / `..[0]`-style: only the named form
                        // is recursive here; a bracket after `..` with a
                        // quoted name means that name at any depth.
                        let segment = read_bracket(&chars, &mut pos)?;
                        match segment {
                            Segment::Child(name) => segments.push(Segment::Recursive(name)),
                            Segment::Wildcard => segments.push(Segment::RecursiveWildcard),
                            _ => {
                                return Err(format!(
                                    "Only ..name, ..['name'] and ..* are supported after .. (position {pos})"
                                ));
                            }
                        }
                    } else {
                        let name = read_name(&chars, &mut pos);
                        if name.is_empty() {
                            return Err(format!("Expected a name after .. (position {pos})"));
                        }
                        segments.push(Segment::Recursive(name));
                    }
                } else {
                    pos += 1;
                    if chars.get(pos) == Some(&'*') {
                        pos += 1;
                        segments.push(Segment::Wildcard);
                    } else {
                        let name = read_name(&chars, &mut pos);
                        if name.is_empty() {
                            return Err(format!("Expected a name after . (position {pos})"));
                        }
                        segments.push(Segment::Child(name));
                    }
                }
            }
            '[' => segments.push(read_bracket(&chars, &mut pos)?),
            other => {
                return Err(format!(
                    "Unexpected '{other}' at position {pos}; expected .name or [..]"
                ));
            }
        }
    }
    Ok(segments)
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn read_name(chars: &[char], pos: &mut usize) -> String {
    let start = *pos;
    while *pos < chars.len()
        && (chars[*pos].is_ascii_alphanumeric() || chars[*pos] == '_' || chars[*pos] == '-')
    {
        *pos += 1;
    }
    chars[start..*pos].iter().collect()
}

/// Reads one `[...]` segment starting at the `[`.
fn read_bracket(chars: &[char], pos: &mut usize) -> Result<Segment, String> {
    let start = *pos;
    // Find the matching ] respecting quotes and the filter's parentheses.
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut end = None;
    let mut i = start;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) => {
                if c == '\\' {
                    i += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                '\'' | '"' => quote = Some(c),
                '[' | '(' => depth += 1,
                ']' | ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    let Some(end) = end else {
        return Err(format!("Unclosed [ at position {start}"));
    };
    let inner: String = chars[start + 1..end].iter().collect();
    *pos = end + 1;
    let inner = inner.trim();
    if inner == "*" {
        return Ok(Segment::Wildcard);
    }
    if let Some(rest) = inner.strip_prefix('?') {
        return parse_filter(rest.trim()).map(Segment::Filter);
    }
    if (inner.starts_with('\'') && inner.ends_with('\'') && inner.len() >= 2)
        || (inner.starts_with('"') && inner.ends_with('"') && inner.len() >= 2)
    {
        let name = unquote(&inner[1..inner.len() - 1]);
        return Ok(Segment::Child(name));
    }
    if let Ok(index) = inner.parse::<usize>() {
        return Ok(Segment::Index(index));
    }
    Err(format!(
        "Unsupported [{inner}]; use [0], ['name'], [*] or [?(@.field == value)]"
    ))
}

fn unquote(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(escaped) => out.push(escaped),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Parses `(@.field op literal)` / `(@.field)` (the `?` already stripped).
fn parse_filter(text: &str) -> Result<Filter, String> {
    let text = text
        .strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .ok_or_else(|| format!("A filter looks like [?(@.field == value)], not [?{text}]"))?
        .trim();
    let rest = text
        .strip_prefix('@')
        .ok_or_else(|| "A filter starts with @, e.g. [?(@.price < 10)]".to_owned())?;
    let chars: Vec<char> = rest.chars().collect();
    let mut pos = 0usize;
    let mut field = Vec::new();
    while chars.get(pos) == Some(&'.') {
        pos += 1;
        if chars.get(pos) == Some(&'*') {
            return Err("A filter field can't contain *".to_owned());
        }
        let name = read_name(&chars, &mut pos);
        if name.is_empty() {
            return Err("Expected a field name after @.".to_owned());
        }
        field.push(name);
    }
    let tail: String = chars[pos..].iter().collect();
    let tail = tail.trim();
    if tail.is_empty() {
        return Ok(Filter { field, op: None });
    }
    let (op, literal_text) = [
        ("==", FilterOp::Eq),
        ("!=", FilterOp::Ne),
        ("<=", FilterOp::Le),
        (">=", FilterOp::Ge),
        ("=~", FilterOp::Contains),
        ("<", FilterOp::Lt),
        (">", FilterOp::Gt),
    ]
    .iter()
    .find_map(|(text, op)| tail.strip_prefix(text).map(|rest| (*op, rest.trim())))
    .ok_or_else(|| {
        format!("Unsupported filter operator in '{tail}'; use ==, !=, <, <=, >, >= or =~")
    })?;
    let literal = parse_literal(literal_text)?;
    Ok(Filter {
        field,
        op: Some((op, literal)),
    })
}

fn parse_literal(text: &str) -> Result<Value, String> {
    if (text.starts_with('\'') && text.ends_with('\'') && text.len() >= 2)
        || (text.starts_with('"') && text.ends_with('"') && text.len() >= 2)
    {
        return Ok(Value::String(unquote(&text[1..text.len() - 1])));
    }
    serde_json::from_str::<Value>(text)
        .map_err(|_| format!("'{text}' is not a JSON literal (number, 'text', true, false, null)"))
}

// ── Table ───────────────────────────────────────────────────────────────────

/// An array of objects as a table: column names in first-seen order and one
/// row of display cells per object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonTable {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Objects past [`TABLE_ROW_LIMIT`] that were left out.
    pub omitted_rows: usize,
    /// Columns past [`TABLE_COLUMN_LIMIT`] that were left out.
    pub omitted_columns: usize,
}

/// The most rows the table view builds.
pub const TABLE_ROW_LIMIT: usize = 500;
/// The most columns the table view builds.
pub const TABLE_COLUMN_LIMIT: usize = 30;

/// The table for `value` when it is an array whose items are (mostly)
/// objects, or an object holding such an array under a common wrapper key
/// (`data`, `items`, `results`, `records`, `rows`, `list`) — in which case
/// the wrapper key is returned too, so the UI can say where the table came
/// from. `None` when there is nothing tabular.
pub fn json_table(value: &Value) -> Option<(Option<String>, JsonTable)> {
    if let Some(table) = table_of_array(value) {
        return Some((None, table));
    }
    let object = value.as_object()?;
    for key in ["data", "items", "results", "records", "rows", "list"] {
        if let Some(inner) = object.get(key)
            && let Some(table) = table_of_array(inner)
        {
            return Some((Some(key.to_owned()), table));
        }
    }
    None
}

fn table_of_array(value: &Value) -> Option<JsonTable> {
    let items = value.as_array()?;
    if items.is_empty() || !items.iter().any(Value::is_object) {
        return None;
    }
    let mut columns: Vec<String> = Vec::new();
    for item in items {
        if let Some(object) = item.as_object() {
            for key in object.keys() {
                if !columns.contains(key) {
                    columns.push(key.clone());
                }
            }
        }
    }
    if columns.is_empty() {
        return None;
    }
    let omitted_columns = columns.len().saturating_sub(TABLE_COLUMN_LIMIT);
    columns.truncate(TABLE_COLUMN_LIMIT);
    let omitted_rows = items.len().saturating_sub(TABLE_ROW_LIMIT);
    let rows = items
        .iter()
        .take(TABLE_ROW_LIMIT)
        .map(|item| {
            columns
                .iter()
                .map(|column| match item.get(column.as_str()) {
                    Some(cell) => cell_text(cell),
                    None => String::new(),
                })
                .collect()
        })
        .collect();
    Some(JsonTable {
        columns,
        rows,
        omitted_rows,
        omitted_columns,
    })
}

/// A table cell's display text: scalars verbatim, nested values as compact
/// JSON (truncated, so one huge cell can't stretch the row).
pub fn cell_text(value: &Value) -> String {
    const CELL_LIMIT: usize = 120;
    let text = match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(value).unwrap_or_default(),
    };
    if text.chars().count() > CELL_LIMIT {
        let cut: String = text.chars().take(CELL_LIMIT).collect();
        format!("{cut}…")
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn diff_marks_added_removed_and_same_lines() {
        let (lines, stats) = diff_texts("a\nb\nc", "a\nx\nc\nd");
        assert_eq!(
            lines,
            [
                DiffLine::Same("a".into()),
                DiffLine::Removed("b".into()),
                DiffLine::Added("x".into()),
                DiffLine::Same("c".into()),
                DiffLine::Added("d".into()),
            ]
        );
        assert_eq!((stats.added, stats.removed, stats.same), (2, 1, 2));
        assert!(!stats.is_identical());
    }

    #[test]
    fn diff_of_json_ignores_formatting() {
        let (lines, stats) =
            diff_texts(r#"{"a":1,"b":[1,2]}"#, "{\n  \"a\": 1,\n  \"b\": [1, 2]\n}");
        assert!(stats.is_identical(), "{lines:?}");
    }

    #[test]
    fn diff_handles_empty_sides_and_reordering() {
        let (_, stats) = diff_lines("", "x\ny");
        assert_eq!((stats.added, stats.removed), (2, 0));
        let (lines, stats) = diff_lines("one\ntwo\nthree", "three\none\ntwo");
        assert_eq!(stats.same, 2, "{lines:?}");
        assert_eq!(stats.added + stats.removed, 2, "{lines:?}");
    }

    fn sample() -> Value {
        json!({
            "store": {
                "book": [
                    {"title": "A", "price": 8.95, "tags": ["x"]},
                    {"title": "B", "price": 12.99},
                    {"title": "C", "price": 8.99, "isbn": "123"}
                ],
                "bicycle": {"color": "red", "price": 19.95}
            },
            "expensive": 10
        })
    }

    fn paths(hits: &[QueryHit]) -> Vec<&str> {
        hits.iter().map(|hit| hit.path.as_str()).collect()
    }

    #[test]
    fn jsonpath_child_index_and_wildcard() {
        let root = sample();
        let hits = jsonpath_query(&root, "$.store.book[1].title").unwrap();
        assert_eq!(hits[0].value, json!("B"));
        assert_eq!(hits[0].path, "$.store.book[1].title");
        let hits = jsonpath_query(&root, "store.book[*].price").unwrap();
        assert_eq!(hits.len(), 3);
        assert_eq!(paths(&hits)[0], "$.store.book[0].price");
        let hits = jsonpath_query(&root, "$['store']['bicycle'].color").unwrap();
        assert_eq!(hits[0].value, json!("red"));
        assert!(jsonpath_query(&root, "$.missing.deep").unwrap().is_empty());
    }

    #[test]
    fn jsonpath_recursive_descent() {
        let root = sample();
        let hits = jsonpath_query(&root, "$..price").unwrap();
        assert_eq!(hits.len(), 4, "{hits:?}");
        let hits = jsonpath_query(&root, "$..['isbn']").unwrap();
        assert_eq!(paths(&hits), ["$.store.book[2].isbn"]);
    }

    #[test]
    fn jsonpath_filters_compare_and_check_existence() {
        let root = sample();
        let hits = jsonpath_query(&root, "$.store.book[?(@.price < 10)].title").unwrap();
        let titles: Vec<&Value> = hits.iter().map(|hit| &hit.value).collect();
        assert_eq!(titles, [&json!("A"), &json!("C")]);
        let hits = jsonpath_query(&root, "$.store.book[?(@.isbn)]").unwrap();
        assert_eq!(paths(&hits), ["$.store.book[2]"]);
        let hits = jsonpath_query(&root, "$.store.book[?(@.title == 'B')]").unwrap();
        assert_eq!(paths(&hits), ["$.store.book[1]"]);
        let hits = jsonpath_query(&root, "$.store.book[?(@.tags =~ 'x')]").unwrap();
        assert_eq!(paths(&hits), ["$.store.book[0]"]);
    }

    #[test]
    fn jsonpath_errors_name_the_problem() {
        let root = sample();
        assert!(jsonpath_query(&root, "").is_err());
        assert!(jsonpath_query(&root, "$.store[").is_err());
        assert!(jsonpath_query(&root, "$.store[?(@.price ~ 1)]").is_err());
        assert!(jsonpath_query(&root, "$.store[abc]").is_err());
    }

    #[test]
    fn table_from_array_of_objects_unions_columns() {
        let value = json!([
            {"id": 1, "name": "Sawit", "meta": {"a": 1}},
            {"id": 2, "extra": true}
        ]);
        let (wrapper, table) = json_table(&value).unwrap();
        assert_eq!(wrapper, None);
        assert_eq!(table.columns, ["id", "name", "meta", "extra"]);
        assert_eq!(table.rows[0], ["1", "Sawit", "{\"a\":1}", ""]);
        assert_eq!(table.rows[1], ["2", "", "", "true"]);
    }

    #[test]
    fn table_finds_a_wrapped_array_and_rejects_scalars() {
        let value = json!({"data": [{"id": 1}], "total": 1});
        let (wrapper, table) = json_table(&value).unwrap();
        assert_eq!(wrapper.as_deref(), Some("data"));
        assert_eq!(table.rows.len(), 1);
        assert!(json_table(&json!({"a": 1})).is_none());
        assert!(json_table(&json!([1, 2, 3])).is_none());
        assert!(json_table(&json!([])).is_none());
    }
}
