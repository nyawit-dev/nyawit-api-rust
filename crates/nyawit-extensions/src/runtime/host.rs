// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//! The sandboxed WASM host for `auth` extensions, built on Wasmtime.
//!
//! # Loading: manifest plus user grant, no bypass
//!
//! There is deliberately no way to load a bare module: the only
//! constructor is [`AuthExtension::from_manifest_and_wasm`], which
//! requires a validated manifest of kind `auth` declaring `auth.sign`
//! *and* a user grant covering every permission the manifest declares.
//! Declaring a permission is not granting it. Modules are binary WASM
//! only (the `\0asm` magic is checked, so WAT text is rejected even
//! though Wasmtime could parse it) and at most [`MAX_MODULE_BYTES`].
//!
//! # Guest contract (core WASM, no WASI)
//!
//! A guest module must export:
//!
//! - `memory` — its linear memory;
//! - `alloc(i32) -> i32` — allocate `len` bytes, return the pointer;
//! - `sign_request(ptr: i32, len: i32) -> i64` — read a UTF-8 JSON request
//!   `{"method": "...", "url": "...", "headers": {"Name": "value"}}` at
//!   `ptr..ptr+len`, return a packed `(ptr << 32) | len` pointing at a UTF-8
//!   JSON response `{"headers": {"Name": "value"}}` with the headers to set
//!   on the outgoing request.
//!
//! A guest may import exactly one host function:
//!
//! - `env.get_variable(ptr: i32, len: i32) -> i64` — read a variable name at
//!   `ptr..ptr+len`, return a packed pointer/length to its value written into
//!   guest memory (via the guest's own `alloc`), or `0` when the variable is
//!   missing, secret, or the extension lacks the `variables.read` permission.
//!   Secret variables are never exposed, permission or not: [`Variables`]
//!   cannot even hold a secret value, only a secret *name*.
//!
//! # What the guest sees of the request: redacted
//!
//! The [`SignRequest`] handed to the guest is redacted first
//! ([`redact_sign_request`]): the values of credential headers
//! (`Authorization`, `Cookie`, any header whose name carries a
//! credential word — `X-Custom-Api-Key`, `X-My-Token`, … — and any
//! header the caller names in [`SignRequest::credential_names`], the
//! custom API-key header above all), token-like query *and fragment*
//! parameters (`token`, `access_token`, `api_key`, `secret`,
//! `password`, a custom API-key parameter, …), the whole URL
//! userinfo (username included: it is often an e-mail or a token),
//! and every occurrence of a known secret value anywhere in the URL
//! or header values — raw, percent-encoded, or form-encoded — are
//! replaced by the placeholder [`REDACTED`] (`{{redacted}}`). The
//! guest sees that a credential is present, never what it is, and
//! signs the redacted form. A guest that returns a header value
//! containing the placeholder has that header dropped by the host
//! (and [`validate_sign_response`] rejects it outright), so the
//! placeholder can never overwrite the real credential.
//!
//! # What the guest may return
//!
//! Returned headers are validated before the caller sees them: at most
//! [`MAX_RESPONSE_HEADERS`], RFC 9110 token names, values without CR/LF
//! or other controls and without the [`REDACTED`] placeholder, no
//! case-insensitive duplicates, and no framing or hop-by-hop headers
//! (`Host`, `Content-Length`, `Transfer-Encoding`, `Connection`). A
//! violation fails the whole call.
//!
//! Anything else — WASI, files, network, other imports — does not exist in
//! this host: a module importing it fails to load. Execution is bounded by a
//! fuel budget ([`DEFAULT_FUEL`] unless overridden) and a memory cap, so a
//! guest cannot hang or exhaust the application.
//!
//! `wit/since_v0.4.0/nyawit.wit` documents the same contract in WIT form for
//! a future component-model host.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use wasmtime::{
    Caller, Config, Engine, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder,
    TypedFunc,
};

use crate::error::{ExtensionError, Result};
use crate::host_budget::{DeadlineWatchdog, HostCallBudget, HostCallKind, SIGN_DEADLINE};
use crate::manifest::{ExtensionKind, Manifest};
use crate::permission::Permission;

/// Fuel granted to one `sign_request` call by default. Signing is hashing
/// plus JSON shuffling; this is generous for that and still stops a guest
/// that loops forever in well under a second.
pub const DEFAULT_FUEL: u64 = 10_000_000;

/// Largest JSON payload (either direction) the host will move across the
/// boundary.
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
/// Guest linear-memory cap.
const MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
/// Longest variable name the guest may ask for.
const MAX_VARIABLE_NAME_BYTES: usize = 1024;

/// Largest guest module the host will load. Signing guests are small;
/// the cap keeps a hostile or corrupt archive from making the host
/// compile unbounded code.
pub const MAX_MODULE_BYTES: usize = 8 * 1024 * 1024;

/// Most headers one `sign_request` call may return.
pub const MAX_RESPONSE_HEADERS: usize = 32;

/// Longest returned header name / value the host accepts.
const MAX_HEADER_NAME_BYTES: usize = 128;
const MAX_HEADER_VALUE_BYTES: usize = 8 * 1024;

/// The placeholder a guest sees instead of a credential value, in
/// redacted headers, token-like query/fragment parameters, URL
/// userinfo, and anywhere a known secret value occurred. It is not a
/// variable reference and is never resolved; a returned header whose
/// value contains it anywhere is dropped by the host and rejected by
/// [`validate_sign_response`].
pub const REDACTED: &str = "{{redacted}}";

/// The request handed to a signing guest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignRequest {
    /// HTTP method, e.g. `GET`.
    pub method: String,
    /// Request URL. Callers pass the resolved URL; the host redacts
    /// credentials and known secret values out of it (see
    /// [`redact_sign_request`]) before the guest sees it.
    pub url: String,
    /// Headers already on the request, by name. Credential headers are
    /// redacted to [`REDACTED`] before the guest sees them.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Header/query/fragment parameter names the caller knows carry a
    /// credential under a custom name no heuristic can guess (the
    /// configured API-key header or query parameter, above all).
    /// Their values are redacted whatever they are called. Host-only:
    /// never serialised to the guest.
    #[serde(skip)]
    pub credential_names: Vec<String>,
}

/// What a signing guest returns: headers to set on the outgoing request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignResponse {
    /// Headers to set (replacing same-named existing headers).
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

/// The variables a guest may look up through `env.get_variable`.
///
/// This type structurally cannot hold a secret value: non-secret
/// variables carry their value, secret variables are recorded by name
/// only ([`Variables::mark_secret`]). Cloning a `Variables` into the
/// guest's host state therefore never clones a secret anywhere.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Variables {
    values: BTreeMap<String, String>,
    secret_names: std::collections::BTreeSet<String>,
}

impl Variables {
    /// An empty variable set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add (or replace) a non-secret variable. A name previously marked
    /// secret becomes readable again: the caller is stating it is not
    /// secret after all.
    pub fn insert(&mut self, name: impl Into<String>, value: impl Into<String>) -> &mut Self {
        let name = name.into();
        self.secret_names.remove(&name);
        self.values.insert(name, value.into());
        self
    }

    /// Mark `name` secret. Only the name is kept — the value is never
    /// accepted here, so it cannot leak through this type — and any
    /// value previously inserted under the name is dropped.
    pub fn mark_secret(&mut self, name: impl Into<String>) -> &mut Self {
        let name = name.into();
        self.values.remove(&name);
        self.secret_names.insert(name);
        self
    }

    /// Whether `name` is marked secret.
    pub fn is_secret(&self, name: &str) -> bool {
        self.secret_names.contains(name)
    }

    /// The value a guest is allowed to see for `name`: `Some` only for
    /// existing non-secret variables.
    pub fn get_non_secret(&self, name: &str) -> Option<&str> {
        if self.secret_names.contains(name) {
            return None;
        }
        self.values.get(name).map(String::as_str)
    }
}

struct HostState {
    variables: Variables,
    variables_allowed: bool,
    limits: StoreLimits,
    budget: HostCallBudget,
}

