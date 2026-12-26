// RelayDesk — Tauri v2 desktop host, M1 core shell + M2 workers & @mention relay + M3 split-tunnel & guards + M4 browser & bridge.
// M1: app health, thread/worker/driver reads, SQLite setup with crash recovery.
// M2: @mention dispatch (router + persistent FIFO queue), worker account
// onboarding, account-view webviews (isolated partitions), and the
// completion-report callback the observer script invokes.
// M3: tunnel profile CRUD, wireproxy sidecar start/stop, fail-closed
// kill switch, per-account routing, pre-flight geo guard, Smart
// Auto-Bypass proxy (loopback, started in setup), and tunnel-aware
// account views (SOCKS5 proxy + guard scripts).
// M4: built-in multi-tab browser (isolated per-mode partitions, per-tab
// network pill, + Bypass Domain) and the Axum-compatible HTTP +
// WebSocket bridge on 127.0.0.1:47821 (QR pairing, paired devices,
// real-time broadcast of chat/worker state). The bridge wire server
// lives in relay-core (no axum in the offline cache) and binds
// loopback only; see bridge.rs and bridge_host.rs.
// M5: opt-in LAN bridge bind (one explicit address, never 0.0.0.0,
// applies on restart) and the visual element picker (overlay injected
// into the account view, picks come back through the worker-scoped
// `picker_element_picked` command). RelayClient itself lives in
// apps/relayclient/ and talks to the bridge over HTTP + WebSocket.

mod bridge_host;
mod browser_host;
mod tunnel_host;
mod worker_host;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use relay_core::{
    add_bypass_domain, apply_custom_selectors, bind_smart_proxy, complete_queue_item,
    create_thread, delete_thread, delete_tunnel_profile, encrypt_profile_secret,
    enqueue_dispatch, fail_queue_item,
    get_custom_selectors, get_driver_detail, get_setting, get_tunnel_profile, get_worker,
    insert_dispatch_diag, insert_tunnel_profile, insert_worker, list_bypass_domains,
    list_dispatch_diags, list_messages, list_queue, list_site_drivers, list_threads,
    list_tunnel_profiles, list_worker_infos, list_worker_routing, list_workers,
    mark_thread_read, merge_extracted_urls, new_id, now_ms, parse_mention, parse_proxy_url,
    parse_wireguard_conf, remove_bypass_domain, rename_thread, requeue_for_retry,
    reset_tunnel_profiles, resolve_targets, save_custom_selectors, search_messages,
    serve_smart_proxy, set_default_tunnel_profile, set_setting, set_worker_health,
    set_worker_routing, sha256_hex, tab_proxy_url, update_driver_stability,
    update_worker_display_name_auto, update_worker_status, validate_profile, BrowserTab, BypassDomain, CompletionTracker,
    CustomSelectors, DispatchDiag, ElementInfo, Message, Observation, PickerSession,
    PickerStep, QueueItem, SiteDriver, SiteDriverDetail, SmartProxyState, Thread,
    TunnelProfile, Worker, WorkerRouting,
};
use relay_core::{
    apply_migrations, crash_recovery, create_browser_tab, delete_browser_tab,
    get_browser_tab, list_browser_tabs, open_db, partition_dir,
    set_active_browser_tab, set_browser_tab_mode, update_browser_tab_url,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use bridge_host::{
    bridge_bind_settings, broadcast_all_worker_status, broadcast_chat_message,
    broadcast_worker_status, candidate_lan_endpoints, candidate_lan_ips,
    generate_pairing_code as bridge_generate_pairing_code, paired_device_views,
    revoke_paired_device, set_bridge_bind_mode, BridgeRuntime, BridgeStatusView,
    PairingCodeView,
};
use browser_host::{BrowserViewport, BrowserWebviews};
use tunnel_host::{GuardDecision, TunnelRuntime, TunnelSession, TunnelStatusView};
use worker_host::{AccountViewBounds, WorkerWebviews};

struct AppState {
    db: Mutex<Connection>,
    db_path: String,
    queue_reset: usize,
    workers_reset: usize,
    /// Live worker webviews, keyed by account id (worker_host.rs).
    webviews: WorkerWebviews,
    /// Live browser-tab webviews, keyed by tab id (browser_host.rs).
    browser_webviews: BrowserWebviews,
    /// In-flight completion trackers, keyed by queue item id, with the
    /// epoch-ms the job started (reply timeout).
    trackers: Mutex<HashMap<String, (CompletionTracker, i64)>>,
    /// App handle captured at setup, so background paths (dispatch,
    /// login poller) can spawn hidden worker webviews without a
    /// command context.
    app_handle: Mutex<Option<AppHandle>>,
    /// Live tunnel runtime: sidecar child, session, kill switch,
    /// Smart proxy state (tunnel_host.rs).
    tunnel: TunnelRuntime,
    /// Mobile bridge runtime: HTTP + WebSocket server on 127.0.0.1:47821
    /// (bridge_host.rs). `None` state when disabled or bind failed.
    /// M5: binds one LAN address instead when LAN mode is opted in.
    bridge: BridgeRuntime,
    /// In-progress visual element picker sessions, keyed by account id
    /// (M5, DESIGN.md §3.5). Picks live here until the user saves
    /// them — nothing is written to SQLite before that.
    picker: Mutex<HashMap<String, PickerSession>>,
    /// Last injection diagnostic per account, reported by the inject
    /// script itself (input found, submit action, composer cleared).
    /// Shown in the account drawer so a stuck `running` job explains
    /// itself instead of leaving the user guessing.
    diag: Mutex<HashMap<String, WorkerDiag>>,
    /// Consecutive selector-health probe misses per account; three
    /// misses (about 6s of polling) flip the badge to needs_calibration
    /// so a still-loading page never flaps the badge.
    health_misses: Mutex<HashMap<String, u32>>,
}

/// Injection diagnostic for one worker (see `worker_report_diag`).
#[derive(Debug, Clone, Serialize)]
struct WorkerDiag {
    queue_id: String,
    input_found: bool,
    submit_action: String,
    composer_cleared: bool,
    detail: String,
    at_ms: i64,
}

#[derive(Debug, Deserialize)]
struct DiagPayload {
    account_id: String,
    queue_id: String,
    input_found: bool,
    submit_action: String,
    composer_cleared: bool,
    #[serde(default)]
    detail: String,
}

/// The driver a worker actually runs: built-in selectors overlaid
/// with the account's calibrated custom selectors, when present.
/// Before 2026-12-15 calibration was saved and displayed but never
/// applied, so inject/observer/login-probe always used the built-in
/// selectors no matter what the user picked.
fn effective_driver(db: &Connection, worker: &Worker) -> Option<SiteDriverDetail> {
    let mut driver = get_driver_detail(db, &worker.driver_id).ok().flatten()?;
    if let Ok(Some(custom)) = get_custom_selectors(db, &worker.id) {
        apply_custom_selectors(&mut driver, &custom);
    }
    Some(driver)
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
    #[serde(default)]
    images: Vec<String>,
    #[serde(default)]
    message_count: usize,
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

fn lock_db<'a>(state: &'a AppState) -> Result<std::sync::MutexGuard<'a, Connection>, String> {
    state.db.lock().map_err(|e| e.to_string())
}

