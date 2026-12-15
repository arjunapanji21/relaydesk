//! Worker webview support (DESIGN.md §2.1, §2.4, §3.4).
//!
//! Pure builders for the JavaScript a worker webview runs — no Tauri
//! dependency here, so the scripts are unit-testable as strings. The
//! Tauri side (`apps/relaydesk/src-tauri/src/worker_host.rs`) is the only
//! place that creates the actual `WebviewBuilder` and calls `.eval()`.
//!
//! Three scripts:
//! * `init_script` — pre-load guard (DESIGN.md §2.4): timezone/locale
//!   alignment, WebRTC leak suppression, heavy-media auto-buffer blocking.
//! * `inject_script` — prompt injection (DESIGN.md §3.4 step 1): focus the
//!   driver input, insert plain text via native input events, submit.
//! * `observer_script` — completion polling (DESIGN.md §3.4 steps 2–3):
//!   every 500 ms it reads the streaming indicator, the latest assistant
//!   message text, and its anchor hrefs, and posts one observation to Rust
//!   via the `worker_report_result` command. Rust's `CompletionTracker`
//!   decides when the reply is complete.

use crate::types::SiteDriverDetail;

/// Partition directory for one worker account (DESIGN.md §2.1).
/// `partitions/agent_<id>` — cookies, localStorage, IndexedDB and cache
/// live here, isolated per account.
pub fn partition_dir(account_id: &str) -> String {
    format!("partitions/agent_{account_id}")
}

/// Pre-load guard injected before any document script runs.
/// (DESIGN.md §2.4.) Only runs for tunnel workers in the app; the script
/// itself is driver-independent.
pub fn init_script() -> String {
    init_script_tunnel()
}

/// Tunnel-mode guard (DESIGN.md §2.4): timezone/locale alignment,
/// WebRTC leak suppression, US geolocation lock, heavy-media blocking.
/// Used for `tunnel` workers and Smart-mode browser tabs.
pub fn init_script_tunnel() -> String {
    r#"(function () {
  // Timezone & locale alignment (America/New_York, en-US).
  var tz = "America/New_York";
  try {
    var origResolved = Intl.DateTimeFormat.prototype.resolvedOptions;
    Intl.DateTimeFormat.prototype.resolvedOptions = function () {
      var o = origResolved.call(this);
      o.timeZone = tz;
      o.locale = "en-US";
      return o;
    };
  } catch (e) {}
  // EST (UTC-5) in winter months, EDT (UTC-4) in summer months.
  Date.prototype.getTimezoneOffset = function () {
    var m = this.getMonth();
    return (m >= 3 && m <= 9) ? 240 : 300;
  };
  try {
    Object.defineProperty(window.navigator, "language", { get: function () { return "en-US"; } });
    Object.defineProperty(window.navigator, "languages", { get: function () { return ["en-US", "en"]; } });
  } catch (e) {}
  // US geolocation lock (DESIGN.md §2.4): report New York coordinates
  // instead of the host's real location.
  try {
    if (navigator.geolocation) {
      navigator.geolocation.getCurrentPosition = function (success) {
        if (success) success({
          coords: {
            latitude: 40.7128, longitude: -74.0060, accuracy: 100,
            altitude: null, altitudeAccuracy: null, heading: null, speed: null
          },
          timestamp: Date.now()
        });
      };
      navigator.geolocation.watchPosition = function (success) {
        return navigator.geolocation.getCurrentPosition(success);
      };
    }
  } catch (e) {}
  // WebRTC IP leak suppression: drop host ICE candidates.
  try {
    var OrigRTC = window.RTCPeerConnection;
    if (OrigRTC) {
      window.RTCPeerConnection = function (cfg) {
        cfg = cfg || {};
        cfg.iceTransportPolicy = "relay";
        var pc = new OrigRTC(cfg);
        var origAdd = pc.addIceCandidate.bind(pc);
        pc.addIceCandidate = function (c) {
          if (c && c.candidate && c.candidate.indexOf("typ host") !== -1) return Promise.resolve();
          return origAdd(c);
        };
        return pc;
      };
      window.RTCPeerConnection.prototype = OrigRTC.prototype;
    }
  } catch (e) {}
  // Heavy-media auto-buffer blocker: abort .mp4/.webm/.m3u8/.mpd loads
  // so tunneled workers never burn tunnel quota on video previews.
  var MEDIA_RE = /\.(mp4|webm|m3u8|mpd)(\?|#|$)/i;
  try {
    var origFetch = window.fetch;
    window.fetch = function (input) {
      var u = typeof input === "string" ? input : (input && input.url) || "";
      if (MEDIA_RE.test(u)) return Promise.reject(new Error("RelayDesk: media blocked"));
      return origFetch.apply(this, arguments);
    };
    var origOpen = XMLHttpRequest.prototype.open;
    XMLHttpRequest.prototype.open = function (method, url) {
      if (typeof url === "string" && MEDIA_RE.test(url)) {
        throw new Error("RelayDesk: media blocked");
      }
      return origOpen.apply(this, arguments);
    };
    HTMLMediaElement.prototype.play = function () { return Promise.resolve(); };
    HTMLMediaElement.prototype.load = function () {};
  } catch (e) {}
})();
"#
    .to_string()
}