/// A loaded `auth` extension guest, ready to sign requests.
///
/// Loading compiles the module once; each [`AuthExtension::sign_request`]
/// call runs in a fresh store/instance, so no guest state leaks between
/// requests.
pub struct AuthExtension {
    engine: Engine,
    module: Module,
    manifest: Manifest,
    fuel: u64,
}

impl AuthExtension {
    /// Load a guest module for the extension described by `manifest`,
    /// under the permissions the user granted it (`granted`).
    ///
    /// All of these must hold, or loading fails:
    ///
    /// - the manifest validates (see [`Manifest::validate`]);
    /// - its kind is `auth` and it declares `auth.sign` (the matrix
    ///   already forces the declaration for the kind);
    /// - `granted` covers *every* permission the manifest declares —
    ///   the user approved exactly what was declared, no more is used;
    /// - `wasm` is a binary module (WAT text is rejected) of at most
    ///   [`MAX_MODULE_BYTES`], importing nothing but `env.get_variable`.
    ///
    /// There is no manifest-free or grant-free constructor: a module
    /// that nobody declared and nobody approved does not run.
    pub fn from_manifest_and_wasm(
        manifest: Manifest,
        wasm: &[u8],
        granted: &[Permission],
    ) -> Result<Self> {
        manifest.validate()?;
        if manifest.kind != ExtensionKind::Auth {
            return Err(ExtensionError::WrongKind {
                id: manifest.id.clone(),
                kind: manifest.kind,
            });
        }
        manifest.require_permission(Permission::AuthSign)?;
        for permission in &manifest.permissions {
            if !granted.contains(permission) {
                return Err(ExtensionError::MissingGrant {
                    id: manifest.id.clone(),
                    permission: *permission,
                });
            }
        }
        if wasm.len() > MAX_MODULE_BYTES {
            return Err(ExtensionError::ModuleTooLarge {
                size: wasm.len(),
                limit: MAX_MODULE_BYTES,
            });
        }
        if !wasm.starts_with(b"\0asm") {
            return Err(ExtensionError::InvalidModule(
                "module is not binary WASM (WAT text is not accepted)".to_owned(),
            ));
        }
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        let engine =
            Engine::new(&config).map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let module =
            Module::new(&engine, wasm).map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        for import in module.imports() {
            if import.module() != "env" || import.name() != "get_variable" {
                return Err(ExtensionError::InvalidModule(format!(
                    "unsupported import {}.{}: guests may only import env.get_variable",
                    import.module(),
                    import.name()
                )));
            }
        }
        Ok(Self {
            engine,
            module,
            manifest,
            fuel: DEFAULT_FUEL,
        })
    }

    /// Override the per-call fuel budget.
    pub fn with_fuel(mut self, fuel: u64) -> Self {
        self.fuel = fuel;
        self
    }

    /// The manifest this guest was loaded with.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Run the guest's `sign_request` export over `request`, letting it
    /// read non-secret values from `variables` (subject to permission).
    ///
    /// `secret_values` are the resolved secret values that may occur in
    /// `request` (from `{{secret}}` substitution); they are used only
    /// to scrub the request before the guest sees it (see
    /// [`redact_sign_request`]) and are never stored in the guest's
    /// host state. Pass every secret value that resolution may have
    /// placed in the URL or headers.
    pub fn sign_request(
        &self,
        request: &SignRequest,
        variables: &Variables,
        secret_values: &[&str],
    ) -> Result<SignResponse> {
        let redacted = redact_sign_request(request, secret_values);
        let variables_allowed = self.manifest.has_permission(Permission::VariablesRead);
        let state = HostState {
            variables: variables.clone(),
            variables_allowed,
            limits: StoreLimitsBuilder::new()
                .memory_size(MAX_MEMORY_BYTES)
                .instances(1)
                .memories(1)
                .tables(4)
                .table_elements(10_000)
                .build(),
            budget: HostCallBudget::new(SIGN_DEADLINE),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        store.set_epoch_deadline(1);
        let _watchdog = DeadlineWatchdog::start(self.engine.clone(), SIGN_DEADLINE);
        store
            .set_fuel(self.fuel)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;

        let mut linker = Linker::new(&self.engine);
        linker
            .func_wrap("env", "get_variable", host_get_variable)
            .map_err(|e| ExtensionError::InvalidModule(e.to_string()))?;
        let instance = linker
            .instantiate(&mut store, &self.module)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;

        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| missing_export("memory"))?;
        let alloc: TypedFunc<i32, i32> = instance
            .get_typed_func(&mut store, "alloc")
            .map_err(|_| missing_export("alloc(i32) -> i32"))?;
        let sign_request: TypedFunc<(i32, i32), i64> = instance
            .get_typed_func(&mut store, "sign_request")
            .map_err(|_| missing_export("sign_request(i32, i32) -> i64"))?;

        let input =
            serde_json::to_vec(&redacted).map_err(|e| ExtensionError::Json(e.to_string()))?;
        if input.len() > MAX_PAYLOAD_BYTES {
            return Err(ExtensionError::Json(format!(
                "sign request JSON is {} bytes, over the {MAX_PAYLOAD_BYTES} byte limit",
                input.len()
            )));
        }
        let input_len = i32::try_from(input.len()).expect("payload cap fits i32");
        let input_ptr = alloc
            .call(&mut store, input_len)
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        write_guest(&memory, &mut store, input_ptr, &input)?;

        let packed = sign_request
            .call(&mut store, (input_ptr, input_len))
            .map_err(|e| ExtensionError::Guest(e.to_string()))?;
        let (output_ptr, output_len) = unpack(packed);
        if output_len > MAX_PAYLOAD_BYTES {
            return Err(ExtensionError::Guest(format!(
                "guest returned {output_len} bytes, over the {MAX_PAYLOAD_BYTES} byte limit"
            )));
        }
        let output = read_guest(&memory, &store, output_ptr, output_len)?;
        let mut response: SignResponse =
            serde_json::from_slice(&output).map_err(|e| ExtensionError::Json(e.to_string()))?;
        // A guest returning the placeholder — echoed back, embedded
        // in a larger value (`Bearer {{redacted}}`), or under a new
        // name — must not overwrite a real credential with it, nor
        // send it on the wire. Such headers are dropped here;
        // `validate_sign_response` rejects them for direct callers.
        response
            .headers
            .retain(|_name, value| !value.contains(REDACTED));
        validate_sign_response(&response)?;
        Ok(response)
    }
}

/// Name segments (split on non-alphanumerics, lowercased) that mark a
/// header or parameter as carrying a credential, whatever custom
/// prefix or suffix surrounds them: `X-Custom-Api-Key`, `X-My-Token`,
/// `X-Session-Id` and friends are credentials by name.
const CREDENTIAL_SEGMENTS: [&str; 20] = [
    "authorization",
    "authentication",
    "auth",
    "cookie",
    "token",
    "secret",
    "password",
    "passwd",
    "pwd",
    "credential",
    "credentials",
    "session",
    "signature",
    "sig",
    "key",
    "apikey",
    "private",
    "bearer",
    "jwt",
    "otp",
];

/// Concatenated spellings with no separator to split on.
const CREDENTIAL_JOINED: [&str; 10] = [
    "apikey",
    "accesstoken",
    "refreshtoken",
    "idtoken",
    "clientsecret",
    "privatekey",
    "secretkey",
    "sessionid",
    "authkey",
    "xapikey",
];

/// Whether `name` (a header or query/fragment parameter name) marks
/// its value as a credential. The name is percent-decoded first, so
/// `api%5Fkey` cannot slip past, and compared segment by segment so
/// `monkey` and `author` do not match while `x-custom-api-key` does.
fn is_credential_name(name: &str) -> bool {
    let decoded = percent_decode_lossy(name).to_ascii_lowercase();
    let joined: String = decoded
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    if CREDENTIAL_JOINED.iter().any(|word| joined.contains(word)) {
        return true;
    }
    decoded
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|segment| CREDENTIAL_SEGMENTS.contains(&segment))
}

