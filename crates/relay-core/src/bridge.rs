//! Mobile bridge: QR pairing, device tokens, and the HTTP + WebSocket
//! server RelayClient talks to (DESIGN.md §4, PRD FR-BRIDGE-01–03,
//! FLOWCHART.md §6).
//!
//! Wire contract (unchanged from the spec):
//! * `GET /api/health` → `{ ok, hostName, version }` (no auth).
//! * `POST /api/pair/exchange` `{ pairingCode, deviceName, platform }`
//!   → `{ deviceToken, hostId }`. The pairing code is single-use and
//!   expires after 5 minutes (DATABASE.md §3.5 `pairing_nonces`).
//! * `POST /api/devices/revoke` `{ device_id }` with `Authorization:
//!   Bearer <deviceToken>` — self-revoke only: the token must belong to
//!   the device being revoked. (The desktop UI revokes any device via a
//!   Tauri command instead; see bridge_host.rs.)
//! * `GET /ws?token=<deviceToken>` — WebSocket upgrade. On connect the
//!   server sends `sync.snapshot`; the client sends `chat.send`; the
//!   server replies `chat.ack` and broadcasts `chat.message` /
//!   `worker.status` (DESIGN.md §4.3).
//!
//! Two honest deviations from DESIGN.md, forced by this machine:
//! * The spec names Axum (`DESIGN.md §1.3`, `§4`). There is no axum,
//!   hyper, or tungstenite in the offline cargo cache and crates.io is
//!   blocked by the proxy, so the server is implemented directly on
//!   tokio (`TcpListener` + hand-rolled HTTP parsing + RFC 6455
//!   framing, `sha1` + `base64` for the handshake). The wire protocol
//!   is byte-identical to the spec, so a RelayClient written against
//!   DESIGN.md §4 works against this server unchanged.
//! * The spec binds `0.0.0.0:47821` (LAN + Tailscale). This build binds
//!   **loopback only** (`127.0.0.1:47821`) by default and never
//!   `0.0.0.0`: a phone on the LAN cannot reach a loopback bridge, so
//!   until a LAN/Tailscale bind is an explicit opt-in (a later
//!   milestone), pairing can only be exercised by a test client on this
//!   machine. The pairing UI says so instead of showing fake endpoints.
//!
//! Security rules enforced here:
//! * Pairing codes and device tokens are never logged and never stored
//!   in plaintext — only SHA-256 hex digests reach SQLite
//!   (`pairing_nonces.code_hash`, `paired_devices.token_hash`).
//! * A pairing code is consumed atomically (one UPDATE that only
//!   succeeds while `used_at IS NULL` and not expired); a second
//!   exchange with the same code fails.
//! * A revoked device's token stops working immediately: every WS
//!   connect and every authenticated request re-checks `revoked_at`,
//!   and revoking also drops the device's live socket (the server
//!   closes its sender; see `BridgeState::revoke_client`).

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::Engine;
use rand::{rngs::OsRng, RngCore};
use rusqlite::{params, Connection, Result as SqlResult};
use serde::{Deserialize, Serialize};
use sha1::{Digest as Sha1Digest, Sha1};
use sha2::Sha256;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::types::{ExtractedUrl, Message, Thread};
use crate::util::{new_id, now_ms};

/// Default bridge port (DATABASE.md §4.2 `bridge_port` seed).
pub const BRIDGE_PORT: u16 = 47821;
/// Pairing-code time-to-live: 5 minutes (FLOWCHART.md §6).
pub const PAIRING_CODE_TTL_MS: i64 = 5 * 60 * 1000;
/// Longest accepted `chat.send` text (plain-text prompts only).
pub const MAX_CHAT_TEXT_LEN: usize = 20_000;
/// Longest accepted HTTP request body (pairing / revoke JSON).
pub const MAX_HTTP_BODY: usize = 1 << 20;

/// SHA-256 hex digest of `data`. Used for pairing codes and device
/// tokens — the digest is what SQLite stores, never the secret itself.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex_encode(&hasher.finalize())
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// A fresh 32-character pairing code (DESIGN.md §4.1: "one-time-32-char
/// cryptographic secret"). Crockford-style alphabet without the easily
/// confused `I`, `L`, `O`, `0`, `1` — the code is typed by hand as often
/// as it is scanned.
pub fn generate_pairing_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|b| ALPHABET[(b % ALPHABET.len() as u8) as usize] as char)
        .collect()
}

/// A fresh 256-bit device token, hex-encoded (64 chars, DESIGN.md §4.1).
pub fn generate_device_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex_encode(&bytes)
}

/// The stable host id returned by `pair/exchange` (`hostId`). Stored in
/// `app_settings` once, so it survives restarts.
pub fn ensure_host_id(conn: &Connection) -> SqlResult<String> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT value FROM app_settings WHERE key = 'host_id'",
            [],
            |row| row.get(0),
        )
        .ok();
    if let Some(id) = existing {
        return Ok(id);
    }
    let id = format!("host-{}", uuid_simple());
    conn.execute(
        "INSERT OR IGNORE INTO app_settings (key, value, updated_at) VALUES ('host_id', ?1, ?2)",
        params![id, now_ms()],
    )?;
    Ok(id)
}

fn uuid_simple() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    // Version 4, variant 10xx — enough uniqueness for a host id.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    hex_encode(&bytes)
}

/// Create a single-use pairing nonce. Returns the plaintext code (shown
/// to the user once, in the QR payload) and its expiry epoch ms. Only
/// the SHA-256 hash is stored.
pub fn create_pairing_nonce(conn: &Connection) -> SqlResult<(String, i64)> {
    prune_expired_nonces(conn)?;
    let code = generate_pairing_code();
    let expires_at = now_ms() + PAIRING_CODE_TTL_MS;
    conn.execute(
        "INSERT INTO pairing_nonces (code_hash, expires_at, used_at) VALUES (?1, ?2, NULL)",
        params![sha256_hex(code.as_bytes()), expires_at],
    )?;
    Ok((code, expires_at))
}

/// Consume a pairing code: `true` only when the code exists, has not
/// expired, and has not been used before. The UPDATE is atomic — a
/// second exchange with the same code finds `used_at` set and fails.
pub fn consume_pairing_nonce(conn: &Connection, code: &str) -> SqlResult<bool> {
    let changed = conn.execute(
        "UPDATE pairing_nonces SET used_at = ?1 WHERE code_hash = ?2 \
         AND used_at IS NULL AND expires_at > ?1",
        params![now_ms(), sha256_hex(code.trim().as_bytes())],
    )?;
    Ok(changed == 1)
}

