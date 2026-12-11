//! Split-tunnel profiles, per-account routing, the fail-closed kill
//! switch, and the pre-flight geo guard (PRD FR-NET-02–05, DESIGN.md
//! §2.2, FLOWCHART.md §2, DATABASE.md §3.1–3.2, §3.4).
//!
//! Pure logic + SQLite CRUD. The live `wireproxy` child process is
//! managed in `sidecar.rs`; the Tauri side (`tunnel_host.rs`) owns the
//! running processes. Nothing in this module spawns a process or touches
//! the network — the geo verdict and the routing decision are pure
//! functions over values the caller observed, so they are unit-testable
//! offline.

use rusqlite::{params, Connection, Result};
use serde::Serialize;

use crate::util::{new_id, now_ms};

/// One BYOK tunnel profile (DATABASE.md §3.1, `tunnel_profiles`).
/// `secret_state` is `'missing'` when the profile was stored without its
/// secret (no OS keychain available — see `secret_store.rs`); such a
/// profile can never start a tunnel. It is `'stored'` only when an
/// encrypted blob is present.
#[derive(Debug, Clone, Serialize)]
pub struct TunnelProfile {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub secret_state: String,
    pub local_socks_port: Option<i64>,
    pub expected_country: String,
    pub last_verified_ip: Option<String>,
    pub last_verified_country: Option<String>,
    pub status: String,
    pub bytes_tx: i64,
    pub bytes_rx: i64,
    pub is_default_us: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A Smart Auto-Bypass domain rule (DATABASE.md §3.4).
#[derive(Debug, Clone, Serialize)]
pub struct BypassDomain {
    pub id: String,
    pub domain: String,
    pub include_subdomains: bool,
    pub tunnel_profile_id: Option<String>,
    pub is_enabled: bool,
    pub created_at: i64,
}

/// One worker's network routing (DATABASE.md §3.2, `ai_accounts`).
#[derive(Debug, Clone, Serialize)]
pub struct WorkerRouting {
    pub account_id: String,
    pub alias: String,
    pub network_mode: String,
    pub tunnel_profile_id: Option<String>,
    pub require_us_exit: bool,
    pub block_heavy_media: bool,
}

/// Where one connection goes (DESIGN.md §2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteDecision {
    /// Dial the host directly over the local ISP.
    Direct,
    /// Dial the host through the tunnel's SOCKS5 endpoint.
    Tunnel,
    /// Refuse the connection. Used when the host should go through the
    /// tunnel but the tunnel is down — fail-closed, never silent Direct.
    FailClosed,
}

/// Smart Auto-Bypass routing for one hostname (DESIGN.md §2.3 step 1–3).
/// `bypass_domains` are the enabled rules from SQLite; matching is
/// case-insensitive and, when `include_subdomains` is set, also matches
/// any subdomain of the rule domain.
pub fn route_host(
    host: &str,
    bypass_domains: &[BypassDomain],
    tunnel_up: bool,
) -> RouteDecision {
    let host = host.trim().to_ascii_lowercase();
    let matched = bypass_domains.iter().any(|d| {
        if !d.is_enabled {
            return false;
        }
        let rule = d.domain.trim().to_ascii_lowercase();
        if host == rule {
            return true;
        }
        d.include_subdomains && host.ends_with(&format!(".{rule}"))
    });
    if !matched {
        return RouteDecision::Direct;
    }
    if tunnel_up {
        RouteDecision::Tunnel
    } else {
        // Fail-closed (DESIGN.md §2.3 step 2): a matched domain must never
        // fall back to Direct when wireproxy is offline.
        RouteDecision::FailClosed
    }
}

/// The fail-closed kill switch (PRD FR-NET-04, DESIGN.md §2.2 step 4).
/// `Armed` means the tunnel is up and traffic may flow; `Triggered`
/// means the sidecar died or stalled and every tunneled route is dead
/// until the user restarts the tunnel. It is runtime state — it is never
/// persisted as "armed" across a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KillSwitch {
    /// No tunnel running; nothing to protect, nothing to block.
    Disarmed,
    /// Tunnel up; tunneled traffic may flow.
    Armed { profile_id: String },
    /// Sidecar died or stalled; tunneled traffic is blocked.
    Triggered { profile_id: String, reason: String },
}

