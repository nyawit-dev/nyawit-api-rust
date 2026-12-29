//! Nilai yang dipertukarkan antara skrip, builtin, dan host.
//!
//! Map memakai [`BTreeMap`] agar urutan kunci deterministik (terurut),
//! termasuk saat diiterasi `for x in map`.

use std::collections::BTreeMap;
use std::fmt;

/// Nilai bahasa inti. Fungsi pengguna bukan `Value`: fungsi hanya hidup di
/// dalam interpreter dan tidak bisa dikirim ke builtin/host atau
/// dikembalikan dari [`crate::Engine::run`].
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
}

/// Kedalaman maksimum saat menampilkan/menserialkan nilai bersarang;
/// selebihnya dipotong agar nilai dari host yang sangat dalam tidak
/// membuat rekursi tak terkendali.
const MAX_RENDER_DEPTH: usize = 100;

impl Value {
    /// Nama tipe untuk pesan error: `null`, `bool`, `number`, `string`,
    /// `list`, atau `map`.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::List(_) => "list",
            Value::Map(_) => "map",
        }
    }

    /// Kebenaran bahasa: hanya `null`, `false`, `0`/`NaN`, dan string
    /// kosong yang salah; semua nilai lain (termasuk list/map kosong)
    /// benar.
    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0 && !n.is_nan(),
            Value::String(s) => !s.is_empty(),
            Value::List(_) | Value::Map(_) => true,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Value::Map(map) => Some(map),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// Bentuk teks untuk manusia dan untuk penggabungan string dengan `+`.
    /// String ditampilkan apa adanya; list/map memakai bentuk mirip JSON.
    pub fn display(&self) -> String {
        let mut out = String::new();
        self.write_display(&mut out, 0, usize::MAX);
        out
    }

    /// Seperti [`Value::display`], tetapi berhenti mengalokasikan
    /// sesudah `max_len` byte (hasil dipotong dengan `...`). Pemanggil
    /// yang hanya butuh pratinjau/pesan error memakai ini agar nilai
    /// raksasa tidak dirender penuh hanya untuk dibuang.
    pub fn display_capped(&self, max_len: usize) -> String {
        let mut out = String::new();
        self.write_display(&mut out, 0, max_len);
        if out.len() > max_len {
            out.truncate(max_len);
            // Jangan potong di tengah karakter UTF-8.
            while !out.is_char_boundary(out.len()) {
                out.pop();
            }
            out.push_str("...");
        }
        out
    }

    fn write_display(&self, out: &mut String, depth: usize, max_len: usize) {
        if out.len() > max_len {
            return;
        }
        if depth > MAX_RENDER_DEPTH {
            out.push_str("...");
            return;
        }
        match self {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => out.push_str(&format_number(*n)),
            Value::String(s) => {
                if depth == 0 {
                    out.push_str(s);
                } else {
                    write_json_string(out, s);
                }
            }
            Value::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.write_display(out, depth + 1, max_len);
                }
                out.push(']');
            }
            Value::Map(map) => {
                out.push('{');
                for (i, (key, value)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write_json_string(out, key);
                    out.push_str(": ");
                    value.write_display(out, depth + 1, max_len);
                }
                out.push('}');
            }
        }
    }

    /// Serialisasi mirip JSON tanpa dependensi. Angka non-finite
    /// (`NaN`, tak hingga) menjadi `null`, seperti JSON pada umumnya.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        self.write_json(&mut out, 0, usize::MAX);
        out
    }

    /// Seperti [`Value::to_json`], tetapi mengembalikan `None` begitu
    /// hasil melewati `max_len` byte, tanpa merender sisanya. Untuk
    /// pemanggil berbatas ukuran (mis. `json_stringify` di stdlib).
    pub fn to_json_capped(&self, max_len: usize) -> Option<String> {
        let mut out = String::new();
        self.write_json(&mut out, 0, max_len);
        (out.len() <= max_len).then_some(out)
    }

    fn write_json(&self, out: &mut String, depth: usize, max_len: usize) {
        if out.len() > max_len {
            return;
        }
        if depth > MAX_RENDER_DEPTH {
            out.push_str("null");
            return;
        }
        match self {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => {
                if n.is_finite() {
                    out.push_str(&format_number(*n));
                } else {
                    out.push_str("null");
                }
            }
            Value::String(s) => write_json_string(out, s),
            Value::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_json(out, depth + 1, max_len);
                }
                out.push(']');
            }
            Value::Map(map) => {
                out.push('{');
                for (i, (key, value)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_json_string(out, key);
                    out.push(':');
                    value.write_json(out, depth + 1, max_len);
                }
                out.push('}');
            }
        }
    }

    /// Kedalaman bersarang nilai ini: skalar `0`, list/map kosong `1`,
    /// dan seterusnya. Dihitung iteratif agar nilai dalam dari host
    /// tidak meledakkan stack. Dipakai untuk `max_value_depth`.
    pub fn depth(&self) -> usize {
        let mut deepest = 0usize;
        let mut stack: Vec<(&Value, usize)> = vec![(self, 0)];
        while let Some((value, depth)) = stack.pop() {
            match value {
                Value::List(items) => {
                    deepest = deepest.max(depth + 1);
                    stack.extend(items.iter().map(|item| (item, depth + 1)));
                }
                Value::Map(map) => {
                    deepest = deepest.max(depth + 1);
                    stack.extend(map.values().map(|item| (item, depth + 1)));
                }
                Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
            }
        }
        deepest
    }

    /// Apakah nilai ini (atau isinya, sedalam apa pun) memuat angka
    /// non-finite (`NaN`/tak hingga). Kebijakan bahasa: angka
    /// non-finite tidak pernah menjadi nilai skrip — operasi yang
    /// menghasilkannya error, dan nilai dari luar yang memuatnya
    /// ditolak di batas.
    pub fn contains_non_finite(&self) -> bool {
        let mut stack: Vec<&Value> = vec![self];
        while let Some(value) = stack.pop() {
            match value {
                Value::Number(n) if !n.is_finite() => return true,
                Value::List(items) => stack.extend(items.iter()),
                Value::Map(map) => stack.extend(map.values()),
                _ => {}
            }
        }
        false
    }

    /// Perkiraan ukuran alokasi nilai ini dalam byte, dihitung iteratif
    /// agar nilai bersarang dalam tidak meledakkan stack. Dipakai untuk
    /// akuntansi `max_memory_bytes`.
    pub fn estimated_size(&self) -> usize {
        const NODE_OVERHEAD: usize = 32;
        let mut total: usize = 0;
        let mut stack: Vec<&Value> = vec![self];
        while let Some(value) = stack.pop() {
            total = total.saturating_add(NODE_OVERHEAD);
            match value {
                Value::String(s) => total = total.saturating_add(s.len()),
                Value::List(items) => stack.extend(items.iter()),
                Value::Map(map) => {
                    for (key, item) in map {
                        total = total.saturating_add(key.len());
                        stack.push(item);
                    }
                }
                Value::Null | Value::Bool(_) | Value::Number(_) => {}
            }
        }
        total
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

/// Angka bulat ditampilkan tanpa `.0`; selebihnya memakai format terpendek
/// bawaan Rust.
// Cast aman: hanya untuk bilangan bulat dalam rentang aman f64 (2^53).
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn format_number(n: f64) -> String {
    if n == 0.0 {
        // Hindari "-0".
        return "0".to_string();
    }
    if n.is_finite() && n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn write_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Value::Number(value)
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Value::Number(value as f64)
    }
}

