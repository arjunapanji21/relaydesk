//! PRD KPI measurement (M5, PRD §1.4, §5.3).
//!
//! The three KPIs, and what can honestly be measured on this machine:
//! * **Dispatch < 300 ms** — from submitting an `@mention` message to
//!   the prompt being queued for injection. Measurable here:
//!   `measure_dispatch_latency` times the real `enqueue_dispatch` +
//!   `pop_next_pending` round trip on a real SQLite database.
//! * **Tunnel < 500 KB per cycle** — NOT measurable here: there is no
//!   live tunnel on this machine (M3 limits). `tunnel_cycle_bytes`
//!   reports the profile's recorded counters and says plainly whether
//!   a cycle was ever measured, instead of inventing a number.
//! * **Cold start < 2.5 s** — the shell + SQLite state load. The DB
//!   portion is measurable here (`measure_cold_start` times
//!   `open_db` + `apply_migrations` + `crash_recovery`); the full
//!   window time is measured separately by timing the real app launch
//!   under Xvfb (see PROJECT_PLAN.md M5 verification).

use std::time::Instant;

use rusqlite::{params, Connection, Result as SqlResult};

use crate::db::{apply_migrations, crash_recovery, open_db};
use crate::queue::{enqueue_dispatch, pop_next_pending};
use crate::util::{new_id, now_ms};

/// Dispatch-latency statistics over N enqueue → pop round trips.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LatencyStats {
    pub samples: usize,
    pub avg_ms: f64,
    pub min_ms: f64,
    pub max_ms: f64,
    pub p95_ms: f64,
    /// PRD §1.4: dispatch must be under 300 ms.
    pub under_300ms: bool,
}

/// Time the dispatch path: for each sample, insert a fresh worker
/// account, `enqueue_dispatch` one `@auto` prompt, then
/// `pop_next_pending` it (the FIFO pop the executor runs before
/// injection). The measured path is the real production path, on a
/// real SQLite database — not a stub. Each sample uses its own
/// account because `pop_next_pending` refuses to pop while a job is
/// already running for that account (max concurrency 1, M2).
pub fn measure_dispatch_latency(conn: &mut Connection, samples: usize) -> SqlResult<LatencyStats> {
    let mut times: Vec<f64> = Vec::with_capacity(samples);
    for i in 0..samples {
        let account_id = new_id("kpi");
        conn.execute(
            "INSERT INTO ai_accounts (id, alias, display_name, driver_id, partition_dir, status, created_at, updated_at) \
             VALUES (?1, ?2, 'KPI probe', 'claude', ?3, 'idle', ?4, ?4)",
            params![account_id, format!("kpi_{i}"), format!("partitions/agent_{account_id}"), now_ms()],
        )?;
        let start = Instant::now();
        let (_message_id, queue_ids) = enqueue_dispatch(
            conn,
            "thread-general",
            "@auto kpi probe",
            "@auto",
            "kpi probe",
            &[account_id.clone()],
            None,
        )?;
        assert_eq!(queue_ids.len(), 1);
        let popped = pop_next_pending(conn, &account_id)?;
        assert!(popped.is_some(), "the enqueued item must pop");
        times.push(start.elapsed().as_secs_f64() * 1000.0);
        // Clean up the probe rows so the measurement leaves no trace.
        conn.execute(
            "DELETE FROM worker_queue WHERE account_id = ?1",
            params![account_id],
        )?;
        conn.execute(
            "DELETE FROM ai_accounts WHERE id = ?1",
            params![account_id],
        )?;
    }
    let mut sorted = times.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let avg = times.iter().sum::<f64>() / times.len() as f64;
    let min = sorted[0];
    let max = sorted[sorted.len() - 1];
    let p95 = sorted[((sorted.len() as f64 * 0.95).ceil() as usize).max(1).min(sorted.len()) - 1];
    Ok(LatencyStats {
        samples,
        avg_ms: avg,
        min_ms: min,
        max_ms: max,
        p95_ms: p95,
        under_300ms: p95 < 300.0,
    })
}

/// Cold-start timing for the database portion of startup: open the DB
/// file, apply migrations, run crash recovery. (PRD §5.3: shell +
/// SQLite state load under 2.5 s — the window itself is timed
/// separately by launching the real app.)
#[derive(Debug, Clone, serde::Serialize)]
pub struct ColdStartStats {
    pub open_ms: f64,
    pub migrations_ms: f64,
    pub recovery_ms: f64,
    pub total_ms: f64,
    /// PRD §5.3: under 2,500 ms.
    pub under_2500ms: bool,
}

