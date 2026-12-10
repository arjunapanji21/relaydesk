use rusqlite::{Connection, Result};

use crate::types::{SiteDriver, Thread, Worker};

/// The migration, copied verbatim from the spec (DATABASE.md §1.3, §3, §4).
/// Nothing in it is invented here; it lives in `migrations/001_init.sql`.
const MIGRATION_001: &str = include_str!("../../../migrations/001_init.sql");

/// Open (creating if needed) the RelayDesk database with the DATABASE.md
/// §1.3 pragmas: WAL journal, synchronous NORMAL, foreign keys on.
pub fn open_db(path: &std::path::Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                Some(e.to_string()),
            )
        })?;
    }
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA temp_store = MEMORY;",
    )?;
    Ok(conn)
}

/// Apply `migrations/001_init.sql`. Idempotent: every statement uses
/// `CREATE TABLE IF NOT EXISTS` / `INSERT OR IGNORE`.
pub fn apply_migrations(conn: &Connection) -> Result<()> {
    conn.execute_batch(MIGRATION_001)
}

/// Crash recovery (DATABASE.md §7): a previous run that died mid-task must
/// not leave work stuck. Returns (queue rows reset, workers reset).
pub fn crash_recovery(conn: &Connection) -> Result<(usize, usize)> {
    let queue_reset = conn.execute(
        "UPDATE worker_queue SET status = 'pending', started_at = NULL \
         WHERE status = 'running'",
        [],
    )?;
    let workers_reset = conn.execute(
        "UPDATE ai_accounts SET status = 'sleeping' WHERE status = 'busy'",
        [],
    )?;
    Ok((queue_reset, workers_reset))
}

/// All threads, pinned first, then most recently updated.
pub fn list_threads(conn: &Connection) -> Result<Vec<Thread>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, is_pinned, created_at, updated_at FROM threads \
         ORDER BY is_pinned DESC, updated_at DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(Thread {
            id: row.get(0)?,
            title: row.get(1)?,
            is_pinned: row.get::<_, i64>(2)? != 0,
            created_at: row.get(3)?,
            updated_at: row.get(4)?,
        })
    })?;
    rows.collect()
}

/// All worker accounts, by alias.
pub fn list_workers(conn: &Connection) -> Result<Vec<Worker>> {
    let mut stmt = conn.prepare(
        "SELECT id, alias, display_name, driver_id, network_mode, status, \
         is_enabled, last_used_at FROM ai_accounts ORDER BY alias ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(Worker {
            id: row.get(0)?,
            alias: row.get(1)?,
            display_name: row.get(2)?,
            driver_id: row.get(3)?,
            network_mode: row.get(4)?,
            status: row.get(5)?,
            is_enabled: row.get::<_, i64>(6)? != 0,
            last_used_at: row.get(7)?,
        })
    })?;
    rows.collect()
}

/// All site drivers, built-in first, then by name.
pub fn list_site_drivers(conn: &Connection) -> Result<Vec<SiteDriver>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, default_url, stability_ms, is_builtin \
         FROM site_drivers ORDER BY is_builtin DESC, name ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(SiteDriver {
            id: row.get(0)?,
            name: row.get(1)?,
            default_url: row.get(2)?,
            stability_ms: row.get(3)?,
            is_builtin: row.get::<_, i64>(4)? != 0,
        })
    })?;
    rows.collect()
}

/// Row count of one table. Used by tests and the health command.
pub fn count_rows(conn: &Connection, table: &str) -> Result<i64> {
    let sql = format!("SELECT COUNT(*) FROM {table}");
    conn.query_row(&sql, [], |row| row.get(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relaydesk.db");
        let conn = open_db(&path).unwrap();
        (dir, conn)
    }

    #[test]
    fn migration_creates_schema_and_seed_data() {
        let (_dir, conn) = test_db();
        apply_migrations(&conn).unwrap();

        let tables: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 11, "DATABASE.md §3 defines 11 tables");

        let indexes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name LIKE 'idx_%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexes, 5, "DATABASE.md §4.1 defines 5 indexes");

        assert_eq!(count_rows(&conn, "site_drivers").unwrap(), 6);
        assert_eq!(count_rows(&conn, "smart_bypass_domains").unwrap(), 3);
        assert_eq!(count_rows(&conn, "threads").unwrap(), 1);
        assert_eq!(count_rows(&conn, "app_settings").unwrap(), 4);

        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
    }

    #[test]
    fn migration_is_idempotent() {
        let (_dir, conn) = test_db();
        apply_migrations(&conn).unwrap();
        apply_migrations(&conn).unwrap();
        assert_eq!(count_rows(&conn, "site_drivers").unwrap(), 6);
        assert_eq!(count_rows(&conn, "app_settings").unwrap(), 4);
    }

    #[test]
    fn crash_recovery_resets_stuck_rows() {
        let (_dir, conn) = test_db();
        apply_migrations(&conn).unwrap();

        conn.execute(
            "INSERT INTO ai_accounts (id, alias, display_name, driver_id, partition_dir, status, created_at, updated_at) \
             VALUES ('acc-1', 'muse_us1', 'Muse US 1', 'muse', 'partitions/agent_acc1', 'busy', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, thread_id, direction, sender_alias, content_text, created_at) \
             VALUES ('msg-1', 'thread-general', 'outbound_user', 'user', 'test', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO worker_queue (id, message_id, account_id, prompt_text, status, created_at) \
             VALUES ('q-1', 'msg-1', 'acc-1', 'test', 'running', 1)",
            [],
        )
        .unwrap();

        let (queue_reset, workers_reset) = crash_recovery(&conn).unwrap();
        assert_eq!(queue_reset, 1);
        assert_eq!(workers_reset, 1);

        let q_status: String = conn
            .query_row("SELECT status FROM worker_queue WHERE id = 'q-1'", [], |r| r.get(0))
            .unwrap();
        let w_status: String = conn
            .query_row("SELECT status FROM ai_accounts WHERE id = 'acc-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(q_status, "pending");
        assert_eq!(w_status, "sleeping");

        // A second recovery run is a no-op.
        assert_eq!(crash_recovery(&conn).unwrap(), (0, 0));
    }

    #[test]
    fn list_queries_return_seed_data() {
        let (_dir, conn) = test_db();
        apply_migrations(&conn).unwrap();
        assert_eq!(list_threads(&conn).unwrap().len(), 1);
        assert_eq!(
            list_threads(&conn).unwrap()[0].title,
            "General Multi-Agent Relay"
        );
        assert_eq!(list_site_drivers(&conn).unwrap().len(), 6);
        assert!(list_workers(&conn).unwrap().is_empty());
    }
}