impl KillSwitch {
    /// May a tunnel-routed worker dispatch? Only when the switch is
    /// armed for that worker's profile.
    pub fn can_dispatch_tunnel(&self, profile_id: &str) -> bool {
        matches!(self, KillSwitch::Armed { profile_id: p } if p == profile_id)
    }

    /// The sidecar for `profile_id` died or stalled: trigger the switch.
    /// Triggering twice keeps the first reason (the original failure is
    /// the one worth reporting).
    pub fn trigger(&mut self, profile_id: &str, reason: &str) {
        if let KillSwitch::Triggered { .. } = self {
            return;
        }
        *self = KillSwitch::Triggered {
            profile_id: profile_id.to_string(),
            reason: reason.to_string(),
        };
    }

    /// Arm the switch when a tunnel comes up.
    pub fn arm(&mut self, profile_id: &str) {
        *self = KillSwitch::Armed {
            profile_id: profile_id.to_string(),
        };
    }

    /// Disarm after a clean stop. A triggered switch is never disarmed
    /// by stopping — the user must restart the tunnel (which arms it).
    pub fn disarm(&mut self) {
        if matches!(self, KillSwitch::Disarmed | KillSwitch::Armed { .. }) {
            *self = KillSwitch::Disarmed;
        }
    }

    /// Whether the switch is tripped (fail-closed: tunneled dispatch
    /// is blocked until an explicit reset).
    pub fn is_triggered(&self) -> bool {
        matches!(self, KillSwitch::Triggered { .. })
    }

    /// Short state name for the Tunnel view: "disarmed" | "armed" |
    /// "triggered".
    pub fn state_name(&self) -> &'static str {
        match self {
            KillSwitch::Disarmed => "disarmed",
            KillSwitch::Armed { .. } => "armed",
            KillSwitch::Triggered { .. } => "triggered",
        }
    }

    /// The trip reason, if the switch is tripped.
    pub fn reason(&self) -> Option<&str> {
        match self {
            KillSwitch::Triggered { reason, .. } => Some(reason),
            _ => None,
        }
    }

    /// Explicit user reset from the Tunnel view: force the switch back
    /// to `Disarmed` from any state, including `Triggered`. This is the
    /// only way out of a trip besides restarting the tunnel (which arms
    /// it); a plain stop deliberately does not reset it.
    pub fn reset(&mut self) {
        *self = KillSwitch::Disarmed;
    }
}

/// Outcome of the pre-flight geo guard (PRD FR-NET-05, FLOWCHART.md §2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeoVerdict {
    /// Dispatch may proceed.
    Pass,
    /// Dispatch is halted. `reason` is user-facing and specific.
    Blocked(String),
}

/// Pre-flight US geo guard. `observed_country` is what the exit probe
/// actually saw (`None` when the country could not be determined — no
/// TLS stack is available in this build to read an HTTPS probe body, so
/// an unobserved country is `Unknown`, not a pass).
/// Fail-closed: when `require_us_exit` is set, anything other than an
/// observed match blocks dispatch.
pub fn check_geo_guard(
    expected_country: &str,
    observed_country: Option<&str>,
    require_us_exit: bool,
) -> GeoVerdict {
    if !require_us_exit {
        return GeoVerdict::Pass;
    }
    match observed_country {
        Some(seen) if seen.eq_ignore_ascii_case(expected_country) => GeoVerdict::Pass,
        Some(seen) => GeoVerdict::Blocked(format!(
            "Exit country is {seen}, but this worker requires {expected_country}"
        )),
        None => GeoVerdict::Blocked(
            "Exit country could not be verified — dispatch is halted rather \
             than risking a non-US exit (fail-closed)"
                .to_string(),
        ),
    }
}

