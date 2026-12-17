//! Mobile bridge runtime (DESIGN.md §4, PRD FR-BRIDGE-01–03).
//!
//! Owns the bridge server task (the wire server lives in relay-core
//! `bridge.rs`, implemented directly on tokio — no axum in the offline
//! cache) and the inbound `chat.send` loop that turns a mobile prompt
//! into a normal dispatch through the same `dispatch_text` path the
//! desktop composer uses (FLOWCHART.md §3, §6 phase 2).
//!
//! Binding (M5): loopback (`127.0.0.1:47821`) is the default and was
//! the only mode in M4. LAN is an explicit opt-in (`bridge_bind_mode`
//! = `lan` + `bridge_lan_ip` in `app_settings`): the bridge then binds
//! one explicit LAN/Tailscale address so a phone on the same Wi-Fi
//! can reach it. `0.0.0.0` is never bound (lan.rs validates the
//! address, and `bind_bridge_on` refuses it again). The mode applies
//! on the next start — changing it needs a RelayDesk restart, and the
//! Pairing view says so. Pairing rules are unchanged by LAN mode:
//! the same single-use codes and revocable tokens apply.

use std::path::Path;
use std::sync::Arc;

use relay_core::{
    bind_bridge, bind_bridge_on, create_pairing_nonce, ensure_host_id,
    lan_endpoints, list_paired_devices, local_lan_ips, revoke_device as revoke_device_db,
    serve_bridge, validate_bind_address, BridgeBind, BridgeMessage, BridgeState, ChatAck,
    InboundChatSend, PairedDeviceView, WorkerStatusView, BRIDGE_PORT,
};
use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;

use crate::AppState;

/// Runtime snapshot the Pairing view polls.
#[derive(Debug, Clone, Serialize)]
pub struct BridgeStatusView {
    /// `bridge_enabled` app setting.
    pub enabled: bool,
    /// A bridge server is actually listening.
    pub listening: bool,
    pub port: Option<u16>,
    /// The actual bind address (`127.0.0.1`, or the LAN IP in LAN mode).
    pub bind_addr: String,
    /// `loopback` or `lan` (M5 opt-in).
    pub bind_mode: String,
    /// LAN endpoints a phone can reach, when LAN mode is on (empty in
    /// loopback mode — a phone cannot reach a loopback bridge).
    pub lan_endpoints: Vec<String>,
    pub host_id: Option<String>,
    pub paired_devices: usize,
    pub connected_devices: usize,
    /// Why the bridge is not listening (bind failure), if any.
    pub error: Option<String>,
}

/// The pairing payload a RelayClient scans (DESIGN.md §4.1). The code
/// is shown once — in the QR image and as text — and never logged.
#[derive(Debug, Clone, Serialize)]
pub struct PairingCodeView {
    pub code: String,
    pub expires_at_ms: i64,
    /// The full QR payload JSON (`{v, hostName, endpoints, pairingCode}`).
    pub payload: String,
}

/// The live bridge runtime, held in `AppState`. `state` is `None` when
/// the bridge is disabled or failed to bind — the rest of the app keeps
/// working, and the Pairing view reports the reason honestly.
pub struct BridgeRuntime {
    pub state: Option<Arc<BridgeState>>,
    pub port: Option<u16>,
    pub error: Option<String>,
    pub enabled: bool,
    pub bind: BridgeBind,
    /// LAN endpoints for the QR payload, when LAN mode is on.
    pub lan_endpoints: Vec<String>,
}

impl BridgeRuntime {
    fn disabled() -> Self {
        Self {
            state: None,
            port: None,
            error: None,
            enabled: false,
            bind: BridgeBind::Loopback,
            lan_endpoints: Vec::new(),
        }
    }

    fn failed(port: u16, error: String) -> Self {
        Self {
            state: None,
            port: Some(port),
            error: Some(error),
            enabled: true,
            bind: BridgeBind::Loopback,
            lan_endpoints: Vec::new(),
        }
    }

