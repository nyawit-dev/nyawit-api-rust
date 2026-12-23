//! Example Nyawit `auth` extension guest.
//!
//! Implements the core-WASM contract from `nyawit-extensions` (`src/host.rs`
//! and `wit/since_v0.1.0/nyawit.wit`) with no dependencies:
//!
//! - exports `memory` (implicit), `alloc`, and `sign_request`;
//! - imports `env.get_variable` to read a non-secret variable;
//! - adds `X-Nyawit-Signature`: an FNV-1a hash of `method + "\n" + url`,
//!   hex encoded. (A real signer would use a proper MAC and a secret the
//!   host injects some other way — secret variables are never readable.)
//! - echoes the non-secret `key_id` variable as `X-Nyawit-Key-Id` when the
//!   host provides one, and preserves the request's existing headers.
//!
//! JSON is handled with a deliberately tiny extractor: the host's payload
//! shape is fixed, so this example stays dependency-free. Real extensions
//! should use a JSON crate.

use std::alloc::{alloc as heap_alloc, Layout};
use std::slice;
use std::str;

#[link(wasm_import_module = "env")]
extern "C" {
    /// Host import: packed `(ptr << 32) | len` of the variable's value in
    /// guest memory, or 0 when missing/secret/not permitted.
    fn get_variable(ptr: *const u8, len: i32) -> i64;
}

/// Allocate `len` bytes for the host to write into. The allocation is
/// intentionally leaked: the host owns the guest instance for one call.
#[no_mangle]
pub extern "C" fn alloc(len: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let layout = Layout::array::<u8>(len as usize).expect("valid layout");
    // SAFETY: layout has non-zero size; a null result is reported as 0.
    let ptr = unsafe { heap_alloc(layout) };
    ptr as i32
}

fn pack(ptr: *const u8, len: usize) -> i64 {
    ((ptr as u32 as i64) << 32) | (len as u32 as i64)
}

fn leak_string(text: String) -> i64 {
    let bytes = text.into_bytes().into_boxed_slice();
    let len = bytes.len();
    let ptr = Box::leak(bytes).as_ptr();
    pack(ptr, len)
}

/// Read a non-secret variable through the host import.
fn variable(name: &str) -> Option<String> {
    // SAFETY: name points at valid UTF-8 for the duration of the call; the
    // host writes the value into memory from our own `alloc`.
    let packed = unsafe { get_variable(name.as_ptr(), name.len() as i32) };
    if packed == 0 {
        return None;
    }
    let ptr = (packed >> 32) as u32 as *const u8;
    let len = (packed & 0xffff_ffff) as usize;
    if ptr.is_null() || len == 0 {
        return None;
    }
    // SAFETY: the host guarantees ptr..ptr+len is the value it just wrote.
    let bytes = unsafe { slice::from_raw_parts(ptr, len) };
    str::from_utf8(bytes).ok().map(str::to_owned)
}

/// Extract the string value of `"key": "..."` from the host's JSON. Handles
/// the escapes the host's serializer can emit for our fields.
fn json_string_field<'a>(json: &'a str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let after_key = &json[json.find(&needle)? + needle.len()..];
    let after_colon = after_key[after_key.find(':')? + 1..].trim_start();
    let mut chars = after_colon.strip_prefix('"')?.chars();
    let mut value = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(value),
            '\\' => match chars.next()? {
                'n' => value.push('\n'),
                't' => value.push('\t'),
                'r' => value.push('\r'),
                other => value.push(other),
            },
            other => value.push(other),
        }
    }
}

/// The raw `"headers": { ... }` object body from the host's JSON, so
/// existing headers can be preserved verbatim.
fn json_headers_body(json: &str) -> &str {
    let Some(key_at) = json.find("\"headers\"") else {
        return "";
    };
    let Some(open_offset) = json[key_at..].find('{') else {
        return "";
    };
    let body_start = key_at + open_offset + 1;
    let mut depth = 1usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in json[body_start..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return json[body_start..body_start + offset].trim();
                }
            }
            _ => {}
        }
    }
    ""
}

fn fnv1a_hex(data: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in data {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn json_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            ch if (ch as u32) < 0x20 => escaped.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => escaped.push(ch),
        }
    }
    escaped
}

/// Host entry point: JSON request in, JSON `{"headers": {...}}` out, both as
/// packed pointer/length. See the crate docs for the exact contract.
#[no_mangle]
pub extern "C" fn sign_request(ptr: *const u8, len: i32) -> i64 {
    if ptr.is_null() || len <= 0 {
        return leak_string("{\"headers\":{}}".to_owned());
    }
    // SAFETY: the host wrote len bytes of UTF-8 JSON at ptr.
    let bytes = unsafe { slice::from_raw_parts(ptr, len as usize) };
    let Ok(json) = str::from_utf8(bytes) else {
        return leak_string("{\"headers\":{}}".to_owned());
    };
    let method = json_string_field(json, "method").unwrap_or_default();
    let url = json_string_field(json, "url").unwrap_or_default();
    let signature = fnv1a_hex(format!("{method}\n{url}").as_bytes());

    let mut headers = String::new();
    let existing = json_headers_body(json);
    if !existing.is_empty() {
        headers.push_str(existing);
        headers.push(',');
    }
    headers.push_str(&format!("\"X-Nyawit-Signature\":\"{signature}\""));
    if let Some(key_id) = variable("key_id") {
        headers.push_str(&format!(
            ",\"X-Nyawit-Key-Id\":\"{}\"",
            json_escape(&key_id)
        ));
    }
    leak_string(format!("{{\"headers\":{{{headers}}}}}"))
}