/// Direct-mode guard (DESIGN.md §2.1): a `direct` worker keeps the host
/// OS timezone, locale, geolocation and WebRTC behaviour — no identity
/// overrides. Only the heavy-media blocker is available, and only when
/// the account opts in (`block_heavy_media = 1`, the default).
pub fn init_script_direct(block_heavy_media: bool) -> String {
    if !block_heavy_media {
        return String::new();
    }
    r#"(function () {
  // Direct mode keeps host timezone/locale/WebRTC (DESIGN.md §2.1).
  // Only the heavy-media auto-buffer blocker is applied.
  var MEDIA_RE = /\.(mp4|webm|m3u8|mpd)(\?|#|$)/i;
  try {
    var origFetch = window.fetch;
    window.fetch = function (input) {
      var u = typeof input === "string" ? input : (input && input.url) || "";
      if (MEDIA_RE.test(u)) return Promise.reject(new Error("RelayDesk: media blocked"));
      return origFetch.apply(this, arguments);
    };
    HTMLMediaElement.prototype.play = function () { return Promise.resolve(); };
    HTMLMediaElement.prototype.load = function () {};
  } catch (e) {}
})();
"#
    .to_string()
}

/// Smart-mode guard (DESIGN.md §2.1, M4): a Smart Auto-Bypass tab keeps
/// the host OS timezone, locale and geolocation — the Smart proxy, not
/// the webview, decides tunnel vs direct per domain — but WebRTC host
/// candidates are suppressed so a matched (tunneled) domain cannot leak
/// the local IP over UDP. No media blocker: Smart tabs are a general
/// browser, not a tunnel-quota surface.
pub fn init_script_smart() -> String {
    r#"(function () {
  // Smart mode keeps host timezone/locale (DESIGN.md §2.1).
  // Only WebRTC host-candidate suppression is applied.
  try {
    var OrigRTC = window.RTCPeerConnection;
    if (OrigRTC) {
      window.RTCPeerConnection = function (cfg) {
        cfg = cfg || {};
        cfg.iceTransportPolicy = "relay";
        var pc = new OrigRTC(cfg);
        var origAdd = pc.addIceCandidate.bind(pc);
        pc.addIceCandidate = function (c) {
          if (c && c.candidate && c.candidate.indexOf("typ host") !== -1) return Promise.resolve();
          return origAdd(c);
        };
        return pc;
      };
      window.RTCPeerConnection.prototype = OrigRTC.prototype;
    }
  } catch (e) {}
})();
"#
    .to_string()
}