    /// Snapshot for the Pairing view.
    pub fn status(&self, conn: &Connection) -> BridgeStatusView {
        let paired = list_paired_devices(conn)
            .map(|d| d.iter().filter(|d| d.revoked_at.is_none()).count())
            .unwrap_or(0);
        let (listening, connected) = match &self.state {
            Some(state) => (true, state.connected_count()),
            None => (false, 0),
        };
        let host_id = if listening {
            ensure_host_id(conn).ok()
        } else {
            None
        };
        BridgeStatusView {
            enabled: self.enabled,
            listening,
            port: self.port,
            bind_addr: self.bind.addr_string(),
            bind_mode: if self.bind.is_lan() {
                "lan".to_string()
            } else {
                "loopback".to_string()
            },
            lan_endpoints: self.lan_endpoints.clone(),
            host_id,
            paired_devices: paired,
            connected_devices: connected,
            error: self.error.clone(),
        }
    }
}

fn setting(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT value FROM app_settings WHERE key = ?1",
        [key],
        |row| row.get(0),
    )
    .ok()
}

/// Start the bridge server from `setup`. Returns the runtime for
/// `AppState` and the inbound `chat.send` receiver, which the caller
/// drains in `bridge_inbound_loop` after `app.manage` (the loop needs
/// `AppState` to dispatch). A bind failure or a disabled setting never
/// fails setup — the runtime records the reason instead.
///
/// M5 LAN mode: when `bridge_bind_mode` = `lan` and `bridge_lan_ip`
/// names a valid LAN/Tailscale address, the bridge binds that address
/// instead of loopback. If the LAN bind fails (the IP is no longer
/// assigned, e.g. after a network change), the bridge falls back to
/// loopback and records the failure — a phone cannot pair over LAN
/// until the address is fixed, and the Pairing view says why.
pub fn start_bridge(
    conn: &Connection,
    db_path: &Path,
    host_name: String,
    version: String,
) -> (
    BridgeRuntime,
    Option<mpsc::UnboundedReceiver<InboundChatSend>>,
) {
    let enabled = setting(conn, "bridge_enabled")
        .map(|v| v != "false")
        .unwrap_or(true);
    if !enabled {
        return (BridgeRuntime::disabled(), None);
    }
    let port: u16 = setting(conn, "bridge_port")
        .and_then(|v| v.parse().ok())
        .unwrap_or(BRIDGE_PORT);
    let bind = BridgeBind::from_settings(
        setting(conn, "bridge_bind_mode").as_deref(),
        setting(conn, "bridge_lan_ip").as_deref(),
    );
    let (inbound_tx, inbound_rx) = mpsc::unbounded_channel::<InboundChatSend>();
    let state = Arc::new(BridgeState::new(
        db_path.to_path_buf(),
        host_name,
        version,
        inbound_tx,
    ));
    let (listener, bind, bind_error) = match &bind {
        BridgeBind::Loopback => (
            tauri::async_runtime::block_on(bind_bridge(port)),
            bind.clone(),
            None,
        ),
        BridgeBind::Lan(ip) => {
            match tauri::async_runtime::block_on(bind_bridge_on(*ip, port)) {
                Ok(l) => (Ok(l), bind.clone(), None),
                Err(e) => {
                    eprintln!(
                        "RelayDesk bridge LAN bind {ip}:{port} failed ({e}); falling back to loopback"
                    );
                    (
                        tauri::async_runtime::block_on(bind_bridge(port)),
                        BridgeBind::Loopback,
                        Some(format!("LAN bind {ip}:{port} failed: {e} — fell back to loopback")),
                    )
                }
            }
        }
    };
    let listener = match listener {
        Ok(l) => l,
        Err(e) => {
            eprintln!("RelayDesk bridge failed to bind 127.0.0.1:{port}: {e}");
            return (BridgeRuntime::failed(port, e.to_string()), None);
        }
    };
    let lan_endpoints = if bind.is_lan() {
        lan_endpoints(port)
    } else {
        Vec::new()
    };
    let state_for_server = Arc::clone(&state);
    tauri::async_runtime::spawn(async move {
        if let Err(e) = serve_bridge(listener, state_for_server).await {
            eprintln!("RelayDesk bridge server ended: {e}");
        }
    });
    (
        BridgeRuntime {
            state: Some(state),
            port: Some(port),
            error: bind_error,
            enabled: true,
            bind,
            lan_endpoints,
        },
        Some(inbound_rx),
    )
}

