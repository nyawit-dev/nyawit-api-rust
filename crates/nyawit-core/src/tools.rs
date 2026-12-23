//! Developer tools: JWT decoding/verification, Base64, Unix timestamps
//! and UUIDs. Pure functions; the dialog that shows them lives in the app.

use base64::{Engine as _, engine::general_purpose};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Sha256, Sha384, Sha512};

// ── JWT ───────────────────────────────────────────────────────────────────────

/// A decoded JWT: pretty-printed header and payload plus the time claims.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedJwt {
    pub header: String,
    pub payload: String,
    pub algorithm: String,
    /// `exp` in seconds since the epoch, when present and numeric.
    pub expires_at: Option<i64>,
    /// `iat` in seconds since the epoch, when present and numeric.
    pub issued_at: Option<i64>,
    /// `nbf` in seconds since the epoch, when present and numeric.
    pub not_before: Option<i64>,
}

/// Decodes a JWT without verifying it. A leading `Bearer ` is stripped.
pub fn decode_jwt(token: &str) -> Result<DecodedJwt, String> {
    let token = token.trim();
    let token = token
        .strip_prefix("Bearer ")
        .or_else(|| token.strip_prefix("bearer "))
        .unwrap_or(token)
        .trim();
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(format!(
            "A JWT has 3 parts separated by dots; this has {}",
            parts.len()
        ));
    }
    let header = decode_segment(parts[0], "header")?;
    let payload = decode_segment(parts[1], "payload")?;
    let claim = |name: &str| {
        payload
            .get(name)
            .and_then(serde_json::Value::as_i64)
    };
    Ok(DecodedJwt {
        algorithm: header
            .get("alg")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("(none)")
            .to_owned(),
        header: pretty(&header),
        expires_at: claim("exp"),
        issued_at: claim("iat"),
        not_before: claim("nbf"),
        payload: pretty(&payload),
    })
}

fn decode_segment(segment: &str, what: &str) -> Result<serde_json::Value, String> {
    let bytes = general_purpose::URL_SAFE_NO_PAD
        .decode(segment)
        .or_else(|_| general_purpose::URL_SAFE.decode(segment))
        .map_err(|e| format!("The {what} is not valid base64url: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("The {what} is not JSON: {e}"))
}

fn pretty(value: &serde_json::Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

/// Whether `token`'s HMAC signature (HS256/384/512, per its header)
/// verifies against `secret`. Other algorithms are an error, not a
/// silent `false`, so the UI can say why.
pub fn verify_jwt_hmac(token: &str, secret: &str) -> Result<bool, String> {
    let decoded = decode_jwt(token)?;
    let token = token.trim();
    let token = token
        .strip_prefix("Bearer ")
        .or_else(|| token.strip_prefix("bearer "))
        .unwrap_or(token)
        .trim();
    let (signing_input, signature) = token
        .rsplit_once('.')
        .ok_or_else(|| "Not a JWT".to_owned())?;
    let expected = general_purpose::URL_SAFE_NO_PAD
        .decode(signature)
        .or_else(|_| general_purpose::URL_SAFE.decode(signature))
        .map_err(|e| format!("The signature is not valid base64url: {e}"))?;
    macro_rules! check {
        ($digest:ty) => {{
            let mut mac = Hmac::<$digest>::new_from_slice(secret.as_bytes())
                .map_err(|_| "HMAC rejected the secret".to_owned())?;
            mac.update(signing_input.as_bytes());
            mac.verify_slice(&expected).is_ok()
        }};
    }
    match decoded.algorithm.as_str() {
        "HS256" => Ok(check!(Sha256)),
        "HS384" => Ok(check!(Sha384)),
        "HS512" => Ok(check!(Sha512)),
        other => Err(format!(
            "{other} cannot be verified with a shared secret here (HS256/384/512 only)"
        )),
    }
}

/// Human state of a token at `now_secs`: expired, not yet valid, or valid.
pub fn jwt_time_state(decoded: &DecodedJwt, now_secs: i64) -> String {
    if let Some(exp) = decoded.expires_at {
        if exp <= now_secs {
            return format!("Expired {} ago", human_duration(now_secs - exp));
        }
        return format!("Valid for another {}", human_duration(exp - now_secs));
    }
    if let Some(nbf) = decoded.not_before
        && nbf > now_secs
    {
        return format!("Not valid for another {}", human_duration(nbf - now_secs));
    }
    "No expiry claim".to_owned()
}

/// `90` → `1m 30s`, `90061` → `1d 1h`, for claim ages.
pub fn human_duration(secs: i64) -> String {
    let secs = secs.unsigned_abs();
    let (d, h, m, s) = (
        secs / 86_400,
        secs % 86_400 / 3_600,
        secs % 3_600 / 60,
        secs % 60,
    );
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}

// ── Base64 ────────────────────────────────────────────────────────────────────

/// Which Base64 alphabet to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base64Variant {
    Standard,
    UrlSafe,
}

pub fn base64_encode(text: &str, variant: Base64Variant) -> String {
    match variant {
        Base64Variant::Standard => general_purpose::STANDARD.encode(text.as_bytes()),
        Base64Variant::UrlSafe => general_purpose::URL_SAFE_NO_PAD.encode(text.as_bytes()),
    }
}

/// Decodes either alphabet, padded or not, ignoring whitespace. The
/// result must be UTF-8 text; binary payloads say so instead of
/// showing mojibake.
pub fn base64_decode(text: &str) -> Result<String, String> {
    let cleaned: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() {
        return Ok(String::new());
    }
    let bytes = general_purpose::STANDARD
        .decode(&cleaned)
        .or_else(|_| general_purpose::URL_SAFE.decode(&cleaned))
        .or_else(|_| general_purpose::URL_SAFE_NO_PAD.decode(&cleaned))
        .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(&cleaned))
        .map_err(|e| format!("Not valid Base64: {e}"))?;
    String::from_utf8(bytes).map_err(|e| {
        format!(
            "Decodes to {} bytes that are not UTF-8 text",
            e.into_bytes().len()
        )
    })
}

// ── Timestamp ─────────────────────────────────────────────────────────────────

/// A Unix timestamp read from user input, normalized to milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timestamp {
    pub millis: i64,
    /// The unit the input was read as: "seconds", "milliseconds",
    /// "microseconds" or "nanoseconds".
    pub unit: &'static str,
}

