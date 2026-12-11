//! Built-in multi-tab browser state (PRD FR-BROWSE-01–03, DESIGN.md
//! §2.1, §5.4, FLOWCHART.md §5).
//!
//! Pure logic only — the Tauri side (`browser_host.rs`) owns the live
//! child webviews. This module owns what can be unit-tested without a
//! window:
//! * `browser_tabs` SQLite CRUD (DATABASE.md §3.4: id, title, url,
//!   network_mode `direct` / `us` / `smart`, tunnel_profile_id,
//!   tab_order, is_active). Exactly one tab is active at a time.
//! * URL normalisation: bare hostnames get `https://`, anything that is
//!   not `http(s)` is rejected (no `javascript:`, `data:`, `file:`).
//! * Per-tab network wiring: which partition and which proxy URL a mode
//!   needs. A `us` tab without a live tunnel is refused — fail-closed,
//!   never silently Direct (DESIGN.md §2.1, FLOWCHART.md §5). A `smart`
//!   tab needs the Smart proxy port; without it, it cannot open either.

use rusqlite::{params, Connection, Result};
use serde::Serialize;

use crate::util::{new_id, now_ms};

/// One persisted browser tab (DATABASE.md §3.4, `browser_tabs`).
#[derive(Debug, Clone, Serialize)]
pub struct BrowserTab {
    pub id: String,
    pub title: String,
    pub url: String,
    /// "direct" | "us" | "smart"
    pub network_mode: String,
    pub tunnel_profile_id: Option<String>,
    pub tab_order: i64,
    pub is_active: bool,
    pub updated_at: i64,
}

/// All tabs, in tab order (the strip order in the UI).
pub fn list_browser_tabs(conn: &Connection) -> Result<Vec<BrowserTab>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, url, network_mode, tunnel_profile_id, tab_order, \
         is_active, updated_at FROM browser_tabs ORDER BY tab_order ASC, id ASC",
    )?;
    let rows = stmt.query_map([], tab_row)?;
    rows.collect()
}

