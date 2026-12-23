//! Wall-clock timestamps as stored: milliseconds since the Unix epoch.

use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch, or 0 for a clock set before it.
pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or_default()
}

/// Seconds since the Unix epoch, or 0 for a clock set before it. The
/// unit `OAuth2` expiry (`expires_at`) is stored in — mixing it up
/// with [`now_millis`] makes a token look expired a thousand times
/// too soon.
pub fn now_epoch_seconds() -> u64 {
    u64::try_from(now_millis() / 1000).unwrap_or_default()
}
