//! `wireproxy` sidecar manager (PRD FR-NET-01, DESIGN.md §2.2,
//! FLOWCHART.md §2).
//!
//! The sidecar binary is bundled with the desktop app as a Tauri
//! `externalBin` (fetched and checksum-verified in CI from the official
//! windtf/wireproxy releases; never committed to the repo and never
//! downloaded by this code at runtime). Resolution order: bundled
//! candidate directories first (next to the app executable / resources),
//! then an explicit path, then the host `PATH` — so local dev builds
//! without the bundled binary still work with a `brew install wireproxy`
//! copy. When nothing is found it reports `not installed` honestly and
//! refuses to start a tunnel rather than pretending one is up.
//!
//! Ephemeral secret handling (DESIGN.md §2.2 step 2): the decrypted
//! WireGuard config is written to a temporary file with `0600`
//! owner-only permissions and deleted immediately after the sidecar
//! binds its loopback socket. The plaintext exists on disk for
//! milliseconds at most.
//!
//! Everything that touches the network lives behind small, testable
//! functions: the SOCKS5 greeting/CONNECT handshake and the exit-country
//! probe run against loopback test servers in the unit tests, never
//! against the real internet.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// How long to wait for the sidecar's SOCKS5 port to answer.
pub const SIDECAR_START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long one probe attempt may take.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// How the `wireproxy` binary was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireproxySource {
    /// Bundled inside the app (Tauri externalBin) — no install needed.
    Bundled,
    /// Explicit path or a copy on the host `PATH` (dev fallback).
    SystemPath,
}

/// Where the `wireproxy` binary was found, or that it was not found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireproxyBinary {
    /// Path to an executable `wireproxy` binary and where it came from.
    Found { path: PathBuf, source: WireproxySource },
    /// No `wireproxy` binary is available on this machine.
    NotInstalled,
}

impl WireproxyBinary {
    pub fn path(&self) -> Option<&PathBuf> {
        match self {
            WireproxyBinary::Found { path, .. } => Some(path),
            WireproxyBinary::NotInstalled => None,
        }
    }
    pub fn source(&self) -> Option<WireproxySource> {
        match self {
            WireproxyBinary::Found { source, .. } => Some(*source),
            WireproxyBinary::NotInstalled => None,
        }
    }
}

/// Candidate file names for the bundled sidecar inside a directory.
/// Tauri externalBin lands next to the app executable as plain
/// `wireproxy` (`wireproxy.exe` on Windows).
fn bundled_candidates(dir: &std::path::Path) -> [PathBuf; 2] {
    [dir.join("wireproxy"), dir.join("wireproxy.exe")]
}

/// Resolve the `wireproxy` binary: bundled candidate directories first,
/// then an explicit path, then every directory on `PATH`.
/// Never downloads anything.
pub fn resolve_wireproxy_binary(
    bundled_dirs: &[PathBuf],
    explicit_path: Option<&str>,
) -> WireproxyBinary {
    for dir in bundled_dirs {
        for candidate in bundled_candidates(dir) {
            if is_executable(&candidate) {
                return WireproxyBinary::Found {
                    path: candidate,
                    source: WireproxySource::Bundled,
                };
            }
        }
    }
    if let Some(path) = explicit_path {
        let p = PathBuf::from(path);
        if is_executable(&p) {
            return WireproxyBinary::Found {
                path: p,
                source: WireproxySource::SystemPath,
            };
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in ["wireproxy", "wireproxy.exe"] {
                let candidate = dir.join(name);
                if is_executable(&candidate) {
                    return WireproxyBinary::Found {
                        path: candidate,
                        source: WireproxySource::SystemPath,
                    };
                }
            }
        }
    }
    WireproxyBinary::NotInstalled
}

#[cfg(unix)]
fn is_executable(path: &PathBuf) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file()
        && path
            .metadata()
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &PathBuf) -> bool {
    path.is_file()
}

