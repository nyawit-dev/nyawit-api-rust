//! Builtin functions of the Nyawit scripting language (clean-room).
//!
//! The core interpreter forwards unknown function calls here:
//!
//! ```ignore
//! match stdlib::call_builtin(name, args) {
//!     Some(result) => result,           // known builtin
//!     None => Err(/* unknown name */),  // the core decides the error
//! }
//! ```
//!
//! Errors created here carry no position; the interpreter fills it in
//! via `Error::with_position_if_missing`, like host errors.
//!
//! # Semantics worth knowing
//!
//! * Values are treated as immutable: `push` returns a **new** list and
//!   `pop` returns the last element (the rest of the list can be taken
//!   with `slice(list, 0, -1)`). No builtin mutates its arguments.
//! * Subject-first argument order: `contains(text, needle)`,
//!   `regex_match(text, pattern)`, `join(list, separator)`,
//!   `hmac_sha256_hex(key, message)`.
//! * `print` / `log` / `test` / `set_var` are **not** builtins: the
//!   interpreter forwards those names to [`crate::Host`] so their
//!   effects (Console log, test results, stored variables) reach the
//!   application instead of being swallowed here.
//! * `bool()` and `assert()` follow core-language truthiness
//!   ([`Value::is_truthy`]): only `null`, `false`, `0`/`NaN`, and the
//!   empty string are false; empty lists/maps and the string `"false"`
//!   are true.
//! * `len` on a string counts Unicode characters, not bytes.
//! * `slice` indexes may be negative (from the end) and are clamped to
//!   the valid range, not an error.
//! * `json_get` returns `null` for a missing key/index, and errors only
//!   when the path is malformed. Its first argument may be a map/list
//!   or a JSON string (parsed first). The path may be `$.a.b[0]` or
//!   `a.b[0]`.
//! * Map keys are sorted ([`BTreeMap`]), so `keys`, `values`, and
//!   `json_stringify` output are ordered by key.
//! * Result sizes are bounded by the caller's [`crate::Limits`]
//!   forwarded by the interpreter ([`call_builtin_with_limits`]:
//!   `max_string_len`/`max_collection_len`/`max_value_depth`), not by
//!   fixed constants; [`MAX_STRING_BYTES`] / [`MAX_LIST_LEN`] are only
//!   the defaults for [`call_builtin`] without explicit limits. Sizes
//!   are checked before large renders/allocations (`str`, `join`,
//!   `json_stringify`, assertion messages). Exceeding a limit is a
//!   `Limit`-category error, not silent truncation.
//! * Non-finite numbers never become values: `num("inf")`,
//!   `json_parse("1e999")`, and the like error, consistent with
//!   interpreter arithmetic.
//!
//! # Dependencies
//!
//! Only three, all already in the root `workspace.dependencies`:
//! `regex` (linear-time engine, safe from hostile patterns/ReDoS —
//! writing one by hand is risky), `sha2` (cryptography is not
//! hand-written), and `uuid` with the `v4` feature (OS randomness).
//! JSON (parser here, serializer [`Value::to_json`]), base64, HMAC over
//! SHA-256, URL percent-encoding, and UTC date formatting are written
//! by hand to keep the sandbox audit surface small.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest as _, Sha256};

use crate::{Error, ErrorKind, Limits, Value};

/// Maximum byte length of a string produced by a builtin (1,000,000,
/// same as the `Limits::max_string_len` default).
pub const MAX_STRING_BYTES: usize = 1_000_000;
/// Maximum element count of a list produced by a builtin (100,000,
/// same as the `Limits::max_collection_len` default).
pub const MAX_LIST_LEN: usize = 100_000;
/// Maximum nesting depth when parsing/serializing JSON.
const MAX_JSON_DEPTH: usize = 100;
/// Maximum byte length of a regular expression pattern.
const MAX_REGEX_PATTERN_BYTES: usize = 10_000;

/// All builtin names recognized by [`call_builtin`], sorted.
pub const BUILTIN_NAMES: &[&str] = &[
    "abs",
    "assert",
    "assert_contains",
    "assert_eq",
    "assert_ne",
    "base64_decode",
    "base64_encode",
    "bool",
    "ceil",
    "contains",
    "date_format",
    "ends_with",
    "floor",
    "hmac_sha256_hex",
    "join",
    "json_get",
    "json_parse",
    "json_stringify",
    "keys",
    "len",
    "lower",
    "max",
    "min",
    "now_ms",
    "num",
    "pop",
    "push",
    "random_id",
    "range",
    "regex_find_all",
    "regex_match",
    "regex_replace",
    "replace",
    "round",
    "sha256_hex",
    "slice",
    "split",
    "starts_with",
    "str",
    "substring",
    "trim",
    "type_of",
    "upper",
    "url_decode",
    "url_encode",
    "uuid",
    "values",
];

/// Whether `name` is a builtin handled by [`call_builtin`].
pub fn is_builtin(name: &str) -> bool {
    BUILTIN_NAMES.binary_search(&name).is_ok()
}

/// Run a builtin by name, with the default limits
/// ([`Limits::default`]).
///
/// Returns `None` if `name` is not a builtin (the core then reports an
/// unknown function), otherwise `Some(Ok(value))` or `Some(Err(..))`.
pub fn call_builtin(name: &str, args: &[Value]) -> Option<Result<Value, Error>> {
    call_builtin_with_limits(name, args, &Limits::default())
}

/// Like [`call_builtin`], with caller limits: result
/// string/collection/depth sizes follow `limits`, not constants. The
/// interpreter always uses this path.
pub fn call_builtin_with_limits(
    name: &str,
    args: &[Value],
    limits: &Limits,
) -> Option<Result<Value, Error>> {
    let result = match name {
        // -- conversion / core checks -----------------------------------
        "len" => builtin_len(args),
        "str" => builtin_str(args, limits),
        "num" => one_arg(name, args).and_then(to_number).map(Value::Number),
        "bool" => one_arg(name, args).map(|v| Value::Bool(v.is_truthy())),
        "type_of" => one_arg(name, args).map(|v| Value::String(v.type_name().to_string())),

        // -- string --------------------------------------------------------
        "upper" => map_string(name, args, limits, str::to_uppercase),
        "lower" => map_string(name, args, limits, str::to_lowercase),
        "trim" => map_string(name, args, limits, |s| s.trim().to_string()),
        "contains" => builtin_contains(name, args),
        "starts_with" => string_pair(name, args).map(|(s, p)| Value::Bool(s.starts_with(&p))),
        "ends_with" => string_pair(name, args).map(|(s, p)| Value::Bool(s.ends_with(&p))),
        "split" => builtin_split(args, limits),
        "join" => builtin_join(args, limits),
        "replace" => builtin_replace(args, limits),
        "slice" | "substring" => builtin_slice(name, args, limits),

        // -- collections --------------------------------------------------
        "keys" => builtin_keys_values(name, args, true, limits),
        "values" => builtin_keys_values(name, args, false, limits),
        "push" => builtin_push(args, limits),
        "pop" => builtin_pop(args),
        "range" => builtin_range(args, limits),

        // -- numbers ------------------------------------------------------
        "abs" => map_number(name, args, f64::abs),
        "floor" => map_number(name, args, f64::floor),
        "ceil" => map_number(name, args, f64::ceil),
        "round" => map_number(name, args, f64::round),
        "min" => builtin_min_max(name, args, true),
        "max" => builtin_min_max(name, args, false),

        // -- JSON ----------------------------------------------------------
        "json_parse" => builtin_json_parse(args, limits),
        "json_stringify" => builtin_json_stringify(args, limits),
        "json_get" => builtin_json_get(args, limits),

        // -- time ---------------------------------------------------------
        "now_ms" => builtin_now_ms(args),
        "date_format" => builtin_date_format(args, limits),

        // -- regex ---------------------------------------------------------
        "regex_match" => builtin_regex_match(args),
        "regex_replace" => builtin_regex_replace(args, limits),
        "regex_find_all" => builtin_regex_find_all(args, limits),

        // -- encoding / crypto --------------------------------------------
        "sha256_hex" => one_string(name, args).map(|s| Value::String(sha256_hex(s.as_bytes()))),
        "hmac_sha256_hex" => builtin_hmac(args),
        "base64_encode" => builtin_base64_encode(args, limits),
        "base64_decode" => builtin_base64_decode(args, limits),
        "url_encode" => one_string(name, args)
            .and_then(|s| check_string_len(url_encode(&s), name, limits))
            .map(Value::String),
        "url_decode" => one_string(name, args).and_then(|s| url_decode(&s).map(Value::String)),
        "uuid" => no_args(name, args).map(|()| Value::String(uuid::Uuid::new_v4().to_string())),
        "random_id" => {
            no_args(name, args).map(|()| Value::String(uuid::Uuid::new_v4().simple().to_string()))
        }

        // -- assertion -----------------------------------------------------
        "assert" => builtin_assert(args),
        "assert_eq" => builtin_assert_eq(name, args, true),
        "assert_ne" => builtin_assert_eq(name, args, false),
        "assert_contains" => builtin_assert_contains(args),

        _ => return None,
    };
    Some(result)
}