/// Build the prompt-injection script for one driver + prompt
/// (DESIGN.md §3.4 step 1). The prompt and selectors are JSON-escaped so
/// quotes and newlines in user text cannot break out of the script.
///
/// Hardened after the first real-device test (2026-12-14), where the
/// prompt apparently never reached the provider chat:
/// * a React-controlled `textarea`/`input` only accepts text through
///   the native prototype value setter followed by a bubbling `input`
///   event — `execCommand("insertText")` and plain `.value =` are both
///   ignored by the framework's state tracking;
/// * a `contenteditable` composer takes `execCommand("insertText")`;
/// * submission clicks the driver's submit button when one is present
///   and enabled, otherwise falls back to Enter key events;
/// * if the composer still holds the prompt ~900 ms later (the send
///   button often enables only after the framework state updates), the
///   submit is retried once. If it still does not go through, the
///   observer's reply timeout fails the job honestly instead of
///   completing with an empty reply.
///
/// Round 3 (2026-12-15, queue stuck behind a `running` job with no
/// visibility): when the submit selector matches nothing usable, the
/// script falls back to a heuristic search and reports what actually
/// happened to `worker_report_diag`, so the drawer can show why a
/// job is or is not progressing instead of the user guessing from a
/// `running` row.
///
/// Round 4 (same day, diag read "enter-retry, composer still holds
/// the prompt"): the native-setter fill left muse.ai's send button
/// disabled/absent because the synthetic input event is untrusted.
/// Fill now goes through `execCommand("insertText")` first (trusted
/// editing pipeline), the heuristic climbs further and accepts
/// `[role=button]` near the composer, submission retries for ~2.5 s
/// while the button enables, and the diagnostic lists the candidate
/// buttons it saw.
///
/// Round 5 (same day, diag read "fill=native-setter,
/// buttons=[Attach file], div.backdrop-blur"): on macOS the worker
/// webview is WKWebView, where execCommand did not take in the
/// hidden view, and muse.ai renders its send button only once
/// framework state holds text. Fill is now a checked chain
/// (execCommand, setRangeText + beforeinput/input, native setter +
/// events), Enter carries forced keyCode/which for WebKit, and the
/// heuristic also scans the whole document positionally for a
/// portal-rendered send button.
pub fn inject_script(
    driver: &SiteDriverDetail,
    prompt: &str,
    account_id: &str,
    queue_id: &str,
) -> String {
    let input_sel = serde_json::to_string(&driver.input_selector).unwrap_or_default();
    let prompt_json = serde_json::to_string(prompt).unwrap_or_default();
    let account_json = serde_json::to_string(account_id).unwrap_or_default();
    let queue_json = serde_json::to_string(queue_id).unwrap_or_default();
    let submit_sel = match &driver.submit_selector {
        Some(sel) => serde_json::to_string(sel).unwrap_or_default(),
        None => "null".to_string(),
    };
    format!(
        r#"(function () {{
  var candidates = document.querySelectorAll({input_sel});
  var input = null;
  for (var i = 0; i < candidates.length; i++) {{
    if (candidates[i].getClientRects().length) {{ input = candidates[i]; break; }}
  }}
  if (!input && candidates.length) input = candidates[0];
  var text = {prompt_json};
  var submitSelector = {submit_sel};
  var accountId = {account_json};
  var queueId = {queue_json};
  function reportDiag(action, cleared, detail) {{
    try {{
      window.__TAURI_INTERNALS__.invoke("worker_report_diag", {{
        payload: {{
          account_id: accountId,
          queue_id: queueId,
          input_found: !!input,
          submit_action: action,
          composer_cleared: cleared,
          detail: detail || ""
        }}
      }});
    }} catch (e) {{}}
  }}
  if (!input) {{ reportDiag("input-not-found", false, ""); return "input-not-found"; }}
  function composerText() {{
    return input.isContentEditable
      ? (input.innerText || "")
      : (input.value || "");
  }}
  // Fill the composer so the page framework registers the text as
  // typed. Round 4 diag on Arjuna's Mac (WKWebView, not Chromium):
  // "fill=native-setter, buttons=[Attach file], div.backdrop-blur" —
  // execCommand("insertText") did not take in the hidden WKWebView,
  // the native-setter value never reached framework state, and
  // muse.ai only renders its send button once state holds text, so
  // there was no button to click and synthetic Enter did nothing.
  // Chain: focus + select-all + execCommand; then setRangeText with
  // a beforeinput/input pair shaped like real typing; then the
  // native setter with beforeinput/input/change. Each step checks
  // the DOM value before falling through.
  input.focus();
  var fillMethod = "none";
  function fireInputEvents() {{
    try {{
      input.dispatchEvent(new InputEvent("beforeinput", {{
        bubbles: true, cancelable: true, composed: true,
        data: text, inputType: "insertText"
      }}));
    }} catch (e) {{}}
    input.dispatchEvent(new InputEvent("input", {{
      bubbles: true, composed: true, data: text, inputType: "insertText"
    }}));
    input.dispatchEvent(new Event("change", {{ bubbles: true }}));
  }}
  if (input.isContentEditable) {{
    var sel = window.getSelection();
    var range = document.createRange();
    range.selectNodeContents(input);
    sel.removeAllRanges();
    sel.addRange(range);
    if (document.execCommand("insertText", false, text)) {{
      fillMethod = "execCommand";
    }} else {{
      input.textContent = text;
      fireInputEvents();
      fillMethod = "textContent+events";
    }}
  }} else {{
    try {{
      input.focus();
      input.setSelectionRange(0, input.value.length);
    }} catch (e) {{}}
    var inserted = false;
    try {{ inserted = document.execCommand("insertText", false, text); }} catch (e) {{}}
    if (inserted && composerText() === text) {{
      fillMethod = "execCommand";
    }} else {{
      // setRangeText replaces the selection through the editing API;
      // paired with beforeinput/input it is the closest synthetic
      // equivalent of typing in WKWebView.
      try {{
        input.setRangeText(text, 0, input.value.length, "end");
      }} catch (e) {{}}
      if (composerText() === text) {{
        fireInputEvents();
        fillMethod = "setRangeText+events";
      }} else {{
        var proto = input.tagName === "TEXTAREA"
          ? window.HTMLTextAreaElement.prototype
          : window.HTMLInputElement.prototype;
        var setter = Object.getOwnPropertyDescriptor(proto, "value").set;
        setter.call(input, text);
        fireInputEvents();
        fillMethod = "native-setter+events";
      }}
    }}
  }}
  function usable(btn) {{
    return btn && !btn.disabled &&
      btn.getAttribute("aria-disabled") !== "true" &&
      btn.getClientRects().length;
  }}
  function describe(btn) {{
    var label = btn.getAttribute("aria-label") || btn.getAttribute("title") || "";
    var id = btn.id ? '#' + btn.id : '';
    var cls = (btn.className && typeof btn.className === "string")
      ? "." + btn.className.trim().split(/\s+/).slice(0, 2).join(".") : "";
    return btn.tagName.toLowerCase() + id + cls +
      (label ? "[" + label.slice(0, 24) + "]" : "") +
      (btn.disabled ? "(disabled)" : "");
  }}
  var seenButtons = [];
  function nearComposer(btn) {{
    var a = input.getBoundingClientRect();
    var b = btn.getBoundingClientRect();
    return Math.abs((b.top + b.height / 2) - (a.top + a.height / 2)) < 240 &&
      b.left > a.left - 80;
  }}
  function heuristicButton() {{
    seenButtons = [];
    var scope = input.parentElement;
    var hops = 0;
    while (scope && hops < 8) {{
      var buttons = scope.querySelectorAll(
        'button, [role="button"], input[type="submit"]');
      var lastUsable = null;
      for (var i = 0; i < buttons.length; i++) {{
        var btn = buttons[i];
        if (seenButtons.indexOf(btn) === -1) seenButtons.push(btn);
        if (!usable(btn) || !nearComposer(btn)) continue;
        var label = ((btn.getAttribute("aria-label") || "") + " " +
          (btn.getAttribute("title") || "")).toLowerCase();
        if (label.indexOf("send") !== -1 || label.indexOf("kirim") !== -1 ||
            btn.type === "submit") {{
          return btn;
        }}
        // Never fall back to an attach/mic/emoji control: with the
        // send button in a portal, Attach is the only ancestor
        // button and clicking it does nothing (round 5 fixture).
        if (label.indexOf("attach") !== -1 || label.indexOf("mic") !== -1 ||
            label.indexOf("emoji") !== -1 || label.indexOf("voice") !== -1 ||
            label.indexOf("upload") !== -1 || label.indexOf("file") !== -1 ||
            (btn.textContent || "").trim() === "+") {{
          continue;
        }}
        lastUsable = btn;
      }}
      if (lastUsable && hops >= 1) return lastUsable;
      scope = scope.parentElement;
      hops++;
    }}
    // Document-wide scan: the send button may live in a portal
    // outside the composer's ancestors (round 4 saw only an Attach
    // button and a backdrop div near the composer). Collect every
    // visible button-like element near the composer by position,
    // record them for the diagnostic, then prefer a send/kirim
    // label, else the rightmost icon-only button that is not an
    // attach/mic/emoji control.
    var all = document.querySelectorAll('button, [role="button"]');
    var near = [];
    for (var j = 0; j < all.length; j++) {{
      if (!all[j].getClientRects().length) continue;
      if (!nearComposer(all[j])) continue;
      near.push(all[j]);
      if (seenButtons.indexOf(all[j]) === -1) seenButtons.push(all[j]);
    }}
    var iconOnly = null;
    for (var k = 0; k < near.length; k++) {{
      var cand = near[k];
      if (!usable(cand)) continue;
      var lab = ((cand.getAttribute("aria-label") || "") + " " +
        (cand.getAttribute("title") || "")).toLowerCase();
      if (lab.indexOf("send") !== -1 || lab.indexOf("kirim") !== -1) {{
        return cand;
      }}
      if (lab.indexOf("attach") !== -1 || lab.indexOf("mic") !== -1 ||
          lab.indexOf("emoji") !== -1 || lab.indexOf("voice") !== -1 ||
          lab.indexOf("upload") !== -1 || lab.indexOf("file") !== -1) {{
        continue;
      }}
      var txt = (cand.textContent || "").trim();
      if (txt.length <= 2) {{
        if (!iconOnly ||
            cand.getBoundingClientRect().left >
              iconOnly.getBoundingClientRect().left) {{
          iconOnly = cand;
        }}
      }}
    }}
    if (iconOnly) return iconOnly;
    return null;
  }}
  function submit() {{
    if (submitSelector) {{
      var btn = document.querySelector(submitSelector);
      if (usable(btn)) {{ btn.click(); return "clicked-selector"; }}
    }}
    var fallback = heuristicButton();
    if (fallback) {{ fallback.click(); return "clicked-heuristic"; }}
    ["keydown", "keypress", "keyup"].forEach(function (type) {{
      var ev = new KeyboardEvent(type, {{
        key: "Enter", code: "Enter",
        bubbles: true, cancelable: true, composed: true
      }});
      // WebKit ignores keyCode/which in the KeyboardEvent init dict;
      // many handlers still branch on them, so force the values.
      try {{
        Object.defineProperty(ev, "keyCode", {{ get: function () {{ return 13; }} }});
        Object.defineProperty(ev, "which", {{ get: function () {{ return 13; }} }});
        Object.defineProperty(ev, "charCode", {{
          get: function () {{ return type === "keypress" ? 13 : 0; }}
        }});
      }} catch (e) {{}}
      input.dispatchEvent(ev);
    }});
    return "enter";
  }}
  // The send button often enables only after the framework state
  // updates, so keep trying for a few seconds instead of one retry.
  var attempts = [0, 400, 900, 1600, 2500];
  var action = "none";
  var diagReported = false;
  attempts.forEach(function (delay, idx) {{
    setTimeout(function () {{
      if (composerText().indexOf(text) === -1) {{
        if (!diagReported) {{
          diagReported = true;
          reportDiag(action, true, "fill=" + fillMethod);
        }}
        return;
      }}
      action = submit() + (idx ? "-retry" + idx : "");
      if (idx === attempts.length - 1) {{
        setTimeout(function () {{
          if (diagReported) return;
          diagReported = true;
          var detail = "fill=" + fillMethod + " buttons=" +
            seenButtons.slice(0, 8).map(describe).join(", ");
          reportDiag(action, composerText().indexOf(text) === -1, detail);
        }}, 700);
      }}
    }}, delay);
  }});
  return "injected";
}})();
"#,
        input_sel = input_sel,
        prompt_json = prompt_json,
        submit_sel = submit_sel,
        account_json = account_json,
        queue_json = queue_json
    )
}

