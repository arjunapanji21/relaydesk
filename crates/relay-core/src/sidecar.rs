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

/// A spawned `wireproxy` sidecar plus the ephemeral config it is
/// still reading and a bounded tail of its stderr.
///
/// The config file must stay on disk until the SOCKS5 port answers:
/// deleting it right after `spawn()` races the child's startup — the
/// process then exits with `open <conf>: no such file or directory`
/// and the port never binds (observed live 2026-12-21, reproduced
/// locally with the bundled binary). Call `delete_conf` once the port
/// answers or startup has failed; wireproxy parses the config once at
/// startup and never re-reads it.
pub struct SpawnedWireproxy {
    pub child: Child,
    conf_path: PathBuf,
    stderr_tail: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<String>>>,
}

impl SpawnedWireproxy {
    /// Delete the ephemeral plaintext config (idempotent).
    pub fn delete_conf(&self) {
        let _ = std::fs::remove_file(&self.conf_path);
    }

    /// Last stderr lines from the sidecar, key material redacted.
    /// Empty when the sidecar said nothing.
    pub fn stderr_tail(&self) -> String {
        // Give the drain thread a moment to deliver final lines after
        // an early exit.
        std::thread::sleep(Duration::from_millis(150));
        match self.stderr_tail.lock() {
            Ok(lines) => lines.iter().cloned().collect::<Vec<_>>().join("\n"),
            Err(_) => String::new(),
        }
    }

    /// Wait until the SOCKS5 port answers, the child exits, or the
    /// timeout elapses. Deletes the ephemeral config in every outcome
    /// (by then wireproxy has either parsed it or died trying).
    pub fn wait_ready(&mut self, socks_addr: &str, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        loop {
            if probe_socks5(socks_addr) {
                self.delete_conf();
                return Ok(());
            }
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.delete_conf();
                    let tail = self.stderr_tail();
                    return Err(if tail.is_empty() {
                        format!("wireproxy exited during startup ({status})")
                    } else {
                        format!("wireproxy exited during startup ({status}): {tail}")
                    });
                }
                Ok(None) => {}
                Err(e) => {
                    self.delete_conf();
                    return Err(format!("could not monitor wireproxy: {e}"));
                }
            }
            if Instant::now() >= deadline {
                self.delete_conf();
                let tail = self.stderr_tail();
                return Err(if tail.is_empty() {
                    "wireproxy started but its SOCKS5 port never answered".to_string()
                } else {
                    format!(
                        "wireproxy started but its SOCKS5 port never answered: {tail}"
                    )
                });
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Redact key material from a wireproxy log line: any long base64-ish
/// token (WireGuard keys are 44 chars) becomes `[redacted]`.
pub fn redact_log_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut token = String::new();
    let flush = |token: &mut String, out: &mut String| {
        if token.len() >= 40
            && token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=')
        {
            out.push_str("[redacted]");
        } else {
            out.push_str(token);
        }
        token.clear();
    };
    for c in line.chars() {
        if c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=' {
            token.push(c);
        } else {
            flush(&mut token, &mut out);
            out.push(c);
        }
    }
    flush(&mut token, &mut out);
    out
}

/// Spawn the `wireproxy` sidecar with an ephemeral config file.
/// Stderr is captured into a bounded, redacted tail so startup
/// failures are diagnosable in the UI instead of a bare timeout;
/// stdout stays silenced. The caller owns the child lifecycle and
/// must call `wait_ready` (which deletes the config) before use.
pub fn spawn_wireproxy(
    binary: &PathBuf,
    config_text: &str,
    socks_port: u16,
) -> std::io::Result<SpawnedWireproxy> {
    let conf_path = materialize_ephemeral_conf(config_text, socks_port)?;
    let spawned = Command::new(binary)
        .arg("-c")
        .arg(&conf_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            let _ = std::fs::remove_file(&conf_path);
            return Err(e);
        }
    };
    let tail: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<String>>> =
        std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    if let Some(stderr) = child.stderr.take() {
        let tail = tail.clone();
        std::thread::spawn(move || {
            use std::io::BufRead;
            let reader = std::io::BufReader::new(stderr);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if let Ok(mut lines) = tail.lock() {
                    lines.push_back(redact_log_line(&line));
                    while lines.len() > 20 {
                        lines.pop_front();
                    }
                }
            }
        });
    }
    Ok(SpawnedWireproxy {
        child,
        conf_path,
        stderr_tail: tail,
    })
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
    /// Whether any probe endpoint answered HTTP through the tunnel.
    pub reachable: bool,
    /// Human-readable last failure class (handshake/no-route timeout
    /// vs HTTP answered without a country), for the UI error. Never
    /// contains secret material.
    pub detail: String,
}