/// Parameter names that are credentials only as parameters (an OAuth
/// authorization `code` in a query or fragment), on top of
/// [`is_credential_name`].
fn is_credential_param(name: &str) -> bool {
    is_credential_name(name)
        || percent_decode_lossy(name).eq_ignore_ascii_case("code")
        || percent_decode_lossy(name).eq_ignore_ascii_case("assertion")
}

/// Percent-decode for *comparison* purposes; malformed escapes and
/// non-UTF-8 bytes stay literal-ish (lossy), which only ever makes a
/// name less likely to match, never a value more visible.
fn percent_decode_lossy(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Replace every occurrence of `secret` in `text` with [`REDACTED`],
/// however it was encoded on the way in: raw, percent-encoded (any
/// mix of encoded and literal bytes, either hex case), form-encoded
/// (`+` for a space), or encoded more than once. Matching runs over
/// a decoded view of the text with each decoded byte mapped back to
/// the span it came from, so the replacement lands on the original
/// bytes. Over-redaction is possible (a literal `a+b` where the
/// secret is `a b`); under-redaction is the failure this avoids.
pub fn scrub_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() || text.is_empty() {
        return text.to_owned();
    }
    let mut out = text.to_owned();
    // One pass per encoding layer, plus the raw form; a handful of
    // passes bounds double/triple encoding without looping forever
    // on a secret that contains its own encoding.
    for _ in 0..4 {
        let before = out.clone();
        out = out.replace(secret, REDACTED);
        out = scrub_decoded(&out, secret.as_bytes(), false);
        out = scrub_decoded(&out, secret.as_bytes(), true);
        if out == before {
            break;
        }
    }
    out
}

/// One decode-aware pass of [`scrub_secret`]: `plus_as_space` picks
/// the form-encoding reading of `+`; the other pass keeps it literal
/// so a secret containing `+` still matches its percent-encoded
/// form. The decoded view is decoded again layer by layer (spans
/// composed back to the original text), so a double-encoded secret
/// matches at the layer where it becomes readable.
fn scrub_decoded(text: &str, secret: &[u8], plus_as_space: bool) -> String {
    if secret.is_empty() {
        return text.to_owned();
    }
    // The current view: decoded bytes plus, per byte, the span of
    // the original text it came from.
    let mut view: Vec<u8> = text.bytes().collect();
    let mut spans: Vec<(usize, usize)> = (0..text.len()).map(|i| (i, i + 1)).collect();
    for _layer in 0..4 {
        if let Some(replaced) = replace_in_view(text, &view, &spans, secret) {
            return replaced;
        }
        let (decoded, decoded_spans) = decode_view(&view, &spans, plus_as_space);
        if decoded == view {
            break;
        }
        view = decoded;
        spans = decoded_spans;
    }
    text.to_owned()
}

/// `text` with every occurrence of `secret` in the decoded `view`
/// replaced at its original span, or `None` when the view does not
/// contain the secret.
fn replace_in_view(
    text: &str,
    view: &[u8],
    spans: &[(usize, usize)],
    secret: &[u8],
) -> Option<String> {
    if view.len() < secret.len() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut at = 0;
    let mut found = false;
    while at + secret.len() <= view.len() {
        if &view[at..at + secret.len()] == secret {
            let start = spans[at].0;
            let end = spans[at + secret.len() - 1].1;
            out.push_str(&text[copied..start]);
            out.push_str(REDACTED);
            copied = end;
            at += secret.len();
            found = true;
        } else {
            at += 1;
        }
    }
    if !found {
        return None;
    }
    out.push_str(&text[copied..]);
    Some(out)
}

/// One percent-decoding layer over `view`, composing each decoded
/// byte's span back to the original text.
fn decode_view(
    view: &[u8],
    spans: &[(usize, usize)],
    plus_as_space: bool,
) -> (Vec<u8>, Vec<(usize, usize)>) {
    let mut decoded: Vec<u8> = Vec::with_capacity(view.len());
    let mut decoded_spans: Vec<(usize, usize)> = Vec::with_capacity(view.len());
    let mut i = 0;
    while i < view.len() {
        if view[i] == b'%'
            && i + 2 < view.len()
            && let (Some(hi), Some(lo)) = (hex_value(view[i + 1]), hex_value(view[i + 2]))
        {
            decoded.push((hi << 4) | lo);
            decoded_spans.push((spans[i].0, spans[i + 2].1));
            i += 3;
        } else if view[i] == b'+' && plus_as_space {
            decoded.push(b' ');
            decoded_spans.push(spans[i]);
            i += 1;
        } else {
            decoded.push(view[i]);
            decoded_spans.push(spans[i]);
            i += 1;
        }
    }
    (decoded, decoded_spans)
}

/// The request as a guest is allowed to see it: credential header
/// values (by name heuristic or [`SignRequest::credential_names`]),
/// token-like query and fragment parameter values, the whole URL
/// userinfo, and every occurrence of a value in `secret_values`
/// (anywhere in the method, URL, header names or values, in any
/// encoding) replaced by [`REDACTED`]. A literal credential nobody
/// named — a JWT, a `ghp_…` token, a private key pasted under an
/// innocuous header name or into an innocuous query parameter — is
/// still masked by shape ([`redact_token_patterns`]). Header and
/// parameter *names* survive, so the guest knows a credential is
/// present and signs the redacted form.
pub fn redact_sign_request(request: &SignRequest, secret_values: &[&str]) -> SignRequest {
    let scrub = |text: &str| -> String {
        let mut out = text.to_owned();
        for secret in secret_values {
            out = scrub_secret(&out, secret);
        }
        redact_token_patterns(&out)
    };
    let named_credential = |name: &str| {
        request
            .credential_names
            .iter()
            .any(|credential| credential.eq_ignore_ascii_case(name))
    };
    let headers = request
        .headers
        .iter()
        .map(|(name, value)| {
            let value = if is_credential_name(name) || named_credential(name) {
                REDACTED.to_owned()
            } else {
                scrub(value)
            };
            (scrub(name), value)
        })
        .collect();
    SignRequest {
        method: scrub(&request.method),
        url: redact_url(&scrub(&request.url), &request.credential_names),
        headers,
        credential_names: Vec::new(),
    }
}

/// The request/response body as a guest is allowed to see it:
/// every occurrence of a known secret value (any encoding, via
/// [`scrub_secret`]), credential-named fields in JSON-ish
/// (`"password": "..."`, `'api_key': '...'`), form pairs
/// (`password=...&...`), credential `key: value` lines, inline
/// `Bearer`/`Basic` tokens, and credential-shaped literals nobody
/// named ([`redact_token_patterns`]: JWTs, well-known token
/// prefixes, private-key blocks, long high-entropy values) are
/// replaced by [`REDACTED`]. A literal secret typed into the
/// body — never in the environment, so no caller can name its
/// value, and under a field name that looks like nothing — is
/// therefore still masked before a `transform`, `codegen`,
/// `protocol` or `exporter` guest sees it. Over-redaction of a
/// field merely *named* like a credential is acceptable;
/// under-redaction is the failure this avoids.
pub fn redact_body(text: &str, secret_values: &[&str]) -> String {
    let mut out = text.to_owned();
    for secret in secret_values {
        out = scrub_secret(&out, secret);
    }
    out = redact_quoted_credential_fields(&out);
    out = redact_form_credential_fields(&out);
    out = redact_credential_lines(&out);
    out = redact_inline_auth_tokens(&out);
    redact_token_patterns(&out)
}