/// Build the completion observer script for one worker run
/// (DESIGN.md §3.4 steps 2–3). Polls every 500 ms and posts one
/// observation per poll to the `worker_report_result` command; Rust's
/// `CompletionTracker` decides completion. The observer stops itself
/// once Rust reports the reply complete (the command answers
/// `{ completed: true }`).
///
/// Baseline guard (2026-12-14 real-device fix): the script snapshots
/// the message count and latest text when it starts, and only reports
/// reply TEXT once something is actually new — a further message
/// node, or non-empty text that differs from the baseline. Before
/// this, a driver whose message selector matched nothing reported
/// empty text every poll, and empty-but-stable text completed the
/// job with an empty reply.
///
/// Heartbeat (2026-12-15 round 3): every poll still reports, with
/// empty text when nothing is new. The first version returned early
/// instead, which starved Rust's reply timeout — it is only
/// evaluated when an observation arrives — so a job whose reply
/// never appeared stayed `running` forever and blocked the FIFO.
/// Rust refuses to complete on empty text, so heartbeats are safe.
pub fn observer_script(driver: &SiteDriverDetail, account_id: &str, queue_id: &str) -> String {
    let msg_sel = serde_json::to_string(&driver.message_selector).unwrap_or_default();
    let gen_sel = match &driver.generating_indicator_selector {
        Some(sel) => serde_json::to_string(sel).unwrap_or_default(),
        None => "null".to_string(),
    };
    let account_json = serde_json::to_string(account_id).unwrap_or_default();
    let queue_json = serde_json::to_string(queue_id).unwrap_or_default();
    format!(
        r#"(function () {{
  var messageSelector = {msg_sel};
  var generatingSelector = {gen_sel};
  var accountId = {account_json};
  var queueId = {queue_json};
  function snapshot() {{
    var nodes = document.querySelectorAll(messageSelector);
    var last = nodes.length ? nodes[nodes.length - 1] : null;
    return {{
      count: nodes.length,
      last: last,
      text: last ? (last.innerText || "") : ""
    }};
  }}
  var baseline = snapshot();
  var polls = 0;
  var timer = setInterval(function () {{
    polls += 1;
    if (polls > 480) {{ clearInterval(timer); return; }}
    var generating = generatingSelector
      ? !!document.querySelector(generatingSelector)
      : false;
    var now = snapshot();
    var isNew = now.count > baseline.count ||
      (now.text.trim() !== "" && now.text !== baseline.text);
    var hrefs = [];
    if (isNew && now.last) {{
      now.last.querySelectorAll("a[href]").forEach(function (a) {{
        if (a.href) hrefs.push(a.href);
      }});
    }}
    if (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) {{
      window.__TAURI_INTERNALS__.invoke("worker_report_result", {{
        payload: {{
          account_id: accountId,
          queue_id: queueId,
          generating: generating,
          text: isNew ? now.text : "",
          hrefs: hrefs,
          message_count: now.count
        }}
      }}).then(function (res) {{
        if (res && res.completed) clearInterval(timer);
      }}).catch(function () {{}});
    }}
  }}, 500);
}})();
"#,
        msg_sel = msg_sel,
        gen_sel = gen_sel,
        account_json = account_json,
        queue_json = queue_json
    )
}