/// Delete expired, unused nonces. Housekeeping only — expiry is always
/// re-checked on consume.
pub fn prune_expired_nonces(conn: &Connection) -> SqlResult<()> {
    conn.execute(
        "DELETE FROM pairing_nonces WHERE expires_at <= ?1 AND used_at IS NULL",
        params![now_ms()],
    )?;
    Ok(())
}

/// One paired RelayClient device. `token_hash` is deliberately NOT
/// serialised — it never leaves this module (the list command returns
/// `PairedDeviceView` instead).
#[derive(Debug, Clone)]
pub struct PairedDevice {
    pub id: String,
    pub device_name: String,
    pub platform: String,
    pub token_hash: String,
    pub last_ip: Option<String>,
    pub last_seen_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub created_at: i64,
}

/// The paired-device row the UI may see: no token hash.
#[derive(Debug, Clone, Serialize)]
pub struct PairedDeviceView {
    pub id: String,
    pub device_name: String,
    pub platform: String,
    pub last_ip: Option<String>,
    pub last_seen_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub created_at: i64,
}

impl From<&PairedDevice> for PairedDeviceView {
    fn from(d: &PairedDevice) -> Self {
        Self {
            id: d.id.clone(),
            device_name: d.device_name.clone(),
            platform: d.platform.clone(),
            last_ip: d.last_ip.clone(),
            last_seen_at: d.last_seen_at,
            revoked_at: d.revoked_at,
            created_at: d.created_at,
        }
    }
}

/// Issue a 256-bit device token for a newly paired device. Returns the
/// plaintext token (shown to the client exactly once, in the exchange
/// response) and the device id. Only the SHA-256 hash is stored.
pub fn issue_device_token(
    conn: &Connection,
    device_name: &str,
    platform: &str,
) -> SqlResult<(String, String)> {
    let device_name = device_name.trim();
    if device_name.is_empty() || device_name.len() > 64 {
        return Err(rusqlite::Error::InvalidParameterName(
            "deviceName must be 1–64 characters".to_string(),
        ));
    }
    if platform != "ios" && platform != "android" {
        return Err(rusqlite::Error::InvalidParameterName(
            "platform must be ios or android".to_string(),
        ));
    }
    let token = generate_device_token();
    let id = new_id("dev");
    conn.execute(
        "INSERT INTO paired_devices (id, device_name, platform, token_hash, \
         last_ip, last_seen_at, revoked_at, created_at) \
         VALUES (?1, ?2, ?3, ?4, NULL, NULL, NULL, ?5)",
        params![id, device_name, platform, sha256_hex(token.as_bytes()), now_ms()],
    )?;
    Ok((token, id))
}

/// Authenticate a Bearer device token: `Some(device)` only when the
/// token hash matches a device whose `revoked_at` is NULL. Updates
/// `last_seen_at` on success.
pub fn authenticate_device(
    conn: &Connection,
    token: &str,
    peer_ip: Option<&str>,
) -> SqlResult<Option<PairedDevice>> {
    let hash = sha256_hex(token.trim().as_bytes());
    let row = conn.query_row(
        "SELECT id, device_name, platform, token_hash, last_ip, last_seen_at, \
         revoked_at, created_at FROM paired_devices \
         WHERE token_hash = ?1 AND revoked_at IS NULL",
        params![hash],
        device_row,
    );
    let device = match row {
        Ok(d) => d,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(e) => return Err(e),
    };
    conn.execute(
        "UPDATE paired_devices SET last_seen_at = ?1, last_ip = ?2 WHERE id = ?3",
        params![now_ms(), peer_ip, device.id],
    )?;
    Ok(Some(device))
}

fn device_row(row: &rusqlite::Row) -> SqlResult<PairedDevice> {
    Ok(PairedDevice {
        id: row.get(0)?,
        device_name: row.get(1)?,
        platform: row.get(2)?,
        token_hash: row.get(3)?,
        last_ip: row.get(4)?,
        last_seen_at: row.get(5)?,
        revoked_at: row.get(6)?,
        created_at: row.get(7)?,
    })
}

/// All paired devices, newest first (revoked ones included, so the UI
/// can show what was revoked and when).
pub fn list_paired_devices(conn: &Connection) -> SqlResult<Vec<PairedDevice>> {
    let mut stmt = conn.prepare(
        "SELECT id, device_name, platform, token_hash, last_ip, last_seen_at, \
         revoked_at, created_at FROM paired_devices ORDER BY created_at DESC",
    )?;
    let rows = stmt.query_map([], device_row)?;
    rows.collect()
}

/// Revoke a device immediately. Returns `true` when a live device was
/// revoked (`false` when it was already revoked or does not exist).
/// Callers must also drop the device's live socket — see
/// `BridgeState::revoke_client`.
pub fn revoke_device(conn: &Connection, device_id: &str) -> SqlResult<bool> {
    let changed = conn.execute(
        "UPDATE paired_devices SET revoked_at = ?1 WHERE id = ?2 AND revoked_at IS NULL",
        params![now_ms(), device_id],
    )?;
    Ok(changed == 1)
}

// ---------------------------------------------------------------------------
// WebSocket message contract (DESIGN.md §4.3)
// ---------------------------------------------------------------------------

/// One live worker status for `sync.snapshot` / `worker.status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerStatusView {
    pub alias: String,
    pub status: String,
    #[serde(rename = "queueLength")]
    pub queue_length: usize,
}

/// One tunnel summary for `sync.snapshot`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelSummary {
    pub id: String,
    pub name: String,
    pub status: String,
}

