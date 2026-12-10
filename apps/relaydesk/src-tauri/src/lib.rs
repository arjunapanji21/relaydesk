// RelayDesk — Tauri v2 desktop host, M1 core shell + database.
// M1 scope only: app health, thread/worker/driver reads, SQLite setup with
// crash recovery. No worker webviews, no tunnel, no bridge (M2–M4).

use std::sync::Mutex;

use relay_core::{apply_migrations, crash_recovery, list_site_drivers, list_threads, list_workers, open_db, SiteDriver, Thread, Worker};
use rusqlite::Connection;
use serde::Serialize;
use tauri::{Manager, State};

struct AppState {
    db: Mutex<Connection>,
    db_path: String,
    queue_reset: usize,
    workers_reset: usize,
}

#[derive(Debug, Serialize)]
struct Health {
    ok: bool,
    version: String,
    db_path: String,
    queue_reset: usize,
    workers_reset: usize,
}

fn db_path(app: &tauri::AppHandle) -> std::path::PathBuf {
    app.path()
        .app_data_dir()
        .expect("app data dir resolves")
        .join("relaydesk.db")
}

#[tauri::command]
fn app_health(state: State<'_, AppState>) -> Result<Health, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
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
    let db = state.db.lock().map_err(|e| e.to_string())?;
    list_threads(&db).map_err(|e| e.to_string())
}

#[tauri::command]
fn list_workers_cmd(state: State<'_, AppState>) -> Result<Vec<Worker>, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    list_workers(&db).map_err(|e| e.to_string())
}

#[tauri::command]
fn list_site_drivers_cmd(state: State<'_, AppState>) -> Result<Vec<SiteDriver>, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    list_site_drivers(&db).map_err(|e| e.to_string())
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
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_health,
            list_threads_cmd,
            list_workers_cmd,
            list_site_drivers_cmd
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