// ---------------------------------------------------------------------------
// Small helpers: errors, argument counts, argument extraction
// ---------------------------------------------------------------------------

fn err(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Runtime, message)
}

fn err_limit(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Limit, message)
}

fn arity_err(name: &str, expected: &str, got: usize) -> Error {
    err(format!("{name}() needs {expected} arguments, {got} given"))
}

fn no_args(name: &str, args: &[Value]) -> Result<(), Error> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(arity_err(name, "0", args.len()))
    }
}

fn one_arg<'a>(name: &str, args: &'a [Value]) -> Result<&'a Value, Error> {
    match args {
        [only] => Ok(only),
        _ => Err(arity_err(name, "1", args.len())),
    }
}

fn type_err(name: &str, position: usize, expected: &str, got: &Value) -> Error {
    err(format!(
        "{name}(): argument {} must be {expected}, {} given",
        position + 1,
        got.type_name()
    ))
}

fn expect_string<'a>(name: &str, position: usize, value: &'a Value) -> Result<&'a str, Error> {
    match value {
        Value::String(s) => Ok(s),
        other => Err(type_err(name, position, "string", other)),
    }
}

fn expect_number(name: &str, position: usize, value: &Value) -> Result<f64, Error> {
    match value {
        Value::Number(n) => Ok(*n),
        other => Err(type_err(name, position, "number", other)),
    }
}

fn expect_list<'a>(name: &str, position: usize, value: &'a Value) -> Result<&'a [Value], Error> {
    match value {
        Value::List(items) => Ok(items),
        other => Err(type_err(name, position, "list", other)),
    }
}

fn expect_map<'a>(
    name: &str,
    position: usize,
    value: &'a Value,
) -> Result<&'a BTreeMap<String, Value>, Error> {
    match value {
        Value::Map(map) => Ok(map),
        other => Err(type_err(name, position, "map", other)),
    }
}

fn one_string(name: &str, args: &[Value]) -> Result<String, Error> {
    Ok(expect_string(name, 0, one_arg(name, args)?)?.to_string())
}

fn string_pair(name: &str, args: &[Value]) -> Result<(String, String), Error> {
    match args {
        [a, b] => Ok((
            expect_string(name, 0, a)?.to_string(),
            expect_string(name, 1, b)?.to_string(),
        )),
        _ => Err(arity_err(name, "2", args.len())),
    }
}

fn map_string(
    name: &str,
    args: &[Value],
    limits: &Limits,
    f: impl FnOnce(&str) -> String,
) -> Result<Value, Error> {
    let s = expect_string(name, 0, one_arg(name, args)?)?;
    check_string_len(f(s), name, limits).map(Value::String)
}

/// Effective string cap: `0` in the limits means off, but builtins
/// still never allocate without bound — use the default as a hard
/// ceiling when the caller disabled its limit.
fn string_cap(limits: &Limits) -> usize {
    if limits.max_string_len == 0 {
        MAX_STRING_BYTES
    } else {
        limits.max_string_len
    }
}

fn list_cap(limits: &Limits) -> usize {
    if limits.max_collection_len == 0 {
        MAX_LIST_LEN
    } else {
        limits.max_collection_len
    }
}

fn depth_cap(limits: &Limits) -> usize {
    if limits.max_value_depth == 0 {
        MAX_JSON_DEPTH
    } else {
        limits.max_value_depth.min(MAX_JSON_DEPTH)
    }
}

fn map_number(name: &str, args: &[Value], f: impl FnOnce(f64) -> f64) -> Result<Value, Error> {
    let n = expect_number(name, 0, one_arg(name, args)?)?;
    Ok(Value::Number(f(n)))
}

fn check_string_len(s: String, name: &str, limits: &Limits) -> Result<String, Error> {
    let cap = string_cap(limits);
    if s.len() > cap {
        Err(err_limit(format!(
            "{name}(): result string is {} bytes, exceeding the {cap} byte limit",
            s.len()
        )))
    } else {
        Ok(s)
    }
}

fn check_list_len(len: usize, name: &str, limits: &Limits) -> Result<(), Error> {
    let cap = list_cap(limits);
    if len > cap {
        Err(err_limit(format!(
            "{name}(): result list would hold {len} elements, exceeding the {cap} element limit"
        )))
    } else {
        Ok(())
    }
}

/// `num()` conversion: numbers as-is, strings parsed (edge whitespace
/// ignored), bool becomes 1/0. Anything else errors.
fn to_number(value: &Value) -> Result<f64, Error> {
    match value {
        Value::Number(n) if n.is_finite() => Ok(*n),
        Value::Number(_) => Err(err(
            "num(): non-finite numbers do not exist in this language",
        )),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => {
            let parsed = s
                .trim()
                .parse::<f64>()
                .map_err(|_| err(format!("num(): {s:?} cannot be parsed as a number")))?;
            if parsed.is_finite() {
                Ok(parsed)
            } else {
                Err(err(format!(
                    "num(): {s:?} is outside the finite number range"
                )))
            }
        }
        other => Err(type_err("num", 0, "number, string, or bool", other)),
    }
}

/// Structural equality for `assert_eq` and `contains` on lists.
/// Numbers compare with `==`, so `NaN` equals nothing (including
/// itself) and `-0` equals `0`. Different types are not equal.
fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::List(x), Value::List(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(u, v)| values_equal(u, v))
        }
        (Value::Map(x), Value::Map(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| values_equal(v, w)))
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Core / string / collection builtins
// ---------------------------------------------------------------------------

/// `str(value)`: size is checked before a large display is rendered.
fn builtin_str(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let value = one_arg("str", args)?;
    let cap = string_cap(limits);
    if !matches!(value, Value::String(_)) && value.estimated_size() > cap {
        return Err(err_limit(format!(
            "str(): value with an estimated size of {} bytes is too large to \
             render into a string ({cap} byte limit)",
            value.estimated_size()
        )));
    }
    check_string_len(value.display(), "str", limits).map(Value::String)
}

fn builtin_len(args: &[Value]) -> Result<Value, Error> {
    let value = one_arg("len", args)?;
    let len = match value {
        Value::String(s) => s.chars().count(),
        Value::List(items) => items.len(),
        Value::Map(map) => map.len(),
        other => return Err(type_err("len", 0, "string, list, or map", other)),
    };
    Ok(Value::Number(len as f64))
}

/// Used by `contains` and `assert_contains`: substring for strings,
/// element membership for lists, key presence for maps.
fn contains(haystack: &Value, needle: &Value) -> Result<bool, Error> {
    match haystack {
        Value::String(s) => Ok(s.contains(expect_string("contains", 1, needle)?)),
        Value::List(items) => Ok(items.iter().any(|item| values_equal(item, needle))),
        Value::Map(map) => Ok(map.contains_key(expect_string("contains", 1, needle)?)),
        other => Err(type_err("contains", 0, "string, list, or map", other)),
    }
}

fn builtin_contains(name: &str, args: &[Value]) -> Result<Value, Error> {
    match args {
        [haystack, needle] => contains(haystack, needle).map(Value::Bool),
        _ => Err(arity_err(name, "2", args.len())),
    }
}