/// Plain-HTTP country endpoints, verified 2026-12-22 to answer a bare
/// two-letter code over HTTP port 80 (no redirect): ipinfo.io,
/// ip-api.com, ifconfig.co. `api.country.is` redirects to HTTPS and is
/// deliberately not used. Multiple endpoints matter because ipinfo
/// rate-limits (HTTP 429 JSON body, observed live) — one endpoint's
/// failure must not fail the tunnel start.
const COUNTRY_ENDPOINTS: [(&str, &str); 3] = [
    ("ipinfo.io", "/country"),
    ("ip-api.com", "/line/?fields=countryCode"),
    ("ifconfig.co", "/country-iso"),
];

/// Total budget for exit-country probing at tunnel start. The SOCKS5
/// port answering only proves wireproxy is listening; the WireGuard
/// handshake (UDP, retransmitted roughly every 5s) plus DNS through
/// the tunnel can take several seconds more, so a single-shot probe
/// races the handshake and reports a healthy tunnel as unreachable
/// (observed live on macOS 2026-12-22). Retry across endpoints for
/// this long before declaring the tunnel unreachable.
pub const EXIT_PROBE_BUDGET: Duration = Duration::from_secs(20);

/// Probe the tunnel exit country through the SOCKS5 endpoint
/// (DESIGN.md §2.2 step 3), retrying across plain-HTTP endpoints
/// until `EXIT_PROBE_BUDGET` elapses. The target hostname is sent in
/// the SOCKS5 CONNECT (address type domain), so DNS resolves inside
/// the tunnel, never locally.
///
/// Honest transport limitation: this build has no TLS stack (no
/// `rustls` in the offline cargo cache), so the probe speaks plain
/// HTTP on port 80 to endpoints verified to answer that way. If every
/// endpoint answers without a bare country code, `country` is `None`
/// and the geo guard treats that as *unknown* and blocks geo-locked
/// dispatch (fail-closed) — the country is never assumed.
pub fn probe_exit_country(socks_addr: &str) -> ExitProbe {
    probe_exit_country_budget(socks_addr, EXIT_PROBE_BUDGET)
}

fn probe_exit_country_budget(socks_addr: &str, budget: Duration) -> ExitProbe {
    let deadline = Instant::now() + budget;
    let mut reachable = false;
    let mut detail = "no probe attempt ran".to_string();
    loop {
        for (host, path) in COUNTRY_ENDPOINTS {
            match probe_country_endpoint(socks_addr, host, path) {
                Ok(Some(country)) => {
                    return ExitProbe {
                        exit_ip: None,
                        country: Some(country.clone()),
                        reachable: true,
                        detail: format!("{host} answered {country}"),
                    };
                }
                Ok(None) => {
                    reachable = true;
                    detail = format!(
                        "{host} answered HTTP but without a country code (rate limit or redirect)"
                    );
                }
                Err(e) => {
                    detail = format!(
                        "could not reach {host} through the tunnel ({e});                          WireGuard handshake may not be completing (UDP blocked?)"
                    );
                }
            }
            if Instant::now() >= deadline {
                return ExitProbe {
                    exit_ip: None,
                    country: None,
                    reachable,
                    detail,
                };
            }
        }
        std::thread::sleep(Duration::from_millis(1000));
        if Instant::now() >= deadline {
            return ExitProbe {
                exit_ip: None,
                country: None,
                reachable,
                detail,
            };
        }
    }
}

