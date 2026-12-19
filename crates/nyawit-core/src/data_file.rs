//! Data files for data-driven collection runs, as Bruno's CLI reads them
//! with `--csv-file-path` / `--json-file-path`: one iteration of the whole
//! collection per CSV row (under the header row) or per object of a JSON
//! array, with the row's values available as `{{variables}}` for that
//! iteration.
//!
//! Parsing is pure text-in, rows-out; reading the file is the caller's job.
//! Where Bruno 4.4.0 silently runs zero iterations (an empty CSV, a JSON
//! object instead of an array), this refuses with a named error instead: a
//! CI run that sent nothing must not report success.

use serde_json::Value;

/// Which data-file format a text is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataKind {
    Csv,
    Json,
}

impl DataKind {
    /// The format a file name's extension names (`.csv` / `.json`), if any.
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// One iteration's variables, in the order the file lists them. Values keep
/// their JSON type (a JSON data file's numbers and booleans reach
/// `bru.getVar` as numbers and booleans); CSV values are strings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DataRow {
    pub vars: Vec<(String, Value)>,
}

impl DataRow {
    /// The row as `{{variable}}` text pairs: strings as they are, numbers
    /// and booleans as JSON writes them, `null` as empty, and objects or
    /// arrays as compact JSON.
    pub fn text_vars(&self) -> Vec<(String, String)> {
        self.vars
            .iter()
            .map(|(name, value)| (name.clone(), value_text(value)))
            .collect()
    }
}

/// One value as `{{variable}}` text (see [`DataRow::text_vars`]).
pub fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Parses a whole data file into its iteration rows.
pub fn parse(kind: DataKind, text: &str) -> Result<Vec<DataRow>, String> {
    match kind {
        DataKind::Csv => parse_csv(text),
        DataKind::Json => parse_json(text),
    }
}

/// A JSON data file: an array of objects, one iteration per object, keys in
/// file order.
pub fn parse_json(text: &str) -> Result<Vec<DataRow>, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("the JSON data file is invalid: {e}"))?;
    let Value::Array(items) = value else {
        return Err(
            "the JSON data file must be an array of objects, one object per iteration".to_owned(),
        );
    };
    if items.is_empty() {
        return Err("the JSON data file has no iterations (the array is empty)".to_owned());
    }
    let mut rows = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let Value::Object(map) = item else {
            return Err(format!(
                "the JSON data file's iteration {} is not an object",
                index + 1
            ));
        };
        rows.push(DataRow {
            vars: map.into_iter().collect(),
        });
    }
    Ok(rows)
}

/// A CSV data file: a header row naming the variables, then one row per
/// iteration. Quoted fields may hold commas, `""` quotes and newlines, as
/// RFC 4180 writes them; a UTF-8 BOM and blank lines are tolerated. A row
/// with more or fewer fields than the header is an error naming its line,
/// as Bruno's CSV reader also refuses it.
pub fn parse_csv(text: &str) -> Result<Vec<DataRow>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let records = csv_records(text)?;
    let mut records = records.into_iter().filter(|record| !record.blank);
    let Some(header) = records.next() else {
        return Err("the CSV data file is empty: it needs a header row".to_owned());
    };
    let names = header.fields;
    for (index, name) in names.iter().enumerate() {
        if name.trim().is_empty() {
            return Err(format!(
                "the CSV data file's header column {} has no variable name",
                index + 1
            ));
        }
        if names[..index].contains(name) {
            return Err(format!("the CSV data file's header names '{name}' twice"));
        }
    }
    let mut rows = Vec::new();
    for record in records {
        if record.fields.len() != names.len() {
            return Err(format!(
                "the CSV data file's line {} has {} fields, but the header names {} variables",
                record.line,
                record.fields.len(),
                names.len()
            ));
        }
        rows.push(DataRow {
            vars: names
                .iter()
                .cloned()
                .zip(record.fields.into_iter().map(Value::String))
                .collect(),
        });
    }
    if rows.is_empty() {
        return Err("the CSV data file has no iterations (only a header row)".to_owned());
    }
    Ok(rows)
}

/// One CSV record: its fields, the 1-based line it starts on, and whether it
/// was a blank line (skipped by the caller, but its line still counts).
struct CsvRecord {
    fields: Vec<String>,
    line: usize,
    blank: bool,
}

