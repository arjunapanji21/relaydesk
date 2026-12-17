//! RelayClient offline cache (M5, DATABASE.md §6).
//!
//! The mobile app is a thin client: every mutation (`chat.send`) runs
//! against RelayDesk over WebSocket and syncs back via `sync.snapshot`
//! and `chat.message`. But the phone must still show recent history
//! when it is offline — locked, on another network, or briefly
//! disconnected — so RelayClient keeps a small 3-table SQLite cache
//! (`relayclient_cache.db`):
//! * `paired_hosts` — paired desktop hosts (the device token itself
//!   lives in the OS Keychain / Keystore, never here).
//! * `cached_threads` — the thread list from the last snapshot.
//! * `cached_messages` — text messages + extracted links, with a
//!   `sync_status` (`pending_upload` / `synced` / `failed`) so an
//!   outbound prompt sent while offline is visibly queued, not lost.
//!
//! Honesty rule: cached data is always labelled stale by the UI
//! (last-sync timestamp from `paired_hosts.last_connected_at`). The
//! cache never pretends to be fresh — a message that was only queued
//! locally shows as `pending_upload`, never as delivered.

use rusqlite::{params, Connection, Result as SqlResult};
use serde::Serialize;

use crate::bridge::BridgeMessage;
use crate::types::{ExtractedUrl, Thread};
use crate::util::now_ms;