/// Write the decrypted WireGuard config to an ephemeral file with `0600`
/// permissions, appending the `[Socks5] BindAddress` line the sidecar
/// needs (DESIGN.md §2.2 step 2). The caller must delete the file as
/// soon as the sidecar has bound its socket — see `spawn_wireproxy`.
pub fn materialize_ephemeral_conf(
    config_text: &str,
    socks_port: u16,
) -> std::io::Result<PathBuf> {
    let path = std::env::temp_dir().join(format!(
        "relaydesk-wireproxy-{}-{}.conf",
        std::process::id(),
        crate::util::now_ms()
    ));
    let mut content = config_text.trim_end().to_string();
    content.push_str("\n\n[Socks5]\nBindAddress = 127.0.0.1:");
    content.push_str(&socks_port.to_string());
    content.push('\n');
    std::fs::write(&path, &content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(path)
}

/// Spawn the `wireproxy` sidecar with an ephemeral config file, then
/// delete the file immediately (DESIGN.md §2.2 step 2). The child is
/// returned to the caller, which owns its lifecycle and must kill it on
/// stop. Stdout/stderr are silenced — the sidecar's logs are not
/// RelayDesk's to keep, and they could contain the egress IP.
pub fn spawn_wireproxy(
    binary: &PathBuf,
    config_text: &str,
    socks_port: u16,
) -> std::io::Result<Child> {
    let conf_path = materialize_ephemeral_conf(config_text, socks_port)?;
    let result = Command::new(binary)
        .arg("-c")
        .arg(&conf_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    // The config is deleted whether the spawn worked or not: the
    // plaintext must not linger in /tmp.
    let _ = std::fs::remove_file(&conf_path);
    result
}

/// SOCKS5 greeting + method selection (RFC 1928). No-auth only —
/// wireproxy's loopback socket has no credentials by design.
pub fn socks5_handshake(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.write_all(&[0x05, 0x01, 0x00])?;
    let mut reply = [0u8; 2];
    stream.read_exact(&mut reply)?;
    if reply[0] != 0x05 || reply[1] != 0x00 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "SOCKS5 server refused no-auth",
        ));
    }
    Ok(())
}

/// Open a SOCKS5 TCP connection through `socks_addr` to `target_host:port`
/// (RFC 1928 CONNECT). Returns the connected stream on success; any
/// failure is an error — the caller treats it as tunnel-down
/// (fail-closed), never as a reason to dial direct.
pub fn socks5_connect(
    socks_addr: &str,
    target_host: &str,
    target_port: u16,
) -> std::io::Result<TcpStream> {
    let mut stream = TcpStream::connect(socks_addr)?;
    stream.set_read_timeout(Some(PROBE_TIMEOUT))?;
    stream.set_write_timeout(Some(PROBE_TIMEOUT))?;
    socks5_handshake(&mut stream)?;
    let host_bytes = target_host.as_bytes();
    let mut req = vec![0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8];
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&target_port.to_be_bytes());
    stream.write_all(&req)?;
    let mut reply = [0u8; 4];
    stream.read_exact(&mut reply)?;
    if reply[0] != 0x05 || reply[1] != 0x00 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            format!("SOCKS5 CONNECT failed with reply code {}", reply[1]),
        ));
    }
    // Consume the bound address: IPv4 (4 bytes), domain (1 + n), IPv6 (16).
    match reply[3] {
        0x01 => {
            let mut b = [0u8; 4];
            stream.read_exact(&mut b)?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len)?;
            let mut b = vec![0u8; len[0] as usize];
            stream.read_exact(&mut b)?;
        }
        0x04 => {
            let mut b = [0u8; 16];
            stream.read_exact(&mut b)?;
        }
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "SOCKS5 reply has an unknown address type",
            ));
        }
    }
    let mut port = [0u8; 2];
    stream.read_exact(&mut port)?;
    Ok(stream)
}

