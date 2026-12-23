//! A measured retry policy shared by HTTP sends, the collection runner,
//! `OAuth2` token refresh and the SSE/WebSocket reconnect loops.
//!
//! "Measured" is the point: attempts are capped, the wait between them
//! grows exponentially up to a ceiling, jitter spreads clients that failed
//! together, a server's `Retry-After` is honoured (also capped), and by
//! default only idempotent methods are ever resent — retrying a `POST`
//! whose first attempt may have landed is how duplicate orders happen.
//! The caller owns the overall deadline: a delay that would cross it is
//! the caller's cue to stop and report the last outcome instead.

use std::time::Duration;

use crate::domain::request::HttpMethod;

/// How (and whether) a failed attempt is retried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total attempts including the first. `1` disables retrying.
    pub max_attempts: u32,
    /// Wait after the first failure, before jitter.
    pub initial_backoff: Duration,
    /// Ceiling for the exponential wait (jitter only ever shortens it).
    pub max_backoff: Duration,
    /// Growth per failure, in thousandths: `2000` doubles each time.
    pub multiplier_milli: u32,
    /// Spread the wait uniformly over `[wait/2, wait]` ("equal jitter"),
    /// so clients that failed together do not retry in lockstep.
    pub jitter: bool,
    /// Response statuses worth another attempt.
    pub retry_statuses: Vec<u16>,
    /// Also retry non-idempotent methods (`POST`, `PATCH`). Off by
    /// default; turn it on only when the endpoint is known to tolerate
    /// a repeated request (an idempotency key, say).
    pub allow_non_idempotent: bool,
    /// Honour a `Retry-After` header when the server sends one.
    pub respect_retry_after: bool,
    /// Ceiling for a honoured `Retry-After`: a server asking for an hour
    /// must not park a send for an hour.
    pub max_retry_after: Duration,
}

impl Default for RetryPolicy {
    /// Three attempts for idempotent methods on the transient statuses
    /// (408/429/502/503/504), 200 ms doubling to a 5 s ceiling, jittered,
    /// `Retry-After` honoured up to 30 s. A 500 is not retried: it is as
    /// often a real bug as a blip, and the runner's report should show it.
    fn default() -> Self {
        Self {
            max_attempts: 3,
            initial_backoff: Duration::from_millis(200),
            max_backoff: Duration::from_secs(5),
            multiplier_milli: 2000,
            jitter: true,
            retry_statuses: vec![408, 429, 502, 503, 504],
            allow_non_idempotent: false,
            respect_retry_after: true,
            max_retry_after: Duration::from_secs(30),
        }
    }
}

impl RetryPolicy {
    /// No retries: one attempt, whatever happens.
    pub fn disabled() -> Self {
        Self {
            max_attempts: 1,
            ..Self::default()
        }
    }

    /// The reconnect shape for SSE/WebSocket: more attempts over a longer
    /// horizon, because a stream that drops is expected to come back.
    pub fn reconnect() -> Self {
        Self {
            max_attempts: 10,
            initial_backoff: Duration::from_millis(500),
            max_backoff: Duration::from_secs(30),
            ..Self::default()
        }
    }

    /// This policy with every knob clamped to a sane range, so a typed or
    /// deserialised value cannot park a send forever: at most 10 attempts,
    /// backoffs within `[0, 60 s]`, a multiplier within `[1, 10]`.
    pub fn normalized(mut self) -> Self {
        self.max_attempts = self.max_attempts.clamp(1, 10);
        self.initial_backoff = self.initial_backoff.min(Duration::from_secs(60));
        self.max_backoff = self
            .max_backoff
            .clamp(self.initial_backoff, Duration::from_secs(60));
        self.multiplier_milli = self.multiplier_milli.clamp(1000, 10_000);
        self.max_retry_after = self.max_retry_after.min(Duration::from_secs(300));
        self.retry_statuses
            .retain(|status| (100..600).contains(status));
        self.retry_statuses.sort_unstable();
        self.retry_statuses.dedup();
        self
    }

    /// Hard ceiling on reconnects over one connection's whole life,
    /// however much progress each session made. Without it a server
    /// that accepts, sends one frame and drops resets the budget
    /// forever and the client redials without end.
    pub const MAX_TOTAL_RECONNECTS: u32 = 100;

    /// A session must also have lived this long before its progress
    /// earns a fresh consecutive-failure budget: one frame and an
    /// immediate drop is a failing server, not a healthy stream.
    pub const PROGRESS_RESET_AFTER: Duration = Duration::from_secs(60);

