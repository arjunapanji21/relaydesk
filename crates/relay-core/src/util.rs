//! Small shared helpers for RelayDesk core logic.
//!
//! Timestamps are Unix epoch milliseconds (DATABASE.md stores `*_at` as
//! integer epoch ms). IDs are `prefix-<epoch-ms>-<counter>`; the counter
//! keeps IDs unique within a millisecond and within a process. They are
//! local identifiers only — never secrets, never user-facing addresses.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Current time as Unix epoch milliseconds.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A new local row id, e.g. `msg-1733846400000-3`.
pub fn new_id(prefix: &str) -> String {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    format!("{prefix}-{}-{n}", now_ms())
}
