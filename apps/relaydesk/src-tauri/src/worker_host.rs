//! Live worker webviews (DESIGN.md §2.1, §3.2, FLOWCHART.md §7).
//!
//! One isolated `WebviewBuilder` child per AI account, attached to the
//! main window at the account-drawer bounds (DESIGN.md §5.4: 520–640px
//! right overlay). Requires the `unstable` Tauri feature
//! (multi-webview), per DESIGN.md §1.3.
//!
//! Honest limits, enforced here rather than papered over:
//! * Tunnel-mode workers cannot open yet — tunnel routing is M3, and
//!   opening one over Direct would silently use the wrong network.
//!   `open_account_view` returns an error for them instead.
//! * The webview loads the provider's real login page. Sign-in happens
//!   natively inside it (the user types their own credentials); RelayDesk
//!   never sees or stores provider passwords. Nothing here fakes a login.
//! * The observer script posts completion observations to the
//!   `worker_report_result` command; the command (in lib.rs) runs the
//!   Rust `CompletionTracker` and finalises the queue item.

use std::collections::HashMap;
use std::sync::Mutex;

use relay_core::{init_script, inject_script, observer_script, partition_dir, SiteDriverDetail};
use tauri::webview::{Webview, WebviewBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, WebviewUrl};

/// Live worker webviews, keyed by account id.
pub type WorkerWebviews = Mutex<HashMap<String, Webview>>;

/// Drawer width in logical pixels (DESIGN.md §5.4: 520–640px).
const DRAWER_WIDTH: f64 = 600.0;

/// Open (or focus, if already open) the account view for one worker.
/// Returns `"opened"` or `"already-open"`.
pub fn open_account_view(
    app: &AppHandle,
    webviews: &WorkerWebviews,
    worker: &relay_core::Worker,
    driver: &SiteDriverDetail,
) -> Result<String, String> {
    if webviews
        .lock()
        .map_err(|e| e.to_string())?
        .contains_key(&worker.id)
    {
        return Ok("already-open".to_string());
    }
    if worker.network_mode == "tunnel" {
        return Err(
            "This worker routes through the US Tunnel, which arrives in M3. \
             Switch it to Direct or wait for the tunnel milestone."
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
    let builder = WebviewBuilder::new(
        format!("worker-{}", worker.id),
        WebviewUrl::External(url),
    )
    .data_directory(data_dir)
    .initialization_script(init_script());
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
