//! Persistent worker queue operations (DATABASE.md §3.3, FLOWCHART.md §3).
//!
//! The `worker_queue` table is the durable FIFO: one row per
//! (dispatched message, target worker), `maxConcurrency = 1` per account
//! enforced by `pop_next_pending`, which refuses to start a second job
//! while one is `running` for that account. Dispatch itself
//! (`enqueue_dispatch`) inserts the outbound user message and one queue
//! row per target in a single transaction, so a crash mid-dispatch never
//! leaves a message without its queue rows.
//!
//! Queue item lifecycle: `pending` -> `running` -> `done` | `cancelled`.
//! `complete_queue_item` also writes the inbound AI reply and returns the
//! worker to `idle`; `fail_queue_item` cancels the item and records the
//! failure on the outbound message.

use rusqlite::{params, Connection, Result};

use crate::types::{ExtractedUrl, QueueItem};
use crate::util::{new_id, now_ms};

/// Insert the outbound user message and one `pending` queue row per target
/// account, atomically. Returns the new message id and the queue ids in
/// target order. `source_device_id` is the paired RelayClient device the
/// message came from (M4 bridge `chat.send`); `None` for desktop
/// submissions. It is a foreign key into `paired_devices`, so callers
/// must only pass ids that exist.
pub fn enqueue_dispatch(
    conn: &mut Connection,
    thread_id: &str,
    raw_text: &str,
    directive: &str,
    prompt: &str,
    target_account_ids: &[String],
    source_device_id: Option<&str>,
) -> Result<(String, Vec<String>)> {
    let tx = conn.transaction()?;
    let now = now_ms();
    let message_id = new_id("msg");
    tx.execute(
        "INSERT INTO messages (id, thread_id, direction, sender_alias, target_directive, \
         content_text, extracted_urls_json, status, source_device_id, created_at) \
         VALUES (?1, ?2, 'outbound_user', 'user', ?3, ?4, '[]', 'queued', ?5, ?6)",
        params![message_id, thread_id, directive, raw_text, source_device_id, now],
    )?;
    let mut queue_ids = Vec::with_capacity(target_account_ids.len());
    for account_id in target_account_ids {
        let queue_id = new_id("q");
        tx.execute(
            "INSERT INTO worker_queue (id, message_id, account_id, prompt_text, status, created_at) \
             VALUES (?1, ?2, ?3, ?4, 'pending', ?5)",
            params![queue_id, message_id, account_id, prompt, now],
        )?;
        queue_ids.push(queue_id);
    }
    tx.commit()?;
    Ok((message_id, queue_ids))
}

/// Oldest `pending` row for one account, or `None` if the account already
/// has a `running` job (max concurrency 1) or nothing is pending.
/// The returned row is marked `running` and the worker is marked `busy`.
pub fn pop_next_pending(conn: &Connection, account_id: &str) -> Result<Option<QueueItem>> {
    let running: i64 = conn.query_row(
        "SELECT COUNT(*) FROM worker_queue WHERE account_id = ?1 AND status = 'running'",
        params![account_id],
        |row| row.get(0),
    )?;
    if running > 0 {
        return Ok(None);
    }
    let item = conn.query_row(
        "SELECT id, message_id, account_id, prompt_text, status, created_at, started_at, finished_at, attempt_count \
         FROM worker_queue WHERE account_id = ?1 AND status = 'pending' \
         ORDER BY created_at ASC, id ASC LIMIT 1",
        params![account_id],
        queue_row,
    );
    let mut item = match item {
        Ok(item) => item,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(e) => return Err(e),
    };
    let now = now_ms();
    conn.execute(
        "UPDATE worker_queue SET status = 'running', started_at = ?1 WHERE id = ?2",
        params![now, item.id],
    )?;
    conn.execute(
        "UPDATE ai_accounts SET status = 'busy', updated_at = ?1 WHERE id = ?2",
        params![now, account_id],
    )?;
    conn.execute(
        "UPDATE messages SET status = 'dispatched' WHERE id = ?1",
        params![item.message_id],
    )?;
    item.status = "running".to_string();
    item.started_at = Some(now);
    Ok(Some(item))
}

