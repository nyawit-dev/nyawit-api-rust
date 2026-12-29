//! Fungsi builtin bahasa skrip Nyawit (clean-room).
//!
//! Interpreter inti meneruskan panggilan fungsi yang tidak dikenal ke sini:
//!
//! ```ignore
//! match stdlib::call_builtin(name, args) {
//!     Some(result) => result,           // builtin dikenal
//!     None => Err(/* nama tak dikenal */), // inti yang menentukan error
//! }
//! ```
//!
//! Error yang dibuat di sini tidak membawa posisi; interpreter mengisinya
//! lewat `Error::with_position_if_missing` seperti error host.
//!
//! # Semantik yang perlu diketahui
//!
//! * Nilai diperlakukan tidak berubah (immutable): `push` mengembalikan
//!   list **baru** dan `pop` mengembalikan elemen terakhir (sisa list
//!   bisa diambil dengan `slice(list, 0, -1)`). Tidak ada builtin yang
//!   mengubah argumennya.
//! * Urutan argumen subjek-dulu: `contains(teks, dicari)`,
//!   `regex_match(teks, pola)`, `join(list, pemisah)`,
//!   `hmac_sha256_hex(kunci, pesan)`.
//! * `print` / `log` / `test` / `set_var` **bukan** builtin: nama-nama
//!   itu diteruskan interpreter ke [`crate::Host`] agar efeknya (log ke
//!   Console, hasil test, variabel tersimpan) sampai ke aplikasi,
//!   tidak tertelan di sini.
//! * `bool()` dan `assert()` mengikuti kebenaran bahasa inti
//!   ([`Value::is_truthy`]): hanya `null`, `false`, `0`/`NaN`, dan string
//!   kosong yang salah; list/map kosong dan string `"false"` benar.
//! * `len` pada string menghitung karakter Unicode, bukan byte.
//! * Indeks `slice` boleh negatif (dari belakang) dan dijepit ke rentang
//!   valid, bukan error.
//! * `json_get` mengembalikan `null` untuk kunci/indeks yang tidak ada,
//!   dan hanya error bila path-nya rusak. Argumen pertamanya boleh map/
//!   list atau string JSON (di-parse dulu). Path boleh `$.a.b[0]` maupun
//!   `a.b[0]`.
//! * Kunci map terurut ([`BTreeMap`]), jadi `keys`, `values`, dan hasil
//!   `json_stringify` berurutan menurut kunci.
//! * Ukuran hasil dibatasi oleh [`crate::Limits`] pemanggil yang
//!   diteruskan interpreter ([`call_builtin_with_limits`]:
//!   `max_string_len`/`max_collection_len`/`max_value_depth`), bukan
//!   konstanta tetap; [`MAX_STRING_BYTES`] / [`MAX_LIST_LEN`] hanya
//!   default untuk [`call_builtin`] tanpa batas eksplisit. Ukuran
//!   diperiksa sebelum render/alokasi besar (`str`, `join`,
//!   `json_stringify`, pesan assertion). Melewati batas adalah error
//!   berkategori `Limit`, bukan pemotongan diam-diam.
//! * Angka non-finite tidak pernah menjadi nilai: `num("inf")`,
//!   `json_parse("1e999")`, dan sejenisnya error, konsisten dengan
//!   aritmetika interpreter.
//!
//! # Dependensi
//!
//! Hanya tiga, semuanya sudah ada di `workspace.dependencies` root:
//! `regex` (mesin linear-time, aman dari pola jahat/ReDoS — menulis
//! sendiri berisiko), `sha2` (kriptografi tidak ditulis tangan), dan
//! `uuid` fitur `v4` (acak dari OS). JSON (parser di sini, serializer
//! [`Value::to_json`]), base64, HMAC di atas SHA-256, percent-encoding
//! URL, dan format tanggal UTC ditulis sendiri agar permukaan audit
//! sandbox tetap kecil.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest as _, Sha256};

use crate::{Error, ErrorKind, Limits, Value};

/// Panjang byte maksimum string yang dihasilkan builtin (1.000.000,
/// sama dengan default `Limits::max_string_len`).
pub const MAX_STRING_BYTES: usize = 1_000_000;
/// Jumlah elemen maksimum list yang dihasilkan builtin (100.000, sama
/// dengan default `Limits::max_collection_len`).
pub const MAX_LIST_LEN: usize = 100_000;
/// Kedalaman bersarang maksimum saat parse/serialisasi JSON.
const MAX_JSON_DEPTH: usize = 100;
/// Panjang byte maksimum pola regular expression.
const MAX_REGEX_PATTERN_BYTES: usize = 10_000;

/// Semua nama builtin yang dikenali [`call_builtin`], terurut.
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

/// Apakah `name` adalah builtin yang ditangani [`call_builtin`].
pub fn is_builtin(name: &str) -> bool {
    BUILTIN_NAMES.binary_search(&name).is_ok()
}

/// Jalankan builtin berdasarkan nama, dengan batas default
/// ([`Limits::default`]).
///
/// Mengembalikan `None` bila `name` bukan builtin (inti lalu melaporkan
/// fungsi tak dikenal), selain itu `Some(Ok(nilai))` atau `Some(Err(..))`.
pub fn call_builtin(name: &str, args: &[Value]) -> Option<Result<Value, Error>> {
    call_builtin_with_limits(name, args, &Limits::default())
}