impl From<i32> for Value {
    fn from(value: i32) -> Self {
        Value::Number(f64::from(value))
    }
}

impl From<usize> for Value {
    fn from(value: usize) -> Self {
        Value::Number(value as f64)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Value::String(value.to_string())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Value::String(value)
    }
}

impl From<Vec<Value>> for Value {
    fn from(value: Vec<Value>) -> Self {
        Value::List(value)
    }
}

impl From<BTreeMap<String, Value>> for Value {
    fn from(value: BTreeMap<String, Value>) -> Self {
        Value::Map(value)
    }
}

impl From<Option<Value>> for Value {
    fn from(value: Option<Value>) -> Self {
        value.unwrap_or(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truthiness_follows_spec() {
        assert!(!Value::Null.is_truthy());
        assert!(!Value::Bool(false).is_truthy());
        assert!(!Value::Number(0.0).is_truthy());
        assert!(!Value::String(String::new()).is_truthy());
        assert!(Value::List(Vec::new()).is_truthy());
        assert!(Value::Map(BTreeMap::new()).is_truthy());
        assert!(Value::Number(-1.0).is_truthy());
        assert!(Value::String("0".to_string()).is_truthy());
    }

    #[test]
    fn display_and_json() {
        let mut map = BTreeMap::new();
        map.insert("a".to_string(), Value::Number(1.0));
        map.insert(
            "b".to_string(),
            Value::List(vec![Value::Bool(true), Value::Null]),
        );
        let value = Value::Map(map);
        assert_eq!(value.display(), "{\"a\": 1, \"b\": [true, null]}");
        assert_eq!(value.to_json(), "{\"a\":1,\"b\":[true,null]}");
        assert_eq!(Value::Number(2.5).display(), "2.5");
        assert_eq!(Value::Number(-0.0).display(), "0");
        assert_eq!(Value::String("halo".to_string()).display(), "halo");
        assert_eq!(
            Value::String("a\"b\n".to_string()).to_json(),
            "\"a\\\"b\\n\""
        );
        assert_eq!(Value::Number(f64::NAN).to_json(), "null");
    }

    #[test]
    fn depth_non_finite_and_capped_render() {
        let nested = Value::List(vec![Value::List(vec![Value::Number(1.0)])]);
        assert_eq!(nested.depth(), 2);
        assert_eq!(Value::Null.depth(), 0);
        assert_eq!(Value::List(Vec::new()).depth(), 1);
        assert!(Value::List(vec![Value::Number(f64::INFINITY)]).contains_non_finite());
        assert!(!nested.contains_non_finite());

        let big = Value::List((0..1000).map(|i| Value::Number(f64::from(i))).collect());
        let capped = big.display_capped(50);
        assert!(capped.len() <= 53 && capped.ends_with("..."), "{capped}");
        assert!(big.to_json_capped(50).is_none());
        assert_eq!(Value::Number(7.0).to_json_capped(50).as_deref(), Some("7"));
    }
}