/// `split(text)` splits on whitespace runs; `split(text, separator)`
/// splits on a literal separator. An empty separator splits per
/// character.
fn builtin_split(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    // The piece count is estimated from the text length before
    // collecting: an empty separator yields one piece per character, so
    // a long text is not allocated into a huge list only to be rejected
    // afterwards.
    if let Some(Value::String(text)) = args.first() {
        let cap = list_cap(limits);
        let worst = match args.get(1) {
            Some(Value::String(sep)) if !sep.is_empty() => text.len() / sep.len() + 1,
            _ => text.chars().count(),
        };
        if worst > cap {
            return Err(err_limit(format!(
                "split(): result list would hold up to {worst} elements, \
                 exceeding the {cap} element limit"
            )));
        }
    }
    let parts: Vec<String> = match args {
        [text] => expect_string("split", 0, text)?
            .split_whitespace()
            .map(str::to_string)
            .collect(),
        [text, sep] => {
            let text = expect_string("split", 0, text)?;
            let sep = expect_string("split", 1, sep)?;
            if sep.is_empty() {
                text.chars().map(|c| c.to_string()).collect()
            } else {
                text.split(sep).map(str::to_string).collect()
            }
        }
        _ => return Err(arity_err("split", "1 or 2", args.len())),
    };
    check_list_len(parts.len(), "split", limits)?;
    Ok(Value::List(parts.into_iter().map(Value::String).collect()))
}

/// `join(list)` joins with `""`, `join(list, separator)` with the
/// separator. Elements are converted like `str()`.
fn builtin_join(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let (items, sep) = match args {
        [list] => (expect_list("join", 0, list)?, ""),
        [list, sep] => (
            expect_list("join", 0, list)?,
            expect_string("join", 1, sep)?,
        ),
        _ => return Err(arity_err("join", "1 or 2", args.len())),
    };
    // Size is checked from element estimates before large elements are
    // rendered one by one.
    let cap = string_cap(limits);
    let estimated: usize = items
        .iter()
        .map(|item| match item {
            Value::String(text) => text.len(),
            other => other.estimated_size(),
        })
        .sum::<usize>()
        .saturating_add(sep.len() * items.len().saturating_sub(1));
    if estimated > cap {
        return Err(err_limit(format!(
            "join(): result string would be about {estimated} bytes, exceeding the {cap} byte limit"
        )));
    }
    let pieces: Vec<String> = items.iter().map(Value::display).collect();
    check_string_len(pieces.join(sep), "join", limits).map(Value::String)
}

/// `replace(text, from, to)` replaces every literal occurrence. An
/// empty `from` is an error (it would match everywhere).
fn builtin_replace(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let [text, from, to] = args else {
        return Err(arity_err("replace", "3", args.len()));
    };
    let text = expect_string("replace", 0, text)?;
    let from = expect_string("replace", 1, from)?;
    let to = expect_string("replace", 2, to)?;
    if from.is_empty() {
        return Err(err("replace(): the searched string must not be empty"));
    }
    // Estimate the result size before allocating it.
    let occurrences = text.matches(from).count();
    let estimated = text.len() - occurrences * from.len() + occurrences * to.len();
    let cap = string_cap(limits);
    if estimated > cap {
        return Err(err_limit(format!(
            "replace(): result string would be {estimated} bytes, exceeding the {cap} byte limit"
        )));
    }
    Ok(Value::String(text.replace(from, to)))
}

/// Normalize a possibly negative index into `0..=len`, clamped.
// Safe cast: the result is clamped to 0..=len before conversion to usize.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]
fn clamp_index(index: f64, len: usize, name: &str, position: usize) -> Result<usize, Error> {
    if !index.is_finite() {
        return Err(err(format!(
            "{name}(): argument {} must be a finite number",
            position + 1
        )));
    }
    let len_i = len as i64;
    let idx = index.trunc() as i64;
    let resolved = if idx < 0 { len_i + idx } else { idx };
    Ok(resolved.clamp(0, len_i) as usize)
}

/// `slice(value, start)` / `slice(value, start, end)` for strings
/// (per character) and lists. Negative indexes count from the end;
/// out of range is clamped; `end < start` yields empty.
fn builtin_slice(name: &str, args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let (value, start, end) = match args {
        [value, start] => (value, start, None),
        [value, start, end] => (value, start, Some(end)),
        _ => return Err(arity_err(name, "2 or 3", args.len())),
    };
    let start = expect_number(name, 1, start)?;
    let end = end.map(|e| expect_number(name, 2, e)).transpose()?;
    match value {
        Value::String(s) => {
            let chars: Vec<char> = s.chars().collect();
            let from = clamp_index(start, chars.len(), name, 1)?;
            let to = match end {
                Some(e) => clamp_index(e, chars.len(), name, 2)?,
                None => chars.len(),
            };
            let sliced: String = if from >= to {
                String::new()
            } else {
                chars[from..to].iter().collect()
            };
            Ok(Value::String(sliced))
        }
        Value::List(items) => {
            let from = clamp_index(start, items.len(), name, 1)?;
            let to = match end {
                Some(e) => clamp_index(e, items.len(), name, 2)?,
                None => items.len(),
            };
            check_list_len(to.saturating_sub(from), name, limits)?;
            let sliced = if from >= to {
                Vec::new()
            } else {
                items[from..to].to_vec()
            };
            Ok(Value::List(sliced))
        }
        other => Err(type_err(name, 0, "string or list", other)),
    }
}

fn builtin_keys_values(
    name: &str,
    args: &[Value],
    keys: bool,
    limits: &Limits,
) -> Result<Value, Error> {
    let map = expect_map(name, 0, one_arg(name, args)?)?;
    check_list_len(map.len(), name, limits)?;
    let items = if keys {
        map.keys().cloned().map(Value::String).collect()
    } else {
        map.values().cloned().collect()
    };
    Ok(Value::List(items))
}

/// `push(list, item, ...)` returns a new list with the items appended
/// at the end; the original list is unchanged.
fn builtin_push(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let Some((list, items)) = args.split_first() else {
        return Err(arity_err("push", "at least 2", 0));
    };
    if items.is_empty() {
        return Err(arity_err("push", "at least 2", args.len()));
    }
    let list = expect_list("push", 0, list)?;
    check_list_len(list.len() + items.len(), "push", limits)?;
    let mut out = list.to_vec();
    out.extend(items.iter().cloned());
    Ok(Value::List(out))
}

/// `pop(list)` returns the last element; the list is unchanged.
fn builtin_pop(args: &[Value]) -> Result<Value, Error> {
    let list = expect_list("pop", 0, one_arg("pop", args)?)?;
    list.last()
        .cloned()
        .ok_or_else(|| err("pop(): cannot pop from an empty list"))
}

/// `range(end)`, `range(start, end)`, or `range(start, end, step)`.
/// The end is exclusive. A negative step counts down.
// Safe cast: count is bounded by check_list_len afterwards.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]
fn builtin_range(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let (start, end, step) = match args {
        [end] => (0.0, expect_number("range", 0, end)?, 1.0),
        [start, end] => (
            expect_number("range", 0, start)?,
            expect_number("range", 1, end)?,
            1.0,
        ),
        [start, end, step] => (
            expect_number("range", 0, start)?,
            expect_number("range", 1, end)?,
            expect_number("range", 2, step)?,
        ),
        _ => return Err(arity_err("range", "1, 2, or 3", args.len())),
    };
    if !start.is_finite() || !end.is_finite() || !step.is_finite() {
        return Err(err("range(): arguments must be finite numbers"));
    }
    if step == 0.0 {
        return Err(err("range(): step must not be 0"));
    }
    let span = (end - start) / step;
    let count = if span <= 0.0 { 0 } else { span.ceil() as usize };
    check_list_len(count, "range", limits)?;
    let items: Vec<Value> = (0..count)
        .map(|i| Value::Number(start + step * i as f64))
        .collect();
    if items.iter().any(|item| item.contains_non_finite()) {
        return Err(err("range(): result is outside the finite number range"));
    }
    Ok(Value::List(items))
}

/// `min(a, b, ...)` / `max(a, b, ...)` over numbers, or over one list
/// of numbers: `min([3, 1, 2])`. `NaN` anywhere is an error.
fn builtin_min_max(name: &str, args: &[Value], is_min: bool) -> Result<Value, Error> {
    let numbers: Vec<f64> = match args {
        [Value::List(items)] => items
            .iter()
            .enumerate()
            .map(|(i, v)| expect_number(name, i, v))
            .collect::<Result<_, _>>()?,
        [] => return Err(arity_err(name, "at least 1", 0)),
        _ => args
            .iter()
            .enumerate()
            .map(|(i, v)| expect_number(name, i, v))
            .collect::<Result<_, _>>()?,
    };
    if numbers.is_empty() {
        return Err(err(format!("{name}(): no numbers to compare")));
    }
    if numbers.iter().any(|n| !n.is_finite()) {
        return Err(err(format!(
            "{name}(): non-finite numbers cannot be compared"
        )));
    }
    let best = numbers
        .into_iter()
        .reduce(|a, b| if is_min { a.min(b) } else { a.max(b) })
        .expect("already checked non-empty");
    Ok(Value::Number(best))
}

