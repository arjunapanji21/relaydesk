use rusqlite::{Connection, Result};

use crate::router::WorkerInfo;
use crate::types::{ExtractedUrl, Message, SiteDriver, SiteDriverDetail, Thread, Worker};

/// The migration, copied verbatim from the spec (DATABASE.md §1.3, §3, §4).
/// Nothing in it is invented here; it lives in `migrations/001_init.sql`.
const MIGRATION_001: &str = include_str!("../../../migrations/001_init.sql");

/// M3: `migrations/002_tunnel_secret_state.sql` — records whether a
/// tunnel profile has a stored secret (`secret_state`).
const MIGRATION_002: &str = include_str!("../../../migrations/002_tunnel_secret_state.sql");

/// 2026-12-14: `migrations/003_muse_submit_selector.sql` — gives the
/// builtin Muse driver a send-button selector so prompt injection
/// clicks instead of relying on synthetic Enter alone.
const MIGRATION_003: &str =
    include_str!("../../../migrations/003_muse_submit_selector.sql");

/// 2026-12-17: `migrations/004_message_images.sql` — `images_json`
/// on messages so AI reply pictures relay into the chat.
const MIGRATION_004: &str =
    include_str!("../../../migrations/004_message_images.sql");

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

/// Apply `migrations/001_init.sql`, `002_tunnel_secret_state.sql`, and
/// `003_muse_submit_selector.sql`. Idempotent: 001 uses `CREATE TABLE
/// IF NOT EXISTS` / `INSERT OR IGNORE`; 002 and 003 are applied once,
/// tracked by `PRAGMA user_version`.
pub fn apply_migrations(conn: &Connection) -> Result<()> {
    conn.execute_batch(MIGRATION_001)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 2 {
        conn.execute_batch(MIGRATION_002)?;
        conn.execute_batch("PRAGMA user_version = 2")?;
    }
    if version < 3 {
        conn.execute_batch(MIGRATION_003)?;
        conn.execute_batch("PRAGMA user_version = 3")?;
    }
    if version < 4 {
        conn.execute_batch(MIGRATION_004)?;
        conn.execute_batch("PRAGMA user_version = 4")?;
    }
    Ok(())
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
        "SELECT id, alias, display_name, driver_id, partition_dir, network_mode, status, \
         is_enabled, last_used_at FROM ai_accounts ORDER BY alias ASC",
    )?;
    let rows = stmt.query_map([], worker_row)?;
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