/// Seperti [`call_builtin`], dengan batas pemanggil: ukuran string/
/// koleksi/kedalaman hasil mengikuti `limits`, bukan konstanta.
/// Interpreter selalu memakai jalur ini.
pub fn call_builtin_with_limits(
    name: &str,
    args: &[Value],
    limits: &Limits,
) -> Option<Result<Value, Error>> {
    let result = match name {
        // -- konversi / pemeriksaan inti ---------------------------------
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

        // -- koleksi -------------------------------------------------------
        "keys" => builtin_keys_values(name, args, true, limits),
        "values" => builtin_keys_values(name, args, false, limits),
        "push" => builtin_push(args, limits),
        "pop" => builtin_pop(args),
        "range" => builtin_range(args, limits),

        // -- angka ---------------------------------------------------------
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

        // -- waktu ---------------------------------------------------------
        "now_ms" => builtin_now_ms(args),
        "date_format" => builtin_date_format(args, limits),

        // -- regex ---------------------------------------------------------
        "regex_match" => builtin_regex_match(args),
        "regex_replace" => builtin_regex_replace(args, limits),
        "regex_find_all" => builtin_regex_find_all(args, limits),

        // -- encoding / kripto ---------------------------------------------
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
// Pembantu kecil: error, jumlah argumen, pengambilan argumen
// ---------------------------------------------------------------------------

fn err(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Runtime, message)
}

fn err_limit(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Limit, message)
}

fn arity_err(name: &str, expected: &str, got: usize) -> Error {
    err(format!(
        "{name}() butuh {expected} argumen, diberikan {got}"
    ))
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
        "{name}(): argumen ke-{} harus {expected}, diberikan {}",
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
        other => Err(type_err(name, position, "angka", other)),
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

/// Batas string efektif: `0` pada limits berarti mati, tetapi builtin
/// tetap tidak mengalokasikan tanpa batas — pakai default sebagai
/// langit-langit keras bila pemanggil mematikan batasnya.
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
            "{name}(): string hasil {} byte, melebihi batas {cap} byte",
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
            "{name}(): list hasil akan berisi {len} elemen, melebihi batas {cap} elemen"
        )))
    } else {
        Ok(())
    }
}

/// Konversi `num()`: angka apa adanya, string di-parse (spasi tepi
/// diabaikan), bool menjadi 1/0. Selain itu error.
fn to_number(value: &Value) -> Result<f64, Error> {
    match value {
        Value::Number(n) if n.is_finite() => Ok(*n),
        Value::Number(_) => Err(err("num(): angka non-finite tidak dikenal bahasa ini")),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::String(s) => {
            let parsed = s
                .trim()
                .parse::<f64>()
                .map_err(|_| err(format!("num(): {s:?} tidak bisa di-parse sebagai angka")))?;
            if parsed.is_finite() {
                Ok(parsed)
            } else {
                Err(err(format!("num(): {s:?} di luar rentang angka berhingga")))
            }
        }
        other => Err(type_err("num", 0, "angka, string, atau bool", other)),
    }
}

/// Kesamaan struktural untuk `assert_eq` dan `contains` pada list.
/// Angka dibandingkan dengan `==`, jadi `NaN` tidak sama dengan apa pun
/// (termasuk dirinya) dan `-0` sama dengan `0`. Tipe berbeda tidak sama.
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
// Builtin inti / string / koleksi
// ---------------------------------------------------------------------------

