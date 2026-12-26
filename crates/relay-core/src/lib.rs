//! Shared Rust logic for RelayDesk (M1 + M2 + M3).
//!
//! M1 owns the SQLite database: opening it with the DATABASE.md §1.3
//! pragmas, applying `migrations/001_init.sql` verbatim, crash recovery
//! per DATABASE.md §7, and the read queries the Tauri commands expose.
//!
//! M2 adds the relay engine as pure, unit-testable logic (no webview
//! dependency in this crate):
//! * `router` — @mention parsing and @alias / @auto / @all resolution
//!   (DESIGN.md §3.1).
//! * `queue` — the persistent per-worker FIFO in `worker_queue`
//!   (DATABASE.md §3.3, FLOWCHART.md §3, max concurrency 1).
//! * `completion` — hybrid completion detection (streaming indicator +
//!   text-stability debounce) and URL extraction (DESIGN.md §3.4).
//! * `worker` — partition directories and the JavaScript a worker webview
//!   runs: pre-load guard, prompt injection, completion observer
//!   (DESIGN.md §2.1, §2.4, §3.4).
//!
//! M3 adds the split-tunnel engine, still as pure logic — the live
//! `wireproxy` child process is managed by the Tauri side:
//! * `crypto` — AES-256-GCM for BYOK secrets (DATABASE.md §5).
//! * `secret_store` — the OS-keychain boundary for the master key.
//! * `tunnel` — tunnel profiles, per-worker routing, Smart bypass
//!   decisions, the fail-closed kill switch, the pre-flight geo guard.
//! * `sidecar` — `wireproxy` binary resolution, ephemeral config
//!   materialisation, SOCKS5 handshake/probe, exit-country probe.
//! * `smart_proxy` — the Rust HTTP CONNECT Smart Auto-Bypass proxy
//!   (DESIGN.md §2.3).
//!
//! M4 adds the built-in browser and the mobile bridge, still as pure
//! logic — the live webviews and the server task are owned by the
//! Tauri side (`browser_host.rs`, `bridge_host.rs`):
//! * `browser` — `browser_tabs` SQLite CRUD, URL normalisation,
//!   per-tab partition / proxy / guard-script decisions (fail-closed
//!   for US mode without a tunnel).
//! * `bridge` — QR pairing codes (single-use, 5-minute TTL, SHA-256
//!   hashes only), 256-bit device tokens, paired-device CRUD, the
//!   WebSocket message contract (DESIGN.md §4.3), and the HTTP +
//!   WebSocket server itself, implemented directly on tokio: no axum
//!   or tungstenite exists in the offline cargo cache (crates.io is
//!   blocked), so the server speaks HTTP and RFC 6455 framing by hand
//!   with the exact wire contract of DESIGN.md §4.2–§4.3. It binds
//!   loopback only (`127.0.0.1:47821`), never `0.0.0.0`.
//!
//! M5 adds RelayClient support, still as pure logic — the mobile app
//! itself lives in `apps/relayclient/`:
//! * `lan` — the opt-in LAN bind for the bridge (one explicit
//!   private/Tailscale address, never `0.0.0.0`), LAN endpoint
//!   discovery, and QR-payload parsing (DESIGN.md §4.1).
//! * `client_cache` — the RelayClient offline cache (DATABASE.md §6):
//!   paired hosts, cached threads/messages, pending-upload queue.
//! * `picker` — the visual element picker (DESIGN.md §3.5): selector
//!   building, overlay script, calibration state machine, persistence
//!   in `ai_accounts.custom_selectors_json`.
//! * `kpi` — PRD KPI measurement (dispatch latency, cold start, tunnel
//!   bytes) with honest "unmeasured" verdicts where no live tunnel
//!   exists.

pub mod bridge;
pub mod browser;
pub mod client_cache;
pub mod completion;
pub mod crypto;
pub mod db;
pub mod kpi;
pub mod lan;
pub mod picker;
pub mod queue;
pub mod router;
pub mod secret_store;
pub mod sidecar;
pub mod smart_proxy;
pub mod tunnel;
pub mod types;
pub mod util;
pub mod worker;