/// The collection JSON as an `exporter` (or v0.4 scoped-collection)
/// guest is allowed to see it: the same redaction rule `transform`
/// and `codegen` guests already get, applied to the whole document
/// instead of one request.
///
/// Fail-closed by construction:
///
/// - input that is not valid JSON is refused outright — a guest
///   never receives the raw text "just in case" it was a collection;
/// - every credential-named field (`Authorization`, `api_key`,
///   `password`, `token`, …), every secret-marked variable
///   (`secret: true`, `type: "secret"`, a `secret_variables` map or
///   name list), and every header/variable entry whose name is a
///   credential has its value replaced by [`REDACTED`], unless the
///   value is already just a `{{variable}}` placeholder;
/// - the values found that way are then scrubbed out of *every*
///   other string in the document (descriptions, scripts, bodies,
///   URLs — any encoding, via [`scrub_secret`]), together with the
///   caller-supplied `secret_values` the document itself may not
///   name (resolved environment secrets above all);
/// - every remaining string still passes [`redact_body`] and, when
///   it carries a URL, the URL userinfo/query/fragment redaction,
///   so a literal credential typed into a body or script is masked
///   by its field name even when no caller knew its value.
///
/// Over-redaction of a field merely *named* like a credential is
/// acceptable; under-redaction is the failure this avoids. There is
/// deliberately no "include secrets" switch on this path: a guest
/// that needs the plain value is a guest that can exfiltrate it.
pub fn redact_collection_json(collection_json: &str, secret_values: &[&str]) -> Result<String> {
    let mut document: serde_json::Value = serde_json::from_str(collection_json).map_err(|e| {
        ExtensionError::Guest(format!(
            "exporter input is not valid collection JSON ({e}); refusing to hand the raw text to a guest"
        ))
    })?;
    let mut secrets: Vec<String> = secret_values
        .iter()
        .filter(|secret| !secret.is_empty())
        .map(|secret| (*secret).to_owned())
        .collect();
    let mut secret_names: Vec<String> = Vec::new();
    collect_collection_secrets(&document, &mut secrets, &mut secret_names);
    redact_collection_value(&mut document, &secrets, &secret_names, "");
    serde_json::to_string(&document).map_err(|e| ExtensionError::Json(e.to_string()))
}

/// Normalised JSON key for shape matching: lowercase alphanumerics
/// only, so `secret_variables`, `secretVariables` and
/// `secret-variables` are the same key.
fn normalised_key(key: &str) -> String {
    key.chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether `value` is already only a `{{variable}}` placeholder —
/// a reference, not a secret — and may cross to a guest as-is.
fn is_placeholder_only(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.starts_with("{{") && trimmed.ends_with("}}") && !trimmed[2..].contains("{{")
}

/// First pass of [`redact_collection_json`]: learn every secret
/// value and secret variable name the document itself declares, so
/// the second pass can scrub those values wherever else they occur.
fn collect_collection_secrets(
    value: &serde_json::Value,
    secrets: &mut Vec<String>,
    secret_names: &mut Vec<String>,
) {
    let push_secret = |secrets: &mut Vec<String>, candidate: &str| {
        if !candidate.is_empty()
            && !is_placeholder_only(candidate)
            && candidate != REDACTED
            && !secrets.iter().any(|known| known == candidate)
        {
            secrets.push(candidate.to_owned());
        }
    };
    match value {
        serde_json::Value::Object(map) => {
            // A name/value entry (header, variable, auth field):
            // secret when marked secret, typed secret, or named
            // like a credential.
            let entry_name = ["key", "name"]
                .iter()
                .find_map(|field| map.get(*field).and_then(serde_json::Value::as_str));
            if let (Some(name), Some(entry_value)) = (
                entry_name,
                map.get("value").and_then(serde_json::Value::as_str),
            ) {
                let marked = map
                    .get("secret")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
                    || map
                        .get("type")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("secret"));
                if marked || is_credential_name(name) {
                    push_secret(secrets, entry_value);
                    if marked && !secret_names.iter().any(|known| known == name) {
                        secret_names.push(name.to_owned());
                    }
                }
            }
            for (key, child) in map {
                let norm = normalised_key(key);
                match norm.as_str() {
                    // A map of secret variables: every value is a
                    // secret, every key a secret name.
                    "secretvariables" | "secrets" => match child {
                        serde_json::Value::Object(entries) => {
                            for (name, entry) in entries {
                                if !secret_names.iter().any(|known| known == name) {
                                    secret_names.push(name.clone());
                                }
                                if let Some(text) = entry.as_str() {
                                    push_secret(secrets, text);
                                }
                                collect_collection_secrets(entry, secrets, secret_names);
                            }
                        }
                        // A list of secret variable names.
                        serde_json::Value::Array(names) => {
                            for name in names.iter().filter_map(serde_json::Value::as_str) {
                                if !secret_names.iter().any(|known| known == name) {
                                    secret_names.push(name.to_owned());
                                }
                            }
                        }
                        _ => collect_collection_secrets(child, secrets, secret_names),
                    },
                    "secretnames" => {
                        if let serde_json::Value::Array(names) = child {
                            for name in names.iter().filter_map(serde_json::Value::as_str) {
                                if !secret_names.iter().any(|known| known == name) {
                                    secret_names.push(name.to_owned());
                                }
                            }
                        }
                    }
                    _ => {
                        // Identifier fields name a credential; they
                        // are not themselves credential values.
                        if !matches!(norm.as_str(), "key" | "name" | "type")
                            && is_credential_name(key)
                            && let Some(text) = child.as_str()
                        {
                            push_secret(secrets, text);
                        }
                        collect_collection_secrets(child, secrets, secret_names);
                    }
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_collection_secrets(item, secrets, secret_names);
            }
        }
        _ => {}
    }
}

/// Second pass of [`redact_collection_json`]: replace credential
/// values structurally, then scrub every known secret and every
/// credential-shaped string pattern out of what remains.
fn redact_collection_value(
    value: &mut serde_json::Value,
    secrets: &[String],
    secret_names: &[String],
    parent_key: &str,
) {
    match value {
        serde_json::Value::Object(map) => {
            let entry_name = ["key", "name"]
                .iter()
                .find_map(|field| map.get(*field).and_then(serde_json::Value::as_str))
                .map(str::to_owned);
            let entry_is_secret = entry_name.as_ref().is_some_and(|name| {
                is_credential_name(name) || secret_names.iter().any(|known| known == name)
            }) || map
                .get("secret")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
                || map
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("secret"));
            for (key, child) in map.iter_mut() {
                let norm = normalised_key(key);
                let credential_field = !matches!(norm.as_str(), "key" | "name" | "type")
                    && (is_credential_name(key)
                        || secret_names.iter().any(|known| known == key)
                        || (norm == "value" && entry_is_secret)
                        // Everything inside a secret-variables map.
                        || matches!(parent_key, "secretvariables" | "secrets"));
                if credential_field {
                    match child {
                        serde_json::Value::String(text)
                            if !text.is_empty() && !is_placeholder_only(text) =>
                        {
                            REDACTED.clone_into(text);
                            continue;
                        }
                        serde_json::Value::String(_) => continue,
                        // A credential field holding a structure
                        // (auth object, header list): recurse so
                        // its own credential fields are masked,
                        // never pass it through untouched.
                        _ => {}
                    }
                }
                redact_collection_value(child, secrets, secret_names, &norm);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                redact_collection_value(item, secrets, secret_names, parent_key);
            }
        }
        serde_json::Value::String(text) => {
            if is_placeholder_only(text) {
                return;
            }
            let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
            let mut out = redact_body(text, &secret_refs);
            if out.contains("://") {
                out = redact_url(&out, &[]);
            }
            *text = out;
        }
        _ => {}
    }
}