/// Parse the body of an `ipinfo.io/country`-style probe response: a bare
/// two-letter country code, possibly with trailing whitespace. Anything
/// else (an HTML redirect page, an error body) is `None` — never guess.
pub fn parse_country_response(body: &str) -> Option<String> {
    let code = body.trim();
    if code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()) {
        Some(code.to_ascii_uppercase())
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// SQLite CRUD (DATABASE.md §3.1, §3.4, §3.2)
// ---------------------------------------------------------------------------

fn profile_row(row: &rusqlite::Row) -> Result<TunnelProfile> {
    Ok(TunnelProfile {
        id: row.get(0)?,
        name: row.get(1)?,
        protocol: row.get(2)?,
        secret_state: row.get(3)?,
        local_socks_port: row.get(4)?,
        expected_country: row.get(5)?,
        last_verified_ip: row.get(6)?,
        last_verified_country: row.get(7)?,
        status: row.get(8)?,
        bytes_tx: row.get(9)?,
        bytes_rx: row.get(10)?,
        is_default_us: row.get::<_, i64>(11)? != 0,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

const PROFILE_COLUMNS: &str = "id, name, protocol, secret_state, local_socks_port, \
    expected_country, last_verified_ip, last_verified_country, status, bytes_tx, \
    bytes_rx, is_default_us, created_at, updated_at";

/// All tunnel profiles, most recently updated first.
pub fn list_tunnel_profiles(conn: &Connection) -> Result<Vec<TunnelProfile>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {PROFILE_COLUMNS} FROM tunnel_profiles ORDER BY updated_at DESC, name ASC"
    ))?;
    let rows = stmt.query_map([], profile_row)?;
    rows.collect()
}

/// One tunnel profile by id, or `None`.
pub fn get_tunnel_profile(conn: &Connection, id: &str) -> Result<Option<TunnelProfile>> {
    let row = conn.query_row(
        &format!("SELECT {PROFILE_COLUMNS} FROM tunnel_profiles WHERE id = ?1"),
        params![id],
        profile_row,
    );
    match row {
        Ok(p) => Ok(Some(p)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

/// A profile's encrypted secret (ciphertext blob + nonce) for
/// decryption by the sidecar starter. Deliberately separate from
/// `TunnelProfile` — the blob must never be serialised to the frontend
/// or logged. Returns `None` when the profile does not exist.
pub fn get_tunnel_profile_secret(
    conn: &Connection,
    id: &str,
) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    let row = conn.query_row(
        "SELECT encrypted_config_blob, encryption_nonce FROM tunnel_profiles WHERE id = ?1",
        params![id],
        |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?)),
    );
    match row {
        Ok(pair) => Ok(Some(pair)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Insert a tunnel profile. Secrets are stored only as an encrypted blob
/// (`encrypted_config_blob` / `encryption_nonce`); when the caller has no
/// secret to store, pass empty slices and `secret_state = "missing"` —
/// the profile is metadata-only and can never start a tunnel.
/// (DATABASE.md §5: no plaintext key ever reaches this table.)
pub fn insert_tunnel_profile(
    conn: &Connection,
    id: &str,
    name: &str,
    protocol: &str,
    encrypted_blob: &[u8],
    nonce: &[u8],
    secret_state: &str,
    local_socks_port: Option<i64>,
    expected_country: &str,
    is_default_us: bool,
) -> Result<()> {
    if !matches!(secret_state, "missing" | "stored") {
        return Err(rusqlite::Error::InvalidParameterName(
            secret_state.to_string(),
        ));
    }
    let now = now_ms();
    conn.execute(
        "INSERT INTO tunnel_profiles (id, name, protocol, encrypted_config_blob, \
         encryption_nonce, secret_state, local_socks_port, expected_country, \
         status, bytes_tx, bytes_rx, is_default_us, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'disconnected', 0, 0, ?9, ?10, ?10)",
        params![
            id,
            name,
            protocol,
            encrypted_blob,
            nonce,
            secret_state,
            local_socks_port,
            expected_country,
            is_default_us as i64,
            now
        ],
    )?;
    Ok(())
}

/// Delete a tunnel profile. Workers referencing it fall back to no
/// profile (`ON DELETE SET NULL` in the schema).
pub fn delete_tunnel_profile(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM tunnel_profiles WHERE id = ?1", params![id])?;
    Ok(())
}

/// Update a profile's runtime status. Only the statuses the spec allows
/// (DATABASE.md §3.1) are accepted.
pub fn update_tunnel_status(conn: &Connection, id: &str, status: &str) -> Result<()> {
    const ALLOWED: [&str; 4] = ["disconnected", "connecting", "connected", "error"];
    if !ALLOWED.contains(&status) {
        return Err(rusqlite::Error::InvalidParameterName(status.to_string()));
    }
    conn.execute(
        "UPDATE tunnel_profiles SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![status, now_ms(), id],
    )?;
    Ok(())
}

/// Record a successful exit probe (FLOWCHART.md §2 step 3).
pub fn set_tunnel_verified(
    conn: &Connection,
    id: &str,
    ip: &str,
    country: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE tunnel_profiles SET last_verified_ip = ?1, \
         last_verified_country = ?2, updated_at = ?3 WHERE id = ?4",
        params![ip, country, now_ms(), id],
    )?;
    Ok(())
}

/// Mark exactly one profile as the default US tunnel (PRD FR-NET-02).
pub fn set_default_tunnel_profile(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("UPDATE tunnel_profiles SET is_default_us = 0", [])?;
    conn.execute(
        "UPDATE tunnel_profiles SET is_default_us = 1, updated_at = ?1 WHERE id = ?2",
        params![now_ms(), id],
    )?;
    Ok(())
}

/// Startup reset: a sidecar cannot survive a restart, so any profile
/// left `connected` / `connecting` / `error` goes back to
/// `disconnected`. Called from setup alongside `crash_recovery`
/// (DATABASE.md §7). Returns the number of profiles reset.
pub fn reset_tunnel_profiles(conn: &Connection) -> Result<usize> {
    let n = conn.execute(
        "UPDATE tunnel_profiles SET status = 'disconnected', updated_at = ?1 \
         WHERE status != 'disconnected'",
        params![now_ms()],
    )?;
    Ok(n)
}

/// Change one worker's network routing (DATABASE.md §3.2).
/// `network_mode` is `direct` or `tunnel`; `tunnel_profile_id` may be
/// `None` (direct workers carry no profile). `block_heavy_media`
/// toggles the direct-mode media blocker (DESIGN.md §2.1); tunnel
/// workers always get the media blocker via the tunnel guard script.
pub fn set_worker_routing(
    conn: &Connection,
    account_id: &str,
    network_mode: &str,
    tunnel_profile_id: Option<&str>,
    require_us_exit: bool,
    block_heavy_media: bool,
) -> Result<()> {
    if network_mode != "direct" && network_mode != "tunnel" {
        return Err(rusqlite::Error::InvalidParameterName(
            network_mode.to_string(),
        ));
    }
    if network_mode == "tunnel" && tunnel_profile_id.is_none() {
        return Err(rusqlite::Error::InvalidParameterName(
            "tunnel routing needs a tunnel profile".to_string(),
        ));
    }
    conn.execute(
        "UPDATE ai_accounts SET network_mode = ?1, tunnel_profile_id = ?2, \
         require_us_exit = ?3, block_heavy_media = ?4, updated_at = ?5 WHERE id = ?6",
        params![
            network_mode,
            tunnel_profile_id,
            require_us_exit as i64,
            block_heavy_media as i64,
            now_ms(),
            account_id
        ],
    )?;
    Ok(())
}

/// Every worker's routing, by alias (for the Tunnel view).
pub fn list_worker_routing(conn: &Connection) -> Result<Vec<WorkerRouting>> {
    let mut stmt = conn.prepare(
        "SELECT id, alias, network_mode, tunnel_profile_id, require_us_exit, block_heavy_media \
         FROM ai_accounts ORDER BY alias ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(WorkerRouting {
            account_id: row.get(0)?,
            alias: row.get(1)?,
            network_mode: row.get(2)?,
            tunnel_profile_id: row.get(3)?,
            require_us_exit: row.get::<_, i64>(4)? != 0,
            block_heavy_media: row.get::<_, i64>(5)? != 0,
        })
    })?;
    rows.collect()
}

