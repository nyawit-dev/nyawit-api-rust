//! Pure signing for the enterprise auth schemes: HTTP Digest
//! (RFC 7616), AWS Signature Version 4, OAuth 1.0 (RFC 5849) and the
//! `NTLMv2` handshake messages. Nothing here performs I/O; the transport
//! in `nyawit-http` drives the challenge/response exchanges and passes
//! the clock and randomness in, so every function is testable against
//! the RFCs' own vectors.

use base64::{Engine as _, engine::general_purpose};
use hmac::{Hmac, KeyInit, Mac};
use md5::{Digest as _, Md5};
use sha1::Sha1;
use sha2::{Sha256, Sha512};

use crate::url::percent_encode;

/// `bytes` as lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn md5_hex(data: &[u8]) -> String {
    hex(&Md5::digest(data))
}

/// SHA-256 of `data` as hex (the `SigV4` payload hash).
pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes keys of any length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

// ── HTTP Digest (RFC 7616) ────────────────────────────────────────────

/// A parsed `WWW-Authenticate: Digest …` challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestChallenge {
    pub realm: String,
    pub nonce: String,
    pub opaque: Option<String>,
    /// As written (`MD5`, `SHA-256`, …); empty means MD5.
    pub algorithm: String,
    /// The `qop` options offered, e.g. `["auth", "auth-int"]`.
    pub qop: Vec<String>,
    pub userhash: bool,
}

/// The Digest challenge in a `WWW-Authenticate` header value, if it
/// carries one. A header may offer several schemes; only the Digest
/// part is read.
pub fn parse_digest_challenge(header: &str) -> Option<DigestChallenge> {
    let lower = header.to_ascii_lowercase();
    let start = lower.find("digest")?;
    let rest = &header[start + "digest".len()..];
    // The scheme name must stand alone, not prefix another word.
    if rest
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        return None;
    }
    let mut challenge = DigestChallenge {
        realm: String::new(),
        nonce: String::new(),
        opaque: None,
        algorithm: String::new(),
        qop: Vec::new(),
        userhash: false,
    };
    for (key, value) in auth_params(rest) {
        match key.to_ascii_lowercase().as_str() {
            "realm" => challenge.realm = value,
            "nonce" => challenge.nonce = value,
            "opaque" => challenge.opaque = Some(value),
            "algorithm" => challenge.algorithm = value,
            "qop" => {
                challenge.qop = value
                    .split(',')
                    .map(|q| q.trim().to_ascii_lowercase())
                    .filter(|q| !q.is_empty())
                    .collect();
            }
            "userhash" => challenge.userhash = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
    (!challenge.nonce.is_empty()).then_some(challenge)
}

/// `key=value` pairs of an auth challenge, values quoted or bare,
/// commas inside quotes kept.
fn auth_params(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars
            .peek()
            .is_some_and(|c| *c == ' ' || *c == ',' || *c == '\t')
        {
            chars.next();
        }
        let mut key = String::new();
        while let Some(&c) = chars.peek() {
            if c == '=' || c == ',' || c.is_whitespace() {
                break;
            }
            key.push(c);
            chars.next();
        }
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        if chars.next() != Some('=') {
            if key.is_empty() {
                break;
            }
            continue;
        }
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let mut value = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            let mut escaped = false;
            for c in chars.by_ref() {
                if escaped {
                    value.push(c);
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    break;
                } else {
                    value.push(c);
                }
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c == ',' {
                    break;
                }
                value.push(c);
                chars.next();
            }
            let trimmed = value.trim().len();
            value.truncate(trimmed);
        }
        if !key.is_empty() {
            pairs.push((key, value));
        }
        if chars.peek().is_none() {
            break;
        }
    }
    pairs
}