pub use bridge::{
    bind_bridge, bind_bridge_on, build_snapshot, consume_pairing_nonce, create_pairing_nonce,
    ensure_host_id, generate_device_token, generate_pairing_code, issue_device_token,
    list_paired_devices, revoke_device, serve_bridge, sha256_hex, validate_chat_send,
    ws_accept_key, ws_encode_frame, BridgeMessage, BridgeState, ChatAck,
    InboundChatSend, PairedDevice, PairedDeviceView, TunnelSummary,
    WorkerStatusView, BRIDGE_PORT, MAX_CHAT_TEXT_LEN, PAIRING_CODE_TTL_MS,
};
pub use browser::{
    create_browser_tab, delete_browser_tab, get_browser_tab, list_browser_tabs,
    normalize_url, set_active_browser_tab, set_browser_tab_mode, tab_guard_script,
    tab_partition, tab_proxy_url, update_browser_tab_url, BrowserTab,
};
pub use completion::{extract_urls_from_hrefs, extract_urls_from_text, merge_extracted_urls, CompletionTracker, Observation};
pub use client_cache::{
    apply_client_cache_schema, apply_snapshot, cache_stats, list_cached_messages,
    list_cached_threads, list_hosts, mark_message_failed, mark_message_synced,
    open_client_cache, pending_uploads, queue_pending_message, set_last_sync, upsert_host,
    CacheStats, CachedMessage, PairedHost,
};
pub use kpi::{measure_cold_start, measure_dispatch_latency, tunnel_cycle_bytes, ColdStartStats, LatencyStats, TunnelCycleBytes};
pub use lan::{
    build_qr_payload, lan_endpoints, local_lan_ips, parse_qr_payload, validate_bind_address,
    BridgeBind, QrPayload,
};
pub use picker::{
    apply_custom_selectors, build_selector, generalize_selector, get_custom_selectors,
    picker_overlay_script, picker_remove_script, save_custom_selectors, CustomSelectors,
    ElementInfo, PickerSession, PickerStep,
};
pub use crypto::{
    base64_decode, decrypt_config, encrypt_config, generate_master_key, parse_proxy_url,
    parse_wireguard_conf, validate_profile, MasterKey, ProxyUrl, WireGuardConfig,
};
pub use db::{
    apply_migrations, count_rows, crash_recovery, create_thread, delete_thread,
    get_driver_detail, get_setting, get_worker, insert_dispatch_diag, insert_worker,
    list_dispatch_diags, list_messages, list_site_drivers, list_threads,
    list_worker_infos, list_workers, mark_thread_read, open_db, rename_thread,
    update_worker_display_name_auto,
    search_messages, set_setting, set_worker_health, update_driver_stability,
    update_worker_status,
};
pub use queue::{
    complete_queue_item, enqueue_dispatch, fail_queue_item, list_queue, pop_next_pending, requeue_for_retry,
    queue_depth,
};
pub use router::{parse_mention, resolve_targets, ParsedMention, RouteError, Target, WorkerInfo};
pub use secret_store::{
    decrypt_profile_secret, encrypt_profile_secret, FileMasterKeyStore, MasterKeyStore,
    SecretError, UnavailableKeychain,
};
pub use sidecar::{
    materialize_ephemeral_conf, probe_exit_country, probe_socks5, redact_log_line,
    resolve_wireproxy_binary, socks5_connect, spawn_wireproxy, wait_for_socks5, ExitProbe,
    SpawnedWireproxy, WireproxyBinary, WireproxySource, SIDECAR_START_TIMEOUT,
};
pub use smart_proxy::{bind_smart_proxy, parse_connect_request, serve_smart_proxy, SmartProxyState};
pub use tunnel::{
    add_bypass_domain, check_geo_guard, delete_tunnel_profile, get_tunnel_profile,
    get_tunnel_profile_secret, insert_tunnel_profile, list_bypass_domains, list_tunnel_profiles,
    list_worker_routing, parse_country_response, remove_bypass_domain,
    reset_tunnel_profiles, set_default_tunnel_profile, set_tunnel_verified,
    set_worker_routing, update_tunnel_status, BypassDomain, GeoVerdict, KillSwitch,
    RouteDecision, TunnelProfile, WorkerRouting,
};
pub use types::{DispatchDiag, ExtractedUrl, Message, QueueItem, SiteDriver, SiteDriverDetail, Thread, Worker};
pub use util::{new_id, now_ms};
pub use worker::{init_script, init_script_direct, init_script_smart, init_script_tunnel, inject_script, login_state_script, login_state_script_manual, observer_script, partition_dir, profile_identifier};
