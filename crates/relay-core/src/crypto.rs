//! BYOK tunnel secrets: AES-256-GCM encryption and WireGuard / proxy
//! config validation (DATABASE.md §5, DESIGN.md §6, PRD FR-NET-02).
//!
//! Rules enforced here, never anywhere else:
//! * A WireGuard private key or SOCKS5/HTTP password is never written in
//!   plaintext to the database or to any file. It is encrypted with
//!   AES-256-GCM under a 32-byte master key, with a fresh 12-byte random
//!   nonce per encryption, and only the ciphertext + nonce are stored
//!   (`tunnel_profiles.encrypted_config_blob` / `encryption_nonce`).
//! * The master key itself lives in the OS keychain — see
//!   `secret_store.rs`. This module only encrypts/decrypts given a key;
//!   it never invents, persists, or logs one.
//! * Config parsing is strict: a WireGuard `.conf` without a valid
//!   32-byte base64 `PrivateKey` is rejected before anything is stored.

use aes_gcm::aead::{Aead, KeyInit, OsRng};
use aes_gcm::{Aes256Gcm, Nonce};

/// A 256-bit master key (DATABASE.md §5). Generated with `OsRng`; never
/// logged, never serialised to disk by this crate.
pub type MasterKey = [u8; 32];

/// Generate a fresh cryptographically random master key.
pub fn generate_master_key() -> MasterKey {
    Aes256Gcm::generate_key(&mut OsRng).into()
}

/// Encrypt `plaintext` under `key` with a fresh random 12-byte nonce.
/// Returns `(ciphertext, nonce)`.
pub fn encrypt_config(key: &MasterKey, plaintext: &[u8]) -> (Vec<u8>, [u8; 12]) {
    let cipher = Aes256Gcm::new(key.into());
    let nonce_bytes: [u8; 12] = {
        use aes_gcm::aead::rand_core::RngCore;
        let mut n = [0u8; 12];
        OsRng.fill_bytes(&mut n);
        n
    };
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .expect("AES-256-GCM encryption with a valid key cannot fail");
    (ciphertext, nonce_bytes)
}

/// Decrypt a blob produced by `encrypt_config`. Any tampering, wrong key,
/// or wrong nonce fails here — never silently.
pub fn decrypt_config(
    key: &MasterKey,
    ciphertext: &[u8],
    nonce: &[u8; 12],
) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new(key.into());
    cipher
        .decrypt(Nonce::from_slice(nonce), ciphertext)
        .map_err(|_| "decryption failed: wrong key, wrong nonce, or tampered data".to_string())
}

/// A parsed WireGuard `.conf` (only the fields RelayDesk needs).
/// `private_key_b64` is the raw base64 text as written in the file; it is
/// validated as 32 bytes here and must be encrypted immediately after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireGuardConfig {
    pub private_key_b64: String,
    pub address: Option<String>,
    pub endpoint: Option<String>,
    pub dns: Option<String>,
    /// Extra `[Interface]` / `[Peer]` lines, kept verbatim so a
    /// re-materialised config is complete (keys included).
    pub raw_text: String,
}

/// Parse and validate a WireGuard `.conf` file.
/// (DATABASE.md §5: the raw key is never stored; this only validates.)
pub fn parse_wireguard_conf(text: &str) -> Result<WireGuardConfig, String> {
    let mut private_key: Option<String> = None;
    let mut address: Option<String> = None;
    let mut endpoint: Option<String> = None;
    let mut dns: Option<String> = None;
    let mut section = "";
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line;
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        match (section, k) {
            ("[Interface]", "PrivateKey") => private_key = Some(v.to_string()),
            ("[Interface]", "Address") => address = Some(v.to_string()),
            ("[Interface]", "DNS") => dns = Some(v.to_string()),
            ("[Peer]", "Endpoint") => endpoint = Some(v.to_string()),
            _ => {}
        }
    }
    let private_key_b64 = private_key.ok_or_else(|| {
        "WireGuard config has no PrivateKey in [Interface]".to_string()
    })?;
    // A WireGuard private key is 32 bytes, base64-encoded (44 chars with
    // the trailing `=` padding).
    let decoded = base64_decode(&private_key_b64)
        .ok_or_else(|| "PrivateKey is not valid base64".to_string())?;
    if decoded.len() != 32 {
        return Err(format!(
            "PrivateKey must decode to 32 bytes, got {}",
            decoded.len()
        ));
    }
    Ok(WireGuardConfig {
        private_key_b64,
        address,
        endpoint,
        dns,
        raw_text: text.to_string(),
    })
}

