// RelayDesk — Tauri v2 desktop host, M1 core shell + M2 workers & @mention relay.
// M1: app health, thread/worker/driver reads, SQLite setup with crash recovery.
// M2: @mention dispatch (router + persistent FIFO queue), worker account
// onboarding, account-view webviews (isolated partitions), and the
// completion-report callback the observer script invokes.
// No tunnel, no bridge here (M3–M4).

mod worker_host;

use std::collections::HashMap;
use std::sync::Mutex;

use relay_core::{
    complete_queue_item, enqueue_dispatch, fail_queue_item, get_driver_detail, get_worker,
    insert_worker, list_messages, list_queue, list_site_drivers, list_threads,
    list_worker_infos, list_workers, merge_extracted_urls, now_ms, parse_mention,
    resolve_targets, update_worker_status, CompletionTracker, Message, Observation,
    QueueItem, SiteDriver, Thread, Worker,
};
use relay_core::{apply_migrations, crash_recovery, new_id, open_db, partition_dir};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use worker_host::WorkerWebviews;

struct AppState {
    db: Mutex<Connection>,
    db_path: String,
    queue_reset: usize,
    workers_reset: usize,
    /// Live worker webviews, keyed by account id (worker_host.rs).
    webviews: WorkerWebviews,
    /// In-flight completion trackers, keyed by queue item id.
    trackers: Mutex<HashMap<String, CompletionTracker>>,
}

#[derive(Debug, Serialize)]
struct Health {
    ok: bool,
    version: String,
    db_path: String,
    queue_reset: usize,
    workers_reset: usize,
}

#[derive(Debug, Serialize)]
struct DispatchTarget {
    account_id: String,
    alias: String,
    queue_id: String,
    /// "injected" | "queued" | "awaiting_webview"
    execution: String,
}

#[derive(Debug, Serialize)]
struct DispatchResult {
    message_id: String,
    targets: Vec<DispatchTarget>,
}

