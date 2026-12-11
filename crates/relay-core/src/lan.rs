//! LAN reachability for the mobile bridge (M5, DESIGN.md §4.1, PRD
//! FR-BRIDGE-01).
//!
//! M4 bound the bridge to loopback only (`127.0.0.1:47821`, never
//! `0.0.0.0`): a phone on the Wi-Fi could not reach it at all. M5 adds
//! an **opt-in** LAN bind so a RelayClient on the same network can
//! actually connect — with the same single-use pairing-token rules
//! (bridge.rs) and with loopback remaining the safe default.
//!
//! Safety rules enforced here, not in the UI:
//! * `0.0.0.0` ("all interfaces") is always rejected — the bridge must
//!   bind one explicit address, never every interface at once.
//! * Only loopback, RFC 1918 private addresses, CGNAT `100.64/10`
//!   (Tailscale), link-local `169.254/16`, and benchmarking
//!   `198.18/15` (the range this VM's virtual LAN uses) are accepted.
//!   Any other address — i.e. a public, globally routable IP — is
//!   rejected, so the bridge can never be exposed to the public
//!   internet by a settings typo.
//! * LAN endpoints are discovered from the host's own interfaces, never
//!   typed by hand, so the QR payload cannot name an address the host
//!   does not own.

use std::net::{Ipv4Addr, UdpSocket};

use serde::{Deserialize, Serialize};

/// How the bridge binds (M5). Stored in `app_settings` as
/// `bridge_bind_mode` = `loopback` | `lan`, plus `bridge_lan_ip` when
/// `lan` is selected. Absent settings mean `Loopback` — the safe
/// default from M4.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BridgeBind {
    /// `127.0.0.1` — the M4 default. A phone on the LAN cannot reach
    /// the bridge; pairing only works from this machine.
    Loopback,
    /// One explicit LAN/Tailscale address (never `0.0.0.0`).
    Lan(Ipv4Addr),
}

impl BridgeBind {
    /// Parse the persisted settings. Anything unparseable or invalid
    /// falls back to loopback — a bad setting must never widen the
    /// bind.
    pub fn from_settings(mode: Option<&str>, lan_ip: Option<&str>) -> Self {
        match mode {
            Some("lan") => match lan_ip.and_then(|s| s.parse::<Ipv4Addr>().ok()) {
                Some(ip) if validate_bind_address(ip).is_ok() => BridgeBind::Lan(ip),
                _ => BridgeBind::Loopback,
            },
            _ => BridgeBind::Loopback,
        }
    }

    /// The address to bind, as a string.
    pub fn addr_string(&self) -> String {
        match self {
            BridgeBind::Loopback => "127.0.0.1".to_string(),
            BridgeBind::Lan(ip) => ip.to_string(),
        }
    }

    pub fn is_lan(&self) -> bool {
        matches!(self, BridgeBind::Lan(_))
    }
}

/// Accept only addresses the bridge may bind. Rejects `0.0.0.0`,
/// multicast, and public IPs (see the module docs for the accepted
/// ranges and why).
pub fn validate_bind_address(ip: Ipv4Addr) -> Result<(), String> {
    let o = ip.octets();
    if ip.is_unspecified() {
        return Err("0.0.0.0 (all interfaces) is not allowed — pick one explicit address".to_string());
    }
    if ip.is_multicast() {
        return Err(format!("{ip} is not a bindable host address"));
    }
    if ip.is_loopback() || ip.is_private() || ip.is_link_local() {
        return Ok(());
    }
    // CGNAT 100.64/10 — Tailscale exit nodes and carrier NAT.
    if o[0] == 100 && (64..=127).contains(&o[1]) {
        return Ok(());
    }
    // Benchmarking 198.18/15 (RFC 2544) — not globally routable; this
    // VM's virtual LAN lives here, so a LAN bind must accept it.
    if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
        return Ok(());
    }
    Err(format!(
        "{ip} looks like a public address — the bridge only binds loopback, private LAN, or Tailscale addresses"
    ))
}