/// Finish a running queue item with the provider's reply: insert the
/// inbound AI message (with extracted URLs), mark the queue row `done`,
/// and return the worker to `idle`. When no pending/running rows remain
/// for the outbound message, that message is marked `completed`.
pub fn complete_queue_item(
    conn: &Connection,
    queue_id: &str,
    reply_text: &str,
    urls: &[ExtractedUrl],
    images: &[String],
) -> Result<String> {
    let (message_id, account_id, sender_alias) = conn.query_row(
        "SELECT w.message_id, w.account_id, a.alias FROM worker_queue w \
         JOIN ai_accounts a ON a.id = w.account_id WHERE w.id = ?1",
        params![queue_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        },
    )?;
    let now = now_ms();
    let urls_json = serde_json::to_string(
        &urls
            .iter()
            .map(|u| serde_json::json!({"url": u.url, "domain": u.domain}))
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| "[]".to_string());
    let images_json = serde_json::to_string(images).unwrap_or_else(|_| "[]".to_string());
    let reply_id = new_id("msg");
    conn.execute(
        "INSERT INTO messages (id, thread_id, direction, sender_alias, target_directive, \
         content_text, extracted_urls_json, images_json, status, created_at, completed_at) \
         SELECT ?1, thread_id, 'inbound_ai', ?2, NULL, ?3, ?4, ?5, 'completed', ?6, ?6 \
         FROM messages WHERE id = ?7",
        params![reply_id, sender_alias, reply_text, urls_json, images_json, now, message_id],
    )?;
    conn.execute(
        "UPDATE worker_queue SET status = 'done', finished_at = ?1 WHERE id = ?2",
        params![now, queue_id],
    )?;
    conn.execute(
        "UPDATE ai_accounts SET status = 'idle', last_used_at = ?1, updated_at = ?1 WHERE id = ?2",
        params![now, account_id],
    )?;
    finish_outbound_message(conn, &message_id, now)?;
    Ok(reply_id)
}

