//! The response body pane's advanced views (table, JSONPath query, diff):
//! what is selected, and the results computed from the current body.
//! Results are recomputed when the body, query or diff source changes —
//! never while rendering.

use nyawit_core::response_tools::{
    DiffLine, DiffStats, JsonTable, QueryHit, diff_texts, json_table, jsonpath_query,
};

/// Which advanced view the body pane shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BodyViewMode {
    #[default]
    Body,
    Table,
    Query,
    Diff,
}

impl BodyViewMode {
    pub const ALL: [BodyViewMode; 4] = [
        BodyViewMode::Body,
        BodyViewMode::Table,
        BodyViewMode::Query,
        BodyViewMode::Diff,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Body => "Body",
            Self::Table => "Table",
            Self::Query => "JSONPath",
            Self::Diff => "Diff",
        }
    }
}

/// What the current response is diffed against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffSource {
    /// The response this tab showed before the current one.
    Previous,
    /// A saved example on this request, by index.
    Example(usize),
    /// A history entry, by id; its body is read from the store.
    History(String),
}

/// One tab's advanced-view state.
#[derive(Debug, Clone)]
pub struct ResponseTools {
    pub mode: BodyViewMode,
    /// The JSONPath query as typed.
    pub query: String,
    /// The last query run: hits, or why it failed / the body is not JSON.
    pub query_result: Option<Result<Vec<QueryHit>, String>>,
    /// The table built from the body, and the wrapper key it came from
    /// (`data`, `items`, …) when the array was nested.
    pub table: Option<(Option<String>, JsonTable)>,
    /// Table sort: column index and ascending.
    pub table_sort: Option<(usize, bool)>,
    /// The selected diff source, once one is picked.
    pub diff_source: Option<DiffSource>,
    /// The diff base: its label ("Example · Success", "Previous run",
    /// "History · GET … 200") and body text, snapshotted when picked so a
    /// new response re-diffs against the same base.
    pub diff_base: Option<(String, String)>,
    /// The computed diff against `diff_base`.
    pub diff: Option<(Vec<DiffLine>, DiffStats)>,
    /// Why the diff base could not be loaded, when it couldn't.
    pub diff_error: Option<String>,
}

impl Default for ResponseTools {
    fn default() -> Self {
        Self {
            mode: BodyViewMode::Body,
            query: "$".to_owned(),
            query_result: None,
            table: None,
            table_sort: None,
            diff_source: None,
            diff_base: None,
            diff: None,
            diff_error: None,
        }
    }
}

impl ResponseTools {
    /// Recomputes every derived result from `body` (the current response
    /// body text). Called when a response arrives and when the mode, query
    /// or diff source changes.
    pub fn refresh(&mut self, body: &str) {
        let parsed: Option<serde_json::Value> = serde_json::from_str(body.trim()).ok();
        self.table = parsed.as_ref().and_then(json_table);
        if let Some((_, table)) = &mut self.table
            && let Some((column, ascending)) = self.table_sort
            && column < table.columns.len()
        {
            table.rows.sort_by(|a, b| {
                let ordering = compare_cells(&a[column], &b[column]);
                if ascending {
                    ordering
                } else {
                    ordering.reverse()
                }
            });
        }
        self.query_result = Some(match &parsed {
            Some(value) => jsonpath_query(value, &self.query),
            None => Err("This response body is not JSON, so JSONPath has nothing to query.".into()),
        });
        self.diff = self
            .diff_base
            .as_ref()
            .map(|(_, base)| diff_texts(base, body));
    }

    /// The query hits as pretty JSON, for copying: the single value when
    /// there is one hit, else an array of values.
    pub fn query_copy_text(&self) -> Option<String> {
        let hits = self.query_result.as_ref()?.as_ref().ok()?;
        let value = if hits.len() == 1 {
            hits[0].value.clone()
        } else {
            serde_json::Value::Array(hits.iter().map(|hit| hit.value.clone()).collect())
        };
        serde_json::to_string_pretty(&value).ok()
    }
}

/// Numbers sort as numbers, everything else as text; empty cells last.
fn compare_cells(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => match (a.parse::<f64>(), b.parse::<f64>()) {
            (Ok(x), Ok(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
            _ => a.cmp(b),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_builds_table_query_and_diff() {
        let mut tools = ResponseTools {
            query: "$.data[*].id".into(),
            diff_base: Some(("base".into(), "{\"data\":[{\"id\":1}]}".into())),
            ..Default::default()
        };
        tools.refresh("{\"data\":[{\"id\":1},{\"id\":2}]}");
        let (wrapper, table) = tools.table.as_ref().unwrap();
        assert_eq!(wrapper.as_deref(), Some("data"));
        assert_eq!(table.rows.len(), 2);
        let hits = tools.query_result.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(hits.len(), 2);
        let (_, stats) = tools.diff.as_ref().unwrap();
        assert!(stats.added > 0, "{stats:?}");
        assert_eq!(tools.query_copy_text().as_deref(), Some("[\n  1,\n  2\n]"));
    }

    #[test]
    fn a_non_json_body_says_so_instead_of_failing() {
        let mut tools = ResponseTools::default();
        tools.refresh("<html>hi</html>");
        assert!(tools.table.is_none());
        let err = tools.query_result.unwrap().unwrap_err();
        assert!(err.contains("not JSON"), "{err}");
    }

    #[test]
    fn table_sort_is_numeric_and_keeps_empties_last() {
        let mut tools = ResponseTools {
            table_sort: Some((0, true)),
            ..Default::default()
        };
        tools.refresh("[{\"n\":10},{\"n\":2},{}]");
        let (_, table) = tools.table.unwrap();
        let cells: Vec<&str> = table.rows.iter().map(|row| row[0].as_str()).collect();
        assert_eq!(cells, ["2", "10", ""]);
    }
}
