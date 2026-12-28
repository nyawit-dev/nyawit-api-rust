// SPDX-License-Identifier: GPL-3.0-or-later AND MIT
//! Per-invocation host-call budget and wall-clock deadline for WASM guests.
//!
//! Fuel meters guest *instructions*; it does not meter work the guest
//! asks the host to do. A guest looping on `storage-set`, `log`, or
//! `http-request` spends almost no fuel per iteration while making the
//! host write disk, grow logs, or open sockets. Every host function
//! therefore charges this budget first: a total call cap, per-kind caps
//! for the expensive kinds, and a total byte cap across arguments and
//! results. When the budget is spent the host function fails closed
//! (error / empty answer / dropped log) instead of doing the work.
//!
//! The deadline is enforced two ways: host functions check it at entry,
//! and an epoch watchdog traps a guest that never calls the host at all
//! (pure compute past the deadline). Fuel remains the primary compute
//! bound; the epoch deadline bounds wall time when fuel is generous.

use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Total host calls one guest invocation may make.
pub const MAX_HOST_CALLS_PER_INVOCATION: u64 = 8_192;
/// Total argument+result bytes charged across all host calls.
pub const MAX_HOST_BYTES_PER_INVOCATION: u64 = 64 * 1024 * 1024;
/// `log` calls per invocation (further logs are dropped, not queued).
pub const MAX_LOG_CALLS_PER_INVOCATION: u64 = 256;
/// Storage get/set/delete calls per invocation.
pub const MAX_STORAGE_CALLS_PER_INVOCATION: u64 = 1_024;
/// Outbound HTTP requests per invocation.
pub const MAX_HTTP_CALLS_PER_INVOCATION: u64 = 16;
/// Scoped-collection get/put calls per invocation.
pub const MAX_COLLECTION_CALLS_PER_INVOCATION: u64 = 64;
/// Wall-clock deadline for a kind-hook invocation (auth, transform, …).
pub const KIND_HOOK_DEADLINE: Duration = Duration::from_secs(30);
/// Wall-clock deadline for a v0.4 `run-action` invocation, which may
/// legitimately wait on allowlisted HTTP.
pub const RUN_ACTION_DEADLINE: Duration = Duration::from_secs(60);
/// Wall-clock deadline for a legacy v0.1 `sign-request` invocation.
pub const SIGN_DEADLINE: Duration = Duration::from_secs(10);

/// Which host function is being charged, for per-kind caps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostCallKind {
    Variable,
    Log,
    Storage,
    Http,
    Collection,
}

impl HostCallKind {
    fn cap(self) -> u64 {
        match self {
            HostCallKind::Variable => MAX_HOST_CALLS_PER_INVOCATION,
            HostCallKind::Log => MAX_LOG_CALLS_PER_INVOCATION,
            HostCallKind::Storage => MAX_STORAGE_CALLS_PER_INVOCATION,
            HostCallKind::Http => MAX_HTTP_CALLS_PER_INVOCATION,
            HostCallKind::Collection => MAX_COLLECTION_CALLS_PER_INVOCATION,
        }
    }

    fn label(self) -> &'static str {
        match self {
            HostCallKind::Variable => "get-variable",
            HostCallKind::Log => "log",
            HostCallKind::Storage => "storage",
            HostCallKind::Http => "http-request",
            HostCallKind::Collection => "collection",
        }
    }
}

/// The budget one guest invocation runs under. Fresh per invocation:
/// a guest cannot bank unused budget across calls, and one invocation
/// exhausting its budget does not poison the next.
#[derive(Debug)]
pub struct HostCallBudget {
    deadline: Instant,
    total_calls: u64,
    total_bytes: u64,
    per_kind: [u64; 5],
}

impl HostCallBudget {
    /// A budget expiring `deadline` from now.
    pub fn new(deadline: Duration) -> Self {
        Self {
            deadline: Instant::now() + deadline,
            total_calls: 0,
            total_bytes: 0,
            per_kind: [0; 5],
        }
    }

