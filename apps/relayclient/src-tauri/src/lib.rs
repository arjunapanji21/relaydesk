// RelayClient — Tauri v2 Mobile thin client (M5, DESIGN.md §1.4, §5.5,
// PRD §4, DATABASE.md §6).
//
// The Rust side owns exactly two things:
// * The offline SQLite cache (`relayclient_cache.db`, relay-core
//   `client_cache`): paired hosts, cached threads/messages, the
//   pending-upload queue. The WebSocket bridge itself runs in
//   TypeScript (packages/shared/src/bridgeClient.ts).
// * The device-token store: one `0600` file per host under
//   `tokens/<host_id>.token` in the app data dir.
//
// Token storage honesty: DATABASE.md §6 says the token lives in the
// OS Keychain (iOS) / Keystore (Android). There is no `keyring` crate
// in the offline cargo cache, so this build stores the token in a
// `0600` file instead — readable only by the app's own user — and
// says so. On a real device build this must be replaced with the
// platform keychain/keystore binding; the file store is a dev
// fallback, not a shipped secret store. The token is never logged.
//
// Mobile init honesty: `cargo tauri android init` / `cargo tauri ios
// init` (which generate `src-tauri/gen/android` and `gen/apple`)
// cannot run on this machine — no Android SDK, no Xcode — so the
// `gen/` projects do not exist yet and no .apk/.ipa was built here.
// See apps/relayclient/README.md for the init + CI steps.

use std::path::PathBuf;
use std::sync::Mutex;

use relay_core::{
    apply_client_cache_schema, apply_snapshot, cache_stats, list_cached_messages,
    list_cached_threads, list_hosts, mark_message_failed, mark_message_synced,
    open_client_cache, queue_pending_message, upsert_host,
    BridgeMessage, CacheStats, CachedMessage, PairedHost, Thread,
};
use rusqlite::Connection;
use tauri::{AppHandle, Manager, State};

struct ClientState {
    db: Mutex<Connection>,
    db_path: String,
}

fn cache_path(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .expect("app data dir resolves")
        .join("relayclient_cache.db")
}

fn token_path(app: &AppHandle, host_id: &str) -> PathBuf {
    app.path()
        .app_data_dir()
        .expect("app data dir resolves")
        .join("tokens")
        .join(format!("{host_id}.token"))
}

fn lock_db<'a>(state: &'a ClientState) -> Result<std::sync::MutexGuard<'a, Connection>, String> {
    state.db.lock().map_err(|e| e.to_string())
}

#[tauri::command]
fn list_hosts_cmd(state: State<'_, ClientState>) -> Result<Vec<PairedHost>, String> {
    let db = lock_db(&state)?;
    list_hosts(&db).map_err(|e| e.to_string())
}

#[tauri::command]
fn upsert_host_cmd(
    state: State<'_, ClientState>,
    host_id: String,
    host_name: String,
    lan_endpoint: Option<String>,
    tailscale_endpoint: Option<String>,
) -> Result<(), String> {
    let db = lock_db(&state)?;
    upsert_host(
        &db,
        &host_id,
        &host_name,
        lan_endpoint.as_deref(),
        tailscale_endpoint.as_deref(),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_cached_threads_cmd(
    state: State<'_, ClientState>,
    host_id: String,
) -> Result<Vec<Thread>, String> {
    let db = lock_db(&state)?;
    list_cached_threads(&db, &host_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn list_cached_messages_cmd(
    state: State<'_, ClientState>,
    thread_id: String,
) -> Result<Vec<CachedMessage>, String> {
    let db = lock_db(&state)?;
    list_cached_messages(&db, &thread_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn cache_stats_cmd(state: State<'_, ClientState>, host_id: String) -> Result<CacheStats, String> {
    let db = lock_db(&state)?;
    cache_stats(&db, &host_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn queue_pending_message_cmd(
    state: State<'_, ClientState>,
    thread_id: String,
    client_msg_id: String,
    raw_text: String,
) -> Result<String, String> {
    let db = lock_db(&state)?;
    queue_pending_message(&db, &thread_id, &client_msg_id, &raw_text)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn mark_message_synced_cmd(
    state: State<'_, ClientState>,
    client_msg_id: String,
    server_msg_id: String,
) -> Result<bool, String> {
    let db = lock_db(&state)?;
    mark_message_synced(&db, &client_msg_id, &server_msg_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn mark_message_failed_cmd(
    state: State<'_, ClientState>,
    client_msg_id: String,
) -> Result<bool, String> {
    let db = lock_db(&state)?;
    mark_message_failed(&db, &client_msg_id).map_err(|e| e.to_string())
}

/// Apply a bridge `sync.snapshot` (or a single `chat.message` wrapped
/// in a snapshot-shaped envelope by the TS side) to the cache.
/// `pending_uploads` is exposed for the UI's queued-count badge via
/// `cache_stats_cmd`; this command only applies snapshots.
#[tauri::command]
fn apply_snapshot_cmd(
    state: State<'_, ClientState>,
    host_id: String,
    snapshot_json: String,
) -> Result<(), String> {
    let snapshot: BridgeMessage =
        serde_json::from_str(&snapshot_json).map_err(|e| e.to_string())?;
    let db = lock_db(&state)?;
    apply_snapshot(&db, &host_id, &snapshot).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn store_device_token_cmd(
    app: AppHandle,
    host_id: String,
    token: String,
) -> Result<(), String> {
    // Dev fallback for the OS Keychain / Keystore (see the module
    // docs). The file is created with owner-only permissions.
    let path = token_path(&app, &host_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&path, token.as_bytes()).map_err(|e| e.to_string())?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&path, token.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn load_device_token_cmd(app: AppHandle, host_id: String) -> Result<Option<String>, String> {
    let path = token_path(&app, &host_id);
    match std::fs::read_to_string(&path) {
        Ok(token) => Ok(Some(token)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
fn clear_device_token_cmd(app: AppHandle, host_id: String) -> Result<(), String> {
    let path = token_path(&app, &host_id);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
fn client_cache_path_cmd(state: State<'_, ClientState>) -> Result<String, String> {
    Ok(state.db_path.clone())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let path = cache_path(app.handle());
            let conn = open_client_cache(&path).expect("open relayclient_cache.db");
            apply_client_cache_schema(&conn).expect("apply client cache schema");
            app.manage(ClientState {
                db: Mutex::new(conn),
                db_path: path.to_string_lossy().into_owned(),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_hosts_cmd,
            upsert_host_cmd,
            list_cached_threads_cmd,
            list_cached_messages_cmd,
            cache_stats_cmd,
            queue_pending_message_cmd,
            mark_message_synced_cmd,
            mark_message_failed_cmd,
            apply_snapshot_cmd,
            store_device_token_cmd,
            load_device_token_cmd,
            clear_device_token_cmd,
            client_cache_path_cmd
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
