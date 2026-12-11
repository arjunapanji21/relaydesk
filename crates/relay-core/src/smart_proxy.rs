//! Smart Auto-Bypass Rust CONNECT proxy (DESIGN.md §2.3, FLOWCHART.md §5).
//!
//! Listens on `127.0.0.1:<smart_port>` and speaks HTTP `CONNECT` for
//! Built-in Browser tabs in Smart mode:
//! * Host matches an enabled bypass domain → dial through the tunnel's
//!   SOCKS5 endpoint (`wireproxy`). If the tunnel is down, the
//!   connection is dropped immediately — fail-closed, never direct.
//! * Host does not match → dial directly over the local ISP.
//!
//! The routing decision itself is the pure `route_host` function in
//! `tunnel.rs` (unit-tested there). This module owns the wire protocol:
//! parsing `CONNECT host:port`, the SOCKS5 dial-through, and the
//! bidirectional splice. Tests run entirely on loopback.

use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::tunnel::{route_host, BypassDomain, RouteDecision};

/// Shared, mutable proxy state: the bypass rules (synced from SQLite)
/// and the tunnel's SOCKS5 address (`None` when no tunnel is up).
/// The Tauri side refreshes this when profiles or tunnels change.
#[derive(Debug, Clone, Default)]
pub struct SmartProxyState {
    pub bypass_domains: Vec<BypassDomain>,
    /// `127.0.0.1:<wg_port>` of the active tunnel, if any.
    pub tunnel_socks_addr: Option<String>,
}

/// Parse the request line of an HTTP `CONNECT` request:
/// `CONNECT example.com:443 HTTP/1.1` → `("example.com", 443)`.
/// Returns `None` for anything that is not a well-formed CONNECT line.
pub fn parse_connect_request(buf: &[u8]) -> Option<(String, u16)> {
    let text = std::str::from_utf8(buf).ok()?;
    let line = text.lines().next()?;
    let mut parts = line.split_whitespace();
    if parts.next()? != "CONNECT" {
        return None;
    }
    let authority = parts.next()?;
    let (host, port) = authority.rsplit_once(':')?;
    if host.is_empty() {
        return None;
    }
    let port: u16 = port.parse().ok()?;
    Some((host.to_string(), port))
}

/// Read one HTTP request (up to the blank line) from `stream`.
async fn read_request_head(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    loop {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            break;
        }
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") || buf.len() > 8192 {
            break;
        }
    }
    Ok(buf)
}

/// Dial `host:port` through the tunnel's SOCKS5 endpoint (async).
/// Speaks the same RFC 1928 handshake as `sidecar::socks5_connect`.
async fn dial_via_socks5(
    socks_addr: &str,
    host: &str,
    port: u16,
) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect(socks_addr).await?;
    stream.write_all(&[0x05, 0x01, 0x00]).await?;
    let mut reply = [0u8; 2];
    stream.read_exact(&mut reply).await?;
    if reply != [0x05, 0x00] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SOCKS5 server refused no-auth",
        ));
    }
    let host_bytes = host.as_bytes();
    let mut req = vec![0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8];
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&req).await?;
    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await?;
    if head[0] != 0x05 || head[1] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("SOCKS5 CONNECT failed with reply code {}", head[1]),
        ));
    }
    let addr_len = match head[3] {
        0x01 => 4,
        0x03 => {
            let mut l = [0u8; 1];
            stream.read_exact(&mut l).await?;
            l[0] as usize
        }
        0x04 => 16,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SOCKS5 reply has an unknown address type",
            ));
        }
    };
    let mut addr = vec![0u8; addr_len + 2];
    stream.read_exact(&mut addr).await?;
    Ok(stream)
}