#[derive(Debug, Deserialize)]
struct ReportPayload {
    account_id: String,
    queue_id: String,
    generating: bool,
    text: String,
    hrefs: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ReportOutcome {
    completed: bool,
}

fn db_path(app: &tauri::AppHandle) -> std::path::PathBuf {
    app.path()
        .app_data_dir()
        .expect("app data dir resolves")
        .join("relaydesk.db")
}

fn lock_db<'a>(state: &'a State<'_, AppState>) -> Result<std::sync::MutexGuard<'a, Connection>, String> {
    state.db.lock().map_err(|e| e.to_string())
}

#[tauri::command]
fn app_health(state: State<'_, AppState>) -> Result<Health, String> {
    let db = lock_db(&state)?;
    let tables: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(Health {
        ok: tables == 11,
        version: env!("CARGO_PKG_VERSION").to_string(),
        db_path: state.db_path.clone(),
        queue_reset: state.queue_reset,
        workers_reset: state.workers_reset,
    })
}

#[tauri::command]
fn list_threads_cmd(state: State<'_, AppState>) -> Result<Vec<Thread>, String> {
    let db = lock_db(&state)?;
    list_threads(&db).map_err(|e| e.to_string())
}

#[tauri::command]
fn list_workers_cmd(state: State<'_, AppState>) -> Result<Vec<Worker>, String> {
    let db = lock_db(&state)?;
    list_workers(&db).map_err(|e| e.to_string())
}

#[tauri::command]
fn list_site_drivers_cmd(state: State<'_, AppState>) -> Result<Vec<SiteDriver>, String> {
    let db = lock_db(&state)?;
    list_site_drivers(&db).map_err(|e| e.to_string())
}

#[tauri::command]
fn list_messages_cmd(state: State<'_, AppState>, thread_id: String) -> Result<Vec<Message>, String> {
    let db = lock_db(&state)?;
    list_messages(&db, &thread_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn list_queue_cmd(state: State<'_, AppState>) -> Result<Vec<QueueItem>, String> {
    let db = lock_db(&state)?;
    list_queue(&db).map_err(|e| e.to_string())
}

/// Try to start the oldest pending job for one worker, if its webview is
/// open. Returns the started queue id, or `None` when nothing could start
/// (no webview, already running, or nothing pending). An injection
/// failure cancels that queue item so it never blocks the FIFO.
fn try_execute_next(
    state: &State<'_, AppState>,
    account_id: &str,
) -> Result<Option<String>, String> {
    let has_webview = state
        .webviews
        .lock()
        .map_err(|e| e.to_string())?
        .contains_key(account_id);
    if !has_webview {
        return Ok(None);
    }
    let item = {
        let db = lock_db(&state)?;
        relay_core::pop_next_pending(&db, account_id).map_err(|e| e.to_string())?
    };
    let Some(item) = item else {
        return Ok(None);
    };
    let driver = {
        let db = lock_db(&state)?;
        let worker = get_worker(&db, account_id)
            .map_err(|e| e.to_string())?
            .ok_or("Worker no longer exists")?;
        get_driver_detail(&db, &worker.driver_id)
            .map_err(|e| e.to_string())?
            .ok_or("Worker driver no longer exists")?
    };
    if let Err(e) = worker_host::inject_prompt(
        &state.webviews,
        account_id,
        &item.id,
        &item.prompt_text,
        &driver,
    ) {
        let db = lock_db(&state)?;
        let _ = fail_queue_item(&db, &item.id, "inject_failed");
        return Err(e);
    }
    Ok(Some(item.id))
}

/// Dispatch a submitted `@mention` message (FLOWCHART.md §3):
/// parse, resolve targets, persist the outbound message + queue rows,
/// then start execution on any target whose webview is already open.
/// Targets without an open webview stay `pending` — the UI explains the
/// worker needs its account view opened and the user signed in.
#[tauri::command]
fn dispatch_cmd(
    state: State<'_, AppState>,
    thread_id: String,
    raw_text: String,
) -> Result<DispatchResult, String> {
    let parsed = parse_mention(&raw_text).map_err(|e| e.to_string())?;
    let (infos, alias_by_id) = {
        let db = lock_db(&state)?;
        let infos = list_worker_infos(&db).map_err(|e| e.to_string())?;
        let aliases: HashMap<String, String> = infos
            .iter()
            .map(|w| (w.id.clone(), w.alias.clone()))
            .collect();
        (infos, aliases)
    };
    let target_ids = resolve_targets(&parsed, &infos).map_err(|e| e.to_string())?;
    let (message_id, queue_ids) = {
        let mut db = lock_db(&state)?;
        enqueue_dispatch(
            &mut db,
            &thread_id,
            &raw_text,
            &parsed.directive,
            &parsed.prompt,
            &target_ids,
        )
        .map_err(|e| e.to_string())?
    };
    let mut targets = Vec::with_capacity(target_ids.len());
    for (account_id, queue_id) in target_ids.iter().zip(queue_ids.iter()) {
        let execution = match try_execute_next(&state, account_id) {
            Ok(Some(started)) if started == *queue_id => "injected".to_string(),
            Ok(Some(_)) => "queued".to_string(),
            Ok(None) => {
                let has_webview = state
                    .webviews
                    .lock()
                    .map_err(|e| e.to_string())?
                    .contains_key(account_id);
                if has_webview {
                    "queued".to_string()
                } else {
                    "awaiting_webview".to_string()
                }
            }
            Err(_) => "queued".to_string(),
        };
        targets.push(DispatchTarget {
            account_id: account_id.clone(),
            alias: alias_by_id
                .get(account_id)
                .cloned()
                .unwrap_or_default(),
            queue_id: queue_id.clone(),
            execution,
        });
    }
    Ok(DispatchResult {
        message_id,
        targets,
    })
}

/// Add a worker account (FLOWCHART.md §7). The alias is normalised to
/// lowercase; `auto` and `all` are reserved directives, not aliases.
/// New accounts start `sleeping` — they become usable once the user opens
/// the account view and signs in natively.
#[tauri::command]
fn create_account_cmd(
    state: State<'_, AppState>,
    alias: String,
    display_name: String,
    driver_id: String,
    network_mode: String,
) -> Result<Worker, String> {
    let alias = alias.trim().to_ascii_lowercase();
    if alias.is_empty()
        || alias.len() > 32
        || !alias
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err("Alias must be 1–32 characters: lowercase letters, digits, underscore".to_string());
    }
    if alias == "auto" || alias == "all" {
        return Err("@auto and @all are routing directives, not account aliases".to_string());
    }
    let display_name = display_name.trim().to_string();
    if display_name.is_empty() || display_name.len() > 64 {
        return Err("Display name must be 1–64 characters".to_string());
    }
    if network_mode != "direct" && network_mode != "tunnel" {
        return Err("Network mode must be direct or tunnel".to_string());
    }
    let db = lock_db(&state)?;
    if get_driver_detail(&db, &driver_id)
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Err(format!("No site driver named {driver_id}"));
    }
    let id = new_id("acc");
    let partition = partition_dir(&id);
    insert_worker(&db, &id, &alias, &display_name, &driver_id, &network_mode, &partition)
        .map_err(|e| {
            if e.to_string().contains("UNIQUE") {
                format!("Alias @{alias} is already taken")
            } else {
                e.to_string()
            }
        })?;
    get_worker(&db, &id)
        .map_err(|e| e.to_string())?
        .ok_or("Account was created but cannot be read back".to_string())
}

/// Change a worker's status. Sleeping a worker closes its account view.
#[tauri::command]
fn set_worker_status_cmd(
    state: State<'_, AppState>,
    account_id: String,
    status: String,
) -> Result<Worker, String> {
    {
        let db = lock_db(&state)?;
        update_worker_status(&db, &account_id, &status).map_err(|e| e.to_string())?;
    }
    if status == "sleeping" {
        let _ = worker_host::close_account_view(&state.webviews, &account_id);
    }
    let db = lock_db(&state)?;
    get_worker(&db, &account_id)
        .map_err(|e| e.to_string())?
        .ok_or("Worker no longer exists".to_string())
}

/// Open the account view (live provider webview in an isolated partition)
/// for one worker. A `sleeping` worker moves to `login_required`: the
/// account needs a native sign-in inside the view before it can run.
#[tauri::command]
fn open_account_view_cmd(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> Result<String, String> {
    let (worker, driver) = {
        let db = lock_db(&state)?;
        let worker = get_worker(&db, &account_id)
            .map_err(|e| e.to_string())?
            .ok_or("Worker no longer exists")?;
        let driver = get_driver_detail(&db, &worker.driver_id)
            .map_err(|e| e.to_string())?
            .ok_or("Worker driver no longer exists")?;
        (worker, driver)
    };
    let result = worker_host::open_account_view(&app, &state.webviews, &worker, &driver)?;
    if worker.status == "sleeping" {
        let db = lock_db(&state)?;
        let _ = update_worker_status(&db, &account_id, "login_required");
    }
    Ok(result)
}

#[tauri::command]
fn close_account_view_cmd(state: State<'_, AppState>, account_id: String) -> Result<(), String> {
    worker_host::close_account_view(&state.webviews, &account_id)
}

/// Completion observation from a worker webview's observer script
/// (DESIGN.md §3.4). The Rust `CompletionTracker` decides when the reply
/// is complete; on completion the inbound message is persisted, the queue
/// item is marked done, the worker returns to `idle`, and the next
/// pending job for that worker starts.
#[tauri::command]
fn worker_report_result(
    state: State<'_, AppState>,
    payload: ReportPayload,
) -> Result<ReportOutcome, String> {
    // Ignore observations for jobs that are not running (stale polls
    // after a crash recovery reset the item to pending).
    let is_running = {
        let db = lock_db(&state)?;
        let status: Option<String> = db
            .query_row(
                "SELECT status FROM worker_queue WHERE id = ?1",
                [&payload.queue_id],
                |row| row.get(0),
            )
            .ok();
        status.as_deref() == Some("running")
    };
    if !is_running {
        return Ok(ReportOutcome { completed: false });
    }
    let stability_ms = {
        let db = lock_db(&state)?;
        let worker = get_worker(&db, &payload.account_id)
            .map_err(|e| e.to_string())?
            .ok_or("Worker no longer exists")?;
        get_driver_detail(&db, &worker.driver_id)
            .map_err(|e| e.to_string())?
            .map(|d| d.stability_ms)
            .unwrap_or(2500)
    };
    let completed = {
        let mut trackers = state.trackers.lock().map_err(|e| e.to_string())?;
        let tracker = trackers
            .entry(payload.queue_id.clone())
            .or_insert_with(|| CompletionTracker::new(stability_ms));
        tracker.observe(
            &Observation {
                generating: payload.generating,
                text: payload.text.clone(),
                hrefs: payload.hrefs.clone(),
            },
            now_ms(),
        )
    };
    if completed {
        let urls = merge_extracted_urls(&payload.text, &payload.hrefs);
        {
            let db = lock_db(&state)?;
            complete_queue_item(&db, &payload.queue_id, &payload.text, &urls)
                .map_err(|e| e.to_string())?;
        }
        state
            .trackers
            .lock()
            .map_err(|e| e.to_string())?
            .remove(&payload.queue_id);
        // Start the next queued job for this worker, if its webview is open.
        let _ = try_execute_next(&state, &payload.account_id);
    }
    Ok(ReportOutcome { completed })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let path = db_path(app.handle());
            let conn = open_db(&path).expect("open relaydesk.db");
            apply_migrations(&conn).expect("apply migrations/001_init.sql");
            let (queue_reset, workers_reset) =
                crash_recovery(&conn).expect("crash recovery");
            if queue_reset > 0 || workers_reset > 0 {
                eprintln!(
                    "RelayDesk crash recovery: reset {queue_reset} queued rows, {workers_reset} workers"
                );
            }
            app.manage(AppState {
                db: Mutex::new(conn),
                db_path: path.to_string_lossy().into_owned(),
                queue_reset,
                workers_reset,
                webviews: WorkerWebviews::new(HashMap::new()),
                trackers: Mutex::new(HashMap::new()),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_health,
            list_threads_cmd,
            list_workers_cmd,
            list_site_drivers_cmd,
            list_messages_cmd,
            list_queue_cmd,
            dispatch_cmd,
            create_account_cmd,
            set_worker_status_cmd,
            open_account_view_cmd,
            close_account_view_cmd,
            worker_report_result
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