/// One tab by id, or `None`.
pub fn get_browser_tab(conn: &Connection, id: &str) -> Result<Option<BrowserTab>> {
    let row = conn.query_row(
        "SELECT id, title, url, network_mode, tunnel_profile_id, tab_order, \
         is_active, updated_at FROM browser_tabs WHERE id = ?1",
        params![id],
        tab_row,
    );
    match row {
        Ok(t) => Ok(Some(t)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

fn tab_row(row: &rusqlite::Row) -> Result<BrowserTab> {
    Ok(BrowserTab {
        id: row.get(0)?,
        title: row.get(1)?,
        url: row.get(2)?,
        network_mode: row.get(3)?,
        tunnel_profile_id: row.get(4)?,
        tab_order: row.get(5)?,
        is_active: row.get::<_, i64>(6)? != 0,
        updated_at: row.get(7)?,
    })
}

/// Create a tab. The URL is normalised first; `network_mode` must be one
/// of `direct` / `us` / `smart` (the DB CHECK enforces it too). The new
/// tab becomes the active tab.
pub fn create_browser_tab(
    conn: &Connection,
    url: &str,
    network_mode: &str,
    tunnel_profile_id: Option<&str>,
) -> Result<BrowserTab> {
    let url = normalize_url(url).map_err(rusqlite::Error::InvalidParameterName)?;
    if !matches!(network_mode, "direct" | "us" | "smart") {
        return Err(rusqlite::Error::InvalidParameterName(
            network_mode.to_string(),
        ));
    }
    let now = now_ms();
    let order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(tab_order), -1) + 1 FROM browser_tabs",
        [],
        |row| row.get(0),
    )?;
    let id = new_id("tab");
    conn.execute(
        "UPDATE browser_tabs SET is_active = 0 WHERE is_active = 1",
        [],
    )?;
    conn.execute(
        "INSERT INTO browser_tabs (id, title, url, network_mode, tunnel_profile_id, \
         tab_order, is_active, updated_at) VALUES (?1, 'New Tab', ?2, ?3, ?4, ?5, 1, ?6)",
        params![id, url, network_mode, tunnel_profile_id, order, now],
    )?;
    get_browser_tab(conn, &id).map(|t| t.expect("tab just inserted"))
}

/// Change a tab's URL (address-bar navigation). The URL is normalised
/// first; the title resets to "New Tab" until the page reports a real
/// title (the webview title is not wired back in M4 — see browser_host).
pub fn update_browser_tab_url(conn: &Connection, id: &str, url: &str) -> Result<()> {
    let url = normalize_url(url).map_err(rusqlite::Error::InvalidParameterName)?;
    conn.execute(
        "UPDATE browser_tabs SET url = ?1, updated_at = ?2 WHERE id = ?3",
        params![url, now_ms(), id],
    )?;
    Ok(())
}

/// Change a tab's network mode. A `us` tab needs a tunnel profile; a
/// `smart` tab does not. The live webview is rebuilt by the Tauri side
/// (a webview cannot change partition or proxy after creation).
pub fn set_browser_tab_mode(
    conn: &Connection,
    id: &str,
    network_mode: &str,
    tunnel_profile_id: Option<&str>,
) -> Result<()> {
    if !matches!(network_mode, "direct" | "us" | "smart") {
        return Err(rusqlite::Error::InvalidParameterName(
            network_mode.to_string(),
        ));
    }
    if network_mode == "us" && tunnel_profile_id.unwrap_or("").is_empty() {
        return Err(rusqlite::Error::InvalidParameterName(
            "A US Tunnel tab needs a tunnel profile".to_string(),
        ));
    }
    conn.execute(
        "UPDATE browser_tabs SET network_mode = ?1, tunnel_profile_id = ?2, updated_at = ?3 \
         WHERE id = ?4",
        params![network_mode, tunnel_profile_id, now_ms(), id],
    )?;
    Ok(())
}

/// Make one tab the active tab (all others inactive).
pub fn set_active_browser_tab(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("UPDATE browser_tabs SET is_active = 0", [])?;
    conn.execute(
        "UPDATE browser_tabs SET is_active = 1, updated_at = ?1 WHERE id = ?2",
        params![now_ms(), id],
    )?;
    Ok(())
}

/// Delete a tab. If it was the active tab, the lowest-order remaining
/// tab becomes active.
pub fn delete_browser_tab(conn: &Connection, id: &str) -> Result<()> {
    let was_active: bool = conn
        .query_row(
            "SELECT is_active FROM browser_tabs WHERE id = ?1",
            params![id],
            |row| row.get::<_, i64>(0),
        )
        .map(|v| v != 0)
        .unwrap_or(false);
    conn.execute("DELETE FROM browser_tabs WHERE id = ?1", params![id])?;
    if was_active {
        conn.execute(
            "UPDATE browser_tabs SET is_active = 1 WHERE id = \
             (SELECT id FROM browser_tabs ORDER BY tab_order ASC LIMIT 1)",
            [],
        )?;
    }
    Ok(())
}

/// Normalise address-bar input to an absolute `http(s)` URL.
/// * `https://example.com` stays as-is.
/// * `example.com/path` and `example.com` gain `https://`.
/// * `http://…` stays (the user asked for plain HTTP explicitly).
/// Rejected: empty input, anything over 2048 chars, non-http(s) schemes
/// (`javascript:`, `data:`, `file:` …), and hosts containing spaces.
pub fn normalize_url(input: &str) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter a URL or search term".to_string());
    }
    if input.len() > 2048 {
        return Err("URL is too long".to_string());
    }
    let lower = input.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("file:")
        || lower.starts_with("about:")
        || lower.starts_with("blob:")
    {
        return Err(format!("Unsupported URL scheme in {input}"));
    }
    let with_scheme = if lower.starts_with("http://") || lower.starts_with("https://") {
        input.to_string()
    } else {
        format!("https://{input}")
    };
    let host_part = with_scheme
        .split("://")
        .nth(1)
        .unwrap_or("")
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    if host_part.is_empty() || host_part.contains(char::is_whitespace) || !host_part.contains('.')
    {
        return Err(format!("{input} does not look like a web address"));
    }
    Ok(with_scheme)
}

/// The isolated partition directory for one network mode
/// (DESIGN.md §2.1 isolation matrix — one partition per mode, shared by
/// that mode's tabs, so cookies never cross modes).
pub fn tab_partition(network_mode: &str) -> &'static str {
    match network_mode {
        "us" => "partitions/browser_us",
        "smart" => "partitions/browser_smart",
        _ => "partitions/browser_direct",
    }
}

/// The proxy URL a tab's webview needs for its mode, or `None` for
/// Direct. Fail-closed: a `us` tab with no live tunnel SOCKS5 address
/// is an error, never a silent Direct load; a `smart` tab with no Smart
/// proxy port is an error too. `tunnel_socks_addr` is the live
/// `127.0.0.1:<wg_port>` from the tunnel runtime; `smart_port` is the
/// loopback port of the Smart Auto-Bypass proxy.
pub fn tab_proxy_url(
    network_mode: &str,
    tunnel_socks_addr: Option<&str>,
    smart_port: Option<u16>,
) -> Result<Option<String>, String> {
    match network_mode {
        "us" => match tunnel_socks_addr {
            Some(addr) if !addr.is_empty() => Ok(Some(format!("socks5://{addr}"))),
            _ => Err(
                "This tab routes through the US Tunnel, but no tunnel is connected. \
                 Start a tunnel profile in the Tunnel view first."
                    .to_string(),
            ),
        },
        "smart" => match smart_port {
            Some(port) => Ok(Some(format!("http://127.0.0.1:{port}"))),
            None => Err("The Smart Auto-Bypass proxy is not running.".to_string()),
        },
        _ => Ok(None),
    }
}