/// All Smart Auto-Bypass domain rules, enabled first.
pub fn list_bypass_domains(conn: &Connection) -> Result<Vec<BypassDomain>> {
    let mut stmt = conn.prepare(
        "SELECT id, domain, include_subdomains, tunnel_profile_id, is_enabled, created_at \
         FROM smart_bypass_domains ORDER BY is_enabled DESC, domain ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(BypassDomain {
            id: row.get(0)?,
            domain: row.get(1)?,
            include_subdomains: row.get::<_, i64>(2)? != 0,
            tunnel_profile_id: row.get(3)?,
            is_enabled: row.get::<_, i64>(4)? != 0,
            created_at: row.get(5)?,
        })
    })?;
    rows.collect()
}

/// Add a bypass domain rule. The domain is normalised to lowercase and
/// must look like a hostname (`example.com`, no scheme, no port).
/// `include_subdomains` is stored as written (the Smart proxy matches
/// subdomains only when it is set).
pub fn add_bypass_domain(
    conn: &Connection,
    domain: &str,
    include_subdomains: bool,
    tunnel_profile_id: Option<&str>,
) -> Result<String> {
    let domain = domain.trim().to_ascii_lowercase();
    if domain.is_empty()
        || domain.contains("://")
        || domain.contains('/')
        || domain.contains(':')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
    {
        return Err(rusqlite::Error::InvalidParameterName(domain));
    }
    let id = new_id("bypass");
    conn.execute(
        "INSERT INTO smart_bypass_domains (id, domain, include_subdomains, \
         tunnel_profile_id, is_enabled, created_at) VALUES (?1, ?2, ?3, ?4, 1, ?5)",
        params![id, domain, include_subdomains as i64, tunnel_profile_id, now_ms()],
    )?;
    Ok(id)
}