// ---------------------------------------------------------------------------
// JSON: hand-written parser (the serializer uses Value::to_json)
// ---------------------------------------------------------------------------

/// Simple recursive JSON parser with depth and size limits. Numbers
/// become `f64` (integers above 2^53 lose precision).
struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    limits: &'a Limits,
}

impl JsonParser<'_> {
    fn error(&self, why: &str) -> Error {
        err(format!(
            "json_parse(): invalid JSON at byte {}: {why}",
            self.pos
        ))
    }

    fn skip_ws(&mut self) {
        while matches!(self.bytes.get(self.pos), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect(&mut self, byte: u8, what: &str) -> Result<(), Error> {
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(&format!("expected {what}")))
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<Value, Error> {
        let cap = depth_cap(self.limits);
        if depth > cap {
            return Err(err_limit(format!(
                "json_parse(): nested deeper than {cap} levels"
            )));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(depth),
            Some(b'[') => self.parse_array(depth),
            Some(b'"') => Ok(Value::String(self.parse_string()?)),
            Some(b't') => self.parse_literal("true", Value::Bool(true)),
            Some(b'f') => self.parse_literal("false", Value::Bool(false)),
            Some(b'n') => self.parse_literal("null", Value::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            _ => Err(self.error("expected a value")),
        }
    }

    fn parse_literal(&mut self, literal: &str, value: Value) -> Result<Value, Error> {
        if self.bytes[self.pos..].starts_with(literal.as_bytes()) {
            self.pos += literal.len();
            Ok(value)
        } else {
            Err(self.error(&format!("expected {literal}")))
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<Value, Error> {
        self.expect(b'{', "'{'")?;
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Map(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.error("object key must be a string"));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect(b':', "':' after the object key")?;
            let value = self.parse_value(depth + 1)?;
            // Duplicate keys: the last one wins.
            map.insert(key, value);
            check_list_len(map.len(), "json_parse", self.limits)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Value::Map(map));
                }
                _ => return Err(self.error("expected ',' or '}'")),
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<Value, Error> {
        self.expect(b'[', "'['")?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Value::List(items));
        }
        loop {
            items.push(self.parse_value(depth + 1)?);
            check_list_len(items.len(), "json_parse", self.limits)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Value::List(items));
                }
                _ => return Err(self.error("expected ',' or ']'")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, Error> {
        self.expect(b'"', "string")?;
        let mut out = String::new();
        loop {
            let Some(byte) = self.peek() else {
                return Err(self.error("unterminated string"));
            };
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let Some(escape) = self.peek() else {
                        return Err(self.error("unfinished escape"));
                    };
                    self.pos += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => out.push(self.parse_unicode_escape()?),
                        _ => return Err(self.error("unknown escape")),
                    }
                }
                0x00..=0x1f => {
                    return Err(self.error("control characters must be escaped in strings"));
                }
                _ => {
                    // Copy one whole UTF-8 character from the input (the
                    // input is already &str, so always valid UTF-8).
                    let rest = std::str::from_utf8(&self.bytes[self.pos..])
                        .map_err(|_| self.error("invalid UTF-8"))?;
                    let ch = rest.chars().next().expect("bytes remain");
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u32, Error> {
        let digits = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| self.error("incomplete \\u escape"))?;
        let text = std::str::from_utf8(digits).map_err(|_| self.error("invalid \\u escape"))?;
        let value = u32::from_str_radix(text, 16).map_err(|_| self.error("invalid \\u escape"))?;
        self.pos += 4;
        Ok(value)
    }

    fn parse_unicode_escape(&mut self) -> Result<char, Error> {
        let first = self.parse_hex4()?;
        if (0xd800..0xdc00).contains(&first) {
            // High surrogate: must be followed by \uDC00-\uDFFF.
            if self.bytes[self.pos..].starts_with(b"\\u") {
                self.pos += 2;
                let second = self.parse_hex4()?;
                if (0xdc00..0xe000).contains(&second) {
                    let code = 0x1_0000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                    return char::from_u32(code)
                        .ok_or_else(|| self.error("invalid surrogate pair"));
                }
            }
            return Err(self.error("unpaired high surrogate"));
        }
        if (0xdc00..0xe000).contains(&first) {
            return Err(self.error("unpaired low surrogate"));
        }
        char::from_u32(first).ok_or_else(|| self.error("invalid Unicode code point"))
    }

    fn parse_number(&mut self) -> Result<Value, Error> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        // Integer part: "0" or a non-zero digit followed by digits.
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.error("invalid number")),
        }
        // Fraction part.
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("expected a digit after '.'"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        // Exponent.
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("expected a digit in the exponent"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.error("invalid number"))?;
        let value = text
            .parse::<f64>()
            .map_err(|_| self.error("invalid number"))?;
        if value.is_finite() {
            Ok(Value::Number(value))
        } else {
            Err(self.error("number is outside the finite number range"))
        }
    }
}

fn builtin_json_parse(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let text = expect_string("json_parse", 0, one_arg("json_parse", args)?)?;
    let cap = string_cap(limits);
    if text.len() > cap {
        return Err(err_limit(format!(
            "json_parse(): input of {} bytes exceeds the {cap} byte limit",
            text.len()
        )));
    }
    let mut parser = JsonParser {
        bytes: text.as_bytes(),
        pos: 0,
        limits,
    };
    let value = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != text.len() {
        return Err(parser.error("trailing text after the JSON value"));
    }
    Ok(value)
}

/// Check a value is fit for JSON before serializing: non-finite
/// numbers (`NaN`/infinity) are a clear error here, not silently
/// `null` as in [`Value::to_json`]; depth is bounded too.
fn check_jsonable(value: &Value, depth: usize, limits: &Limits) -> Result<(), Error> {
    let cap = depth_cap(limits);
    if depth > cap {
        return Err(err_limit(format!(
            "json_stringify(): nested deeper than {cap} levels"
        )));
    }
    match value {
        Value::Number(n) if !n.is_finite() => Err(err(format!(
            "json_stringify(): {n} cannot be represented in JSON"
        ))),
        Value::List(items) => items
            .iter()
            .try_for_each(|item| check_jsonable(item, depth + 1, limits)),
        Value::Map(map) => map
            .values()
            .try_for_each(|item| check_jsonable(item, depth + 1, limits)),
        _ => Ok(()),
    }
}

fn builtin_json_stringify(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let value = one_arg("json_stringify", args)?;
    check_jsonable(value, 0, limits)?;
    // Rendering stops at the limit instead of rendering a huge value
    // in full only to reject it afterwards.
    let cap = string_cap(limits);
    value.to_json_capped(cap).map(Value::String).ok_or_else(|| {
        err_limit(format!(
            "json_stringify(): result string exceeds the {cap} byte limit"
        ))
    })
}

enum PathSegment {
    Key(String),
    Index(usize),
}

/// Parse a `json_get` path such as `$.a.b[0]`, `a.b[0]`, `$["a b"]`,
/// or just `$` (the whole value). A key after a dot runs to the next
/// `.` or `[`; a key in brackets may be quoted with `'` or `"`.
fn parse_json_path(path: &str) -> Result<Vec<PathSegment>, Error> {
    let bad = |why: &str| err(format!("json_get(): invalid path {path:?}: {why}"));
    let chars: Vec<char> = path.chars().collect();
    let mut i = 0;
    if chars.first() == Some(&'$') {
        i = 1;
    }
    let mut segments = Vec::new();
    while i < chars.len() {
        match chars[i] {
            '.' => {
                i += 1;
                let start = i;
                while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                    i += 1;
                }
                if i == start {
                    return Err(bad("empty key after '.'"));
                }
                segments.push(PathSegment::Key(chars[start..i].iter().collect()));
            }
            '[' => {
                i += 1;
                match chars.get(i) {
                    Some(quote @ ('"' | '\'')) => {
                        let quote = *quote;
                        i += 1;
                        let start = i;
                        while i < chars.len() && chars[i] != quote {
                            i += 1;
                        }
                        if i >= chars.len() {
                            return Err(bad("unterminated quoted key"));
                        }
                        segments.push(PathSegment::Key(chars[start..i].iter().collect()));
                        i += 1; // closing quote
                    }
                    Some(_) => {
                        let start = i;
                        while i < chars.len() && chars[i].is_ascii_digit() {
                            i += 1;
                        }
                        if i == start {
                            return Err(bad("expected an index or quoted key in '[]'"));
                        }
                        let digits: String = chars[start..i].iter().collect();
                        let index: usize = digits.parse().map_err(|_| bad("index too large"))?;
                        segments.push(PathSegment::Index(index));
                    }
                    None => return Err(bad("unterminated '['")),
                }
                if chars.get(i) != Some(&']') {
                    return Err(bad("expected ']'"));
                }
                i += 1;
            }
            _ if segments.is_empty() && i == usize::from(chars.first() == Some(&'$')) => {
                // Plain leading key: "a.b[0]" without the "$." prefix.
                let start = i;
                while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                    i += 1;
                }
                segments.push(PathSegment::Key(chars[start..i].iter().collect()));
            }
            _ => return Err(bad("expected '.' or '['")),
        }
    }
    Ok(segments)
}