/// The cache schema, verbatim from DATABASE.md §6 (plus the index).
/// A separate file from the desktop DB — RelayClient never opens
/// `relaydesk.db`.
const CLIENT_CACHE_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS paired_hosts (
    host_id TEXT PRIMARY KEY NOT NULL,
    host_name TEXT NOT NULL,
    lan_endpoint TEXT,
    tailscale_endpoint TEXT,
    is_active INTEGER NOT NULL DEFAULT 1,
    last_connected_at INTEGER
);
CREATE TABLE IF NOT EXISTS cached_threads (
    id TEXT PRIMARY KEY NOT NULL,
    host_id TEXT NOT NULL REFERENCES paired_hosts(host_id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS cached_messages (
    id TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT NOT NULL REFERENCES cached_threads(id) ON DELETE CASCADE,
    client_msg_id TEXT UNIQUE,
    direction TEXT NOT NULL,
    sender_alias TEXT NOT NULL,
    content_text TEXT NOT NULL,
    extracted_urls_json TEXT NOT NULL DEFAULT '[]',
    images_json TEXT NOT NULL DEFAULT '[]',
    sync_status TEXT NOT NULL DEFAULT 'synced'
        CHECK (sync_status IN ('pending_upload', 'synced', 'failed')),
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_cached_messages_thread
    ON cached_messages(thread_id, created_at ASC);
"#;

/// Open (creating if needed) the client cache with the same pragmas as
/// the desktop DB (DATABASE.md §1.3): WAL, foreign keys on.
pub fn open_client_cache(path: &std::path::Path) -> SqlResult<Connection> {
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

/// Create the 3-table cache schema (idempotent).
pub fn apply_client_cache_schema(conn: &Connection) -> SqlResult<()> {
    conn.execute_batch(CLIENT_CACHE_SCHEMA)?;
    // Caches created before 2026-12-17 lack images_json.
    let has_images: bool = conn
        .prepare("PRAGMA table_info(cached_messages)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .any(|name| name == "images_json");
    if !has_images {
        conn.execute_batch(
            "ALTER TABLE cached_messages ADD COLUMN images_json TEXT NOT NULL DEFAULT '[]'",
        )?;
    }
    Ok(())
}

/// One paired host row (no token — see the module docs).
#[derive(Debug, Clone, Serialize)]
pub struct PairedHost {
    pub host_id: String,
    pub host_name: String,
    pub lan_endpoint: Option<String>,
    pub tailscale_endpoint: Option<String>,
    pub is_active: bool,
    pub last_connected_at: Option<i64>,
}

/// Record or update a paired host after a successful pair exchange.
/// Endpoints come from the QR payload the user scanned or pasted.
pub fn upsert_host(
    conn: &Connection,
    host_id: &str,
    host_name: &str,
    lan_endpoint: Option<&str>,
    tailscale_endpoint: Option<&str>,
) -> SqlResult<()> {
    conn.execute(
        "INSERT INTO paired_hosts (host_id, host_name, lan_endpoint, tailscale_endpoint, is_active, last_connected_at) \
         VALUES (?1, ?2, ?3, ?4, 1, NULL) \
         ON CONFLICT(host_id) DO UPDATE SET host_name = excluded.host_name, \
         lan_endpoint = excluded.lan_endpoint, tailscale_endpoint = excluded.tailscale_endpoint, is_active = 1",
        params![host_id, host_name, lan_endpoint, tailscale_endpoint],
    )?;
    Ok(())
}

pub fn list_hosts(conn: &Connection) -> SqlResult<Vec<PairedHost>> {
    let mut stmt = conn.prepare(
        "SELECT host_id, host_name, lan_endpoint, tailscale_endpoint, is_active, last_connected_at \
         FROM paired_hosts ORDER BY host_name ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(PairedHost {
            host_id: row.get(0)?,
            host_name: row.get(1)?,
            lan_endpoint: row.get(2)?,
            tailscale_endpoint: row.get(3)?,
            is_active: row.get::<_, i64>(4)? != 0,
            last_connected_at: row.get(5)?,
        })
    })?;
    rows.collect()
}

/// Mark a host as the last one successfully synced (the UI's "cached
/// data from …" timestamp). Also records the active host for reconnect.
pub fn set_last_sync(conn: &Connection, host_id: &str, at_ms: i64) -> SqlResult<()> {
    conn.execute(
        "UPDATE paired_hosts SET last_connected_at = ?1, is_active = 1 WHERE host_id = ?2",
        params![at_ms, host_id],
    )?;
    Ok(())
}

/// Apply a `sync.snapshot` (DESIGN.md §4.3) to the cache: upsert every
/// thread and message, then record the sync time. Messages already in
/// the cache with `pending_upload` status keep that status — a local
/// send that has not been acked yet must not be silently marked
/// synced by a snapshot that does not contain it.
pub fn apply_snapshot(
    conn: &Connection,
    host_id: &str,
    snapshot: &BridgeMessage,
) -> SqlResult<(usize, usize)> {
    let BridgeMessage::SyncSnapshot {
        threads,
        messages,
        ..
    } = snapshot
    else {
        return Err(rusqlite::Error::InvalidParameterName(
            "apply_snapshot needs a sync.snapshot".to_string(),
        ));
    };
    let tx = conn.unchecked_transaction()?;
    for thread in threads {
        tx.execute(
            "INSERT INTO cached_threads (id, host_id, title, updated_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(id) DO UPDATE SET title = excluded.title, updated_at = excluded.updated_at",
            params![thread.id, host_id, thread.title, thread.updated_at],
        )?;
    }
    let mut messages_applied = 0;
    for message in messages {
        let urls_json = serde_json::to_string(&message.extracted_urls)
            .unwrap_or_else(|_| "[]".to_string());
        let images_json = serde_json::to_string(&message.images)
            .unwrap_or_else(|_| "[]".to_string());
        tx.execute(
            "INSERT INTO cached_messages (id, thread_id, client_msg_id, direction, sender_alias, \
             content_text, extracted_urls_json, images_json, sync_status, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'synced', ?9) \
             ON CONFLICT(id) DO UPDATE SET content_text = excluded.content_text, \
             extracted_urls_json = excluded.extracted_urls_json, \
             images_json = excluded.images_json, \
             sync_status = CASE WHEN cached_messages.sync_status = 'pending_upload' \
                THEN 'pending_upload' ELSE 'synced' END",
            params![
                message.id,
                message.thread_id,
                // The desktop `Message` type does not carry the
                // idempotency key (`messages.client_msg_id` exists in
                // the DB but is not selected by `build_snapshot`), so
                // cached rows have no client_msg_id until the client
                // sends its own message.
                Option::<String>::None,
                message.direction,
                message.sender_alias,
                message.content_text,
                urls_json,
                images_json,
                message.created_at,
            ],
        )?;
        messages_applied += 1;
    }
    tx.execute(
        "UPDATE paired_hosts SET last_connected_at = ?1 WHERE host_id = ?2",
        params![now_ms(), host_id],
    )?;
    tx.commit()?;
    Ok((threads.len(), messages_applied))
}

/// One cached message, with its sync status (the UI renders
/// `pending_upload` rows as "queued — will send when connected").
#[derive(Debug, Clone, Serialize)]
pub struct CachedMessage {
    pub id: String,
    pub thread_id: String,
    pub client_msg_id: Option<String>,
    pub direction: String,
    pub sender_alias: String,
    pub content_text: String,
    pub extracted_urls: Vec<ExtractedUrl>,
    pub images: Vec<String>,
    pub sync_status: String,
    pub created_at: i64,
}

fn cached_message_row(row: &rusqlite::Row) -> SqlResult<CachedMessage> {
    let urls_json: String = row.get(6)?;
    let images_json: String = row.get(9)?;
    Ok(CachedMessage {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        client_msg_id: row.get(2)?,
        direction: row.get(3)?,
        sender_alias: row.get(4)?,
        content_text: row.get(5)?,
        extracted_urls: serde_json::from_str(&urls_json).unwrap_or_default(),
        images: serde_json::from_str(&images_json).unwrap_or_default(),
        sync_status: row.get(7)?,
        created_at: row.get(8)?,
    })
}

pub fn list_cached_threads(conn: &Connection, host_id: &str) -> SqlResult<Vec<Thread>> {
    let mut stmt = conn.prepare(
        // cached_threads has no created_at column (DATABASE.md §6);
        // the Thread view reuses updated_at for both timestamps.
        "SELECT id, title, 0, updated_at, updated_at FROM cached_threads \
         WHERE host_id = ?1 ORDER BY updated_at DESC",
    )?;
    let rows = stmt.query_map(params![host_id], |row| {
        Ok(Thread {
            id: row.get(0)?,
            title: row.get(1)?,
            is_pinned: false,
            created_at: row.get(3)?,
            updated_at: row.get(4)?,
            preview: None,
            unread_count: 0,
        })
    })?;
    rows.collect()
}

pub fn list_cached_messages(
    conn: &Connection,
    thread_id: &str,
) -> SqlResult<Vec<CachedMessage>> {
    let mut stmt = conn.prepare(
        "SELECT id, thread_id, client_msg_id, direction, sender_alias, content_text, \
         extracted_urls_json, sync_status, created_at, images_json FROM cached_messages \
         WHERE thread_id = ?1 ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map(params![thread_id], cached_message_row)?;
    rows.collect()
}

/// Queue an outbound prompt locally while offline. Returns the local
/// cache id (`client-<client_msg_id>`). The row stays
/// `pending_upload` until the WebSocket client gets a `chat.ack` for
/// it — the UI shows it as queued, never as delivered.
pub fn queue_pending_message(
    conn: &Connection,
    thread_id: &str,
    client_msg_id: &str,
    raw_text: &str,
) -> SqlResult<String> {
    let id = format!("client-{client_msg_id}");
    conn.execute(
        "INSERT INTO cached_messages (id, thread_id, client_msg_id, direction, sender_alias, \
         content_text, extracted_urls_json, sync_status, created_at) \
         VALUES (?1, ?2, ?3, 'outbound_user', 'user', ?4, '[]', 'pending_upload', ?5)",
        params![id, thread_id, client_msg_id, raw_text, now_ms()],
    )?;
    Ok(id)
}

/// Mark a locally queued message as synced once the bridge acked it.
/// The server message id replaces the local `client-<id>` id so the
/// snapshot upsert can match the row later.
pub fn mark_message_synced(
    conn: &Connection,
    client_msg_id: &str,
    server_msg_id: &str,
) -> SqlResult<bool> {
    let changed = conn.execute(
        "UPDATE cached_messages SET id = ?1, sync_status = 'synced' WHERE client_msg_id = ?2",
        params![server_msg_id, client_msg_id],
    )?;
    Ok(changed == 1)
}

/// Mark a locally queued message as failed (bridge rejected the send).
pub fn mark_message_failed(conn: &Connection, client_msg_id: &str) -> SqlResult<bool> {
    let changed = conn.execute(
        "UPDATE cached_messages SET sync_status = 'failed' WHERE client_msg_id = ?1",
        params![client_msg_id],
    )?;
    Ok(changed == 1)
}

pub fn pending_uploads(conn: &Connection) -> SqlResult<Vec<CachedMessage>> {
    let mut stmt = conn.prepare(
        "SELECT id, thread_id, client_msg_id, direction, sender_alias, content_text, \
         extracted_urls_json, sync_status, created_at, images_json FROM cached_messages \
         WHERE sync_status = 'pending_upload' ORDER BY created_at ASC",
    )?;
    let rows = stmt.query_map([], cached_message_row)?;
    rows.collect()
}

/// Cache size for the UI's offline banner: how much history is
/// available, how many sends are still queued, and when the last sync
/// happened (`None` = never synced — the cache is empty).
#[derive(Debug, Clone, Serialize)]
pub struct CacheStats {
    pub threads: i64,
    pub messages: i64,
    pub pending_uploads: i64,
    pub last_sync_at_ms: Option<i64>,
}

pub fn cache_stats(conn: &Connection, host_id: &str) -> SqlResult<CacheStats> {
    let threads: i64 = conn.query_row(
        "SELECT COUNT(*) FROM cached_threads WHERE host_id = ?1",
        params![host_id],
        |row| row.get(0),
    )?;
    let messages: i64 = conn.query_row(
        "SELECT COUNT(*) FROM cached_messages",
        [],
        |row| row.get(0),
    )?;
    let pending: i64 = conn.query_row(
        "SELECT COUNT(*) FROM cached_messages WHERE sync_status = 'pending_upload'",
        [],
        |row| row.get(0),
    )?;
    let last_sync: Option<i64> = conn
        .query_row(
            "SELECT last_connected_at FROM paired_hosts WHERE host_id = ?1",
            params![host_id],
            |row| row.get(0),
        )
        .ok();
    Ok(CacheStats {
        threads,
        messages,
        pending_uploads: pending,
        last_sync_at_ms: last_sync,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{build_snapshot, BridgeMessage as BM};
    use crate::db::{apply_migrations, open_db};

    fn test_cache() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relayclient_cache.db");
        let conn = open_client_cache(&path).unwrap();
        apply_client_cache_schema(&conn).unwrap();
        (dir, conn)
    }

    fn desktop_db_with_message() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relaydesk.db");
        let conn = open_db(&path).unwrap();
        apply_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO messages (id, thread_id, direction, sender_alias, content_text, extracted_urls_json, status, created_at) \
             VALUES ('msg-1', 'thread-general', 'inbound_ai', 'claude_1', 'hello from Claude', '[{\"url\":\"https://drive.google.com/x\",\"domain\":\"drive.google.com\"}]', 'completed', 1000)",
            [],
        )
        .unwrap();
        (dir, conn)
    }

    #[test]
    fn cache_schema_has_three_tables_and_index() {
        let (_dir, conn) = test_cache();
        let tables: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 3, "DATABASE.md §6 defines 3 cache tables");
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
    }

    #[test]
    fn snapshot_applies_threads_and_messages() {
        let (_ddir, dconn) = desktop_db_with_message();
        let snapshot = build_snapshot(&dconn).unwrap();
        let (_dir, conn) = test_cache();
        upsert_host(&conn, "host-1", "RelayDesk", Some("http://192.168.1.15:47821"), None)
            .unwrap();
        let (threads, messages) = apply_snapshot(&conn, "host-1", &snapshot).unwrap();
        assert_eq!(threads, 1);
        assert_eq!(messages, 1);
        let cached = list_cached_threads(&conn, "host-1").unwrap();
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].id, "thread-general");
        let msgs = list_cached_messages(&conn, "thread-general").unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].content_text, "hello from Claude");
        assert_eq!(msgs[0].sync_status, "synced");
        assert_eq!(msgs[0].extracted_urls.len(), 1);
        assert_eq!(msgs[0].extracted_urls[0].domain, "drive.google.com");
        // Re-applying the same snapshot is idempotent.
        let (t2, m2) = apply_snapshot(&conn, "host-1", &snapshot).unwrap();
        assert_eq!((t2, m2), (1, 1));
        assert_eq!(list_cached_messages(&conn, "thread-general").unwrap().len(), 1);
        // The sync timestamp was recorded.
        let stats = cache_stats(&conn, "host-1").unwrap();
        assert!(stats.last_sync_at_ms.is_some());
        assert_eq!(stats.threads, 1);
        assert_eq!(stats.messages, 1);
    }

    #[test]
    fn pending_upload_survives_snapshot_and_marks_synced_on_ack() {
        let (_dir, conn) = test_cache();
        upsert_host(&conn, "host-1", "RelayDesk", None, None).unwrap();
        conn.execute(
            "INSERT INTO cached_threads (id, host_id, title, updated_at) VALUES ('thread-general', 'host-1', 'General', 1)",
            [],
        )
        .unwrap();
        let local_id =
            queue_pending_message(&conn, "thread-general", "c-9", "@auto hello").unwrap();
        assert_eq!(local_id, "client-c-9");
        assert_eq!(pending_uploads(&conn).unwrap().len(), 1);
        let msgs = list_cached_messages(&conn, "thread-general").unwrap();
        assert_eq!(msgs[0].sync_status, "pending_upload");
        // A snapshot that does not contain the queued message must not
        // flip it to synced.
        let snapshot = BM::SyncSnapshot {
            threads: vec![],
            messages: vec![],
            workers: vec![],
            tunnels: vec![],
        };
        apply_snapshot(&conn, "host-1", &snapshot).unwrap();
        assert_eq!(pending_uploads(&conn).unwrap().len(), 1);
        // The bridge ack renames the row to the server id and marks it.
        assert!(mark_message_synced(&conn, "c-9", "msg-server-1").unwrap());
        assert_eq!(pending_uploads(&conn).unwrap().len(), 0);
        let msgs = list_cached_messages(&conn, "thread-general").unwrap();
        assert_eq!(msgs[0].id, "msg-server-1");
        assert_eq!(msgs[0].sync_status, "synced");
    }

    #[test]
    fn failed_send_is_marked_failed() {
        let (_dir, conn) = test_cache();
        upsert_host(&conn, "host-1", "RelayDesk", None, None).unwrap();
        conn.execute(
            "INSERT INTO cached_threads (id, host_id, title, updated_at) VALUES ('thread-general', 'host-1', 'General', 1)",
            [],
        )
        .unwrap();
        queue_pending_message(&conn, "thread-general", "c-10", "@auto hi").unwrap();
        assert!(mark_message_failed(&conn, "c-10").unwrap());
        let msgs = list_cached_messages(&conn, "thread-general").unwrap();
        assert_eq!(msgs[0].sync_status, "failed");
    }

    #[test]
    fn apply_snapshot_rejects_non_snapshot_messages() {
        let (_dir, conn) = test_cache();
        let send = BM::ChatSend {
            client_msg_id: "c-1".into(),
            thread_id: "thread-general".into(),
            raw_text: "@auto hi".into(),
        };
        assert!(apply_snapshot(&conn, "host-1", &send).is_err());
    }
}