/// Remove a bypass domain rule.
pub fn remove_bypass_domain(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM smart_bypass_domains WHERE id = ?1", params![id])?;
    Ok(())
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

    fn domain_rule(domain: &str, subs: bool, enabled: bool) -> BypassDomain {
        BypassDomain {
            id: "x".into(),
            domain: domain.into(),
            include_subdomains: subs,
            tunnel_profile_id: None,
            is_enabled: enabled,
            created_at: 0,
        }
    }

    #[test]
    fn route_host_matches_exact_and_subdomains() {
        let rules = vec![
            domain_rule("muse.ai", true, true),
            domain_rule("reddit.com", false, true),
            domain_rule("vimeo.com", true, false),
        ];
        assert_eq!(route_host("muse.ai", &rules, true), RouteDecision::Tunnel);
        assert_eq!(
            route_host("app.muse.ai", &rules, true),
            RouteDecision::Tunnel
        );
        assert_eq!(
            route_host("app.muse.ai", &rules, false),
            RouteDecision::FailClosed
        );
        assert_eq!(
            route_host("reddit.com", &rules, true),
            RouteDecision::Tunnel
        );
        // No subdomain matching when the rule says so.
        assert_eq!(
            route_host("old.reddit.com", &rules, true),
            RouteDecision::Direct
        );
        // A disabled rule never routes.
        assert_eq!(route_host("vimeo.com", &rules, true), RouteDecision::Direct);
        // Unmatched hosts go direct even when the tunnel is up.
        assert_eq!(
            route_host("google.com", &rules, true),
            RouteDecision::Direct
        );
        // Host matching is case-insensitive.
        assert_eq!(route_host("MUSE.AI", &rules, true), RouteDecision::Tunnel);
    }

    #[test]
    fn kill_switch_arms_triggers_and_blocks() {
        let mut ks = KillSwitch::Disarmed;
        assert!(!ks.can_dispatch_tunnel("p1"));
        ks.arm("p1");
        assert!(ks.can_dispatch_tunnel("p1"));
        assert!(!ks.can_dispatch_tunnel("p2"));
        ks.trigger("p1", "wireproxy exited");
        assert!(!ks.can_dispatch_tunnel("p1"));
        assert_eq!(
            ks,
            KillSwitch::Triggered {
                profile_id: "p1".into(),
                reason: "wireproxy exited".into()
            }
        );
        // Triggering again keeps the first reason.
        ks.trigger("p1", "a second failure");
        assert_eq!(
            ks,
            KillSwitch::Triggered {
                profile_id: "p1".into(),
                reason: "wireproxy exited".into()
            }
        );
        // A triggered switch is not disarmed by stopping; restart arms it.
        ks.disarm();
        assert!(matches!(ks, KillSwitch::Triggered { .. }));
        assert!(ks.is_triggered());
        assert_eq!(ks.state_name(), "triggered");
        assert_eq!(ks.reason(), Some("wireproxy exited"));
        ks.arm("p1");
        assert!(ks.can_dispatch_tunnel("p1"));
        ks.disarm();
        assert_eq!(ks, KillSwitch::Disarmed);
        assert_eq!(ks.state_name(), "disarmed");
        assert_eq!(ks.reason(), None);
        // An explicit user reset clears even a trip.
        ks.trigger("p1", "boom");
        assert!(ks.is_triggered());
        ks.reset();
        assert_eq!(ks, KillSwitch::Disarmed);
    }

    #[test]
    fn geo_guard_passes_only_on_observed_match() {
        assert_eq!(
            check_geo_guard("US", Some("US"), true),
            GeoVerdict::Pass
        );
        assert_eq!(
            check_geo_guard("US", Some("us"), true),
            GeoVerdict::Pass
        );
        // No requirement, no block — even with no observation.
        assert_eq!(
            check_geo_guard("US", None, false),
            GeoVerdict::Pass
        );
        // Wrong country blocks with a specific reason.
        assert_eq!(
            check_geo_guard("US", Some("DE"), true),
            GeoVerdict::Blocked(
                "Exit country is DE, but this worker requires US".to_string()
            )
        );
        // Unknown country blocks too — fail-closed, never assumed US.
        assert!(matches!(
            check_geo_guard("US", None, true),
            GeoVerdict::Blocked(_)
        ));
    }

    #[test]
    fn parse_country_response_accepts_only_a_bare_code() {
        assert_eq!(parse_country_response("US\n"), Some("US".to_string()));
        assert_eq!(parse_country_response("us"), Some("US".to_string()));
        assert_eq!(parse_country_response("USA"), None);
        assert_eq!(parse_country_response("<html>redirect</html>"), None);
        assert_eq!(parse_country_response(""), None);
        assert_eq!(parse_country_response("U1"), None);
    }

    #[test]
    fn profile_crud_round_trip() {
        let (_dir, conn) = seeded_db();
        assert!(list_tunnel_profiles(&conn).unwrap().is_empty());
        insert_tunnel_profile(
            &conn,
            "tp-1",
            "US-East",
            "wireguard",
            &[],
            &[],
            "missing",
            Some(25344),
            "US",
            true,
        )
        .unwrap();
        let profiles = list_tunnel_profiles(&conn).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].secret_state, "missing");
        assert_eq!(profiles[0].status, "disconnected");
        assert!(profiles[0].is_default_us);
        update_tunnel_status(&conn, "tp-1", "connected").unwrap();
        assert_eq!(
            get_tunnel_profile(&conn, "tp-1").unwrap().unwrap().status,
            "connected"
        );
        assert!(update_tunnel_status(&conn, "tp-1", "bogus").is_err());
        set_tunnel_verified(&conn, "tp-1", "203.0.113.7", "US").unwrap();
        let p = get_tunnel_profile(&conn, "tp-1").unwrap().unwrap();
        assert_eq!(p.last_verified_ip.as_deref(), Some("203.0.113.7"));
        assert_eq!(p.last_verified_country.as_deref(), Some("US"));
        // Startup reset flips it back to disconnected.
        assert_eq!(reset_tunnel_profiles(&conn).unwrap(), 1);
        assert_eq!(
            get_tunnel_profile(&conn, "tp-1").unwrap().unwrap().status,
            "disconnected"
        );
        assert_eq!(reset_tunnel_profiles(&conn).unwrap(), 0);
        delete_tunnel_profile(&conn, "tp-1").unwrap();
        assert!(list_tunnel_profiles(&conn).unwrap().is_empty());
    }

    #[test]
    fn set_default_tunnel_profile_is_exclusive() {
        let (_dir, conn) = seeded_db();
        for (id, name) in [("tp-1", "A"), ("tp-2", "B")] {
            insert_tunnel_profile(
                &conn, id, name, "socks5", &[], &[], "missing", None, "US", false,
            )
            .unwrap();
        }
        set_default_tunnel_profile(&conn, "tp-2").unwrap();
        let profiles = list_tunnel_profiles(&conn).unwrap();
        assert!(profiles
            .iter()
            .find(|p| p.id == "tp-2")
            .unwrap()
            .is_default_us);
        assert!(!profiles
            .iter()
            .find(|p| p.id == "tp-1")
            .unwrap()
            .is_default_us);
    }

    #[test]
    fn worker_routing_update_validates() {
        let (_dir, conn) = seeded_db();
        conn.execute(
            "INSERT INTO ai_accounts (id, alias, display_name, driver_id, partition_dir, status, created_at, updated_at) \
             VALUES ('acc-1', 'muse_us1', 'Muse US 1', 'muse', 'partitions/agent_acc-1', 'idle', 1, 1)",
            [],
        )
        .unwrap();
        insert_tunnel_profile(
            &conn, "tp-1", "US", "wireguard", &[], &[], "missing", Some(25344), "US", false,
        )
        .unwrap();
        set_worker_routing(&conn, "acc-1", "tunnel", Some("tp-1"), true, false).unwrap();
        let routing = list_worker_routing(&conn).unwrap();
        assert_eq!(routing.len(), 1);
        assert_eq!(routing[0].account_id, "acc-1");
        assert_eq!(routing[0].network_mode, "tunnel");
        assert_eq!(routing[0].tunnel_profile_id.as_deref(), Some("tp-1"));
        assert!(routing[0].require_us_exit);
        assert!(!routing[0].block_heavy_media);
        // Tunnel routing without a profile is rejected.
        assert!(set_worker_routing(&conn, "acc-1", "tunnel", None, true, true).is_err());
        assert!(set_worker_routing(&conn, "acc-1", "warp", None, false, true).is_err());
        set_worker_routing(&conn, "acc-1", "direct", None, false, true).unwrap();
        let routing = list_worker_routing(&conn).unwrap();
        assert!(routing[0].block_heavy_media);
    }

    #[test]
    fn bypass_domain_crud_validates_and_normalises() {
        let (_dir, conn) = seeded_db();
        // Three seeded domains exist.
        assert_eq!(list_bypass_domains(&conn).unwrap().len(), 3);
        let id = add_bypass_domain(&conn, "Example.COM", true, None).unwrap();
        let domains = list_bypass_domains(&conn).unwrap();
        assert_eq!(domains.len(), 4);
        assert!(domains.iter().any(|d| d.domain == "example.com"));
        assert!(domains
            .iter()
            .find(|d| d.domain == "example.com")
            .unwrap()
            .include_subdomains);
        assert!(add_bypass_domain(&conn, "https://bad.com", true, None).is_err());
        assert!(add_bypass_domain(&conn, "no-dot", true, None).is_err());
        assert!(add_bypass_domain(&conn, "bad:123", true, None).is_err());
        remove_bypass_domain(&conn, &id).unwrap();
        assert_eq!(list_bypass_domains(&conn).unwrap().len(), 3);
    }
}