/// `json_get(value, path)`: walk `path` (e.g. `"$.a.b[0]"` or
/// `"user.id"`) into a map/list, or a JSON string (parsed first). A
/// missing key, an out-of-range index, or stepping into a scalar
/// yields `null`; only a malformed path / unparseable JSON errors.
fn builtin_json_get(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let [value, path] = args else {
        return Err(arity_err("json_get", "2", args.len()));
    };
    let segments = parse_json_path(expect_string("json_get", 1, path)?)?;
    let owned;
    let mut current = if matches!(value, Value::String(_)) {
        owned = builtin_json_parse(std::slice::from_ref(value), limits)?;
        &owned
    } else {
        value
    };
    for segment in &segments {
        current = match (segment, current) {
            (PathSegment::Key(key), Value::Map(map)) => match map.get(key) {
                Some(next) => next,
                None => return Ok(Value::Null),
            },
            (PathSegment::Index(index), Value::List(items)) => match items.get(*index) {
                Some(next) => next,
                None => return Ok(Value::Null),
            },
            // A numeric string key also indexes a list, and a numeric
            // bracket segment reads the map key "0", "1", etc.
            (PathSegment::Key(key), Value::List(items)) => {
                match key.parse::<usize>().ok().and_then(|idx| items.get(idx)) {
                    Some(next) => next,
                    None => return Ok(Value::Null),
                }
            }
            (PathSegment::Index(index), Value::Map(map)) => match map.get(&index.to_string()) {
                Some(next) => next,
                None => return Ok(Value::Null),
            },
            _ => return Ok(Value::Null),
        };
    }
    Ok(current.clone())
}

// ---------------------------------------------------------------------------
// Time
// ---------------------------------------------------------------------------

fn builtin_now_ms(args: &[Value]) -> Result<Value, Error> {
    no_args("now_ms", args)?;
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| err("now_ms(): system clock is before the Unix epoch"))?;
    Ok(Value::Number(elapsed.as_millis() as f64))
}

/// Inverse of days-from-civil (Howard Hinnant's algorithm): turn a
/// day count since 1970-01-01 into (year, month, day). Pure
/// arithmetic, so no date library is needed.
// Safe cast: the algorithm's day/month are always in [1, 31]/[1, 12].
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097); // [0, 146096]
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153; // [0, 11], March = 0
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32; // [1, 31]
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32; // [1, 12]
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// `date_format(epoch_ms)` shows UTC as `YYYY-MM-DD HH:mm:ss`.
/// `date_format(epoch_ms, format)` replaces the tokens `YYYY`, `MM`,
/// `DD`, `HH`, `mm`, `ss` (month `MM` vs minute `mm`) in `format`;
/// other characters are copied as-is.
// Safe cast: ms is checked within the year 0000-9999 range above.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]
fn builtin_date_format(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let (ms_value, format) = match args {
        [ms] => (ms, "YYYY-MM-DD HH:mm:ss"),
        [ms, format] => (ms, expect_string("date_format", 1, format)?),
        _ => return Err(arity_err("date_format", "1 or 2", args.len())),
    };
    let ms = expect_number("date_format", 0, ms_value)?;
    // Supported range: 0000-01-01T00:00:00Z ..= 9999-12-31T23:59:59.999Z.
    if !ms.is_finite() || !(-62_167_219_200_000.0..=253_402_300_799_999.0).contains(&ms) {
        return Err(err(
            "date_format(): epoch milliseconds outside the supported range (years 0000-9999)",
        ));
    }
    let total_seconds = (ms as i64).div_euclid(1000);
    let days = total_seconds.div_euclid(86_400);
    let second_of_day = total_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = second_of_day / 3600;
    let minute = (second_of_day % 3600) / 60;
    let second = second_of_day % 60;

    let mut out = String::with_capacity(format.len() + 16);
    let mut rest = format;
    while !rest.is_empty() {
        let rendered = if let Some(r) = rest.strip_prefix("YYYY") {
            rest = r;
            Some(format!("{year:04}"))
        } else if let Some(r) = rest.strip_prefix("MM") {
            rest = r;
            Some(format!("{month:02}"))
        } else if let Some(r) = rest.strip_prefix("DD") {
            rest = r;
            Some(format!("{day:02}"))
        } else if let Some(r) = rest.strip_prefix("HH") {
            rest = r;
            Some(format!("{hour:02}"))
        } else if let Some(r) = rest.strip_prefix("mm") {
            rest = r;
            Some(format!("{minute:02}"))
        } else if let Some(r) = rest.strip_prefix("ss") {
            rest = r;
            Some(format!("{second:02}"))
        } else {
            None
        };
        match rendered {
            Some(text) => out.push_str(&text),
            None => {
                let ch = rest.chars().next().expect("rest not empty");
                out.push(ch);
                rest = &rest[ch.len_utf8()..];
            }
        }
    }
    check_string_len(out, "date_format", limits).map(Value::String)
}

// ---------------------------------------------------------------------------
// Regex
// ---------------------------------------------------------------------------

fn compile_regex(name: &str, pattern: &str) -> Result<regex::Regex, Error> {
    if pattern.len() > MAX_REGEX_PATTERN_BYTES {
        return Err(err_limit(format!(
            "{name}(): pattern of {} bytes exceeds the {MAX_REGEX_PATTERN_BYTES} byte limit",
            pattern.len()
        )));
    }
    regex::RegexBuilder::new(pattern)
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .build()
        .map_err(|e| err(format!("{name}(): invalid regular expression: {e}")))
}

fn regex_text_pattern<'a>(name: &str, args: &'a [Value]) -> Result<(&'a str, regex::Regex), Error> {
    let [text, pattern] = args else {
        return Err(arity_err(name, "2", args.len()));
    };
    let text = expect_string(name, 0, text)?;
    let pattern = expect_string(name, 1, pattern)?;
    Ok((text, compile_regex(name, pattern)?))
}

/// `regex_match(text, pattern)` — true when the pattern matches
/// anywhere in the text (anchor with `^...$` for a full match).
fn builtin_regex_match(args: &[Value]) -> Result<Value, Error> {
    let (text, regex) = regex_text_pattern("regex_match", args)?;
    Ok(Value::Bool(regex.is_match(text)))
}

/// `regex_replace(text, pattern, replacement)` — the replacement is
/// literal text; `$` has no special meaning.
fn builtin_regex_replace(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let [text, pattern, replacement] = args else {
        return Err(arity_err("regex_replace", "3", args.len()));
    };
    let text = expect_string("regex_replace", 0, text)?;
    let regex = compile_regex("regex_replace", expect_string("regex_replace", 1, pattern)?)?;
    let replacement = expect_string("regex_replace", 2, replacement)?;
    // Rough estimate before replacing: every match becomes the
    // replacement, so the result is no larger than the text plus one
    // replacement per match.
    let cap = string_cap(limits);
    let matches = regex.find_iter(text).count();
    let estimated = text
        .len()
        .saturating_add(matches.saturating_mul(replacement.len()));
    if estimated > cap {
        return Err(err_limit(format!(
            "regex_replace(): result string would be about {estimated} bytes, \
             exceeding the {cap} byte limit"
        )));
    }
    let replaced = regex.replace_all(text, regex::NoExpand(replacement));
    check_string_len(replaced.into_owned(), "regex_replace", limits).map(Value::String)
}

/// `regex_find_all(text, pattern)` — list of all full matches, in order.
fn builtin_regex_find_all(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let (text, regex) = regex_text_pattern("regex_find_all", args)?;
    let cap = list_cap(limits);
    let mut matches = Vec::new();
    for found in regex.find_iter(text) {
        if matches.len() >= cap {
            return Err(err_limit(format!(
                "regex_find_all(): more than {cap} matches"
            )));
        }
        matches.push(Value::String(found.as_str().to_string()));
    }
    Ok(Value::List(matches))
}