/// The `Authorization: Digest …` value answering `challenge` for
/// `method uri`, with the caller's `cnonce` and nonce count `nc`
/// (formatted as eight hex digits, as RFC 7616 writes it). `body` is
/// hashed only for `qop=auth-int`. MD5, MD5-sess, SHA-256 and
/// SHA-256-sess are answered; anything else is an error naming it.
#[allow(clippy::too_many_arguments)]
pub fn digest_authorization(
    user: &str,
    pass: &str,
    method: &str,
    uri: &str,
    body: &[u8],
    challenge: &DigestChallenge,
    cnonce: &str,
    nc: u32,
) -> Result<String, String> {
    let algorithm = if challenge.algorithm.is_empty() {
        "MD5"
    } else {
        challenge.algorithm.as_str()
    };
    let (hash, sess): (fn(&[u8]) -> String, bool) = match algorithm.to_ascii_uppercase().as_str() {
        "MD5" => (md5_hex, false),
        "MD5-SESS" => (md5_hex, true),
        "SHA-256" => (sha256_hex, false),
        "SHA-256-SESS" => (sha256_hex, true),
        other => return Err(format!("Digest algorithm {other} is not supported")),
    };
    let qop = if challenge.qop.iter().any(|q| q == "auth") {
        Some("auth")
    } else if challenge.qop.iter().any(|q| q == "auth-int") {
        Some("auth-int")
    } else if challenge.qop.is_empty() {
        None
    } else {
        return Err(format!(
            "Digest qop {} is not supported",
            challenge.qop.join(", ")
        ));
    };
    let nc_text = format!("{nc:08x}");
    let mut ha1 = hash(format!("{user}:{}:{pass}", challenge.realm).as_bytes());
    if sess {
        ha1 = hash(format!("{ha1}:{}:{cnonce}", challenge.nonce).as_bytes());
    }
    let ha2 = match qop {
        Some("auth-int") => hash(format!("{method}:{uri}:{}", hash(body)).as_bytes()),
        _ => hash(format!("{method}:{uri}").as_bytes()),
    };
    let response = match qop {
        Some(qop) => {
            hash(format!("{ha1}:{}:{nc_text}:{cnonce}:{qop}:{ha2}", challenge.nonce).as_bytes())
        }
        None => hash(format!("{ha1}:{}:{ha2}", challenge.nonce).as_bytes()),
    };
    let shown_user = if challenge.userhash {
        hash(format!("{user}:{}", challenge.realm).as_bytes())
    } else {
        user.to_owned()
    };
    let mut out = format!(
        "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", response=\"{response}\"",
        quoted(&shown_user),
        quoted(&challenge.realm),
        quoted(&challenge.nonce),
        quoted(uri),
    );
    if !challenge.algorithm.is_empty() {
        out.push_str(&format!(", algorithm={algorithm}"));
    }
    if let Some(opaque) = &challenge.opaque {
        out.push_str(&format!(", opaque=\"{}\"", quoted(opaque)));
    }
    if let Some(qop) = qop {
        out.push_str(&format!(", qop={qop}, nc={nc_text}, cnonce=\"{cnonce}\""));
    }
    if challenge.userhash {
        out.push_str(", userhash=true");
    }
    Ok(out)
}

/// `value` with the characters a quoted-string must escape escaped.
fn quoted(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

// ── AWS Signature Version 4 ───────────────────────────────────────────

/// What `SigV4` signs: the request line, the headers that take part, and
/// the payload hash (`UNSIGNED-PAYLOAD` when the body can't be hashed
/// up front, as with a streamed multipart upload).
pub struct SigV4Request<'a> {
    pub method: &'a str,
    /// The `Host` header value, port included when non-default.
    pub host: &'a str,
    /// The path as it goes on the wire (`/` when empty).
    pub path: &'a str,
    /// Query pairs, decoded; they are encoded and sorted here.
    pub query: &'a [(String, String)],
    /// Extra headers to sign beside `host` and `x-amz-date` (and the
    /// session token when present), lower-case names: `content-type`
    /// when the request sets one, as Bruno's signer includes it.
    pub headers: &'a [(String, String)],
    pub payload_hash: &'a str,
    pub region: &'a str,
    pub service: &'a str,
    pub access_key_id: &'a str,
    pub secret_access_key: &'a str,
    pub session_token: &'a str,
    /// `YYYYMMDDTHHMMSSZ`.
    pub datetime: &'a str,
}