    /// Charge one host call of `kind` moving `bytes` across the
    /// boundary. Fails closed with a guest-visible message when the
    /// deadline, the per-kind cap, the total call cap, or the total
    /// byte cap would be exceeded; the call must not proceed then.
    pub fn charge(&mut self, kind: HostCallKind, bytes: usize) -> Result<(), String> {
        if Instant::now() >= self.deadline {
            return Err("extension invocation deadline exceeded".to_owned());
        }
        let slot = &mut self.per_kind[kind as usize];
        if *slot >= kind.cap() {
            return Err(format!(
                "extension host-call budget exceeded: {} calls over the {} limit",
                kind.label(),
                kind.cap()
            ));
        }
        if self.total_calls >= MAX_HOST_CALLS_PER_INVOCATION {
            return Err(format!(
                "extension host-call budget exceeded: over {MAX_HOST_CALLS_PER_INVOCATION} host calls in one invocation"
            ));
        }
        let bytes = bytes as u64;
        if self.total_bytes.saturating_add(bytes) > MAX_HOST_BYTES_PER_INVOCATION {
            return Err(format!(
                "extension host-call budget exceeded: over {MAX_HOST_BYTES_PER_INVOCATION} host bytes in one invocation"
            ));
        }
        *slot += 1;
        self.total_calls += 1;
        self.total_bytes += bytes;
        Ok(())
    }

    /// Whether the wall-clock deadline has passed.
    pub fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }
}

/// Epoch watchdog: traps the store (whose epoch deadline is one tick
/// out) if the invocation is still running at `deadline`. Dropping the
/// guard cancels the watchdog, so a finished invocation leaves no
/// sleeping thread behind.
///
/// Known collateral: the epoch counter is per-engine, so a watchdog
/// firing also traps any *concurrent* invocation on the same engine
/// whose deadline is one tick out. That fails closed (the guest is
/// stopped, nothing is widened) and only affects simultaneous calls
/// into the same compiled extension.
pub struct DeadlineWatchdog {
    cancel: Option<mpsc::Sender<()>>,
}

impl DeadlineWatchdog {
    /// Start watching `engine`; the caller must have enabled epoch
    /// interruption on the engine config and set the store's epoch
    /// deadline one tick beyond current.
    pub fn start(engine: wasmtime::Engine, deadline: Duration) -> Self {
        let (tx, rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            if rx.recv_timeout(deadline).is_err() {
                engine.increment_epoch();
            }
        });
        Self { cancel: Some(tx) }
    }
}

impl Drop for DeadlineWatchdog {
    fn drop(&mut self) {
        // An explicit cancel wakes the watchdog at once; only a
        // timeout (no cancel within the deadline) traps the guest.
        if let Some(tx) = self.cancel.take() {
            let _ = tx.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_kind_and_total_caps_fail_closed() {
        let mut budget = HostCallBudget::new(Duration::from_secs(60));
        for _ in 0..MAX_HTTP_CALLS_PER_INVOCATION {
            budget.charge(HostCallKind::Http, 10).expect("within cap");
        }
        assert!(budget.charge(HostCallKind::Http, 10).is_err());
        // Other kinds still work: the cap is per kind, not a lockout.
        budget
            .charge(HostCallKind::Variable, 10)
            .expect("other kind");

        let mut logs = HostCallBudget::new(Duration::from_secs(60));
        for _ in 0..MAX_LOG_CALLS_PER_INVOCATION {
            logs.charge(HostCallKind::Log, 4).expect("within cap");
        }
        assert!(logs.charge(HostCallKind::Log, 4).is_err());
    }

    #[test]
    fn byte_cap_and_deadline_fail_closed() {
        let mut budget = HostCallBudget::new(Duration::from_secs(60));
        budget
            .charge(
                HostCallKind::Storage,
                usize::try_from(MAX_HOST_BYTES_PER_INVOCATION).expect("cap fits usize"),
            )
            .expect("exactly at cap");
        assert!(budget.charge(HostCallKind::Storage, 1).is_err());

        let mut expired = HostCallBudget::new(Duration::ZERO);
        assert!(expired.expired());
        assert!(expired.charge(HostCallKind::Variable, 0).is_err());
    }
}