/// One site driver with its full DOM selector set, or `None`.
/// (DESIGN.md §3.3 — the injector and observer need the selectors.)
pub fn get_driver_detail(conn: &Connection, driver_id: &str) -> Result<Option<SiteDriverDetail>> {
    let row = conn.query_row(
        "SELECT id, name, default_url, input_selector, submit_selector, \
         message_selector, generating_indicator_selector, stability_ms, is_builtin \
         FROM site_drivers WHERE id = ?1",
        rusqlite::params![driver_id],
        |row| {
            Ok(SiteDriverDetail {
                id: row.get(0)?,
                name: row.get(1)?,
                default_url: row.get(2)?,
                input_selector: row.get(3)?,
                submit_selector: row.get(4)?,
                message_selector: row.get(5)?,
                generating_indicator_selector: row.get(6)?,
                stability_ms: row.get(7)?,
                is_builtin: row.get::<_, i64>(8)? != 0,
            })
        },
    );
    match row {
        Ok(d) => Ok(Some(d)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

/// One worker account by id, or `None`.
pub fn get_worker(conn: &Connection, account_id: &str) -> Result<Option<Worker>> {
    let row = conn.query_row(
        "SELECT id, alias, display_name, driver_id, partition_dir, network_mode, status, \
         is_enabled, last_used_at FROM ai_accounts WHERE id = ?1",
        rusqlite::params![account_id],
        worker_row,
    );
    match row {
        Ok(w) => Ok(Some(w)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

fn worker_row(row: &rusqlite::Row) -> Result<Worker> {
    Ok(Worker {
        id: row.get(0)?,
        alias: row.get(1)?,
        display_name: row.get(2)?,
        driver_id: row.get(3)?,
        partition_dir: row.get(4)?,
        network_mode: row.get(5)?,
        status: row.get(6)?,
        is_enabled: row.get::<_, i64>(7)? != 0,
        last_used_at: row.get(8)?,
    })
}

/// Worker facts the router needs: every account plus its live queue depth.
/// (DESIGN.md §3.1 — `@auto` picks the least-recently-used idle worker,
/// falling back to the shortest queue.)
pub fn list_worker_infos(conn: &Connection) -> Result<Vec<WorkerInfo>> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.alias, a.status, a.is_enabled, a.last_used_at, \
         (SELECT COUNT(*) FROM worker_queue w WHERE w.account_id = a.id \
          AND w.status IN ('pending', 'running')) \
         FROM ai_accounts a ORDER BY a.alias ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(WorkerInfo {
            id: row.get(0)?,
            alias: row.get(1)?,
            status: row.get(2)?,
            is_enabled: row.get::<_, i64>(3)? != 0,
            last_used_at: row.get(4)?,
            queue_depth: row.get::<_, i64>(5)? as usize,
        })
    })?;
    rows.collect()
}

/// Insert a new worker account (M2 account onboarding, FLOWCHART.md §7).
/// The alias must already be validated by the caller (lowercase, unique,
/// not `auto` / `all`); the database enforces uniqueness too.
pub fn insert_worker(
    conn: &Connection,
    id: &str,
    alias: &str,
    display_name: &str,
    driver_id: &str,
    network_mode: &str,
    partition_dir: &str,
) -> Result<()> {
    let now = crate::util::now_ms();
    conn.execute(
        "INSERT INTO ai_accounts (id, alias, display_name, driver_id, partition_dir, \
         network_mode, status, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'sleeping', ?7, ?7)",
        rusqlite::params![id, alias, display_name, driver_id, partition_dir, network_mode, now],
    )?;
    Ok(())
}

/// Change a worker's status. Only the statuses the spec allows
/// (DATABASE.md §3.2) are accepted here; anything else is rejected
/// before it reaches SQLite.
pub fn update_worker_status(conn: &Connection, account_id: &str, status: &str) -> Result<()> {
    const ALLOWED: [&str; 5] = ["idle", "busy", "sleeping", "login_required", "tunnel_offline"];
    if !ALLOWED.contains(&status) {
        return Err(rusqlite::Error::InvalidParameterName(status.to_string()));
    }
    conn.execute(
        "UPDATE ai_accounts SET status = ?1, updated_at = ?2 WHERE id = ?3",
        rusqlite::params![status, crate::util::now_ms(), account_id],
    )?;
    Ok(())
}

/// All messages of one thread, oldest first (the chat timeline).
pub fn list_messages(conn: &Connection, thread_id: &str) -> Result<Vec<Message>> {
    let mut stmt = conn.prepare(
        "SELECT id, thread_id, direction, sender_alias, target_directive, \
         content_text, extracted_urls_json, status, error_reason, created_at, completed_at, \
         images_json FROM messages WHERE thread_id = ?1 ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map(rusqlite::params![thread_id], |row| {
        let urls_json: String = row.get(6)?;
        let extracted_urls: Vec<ExtractedUrl> =
            serde_json::from_str(&urls_json).unwrap_or_default();
        let images_json: String = row.get(11)?;
        let images: Vec<String> = serde_json::from_str(&images_json).unwrap_or_default();
        Ok(Message {
            id: row.get(0)?,
            thread_id: row.get(1)?,
            direction: row.get(2)?,
            sender_alias: row.get(3)?,
            target_directive: row.get(4)?,
            content_text: row.get(5)?,
            extracted_urls,
            images,
            status: row.get(7)?,
            error_reason: row.get(8)?,
            created_at: row.get(9)?,
            completed_at: row.get(10)?,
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
    fn migration_002_adds_secret_state_default_missing() {
        let (_dir, conn) = test_db();
        apply_migrations(&conn).unwrap();
        // user_version tracks the 002/003 application (idempotent
        // re-run must not re-run the ALTER TABLE).
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 4);
        // 003 gave the builtin Muse driver a send-button selector.
        let submit: Option<String> = conn
            .query_row(
                "SELECT submit_selector FROM site_drivers WHERE id = 'muse'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(submit.is_some_and(|s| s.contains("aria-label")));
        let state: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='tunnel_profiles'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(state.contains("secret_state"));
        // A profile inserted without a secret defaults to 'missing'.
        conn.execute(
            "INSERT INTO tunnel_profiles (id, name, protocol, encrypted_config_blob, encryption_nonce, local_socks_port, created_at, updated_at) \
             VALUES ('tp-1', 'US WireGuard', 'wireguard', x'00', x'00', 25344, 0, 0)",
            [],
        )
        .unwrap();
        let secret_state: String = conn
            .query_row(
                "SELECT secret_state FROM tunnel_profiles WHERE id = 'tp-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(secret_state, "missing");
        apply_migrations(&conn).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 4, "re-running migrations must not re-apply 002/003/004");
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