/// The persisted bind settings (M5). Returns `(mode, lan_ip)`.
pub fn bridge_bind_settings(conn: &Connection) -> (String, Option<String>) {
    (
        setting(conn, "bridge_bind_mode").unwrap_or_else(|| "loopback".to_string()),
        setting(conn, "bridge_lan_ip"),
    )
}

/// Set the bridge bind mode. Validates the address before persisting
/// anything; `lan` needs a valid LAN/Tailscale IP. Takes effect on
/// the next RelayDesk start — the returned note says so, and the
/// Pairing view shows it.
pub fn set_bridge_bind_mode(
    conn: &Connection,
    mode: &str,
    lan_ip: Option<&str>,
) -> Result<String, String> {
    match mode {
        "loopback" => {
            set_setting(conn, "bridge_bind_mode", "loopback")?;
            Ok("Bridge bind is loopback (127.0.0.1). Restart RelayDesk to apply.".to_string())
        }
        "lan" => {
            let ip_str = lan_ip
                .unwrap_or("")
                .trim()
                .to_string();
            let ip: std::net::Ipv4Addr = ip_str
                .parse()
                .map_err(|_| format!("{ip_str} is not a valid IPv4 address"))?;
            validate_bind_address(ip).map_err(|e| e.to_string())?;
            set_setting(conn, "bridge_bind_mode", "lan")?;
            set_setting(conn, "bridge_lan_ip", &ip_str)?;
            Ok(format!(
                "Bridge will bind {ip_str} on the next start. Restart RelayDesk to apply — pairing still needs the single-use code."
            ))
        }
        other => Err(format!("Unknown bridge bind mode: {other}")),
    }
}

fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        rusqlite::params![key, value, relay_core::now_ms()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Candidate LAN endpoints for the Pairing view's LAN section
/// (discovered from this host's interfaces, never typed by hand).
pub fn candidate_lan_endpoints(port: u16) -> Vec<String> {
    lan_endpoints(port)
}

/// This host's LAN addresses (for the LAN section's address picker).
pub fn candidate_lan_ips() -> Vec<String> {
    local_lan_ips().iter().map(|ip| ip.to_string()).collect()
}

/// Drain inbound `chat.send` frames: dispatch each one through the
/// same `dispatch_text` path as the desktop composer (with the sending
/// device recorded as `source_device_id`), broadcast the affected
/// workers' statuses, and answer the client's `chat.ack` with the
/// server message id. Runs for the lifetime of the app.
pub async fn bridge_inbound_loop(
    app: AppHandle,
    mut rx: mpsc::UnboundedReceiver<InboundChatSend>,
) {
    while let Some(send) = rx.recv().await {
        let result = {
            let state = app.state::<AppState>();
            crate::dispatch_text(
                &state,
                &send.thread_id,
                &send.raw_text,
                Some(send.device_id.as_str()),
            )
        };
        match result {
            Ok(dispatch) => {
                for target in &dispatch.targets {
                    broadcast_worker_status(&app, &target.account_id);
                }
                let _ = send.ack_tx.send(ChatAck {
                    client_msg_id: send.client_msg_id,
                    server_msg_id: Some(dispatch.message_id),
                    status: "queued".to_string(),
                });
            }
            Err(e) => {
                let _ = send.ack_tx.send(ChatAck {
                    client_msg_id: send.client_msg_id,
                    server_msg_id: None,
                    status: format!("failed: {e}"),
                });
            }
        }
    }
}

/// Publish one bridge message to every connected client. Safe to call
/// before the bridge exists (no-op when there is no bridge state).
pub fn broadcast_bridge(app: &AppHandle, msg: &BridgeMessage) {
    if let Some(state) = app.try_state::<AppState>() {
        if let Some(bridge) = &state.bridge.state {
            bridge.broadcast(msg);
        }
    }
}

/// Broadcast one worker's current status (alias, status, queue depth).
pub fn broadcast_worker_status(app: &AppHandle, account_id: &str) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let view = {
        let Ok(db) = state.db.lock() else {
            return;
        };
        let Ok(infos) = relay_core::list_worker_infos(&db) else {
            return;
        };
        infos
            .into_iter()
            .find(|w| w.id == account_id)
            .map(|w| WorkerStatusView {
                alias: w.alias,
                status: w.status,
                queue_length: w.queue_depth,
            })
    };
    if let Some(view) = view {
        broadcast_bridge(
            app,
            &BridgeMessage::WorkerStatus {
                alias: view.alias,
                status: view.status,
                queue_length: view.queue_length,
            },
        );
    }
}