/// The headers `SigV4` adds: `Authorization`, `X-Amz-Date`, and
/// `X-Amz-Security-Token` when a session token is given.
pub fn sigv4_headers(request: &SigV4Request<'_>) -> Vec<(String, String)> {
    let date: String = request.datetime.chars().take(8).collect();
    let date = date.as_str();
    let mut signed: Vec<(String, String)> = vec![
        ("host".to_owned(), request.host.to_owned()),
        ("x-amz-date".to_owned(), request.datetime.to_owned()),
    ];
    if !request.session_token.is_empty() {
        signed.push((
            "x-amz-security-token".to_owned(),
            request.session_token.to_owned(),
        ));
    }
    for (name, value) in request.headers {
        let name = name.to_ascii_lowercase();
        if !signed.iter().any(|(n, _)| *n == name) {
            signed.push((name, value.trim().to_owned()));
        }
    }
    signed.sort();
    let canonical_headers: String = signed
        .iter()
        .map(|(name, value)| format!("{name}:{}\n", collapse_spaces(value)))
        .collect();
    let signed_names = signed
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let mut query: Vec<(String, String)> = request
        .query
        .iter()
        .map(|(k, v)| (percent_encode(k), percent_encode(v)))
        .collect();
    query.sort();
    let canonical_query = query
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        request.method.to_ascii_uppercase(),
        canonical_uri(request.path),
        canonical_query,
        canonical_headers,
        signed_names,
        request.payload_hash,
    );
    let scope = format!("{date}/{}/{}/aws4_request", request.region, request.service);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{scope}\n{}",
        request.datetime,
        sha256_hex(canonical_request.as_bytes())
    );
    let k_date = hmac_sha256(
        format!("AWS4{}", request.secret_access_key).as_bytes(),
        date.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, request.region.as_bytes());
    let k_service = hmac_sha256(&k_region, request.service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    let mut out = vec![
        (
            "Authorization".to_owned(),
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_names}, Signature={signature}",
                request.access_key_id
            ),
        ),
        ("X-Amz-Date".to_owned(), request.datetime.to_owned()),
    ];
    if !request.session_token.is_empty() {
        out.push((
            "X-Amz-Security-Token".to_owned(),
            request.session_token.to_owned(),
        ));
    }
    out
}