    /// Whether a dropped session's progress resets the
    /// consecutive-failure budget (see [`Self::PROGRESS_RESET_AFTER`]).
    pub fn progress_resets_budget(made_progress: bool, session: Duration) -> bool {
        made_progress && session >= Self::PROGRESS_RESET_AFTER
    }

    /// Whether `method` may be sent again under this policy.
    pub fn method_may_retry(&self, method: &HttpMethod) -> bool {
        self.allow_non_idempotent || is_idempotent(method)
    }

    /// Whether `status` is one this policy retries.
    pub fn status_may_retry(&self, status: u16) -> bool {
        self.retry_statuses.contains(&status)
    }

    /// The wait before the attempt after `failed_attempts` failures
    /// (1-based: after the first failure, `failed_attempts == 1`), or
    /// `None` when the attempt budget is spent. `retry_after` is the
    /// server's own ask, honoured when the policy says so. `jitter_seed`
    /// makes the jitter deterministic for a given send (and testable);
    /// callers seed it from randomness once per operation.
    pub fn delay_after(
        &self,
        failed_attempts: u32,
        retry_after: Option<Duration>,
        jitter_seed: u64,
    ) -> Option<Duration> {
        if failed_attempts == 0 || failed_attempts >= self.max_attempts.max(1) {
            return None;
        }
        if self.respect_retry_after
            && let Some(asked) = retry_after
        {
            return Some(asked.min(self.max_retry_after));
        }
        let mut wait = self.initial_backoff;
        for _ in 1..failed_attempts {
            wait = wait
                .saturating_mul(self.multiplier_milli)
                .checked_div(1000)
                .unwrap_or(self.max_backoff)
                .min(self.max_backoff);
        }
        wait = wait.min(self.max_backoff);
        if self.jitter && !wait.is_zero() {
            // Equal jitter: half fixed, half spread by the seed.
            let half = wait / 2;
            let spread = wait - half;
            let roll = xorshift(jitter_seed ^ u64::from(failed_attempts).wrapping_mul(0x9E37_79B9));
            let fraction = (roll % 1000) as u32;
            wait = half + spread.saturating_mul(fraction) / 1000;
        }
        Some(wait)
    }
}

/// Whether repeating `method` has the same intended effect as sending it
/// once (RFC 9110 §9.2.2): `GET`, `HEAD`, `PUT`, `DELETE`, `OPTIONS`.
pub fn is_idempotent(method: &HttpMethod) -> bool {
    matches!(
        method,
        HttpMethod::Get
            | HttpMethod::Head
            | HttpMethod::Put
            | HttpMethod::Delete
            | HttpMethod::Options
    )
}

/// A `Retry-After` header value as a delay: either delta-seconds or an
/// HTTP-date (IMF-fixdate), measured against `now_epoch_seconds`. A date
/// in the past means "now" (zero), never a negative wait.
pub fn parse_retry_after(value: &str, now_epoch_seconds: u64) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let at = parse_imf_fixdate(value)?;
    Some(Duration::from_secs(at.saturating_sub(now_epoch_seconds)))
}

/// `Sun, 06 Nov 1994 08:49:37 GMT` as epoch seconds. The weekday name is
/// not cross-checked (recipients must not reject on it); anything else
/// malformed is `None`.
fn parse_imf_fixdate(value: &str) -> Option<u64> {
    let mut parts = value.split_whitespace();
    let _weekday = parts.next()?;
    let day: i64 = parts.next()?.parse().ok()?;
    let month = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let mut clock = parts.next()?.split(':');
    let hour: i64 = clock.next()?.parse().ok()?;
    let minute: i64 = clock.next()?.parse().ok()?;
    let second: i64 = clock.next()?.parse().ok()?;
    if parts.next()? != "GMT" || parts.next().is_some() {
        return None;
    }
    if !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    // Days since the epoch by Howard Hinnant's civil-from-days inverse.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)?;
    u64::try_from(seconds).ok()
}