/// Reads a Unix timestamp in whichever unit its magnitude implies
/// (10 digits = seconds, 13 = millis, 16 = micros, 19 = nanos).
pub fn parse_timestamp(input: &str) -> Result<Timestamp, String> {
    let value: i64 = input
        .trim()
        .parse()
        .map_err(|_| "Enter a whole number (Unix time)".to_owned())?;
    let digits = value.unsigned_abs().to_string().len();
    let (millis, unit) = match digits {
        0..=11 => (value.checked_mul(1_000), "seconds"),
        12..=14 => (Some(value), "milliseconds"),
        15..=17 => (Some(value / 1_000), "microseconds"),
        _ => (Some(value / 1_000_000), "nanoseconds"),
    };
    millis
        .map(|millis| Timestamp { millis, unit })
        .ok_or_else(|| "Timestamp out of range".to_owned())
}

/// Parses `YYYY-MM-DD[ T]HH:MM[:SS]` (UTC) or a bare date to millis.
pub fn parse_datetime_utc(input: &str) -> Result<i64, String> {
    let input = input.trim().trim_end_matches('Z');
    let (date, time) = match input.split_once(['T', ' ']) {
        Some((d, t)) => (d, t),
        None => (input, "00:00:00"),
    };
    let mut d = date.split('-');
    let (year, month, day) = (
        next_part(&mut d, "year")?,
        next_part(&mut d, "month")?,
        next_part(&mut d, "day")?,
    );
    let mut t = time.split(':');
    let (hour, minute, second) = (
        next_part(&mut t, "hour")?,
        next_part(&mut t, "minute")?,
        t.next().map_or(Ok(0), |s| {
            s.parse::<i64>()
                .map_err(|_| "Seconds must be a number".to_owned())
        })?,
    );
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..24).contains(&hour)
        || !(0..60).contains(&minute)
        || !(0..60).contains(&second)
    {
        return Err("Date or time out of range".to_owned());
    }
    let days = days_from_civil(year, month, day);
    Ok(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1_000)
}

fn next_part<'a>(parts: &mut impl Iterator<Item = &'a str>, what: &str) -> Result<i64, String> {
    parts
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .ok_or_else(|| format!("Missing or invalid {what}"))
}