/// `"password": "value"` / `'api-key': 'value'` / `"token": value`
/// with the value replaced. The key string itself survives.
fn redact_quoted_credential_fields(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'"' && bytes[i] != b'\'' {
            i += 1;
            continue;
        }
        let Some(key_end) = scan_quoted(bytes, i) else {
            break;
        };
        let key = &text[i + 1..key_end - 1];
        let mut j = key_end;
        while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
            j += 1;
        }
        if j >= bytes.len() || bytes[j] != b':' || !is_credential_name(key) {
            i = key_end;
            continue;
        }
        j += 1;
        while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
            j += 1;
        }
        if j >= bytes.len() {
            break;
        }
        let (value_start, value_end, resume) = if bytes[j] == b'"' || bytes[j] == b'\'' {
            match scan_quoted(bytes, j) {
                Some(end) => (j + 1, end - 1, end),
                None => break,
            }
        } else {
            let mut end = j;
            while end < bytes.len() && !matches!(bytes[end], b',' | b'}' | b']' | b'\n') {
                end += 1;
            }
            let trimmed = text[j..end].trim_end().len();
            (j, j + trimmed, end)
        };
        if value_start >= value_end {
            i = resume;
            continue;
        }
        out.push_str(&text[copied..value_start]);
        out.push_str(REDACTED);
        copied = value_end;
        i = resume;
    }
    out.push_str(&text[copied..]);
    out
}

/// Index just past the closing quote of the quoted string
/// starting at `start`, honouring backslash escapes.
fn scan_quoted(bytes: &[u8], start: usize) -> Option<usize> {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            byte if byte == quote => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// `a=1&password=hunter2&b=2` (also `;`/newline separated) with
/// credential values replaced.
fn redact_form_credential_fields(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let (pair, separator, tail) = match rest.find(['&', ';', '\n']) {
            Some(at) => (&rest[..at], &rest[at..at + 1], &rest[at + 1..]),
            None => (rest, "", ""),
        };
        match pair.split_once('=') {
            Some((name, value))
                if !value.is_empty()
                    && is_credential_name(name.trim().trim_matches(['"', '\''])) =>
            {
                out.push_str(name);
                out.push('=');
                out.push_str(REDACTED);
            }
            _ => out.push_str(pair),
        }
        out.push_str(separator);
        if separator.is_empty() {
            break;
        }
        rest = tail;
    }
    out
}

/// Lines of the form `password: value` / `X-Api-Key: value`
/// (YAML-ish bodies, header blocks pasted into a body) with the
/// value replaced. Only a single-token credential key at line
/// start (after indentation) counts.
fn redact_credential_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        match trimmed.split_once(':') {
            Some((name, value))
                if !value.trim().is_empty()
                    && !name.contains(char::is_whitespace)
                    && is_credential_name(name.trim_matches(['"', '\''])) =>
            {
                out.push_str(&line[..indent]);
                out.push_str(name);
                out.push_str(": ");
                out.push_str(REDACTED);
            }
            _ => out.push_str(line),
        }
    }
    out
}

/// `Bearer <token>` / `Basic <token>` anywhere in the text.
fn redact_inline_auth_tokens(text: &str) -> String {
    let mut out = text.to_owned();
    for scheme in ["Bearer ", "bearer ", "Basic ", "basic "] {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(scheme) {
            let start = search_from + rel + scheme.len();
            let token_len = out[start..]
                .bytes()
                .take_while(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')
                })
                .count();
            if token_len >= 8 {
                out.replace_range(start..start + token_len, REDACTED);
                search_from = start + REDACTED.len();
            } else {
                search_from = start;
            }
        }
    }
    out
}

/// Credential-shaped literals masked by shape alone, for the
/// secret nobody named: not in the environment (so no caller can
/// scrub its value) and not under a credential-looking field name
/// (so the name heuristics above miss it) — `{"catatan": "ghp_…"}`,
/// `X-Custom: eyJ…`, `?data=AKIA…`. Four conservative passes:
///
/// - a PEM private-key block, whole (`BEGIN … PRIVATE KEY` to its
///   `END`, or to the end of the text when the block is truncated:
///   half a private key is still a private key);
/// - well-known token prefixes (`ghp_`, `github_pat_`, `glpat-`,
///   `xoxb-`, `sk-ant-`, `sk_live_`, `AKIA`, `AIza`, `ya29.`,
///   `npm_`, `hf_`, …) followed by a long enough token body;
/// - a JWT: three base64url segments, the header segment starting
///   `eyJ` (`{"`), as every real JWT header does;
/// - a long (≥40 chars) high-entropy value mixing lower case,
///   upper case and digits (Shannon entropy ≥ 4.7 bits/char) —
///   the shape of a random base64/base64url secret.
///
/// Ordinary data is deliberately spared: names, cities, numbers,
/// dates, e-mail addresses, URLs, UUIDs and pure-hex values
/// (hashes, git SHAs, etags) never match, and neither does a
/// merely long identifier. A short or low-entropy literal secret
/// under an innocuous name (a human password, a 32-char hex key)
/// still cannot be told apart from ordinary data by shape; that
/// residue is what caller-supplied `secret_values` and the
/// field-name heuristics are for.
pub fn redact_token_patterns(text: &str) -> String {
    let out = redact_private_key_blocks(text);
    let out = redact_prefixed_tokens(&out);
    let out = redact_jwts(&out);
    redact_high_entropy_values(&out)
}

/// Whether `byte` can be part of a token body.
fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')
}

/// Replace `text[start..end]` spans (ascending, non-overlapping)
/// with [`REDACTED`].
fn replace_spans(text: &str, spans: &[(usize, usize)]) -> String {
    if spans.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for &(start, end) in spans {
        out.push_str(&text[copied..start]);
        out.push_str(REDACTED);
        copied = end;
    }
    out.push_str(&text[copied..]);
    out
}

/// PEM private-key blocks, whole. The label between `BEGIN`/`END`
/// and `PRIVATE KEY` varies (`RSA`, `EC`, `OPENSSH`, none), and in
/// a JSON string the newlines arrive escaped — the markers
/// themselves are what is matched, so both forms are caught.
fn redact_private_key_blocks(text: &str) -> String {
    let mut spans = Vec::new();
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find("-----BEGIN ") {
        let start = search_from + rel;
        let label_end = (start + 64).min(text.len());
        let Some(marker) = text[start..label_end].find("PRIVATE KEY-----") else {
            search_from = start + "-----BEGIN ".len();
            continue;
        };
        let body_start = start + marker + "PRIVATE KEY-----".len();
        let end = match text[body_start..].find("-----END ") {
            Some(rel) => {
                let end_start = body_start + rel;
                let label_end = (end_start + 64).min(text.len());
                match text[end_start..label_end].find("PRIVATE KEY-----") {
                    Some(marker) => end_start + marker + "PRIVATE KEY-----".len(),
                    // An END marker for something else: the block
                    // is malformed, so fail closed to the text end.
                    None => text.len(),
                }
            }
            None => text.len(),
        };
        spans.push((start, end));
        search_from = end;
    }
    replace_spans(text, &spans)
}

/// Token prefixes whose presence is itself the credential signal,
/// with the shortest body that still counts (short bodies are
/// ordinary words that happen to start alike: `sk-` in prose,
/// `hf_` in an identifier).
const TOKEN_PREFIXES: &[(&str, usize)] = &[
    ("github_pat_", 30),
    ("ghp_", 30),
    ("gho_", 30),
    ("ghu_", 30),
    ("ghs_", 30),
    ("ghr_", 30),
    ("glpat-", 20),
    ("xoxb-", 10),
    ("xoxp-", 10),
    ("xoxa-", 10),
    ("xoxr-", 10),
    ("xoxs-", 10),
    ("xapp-", 10),
    ("sk-ant-", 20),
    ("sk-proj-", 20),
    ("sk_live_", 20),
    ("rk_live_", 20),
    ("whsec_", 20),
    ("sk-", 32),
    ("AIza", 30),
    ("ya29.", 20),
    ("SG.", 50),
    ("npm_", 30),
    ("hf_", 30),
    ("dop_v1_", 32),
    ("shpat_", 30),
    ("gsk_", 30),
    ("pplx-", 30),
    ("xai-", 30),
    ("sq0atp-", 20),
    ("sq0csp-", 20),
];

/// AWS access-key id prefixes: exactly 16 more upper-case/digit
/// characters follow, and the whole id is the credential.
const AWS_KEY_PREFIXES: &[&str] = &["AKIA", "ASIA", "ABIA", "ACCA"];

