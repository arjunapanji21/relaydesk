//! Tunnel runtime (M3: PRD FR-NET-01–05, FR-GUARD-01–03; DESIGN.md §2.2–2.4).
//!
//! Owns the live, in-memory side of the tunnel: the spawned `wireproxy`
//! child process, the active session, the fail-closed kill switch, and
//! the shared state of the Smart Auto-Bypass proxy. Persistent data
//! (profiles, routing, bypass domains) lives in SQLite via `relay_core`.
//!
//! Honest limits, enforced here rather than papered over:
//! * `wireproxy` ships bundled inside the app (Tauri externalBin,
//!   fetched + checksum-verified in CI); resolution falls back to an
//!   explicit path / host `PATH` for dev builds. If no binary is found
//!   anywhere, `start_tunnel` refuses and the DB profile stays
//!   `disconnected`. It never pretends a tunnel is up.
//! * No OS keychain crate is available offline, so profile secrets are
//!   AES-256-GCM ciphertext in SQLite under a master key in a `0600`
//!   file in the app data dir (`FileMasterKeyStore`), labelled in the
//!   UI as local encrypted storage, not Keychain. Secrets are never
//!   written plaintext or logged; the decrypted config only ever
//!   exists in an ephemeral
//!   `0600` file that is deleted right after the sidecar binds.
//! * The exit-country probe has no TLS stack in this build, so an
//!   unobserved country is `Unknown` and the geo guard blocks
//!   geo-locked dispatch (fail-closed) instead of assuming "US".

use std::process::Child;
use std::sync::{Arc, Mutex};

use relay_core::{
    check_geo_guard, decrypt_profile_secret, get_tunnel_profile,
    get_tunnel_profile_secret, list_bypass_domains, list_worker_routing, probe_exit_country,
    probe_socks5, resolve_wireproxy_binary, set_tunnel_verified, spawn_wireproxy,
    update_tunnel_status, GeoVerdict, KillSwitch, SmartProxyState,
    FileMasterKeyStore, TunnelProfile, WireproxyBinary, WireproxySource, SIDECAR_START_TIMEOUT,
};
use relay_core::now_ms;
use rusqlite::Connection;
use serde::Serialize;

/// One live tunnel session: a profile whose sidecar is up and whose
/// exit was probed (country possibly unknown — see the module docs).
#[derive(Debug, Clone, Serialize)]
pub struct TunnelSession {
    pub profile_id: String,
    pub profile_name: String,
    pub socks_port: u16,
    /// Observed exit country, or `None` when the probe could not
    /// establish one (fail-closed: the geo guard blocks on this).
    pub exit_country: Option<String>,
    pub started_at_ms: i64,
}

/// Runtime snapshot the Tunnel view polls.
#[derive(Debug, Clone, Serialize)]
pub struct TunnelStatusView {
    /// "bundled" | "installed" | "not_installed"
    pub wireproxy: String,
    /// Whether a real OS keychain is available (false in this build).
    pub keychain_available: bool,
    /// "local_encrypted_file" — secret storage actually in use.
    pub secret_store: String,
    /// "disarmed" | "armed" | "triggered"
    pub kill_switch: String,
    pub kill_reason: Option<String>,
    pub session: Option<TunnelSession>,
    /// Loopback port of the Smart Auto-Bypass proxy, if it is listening.
    pub smart_port: Option<u16>,
    /// Whether the Smart proxy is currently accepting connections.
    pub smart_proxy_up: bool,
    /// Auto-connect the default profile on app startup (default on).
    pub auto_connect: bool,
    /// Last auto-connect failure, if any (manual Start still works).
    pub auto_connect_error: Option<String>,
}

/// Outcome of the pre-flight guard check for one worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardDecision {
    /// Dispatch may proceed.
    Allowed,
    /// Dispatch must not proceed; `reason` is a stable machine string
    /// (`kill_switch`, `tunnel_down`, `no_profile`, `geo_guard`) and
    /// `message` is the human explanation shown in the UI.
    Blocked { reason: &'static str, message: String },
}