/// The pre-load guard script for one tab mode (DESIGN.md §2.1):
/// Direct keeps host timezone/locale/WebRTC; US Tunnel gets the full
/// identity lock; Smart keeps host timezone/locale but suppresses
/// WebRTC (the Smart proxy, not the webview, decides tunnel vs direct).
pub fn tab_guard_script(network_mode: &str) -> String {
    match network_mode {
        "us" => crate::worker::init_script_tunnel(),
        "smart" => crate::worker::init_script_smart(),
        _ => crate::worker::init_script_direct(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{apply_migrations, open_db};

    fn test_db() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relaydesk.db");
        let conn = open_db(&path).unwrap();
        apply_migrations(&conn).unwrap();
        (dir, conn)
    }

    #[test]
    fn normalize_url_accepts_hosts_and_http_urls() {
        assert_eq!(
            normalize_url("example.com").unwrap(),
            "https://example.com"
        );
        assert_eq!(
            normalize_url("  example.com/path?q=1  ").unwrap(),
            "https://example.com/path?q=1"
        );
        assert_eq!(
            normalize_url("http://192.168.1.5:8080/").unwrap(),
            "http://192.168.1.5:8080/"
        );
        assert_eq!(
            normalize_url("https://muse.ai/").unwrap(),
            "https://muse.ai/"
        );
    }

    #[test]
    fn normalize_url_rejects_bad_schemes_and_hosts() {
        assert!(normalize_url("").is_err());
        assert!(normalize_url("javascript:alert(1)").is_err());
        assert!(normalize_url("data:text/html,hi").is_err());
        assert!(normalize_url("file:///etc/passwd").is_err());
        assert!(normalize_url("localhost").is_err());
        assert!(normalize_url("exa mple.com").is_err());
    }

    #[test]
    fn tab_crud_and_single_active() {
        let (_dir, conn) = test_db();
        let a = create_browser_tab(&conn, "example.com", "direct", None).unwrap();
        let b = create_browser_tab(&conn, "https://muse.ai/", "smart", None).unwrap();
        assert_eq!(a.url, "https://example.com");
        assert_eq!(a.network_mode, "direct");
        // The newest tab is active; the older one is not.
        assert!(!get_browser_tab(&conn, &a.id).unwrap().unwrap().is_active);
        assert!(get_browser_tab(&conn, &b.id).unwrap().unwrap().is_active);
        assert_eq!(list_browser_tabs(&conn).unwrap().len(), 2);

        set_active_browser_tab(&conn, &a.id).unwrap();
        assert!(get_browser_tab(&conn, &a.id).unwrap().unwrap().is_active);
        assert!(!get_browser_tab(&conn, &b.id).unwrap().unwrap().is_active);

        update_browser_tab_url(&conn, &a.id, "reddit.com").unwrap();
        assert_eq!(
            get_browser_tab(&conn, &a.id).unwrap().unwrap().url,
            "https://reddit.com"
        );

        delete_browser_tab(&conn, &a.id).unwrap();
        // Deleting the active tab activates the remaining one.
        assert!(get_browser_tab(&conn, &b.id).unwrap().unwrap().is_active);
        assert_eq!(list_browser_tabs(&conn).unwrap().len(), 1);
    }

    #[test]
    fn tab_mode_change_requires_profile_for_us() {
        let (_dir, conn) = test_db();
        let t = create_browser_tab(&conn, "example.com", "direct", None).unwrap();
        assert!(set_browser_tab_mode(&conn, &t.id, "us", None).is_err());
        // The profile must exist: browser_tabs.tunnel_profile_id is a
        // foreign key into tunnel_profiles.
        conn.execute(
            "INSERT INTO tunnel_profiles (id, name, protocol, encrypted_config_blob, encryption_nonce, created_at, updated_at) \
             VALUES ('tp-1', 'US', 'wireguard', x'00', x'00', 0, 0)",
            [],
        )
        .unwrap();
        assert!(set_browser_tab_mode(&conn, &t.id, "us", Some("tp-1")).is_ok());
        assert!(set_browser_tab_mode(&conn, &t.id, "bogus", None).is_err());
    }

    #[test]
    fn tab_proxy_url_is_fail_closed() {
        // US mode with no tunnel: error, never a silent Direct.
        assert!(tab_proxy_url("us", None, Some(1234)).is_err());
        assert_eq!(
            tab_proxy_url("us", Some("127.0.0.1:25344"), None).unwrap(),
            Some("socks5://127.0.0.1:25344".to_string())
        );
        // Smart mode needs the Smart proxy port.
        assert!(tab_proxy_url("smart", None, None).is_err());
        assert_eq!(
            tab_proxy_url("smart", None, Some(18080)).unwrap(),
            Some("http://127.0.0.1:18080".to_string())
        );
        // Direct never needs a proxy.
        assert_eq!(tab_proxy_url("direct", None, None).unwrap(), None);
    }

    #[test]
    fn tab_partitions_are_one_per_mode() {
        assert_eq!(tab_partition("direct"), "partitions/browser_direct");
        assert_eq!(tab_partition("us"), "partitions/browser_us");
        assert_eq!(tab_partition("smart"), "partitions/browser_smart");
    }
}