/// One xorshift64* step: enough spread for jitter, no dependency.
fn xorshift(mut state: u64) -> u64 {
    if state == 0 {
        state = 0x2545_F491_4F6C_DD1D;
    }
    state ^= state >> 12;
    state ^= state << 25;
    state ^= state >> 27;
    state.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> RetryPolicy {
        RetryPolicy {
            jitter: false,
            ..RetryPolicy::default()
        }
    }

    #[test]
    fn brief_progress_does_not_reset_the_reconnect_budget() {
        assert!(!RetryPolicy::progress_resets_budget(
            true,
            Duration::from_secs(1)
        ));
        assert!(!RetryPolicy::progress_resets_budget(
            false,
            Duration::from_secs(3600)
        ));
        assert!(RetryPolicy::progress_resets_budget(
            true,
            RetryPolicy::PROGRESS_RESET_AFTER
        ));
    }

    #[test]
    fn backoff_doubles_to_the_ceiling_then_the_budget_ends() {
        let policy = RetryPolicy {
            max_attempts: 6,
            ..plain()
        };
        let waits: Vec<_> = (1..6)
            .map(|failed| policy.delay_after(failed, None, 7).unwrap())
            .collect();
        assert_eq!(
            waits,
            [
                Duration::from_millis(200),
                Duration::from_millis(400),
                Duration::from_millis(800),
                Duration::from_millis(1600),
                Duration::from_millis(3200),
            ]
        );
        assert_eq!(policy.delay_after(6, None, 7), None, "budget spent");
        assert_eq!(policy.delay_after(0, None, 7), None, "nothing failed yet");
        let capped = RetryPolicy {
            max_backoff: Duration::from_millis(500),
            ..policy.clone()
        };
        assert_eq!(
            capped.delay_after(4, None, 7),
            Some(Duration::from_millis(500))
        );
    }

    #[test]
    fn jitter_stays_within_half_to_full_and_is_seeded() {
        let policy = RetryPolicy::default();
        for seed in 0..64u64 {
            let wait = policy.delay_after(2, None, seed).unwrap();
            assert!(
                (Duration::from_millis(200)..=Duration::from_millis(400)).contains(&wait),
                "seed {seed}: {wait:?}"
            );
            assert_eq!(wait, policy.delay_after(2, None, seed).unwrap());
        }
    }

    #[test]
    fn retry_after_wins_but_is_capped_and_can_be_ignored() {
        let policy = plain();
        assert_eq!(
            policy.delay_after(1, Some(Duration::from_secs(2)), 1),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            policy.delay_after(1, Some(Duration::from_secs(3600)), 1),
            Some(Duration::from_secs(30)),
            "a server cannot park the send for an hour"
        );
        let ignoring = RetryPolicy {
            respect_retry_after: false,
            ..plain()
        };
        assert_eq!(
            ignoring.delay_after(1, Some(Duration::from_secs(2)), 1),
            Some(Duration::from_millis(200))
        );
    }

    #[test]
    fn only_idempotent_methods_retry_by_default() {
        let policy = RetryPolicy::default();
        for method in [
            HttpMethod::Get,
            HttpMethod::Head,
            HttpMethod::Put,
            HttpMethod::Delete,
            HttpMethod::Options,
        ] {
            assert!(policy.method_may_retry(&method), "{method}");
        }
        for method in [HttpMethod::Post, HttpMethod::Patch] {
            assert!(!policy.method_may_retry(&method), "{method}");
        }
        let allowing = RetryPolicy {
            allow_non_idempotent: true,
            ..policy
        };
        assert!(allowing.method_may_retry(&HttpMethod::Post));
    }

    #[test]
    fn transient_statuses_retry_and_real_errors_do_not() {
        let policy = RetryPolicy::default();
        for status in [408, 429, 502, 503, 504] {
            assert!(policy.status_may_retry(status), "{status}");
        }
        for status in [200, 400, 401, 404, 500] {
            assert!(!policy.status_may_retry(status), "{status}");
        }
    }

    #[test]
    fn normalization_clamps_every_knob() {
        let wild = RetryPolicy {
            max_attempts: 10_000,
            initial_backoff: Duration::from_secs(3600),
            max_backoff: Duration::from_secs(3600),
            multiplier_milli: 1,
            retry_statuses: vec![503, 503, 99, 700, 429],
            max_retry_after: Duration::from_secs(86_400),
            ..RetryPolicy::default()
        }
        .normalized();
        assert_eq!(wild.max_attempts, 10);
        assert_eq!(wild.initial_backoff, Duration::from_secs(60));
        assert_eq!(wild.max_backoff, Duration::from_secs(60));
        assert_eq!(wild.multiplier_milli, 1000);
        assert_eq!(wild.retry_statuses, [429, 503]);
        assert_eq!(wild.max_retry_after, Duration::from_secs(300));
    }

    #[test]
    fn retry_after_parses_seconds_and_http_dates() {
        assert_eq!(
            parse_retry_after("120", 1_000),
            Some(Duration::from_secs(120))
        );
        assert_eq!(parse_retry_after(" 0 ", 1_000), Some(Duration::ZERO));
        // RFC 9110's example date is 784111777 epoch seconds.
        assert_eq!(
            parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_700),
            Some(Duration::from_secs(77))
        );
        assert_eq!(
            parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_777),
            Some(Duration::ZERO),
            "a past date means now"
        );
        assert_eq!(parse_retry_after("soon", 0), None);
        assert_eq!(parse_retry_after("-5", 0), None);
    }
}