/// The live tunnel runtime, held in `AppState`.
pub struct TunnelRuntime {
    /// Fail-closed kill switch (relay_core::tunnel::KillSwitch).
    pub kill_switch: Mutex<KillSwitch>,
    /// The active session, if any. Only one tunnel at a time (M3).
    pub session: Mutex<Option<TunnelSession>>,
    /// The spawned `wireproxy` child, if any.
    pub sidecar: Mutex<Option<Child>>,
    /// Binary resolution; re-probed by `recheck_environment`.
    pub wireproxy: Mutex<WireproxyBinary>,
    /// Directories checked first for the bundled sidecar binary.
    pub bundled_dirs: Vec<std::path::PathBuf>,
    /// Master-key store for profile secrets (local encrypted file).
    pub secret_store: FileMasterKeyStore,
    /// Shared state for the Smart Auto-Bypass proxy (bypass rules +
    /// the active tunnel's SOCKS5 address).
    pub smart_state: Arc<Mutex<SmartProxyState>>,
    /// Loopback port the Smart proxy listens on.
    pub smart_port: Option<u16>,
    /// Auto-connect default profile at startup (setting, default on).
    pub auto_connect: Mutex<bool>,
    pub auto_connect_error: Mutex<Option<String>>,
}

impl TunnelRuntime {
    pub fn new(
        smart_state: Arc<Mutex<SmartProxyState>>,
        smart_port: Option<u16>,
        master_key_path: std::path::PathBuf,
        bundled_dirs: Vec<std::path::PathBuf>,
    ) -> Self {
        Self {
            kill_switch: Mutex::new(KillSwitch::Disarmed),
            session: Mutex::new(None),
            sidecar: Mutex::new(None),
            wireproxy: Mutex::new(resolve_wireproxy_binary(&bundled_dirs, None)),
            bundled_dirs,
            secret_store: FileMasterKeyStore::new(master_key_path),
            smart_state,
            smart_port,
            auto_connect: Mutex::new(true),
            auto_connect_error: Mutex::new(None),
        }
    }

    pub fn set_auto_connect(&self, enabled: bool) {
        if let Ok(mut v) = self.auto_connect.lock() {
            *v = enabled;
        }
    }

    pub fn set_auto_connect_error(&self, error: Option<String>) {
        if let Ok(mut v) = self.auto_connect_error.lock() {
            *v = error;
        }
    }

    /// Re-probe wireproxy (bundled dirs first, then PATH) without
    /// restarting the app. Note: a GUI app inherits PATH at launch, so
    /// a fallback binary installed into a directory not on that PATH
    /// still needs an app restart — the guide in the UI says so.
    pub fn recheck_environment(&self) {
        if let Ok(mut w) = self.wireproxy.lock() {
            *w = resolve_wireproxy_binary(&self.bundled_dirs, None);
        }
    }