/// The canonical URI: each segment percent-encoded, `/` kept, and an
/// existing `%` escape left as written (the URL on the wire is already
/// encoded once, which is what AWS services other than S3 verify).
fn canonical_uri(path: &str) -> String {
    if path.is_empty() {
        return "/".to_owned();
    }
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/' | b'%') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Header values in the canonical request: trimmed, runs of spaces
/// collapsed to one.
fn collapse_spaces(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `YYYYMMDDTHHMMSSZ` for `unix_seconds` (UTC), and its `YYYYMMDD`
/// date is its first eight characters.
pub fn amz_datetime(unix_seconds: u64) -> String {
    let (year, month, day, hour, minute, second) = civil(unix_seconds);
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

/// Unix seconds broken into a UTC date and time.
fn civil(unix_seconds: u64) -> (u64, u64, u64, u64, u64, u64) {
    let days = unix_seconds / 86_400;
    let secs = unix_seconds % 86_400;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (year, month, day, secs / 3600, (secs % 3600) / 60, secs % 60)
}

// ── OAuth 1.0 (RFC 5849) ──────────────────────────────────────────────

/// What OAuth 1.0 signs. `query` and `form` are the decoded pairs that
/// take part in the signature beside the `oauth_*` parameters.
pub struct OAuth1Request<'a> {
    pub method: &'a str,
    /// Scheme, host and path only (`https://api.example.com/items`).
    pub base_url: &'a str,
    pub query: &'a [(String, String)],
    pub form: &'a [(String, String)],
    pub consumer_key: &'a str,
    pub consumer_secret: &'a str,
    pub access_token: &'a str,
    pub access_token_secret: &'a str,
    pub callback_url: &'a str,
    pub verifier: &'a str,
    /// `HMAC-SHA1` (Bruno's default when empty), `HMAC-SHA256`,
    /// `HMAC-SHA512` or `PLAINTEXT`. RSA methods are an error: they
    /// need the private key Bruno keeps, which Nyawit API does not sign
    /// with yet.
    pub signature_method: &'a str,
    pub timestamp: &'a str,
    pub nonce: &'a str,
    /// Empty means `1.0`.
    pub version: &'a str,
    pub realm: &'a str,
    /// The `oauth_body_hash` value when Bruno's include-body-hash is on.
    pub body_hash: Option<String>,
}

/// The signed `oauth_*` parameters, signature included, in name order:
/// the caller places them in the `Authorization` header
/// ([`oauth1_header`]), the query or the form body, as Bruno's
/// placement setting says.
pub fn oauth1_signed_params(request: &OAuth1Request<'_>) -> Result<Vec<(String, String)>, String> {
    let method = if request.signature_method.is_empty() {
        "HMAC-SHA1"
    } else {
        request.signature_method
    };
    let mut params: Vec<(String, String)> = vec![
        (
            "oauth_consumer_key".to_owned(),
            request.consumer_key.to_owned(),
        ),
        ("oauth_nonce".to_owned(), request.nonce.to_owned()),
        ("oauth_signature_method".to_owned(), method.to_owned()),
        ("oauth_timestamp".to_owned(), request.timestamp.to_owned()),
        (
            "oauth_version".to_owned(),
            if request.version.is_empty() {
                "1.0".to_owned()
            } else {
                request.version.to_owned()
            },
        ),
    ];
    if !request.access_token.is_empty() {
        params.push(("oauth_token".to_owned(), request.access_token.to_owned()));
    }
    if !request.callback_url.is_empty() {
        params.push(("oauth_callback".to_owned(), request.callback_url.to_owned()));
    }
    if !request.verifier.is_empty() {
        params.push(("oauth_verifier".to_owned(), request.verifier.to_owned()));
    }
    if let Some(hash) = &request.body_hash {
        params.push(("oauth_body_hash".to_owned(), hash.clone()));
    }

    let mut all: Vec<(String, String)> = params
        .iter()
        .chain(request.query)
        .chain(request.form)
        .map(|(k, v)| (percent_encode(k), percent_encode(v)))
        .collect();
    all.sort();
    let normalized = all
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let base_string = format!(
        "{}&{}&{}",
        request.method.to_ascii_uppercase(),
        percent_encode(request.base_url),
        percent_encode(&normalized),
    );
    let key = format!(
        "{}&{}",
        percent_encode(request.consumer_secret),
        percent_encode(request.access_token_secret),
    );
    let signature = match method.to_ascii_uppercase().as_str() {
        "HMAC-SHA1" => {
            let mut mac = Hmac::<Sha1>::new_from_slice(key.as_bytes())
                .expect("HMAC takes keys of any length");
            mac.update(base_string.as_bytes());
            general_purpose::STANDARD.encode(mac.finalize().into_bytes())
        }
        "HMAC-SHA256" => {
            general_purpose::STANDARD.encode(hmac_sha256(key.as_bytes(), base_string.as_bytes()))
        }
        "HMAC-SHA512" => {
            let mut mac = Hmac::<Sha512>::new_from_slice(key.as_bytes())
                .expect("HMAC takes keys of any length");
            mac.update(base_string.as_bytes());
            general_purpose::STANDARD.encode(mac.finalize().into_bytes())
        }
        "PLAINTEXT" => key,
        other => {
            return Err(format!(
                "OAuth 1.0 signature method {other} is not supported (HMAC-SHA1, HMAC-SHA256, HMAC-SHA512 and PLAINTEXT are)"
            ));
        }
    };
    params.push(("oauth_signature".to_owned(), signature));
    params.sort();
    Ok(params)
}

/// The `Authorization: OAuth …` value for signed `params`.
pub fn oauth1_header(params: &[(String, String)], realm: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !realm.is_empty() {
        parts.push(format!("realm=\"{}\"", percent_encode(realm)));
    }
    for (key, value) in params {
        parts.push(format!(
            "{}=\"{}\"",
            percent_encode(key),
            percent_encode(value)
        ));
    }
    format!("OAuth {}", parts.join(", "))
}

/// The `oauth_body_hash` of `body` for `signature_method`, as Bruno
/// computes it: base64 of the method's hash.
pub fn oauth1_body_hash(body: &[u8], signature_method: &str) -> String {
    match signature_method.to_ascii_uppercase().as_str() {
        "HMAC-SHA256" => general_purpose::STANDARD.encode(Sha256::digest(body)),
        "HMAC-SHA512" => general_purpose::STANDARD.encode(Sha512::digest(body)),
        _ => general_purpose::STANDARD.encode(Sha1::digest(body)),
    }
}

// ── NTLMv2 ────────────────────────────────────────────────────────────

/// Negotiate flags: Unicode, request target, NTLM, always sign,
/// extended session security, target info, version.
const NTLM_FLAGS: u32 = 0x0288_8205;

/// The Type 1 (negotiate) message, base64 as it goes in the
/// `Authorization: NTLM …` header. `domain` and `workstation` are
/// named when given, as Bruno's client names the domain.
pub fn ntlm_type1(domain: &str, workstation: &str) -> String {
    let domain_bytes: Vec<u8> = domain.bytes().map(|b| b.to_ascii_uppercase()).collect();
    let workstation_bytes: Vec<u8> = workstation
        .bytes()
        .map(|b| b.to_ascii_uppercase())
        .collect();
    let mut flags = NTLM_FLAGS;
    if !domain_bytes.is_empty() {
        flags |= 0x0000_1000; // NEGOTIATE_OEM_DOMAIN_SUPPLIED
    }
    if !workstation_bytes.is_empty() {
        flags |= 0x0000_2000; // NEGOTIATE_OEM_WORKSTATION_SUPPLIED
    }
    let header_len = 40;
    let mut msg = Vec::new();
    msg.extend_from_slice(b"NTLMSSP\0");
    msg.extend_from_slice(&1u32.to_le_bytes());
    msg.extend_from_slice(&flags.to_le_bytes());
    security_buffer(&mut msg, domain_bytes.len(), header_len);
    security_buffer(
        &mut msg,
        workstation_bytes.len(),
        header_len + domain_bytes.len(),
    );
    msg.extend_from_slice(&[0x0a, 0, 0x00, 0x38, 0, 0, 0, 0x0f]); // version 10.0.14393
    msg.extend_from_slice(&domain_bytes);
    msg.extend_from_slice(&workstation_bytes);
    general_purpose::STANDARD.encode(msg)
}

/// A parsed Type 2 (challenge) message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NtlmChallenge {
    pub server_challenge: [u8; 8],
    pub target_info: Vec<u8>,
}

/// The Type 2 message in a `WWW-Authenticate: NTLM …` header value.
pub fn parse_ntlm_challenge(header: &str) -> Option<NtlmChallenge> {
    let token = header.split(',').map(str::trim).find_map(|part| {
        let rest = part
            .strip_prefix("NTLM")
            .or_else(|| part.strip_prefix("ntlm"))?;
        let rest = rest.trim();
        (!rest.is_empty()).then_some(rest)
    })?;
    let msg = general_purpose::STANDARD.decode(token).ok()?;
    if msg.len() < 48 || &msg[..8] != b"NTLMSSP\0" || u32_at(&msg, 8) != 2 {
        return None;
    }
    let mut server_challenge = [0u8; 8];
    server_challenge.copy_from_slice(&msg[24..32]);
    let (info_len, info_offset) = buffer_at(&msg, 40);
    let target_info = msg
        .get(info_offset..info_offset + info_len)
        .unwrap_or_default()
        .to_vec();
    Some(NtlmChallenge {
        server_challenge,
        target_info,
    })
}

/// The Type 3 (authenticate) message answering `challenge`, base64.
/// `client_challenge` and `unix_seconds` are the caller's randomness
/// and clock; the timestamp in the blob is FILETIME, as MS-NLMP
/// writes it.
pub fn ntlm_type3(
    user: &str,
    pass: &str,
    domain: &str,
    workstation: &str,
    challenge: &NtlmChallenge,
    client_challenge: [u8; 8],
    unix_seconds: u64,
) -> String {
    let nt_hash = md4(&utf16le(pass));
    let v2_hash = hmac_md5(
        &nt_hash,
        &utf16le(&format!("{}{}", user.to_ascii_uppercase(), domain)),
    );
    let filetime = (unix_seconds + 11_644_473_600) * 10_000_000;
    let mut blob = Vec::new();
    blob.extend_from_slice(&[1, 1, 0, 0]); // blob signature
    blob.extend_from_slice(&[0; 4]); // reserved
    blob.extend_from_slice(&filetime.to_le_bytes());
    blob.extend_from_slice(&client_challenge);
    blob.extend_from_slice(&[0; 4]); // unknown
    blob.extend_from_slice(&challenge.target_info);
    blob.extend_from_slice(&[0; 4]); // reserved

    let mut proof_input = challenge.server_challenge.to_vec();
    proof_input.extend_from_slice(&blob);
    let proof = hmac_md5(&v2_hash, &proof_input);
    let mut nt_response = proof.to_vec();
    nt_response.extend_from_slice(&blob);

    let mut lm_input = challenge.server_challenge.to_vec();
    lm_input.extend_from_slice(&client_challenge);
    let mut lm_response = hmac_md5(&v2_hash, &lm_input).to_vec();
    lm_response.extend_from_slice(&client_challenge);

    let domain_bytes = utf16le(domain);
    let user_bytes = utf16le(user);
    let workstation_bytes = utf16le(workstation);
    // Header: signature, type, then six security buffers and flags.
    let header_len = 72;
    let mut offset = header_len;
    let mut buffers = Vec::new();
    for part in [
        &lm_response,
        &nt_response,
        &domain_bytes,
        &user_bytes,
        &workstation_bytes,
    ] {
        security_buffer(&mut buffers, part.len(), offset);
        offset += part.len();
    }
    security_buffer(&mut buffers, 0, offset); // encrypted random session key

    let mut msg = Vec::new();
    msg.extend_from_slice(b"NTLMSSP\0");
    msg.extend_from_slice(&3u32.to_le_bytes());
    msg.extend_from_slice(&buffers);
    msg.extend_from_slice(&NTLM_FLAGS.to_le_bytes());
    msg.extend_from_slice(&[0x0a, 0, 0x00, 0x38, 0, 0, 0, 0x0f]);
    msg.extend_from_slice(&lm_response);
    msg.extend_from_slice(&nt_response);
    msg.extend_from_slice(&domain_bytes);
    msg.extend_from_slice(&user_bytes);
    msg.extend_from_slice(&workstation_bytes);
    general_purpose::STANDARD.encode(msg)
}

fn security_buffer(msg: &mut Vec<u8>, len: usize, offset: usize) {
    let len = u16::try_from(len).unwrap_or(u16::MAX);
    msg.extend_from_slice(&len.to_le_bytes());
    msg.extend_from_slice(&len.to_le_bytes());
    msg.extend_from_slice(&u32::try_from(offset).unwrap_or(u32::MAX).to_le_bytes());
}

fn u32_at(msg: &[u8], at: usize) -> u32 {
    msg.get(at..at + 4)
        .map_or_default(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn buffer_at(msg: &[u8], at: usize) -> (usize, usize) {
    let len = msg
        .get(at..at + 2)
        .map_or_default(|b| usize::from(u16::from_le_bytes([b[0], b[1]])));
    (len, u32_at(msg, at + 4) as usize)
}

fn utf16le(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn hmac_md5(key: &[u8], data: &[u8]) -> [u8; 16] {
    let mut mac = Hmac::<Md5>::new_from_slice(key).expect("HMAC takes keys of any length");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// MD4 (RFC 1320), which NTLM's password hash is built on and no
/// maintained crate in the tree provides.
pub fn md4(data: &[u8]) -> [u8; 16] {
    let mut state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_le_bytes());
    for block in padded.as_chunks::<64>().0 {
        let mut x = [0u32; 16];
        for (i, word) in x.iter_mut().enumerate() {
            *word = u32::from_le_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        let [mut a, mut b, mut c, mut d] = state;
        // Round 1: F, shifts 3/7/11/19.
        for i in 0..16 {
            let f = (b & c) | (!b & d);
            let shift = [3, 7, 11, 19][i % 4];
            a = a.wrapping_add(f).wrapping_add(x[i]).rotate_left(shift);
            (a, b, c, d) = (d, a, b, c);
        }
        // Round 2: G, shifts 3/5/9/13, words in column order.
        for i in 0..16 {
            let g = (b & c) | (b & d) | (c & d);
            let shift = [3, 5, 9, 13][i % 4];
            let word = x[(i % 4) * 4 + i / 4];
            a = a
                .wrapping_add(g)
                .wrapping_add(word)
                .wrapping_add(0x5a82_7999)
                .rotate_left(shift);
            (a, b, c, d) = (d, a, b, c);
        }
        // Round 3: H, shifts 3/9/11/15.
        let order = [0, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15];
        for (i, &word) in order.iter().enumerate() {
            let h = b ^ c ^ d;
            let shift = [3, 9, 11, 15][i % 4];
            a = a
                .wrapping_add(h)
                .wrapping_add(x[word])
                .wrapping_add(0x6ed9_eba1)
                .rotate_left(shift);
            (a, b, c, d) = (d, a, b, c);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_answers_the_rfc_7616_example() {
        let challenge = parse_digest_challenge(
            "Digest realm=\"testrealm@host.com\", qop=\"auth,auth-int\", \
             nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", \
             opaque=\"5ccc069c403ebaf9f0171e9517f40e41\"",
        )
        .unwrap();
        let header = digest_authorization(
            "Mufasa",
            "Circle Of Life",
            "GET",
            "/dir/index.html",
            b"",
            &challenge,
            "0a4f113b",
            1,
        )
        .unwrap();
        assert!(
            header.contains("response=\"6629fae49393a05397450978507c4ef1\""),
            "{header}"
        );
        assert!(header.contains("qop=auth, nc=00000001, cnonce=\"0a4f113b\""));
        assert!(header.contains("opaque=\"5ccc069c403ebaf9f0171e9517f40e41\""));
    }

    #[test]
    fn digest_without_qop_and_with_sha256() {
        let challenge =
            parse_digest_challenge("Digest realm=\"r\", nonce=\"n\", algorithm=SHA-256").unwrap();
        let header = digest_authorization("u", "p", "GET", "/", b"", &challenge, "c", 1).unwrap();
        // H(H(u:r:p):n:H(GET:/)) with SHA-256, computed independently.
        let ha1 = sha256_hex(b"u:r:p");
        let ha2 = sha256_hex(b"GET:/");
        let want = sha256_hex(format!("{ha1}:n:{ha2}").as_bytes());
        assert!(header.contains(&format!("response=\"{want}\"")), "{header}");
        assert!(header.contains("algorithm=SHA-256"));
        assert!(!header.contains("qop="));
    }

    #[test]
    fn digest_rejects_unknown_algorithms_and_reads_past_other_schemes() {
        let challenge =
            parse_digest_challenge("Basic realm=\"x\", Digest realm=\"r\", nonce=\"n\"").unwrap();
        assert_eq!(challenge.realm, "r");
        let bad =
            parse_digest_challenge("Digest realm=\"r\", nonce=\"n\", algorithm=SHA-512").unwrap();
        assert!(digest_authorization("u", "p", "GET", "/", b"", &bad, "c", 1).is_err());
        assert!(parse_digest_challenge("Basic realm=\"x\"").is_none());
        assert!(parse_digest_challenge("Digest realm=\"r\"").is_none());
    }

    #[test]
    fn sigv4_matches_the_aws_documentation_example() {
        let headers = sigv4_headers(&SigV4Request {
            method: "GET",
            host: "iam.amazonaws.com",
            path: "/",
            query: &[
                ("Action".to_owned(), "ListUsers".to_owned()),
                ("Version".to_owned(), "2010-05-08".to_owned()),
            ],
            headers: &[(
                "content-type".to_owned(),
                "application/x-www-form-urlencoded; charset=utf-8".to_owned(),
            )],
            payload_hash: &sha256_hex(b""),
            region: "us-east-1",
            service: "iam",
            access_key_id: "AKIDEXAMPLE",
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            session_token: "",
            datetime: "20150830T123600Z",
        });
        let auth = &headers[0].1;
        assert!(
            auth.contains("Credential=AKIDEXAMPLE/20150830/us-east-1/iam/aws4_request"),
            "{auth}"
        );
        assert!(
            auth.contains("SignedHeaders=content-type;host;x-amz-date"),
            "{auth}"
        );
        assert!(
            auth.contains(
                "Signature=5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7"
            ),
            "{auth}"
        );
    }

    #[test]
    fn amz_datetime_is_utc() {
        assert_eq!(amz_datetime(0), "19700101T000000Z");
        assert_eq!(amz_datetime(1_440_938_160), "20150830T123600Z");
        assert_eq!(amz_datetime(1_767_225_600), "20260101T000000Z");
    }

    #[test]
    fn oauth1_matches_the_twitter_example() {
        let params = oauth1_signed_params(&OAuth1Request {
            method: "POST",
            base_url: "https://api.twitter.com/1/statuses/update.json",
            query: &[("include_entities".to_owned(), "true".to_owned())],
            form: &[(
                "status".to_owned(),
                "Hello Ladies + Gentlemen, a signed OAuth request!".to_owned(),
            )],
            consumer_key: "xvz1evFS4wEEPTGEFPHBog",
            consumer_secret: "kAcSOqF21Fu85e7zjz7ZN2U4ZRhfV3WpwPAoE3Z7kBw",
            access_token: "370773112-GmHxMAgYyLbNEtIKZeRNFsMKPR9EyMZeS9weJAEb",
            access_token_secret: "LswwdoUaIvS8ltyTt5jkRh4J50vUPVVHtR2YPi5kE",
            callback_url: "",
            verifier: "",
            signature_method: "HMAC-SHA1",
            timestamp: "1318622958",
            nonce: "kYjzVBB8Y0ZFabxSWbWovY3uYSQ2pTgmZeNu2VS4cg",
            version: "1.0",
            realm: "",
            body_hash: None,
        })
        .unwrap();
        let signature = params
            .iter()
            .find(|(k, _)| k == "oauth_signature")
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert_eq!(signature, "tnnArxj06cWHq44gCs1OSKk/jLY=");
        let header = oauth1_header(&params, "");
        assert!(header.starts_with("OAuth oauth_consumer_key=\"xvz1evFS4wEEPTGEFPHBog\""));
        assert!(header.contains("oauth_signature=\"tnnArxj06cWHq44gCs1OSKk%2FjLY%3D\""));
    }

    #[test]
    fn oauth1_plaintext_and_rsa() {
        let base = OAuth1Request {
            method: "GET",
            base_url: "https://example.com/",
            query: &[],
            form: &[],
            consumer_key: "ck",
            consumer_secret: "cs",
            access_token: "tok",
            access_token_secret: "ts",
            callback_url: "",
            verifier: "",
            signature_method: "PLAINTEXT",
            timestamp: "1",
            nonce: "n",
            version: "",
            realm: "",
            body_hash: None,
        };
        let params = oauth1_signed_params(&base).unwrap();
        assert!(params.contains(&("oauth_signature".to_owned(), "cs&ts".to_owned())));
        let rsa = OAuth1Request {
            signature_method: "RSA-SHA1",
            ..base
        };
        assert!(oauth1_signed_params(&rsa).is_err());
    }

    #[test]
    fn md4_matches_rfc_1320() {
        assert_eq!(hex(&md4(b"")), "31d6cfe0d16ae931b73c59d7e0c089c0");
        assert_eq!(hex(&md4(b"abc")), "a448017aaf21d8525fc10ae87aa6729d");
        assert_eq!(
            hex(&md4(b"abcdefghijklmnopqrstuvwxyz")),
            "d79e1c308aa5bbcdeea8ed63df412da9"
        );
        // The NTLM hash of "Password" is MD4 of its UTF-16LE form.
        assert_eq!(
            hex(&md4(&utf16le("Password"))),
            "a4f49c406510bdcab6824ee7c30fd852"
        );
    }

    #[test]
    fn ntlm_messages_round_trip_their_shape() {
        let type1 = general_purpose::STANDARD
            .decode(ntlm_type1("CORP", ""))
            .unwrap();
        assert_eq!(&type1[..8], b"NTLMSSP\0");
        assert_eq!(u32_at(&type1, 8), 1);
        assert_eq!(&type1[40..44], b"CORP");

        // A Type 2 as a server writes it: challenge + target info.
        let mut type2 = Vec::new();
        type2.extend_from_slice(b"NTLMSSP\0");
        type2.extend_from_slice(&2u32.to_le_bytes());
        security_buffer(&mut type2, 8, 56); // target name
        type2.extend_from_slice(&NTLM_FLAGS.to_le_bytes());
        type2.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]); // server challenge
        type2.extend_from_slice(&[0; 8]); // reserved
        let target_info = [2, 0, 8, 0, b'C', 0, b'O', 0, b'R', 0, b'P', 0, 0, 0, 0, 0];
        security_buffer(&mut type2, target_info.len(), 64);
        type2.extend_from_slice(&[0x0a, 0, 0, 0, 0, 0, 0, 0x0f]);
        type2.extend_from_slice(b"SRV\0\0\0\0\0");
        type2.extend_from_slice(&target_info);
        let header = format!("NTLM {}", general_purpose::STANDARD.encode(&type2));
        let challenge = parse_ntlm_challenge(&header).unwrap();
        assert_eq!(challenge.server_challenge, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(challenge.target_info, target_info);

        let type3 = general_purpose::STANDARD
            .decode(ntlm_type3(
                "User", "Password", "Domain", "WS", &challenge, [0xaa; 8], 0,
            ))
            .unwrap();
        assert_eq!(&type3[..8], b"NTLMSSP\0");
        assert_eq!(u32_at(&type3, 8), 3);
        // The NT response buffer holds proof (16) + blob with the
        // target info inside.
        let (nt_len, nt_offset) = buffer_at(&type3, 20);
        let nt = &type3[nt_offset..nt_offset + nt_len];
        assert!(
            nt[16..]
                .windows(target_info.len())
                .any(|w| w == target_info)
        );
        // The user and domain buffers read back as UTF-16LE.
        let (user_len, user_offset) = buffer_at(&type3, 36);
        assert_eq!(&type3[user_offset..user_offset + user_len], utf16le("User"));
        let (domain_len, domain_offset) = buffer_at(&type3, 28);
        assert_eq!(
            &type3[domain_offset..domain_offset + domain_len],
            utf16le("Domain")
        );
    }
}