/// Handle one client connection: read the CONNECT request, route it,
/// answer `200 Connection Established` on success, then splice the two
/// streams. On any routing failure the connection is dropped — the
/// client sees a closed socket, never a silent direct fallback.
async fn handle_client(mut client: TcpStream, state: Arc<Mutex<SmartProxyState>>) {
    let head = match read_request_head(&mut client).await {
        Ok(h) => h,
        Err(_) => return,
    };
    let Some((host, port)) = parse_connect_request(&head) else {
        let _ = client
            .write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            .await;
        return;
    };
    // The state lock is held only to copy the routing inputs, never
    // across an await — a plain std Mutex is correct here.
    let (decision, tunnel_addr) = {
        let Ok(state) = state.lock() else {
            return;
        };
        let decision = route_host(
            &host,
            &state.bypass_domains,
            state.tunnel_socks_addr.is_some(),
        );
        (decision, state.tunnel_socks_addr.clone())
    };
    let upstream = match decision {
        RouteDecision::Direct => TcpStream::connect((host.as_str(), port)).await,
        RouteDecision::Tunnel => {
            let socks = tunnel_addr.expect("tunnel decision implies an address");
            dial_via_socks5(&socks, &host, port).await
        }
        RouteDecision::FailClosed => {
            // Fail-closed (DESIGN.md §2.3 step 2): drop without answering.
            return;
        }
    };
    let mut upstream = match upstream {
        Ok(s) => s,
        Err(_) => {
            let _ = client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n")
                .await;
            return;
        }
    };
    if client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .is_err()
    {
        return;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

/// Serve the Smart proxy on an already-bound listener until the caller
/// drops the listener. Each connection is handled on its own task.
pub async fn serve_smart_proxy(
    listener: TcpListener,
    state: Arc<Mutex<SmartProxyState>>,
) -> io::Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            handle_client(stream, state).await;
        });
    }
}