/// The bridge wire contract (DESIGN.md §4.3). Internally tagged on
/// `type`, so the JSON on the wire is exactly
/// `{"type":"chat.send","clientMsgId":…}` etc.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum BridgeMessage {
    /// RelayDesk → RelayClient on connect / unlock.
    #[serde(rename = "sync.snapshot")]
    SyncSnapshot {
        threads: Vec<Thread>,
        messages: Vec<Message>,
        workers: Vec<WorkerStatusView>,
        tunnels: Vec<TunnelSummary>,
    },
    /// RelayClient → RelayDesk: dispatch a remote @mention.
    #[serde(rename = "chat.send")]
    ChatSend {
        #[serde(rename = "clientMsgId")]
        client_msg_id: String,
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "rawText")]
        raw_text: String,
    },
    /// RelayDesk → RelayClient: queue acceptance for a `chat.send`.
    #[serde(rename = "chat.ack")]
    ChatAck {
        #[serde(rename = "clientMsgId")]
        client_msg_id: String,
        #[serde(rename = "serverMsgId")]
        server_msg_id: Option<String>,
        status: String,
    },
    /// RelayDesk → RelayClient: a completed AI text reply.
    #[serde(rename = "chat.message")]
    ChatMessage {
        #[serde(rename = "messageId")]
        message_id: String,
        #[serde(rename = "threadId")]
        thread_id: String,
        #[serde(rename = "senderAlias")]
        sender_alias: String,
        text: String,
        #[serde(rename = "extractedUrls")]
        extracted_urls: Vec<ExtractedUrl>,
        #[serde(default)]
        images: Vec<String>,
        #[serde(rename = "createdAt")]
        created_at: i64,
    },
    /// RelayDesk → RelayClient: a worker changed state.
    #[serde(rename = "worker.status")]
    WorkerStatus {
        alias: String,
        status: String,
        #[serde(rename = "queueLength")]
        queue_length: usize,
    },
}

/// Validate an inbound `chat.send` (DESIGN.md §4.3): non-empty ids and
/// text, text within the plain-text limit. The thread's existence is
/// checked by the server against the DB, not here.
pub fn validate_chat_send(msg: &BridgeMessage) -> Result<(), String> {
    let BridgeMessage::ChatSend {
        client_msg_id,
        thread_id,
        raw_text,
    } = msg
    else {
        return Err("expected chat.send".to_string());
    };
    if client_msg_id.trim().is_empty() || client_msg_id.len() > 128 {
        return Err("clientMsgId must be 1–128 characters".to_string());
    }
    if thread_id.trim().is_empty() {
        return Err("threadId is required".to_string());
    }
    if raw_text.trim().is_empty() {
        return Err("rawText is empty".to_string());
    }
    if raw_text.len() > MAX_CHAT_TEXT_LEN {
        return Err(format!(
            "rawText exceeds the {MAX_CHAT_TEXT_LEN} character limit"
        ));
    }
    Ok(())
}

/// Build a `sync.snapshot` from the database: all threads, the 200 most
/// recent messages across threads (oldest first, so the client can
/// filter by `threadId`), every worker with its live queue depth, and
/// every tunnel profile's status.
///
/// Note on shapes: the `threads` and `messages` arrays use the same
/// snake_case field names as the desktop Tauri IPC (`content_text`,
/// `created_at`, …) — they are the same Rust types (`types::Thread`,
/// `types::Message`). Only the event envelopes (`chat.send`,
/// `chat.ack`, `chat.message`, `worker.status`) use the camelCase
/// field names of DESIGN.md §4.3. A RelayClient written against this
/// module's types sees both shapes exactly as defined here.
pub fn build_snapshot(conn: &Connection) -> SqlResult<BridgeMessage> {
    let threads = crate::db::list_threads(conn)?;
    let workers = crate::db::list_worker_infos(conn)?;
    let mut stmt = conn.prepare(
        "SELECT id, thread_id, direction, sender_alias, target_directive, \
         content_text, extracted_urls_json, status, error_reason, created_at, completed_at, \
         images_json FROM messages ORDER BY created_at DESC, id DESC LIMIT 200",
    )?;
    let rows = stmt.query_map([], |row| {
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
    let mut messages: Vec<Message> = rows.collect::<SqlResult<Vec<_>>>()?;
    messages.reverse();
    let workers = workers
        .into_iter()
        .map(|w| WorkerStatusView {
            alias: w.alias,
            status: w.status,
            queue_length: w.queue_depth,
        })
        .collect();
    let tunnels = crate::tunnel::list_tunnel_profiles(conn)?
        .into_iter()
        .map(|p| TunnelSummary {
            id: p.id,
            name: p.name,
            status: p.status,
        })
        .collect();
    Ok(BridgeMessage::SyncSnapshot {
        threads,
        messages,
        workers,
        tunnels,
    })
}

// ---------------------------------------------------------------------------
// RFC 6455 WebSocket framing
// ---------------------------------------------------------------------------

/// `Sec-WebSocket-Accept` for a client key (RFC 6455 §4.2.2).
pub fn ws_accept_key(key: &str) -> String {
    const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let mut hasher = Sha1::new();
    hasher.update(key.as_bytes());
    hasher.update(GUID.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(hasher.finalize())
}

/// Encode one server → client text frame (unmasked, FIN set).
pub fn ws_encode_frame(payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0x81];
    if payload.len() < 126 {
        out.push(payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        out.push(126);
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

enum WsRead {
    /// A complete text message (fragments already assembled).
    Text(String),
    /// The peer closed cleanly.
    Closed,
}

/// Read one complete text message from a client socket: handles the
/// 126/127 length forms, client masking, fragmentation (continuation
/// frames are assembled), ping → pong, and close → `Closed`. Binary
/// frames are a protocol error (this bridge is text-only, DESIGN.md
/// §1.2). Returns `Err` on any other protocol violation.
///
/// `write` is the shared socket writer (tokio Mutex: the guard is held
/// across the pong write, so it must be `Send`).
async fn ws_read_message(
    stream: &mut (impl AsyncReadExt + Unpin),
    write: &Arc<tokio::sync::Mutex<tokio::net::tcp::OwnedWriteHalf>>,
) -> io::Result<WsRead> {
    let mut assembled: Vec<u8> = Vec::new();
    let mut started = false;
    loop {
        let mut head = [0u8; 2];
        stream.read_exact(&mut head).await?;
        let fin = head[0] & 0x80 != 0;
        let opcode = head[0] & 0x0f;
        let masked = head[1] & 0x80 != 0;
        let mut len = (head[1] & 0x7f) as u64;
        if len == 126 {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext).await?;
            len = u16::from_be_bytes(ext) as u64;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            stream.read_exact(&mut ext).await?;
            len = u64::from_be_bytes(ext);
        }
        if len > MAX_HTTP_BODY as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "WebSocket frame too large",
            ));
        }
        let mask = if masked {
            let mut m = [0u8; 4];
            stream.read_exact(&mut m).await?;
            Some(m)
        } else {
            None
        };
        let mut payload = vec![0u8; len as usize];
        if len > 0 {
            stream.read_exact(&mut payload).await?;
        }
        if let Some(m) = mask {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= m[i % 4];
            }
        }
        match opcode {
            0x9 => {
                // Ping → pong with the same payload.
                let mut pong = vec![0x8a];
                pong.push(payload.len() as u8);
                pong.extend_from_slice(&payload);
                let mut w = write.lock().await;
                let _ = w.write_all(&pong).await;
                continue;
            }
            0x8 => return Ok(WsRead::Closed),
            0x0 | 0x1 => {
                if opcode == 0x1 {
                    started = true;
                } else if !started {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "continuation frame without a starting text frame",
                    ));
                }
                assembled.extend_from_slice(&payload);
                if fin {
                    let text = String::from_utf8(assembled).map_err(|_| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "WebSocket text is not valid UTF-8",
                        )
                    })?;
                    return Ok(WsRead::Text(text));
                }
            }
            0x2 => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "binary WebSocket frames are not accepted (text-only bridge)",
                ));
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unknown WebSocket opcode",
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP plumbing (hand-rolled: no axum/hyper in the offline cache)
// ---------------------------------------------------------------------------