/// The host's own LAN addresses, discovered from the routing table: a
/// UDP `connect()` to a public resolver picks the outbound interface
/// without sending any packet. Loopback is excluded — it is already
/// the default bind. Returns an empty list when no LAN interface
/// exists (a fully offline host), in which case LAN mode has nothing
/// to bind and the caller must say so.
pub fn local_lan_ips() -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    for target in ["8.8.8.8:80", "1.1.1.1:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(target).is_ok() {
                if let Ok(addr) = sock.local_addr() {
                    if let std::net::IpAddr::V4(ip) = addr.ip() {
                        if !ip.is_loopback() && !out.contains(&ip) {
                            out.push(ip);
                        }
                    }
                }
            }
        }
    }
    out
}

/// `http://<lan-ip>:<port>` endpoints for the bridge, from the host's
/// own interfaces. Empty when the host has no LAN interface.
pub fn lan_endpoints(port: u16) -> Vec<String> {
    local_lan_ips()
        .into_iter()
        .map(|ip| format!("http://{ip}:{port}"))
        .collect()
}

// ---------------------------------------------------------------------------
// QR payload (DESIGN.md §4.1) — parsed by RelayClient, produced by the
// desktop Pairing view (bridge_host.rs).
// ---------------------------------------------------------------------------

/// The pairing QR payload, exactly as DESIGN.md §4.1 specifies it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QrPayload {
    pub v: u32,
    #[serde(rename = "hostName")]
    pub host_name: String,
    pub endpoints: Vec<String>,
    #[serde(rename = "pairingCode")]
    pub pairing_code: String,
}

/// Build the QR payload for a pairing code. `endpoints` is the full
/// list the client should probe in order (loopback first when the
/// bridge is loopback-only, LAN endpoints first when LAN mode is on).
pub fn build_qr_payload(
    host_name: &str,
    endpoints: &[String],
    pairing_code: &str,
) -> QrPayload {
    QrPayload {
        v: 1,
        host_name: host_name.to_string(),
        endpoints: endpoints.to_vec(),
        pairing_code: pairing_code.to_string(),
    }
}