/// Bind a loopback listener for the Smart proxy. Port `0` lets the OS
/// pick a free port (used by tests); the caller reads the real port from
/// the returned listener.
pub async fn bind_smart_proxy(port: u16) -> io::Result<TcpListener> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpListener::bind(addr).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::BypassDomain;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn rule(domain: &str) -> BypassDomain {
        BypassDomain {
            id: "x".into(),
            domain: domain.into(),
            include_subdomains: true,
            tunnel_profile_id: None,
            is_enabled: true,
            created_at: 0,
        }
    }

    async fn start_proxy(state: SmartProxyState) -> (SocketAddr, tokio::task::JoinHandle<()>) {
        let listener = bind_smart_proxy(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(state));
        let handle = tokio::spawn(async move {
            let _ = serve_smart_proxy(listener, state).await;
        });
        (addr, handle)
    }

    /// A one-shot TCP echo server on loopback: accepts one connection,
    /// echoes whatever it receives, then closes.
    async fn echo_server() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                if let Ok(n) = s.read(&mut buf).await {
                    let _ = s.write_all(&buf[..n]).await;
                }
            }
        });
        addr
    }

    /// A fake SOCKS5 server that accepts CONNECT and splices to the
    /// requested 127.0.0.1 target itself (loopback-only test double).
    async fn fake_socks5_server() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut s, _)) = listener.accept().await {
                let mut greet = [0u8; 3];
                if s.read_exact(&mut greet).await.is_err() {
                    return;
                }
                if s.write_all(&[0x05, 0x00]).await.is_err() {
                    return;
                }
                let mut head = [0u8; 4];
                if s.read_exact(&mut head).await.is_err() {
                    return;
                }
                // Test double: ignore the requested hostname and dial
                // 127.0.0.1 on the requested port, so the test stays
                // offline (no DNS, no real egress).
                let _host = match head[3] {
                    0x03 => {
                        let mut l = [0u8; 1];
                        if s.read_exact(&mut l).await.is_err() {
                            return;
                        }
                        let mut h = vec![0u8; l[0] as usize];
                        if s.read_exact(&mut h).await.is_err() {
                            return;
                        }
                        String::from_utf8_lossy(&h).into_owned()
                    }
                    0x01 => {
                        let mut b = [0u8; 4];
                        if s.read_exact(&mut b).await.is_err() {
                            return;
                        }
                        b.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(".")
                    }
                    _ => return,
                };
                let mut port = [0u8; 2];
                if s.read_exact(&mut port).await.is_err() {
                    return;
                }
                let port = u16::from_be_bytes(port);
                let target = TcpStream::connect(("127.0.0.1", port)).await;
                if s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 80])
                    .await
                    .is_err()
                {
                    return;
                }
                if let Ok(mut target) = target {
                    let _ = tokio::io::copy_bidirectional(&mut s, &mut target).await;
                }
            }
        });
        addr
    }

    /// Send a CONNECT through the proxy and return the response head.
    async fn connect_via_proxy(proxy: SocketAddr, host: &str, port: u16) -> (TcpStream, Vec<u8>) {
        let mut client = TcpStream::connect(proxy).await.unwrap();
        client
            .write_all(
                format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let n = client.read(&mut byte).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            head.push(byte[0]);
            if head.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        (client, head)
    }

    #[test]
    fn parse_connect_request_accepts_only_connect() {
        assert_eq!(
            parse_connect_request(b"CONNECT example.com:443 HTTP/1.1\r\n\r\n"),
            Some(("example.com".to_string(), 443))
        );
        assert_eq!(
            parse_connect_request(b"CONNECT 127.0.0.1:8080 HTTP/1.0\r\n"),
            Some(("127.0.0.1".to_string(), 8080))
        );
        assert_eq!(parse_connect_request(b"GET / HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_connect_request(b"CONNECT example.com HTTP/1.1\r\n"), None);
        assert_eq!(parse_connect_request(b"CONNECT :443 HTTP/1.1\r\n"), None);
        assert_eq!(parse_connect_request(b"CONNECT example.com:abc\r\n"), None);
        assert_eq!(parse_connect_request(b"garbage"), None);
    }

    #[tokio::test]
    async fn unmatched_host_goes_direct_and_data_flows() {
        let echo = echo_server().await;
        let (proxy, handle) = start_proxy(SmartProxyState {
            bypass_domains: vec![rule("muse.ai")],
            tunnel_socks_addr: None,
        })
        .await;
        let (mut client, head) = connect_via_proxy(proxy, "127.0.0.1", echo.port()).await;
        assert!(head.starts_with(b"HTTP/1.1 200"), "head: {:?}", String::from_utf8_lossy(&head));
        client.write_all(b"ping").await.unwrap();
        let mut buf = [0u8; 4];
        client.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping");
        handle.abort();
    }

    #[tokio::test]
    async fn matched_host_with_tunnel_down_is_fail_closed() {
        let (proxy, handle) = start_proxy(SmartProxyState {
            bypass_domains: vec![rule("muse.ai")],
            tunnel_socks_addr: None,
        })
        .await;
        // muse.ai is a bypass domain but no tunnel is up: the proxy must
        // drop the connection without a 200 and without dialing direct.
        let (mut client, head) = connect_via_proxy(proxy, "muse.ai", 443).await;
        assert!(
            head.is_empty(),
            "fail-closed means no response, got: {:?}",
            String::from_utf8_lossy(&head)
        );
        let mut buf = [0u8; 1];
        assert_eq!(client.read(&mut buf).await.unwrap_or(0), 0);
        handle.abort();
    }

    #[tokio::test]
    async fn matched_host_goes_through_the_fake_tunnel() {
        let echo = echo_server().await;
        let socks = fake_socks5_server().await;
        let (proxy, handle) = start_proxy(SmartProxyState {
            bypass_domains: vec![rule("muse.ai")],
            tunnel_socks_addr: Some(socks.to_string()),
        })
        .await;
        // CONNECT to muse.ai (a bypass domain) on the echo server's
        // port: the proxy routes it through the fake SOCKS5 server,
        // which dials 127.0.0.1 on that port (loopback test double).
        let (mut client, head) =
            connect_via_proxy(proxy, "muse.ai", echo.port()).await;
        assert!(head.starts_with(b"HTTP/1.1 200"), "head: {:?}", String::from_utf8_lossy(&head));
        client.write_all(b"pong").await.unwrap();
        let mut buf = [0u8; 4];
        client.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"pong");
        handle.abort();
    }

    #[tokio::test]
    async fn non_connect_request_gets_400() {
        let (proxy, handle) = start_proxy(SmartProxyState::default()).await;
        let mut client = TcpStream::connect(proxy).await.unwrap();
        client.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
        let mut buf = [0u8; 128];
        let n = client.read(&mut buf).await.unwrap();
        assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 400"));
        handle.abort();
    }
}