/// Cancel a running (or pending) queue item with a reason. The outbound
/// message records the failure; the worker returns to `idle`, or to
/// `login_required` when the reason is a login problem.
pub fn fail_queue_item(conn: &Connection, queue_id: &str, reason: &str) -> Result<()> {
    let (message_id, account_id) = conn.query_row(
        "SELECT message_id, account_id FROM worker_queue WHERE id = ?1",
        params![queue_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    let now = now_ms();
    conn.execute(
        "UPDATE worker_queue SET status = 'cancelled', finished_at = ?1 WHERE id = ?2",
        params![now, queue_id],
    )?;
    let worker_status = if reason == "login_required" {
        "login_required"
    } else {
        "idle"
    };
    conn.execute(
        "UPDATE ai_accounts SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![worker_status, now, account_id],
    )?;
    // Record the reason on the outbound message. Only mark the whole
    // message `failed` when no queue item is still open — under `@all`,
    // one target failing must not hide a sibling that is still running.
    conn.execute(
        "UPDATE messages SET error_reason = ?1 WHERE id = ?2",
        params![reason, message_id],
    )?;
    let open: i64 = conn.query_row(
        "SELECT COUNT(*) FROM worker_queue WHERE message_id = ?1 \
         AND status IN ('pending', 'running')",
        params![message_id],
        |row| row.get(0),
    )?;
    if open == 0 {
        conn.execute(
            "UPDATE messages SET status = 'failed' WHERE id = ?1",
            params![message_id],
        )?;
    }
    Ok(())
}

/// If no queue rows for this message are still pending/running, mark the
/// outbound message `completed` (unless it already failed).
fn finish_outbound_message(conn: &Connection, message_id: &str, now: i64) -> Result<()> {
    let open: i64 = conn.query_row(
        "SELECT COUNT(*) FROM worker_queue WHERE message_id = ?1 \
         AND status IN ('pending', 'running')",
        params![message_id],
        |row| row.get(0),
    )?;
    if open == 0 {
        conn.execute(
            "UPDATE messages SET status = 'completed', completed_at = ?1 \
             WHERE id = ?2 AND status IN ('queued', 'dispatched')",
            params![now, message_id],
        )?;
    }
    Ok(())
}

fn queue_row(row: &rusqlite::Row) -> Result<QueueItem> {
    Ok(QueueItem {
        id: row.get(0)?,
        message_id: row.get(1)?,
        account_id: row.get(2)?,
        prompt_text: row.get(3)?,
        status: row.get(4)?,
        created_at: row.get(5)?,
        started_at: row.get(6)?,
        finished_at: row.get(7)?,
        alias: None,
        attempt_count: row.get(8).unwrap_or(0),
    })
}

/// Requeue a timed-out job once (auto-retry). Caller decides eligibility
/// (attempt_count = 0 and evidence the prompt reached the provider or
/// never entered it). The attempt marker stays visible in queue/timeline.
pub fn requeue_for_retry(conn: &Connection, queue_id: &str) -> Result<bool> {
    let (message_id, account_id, attempts): (String, String, i64) = conn.query_row(
        "SELECT message_id, account_id, attempt_count FROM worker_queue WHERE id = ?1",
        params![queue_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if attempts >= 1 { return Ok(false); }
    let now = now_ms();
    conn.execute(
        "UPDATE worker_queue SET status='pending', started_at=NULL, finished_at=NULL, attempt_count=attempt_count+1 WHERE id=?1",
        params![queue_id])?;
    conn.execute("UPDATE ai_accounts SET status='idle', updated_at=?1 WHERE id=?2", params![now, account_id])?;
    conn.execute(
        "UPDATE messages SET status='queued', error_reason='auto_retry_1' WHERE id=?1",
        params![message_id])?;
    Ok(true)
}

/// Pending + running depth for one worker (used by `@auto` fallback).
pub fn queue_depth(conn: &Connection, account_id: &str) -> Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM worker_queue WHERE account_id = ?1 \
         AND status IN ('pending', 'running')",
        params![account_id],
        |row| row.get(0),
    )
}

/// All queue rows, newest first, with the worker alias attached.
pub fn list_queue(conn: &Connection) -> Result<Vec<QueueItem>> {
    let mut stmt = conn.prepare(
        "SELECT w.id, w.message_id, w.account_id, w.prompt_text, w.status, \
         w.created_at, w.started_at, w.finished_at, w.attempt_count, a.alias \
         FROM worker_queue w JOIN ai_accounts a ON a.id = w.account_id \
         ORDER BY w.created_at DESC, w.rowid DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        let mut item = queue_row(row)?;
        item.alias = Some(row.get(9)?);
        Ok(item)
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{apply_migrations, open_db};

    fn seeded_db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relaydesk.db");
        let conn = open_db(&path).unwrap();
        apply_migrations(&conn).unwrap();
        (dir, conn)
    }

    fn add_worker(conn: &Connection, id: &str, alias: &str) {
        conn.execute(
            "INSERT INTO ai_accounts (id, alias, display_name, driver_id, partition_dir, status, created_at, updated_at) \
             VALUES (?1, ?2, ?3, 'claude', ?4, 'idle', 1, 1)",
            params![id, alias, alias, format!("partitions/agent_{id}")],
        )
        .unwrap();
    }

    #[test]
    fn enqueue_writes_message_and_queue_rows_atomically() {
        let (_dir, mut conn) = seeded_db();
        add_worker(&conn, "acc-1", "claude_1");
        add_worker(&conn, "acc-2", "gpt_1");
        let (msg_id, qids) = enqueue_dispatch(
            &mut conn,
            "thread-general",
            "@all hello",
            "@all",
            "hello",
            &["acc-1".to_string(), "acc-2".to_string()],
            None,
        )
        .unwrap();
        assert_eq!(qids.len(), 2);
        let msg: String = conn
            .query_row("SELECT status FROM messages WHERE id = ?1", params![msg_id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(msg, "queued");
        let q: i64 = conn
            .query_row("SELECT COUNT(*) FROM worker_queue WHERE message_id = ?1", params![msg_id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(q, 2);
        assert_eq!(queue_depth(&conn, "acc-1").unwrap(), 1);
    }

    #[test]
    fn pop_is_fifo_and_enforces_max_concurrency_one() {
        let (_dir, mut conn) = seeded_db();
        add_worker(&conn, "acc-1", "claude_1");
        let (_, _) = enqueue_dispatch(
            &mut conn,
            "thread-general",
            "@claude_1 first",
            "@claude_1",
            "first",
            &["acc-1".to_string()],
            None,
        )
        .unwrap();
        let (_, _) = enqueue_dispatch(
            &mut conn,
            "thread-general",
            "@claude_1 second",
            "@claude_1",
            "second",
            &["acc-1".to_string()],
            None,
        )
        .unwrap();
        let first = pop_next_pending(&conn, "acc-1").unwrap().unwrap();
        assert_eq!(first.prompt_text, "first");
        assert_eq!(first.status, "running");
        // A second job cannot start while one is running.
        assert!(pop_next_pending(&conn, "acc-1").unwrap().is_none());
        let status: String = conn
            .query_row("SELECT status FROM ai_accounts WHERE id = 'acc-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "busy");
        // Completing the first job frees the worker for the second.
        complete_queue_item(&conn, &first.id, "reply one", &[], &[]).unwrap();
        let second = pop_next_pending(&conn, "acc-1").unwrap().unwrap();
        assert_eq!(second.prompt_text, "second");
    }

    #[test]
    fn complete_writes_inbound_reply_and_restores_idle() {
        let (_dir, mut conn) = seeded_db();
        add_worker(&conn, "acc-1", "muse_us1");
        let (msg_id, qids) = enqueue_dispatch(
            &mut conn,
            "thread-general",
            "@muse_us1 hi",
            "@muse_us1",
            "hi",
            &["acc-1".to_string()],
            None,
        )
        .unwrap();
        let item = pop_next_pending(&conn, "acc-1").unwrap().unwrap();
        assert_eq!(item.id, qids[0]);
        let urls = vec![crate::types::ExtractedUrl {
            url: "https://drive.google.com/f/1".to_string(),
            domain: "drive.google.com".to_string(),
        }];
        let reply_id = complete_queue_item(&conn, &item.id, "here it is", &urls, &[]).unwrap();
        let (dir, sender, text, urls_json, status): (String, String, String, String, String) = conn
            .query_row(
                "SELECT direction, sender_alias, content_text, extracted_urls_json, status \
                 FROM messages WHERE id = ?1",
                params![reply_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(dir, "inbound_ai");
        assert_eq!(sender, "muse_us1");
        assert_eq!(text, "here it is");
        assert!(urls_json.contains("drive.google.com"));
        assert_eq!(status, "completed");
        let w: String = conn
            .query_row("SELECT status FROM ai_accounts WHERE id = 'acc-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(w, "idle");
        // The outbound message is completed once its only queue item is done.
        let m: String = conn
            .query_row("SELECT status FROM messages WHERE id = ?1", params![msg_id], |r| r.get(0))
            .unwrap();
        assert_eq!(m, "completed");
    }

    #[test]
    fn fail_marks_cancelled_and_login_required_when_applicable() {
        let (_dir, mut conn) = seeded_db();
        add_worker(&conn, "acc-1", "claude_1");
        let _ = enqueue_dispatch(
            &mut conn,
            "thread-general",
            "@claude_1 hi",
            "@claude_1",
            "hi",
            &["acc-1".to_string()],
            None,
        )
        .unwrap();
        let item = pop_next_pending(&conn, "acc-1").unwrap().unwrap();
        fail_queue_item(&conn, &item.id, "login_required").unwrap();
        let q: String = conn
            .query_row("SELECT status FROM worker_queue WHERE id = ?1", params![item.id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(q, "cancelled");
        let w: String = conn
            .query_row("SELECT status FROM ai_accounts WHERE id = 'acc-1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(w, "login_required");
    }

    #[test]
    fn list_queue_returns_alias_and_newest_first() {
        let (_dir, mut conn) = seeded_db();
        add_worker(&conn, "acc-1", "claude_1");
        let _ = enqueue_dispatch(
            &mut conn, "thread-general", "@claude_1 a", "@claude_1", "a", &["acc-1".to_string()],
        None,
        )
        .unwrap();
        let _ = enqueue_dispatch(
            &mut conn, "thread-general", "@claude_1 b", "@claude_1", "b", &["acc-1".to_string()],
        None,
        )
        .unwrap();
        let rows = list_queue(&conn).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].prompt_text, "b");
        assert_eq!(rows[0].alias.as_deref(), Some("claude_1"));
    }
}