fn redact_prefixed_tokens(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for &(prefix, min_body) in TOKEN_PREFIXES {
        let mut search_from = 0;
        while let Some(rel) = text[search_from..].find(prefix) {
            let start = search_from + rel;
            search_from = start + prefix.len();
            // Mid-word occurrences are identifiers, not tokens
            // (`myghp_…`, the `sk-` inside `task-force…`). A
            // separator before the prefix — `/` in a URL path,
            // `=` in a query value, `-`/`_` gluing it to a label —
            // still counts: that is exactly where a pasted token
            // sits.
            if start > 0 && bytes[start - 1].is_ascii_alphanumeric() {
                continue;
            }
            let mut end = start + prefix.len();
            while end < bytes.len() && is_token_byte(bytes[end]) {
                end += 1;
            }
            // A sentence full stop or a trailing separator is not
            // part of the token.
            while end > start + prefix.len() && matches!(bytes[end - 1], b'.' | b'-') {
                end -= 1;
            }
            if end - (start + prefix.len()) >= min_body {
                spans.push((start, end));
            }
        }
    }
    for prefix in AWS_KEY_PREFIXES {
        let mut search_from = 0;
        while let Some(rel) = text[search_from..].find(prefix) {
            let start = search_from + rel;
            search_from = start + prefix.len();
            if start > 0 && bytes[start - 1].is_ascii_alphanumeric() {
                continue;
            }
            let body = &bytes[start + prefix.len()..];
            if body.len() >= 16
                && body[..16]
                    .iter()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                // Consume a longer upper-case/digit run whole: a
                // 20-char id with more glued on is still the id.
                let mut end = start + prefix.len() + 16;
                while end < bytes.len()
                    && (bytes[end].is_ascii_uppercase() || bytes[end].is_ascii_digit())
                {
                    end += 1;
                }
                spans.push((start, end));
            }
        }
    }
    spans.sort_unstable();
    spans.dedup();
    // Overlapping spans (a `sk-ant-…` also matching `sk-`) merge.
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for span in spans {
        match merged.last_mut() {
            Some(last) if span.0 < last.1 => last.1 = last.1.max(span.1),
            _ => merged.push(span),
        }
    }
    replace_spans(text, &merged)
}

/// JWTs: `eyJ<header>.<payload>.<signature>` in base64url. The
/// `eyJ` start (`{"` encoded) plus three segments is distinctive
/// enough that ordinary dotted values (host names, versions,
/// file names) never match.
fn redact_jwts(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find("eyJ") {
        let start = search_from + rel;
        search_from = start + 3;
        // Mid-word `eyJ` is an identifier; after a separator
        // (`/`, `=`, …) it is a JWT pasted into a path or value.
        if start > 0 && bytes[start - 1].is_ascii_alphanumeric() {
            continue;
        }
        let mut segments: Vec<(usize, usize)> = Vec::new();
        let mut at = start;
        loop {
            let seg_start = at;
            while at < bytes.len()
                && (bytes[at].is_ascii_alphanumeric() || matches!(bytes[at], b'-' | b'_'))
            {
                at += 1;
            }
            segments.push((seg_start, at));
            if at < bytes.len() && bytes[at] == b'.' && segments.len() < 3 {
                at += 1;
            } else {
                break;
            }
        }
        let lengths: Vec<usize> = segments.iter().map(|(s, e)| e - s).collect();
        // Header and payload carry JSON, so neither is tiny; the
        // signature may be empty (`alg: none`) but a present one
        // is never a couple of characters.
        if lengths.len() == 3
            && lengths[0] >= 10
            && lengths[1] >= 8
            && (lengths[2] == 0 || lengths[2] >= 8)
        {
            spans.push((start, segments[2].1));
            search_from = segments[2].1;
        }
    }
    replace_spans(text, &spans)
}

/// Long high-entropy values: the shape of a random base64 or
/// base64url secret pasted under an innocuous name. The bar is
/// set so ordinary data stays: at least 40 characters, lower
/// case, upper case and a digit all present, Shannon entropy at
/// least 4.7 bits/char, and not pure hex (hashes, git SHAs and
/// UUIDs are identifiers people legitimately share).
fn redact_high_entropy_values(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if !is_token_byte(bytes[at]) || bytes[at] == b'.' {
            at += 1;
            continue;
        }
        let start = at;
        while at < bytes.len() && is_token_byte(bytes[at]) && bytes[at] != b'.' {
            at += 1;
        }
        if looks_like_random_secret(&text[start..at]) {
            spans.push((start, at));
        }
    }
    replace_spans(text, &spans)
}

fn looks_like_random_secret(token: &str) -> bool {
    if token.len() < 40 {
        return false;
    }
    let (mut lower, mut upper, mut digit) = (false, false, false);
    let mut counts = [0u32; 128];
    for byte in token.bytes() {
        lower |= byte.is_ascii_lowercase();
        upper |= byte.is_ascii_uppercase();
        digit |= byte.is_ascii_digit();
        counts[byte as usize] += 1;
    }
    if !(lower && upper && digit) {
        return false;
    }
    // Pure hex (with `-`/`_` separators: a UUID) is an identifier
    // shape, not a secret shape.
    if token
        .bytes()
        .all(|b| b.is_ascii_hexdigit() || matches!(b, b'-' | b'_'))
    {
        return false;
    }
    let len = token.len() as f64;
    let entropy: f64 = counts
        .iter()
        .filter(|&&count| count > 0)
        .map(|&count| {
            let p = f64::from(count) / len;
            -p * p.log2()
        })
        .sum();
    entropy >= 4.7
}

/// Redact the userinfo and token-like query/fragment values of
/// `url`. Everything else — scheme, host, path, other parameters —
/// is preserved byte for byte.
fn redact_url(url: &str, credential_names: &[String]) -> String {
    let mut out = redact_userinfo(url);
    // Split off the fragment first: it carries OAuth implicit-flow
    // tokens (`#access_token=…`) and SPA callback parameters
    // (`#/callback?access_token=…`), neither of which may reach a
    // guest just because it sits after the `#`.
    let (before_fragment, fragment) = match out.find('#') {
        Some(hash) => {
            let fragment = out[hash..].to_owned();
            out.truncate(hash);
            (out, fragment)
        }
        None => (out, String::new()),
    };
    let mut out = match before_fragment.find('?') {
        Some(query_start) => {
            let (head, query) = before_fragment.split_at(query_start + 1);
            format!("{head}{}", redact_params(query, credential_names))
        }
        None => before_fragment,
    };
    if !fragment.is_empty() {
        out.push('#');
        out.push_str(&redact_fragment(&fragment[1..], credential_names));
    }
    out
}

/// `scheme://user:password@host` and `scheme://user@host` both
/// become `scheme://{{redacted}}@host`: the username is redacted
/// with the password, because it is routinely an e-mail address or
/// itself a token.
fn redact_userinfo(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_owned();
    };
    let authority_start = scheme_end + 3;
    let authority_end = url[authority_start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |offset| authority_start + offset);
    let Some(at) = url[authority_start..authority_end].rfind('@') else {
        return url.to_owned();
    };
    if at == 0 {
        return url.to_owned();
    }
    format!(
        "{}{REDACTED}{}",
        &url[..authority_start],
        &url[authority_start + at..]
    )
}

/// A fragment with its credential parameters redacted, whether it
/// is a bare parameter list (`access_token=…&state=…`) or a route
/// carrying one (`/callback?access_token=…`).
fn redact_fragment(fragment: &str, credential_names: &[String]) -> String {
    if let Some(query_start) = fragment.find('?') {
        let (head, query) = fragment.split_at(query_start + 1);
        return format!("{head}{}", redact_params(query, credential_names));
    }
    if fragment.contains('=') {
        return redact_params(fragment, credential_names);
    }
    fragment.to_owned()
}