    fn lock_kill_switch(&self) -> Result<std::sync::MutexGuard<'_, KillSwitch>, String> {
        self.kill_switch.lock().map_err(|e| e.to_string())
    }

    /// Reload the Smart proxy's bypass rules from SQLite, keeping the
    /// current tunnel address. Called at startup and whenever a bypass
    /// domain or tunnel changes.
    pub fn refresh_smart_bypass(&self, conn: &Connection) -> Result<(), String> {
        let domains = list_bypass_domains(conn).map_err(|e| e.to_string())?;
        let mut state = self.smart_state.lock().map_err(|e| e.to_string())?;
        state.bypass_domains = domains;
        Ok(())
    }

    fn set_smart_tunnel_addr(&self, addr: Option<String>) -> Result<(), String> {
        let mut state = self.smart_state.lock().map_err(|e| e.to_string())?;
        state.tunnel_socks_addr = addr;
        Ok(())
    }

    /// The SOCKS5 proxy URL for a tunnel worker's webview, if the
    /// worker's profile currently has a live session.
    pub fn proxy_url_for_profile(&self, profile_id: &str) -> Option<String> {
        let session = self.session.lock().ok()?;
        let session = session.as_ref()?;
        if session.profile_id == profile_id {
            Some(format!("socks5://127.0.0.1:{}", session.socks_port))
        } else {
            None
        }
    }

    /// Start a tunnel for one profile (DESIGN.md §2.2 steps 1–4).
    /// Refuses honestly when the binary is missing, the profile has no
    /// stored secret, the kill switch is tripped, or the exit country
    /// is observed to differ from the profile's expected country.
    pub fn start_tunnel(
        &self,
        conn: &Connection,
        profile_id: &str,
    ) -> Result<TunnelSession, String> {
        {
            let ks = self.lock_kill_switch()?;
            if ks.is_triggered() {
                return Err(
                    "Kill switch is tripped — reset it in the Tunnel view before starting a tunnel"
                        .to_string(),
                );
            }
        }
        let profile: TunnelProfile = get_tunnel_profile(conn, profile_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("No tunnel profile named {profile_id}"))?;
        {
            let session = self.session.lock().map_err(|e| e.to_string())?;
            if let Some(active) = session.as_ref() {
                if active.profile_id == profile_id {
                    return Ok(active.clone());
                }
                return Err(format!(
                    "Tunnel '{}' is already running — stop it before starting another",
                    active.profile_name
                ));
            }
        }
        self.recheck_environment();
        let binary = match &*self.wireproxy.lock().map_err(|e| e.to_string())? {
            WireproxyBinary::Found { path, .. } => path.clone(),
            WireproxyBinary::NotInstalled => {
                let _ = update_tunnel_status(conn, profile_id, "error");
                return Err(
                    "wireproxy is not installed on this machine — install it to start a tunnel"
                        .to_string(),
                );
            }
        };
        if profile.secret_state == "missing" {
            let _ = update_tunnel_status(conn, profile_id, "error");
            return Err(
                "This profile has no stored secret — buat ulang profil dan tempel \
                 konfigurasi WireGuard agar secret-nya tersimpan terenkripsi"
                    .to_string(),
            );
        }
        let socks_port: u16 = match profile.local_socks_port {
            Some(port) => u16::try_from(port).map_err(|_| {
                "This profile's SOCKS port is out of range — fix the profile first".to_string()
            })?,
            None => {
                return Err(
                    "This profile has no local SOCKS port configured — fix the profile first"
                        .to_string(),
                );
            }
        };
        let (blob, nonce) = get_tunnel_profile_secret(conn, profile_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("No tunnel profile named {profile_id}"))?;
        if blob.is_empty() {
            let _ = update_tunnel_status(conn, profile_id, "error");
            return Err(
                "This profile claims a stored secret but none is saved — re-add the secret first"
                    .to_string(),
            );
        }
        let nonce_arr: [u8; 12] = nonce
            .as_slice()
            .try_into()
            .map_err(|_| "Stored tunnel secret has a bad nonce — re-add the secret first".to_string())?;
        let config_bytes = decrypt_profile_secret(&self.secret_store, &blob, &nonce_arr)
            .map_err(|e| e.to_string())?;
        let config_text = String::from_utf8(config_bytes)
            .map_err(|_| "Stored tunnel secret is not valid text — re-add the secret first".to_string())?;
        let _ = update_tunnel_status(conn, profile_id, "connecting");
        let socks_addr = format!("127.0.0.1:{socks_port}");
        let mut spawned = match spawn_wireproxy(&binary, &config_text, socks_port) {
            Ok(spawned) => spawned,
            Err(e) => {
                let _ = update_tunnel_status(conn, profile_id, "error");
                return Err(format!("Failed to start wireproxy: {e}"));
            }
        };
        // wait_ready keeps the ephemeral config on disk until the
        // SOCKS5 port answers (deleting it right after spawn raced
        // wireproxy's startup read — live bug 2026-12-21), deletes it
        // in every outcome, and surfaces wireproxy's own stderr
        // (redacted) so the failure is diagnosable.
        if let Err(detail) = spawned.wait_ready(&socks_addr, SIDECAR_START_TIMEOUT) {
            let _ = spawned.child.kill();
            let _ = update_tunnel_status(conn, profile_id, "error");
            return Err(format!("{detail} — tunnel not started"));
        }
        let mut child = spawned.child;
        let probe = probe_exit_country(&socks_addr);
        if !probe.reachable {
            let _ = child.kill();
            let _ = update_tunnel_status(conn, profile_id, "error");
            return Err(format!(
                "wireproxy is up but the exit-country probe failed after retrying: {} — tunnel not started",
                probe.detail
            ));
        }
        // Exit-country verdict at start time (DESIGN.md §2.2 step 3):
        // an *observed* country that differs from the profile's expected
        // country fails the start — the tunnel would exit in the wrong
        // place. An *unobserved* country (no TLS stack in this build)
        // does not fail the start; it is recorded as unknown and the
        // per-dispatch geo guard blocks geo-locked workers on it
        // (fail-closed). Starting with an unknown exit is only useful
        // for workers that do not require a US exit.
        if let Some(observed) = probe.country.as_deref() {
            if observed != profile.expected_country {
                let _ = child.kill();
                let _ = update_tunnel_status(conn, profile_id, "error");
                return Err(format!(
                    "Exit country check failed: observed {observed}, expected {} — tunnel not started (fail-closed)",
                    profile.expected_country
                ));
            }
        }
        let session = TunnelSession {
            profile_id: profile.id.clone(),
            profile_name: profile.name.clone(),
            socks_port,
            exit_country: probe.country.clone(),
            started_at_ms: now_ms(),
        };
        let _ = set_tunnel_verified(
            conn,
            profile_id,
            "",
            probe.country.as_deref().unwrap_or(""),
        );
        let _ = update_tunnel_status(conn, profile_id, "connected");
        {
            let mut sidecar = self.sidecar.lock().map_err(|e| e.to_string())?;
            *sidecar = Some(child);
            let mut session_guard = self.session.lock().map_err(|e| e.to_string())?;
            *session_guard = Some(session.clone());
        }
        self.set_smart_tunnel_addr(Some(socks_addr))?;
        self.lock_kill_switch()?.arm(&profile.id);
        Ok(session)
    }

    /// Stop the active tunnel (if any): kill the sidecar, clear the
    /// session, mark the profile disconnected, clear the Smart proxy's
    /// tunnel address, disarm the kill switch. A tripped kill switch is
    /// *not* disarmed by stopping — that needs an explicit reset.
    pub fn stop_tunnel(&self, conn: &Connection) -> Result<(), String> {
        let profile_id = {
            let mut session = self.session.lock().map_err(|e| e.to_string())?;
            let id = session.as_ref().map(|s| s.profile_id.clone());
            *session = None;
            id
        };
        {
            let mut sidecar = self.sidecar.lock().map_err(|e| e.to_string())?;
            if let Some(mut child) = sidecar.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        if let Some(id) = profile_id {
            let _ = update_tunnel_status(conn, &id, "disconnected");
        }
        self.set_smart_tunnel_addr(None)?;
        self.lock_kill_switch()?.disarm();
        Ok(())
    }

    /// Trip the fail-closed kill switch (DESIGN.md §2.2 step 4): kill the
    /// sidecar, clear the session, flip tunnel workers to
    /// `tunnel_offline`, mark the profile `error`, clear the Smart
    /// proxy's tunnel address. The first trip reason is kept until an
    /// explicit reset.
    pub fn trip_kill_switch(&self, conn: &Connection, reason: &str) -> Result<(), String> {
        let profile_id = {
            let mut session = self.session.lock().map_err(|e| e.to_string())?;
            let id = session.as_ref().map(|s| s.profile_id.clone());
            *session = None;
            id
        };
        {
            let mut sidecar = self.sidecar.lock().map_err(|e| e.to_string())?;
            if let Some(mut child) = sidecar.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        {
            let mut ks = self.lock_kill_switch()?;
            ks.trigger(profile_id.as_deref().unwrap_or("none"), reason);
        }
        if let Some(id) = profile_id {
            let _ = update_tunnel_status(conn, &id, "error");
        }
        let _ = conn.execute(
            "UPDATE ai_accounts SET status = 'tunnel_offline', updated_at = ?1 \
             WHERE network_mode = 'tunnel' AND status IN ('idle', 'busy', 'login_required')",
            [now_ms()],
        );
        self.set_smart_tunnel_addr(None)?;
        Ok(())
    }

    /// Disarm a tripped kill switch. Only allowed when no tunnel is
    /// running — resetting while a session is live would defeat the
    /// switch.
    pub fn reset_kill_switch(&self) -> Result<(), String> {
        {
            let session = self.session.lock().map_err(|e| e.to_string())?;
            if session.is_some() {
                return Err(
                    "A tunnel is running — stop it before resetting the kill switch".to_string(),
                );
            }
        }
        let mut ks = self.lock_kill_switch()?;
        ks.reset();
        Ok(())
    }

    /// Pre-flight guard for one worker (FR-GUARD-01–03). Direct workers
    /// always pass. Tunnel workers pass only when the kill switch is
    /// not tripped, their profile has a live session, and — when the
    /// account requires a US exit — the observed exit country matches.
    pub fn guard_allows(
        &self,
        conn: &Connection,
        account_id: &str,
    ) -> Result<GuardDecision, String> {
        let routing = list_worker_routing(conn).map_err(|e| e.to_string())?;
        let Some(worker) = routing.iter().find(|w| w.account_id == account_id) else {
            return Ok(GuardDecision::Allowed);
        };
        if worker.network_mode != "tunnel" {
            return Ok(GuardDecision::Allowed);
        }
        {
            let ks = self.lock_kill_switch()?;
            if ks.is_triggered() {
                return Ok(GuardDecision::Blocked {
                    reason: "kill_switch",
                    message: format!(
                        "Kill switch is tripped ({}) — dispatch is blocked until it is reset",
                        ks.reason().unwrap_or("tunnel dropped")
                    ),
                });
            }
        }
        let Some(profile_id) = worker.tunnel_profile_id.as_deref() else {
            return Ok(GuardDecision::Blocked {
                reason: "no_profile",
                message: "This worker routes through the tunnel but has no tunnel profile — pick one in the Tunnel view".to_string(),
            });
        };
        let session = {
            let session = self.session.lock().map_err(|e| e.to_string())?;
            session.clone()
        };
        let Some(session) = session.filter(|s| s.profile_id == profile_id) else {
            return Ok(GuardDecision::Blocked {
                reason: "tunnel_down",
                message: "The tunnel for this worker is not connected — start it in the Tunnel view first".to_string(),
            });
        };
        match check_geo_guard("US", session.exit_country.as_deref(), worker.require_us_exit) {
            GeoVerdict::Pass => Ok(GuardDecision::Allowed),
            GeoVerdict::Blocked(detail) => Ok(GuardDecision::Blocked {
                reason: "geo_guard",
                message: format!("Geo guard: {detail} — dispatch blocked (fail-closed)"),
            }),
        }
    }

    /// Runtime snapshot for the Tunnel view. When a session is active
    /// but its SOCKS5 port no longer answers, the kill switch trips
    /// here (the sidecar died) — the status read is the health check.
    pub fn status(&self, conn: &Connection) -> Result<TunnelStatusView, String> {
        let session = {
            let session = self.session.lock().map_err(|e| e.to_string())?;
            session.clone()
        };
        if let Some(session) = &session {
            let socks_addr = format!("127.0.0.1:{}", session.socks_port);
            if !probe_socks5(&socks_addr) {
                self.trip_kill_switch(conn, "wireproxy sidecar stopped answering")?;
            }
        }
        let ks = self.lock_kill_switch()?;
        Ok(TunnelStatusView {
            wireproxy: match &*self.wireproxy.lock().map_err(|e| e.to_string())? {
                WireproxyBinary::Found {
                    source: WireproxySource::Bundled,
                    ..
                } => "bundled".to_string(),
                WireproxyBinary::Found { .. } => "installed".to_string(),
                WireproxyBinary::NotInstalled => "not_installed".to_string(),
            },
            keychain_available: false,
            secret_store: "local_encrypted_file".to_string(),
            kill_switch: ks.state_name().to_string(),
            kill_reason: ks.reason().map(str::to_string),
            session: {
                let session = self.session.lock().map_err(|e| e.to_string())?;
                session.clone()
            },
            smart_port: self.smart_port,
            smart_proxy_up: self.smart_port.is_some(),
            auto_connect: self.auto_connect.lock().map(|v| *v).unwrap_or(true),
            auto_connect_error: self
                .auto_connect_error
                .lock()
                .ok()
                .and_then(|v| v.clone()),
        })
    }
}