/// The live tunnel SOCKS5 address (`127.0.0.1:<wg_port>`) for a tab or
/// worker whose profile has a live session, or `None` when the tunnel
/// is not connected. The `socks5://` prefix is stripped: the browser
/// tab proxy decision (`tab_proxy_url`) takes the bare address.
fn tunnel_socks_addr(state: &AppState, profile_id: Option<&str>) -> Option<String> {
    let profile_id = profile_id?;
    state
        .tunnel
        .proxy_url_for_profile(profile_id)
        .and_then(|url| url.strip_prefix("socks5://").map(str::to_string))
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
        ok: tables >= 12,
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

/// What `ensure_worker_webview` found or did.
enum WebviewReady {
    /// A live webview already existed (drawer or background).
    Existed,
    /// A hidden background webview was just spawned; its page is
    /// still loading, so execution waits for the login probe to
    /// observe the signed-in chat input.
    Spawned,
    /// No webview could be provided (no app handle yet, tunnel
    /// worker without a live tunnel, …).
    Unavailable,
}

/// Make sure a worker has a live webview, spawning a hidden background
/// one when needed. This is what lets a signed-in worker execute
/// queued jobs with the account drawer closed — before the
/// 2026-12-14 fix, closing the drawer destroyed the webview and
/// prompts queued forever.
fn ensure_worker_webview(state: &AppState, account_id: &str) -> WebviewReady {
    let exists = state
        .webviews
        .lock()
        .map(|m| m.contains_key(account_id))
        .unwrap_or(false);
    if exists {
        return WebviewReady::Existed;
    }
    let app = match state.app_handle.lock() {
        Ok(guard) => guard.clone(),
        Err(_) => None,
    };
    let Some(app) = app else {
        return WebviewReady::Unavailable;
    };
    let (worker, driver, proxy_url, block_heavy_media) = {
        let Ok(db) = lock_db(state) else {
            return WebviewReady::Unavailable;
        };
        let Ok(Some(worker)) = get_worker(&db, account_id) else {
            return WebviewReady::Unavailable;
        };
        let Some(driver) = effective_driver(&db, &worker) else {
            return WebviewReady::Unavailable;
        };
        let routing = list_worker_routing(&db).unwrap_or_default();
        let route = routing.iter().find(|w| w.account_id == account_id);
        let proxy_url = route
            .and_then(|r| r.tunnel_profile_id.as_deref())
            .and_then(|profile_id| state.tunnel.proxy_url_for_profile(profile_id));
        let block_heavy_media = route.map(|r| r.block_heavy_media).unwrap_or(true);
        (worker, driver, proxy_url, block_heavy_media)
    };
    match worker_host::open_account_view_hidden(
        &app,
        &state.webviews,
        &worker,
        &driver,
        proxy_url.as_deref(),
        block_heavy_media,
    ) {
        Ok(result) => {
            if result == "opened" {
                spawn_login_state_poller(app, account_id.to_string());
                WebviewReady::Spawned
            } else {
                WebviewReady::Existed
            }
        }
        Err(e) => {
            eprintln!("RelayDesk background webview for {account_id} unavailable: {e}");
            WebviewReady::Unavailable
        }
    }
}

/// Try to start the oldest pending job for one worker, if the worker
/// is signed in (`idle`). The worker's webview is spawned hidden in
/// the background when it does not exist yet, so the account drawer
/// does not need to be open. Returns the started queue id, or `None`
/// when nothing could start (not signed in, page still loading,
/// already running, or nothing pending). An injection failure cancels
/// that queue item so it never blocks the FIFO.
///
/// The `idle` gate matters: injecting into a provider sign-in page
/// would type the prompt into the wrong form. A `login_required`
/// worker's jobs stay `pending` until the login probe (or the manual
/// "Mark as signed in") flips it to `idle`, which re-enters here.
fn try_execute_next(
    state: &AppState,
    account_id: &str,
) -> Result<Option<String>, String> {
    {
        let db = lock_db(state)?;
        let worker = get_worker(&db, account_id).map_err(|e| e.to_string())?;
        match worker {
            Some(w) if w.status == "idle" => {}
            _ => return Ok(None),
        }
    }
    match ensure_worker_webview(state, account_id) {
        WebviewReady::Existed => {}
        // Just spawned (page loading) or unavailable: the login probe
        // re-enters here once the signed-in input is observed.
        WebviewReady::Spawned | WebviewReady::Unavailable => return Ok(None),
    }
    let item = {
        let db = lock_db(&state)?;
        relay_core::pop_next_pending(&db, account_id).map_err(|e| e.to_string())?
    };
    let Some(item) = item else {
        return Ok(None);
    };
    // M3 pre-flight guard (FR-GUARD-01–03): a tunnel worker whose tunnel
    // is down, whose kill switch tripped, or whose exit country does not
    // match must not inject. The item is failed with the guard reason so
    // the FIFO stays clean; the message text is persisted, so the user
    // can re-send after fixing the tunnel.
    let guard = {
        let db = lock_db(&state)?;
        state.tunnel.guard_allows(&db, account_id)
    };
    if let Ok(GuardDecision::Blocked { reason, message }) = guard {
        let db = lock_db(&state)?;
        let _ = fail_queue_item(&db, &item.id, reason);
        eprintln!("RelayDesk dispatch blocked for {account_id}: {message}");
        return Ok(None);
    }
    let driver = {
        let db = lock_db(&state)?;
        let worker = get_worker(&db, account_id)
            .map_err(|e| e.to_string())?
            .ok_or("Worker no longer exists")?;
        effective_driver(&db, &worker).ok_or("Worker driver no longer exists")?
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

/// Shared dispatch path (FLOWCHART.md §3): used by the desktop composer
/// (`dispatch_cmd`) and by the bridge inbound loop for RelayClient
/// `chat.send` (M4, bridge_host.rs). `source_device_id` is the paired
/// device the message came from, or `None` for desktop submissions.
pub(crate) fn dispatch_text(
    state: &AppState,
    thread_id: &str,
    raw_text: &str,
    source_device_id: Option<&str>,
) -> Result<DispatchResult, String> {
    let parsed = parse_mention(raw_text).map_err(|e| e.to_string())?;
    let (infos, alias_by_id) = {
        let db = lock_db(state)?;
        let infos = list_worker_infos(&db).map_err(|e| e.to_string())?;
        let aliases: HashMap<String, String> = infos
            .iter()
            .map(|w| (w.id.clone(), w.alias.clone()))
            .collect();
        (infos, aliases)
    };
    let target_ids = resolve_targets(&parsed, &infos).map_err(|e| e.to_string())?;
    let (message_id, queue_ids) = {
        let mut db = lock_db(state)?;
        enqueue_dispatch(
            &mut db,
            thread_id,
            raw_text,
            &parsed.directive,
            &parsed.prompt,
            &target_ids,
            source_device_id,
        )
        .map_err(|e| e.to_string())?
    };
    let mut targets = Vec::with_capacity(target_ids.len());
    for (account_id, queue_id) in target_ids.iter().zip(queue_ids.iter()) {
        // M3 pre-flight guard, checked before any execution attempt so
        // the caller learns the exact block reason.
        let guard = {
            let db = lock_db(state)?;
            state.tunnel.guard_allows(&db, account_id)
        };
        if let Ok(GuardDecision::Blocked { reason, .. }) = guard {
            {
                let db = lock_db(state)?;
                let _ = fail_queue_item(&db, queue_id, reason);
            }
            targets.push(DispatchTarget {
                account_id: account_id.clone(),
                alias: alias_by_id
                    .get(account_id)
                    .cloned()
                    .unwrap_or_default(),
                queue_id: queue_id.clone(),
                execution: format!("blocked_{reason}"),
            });
            continue;
        }
        let execution = match try_execute_next(state, account_id) {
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

/// Dispatch a submitted `@mention` message (FLOWCHART.md §3):
/// parse, resolve targets, persist the outbound message + queue rows,
/// then start execution on any target whose webview is already open.
/// Targets without an open webview stay `pending` — the UI explains the
/// worker needs its account view opened and the user signed in.
#[tauri::command]
fn dispatch_cmd(
    app: AppHandle,
    state: State<'_, AppState>,
    thread_id: String,
    raw_text: String,
) -> Result<DispatchResult, String> {
    let result = dispatch_text(&state, &thread_id, &raw_text, None)?;
    // M4: a connected RelayClient sees the workers go busy immediately.
    for target in &result.targets {
        broadcast_worker_status(&app, &target.account_id);
    }
    Ok(result)
}

/// The completed inbound message for one queue item, if it exists.
/// Used to broadcast `chat.message` to paired devices on completion.
fn message_for_queue(db: &Connection, queue_id: &str) -> Option<Message> {
    db.query_row(
        "SELECT m.id, m.thread_id, m.direction, m.sender_alias, m.target_directive, \
         m.content_text, m.extracted_urls_json, m.status, m.error_reason, m.created_at, m.completed_at, m.images_json \
         FROM messages m JOIN worker_queue q ON q.message_id = m.id WHERE q.id = ?1",
        [queue_id],
        |row| {
            let urls_json: String = row.get(6)?;
            let extracted_urls: Vec<relay_core::ExtractedUrl> =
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
        },
    )
    .ok()
}

/// Add a worker account (FLOWCHART.md §7). The alias is normalised to
/// lowercase; `auto` and `all` are reserved directives, not aliases.
/// New accounts start `sleeping` — they become usable once the user opens
/// the account view and signs in natively.
/// M3: `network_mode = "tunnel"` requires a `tunnel_profile_id`; the
/// routing is validated through `set_worker_routing`, which refuses a
/// tunnel mode without a profile.
#[tauri::command]
fn create_account_cmd(
    state: State<'_, AppState>,
    alias: String,
    display_name: String,
    driver_id: String,
    network_mode: String,
    tunnel_profile_id: Option<String>,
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
    // Display name is optional (2026-12-26): empty means "extract the
    // agent name from the signed-in page automatically".
    let display_name = display_name.trim().to_string();
    if display_name.chars().count() > 64 {
        return Err("Display name must be at most 64 characters".to_string());
    }
    if network_mode != "direct" && network_mode != "tunnel" {
        return Err("Network mode must be direct or tunnel".to_string());
    }
    if network_mode == "tunnel" && tunnel_profile_id.as_deref().unwrap_or("").is_empty() {
        return Err("A tunnel worker needs a tunnel profile — pick one in the Tunnel view first".to_string());
    }
    let db = lock_db(&state)?;
    if get_driver_detail(&db, &driver_id)
        .map_err(|e| e.to_string())?
        .is_none()
    {
        return Err(format!("No site driver named {driver_id}"));
    }
    if let Some(profile_id) = tunnel_profile_id.as_deref() {
        if get_tunnel_profile(&db, profile_id)
            .map_err(|e| e.to_string())?
            .is_none()
        {
            return Err(format!("No tunnel profile named {profile_id}"));
        }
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
    if network_mode == "tunnel" {
        set_worker_routing(
            &db,
            &id,
            "tunnel",
            tunnel_profile_id.as_deref(),
            true,
            true,
        )
        .map_err(|e| e.to_string())?;
    }
    get_worker(&db, &id)
        .map_err(|e| e.to_string())?
        .ok_or("Account was created but cannot be read back".to_string())
}

/// Change a worker's status. Sleeping a worker closes its account view.
#[tauri::command]
fn set_worker_status_cmd(
    app: AppHandle,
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
    // M4: paired devices see the status change immediately.
    broadcast_worker_status(&app, &account_id);
    if status == "idle" {
        // Marking signed in (or waking) must release queued jobs —
        // without this they would wait for the next dispatch.
        let _ = try_execute_next(&state, &account_id);
    }
    let db = lock_db(&state)?;
    get_worker(&db, &account_id)
        .map_err(|e| e.to_string())?
        .ok_or("Worker no longer exists".to_string())
}

/// Open the account view (live provider webview in an isolated partition)
/// for one worker, at the bounds the React drawer reports for its
/// placeholder rect (the drawer keeps its control panel above the
/// provider page). A `sleeping` worker moves to `login_required`: the
/// account needs a native sign-in inside the view before it can run.
/// M3: tunnel workers get the live SOCKS5 proxy URL and the tunnel guard
/// script; direct workers get the host-default guard. A tunnel worker
/// whose tunnel is not connected is refused (fail-closed) instead of
/// loading over Direct.
///
/// Opening the view also starts the login-state poller: every two
/// seconds the provider page is probed for the chat input (signed in)
/// or a password field (sign-in form), so a completed sign-in flips
/// the worker to `idle` and releases queued jobs without the user
/// having to press anything.
#[tauri::command]
fn open_account_view_cmd(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    bounds: ViewportArgs,
) -> Result<String, String> {
    let (worker, driver, proxy_url, block_heavy_media) = {
        let db = lock_db(&state)?;
        let worker = get_worker(&db, &account_id)
            .map_err(|e| e.to_string())?
            .ok_or("Worker no longer exists")?;
        let driver =
            effective_driver(&db, &worker).ok_or("Worker driver no longer exists")?;
        let routing = list_worker_routing(&db).map_err(|e| e.to_string())?;
        let route = routing.iter().find(|w| w.account_id == account_id);
        let proxy_url = route
            .and_then(|r| r.tunnel_profile_id.as_deref())
            .and_then(|profile_id| state.tunnel.proxy_url_for_profile(profile_id));
        let block_heavy_media = route.map(|r| r.block_heavy_media).unwrap_or(true);
        (worker, driver, proxy_url, block_heavy_media)
    };
    let bounds: AccountViewBounds = bounds.into();
    let result = worker_host::open_account_view(
        &app,
        &state.webviews,
        &worker,
        &driver,
        proxy_url.as_deref(),
        block_heavy_media,
        &bounds,
    )?;
    if worker.status == "sleeping" {
        let db = lock_db(&state)?;
        let _ = update_worker_status(&db, &account_id, "login_required");
        broadcast_worker_status(&app, &account_id);
    }
    if result == "opened" {
        spawn_login_state_poller(app.clone(), account_id.clone());
    }
    // Reopening the view of an already signed-in worker releases any
    // jobs queued while it was closed.
    let _ = try_execute_next(&state, &account_id);
    Ok(result)
}

/// Poll one open account view's login state until it closes. The probe
/// script reports through `worker_report_login_state`; this loop only
/// evals it. Stops by itself when the webview is gone.
fn spawn_login_state_poller(app: AppHandle, account_id: String) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let state = app.state::<AppState>();
            let driver = {
                let Ok(db) = state.db.lock() else {
                    return;
                };
                let Ok(Some(worker)) = get_worker(&db, &account_id) else {
                    return;
                };
                match effective_driver(&db, &worker) {
                    Some(driver) => driver,
                    None => return,
                }
            };
            if !worker_host::probe_login_state(&state.webviews, &account_id, &driver) {
                return;
            }
        }
    });
}

#[derive(Debug, Deserialize)]
struct LoginStatePayload {
    account_id: String,
    signed_in: bool,
    login_form: bool,
    #[serde(default)]
    input_found: bool,
    #[serde(default)]
    message_count: usize,
    #[serde(default)]
    manual: bool,
    /// Agent/account name extracted from the signed-in page, if found.
    #[serde(default)]
    display_name: Option<String>,
}

/// Login-state observation from a worker webview's probe script.
/// Transitions on strong signals only:
///
/// * `login_required` + chat input present → `idle`, queued jobs run;
/// * `idle` + password field present → `login_required` (the session
///   expired or was signed out inside the view).
///
/// A still-loading page reports neither signal and changes nothing.
/// Same caller-label verification as `worker_report_result`.
#[tauri::command]
fn worker_report_login_state(
    app: AppHandle,
    webview: tauri::Webview,
    state: State<'_, AppState>,
    payload: LoginStatePayload,
) -> Result<(), String> {
    if webview.label() != format!("worker-{}", payload.account_id) {
        return Err(
            "worker_report_login_state may only be called from that worker's account view"
                .to_string(),
        );
    }
    let next_status = {
        let db = lock_db(&state)?;
        let worker = get_worker(&db, &payload.account_id)
            .map_err(|e| e.to_string())?
            .ok_or("Worker no longer exists")?;
        let next = match (worker.status.as_str(), payload.signed_in, payload.login_form) {
            ("login_required", true, false) => Some("idle"),
            ("idle", _, true) => Some("login_required"),
            _ => None,
        };
        if let Some(status) = next {
            update_worker_status(&db, &payload.account_id, status)
                .map_err(|e| e.to_string())?;
        }
        next
    };
    if next_status.is_some() {
        broadcast_worker_status(&app, &payload.account_id);
    }
    // Selector health (2026-12-17): input present = ok; login form =
    // login; input missing without a login form for 3 consecutive
    // probes (or one manual check) = needs_calibration.
    {
        let db = lock_db(&state)?;
        if payload.login_form {
            let _ = set_worker_health(&db, &payload.account_id, "login", "Formulir masuk terdeteksi");
            if let Ok(mut m) = state.health_misses.lock() { m.insert(payload.account_id.clone(), 0); }
        } else if payload.input_found {
            let detail = format!("Input ditemukan, {} bubble balasan terbaca", payload.message_count);
            let _ = set_worker_health(&db, &payload.account_id, "ok", &detail);
            if let Ok(mut m) = state.health_misses.lock() { m.insert(payload.account_id.clone(), 0); }
        } else {
            let misses = {
                let mut m = state.health_misses.lock().map_err(|e| e.to_string())?;
                let v = m.entry(payload.account_id.clone()).or_insert(0);
                *v += 1;
                *v
            };
            if payload.manual || misses >= 3 {
                let _ = set_worker_health(&db, &payload.account_id, "needs_calibration",
                    "Kotak input tidak ditemukan — selector mungkin berubah, kalibrasi ulang");
            }
        }
    }
    if payload.signed_in && !payload.login_form {
        // Auto display name: fill from the page unless the user typed
        // one manually (never overwritten — see migration 006).
        if let Some(name) = payload.display_name.as_deref() {
            let db = lock_db(&state)?;
            if update_worker_display_name_auto(&db, &payload.account_id, name)
                .unwrap_or(false)
            {
                broadcast_worker_status(&app, &payload.account_id);
            }
        }
        // Signed-in page observed: release queued jobs. This also
        // covers a just-spawned background webview whose worker was
        // already `idle` (no status transition) — execution waited
        // for the page to load and prove the session.
        let _ = try_execute_next(&state, &payload.account_id);
    }
    Ok(())
}

/// Reposition an open account view to the bounds the React drawer
/// reports (window resize, control panel height change).
#[tauri::command]
fn set_account_view_bounds_cmd(
    state: State<'_, AppState>,
    account_id: String,
    bounds: ViewportArgs,
) -> Result<(), String> {
    worker_host::set_account_view_bounds(&state.webviews, &account_id, &bounds.into())
}

/// Hide the account view (drawer close). The webview stays alive in
/// the background so the worker keeps executing queued jobs; putting
/// the worker to sleep is what destroys it.
#[tauri::command]
fn close_account_view_cmd(state: State<'_, AppState>, account_id: String) -> Result<(), String> {
    worker_host::hide_account_view(&state.webviews, &account_id)
}

/// Injection diagnostic from a worker webview's inject script:
/// whether the chat input was found, how submission was attempted
/// (`clicked-selector` | `clicked-heuristic` | `enter`, each possibly
/// suffixed `-retry`, or `input-not-found`), and whether the composer
/// cleared afterwards. Stored per account for the drawer; also logged.
/// Same caller-label verification as `worker_report_result`.
#[tauri::command]
fn worker_report_diag(
    webview: tauri::Webview,
    state: State<'_, AppState>,
    payload: DiagPayload,
) -> Result<(), String> {
    if webview.label() != format!("worker-{}", payload.account_id) {
        return Err(
            "worker_report_diag may only be called from that worker's account view".to_string(),
        );
    }
    eprintln!(
        "RelayDesk inject diag for {} (queue {}): input_found={} action={} composer_cleared={} {}",
        payload.account_id,
        payload.queue_id,
        payload.input_found,
        payload.submit_action,
        payload.composer_cleared,
        payload.detail
    );
    let diag = WorkerDiag {
        queue_id: payload.queue_id.clone(),
        input_found: payload.input_found,
        submit_action: payload.submit_action.clone(),
        composer_cleared: payload.composer_cleared,
        detail: payload.detail.clone(),
        at_ms: now_ms(),
    };
    {
        let db = lock_db(&state)?;
        let _ = insert_dispatch_diag(&db, &DispatchDiag {
            id: new_id("diag"),
            account_id: payload.account_id.clone(),
            queue_id: payload.queue_id,
            input_found: payload.input_found,
            submit_action: payload.submit_action,
            composer_cleared: payload.composer_cleared,
            detail: payload.detail,
            created_at: diag.at_ms,
        });
    }
    state.diag.lock().map_err(|e| e.to_string())?.insert(payload.account_id, diag);
    Ok(())
}

/// Last injection diagnostic for one worker, if any this session.
#[tauri::command]
fn get_worker_diag_cmd(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Option<WorkerDiag>, String> {
    Ok(state
        .diag
        .lock()
        .map_err(|e| e.to_string())?
        .get(&account_id)
        .cloned())
}

/// Cancel one queued job (pending or running) from the drawer. A
/// running job's observer keeps polling but Rust ignores reports for
/// non-running items, and its tracker is dropped here. The worker
/// returns to `idle` (unless it must sign in again) and the next
/// pending job starts, so one stuck job can no longer block the FIFO
/// until the reply timeout.
#[tauri::command]
fn cancel_queue_item_cmd(
    app: AppHandle,
    state: State<'_, AppState>,
    queue_id: String,
) -> Result<(), String> {
    let account_id = {
        let db = lock_db(&state)?;
        let account_id: Option<String> = db
            .query_row(
                "SELECT account_id FROM worker_queue WHERE id = ?1 \
                 AND status IN ('pending', 'running')",
                rusqlite::params![queue_id],
                |row| row.get(0),
            )
            .ok();
        let Some(account_id) = account_id else {
            return Ok(());
        };
        fail_queue_item(&db, &queue_id, "cancelled_by_user").map_err(|e| e.to_string())?;
        account_id
    };
    state
        .trackers
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&queue_id);
    broadcast_worker_status(&app, &account_id);
    let _ = try_execute_next(&state, &account_id);
    Ok(())
}

/// Completion observation from a worker webview's observer script
/// (DESIGN.md §3.4). The Rust `CompletionTracker` decides when the reply
/// is complete; on completion the inbound message is persisted, the queue
/// item is marked done, the worker returns to `idle`, and the next
/// pending job for that worker starts.
///
/// M4 hardening (DESIGN.md §6): the `worker` capability already
/// restricts this command to the five provider origins on `worker-*`
/// webviews, but the handler verifies the caller too — the invoking
/// webview's label must be `worker-<account_id>`. A call from the main
/// UI window, a browser tab, or a forged payload naming another
/// account is rejected before any observation is trusted.
#[tauri::command]
fn worker_report_result(
    app: AppHandle,
    webview: tauri::Webview,
    state: State<'_, AppState>,
    payload: ReportPayload,
) -> Result<ReportOutcome, String> {
    if webview.label() != format!("worker-{}", payload.account_id) {
        return Err(
            "worker_report_result may only be called from that worker's account view"
                .to_string(),
        );
    }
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
        effective_driver(&db, &worker)
            .map(|d| d.stability_ms)
            .unwrap_or(2500)
    };
    // Reply timeout: a prompt that never reached the provider chat
    // (injection ignored, selector mismatch) must fail honestly
    // instead of running forever or completing with an empty reply.
    const REPLY_TIMEOUT_MS: i64 = 180_000;
    let (completed, timed_out) = {
        let mut trackers = state.trackers.lock().map_err(|e| e.to_string())?;
        let (tracker, started_ms) = trackers
            .entry(payload.queue_id.clone())
            .or_insert_with(|| (CompletionTracker::new(stability_ms), now_ms()));
        let done = tracker.observe(
            &Observation {
                generating: payload.generating,
                text: payload.text.clone(),
                hrefs: payload.hrefs.clone(),
                images: payload.images.clone(),
            },
            now_ms(),
        );
        (done, !done && now_ms() - *started_ms > REPLY_TIMEOUT_MS)
    };
    if timed_out {
        eprintln!(
            "RelayDesk reply timeout for {} (queue {}, {} message nodes seen)",
            payload.account_id, payload.queue_id, payload.message_count
        );
        // Auto-retry once (2026-12-17), only with evidence about the
        // first attempt: composer cleared (prompt reached provider,
        // reply never arrived) or input not found (prompt never
        // entered). Without diag evidence we fail honestly instead of
        // risking a silent duplicate send. Attempt marker is visible.
        let diag_evidence = state.diag.lock().ok()
            .and_then(|m| m.get(&payload.account_id).cloned())
            .filter(|d| d.queue_id == payload.queue_id);
        let retryable = diag_evidence.as_ref()
            .map(|d| d.composer_cleared || !d.input_found)
            .unwrap_or(false);
        let retried = if retryable {
            let db = lock_db(&state)?;
            requeue_for_retry(&db, &payload.queue_id).unwrap_or(false)
        } else { false };
        if !retried {
            let db = lock_db(&state)?;
            let _ = fail_queue_item(&db, &payload.queue_id, "reply_timeout");
        } else {
            eprintln!("RelayDesk auto-retry 1/1 for {} (queue {})", payload.account_id, payload.queue_id);
        }
        broadcast_worker_status(&app, &payload.account_id);
        state
            .trackers
            .lock()
            .map_err(|e| e.to_string())?
            .remove(&payload.queue_id);
        let _ = try_execute_next(&state, &payload.account_id);
        // Tell the observer to stop polling this job.
        return Ok(ReportOutcome { completed: true });
    }
    if completed {
        let urls = merge_extracted_urls(&payload.text, &payload.hrefs);
        let completed_message = {
            let db = lock_db(&state)?;
            complete_queue_item(&db, &payload.queue_id, &payload.text, &urls, &payload.images)
                .map_err(|e| e.to_string())?;
            message_for_queue(&db, &payload.queue_id)
        };
        // M4: push the reply and the worker's new status to paired devices.
        if let Some(message) = completed_message {
            broadcast_chat_message(&app, &message);
        }
        broadcast_worker_status(&app, &payload.account_id);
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

// ---------------------------------------------------------------------------
// M3 — tunnel commands (PRD FR-NET-01–05, FR-GUARD-01–03)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct GeoGuardView {
    allowed: bool,
    reason: Option<String>,
    message: Option<String>,
}

#[tauri::command]
fn list_tunnel_profiles_cmd(state: State<'_, AppState>) -> Result<Vec<TunnelProfile>, String> {
    let db = lock_db(&state)?;
    list_tunnel_profiles(&db).map_err(|e| e.to_string())
}

/// Create a tunnel profile. The config text is validated, then stored
/// AES-256-GCM-encrypted (`secret_state = 'stored'`) under the local
/// master key (0600 file in app data dir; not OS Keychain — the UI
/// labels it). Plaintext is never written to the DB, a file, or logs.
#[tauri::command]
fn create_tunnel_profile_cmd(
    state: State<'_, AppState>,
    name: String,
    protocol: String,
    config_text: String,
    local_socks_port: u16,
    expected_country: String,
    is_default_us: bool,
) -> Result<TunnelProfile, String> {
    // Validate the secret's *structure* (WireGuard conf or proxy URL)
    // before encrypting it for storage.
    match protocol.as_str() {
        "wireguard" => {
            parse_wireguard_conf(&config_text).map_err(|e| e.to_string())?;
        }
        "socks5" | "http" => {
            parse_proxy_url(&config_text).map_err(|e| e.to_string())?;
        }
        other => return Err(format!("Unknown tunnel protocol: {other}")),
    }
    validate_profile(
        &name,
        &protocol,
        &expected_country,
        Some(i64::from(local_socks_port)),
    )
    .map_err(|e| e.to_string())?;
    let (ciphertext, nonce) =
        encrypt_profile_secret(&state.tunnel.secret_store, &config_text)
            .map_err(|e| e.to_string())?;
    let db = lock_db(&state)?;
    let id = new_id("tp");
    insert_tunnel_profile(
        &db,
        &id,
        name.trim(),
        &protocol,
        &ciphertext,
        &nonce,
        "stored",
        Some(i64::from(local_socks_port)),
        expected_country.trim(),
        is_default_us,
    )
    .map_err(|e| e.to_string())?;
    get_tunnel_profile(&db, &id)
        .map_err(|e| e.to_string())?
        .ok_or("Profile was created but cannot be read back".to_string())
}

#[tauri::command]
fn delete_tunnel_profile_cmd(state: State<'_, AppState>, profile_id: String) -> Result<(), String> {
    {
        let session = state
            .tunnel
            .session
            .lock()
            .map_err(|e| e.to_string())?;
        if session.as_ref().map(|s| s.profile_id.as_str()) == Some(profile_id.as_str()) {
            drop(session);
            let db = lock_db(&state)?;
            state.tunnel.stop_tunnel(&db)?;
        }
    }
    let db = lock_db(&state)?;
    delete_tunnel_profile(&db, &profile_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_default_tunnel_profile_cmd(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<(), String> {
    let db = lock_db(&state)?;
    set_default_tunnel_profile(&db, &profile_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn start_tunnel_cmd(
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<TunnelSession, String> {
    let db = lock_db(&state)?;
    state.tunnel.start_tunnel(&db, &profile_id)
}

#[tauri::command]
fn stop_tunnel_cmd(state: State<'_, AppState>) -> Result<(), String> {
    let db = lock_db(&state)?;
    state.tunnel.stop_tunnel(&db)
}

/// Runtime snapshot: wireproxy presence, keychain, kill-switch state,
/// active session, Smart proxy port. Reading it also health-checks the
/// sidecar — if the SOCKS5 port stopped answering, the kill switch
/// trips here (fail-closed).
#[tauri::command]
fn tunnel_status_cmd(state: State<'_, AppState>) -> Result<TunnelStatusView, String> {
    let db = lock_db(&state)?;
    state.tunnel.status(&db)
}

/// Re-probe wireproxy (bundled first, then PATH), then return status.
#[tauri::command]
fn recheck_tunnel_environment_cmd(
    state: State<'_, AppState>,
) -> Result<TunnelStatusView, String> {
    state.tunnel.recheck_environment();
    let db = lock_db(&state)?;
    state.tunnel.status(&db)
}

#[tauri::command]
fn reset_kill_switch_cmd(state: State<'_, AppState>) -> Result<(), String> {
    state.tunnel.reset_kill_switch()
}

/// Manually trip the kill switch (used to test the fail-closed path:
/// the tunnel stops immediately and dispatch blocks until reset).
#[tauri::command]
fn trip_kill_switch_cmd(
    app: AppHandle,
    state: State<'_, AppState>,
    reason: String,
) -> Result<(), String> {
    let reason = if reason.trim().is_empty() {
        "tripped manually from the Tunnel view".to_string()
    } else {
        reason.trim().to_string()
    };
    let db = lock_db(&state)?;
    state.tunnel.trip_kill_switch(&db, &reason)?;
    // M4: tunnel workers just flipped to `tunnel_offline` — paired
    // devices see it immediately.
    broadcast_all_worker_status(&app);
    Ok(())
}

#[tauri::command]
fn list_worker_routing_cmd(state: State<'_, AppState>) -> Result<Vec<WorkerRouting>, String> {
    let db = lock_db(&state)?;
    list_worker_routing(&db).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_worker_routing_cmd(
    state: State<'_, AppState>,
    account_id: String,
    network_mode: String,
    tunnel_profile_id: Option<String>,
    require_us_exit: bool,
    block_heavy_media: bool,
) -> Result<WorkerRouting, String> {
    {
        let db = lock_db(&state)?;
        set_worker_routing(
            &db,
            &account_id,
            &network_mode,
            tunnel_profile_id.as_deref(),
            require_us_exit,
            block_heavy_media,
        )
        .map_err(|e| e.to_string())?;
    }
    let db = lock_db(&state)?;
    list_worker_routing(&db)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.account_id == account_id)
        .ok_or("Worker no longer exists".to_string())
}

#[tauri::command]
fn list_bypass_domains_cmd(state: State<'_, AppState>) -> Result<Vec<BypassDomain>, String> {
    let db = lock_db(&state)?;
    list_bypass_domains(&db).map_err(|e| e.to_string())
}

#[tauri::command]
fn add_bypass_domain_cmd(
    state: State<'_, AppState>,
    domain: String,
    include_subdomains: bool,
    tunnel_profile_id: Option<String>,
) -> Result<BypassDomain, String> {
    let domain = domain.trim().to_string();
    let created = {
        let db = lock_db(&state)?;
        let id = add_bypass_domain(
            &db,
            &domain,
            include_subdomains,
            tunnel_profile_id.as_deref(),
        )
        .map_err(|e| e.to_string())?;
        let created = list_bypass_domains(&db)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|d| d.id == id)
            .ok_or("Bypass domain was added but cannot be read back".to_string())?;
        state.tunnel.refresh_smart_bypass(&db)?;
        created
    };
    Ok(created)
}

#[tauri::command]
fn remove_bypass_domain_cmd(state: State<'_, AppState>, domain_id: String) -> Result<(), String> {
    let db = lock_db(&state)?;
    remove_bypass_domain(&db, &domain_id).map_err(|e| e.to_string())?;
    state.tunnel.refresh_smart_bypass(&db)?;
    Ok(())
}

/// Pre-flight geo-guard verdict for one worker, for the Tunnel view's
/// per-worker pills (FR-GUARD-01–03).
#[tauri::command]
fn geo_guard_status_cmd(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<GeoGuardView, String> {
    let db = lock_db(&state)?;
    match state.tunnel.guard_allows(&db, &account_id)? {
        GuardDecision::Allowed => Ok(GeoGuardView {
            allowed: true,
            reason: None,
            message: None,
        }),
        GuardDecision::Blocked { reason, message } => Ok(GeoGuardView {
            allowed: false,
            reason: Some(reason.to_string()),
            message: Some(message),
        }),
    }
}

// ---------------------------------------------------------------------------
// M4 — built-in browser + bridge commands (PRD FR-BROWSE-01–03,
// FR-BRIDGE-01–03; DESIGN.md §4, §5.4)
// ---------------------------------------------------------------------------

/// Viewport bounds in logical pixels, as reported by the React Browser
/// view's `ResizeObserver` (relative to the main window).
#[derive(Debug, Deserialize)]
struct ViewportArgs {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl From<ViewportArgs> for BrowserViewport {
    fn from(v: ViewportArgs) -> Self {
        BrowserViewport {
            x: v.x,
            y: v.y,
            width: v.width,
            height: v.height,
        }
    }
}

impl From<ViewportArgs> for AccountViewBounds {
    fn from(v: ViewportArgs) -> Self {
        AccountViewBounds {
            x: v.x,
            y: v.y,
            width: v.width,
            height: v.height,
        }
    }
}

/// The live tunnel SOCKS5 address + Smart proxy port for one tab's
/// network mode, from the tunnel runtime.
fn tab_network(state: &AppState, tab: &BrowserTab) -> (Option<String>, Option<u16>) {
    (
        tunnel_socks_addr(state, tab.tunnel_profile_id.as_deref()),
        state.tunnel.smart_port,
    )
}

#[tauri::command]
fn list_browser_tabs_cmd(state: State<'_, AppState>) -> Result<Vec<BrowserTab>, String> {
    let db = lock_db(&state)?;
    list_browser_tabs(&db).map_err(|e| e.to_string())
}

/// Create a tab and open its webview immediately. A US tab is refused
/// before anything is persisted when its tunnel is not connected
/// (fail-closed); a Smart tab is refused when the Smart proxy is down.
#[tauri::command]
fn create_browser_tab_cmd(
    app: AppHandle,
    state: State<'_, AppState>,
    url: String,
    network_mode: String,
    tunnel_profile_id: Option<String>,
    viewport: ViewportArgs,
) -> Result<BrowserTab, String> {
    if network_mode == "us" && tunnel_profile_id.as_deref().unwrap_or("").is_empty() {
        return Err("A US Tunnel tab needs a tunnel profile".to_string());
    }
    {
        let socks = tunnel_socks_addr(&state, tunnel_profile_id.as_deref());
        tab_proxy_url(&network_mode, socks.as_deref(), state.tunnel.smart_port)?;
    }
    let tab = {
        let db = lock_db(&state)?;
        create_browser_tab(&db, &url, &network_mode, tunnel_profile_id.as_deref())
            .map_err(|e| e.to_string())?
    };
    let (socks, smart_port) = tab_network(&state, &tab);
    browser_host::open_browser_tab(
        &app,
        &state.browser_webviews,
        &tab,
        socks.as_deref(),
        smart_port,
        &viewport.into(),
    )?;
    Ok(tab)
}

/// Open an existing tab's webview (after a restart, or after the tab
/// was closed and re-created). Returns "opened" / "already-open".
#[tauri::command]
fn open_browser_tab_cmd(
    app: AppHandle,
    state: State<'_, AppState>,
    tab_id: String,
    viewport: ViewportArgs,
) -> Result<String, String> {
    let tab = {
        let db = lock_db(&state)?;
        get_browser_tab(&db, &tab_id)
            .map_err(|e| e.to_string())?
            .ok_or("Browser tab no longer exists".to_string())?
    };
    let (socks, smart_port) = tab_network(&state, &tab);
    browser_host::open_browser_tab(
        &app,
        &state.browser_webviews,
        &tab,
        socks.as_deref(),
        smart_port,
        &viewport.into(),
    )
}

/// Navigate a tab (address bar). Updates the persisted URL, then loads
/// it in the tab's webview — opening the webview first if it is not
/// open yet (e.g. after a restart).
#[tauri::command]
fn navigate_browser_tab_cmd(
    app: AppHandle,
    state: State<'_, AppState>,
    tab_id: String,
    url: String,
    viewport: ViewportArgs,
) -> Result<BrowserTab, String> {
    {
        let db = lock_db(&state)?;
        update_browser_tab_url(&db, &tab_id, &url).map_err(|e| e.to_string())?;
    }
    let tab = {
        let db = lock_db(&state)?;
        get_browser_tab(&db, &tab_id)
            .map_err(|e| e.to_string())?
            .ok_or("Browser tab no longer exists".to_string())?
    };
    let webview_open = state
        .browser_webviews
        .lock()
        .map_err(|e| e.to_string())?
        .contains_key(&tab_id);
    if webview_open {
        browser_host::navigate_browser_tab(&state.browser_webviews, &tab_id, &tab.url)?;
    } else {
        let (socks, smart_port) = tab_network(&state, &tab);
        browser_host::open_browser_tab(
            &app,
            &state.browser_webviews,
            &tab,
            socks.as_deref(),
            smart_port,
            &viewport.into(),
        )?;
    }
    Ok(tab)
}

/// Change a tab's network mode. The proxy is validated first (a US tab
/// without a live tunnel is refused before the DB row changes); the
/// webview is then closed and re-opened on the new partition + proxy,
/// because a webview cannot change either after creation.
#[tauri::command]
fn set_browser_tab_mode_cmd(
    app: AppHandle,
    state: State<'_, AppState>,
    tab_id: String,
    network_mode: String,
    tunnel_profile_id: Option<String>,
    viewport: ViewportArgs,
) -> Result<BrowserTab, String> {
    if network_mode == "us" && tunnel_profile_id.as_deref().unwrap_or("").is_empty() {
        return Err("A US Tunnel tab needs a tunnel profile".to_string());
    }
    {
        let socks = tunnel_socks_addr(&state, tunnel_profile_id.as_deref());
        tab_proxy_url(&network_mode, socks.as_deref(), state.tunnel.smart_port)?;
    }
    {
        let db = lock_db(&state)?;
        set_browser_tab_mode(&db, &tab_id, &network_mode, tunnel_profile_id.as_deref())
            .map_err(|e| e.to_string())?;
    }
    let tab = {
        let db = lock_db(&state)?;
        get_browser_tab(&db, &tab_id)
            .map_err(|e| e.to_string())?
            .ok_or("Browser tab no longer exists".to_string())?
    };
    let (socks, smart_port) = tab_network(&state, &tab);
    browser_host::reopen_browser_tab(
        &app,
        &state.browser_webviews,
        &tab,
        socks.as_deref(),
        smart_port,
        &viewport.into(),
    )?;
    Ok(tab)
}

/// Make a tab active: persisted, and its webview shown (opened first
/// if needed) at the reported viewport bounds.
#[tauri::command]
fn set_browser_tab_active_cmd(
    app: AppHandle,
    state: State<'_, AppState>,
    tab_id: String,
    viewport: ViewportArgs,
) -> Result<(), String> {
    {
        let db = lock_db(&state)?;
        set_active_browser_tab(&db, &tab_id).map_err(|e| e.to_string())?;
    }
    let tab = {
        let db = lock_db(&state)?;
        get_browser_tab(&db, &tab_id)
            .map_err(|e| e.to_string())?
            .ok_or("Browser tab no longer exists".to_string())?
    };
    let webview_open = state
        .browser_webviews
        .lock()
        .map_err(|e| e.to_string())?
        .contains_key(&tab_id);
    if webview_open {
        browser_host::show_browser_tab(&state.browser_webviews, &tab_id)?;
        browser_host::layout_browser_tab(&state.browser_webviews, &tab_id, &viewport.into())?;
    } else {
        let (socks, smart_port) = tab_network(&state, &tab);
        browser_host::open_browser_tab(
            &app,
            &state.browser_webviews,
            &tab,
            socks.as_deref(),
            smart_port,
            &viewport.into(),
        )?;
    }
    Ok(())
}

#[tauri::command]
fn close_browser_tab_cmd(state: State<'_, AppState>, tab_id: String) -> Result<(), String> {
    browser_host::close_browser_tab(&state.browser_webviews, &tab_id)?;
    let db = lock_db(&state)?;
    delete_browser_tab(&db, &tab_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn layout_browser_viewport_cmd(
    state: State<'_, AppState>,
    tab_id: String,
    viewport: ViewportArgs,
) -> Result<(), String> {
    browser_host::layout_browser_tab(&state.browser_webviews, &tab_id, &viewport.into())
}

#[tauri::command]
fn hide_browser_tabs_cmd(state: State<'_, AppState>) -> Result<(), String> {
    browser_host::hide_all_browser_tabs(&state.browser_webviews)
}

#[tauri::command]
fn browser_tab_nav_cmd(
    state: State<'_, AppState>,
    tab_id: String,
    action: String,
) -> Result<(), String> {
    browser_host::browser_tab_nav(&state.browser_webviews, &tab_id, &action)
}

/// Bridge runtime snapshot for the Pairing view (listening address,
/// paired/connected device counts, bind failure if any).
#[tauri::command]
fn bridge_status_cmd(state: State<'_, AppState>) -> Result<BridgeStatusView, String> {
    let db = lock_db(&state)?;
    Ok(state.bridge.status(&db))
}

/// Generate a one-time pairing code (5-minute TTL). The code is
/// returned once for the QR payload and never logged.
#[tauri::command]
fn generate_pairing_code_cmd(state: State<'_, AppState>) -> Result<PairingCodeView, String> {
    let db = lock_db(&state)?;
    bridge_generate_pairing_code(&db, &state.bridge)
}

#[tauri::command]
fn list_paired_devices_cmd(
    state: State<'_, AppState>,
) -> Result<Vec<relay_core::PairedDeviceView>, String> {
    let db = lock_db(&state)?;
    paired_device_views(&db)
}

/// Revoke a paired device: the token stops working immediately and the
/// device's live WebSocket is dropped. Returns `true` when a live
/// device was revoked.
#[tauri::command]
fn revoke_device_cmd(state: State<'_, AppState>, device_id: String) -> Result<bool, String> {
    let db = lock_db(&state)?;
    revoke_paired_device(&db, &state.bridge, &device_id)
}

// ---------------------------------------------------------------------------
// M5 — LAN bridge bind (PRD FR-BRIDGE-01) + visual element picker
// (DESIGN.md §3.5, PRD FR-AGENT-04).
// ---------------------------------------------------------------------------

/// The persisted bridge bind settings, for the Pairing view's LAN
/// section: `(mode, lan_ip)`.
#[derive(Debug, Serialize)]
struct BridgeBindSettings {
    mode: String,
    lan_ip: Option<String>,
    /// LAN addresses this host owns (address picker options).
    candidates: Vec<String>,
    /// `http://<lan-ip>:<port>` endpoints for the current port.
    endpoints: Vec<String>,
}

#[tauri::command]
fn bridge_bind_settings_cmd(state: State<'_, AppState>) -> Result<BridgeBindSettings, String> {
    let db = lock_db(&state)?;
    let (mode, lan_ip) = bridge_bind_settings(&db);
    let port = state.bridge.port.unwrap_or(relay_core::BRIDGE_PORT);
    Ok(BridgeBindSettings {
        mode,
        lan_ip,
        candidates: candidate_lan_ips(),
        endpoints: candidate_lan_endpoints(port),
    })
}

/// Set the bridge bind mode (`loopback` or `lan` + IP). Takes effect
/// on the next RelayDesk start; the returned note says so.
#[tauri::command]
fn set_bridge_bind_mode_cmd(
    state: State<'_, AppState>,
    mode: String,
    lan_ip: Option<String>,
) -> Result<String, String> {
    let db = lock_db(&state)?;
    set_bridge_bind_mode(&db, &mode, lan_ip.as_deref())
}

/// One picked calibration step, for the Account Drawer's picker UI.
#[derive(Debug, Serialize)]
struct PickedStepView {
    step: String,
    label: String,
    selector: String,
}

/// Picker state for the Account Drawer.
#[derive(Debug, Serialize)]
struct PickerStatusView {
    account_id: String,
    active: bool,
    current_step: Option<String>,
    current_label: Option<String>,
    current_skippable: bool,
    picked: Vec<PickedStepView>,
    is_complete: bool,
    /// Saved custom selectors for this account, if calibrated before.
    saved: Option<CustomSelectors>,
}

fn picker_status_view(
    db: &Connection,
    sessions: &HashMap<String, PickerSession>,
    account_id: &str,
) -> PickerStatusView {
    let saved = get_custom_selectors(db, account_id).ok().flatten();
    let Some(session) = sessions.get(account_id) else {
        return PickerStatusView {
            account_id: account_id.to_string(),
            active: false,
            current_step: None,
            current_label: None,
            current_skippable: false,
            picked: Vec::new(),
            is_complete: false,
            saved,
        };
    };
    let picked = PickerStep::all()
        .iter()
        .filter_map(|step| {
            session.picked.get(step).map(|selector| PickedStepView {
                step: format!("{step:?}").to_ascii_lowercase(),
                label: step.label().to_string(),
                selector: selector.clone(),
            })
        })
        .collect();
    PickerStatusView {
        account_id: account_id.to_string(),
        active: true,
        current_step: Some(format!("{:?}", session.current).to_ascii_lowercase()),
        current_label: Some(session.current.label().to_string()),
        current_skippable: session.current.skippable(),
        picked,
        is_complete: session.is_complete(),
        saved,
    }
}

/// Start (or resume) a picker session for one worker: injects the
/// overlay for the current step into the open account view.
#[tauri::command]
fn start_picker_cmd(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<PickerStatusView, String> {
    let step = {
        let mut sessions = state.picker.lock().map_err(|e| e.to_string())?;
        let session = sessions
            .entry(account_id.clone())
            .or_insert_with(|| PickerSession::new(&account_id));
        session.current
    };
    worker_host::start_picker_overlay(&state.webviews, &account_id, step)?;
    let sessions = state.picker.lock().map_err(|e| e.to_string())?;
    let db = lock_db(&state)?;
    Ok(picker_status_view(&db, &sessions, &account_id))
}

#[tauri::command]
fn picker_status_cmd(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<PickerStatusView, String> {
    let sessions = state.picker.lock().map_err(|e| e.to_string())?;
    let db = lock_db(&state)?;
    Ok(picker_status_view(&db, &sessions, &account_id))
}

/// Skip the current picker step (only skippable steps) and inject the
/// overlay for the next step — or remove the overlay when calibration
/// is done.
#[tauri::command]
fn picker_skip_cmd(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<PickerStatusView, String> {
    let next = {
        let mut sessions = state.picker.lock().map_err(|e| e.to_string())?;
        let session = sessions
            .get_mut(&account_id)
            .ok_or("No picker session is running for this worker")?;
        session.skip()?
    };
    match next {
        Some(step) => {
            worker_host::start_picker_overlay(&state.webviews, &account_id, step)?;
        }
        None => {
            worker_host::remove_picker_overlay(&state.webviews, &account_id)?;
        }
    }
    let sessions = state.picker.lock().map_err(|e| e.to_string())?;
    let db = lock_db(&state)?;
    Ok(picker_status_view(&db, &sessions, &account_id))
}

/// Stop a picker session without saving: removes the overlay and
/// drops the in-progress picks.
#[tauri::command]
fn stop_picker_cmd(state: State<'_, AppState>, account_id: String) -> Result<(), String> {
    worker_host::remove_picker_overlay(&state.webviews, &account_id)?;
    state
        .picker
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&account_id);
    Ok(())
}

/// A picked element from a worker webview's overlay script (DESIGN.md
/// §3.5). Granted only to `worker-*` webviews by the worker
/// capability — and the handler verifies the caller label too, the
/// same defence-in-depth as `worker_report_result`: a provider page
/// can only pick elements for its own account, and the selector is
/// built by `build_selector` from the element's own attributes.
#[derive(Debug, Deserialize)]
struct PickerPickPayload {
    account_id: String,
    step: PickerStep,
    element: ElementInfo,
}

#[tauri::command]
fn picker_element_picked(
    webview: tauri::Webview,
    state: State<'_, AppState>,
    payload: PickerPickPayload,
) -> Result<PickerStatusView, String> {
    if webview.label() != format!("worker-{}", payload.account_id) {
        return Err(
            "picker_element_picked may only be called from that worker's account view"
                .to_string(),
        );
    }
    let next = {
        let mut sessions = state.picker.lock().map_err(|e| e.to_string())?;
        let session = sessions
            .get_mut(&payload.account_id)
            .ok_or("No picker session is running for this worker")?;
        if session.current != payload.step {
            return Err(format!(
                "Picker is on step {:?}, not {:?} — the pick is stale",
                session.current, payload.step
            ));
        }
        session.pick(&payload.element)
    };
    match next {
        Some(step) => {
            worker_host::start_picker_overlay(&state.webviews, &payload.account_id, step)?;
        }
        None => {
            worker_host::remove_picker_overlay(&state.webviews, &payload.account_id)?;
        }
    }
    let sessions = state.picker.lock().map_err(|e| e.to_string())?;
    let db = lock_db(&state)?;
    Ok(picker_status_view(&db, &sessions, &payload.account_id))
}

/// Save the collected selectors for one worker and end the session.
/// Fails honestly when a required step is missing.
#[tauri::command]
fn save_picker_selectors_cmd(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<CustomSelectors, String> {
    let selectors = {
        let sessions = state.picker.lock().map_err(|e| e.to_string())?;
        let session = sessions
            .get(&account_id)
            .ok_or("No picker session is running for this worker")?;
        session.to_custom_selectors()?
    };
    {
        let db = lock_db(&state)?;
        save_custom_selectors(&db, &account_id, &selectors).map_err(|e| e.to_string())?;
    }
    worker_host::remove_picker_overlay(&state.webviews, &account_id)?;
    state
        .picker
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&account_id);
    Ok(selectors)
}

/// The saved custom selectors for one worker, if calibrated before.
#[tauri::command]
fn get_custom_selectors_cmd(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Option<CustomSelectors>, String> {
    let db = lock_db(&state)?;
    get_custom_selectors(&db, &account_id).map_err(|e| e.to_string())
}


// ---------------------------------------------------------------------------
// 2026-12-17 — prototype UI + reliability: thread management, driver
// stability, diagnostic history, selector health, local profile gate,
// app settings, database export/import. Local-first only: the profile
// is a gate on this device, never a cloud account.
// ---------------------------------------------------------------------------

#[tauri::command]
fn create_thread_cmd(state: State<'_, AppState>, title: String) -> Result<Thread, String> {
    let title = title.trim().to_string();
    if title.is_empty() || title.len() > 80 {
        return Err("Judul thread harus 1–80 karakter".to_string());
    }
    let db = lock_db(&state)?;
    create_thread(&db, &new_id("thread"), &title).map_err(|e| e.to_string())
}

#[tauri::command]
fn rename_thread_cmd(state: State<'_, AppState>, thread_id: String, title: String) -> Result<(), String> {
    let title = title.trim().to_string();
    if title.is_empty() || title.len() > 80 {
        return Err("Judul thread harus 1–80 karakter".to_string());
    }
    let db = lock_db(&state)?;
    if rename_thread(&db, &thread_id, &title).map_err(|e| e.to_string())? == 0 {
        return Err("Thread tidak ditemukan".to_string());
    }
    Ok(())
}

#[tauri::command]
fn delete_thread_cmd(state: State<'_, AppState>, thread_id: String) -> Result<bool, String> {
    let db = lock_db(&state)?;
    delete_thread(&db, &thread_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn mark_thread_read_cmd(state: State<'_, AppState>, thread_id: String) -> Result<(), String> {
    let db = lock_db(&state)?;
    mark_thread_read(&db, &thread_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn search_messages_cmd(state: State<'_, AppState>, thread_id: String, query: String) -> Result<Vec<Message>, String> {
    let db = lock_db(&state)?;
    search_messages(&db, &thread_id, query.trim()).map_err(|e| e.to_string())
}

#[tauri::command]
fn update_driver_stability_cmd(state: State<'_, AppState>, driver_id: String, stability_ms: i64) -> Result<(), String> {
    if !(500..=15000).contains(&stability_ms) {
        return Err("Stabilitas harus 500–15000 ms".to_string());
    }
    let db = lock_db(&state)?;
    if update_driver_stability(&db, &driver_id, stability_ms).map_err(|e| e.to_string())? == 0 {
        return Err("Driver tidak ditemukan".to_string());
    }
    Ok(())
}

#[tauri::command]
fn get_worker_diags_cmd(state: State<'_, AppState>, account_id: String) -> Result<Vec<DispatchDiag>, String> {
    let db = lock_db(&state)?;
    list_dispatch_diags(&db, &account_id).map_err(|e| e.to_string())
}

/// Manual selector health check. Needs a live account view; spawns a
/// hidden one when possible and reports honestly when it cannot probe.
#[tauri::command]
fn check_worker_health_cmd(state: State<'_, AppState>, account_id: String) -> Result<String, String> {
    let driver = {
        let db = lock_db(&state)?;
        let worker = get_worker(&db, &account_id).map_err(|e| e.to_string())?
            .ok_or("Worker tidak ditemukan")?;
        effective_driver(&db, &worker).ok_or("Driver worker tidak ditemukan")?
    };
    match ensure_worker_webview(&state, &account_id) {
        WebviewReady::Existed => {
            if worker_host::probe_health_manual(&state.webviews, &account_id, &driver) {
                Ok("probing".to_string())
            } else {
                Err("Account view tidak bisa diakses untuk pemeriksaan".to_string())
            }
        }
        WebviewReady::Spawned => Ok("spawning".to_string()),
        WebviewReady::Unavailable => Err("Account view belum bisa dibuka — buka drawer worker lalu coba lagi".to_string()),
    }
}

#[derive(Debug, Serialize)]
struct ProfileView {
    has_profile: bool,
    name: String,
    email: String,
    app_lock_enabled: bool,
    auto_lock_minutes: i64,
    notifications_enabled: bool,
    onboarding_done: bool,
}

fn setting_bool(db: &Connection, key: &str, default: bool) -> bool {
    get_setting(db, key).ok().flatten()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(default)
}

fn profile_view(db: &Connection) -> ProfileView {
    let name = get_setting(db, "profile_name").ok().flatten().unwrap_or_default();
    ProfileView {
        has_profile: !name.is_empty(),
        email: get_setting(db, "profile_email").ok().flatten().unwrap_or_default(),
        name,
        app_lock_enabled: setting_bool(db, "app_lock_enabled", false),
        auto_lock_minutes: get_setting(db, "auto_lock_minutes").ok().flatten()
            .and_then(|v| v.parse().ok()).unwrap_or(0),
        notifications_enabled: setting_bool(db, "notifications_enabled", true),
        onboarding_done: setting_bool(db, "onboarding_done", false),
    }
}

#[tauri::command]
fn get_profile_cmd(state: State<'_, AppState>) -> Result<ProfileView, String> {
    let db = lock_db(&state)?;
    Ok(profile_view(&db))
}

/// Salted, iterated SHA-256 for the local gate password. This is a
/// device lock, not a credential store for provider accounts.
fn hash_local_password(salt: &str, password: &str) -> String {
    let mut value = format!("{salt}:{password}");
    for _ in 0..10_000 {
        value = sha256_hex(value.as_bytes());
    }
    value
}

fn store_local_password(db: &Connection, password: &str) -> Result<(), String> {
    if password.len() < 8 {
        return Err("Kata sandi minimal 8 karakter".to_string());
    }
    let salt = new_id("salt");
    set_setting(db, "profile_password_salt", &salt).map_err(|e| e.to_string())?;
    set_setting(db, "profile_password_hash", &hash_local_password(&salt, password))
        .map_err(|e| e.to_string())
}

fn verify_local_password(db: &Connection, password: &str) -> bool {
    let (Some(salt), Some(hash)) = (
        get_setting(db, "profile_password_salt").ok().flatten(),
        get_setting(db, "profile_password_hash").ok().flatten(),
    ) else { return false };
    hash_local_password(&salt, password) == hash
}

#[tauri::command]
fn create_profile_cmd(state: State<'_, AppState>, name: String, email: String, password: String) -> Result<ProfileView, String> {
    let name = name.trim().to_string();
    let email = email.trim().to_string();
    if name.is_empty() || name.len() > 64 {
        return Err("Nama harus 1–64 karakter".to_string());
    }
    if !email.contains('@') || email.len() > 120 {
        return Err("Email tidak valid".to_string());
    }
    let db = lock_db(&state)?;
    set_setting(&db, "profile_name", &name).map_err(|e| e.to_string())?;
    set_setting(&db, "profile_email", &email).map_err(|e| e.to_string())?;
    store_local_password(&db, &password)?;
    Ok(profile_view(&db))
}

#[tauri::command]
fn update_profile_cmd(state: State<'_, AppState>, name: String, email: String) -> Result<ProfileView, String> {
    let name = name.trim().to_string();
    let email = email.trim().to_string();
    if name.is_empty() || name.len() > 64 { return Err("Nama harus 1–64 karakter".to_string()); }
    if !email.contains('@') || email.len() > 120 { return Err("Email tidak valid".to_string()); }
    let db = lock_db(&state)?;
    set_setting(&db, "profile_name", &name).map_err(|e| e.to_string())?;
    set_setting(&db, "profile_email", &email).map_err(|e| e.to_string())?;
    Ok(profile_view(&db))
}

#[tauri::command]
fn verify_local_password_cmd(state: State<'_, AppState>, password: String) -> Result<bool, String> {
    let db = lock_db(&state)?;
    Ok(verify_local_password(&db, &password))
}

#[tauri::command]
fn change_local_password_cmd(state: State<'_, AppState>, current: String, new_password: String) -> Result<(), String> {
    let db = lock_db(&state)?;
    if !verify_local_password(&db, &current) {
        return Err("Kata sandi saat ini salah".to_string());
    }
    store_local_password(&db, &new_password)
}

#[tauri::command]
fn set_app_setting_cmd(state: State<'_, AppState>, key: String, value: String) -> Result<ProfileView, String> {
    const ALLOWED: [&str; 6] = ["app_lock_enabled", "auto_lock_minutes", "notifications_enabled", "onboarding_done", "theme", "tunnel_auto_connect"];
    if !ALLOWED.contains(&key.as_str()) {
        return Err(format!("Pengaturan tidak dikenal: {key}"));
    }
    let db = lock_db(&state)?;
    set_setting(&db, &key, &value).map_err(|e| e.to_string())?;
    if key == "tunnel_auto_connect" {
        state.tunnel.set_auto_connect(value != "0");
    }
    Ok(profile_view(&db))
}

/// Export a consistent SQLite snapshot (VACUUM INTO) to a user-chosen
/// path. No dialog plugin offline, so the UI collects the path.
#[tauri::command]
fn export_database_cmd(state: State<'_, AppState>, path: String) -> Result<String, String> {
    let path = path.trim().to_string();
    if path.is_empty() { return Err("Path tujuan kosong".to_string()); }
    if std::path::Path::new(&path).exists() {
        return Err("File tujuan sudah ada — pilih nama lain agar tidak tertimpa".to_string());
    }
    let db = lock_db(&state)?;
    db.execute("VACUUM INTO ?1", rusqlite::params![path]).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Import a database file: validates it, backs up the current DB next
/// to itself first, then replaces it and reopens. Bridge/tunnel state
/// from the old DB may be stale until restart — the UI says so.
#[tauri::command]
fn import_database_cmd(state: State<'_, AppState>, path: String) -> Result<String, String> {
    let path = path.trim().to_string();
    let src = std::path::Path::new(&path);
    if !src.exists() { return Err("File database tidak ditemukan".to_string()); }
    {
        let probe = Connection::open(src).map_err(|e| e.to_string())?;
        let tables: i64 = probe.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('threads','messages','ai_accounts','app_settings')",
            [], |r| r.get(0)).map_err(|_| "File bukan database RelayDesk yang valid".to_string())?;
        if tables < 4 { return Err("File bukan database RelayDesk yang valid".to_string()); }
    }
    let backup_path = format!("{}.backup-{}", state.db_path, now_ms());
    {
        let db = lock_db(&state)?;
        db.execute("VACUUM INTO ?1", rusqlite::params![backup_path]).map_err(|e| e.to_string())?;
    }
    // Swap the live connection out, replace the file, reopen.
    let mut guard = state.db.lock().map_err(|e| e.to_string())?;
    *guard = Connection::open_in_memory().map_err(|e| e.to_string())?;
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{}", state.db_path, suffix));
    }
    std::fs::copy(src, &state.db_path).map_err(|e| e.to_string())?;
    let conn = relay_core::open_db(std::path::Path::new(&state.db_path)).map_err(|e| e.to_string())?;
    relay_core::apply_migrations(&conn).map_err(|e| e.to_string())?;
    let _ = relay_core::crash_recovery(&conn);
    *guard = conn;
    Ok(backup_path)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let path = db_path(app.handle());
            let conn = open_db(&path).expect("open relaydesk.db");
            apply_migrations(&conn).expect("apply migrations/001_init.sql + 002");
            let (queue_reset, workers_reset) =
                crash_recovery(&conn).expect("crash recovery");
            if queue_reset > 0 || workers_reset > 0 {
                eprintln!(
                    "RelayDesk crash recovery: reset {queue_reset} queued rows, {workers_reset} workers"
                );
            }
            // M3: a tunnel never survives a restart — any profile left
            // `connecting`/`connected`/`error` goes back to
            // `disconnected` (fail-closed; the sidecar is gone).
            let tunnel_reset =
                reset_tunnel_profiles(&conn).expect("reset tunnel profiles");
            if tunnel_reset > 0 {
                eprintln!("RelayDesk tunnel reset: {tunnel_reset} profiles back to disconnected");
            }
            // M3: Smart Auto-Bypass proxy on a loopback port (OS-assigned).
            // It serves Built-in Browser tabs in Smart mode (M4 wires the
            // tabs up); the proxy itself is live from startup.
            let smart_state = Arc::new(Mutex::new(SmartProxyState::default()));
            let smart_port = match tauri::async_runtime::block_on(bind_smart_proxy(0)) {
                Ok(listener) => {
                    let port = listener.local_addr().map(|a| a.port()).ok();
                    let state = Arc::clone(&smart_state);
                    tauri::async_runtime::spawn(async move {
                        let _ = serve_smart_proxy(listener, state).await;
                    });
                    port
                }
                Err(e) => {
                    eprintln!("RelayDesk Smart proxy failed to bind: {e}");
                    None
                }
            };
            {
                let domains = list_bypass_domains(&conn).expect("list bypass domains");
                let mut state = smart_state.lock().expect("lock Smart proxy state");
                state.bypass_domains = domains;
            }
            // M4: mobile bridge on loopback only (127.0.0.1:47821, never
            // 0.0.0.0 — see bridge_host.rs). A bind failure or a disabled
            // setting never fails startup; the Pairing view reports it.
            let (bridge_runtime, bridge_inbound_rx) = bridge_host::start_bridge(
                &conn,
                &path,
                "RelayDesk".to_string(),
                env!("CARGO_PKG_VERSION").to_string(),
            );
            let tunnel_auto_connect = get_setting(&conn, "tunnel_auto_connect")
                .ok()
                .flatten()
                .map(|v| v != "0")
                .unwrap_or(true);
            let db_path_for_auto = path.clone();
            app.manage(AppState {
                db: Mutex::new(conn),
                db_path: path.to_string_lossy().into_owned(),
                queue_reset,
                workers_reset,
                webviews: WorkerWebviews::new(HashMap::new()),
                browser_webviews: BrowserWebviews::new(HashMap::new()),
                trackers: Mutex::new(HashMap::new()),
                app_handle: Mutex::new(Some(app.handle().clone())),
                tunnel: TunnelRuntime::new(
                    smart_state,
                    smart_port,
                    path.parent()
                        .map(|d| d.join("tunnel-master.key"))
                        .unwrap_or_else(|| std::path::PathBuf::from("tunnel-master.key")),
                    // Bundled wireproxy (Tauri externalBin) lands next to
                    // the app executable; resources dir is the fallback
                    // location on some bundle layouts.
                    {
                        let mut dirs = Vec::new();
                        if let Ok(exe) = std::env::current_exe() {
                            if let Some(dir) = exe.parent() {
                                dirs.push(dir.to_path_buf());
                            }
                        }
                        if let Ok(res) = app.path().resource_dir() {
                            dirs.push(res);
                        }
                        dirs
                    },
                ),
                bridge: bridge_runtime,
                picker: Mutex::new(HashMap::new()),
                diag: Mutex::new(HashMap::new()),
                health_misses: Mutex::new(HashMap::new()),
            });
            // Tunnel auto-connect (Arjuna, 2026-12-26): default ON.
            // Background thread so startup never blocks on the exit
            // probe (up to ~20s); a second WAL connection keeps the
            // UI's DB lock free. Kill switch starts disarmed every
            // launch, so auto-connect only ever runs once at startup —
            // tripping it later never auto-restarts the tunnel.
            // Fail-closed unchanged: a failed auto-start leaves the
            // profile in error with the reason in Tunnel status.
            {
                let state = app.state::<AppState>();
                state.tunnel.set_auto_connect(tunnel_auto_connect);
            }
            if tunnel_auto_connect {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    let Ok(conn) = open_db(&db_path_for_auto) else { return };
                    let Ok(profiles) = list_tunnel_profiles(&conn) else { return };
                    let Some(profile) = profiles
                        .iter()
                        .find(|p| p.is_default_us && p.secret_state == "stored")
                        .or_else(|| profiles.iter().find(|p| p.secret_state == "stored"))
                    else {
                        return;
                    };
                    let state = handle.state::<AppState>();
                    match state.tunnel.start_tunnel(&conn, &profile.id) {
                        Ok(session) => {
                            eprintln!(
                                "RelayDesk tunnel auto-connect: '{}' up, exit {:?}",
                                session.profile_name, session.exit_country
                            );
                            state.tunnel.set_auto_connect_error(None);
                            broadcast_all_worker_status(&handle);
                        }
                        Err(e) => {
                            eprintln!("RelayDesk tunnel auto-connect failed: {e}");
                            state.tunnel.set_auto_connect_error(Some(e));
                        }
                    }
                });
            }
            // M4: drain inbound `chat.send` frames from paired devices.
            if let Some(rx) = bridge_inbound_rx {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(bridge_host::bridge_inbound_loop(handle, rx));
            }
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
            set_account_view_bounds_cmd,
            worker_report_result,
            worker_report_login_state,
            worker_report_diag,
            get_worker_diag_cmd,
            cancel_queue_item_cmd,
            list_tunnel_profiles_cmd,
            create_tunnel_profile_cmd,
            delete_tunnel_profile_cmd,
            set_default_tunnel_profile_cmd,
            start_tunnel_cmd,
            stop_tunnel_cmd,
            tunnel_status_cmd,
            recheck_tunnel_environment_cmd,
            reset_kill_switch_cmd,
            trip_kill_switch_cmd,
            list_worker_routing_cmd,
            set_worker_routing_cmd,
            list_bypass_domains_cmd,
            add_bypass_domain_cmd,
            remove_bypass_domain_cmd,
            geo_guard_status_cmd,
            list_browser_tabs_cmd,
            create_browser_tab_cmd,
            open_browser_tab_cmd,
            navigate_browser_tab_cmd,
            set_browser_tab_mode_cmd,
            set_browser_tab_active_cmd,
            close_browser_tab_cmd,
            layout_browser_viewport_cmd,
            hide_browser_tabs_cmd,
            browser_tab_nav_cmd,
            bridge_status_cmd,
            generate_pairing_code_cmd,
            list_paired_devices_cmd,
            revoke_device_cmd,
            bridge_bind_settings_cmd,
            set_bridge_bind_mode_cmd,
            start_picker_cmd,
            picker_status_cmd,
            picker_skip_cmd,
            stop_picker_cmd,
            picker_element_picked,
            save_picker_selectors_cmd,
            get_custom_selectors_cmd,
            create_thread_cmd,
            rename_thread_cmd,
            delete_thread_cmd,
            mark_thread_read_cmd,
            search_messages_cmd,
            update_driver_stability_cmd,
            get_worker_diags_cmd,
            check_worker_health_cmd,
            get_profile_cmd,
            create_profile_cmd,
            update_profile_cmd,
            verify_local_password_cmd,
            change_local_password_cmd,
            set_app_setting_cmd,
            export_database_cmd,
            import_database_cmd
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