/// Build the one-shot login-state probe for one worker account view.
/// The desktop host evals this every couple of seconds while the view
/// is open; the script reports two strong page signals to the
/// `worker_report_login_state` command:
///
/// * `signed_in` — the driver's chat input is on the page (the
///   provider only renders it for a signed-in session);
/// * `login_form` — a password field is on the page (the provider is
///   showing a sign-in form).
///
/// Rust decides the status transition from these signals; the script
/// itself never guesses. A page that is still loading reports both
/// false and changes nothing.
pub fn login_state_script(driver: &SiteDriverDetail, account_id: &str) -> String {
    let input_sel = serde_json::to_string(&driver.input_selector).unwrap_or_default();
    let account_json = serde_json::to_string(account_id).unwrap_or_default();
    format!(
        r#"(function () {{
  var signedIn = !!document.querySelector({input_sel});
  var loginForm = !!document.querySelector('input[type="password"]');
  if (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) {{
    window.__TAURI_INTERNALS__.invoke("worker_report_login_state", {{
      payload: {{
        account_id: {account_json},
        signed_in: signedIn,
        login_form: loginForm
      }}
    }}).catch(function () {{}});
  }}
}})();
"#,
        input_sel = input_sel,
        account_json = account_json
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn driver() -> SiteDriverDetail {
        SiteDriverDetail {
            id: "chatgpt".to_string(),
            name: "ChatGPT".to_string(),
            default_url: "https://chatgpt.com/".to_string(),
            input_selector: "#prompt-textarea".to_string(),
            submit_selector: Some("button[data-testid=\"send-button\"]".to_string()),
            message_selector: "[data-message-author-role=\"assistant\"]".to_string(),
            generating_indicator_selector: Some("button[data-testid=\"stop-button\"]".to_string()),
            stability_ms: 2000,
            is_builtin: true,
        }
    }

    #[test]
    fn partition_dir_is_per_account() {
        assert_eq!(partition_dir("acc-1"), "partitions/agent_acc-1");
        assert_ne!(partition_dir("acc-1"), partition_dir("acc-2"));
    }

    #[test]
    fn init_script_covers_guard_rules() {
        let s = init_script();
        assert!(s.contains("America/New_York"));
        assert!(s.contains("en-US"));
        assert!(s.contains("RTCPeerConnection"));
        assert!(s.contains("mp4"));
        assert!(s.contains("webm"));
        assert!(s.contains("m3u8"));
        // M3: the tunnel guard also locks geolocation to New York
        // (DESIGN.md §2.4).
        assert!(s.contains("40.7128"));
        assert!(s.contains("-74.0060"));
        assert!(s.contains("getCurrentPosition"));
    }

    #[test]
    fn init_script_direct_keeps_host_identity() {
        let s = init_script_direct(true);
        assert!(!s.contains("America/New_York"), "direct workers keep host timezone (DESIGN.md §2.1)");
        assert!(!s.contains("RTCPeerConnection"));
        assert!(s.contains("mp4"), "media blocker is still available in direct mode");
        assert_eq!(init_script_direct(false), "", "opted-out direct workers get no script");
    }

    #[test]
    fn inject_script_escapes_prompt_and_selectors() {
        let d = driver();
        let s = inject_script(&d, "say \"hi\"\nnew line", "acc-1", "q-1");
        assert!(s.contains("#prompt-textarea"));
        assert!(s.contains("send-button"));
        // JSON-escaped: no raw newline or unescaped quote inside the literal.
        assert!(s.contains("say \\\"hi\\\"\\nnew line"));
        assert!(s.contains("execCommand"));
        assert!(s.contains("InputEvent"));
        // React-controlled inputs need the native prototype setter.
        assert!(s.contains("HTMLTextAreaElement.prototype"));
        assert!(s.contains("getOwnPropertyDescriptor"));
    }

    #[test]
    fn inject_script_falls_back_to_enter_without_submit_selector() {
        let mut d = driver();
        d.submit_selector = None;
        let s = inject_script(&d, "hello", "acc-1", "q-1");
        assert!(s.contains("submitSelector = null"));
        assert!(s.contains("KeyboardEvent"));
        assert!(s.contains("\"Enter\""));
        // Heuristic submit fallback + diagnostics report.
        assert!(s.contains("heuristicButton"));
        assert!(s.contains("worker_report_diag"));
        assert!(s.contains("acc-1"));
    }

    #[test]
    fn observer_script_polls_and_posts_observations() {
        let d = driver();
        let s = observer_script(&d, "acc-1", "q-1");
        assert!(s.contains("setInterval"));
        assert!(s.contains(", 500)"));
        assert!(s.contains("data-message-author-role"));
        assert!(s.contains("stop-button"));
        assert!(s.contains("worker_report_result"));
        assert!(s.contains("acc-1"));
        assert!(s.contains("q-1"));
        assert!(s.contains("clearInterval"));
        // Baseline guard: only new replies are reported.
        assert!(s.contains("baseline"));
        assert!(s.contains("message_count"));
    }

    #[test]
    fn observer_script_handles_driver_without_indicator() {
        let mut d = driver();
        d.generating_indicator_selector = None;
        let s = observer_script(&d, "acc-1", "q-1");
        assert!(s.contains("generatingSelector = null"));
    }

    #[test]
    fn ipc_scripts_wrap_arguments_in_payload() {
        // Tauri commands take a single `payload` argument; a flat
        // invoke object never deserialises and the report is lost.
        let d = driver();
        let s = observer_script(&d, "acc-1", "q-1");
        assert!(s.contains("payload: {"), "observer must wrap in payload: {s}");
        let s = login_state_script(&d, "acc-1");
        assert!(s.contains("payload: {"), "login probe must wrap in payload: {s}");
    }

    #[test]
    fn login_state_script_probes_input_and_password_field() {
        let d = driver();
        let s = login_state_script(&d, "acc-1");
        assert!(s.contains("#prompt-textarea"), "probes the driver chat input");
        assert!(s.contains("input[type=\"password\"]"), "probes for a sign-in form");
        assert!(s.contains("worker_report_login_state"));
        assert!(s.contains("acc-1"));
        assert!(!s.contains("setInterval"), "one-shot probe; the host polls");
    }
}