/// `a=1&token=…;b=2` with credential values replaced, separators
/// and non-credential pairs preserved byte for byte.
fn redact_params(params: &str, credential_names: &[String]) -> String {
    let mut out = String::with_capacity(params.len());
    let mut rest = params;
    loop {
        let (pair, separator, tail) = match rest.find(['&', ';']) {
            Some(at) => (&rest[..at], &rest[at..at + 1], &rest[at + 1..]),
            None => (rest, "", ""),
        };
        match pair.split_once('=') {
            Some((name, _))
                if is_credential_param(name)
                    || credential_names
                        .iter()
                        .any(|credential| credential.eq_ignore_ascii_case(name)) =>
            {
                out.push_str(name);
                out.push('=');
                out.push_str(REDACTED);
            }
            _ => out.push_str(pair),
        }
        out.push_str(separator);
        if separator.is_empty() {
            break;
        }
        rest = tail;
    }
    out
}

/// Headers a guest may never set: framing and hop-by-hop headers belong
/// to the transport, and letting a guest set them would let it smuggle
/// a second request or corrupt the one being signed.
const FORBIDDEN_RESPONSE_HEADERS: [&str; 4] =
    ["host", "content-length", "transfer-encoding", "connection"];

/// Check a guest's returned headers before the caller applies them:
/// count cap, RFC 9110 token names, values free of CR/LF and other
/// controls (tab aside) and of the [`REDACTED`] placeholder anywhere
/// in the value, no case-insensitive duplicates, and no
/// [`FORBIDDEN_RESPONSE_HEADERS`]. Any violation rejects the whole
/// response; nothing is applied partially.
pub fn validate_sign_response(response: &SignResponse) -> Result<()> {
    if response.headers.len() > MAX_RESPONSE_HEADERS {
        return Err(ExtensionError::InvalidHeader(format!(
            "{} headers, over the {MAX_RESPONSE_HEADERS} header limit",
            response.headers.len()
        )));
    }
    let mut seen: Vec<String> = Vec::new();
    for (name, value) in &response.headers {
        if name.is_empty()
            || name.len() > MAX_HEADER_NAME_BYTES
            || !name.bytes().all(is_header_name_byte)
        {
            return Err(ExtensionError::InvalidHeader(format!(
                "bad header name {name:?}"
            )));
        }
        if FORBIDDEN_RESPONSE_HEADERS
            .iter()
            .any(|forbidden| name.eq_ignore_ascii_case(forbidden))
        {
            return Err(ExtensionError::InvalidHeader(format!(
                "guests may not set the {name} header"
            )));
        }
        let lowered = name.to_ascii_lowercase();
        if seen.contains(&lowered) {
            return Err(ExtensionError::InvalidHeader(format!(
                "duplicate header {name:?} (header names compare case-insensitively)"
            )));
        }
        seen.push(lowered);
        if value.contains(REDACTED) {
            return Err(ExtensionError::InvalidHeader(format!(
                "value for header {name:?} contains the {REDACTED} placeholder"
            )));
        }
        if value.len() > MAX_HEADER_VALUE_BYTES
            || value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f)
        {
            return Err(ExtensionError::InvalidHeader(format!(
                "bad value for header {name:?}: control characters (including CR/LF)                  and values over {MAX_HEADER_VALUE_BYTES} bytes are rejected"
            )));
        }
    }
    Ok(())
}

/// RFC 9110 `token` characters, the legal header-name alphabet.
fn is_header_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

fn missing_export(name: &str) -> ExtensionError {
    ExtensionError::InvalidModule(format!("guest does not export {name}"))
}

fn pack(ptr: i32, len: usize) -> i64 {
    let len = u32::try_from(len).unwrap_or(u32::MAX);
    i64::from_ne_bytes((u64::from(ptr.cast_unsigned()) << 32 | u64::from(len)).to_ne_bytes())
}

fn unpack(packed: i64) -> (i32, usize) {
    let bits = u64::from_ne_bytes(packed.to_ne_bytes());
    let ptr = u32::try_from(bits >> 32).unwrap_or(u32::MAX).cast_signed();
    let len = usize::try_from(bits & 0xffff_ffff).unwrap_or(usize::MAX);
    (ptr, len)
}

fn read_guest(memory: &Memory, store: &Store<HostState>, ptr: i32, len: usize) -> Result<Vec<u8>> {
    let start = usize::try_from(ptr)
        .map_err(|_| ExtensionError::Guest(format!("guest returned negative pointer {ptr}")))?;
    let mut buffer = vec![0u8; len];
    memory
        .read(store, start, &mut buffer)
        .map_err(|e| ExtensionError::Guest(e.to_string()))?;
    Ok(buffer)
}

fn write_guest(
    memory: &Memory,
    store: &mut Store<HostState>,
    ptr: i32,
    bytes: &[u8],
) -> Result<()> {
    let start = usize::try_from(ptr).map_err(|_| {
        ExtensionError::Guest(format!("guest alloc returned negative pointer {ptr}"))
    })?;
    memory
        .write(store, start, bytes)
        .map_err(|e| ExtensionError::Guest(e.to_string()))
}

/// The one host import. Every failure mode (missing, secret, no permission,
/// malformed name) is the same empty answer, so a guest cannot probe which
/// variables exist.
fn host_get_variable(mut caller: Caller<'_, HostState>, ptr: i32, len: i32) -> i64 {
    let Ok(name_len) = usize::try_from(len) else {
        return 0;
    };
    if name_len == 0 || name_len > MAX_VARIABLE_NAME_BYTES || !caller.data().variables_allowed {
        return 0;
    }
    if caller
        .data_mut()
        .budget
        .charge(HostCallKind::Variable, name_len)
        .is_err()
    {
        return 0;
    }
    let Some(memory) = caller
        .get_export("memory")
        .and_then(wasmtime::Extern::into_memory)
    else {
        return 0;
    };
    let Ok(name_start) = usize::try_from(ptr) else {
        return 0;
    };
    let mut name_bytes = vec![0u8; name_len];
    if memory.read(&caller, name_start, &mut name_bytes).is_err() {
        return 0;
    }
    let Ok(name) = std::str::from_utf8(&name_bytes) else {
        return 0;
    };
    let Some(value) = caller
        .data()
        .variables
        .get_non_secret(name)
        .map(str::to_owned)
    else {
        return 0;
    };
    let Ok(alloc) = caller
        .get_export("alloc")
        .and_then(wasmtime::Extern::into_func)
        .ok_or(())
        .and_then(|func| func.typed::<i32, i32>(&caller).map_err(|_| ()))
    else {
        return 0;
    };
    let Ok(value_len) = i32::try_from(value.len()) else {
        return 0;
    };
    let Ok(value_ptr) = alloc.call(&mut caller, value_len) else {
        return 0;
    };
    let Ok(value_start) = usize::try_from(value_ptr) else {
        return 0;
    };
    if memory
        .write(&mut caller, value_start, value.as_bytes())
        .is_err()
    {
        return 0;
    }
    pack(value_ptr, value.len())
}