/// Minimal base64 decoder (standard alphabet with padding) — enough for a
/// WireGuard key, without pulling in another dependency.
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| *b != b'=').collect();
    if clean.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut acc: u32 = 0;
        let mut n = 0u8;
        for &c in chunk {
            acc = (acc << 6) | u32::from(val(c)?);
            n += 1;
        }
        match n {
            2 => out.push((acc >> 4) as u8),
            3 => {
                out.push((acc >> 10) as u8);
                out.push((acc >> 2) as u8);
            }
            4 => {
                out.push((acc >> 16) as u8);
                out.push((acc >> 8) as u8);
                out.push(acc as u8);
            }
            _ => return None,
        }
    }
    Some(out)
}

/// A validated external proxy URL (`socks5://` or `http://`).
/// `has_credentials` is true when the URL embeds `user:password` — that
/// password is a secret and must go through the same encryption path as a
/// WireGuard key, never into a log or a plaintext column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyUrl {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub has_credentials: bool,
}

/// Validate a SOCKS5 / HTTP proxy URL. Rejects anything that is not an
/// absolute `socks5://` or `http://` URL with a host and a port.
pub fn parse_proxy_url(text: &str) -> Result<ProxyUrl, String> {
    let text = text.trim();
    let (scheme, rest) = text
        .split_once("://")
        .ok_or_else(|| "Proxy URL must start with socks5:// or http://".to_string())?;
    if scheme != "socks5" && scheme != "http" {
        return Err(format!("Unsupported proxy scheme: {scheme}"));
    }
    // Strip userinfo (`user:pass@`) before splitting host:port.
    let (authority, has_credentials) = match rest.rsplit_once('@') {
        Some((userinfo, hostport)) => (hostport, !userinfo.is_empty()),
        None => (rest, false),
    };
    let authority = authority
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(authority);
    let (host, port) = authority
        .rsplit_once(':')
        .ok_or_else(|| "Proxy URL must include a port, e.g. socks5://127.0.0.1:1080".to_string())?;
    if host.is_empty() {
        return Err("Proxy URL has an empty host".to_string());
    }
    let port: u16 = port
        .parse()
        .map_err(|_| format!("Proxy port is not a number: {port}"))?;
    Ok(ProxyUrl {
        scheme: scheme.to_string(),
        host: host.to_string(),
        port,
        has_credentials,
    })
}