/// `2026-12-23 07:42:57 UTC` for a millisecond timestamp.
pub fn format_utc(millis: i64) -> String {
    let secs = millis.div_euclid(1_000);
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        day_secs / 3_600,
        day_secs % 3_600 / 60,
        day_secs % 60
    )
}

/// RFC 3339 (`2026-12-23T07:42:57.123Z`) for a millisecond timestamp.
pub fn format_rfc3339(millis: i64) -> String {
    let base = format_utc(millis);
    let ms = millis.rem_euclid(1_000);
    format!(
        "{}.{ms:03}Z",
        base.trim_end_matches(" UTC").replace(' ', "T")
    )
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { y + 1 } else { y }, month, day)
}

// ── UUID ──────────────────────────────────────────────────────────────────────

/// A fresh random (v4) UUID, hyphenated lowercase.
pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// What a pasted UUID is: version and variant, or why it is not one.
pub fn describe_uuid(input: &str) -> Result<String, String> {
    let parsed = uuid::Uuid::parse_str(input.trim())
        .map_err(|_| "Not a UUID (expected 8-4-4-4-12 hex)".to_owned())?;
    let version = parsed
        .get_version()
        .map_or_else(|| "unknown".to_owned(), |v| format!("v{}", v as u8));
    let variant = match parsed.get_variant() {
        uuid::Variant::RFC4122 => "RFC 4122",
        uuid::Variant::Microsoft => "Microsoft",
        uuid::Variant::NCS => "NCS",
        uuid::Variant::Future => "future",
        _ => "other",
    };
    Ok(format!("Version {version} · variant {variant}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jwt::make_jwt_at;

    #[test]
    fn jwt_round_trips_and_verifies() {
        let token = make_jwt_at("user-42", "secret", 1_700_000_000);
        let decoded = decode_jwt(&format!("Bearer {token}")).unwrap();
        assert_eq!(decoded.algorithm, "HS256");
        assert!(decoded.payload.contains("\"user-42\""));
        assert_eq!(decoded.issued_at, Some(1_700_000_000));
        assert_eq!(verify_jwt_hmac(&token, "secret"), Ok(true));
        assert_eq!(verify_jwt_hmac(&token, "wrong"), Ok(false));
        assert!(jwt_time_state(&decoded, 1_700_000_100).starts_with("Valid"));
        assert!(jwt_time_state(&decoded, 1_800_000_000).starts_with("Expired"));
    }

    #[test]
    fn jwt_rejects_garbage() {
        assert!(decode_jwt("nope").is_err());
        assert!(decode_jwt("a.b.c").is_err());
    }

    #[test]
    fn base64_both_alphabets() {
        for variant in [Base64Variant::Standard, Base64Variant::UrlSafe] {
            let encoded = base64_encode("halo, dunia? >>", variant);
            assert_eq!(base64_decode(&encoded).unwrap(), "halo, dunia? >>");
        }
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), "hello");
        assert_eq!(base64_decode("aGVsbG8").unwrap(), "hello");
        assert!(base64_decode("!!!").is_err());
        assert!(base64_decode("//79").is_err()); // binary, not UTF-8
    }

    #[test]
    fn timestamps_in_every_unit() {
        assert_eq!(parse_timestamp("1700000000").unwrap().unit, "seconds");
        assert_eq!(
            parse_timestamp("1700000000000").unwrap().millis,
            1_700_000_000_000
        );
        assert_eq!(
            parse_timestamp("1700000000000000").unwrap().millis,
            1_700_000_000_000
        );
        assert_eq!(format_utc(1_700_000_000_000), "2023-11-14 22:13:20 UTC");
        assert_eq!(
            format_rfc3339(1_700_000_000_123),
            "2023-11-14T22:13:20.123Z"
        );
        assert_eq!(
            parse_datetime_utc("2023-11-14 22:13:20").unwrap(),
            1_700_000_000_000
        );
        assert_eq!(parse_datetime_utc("1970-01-01").unwrap(), 0);
        assert_eq!(format_utc(-1_000), "1969-12-31 23:59:59 UTC");
        assert!(parse_datetime_utc("2023-13-01").is_err());
    }

    #[test]
    fn uuids_generate_and_describe() {
        let id = new_uuid();
        assert_eq!(describe_uuid(&id).unwrap(), "Version v4 · variant RFC 4122");
        assert!(describe_uuid("not-a-uuid").is_err());
        assert_ne!(new_uuid(), new_uuid());
    }
}