/// Load and compile an installed `auth` extension from
/// `extensions_dir/<id>/`, refusing symlinks at the folder,
/// manifest, or any component of `entry`. Compiled modules are
/// cached by `(directory, manifest mtime, wasm mtime, granted)`
/// so repeated sends skip Wasmtime compilation while any file
/// update (local override, update, repair) or grant change
/// reloads through [`AuthExtension::from_manifest_and_wasm`].
#[allow(clippy::items_after_statements)]
pub fn load_auth_extension_from_dir(
    extensions_dir: &std::path::Path,
    id: &str,
    granted: &[Permission],
) -> Result<std::sync::Arc<AuthExtension>> {
    use std::io::Read as _;
    use std::time::SystemTime;

    if !crate::manifest::valid_extension_id(id) {
        return Err(ExtensionError::InvalidId(id.to_owned()));
    }
    let dir = extensions_dir.join(id);
    if std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(ExtensionError::InvalidModule(format!(
            "extension folder {id:?} is a symlink"
        )));
    }
    let manifest_path = dir.join("extension.toml");
    if std::fs::symlink_metadata(&manifest_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(ExtensionError::InvalidModule(format!(
            "extension manifest for {id:?} is a symlink"
        )));
    }
    let manifest = Manifest::from_path(&manifest_path)?;
    if manifest.id != id {
        return Err(ExtensionError::InvalidModule(format!(
            "extension folder {id:?} holds manifest id {:?}",
            manifest.id
        )));
    }
    if manifest.kind != ExtensionKind::Auth {
        return Err(ExtensionError::WrongKind {
            id: manifest.id,
            kind: manifest.kind,
        });
    }
    let entry = manifest
        .entry
        .clone()
        .ok_or_else(|| ExtensionError::MissingEntry {
            id: manifest.id.clone(),
            kind: manifest.kind,
        })?;
    let mut walked = dir.clone();
    for component in std::path::Path::new(&entry).components() {
        walked.push(component);
        if std::fs::symlink_metadata(&walked).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(ExtensionError::InvalidModule(format!(
                "extension entry {entry:?} is reached through a symlink"
            )));
        }
    }
    let manifest_mtime = std::fs::metadata(&manifest_path)
        .and_then(|meta| meta.modified())
        .ok();
    let wasm_mtime = std::fs::metadata(&walked)
        .and_then(|meta| meta.modified())
        .ok();

    type AuthCacheKey = (
        std::path::PathBuf,
        Option<SystemTime>,
        Option<SystemTime>,
        Vec<Permission>,
    );
    type AuthCacheMap = BTreeMap<String, (AuthCacheKey, std::sync::Arc<AuthExtension>)>;
    static CACHE: std::sync::LazyLock<std::sync::Mutex<AuthCacheMap>> =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(BTreeMap::new()));

    let key: AuthCacheKey = (dir, manifest_mtime, wasm_mtime, granted.to_vec());
    {
        let cache = CACHE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((cached_key, ext)) = cache.get(id)
            && *cached_key == key
        {
            return Ok(std::sync::Arc::clone(ext));
        }
    }

    let mut wasm = Vec::new();
    std::fs::File::open(&walked)
        .and_then(|file| {
            file.take((MAX_MODULE_BYTES as u64) + 1)
                .read_to_end(&mut wasm)
        })
        .map_err(|source| ExtensionError::Io {
            path: walked.clone(),
            source,
        })?;
    let extension = std::sync::Arc::new(AuthExtension::from_manifest_and_wasm(
        manifest, &wasm, granted,
    )?);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.insert(id.to_owned(), (key, std::sync::Arc::clone(&extension)));
    Ok(extension)
}

#[cfg(test)]
mod redact_body_tests {
    use super::*;

    #[test]
    fn literal_secrets_in_body_fields_are_masked_without_known_values() {
        // No secret_values at all: the literal was typed into the
        // body, never in the environment. Field names mask it.
        let body = r#"{"user":"ringga","password":"hunter2-literal","nested":{"api_key":"sk-literal-123"},"note":"keep me"}"#;
        let out = redact_body(body, &[]);
        assert!(!out.contains("hunter2-literal"), "{out}");
        assert!(!out.contains("sk-literal-123"), "{out}");
        assert!(out.contains("ringga") && out.contains("keep me"), "{out}");
        assert!(out.contains(REDACTED), "{out}");

        let form = "grant_type=password&password=hunter2-literal&client_id=abc";
        let out = redact_body(form, &[]);
        assert!(!out.contains("hunter2-literal"), "{out}");
        assert!(out.contains("client_id=abc"), "{out}");

        let lines = "X-Api-Key: sk-literal-123\nAccept: application/json";
        let out = redact_body(lines, &[]);
        assert!(!out.contains("sk-literal-123"), "{out}");
        assert!(out.contains("application/json"), "{out}");

        let inline = "Authorization: Bearer abcdefghijklmnopqrstuvwxyz";
        let out = redact_body(inline, &[]);
        assert!(!out.contains("abcdefghijklmnopqrstuvwxyz"), "{out}");

        // Known secret values are scrubbed wherever they occur,
        // even under an innocent field name.
        let out = redact_body(
            r#"{"note":"the value is s3cr3t-value ok"}"#,
            &["s3cr3t-value"],
        );
        assert!(!out.contains("s3cr3t-value"), "{out}");
    }
    #[test]
    fn collection_json_is_redacted_structurally_and_by_value() {
        let collection = r#"{
            "name": "Demo",
            "description": "token is env-secret-value, keep the rest",
            "auth": {"type": "bearer", "token": "bearer-literal-1"},
            "headers": [
                {"key": "Authorization", "value": "Bearer bearer-literal-1"},
                {"key": "Accept", "value": "application/json"}
            ],
            "variables": [
                {"key": "innocent", "value": "env-secret-value", "secret": true},
                {"key": "typed", "value": "typed-secret-2", "type": "secret"},
                {"key": "base", "value": "https://user:pass@api.example.com/v1?api_key=query-secret&ok=1"},
                {"key": "ref", "value": "{{innocent}}"}
            ],
            "secret_variables": {"hidden": "map-secret-3"},
            "body": "{\"password\":\"body-literal-4\"}",
            "script": "const k = 'map-secret-3';"
        }"#;
        let out = redact_collection_json(collection, &["caller-secret-5"]).expect("valid JSON");
        for secret in [
            "env-secret-value",
            "bearer-literal-1",
            "typed-secret-2",
            "map-secret-3",
            "body-literal-4",
            "query-secret",
            "user:pass",
        ] {
            assert!(!out.contains(secret), "{secret} leaked: {out}");
        }
        assert!(out.contains(REDACTED), "{out}");
        assert!(out.contains("application/json"), "{out}");
        assert!(out.contains("keep the rest"), "{out}");
        assert!(out.contains("{{innocent}}"), "placeholder survives: {out}");
        assert!(out.contains("ok=1"), "{out}");
        // The redacted document is still valid JSON with the
        // same shape.
        let parsed: serde_json::Value = serde_json::from_str(&out).expect("still JSON");
        assert_eq!(parsed["name"], "Demo");
        assert_eq!(parsed["headers"][0]["value"], REDACTED);
        assert_eq!(parsed["variables"][3]["value"], "{{innocent}}");
    }

    #[test]
    fn collection_json_redaction_fails_closed_on_invalid_json() {
        for bad in ["", "not json", "{\"name\":", "[1,2", "password=hunter2"] {
            assert!(
                redact_collection_json(bad, &[]).is_err(),
                "invalid collection JSON must be refused, not handed raw: {bad:?}"
            );
        }
    }
}

#[cfg(test)]
mod disk_loader_tests {
    use super::*;

    #[test]
    fn load_auth_extension_from_dir_loads_matching_guest_and_rejects_bad_id() {
        let root = std::env::temp_dir().join(format!("nyawit-auth-disk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let id = crate::builtin::EXAMPLE_AUTH_ID;
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(
            dir.join("extension.toml"),
            include_str!("../../examples/extensions/example-auth/extension.toml"),
        )
        .expect("manifest");
        let core_guest = wat::parse_str(
            r#"(module
                (memory (export "memory") 1)
                (func (export "alloc") (param i32) (result i32) (i32.const 0))
                (func (export "sign_request") (param i32 i32) (result i64) (i64.const 0))
            )"#,
        )
        .expect("valid core wat");
        std::fs::write(dir.join("example_auth.wasm"), core_guest).expect("wasm");

        let granted = [Permission::AuthSign, Permission::VariablesRead];
        let ext = load_auth_extension_from_dir(&root, id, &granted).expect("loads from disk");
        assert_eq!(ext.manifest().id, id);
        let cached =
            load_auth_extension_from_dir(&root, id, &granted).expect("cache hit from disk");
        assert!(std::sync::Arc::ptr_eq(&ext, &cached));

        // Grant missing a declared permission must fail.
        assert!(load_auth_extension_from_dir(&root, id, &[Permission::AuthSign]).is_err());
        // Traversing id never touches disk.
        assert!(load_auth_extension_from_dir(&root, "../evil", &granted).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