/// Validate a tunnel profile's metadata (DATABASE.md §3.1,
/// `tunnel_profiles`). The secret itself is validated separately by
/// `parse_wireguard_conf` / `parse_proxy_url`.
pub fn validate_profile(
    name: &str,
    protocol: &str,
    expected_country: &str,
    socks_port: Option<i64>,
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 {
        return Err("Profile name must be 1–64 characters".to_string());
    }
    if !matches!(protocol, "wireguard" | "socks5" | "http") {
        return Err(format!("Unknown tunnel protocol: {protocol}"));
    }
    let country = expected_country.trim();
    if country.len() != 2 || !country.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err("Expected country must be a 2-letter uppercase ISO code, e.g. US".to_string());
    }
    if let Some(port) = socks_port {
        if !(1024..=65535).contains(&port) {
            return Err("Local SOCKS port must be 1024–65535".to_string());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // A well-formed 32-byte key, base64 (44 chars). Not a real key —
    // generated for this test only, never used anywhere else.
    const TEST_KEY_B64: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh4=";

    fn test_conf() -> String {
        format!(
            "[Interface]\nPrivateKey = {TEST_KEY_B64}\nAddress = 10.0.0.2/32\nDNS = 1.1.1.1\n\n[Peer]\nPublicKey = {TEST_KEY_B64}\nEndpoint = 203.0.113.10:51820\n"
        )
    }

    #[test]
    fn encrypt_decrypt_round_trip() {
        let key = generate_master_key();
        let (ct, nonce) = encrypt_config(&key, b"my wireguard secret");
        assert_ne!(ct, b"my wireguard secret".to_vec());
        assert_eq!(decrypt_config(&key, &ct, &nonce).unwrap(), b"my wireguard secret");
    }

    #[test]
    fn decrypt_fails_with_wrong_key_or_tampered_data() {
        let key = generate_master_key();
        let other = generate_master_key();
        let (ct, nonce) = encrypt_config(&key, b"secret");
        assert!(decrypt_config(&other, &ct, &nonce).is_err());
        let mut tampered = ct.clone();
        tampered[0] ^= 1;
        assert!(decrypt_config(&key, &tampered, &nonce).is_err());
        let mut bad_nonce = nonce;
        bad_nonce[0] ^= 1;
        assert!(decrypt_config(&key, &ct, &bad_nonce).is_err());
    }

    #[test]
    fn each_encryption_uses_a_fresh_nonce() {
        let key = generate_master_key();
        let (ct1, n1) = encrypt_config(&key, b"same plaintext");
        let (ct2, n2) = encrypt_config(&key, b"same plaintext");
        assert_ne!(n1, n2, "reusing a GCM nonce breaks AES-GCM security");
        assert_ne!(ct1, ct2);
    }

    #[test]
    fn parse_valid_wireguard_conf() {
        let cfg = parse_wireguard_conf(&test_conf()).unwrap();
        assert_eq!(cfg.private_key_b64, TEST_KEY_B64);
        assert_eq!(cfg.address.as_deref(), Some("10.0.0.2/32"));
        assert_eq!(cfg.endpoint.as_deref(), Some("203.0.113.10:51820"));
        assert_eq!(cfg.dns.as_deref(), Some("1.1.1.1"));
    }

    #[test]
    fn parse_wireguard_conf_rejects_missing_or_bad_key() {
        assert!(parse_wireguard_conf("[Interface]\nAddress = 10.0.0.2/32\n").is_err());
        assert!(parse_wireguard_conf("[Interface]\nPrivateKey = not-base64!!!\n").is_err());
        // 16 bytes is not a WireGuard key.
        assert!(parse_wireguard_conf("[Interface]\nPrivateKey = AAECAwQFBgcICQoLDA0ODw==\n").is_err());
        // No [Interface] section at all.
        assert!(parse_wireguard_conf("[Peer]\nEndpoint = 203.0.113.10:51820\n").is_err());
    }

    #[test]
    fn base64_decode_handles_padding() {
        assert_eq!(base64_decode("TWFu").unwrap(), b"Man");
        assert_eq!(base64_decode("TWE=").unwrap(), b"Ma");
        assert_eq!(base64_decode("TQ==").unwrap(), b"M");
        assert_eq!(base64_decode(TEST_KEY_B64).unwrap().len(), 32);
        assert!(base64_decode("!!!").is_none());
    }

    #[test]
    fn parse_proxy_url_accepts_and_flags_credentials() {
        let u = parse_proxy_url("socks5://127.0.0.1:1080").unwrap();
        assert_eq!(u.scheme, "socks5");
        assert_eq!(u.host, "127.0.0.1");
        assert_eq!(u.port, 1080);
        assert!(!u.has_credentials);
        let u = parse_proxy_url("socks5://user:pass@proxy.example.com:1080").unwrap();
        assert!(u.has_credentials);
        assert_eq!(u.host, "proxy.example.com");
        let u = parse_proxy_url("http://proxy.example.com:8080/path").unwrap();
        assert_eq!(u.scheme, "http");
    }

    #[test]
    fn parse_proxy_url_rejects_bad_urls() {
        assert!(parse_proxy_url("proxy.example.com:1080").is_err());
        assert!(parse_proxy_url("ftp://proxy.example.com:21").is_err());
        assert!(parse_proxy_url("socks5://proxy.example.com").is_err());
        assert!(parse_proxy_url("socks5://:1080").is_err());
        assert!(parse_proxy_url("socks5://proxy.example.com:notaport").is_err());
    }

    #[test]
    fn validate_profile_rejects_bad_metadata() {
        assert!(validate_profile("US-East", "wireguard", "US", Some(25344)).is_ok());
        assert!(validate_profile("", "wireguard", "US", None).is_err());
        assert!(validate_profile("x", "openvpn", "US", None).is_err());
        assert!(validate_profile("x", "wireguard", "USA", None).is_err());
        assert!(validate_profile("x", "wireguard", "us", None).is_err());
        assert!(validate_profile("x", "wireguard", "US", Some(80)).is_err());
        assert!(validate_profile("x", "wireguard", "US", Some(70000)).is_err());
    }
}