pub fn measure_cold_start(path: &std::path::Path) -> SqlResult<ColdStartStats> {
    let start = Instant::now();
    let conn = open_db(path)?;
    let open_ms = start.elapsed().as_secs_f64() * 1000.0;
    let start = Instant::now();
    apply_migrations(&conn)?;
    let migrations_ms = start.elapsed().as_secs_f64() * 1000.0;
    let start = Instant::now();
    crash_recovery(&conn)?;
    let recovery_ms = start.elapsed().as_secs_f64() * 1000.0;
    let total_ms = open_ms + migrations_ms + recovery_ms;
    Ok(ColdStartStats {
        open_ms,
        migrations_ms,
        recovery_ms,
        total_ms,
        under_2500ms: total_ms < 2500.0,
    })
}

/// Tunnel traffic for one profile's recorded counters (DATABASE.md
/// §3.1 `bytes_tx` / `bytes_rx`). `measurable` is false unless the
/// profile is actually `connected` — with no live tunnel there is no
/// cycle to measure, and the KPI is reported as unmeasured, not as
/// zero. (PRD §1.4: under 500 KB per prompt-response cycle.)
#[derive(Debug, Clone, serde::Serialize)]
pub struct TunnelCycleBytes {
    pub profile_id: String,
    pub status: String,
    pub bytes_tx: i64,
    pub bytes_rx: i64,
    pub total_bytes: i64,
    pub measurable: bool,
    pub under_500kb: Option<bool>,
}

pub fn tunnel_cycle_bytes(conn: &Connection, profile_id: &str) -> SqlResult<Option<TunnelCycleBytes>> {
    let row = conn.query_row(
        "SELECT id, status, bytes_tx, bytes_rx FROM tunnel_profiles WHERE id = ?1",
        params![profile_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        },
    );
    let (id, status, tx, rx) = match row {
        Ok(r) => r,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(e) => return Err(e),
    };
    let total = tx + rx;
    let measurable = status == "connected";
    Ok(Some(TunnelCycleBytes {
        profile_id: id,
        status,
        bytes_tx: tx,
        bytes_rx: rx,
        total_bytes: total,
        measurable,
        under_500kb: if measurable {
            Some(total < 500 * 1024)
        } else {
            None
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::apply_migrations;

    fn test_db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relaydesk.db");
        let conn = open_db(&path).unwrap();
        apply_migrations(&conn).unwrap();
        (dir, conn)
    }

    #[test]
    fn dispatch_latency_is_far_under_300ms() {
        let (_dir, mut conn) = test_db();
        let stats = measure_dispatch_latency(&mut conn, 20).unwrap();
        assert_eq!(stats.samples, 20);
        // Local SQLite enqueue+pop should be single-digit ms. The
        // assertion is on the KPI (p95 < 300 ms), not on a magic
        // number, so a slower machine still passes honestly.
        assert!(stats.under_300ms, "p95 dispatch latency: {:.2} ms", stats.p95_ms);
        assert!(stats.p95_ms < 300.0);
        // The measurement leaves no probe rows behind.
        let accounts: i64 = conn
            .query_row("SELECT COUNT(*) FROM ai_accounts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(accounts, 0);
        let queued: i64 = conn
            .query_row("SELECT COUNT(*) FROM worker_queue", [], |r| r.get(0))
            .unwrap();
        assert_eq!(queued, 0);
    }

    #[test]
    fn cold_start_db_portion_is_far_under_2500ms() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relaydesk.db");
        let stats = measure_cold_start(&path).unwrap();
        assert!(stats.under_2500ms, "DB cold start: {:.2} ms", stats.total_ms);
        assert!(stats.total_ms < 2500.0);
    }

    #[test]
    fn tunnel_cycle_bytes_is_unmeasured_without_a_live_tunnel() {
        let (_dir, conn) = test_db();
        conn.execute(
            "INSERT INTO tunnel_profiles (id, name, protocol, encrypted_config_blob, encryption_nonce, local_socks_port, created_at, updated_at) \
             VALUES ('tp-1', 'US WireGuard', 'wireguard', x'00', x'00', 25344, 0, 0)",
            [],
        )
        .unwrap();
        let report = tunnel_cycle_bytes(&conn, "tp-1").unwrap().unwrap();
        assert_eq!(report.status, "disconnected");
        assert!(!report.measurable, "no live tunnel — the KPI is unmeasured, not zero");
        assert_eq!(report.under_500kb, None);
        assert!(tunnel_cycle_bytes(&conn, "tp-missing").unwrap().is_none());
    }
}