/// One probe attempt: SOCKS5 CONNECT (remote DNS) + plain HTTP GET.
/// `Ok(Some(code))` country read, `Ok(None)` HTTP answered without a
/// bare code, `Err` transport failure (handshake/no-route/timeout).
fn probe_country_endpoint(
    socks_addr: &str,
    host: &str,
    path: &str,
) -> std::io::Result<Option<String>> {
    let mut stream = socks5_connect(socks_addr, host, 80)?;
    let request = format!(
        "GET {path} HTTP/1.0\r\nHost: {host}\r\nAccept: text/plain\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if buf.is_empty() => return Err(e),
            Err(_) => break,
        }
    }
    if buf.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "empty HTTP response",
        ));
    }
    let text = String::from_utf8_lossy(&buf);
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("");
    Ok(crate::tunnel::parse_country_response(body))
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
    fn ephemeral_conf_preserves_proton_shape_and_appends_socks_once() {
        // Synthetic Proton-shaped config (fake keys): DNS, /32
        // address, dual-stack AllowedIPs, keepalive must survive
        // verbatim; only the [Socks5] section is appended.
        let conf = "[Interface]\nPrivateKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nAddress = 10.2.0.2/32\nDNS = 10.2.0.1\n\n[Peer]\nPublicKey = BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = us-free.example:51820\nPersistentKeepalive = 25\n";
        let path = materialize_ephemeral_conf(conf, 25344).unwrap();
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.starts_with(conf.trim_end()));
        assert_eq!(content.matches("[Socks5]").count(), 1);
        assert!(content.contains("BindAddress = 127.0.0.1:25344"));
        assert!(content.contains("DNS = 10.2.0.1"));
        assert!(content.contains("AllowedIPs = 0.0.0.0/0, ::/0"));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn redact_log_line_hides_key_tokens_only() {
        let key = "A".repeat(43) + "=";
        let line = format!("peer key {key} endpoint 203.0.113.10:51820 failed");
        let redacted = redact_log_line(&line);
        assert!(!redacted.contains(&key));
        assert!(redacted.contains("[redacted]"));
        assert!(redacted.contains("203.0.113.10:51820"));
        assert_eq!(redact_log_line("open /tmp/x.conf: no such file"), "open /tmp/x.conf: no such file");
    }

    #[cfg(unix)]
    #[test]
    fn wait_ready_surfaces_stderr_and_deletes_conf_on_early_exit() {
        // Fake sidecar: complains on stderr and exits, like wireproxy
        // did when its config vanished before the startup read.
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-wireproxy");
        std::fs::write(
            &script,
            "#!/bin/sh\necho \"open $2: no such file or directory\" >&2\nexit 1\n",
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut spawned =
            spawn_wireproxy(&script, "[Interface]\nPrivateKey = AAAA\n", 25344).unwrap();
        let conf_path = spawned.conf_path.clone();
        assert!(conf_path.exists(), "conf must survive until wait_ready");
        let err = spawned
            .wait_ready("127.0.0.1:25344", Duration::from_secs(5))
            .unwrap_err();
        assert!(err.contains("exited during startup"), "got: {err}");
        assert!(err.contains("no such file or directory"), "got: {err}");
        assert!(!conf_path.exists(), "conf deleted after startup failure");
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
        let probe = probe_exit_country_budget(&addr, Duration::ZERO);
        assert!(probe.reachable);
        assert_eq!(probe.country.as_deref(), Some("US"));
        handle.join().unwrap();
    }

    #[test]
    fn country_probe_reports_unknown_on_a_redirect_body() {
        let (addr, handle) = fake_socks5_server("<html>moved</html>");
        let probe = probe_exit_country_budget(&addr, Duration::ZERO);
        assert!(probe.reachable);
        assert_eq!(probe.country, None);
        handle.join().unwrap();
    }

    #[test]
    fn country_probe_is_unreachable_when_the_tunnel_is_down() {
        let probe = probe_exit_country_budget("127.0.0.1:1", Duration::ZERO);
        assert!(!probe.reachable);
        assert_eq!(probe.country, None);
    }
    #[test]
    fn country_probe_retries_until_handshake_would_complete() {
        // First CONNECT dies (handshake not done yet), second answers
        // US: the retry loop must keep trying within its budget.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let handle = thread::spawn(move || {
            // Attempt 1: accept then drop immediately.
            if let Ok((stream, _)) = listener.accept() {
                drop(stream);
            }
            // Attempt 2: full fake SOCKS5 + HTTP US.
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut greet = [0u8; 3];
                if stream.read_exact(&mut greet).is_ok() {
                    let _ = stream.write_all(&[0x05, 0x00]);
                    let mut head = [0u8; 4];
                    if stream.read_exact(&mut head).is_ok() {
                        let mut l = [0u8; 1];
                        let _ = stream.read_exact(&mut l);
                        let mut host = vec![0u8; l[0] as usize];
                        let _ = stream.read_exact(&mut host);
                        let mut port = [0u8; 2];
                        let _ = stream.read_exact(&mut port);
                        let _ = stream.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 80]);
                        let mut req = [0u8; 1024];
                        let _ = stream.read(&mut req);
                        let _ = stream.write_all(
                            b"HTTP/1.0 200 OK\r\nContent-Length: 3\r\n\r\nUS\n",
                        );
                    }
                }
            }
        });
        let probe = probe_exit_country_budget(&addr, Duration::from_secs(10));
        assert!(probe.reachable);
        assert_eq!(probe.country.as_deref(), Some("US"));
        handle.join().unwrap();
    }
}