struct HttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

async fn read_http_request(stream: &mut TcpStream) -> io::Result<HttpRequest> {
    let mut head = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    loop {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "connection closed before request head",
            ));
        }
        head.push(byte[0]);
        if head.ends_with(b"\r\n\r\n") || head.len() > 16_384 {
            break;
        }
    }
    let head_text = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head_text.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if content_length > MAX_HTTP_BODY {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HTTP body too large",
        ));
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        stream.read_exact(&mut body).await?;
    }
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (
            p.to_string(),
            q.split('&')
                .filter_map(|kv| kv.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<HashMap<_, _>>(),
        ),
        None => (target, HashMap::new()),
    };
    Ok(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

async fn write_json(stream: &mut TcpStream, status: u16, body: &str) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    Ok(())
}

fn json_error(message: &str) -> String {
    serde_json::json!({ "ok": false, "error": message }).to_string()
}

// ---------------------------------------------------------------------------
// Bridge server
// ---------------------------------------------------------------------------

/// A `chat.send` forwarded to the Tauri side for dispatch. The Tauri
/// side answers through `ack_tx` once the message is enqueued (or
/// failed); the WS task then sends the `chat.ack` frame to the client.
pub struct InboundChatSend {
    pub device_id: String,
    pub client_msg_id: String,
    pub thread_id: String,
    pub raw_text: String,
    pub ack_tx: oneshot::Sender<ChatAck>,
}

/// The `chat.ack` payload the Tauri side returns for a `chat.send`.
#[derive(Debug, Clone)]
pub struct ChatAck {
    pub client_msg_id: String,
    pub server_msg_id: Option<String>,
    pub status: String,
}

/// Shared bridge state: the DB path, broadcast channel, live-client
/// senders (for targeted acks and forced disconnect on revoke), and the
/// inbound dispatch channel the Tauri side drains.
pub struct BridgeState {
    pub db_path: PathBuf,
    pub host_name: String,
    pub version: String,
    pub broadcast_tx: broadcast::Sender<String>,
    pub clients: Mutex<HashMap<String, mpsc::UnboundedSender<String>>>,
    pub inbound_tx: mpsc::UnboundedSender<InboundChatSend>,
}

impl BridgeState {
    pub fn new(
        db_path: PathBuf,
        host_name: String,
        version: String,
        inbound_tx: mpsc::UnboundedSender<InboundChatSend>,
    ) -> Self {
        let (broadcast_tx, _) = broadcast::channel(256);
        Self {
            db_path,
            host_name,
            version,
            broadcast_tx,
            clients: Mutex::new(HashMap::new()),
            inbound_tx,
        }
    }

    /// Publish one bridge message to every connected client. A client
    /// that fell behind (lagged receiver) simply misses that event —
    /// it re-syncs with `sync.snapshot` on reconnect.
    pub fn broadcast(&self, msg: &BridgeMessage) {
        if let Ok(json) = serde_json::to_string(msg) {
            let _ = self.broadcast_tx.send(json);
        }
    }

    /// Drop a revoked device's live socket: removing its sender closes
    /// the channel, which ends its WS writer task and then its socket.
    pub fn revoke_client(&self, device_id: &str) {
        if let Ok(mut clients) = self.clients.lock() {
            clients.remove(device_id);
        }
    }

    /// How many devices currently hold a live WebSocket.
    pub fn connected_count(&self) -> usize {
        self.clients.lock().map(|c| c.len()).unwrap_or(0)
    }
}

/// Bind the bridge listener. Loopback only, by design (see the module
/// docs): `127.0.0.1:47821` by default, never `0.0.0.0`.
pub async fn bind_bridge(port: u16) -> io::Result<TcpListener> {
    bind_bridge_on(std::net::Ipv4Addr::new(127, 0, 0, 1), port).await
}

/// Bind the bridge on one explicit address (M5 LAN opt-in, lan.rs).
/// The address must already have passed `validate_bind_address`;
/// `0.0.0.0` is refused here too, as a second line of defence.
pub async fn bind_bridge_on(
    ip: std::net::Ipv4Addr,
    port: u16,
) -> io::Result<TcpListener> {
    if ip.is_unspecified() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the bridge never binds 0.0.0.0 (all interfaces)",
        ));
    }
    TcpListener::bind(SocketAddr::from((ip, port))).await
}

/// Serve the bridge on an already-bound listener until the caller drops
/// it. Each connection is handled on its own task.
pub async fn serve_bridge(listener: TcpListener, state: Arc<BridgeState>) -> io::Result<()> {
    // A stable host id for the pair/exchange response.
    {
        let conn = crate::db::open_db(&state.db_path).map_err(io::Error::other)?;
        crate::db::apply_migrations(&conn).map_err(io::Error::other)?;
        let _ = ensure_host_id(&conn);
    }
    loop {
        let (stream, peer) = listener.accept().await?;
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            let _ = handle_connection(stream, peer, state).await;
        });
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    state: Arc<BridgeState>,
) -> io::Result<()> {
    let req = read_http_request(&mut stream).await?;
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/health") => {
            let body = serde_json::json!({
                "ok": true,
                "hostName": state.host_name,
                "version": state.version,
            })
            .to_string();
            write_json(&mut stream, 200, &body).await
        }
        ("POST", "/api/pair/exchange") => handle_pair_exchange(&mut stream, &req, &state).await,
        ("POST", "/api/devices/revoke") => handle_revoke(&mut stream, &req, &state).await,
        ("GET", "/ws") => handle_ws_upgrade(stream, peer, &req, state).await,
        _ => write_json(&mut stream, 404, &json_error("not found")).await,
    }
}

