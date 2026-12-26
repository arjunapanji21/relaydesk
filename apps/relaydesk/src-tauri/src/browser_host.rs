//! Built-in multi-tab browser webviews (PRD FR-BROWSE-01–03, DESIGN.md
//! §2.1, §5.4, FLOWCHART.md §5).
//!
//! One isolated `WebviewBuilder` child per tab, attached to the main
//! window at the viewport bounds the React Browser view reports
//! (DESIGN.md §5.4: the React UI and Rust coordinate bounds with a
//! `ResizeObserver`, so native webviews never clip React popovers).
//! Requires the `unstable` Tauri feature (multi-webview), per
//! DESIGN.md §1.3 — the same mechanism as `worker_host.rs`.
//!
//! Network wiring follows the DESIGN.md §2.1 isolation matrix:
//! * Direct tabs: `partitions/browser_direct`, no proxy, host
//!   timezone/locale/WebRTC, no media blocker.
//! * US Tunnel tabs: `partitions/browser_us`, `socks5://127.0.0.1:<port>`
//!   of the live tunnel, full tunnel guard script. A US tab whose
//!   tunnel is not connected is refused (fail-closed) instead of
//!   loading over Direct.
//! * Smart tabs: `partitions/browser_smart`,
//!   `http://127.0.0.1:<smart_port>` (the Rust CONNECT proxy), Smart
//!   guard script (host timezone/locale, WebRTC suppressed).
//!
//! A webview cannot change partition or proxy after creation, so a
//! network-mode change closes the tab's webview and re-opens it at the
//! same URL. Only the active tab's webview is shown; the others are
//! hidden (not destroyed), so switching tabs is instant and keeps the
//! page's session alive.
//!
//! Honest limits, enforced here rather than papered over:
//! * Browser tabs have no Tauri IPC capability at all: the `default`
//!   capability is scoped to the `main` webview only and the `worker`
//!   capability to `worker-*` webviews, so a website loaded in a tab
//!   cannot invoke any command. (DESIGN.md §6.)
//! * Tab titles are not read back from the page in M4 — a tab keeps
//!   the title "New Tab" (or its URL's host, set by the UI). The webview
//!   has no title callback wired up yet.

use std::collections::HashMap;
use std::sync::Mutex;

use relay_core::{profile_identifier, tab_guard_script, tab_partition, tab_proxy_url, BrowserTab};
use tauri::webview::{Webview, WebviewBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Position, Rect, Size, WebviewUrl};

/// Live browser-tab webviews, keyed by tab id.
pub type BrowserWebviews = Mutex<HashMap<String, Webview>>;

