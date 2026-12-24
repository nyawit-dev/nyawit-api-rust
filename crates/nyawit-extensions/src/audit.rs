//! Append-only diagnostic audit log for mutating extension actions.

use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Maximum audit entries retained in memory.
pub const MAX_AUDIT_ENTRIES: usize = 500;

/// One recorded extension mutation event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub timestamp_unix: u64,
    pub extension_id: String,
    pub action: String,
    pub target: String,
}

static AUDIT_LOG: LazyLock<Mutex<Vec<AuditEntry>>> = LazyLock::new(|| Mutex::new(Vec::new()));

/// Record a mutating action performed by `extension_id`.
pub fn record_audit(extension_id: &str, action: &str, target: &str) {
    let timestamp_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let entry = AuditEntry {
        timestamp_unix,
        extension_id: extension_id.to_owned(),
        action: action.to_owned(),
        target: target.chars().take(256).collect(),
    };
    let mut log = AUDIT_LOG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if log.len() >= MAX_AUDIT_ENTRIES {
        let drop = log.len() - MAX_AUDIT_ENTRIES + 1;
        log.drain(0..drop);
    }
    log.push(entry);
}

/// Snapshot recent audit entries (optionally filtered to one extension id).
pub fn recent_audit_entries(extension_id: Option<&str>) -> Vec<AuditEntry> {
    let log = AUDIT_LOG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match extension_id {
        Some(id) => log
            .iter()
            .filter(|e| e.extension_id == id)
            .cloned()
            .collect(),
        None => log.clone(),
    }
}

/// Clear all in-memory audit entries (used by tests or explicit user reset).
pub fn clear_audit_entries() {
    AUDIT_LOG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_log_records_and_filters_by_extension() {
        record_audit("dev.audit.one", "collections.write", "col-1");
        record_audit("dev.audit.two", "storage.set", "key-a");
        let one = recent_audit_entries(Some("dev.audit.one"));
        assert!(
            one.iter()
                .any(|e| e.action == "collections.write" && e.target == "col-1")
        );
        assert!(!one.iter().any(|e| e.extension_id == "dev.audit.two"));
    }
}