/// Probe whether a SOCKS5 endpoint is alive: TCP connect + greeting.
/// This is the sidecar health check (FLOWCHART.md §2) — it proves the
/// process is listening and speaking SOCKS5, nothing more.
pub fn probe_socks5(socks_addr: &str) -> bool {
    let mut stream = match TcpStream::connect(socks_addr) {
        Ok(s) => s,
        Err(_) => return false,
    };
    let _ = stream.set_read_timeout(Some(PROBE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PROBE_TIMEOUT));
    socks5_handshake(&mut stream).is_ok()
}

/// Wait until the SOCKS5 port answers (or the timeout elapses) after a
/// sidecar spawn. Returns `true` when the sidecar is up.
pub fn wait_for_socks5(socks_addr: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if probe_socks5(socks_addr) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Outcome of the exit-country probe (FLOWCHART.md §2 step 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitProbe {
    /// The exit IP as the probe service saw it, if it could be read.
    pub exit_ip: Option<String>,
    /// The two-letter exit country, if it could be read.
    pub country: Option<String>,
    /// Whether the tunnel could reach the probe service at all.
    pub reachable: bool,
}

/// Probe the tunnel exit by fetching `ipinfo.io/country` through the
/// SOCKS5 endpoint (DESIGN.md §2.2 step 3).
///
/// Honest transport limitation: this build has no TLS stack (no `rustls`
/// in the offline cargo cache), so the probe speaks plain HTTP on port
/// 80. If the probe service redirects to HTTPS — or the body is not a
/// bare country code — `country` comes back `None` and the geo guard
/// treats that as *unknown* and blocks geo-locked dispatch (fail-closed).
/// Adding a TLS stack is a recorded follow-up; it must not be faked by
/// assuming the country from a redirect.
pub fn probe_exit_country(socks_addr: &str) -> ExitProbe {
    let mut stream = match socks5_connect(socks_addr, "ipinfo.io", 80) {
        Ok(s) => s,
        Err(_) => {
            return ExitProbe {
                exit_ip: None,
                country: None,
                reachable: false,
            };
        }
    };
    let request = b"GET /country HTTP/1.0\r\nHost: ipinfo.io\r\nAccept: text/plain\r\n\r\n";
    if stream.write_all(request).is_err() {
        return ExitProbe {
            exit_ip: None,
            country: None,
            reachable: false,
        };
    }
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("");
    ExitProbe {
        exit_ip: None,
        country: crate::tunnel::parse_country_response(body),
        reachable: true,
    }
}

/// Resolve a hostname to its first IP, for the exit-IP readout. Pure
/// DNS via the system resolver; `None` when unresolvable.
pub fn resolve_host_ip(host: &str, port: u16) -> Option<String> {
    (host, port)
        .to_socket_addrs()
        .ok()?
        .next()
        .map(|a| a.ip().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    /// A tiny fake SOCKS5 server on loopback: answers the greeting with
    /// no-auth, then answers CONNECT with success and serves `body` as
    /// the HTTP response for any request that follows. Offline by design.
    fn fake_socks5_server(body: &'static str) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut greet = [0u8; 3];
                if stream.read_exact(&mut greet).is_ok() {
                    let _ = stream.write_all(&[0x05, 0x00]);
                    // Read the CONNECT request: VER CMD RSV ATYP, then
                    // the address (domain: 1 length byte + host).
                    let mut head = [0u8; 4];
                    if stream.read_exact(&mut head).is_ok() {
                        match head[3] {
                            0x03 => {
                                let mut l = [0u8; 1];
                                let _ = stream.read_exact(&mut l);
                                let mut host = vec![0u8; l[0] as usize];
                                let _ = stream.read_exact(&mut host);
                            }
                            0x01 => {
                                let mut b = [0u8; 4];
                                let _ = stream.read_exact(&mut b);
                            }
                            0x04 => {
                                let mut b = [0u8; 16];
                                let _ = stream.read_exact(&mut b);
                            }
                            _ => {}
                        }
                        let mut port = [0u8; 2];
                        let _ = stream.read_exact(&mut port);
                        let _ = stream.write_all(&[
                            0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 80,
                        ]);
                        // Serve the canned HTTP response to whatever the
                        // client sends next.
                        let mut req = [0u8; 1024];
                        let _ = stream.read(&mut req);
                        let response = format!(
                            "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(response.as_bytes());
                    }
                }
            }
        });
        (addr, handle)
    }

    #[test]
    fn resolve_reports_not_installed_when_binary_absent() {
        // A PATH with no wireproxy in it.
        let tmp = tempfile::tempdir().unwrap();
        let old_path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", tmp.path().as_os_str());
        let found = resolve_wireproxy_binary(&[], None);
        std::env::set_var("PATH", old_path);
        assert_eq!(found, WireproxyBinary::NotInstalled);
    }

    #[test]
    fn resolve_finds_an_explicit_executable_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wireproxy");
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            resolve_wireproxy_binary(&[], Some(path.to_str().unwrap())),
            WireproxyBinary::Found {
                path: path.clone(),
                source: WireproxySource::SystemPath
            }
        );
        assert_eq!(
            resolve_wireproxy_binary(&[], Some("/nonexistent/wireproxy")),
            WireproxyBinary::NotInstalled
        );
    }

    #[test]
    fn resolve_prefers_bundled_over_path() {
        let bundled = tempfile::tempdir().unwrap();
        let bundled_bin = bundled.path().join("wireproxy");
        std::fs::write(&bundled_bin, "#!/bin/sh\nexit 0\n").unwrap();
        let path_dir = tempfile::tempdir().unwrap();
        let path_bin = path_dir.path().join("wireproxy");
        std::fs::write(&path_bin, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for b in [&bundled_bin, &path_bin] {
                std::fs::set_permissions(b, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let old_path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", path_dir.path().as_os_str());
        let found = resolve_wireproxy_binary(&[bundled.path().to_path_buf()], None);
        // Empty bundled dir falls back to PATH.
        let empty = tempfile::tempdir().unwrap();
        let fallback = resolve_wireproxy_binary(&[empty.path().to_path_buf()], None);
        std::env::set_var("PATH", old_path);
        assert_eq!(
            found,
            WireproxyBinary::Found {
                path: bundled_bin,
                source: WireproxySource::Bundled
            }
        );
        assert_eq!(
            fallback,
            WireproxyBinary::Found {
                path: path_bin,
                source: WireproxySource::SystemPath
            }
        );
    }

    #[test]
    fn ephemeral_conf_is_0600_and_contains_socks_bind() {
        let path = materialize_ephemeral_conf(
            "[Interface]\nPrivateKey = AAAA\n",
            25344,
        )
        .unwrap();
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("[Socks5]"));
        assert!(content.contains("BindAddress = 127.0.0.1:25344"));
        assert!(content.contains("PrivateKey = AAAA"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_file(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn probe_socks5_fails_on_a_dead_port_and_passes_on_the_fake() {
        assert!(!probe_socks5("127.0.0.1:1"));
        let (addr, handle) = fake_socks5_server("US");
        assert!(probe_socks5(&addr));
        handle.join().unwrap();
    }

    #[test]
    fn socks5_connect_and_country_probe_read_a_canned_country() {
        let (addr, handle) = fake_socks5_server("US\n");
        let probe = probe_exit_country(&addr);
        assert!(probe.reachable);
        assert_eq!(probe.country.as_deref(), Some("US"));
        handle.join().unwrap();
    }

    #[test]
    fn country_probe_reports_unknown_on_a_redirect_body() {
        let (addr, handle) = fake_socks5_server("<html>moved</html>");
        let probe = probe_exit_country(&addr);
        assert!(probe.reachable);
        assert_eq!(probe.country, None);
        handle.join().unwrap();
    }

    #[test]
    fn country_probe_is_unreachable_when_the_tunnel_is_down() {
        let probe = probe_exit_country("127.0.0.1:1");
        assert!(!probe.reachable);
        assert_eq!(probe.country, None);
    }
}