#[derive(Debug, Deserialize)]
struct PairExchangeBody {
    #[serde(rename = "pairingCode")]
    pairing_code: String,
    #[serde(rename = "deviceName")]
    device_name: String,
    platform: String,
}

async fn handle_pair_exchange(
    stream: &mut TcpStream,
    req: &HttpRequest,
    state: &Arc<BridgeState>,
) -> io::Result<()> {
    let body: PairExchangeBody = match serde_json::from_slice(&req.body) {
        Ok(b) => b,
        Err(_) => {
            return write_json(stream, 400, &json_error("invalid JSON body")).await;
        }
    };
    let conn = crate::db::open_db(&state.db_path).map_err(io::Error::other)?;
    let consumed = consume_pairing_nonce(&conn, &body.pairing_code).map_err(io::Error::other)?;
    if !consumed {
        // Deliberately vague: the code is invalid, expired, or already
        // used — the caller cannot tell which.
        return write_json(
            stream,
            401,
            &json_error("invalid or expired pairing code"),
        )
        .await;
    }
    let (token, _device_id) =
        match issue_device_token(&conn, &body.device_name, &body.platform) {
            Ok(t) => t,
            Err(e) => {
                return write_json(stream, 400, &json_error(&e.to_string())).await;
            }
        };
    let host_id = ensure_host_id(&conn).map_err(io::Error::other)?;
    let body = serde_json::json!({ "deviceToken": token, "hostId": host_id }).to_string();
    write_json(stream, 200, &body).await
}

#[derive(Debug, Deserialize)]
struct RevokeBody {
    #[serde(rename = "device_id")]
    device_id: String,
}

async fn handle_revoke(
    stream: &mut TcpStream,
    req: &HttpRequest,
    state: &Arc<BridgeState>,
) -> io::Result<()> {
    let body: RevokeBody = match serde_json::from_slice(&req.body) {
        Ok(b) => b,
        Err(_) => {
            return write_json(stream, 400, &json_error("invalid JSON body")).await;
        }
    };
    let Some(auth) = req.headers.get("authorization") else {
        return write_json(stream, 401, &json_error("missing Authorization header")).await;
    };
    let Some(token) = auth.strip_prefix("Bearer ").map(str::trim) else {
        return write_json(stream, 401, &json_error("expected Bearer token")).await;
    };
    let conn = crate::db::open_db(&state.db_path).map_err(io::Error::other)?;
    let Some(device) = authenticate_device(&conn, token, None).map_err(io::Error::other)?
    else {
        return write_json(stream, 401, &json_error("invalid or revoked token")).await;
    };
    // Self-revoke only: the token must belong to the device named.
    if device.id != body.device_id {
        return write_json(
            stream,
            401,
            &json_error("a device can only revoke itself over HTTP"),
        )
        .await;
    }
    let revoked = revoke_device(&conn, &body.device_id).map_err(io::Error::other)?;
    state.revoke_client(&body.device_id);
    let body = serde_json::json!({ "revoked": revoked }).to_string();
    write_json(stream, 200, &body).await
}

async fn handle_ws_upgrade(
    stream: TcpStream,
    peer: SocketAddr,
    req: &HttpRequest,
    state: Arc<BridgeState>,
) -> io::Result<()> {
    let Some(key) = req.headers.get("sec-websocket-key") else {
        let mut s = stream;
        return write_json(&mut s, 400, &json_error("missing Sec-WebSocket-Key")).await;
    };
    let Some(token) = req.query.get("token") else {
        let mut s = stream;
        return write_json(&mut s, 401, &json_error("missing token query parameter")).await;
    };
    let conn = crate::db::open_db(&state.db_path).map_err(io::Error::other)?;
    let peer_ip = peer.ip().to_string();
    let Some(device) = authenticate_device(&conn, token, Some(&peer_ip)).map_err(io::Error::other)?
    else {
        let mut s = stream;
        return write_json(&mut s, 401, &json_error("invalid or revoked token")).await;
    };
    let mut stream = stream;
    let accept = ws_accept_key(key);
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream.write_all(response.as_bytes()).await?;
    run_ws_session(stream, device, state).await
}