// ---------------------------------------------------------------------------
// Encoding / crypto
// ---------------------------------------------------------------------------

fn to_hex(bytes: impl IntoIterator<Item = u8>) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::new();
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    to_hex(Sha256::digest(data))
}

/// HMAC-SHA256 (RFC 2104) built directly on SHA-256 so no extra crate
/// is needed: a key longer than the 64-byte block is hashed first,
/// then padded with the inner/outer pad bytes.
fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        key_block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(key_block.map(|b| b ^ 0x36));
    inner.update(message);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(key_block.map(|b| b ^ 0x5c));
    outer.update(inner_hash);
    to_hex(outer.finalize())
}

fn builtin_hmac(args: &[Value]) -> Result<Value, Error> {
    let (key, message) = string_pair("hmac_sha256_hex", args)?;
    Ok(Value::String(hmac_sha256_hex(
        key.as_bytes(),
        message.as_bytes(),
    )))
}

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(BASE64_ALPHABET[(b[0] >> 2) as usize] as char);
        out.push(BASE64_ALPHABET[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            BASE64_ALPHABET[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64_ALPHABET[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Decode standard base64; trailing `=` padding may be present or
/// not, edge whitespace is ignored. Any other character is an error.
fn base64_decode(text: &str) -> Result<Vec<u8>, Error> {
    let invalid = || err("base64_decode(): invalid base64");
    let trimmed = text.trim().trim_end_matches('=');
    if trimmed.len() % 4 == 1 {
        return Err(invalid());
    }
    let value_of = |byte: u8| -> Result<u8, Error> {
        match byte {
            b'A'..=b'Z' => Ok(byte - b'A'),
            b'a'..=b'z' => Ok(byte - b'a' + 26),
            b'0'..=b'9' => Ok(byte - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(invalid()),
        }
    };
    let mut out = Vec::with_capacity(trimmed.len() / 4 * 3 + 3);
    for chunk in trimmed.as_bytes().chunks(4) {
        let mut vals = [0u8; 4];
        for (slot, byte) in vals.iter_mut().zip(chunk) {
            *slot = value_of(*byte)?;
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if chunk.len() > 2 {
            out.push(((vals[1] & 0x0f) << 4) | (vals[2] >> 2));
        }
        if chunk.len() > 3 {
            out.push(((vals[2] & 0x03) << 6) | vals[3]);
        }
    }
    Ok(out)
}

fn builtin_base64_encode(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let text = one_string("base64_encode", args)?;
    check_string_len(base64_encode(text.as_bytes()), "base64_encode", limits).map(Value::String)
}

fn builtin_base64_decode(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let text = one_string("base64_decode", args)?;
    let bytes = base64_decode(&text)?;
    let decoded = String::from_utf8(bytes)
        .map_err(|_| err("base64_decode(): decoded bytes are not valid UTF-8"))?;
    check_string_len(decoded, "base64_decode", limits).map(Value::String)
}

/// Percent-encode everything except the RFC 3986 unreserved set
/// (`A-Z a-z 0-9 - _ . ~`); a space becomes `%20`, never `+`.
fn url_encode(text: &str) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push('%');
                out.push(DIGITS[(byte >> 4) as usize] as char);
                out.push(DIGITS[(byte & 0x0f) as usize] as char);
            }
        }
    }
    out
}

/// Decode `%XX` escapes; `+` becomes a space (query-string form
/// encoding). A malformed escape and non-UTF-8 results are errors.
fn url_decode(text: &str) -> Result<String, Error> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = bytes
                    .get(i + 1..i + 3)
                    .ok_or_else(|| err("url_decode(): incomplete '%' escape"))?;
                let hex = std::str::from_utf8(hex)
                    .map_err(|_| err("url_decode(): invalid '%' escape"))?;
                let byte = u8::from_str_radix(hex, 16)
                    .map_err(|_| err(format!("url_decode(): invalid '%' escape: %{hex}")))?;
                out.push(byte);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| err("url_decode(): decoded bytes are not valid UTF-8"))
}

// ---------------------------------------------------------------------------
// Assertion
// ---------------------------------------------------------------------------

/// Shorten a value's display form for assertion messages.
fn brief(value: &Value) -> String {
    // Bounded render: assertion messages do not render huge values.
    let text = value.display_capped(800);
    if text.chars().count() > 200 {
        let head: String = text.chars().take(200).collect();
        format!("{head}...")
    } else {
        text
    }
}

fn assertion_message(args: &[Value], position: usize, default: String) -> Result<String, Error> {
    match args.get(position) {
        None => Ok(default),
        Some(message) => Ok(expect_string("assert", position, message)?.to_string()),
    }
}

/// `assert(condition)` / `assert(condition, message)` — returns
/// `true` when the condition is true by language truthiness, otherwise
/// errors.
fn builtin_assert(args: &[Value]) -> Result<Value, Error> {
    let Some(condition) = args.first() else {
        return Err(arity_err("assert", "1 or 2", 0));
    };
    if args.len() > 2 {
        return Err(arity_err("assert", "1 or 2", args.len()));
    }
    if condition.is_truthy() {
        Ok(Value::Bool(true))
    } else {
        Err(err(assertion_message(
            args,
            1,
            format!("assertion failed: {} is not true", brief(condition)),
        )?))
    }
}

/// `assert_eq(actual, expected[, message])` and its inverse `assert_ne`.
fn builtin_assert_eq(name: &str, args: &[Value], expect_equal: bool) -> Result<Value, Error> {
    if !(2..=3).contains(&args.len()) {
        return Err(arity_err(name, "2 or 3", args.len()));
    }
    let (actual, expected) = (&args[0], &args[1]);
    if values_equal(actual, expected) == expect_equal {
        Ok(Value::Bool(true))
    } else {
        let default = if expect_equal {
            format!(
                "assertion failed: expected {}, got {}",
                brief(expected),
                brief(actual)
            )
        } else {
            format!(
                "assertion failed: expected a value different from {}",
                brief(expected)
            )
        };
        Err(err(assertion_message(args, 2, default)?))
    }
}