/// Parse and validate a scanned/pasted QR payload. Rejects the wrong
/// version, an empty endpoint list, a malformed endpoint, and a
/// pairing code that is not the 32-character code the desktop
/// generates (bridge.rs `generate_pairing_code`).
pub fn parse_qr_payload(json: &str) -> Result<QrPayload, String> {
    let payload: QrPayload = serde_json::from_str(json)
        .map_err(|e| format!("QR payload is not valid JSON: {e}"))?;
    if payload.v != 1 {
        return Err(format!("Unsupported QR payload version: {}", payload.v));
    }
    if payload.host_name.trim().is_empty() {
        return Err("QR payload has no host name".to_string());
    }
    if payload.endpoints.is_empty() {
        return Err("QR payload has no endpoints".to_string());
    }
    for ep in &payload.endpoints {
        if !(ep.starts_with("http://") || ep.starts_with("https://")) {
            return Err(format!("QR endpoint is not an http(s) URL: {ep}"));
        }
    }
    if payload.pairing_code.len() != 32
        || !payload
            .pairing_code
            .chars()
            .all(|c| c.is_ascii_alphanumeric())
    {
        return Err("QR pairing code must be 32 alphanumeric characters".to_string());
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_is_always_valid() {
        assert!(validate_bind_address(Ipv4Addr::new(127, 0, 0, 1)).is_ok());
        assert!(validate_bind_address(Ipv4Addr::new(127, 0, 0, 2)).is_ok());
    }

    #[test]
    fn rfc1918_and_tailscale_ranges_are_valid() {
        for ip in [
            Ipv4Addr::new(192, 168, 1, 15),
            Ipv4Addr::new(10, 0, 0, 5),
            Ipv4Addr::new(172, 16, 0, 9),
            Ipv4Addr::new(172, 31, 255, 1),
            Ipv4Addr::new(100, 84, 12, 9), // Tailscale (DESIGN.md §4.1)
            Ipv4Addr::new(169, 254, 10, 20), // link-local
            Ipv4Addr::new(198, 19, 0, 2),  // this VM's virtual LAN
        ] {
            assert!(validate_bind_address(ip).is_ok(), "{ip} should be bindable");
        }
    }

    #[test]
    fn all_interfaces_and_public_ips_are_rejected() {
        assert!(validate_bind_address(Ipv4Addr::new(0, 0, 0, 0)).is_err());
        assert!(validate_bind_address(Ipv4Addr::new(8, 8, 8, 8)).is_err());
        assert!(validate_bind_address(Ipv4Addr::new(203, 0, 113, 7)).is_err());
        assert!(validate_bind_address(Ipv4Addr::new(172, 32, 0, 1)).is_err());
        assert!(validate_bind_address(Ipv4Addr::new(224, 0, 0, 1)).is_err());
    }

    #[test]
    fn settings_fall_back_to_loopback_on_bad_input() {
        assert_eq!(BridgeBind::from_settings(None, None), BridgeBind::Loopback);
        assert_eq!(
            BridgeBind::from_settings(Some("lan"), None),
            BridgeBind::Loopback
        );
        assert_eq!(
            BridgeBind::from_settings(Some("lan"), Some("0.0.0.0")),
            BridgeBind::Loopback
        );
        assert_eq!(
            BridgeBind::from_settings(Some("lan"), Some("8.8.8.8")),
            BridgeBind::Loopback
        );
        assert_eq!(
            BridgeBind::from_settings(Some("lan"), Some("192.168.1.15")),
            BridgeBind::Lan(Ipv4Addr::new(192, 168, 1, 15))
        );
        assert_eq!(
            BridgeBind::Lan(Ipv4Addr::new(192, 168, 1, 15)).addr_string(),
            "192.168.1.15"
        );
    }

    #[test]
    fn qr_payload_round_trip_and_validation() {
        let payload = build_qr_payload(
            "RelayDesk",
            &["http://192.168.1.15:47821".to_string()],
            "ABCDEFGHJKMNPQRSTUVWXYZ23456789A",
        );
        let json = serde_json::to_string(&payload).unwrap();
        assert_eq!(parse_qr_payload(&json).unwrap(), payload);

        assert!(parse_qr_payload(r#"{"v":2,"hostName":"X","endpoints":["http://127.0.0.1:47821"],"pairingCode":"ABCDEFGHJKMNPQRSTUVWXYZ23456789A"}"#).is_err());
        assert!(parse_qr_payload(r#"{"v":1,"hostName":"X","endpoints":[],"pairingCode":"ABCDEFGHJKMNPQRSTUVWXYZ23456789A"}"#).is_err());
        assert!(parse_qr_payload(r#"{"v":1,"hostName":"X","endpoints":["ftp://example.com"],"pairingCode":"ABCDEFGHJKMNPQRSTUVWXYZ23456789A"}"#).is_err());
        assert!(parse_qr_payload(r#"{"v":1,"hostName":"X","endpoints":["http://127.0.0.1:47821"],"pairingCode":"SHORT"}"#).is_err());
        assert!(parse_qr_payload("not json").is_err());
    }

    #[test]
    fn local_lan_discovery_returns_this_machines_address() {
        // This VM has one virtual LAN interface (198.19.0.2). The test
        // asserts discovery works and never returns loopback or a
        // public address — not a fixed IP, so it survives renumbering.
        let ips = local_lan_ips();
        for ip in &ips {
            assert!(!ip.is_loopback(), "discovery must not return loopback");
            assert!(validate_bind_address(*ip).is_ok(), "{ip} must be bindable");
        }
        assert!(
            !ips.is_empty(),
            "this machine has a LAN interface; discovery should find it"
        );
    }
}
