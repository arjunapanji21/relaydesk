//! Live worker webviews (DESIGN.md §2.1, §3.2, FLOWCHART.md §7).
//!
//! One isolated `WebviewBuilder` child per AI account, attached to the
//! main window at the account-drawer bounds (DESIGN.md §5.4: 520–640px
//! right overlay). Requires the `unstable` Tauri feature
//! (multi-webview), per DESIGN.md §1.3.
//!
//! M3 routing (DESIGN.md §2.1 isolation matrix):
//! * Direct workers keep host timezone/locale/WebRTC and get only the
//!   media blocker (when opted in) — `init_script_direct`.
//! * Tunnel workers get the full guard (`init_script_tunnel`: US
//!   timezone/locale, geolocation lock, WebRTC suppression, media
//!   blocker) and a `socks5://127.0.0.1:<port>` proxy URL pointing at
//!   the live wireproxy sidecar. A tunnel worker whose tunnel is not
//!   connected cannot open — `open_account_view` refuses rather than
//!   silently loading the provider over Direct.
//!
//! Honest limits, enforced here rather than papered over:
//! * The webview loads the provider's real login page. Sign-in happens
//!   natively inside it (the user types their own credentials); RelayDesk
//!   never sees or stores provider passwords. Nothing here fakes a login.
//! * The observer script posts completion observations to the
//!   `worker_report_result` command; the command (in lib.rs) runs the
//!   Rust `CompletionTracker` and finalises the queue item.

use std::collections::HashMap;
use std::sync::Mutex;

use relay_core::{init_script_direct, init_script_tunnel, inject_script, observer_script, partition_dir, picker_overlay_script, picker_remove_script, PickerStep, SiteDriverDetail};
use tauri::webview::{Webview, WebviewBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, WebviewUrl};

/// Live worker webviews, keyed by account id.
pub type WorkerWebviews = Mutex<HashMap<String, Webview>>;

/// Drawer width in logical pixels (DESIGN.md §5.4: 520–640px).
const DRAWER_WIDTH: f64 = 600.0;

/// Open (or focus, if already open) the account view for one worker.
/// Returns `"opened"` or `"already-open"`.
///
/// `proxy_url` is the live tunnel's SOCKS5 URL for tunnel workers
/// (`Some("socks5://127.0.0.1:<port>")`) and `None` for direct workers.
/// `block_heavy_media` selects the direct-mode media blocker only.
pub fn open_account_view(
    app: &AppHandle,
    webviews: &WorkerWebviews,
    worker: &relay_core::Worker,
    driver: &SiteDriverDetail,
    proxy_url: Option<&str>,
    block_heavy_media: bool,
) -> Result<String, String> {
    if webviews
        .lock()
        .map_err(|e| e.to_string())?
        .contains_key(&worker.id)
    {
        return Ok("already-open".to_string());
    }
    if worker.network_mode == "tunnel" && proxy_url.is_none() {
        return Err(
            "This worker routes through the US Tunnel, but its tunnel is not connected. \
             Start the tunnel profile in the Tunnel view first."
                .to_string(),
        );
    }
    let window = app.get_window("main").ok_or("Main window not found")?;
    let size = window.inner_size().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let width = size.width as f64 / scale;
    let height = size.height as f64 / scale;
    let x = (width - DRAWER_WIDTH).max(0.0);
    let url: tauri::Url = driver
        .default_url
        .parse()
        .map_err(|_| format!("Driver {} has an invalid URL", driver.id))?;
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join(partition_dir(&worker.id));
    let guard_script = if worker.network_mode == "tunnel" {
        init_script_tunnel()
    } else {
        init_script_direct(block_heavy_media)
    };
    let mut builder = WebviewBuilder::new(
        format!("worker-{}", worker.id),
        WebviewUrl::External(url),
    )
    .data_directory(data_dir)
    .initialization_script(guard_script);
    if let Some(proxy) = proxy_url {
        let proxy: tauri::Url = proxy
            .parse()
            .map_err(|_| format!("Tunnel proxy URL is invalid: {proxy}"))?;
        builder = builder.proxy_url(proxy);
    }
    let webview = window
        .add_child(
            builder,
            LogicalPosition::new(x, 0.0),
            LogicalSize::new(DRAWER_WIDTH, height),
        )
        .map_err(|e| e.to_string())?;
    webviews
        .lock()
        .map_err(|e| e.to_string())?
        .insert(worker.id.clone(), webview);
    Ok("opened".to_string())
}

/// Close the account view for one worker, if it is open.
pub fn close_account_view(webviews: &WorkerWebviews, account_id: &str) -> Result<(), String> {
    let webview = webviews
        .lock()
        .map_err(|e| e.to_string())?
        .remove(account_id);
    if let Some(webview) = webview {
        webview.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Inject a prompt into the worker's live webview and start the
/// completion observer. Fails honestly when no webview is open — the
/// caller leaves the queue item `pending` in that case.
pub fn inject_prompt(
    webviews: &WorkerWebviews,
    account_id: &str,
    queue_id: &str,
    prompt: &str,
    driver: &SiteDriverDetail,
) -> Result<(), String> {
    let map = webviews.lock().map_err(|e| e.to_string())?;
    let webview = map
        .get(account_id)
        .ok_or_else(|| "Worker webview is not open — open the account view first".to_string())?;
    webview
        .eval(inject_script(driver, prompt))
        .map_err(|e| e.to_string())?;
    webview
        .eval(observer_script(driver, account_id, queue_id))
        .map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// M5 — visual element picker (DESIGN.md §3.5, relay-core picker.rs).
// The overlay is injected with `.eval()` into the open account view;
// the picked element comes back through the `picker_element_picked`
// command (worker capability, caller-label checked in lib.rs).
// ---------------------------------------------------------------------------

/// Inject the picker overlay for one calibration step into an open
/// account view. Fails honestly when the view is not open — the picker
/// needs the live provider page.
pub fn start_picker_overlay(
    webviews: &WorkerWebviews,
    account_id: &str,
    step: PickerStep,
) -> Result<(), String> {
    let map = webviews.lock().map_err(|e| e.to_string())?;
    let webview = map
        .get(account_id)
        .ok_or_else(|| "Open the account view first — the picker needs the live provider page".to_string())?;
    webview
        .eval(picker_overlay_script(step, account_id))
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Remove a live picker overlay (stop / save paths).
pub fn remove_picker_overlay(webviews: &WorkerWebviews, account_id: &str) -> Result<(), String> {
    let map = webviews.lock().map_err(|e| e.to_string())?;
    if let Some(webview) = map.get(account_id) {
        webview.eval(picker_remove_script()).map_err(|e| e.to_string())?;
    }
    Ok(())
}