/// Splits CSV text into records. The state machine is RFC 4180's: inside
/// quotes everything is literal except `""`, which is one quote; outside,
/// a comma ends a field and CR, LF or CRLF ends a record.
fn csv_records(text: &str) -> Result<Vec<CsvRecord>, String> {
    let mut records = Vec::new();
    let mut fields: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut field_quoted = false;
    let mut line = 1usize;
    let mut record_line = 1usize;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            match ch {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    field.push(ch);
                }
                _ => field.push(ch),
            }
            continue;
        }
        match ch {
            '"' if field.is_empty() && !field_quoted => {
                quoted = true;
                field_quoted = true;
            }
            ',' => {
                fields.push(std::mem::take(&mut field));
                field_quoted = false;
            }
            '\r' | '\n' => {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                let blank = fields.is_empty() && field.is_empty() && !field_quoted;
                fields.push(std::mem::take(&mut field));
                field_quoted = false;
                records.push(CsvRecord {
                    fields: std::mem::take(&mut fields),
                    line: record_line,
                    blank,
                });
                line += 1;
                record_line = line;
            }
            _ => field.push(ch),
        }
    }
    if quoted {
        return Err(format!(
            "the CSV data file has an unterminated quoted field starting on line {record_line}"
        ));
    }
    if !fields.is_empty() || !field.is_empty() || field_quoted {
        records.push(CsvRecord {
            fields: {
                fields.push(field);
                fields
            },
            line: record_line,
            blank: false,
        });
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(row: &DataRow) -> Vec<(String, String)> {
        row.text_vars()
    }

    #[test]
    fn csv_rows_keep_quoted_commas_quotes_and_newlines() {
        let rows = parse_csv(
            "name,n,note\r\nalice,1,\"hello, world\"\r\ncarol,3,\"quoted \"\"x\"\"\"\n\"multi\nline\",4,plain\n",
        )
        .unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            texts(&rows[0]),
            [
                ("name".into(), "alice".into()),
                ("n".into(), "1".into()),
                ("note".into(), "hello, world".into())
            ]
        );
        assert_eq!(texts(&rows[1])[2].1, "quoted \"x\"");
        assert_eq!(texts(&rows[2])[0].1, "multi\nline");
    }

    #[test]
    fn csv_tolerates_a_bom_and_blank_lines() {
        let rows = parse_csv("\u{feff}name\n\nalice\n\nbob").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(texts(&rows[1])[0].1, "bob");
    }

    #[test]
    fn csv_mistakes_are_named_with_their_line() {
        assert!(parse_csv("").unwrap_err().contains("empty"));
        assert!(parse_csv("name,n\n").unwrap_err().contains("no iterations"));
        assert_eq!(
            parse_csv("name,n\nalice,1\nbob\n").unwrap_err(),
            "the CSV data file's line 3 has 1 fields, but the header names 2 variables"
        );
        assert!(parse_csv("name,name\na,b\n").unwrap_err().contains("twice"));
        assert!(parse_csv("name,\na,b\n").unwrap_err().contains("column 2"));
        assert!(
            parse_csv("name\n\"alice\n")
                .unwrap_err()
                .contains("unterminated")
        );
    }

    #[test]
    fn json_rows_keep_their_types_and_order() {
        let rows =
            parse_json(r#"[{"name":"dave","n":10,"flag":true},{"name":"erin","n":2.5}]"#).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].vars[1].1, serde_json::json!(10));
        assert_eq!(rows[0].vars[2].1, serde_json::json!(true));
        assert_eq!(
            texts(&rows[1]),
            [("name".into(), "erin".into()), ("n".into(), "2.5".into())]
        );
    }

    #[test]
    fn json_mistakes_are_named() {
        assert!(parse_json("{}").unwrap_err().contains("array of objects"));
        assert!(parse_json("[]").unwrap_err().contains("no iterations"));
        assert!(
            parse_json(r#"[{"a":1},2]"#)
                .unwrap_err()
                .contains("iteration 2 is not an object")
        );
        assert!(parse_json("[{").unwrap_err().contains("invalid"));
    }

    #[test]
    fn value_text_writes_each_json_kind() {
        assert_eq!(value_text(&serde_json::json!("x")), "x");
        assert_eq!(value_text(&serde_json::json!(1.5)), "1.5");
        assert_eq!(value_text(&serde_json::json!(true)), "true");
        assert_eq!(value_text(&Value::Null), "");
        assert_eq!(value_text(&serde_json::json!({"a":1})), "{\"a\":1}");
    }
}