/// `assert_contains(container, needle[, message])` — the containment
/// rules are the same as `contains`.
fn builtin_assert_contains(args: &[Value]) -> Result<Value, Error> {
    if !(2..=3).contains(&args.len()) {
        return Err(arity_err("assert_contains", "2 or 3", args.len()));
    }
    if contains(&args[0], &args[1])? {
        Ok(Value::Bool(true))
    } else {
        let default = format!(
            "assertion failed: {} does not contain {}",
            brief(&args[0]),
            brief(&args[1])
        );
        Err(err(assertion_message(args, 2, default)?))
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: &[Value]) -> Value {
        call_builtin(name, args)
            .unwrap_or_else(|| panic!("{name} should be a builtin"))
            .unwrap_or_else(|e| panic!("{name} should succeed: {}", e.message()))
    }

    fn call_err(name: &str, args: &[Value]) -> String {
        match call_builtin(name, args) {
            Some(Err(e)) => e.message().to_string(),
            Some(Ok(v)) => panic!("{name} should fail, got {}", v.display()),
            None => panic!("{name} should be a builtin"),
        }
    }

    fn s(text: &str) -> Value {
        Value::String(text.to_string())
    }

    fn n(number: f64) -> Value {
        Value::Number(number)
    }

    fn list(items: Vec<Value>) -> Value {
        Value::List(items)
    }

    fn map(pairs: &[(&str, Value)]) -> Value {
        Value::Map(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }

    #[test]
    fn unknown_name_is_none_and_names_are_sorted() {
        assert!(call_builtin("bogus_builtin", &[]).is_none());
        assert!(!is_builtin("bogus_builtin"));
        let mut sorted = BUILTIN_NAMES.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, BUILTIN_NAMES);
        for name in BUILTIN_NAMES {
            assert!(is_builtin(name), "{name}");
        }
    }

    #[test]
    fn len_str_num_bool_type_of() {
        assert_eq!(call("len", &[s("héllo")]), n(5.0));
        assert_eq!(call("len", &[list(vec![n(1.0), n(2.0)])]), n(2.0));
        assert_eq!(call("len", &[map(&[("a", n(1.0))])]), n(1.0));
        assert!(call_err("len", &[n(3.0)]).contains("must be string, list, or map"));

        assert_eq!(call("str", &[n(3.0)]), s("3"));
        assert_eq!(call("str", &[n(2.5)]), s("2.5"));
        assert_eq!(call("str", &[Value::Null]), s("null"));
        assert_eq!(call("str", &[Value::Bool(true)]), s("true"));
        // Core display: JSON-like list with a space after the comma.
        assert_eq!(call("str", &[list(vec![n(1.0), s("a")])]), s("[1, \"a\"]"));

        assert_eq!(call("num", &[s(" 42.5 ")]), n(42.5));
        assert_eq!(call("num", &[Value::Bool(true)]), n(1.0));
        assert!(call_err("num", &[s("abc")]).contains("cannot be parsed"));
        assert!(call_err("num", &[Value::Null]).contains("must be number"));

        // Truthiness follows the core language: empty list and "false" are true.
        assert_eq!(call("bool", &[s("false")]), Value::Bool(true));
        assert_eq!(call("bool", &[s("")]), Value::Bool(false));
        assert_eq!(call("bool", &[n(0.0)]), Value::Bool(false));
        assert_eq!(call("bool", &[list(vec![])]), Value::Bool(true));
        assert_eq!(call("bool", &[Value::Null]), Value::Bool(false));

        assert_eq!(call("type_of", &[Value::Null]), s("null"));
        assert_eq!(call("type_of", &[map(&[])]), s("map"));
        assert_eq!(call("type_of", &[n(1.0)]), s("number"));
    }

    #[test]
    fn caller_limits_are_forwarded_to_stdlib() {
        // Small caller limits win over the default constants.
        let limits = Limits {
            max_string_len: 4,
            max_collection_len: 2,
            max_value_depth: 2,
            ..Limits::default()
        };
        for (name, args) in [
            ("upper", vec![s("abcde")]),
            ("join", vec![Value::List(vec![s("abc"), s("def")])]),
            ("str", vec![Value::List(vec![n(1.0), n(2.0), n(3.0)])]),
            ("range", vec![n(10.0)]),
            ("split", vec![s("a b c d")]),
            ("json_stringify", vec![s("abcde")]),
            ("json_parse", vec![s("[1,2,3]")]),
            ("json_parse", vec![s("[[[1]]]")]),
            ("regex_find_all", vec![s("aaa"), s("a")]),
        ] {
            let result = call_builtin_with_limits(name, &args, &limits)
                .unwrap_or_else(|| panic!("{name} should be a builtin"));
            assert!(result.is_err(), "{name} must hit the caller limit");
        }
        // Non-finite numbers never become values.
        assert!(call_err("num", &[s("inf")]).contains("finite"));
        assert!(call_err("num", &[s("NaN")]).contains("finite"));
        assert!(call_err("json_parse", &[s("1e999")]).contains("finite"));
    }

    #[test]
    fn print_log_test_set_var_are_not_builtins() {
        // Outward effects (log/test/set_var) must reach the Host, so
        // these names must not be handled as builtins here.
        for name in ["print", "log", "test", "set_var", "get_var"] {
            assert!(!is_builtin(name), "{name} must not be a builtin");
            assert!(call_builtin(name, &[]).is_none());
        }
    }

    #[test]
    fn builtin_string() {
        assert_eq!(call("upper", &[s("héllo")]), s("HÉLLO"));
        assert_eq!(call("lower", &[s("HÉLLO")]), s("héllo"));
        assert_eq!(call("trim", &[s("  x \n")]), s("x"));
        assert_eq!(call("contains", &[s("hello"), s("ell")]), Value::Bool(true));
        assert_eq!(
            call("starts_with", &[s("hello"), s("he")]),
            Value::Bool(true)
        );
        assert_eq!(call("ends_with", &[s("hello"), s("lo")]), Value::Bool(true));
        assert_eq!(
            call("split", &[s("a,b,,c"), s(",")]),
            list(vec![s("a"), s("b"), s(""), s("c")])
        );
        assert_eq!(
            call("split", &[s(" a  b\tc ")]),
            list(vec![s("a"), s("b"), s("c")])
        );
        assert_eq!(call("split", &[s("ab"), s("")]), list(vec![s("a"), s("b")]));
        assert_eq!(
            call("join", &[list(vec![s("a"), n(1.0)]), s("-")]),
            s("a-1")
        );
        assert_eq!(call("join", &[list(vec![s("a"), s("b")])]), s("ab"));
        assert_eq!(call("replace", &[s("aaa"), s("a"), s("bb")]), s("bbbbbb"));
        assert!(call_err("replace", &[s("aaa"), s(""), s("b")]).contains("must not be empty"));
    }

    #[test]
    fn slice_string_and_list() {
        assert_eq!(call("slice", &[s("héllo"), n(1.0), n(3.0)]), s("él"));
        assert_eq!(call("slice", &[s("hello"), n(-2.0)]), s("lo"));
        assert_eq!(call("substring", &[s("hello"), n(3.0), n(1.0)]), s(""));
        assert_eq!(call("slice", &[s("hello"), n(0.0), n(99.0)]), s("hello"));
        assert_eq!(
            call("slice", &[list(vec![n(1.0), n(2.0), n(3.0)]), n(1.0)]),
            list(vec![n(2.0), n(3.0)])
        );
    }

    #[test]
    fn builtin_collections() {
        let m = map(&[("b", n(2.0)), ("a", n(1.0))]);
        assert_eq!(
            call("keys", std::slice::from_ref(&m)),
            list(vec![s("a"), s("b")])
        );
        assert_eq!(call("values", &[m]), list(vec![n(1.0), n(2.0)]));
        assert_eq!(
            call(
                "contains",
                &[list(vec![n(1.0), list(vec![s("x")])]), list(vec![s("x")])]
            ),
            Value::Bool(true)
        );
        assert_eq!(
            call("contains", &[map(&[("a", n(1.0))]), s("a")]),
            Value::Bool(true)
        );
        // push does not mutate its argument.
        let original = list(vec![n(1.0)]);
        assert_eq!(
            call("push", &[original.clone(), n(2.0), n(3.0)]),
            list(vec![n(1.0), n(2.0), n(3.0)])
        );
        assert_eq!(original, list(vec![n(1.0)]));
        assert_eq!(call("pop", &[list(vec![n(1.0), n(2.0)])]), n(2.0));
        assert!(call_err("pop", &[list(vec![])]).contains("empty list"));
    }

    #[test]
    fn range_and_number_builtins() {
        assert_eq!(call("range", &[n(3.0)]), list(vec![n(0.0), n(1.0), n(2.0)]));
        assert_eq!(
            call("range", &[n(1.0), n(7.0), n(2.0)]),
            list(vec![n(1.0), n(3.0), n(5.0)])
        );
        assert_eq!(
            call("range", &[n(3.0), n(0.0), n(-1.0)]),
            list(vec![n(3.0), n(2.0), n(1.0)])
        );
        assert_eq!(call("range", &[n(0.0)]), list(vec![]));
        assert!(call_err("range", &[n(0.0), n(3.0), n(0.0)]).contains("step"));
        assert!(call_err("range", &[n(1e9)]).contains("exceeding the"));

        assert_eq!(call("abs", &[n(-2.5)]), n(2.5));
        assert_eq!(call("floor", &[n(2.9)]), n(2.0));
        assert_eq!(call("ceil", &[n(2.1)]), n(3.0));
        assert_eq!(call("round", &[n(2.5)]), n(3.0));
        assert_eq!(call("round", &[n(-2.5)]), n(-3.0));
        assert_eq!(call("min", &[n(3.0), n(1.0), n(2.0)]), n(1.0));
        assert_eq!(call("max", &[list(vec![n(3.0), n(9.0)])]), n(9.0));
        assert!(call_err("min", &[list(vec![])]).contains("no numbers"));
        assert!(call_err("max", &[n(f64::NAN)]).contains("non-finite"));
    }

    #[test]
    fn builtin_json() {
        let parsed = call("json_parse", &[s(r#"{"a":{"b":[10,20]},"c":null}"#)]);
        assert_eq!(
            parsed,
            map(&[
                ("a", map(&[("b", list(vec![n(10.0), n(20.0)]))])),
                ("c", Value::Null),
            ])
        );
        assert_eq!(
            call("json_stringify", &[map(&[("b", n(2.0)), ("a", s("x"))])]),
            s(r#"{"a":"x","b":2}"#)
        );
        assert!(call_err("json_parse", &[s("{oops")]).contains("invalid JSON"));
        assert!(call_err("json_parse", &[s("[1,]")]).contains("invalid JSON"));
        assert!(call_err("json_parse", &[s("01")]).contains("trailing text"));
        assert!(call_err("json_parse", &[s(r#""\ud800""#)]).contains("surrogate"));
        assert!(call_err("json_stringify", &[n(f64::INFINITY)]).contains("cannot be represented"));
        // Escapes and surrogate pairs.
        assert_eq!(call("json_parse", &[s(r#""a\nbé""#)]), s("a\nbé"));
        assert_eq!(call("json_parse", &[s(r#""\ud83d\ude00""#)]), s("😀"));
        assert_eq!(call("json_parse", &[s("-1.5e2")]), n(-150.0));
        assert_eq!(call("json_parse", &[s(" true ")]), Value::Bool(true));
        // Round-trip.
        let value = map(&[("x", list(vec![n(1.0), s("y"), Value::Null]))]);
        let text = call("json_stringify", std::slice::from_ref(&value));
        assert_eq!(call("json_parse", &[text]), value);
    }

    #[test]
    fn json_get_path() {
        let parsed = call(
            "json_parse",
            &[s(r#"{"a":{"b":[10,20]},"user":{"id":42}}"#)],
        );
        assert_eq!(call("json_get", &[parsed.clone(), s("$.a.b[1]")]), n(20.0));
        assert_eq!(call("json_get", &[parsed.clone(), s("a.b[0]")]), n(10.0));
        assert_eq!(call("json_get", &[parsed.clone(), s("user.id")]), n(42.0));
        assert_eq!(
            call("json_get", &[parsed.clone(), s("$.missing.inner")]),
            Value::Null
        );
        assert_eq!(
            call("json_get", &[parsed.clone(), s("$.a.b[9]")]),
            Value::Null
        );
        assert_eq!(call("json_get", &[parsed.clone(), s("$")]), parsed);
        // A JSON string is parsed on the way in.
        assert_eq!(call("json_get", &[s(r#"{"a":1}"#), s("$.a")]), n(1.0));
        assert_eq!(
            call("json_get", &[map(&[("a b", n(7.0))]), s("$[\"a b\"]")]),
            n(7.0)
        );
        assert!(call_err("json_get", &[map(&[]), s("$.a[")]).contains("invalid path"));
        assert!(call_err("json_get", &[map(&[]), s("$..a")]).contains("invalid path"));
    }

    #[test]
    fn builtin_time() {
        let Value::Number(ms) = call("now_ms", &[]) else {
            panic!("now_ms must return a number")
        };
        assert!(ms > 1_700_000_000_000.0, "now_ms looks wrong: {ms}");

        assert_eq!(call("date_format", &[n(0.0)]), s("1970-01-01 00:00:00"));
        // 2024-02-29T12:34:56Z (leap day).
        assert_eq!(
            call("date_format", &[n(1_709_210_096_000.0)]),
            s("2024-02-29 12:34:56")
        );
        assert_eq!(
            call(
                "date_format",
                &[n(1_709_210_096_000.0), s("DD/MM/YYYY HH:mm")]
            ),
            s("29/02/2024 12:34")
        );
        // One second before the epoch.
        assert_eq!(call("date_format", &[n(-1000.0)]), s("1969-12-31 23:59:59"));
        assert!(call_err("date_format", &[n(1e18)]).contains("outside the supported range"));
    }

    #[test]
    fn builtin_regex() {
        assert_eq!(
            call("regex_match", &[s("abc123"), s(r"^\w+\d+$")]),
            Value::Bool(true)
        );
        assert_eq!(
            call("regex_match", &[s("abc"), s(r"\d")]),
            Value::Bool(false)
        );
        // Literal replacement: "$1" stays "$1".
        assert_eq!(
            call("regex_replace", &[s("a1b2"), s(r"\d"), s("$1")]),
            s("a$1b$1")
        );
        assert_eq!(
            call("regex_find_all", &[s("a1 b22 c333"), s(r"\d+")]),
            list(vec![s("1"), s("22"), s("333")])
        );
        assert!(call_err("regex_match", &[s("x"), s("(")]).contains("invalid"));
    }

    #[test]
    fn builtin_encoding_and_crypto() {
        assert_eq!(
            call("sha256_hex", &[s("abc")]),
            s("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        // RFC 4231 test case 2.
        assert_eq!(
            call(
                "hmac_sha256_hex",
                &[s("Jefe"), s("what do ya want for nothing?")]
            ),
            s("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")
        );
        // A key longer than the 64-byte block is hashed first.
        assert_eq!(
            call("hmac_sha256_hex", &[s(&"k".repeat(100)), s("msg")]),
            s("bd56a1782c2830e8abc6ed866a57a1230661e650b84c62f7ee3accc5fa5af491")
        );

        assert_eq!(call("base64_encode", &[s("héllo")]), s("aMOpbGxv"));
        assert_eq!(call("base64_encode", &[s("")]), s(""));
        assert_eq!(call("base64_encode", &[s("f")]), s("Zg=="));
        assert_eq!(call("base64_encode", &[s("fo")]), s("Zm8="));
        assert_eq!(call("base64_decode", &[s("aMOpbGxv")]), s("héllo"));
        assert_eq!(call("base64_decode", &[s("Zg")]), s("f")); // without padding
        assert!(call_err("base64_decode", &[s("!!!")]).contains("invalid"));
        assert!(call_err("base64_decode", &[s("Z")]).contains("invalid"));

        assert_eq!(
            call("url_encode", &[s("a b&c/dé")]),
            s("a%20b%26c%2Fd%C3%A9")
        );
        assert_eq!(
            call("url_decode", &[s("a%20b%26c%2Fd%C3%A9")]),
            s("a b&c/dé")
        );
        assert_eq!(call("url_decode", &[s("a+b")]), s("a b"));
        assert!(call_err("url_decode", &[s("%zz")]).contains("invalid"));
        assert!(call_err("url_decode", &[s("%4")]).contains("incomplete"));

        let Value::String(uuid) = call("uuid", &[]) else {
            panic!("uuid must return a string")
        };
        assert_eq!(uuid.len(), 36);
        assert_eq!(uuid.matches('-').count(), 4);
        assert_ne!(uuid, call("uuid", &[]).display());
        let Value::String(random_id) = call("random_id", &[]) else {
            panic!("random_id must return a string")
        };
        assert_eq!(random_id.len(), 32);
        assert!(random_id.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn builtin_assertion() {
        assert_eq!(call("assert", &[Value::Bool(true)]), Value::Bool(true));
        assert!(call_err("assert", &[n(0.0)]).contains("assertion failed"));
        assert_eq!(
            call_err("assert", &[Value::Bool(false), s("custom")]),
            "custom"
        );
        assert_eq!(
            call("assert_eq", &[list(vec![n(1.0)]), list(vec![n(1.0)])]),
            Value::Bool(true)
        );
        assert!(call_err("assert_eq", &[n(1.0), n(2.0)]).contains("expected 2, got 1"));
        assert_eq!(call("assert_ne", &[n(1.0), n(2.0)]), Value::Bool(true));
        assert!(call_err("assert_ne", &[s("a"), s("a")]).contains("different from"));
        assert_eq!(
            call("assert_contains", &[s("hello"), s("ell")]),
            Value::Bool(true)
        );
        assert!(call_err("assert_contains", &[s("hello"), s("z")]).contains("does not contain"));
    }

    #[test]
    fn argument_and_size_limits() {
        assert!(call_err("len", &[]).contains("needs 1 arguments, 0 given"));
        assert!(call_err("upper", &[s("a"), s("b")]).contains("needs 1"));
        assert!(call_err("now_ms", &[n(1.0)]).contains("needs 0"));
        assert!(call_err("push", &[list(vec![])]).contains("at least 2"));

        // replace() refuses to build a string past the limit.
        let big = "a".repeat(10_000);
        let replacement = "b".repeat(10_000);
        assert!(call_err("replace", &[s(&big), s("a"), s(&replacement)]).contains("exceeding the"));
        // join() too.
        let items = list(vec![s(&"x".repeat(600_000)), s(&"y".repeat(600_000))]);
        assert!(call_err("join", &[items]).contains("exceeding the"));
        // Limit errors have the Limit category.
        let Some(Err(e)) = call_builtin("range", &[n(1e9)]) else {
            panic!("huge range must error")
        };
        assert_eq!(e.kind(), ErrorKind::Limit);
    }
}