async fn run_ws_session(
    stream: TcpStream,
    device: PairedDevice,
    state: Arc<BridgeState>,
) -> io::Result<()> {
    let (read_half, write_half) = stream.into_split();
    let writer: Arc<tokio::sync::Mutex<tokio::net::tcp::OwnedWriteHalf>> =
        Arc::new(tokio::sync::Mutex::new(write_half));
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    {
        let mut clients = state.clients.lock().unwrap();
        clients.insert(device.id.clone(), tx);
    }
    // Send the snapshot immediately, before the read loop starts, so a
    // reconnecting client hydrates even if it sends nothing.
    {
        let conn = crate::db::open_db(&state.db_path).map_err(io::Error::other)?;
        if let Ok(snapshot) = build_snapshot(&conn) {
            if let Ok(json) = serde_json::to_string(&snapshot) {
                let frame = ws_encode_frame(json.as_bytes());
                let mut w = writer.lock().await;
                if w.write_all(&frame).await.is_err() {
                    state.revoke_client(&device.id);
                    return Ok(());
                }
            }
        }
    }
    // Writer task: broadcasts + targeted sends → this socket.
    let mut broadcast_rx = state.broadcast_tx.subscribe();
    let writer_clone = Arc::clone(&writer);
    let device_id = device.id.clone();
    let state_clone = Arc::clone(&state);
    let writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                msg = rx.recv() => {
                    let Some(text) = msg else { break };
                    let frame = ws_encode_frame(text.as_bytes());
                    let mut w = writer_clone.lock().await;
                    if w.write_all(&frame).await.is_err() { break; }
                }
                msg = broadcast_rx.recv() => {
                    let Ok(text) = msg else { break };
                    let frame = ws_encode_frame(text.as_bytes());
                    let mut w = writer_clone.lock().await;
                    if w.write_all(&frame).await.is_err() { break; }
                }
            }
        }
        state_clone.revoke_client(&device_id);
    });
    // Reader task: this socket → dispatch (via the inbound channel).
    let mut read_half = read_half;
    let writer_for_read = Arc::clone(&writer);
    let state_for_read = Arc::clone(&state);
    let device_id = device.id.clone();
    loop {
        match ws_read_message(&mut read_half, &writer_for_read).await {
            Ok(WsRead::Text(text)) => {
                let msg: BridgeMessage = match serde_json::from_str(&text) {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                if let BridgeMessage::ChatSend {
                    client_msg_id,
                    thread_id,
                    raw_text,
                } = msg
                {
                    if let Err(e) = validate_chat_send(&BridgeMessage::ChatSend {
                        client_msg_id: client_msg_id.clone(),
                        thread_id: thread_id.clone(),
                        raw_text: raw_text.clone(),
                    }) {
                        let ack = BridgeMessage::ChatAck {
                            client_msg_id: client_msg_id.clone(),
                            server_msg_id: None,
                            status: format!("failed: {e}"),
                        };
                        if let Ok(json) = serde_json::to_string(&ack) {
                            let frame = ws_encode_frame(json.as_bytes());
                            let mut w = writer_for_read.lock().await;
                            if w.write_all(&frame).await.is_err() {
                                break;
                            }
                        }
                        continue;
                    }
                    // The thread must exist before dispatch accepts it.
                    let thread_ok = {
                        let conn = crate::db::open_db(&state_for_read.db_path)
                            .map_err(io::Error::other)?;
                        conn.query_row(
                            "SELECT COUNT(*) FROM threads WHERE id = ?1",
                            params![thread_id],
                            |row| row.get::<_, i64>(0),
                        )
                        .map_err(io::Error::other)?
                            > 0
                    };
                    if !thread_ok {
                        let ack = BridgeMessage::ChatAck {
                            client_msg_id: client_msg_id.clone(),
                            server_msg_id: None,
                            status: "failed: unknown thread".to_string(),
                        };
                        if let Ok(json) = serde_json::to_string(&ack) {
                            let frame = ws_encode_frame(json.as_bytes());
                            let mut w = writer_for_read.lock().await;
                            if w.write_all(&frame).await.is_err() {
                                break;
                            }
                        }
                        continue;
                    }
                    let (ack_tx, ack_rx) = oneshot::channel::<ChatAck>();
                    let sent = state_for_read.inbound_tx.send(InboundChatSend {
                        device_id: device_id.clone(),
                        client_msg_id: client_msg_id.clone(),
                        thread_id,
                        raw_text,
                        ack_tx,
                    });
                    if sent.is_err() {
                        break;
                    }
                    // Wait for the Tauri side to enqueue (bounded wait —
                    // a dead dispatcher must not hang the socket).
                    let ack = match tokio::time::timeout(
                        std::time::Duration::from_secs(30),
                        ack_rx,
                    )
                    .await
                    {
                        Ok(Ok(ack)) => ack,
                        _ => ChatAck {
                            client_msg_id: client_msg_id.clone(),
                            server_msg_id: None,
                            status: "failed: dispatch timeout".to_string(),
                        },
                    };
                    let ack_msg = BridgeMessage::ChatAck {
                        client_msg_id: ack.client_msg_id,
                        server_msg_id: ack.server_msg_id,
                        status: ack.status,
                    };
                    if let Ok(json) = serde_json::to_string(&ack_msg) {
                        let frame = ws_encode_frame(json.as_bytes());
                        let mut w = writer_for_read.lock().await;
                        if w.write_all(&frame).await.is_err() {
                            break;
                        }
                    }
                }
                // Any other message type from a client is ignored: the
                // bridge is not a chat relay for client-originated
                // snapshots or status events.
            }
            Ok(WsRead::Closed) => break,
            Err(_) => break,
        }
    }
    // Reader ended: drop the client sender (ends the writer task) and
    // remove the client.
    state.revoke_client(&device.id);
    writer_task.abort();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{apply_migrations, open_db};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn test_db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relaydesk.db");
        let conn = open_db(&path).unwrap();
        apply_migrations(&conn).unwrap();
        (dir, conn)
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn ws_accept_key_matches_rfc6455_example() {
        // RFC 6455 §1.3 example.
        assert_eq!(
            ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn ws_frame_round_trip_short_and_long() {
        for payload in [b"hi".as_slice(), &[b'x'; 200], &[b'y'; 70_000]] {
            let frame = ws_encode_frame(payload);
            // First byte 0x81 (FIN + text), then the length form.
            assert_eq!(frame[0], 0x81);
            if payload.len() < 126 {
                assert_eq!(frame[1] as usize, payload.len());
                assert_eq!(&frame[2..], payload);
            } else if payload.len() <= 65_535 {
                assert_eq!(frame[1], 126);
                assert_eq!(
                    u16::from_be_bytes([frame[2], frame[3]]) as usize,
                    payload.len()
                );
                assert_eq!(&frame[4..], payload);
            } else {
                assert_eq!(frame[1], 127);
                assert_eq!(
                    u64::from_be_bytes(frame[2..10].try_into().unwrap()) as usize,
                    payload.len()
                );
                assert_eq!(&frame[10..], payload);
            }
        }
    }

    #[test]
    fn pairing_code_is_32_chars_and_single_use() {
        let (_dir, conn) = test_db();
        let code = generate_pairing_code();
        assert_eq!(code.len(), 32);
        assert!(code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() && c != 'I' && c != 'L' && c != 'O'));
        // The stored row holds the hash, never the code itself.
        let (code, _exp) = create_pairing_nonce(&conn).unwrap();
        let stored: String = conn
            .query_row(
                "SELECT code_hash FROM pairing_nonces",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, sha256_hex(code.as_bytes()));
        assert_ne!(stored, code);
        // First consume succeeds, second fails (single-use).
        assert!(consume_pairing_nonce(&conn, &code).unwrap());
        assert!(!consume_pairing_nonce(&conn, &code).unwrap());
        // A wrong code never consumes.
        assert!(!consume_pairing_nonce(&conn, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").unwrap());
    }

    #[test]
    fn pairing_nonce_expires() {
        let (_dir, conn) = test_db();
        let code = generate_pairing_code();
        conn.execute(
            "INSERT INTO pairing_nonces (code_hash, expires_at, used_at) VALUES (?1, ?2, NULL)",
            params![sha256_hex(code.as_bytes()), now_ms() - 1],
        )
        .unwrap();
        assert!(!consume_pairing_nonce(&conn, &code).unwrap());
    }

    #[test]
    fn device_token_auth_and_revoke() {
        let (_dir, conn) = test_db();
        let (token, device_id) = issue_device_token(&conn, "Pixel 8", "android").unwrap();
        assert_eq!(token.len(), 64);
        // Stored as a hash, never plaintext.
        let stored: String = conn
            .query_row(
                "SELECT token_hash FROM paired_devices WHERE id = ?1",
                params![device_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, sha256_hex(token.as_bytes()));
        assert_ne!(stored, token);
        // Authenticates while live.
        let device = authenticate_device(&conn, &token, Some("127.0.0.1"))
            .unwrap()
            .unwrap();
        assert_eq!(device.id, device_id);
        assert_eq!(device.device_name, "Pixel 8");
        // A wrong token does not authenticate.
        assert!(authenticate_device(&conn, "00", None).unwrap().is_none());
        // Revoke: the same token stops working immediately.
        assert!(revoke_device(&conn, &device_id).unwrap());
        assert!(!revoke_device(&conn, &device_id).unwrap());
        assert!(authenticate_device(&conn, &token, None).unwrap().is_none());
        // The list view never exposes the token hash.
        let views = list_paired_devices(&conn).unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].id, device_id);
        let view = PairedDeviceView::from(&views[0]);
        let json = serde_json::to_string(&view).unwrap();
        assert!(!json.contains("token"));
        assert!(!json.contains(&stored));
    }

    #[test]
    fn bridge_message_wire_shapes_match_design() {
        // DESIGN.md §4.3: {"type":"chat.send","clientMsgId":…} etc.
        let send = BridgeMessage::ChatSend {
            client_msg_id: "c-1".into(),
            thread_id: "thread-general".into(),
            raw_text: "@claude_1 hi".into(),
        };
        let json = serde_json::to_string(&send).unwrap();
        assert_eq!(
            json,
            r#"{"type":"chat.send","clientMsgId":"c-1","threadId":"thread-general","rawText":"@claude_1 hi"}"#
        );
        let ack = BridgeMessage::ChatAck {
            client_msg_id: "c-1".into(),
            server_msg_id: Some("msg-1".into()),
            status: "queued".into(),
        };
        let json = serde_json::to_string(&ack).unwrap();
        assert!(json.contains(r#""type":"chat.ack""#));
        assert!(json.contains(r#""serverMsgId":"msg-1""#));
        // Round-trip through the enum.
        let parsed: BridgeMessage = serde_json::from_str(&json).unwrap();
        assert!(matches!(parsed, BridgeMessage::ChatAck { .. }));
    }

    #[test]
    fn validate_chat_send_rejects_bad_input() {
        let ok = BridgeMessage::ChatSend {
            client_msg_id: "c-1".into(),
            thread_id: "thread-general".into(),
            raw_text: "@auto hello".into(),
        };
        assert!(validate_chat_send(&ok).is_ok());
        let empty = BridgeMessage::ChatSend {
            client_msg_id: "c-1".into(),
            thread_id: "thread-general".into(),
            raw_text: "   ".into(),
        };
        assert!(validate_chat_send(&empty).is_err());
        let huge = BridgeMessage::ChatSend {
            client_msg_id: "c-1".into(),
            thread_id: "thread-general".into(),
            raw_text: "x".repeat(MAX_CHAT_TEXT_LEN + 1),
        };
        assert!(validate_chat_send(&huge).is_err());
    }

    #[test]
    fn snapshot_contains_seed_state() {
        let (_dir, conn) = test_db();
        let snap = build_snapshot(&conn).unwrap();
        let BridgeMessage::SyncSnapshot {
            threads,
            messages,
            workers,
            tunnels,
        } = snap
        else {
            panic!("expected sync.snapshot");
        };
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].id, "thread-general");
        assert!(messages.is_empty());
        assert!(workers.is_empty());
        assert!(tunnels.is_empty());
    }

    // -- Live loopback server tests -------------------------------------
    // These exercise the real HTTP + WebSocket wire protocol on
    // 127.0.0.1 with an ephemeral port: health, pair exchange,
    // WS auth, snapshot, chat.send → ack, and broadcast delivery.

    struct TestServer {
        addr: SocketAddr,
        inbound_rx: Option<mpsc::UnboundedReceiver<InboundChatSend>>,
        handle: tokio::task::JoinHandle<()>,
    }

    async fn start_test_server(db_path: PathBuf) -> TestServer {
        let (inbound_tx, inbound_rx) = mpsc::unbounded_channel::<InboundChatSend>();
        let state = Arc::new(BridgeState::new(
            db_path,
            "RelayDesk-Test".to_string(),
            "0.1.0".to_string(),
            inbound_tx,
        ));
        let listener = bind_bridge(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = serve_bridge(listener, state).await;
        });
        TestServer {
            addr,
            inbound_rx: Some(inbound_rx),
            handle,
        }
    }

    async fn http_request(
        addr: SocketAddr,
        raw: &[u8],
    ) -> (String, Vec<u8>) {
        let mut s = TcpStream::connect(addr).await.unwrap();
        s.write_all(raw).await.unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match s.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        let (head, body) = match text.split_once("\r\n\r\n") {
            Some((h, b)) => (h.to_string(), b.as_bytes().to_vec()),
            None => (text.clone(), Vec::new()),
        };
        (head, body)
    }

    fn ws_client_frame(text: &str) -> Vec<u8> {
        // A masked client text frame (single frame, FIN set).
        let payload = text.as_bytes();
        let mut out = vec![0x81];
        if payload.len() < 126 {
            out.push(0x80 | payload.len() as u8);
        } else {
            out.push(0x80 | 126);
            out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        let mask = [0x11u8, 0x22, 0x33, 0x44];
        out.extend_from_slice(&mask);
        for (i, b) in payload.iter().enumerate() {
            out.push(b ^ mask[i % 4]);
        }
        out
    }

    async fn ws_read_server_frame(s: &mut TcpStream) -> String {
        let mut head = [0u8; 2];
        s.read_exact(&mut head).await.unwrap();
        assert_eq!(head[0], 0x81, "server frames are unmasked text");
        let mut len = (head[1] & 0x7f) as usize;
        if len == 126 {
            let mut ext = [0u8; 2];
            s.read_exact(&mut ext).await.unwrap();
            len = u16::from_be_bytes(ext) as usize;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            s.read_exact(&mut ext).await.unwrap();
            len = u64::from_be_bytes(ext) as usize;
        }
        let mut payload = vec![0u8; len];
        s.read_exact(&mut payload).await.unwrap();
        String::from_utf8(payload).unwrap()
    }

    #[tokio::test]
    async fn bridge_health_pair_exchange_and_ws_flow() {
        let (dir, conn) = test_db();
        let db_path = dir.path().join("relaydesk.db");
        drop(conn);
        let mut server = start_test_server(db_path.clone()).await;
        // Drive the "Tauri side": take the inbound channel and ack every
        // chat.send with a fake server message id, as the real
        // dispatcher would after enqueueing.
        let mut inbound_rx = server.inbound_rx.take().unwrap();
        tokio::spawn(async move {
            while let Some(send) = inbound_rx.recv().await {
                let _ = send.ack_tx.send(ChatAck {
                    client_msg_id: send.client_msg_id,
                    server_msg_id: Some("msg-test-1".to_string()),
                    status: "queued".to_string(),
                });
            }
        });

        // GET /api/health — no auth.
        let (head, body) = http_request(
            server.addr,
            b"GET /api/health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert!(head.starts_with("HTTP/1.1 200"), "head: {head}");
        let health: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(health["ok"], true);
        assert_eq!(health["hostName"], "RelayDesk-Test");

        // Pair exchange with a fresh code.
        let conn = open_db(&db_path).unwrap();
        let (code, _exp) = create_pairing_nonce(&conn).unwrap();
        drop(conn);
        let body_json = serde_json::json!({
            "pairingCode": code,
            "deviceName": "Test Phone",
            "platform": "android",
        })
        .to_string();
        let req = format!(
            "POST /api/pair/exchange HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body_json.len(),
            body_json
        );
        let (head, body) = http_request(server.addr, req.as_bytes()).await;
        assert!(head.starts_with("HTTP/1.1 200"), "head: {head}");
        let exchanged: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let token = exchanged["deviceToken"].as_str().unwrap().to_string();
        assert_eq!(token.len(), 64);
        assert!(exchanged["hostId"].as_str().unwrap().starts_with("host-"));

        // The same code cannot be exchanged twice.
        let (head, _) = http_request(server.addr, req.as_bytes()).await;
        assert!(head.starts_with("HTTP/1.1 401"), "head: {head}");

        // WebSocket upgrade with the token → snapshot arrives first.
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        let mut ws = TcpStream::connect(server.addr).await.unwrap();
        let upgrade = format!(
            "GET /ws?token={token} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        ws.write_all(upgrade.as_bytes()).await.unwrap();
        let mut head_buf = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let n = ws.read(&mut byte).await.unwrap();
            if n == 0 {
                break;
            }
            head_buf.push(byte[0]);
            if head_buf.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let head_text = String::from_utf8_lossy(&head_buf).into_owned();
        assert!(
            head_text.starts_with("HTTP/1.1 101"),
            "upgrade head: {head_text}"
        );
        assert!(head_text.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
        let snapshot = ws_read_server_frame(&mut ws).await;
        assert!(snapshot.contains(r#""type":"sync.snapshot""#));
        assert!(snapshot.contains("thread-general"));

        // chat.send → the test's inbound drain acks it (as the real
        // dispatcher would after enqueueing); the client must receive
        // a chat.ack with the server message id.
        let send = serde_json::json!({
            "type": "chat.send",
            "clientMsgId": "c-9",
            "threadId": "thread-general",
            "rawText": "@auto hello",
        })
        .to_string();
        ws.write_all(&ws_client_frame(&send)).await.unwrap();
        let ack = ws_read_server_frame(&mut ws).await;
        assert!(ack.contains(r#""type":"chat.ack""#), "ack: {ack}");
        assert!(ack.contains(r#""clientMsgId":"c-9""#));
        assert!(ack.contains(r#""serverMsgId":"msg-test-1""#));
        assert!(ack.contains(r#""status":"queued""#));
        server.handle.abort();
    }

    #[tokio::test]
    async fn ws_upgrade_rejects_bad_token() {
        let (dir, conn) = test_db();
        let db_path = dir.path().join("relaydesk.db");
        drop(conn);
        let server = start_test_server(db_path).await;
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        let (head, _) = http_request(
            server.addr,
            format!(
                "GET /ws?token=badtoken HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
            )
            .as_bytes(),
        )
        .await;
        assert!(head.starts_with("HTTP/1.1 401"), "head: {head}");
        server.handle.abort();
    }

    #[tokio::test]
    async fn revoked_device_cannot_connect_ws() {
        let (dir, conn) = test_db();
        let db_path = dir.path().join("relaydesk.db");
        let (token, device_id) = issue_device_token(&conn, "Old Phone", "ios").unwrap();
        assert!(revoke_device(&conn, &device_id).unwrap());
        drop(conn);
        let server = start_test_server(db_path).await;
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        let (head, _) = http_request(
            server.addr,
            format!(
                "GET /ws?token={token} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
            )
            .as_bytes(),
        )
        .await;
        assert!(head.starts_with("HTTP/1.1 401"), "head: {head}");
        server.handle.abort();
    }

    /// M5: the LAN bind path binds a real discovered LAN address (not
    /// loopback, not 0.0.0.0). This is the exact path the desktop app
    /// uses when `bridge_bind_mode` = `lan`. The HTTP round-trip over a
    /// non-loopback address is NOT exercised here: this sandbox blocks
    /// outbound TCP to non-loopback addresses, so the serving itself is
    /// covered by the loopback flow test above (same `serve_bridge`).
    #[tokio::test]
    async fn lan_bind_serves_health_on_discovered_ip() {
        use crate::lan::local_lan_ips;
        let ips = local_lan_ips();
        assert!(
            !ips.is_empty(),
            "no LAN IP discovered on this machine — cannot test LAN bind"
        );
        let ip = ips[0];
        let listener = bind_bridge_on(ip, 0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert_eq!(addr.ip(), std::net::IpAddr::V4(ip));
        assert_ne!(addr.port(), 0, "ephemeral port must be assigned");
    }
}