/// Broadcast the current status of every worker (used after a kill
/// switch trip, which flips several workers to `tunnel_offline` at
/// once).
pub fn broadcast_all_worker_status(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let views = {
        let Ok(db) = state.db.lock() else {
            return;
        };
        let Ok(infos) = relay_core::list_worker_infos(&db) else {
            return;
        };
        infos
            .into_iter()
            .map(|w| WorkerStatusView {
                alias: w.alias,
                status: w.status,
                queue_length: w.queue_depth,
            })
            .collect::<Vec<_>>()
    };
    for view in views {
        broadcast_bridge(
            app,
            &BridgeMessage::WorkerStatus {
                alias: view.alias,
                status: view.status,
                queue_length: view.queue_length,
            },
        );
    }
}

/// Broadcast a completed AI reply as `chat.message` (DESIGN.md §4.3).
pub fn broadcast_chat_message(app: &AppHandle, message: &relay_core::Message) {
    broadcast_bridge(
        app,
        &BridgeMessage::ChatMessage {
            message_id: message.id.clone(),
            thread_id: message.thread_id.clone(),
            sender_alias: message.sender_alias.clone(),
            text: message.content_text.clone(),
            extracted_urls: message.extracted_urls.clone(),
            images: message.images.clone(),
            created_at: message.created_at,
        },
    );
}

/// Generate a pairing code (Tauri command helper). Returns the code,
/// its expiry, and the QR payload JSON. Endpoints follow the live
/// bind: LAN endpoints first when LAN mode is on (so a phone probes
/// them first), loopback always included last as a fallback for a
/// test client on this machine.
pub fn generate_pairing_code(
    conn: &Connection,
    bridge: &BridgeRuntime,
) -> Result<PairingCodeView, String> {
    let (code, expires_at_ms) =
        create_pairing_nonce(conn).map_err(|e| e.to_string())?;
    let port = bridge.port.unwrap_or(BRIDGE_PORT);
    let mut endpoints = bridge.lan_endpoints.clone();
    endpoints.push(format!("http://127.0.0.1:{port}"));
    let payload = serde_json::json!({
        "v": 1,
        "hostName": "RelayDesk",
        "endpoints": endpoints,
        "pairingCode": code,
    })
    .to_string();
    Ok(PairingCodeView {
        code,
        expires_at_ms,
        payload,
    })
}

/// Revoke a paired device (Tauri command helper): marks it revoked in
/// SQLite and drops its live socket immediately.
pub fn revoke_paired_device(
    conn: &Connection,
    bridge: &BridgeRuntime,
    device_id: &str,
) -> Result<bool, String> {
    let revoked = revoke_device_db(conn, device_id).map_err(|e| e.to_string())?;
    if let Some(state) = &bridge.state {
        state.revoke_client(device_id);
    }
    Ok(revoked)
}

/// Paired devices for the UI (token hashes never included).
pub fn paired_device_views(conn: &Connection) -> Result<Vec<PairedDeviceView>, String> {
    list_paired_devices(conn)
        .map(|devices| devices.iter().map(PairedDeviceView::from).collect())
        .map_err(|e| e.to_string())
}
