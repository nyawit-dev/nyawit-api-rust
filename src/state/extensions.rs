//! Centralized runtime tracking for extension UI surfaces:
//! - Monotonic `op_seq` stale-result guards per `(extension_id, view_id)`.
//! - Per-view loading & error states so every host surface (main tab, docked
//!   panel, dialog, inline settings page, OS window) renders consistent
//!   loading, error, reload, and disable chrome.

use std::collections::{BTreeMap, BTreeSet};

/// Stable key identifying one contributed view instance `(extension_id, view_id)`.
pub type ViewKey = (String, String);

/// Tracks in-flight async UI operations, loading flags, and last error per view.
#[derive(Debug, Clone, Default)]
pub struct ExtensionOpTracker {
    next_op: u64,
    latest_by_view: BTreeMap<ViewKey, u64>,
    loading: BTreeSet<ViewKey>,
    errors: BTreeMap<ViewKey, String>,
}

impl ExtensionOpTracker {
    /// Start a new async operation for `key` and return its unique sequence id.
    /// Any earlier in-flight op for the same `key` automatically becomes stale.
    pub fn begin(&mut self, key: ViewKey) -> u64 {
        self.next_op = self.next_op.wrapping_add(1);
        let op = self.next_op;
        self.latest_by_view.insert(key.clone(), op);
        self.loading.insert(key.clone());
        self.errors.remove(&key);
        op
    }

    /// True only if `op` is still the latest operation initiated for `key`.
    pub fn is_current(&self, op: u64, key: &ViewKey) -> bool {
        self.latest_by_view.get(key).copied() == Some(op)
    }

    /// Mark an operation succeeded. Returns `false` if the result is stale and
    /// must be ignored by the caller.
    pub fn finish_ok(&mut self, op: u64, key: &ViewKey) -> bool {
        if !self.is_current(op, key) {
            return false;
        }
        self.loading.remove(key);
        self.errors.remove(key);
        true
    }

    /// Mark an operation failed. Returns `false` if the result is stale and
    /// must be ignored by the caller.
    pub fn finish_err(&mut self, op: u64, key: &ViewKey, error: String) -> bool {
        if !self.is_current(op, key) {
            return false;
        }
        self.loading.remove(key);
        self.errors.insert(key.clone(), error);
        true
    }

    pub fn is_loading(&self, extension_id: &str, view_id: &str) -> bool {
        self.loading
            .contains(&(extension_id.to_owned(), view_id.to_owned()))
    }

    pub fn error(&self, extension_id: &str, view_id: &str) -> Option<&str> {
        self.errors
            .get(&(extension_id.to_owned(), view_id.to_owned()))
            .map(String::as_str)
    }

    /// Cancel and clear state for one view (invalidates any in-flight op).
    pub fn clear_view(&mut self, extension_id: &str, view_id: &str) {
        let key = (extension_id.to_owned(), view_id.to_owned());
        self.latest_by_view.remove(&key);
        self.loading.remove(&key);
        self.errors.remove(&key);
    }

    /// Cancel and clear state for all views belonging to `extension_id`.
    pub fn clear_extension(&mut self, extension_id: &str) {
        self.latest_by_view
            .retain(|(eid, _), _| eid != extension_id);
        self.loading.retain(|(eid, _)| eid != extension_id);
        self.errors.retain(|(eid, _), _| eid != extension_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_ops_are_ignored_and_errors_track_per_view() {
        let mut tracker = ExtensionOpTracker::default();
        let key = ("dev.a".to_owned(), "main".to_owned());
        let op1 = tracker.begin(key.clone());
        assert!(tracker.is_loading("dev.a", "main"));
        let op2 = tracker.begin(key.clone());
        assert!(!tracker.is_current(op1, &key));
        assert!(tracker.is_current(op2, &key));

        assert!(!tracker.finish_ok(op1, &key), "stale ok ignored");
        assert!(
            !tracker.finish_err(op1, &key, "old err".into()),
            "stale err ignored"
        );
        assert!(tracker.is_loading("dev.a", "main"));

        assert!(tracker.finish_err(op2, &key, "boom".into()));
        assert!(!tracker.is_loading("dev.a", "main"));
        assert_eq!(tracker.error("dev.a", "main"), Some("boom"));

        let op3 = tracker.begin(key.clone());
        assert_eq!(tracker.error("dev.a", "main"), None);
        assert!(tracker.finish_ok(op3, &key));
        assert!(!tracker.is_loading("dev.a", "main"));
        assert_eq!(tracker.error("dev.a", "main"), None);

        let op4 = tracker.begin(key.clone());
        tracker.clear_extension("dev.a");
        assert!(
            !tracker.finish_ok(op4, &key),
            "cleared view ignores late result"
        );
    }
}