/// `str(nilai)`: ukuran diperiksa sebelum display besar dirender.
fn builtin_str(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let value = one_arg("str", args)?;
    let cap = string_cap(limits);
    if !matches!(value, Value::String(_)) && value.estimated_size() > cap {
        return Err(err_limit(format!(
            "str(): nilai berukuran perkiraan {} byte terlalu besar untuk \
             dirender menjadi string (batas {cap} byte)",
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
        other => return Err(type_err("len", 0, "string, list, atau map", other)),
    };
    Ok(Value::Number(len as f64))
}

/// Dipakai `contains` dan `assert_contains`: substring untuk string,
/// keanggotaan elemen untuk list, keberadaan kunci untuk map.
fn contains(haystack: &Value, needle: &Value) -> Result<bool, Error> {
    match haystack {
        Value::String(s) => Ok(s.contains(expect_string("contains", 1, needle)?)),
        Value::List(items) => Ok(items.iter().any(|item| values_equal(item, needle))),
        Value::Map(map) => Ok(map.contains_key(expect_string("contains", 1, needle)?)),
        other => Err(type_err("contains", 0, "string, list, atau map", other)),
    }
}

fn builtin_contains(name: &str, args: &[Value]) -> Result<Value, Error> {
    match args {
        [haystack, needle] => contains(haystack, needle).map(Value::Bool),
        _ => Err(arity_err(name, "2", args.len())),
    }
}

/// `split(teks)` memecah pada rangkaian whitespace; `split(teks, pemisah)`
/// memecah pada pemisah literal. Pemisah kosong memecah per karakter.
fn builtin_split(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    // Jumlah potongan diperkirakan dari panjang teks sebelum
    // mengumpulkan: pemisah kosong menghasilkan satu potongan per
    // karakter, jadi teks panjang tidak dialokasikan jadi list
    // raksasa hanya untuk ditolak sesudahnya.
    if let Some(Value::String(text)) = args.first() {
        let cap = list_cap(limits);
        let worst = match args.get(1) {
            Some(Value::String(sep)) if !sep.is_empty() => text.len() / sep.len() + 1,
            _ => text.chars().count(),
        };
        if worst > cap {
            return Err(err_limit(format!(
                "split(): list hasil akan berisi sampai {worst} elemen, \
                 melebihi batas {cap} elemen"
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
        _ => return Err(arity_err("split", "1 atau 2", args.len())),
    };
    check_list_len(parts.len(), "split", limits)?;
    Ok(Value::List(parts.into_iter().map(Value::String).collect()))
}

/// `join(list)` menggabung dengan `""`, `join(list, pemisah)` dengan
/// pemisah. Elemen dikonversi seperti `str()`.
fn builtin_join(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let (items, sep) = match args {
        [list] => (expect_list("join", 0, list)?, ""),
        [list, sep] => (
            expect_list("join", 0, list)?,
            expect_string("join", 1, sep)?,
        ),
        _ => return Err(arity_err("join", "1 atau 2", args.len())),
    };
    // Ukuran diperiksa dari perkiraan elemen sebelum elemen besar
    // dirender satu per satu.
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
            "join(): string hasil akan sekitar {estimated} byte, melebihi batas {cap} byte"
        )));
    }
    let pieces: Vec<String> = items.iter().map(Value::display).collect();
    check_string_len(pieces.join(sep), "join", limits).map(Value::String)
}

/// `replace(teks, dari, ke)` mengganti semua kemunculan literal.
/// `dari` kosong adalah error (akan cocok di mana-mana).
fn builtin_replace(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let [text, from, to] = args else {
        return Err(arity_err("replace", "3", args.len()));
    };
    let text = expect_string("replace", 0, text)?;
    let from = expect_string("replace", 1, from)?;
    let to = expect_string("replace", 2, to)?;
    if from.is_empty() {
        return Err(err("replace(): string yang dicari tidak boleh kosong"));
    }
    // Perkirakan ukuran hasil sebelum mengalokasikannya.
    let occurrences = text.matches(from).count();
    let estimated = text.len() - occurrences * from.len() + occurrences * to.len();
    let cap = string_cap(limits);
    if estimated > cap {
        return Err(err_limit(format!(
            "replace(): string hasil akan {estimated} byte, melebihi batas {cap} byte"
        )));
    }
    Ok(Value::String(text.replace(from, to)))
}

/// Normalisasi indeks yang mungkin negatif menjadi `0..=len`, dijepit.
// Cast aman: hasil dijepit ke 0..=len sebelum ke usize.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]
fn clamp_index(index: f64, len: usize, name: &str, position: usize) -> Result<usize, Error> {
    if !index.is_finite() {
        return Err(err(format!(
            "{name}(): argumen ke-{} harus angka berhingga",
            position + 1
        )));
    }
    let len_i = len as i64;
    let idx = index.trunc() as i64;
    let resolved = if idx < 0 { len_i + idx } else { idx };
    Ok(resolved.clamp(0, len_i) as usize)
}

/// `slice(nilai, mulai)` / `slice(nilai, mulai, akhir)` untuk string
/// (per karakter) dan list. Indeks negatif dari belakang; di luar
/// rentang dijepit; `akhir < mulai` menghasilkan kosong.
fn builtin_slice(name: &str, args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let (value, start, end) = match args {
        [value, start] => (value, start, None),
        [value, start, end] => (value, start, Some(end)),
        _ => return Err(arity_err(name, "2 atau 3", args.len())),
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
        other => Err(type_err(name, 0, "string atau list", other)),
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

/// `push(list, item, ...)` mengembalikan list baru dengan item ditambah
/// di akhir; list asal tidak berubah.
fn builtin_push(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let Some((list, items)) = args.split_first() else {
        return Err(arity_err("push", "minimal 2", 0));
    };
    if items.is_empty() {
        return Err(arity_err("push", "minimal 2", args.len()));
    }
    let list = expect_list("push", 0, list)?;
    check_list_len(list.len() + items.len(), "push", limits)?;
    let mut out = list.to_vec();
    out.extend(items.iter().cloned());
    Ok(Value::List(out))
}

/// `pop(list)` mengembalikan elemen terakhir; list-nya tidak berubah.
fn builtin_pop(args: &[Value]) -> Result<Value, Error> {
    let list = expect_list("pop", 0, one_arg("pop", args)?)?;
    list.last()
        .cloned()
        .ok_or_else(|| err("pop(): tidak bisa pop dari list kosong"))
}

/// `range(akhir)`, `range(mulai, akhir)`, atau `range(mulai, akhir, langkah)`.
/// Akhir eksklusif. Langkah negatif menghitung mundur.
// Cast aman: count dibatasi check_list_len sesudahnya.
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
        _ => return Err(arity_err("range", "1, 2, atau 3", args.len())),
    };
    if !start.is_finite() || !end.is_finite() || !step.is_finite() {
        return Err(err("range(): argumen harus angka berhingga"));
    }
    if step == 0.0 {
        return Err(err("range(): langkah tidak boleh 0"));
    }
    let span = (end - start) / step;
    let count = if span <= 0.0 { 0 } else { span.ceil() as usize };
    check_list_len(count, "range", limits)?;
    let items: Vec<Value> = (0..count)
        .map(|i| Value::Number(start + step * i as f64))
        .collect();
    if items.iter().any(|item| item.contains_non_finite()) {
        return Err(err("range(): hasil di luar rentang angka berhingga"));
    }
    Ok(Value::List(items))
}

/// `min(a, b, ...)` / `max(a, b, ...)` atas angka, atau atas satu list
/// angka: `min([3, 1, 2])`. `NaN` di mana pun adalah error.
fn builtin_min_max(name: &str, args: &[Value], is_min: bool) -> Result<Value, Error> {
    let numbers: Vec<f64> = match args {
        [Value::List(items)] => items
            .iter()
            .enumerate()
            .map(|(i, v)| expect_number(name, i, v))
            .collect::<Result<_, _>>()?,
        [] => return Err(arity_err(name, "minimal 1", 0)),
        _ => args
            .iter()
            .enumerate()
            .map(|(i, v)| expect_number(name, i, v))
            .collect::<Result<_, _>>()?,
    };
    if numbers.is_empty() {
        return Err(err(format!("{name}(): tidak ada angka untuk dibandingkan")));
    }
    if numbers.iter().any(|n| !n.is_finite()) {
        return Err(err(format!(
            "{name}(): angka non-finite tidak bisa dibandingkan"
        )));
    }
    let best = numbers
        .into_iter()
        .reduce(|a, b| if is_min { a.min(b) } else { a.max(b) })
        .expect("sudah diperiksa tidak kosong");
    Ok(Value::Number(best))
}

// ---------------------------------------------------------------------------
// JSON: parser ditulis sendiri (serializer memakai Value::to_json)
// ---------------------------------------------------------------------------

/// Parser JSON rekursif sederhana dengan batas kedalaman dan ukuran.
/// Angka menjadi `f64` (integer di atas 2^53 kehilangan presisi).
struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    limits: &'a Limits,
}

impl JsonParser<'_> {
    fn error(&self, why: &str) -> Error {
        err(format!(
            "json_parse(): JSON tidak valid di byte {}: {why}",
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
            Err(self.error(&format!("diharapkan {what}")))
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<Value, Error> {
        let cap = depth_cap(self.limits);
        if depth > cap {
            return Err(err_limit(format!(
                "json_parse(): bersarang lebih dalam dari {cap} tingkat"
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
            _ => Err(self.error("diharapkan sebuah nilai")),
        }
    }

    fn parse_literal(&mut self, literal: &str, value: Value) -> Result<Value, Error> {
        if self.bytes[self.pos..].starts_with(literal.as_bytes()) {
            self.pos += literal.len();
            Ok(value)
        } else {
            Err(self.error(&format!("diharapkan {literal}")))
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
                return Err(self.error("kunci objek harus string"));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect(b':', "':' sesudah kunci objek")?;
            let value = self.parse_value(depth + 1)?;
            // Kunci duplikat: yang terakhir menang.
            map.insert(key, value);
            check_list_len(map.len(), "json_parse", self.limits)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Value::Map(map));
                }
                _ => return Err(self.error("diharapkan ',' atau '}'")),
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
                _ => return Err(self.error("diharapkan ',' atau ']'")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, Error> {
        self.expect(b'"', "string")?;
        let mut out = String::new();
        loop {
            let Some(byte) = self.peek() else {
                return Err(self.error("string tidak tertutup"));
            };
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let Some(escape) = self.peek() else {
                        return Err(self.error("escape tidak selesai"));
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
                        _ => return Err(self.error("escape tidak dikenal")),
                    }
                }
                0x00..=0x1f => {
                    return Err(self.error("karakter kontrol harus di-escape dalam string"));
                }
                _ => {
                    // Salin satu karakter UTF-8 utuh dari input (input
                    // sudah &str, jadi selalu UTF-8 valid).
                    let rest = std::str::from_utf8(&self.bytes[self.pos..])
                        .map_err(|_| self.error("UTF-8 tidak valid"))?;
                    let ch = rest.chars().next().expect("masih ada byte");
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
            .ok_or_else(|| self.error("escape \\u tidak lengkap"))?;
        let text = std::str::from_utf8(digits).map_err(|_| self.error("escape \\u tidak valid"))?;
        let value =
            u32::from_str_radix(text, 16).map_err(|_| self.error("escape \\u tidak valid"))?;
        self.pos += 4;
        Ok(value)
    }

    fn parse_unicode_escape(&mut self) -> Result<char, Error> {
        let first = self.parse_hex4()?;
        if (0xd800..0xdc00).contains(&first) {
            // Surrogate tinggi: harus diikuti \uDC00-\uDFFF.
            if self.bytes[self.pos..].starts_with(b"\\u") {
                self.pos += 2;
                let second = self.parse_hex4()?;
                if (0xdc00..0xe000).contains(&second) {
                    let code = 0x1_0000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                    return char::from_u32(code)
                        .ok_or_else(|| self.error("pasangan surrogate tidak valid"));
                }
            }
            return Err(self.error("surrogate tinggi tanpa pasangan"));
        }
        if (0xdc00..0xe000).contains(&first) {
            return Err(self.error("surrogate rendah tanpa pasangan"));
        }
        char::from_u32(first).ok_or_else(|| self.error("kode Unicode tidak valid"))
    }

    fn parse_number(&mut self) -> Result<Value, Error> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        // Bagian integer: "0" atau digit bukan-nol diikuti digit.
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.error("angka tidak valid")),
        }
        // Bagian pecahan.
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("diharapkan digit sesudah '.'"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        // Eksponen.
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("diharapkan digit pada eksponen"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.error("angka tidak valid"))?;
        let value = text
            .parse::<f64>()
            .map_err(|_| self.error("angka tidak valid"))?;
        if value.is_finite() {
            Ok(Value::Number(value))
        } else {
            Err(self.error("angka di luar rentang angka berhingga"))
        }
    }
}

fn builtin_json_parse(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let text = expect_string("json_parse", 0, one_arg("json_parse", args)?)?;
    let cap = string_cap(limits);
    if text.len() > cap {
        return Err(err_limit(format!(
            "json_parse(): input {} byte, melebihi batas {cap} byte",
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
        return Err(parser.error("ada sisa teks sesudah nilai JSON"));
    }
    Ok(value)
}

/// Periksa nilai layak JSON sebelum diserialisasi: angka non-berhingga
/// (`NaN`/tak hingga) adalah error jelas di sini, bukan diam-diam jadi
/// `null` seperti [`Value::to_json`]; kedalaman juga dibatasi.
fn check_jsonable(value: &Value, depth: usize, limits: &Limits) -> Result<(), Error> {
    let cap = depth_cap(limits);
    if depth > cap {
        return Err(err_limit(format!(
            "json_stringify(): bersarang lebih dalam dari {cap} tingkat"
        )));
    }
    match value {
        Value::Number(n) if !n.is_finite() => Err(err(format!(
            "json_stringify(): {n} tidak bisa dinyatakan dalam JSON"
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
    // Render berhenti di batas, bukan merender nilai raksasa penuh
    // hanya untuk menolaknya sesudahnya.
    let cap = string_cap(limits);
    value.to_json_capped(cap).map(Value::String).ok_or_else(|| {
        err_limit(format!(
            "json_stringify(): string hasil melebihi batas {cap} byte"
        ))
    })
}

enum PathSegment {
    Key(String),
    Index(usize),
}

/// Parse path `json_get` seperti `$.a.b[0]`, `a.b[0]`, `$["a b"]`, atau
/// `$` saja (nilai utuh). Kunci sesudah titik berjalan sampai `.` atau
/// `[` berikutnya; kunci dalam kurung siku boleh dikutip `'` atau `"`.
fn parse_json_path(path: &str) -> Result<Vec<PathSegment>, Error> {
    let bad = |why: &str| err(format!("json_get(): path {path:?} tidak valid: {why}"));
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
                    return Err(bad("kunci kosong sesudah '.'"));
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
                            return Err(bad("kunci berkutip tidak tertutup"));
                        }
                        segments.push(PathSegment::Key(chars[start..i].iter().collect()));
                        i += 1; // kutip penutup
                    }
                    Some(_) => {
                        let start = i;
                        while i < chars.len() && chars[i].is_ascii_digit() {
                            i += 1;
                        }
                        if i == start {
                            return Err(bad("diharapkan indeks atau kunci berkutip dalam '[]'"));
                        }
                        let digits: String = chars[start..i].iter().collect();
                        let index: usize =
                            digits.parse().map_err(|_| bad("indeks terlalu besar"))?;
                        segments.push(PathSegment::Index(index));
                    }
                    None => return Err(bad("'[' tidak tertutup")),
                }
                if chars.get(i) != Some(&']') {
                    return Err(bad("diharapkan ']'"));
                }
                i += 1;
            }
            _ if segments.is_empty() && i == usize::from(chars.first() == Some(&'$')) => {
                // Kunci awal polos: "a.b[0]" tanpa awalan "$.".
                let start = i;
                while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                    i += 1;
                }
                segments.push(PathSegment::Key(chars[start..i].iter().collect()));
            }
            _ => return Err(bad("diharapkan '.' atau '['")),
        }
    }
    Ok(segments)
}

/// `json_get(nilai, path)`: telusuri `path` (mis. `"$.a.b[0]"` atau
/// `"user.id"`) ke dalam map/list, atau string JSON (di-parse dulu).
/// Kunci hilang, indeks di luar jangkauan, atau langkah masuk ke skalar
/// menghasilkan `null`; hanya path rusak / JSON tak ter-parse yang error.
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
            // Kunci string angka juga mengindeks list, dan segmen angka
            // dalam kurung siku membaca kunci map "0", "1", dst.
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
// Waktu
// ---------------------------------------------------------------------------

fn builtin_now_ms(args: &[Value]) -> Result<Value, Error> {
    no_args("now_ms", args)?;
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| err("now_ms(): jam sistem sebelum epoch Unix"))?;
    Ok(Value::Number(elapsed.as_millis() as f64))
}

/// Kebalikan days-from-civil (algoritma Howard Hinnant): ubah jumlah
/// hari sejak 1970-01-01 menjadi (tahun, bulan, tanggal). Aritmetika
/// murni, jadi tidak perlu pustaka tanggal.
// Cast aman: hari/bulan hasil algoritma selalu dalam [1, 31]/[1, 12].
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
    let month_prime = (5 * day_of_year + 2) / 153; // [0, 11], Maret = 0
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32; // [1, 31]
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32; // [1, 12]
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// `date_format(epoch_ms)` menampilkan UTC sebagai `YYYY-MM-DD HH:mm:ss`.
/// `date_format(epoch_ms, format)` mengganti token `YYYY`, `MM`, `DD`,
/// `HH`, `mm`, `ss` (bulan `MM` vs menit `mm`) dalam `format`; karakter
/// lain disalin apa adanya.
// Cast aman: ms diperiksa dalam rentang tahun 0000-9999 di atas.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]
fn builtin_date_format(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let (ms_value, format) = match args {
        [ms] => (ms, "YYYY-MM-DD HH:mm:ss"),
        [ms, format] => (ms, expect_string("date_format", 1, format)?),
        _ => return Err(arity_err("date_format", "1 atau 2", args.len())),
    };
    let ms = expect_number("date_format", 0, ms_value)?;
    // Rentang didukung: 0000-01-01T00:00:00Z ..= 9999-12-31T23:59:59.999Z.
    if !ms.is_finite() || !(-62_167_219_200_000.0..=253_402_300_799_999.0).contains(&ms) {
        return Err(err(
            "date_format(): epoch milidetik di luar rentang yang didukung (tahun 0000-9999)",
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
                let ch = rest.chars().next().expect("rest tidak kosong");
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
            "{name}(): pola {} byte, melebihi batas {MAX_REGEX_PATTERN_BYTES} byte",
            pattern.len()
        )));
    }
    regex::RegexBuilder::new(pattern)
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .build()
        .map_err(|e| err(format!("{name}(): regular expression tidak valid: {e}")))
}

fn regex_text_pattern<'a>(name: &str, args: &'a [Value]) -> Result<(&'a str, regex::Regex), Error> {
    let [text, pattern] = args else {
        return Err(arity_err(name, "2", args.len()));
    };
    let text = expect_string(name, 0, text)?;
    let pattern = expect_string(name, 1, pattern)?;
    Ok((text, compile_regex(name, pattern)?))
}

/// `regex_match(teks, pola)` — benar bila pola cocok di mana pun dalam
/// teks (jangkarkan dengan `^...$` untuk kecocokan penuh).
fn builtin_regex_match(args: &[Value]) -> Result<Value, Error> {
    let (text, regex) = regex_text_pattern("regex_match", args)?;
    Ok(Value::Bool(regex.is_match(text)))
}

/// `regex_replace(teks, pola, pengganti)` — pengganti adalah teks
/// literal; `$` tidak punya arti khusus.
fn builtin_regex_replace(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let [text, pattern, replacement] = args else {
        return Err(arity_err("regex_replace", "3", args.len()));
    };
    let text = expect_string("regex_replace", 0, text)?;
    let regex = compile_regex("regex_replace", expect_string("regex_replace", 1, pattern)?)?;
    let replacement = expect_string("regex_replace", 2, replacement)?;
    // Perkiraan kasar sebelum mengganti: setiap kecocokan menjadi
    // pengganti, jadi hasil tidak lebih besar dari teks ditambah
    // pengganti per kecocokan.
    let cap = string_cap(limits);
    let matches = regex.find_iter(text).count();
    let estimated = text
        .len()
        .saturating_add(matches.saturating_mul(replacement.len()));
    if estimated > cap {
        return Err(err_limit(format!(
            "regex_replace(): string hasil akan sekitar {estimated} byte, \
             melebihi batas {cap} byte"
        )));
    }
    let replaced = regex.replace_all(text, regex::NoExpand(replacement));
    check_string_len(replaced.into_owned(), "regex_replace", limits).map(Value::String)
}

/// `regex_find_all(teks, pola)` — list semua kecocokan penuh, berurutan.
fn builtin_regex_find_all(args: &[Value], limits: &Limits) -> Result<Value, Error> {
    let (text, regex) = regex_text_pattern("regex_find_all", args)?;
    let cap = list_cap(limits);
    let mut matches = Vec::new();
    for found in regex.find_iter(text) {
        if matches.len() >= cap {
            return Err(err_limit(format!(
                "regex_find_all(): lebih dari {cap} kecocokan"
            )));
        }
        matches.push(Value::String(found.as_str().to_string()));
    }
    Ok(Value::List(matches))
}

// ---------------------------------------------------------------------------
// Encoding / kripto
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

/// HMAC-SHA256 (RFC 2104) dibangun langsung di atas SHA-256 agar tidak
/// perlu crate tambahan: kunci lebih panjang dari blok 64 byte di-hash
/// dulu, lalu di-pad dengan byte pad dalam/luar.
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

/// Decode base64 standar; padding `=` di akhir boleh ada boleh tidak,
/// spasi di tepi diabaikan. Karakter lain adalah error.
fn base64_decode(text: &str) -> Result<Vec<u8>, Error> {
    let invalid = || err("base64_decode(): base64 tidak valid");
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
        .map_err(|_| err("base64_decode(): byte hasil decode bukan UTF-8 valid"))?;
    check_string_len(decoded, "base64_decode", limits).map(Value::String)
}

/// Percent-encode semua kecuali set unreserved RFC 3986
/// (`A-Z a-z 0-9 - _ . ~`); spasi menjadi `%20`, tidak pernah `+`.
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

/// Decode escape `%XX`; `+` menjadi spasi (form encoding query-string).
/// Escape rusak dan hasil bukan UTF-8 adalah error.
fn url_decode(text: &str) -> Result<String, Error> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = bytes
                    .get(i + 1..i + 3)
                    .ok_or_else(|| err("url_decode(): escape '%' tidak lengkap"))?;
                let hex = std::str::from_utf8(hex)
                    .map_err(|_| err("url_decode(): escape '%' tidak valid"))?;
                let byte = u8::from_str_radix(hex, 16)
                    .map_err(|_| err(format!("url_decode(): escape '%' tidak valid: %{hex}")))?;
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
    String::from_utf8(out).map_err(|_| err("url_decode(): byte hasil decode bukan UTF-8 valid"))
}

// ---------------------------------------------------------------------------
// Assertion
// ---------------------------------------------------------------------------

/// Pendekkan bentuk display nilai untuk pesan assertion.
fn brief(value: &Value) -> String {
    // Render terbatas: pesan assertion tidak merender nilai raksasa.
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

/// `assert(kondisi)` / `assert(kondisi, pesan)` — mengembalikan `true`
/// bila kondisi benar menurut kebenaran bahasa, selain itu error.
fn builtin_assert(args: &[Value]) -> Result<Value, Error> {
    let Some(condition) = args.first() else {
        return Err(arity_err("assert", "1 atau 2", 0));
    };
    if args.len() > 2 {
        return Err(arity_err("assert", "1 atau 2", args.len()));
    }
    if condition.is_truthy() {
        Ok(Value::Bool(true))
    } else {
        Err(err(assertion_message(
            args,
            1,
            format!("assert gagal: {} tidak benar", brief(condition)),
        )?))
    }
}

/// `assert_eq(aktual, diharapkan[, pesan])` dan kebalikannya `assert_ne`.
fn builtin_assert_eq(name: &str, args: &[Value], expect_equal: bool) -> Result<Value, Error> {
    if !(2..=3).contains(&args.len()) {
        return Err(arity_err(name, "2 atau 3", args.len()));
    }
    let (actual, expected) = (&args[0], &args[1]);
    if values_equal(actual, expected) == expect_equal {
        Ok(Value::Bool(true))
    } else {
        let default = if expect_equal {
            format!(
                "assert gagal: diharapkan {}, didapat {}",
                brief(expected),
                brief(actual)
            )
        } else {
            format!(
                "assert gagal: diharapkan nilai yang berbeda dari {}",
                brief(expected)
            )
        };
        Err(err(assertion_message(args, 2, default)?))
    }
}

/// `assert_contains(wadah, dicari[, pesan])` — aturan kandungan sama
/// dengan `contains`.
fn builtin_assert_contains(args: &[Value]) -> Result<Value, Error> {
    if !(2..=3).contains(&args.len()) {
        return Err(arity_err("assert_contains", "2 atau 3", args.len()));
    }
    if contains(&args[0], &args[1])? {
        Ok(Value::Bool(true))
    } else {
        let default = format!(
            "assert gagal: {} tidak mengandung {}",
            brief(&args[0]),
            brief(&args[1])
        );
        Err(err(assertion_message(args, 2, default)?))
    }
}

// ---------------------------------------------------------------------------
// Tes
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: &[Value]) -> Value {
        call_builtin(name, args)
            .unwrap_or_else(|| panic!("{name} seharusnya builtin"))
            .unwrap_or_else(|e| panic!("{name} seharusnya berhasil: {}", e.message()))
    }

    fn call_err(name: &str, args: &[Value]) -> String {
        match call_builtin(name, args) {
            Some(Err(e)) => e.message().to_string(),
            Some(Ok(v)) => panic!("{name} seharusnya gagal, didapat {}", v.display()),
            None => panic!("{name} seharusnya builtin"),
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
    fn nama_tak_dikenal_none_dan_nama_terurut() {
        assert!(call_builtin("builtin_ngawur", &[]).is_none());
        assert!(!is_builtin("builtin_ngawur"));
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
        assert!(call_err("len", &[n(3.0)]).contains("harus string, list, atau map"));

        assert_eq!(call("str", &[n(3.0)]), s("3"));
        assert_eq!(call("str", &[n(2.5)]), s("2.5"));
        assert_eq!(call("str", &[Value::Null]), s("null"));
        assert_eq!(call("str", &[Value::Bool(true)]), s("true"));
        // Display inti: list mirip JSON dengan spasi sesudah koma.
        assert_eq!(call("str", &[list(vec![n(1.0), s("a")])]), s("[1, \"a\"]"));

        assert_eq!(call("num", &[s(" 42.5 ")]), n(42.5));
        assert_eq!(call("num", &[Value::Bool(true)]), n(1.0));
        assert!(call_err("num", &[s("abc")]).contains("tidak bisa di-parse"));
        assert!(call_err("num", &[Value::Null]).contains("harus angka"));

        // Kebenaran mengikuti bahasa inti: list kosong dan "false" benar.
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
    fn limits_pemanggil_diteruskan_ke_stdlib() {
        // Batas kecil pemanggil menang atas konstanta default.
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
                .unwrap_or_else(|| panic!("{name} seharusnya builtin"));
            assert!(result.is_err(), "{name} harus kena batas pemanggil");
        }
        // Angka non-finite tidak pernah menjadi nilai.
        assert!(call_err("num", &[s("inf")]).contains("berhingga"));
        assert!(call_err("num", &[s("NaN")]).contains("berhingga"));
        assert!(call_err("json_parse", &[s("1e999")]).contains("berhingga"));
    }

    #[test]
    fn print_log_test_set_var_bukan_builtin() {
        // Efek keluar (log/test/set_var) harus sampai ke Host, jadi
        // nama-nama ini tidak boleh ditangani builtin di sini.
        for name in ["print", "log", "test", "set_var", "get_var"] {
            assert!(!is_builtin(name), "{name} tidak boleh builtin");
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
        assert!(call_err("replace", &[s("aaa"), s(""), s("b")]).contains("tidak boleh kosong"));
    }

    #[test]
    fn slice_string_dan_list() {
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
    fn builtin_koleksi() {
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
        // push tidak mengubah argumennya.
        let original = list(vec![n(1.0)]);
        assert_eq!(
            call("push", &[original.clone(), n(2.0), n(3.0)]),
            list(vec![n(1.0), n(2.0), n(3.0)])
        );
        assert_eq!(original, list(vec![n(1.0)]));
        assert_eq!(call("pop", &[list(vec![n(1.0), n(2.0)])]), n(2.0));
        assert!(call_err("pop", &[list(vec![])]).contains("list kosong"));
    }

    #[test]
    fn range_dan_builtin_angka() {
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
        assert!(call_err("range", &[n(0.0), n(3.0), n(0.0)]).contains("langkah"));
        assert!(call_err("range", &[n(1e9)]).contains("melebihi batas"));

        assert_eq!(call("abs", &[n(-2.5)]), n(2.5));
        assert_eq!(call("floor", &[n(2.9)]), n(2.0));
        assert_eq!(call("ceil", &[n(2.1)]), n(3.0));
        assert_eq!(call("round", &[n(2.5)]), n(3.0));
        assert_eq!(call("round", &[n(-2.5)]), n(-3.0));
        assert_eq!(call("min", &[n(3.0), n(1.0), n(2.0)]), n(1.0));
        assert_eq!(call("max", &[list(vec![n(3.0), n(9.0)])]), n(9.0));
        assert!(call_err("min", &[list(vec![])]).contains("tidak ada angka"));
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
        assert!(call_err("json_parse", &[s("{oops")]).contains("JSON tidak valid"));
        assert!(call_err("json_parse", &[s("[1,]")]).contains("JSON tidak valid"));
        assert!(call_err("json_parse", &[s("01")]).contains("sisa teks"));
        assert!(call_err("json_parse", &[s(r#""\ud800""#)]).contains("surrogate"));
        assert!(call_err("json_stringify", &[n(f64::INFINITY)]).contains("tidak bisa dinyatakan"));
        // Escape dan pasangan surrogate.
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
            call("json_get", &[parsed.clone(), s("$.hilang.dalam")]),
            Value::Null
        );
        assert_eq!(
            call("json_get", &[parsed.clone(), s("$.a.b[9]")]),
            Value::Null
        );
        assert_eq!(call("json_get", &[parsed.clone(), s("$")]), parsed);
        // String JSON di-parse dalam perjalanan.
        assert_eq!(call("json_get", &[s(r#"{"a":1}"#), s("$.a")]), n(1.0));
        assert_eq!(
            call("json_get", &[map(&[("a b", n(7.0))]), s("$[\"a b\"]")]),
            n(7.0)
        );
        assert!(call_err("json_get", &[map(&[]), s("$.a[")]).contains("tidak valid"));
        assert!(call_err("json_get", &[map(&[]), s("$..a")]).contains("tidak valid"));
    }

    #[test]
    fn builtin_waktu() {
        let Value::Number(ms) = call("now_ms", &[]) else {
            panic!("now_ms harus mengembalikan angka")
        };
        assert!(ms > 1_700_000_000_000.0, "now_ms tampak salah: {ms}");

        assert_eq!(call("date_format", &[n(0.0)]), s("1970-01-01 00:00:00"));
        // 2024-02-29T12:34:56Z (hari kabisat).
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
        // Satu detik sebelum epoch.
        assert_eq!(call("date_format", &[n(-1000.0)]), s("1969-12-31 23:59:59"));
        assert!(call_err("date_format", &[n(1e18)]).contains("di luar rentang"));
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
        // Pengganti literal: "$1" tetap "$1".
        assert_eq!(
            call("regex_replace", &[s("a1b2"), s(r"\d"), s("$1")]),
            s("a$1b$1")
        );
        assert_eq!(
            call("regex_find_all", &[s("a1 b22 c333"), s(r"\d+")]),
            list(vec![s("1"), s("22"), s("333")])
        );
        assert!(call_err("regex_match", &[s("x"), s("(")]).contains("tidak valid"));
    }

    #[test]
    fn builtin_encoding_dan_kripto() {
        assert_eq!(
            call("sha256_hex", &[s("abc")]),
            s("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        // RFC 4231 kasus uji 2.
        assert_eq!(
            call(
                "hmac_sha256_hex",
                &[s("Jefe"), s("what do ya want for nothing?")]
            ),
            s("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")
        );
        // Kunci lebih panjang dari blok 64 byte di-hash dulu.
        assert_eq!(
            call("hmac_sha256_hex", &[s(&"k".repeat(100)), s("msg")]),
            s("bd56a1782c2830e8abc6ed866a57a1230661e650b84c62f7ee3accc5fa5af491")
        );

        assert_eq!(call("base64_encode", &[s("héllo")]), s("aMOpbGxv"));
        assert_eq!(call("base64_encode", &[s("")]), s(""));
        assert_eq!(call("base64_encode", &[s("f")]), s("Zg=="));
        assert_eq!(call("base64_encode", &[s("fo")]), s("Zm8="));
        assert_eq!(call("base64_decode", &[s("aMOpbGxv")]), s("héllo"));
        assert_eq!(call("base64_decode", &[s("Zg")]), s("f")); // tanpa padding
        assert!(call_err("base64_decode", &[s("!!!")]).contains("tidak valid"));
        assert!(call_err("base64_decode", &[s("Z")]).contains("tidak valid"));

        assert_eq!(
            call("url_encode", &[s("a b&c/dé")]),
            s("a%20b%26c%2Fd%C3%A9")
        );
        assert_eq!(
            call("url_decode", &[s("a%20b%26c%2Fd%C3%A9")]),
            s("a b&c/dé")
        );
        assert_eq!(call("url_decode", &[s("a+b")]), s("a b"));
        assert!(call_err("url_decode", &[s("%zz")]).contains("tidak valid"));
        assert!(call_err("url_decode", &[s("%4")]).contains("tidak lengkap"));

        let Value::String(uuid) = call("uuid", &[]) else {
            panic!("uuid harus mengembalikan string")
        };
        assert_eq!(uuid.len(), 36);
        assert_eq!(uuid.matches('-').count(), 4);
        assert_ne!(uuid, call("uuid", &[]).display());
        let Value::String(random_id) = call("random_id", &[]) else {
            panic!("random_id harus mengembalikan string")
        };
        assert_eq!(random_id.len(), 32);
        assert!(random_id.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn builtin_assertion() {
        assert_eq!(call("assert", &[Value::Bool(true)]), Value::Bool(true));
        assert!(call_err("assert", &[n(0.0)]).contains("assert gagal"));
        assert_eq!(
            call_err("assert", &[Value::Bool(false), s("khusus")]),
            "khusus"
        );
        assert_eq!(
            call("assert_eq", &[list(vec![n(1.0)]), list(vec![n(1.0)])]),
            Value::Bool(true)
        );
        assert!(call_err("assert_eq", &[n(1.0), n(2.0)]).contains("diharapkan 2, didapat 1"));
        assert_eq!(call("assert_ne", &[n(1.0), n(2.0)]), Value::Bool(true));
        assert!(call_err("assert_ne", &[s("a"), s("a")]).contains("berbeda dari"));
        assert_eq!(
            call("assert_contains", &[s("hello"), s("ell")]),
            Value::Bool(true)
        );
        assert!(call_err("assert_contains", &[s("hello"), s("z")]).contains("tidak mengandung"));
    }

    #[test]
    fn batas_argumen_dan_ukuran() {
        assert!(call_err("len", &[]).contains("butuh 1 argumen, diberikan 0"));
        assert!(call_err("upper", &[s("a"), s("b")]).contains("butuh 1"));
        assert!(call_err("now_ms", &[n(1.0)]).contains("butuh 0"));
        assert!(call_err("push", &[list(vec![])]).contains("minimal 2"));

        // replace() menolak membangun string melewati batas.
        let big = "a".repeat(10_000);
        let replacement = "b".repeat(10_000);
        assert!(
            call_err("replace", &[s(&big), s("a"), s(&replacement)]).contains("melebihi batas")
        );
        // join() juga.
        let items = list(vec![s(&"x".repeat(600_000)), s(&"y".repeat(600_000))]);
        assert!(call_err("join", &[items]).contains("melebihi batas"));
        // Error batas berkategori Limit.
        let Some(Err(e)) = call_builtin("range", &[n(1e9)]) else {
            panic!("range raksasa harus error")
        };
        assert_eq!(e.kind(), ErrorKind::Limit);
    }
}