/// Viewport bounds in logical pixels, as reported by the React Browser
/// view's `ResizeObserver` (relative to the main window).
#[derive(Debug, Clone, Copy)]
pub struct BrowserViewport {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

fn label(tab_id: &str) -> String {
    format!("browser-{tab_id}")
}

fn open_tab_webview(
    app: &AppHandle,
    webviews: &BrowserWebviews,
    tab: &BrowserTab,
    proxy_url: Option<&str>,
    viewport: &BrowserViewport,
) -> Result<String, String> {
    let window = app.get_window("main").ok_or("Main window not found")?;
    let url: tauri::Url = tab
        .url
        .parse()
        .map_err(|_| format!("Tab URL is invalid: {}", tab.url))?;
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join(tab_partition(&tab.network_mode));
    let mut builder = WebviewBuilder::new(label(&tab.id), WebviewUrl::External(url))
        .data_directory(data_dir)
        // Same macOS isolation fix as worker webviews (2026-12-26):
        // one profile identifier per network-mode partition, so
        // Direct/US/Smart tabs never share cookies on WKWebView.
        .profile_identifier(profile_identifier(&format!(
            "browser:{}",
            tab_partition(&tab.network_mode)
        )))
        .initialization_script(tab_guard_script(&tab.network_mode));
    if let Some(proxy) = proxy_url {
        let proxy: tauri::Url = proxy
            .parse()
            .map_err(|_| format!("Tab proxy URL is invalid: {proxy}"))?;
        builder = builder.proxy_url(proxy);
    }
    let webview = window
        .add_child(
            builder,
            LogicalPosition::new(viewport.x, viewport.y),
            LogicalSize::new(viewport.width, viewport.height),
        )
        .map_err(|e| e.to_string())?;
    webviews
        .lock()
        .map_err(|e| e.to_string())?
        .insert(tab.id.clone(), webview);
    Ok("opened".to_string())
}

/// Open (or focus, if already open) a tab's webview. `tunnel_socks_addr`
/// is the live `127.0.0.1:<wg_port>` and `smart_port` the Smart proxy's
/// loopback port; both come from the tunnel runtime. A US tab with no
/// tunnel and a Smart tab with no Smart proxy are refused — the caller
/// surfaces the reason in the UI instead of loading the page over
/// Direct.
pub fn open_browser_tab(
    app: &AppHandle,
    webviews: &BrowserWebviews,
    tab: &BrowserTab,
    tunnel_socks_addr: Option<&str>,
    smart_port: Option<u16>,
    viewport: &BrowserViewport,
) -> Result<String, String> {
    if webviews
        .lock()
        .map_err(|e| e.to_string())?
        .contains_key(&tab.id)
    {
        show_browser_tab(webviews, &tab.id)?;
        return Ok("already-open".to_string());
    }
    let proxy_url =
        tab_proxy_url(&tab.network_mode, tunnel_socks_addr, smart_port)?;
    open_tab_webview(app, webviews, tab, proxy_url.as_deref(), viewport)?;
    show_browser_tab(webviews, &tab.id)?;
    Ok("opened".to_string())
}

/// Close and re-open a tab's webview at a new URL and/or network mode.
/// Used for address-bar navigation (same mode) and for mode changes
/// (new partition + proxy). The tab's DB row is updated by the caller
/// before this runs; the webview simply loads the row's current URL.
pub fn reopen_browser_tab(
    app: &AppHandle,
    webviews: &BrowserWebviews,
    tab: &BrowserTab,
    tunnel_socks_addr: Option<&str>,
    smart_port: Option<u16>,
    viewport: &BrowserViewport,
) -> Result<String, String> {
    close_browser_tab(webviews, &tab.id)?;
    let proxy_url =
        tab_proxy_url(&tab.network_mode, tunnel_socks_addr, smart_port)?;
    open_tab_webview(app, webviews, tab, proxy_url.as_deref(), viewport)?;
    show_browser_tab(webviews, &tab.id)?;
    Ok("opened".to_string())
}

/// Close a tab's webview, if it is open.
pub fn close_browser_tab(webviews: &BrowserWebviews, tab_id: &str) -> Result<(), String> {
    let webview = webviews
        .lock()
        .map_err(|e| e.to_string())?
        .remove(tab_id);
    if let Some(webview) = webview {
        webview.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Show one tab's webview and hide all others.
pub fn show_browser_tab(webviews: &BrowserWebviews, tab_id: &str) -> Result<(), String> {
    let map = webviews.lock().map_err(|e| e.to_string())?;
    for (id, webview) in map.iter() {
        if id == tab_id {
            webview.show().map_err(|e| e.to_string())?;
        } else {
            webview.hide().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Hide every browser-tab webview (used when leaving the Browser view).
pub fn hide_all_browser_tabs(webviews: &BrowserWebviews) -> Result<(), String> {
    let map = webviews.lock().map_err(|e| e.to_string())?;
    for webview in map.values() {
        webview.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Reposition the active tab's webview to the bounds the React Browser
/// view reports (window resize, sidebar collapse, …).
pub fn layout_browser_tab(
    webviews: &BrowserWebviews,
    tab_id: &str,
    viewport: &BrowserViewport,
) -> Result<(), String> {
    let map = webviews.lock().map_err(|e| e.to_string())?;
    let Some(webview) = map.get(tab_id) else {
        return Ok(());
    };
    webview
        .set_bounds(Rect {
            position: Position::Logical(LogicalPosition::new(viewport.x, viewport.y)),
            size: Size::Logical(LogicalSize::new(viewport.width, viewport.height)),
        })
        .map_err(|e| e.to_string())
}

/// Navigate a tab's webview to a URL (address-bar navigation).
pub fn navigate_browser_tab(
    webviews: &BrowserWebviews,
    tab_id: &str,
    url: &str,
) -> Result<(), String> {
    let map = webviews.lock().map_err(|e| e.to_string())?;
    let webview = map
        .get(tab_id)
        .ok_or_else(|| "Browser tab is not open — open it first".to_string())?;
    let url: tauri::Url = url.parse().map_err(|_| format!("Invalid URL: {url}"))?;
    webview.navigate(url).map_err(|e| e.to_string())
}

/// Back / forward / reload for a tab, via the page's own history API
/// (Tauri webviews expose no native back/forward; `eval` is the
/// documented route for this).
pub fn browser_tab_nav(webviews: &BrowserWebviews, tab_id: &str, action: &str) -> Result<(), String> {
    let script = match action {
        "back" => "history.back();",
        "forward" => "history.forward();",
        "reload" => "location.reload();",
        other => return Err(format!("Unknown browser navigation action: {other}")),
    };
    let map = webviews.lock().map_err(|e| e.to_string())?;
    let webview = map
        .get(tab_id)
        .ok_or_else(|| "Browser tab is not open — open it first".to_string())?;
    webview.eval(script).map_err(|e| e.to_string())
}
